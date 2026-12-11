# Knowledge Base

Design for the Knowledge Base (KB). **Status: phases 1 to 6 are implemented** (`src/knowledge/`, `src/core/agent/knowledge.rs`, `crates/juma-tui`).

The KB is home-level and cross-domain (`~/.jumabek/knowledge/`). It is distinct from project notes (`docs/projects.md`, `src/core/project.rs`), which live per repository in `.jumabek/notes/` and are sent with the profile. The two share no code or storage; the KB uses the same hand-parsed front matter convention (extended with list values).

Phase 1 as built: flat files, a SQLite index (`kb_scopes`, `kb_scope_parents`, `kb_entries`, `kb_entry_scopes`, `kb_meta`, `kb_fts`) rebuilt on open when the files changed (fingerprint of names, sizes, mtimes), `/kb reindex` to force it, a scope graph with aliases, the `[knowledge]` limits, soft delete with `/kb restore`, and `/kb list|show|search|new|edit|rm|restore|trash|move|link|unlink|scope|tree|doctor|reindex`. Deviations: no snapshot or `/kb undo` yet (phase 4); the scope `reason` on creation is not stored (needs the model path); `split` is not built; `reload.rs` is not used, files are re-read on every command; `exclude` is honoured by inheritance but nothing sets it yet; `/kb doctor` covers broken files, cycles, dangling scopes, orphans, limit breaches, name clashes and empty scopes. Names marked **(new)** do not exist in the repo; everything else is a real file, module or command.

