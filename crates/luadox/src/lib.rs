//! luadox: Lua API documentation, rewritten in Rust.
//!
//! The pipeline is the Python's, with the guesswork taken out of the front of it:
//!
//! ```text
//!   config  ->  lua (parse)  ->  parse (scan + register)  ->  prerender  ->  render
//!                                \____ Parser { doc, resolution } ____/
//! ```
//!
//! Scanning and prerendering fill in the `Doc` through the `Parser`, and `into_doc` hands
//! it to the renderer read-only. What resolving cross references leaves behind -- the
//! reports, the `@within` pages, each element's content as first resolved -- is the
//! `Resolution` the renderer carries on.

pub mod assets;
pub mod config;
pub mod content;
pub mod diag;
pub mod doc;
pub mod ir;
pub mod json;
pub mod lua;
pub mod markdown;
pub mod parse;
pub mod prerender;
pub mod render;
pub mod resolve;
pub mod settings;
pub mod tags;
pub mod util;

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use crate::config::{Config, ConfigError};
use crate::diag::{Category, Diagnostics};
use crate::doc::Doc;
use crate::ir::ItemId;
use crate::parse::Parser;
use crate::resolve::Resolution;
use crate::settings::Settings;

#[derive(Debug)]
pub enum Error {
    ConfigFile {
        path: PathBuf,
        source: ConfigError,
    },
    NoInput,
    UnknownRenderer(String),
    /// An `allow_incomplete` name that is not a diagnostic category.
    UnknownCategory(String),
    UnsupportedEncoding(String),
    FollowUnsupported,
    /// A `--manual` argument that is not `id=filename`.
    ManualSpec(String),
    /// A `[luals] globals` token that is not `name[:type]`.
    LualsGlobal(String),
    /// A `[luals] open_classes` name that is no documented class or non-enum table.
    LualsOpenClass(String),
    /// A `[luals] undocumented_returns` that is neither `any` nor `none`.
    LualsUndocumentedReturns(String),
    Io {
        path: PathBuf,
        source: io::Error,
    },
    WriterPanicked,
}

impl Error {
    /// The `map_err` for an I/O operation on `path`.
    pub fn io(path: impl AsRef<Path>) -> impl FnOnce(io::Error) -> Self {
        let path = path.as_ref().to_path_buf();
        move |source| Self::Io { path, source }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ConfigFile { path, source } => write!(f, "{}: {source}", path.display()),
            Self::NoInput => write!(
                f,
                "no input files or directories specified on command line or config file"
            ),
            Self::UnknownRenderer(name) => {
                let valid: Vec<&str> = Renderer::ALL.iter().map(|r| r.as_str()).collect();
                write!(
                    f,
                    "unknown renderer \"{name}\", valid types are: {}",
                    valid.join(", ")
                )
            }
            Self::UnknownCategory(name) => {
                let known: Vec<&str> = Category::ALL.iter().map(|c| c.as_str()).collect();
                write!(
                    f,
                    "unknown allow_incomplete category \"{name}\" (known: {})",
                    known.join(", ")
                )
            }
            Self::UnsupportedEncoding(encoding) => write!(
                f,
                "encoding \"{encoding}\" is not supported; luadox reads utf-8"
            ),
            Self::FollowUnsupported => write!(
                f,
                "follow = true is not supported: set follow = false, or list every file"
            ),
            Self::ManualSpec(spec) => write!(f, "--manual takes id=filename, not \"{spec}\""),
            Self::LualsGlobal(token) => write!(
                f,
                "invalid [luals] globals token \"{token}\": expected name[:type]"
            ),
            Self::LualsUndocumentedReturns(value) => write!(
                f,
                "invalid [luals] undocumented_returns \"{value}\": expected any or none"
            ),
            Self::LualsOpenClass(name) => write!(
                f,
                "invalid [luals] open_classes name \"{name}\": expected a documented class \
                 or non-enum table"
            ),
            Self::Io { path, source } => write!(f, "{}: {source}", path.display()),
            Self::WriterPanicked => write!(f, "writer thread panicked"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::ConfigFile { source, .. } => Some(source),
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// The output formats. A name that is not one of these is an error at the edge -- the
/// command line or the config file -- so no string reaches the pipeline that could fall
/// through to the wrong renderer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Renderer {
    Html,
    Json,
    Luals,
}

impl Renderer {
    pub const ALL: [Self; 3] = [Self::Html, Self::Json, Self::Luals];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Html => "html",
            Self::Json => "json",
            Self::Luals => "luals",
        }
    }

