use std::collections::BTreeSet;

use super::actions;
use super::library::{Library, NewEntry};
use super::model::{BY_USER, DEFAULT_KIND, Entry, STATE_KIND, Scope, today};
use super::vectors::Semantic;
use super::{Kb, Settings, export, playbook, schedule, suggest};

type Lines = Result<Vec<String>, String>;

fn usage() -> Vec<String> {
    [
        "/kb                                  what the knowledge base holds",
        "/kb list [scope]                     entries, or what a scope sees (its own and inherited)",
        "/kb show <entry>                     one entry in full",
        "/kb search <words>                   look through the entries (by words, and by meaning when the embedding model is installed)",
        "/kb new <scope[,scope]> [kind=<k>] [source=<url>] <title>[: body]",
        "/kb edit <entry> title|body|kind|source|review <text>   (review: YYYY-MM-DD or none)",
        "/kb exclude <entry> <scope>          hide the entry in that scope and below, nowhere else",
        "/kb include <entry> <scope>          show it there again",
        "/kb usage <entry>                    how often it helped, did not fit or was rejected",
        "/kb rm <entry>                       soft delete: moves it to the trash",
        "/kb restore <entry> [scope[,scope]]  bring one back from the trash",
        "/kb trash                            what is in the trash",
        "/kb move <entry> <scope[,scope]>     put the entry in exactly these scopes",
        "/kb link <entry> <scope>             also put the entry in this scope",
        "/kb unlink <entry> <scope>           take it out of one scope",
        "/kb scope new <name> [under <p[,p]>]: <description>",
        "/kb scope show|rm <scope>",
        "/kb scope rename <scope> <name>",
        "/kb scope parent <scope> <p[,p]|none>   replace the parents",
        "/kb scope link <scope> <parent>         add a parent",
        "/kb scope between <parent> <name> [children=a,b] [entries=e1,e2]: <description>",
        "/kb scope merge <into> <scope[,scope]>",
        "/kb playbook show <scope>            the playbook a scope works by: its own and inherited, the nearest wins",
        "/kb playbook set <scope>: <text>     replace a scope's playbook (\\n makes a new line)",
        "/kb playbook clear <scope>           empty it",
        "/kb state [scope]                    your private state entries (kind=state: progress, program, status); never exported",
        "/kb remind <state entry>             a background job for the next spaced-repetition review of a state entry",
        "/kb review [schedule]                entries whose review date passed; schedule makes the weekly re-check job",
        "/kb export [file]                    the knowledge as markdown, playbooks included, state left out",
        "/kb attach <scope>                   put the scope's table of contents in front of the model",
        "/kb detach <scope>                   take it away again",
        "/kb attached                         what this conversation has attached",
        "/kb tree [scope]                     the scopes, or one scope with what it inherits",
        "/kb match <task>                     scopes that fit a task, best first; attaches nothing",
        "/kb accept [scope]                   attach the scopes just suggested (Ctrl-Y in the cockpit), or one of them",
        "/kb open [scope]                     the scope tree and its entries, a cockpit view (F7)",
        "/kb refactor [apply [id,id]]         suggestions from how entries were used, with a diff; apply them",
        "/kb undo [force]                     restore the files as they were before the last taxonomy change; refused if files changed since, force overrides",
        "/kb snapshots                        what /kb undo can go back to (the last 20 are kept)",
        "/kb doctor                           broken files and tangled knowledge",
        "/kb reindex                          rebuild the index from the files",
    ]
    .iter()
    .map(|line| line.to_string())
    .collect()
}

pub fn command_result(args: &str) -> Lines {
    execute(&Settings::locate()?, args)
}

#[cfg(test)]
pub fn run(settings: &Settings, args: &str) -> Vec<String> {
    outcome_lines(execute(settings, args))
}

pub fn execute(settings: &Settings, args: &str) -> Lines {
    execute_logged(settings, args).0
}

pub fn execute_logged(settings: &Settings, args: &str) -> (Lines, Vec<String>) {
    execute_with(settings, args, None)
}

pub fn execute_with(
    settings: &Settings,
    args: &str,
    semantic: Option<Semantic>,
) -> (Lines, Vec<String>) {
    match Kb::open(settings) {
        Ok(mut kb) => {
            kb.with_semantic(semantic);
            let outcome = dispatch(&mut kb, args);
            (outcome, kb.take_journal())
        }
        Err(why) => (Err(why), Vec::new()),
    }
}

pub fn lines_of(outcome: Lines) -> Vec<String> {
    outcome_lines(outcome)
}