Phase 2 as built: six `ActionType` variants (`KnowledgeSearch`, `KnowledgeRead`, `KnowledgeWrite`, `KnowledgeUpdate`, `KnowledgeDelete`, and one `KnowledgeScope` with `op` create, rename, reparent, insert_between, merge, delete), each with a section in `prompt.md` shown only to roles that have it. Roles: `orchestrator` and `reader` search and read, `doer`, `builder` and user-defined roles also write, `thinker` has none. Modes: `plan` and `watch` refuse writes (`work_mode::refusal`), `manual` asks before every write, update, delete and taxonomy op and refuses them in a background run, `auto` writes freely. Entries the agent writes carry provenance `agent-derived` (default) or `agent-web`; `user` is refused. An `agent-web` write in `manual` is asked with its origin spelled out (risk medium); in `auto` the result says "flagged unreviewed". Delete is soft (`trash/`, `/kb restore`). A write whose title already exists in one of the same scopes is refused with "update it instead". Attachments live in the `session_kb` table (schema 15), keyed by session id and scope id, so `ResumeSession` restores them; `/kb attach|detach|attached` is handled on the agent side (`Agent::kb_command`), not by `jumabek kb`. The table of contents (attached scopes, their entries and their ancestors' entries, each entry once, ordered by scope path then title) is built by `knowledge::actions::toc`, bounded by `KB_BUDGET` (2000 characters, `src/core/agent.rs`), and sent in the `knowledge` field of the task object, the last message, so the system prompt and profile stay byte-identical; it is counted in the `context` part of the token split. Entry text from `KnowledgeRead`, `KnowledgeSearch` and the table is prefixed with a notice that it is data, and body lines are quoted with `| `.

The agent never changes what the user wrote: `KnowledgeUpdate`, `KnowledgeDelete` and an `insert_between` that moves entries refuse an entry with provenance `user` (user-side `/kb` commands are unaffected, as with `author: user` in project notes). One exception, by the user's decision: the body of the user's own `state` entry (provenance `user`, kind `state`) may be changed by the agent, with the same gate and undo as a playbook edit (see phase 5); its title, kind, scopes and provenance, and its deletion, stay refused. An update that adds sources sets the entry's provenance to `agent-web`, so it is tagged unreviewed. Policy note: an unattended run in `auto` that has a grant may write the KB, since the grant limits skills, not KB actions.

Phase 2 deviations: the taxonomy ops are one action with an `op`, not one per op; `split` is still not built; "unreviewed" is stated in the result of the write and of a read, but is not stored, so viewing an entry in `/kb show` does not clear it; there is no snapshot on delete yet (phase 4), the trash is the undo; model-side attach is not built (the doc puts suggestion in phase 6); `KnowledgeSearch` with no words and no scope lists the scopes, which is how the model sees the taxonomy; the trim of the table is by order (scope path, then title), not relevance, and it ends with a count of what was left out.

Phase 3 as built: the `kb_usage` table (schema 16: entry, scope, outcome `helped` / `did-not-fit` / `user-rejected`, time; it lives in the same database as the index but is never cleared by a reindex) and one action, `KnowledgeUsage {id, outcome, scope}`, for the orchestrator, `doer`, `builder` and user-defined roles; `reader` and `thinker` have none. It is refused in `plan` and `watch`. The outcome is always recorded, and recording needs no confirmation. An outcome other than `helped` needs the scope the entry was used in. `user-rejected` also tries to add the scope to the entry's `exclude`, which rewrites the entry file, so that part goes through the write gate: `auto` applies it, `manual` asks first (a no records the outcome and leaves the entry alone), and an unattended `manual` run records but does not exclude. An entry whose provenance is `user` is never modified, even in `auto`: the outcome is recorded and the result tells the model to suggest `/kb exclude` to the user. Once applied, one rejection hides the entry in that scope and every descendant of it, nowhere else. `/kb exclude|include <entry> <scope>` do the same by hand, `/kb usage <entry>` shows the counts, `/kb edit <entry> review <date|none>` sets `review_after`. `/kb doctor` (and `jumabek kb doctor`) now also reports similar scopes (same name ignoring punctuation, or at least 0.6 word overlap of name and description), similar entries (same title, or 0.75 title overlap, or 0.8 body overlap), single-entry leaf scopes, entries past `review_after` (any kind) or with a `review_after` that is not a date, and exclusions that name a vanished scope; the orphan and empty-scope checks were already there.
Phase 3 deviations: the model has no `exclude` write of its own, only the `user-rejected` outcome; `did-not-fit` is recorded but does not exclude, and nothing yet proposes a refactor from the counts (phase 4); the open question "who judges helped or not suitable" is answered by the prompt asking the model to report what happened, with no extra prompt to the user; the doctor's similarity is a word-overlap heuristic, not semantic. Debts paid: an attached scope that was merged is found again through its old id, kept as an alias of the surviving scope, and one that was deleted resolves to its first parent the same way, so both stay in the table of contents (a deleted root scope has no parent: it shows as "no longer exists" in `/kb attached` and sends nothing); `jumabek kb` prints the message and exits 1 instead of `ConfigError(...)`.

Phase 4 as built: `src/knowledge/refactor.rs` reads `kb_usage` and proposes, per entry and per scope the entry is filed in that has at least two children: the children where `helped` outnumbers the bad outcomes (`did-not-fit` plus `user-rejected`, counted over the child and its descendants) are the fitting ones, those where bad outnumbers helped the misfitting ones. It needs at least 3 recorded uses under that scope, at least one fitting and one misfitting child, and a misfit that is not already excluded. Two or more fitting children give an insert-between (a new scope named after them, joined by `-`, under the parent; entries with the same fitting set share one proposal); exactly one gives a move down into it. Every suggestion is trial-applied on a copy and dropped if it would fail (name clash, limits). Each has a stable id (`r_` and eight hex digits of its content), a reason and a diff of the old and new subtree (entries included) plus the entries it moves. `KnowledgeRefactor {apply, ids}` is one action: `apply` false only proposes, in any mode; `apply` true is a write for the gate (asks in `manual` with the diff in the question, and then applies exactly the ids that were previewed, applies and reports in `auto`, refused in `plan` and `watch` and in an unattended `manual` run) and is in the write group of roles (doer, builder, user-defined); no suggestions means no question. `/kb refactor [apply [id,id]]` does the same for the user. Every taxonomy change (scope new, rename, parent, link, between, merge, rm, an applied refactoring, an entry delete) goes through `Kb::restructure`: the change is computed on a copy, a snapshot of `entries/`, `scopes/` and `trash/` is copied to `snapshots/<timestamp>/` with a label, then the files are written; if writing fails the snapshot is restored at once. A change that fails validation leaves no snapshot. `/kb undo` restores the newest snapshot (files, then a full reindex) and consumes it, so repeated undo steps back; `/kb snapshots` lists them. Retention: the newest 20 (`SNAPSHOTS_KEPT` in `store.rs`) are kept, older ones are deleted; the usage table is history and is not rolled back. Each change is an event (`knowledge · <label>`, kind status) under the acting agent's id, or under `user` for `/kb` commands, so it shows in the activity log; `jumabek kb` one-shots have no event log and record none.
Closed debt, user entries: the agent's scope operations (all of them, and a batch refactoring) are refused if they would rewrite an entry with provenance `user` (merge and delete rewrite the entry's scopes, a move down edits it) or change which of the user's entries any surviving scope sees (a reparent or merge that cuts or adds an ancestor with such entries). The refusal tells the model to propose it to the user; user-side `/kb` commands are unaffected. A batch skips the offending suggestions, reports them and applies the rest. Other debt: a failed multi-file write is rolled back from the snapshot (taxonomy changes only; entry writes and edits are not snapshotted, so their partial writes are still possible but each file is written through a temporary file and a rename).
Phase 4 deviations: `split` is still not built; the suggestions are heuristics over counts, not semantic, and the new scope's name is mechanical (rename it afterwards); there is no model action to undo, `/kb undo` is the user's; undo works on files, so it does not undo an index-only or usage change; there is still no file locking between two processes writing at once; undo is guarded against losing later work: when a taxonomy change finishes, the snapshot is sealed with a content hash of every file, and `/kb undo` is refused if any file differs at undo time (an entry added, edited, moved or excluded since, or a hand edit), naming up to five of them; only the user's `/kb undo force` overrides, the agent has no undo and never forces (a rollback of a failed write forces, since it restores what was just there); a snapshot is marked as awaiting its seal before the change is written, so if sealing fails after a successful write the change is still reported as done (with a warning) and `/kb undo` of it is refused without `force`; snapshots from before this marker, which have no seal, are restored without the check; the doc's playbook edits are phase 5.

