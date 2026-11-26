//! Resolving cross references, and what resolving leaves behind.
//!
//! The Python resolves a name lazily, the first time a renderer asks for the text, against
//! whatever the renderer is rendering under: *when* it is asked decides *what* it means,
//! and the first answer is kept. `Resolution` is that memory, owned by whoever is
//! resolving -- the parser while it prerenders, then the run's one renderer -- while the
//! registry it resolves in stays read-only.

use std::borrow::Cow;
use std::collections::HashMap;

use crate::diag::{Category, Diagnostics};
use crate::doc::{Doc, RefStyle};
use crate::ir::{Content, Fragment, ItemId, Kind, Markdown};
use crate::util;

/// What a cross reference resolves against, and where a report about it points: the
/// element whose scopes a name is looked up in, and the file and line being read. The
/// Python keeps one on the parser and mutates it from everywhere; here every call that
/// resolves is handed one, because the context *at that call* decides what a name means.
#[derive(Debug, Default, Clone)]
pub struct Context {
    pub file: Option<String>,
    pub line: Option<u32>,
    pub item: Option<ItemId>,
}

impl Context {
    /// The context once a block has been read: still the element, but no line, because
    /// the Python's context keeps the line its end-of-block sentinel set.
    pub fn without_line(self) -> Self {
        Self { line: None, ..self }
    }
}

pub struct Resolution {
    pub diagnostics: Diagnostics,
    /// The page an element's `@within` target was traced to, once per element.
    within_page: HashMap<ItemId, ItemId>,
    /// Elements' content as first resolved. That first resolution decides what the names
    /// in it mean and reports the ones that mean nothing; every later reader gets it.
    content: HashMap<ItemId, Content>,
}

impl Resolution {
    pub fn new(diagnostics: Diagnostics) -> Self {
        Self {
            diagnostics,
            within_page: HashMap::new(),
            content: HashMap::new(),
        }
    }

    /// The page an element was traced to through its `@within`, once a cross reference
    /// to it has been resolved.
    pub fn within_page(&self, id: ItemId) -> Option<ItemId> {
        self.within_page.get(&id).copied()
    }

    /// Resolves an element's content, unless it already has been.
    pub fn resolve_item(&mut self, doc: &Doc, id: ItemId, at: &Context) {
        if self.content.contains_key(&id) {
            return;
        }
        let mut content = doc.item(id).content.clone();
        self.resolve_content(doc, &mut content, at);
        self.content.insert(id, content);
    }

    /// An element's content: as first resolved, or as written while nothing has.
    pub fn content<'a>(&'a self, doc: &'a Doc, id: ItemId) -> &'a Content {
        self.content.get(&id).unwrap_or(&doc.item(id).content)
    }

    /// Finds the element a `@{name}` or `` `name` `` refers to.
    ///
    /// The name is relative to the context's element: its own scopes first, then the
    /// global space, then -- if the page is a class -- up the inheritance chain.
    pub fn resolve_ref(&mut self, doc: &Doc, name: &str, at: &Context) -> Option<ItemId> {
        let name: String = name
            .chars()
            .filter(|c| *c != '(' && *c != ')')
            .map(|c| if c == ':' { '.' } else { c })
            .collect();

        let mut found = None;
        if let Some(ctx) = at.item {
            let mut candidates = vec![doc.item(ctx).name.clone()];
            candidates.extend(
                doc.item(ctx)
                    .scopes
                    .iter()
                    .map(|s| doc.item(*s).name.clone()),
            );
            for scope in candidates {
                found = doc.refs.get(&format!("{scope}.{name}")).copied();
                if found.is_some() {
                    break;
                }
            }
        }
        if found.is_none() {
            found = doc.refs.get(&name).copied();
        }
        if found.is_none() {
            if let Some(ctx) = at.item {
                let topref = doc.topref(ctx);
                if doc.item(topref).kind == Kind::Class {
                    for clsref in doc.hierarchy(topref).into_iter().rev() {
                        let qualified = format!("{}.{name}", doc.item(clsref).name);
                        found = doc.refs.get(&qualified).copied();
                        if found.is_some() {
                            break;
                        }
                    }
                }
            }
        }

        if let Some(id) = found {
            self.trace_within(doc, id, &name);
        }
        found
    }

    /// Records which page an element's `@within` target lives on, reporting a target that
    /// several pages could satisfy.
    fn trace_within(&mut self, doc: &Doc, id: ItemId, name: &str) {
        let Some(within) = doc.item(id).within.clone() else {
            return;
        };
        if self.within_page.contains_key(&id) {
            return;
        }
        let topsym = doc.item(id).topsym.clone();
        let here = doc
            .collections_of(&topsym)
            .iter()
            .any(|c| doc.item(*c).symbol == within);
        if here {
            if let Some(page) = doc.refs.get(&topsym).copied() {
                self.within_page.insert(id, page);
            }
            return;
        }
        let mut candidates: Vec<String> = Vec::new();
        for (owner, refs) in &doc.collections {
            if refs.iter().any(|c| doc.item(*c).symbol == within) && !candidates.contains(owner) {
                candidates.push(owner.clone());
            }
        }
        if candidates.len() > 1 {
            candidates.sort();
            let (_, file, line) = doc.locate(id);
            self.diagnostics.add(
                Category::References,
                format!(
                    "{name} is @within {within} which is ambiguous (in {})",
                    candidates.join(", ")
                ),
                Some(&file),
                line,
            );
        } else if let Some(page) = candidates
            .pop()
            .and_then(|owner| doc.refs.get(&owner).copied())
        {
            self.within_page.insert(id, page);
        }
    }