    /// The suffix of the file a run writes; the html renderer writes a directory, not a
    /// file.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Html => "",
            Self::Json => ".json",
            Self::Luals => ".lua",
        }
    }
}

impl FromStr for Renderer {
    type Err = Error;

    fn from_str(name: &str) -> Result<Self, Error> {
        Self::ALL
            .into_iter()
            .find(|r| r.as_str() == name)
            .ok_or_else(|| Error::UnknownRenderer(name.to_string()))
    }
}

#[derive(Debug, Default)]
pub struct Options {
    pub config: Option<PathBuf>,
    pub files: Vec<String>,
    pub renderer: Option<Renderer>,
    pub out: Option<String>,
    pub name: Option<String>,
    pub snippet_path: Option<String>,
    /// Empty when the command line did not name any, leaving the configuration's list.
    pub allow_incomplete: Vec<Category>,
    pub manual: Vec<String>,
    pub diagnostics_json: Option<PathBuf>,
    pub diagnostics_root: Option<PathBuf>,
    pub nofollow: bool,
}

/// What a run reports on the way out: whether the documentation is incomplete in a way
/// the project did not allow, plus the lines a human reads.
pub struct Outcome {
    pub failed: bool,
    pub summary: Vec<String>,
    pub output: PathBuf,
}

pub fn run(options: &Options) -> Result<Outcome, Error> {
    let config = build_config(options)?;
    let settings = Settings::from_config(&config)?;
    let renderer = settings.renderer;

    let files = input_files(&settings.files);
    if files.is_empty() {
        return Err(Error::NoInput);
    }

    let encoding = &settings.encoding;
    if !matches!(encoding.to_ascii_lowercase().as_str(), "utf8" | "utf-8") {
        return Err(Error::UnsupportedEncoding(encoding.clone()));
    }
    if settings.follow && !options.nofollow {
        return Err(Error::FollowUnsupported);
    }

    let mut parser = Parser::new(settings);
    for path in &files {
        let text = read(path)?;
        let name = path.to_string_lossy().to_string();
        parser.parse_source(&name, &text);
    }
    let pages = parser.doc.settings.manual.clone();
    for (name, path) in pages {
        let text = read(Path::new(&path))?;
        parser.parse_manual(&name, &path, &text);
    }

    parser.bind_aliases();
    parser.assign_ids();
    parser.validate_enums();

    let toprefs = prerender::process(&mut parser);
    let (resolution, output) = match renderer {
        Renderer::Html => {
            let search = parser.add_search_ref();
            let (doc, mut resolution) = parser.into_doc();
            let out = doc.settings.html_out_dir();
            let written = write_html(&doc, &mut resolution, &toprefs, search, &out)?;
            (resolution, out.join(format!("{written} files")))
        }
        Renderer::Luals => {
            let (doc, mut resolution) = parser.into_doc();
            let document = render::luals::render(&doc, &mut resolution, &toprefs)?;
            (resolution, write_document(&doc, renderer, document)?)
        }
        Renderer::Json => {
            let (doc, mut resolution) = parser.into_doc();
            let document = render::json::render(&doc, &mut resolution, &toprefs).write();
            (resolution, write_document(&doc, renderer, document)?)
        }
    };

    if let Some(path) = &options.diagnostics_json {
        write_diagnostics(
            &resolution.diagnostics,
            path,
            options.diagnostics_root.as_deref(),
        )?;
    }
    Ok(Outcome {
        failed: resolution.diagnostics.failed(),
        summary: resolution.diagnostics.summary(),
        output,
    })
}

/// Writes a json or LuaLS document where the configuration says, returning the path.
fn write_document(doc: &Doc, renderer: Renderer, document: String) -> Result<PathBuf, Error> {
    let out = doc.settings.out_path(renderer.extension());
    if let Some(dir) = out.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(Error::io(&dir))?;
    }
    // LF unconditionally. The Python opens its output in text mode, so on Windows the
    // same run writes CRLF and the recorded bytes become a function of the host; the
    // fixtures store LF and the comparison normalises. See spec/html.md section 11.
    std::fs::write(&out, document).map_err(Error::io(&out))?;
    Ok(out)
}