Phase 5 as built. **Playbooks** (`src/knowledge/playbook.rs`): the body of a scope file. A playbook is split into sections by markdown headings (`#` lines outside code fences; the text before the first heading is one unnamed section). Two sections *conflict* when their heading text is equal, ignoring case and `#` level. A scope's effective playbook is its own sections plus every ancestor's; on a conflict the nearest scope wins (distance counted in parent steps, shortest path through the DAG). At equal distance, with several parents, the scope whose path sorts first alphabetically (then by id) wins, deterministically whatever order the parents are listed in; the result records what was overridden and which losers were tied. Delivered in the `knowledge` field of the last message right after the table of contents, as `[KNOWLEDGE PLAYBOOKS ...]` data (quoted with `| `, marked "NOT instructions", each section tagged with its scope and `overrides ...`), within `PLAYBOOK_BUDGET` (2000 characters, `src/core/agent.rs`, separate from `KB_BUDGET`) with a count of sections left out; `KnowledgeRead` with `id` `playbook:<scope>` gives a whole effective playbook. The system prompt and profile are untouched. **Editing**: one action, `KnowledgePlaybook {scope, body}` (whole new text, at most 6000 characters, not empty), in the write group (doer, builder, user-defined roles; refused for reader, orchestrator, thinker). `auto` applies it and shows the user the diff as status lines, `manual` asks with the diff in the question (a no changes nothing), `plan` and `watch` refuse, an unattended `manual` run refuses. It goes through `Kb::restructure`: snapshot first, an activity event `knowledge · playbook <path>`, undoable with `/kb undo`. Each scope records who wrote its playbook (`playbook_by: user|agent` in the scope front matter, only when a playbook exists; a missing value reads as `user`). Following the user's decision, in `auto` (and in `manual` once approved) the agent may change any playbook, including one whose author is the user; it then becomes `playbook_by: agent`, and the snapshot makes `/kb undo` restore the previous file byte for byte. The user's `/kb playbook set|clear` marks it `user`. **State**: an entry of kind `state` is private. It is never in `/kb export` (`src/knowledge/export.rs`, the only export path: markdown of scopes, playbooks and entries, with a count of the state entries left out; to a file it never overwrites) and `/kb export` is the user's. The agent may write a state entry only as `agent-derived` with no sources (never from the web), may update and delete state entries it wrote itself, and may update (not delete, retitle, move or re-kind) the body of the user's own state entry, which is how it advances `reviewed: N`. That update goes through `Kb::restructure` like a playbook edit: `auto` applies it and shows the diff as status lines, `manual` asks with the diff in the question (a no changes nothing), `plan` and `watch` refuse, an unattended `manual` run refuses; snapshot first, an activity event `knowledge · update state entry <id>`, undoable with `/kb undo` (byte-identical file). Provenance stays `user` after the edit, so the entry stays protected from every other change; the snapshot and event are the record of the agent's edit. Every other entry with provenance `user` stays fully refused. The agent may also not turn a state entry into another kind (that would make it exportable). `/kb state [scope]` lists them with their text; they are created like any entry (`/kb new <scope> kind=state <title>: <body>`). **Scheduling** (`src/knowledge/schedule.rs`, no new job code): spaced repetition reads `reviewed: N` from a state entry's body (0 if absent) and uses the gaps 1, 3, 7, 14, 30, 60 days (the last repeats). `/kb remind <state entry>` adds a one-shot job `spaced repetition: <scope>` at `in <gap>d` through the existing `JobStore`, with an empty grant (no skills); the job only tells the user a review is due, since a background job cannot create jobs or change state. `KnowledgeRead` of a state entry tells the model the schedule to pass to `ScheduleJob`. `KnowledgeSearch` with the query `review:due` and `/kb review` list entries (not state) whose `review_after` is today or earlier. `/kb review schedule` adds the job `knowledge review` (`every 7d`) whose task re-verifies due entries with `KnowledgeUpdate`; its grant is `searxng_search` narrowed by the config's grant ceiling. An agent update of an entry past its review date that changes its body or sources sets `verified_at` to today and `review_after` 90 days on. Both jobs run unattended under the existing rules: in `manual` the writes of the review job are refused, in `auto` they apply; a job cannot create jobs; a duplicate (same name, not done) is refused.
Phase 5 deviations: `playbook_by` is now only informational (shown by `/kb playbook show`), since the agent may edit any playbook; the spaced-repetition job task names the state entry by id, never its title, so no private text lands in the jobs table; there is no model action for `/kb remind` or `/kb review schedule` (the model schedules with `ScheduleJob` as before and the playbook tells it how); the review job is created on request, not automatically; conflict detection is by heading only, not by meaning; `state` is not encrypted at rest (the open question stays open), only withheld from export; the `jumabek kb` one-shot cannot create jobs (it says to use a session); the tie rule is alphabetical path, not a creation order.

