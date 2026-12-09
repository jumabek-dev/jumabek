# Knowledge Base

Design for the Knowledge Base (KB). Nothing here is implemented yet. Names marked **(new)** do not exist in the repo; everything else is a real file, module or command.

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

Index tables **(new)**: `kb_scopes`, `kb_entries`, `kb_entry_scopes`, `kb_usage`, plus full-text search reusing the Russian and English stemming of `src/memory/query.rs`. Migrations go in `src/memory/schema.rs`. Semantic search is optional through the existing `retrieval` feature (`src/memory/retrieval.rs`). The file watcher in `src/core/reload.rs` picks up hand edits. A file that is invalid or broken by hand is reported and skipped, never a crash.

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

**User.** `/kb list|show|new|edit|rm|move|link|attach|detach|tree|doctor|undo`, added to the shared command registry `crates/juma-tui/src/commands.rs` so `/help`, Tab completion and the palette agree. Also `jumabek kb ...` as a subcommand in `src/main.rs`, and a cockpit tab (F7, scope tree then entries).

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
| P6 | Cockpit tab, auto-attach suggestion, optional semantic retrieval. | An unrelated chat attaches nothing. The tab shows scope tree to entries. Without the `retrieval` feature, suggestion still works. |

## 13. Open questions

- Who defines "helped / not suitable" when the user says nothing: the model's own judgement, or an explicit prompt?
- Default of `KB_BUDGET`, and whether the ToC should be trimmed by relevance or by recency.
- Whether `state` should be encrypted at rest or only excluded from export.
- Merge conflicts when a file is hand-edited and changed by the agent at the same time.
