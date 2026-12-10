use std::collections::{BTreeMap, BTreeSet, VecDeque};

use super::model::{BY_USER, SCOPE_PREFIX, Scope, new_id, one_line, today, valid_name};
use crate::configs::KnowledgeSection;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub max_depth: usize,
    pub max_parents: usize,
    pub max_scopes_per_entry: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits::from(&KnowledgeSection::default())
    }
}

impl From<&KnowledgeSection> for Limits {
    fn from(section: &KnowledgeSection) -> Self {
        Limits {
            max_depth: section.max_depth.max(1),
            max_parents: section.max_parents.max(1),
            max_scopes_per_entry: section.max_scopes_per_entry.max(1),
        }
    }
}

const PATH_GUARD: usize = 64;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Graph {
    scopes: BTreeMap<String, Scope>,
}

impl Graph {
    pub fn from_scopes(list: Vec<Scope>) -> (Graph, Vec<String>) {
        let mut problems = Vec::new();
        let mut graph = Graph::default();
        let mut wanted: Vec<(String, Vec<String>)> = Vec::new();

        for mut scope in list {
            wanted.push((scope.id.clone(), std::mem::take(&mut scope.parents)));
            graph.scopes.insert(scope.id.clone(), scope);
        }
        wanted.sort();

        for (id, parents) in wanted {
            for parent in parents {
                if !graph.scopes.contains_key(&parent) {
                    problems.push(format!(
                        "scope {} lists a parent {} that does not exist; ignored",
                        id, parent
                    ));
                } else if parent == id || graph.descendants(&id).contains(&parent) {
                    problems.push(format!(
                        "scope {} has parent {} which would close a cycle; ignored",
                        id, parent
                    ));
                } else if let Some(scope) = graph.scopes.get_mut(&id)
                    && !scope.parents.contains(&parent)
                {
                    scope.parents.push(parent);
                }
            }
        }

        (graph, problems)
    }

    pub fn scopes(&self) -> impl Iterator<Item = &Scope> {
        self.scopes.values()
    }

    pub fn get(&self, id: &str) -> Option<&Scope> {
        self.scopes.get(id)
    }

    pub fn contains(&self, id: &str) -> bool {
        self.scopes.contains_key(id)
    }

    pub fn len(&self) -> usize {
        self.scopes.len()
    }

    pub fn roots(&self) -> Vec<&Scope> {
        let mut roots: Vec<&Scope> = self
            .scopes
            .values()
            .filter(|scope| scope.parents.is_empty())
            .collect();
        roots.sort_by(|a, b| a.name.cmp(&b.name));
        roots
    }

    pub fn children(&self, id: &str) -> Vec<&Scope> {
        let mut found: Vec<&Scope> = self
            .scopes
            .values()
            .filter(|scope| scope.parents.iter().any(|parent| parent == id))
            .collect();
        found.sort_by(|a, b| a.name.cmp(&b.name));
        found
    }

    pub fn ancestors(&self, id: &str) -> Vec<String> {
        let mut order: Vec<String> = Vec::new();
        let mut queue: VecDeque<String> = VecDeque::new();
        queue.push_back(id.to_string());

        while let Some(current) = queue.pop_front() {
            let Some(scope) = self.scopes.get(&current) else {
                continue;
            };
            for parent in &scope.parents {
                if parent != id && !order.contains(parent) {
                    order.push(parent.clone());
                    queue.push_back(parent.clone());
                }
            }
        }
        order
    }

    pub fn ancestry(&self, id: &str) -> Vec<(String, usize)> {
        let mut found: Vec<(String, usize)> = Vec::new();
        if !self.scopes.contains_key(id) {
            return found;
        }
        found.push((id.to_string(), 0));
        let mut queue: VecDeque<(String, usize)> = VecDeque::new();
        queue.push_back((id.to_string(), 0));

        while let Some((current, distance)) = queue.pop_front() {
            let Some(scope) = self.scopes.get(&current) else {
                continue;
            };
            for parent in &scope.parents {
                if !found.iter().any(|(seen, _)| seen == parent) {
                    found.push((parent.clone(), distance + 1));
                    queue.push_back((parent.clone(), distance + 1));
                }
            }
        }
        found
    }

    pub fn descendants(&self, id: &str) -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        let mut queue: VecDeque<String> = VecDeque::new();
        queue.push_back(id.to_string());