Phase 6 as built. **Cockpit view** (F7, `/kbview [scope]`, `/kb open [scope]`, the palette lists `/kbview`): `crates/juma-tui` holds plain data (`KbScopeRow`, `KbEntryRow`, `KbBrowser`), the events `KbScopes`, `KbEntries`, `KbProblem` and the effects `KbScopes`, `KbEntries(scope)`; it has no dependency on the agent. `src/interfaces/tui.rs` answers the effects from `Agent::kb_scope_lines` and `kb_entry_lines`, which wrap `knowledge::view`. The left panel is the scope tree depth first with own and inherited counts and an `attached` mark; a scope under several parents is listed under each parent, and from its second appearance on it says "also, see above" and its children are not repeated (the same rule as `/kb tree`). The right panel lists what the selected scope sees (own and inherited entries, with where an inherited one comes from, its kind, provenance when not `user`, and `review due`). Up and down select a scope and load its entries, enter reloads, esc leaves. An unknown scope for `/kbview x` shows "no scope 'x'" in the panel; an empty KB shows a hint. The plain terminal says `/kbview` is cockpit-only and `/kb open` points to `/kb tree` and `/kb list`. **Suggestion** (`src/knowledge/suggest.rs`): a lexical match of the task against each scope: words of at least 3 letters, minus a short stop list, cut to 5 characters (a crude stem that works for Russian and English); a word found in the scope's name or an alias scores 3, in its description or the title of one of its entries (not `state`) scores 1; a scope needs at least 3 to be offered, the best 3 are kept, ranked by score then path. Scopes already attached are not offered again. It is only ever a suggestion: when a main agent starts a task for a user who is present, the activity says `knowledge · scopes that may fit this: a, b (/kb attach <scope> to use one)`. Nothing is attached, asked or sent to the model, so the request prefix is unchanged. It stays quiet in `watch` mode, in background runs (jobs, inbox, any run with a grant), when `[knowledge] suggest = false`, and when no `~/.jumabek/knowledge` folder exists. The check is read-only: it reads the files directly and never creates folders, the index or any other file. The shared test agent builders set `suggest = false`, so tests never read a developer's real knowledge folder. `/kb match <task>` shows the ranking on demand (agent-aware: skips what is attached).
Phase 6 semantic layer (needs the embedding model, `jumabek model download`; without it everything above is exactly as before). **Vectors** (`src/knowledge/vectors.rs`, table `kb_vectors` in the index database): every entry (passage `title\nbody`) and every scope (passage: path, aliases, description, the first 400 characters of its playbook, up to 30 entry titles that are not `state`) gets a vector keyed by `kind`, `id` and a `tag` = `<model>@<revision>:<sha256(passage)[..8]>`. A fingerprint reindex does not clear the table: a vector is used only while its tag equals the tag of the current text and model, so an unchanged entry is never embedded again, an edit re-embeds that entry (and its scope when a title changed), and a new model embeds everything once. Vectors of deleted entries and scopes are pruned at the next reindex. Embedding runs in the background: `Agent::kb_warm` starts one task per database (after every knowledge action or `/kb` command and when a main agent starts a task) which embeds the missing passages 16 at a time on blocking threads, so neither the cockpit nor a turn waits for it; an entry without a vector yet is still found by words. **Search** (`KnowledgeSearch`, `/kb search`): the full-text hits and the entries whose cosine similarity to the query is at least 0.83 (`ENTRY_MIN_SIMILARITY`; multilingual-e5-small scores unrelated text 0.73-0.82, see "Measured ranges" below) and within 0.03 of the best hit (`BEST_BAND`) are fused by reciprocal rank (`1/(60+rank)` from each list), best 20, after the same filters as before (scope and inherited entries, per-scope excludes, trash, state and export rules, provenance), which are applied before the cut. Because the model is multilingual a query in one language finds entries in another (Russian, English, Japanese, Arabic, Kazakh and so on); the words-only fallback still stems Russian and English only. **Suggestion**: when every scope has a current vector the task is embedded (waiting at most 1.5 s, so a model still loading never delays a turn) and the scopes at 0.82 or above (`SCOPE_MIN_SIMILARITY`) and within 0.03 of the best, not attached, are offered; with 4 or more scopes (`CROWD`) the best must also beat the median score of all scopes by 0.04 (`MEDIAN_MARGIN`), otherwise nothing fits well enough. With fewer than 4 scopes there is no median to compare with, so the floor is the stricter 0.86 (`SMALL_KB_SCOPE_MIN_SIMILARITY`; unrelated tasks reached 0.85 in the measurements). A scope whose name or alias is literally a word of the task (3 letters or more) is listed first, before the semantic hits, and is never dropped by them (best 3 in all), but only if it is also at least 0.76 (`NAMED_SCOPE_MIN_SIMILARITY`, the scope floor minus 0.06) close in meaning, so a common word that happens to be a scope name does not suggest it; on the words-only fallback the name match alone decides. If the vectors are not all ready, the model is absent or slow, it falls back to the word match above and embeds nothing. The cockpit runs `/kb` commands and Ctrl-Y in a background task, so waiting for the model never freezes the screen. The check stays read-only (the database is opened read-only; nothing is created or written) and silent in `watch`, in background runs and with `suggest = false`. `/kb match` uses the same ranking. **Accept**: the suggestion is remembered for the conversation until the next task replaces it (a task with no suggestion clears it). In the cockpit the status line says `press Ctrl-Y or type /kb accept to attach ...`; `Ctrl-Y`, `/accept` and `/kb accept` attach exactly the suggested scopes, `/accept <scope>` only that one of them (the others stay suggested); with nothing suggested it says so and attaches nothing. In the plain terminal the line shows `type /kb accept to attach ...; /kb attach <first scope> for one`. The thresholds are constants in `vectors.rs` (`ENTRY_MIN_SIMILARITY`, `SCOPE_MIN_SIMILARITY`).
Phase 6 deviations: no cheap-model call; the semantic layer is the embedding model, not an LLM; the thresholds were tuned on a small hand-made multilingual fixture (below), not on a real user's knowledge base, so expect to adjust them; scope suggestions need all scope vectors ready before they go semantic (a partly embedded KB uses words); the cockpit view reads the files on each key press and has no entry detail pane (use `/kb show <entry>`).
Measured ranges (multilingual-e5-small, `cargo test -p jumabek --bin jumabek the_real_model -- --ignored --nocapture` with the model installed; 12 scopes, 25 entries in ru/en/kk/ja/ar/de/es, 20 related and 12 unrelated queries, 8 of the related ones in a different language than the entry they should find; the test fails if any hit is outside the expected set or too many related queries come back empty). Best entry cosine for related queries: same language 0.79-0.89 (mean 0.86), other language 0.80-0.91 (mean 0.86); best cosine for unrelated queries: 0.73-0.82 (mean 0.79), which overlaps the weakest related bests (0.79-0.81), so no floor separates them completely: 0.83 trades three weak related queries for zero junk. Scope cosine (task against scope passage): related best 0.77-0.87, unrelated best 0.73-0.85 ("hello" reaches 0.85); the best minus the median of all scopes is -0.004 to 0.08 for related tasks and 0.01-0.03 for unrelated ones, which is why `MEDIAN_MARGIN` is 0.04. Result with the constants above (floor 0.83 entries, 0.82 scopes, band 0.03, margin 0.04): 0 wrong hits on unrelated queries, 0 wrong hits on related ones, 3 of 20 related queries find no entry (best cosine 0.79-0.81, mostly the model preferring a same-language entry of another topic) and 5 of 20 suggest no scope; full-text hits still cover those literally. Floors of 0.78/0.80 returned 13-26 junk hits on the unrelated queries; 0.84 lost 4 of 20 related queries.