fn read(path: &Path) -> Result<String, Error> {
    std::fs::read_to_string(path).map_err(Error::io(&path))
}

fn build_config(options: &Options) -> Result<Config, Error> {
    let mut config = match &options.config {
        Some(path) => {
            let text = read(path)?;
            Config::parse(&text).map_err(|source| Error::ConfigFile {
                path: path.clone(),
                source,
            })?
        }
        None => Config::default(),
    };
    config.add_section("project");
    config.add_section("manual");
    if !options.files.is_empty() {
        config.set("project", "files", options.files.join("\n"));
    }
    if options.nofollow {
        config.set("project", "follow", "false");
    }
    if let Some(renderer) = options.renderer {
        config.set("project", "renderer", renderer.as_str());
    }
    for (key, value) in [
        ("name", &options.name),
        ("out", &options.out),
        ("snippet_path", &options.snippet_path),
    ] {
        if let Some(value) = value {
            config.set("project", key, value.clone());
        }
    }
    if !options.allow_incomplete.is_empty() {
        let names: Vec<&str> = options
            .allow_incomplete
            .iter()
            .map(|c| c.as_str())
            .collect();
        config.set("project", "allow_incomplete", names.join(","));
    }
    for spec in &options.manual {
        let Some((id, path)) = spec.split_once('=') else {
            return Err(Error::ManualSpec(spec.clone()));
        };
        config.set("manual", id, path);
    }
    Ok(config)
}

/// Expands the `files` globs.
fn input_files(patterns: &[String]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for pattern in patterns {
        let Ok(entries) = glob::glob(pattern) else {
            continue;
        };
        let mut found: Vec<PathBuf> = entries.filter_map(Result::ok).collect();
        // Case-insensitive, then exact: deterministic, and the order the Python happens
        // to produce on Windows.
        //
        // `glob.glob` does not sort at all -- it returns `os.scandir` order, which on
        // NTFS is case-insensitive alphabetical and on ext4 is hash order. So the order
        // files are read in, which decides the module list in a sidebar, the order of
        // the search index and the previous/next chain, is a property of the machine
        // that built the docs. Sorting here makes it a property of the input.
        found.sort_by(|a, b| {
            let key = |p: &PathBuf| p.to_string_lossy().to_lowercase();
            key(a).cmp(&key(b)).then_with(|| a.cmp(b))
        });
        for path in found {
            let path = std::fs::canonicalize(&path).unwrap_or(path);
            let path = strip_verbatim(&path);
            if seen.insert(path.clone()) {
                out.push(path);
            }
        }
    }
    out
}

/// Windows canonicalisation returns a `\\?\` path, which is not what a diagnostic should
/// quote back at a reader.
fn strip_verbatim(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest) => PathBuf::from(rest),
        None => path.to_path_buf(),
    }
}

/// Renders and writes the whole site, returning how many files it wrote.
fn write_html(
    doc: &Doc,
    resolution: &mut Resolution,
    toprefs: &[ItemId],
    search: ItemId,
    out: &Path,
) -> Result<usize, Error> {
    std::fs::create_dir_all(out).map_err(Error::io(&out))?;

    // The files project.css, project.js and project.favicon name, copied flat. One that
    // does not exist is reported and skipped, and the run continues -- but its tag is
    // still emitted on every page, which is why the shipped production docs carry a dangling
    // custom-styles-lua.css.
    let (found, missing) = render::html::config_files(doc);
    for name in missing {
        resolution.diagnostics.add(
            Category::Structure,
            format!("file \"{name}\" does not exist, skipping"),
            None,
            None,
        );
    }
    for path in found {
        if let Some(name) = path.file_name() {
            std::fs::copy(&path, out.join(name)).map_err(Error::io(&path))?;
        }
    }

    let pages = render::html::render(doc, resolution, toprefs, search)?;
    write_pages(&pages, out)?;
    Ok(pages.len() + 1)
}

