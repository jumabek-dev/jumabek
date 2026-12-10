use std::collections::{BTreeMap, BTreeSet};

use super::graph::Limits;
use super::library::Library;
use super::model::one_line;
use super::store::fnv;

pub const MIN_EVIDENCE: usize = 3;
const SHOWN_ENTRIES: usize = 8;
const TREE_GUARD: usize = 12;

pub type Row = (String, String, String, usize);

type Group = (String, Vec<String>);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Between {
        parent: String,
        name: String,
        description: String,
        children: Vec<String>,
        entries: Vec<String>,
    },
    Down {
        entry: String,
        from: String,
        to: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub id: String,
    pub change: Change,
    pub why: String,
}

#[derive(Debug, Default)]
pub struct Applied {
    pub done: Vec<String>,
    pub skipped: Vec<String>,
}

fn suggestion_id(change: &Change) -> String {
    let key = match change {
        Change::Between {
            parent,
            children,
            entries,
            ..
        } => format!(
            "between|{}|{}|{}",
            parent,
            children.join(","),
            entries.join(",")
        ),
        Change::Down { entry, from, to } => format!("down|{}|{}|{}", entry, from, to),
    };
    format!("r_{}", &fnv(&key)[..8])
}

fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{} {}", count, if count == 1 { one } else { many })
}

struct Verdict {
    fits: Vec<String>,
    misfits: Vec<String>,
    evidence: usize,
}

fn judge(library: &Library, rows: &[&Row], parent: &str) -> Verdict {
    let mut verdict = Verdict {
        fits: Vec::new(),
        misfits: Vec::new(),
        evidence: 0,
    };
    for kid in library.graph.children(parent) {
        let mut below = library.graph.descendants(&kid.id);
        below.insert(kid.id.clone());
        let mut helped = 0;
        let mut bad = 0;
        for (_, scope, outcome, count) in rows {
            if below.contains(scope) {
                if outcome == "helped" {
                    helped += count;
                } else {
                    bad += count;
                }
            }
        }
        verdict.evidence += helped + bad;
        if helped > bad {
            verdict.fits.push(kid.id.clone());
        } else if bad > helped {
            verdict.misfits.push(kid.id.clone());
        }
    }
    verdict
}

fn paths(library: &Library, ids: &[String]) -> String {
    ids.iter()
        .map(|id| library.graph.path(id))
        .collect::<Vec<_>>()
        .join(", ")
}

fn names(library: &Library, ids: &[String]) -> Vec<String> {
    ids.iter()
        .filter_map(|id| library.graph.get(id).map(|scope| scope.name.clone()))
        .collect()
}

pub fn suggest(library: &Library, usage: &[Row], limits: &Limits) -> Vec<Suggestion> {
    let mut by_entry: BTreeMap<&str, Vec<&Row>> = BTreeMap::new();
    for row in usage {
        by_entry.entry(row.0.as_str()).or_default().push(row);
    }

    let mut groups: BTreeMap<Group, Vec<(String, String)>> = BTreeMap::new();
    let mut found: Vec<Suggestion> = Vec::new();

    for (id, rows) in by_entry {
        let Some(entry) = library.entries.get(id) else {
            continue;
        };
        for parent in &entry.scopes {
            if !library.graph.contains(parent) || library.graph.children(parent).len() < 2 {
                continue;
            }
            let verdict = judge(library, &rows, parent);
            let settled = verdict
                .misfits
                .iter()
                .all(|kid| entry.exclude.contains(kid));
            if verdict.evidence < MIN_EVIDENCE
                || verdict.fits.is_empty()
                || verdict.misfits.is_empty()
                || settled
            {
                continue;
            }
            let why = format!(
                "'{}' helped in {} but did not fit in {}",
                one_line(&entry.title),
                paths(library, &verdict.fits),
                paths(library, &verdict.misfits)
            );
            if let [only] = verdict.fits.as_slice() {
                let change = Change::Down {
                    entry: entry.id.clone(),
                    from: parent.clone(),
                    to: only.clone(),
                };
                found.push(Suggestion {
                    id: suggestion_id(&change),
                    change,
                    why,
                });
            } else {
                groups
                    .entry((parent.clone(), verdict.fits.clone()))
                    .or_default()
                    .push((entry.id.clone(), why));
            }
        }
    }

    for ((parent, fits), members) in groups {
        let wanted = names(library, &fits);
        let change = Change::Between {
            parent: parent.clone(),
            name: wanted.join("-"),
            description: format!("what suits {} alike", wanted.join(" and ")),
            children: fits,
            entries: members.iter().map(|(id, _)| id.clone()).collect(),
        };
        found.push(Suggestion {
            id: suggestion_id(&change),
            change,
            why: members
                .iter()
                .map(|(_, why)| why.clone())
                .collect::<Vec<_>>()
                .join("; "),
        });
    }

    found.sort_by(|a, b| a.id.cmp(&b.id));
    found
        .into_iter()
        .filter(|suggestion| {
            let mut trial = library.clone();
            apply_one(&mut trial, suggestion, limits).is_ok()
        })
        .collect()
}

