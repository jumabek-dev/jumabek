use super::library::Library;
use super::model::{Entry, STATE_KIND};

pub fn shareable(entry: &Entry) -> bool {
    entry.kind != STATE_KIND
}

pub fn render(library: &Library) -> String {
    let mut out = String::from("# Knowledge export\n");
    let mut scopes: Vec<_> = library.graph.scopes().collect();
    scopes.sort_by_key(|scope| (library.graph.path(&scope.id), scope.id.clone()));

    for scope in scopes {
        out.push_str(&format!(
            "\n## scope {}\n{}\n",
            library.graph.path(&scope.id),
            scope.description
        ));
        if !scope.playbook.trim().is_empty() {
            out.push_str(&format!("\n### playbook\n{}\n", scope.playbook.trim()));
        }
        for entry in library.own(&scope.id).into_iter().filter(|e| shareable(e)) {
            out.push_str(&format!("\n### {} [{}]\n", entry.title, entry.kind));
            for source in &entry.sources {
                out.push_str(&format!("source: {}\n", source));
            }
            if !entry.body.is_empty() {
                out.push_str(&format!("{}\n", entry.body));
            }
        }
    }

    let private = library
        .entries
        .values()
        .filter(|entry| !shareable(entry))
        .count();
    if private > 0 {
        out.push_str(&format!(
            "\n{} private state {} left out\n",
            private,
            if private == 1 { "entry" } else { "entries" }
        ));
    }
    out
}