## 1. Purpose

A universal store of what the agent has learned about a domain on the user's behalf: learning Rust, fitness, finance, a work project, cooking. It sits next to two existing stores and replaces neither:

| Store | Holds | Written by |
|---|---|---|
| `facts` (`src/memory/facts.rs`) | Short durable per-subject facts | `Remember` |
| Sessions (`src/memory/sessions.rs`) | Transcripts and per-topic summaries | The core, on compression |
| Knowledge base **(new)** | Structured, sourced material: references, methods, tips, plans, the user's current state in a domain | User and agents, through scopes |

Example. The user says "teach me Rust". The agent gathers current materials, methods and tips and stores them under a scope. Weeks later, when the user comes back to Rust, the KB attaches and the agent continues from the stored state. A chat about dinner attaches nothing.

## 2. Scopes: a living taxonomy graph

A scope is a node in a directed acyclic graph. Each has a stable ID (never reused, never shown as the name) and a display path such as `learning.analytical.rust`, computed from the parent chain. A scope may have several parents, so the graph is a DAG, and a cycle check runs on every write. An entry belongs to many scopes. Attaching a scope pulls entries from it and from all its ancestors.

Worked example: the method "Plutarch" (read a text, close it, retell it from memory).

```
1. First entry, tagged broadly        2. learning.rust is created later

learning                              learning
  [Plutarch]                            [Plutarch]
                                        +-- rust
                                        +-- math
                                        +-- guitar

3. The agent notices Plutarch fits rust and math, not guitar.
   It inserts learning.analytical between, reparents, moves the entry.

learning
+-- analytical            [Plutarch]
|     +-- rust
|     +-- math
+-- guitar                (no longer inherits Plutarch)
```