    /// Replaces `` `name` `` and `@{name}` with markdown links whose target is
    /// `luadox:<id>`, which the renderer turns into a real href.
    pub fn resolve_text(&mut self, doc: &Doc, text: &str, at: &Context) -> String {
        let text = self.resolve_backtick_refs(doc, text, at);
        self.resolve_brace_refs(doc, &text, at)
    }

    /// `` `name` `` -- a backtick, a name with neither space nor backtick in it, a
    /// backtick. An opening backtick preceded by another is part of a code fence.
    fn resolve_backtick_refs(&mut self, doc: &Doc, text: &str, at: &Context) -> String {
        let chars: Vec<char> = text.chars().collect();
        let mut out = String::with_capacity(text.len());
        let mut i = 0usize;
        while let Some(&c) = chars.get(i) {
            let opens =
                c == '`' && !matches!(i.checked_sub(1).and_then(|p| chars.get(p)), Some('`'));
            if !opens {
                out.push(c);
                i += 1;
                continue;
            }
            let mut j = i + 1;
            let mut name = String::new();
            while let Some(&c) = chars.get(j) {
                if c == '`' || c == ' ' {
                    break;
                }
                name.push(c);
                j += 1;
            }
            if name.is_empty() || !matches!(chars.get(j), Some('`')) {
                out.push(c);
                i += 1;
                continue;
            }
            match self.resolve_ref(doc, &name, at) {
                Some(found) => out.push_str(&doc.ref_markdown(found, Some(&name), RefStyle::Code)),
                None => {
                    out.push('`');
                    out.push_str(&name);
                    out.push('`');
                }
            }
            i = j + 1;
        }
        out
    }

    /// `@{name}` and `@{name|text}`, either optionally wrapped in backticks. The
    /// backticks are consumed: the link carries the code styling itself.
    fn resolve_brace_refs(&mut self, doc: &Doc, text: &str, at: &Context) -> String {
        let chars: Vec<char> = text.chars().collect();
        let mut out = String::with_capacity(text.len());
        let mut i = 0usize;
        while let Some(&here) = chars.get(i) {
            let style = if here == '`' && matches!(chars.get(i + 1), Some('@')) {
                RefStyle::Code
            } else {
                RefStyle::Plain
            };
            let sigil = match style {
                RefStyle::Code => i + 1,
                RefStyle::Plain => i,
            };
            if !(matches!(chars.get(sigil), Some('@')) && matches!(chars.get(sigil + 1), Some('{')))
            {
                out.push(here);
                i += 1;
                continue;
            }
            let mut j = sigil + 2;
            let mut name = String::new();
            while let Some(&c) = chars.get(j) {
                if c == '}' || c == '|' {
                    break;
                }
                name.push(c);
                j += 1;
            }
            let mut label: Option<String> = None;
            if matches!(chars.get(j), Some('|')) {
                j += 1;
                let mut text = String::new();
                while let Some(&c) = chars.get(j) {
                    if c == '}' {
                        break;
                    }
                    text.push(c);
                    j += 1;
                }
                label = Some(text);
            }
            if name.is_empty() || !matches!(chars.get(j), Some('}')) {
                out.push(here);
                i += 1;
                continue;
            }
            j += 1;
            if style == RefStyle::Code && matches!(chars.get(j), Some('`')) {
                j += 1;
            }
            match self.resolve_ref(doc, &name, at) {
                Some(found) => out.push_str(&doc.ref_markdown(found, label.as_deref(), style)),
                None => {
                    self.diagnostics.add(
                        Category::References,
                        format!("reference \"{name}\" could not be resolved"),
                        at.file.as_deref(),
                        at.line,
                    );
                    out.push_str(label.as_deref().unwrap_or(&name));
                }
            }
            i = j;
        }
        out
    }

    /// Resolves every reference still pending in a content tree. This is the Python's
    /// deferred `Markdown.get()` made into a pass.
    pub fn resolve_content(&mut self, doc: &Doc, content: &mut Content, at: &Context) {
        for index in 0..content.0.len() {
            match content.0.get_mut(index) {
                Some(Fragment::Markdown(md)) => {
                    let Markdown::Pending(lines) = md else {
                        continue;
                    };
                    let resolved = self.resolve_text(doc, &lines.join("\n"), at);
                    *md = Markdown::Resolved(resolved);
                }
                Some(Fragment::Admonition { .. }) => {
                    let Some(Fragment::Admonition { content: body, .. }) = content.0.get_mut(index)
                    else {
                        continue;
                    };
                    let mut taken = std::mem::take(body);
                    self.resolve_content(doc, &mut taken, at);
                    if let Some(Fragment::Admonition { content: body, .. }) =
                        content.0.get_mut(index)
                    {
                        *body = taken;
                    }
                }
                _ => {}
            }
        }
    }

    /// The first sentence of a content tree, resolved and removed from it. A leading
    /// fragment that is not markdown yields nothing, which is how a section that opens
    /// with an admonition keeps its own name as its heading.
    pub fn take_first_sentence(
        &mut self,
        doc: &Doc,
        content: &mut Content,
        at: &Context,
    ) -> String {
        let resolved = match content.0.first() {
            Some(Fragment::Markdown(Markdown::Resolved(text))) => Cow::Borrowed(text.as_str()),
            Some(Fragment::Markdown(Markdown::Pending(lines))) => {
                Cow::Owned(self.resolve_text(doc, &lines.join("\n"), at))
            }
            _ => return String::new(),
        };
        let (first, rest) = util::first_sentence(&resolved);
        let (first, rest) = (first.to_string(), rest.to_string());
        if rest.is_empty() {
            content.0.remove(0);
        } else if let Some(slot) = content.0.first_mut() {
            *slot = Fragment::Markdown(Markdown::Resolved(rest));
        }
        first
    }
}