fn outcome_lines(outcome: Lines) -> Vec<String> {
    outcome.unwrap_or_else(|why| vec![why])
}

fn unquote(text: &str) -> &str {
    let text = text.trim();
    text.strip_prefix('"')
        .and_then(|inner| inner.strip_suffix('"'))
        .unwrap_or(text)
}

fn split_ref(rest: &str, tail_words: usize, resolves: impl Fn(&str) -> bool) -> (String, &str) {
    let rest = rest.trim();
    if let Some(inner) = rest.strip_prefix('"')
        && let Some(end) = inner.find('"')
    {
        return (inner[..end].to_string(), inner[end + 1..].trim());
    }

    let mut ends = Vec::new();
    let mut inside = false;
    for (index, c) in rest.char_indices() {
        if c.is_whitespace() {
            if inside {
                ends.push(index);
                inside = false;
            }
        } else {
            inside = true;
        }
    }
    if inside {
        ends.push(rest.len());
    }

    let longest = ends.len().saturating_sub(tail_words).max(1);
    for count in (1..=longest.min(ends.len())).rev() {
        let end = ends[count - 1];
        if resolves(&rest[..end]) {
            return (rest[..end].to_string(), rest[end..].trim());
        }
    }
    let (word, after) = split_word(rest);
    (word.to_string(), after)
}

fn entry_ref<'a>(kb: &Kb, rest: &'a str, tail_words: usize) -> (String, &'a str) {
    split_ref(rest, tail_words, |candidate| {
        kb.library().resolve_entry(candidate).is_ok()
    })
}

fn split_word(text: &str) -> (&str, &str) {
    let text = text.trim();
    match text.split_once(char::is_whitespace) {
        Some((word, rest)) => (word, rest.trim()),
        None => (text, ""),
    }
}

fn csv(text: &str) -> Vec<String> {
    text.split(',')
        .map(|item| item.trim().to_string())
        .filter(|item| !item.is_empty())
        .collect()
}

fn options(text: &str) -> (Vec<(String, String)>, &str) {
    let mut found = Vec::new();
    let mut rest = text.trim();
    loop {
        let (word, after) = split_word(rest);
        match word.split_once('=') {
            Some((key, value)) if !key.is_empty() && key.chars().all(|c| c.is_alphabetic()) => {
                found.push((key.to_lowercase(), value.to_string()));
                rest = after;
            }
            _ => return (found, rest),
        }
    }
}

fn dispatch(kb: &mut Kb, args: &str) -> Lines {
    let (word, rest) = split_word(args);
    match word {
        "" => summary(kb),
        "list" | "ls" => list(kb, rest),
        "show" => show(kb, rest),
        "search" => search(kb, rest),
        "new" | "add" => new_entry(kb, rest),
        "edit" => edit(kb, rest),
        "exclude" => exclude(kb, rest),
        "include" => include(kb, rest),
        "usage" => usage_of(kb, rest),
        "rm" | "delete" => remove(kb, rest),
        "restore" => restore(kb, rest),
        "trash" => trash(kb),
        "move" => move_entry(kb, rest),
        "link" => link(kb, rest),
        "unlink" => unlink(kb, rest),
        "scope" => scope(kb, rest),
        "tree" => tree(kb, rest),
        "match" => matching(kb, rest, &[]),
        "open" => Err(
            "the scope tree with its entries is a cockpit view (F7 or /kb open); /kb tree and \
             /kb list draw it here"
                .to_string(),
        ),
        "refactor" | "suggest" => refactor(kb, rest),
        "undo" => undo(kb, rest),
        "snapshots" => snapshots(kb),
        "doctor" => doctor(kb),
        "reindex" => reindex(kb),
        "playbook" => playbook_command(kb, rest),
        "state" => state(kb, rest),
        "export" => export(kb, rest),
        "review" if rest.is_empty() => review(kb),
        "review" | "remind" => Err(
            "scheduling belongs to a session: use /kb remind <state entry> and /kb review \
             schedule inside one"
                .to_string(),
        ),
        "attach" | "detach" | "attached" | "accept" => Err(
            "attaching belongs to a conversation: use /kb attach, /kb detach, /kb attached and \
             /kb accept inside a session"
                .to_string(),
        ),
        _ => Ok(usage()),
    }
}

