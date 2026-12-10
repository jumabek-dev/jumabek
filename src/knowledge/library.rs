use std::collections::BTreeMap;

use super::graph::{Graph, Limits};
use super::model::{DEFAULT_KIND, ENTRY_PREFIX, Entry, PROVENANCES, new_id, one_line, today};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Library {
    pub graph: Graph,
    pub entries: BTreeMap<String, Entry>,
}

pub struct NewEntry<'a> {
    pub title: &'a str,
    pub kind: &'a str,
    pub body: &'a str,
    pub scopes: &'a [String],
    pub sources: &'a [String],
    pub provenance: &'a str,
}

pub struct Found<'a> {
    pub entry: &'a Entry,
    pub via: String,
}

fn swap_scope(list: &mut Vec<String>, from: &str, to: &[String]) {
    if !list.iter().any(|id| id == from) {
        return;
    }
    list.retain(|id| id != from);
    for id in to {
        if !list.contains(id) {
            list.push(id.clone());
        }
    }
}

impl Library {
    fn transact<T>(
        &mut self,
        change: impl FnOnce(&mut Library) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut next = self.clone();
        let result = change(&mut next)?;
        *self = next;
        Ok(result)
    }

    pub fn resolve_entry(&self, reference: &str) -> Result<String, String> {
        let wanted = reference.trim();
        if wanted.is_empty() {
            return Err("name an entry: its id or its title".to_string());
        }
        if self.entries.contains_key(wanted) {
            return Ok(wanted.to_string());
        }

        let lowered = wanted.to_lowercase();
        let pick = |found: Vec<&Entry>| -> Result<Option<String>, String> {
            match found.as_slice() {
                [] => Ok(None),
                [one] => Ok(Some(one.id.clone())),
                many => Err(format!(
                    "'{}' matches {}; use the id",
                    wanted,
                    many.iter()
                        .map(|entry| format!("{} ({})", entry.id, entry.title))
                        .collect::<Vec<_>>()
                        .join(", ")
                )),
            }
        };

        let by_title: Vec<&Entry> = self
            .entries
            .values()
            .filter(|entry| entry.title.to_lowercase() == lowered)
            .collect();
        if let Some(id) = pick(by_title)? {
            return Ok(id);
        }
        let by_prefix: Vec<&Entry> = self
            .entries
            .values()
            .filter(|entry| entry.id.starts_with(wanted))
            .collect();
        if let Some(id) = pick(by_prefix)? {
            return Ok(id);
        }
        Err(format!("no entry '{}' (/kb list shows them)", wanted))
    }

    pub fn check_entry_scopes(
        &self,
        references: &[String],
        limits: &Limits,
    ) -> Result<Vec<String>, String> {
        let ids = self.graph.resolve_all(references)?;
        if ids.is_empty() {
            return Err(
                "an entry needs at least one scope; /kb tree shows what exists".to_string(),
            );
        }
        if ids.len() > limits.max_scopes_per_entry {
            return Err(format!(
                "an entry can be in at most {} scopes ([knowledge] max_scopes_per_entry), not {}",
                limits.max_scopes_per_entry,
                ids.len()
            ));
        }
        Ok(ids)
    }

    pub fn add_entry(&mut self, new: &NewEntry, limits: &Limits) -> Result<String, String> {
        let title = one_line(new.title);
        if title.is_empty() {
            return Err("an entry needs a title".to_string());
        }
        if !PROVENANCES.contains(&new.provenance) {
            return Err(format!(
                "provenance must be one of {}",
                PROVENANCES.join(", ")
            ));
        }
        let scopes = self.check_entry_scopes(new.scopes, limits)?;
        let kind = one_line(new.kind).to_lowercase();
        let mut id = new_id(ENTRY_PREFIX);
        while self.entries.contains_key(&id) {
            id = new_id(ENTRY_PREFIX);
        }
        self.entries.insert(
            id.clone(),
            Entry {
                id: id.clone(),
                kind: if kind.is_empty() {
                    DEFAULT_KIND.to_string()
                } else {
                    kind
                },
                title,
                scopes,
                exclude: Vec::new(),
                sources: new.sources.to_vec(),
                provenance: new.provenance.to_string(),
                verified_at: None,
                review_after: None,
                created: today(),
                updated: today(),
                body: new.body.trim().to_string(),
            },
        );
        Ok(id)
    }