/// Writes the rendered pages from up to four threads. Closing a freshly written file is
/// where antivirus filter drivers and remote filesystems make the caller wait, and the
/// pages are independent, so overlapping the writes hides that wait. It is the same wait
/// whatever the core count, so four writers cover it on any machine. Every chunk runs to
/// completion before the first error is returned.
fn write_pages(pages: &[render::html::Output], out: &Path) -> Result<(), Error> {
    let write_page = |page: &render::html::Output| -> Result<(), Error> {
        let target = out.join(&page.path);
        if let Some(dir) = target.parent() {
            std::fs::create_dir_all(dir).map_err(Error::io(&dir))?;
        }
        // LF unconditionally, as spec/html.md section 11 recommends: the Python writes
        // through text mode, so its bytes are a property of the host.
        std::fs::write(&target, &page.bytes).map_err(Error::io(&target))
    };
    let threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(4)
        .min(pages.len())
        .max(1);
    let chunk = pages.len().div_ceil(threads).max(1);
    let results: Vec<Result<(), Error>> = std::thread::scope(|scope| {
        let handles: Vec<_> = pages
            .chunks(chunk)
            .map(|part| scope.spawn(move || part.iter().try_for_each(&write_page)))
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap_or(Err(Error::WriterPanicked)))
            .collect()
    });
    results.into_iter().collect()
}

/// Writes every diagnostic as JSON, so a run can be compared against another
/// implementation's. Paths are relative to `root` with forward slashes, so the dump does
/// not name the machine it was produced on.
fn write_diagnostics(
    diagnostics: &Diagnostics,
    path: &Path,
    root: Option<&Path>,
) -> Result<(), Error> {
    let base = root
        .map(Path::to_path_buf)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_default();
    let base = std::fs::canonicalize(&base).unwrap_or(base);

    let mut records: Vec<(String, String, i64, String, Json)> = Vec::new();
    for entry in diagnostics.entries() {
        let file = entry.file.as_ref().map(|f| relative(f, &base));
        let mut record = Json::obj();
        record.set("category", entry.category.as_str().into());
        record.set(
            "file",
            match &file {
                Some(f) => Json::Str(f.clone()),
                None => Json::Str(String::new()),
            },
        );
        record.set(
            "line",
            entry
                .line
                .map(|l| Json::Int(l as i64))
                .unwrap_or(Json::Int(0)),
        );
        record.set("message", entry.message.clone().into());
        records.push((
            entry.category.as_str().to_string(),
            file.unwrap_or_default(),
            entry.line.unwrap_or(0) as i64,
            entry.message.clone(),
            record,
        ));
    }
    records.sort_by(|a, b| (&a.0, &a.1, a.2, &a.3).cmp(&(&b.0, &b.1, b.2, &b.3)));

    let mut payload = Json::obj();
    payload.set(
        "allowed",
        Json::Arr(
            diagnostics
                .allowed()
                .map(|c| Json::Str(c.as_str().to_string()))
                .collect(),
        ),
    );
    payload.set(
        "diagnostics",
        Json::Arr(records.into_iter().map(|r| r.4).collect()),
    );
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(Error::io(&dir))?;
    }
    std::fs::write(path, payload.write() + "\n").map_err(Error::io(&path))
}

fn relative(file: &str, base: &Path) -> String {
    let path = PathBuf::from(file);
    let absolute = if path.is_absolute() {
        path
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    let absolute = std::fs::canonicalize(&absolute).unwrap_or(absolute);
    let absolute = strip_verbatim(&absolute);
    let base = strip_verbatim(base);
    relative_to(&absolute, &base).replace('\\', "/")
}

/// `os.path.relpath`: how to get from `base` to `path`, with `..` where needed.
fn relative_to(path: &Path, base: &Path) -> String {
    let path: Vec<_> = path.components().collect();
    let base: Vec<_> = base.components().collect();
    let shared = path
        .iter()
        .zip(base.iter())
        .take_while(|(a, b)| a == b)
        .count();
    let mut parts: Vec<String> = base
        .get(shared..)
        .unwrap_or(&[])
        .iter()
        .map(|_| "..".to_string())
        .collect();
    parts.extend(
        path.get(shared..)
            .unwrap_or(&[])
            .iter()
            .map(|c| c.as_os_str().to_string_lossy().to_string()),
    );
    if parts.is_empty() {
        return ".".to_string();
    }
    parts.join("/")
}

use crate::json::Json;
