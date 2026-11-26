//! The json renderer: the document made inspectable.
//!
//! It is not a feature so much as the IR written down, which is why it comes first. If
//! this output matches the oracle's, the whole front half of the tool matches, and any
//! later difference in html or LuaLS definitions is a rendering bug rather than a
//! resolution one.
//!
//! Cross references are resolved *here*, in exactly this traversal order, because that is
//! where the Python resolves them: its `Markdown.get()` runs the first time a renderer
//! asks, against the element the renderer is rendering under. A field's `@{Foo}`
//! therefore resolves relative to the collection it is rendered under, not to the field.

use crate::doc::Doc;
use crate::ir::{Content, Fragment, ItemId, Kind, SeeRef};
use crate::json::Json;
use crate::resolve::{Context, Resolution};

pub fn render(doc: &Doc, res: &mut Resolution, toprefs: &[ItemId]) -> Json {
    let mut project = Json::obj();
    project.set("apiVersion", "v1alpha1".into());
    project.set("kind", "luadox".into());
    if let Some(name) = &doc.settings.name {
        project.set("name", name.as_str().into());
    }
    if let Some(title) = &doc.settings.title {
        project.set("title", title.as_str().into());
    }

    let mut classes = Vec::new();
    let mut modules = Vec::new();
    let mut manuals = Vec::new();
    for topref in toprefs {
        match doc.item(*topref).kind {
            Kind::Class => classes.push(classmod(doc, res, *topref)),
            Kind::Module => modules.push(classmod(doc, res, *topref)),
            Kind::Manual => manuals.push(manual(doc, res, *topref)),
            _ => {}
        }
    }
    project.set("classes", Json::Arr(classes));
    project.set("modules", Json::Arr(modules));
    project.set("manuals", Json::Arr(manuals));
    project
}

fn top(doc: &Doc, id: ItemId, extra: Vec<(&str, Json)>) -> Json {
    let item = doc.item(id);
    let mut out = Json::obj();
    out.set("id", item.id.as_str().into());
    out.set("type", item.kind.as_str().into());
    out.set("name", item.name.clone().into());
    for (key, value) in extra {
        out.set_if(key, value);
    }
    out
}

fn classmod(doc: &Doc, res: &mut Resolution, topref: ItemId) -> Json {
    let mut extra: Vec<(&str, Json)> = Vec::new();
    if doc.item(topref).kind == Kind::Class {
        let hierarchy = doc.hierarchy(topref);
        if hierarchy.len() > 1 {
            extra.push(("hierarchy", named_refs(doc, &hierarchy)));
        }
        let parents = doc.parents(topref);
        if parents.len() > 1 {
            extra.push(("parents", named_refs(doc, &parents)));
        }
    }
    let mut out = top(doc, topref, extra);

    let mut sections = Vec::new();
    for colref in doc.item(topref).collections.clone() {
        let at = doc.context(colref);
        let compact = Json::Arr(
            doc.item(colref)
                .flags
                .compact
                .iter()
                .map(|m| Json::Str(m.as_str().to_string()))
                .collect(),
        );
        let is_enum = Json::Bool(doc.item(colref).kind == Kind::Enum);
        let mut section = self_section(
            doc,
            res,
            colref,
            &at,
            vec![("compact", compact), ("enum", is_enum)],
        );

        let fields: Vec<Json> = doc
            .item(colref)
            .fields
            .clone()
            .into_iter()
            .map(|id| field(doc, res, id, &at))
            .collect();
        if !fields.is_empty() {
            section.set("fields", Json::Arr(fields));
        }

        let functions: Vec<Json> = doc
            .item(colref)
            .functions
            .clone()
            .into_iter()
            .map(|id| function(doc, res, id, &at))
            .collect();
        if !functions.is_empty() {
            section.set("functions", Json::Arr(functions));
        }
        sections.push(section);
    }
    out.set("sections", Json::Arr(sections));
    out
}

fn manual(doc: &Doc, res: &mut Resolution, topref: ItemId) -> Json {
    let mut out = top(doc, topref, Vec::new());
    let mut sections = Vec::new();
    for colref in doc.item(topref).collections.clone() {
        let at = doc.context(colref);
        let level = doc
            .item(colref)
            .heading_level
            .map(|level| ("level", Json::Int(i64::from(level))));
        sections.push(self_section(
            doc,
            res,
            colref,
            &at,
            level.into_iter().collect(),
        ));
    }
    out.set("sections", Json::Arr(sections));
    out
}

fn self_section(
    doc: &Doc,
    res: &mut Resolution,
    colref: ItemId,
    at: &Context,
    extra: Vec<(&str, Json)>,
) -> Json {
    let mut section = Json::obj();
    {
        let item = doc.item(colref);
        section.set("id", item.id.as_str().into());
        section.set("type", item.kind.as_str().into());
        section.set("symbol", item.symbol.clone().into());
        section.set("heading", item.heading.clone().into());
    }
    if let Some(since) = doc.item(colref).flags.since.clone() {
        section.set_if("since", Json::Str(since));
    }
    if let Some(deprecated) = deprecated_json(doc, res, colref, at) {
        section.set("deprecated", deprecated);
    }
    for (key, value) in extra {
        section.set_if(key, value);
    }
    let content = render_content(doc, res, colref, at);
    if !content.is_falsy() {
        section.set("content", content);
    }
    section
}

