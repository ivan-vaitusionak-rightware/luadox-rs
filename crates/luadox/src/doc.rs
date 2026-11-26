//! The registry the parser fills in: every documented element, and the indexes over them.
//!
//! Scanning and prerendering write it. Once they are done it is read-only, and it is all a
//! renderer reads; what resolving a cross reference leaves behind is `resolve`'s.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::ir::{Item, ItemId, Items, Kind, RefId, SeeRef};
use crate::resolve::Context;
use crate::settings::Settings;

/// How a cross reference's link text is set: as code, when the reference was written in
/// backticks, or as plain text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefStyle {
    Plain,
    Code,
}

pub struct Doc {
    pub(crate) items: Items,
    /// Fully qualified name -> element, including `@alias` names.
    pub refs: HashMap<String, ItemId>,
    /// Opaque id -> element, for a `@see` list and the LuaLS mixin phrase.
    pub(crate) by_id: HashMap<RefId, ItemId>,
    /// Top-level elements, in the order they were registered.
    pub topsyms: Vec<ItemId>,
    pub(crate) topsym_index: HashMap<String, ItemId>,
    /// Top-level symbol -> its collections, in declaration order. A class or module is
    /// its own first collection, which is what makes enumerating a page uniform.
    pub collections: BTreeMap<String, Vec<ItemId>>,
    /// Every registered element by kind, in registration order.
    pub(crate) by_kind: HashMap<Kind, Vec<ItemId>>,
    pub settings: Settings,
}

impl Doc {
    pub fn new(settings: Settings) -> Self {
        Self {
            items: Items::default(),
            refs: HashMap::new(),
            by_id: HashMap::new(),
            topsyms: Vec::new(),
            topsym_index: HashMap::new(),
            collections: BTreeMap::new(),
            by_kind: HashMap::new(),
            settings,
        }
    }

    pub(crate) fn push(&mut self, item: Item) -> ItemId {
        self.items.push(item)
    }

    pub fn item(&self, id: ItemId) -> &Item {
        self.items.get(id)
    }

    pub(crate) fn item_mut(&mut self, id: ItemId) -> &mut Item {
        self.items.get_mut(id)
    }

    /// Resolving against an element, reported at its declaration: the context the
    /// Python's `ctx.update(ref=...)` sets.
    pub fn context(&self, id: ItemId) -> Context {
        let item = self.item(id);
        Context {
            file: Some(item.file.clone()),
            line: item.line,
            item: Some(id),
        }
    }

    pub fn of_kind(&self, kind: Kind) -> &[ItemId] {
        self.by_kind.get(&kind).map(Vec::as_slice).unwrap_or(&[])
    }

    /// The page an element belongs to, honouring neither `@within` nor `@order`.
    pub fn topref(&self, id: ItemId) -> ItemId {
        let item = self.item(id);
        if item.scopes.is_empty() {
            return id;
        }
        self.topsym_index.get(&item.topsym).copied().unwrap_or(id)
    }

    pub fn topsym_item(&self, name: &str) -> Option<ItemId> {
        self.topsym_index.get(name).copied()
    }

    pub(crate) fn collections_of(&self, topsym: &str) -> &[ItemId] {
        self.collections
            .get(topsym)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub(crate) fn locate(&self, id: ItemId) -> (String, String, Option<u32>) {
        let item = self.item(id);
        (item.name.clone(), item.file.clone(), item.line)
    }

    /// The compact display name of an element: its `@display`, or its symbol with the
    /// page's own name stripped off the front.
    pub fn display_compact(&self, id: ItemId) -> String {
        let item = self.item(id);
        if let Some(display) = &item.flags.display {
            return display.clone();
        }
        match item.symbol.strip_prefix(&item.topsym) {
            Some(rest) => rest.trim_start_matches([':', '.']).to_string(),
            None => item.symbol.clone(),
        }
    }

    /// The element an opaque id names, for a `luadox:` link target or a mixin phrase.
    pub fn item_by_id(&self, id: &RefId) -> Option<ItemId> {
        self.by_id.get(id).copied()
    }

    /// What a `@see` entry that resolved to `found` reaches by id. Two elements can share
    /// an id, and the first registered owns it, so this may be another element than
    /// `found` -- or none, when `found` lost its name to a conflict.
    pub fn see_ref(&self, found: ItemId) -> SeeRef {
        let id = self.item(found).id.clone();
        match self.by_id.get(&id) {
            Some(reached) => SeeRef::Item(*reached),
            None => SeeRef::Unreachable(id),
        }
    }

    /// A class and every ancestor along its first parent, oldest first.
    pub fn hierarchy(&self, id: ItemId) -> Vec<ItemId> {
        let mut chain = vec![id];
        let mut seen: HashSet<ItemId> = HashSet::from([id]);
        while let Some(first) = chain.first().copied() {
            let Some(parent) = self.item(first).flags.inherits.first() else {
                break;
            };
            let Some(sup) = self.refs.get(parent).copied() else {
                break;
            };
            if !seen.insert(sup) {
                break;
            }
            chain.insert(0, sup);
        }
        chain
    }

    /// Every class named in `@inherits`, in order, de-duplicated on the element rather
    /// than the name -- `@alias` means two names can reach the same class.
    pub fn parents(&self, id: ItemId) -> Vec<ItemId> {
        let mut seen: HashSet<ItemId> = HashSet::new();
        let mut out = Vec::new();
        for name in &self.item(id).flags.inherits {
            let Some(parent) = self.refs.get(name).copied() else {
                continue;
            };
            if parent != id && seen.insert(parent) {
                out.push(parent);
            }
        }
        out
    }

    /// The markdown link for an element: a `luadox:<id>` target the renderer resolves.
    pub fn ref_markdown(&self, id: ItemId, text: Option<&str>, style: RefStyle) -> String {
        let tick = match style {
            RefStyle::Code => "`",
            RefStyle::Plain => "",
        };
        let parens = if self.item(id).kind == Kind::Function && text.is_none() {
            "()"
        } else {
            ""
        };
        let label = text.unwrap_or(&self.item(id).name);
        format!("[{tick}{label}{parens}{tick}](luadox:{})", self.item(id).id)
    }
}