    pub fn edit_entry(
        &mut self,
        reference: &str,
        change: impl FnOnce(&mut Entry) -> Result<(), String>,
    ) -> Result<String, String> {
        let id = self.resolve_entry(reference)?;
        let entry = self
            .entries
            .get_mut(&id)
            .ok_or_else(|| format!("no entry {}", id))?;
        let mut edited = entry.clone();
        change(&mut edited)?;
        edited.updated = today();
        *entry = edited;
        Ok(id)
    }

    pub fn set_entry_scopes(
        &mut self,
        reference: &str,
        scopes: &[String],
        limits: &Limits,
    ) -> Result<String, String> {
        let ids = self.check_entry_scopes(scopes, limits)?;
        self.edit_entry(reference, |entry| {
            entry.scopes = ids;
            Ok(())
        })
    }

    pub fn link_entry(
        &mut self,
        reference: &str,
        scope: &str,
        limits: &Limits,
    ) -> Result<String, String> {
        let id = self.resolve_entry(reference)?;
        let mut scopes = self.entries[&id].scopes.clone();
        scopes.push(self.graph.resolve(scope)?);
        let ids = self.check_entry_scopes(&scopes, limits)?;
        self.edit_entry(&id, |entry| {
            entry.scopes = ids;
            Ok(())
        })
    }

    pub fn unlink_entry(&mut self, reference: &str, scope: &str) -> Result<String, String> {
        let gone = self.graph.resolve(scope)?;
        self.edit_entry(reference, |entry| {
            if !entry.scopes.contains(&gone) {
                return Err("the entry is not in that scope".to_string());
            }
            if entry.scopes.len() == 1 {
                return Err(
                    "an entry needs at least one scope: /kb move it somewhere else instead"
                        .to_string(),
                );
            }
            entry.scopes.retain(|id| *id != gone);
            Ok(())
        })
    }

    pub fn remove_entry(&mut self, reference: &str) -> Result<Entry, String> {
        let id = self.resolve_entry(reference)?;
        self.entries
            .remove(&id)
            .ok_or_else(|| format!("no entry {}", id))
    }

    pub fn insert_between(
        &mut self,
        parent: &str,
        name: &str,
        description: &str,
        children: &[String],
        entries: &[String],
        limits: &Limits,
    ) -> Result<String, String> {
        self.transact(|next| {
            let parent = next.graph.resolve(parent)?;
            let children = next.graph.resolve_all(children)?;
            let mut moving = Vec::new();
            for reference in entries {
                let id = next.resolve_entry(reference)?;
                if !next.entries[&id].scopes.contains(&parent) {
                    return Err(format!(
                        "entry {} is not in {}, so it cannot move down from it",
                        id,
                        next.graph.path(&parent)
                    ));
                }
                moving.push(id);
            }
            if children.is_empty() && moving.is_empty() {
                return Err(
                    "insert-between needs children or entries to move beneath the new scope"
                        .to_string(),
                );
            }

            let created =
                next.graph
                    .insert_between(&parent, name, description, &children, limits)?;
            for id in moving {
                if let Some(entry) = next.entries.get_mut(&id) {
                    swap_scope(&mut entry.scopes, &parent, std::slice::from_ref(&created));
                    entry.updated = today();
                }
            }
            Ok(created)
        })
    }

    pub fn merge_scopes(
        &mut self,
        into: &str,
        from: &[String],
        limits: &Limits,
    ) -> Result<(), String> {
        self.transact(|next| {
            let into = next.graph.resolve(into)?;
            let from = next.graph.resolve_all(from)?;
            if from.is_empty() {
                return Err("name the scopes to merge into it".to_string());
            }
            next.graph.merge(&into, &from, limits)?;
            for entry in next.entries.values_mut() {
                let touched = from
                    .iter()
                    .any(|gone| entry.scopes.contains(gone) || entry.exclude.contains(gone));
                for gone in &from {
                    swap_scope(&mut entry.scopes, gone, std::slice::from_ref(&into));
                    swap_scope(&mut entry.exclude, gone, std::slice::from_ref(&into));
                }
                if touched {
                    entry.updated = today();
                }
            }
            Ok(())
        })
    }

