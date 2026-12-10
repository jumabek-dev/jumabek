use std::collections::BTreeSet;

use super::actions::live_scope;
use super::library::Library;
use super::model::{Scope, today};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeLine {
    pub id: String,
    pub name: String,
    pub path: String,
    pub description: String,
    pub depth: usize,
    pub own: usize,
    pub inherited: usize,
    pub also: Option<String>,
    pub attached: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryLine {
    pub id: String,
    pub title: String,
    pub kind: String,
    pub provenance: String,
    pub from: String,
    pub due: bool,
}

fn walk(
    library: &Library,
    scope: &Scope,
    depth: usize,
    taken: &BTreeSet<String>,
    shown: &mut BTreeSet<String>,
    lines: &mut Vec<ScopeLine>,
) {
    let own = library.own(&scope.id).len();
    let inherited = library.inherited(&scope.id).len().saturating_sub(own);
    let again = !shown.insert(scope.id.clone());
    lines.push(ScopeLine {
        id: scope.id.clone(),
        name: scope.name.clone(),
        path: library.graph.path(&scope.id),
        description: scope.description.clone(),
        depth,
        own,
        inherited,
        also: again.then(|| library.graph.path(&scope.id)),
        attached: taken.contains(&scope.id),
    });
    if again {
        return;
    }
    for child in library.graph.children(&scope.id) {
        walk(library, child, depth + 1, taken, shown, lines);
    }
}

pub fn scope_lines(library: &Library, attached: &[String]) -> Vec<ScopeLine> {
    let taken: BTreeSet<String> = attached
        .iter()
        .filter_map(|id| live_scope(library, id))
        .collect();
    let mut shown = BTreeSet::new();
    let mut lines = Vec::new();
    for root in library.graph.roots() {
        walk(library, root, 0, &taken, &mut shown, &mut lines);
    }
    lines
}

pub fn entry_lines(library: &Library, reference: &str) -> Result<Vec<EntryLine>, String> {
    let id = library.graph.resolve(reference)?;
    let today = today();
    Ok(library
        .inherited(&id)
        .into_iter()
        .map(|hit| EntryLine {
            id: hit.entry.id.clone(),
            title: hit.entry.title.clone(),
            kind: hit.entry.kind.clone(),
            provenance: hit.entry.provenance.clone(),
            from: if hit.via == id {
                String::new()
            } else {
                library.graph.path(&hit.via)
            },
            due: hit
                .entry
                .review_after
                .as_deref()
                .is_some_and(|date| date <= today.as_str()),
        })
        .collect())
}