fn field(doc: &Doc, res: &mut Resolution, id: ItemId, at: &Context) -> Json {
    let mut out = Json::obj();
    {
        let item = doc.item(id);
        out.set("id", item.id.as_str().into());
        out.set("name", item.name.clone().into());
        out.set("display", item.display.clone().into());
    }
    let types = doc.item(id).types.clone();
    if !types.is_empty() {
        out.set("types", render_types(doc, res, &types, at));
    }
    if let Some(meta) = doc.item(id).meta.clone() {
        out.set_if("meta", Json::Str(meta));
    }
    if let Some(since) = doc.item(id).flags.since.clone() {
        out.set_if("since", Json::Str(since));
    }
    if let Some(deprecated) = deprecated_json(doc, res, id, at) {
        out.set("deprecated", deprecated);
    }
    if let Some(value) = doc.item(id).value.clone() {
        out.set("value", Json::Str(value));
    }
    let content = render_content(doc, res, id, at);
    if !content.is_falsy() {
        out.set("content", content);
    }
    out
}

fn function(doc: &Doc, res: &mut Resolution, id: ItemId, at: &Context) -> Json {
    let mut out = field(doc, res, id, at);

    let params = doc.item(id).params.clone();
    if !params.is_empty() {
        let mut rendered = Vec::new();
        for param in params {
            let mut entry = Json::obj();
            entry.set("name", param.name.clone().into());
            if !param.types.is_empty() {
                entry.set("types", render_types(doc, res, &param.types, at));
            }
            let mut content = param.content;
            res.resolve_content(doc, &mut content, at);
            let content = content_json(doc, &content);
            if !content.is_falsy() {
                entry.set("content", content);
            }
            rendered.push(entry);
        }
        out.set("params", Json::Arr(rendered));
    }

    let returns = doc.item(id).returns.clone();
    if !returns.is_empty() {
        let mut rendered = Vec::new();
        for ret in returns {
            let mut entry = Json::obj();
            if !ret.types.is_empty() {
                entry.set("types", render_types(doc, res, &ret.types, at));
            }
            let mut content = ret.content;
            res.resolve_content(doc, &mut content, at);
            let content = content_json(doc, &content);
            if !content.is_falsy() {
                entry.set("content", content);
            }
            rendered.push(entry);
        }
        out.set("returns", Json::Arr(rendered));
    }
    out
}

/// Presence signals deprecation; the value is the explanation, its cross references
/// resolved against the same element as the content's are, or `true` when the tag was
/// bare.
fn deprecated_json(doc: &Doc, res: &mut Resolution, id: ItemId, at: &Context) -> Option<Json> {
    let deprecated = doc.item(id).flags.deprecated.clone()?;
    Some(match deprecated.explanation {
        Some(explanation) => Json::Str(res.resolve_text(doc, &explanation, at)),
        None => Json::Bool(true),
    })
}

fn named_refs(doc: &Doc, ids: &[ItemId]) -> Json {
    Json::Arr(
        ids.iter()
            .map(|id| {
                let item = doc.item(*id);
                let mut out = Json::obj();
                out.set("name", item.name.clone().into());
                out.set("refid", item.id.as_str().into());
                out
            })
            .collect(),
    )
}

/// A type name, with the element it names when there is one.
fn render_types(doc: &Doc, res: &mut Resolution, types: &[String], at: &Context) -> Json {
    Json::Arr(
        types
            .iter()
            .map(|name| {
                let mut out = Json::obj();
                out.set("name", name.clone().into());
                if let Some(found) = res.resolve_ref(doc, name, at) {
                    out.set("refid", doc.item(found).id.as_str().into());
                }
                out
            })
            .collect(),
    )
}

/// Resolves an element's content, then writes it.
fn render_content(doc: &Doc, res: &mut Resolution, id: ItemId, at: &Context) -> Json {
    res.resolve_item(doc, id, at);
    content_json(doc, res.content(doc, id))
}

fn content_json(doc: &Doc, content: &Content) -> Json {
    let mut out = Vec::new();
    for fragment in &content.0 {
        match fragment {
            Fragment::Markdown(md) => {
                let value = md.get().trim().to_string();
                if value.is_empty() {
                    continue;
                }
                let mut entry = Json::obj();
                entry.set("type", "markdown".into());
                entry.set("value", value.into());
                out.push(entry);
            }
            Fragment::Admonition {
                level,
                title,
                content,
            } => {
                let mut entry = Json::obj();
                entry.set("type", "admonition".into());
                entry.set("level", level.as_str().into());
                entry.set("title", title.clone().into());
                entry.set("content", content_json(doc, content));
                out.push(entry);
            }
            Fragment::SeeAlso(refs) => {
                let mut entry = Json::obj();
                entry.set("type", "see".into());
                entry.set(
                    "refs",
                    Json::Arr(
                        refs.iter()
                            .map(|see| {
                                let refid = match see {
                                    SeeRef::Item(found) => doc.item(*found).id.as_str(),
                                    SeeRef::Unreachable(id) => id.as_str(),
                                };
                                let mut one = Json::obj();
                                one.set("refid", refid.into());
                                one
                            })
                            .collect(),
                    ),
                );
                out.push(entry);
            }
        }
    }
    Json::Arr(out)
}