    pub fn delete_scope(&mut self, scope: &str, limits: &Limits) -> Result<Vec<String>, String> {
        self.transact(|next| {
            let id = next.graph.resolve(scope)?;
            let parents = next
                .graph
                .get(&id)
                .map(|found| found.parents.clone())
                .unwrap_or_default();
            let path = next.graph.path(&id);
            next.graph.delete(&id, limits)?;

            let mut moved = Vec::new();
            for entry in next.entries.values_mut() {
                if entry.scopes.contains(&id) {
                    swap_scope(&mut entry.scopes, &id, &parents);
                    if entry.scopes.is_empty() {
                        return Err(format!(
                            "entry {} is only in {}, which has no parent to take it; /kb move \
                             it somewhere first",
                            entry.id, path
                        ));
                    }
                    if entry.scopes.len() > limits.max_scopes_per_entry {
                        return Err(format!(
                            "entry {} would end up in {} scopes (limit {}); /kb move it first",
                            entry.id,
                            entry.scopes.len(),
                            limits.max_scopes_per_entry
                        ));
                    }
                    entry.updated = today();
                    moved.push(entry.id.clone());
                }
                entry.exclude.retain(|excluded| *excluded != id);
            }
            Ok(moved)
        })
    }

    pub fn own(&self, scope: &str) -> Vec<&Entry> {
        let mut found: Vec<&Entry> = self
            .entries
            .values()
            .filter(|entry| entry.scopes.iter().any(|id| id == scope))
            .collect();
        found.sort_by(|a, b| a.title.cmp(&b.title));
        found
    }

    pub fn inherited(&self, scope: &str) -> Vec<Found<'_>> {
        let mut chain = vec![scope.to_string()];
        chain.extend(self.graph.ancestors(scope));

        let mut found: Vec<Found> = self
            .entries
            .values()
            .filter(|entry| !entry.exclude.iter().any(|id| chain.contains(id)))
            .filter_map(|entry| {
                chain
                    .iter()
                    .find(|id| entry.scopes.contains(id))
                    .map(|via| Found {
                        entry,
                        via: via.clone(),
                    })
            })
            .collect();
        found.sort_by(|a, b| a.entry.title.cmp(&b.entry.title));
        found
    }

    pub fn exclude_entry(&mut self, reference: &str, scope: &str) -> Result<String, String> {
        let hidden = self.graph.resolve(scope)?;
        self.edit_entry(reference, |entry| {
            if entry.exclude.contains(&hidden) {
                return Err("the entry is already excluded there".to_string());
            }
            entry.exclude.push(hidden);
            Ok(())
        })
    }

    pub fn include_entry(&mut self, reference: &str, scope: &str) -> Result<String, String> {
        let shown = self.graph.resolve(scope)?;
        self.edit_entry(reference, |entry| {
            if !entry.exclude.contains(&shown) {
                return Err("the entry is not excluded there".to_string());
            }
            entry.exclude.retain(|id| *id != shown);
            Ok(())
        })
    }

    pub fn lint(&self, limits: &Limits) -> Vec<String> {
        self.lint_on(limits, &today())
    }

    pub fn lint_on(&self, limits: &Limits, today: &str) -> Vec<String> {
        let mut findings = self.graph.check_limits(limits);
        findings.extend(self.graph.clashes());

        for entry in self.entries.values() {
            let known: Vec<&String> = entry
                .scopes
                .iter()
                .filter(|id| self.graph.contains(id))
                .collect();
            for missing in entry.scopes.iter().filter(|id| !self.graph.contains(id)) {
                findings.push(format!(
                    "entry {} ({}) points at scope {} which does not exist",
                    entry.id, entry.title, missing
                ));
            }
            if known.is_empty() {
                findings.push(format!(
                    "orphan: entry {} ({}) is in no existing scope",
                    entry.id, entry.title
                ));
            }
            if entry.scopes.len() > limits.max_scopes_per_entry {
                findings.push(format!(
                    "entry {} ({}) is in {} scopes (limit {})",
                    entry.id,
                    entry.title,
                    entry.scopes.len(),
                    limits.max_scopes_per_entry
                ));
            }
        }

        for scope in self.graph.scopes() {
            if self.own(&scope.id).is_empty() && self.graph.children(&scope.id).is_empty() {
                findings.push(format!(
                    "empty scope: {} has no entries and no children",
                    self.graph.path(&scope.id)
                ));
            }
        }
        findings.extend(super::doctor::tidiness(self, today));
        findings
    }
}