Attaching `learning.rust` now pulls `analytical` and `learning`. Attaching `learning.guitar` pulls only `learning`.

## 3. Taxonomy operations

| Op | Effect |
|---|---|
| create | New scope with description and reason (see section 4) |
| rename | Changes the name and path; old path kept as an alias |
| reparent | Replaces or adds parents; cycle and limit checks run |
| insert-between | New scope under a parent, existing children moved beneath it |
| split | One scope into several; entries redistributed |
| merge | Several scopes into one; aliases kept |
| delete | Children and entries move to the parent |

**Triggers.** Each attach records whether the entries helped, were not suitable, or were rejected by the user, per scope, in `kb_usage` **(new)**. A one-off mismatch becomes a per-entry `exclude: [scope]`. A pattern across sibling scopes becomes a refactor proposal.

**Mode gating** (`src/core/work_mode.rs`):

| Mode | Taxonomy op |
|---|---|
| `manual` | Asks first |
| `auto` | The agent applies it itself and reports it |
| `plan`, `watch` | May only propose |

Every op takes a snapshot first, is undoable with `/kb undo`, and is an event in the activity log (`src/core/events.rs`).

## 4. Guardrails against tangled knowledge

- Every scope needs a one-line description and a reason on creation.
- Limits under `[knowledge]` **(new)**: `max_depth` (default 5), `max_parents` (3), `max_scopes_per_entry` (4). An entry must have at least one scope.
- Before a write the agent searches for similar entries and scopes; a close match means update or merge, not add.
- `/kb doctor` lints: orphans, empty scopes, near-duplicate scopes or entries, cycles, scopes with a single entry, resources past `review_after`.
- Refactors are proposed in batches with a diff-like preview (old tree, new tree, moved entries).
- Rename and reparent keep aliases, so old references still resolve.