fn scope_paths(library: &Library, ids: &[String]) -> String {
    ids.iter()
        .map(|id| {
            if library.graph.contains(id) {
                library.graph.path(id)
            } else {
                format!("{}?", id)
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn entry_line(library: &Library, entry: &Entry) -> String {
    format!(
        "{}  {:<9} {}  [{}]",
        entry.id,
        entry.kind,
        entry.title,
        scope_paths(library, &entry.scopes)
    )
}

fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{} {}", count, if count == 1 { one } else { many })
}

fn summary(kb: &Kb) -> Lines {
    let library = kb.library();
    let mut lines = vec![
        format!("knowledge  {}", kb.root().display()),
        format!("scopes     {}", library.graph.len()),
        format!("entries    {}", library.entries.len()),
    ];
    if !kb.problems().is_empty() {
        lines.push(format!(
            "problems   {} (/kb doctor lists them)",
            kb.problems().len()
        ));
    }
    lines.push(String::new());
    lines.extend(usage());
    Ok(lines)
}

fn list(kb: &Kb, rest: &str) -> Lines {
    let library = kb.library();
    let mut lines = Vec::new();

    if rest.is_empty() {
        let mut all: Vec<&Entry> = library.entries.values().collect();
        all.sort_by(|a, b| a.title.cmp(&b.title));
        for entry in &all {
            lines.push(entry_line(library, entry));
        }
        lines.push(plural(all.len(), "entry", "entries"));
        return Ok(lines);
    }

    let scope = library.graph.resolve(rest)?;
    let found = library.inherited(&scope);
    lines.push(format!(
        "what {} sees: its own entries and those of its ancestors",
        library.graph.path(&scope)
    ));
    for hit in &found {
        let from = if hit.via == scope {
            String::new()
        } else {
            format!("  (from {})", library.graph.path(&hit.via))
        };
        lines.push(format!(
            "{}  {:<9} {}{}",
            hit.entry.id, hit.entry.kind, hit.entry.title, from
        ));
    }
    lines.push(plural(found.len(), "entry", "entries"));
    Ok(lines)
}

fn show(kb: &Kb, rest: &str) -> Lines {
    let library = kb.library();
    let id = library.resolve_entry(unquote(rest))?;
    let entry = &library.entries[&id];

    let mut lines = vec![
        format!("{}  {}", entry.id, entry.title),
        format!("kind        {}", entry.kind),
        format!("scopes      {}", scope_paths(library, &entry.scopes)),
        format!("provenance  {}", entry.provenance),
    ];
    if !entry.exclude.is_empty() {
        lines.push(format!(
            "excluded    {}",
            scope_paths(library, &entry.exclude)
        ));
    }
    for source in &entry.sources {
        lines.push(format!("source      {}", source));
    }
    if let Some(date) = &entry.verified_at {
        lines.push(format!("verified    {}", date));
    }
    if let Some(date) = &entry.review_after {
        lines.push(format!("review      after {}", date));
    }
    lines.push(format!(
        "created     {}   updated {}",
        entry.created, entry.updated
    ));
    if !entry.body.is_empty() {
        lines.push(String::new());
        lines.extend(entry.body.lines().map(str::to_string));
    }
    Ok(lines)
}

fn search(kb: &Kb, rest: &str) -> Lines {
    if rest.is_empty() {
        return Err("/kb search needs something to look for".to_string());
    }
    let hits = kb.search(rest)?;
    if hits.is_empty() {
        return Ok(vec![format!("nothing found for '{}'", rest)]);
    }
    let library = kb.library();
    Ok(hits
        .iter()
        .filter_map(|id| library.entries.get(id))
        .map(|entry| entry_line(library, entry))
        .collect())
}

fn new_entry(kb: &mut Kb, rest: &str) -> Lines {
    let (scopes, after) = split_word(rest);
    if scopes.is_empty() {
        return Err("/kb new <scope[,scope]> [kind=<k>] <title>[: body]".to_string());
    }
    let (opts, text) = options(after);
    let (title, body) = match text.split_once(':') {
        Some((title, body)) => (title.trim(), body.trim()),
        None => (text, ""),
    };
    let mut kind = DEFAULT_KIND.to_string();
    let mut sources = Vec::new();
    for (key, value) in opts {
        match key.as_str() {
            "kind" => kind = value,
            "source" => sources.push(value),
            other => return Err(format!("'{}=' is not an option of /kb new", other)),
        }
    }
    let scopes = csv(scopes);

    let id = kb.change(|library, limits| {
        library.add_entry(
            &NewEntry {
                title,
                kind: &kind,
                body,
                scopes: &scopes,
                sources: &sources,
                provenance: "user",
            },
            limits,
        )
    })?;
    let entry = &kb.library().entries[&id];
    Ok(vec![format!(
        "added {}  {}  [{}]",
        id,
        entry.title,
        scope_paths(kb.library(), &entry.scopes)
    )])
}

fn edit(kb: &mut Kb, rest: &str) -> Lines {
    let (reference, after) = entry_ref(kb, rest, 2);
    let (field, text) = split_word(after);
    if reference.is_empty() || text.is_empty() {
        return Err("/kb edit <entry> title|body|kind|source|review <text>".to_string());
    }
    let id = kb.change(|library, _| {
        library.edit_entry(&reference, |entry| {
            match field {
                "title" => entry.title = super::model::one_line(text),
                "body" => entry.body = text.to_string(),
                "kind" => entry.kind = super::model::one_line(text).to_lowercase(),
                "source" => entry.sources.push(text.to_string()),
                "review" if text == "none" => entry.review_after = None,
                "review" => {
                    chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d").map_err(|_| {
                        format!("'{}' is not a date: write it as YYYY-MM-DD, or none", text)
                    })?;
                    entry.review_after = Some(text.to_string());
                }
                other => {
                    return Err(format!(
                        "'{}' cannot be edited this way: title, body, kind, source or review",
                        other
                    ));
                }
            }
            Ok(())
        })
    })?;
    Ok(vec![format!("updated {}", id)])
}

fn exclude(kb: &mut Kb, rest: &str) -> Lines {
    let (reference, scope) = entry_ref(kb, rest, 1);
    if reference.is_empty() || scope.is_empty() {
        return Err("/kb exclude <entry> <scope>".to_string());
    }
    let id = kb.change(|library, _| library.exclude_entry(&reference, scope))?;
    let entry = &kb.library().entries[&id];
    Ok(vec![format!(
        "{} is hidden in {} and below; excluded in {}",
        id,
        scope,
        scope_paths(kb.library(), &entry.exclude)
    )])
}

fn include(kb: &mut Kb, rest: &str) -> Lines {
    let (reference, scope) = entry_ref(kb, rest, 1);
    if reference.is_empty() || scope.is_empty() {
        return Err("/kb include <entry> <scope>".to_string());
    }
    let id = kb.change(|library, _| library.include_entry(&reference, scope))?;
    Ok(vec![format!("{} is shown in {} again", id, scope)])
}

fn usage_of(kb: &Kb, rest: &str) -> Lines {
    let library = kb.library();
    let id = library.resolve_entry(unquote(rest))?;
    let rows = kb.usage(&id)?;
    if rows.is_empty() {
        return Ok(vec![format!("{} has not been used yet", id)]);
    }
    Ok(rows
        .iter()
        .map(|(scope, outcome, count)| {
            format!(
                "{}  {:<13} {}",
                scope_paths(library, std::slice::from_ref(scope)),
                outcome,
                count
            )
        })
        .collect())
}

fn remove(kb: &mut Kb, rest: &str) -> Lines {
    let removed = kb.restructure(&format!("delete entry {}", unquote(rest)), |library, _| {
        library.remove_entry(unquote(rest))
    })?;
    Ok(vec![format!(
        "moved {} ({}) to the trash; /kb restore {} brings it back",
        removed.id, removed.title, removed.id
    )])
}

fn restore(kb: &mut Kb, rest: &str) -> Lines {
    let trashed = kb.trashed();
    let (reference, scopes) = split_ref(rest, 0, |candidate| {
        let lowered = candidate.to_lowercase();
        trashed
            .iter()
            .any(|entry| entry.id == candidate || entry.title.to_lowercase() == lowered)
    });
    if reference.is_empty() {
        return Err("/kb restore <entry> [scope[,scope]] (/kb trash lists them)".to_string());
    }
    let entry = kb.restore(&reference, &csv(scopes))?;
    Ok(vec![format!(
        "restored {}  {}  [{}]",
        entry.id,
        entry.title,
        scope_paths(kb.library(), &entry.scopes)
    )])
}

fn trash(kb: &Kb) -> Lines {
    let trashed = kb.trashed();
    if trashed.is_empty() {
        return Ok(vec!["the trash is empty".to_string()]);
    }
    Ok(trashed
        .iter()
        .map(|entry| format!("{}  {:<9} {}", entry.id, entry.kind, entry.title))
        .collect())
}

fn move_entry(kb: &mut Kb, rest: &str) -> Lines {
    let (reference, scopes) = entry_ref(kb, rest, 1);
    let scopes = csv(scopes);
    if reference.is_empty() || scopes.is_empty() {
        return Err("/kb move <entry> <scope[,scope]>".to_string());
    }
    let id = kb.change(|library, limits| library.set_entry_scopes(&reference, &scopes, limits))?;
    let entry = &kb.library().entries[&id];
    Ok(vec![format!(
        "{} is now in {}",
        id,
        scope_paths(kb.library(), &entry.scopes)
    )])
}

fn link(kb: &mut Kb, rest: &str) -> Lines {
    let (reference, scope) = entry_ref(kb, rest, 1);
    if reference.is_empty() || scope.is_empty() {
        return Err("/kb link <entry> <scope>".to_string());
    }
    let id = kb.change(|library, limits| library.link_entry(&reference, scope, limits))?;
    let entry = &kb.library().entries[&id];
    Ok(vec![format!(
        "{} is now in {}",
        id,
        scope_paths(kb.library(), &entry.scopes)
    )])
}

fn unlink(kb: &mut Kb, rest: &str) -> Lines {
    let (reference, scope) = entry_ref(kb, rest, 1);
    if reference.is_empty() || scope.is_empty() {
        return Err("/kb unlink <entry> <scope>".to_string());
    }
    let id = kb.change(|library, _| library.unlink_entry(&reference, scope))?;
    let entry = &kb.library().entries[&id];
    Ok(vec![format!(
        "{} is now in {}",
        id,
        scope_paths(kb.library(), &entry.scopes)
    )])
}

fn scope(kb: &mut Kb, rest: &str) -> Lines {
    let (word, rest) = split_word(rest);
    match word {
        "new" | "create" => scope_new(kb, rest),
        "show" => scope_show(kb, rest),
        "rename" => scope_rename(kb, rest),
        "parent" | "reparent" => scope_parent(kb, rest),
        "link" => scope_link(kb, rest),
        "between" | "insert" => scope_between(kb, rest),
        "merge" => scope_merge(kb, rest),
        "rm" | "delete" => scope_delete(kb, rest),
        _ => Ok(usage()),
    }
}

fn scope_new(kb: &mut Kb, rest: &str) -> Lines {
    let Some((head, description)) = rest.split_once(':') else {
        return Err(
            "a scope needs a one-line description: /kb scope new <name> [under <parent>]: <text>"
                .to_string(),
        );
    };
    let words: Vec<&str> = head.split_whitespace().collect();
    let (name, parents) = match words.as_slice() {
        [name] => match name.rsplit_once('.') {
            Some((parent, leaf)) => (leaf.to_string(), vec![parent.to_string()]),
            None => (name.to_string(), Vec::new()),
        },
        [name, "under", parents] => (name.to_string(), csv(parents)),
        _ => {
            return Err(
                "/kb scope new <name> [under <parent[,parent]>]: <description>".to_string(),
            );
        }
    };

    let id = kb.restructure(&format!("scope new {}", name), |library, limits| {
        library.graph.create(&name, description, &parents, limits)
    })?;
    Ok(vec![format!(
        "created {} ({})",
        kb.library().graph.path(&id),
        id
    )])
}

fn scope_show(kb: &Kb, rest: &str) -> Lines {
    let library = kb.library();
    let id = library.graph.resolve(rest)?;
    let Some(scope) = library.graph.get(&id) else {
        return Err(format!("no scope {}", id));
    };

    let mut lines = vec![
        format!("{}  ({})", library.graph.path(&id), id),
        format!("about       {}", scope.description),
    ];
    let paths = library.graph.paths(&id);
    if paths.len() > 1 {
        lines.push(format!("paths       {}", paths.join(", ")));
    }
    if !scope.aliases.is_empty() {
        lines.push(format!("aliases     {}", scope.aliases.join(", ")));
    }
    lines.push(format!(
        "children    {}",
        library
            .graph
            .children(&id)
            .iter()
            .map(|child| child.name.clone())
            .collect::<Vec<_>>()
            .join(", ")
    ));
    lines.push(format!(
        "entries     {} own, {} seen in all",
        library.own(&id).len(),
        library.inherited(&id).len()
    ));
    if !scope.playbook.is_empty() {
        lines.push(String::new());
        lines.extend(scope.playbook.lines().map(str::to_string));
    }
    Ok(lines)
}

fn scope_rename(kb: &mut Kb, rest: &str) -> Lines {
    let (reference, name) = split_word(rest);
    if reference.is_empty() || name.is_empty() {
        return Err("/kb scope rename <scope> <new-name>".to_string());
    }
    let id = kb.library().graph.resolve(reference)?;
    let before = kb.library().graph.path(&id);
    kb.restructure(
        &format!("scope rename {} to {}", before, name),
        |library, _| library.graph.rename(&id, name),
    )?;
    Ok(vec![format!(
        "renamed {} to {}; the old path still resolves",
        before,
        kb.library().graph.path(&id)
    )])
}

fn scope_parent(kb: &mut Kb, rest: &str) -> Lines {
    let (reference, parents) = split_word(rest);
    if reference.is_empty() || parents.is_empty() {
        return Err("/kb scope parent <scope> <parent[,parent]|none>".to_string());
    }
    let id = kb.library().graph.resolve(reference)?;
    let before = kb.library().graph.path(&id);
    let parents = if parents == "none" {
        Vec::new()
    } else {
        csv(parents)
    };
    kb.restructure(&format!("scope parent {}", before), |library, limits| {
        library.graph.reparent(&id, &parents, limits)
    })?;
    Ok(vec![format!(
        "{} is now {}",
        before,
        kb.library().graph.paths(&id).join(" and ")
    )])
}

fn scope_link(kb: &mut Kb, rest: &str) -> Lines {
    let (reference, parent) = split_word(rest);
    if reference.is_empty() || parent.is_empty() {
        return Err("/kb scope link <scope> <parent>".to_string());
    }
    let id = kb.library().graph.resolve(reference)?;
    let parent = kb.library().graph.resolve(parent)?;
    kb.restructure(&format!("scope link {}", reference), |library, limits| {
        library.graph.add_parent(&id, &parent, limits)
    })?;
    Ok(vec![format!(
        "{} now has the paths {}",
        kb.library()
            .graph
            .get(&id)
            .map(|s| s.name.as_str())
            .unwrap_or(&id),
        kb.library().graph.paths(&id).join(" and ")
    )])
}

fn scope_between(kb: &mut Kb, rest: &str) -> Lines {
    let Some((head, description)) = rest.split_once(':') else {
        return Err(
            "/kb scope between <parent> <name> [children=a,b] [entries=e1,e2]: <description>"
                .to_string(),
        );
    };
    let (parent, after) = split_word(head);
    let (name, after) = split_word(after);
    if parent.is_empty() || name.is_empty() {
        return Err(
            "/kb scope between <parent> <name> [children=a,b] [entries=e1,e2]: <description>"
                .to_string(),
        );
    }
    let (opts, leftover) = options(after);
    if !leftover.is_empty() {
        return Err(format!("do not understand '{}'", leftover));
    }
    let mut children = Vec::new();
    let mut entries = Vec::new();
    for (key, value) in opts {
        match key.as_str() {
            "children" => children = csv(&value),
            "entries" => entries = csv(&value),
            other => return Err(format!("'{}=' is not an option of scope between", other)),
        }
    }

    let id = kb.restructure(
        &format!("scope between {} {}", parent, name),
        |library, limits| {
            library.insert_between(parent, name, description, &children, &entries, limits)
        },
    )?;
    Ok(vec![format!(
        "inserted {} ({}); moved {} and {} beneath it; the old paths still resolve",
        kb.library().graph.path(&id),
        id,
        plural(children.len(), "child", "children"),
        plural(entries.len(), "entry", "entries")
    )])
}

fn scope_merge(kb: &mut Kb, rest: &str) -> Lines {
    let (into, from) = split_word(rest);
    let from = csv(from);
    if into.is_empty() || from.is_empty() {
        return Err("/kb scope merge <into> <scope[,scope]>".to_string());
    }
    kb.restructure(
        &format!("scope merge {} into {}", from.join(", "), into),
        |library, limits| library.merge_scopes(into, &from, limits),
    )?;
    let target = kb.library().graph.resolve(into)?;
    Ok(vec![format!(
        "merged {} into {}; their old paths still resolve",
        from.join(", "),
        kb.library().graph.path(&target)
    )])
}

fn scope_delete(kb: &mut Kb, rest: &str) -> Lines {
    if rest.is_empty() {
        return Err("/kb scope rm <scope>".to_string());
    }
    let id = kb.library().graph.resolve(rest)?;
    let path = kb.library().graph.path(&id);
    let moved = kb.restructure(&format!("scope delete {}", path), |library, limits| {
        library.delete_scope(&id, limits)
    })?;
    Ok(vec![format!(
        "deleted {}; its children and {} went to its parent",
        path,
        plural(moved.len(), "entry", "entries")
    )])
}

fn playbook_command(kb: &mut Kb, rest: &str) -> Lines {
    let (word, after) = split_word(rest);
    match word {
        "show" if !after.is_empty() => {
            let found = playbook::full(kb.library(), after)?;
            let id = kb.library().graph.resolve(after)?;
            let mut lines: Vec<String> = found.lines().map(str::to_string).collect();
            if let Some(scope) = kb.library().graph.get(&id)
                && !scope.playbook.trim().is_empty()
            {
                lines.push(format!(
                    "(its own text was written by {})",
                    scope.playbook_by
                ));
            }
            Ok(lines)
        }
        "set" => {
            let Some((reference, text)) = after.split_once(':') else {
                return Err("/kb playbook set <scope>: <text>".to_string());
            };
            let text = text.trim().replace("\\n", "\n");
            if text.trim().is_empty() {
                return Err(
                    "the playbook is empty: /kb playbook clear <scope> removes it".to_string(),
                );
            }
            set_playbook(kb, reference.trim(), &text)
        }
        "clear" if !after.is_empty() => set_playbook(kb, after, ""),
        _ => Err("/kb playbook show <scope> | set <scope>: <text> | clear <scope>".to_string()),
    }
}

fn set_playbook(kb: &mut Kb, reference: &str, text: &str) -> Lines {
    if text.chars().count() > playbook::PLAYBOOK_MAX_CHARS {
        return Err(format!(
            "a playbook is at most {} characters",
            playbook::PLAYBOOK_MAX_CHARS
        ));
    }
    let id = kb.library().graph.resolve(reference)?;
    let path = kb.library().graph.path(&id);
    let old = kb
        .library()
        .graph
        .get(&id)
        .map(|scope| scope.playbook.clone())
        .unwrap_or_default();
    kb.restructure(&format!("playbook {}", path), |library, _| {
        library.graph.set_playbook(&id, text, BY_USER)
    })?;
    let mut lines = vec![format!(
        "the playbook of {} is changed; /kb undo takes it back",
        path
    )];
    lines.extend(playbook::shown_diff(&old, text));
    Ok(lines)
}

fn state(kb: &Kb, rest: &str) -> Lines {
    let library = kb.library();
    let found: Vec<&Entry> = if rest.is_empty() {
        library
            .entries
            .values()
            .filter(|entry| entry.kind == STATE_KIND)
            .collect()
    } else {
        let id = library.graph.resolve(rest)?;
        library
            .inherited(&id)
            .into_iter()
            .map(|hit| hit.entry)
            .filter(|entry| entry.kind == STATE_KIND)
            .collect()
    };
    if found.is_empty() {
        return Ok(vec![
            "no state entries: /kb new <scope> kind=state <title>: reviewed: 0".to_string(),
        ]);
    }
    let mut lines = Vec::new();
    for entry in found {
        lines.push(entry_line(library, entry));
        lines.extend(entry.body.lines().map(|line| format!("    {}", line)));
    }
    Ok(lines)
}

fn export(kb: &Kb, rest: &str) -> Lines {
    let text = export::render(kb.library());
    if rest.is_empty() {
        return Ok(text.lines().map(str::to_string).collect());
    }
    let path = std::path::Path::new(unquote(rest));
    if path.exists() {
        return Err(format!(
            "{} already exists: /kb export never overwrites a file",
            path.display()
        ));
    }
    std::fs::write(path, &text).map_err(|e| format!("cannot write {}: {}", path.display(), e))?;
    Ok(vec![format!(
        "exported to {}; state entries are not in it",
        path.display()
    )])
}

fn review(kb: &Kb) -> Lines {
    let library = kb.library();
    let due = schedule::due_reviews(library, &today());
    if due.is_empty() {
        return Ok(vec!["no entry is due for review".to_string()]);
    }
    let mut lines: Vec<String> = due
        .iter()
        .map(|entry| {
            format!(
                "{}  review was due {}",
                entry_line(library, entry),
                entry.review_after.as_deref().unwrap_or_default()
            )
        })
        .collect();
    lines.push(plural(due.len(), "entry is due", "entries are due"));
    Ok(lines)
}

fn tree_lines(
    library: &Library,
    scope: &Scope,
    prefix: &str,
    branch: &str,
    shown: &mut BTreeSet<String>,
    lines: &mut Vec<String>,
) {
    let own = library.own(&scope.id).len();
    let inherited = library.inherited(&scope.id).len().saturating_sub(own);
    let again = !shown.insert(scope.id.clone());

    lines.push(format!(
        "{}{}{}  {} own, {} inherited{}",
        prefix,
        branch,
        scope.name,
        own,
        inherited,
        if again {
            format!("  (also {}, shown above)", library.graph.path(&scope.id))
        } else {
            String::new()
        }
    ));
    if again {
        return;
    }

    let children = library.graph.children(&scope.id);
    let next_prefix = format!(
        "{}{}",
        prefix,
        match branch {
            "" => "",
            "└─ " => "   ",
            _ => "│  ",
        }
    );
    for (position, child) in children.iter().enumerate() {
        let branch = if position + 1 == children.len() {
            "└─ "
        } else {
            "├─ "
        };
        tree_lines(library, child, &next_prefix, branch, shown, lines);
    }
}

pub fn matching(kb: &Kb, task: &str, attached: &[String]) -> Lines {
    if task.trim().is_empty() {
        return Err("/kb match <the task in words>".to_string());
    }
    let found = suggest::suggest(kb.library(), task, attached, suggest::SUGGEST_LIMIT);
    Ok(suggest::lines(&found))
}

fn tree(kb: &Kb, rest: &str) -> Lines {
    let library = kb.library();
    let mut lines = Vec::new();
    let mut shown = BTreeSet::new();

    if rest.is_empty() {
        let roots = library.graph.roots();
        if roots.is_empty() {
            return Ok(vec![
                "no scopes yet: /kb scope new <name>: <description>".to_string(),
            ]);
        }
        for root in roots {
            tree_lines(library, root, "", "", &mut shown, &mut lines);
        }
        return Ok(lines);
    }

    let id = library.graph.resolve(rest)?;
    let Some(scope) = library.graph.get(&id) else {
        return Err(format!("no scope {}", id));
    };
    lines.push(format!(
        "{}  {}",
        library.graph.paths(&id).join(" and "),
        scope.description
    ));
    tree_lines(library, scope, "", "", &mut shown, &mut lines);
    lines.push(String::new());

    let mut chain = vec![id.clone()];
    chain.extend(library.graph.ancestors(&id));
    let found = library.inherited(&id);
    for stop in &chain {
        let heading = if *stop == id {
            format!("own in {}", library.graph.path(stop))
        } else {
            format!("inherited from {}", library.graph.path(stop))
        };
        lines.push(heading);
        let here: Vec<_> = found.iter().filter(|hit| hit.via == *stop).collect();
        if here.is_empty() {
            lines.push("  (none)".to_string());
        }
        for hit in here {
            lines.push(format!(
                "  {}  {:<9} {}",
                hit.entry.id, hit.entry.kind, hit.entry.title
            ));
        }
    }
    Ok(lines)
}

fn refactor(kb: &mut Kb, rest: &str) -> Lines {
    let (word, ids) = split_word(rest);
    match word {
        "" => {
            let mut lines = actions::refactor_preview(kb, &[])?;
            if lines.len() > 1 {
                lines.push(
                    "/kb refactor apply [id,id] applies them all or the ones named".to_string(),
                );
            }
            Ok(lines)
        }
        "apply" => Ok(actions::refactor_apply(kb, &csv(ids), false)?
            .lines()
            .map(str::to_string)
            .collect()),
        other => Err(format!(
            "'{}': use /kb refactor, or /kb refactor apply [id,id]",
            other
        )),
    }
}

fn undo(kb: &mut Kb, rest: &str) -> Lines {
    let force = match rest {
        "" => false,
        "force" => true,
        other => return Err(format!("'{}': use /kb undo or /kb undo force", other)),
    };
    let label = kb.undo(force)?;
    Ok(vec![format!(
        "undone: {}; the files and the index are as they were before it",
        label
    )])
}

fn snapshots(kb: &Kb) -> Lines {
    let found = kb.snapshots();
    if found.is_empty() {
        return Ok(vec![
            "no snapshots yet: one is taken before every taxonomy change".to_string(),
        ]);
    }
    Ok(found
        .iter()
        .enumerate()
        .map(|(position, (name, label))| {
            format!(
                "{}{}  {}",
                if position == 0 {
                    "next undo  "
                } else {
                    "           "
                },
                name,
                label
            )
        })
        .collect())
}

fn doctor(kb: &Kb) -> Lines {
    let mut lines: Vec<String> = kb
        .problems()
        .iter()
        .map(|problem| format!("broken: {}", problem))
        .collect();
    lines.extend(kb.library().lint(kb.limits()));
    if lines.is_empty() {
        return Ok(vec![format!(
            "the knowledge base is in order: {} and {}",
            plural(kb.library().graph.len(), "scope", "scopes"),
            plural(kb.library().entries.len(), "entry", "entries")
        )]);
    }
    lines.push(plural(lines.len(), "finding", "findings"));
    Ok(lines)
}

fn reindex(kb: &mut Kb) -> Lines {
    kb.reindex()?;
    Ok(vec![format!(
        "index rebuilt from the files: {} and {}",
        plural(kb.library().graph.len(), "scope", "scopes"),
        plural(kb.library().entries.len(), "entry", "entries")
    )])
}