        while let Some(current) = queue.pop_front() {
            for child in self.children(&current) {
                if child.id != id && found.insert(child.id.clone()) {
                    queue.push_back(child.id.clone());
                }
            }
        }
        found
    }

    pub fn paths(&self, id: &str) -> Vec<String> {
        self.paths_guarded(id, 0)
    }

    fn paths_guarded(&self, id: &str, level: usize) -> Vec<String> {
        let Some(scope) = self.scopes.get(id) else {
            return Vec::new();
        };
        if scope.parents.is_empty() || level > PATH_GUARD {
            return vec![scope.name.clone()];
        }
        let mut found = Vec::new();
        for parent in &scope.parents {
            for path in self.paths_guarded(parent, level + 1) {
                let joined = format!("{}.{}", path, scope.name);
                if !found.contains(&joined) {
                    found.push(joined);
                }
            }
        }
        found
    }

    pub fn path(&self, id: &str) -> String {
        self.paths(id)
            .into_iter()
            .next()
            .unwrap_or_else(|| id.to_string())
    }

    pub fn depth(&self, id: &str) -> usize {
        self.depth_guarded(id, 0)
    }

    fn depth_guarded(&self, id: &str, level: usize) -> usize {
        let Some(scope) = self.scopes.get(id) else {
            return 0;
        };
        if level > PATH_GUARD {
            return level;
        }
        1 + scope
            .parents
            .iter()
            .map(|parent| self.depth_guarded(parent, level + 1))
            .max()
            .unwrap_or(0)
    }

    pub fn resolve(&self, reference: &str) -> Result<String, String> {
        let reference = reference.trim();
        if self.scopes.contains_key(reference) {
            return Ok(reference.to_string());
        }
        let wanted = reference.to_lowercase();
        if wanted.is_empty() {
            return Err("name a scope".to_string());
        }

        let by_path: Vec<&Scope> = self
            .scopes
            .values()
            .filter(|scope| self.paths(&scope.id).contains(&wanted))
            .collect();
        if let Some(found) = self.single(&wanted, by_path)? {
            return Ok(found);
        }

        let by_alias: Vec<&Scope> = self
            .scopes
            .values()
            .filter(|scope| scope.aliases.contains(&wanted))
            .collect();
        if let Some(found) = self.single(&wanted, by_alias)? {
            return Ok(found);
        }

        let by_name: Vec<&Scope> = self
            .scopes
            .values()
            .filter(|scope| scope.name == wanted)
            .collect();
        if let Some(found) = self.single(&wanted, by_name)? {
            return Ok(found);
        }

        Err(format!(
            "no scope '{}' (/kb tree shows the scopes and their paths)",
            reference
        ))
    }

    fn single(&self, wanted: &str, found: Vec<&Scope>) -> Result<Option<String>, String> {
        match found.as_slice() {
            [] => Ok(None),
            [one] => Ok(Some(one.id.clone())),
            many => Err(format!(
                "'{}' could be {}; use a longer path or the id",
                wanted,
                many.iter()
                    .map(|scope| self.path(&scope.id))
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    }

    pub fn resolve_all(&self, references: &[String]) -> Result<Vec<String>, String> {
        let mut ids: Vec<String> = Vec::new();
        for reference in references {
            let id = self.resolve(reference)?;
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        Ok(ids)
    }

    fn transact<T>(
        &mut self,
        change: impl FnOnce(&mut Graph) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut next = self.clone();
        let result = change(&mut next)?;
        *self = next;
        Ok(result)
    }

    fn all_paths(&self) -> BTreeMap<String, Vec<String>> {
        self.scopes
            .keys()
            .map(|id| (id.clone(), self.paths(id)))
            .collect()
    }

    fn remember_old_paths(&mut self, before: &BTreeMap<String, Vec<String>>) {
        let now = self.all_paths();
        for (id, old) in before {
            let (Some(scope), Some(current)) = (self.scopes.get_mut(id), now.get(id)) else {
                continue;
            };
            for path in old {
                if !current.contains(path) && !scope.aliases.contains(path) {
                    scope.aliases.push(path.clone());
                }
            }
            scope.aliases.retain(|alias| !current.contains(alias));
        }
    }

    fn clash(&self, id: &str) -> Result<(), String> {
        let Some(scope) = self.scopes.get(id) else {
            return Ok(());
        };
        for other in self.scopes.values().filter(|other| other.id != id) {
            let together = (scope.parents.is_empty() && other.parents.is_empty())
                || scope.parents.iter().any(|p| other.parents.contains(p));
            if together && other.name == scope.name {
                return Err(format!(
                    "there is already a scope named '{}' next to it ({}); pick another name",
                    scope.name,
                    self.path(&other.id)
                ));
            }
        }
        Ok(())
    }

    fn check_tree(&self, id: &str, limits: &Limits) -> Result<(), String> {
        let mut inspect = vec![id.to_string()];
        inspect.extend(self.descendants(id));
        for scope_id in inspect {
            let Some(scope) = self.scopes.get(&scope_id) else {
                continue;
            };
            if scope.parents.len() > limits.max_parents {
                return Err(format!(
                    "{} would have {} parents; at most {} are allowed ([knowledge] max_parents)",
                    self.path(&scope_id),
                    scope.parents.len(),
                    limits.max_parents
                ));
            }
            if self.depth(&scope_id) > limits.max_depth {
                return Err(format!(
                    "{} would sit {} levels deep; at most {} are allowed ([knowledge] max_depth)",
                    self.path(&scope_id),
                    self.depth(&scope_id),
                    limits.max_depth
                ));
            }
        }
        Ok(())
    }

    pub fn create(
        &mut self,
        name: &str,
        description: &str,
        parents: &[String],
        limits: &Limits,
    ) -> Result<String, String> {
        self.transact(|next| {
            let name = name.trim().to_lowercase();
            valid_name(&name)?;
            let description = one_line(description);
            if description.is_empty() {
                return Err("a scope needs a one-line description".to_string());
            }
            let parents = next.resolve_all(parents)?;
            let mut id = new_id(SCOPE_PREFIX);
            while next.scopes.contains_key(&id) {
                id = new_id(SCOPE_PREFIX);
            }
            next.scopes.insert(
                id.clone(),
                Scope {
                    id: id.clone(),
                    name,
                    description,
                    parents,
                    aliases: Vec::new(),
                    created: today(),
                    playbook: String::new(),
                    playbook_by: BY_USER.to_string(),
                },
            );
            next.clash(&id)?;
            next.check_tree(&id, limits)?;
            Ok(id)
        })
    }

    pub fn set_playbook(&mut self, id: &str, text: &str, author: &str) -> Result<(), String> {
        let scope = self
            .scopes
            .get_mut(id)
            .ok_or_else(|| format!("no scope {}", id))?;
        scope.playbook = text.trim().to_string();
        scope.playbook_by = author.to_string();
        Ok(())
    }

    pub fn rename(&mut self, id: &str, new_name: &str) -> Result<(), String> {
        self.transact(|next| {
            let name = new_name.trim().to_lowercase();
            valid_name(&name)?;
            let before = next.all_paths();
            let scope = next
                .scopes
                .get_mut(id)
                .ok_or_else(|| format!("no scope {}", id))?;
            scope.name = name;
            next.clash(id)?;
            next.remember_old_paths(&before);
            Ok(())
        })
    }

    pub fn reparent(
        &mut self,
        id: &str,
        parents: &[String],
        limits: &Limits,
    ) -> Result<(), String> {
        self.transact(|next| {
            let parents = next.resolve_all(parents)?;
            let below = next.descendants(id);
            if let Some(bad) = parents
                .iter()
                .find(|parent| parent.as_str() == id || below.contains(*parent))
            {
                return Err(format!(
                    "{} cannot go under {}: that would make a cycle",
                    next.path(id),
                    next.path(bad)
                ));
            }
            let before = next.all_paths();
            next.scopes
                .get_mut(id)
                .ok_or_else(|| format!("no scope {}", id))?
                .parents = parents;
            next.clash(id)?;
            next.check_tree(id, limits)?;
            next.remember_old_paths(&before);
            Ok(())
        })
    }

    pub fn add_parent(&mut self, id: &str, parent: &str, limits: &Limits) -> Result<(), String> {
        let mut parents = self
            .scopes
            .get(id)
            .map(|scope| scope.parents.clone())
            .ok_or_else(|| format!("no scope {}", id))?;
        if !parents.iter().any(|existing| existing == parent) {
            parents.push(parent.to_string());
        }
        self.reparent(id, &parents, limits)
    }

    pub fn insert_between(
        &mut self,
        parent: &str,
        name: &str,
        description: &str,
        children: &[String],
        limits: &Limits,
    ) -> Result<String, String> {
        self.transact(|next| {
            for child in children {
                let under = next
                    .scopes
                    .get(child)
                    .is_some_and(|scope| scope.parents.iter().any(|p| p == parent));
                if !under {
                    return Err(format!(
                        "{} is not a child of {}",
                        next.path(child),
                        next.path(parent)
                    ));
                }
            }
            let before = next.all_paths();
            let id = next.create(name, description, &[parent.to_string()], limits)?;
            for child in children {
                if let Some(scope) = next.scopes.get_mut(child) {
                    scope.parents.retain(|p| p != parent);
                    scope.parents.push(id.clone());
                }
                next.clash(child)?;
            }
            next.check_tree(&id, limits)?;
            next.remember_old_paths(&before);
            Ok(id)
        })
    }

    pub fn merge(&mut self, into: &str, from: &[String], limits: &Limits) -> Result<(), String> {
        self.transact(|next| {
            let below = next.descendants(into);
            let above = next.ancestors(into);
            for gone in from {
                if gone == into {
                    return Err("a scope cannot be merged into itself".to_string());
                }
                if below.contains(gone) || above.contains(gone) {
                    return Err(format!(
                        "{} and {} are on one branch; merge scopes that are not each other's \
                         ancestors",
                        next.path(gone),
                        next.path(into)
                    ));
                }
            }

            let before = next.all_paths();
            let mut absorbed: Vec<String> = Vec::new();
            for gone in from {
                absorbed.extend(before.get(gone).cloned().unwrap_or_default());
                absorbed.push(gone.clone());
                if let Some(scope) = next.scopes.get(gone) {
                    absorbed.extend(scope.aliases.clone());
                }
                let moving: Vec<String> = next
                    .children(gone)
                    .iter()
                    .map(|scope| scope.id.clone())
                    .collect();
                for child in moving {
                    if let Some(scope) = next.scopes.get_mut(&child) {
                        scope.parents.retain(|p| p != gone);
                        if !scope.parents.contains(&into.to_string()) {
                            scope.parents.push(into.to_string());
                        }
                    }
                }
                next.scopes.remove(gone);
            }

            next.check_tree(into, limits)?;
            for child in next.children(into) {
                next.clash(&child.id)?;
            }
            next.remember_old_paths(&before);
            if let Some(scope) = next.scopes.get_mut(into) {
                for path in absorbed {
                    if !scope.aliases.contains(&path) {
                        scope.aliases.push(path);
                    }
                }
            }
            let live = next.paths(into);
            if let Some(scope) = next.scopes.get_mut(into) {
                scope.aliases.retain(|alias| !live.contains(alias));
            }
            Ok(())
        })
    }

    pub fn delete(&mut self, id: &str, limits: &Limits) -> Result<Scope, String> {
        self.transact(|next| {
            let removed = next
                .scopes
                .get(id)
                .cloned()
                .ok_or_else(|| format!("no scope {}", id))?;
            let before = next.all_paths();
            let heirs: Vec<String> = next
                .children(id)
                .iter()
                .map(|scope| scope.id.clone())
                .collect();

            for child in &heirs {
                if let Some(scope) = next.scopes.get_mut(child) {
                    scope.parents.retain(|p| p != id);
                    for parent in &removed.parents {
                        if !scope.parents.contains(parent) {
                            scope.parents.push(parent.clone());
                        }
                    }
                }
            }
            next.scopes.remove(id);

            for child in &heirs {
                next.clash(child)?;
                next.check_tree(child, limits)?;
            }
            next.remember_old_paths(&before);

            if let Some(first) = removed.parents.first()
                && let Some(scope) = next.scopes.get_mut(first)
            {
                let mut old = before.get(id).cloned().unwrap_or_default();
                old.extend(removed.aliases.clone());
                old.push(id.to_string());
                for path in old {
                    if !scope.aliases.contains(&path) {
                        scope.aliases.push(path);
                    }
                }
            }
            let live = next.all_paths();
            for scope in next.scopes.values_mut() {
                if let Some(now) = live.get(&scope.id) {
                    scope.aliases.retain(|alias| !now.contains(alias));
                }
            }
            Ok(removed)
        })
    }

    pub fn check_limits(&self, limits: &Limits) -> Vec<String> {
        let mut problems = Vec::new();
        for scope in self.scopes.values() {
            if scope.parents.len() > limits.max_parents {
                problems.push(format!(
                    "{} has {} parents (limit {})",
                    self.path(&scope.id),
                    scope.parents.len(),
                    limits.max_parents
                ));
            }
            if self.depth(&scope.id) > limits.max_depth {
                problems.push(format!(
                    "{} is {} levels deep (limit {})",
                    self.path(&scope.id),
                    self.depth(&scope.id),
                    limits.max_depth
                ));
            }
        }
        problems
    }

    pub fn clashes(&self) -> Vec<String> {
        let mut problems = Vec::new();
        for scope in self.scopes.values() {
            if let Err(why) = self.clash(&scope.id) {
                problems.push(format!("{}: {}", self.path(&scope.id), why));
            }
        }
        problems
    }
}