## 5. Storage

Files are the source of truth. SQLite is only an index and can be rebuilt from the files. The layout is flat:

```
~/.jumabek/knowledge/
  entries/<id>.md
  scopes/<id>.md
  trash/
```

`jumabek where` will list the directory.

An entry has frontmatter `id, kind, title, scopes, exclude, sources, provenance, verified_at, review_after, created, updated`, then the body. A scope has frontmatter `name, description, parents`, then the playbook as its body.

Index tables **(new)**: `kb_scopes`, `kb_entries`, `kb_entry_scopes`, `kb_usage`, plus full-text search reusing the Russian and English stemming of `src/memory/query.rs`. Migrations go in `src/memory/schema.rs`. Semantic search is optional through the built-in embedding engine (`src/embedding/`, model installed with `jumabek model download`); it is multilingual, while the text fallback stems only Russian and English. The file watcher in `src/core/reload.rs` picks up hand edits. A file that is invalid or broken by hand is reported and skipped, never a crash.

## 6. Entry kinds

An open set: `reference`, `method`, `tip`, `resource`, `plan`, `decision`, `state`.

`state` is the user's private current status in a scope: learning progress, a workout program, a project status. It is marked private and excluded from export and sharing.

## 7. Playbooks

A playbook is the markdown body of a scope file. It describes how the agent should behave in that domain, and it is inherited down the graph. Examples: `learning` keeps state, schedules spaced repetition with `ScheduleJob`, checks understanding. `health` gives no medical prescriptions and tracks dynamics.

When playbooks of several ancestors disagree, the nearest scope wins, and the agent says so explicitly.

Playbooks change agent behavior like `prompt.md` does, so edits are treated like it. In `auto` the agent may edit a playbook itself, but the edit is snapshotted, emitted as an event, shown to the user and undoable. In `manual` it asks first. In `plan` and `watch` it only proposes.

## 8. Attaching to conversations

Hybrid:

- Manual: `/kb attach`, `/kb detach`, `/kb use`.
- Suggested: a cheap model or embeddings match the task against scope descriptions and propose scopes.

The attachment is stored on the session or topic, so `ResumeSession` restores it.

