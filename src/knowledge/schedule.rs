use chrono::{Duration, NaiveDate};

use super::library::Library;
use super::model::{Entry, STATE_KIND, today};

pub const SPACING_DAYS: [i64; 6] = [1, 3, 7, 14, 30, 60];
pub const REVIEW_QUERY: &str = "review:due";
pub const REVIEW_JOB: &str = "knowledge review";
pub const REVIEW_SCHEDULE: &str = "every 7d";
pub const REVIEW_SKILL: &str = "searxng_search";
pub const REVIEW_INTERVAL_DAYS: i64 = 90;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub name: String,
    pub task: String,
    pub schedule: String,
}

pub fn reviews_done(body: &str) -> usize {
    body.lines()
        .find_map(|line| {
            let (key, value) = line.split_once(':')?;
            if key.trim().eq_ignore_ascii_case("reviewed") {
                value.trim().parse().ok()
            } else {
                None
            }
        })
        .unwrap_or(0)
}

pub fn gap_days(done: usize) -> i64 {
    SPACING_DAYS[done.min(SPACING_DAYS.len() - 1)]
}

pub fn spaced_plan(library: &Library, reference: &str) -> Result<Plan, String> {
    let id = library.resolve_entry(reference)?;
    let entry = &library.entries[&id];
    if entry.kind != STATE_KIND {
        return Err(format!(
            "{} is a {} entry: spaced repetition runs on a state entry (/kb new <scope> kind=state \
             <title>: reviewed: 0)",
            id, entry.kind
        ));
    }
    let scope = entry
        .scopes
        .iter()
        .find(|scope| library.graph.contains(scope))
        .ok_or_else(|| format!("{} is in no existing scope", id))?;
    let path = library.graph.path(scope);
    let done = reviews_done(&entry.body);
    let gap = gap_days(done);

    Ok(Plan {
        name: format!("spaced repetition: {}", path),
        task: format!(
            "Spaced repetition for the knowledge scope {path}. Its state entry {id} \
             records {done} reviews so far. KnowledgeRead it and the entries around it, tell the \
             user a review is due and start one: a few questions on what they have learned. \
             Change nothing in the knowledge base during this run. After a review done in a live \
             session, set 'reviewed: {next}' in the state entry and schedule the next review in \
             {following} days.",
            path = path,
            id = id,
            done = done,
            next = done + 1,
            following = gap_days(done + 1),
        ),
        schedule: format!("in {}d", gap),
    })
}

pub fn review_plan() -> Plan {
    Plan {
        name: REVIEW_JOB.to_string(),
        task: format!(
            "Re-verify knowledge entries whose review date has passed. KnowledgeSearch with the \
             query \"{}\" lists them. For each one: KnowledgeRead it, check against its sources \
             that it is still right, then KnowledgeUpdate it with the corrected body (or the same \
             body when it still holds), which moves its review date forward. Entries the user \
             wrote cannot be changed by you: list them in your answer. If nothing is due, say so.",
            REVIEW_QUERY
        ),
        schedule: REVIEW_SCHEDULE.to_string(),
    }
}

fn date(text: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d").ok()
}

pub fn is_due(entry: &Entry, on: &str) -> bool {
    if entry.kind == STATE_KIND {
        return false;
    }
    match (entry.review_after.as_deref().and_then(date), date(on)) {
        (Some(review), Some(now)) => review <= now,
        _ => false,
    }
}

pub fn due_reviews<'a>(library: &'a Library, on: &str) -> Vec<&'a Entry> {
    let mut due: Vec<&Entry> = library
        .entries
        .values()
        .filter(|entry| is_due(entry, on))
        .collect();
    due.sort_by(|a, b| {
        a.review_after
            .cmp(&b.review_after)
            .then_with(|| a.id.cmp(&b.id))
    });
    due
}

pub fn pushed_review() -> String {
    let base = date(&today()).unwrap_or_default();
    (base + Duration::days(REVIEW_INTERVAL_DAYS))
        .format("%Y-%m-%d")
        .to_string()
}
