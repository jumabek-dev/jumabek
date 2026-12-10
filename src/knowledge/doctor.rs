use std::collections::BTreeSet;

use chrono::NaiveDate;

use super::library::Library;

const SIMILAR_SCOPE: f64 = 0.6;
const SIMILAR_TITLE: f64 = 0.75;
const SIMILAR_BODY: f64 = 0.8;
const MIN_BODY_WORDS: usize = 4;

fn words(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}

fn overlap(a: &BTreeSet<String>, b: &BTreeSet<String>) -> f64 {
    let union = a.union(b).count();
    if union == 0 {
        return 0.0;
    }
    a.intersection(b).count() as f64 / union as f64
}

fn squashed(name: &str) -> String {
    name.chars().filter(|c| c.is_alphanumeric()).collect()
}

fn similar_scopes(library: &Library) -> Vec<String> {
    let scopes: Vec<_> = library.graph.scopes().collect();
    let profiles: Vec<BTreeSet<String>> = scopes
        .iter()
        .map(|scope| words(&format!("{} {}", scope.name, scope.description)))
        .collect();

    let mut findings = Vec::new();
    for (i, a) in scopes.iter().enumerate() {
        for (j, b) in scopes.iter().enumerate().skip(i + 1) {
            let same_name = squashed(&a.name) == squashed(&b.name);
            if same_name || overlap(&profiles[i], &profiles[j]) >= SIMILAR_SCOPE {
                findings.push(format!(
                    "similar scopes: {} and {} look alike; merge them or tell them apart",
                    library.graph.path(&a.id),
                    library.graph.path(&b.id)
                ));
            }
        }
    }
    findings
}

fn similar_entries(library: &Library) -> Vec<String> {
    let entries: Vec<_> = library.entries.values().collect();
    let titles: Vec<BTreeSet<String>> = entries.iter().map(|e| words(&e.title)).collect();
    let bodies: Vec<BTreeSet<String>> = entries.iter().map(|e| words(&e.body)).collect();

    let mut findings = Vec::new();
    for (i, a) in entries.iter().enumerate() {
        for (j, b) in entries.iter().enumerate().skip(i + 1) {
            let same_title = a.title.to_lowercase() == b.title.to_lowercase()
                || overlap(&titles[i], &titles[j]) >= SIMILAR_TITLE;
            let same_body = bodies[i].len() >= MIN_BODY_WORDS
                && bodies[j].len() >= MIN_BODY_WORDS
                && overlap(&bodies[i], &bodies[j]) >= SIMILAR_BODY;
            if same_title || same_body {
                findings.push(format!(
                    "similar entries: {} ({}) and {} ({}) say much the same; update one and \
                     remove the other",
                    a.id, a.title, b.id, b.title
                ));
            }
        }
    }
    findings
}

fn single_entry_scopes(library: &Library) -> Vec<String> {
    library
        .graph
        .scopes()
        .filter(|scope| library.graph.children(&scope.id).is_empty())
        .filter_map(|scope| {
            let own = library.own(&scope.id);
            match own.as_slice() {
                [only] => Some(format!(
                    "single-entry scope: {} holds only {} ({}); fold it into its parent or add \
                     more",
                    library.graph.path(&scope.id),
                    only.id,
                    only.title
                )),
                _ => None,
            }
        })
        .collect()
}

fn stale(library: &Library, today: &str) -> Vec<String> {
    let mut findings = Vec::new();
    let now = NaiveDate::parse_from_str(today, "%Y-%m-%d").ok();
    for entry in library.entries.values() {
        let Some(due) = &entry.review_after else {
            continue;
        };
        match (NaiveDate::parse_from_str(due, "%Y-%m-%d"), now) {
            (Ok(date), Some(now)) if date < now => findings.push(format!(
                "stale: {} ({}) was due for review on {}",
                entry.id, entry.title, due
            )),
            (Err(_), _) => findings.push(format!(
                "entry {} ({}) has review_after '{}', which is not a date (YYYY-MM-DD)",
                entry.id, entry.title, due
            )),
            _ => {}
        }
    }
    findings
}

fn dangling_excludes(library: &Library) -> Vec<String> {
    let mut findings = Vec::new();
    for entry in library.entries.values() {
        for gone in entry
            .exclude
            .iter()
            .filter(|id| !library.graph.contains(id))
        {
            findings.push(format!(
                "entry {} ({}) excludes scope {} which does not exist",
                entry.id, entry.title, gone
            ));
        }
    }
    findings
}

pub fn tidiness(library: &Library, today: &str) -> Vec<String> {
    let mut findings = similar_scopes(library);
    findings.extend(similar_entries(library));
    findings.extend(single_entry_scopes(library));
    findings.extend(stale(library, today));
    findings.extend(dangling_excludes(library));
    findings
}