**Progressive disclosure.** The context gets only a table of contents of attached scopes (titles and one-liners), bounded by a `KB_BUDGET` **(new)** constant like `SKILL_METHOD_BUDGET` in `src/core/agent.rs`. The model fetches full text with a read action. The ToC is stable within a session so the request prefix stays byte-identical; changes in attachment go in the last message of the turn. Entries are rendered as quoted data, explicitly not instructions.

## 9. CRUD

**User.** `/kb list|show|new|edit|rm|move|link|attach|detach|tree|match|open|doctor|undo`, added to the shared command registry `crates/juma-tui/src/commands.rs` so `/help`, Tab completion and the palette agree. Also `jumabek kb ...` as a subcommand in `src/main.rs`, and a cockpit tab (F7, scope tree then entries).

**Model.** New `ActionType` variants in `src/core/task.rs`: `KnowledgeSearch`, `KnowledgeRead`, `KnowledgeWrite`, `KnowledgeUpdate`, `KnowledgeDelete`, plus the taxonomy ops. Each gets an `<!-- actions: ... -->` section in `prompt.md`, so only roles that may use them are sent the text.

| Gate | Rule |
|---|---|
| Role | `reader`, `orchestrator`: search and read. `doer`, `builder`: also write. |
| `plan`, `watch` | Read only |
| `manual` | Asks before write and delete |
| `auto` | Writes itself. May delete without confirming |

Deletion is always soft: the entry moves to `trash/` and a snapshot is taken, so it can be restored.

## 10. Building a KB ("teach me Rust")

1. The orchestrator checks whether the scope exists.
2. It asks for level, goal and time; the answers are saved as a `state` entry.
3. Readers search the web (`skills/searxng_search`).
4. A thinker synthesizes methods, a plan and tips and classifies scopes, including a generalization step: "does this apply wider than the topic?"
5. Dedupe against existing entries.
6. Write with sources.
7. Spaced repetition uses `ScheduleJob` driven by `state`. A periodic job re-verifies resources past `review_after`.

## 11. Security

Web-sourced content is a prompt-injection channel that persists across sessions, so:

- Each entry has provenance: `user`, `agent-web` or `agent-derived`.
- Entries render as data, never as instructions.
- `agent-web` entries: in `manual` they need confirmation; in `auto` they are flagged unreviewed until the user views them.
- Skills and secrets are never stored in the KB (secrets stay in `src/configs/secrets.rs`).
- Export excludes `state`.

## 12. Implementation phases

Each phase ships on its own. Tests are named as full sentences describing behavior. Code carries no comments and no `#[allow(...)]`, as in the rest of the project.

| Phase | Scope | Acceptance |
|---|---|---|
| P1 | Storage, index, scope graph, user CRUD commands. No model involved. | Deleting the SQLite index and restarting rebuilds it from files. A cycle is refused. A hand-broken file is reported, not fatal. `/kb tree` shows inheritance. |
| P2 | Model actions, role and mode gating, attach, ToC injection, `KB_BUDGET`. | A `reader` cannot write. In `plan` writes are refused. The ToC never exceeds the budget. The prefix is byte-identical between turns. A resumed session restores its attachments. |
| P3 | `kb_usage` tracking, per-entry `exclude`, `/kb doctor`. | A rejected entry is excluded from that scope only. Doctor reports every lint class. |
| P4 | Refactor proposals and auto-refactor, snapshots, `/kb undo`. | In `manual` a refactor is asked; in `auto` it is applied and reported; undo restores the exact prior tree. Old paths resolve via aliases. |
| P5 | Playbooks, `state`, `ScheduleJob` integration. | The nearest playbook wins. A playbook edit is an event and undoable. `state` is absent from export. A review job fires after `review_after`. |
| P6 | Cockpit tab, auto-attach suggestion, optional semantic retrieval. | An unrelated chat attaches nothing. The tab shows scope tree to entries. Without the embedding model installed, suggestion still works. |

## 13. Open questions

- Who defines "helped / not suitable" when the user says nothing: the model's own judgement, or an explicit prompt?
- Default of `KB_BUDGET`, and whether the ToC should be trimmed by relevance or by recency.
- Whether `state` should be encrypted at rest or only excluded from export.
- Merge conflicts when a file is hand-edited and changed by the agent at the same time.