pub fn select(all: &[Suggestion], ids: &[String]) -> Result<Vec<Suggestion>, String> {
    if ids.is_empty() {
        return Ok(all.to_vec());
    }
    let mut chosen: Vec<Suggestion> = Vec::new();
    for wanted in ids {
        let wanted = wanted.trim();
        let found = all
            .iter()
            .find(|suggestion| suggestion.id == wanted)
            .or_else(|| {
                let starts: Vec<&Suggestion> = all
                    .iter()
                    .filter(|suggestion| !wanted.is_empty() && suggestion.id.starts_with(wanted))
                    .collect();
                match starts.as_slice() {
                    [one] => Some(*one),
                    _ => None,
                }
            })
            .ok_or_else(|| {
                format!(
                    "no suggestion '{}': the current ones are {}",
                    wanted,
                    if all.is_empty() {
                        "none".to_string()
                    } else {
                        all.iter()
                            .map(|suggestion| suggestion.id.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    }
                )
            })?;
        if !chosen.iter().any(|have| have.id == found.id) {
            chosen.push(found.clone());
        }
    }
    Ok(chosen)
}

fn apply_one(
    library: &mut Library,
    suggestion: &Suggestion,
    limits: &Limits,
) -> Result<String, String> {
    match &suggestion.change {
        Change::Between {
            parent,
            name,
            description,
            children,
            entries,
        } => {
            let id =
                library.insert_between(parent, name, description, children, entries, limits)?;
            Ok(format!(
                "inserted {} holding {} and {}",
                library.graph.path(&id),
                plural(children.len(), "child", "children"),
                plural(entries.len(), "entry", "entries")
            ))
        }
        Change::Down { entry, from, to } => {
            let current = library
                .entries
                .get(entry)
                .map(|found| found.scopes.clone())
                .ok_or_else(|| format!("no entry {}", entry))?;
            if !current.contains(from) {
                return Err(format!(
                    "entry {} is no longer in {}",
                    entry,
                    library.graph.path(from)
                ));
            }
            let mut scopes: Vec<String> = current.into_iter().filter(|id| id != from).collect();
            if !scopes.contains(to) {
                scopes.push(to.clone());
            }
            library.set_entry_scopes(entry, &scopes, limits)?;
            Ok(format!(
                "moved {} from {} down to {}",
                entry,
                library.graph.path(from),
                library.graph.path(to)
            ))
        }
    }
}

pub fn user_entries_unchanged(before: &Library, after: &Library) -> Result<(), String> {
    for entry in before.entries.values().filter(|e| e.provenance == "user") {
        if after.entries.get(&entry.id) != Some(entry) {
            return Err(format!(
                "'{}' ({}) was written by the user, and this would move or change it; the agent \
                 never does that: propose it to the user, who can do it with /kb",
                one_line(&entry.title),
                entry.id
            ));
        }
    }
    let seen = |library: &Library, scope: &str| -> BTreeSet<String> {
        library
            .inherited(scope)
            .into_iter()
            .filter(|hit| hit.entry.provenance == "user")
            .map(|hit| hit.entry.id.clone())
            .collect()
    };
    for scope in before.graph.scopes() {
        if after.graph.contains(&scope.id) && seen(before, &scope.id) != seen(after, &scope.id) {
            return Err(format!(
                "this would change which entries written by the user {} shows; the agent never does \
                 that: propose it to the user, who can do it with /kb",
                before.graph.path(&scope.id)
            ));
        }
    }
    Ok(())
}

pub fn apply_batch(
    library: &mut Library,
    list: &[Suggestion],
    limits: &Limits,
    spare_users_entries: bool,
) -> Result<Applied, String> {
    let mut report = Applied::default();
    for suggestion in list {
        let mut trial = library.clone();
        let outcome = apply_one(&mut trial, suggestion, limits).and_then(|done| {
            if spare_users_entries {
                user_entries_unchanged(library, &trial)?;
            }
            Ok(done)
        });
        match outcome {
            Ok(done) => {
                *library = trial;
                report.done.push(format!("{}: {}", suggestion.id, done));
            }
            Err(why) => report
                .skipped
                .push(format!("{}: left alone: {}", suggestion.id, why)),
        }
    }
    if report.done.is_empty() {
        return Err(format!("nothing was applied. {}", report.skipped.join(" ")));
    }
    Ok(report)
}

fn tree_lines(library: &Library, id: &str, depth: usize, root: bool, out: &mut Vec<String>) {
    let Some(scope) = library.graph.get(id) else {
        return;
    };
    let indent = "  ".repeat(depth);
    out.push(format!(
        "{}{}",
        indent,
        if root {
            library.graph.path(id)
        } else {
            scope.name.clone()
        }
    ));
    let own = library.own(id);
    for entry in own.iter().take(SHOWN_ENTRIES) {
        out.push(format!("{}  · {}", indent, one_line(&entry.title)));
    }
    if own.len() > SHOWN_ENTRIES {
        out.push(format!(
            "{}  · ... {} more",
            indent,
            own.len() - SHOWN_ENTRIES
        ));
    }
    if depth < TREE_GUARD {
        for child in library.graph.children(id) {
            tree_lines(library, &child.id, depth + 1, false, out);
        }
    }
}

fn diff(before: &[String], after: &[String]) -> Vec<String> {
    let (n, m) = (before.len(), after.len());
    let mut table = vec![vec![0usize; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            table[i][j] = if before[i] == after[j] {
                table[i + 1][j + 1] + 1
            } else {
                table[i + 1][j].max(table[i][j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut out = Vec::new();
    while i < n && j < m {
        if before[i] == after[j] {
            out.push(format!("  {}", before[i]));
            i += 1;
            j += 1;
        } else if table[i + 1][j] >= table[i][j + 1] {
            out.push(format!("- {}", before[i]));
            i += 1;
        } else {
            out.push(format!("+ {}", after[j]));
            j += 1;
        }
    }
    out.extend(before[i..].iter().map(|line| format!("- {}", line)));
    out.extend(after[j..].iter().map(|line| format!("+ {}", line)));
    out
}

pub fn render(library: &Library, list: &[Suggestion], limits: &Limits) -> Vec<String> {
    let mut lines = Vec::new();
    for suggestion in list {
        let (parent, summary, moved) = match &suggestion.change {
            Change::Between {
                parent,
                name,
                children,
                entries,
                ..
            } => (
                parent,
                format!(
                    "insert {}.{} between {} and {}",
                    library.graph.path(parent),
                    name,
                    library.graph.path(parent),
                    paths(library, children)
                ),
                entries
                    .iter()
                    .filter_map(|id| library.entries.get(id))
                    .map(|entry| {
                        format!(
                            "moves '{}' ({}): {} -> {}.{}",
                            one_line(&entry.title),
                            entry.id,
                            library.graph.path(parent),
                            library.graph.path(parent),
                            name
                        )
                    })
                    .collect::<Vec<_>>(),
            ),
            Change::Down { entry, from, to } => (
                from,
                format!(
                    "move the entry down from {} to {}",
                    library.graph.path(from),
                    library.graph.path(to)
                ),
                library
                    .entries
                    .get(entry)
                    .map(|found| {
                        vec![format!(
                            "moves '{}' ({}): {} -> {}",
                            one_line(&found.title),
                            found.id,
                            library.graph.path(from),
                            library.graph.path(to)
                        )]
                    })
                    .unwrap_or_default(),
            ),
        };

        lines.push(format!("{}  {}", suggestion.id, summary));
        lines.push(format!("  why: {}", suggestion.why));

        let mut trial = library.clone();
        if apply_one(&mut trial, suggestion, limits).is_ok() {
            let mut old = Vec::new();
            let mut new = Vec::new();
            tree_lines(library, parent, 0, true, &mut old);
            tree_lines(&trial, parent, 0, true, &mut new);
            lines.extend(diff(&old, &new).into_iter().map(|l| format!("    {}", l)));
        }
        lines.extend(moved.into_iter().map(|line| format!("  {}", line)));
    }
    lines
}
