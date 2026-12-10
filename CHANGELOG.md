# Changelog

## Unreleased

### Added

- Project notes, kept in the repo like a `.claude/` folder: `.jumabek/project.md` (yours) and
  `.jumabek/notes/` (one entry per file, with a generated `INDEX.md`). The project is found from
  the folder JumaBek starts in: the nearest `.jumabek/`, else the nearest `.git`; the home
  directory is never a project. `project.md` and the active part of the index (40 lines at most,
  pinned first) are sent as untrusted project data that cannot change permissions, mode, safety
  rules or settings.
- The `ProjectNote` action (add, update, supersede, stale, read, search) for the orchestrator and
  the doer. Writing is refused in `plan` and `watch`, asks you in `manual` and is refused in a
  background run there, and is allowed in `auto`. Notes you wrote are never changed by the agent.
  A gotcha or log past its `expires` date turns stale.
- `/project`, `/project init`, `/project add <title>: <body>`, `/project search`, `/project stale`
  and `/project log <text>` (a log line that expires in 30 days), and the project folder in
  `jumabek where`. Committing `.jumabek/` to git is up to you.
- Knowledge base, phase 1 (see `docs/knowledge-base.md`): files under `~/.jumabek/knowledge/`
  (`entries/`, `scopes/`, `trash/`) with a rebuildable SQLite index and Russian and English search.
  Scopes form a graph with several parents, a cycle check and limits under `[knowledge]`
  (`max_depth` 5, `max_parents` 3, `max_scopes_per_entry` 4). `/kb` (and `jumabek kb ...`) lists,
  shows, searches, adds, edits, soft-deletes, restores, moves and links entries, reshapes the scope
  tree (new, rename, parent, between, merge, rm; old paths keep resolving), draws `/kb tree`
  and runs `/kb doctor`.
- Knowledge base, phase 2: the model gets `KnowledgeSearch` and `KnowledgeRead` (orchestrator,
  reader, doer, builder, your own roles) and `KnowledgeWrite`, `KnowledgeUpdate`,
  `KnowledgeDelete` and `KnowledgeScope` (create, rename, reparent, insert_between, merge, delete;
  doer, builder, your own roles). The thinker has none. Writing is refused in `plan` and `watch`,
  asks you in `manual` (a web-sourced entry says so) and is refused in a background run there, and
  is free in `auto`, where a web-sourced entry is flagged unreviewed. Delete moves the entry to
  the trash. `/kb attach <scope>`, `/kb detach <scope>` and `/kb attached` keep scopes on the
  conversation; a resumed session gets them back. The table of contents of attached scopes and
  their ancestors (titles and one-liners, at most 2000 characters) goes in the last message as
  quoted data, never instructions; nothing is sent when nothing is attached. Database schema 15.

## 3.0.1

### Changed

- Every agent no longer reads the whole `prompt.md` on every turn. Sections of the file are marked
  for the roles that need them (`<!-- roles: builder -->`, `<!-- actions: SpawnAgent -->`,
  `<!-- all -->`; the notes at the top of `prompt.md` explain them), and each role is sent only its
  own. The parts about writing skills go to the builder alone, scheduling to the orchestrator, and
  a thinker gets little more than the answer format. The actions a role is told about follow from
  its powers, so they stay correct when a role changes. A role you define yourself
  still gets the whole file, and a `prompt.md` with no markers is sent whole to everyone, so an
  edited copy keeps working. Upgrades still never overwrite a `prompt.md` you have edited.
- The skills sent to an agent are only the ones it may call: a reader and the orchestrator see
  every skill's name and its read-only methods, a thinker none, and a job or sub-agent under a grant
  only the skills the grant names. Skills are listed in a fixed order, and a method with no argument
  text no longer carries an empty field.
- The `capabilities` an agent receives each turn list only the actions its role may use, and the
  core now refuses any other action from a built-in role with a `[ROLE ...]` result. A doer and a
  builder may spawn and message sub-agents and use the session topics; a reader and a thinker may
  use the board. Only the orchestrator and a doer may Remember.
- A provider that rejects structured output (`response_format`, as Ollama Cloud does) is no longer
  an error: the request is repeated without it, and the endpoint is not asked with it again for the
  rest of the session. A fallback no longer uses up one of the `retry_max_retries` attempts.

### Added

- Token use by role. `/status` in the cockpit and `jumabek tokens` show, per role, the turns and
  input and output tokens, the share of input the provider served from its cache, and the makeup of
  the last turn and of the average one: system prompt, skills, conversation and summaries, other. A
  figure the provider did not report is estimated here and marked `~`. Older databases gain the
  columns on first start (schema 13).

## 3.0.0

### Breaking changes

- `--mode` (`-m`) now means the work mode (`plan`, `auto`, `manual`, `watch`). The interface
  (`cli` or `voice`) moved to `--interface` (`-i`); `--voice` and `--cli` still work.
- The `Switch` action is removed, and so is automatic escalation to a higher model level. Each
  role has its own level; set it under `[roles.<name>]` and `[llm.intelligence]`.
- Iteration caps are gone. `max_iterations`, `group_iteration_budget`, `discussion_turns` and
  `carry_over_messages` in `[agent]` are ignored (the keys still load). An agent works until it is
  done or stopped. `max_fix_iterations` for skill builds remains.
- Commands now run according to the work mode. The default, `manual`, confirms every command.
- `MessageAgent` is now its own action; it was an alias of `AskAgent`.
- The `risky` grant flag is removed (old configs still load). No grant can override a safety rule.
- Database schema migrations v9 to v12 run automatically on first start.
- `jumabek agents` (the separate agents panel, which read the inbox's `/agents`) is retired and
  `--once` is gone. The command now only says where it went: the cockpit's agents view
  (`F5` or `/agents`), which needs no inbox. The `/agents` endpoint of the inbox is unchanged.

### Added

- Commands you can find without reading anything. Typing `/` lists the matching commands with
  their arguments and what they do; `Tab` completes the selected one, and then the values: agent
  ids (with role and state), session numbers (with titles), snapshot ids (with dates), waiting
  request ids, modes, secret names and setting paths. A dim hint after a command name shows what is
  still to come; `Esc` closes the list. The plain terminal completes and hints the same way, and
  the `ctrl-k` palette lists the same table. One registry holds every command (name, aliases,
  arguments, plain-language summary, long help), so the cockpit and the terminal support the same
  commands; the ones that only fit one of them (`/tree`, `/activity`, `/status`, `/watch`) say so.
- `/help` in both interfaces, grouped by topic and explaining the words it uses (role, snapshot,
  grant, preflight, skill); `/help <command>` gives the long text. `/mode` alone says what each mode
  allows. A word that is no command is never sent to the agent as a task: you get "unknown command
  /xyz — did you mean /abc? (/help lists all)". A command missing its argument prints its usage and
  where to find the value. `/doctor`, `/skills`, `/backups`, `/restore`, `/memory`, `/mic` and
  `/update` now work in the plain terminal too. The banner and the empty cockpit mention `/help`
  and Tab.
- `jumabek update` and `/update`: look up the latest GitHub release, show the changelog between
  your version and it, ask `[y/N]`, then install the way the installer does (release archive,
  checksum, snapshot first, program and `shell_executor` replaced by renaming the old one aside,
  which also works on Windows). `--check` only reports, `--yes` skips the question, `--rollback`
  goes back to the version before. From a source checkout it tells you to `git pull && cargo build
  --release`. Once a day at the start of an interactive session JumaBek prints `JumaBek X available
  — /update` when there is a newer release; a failed check is silent. The model has no action to
  update JumaBek.
- The activity log reads like a log: local time of day instead of seconds since start, plain words
  (`orchestrator: task failed (0.7 s): <reason>`) with the agent id dim, colours for done, failed,
  waiting and running, and the whole text of a selected line below the list. A run that failed, or
  gave up, now records why, so `/watch` and the agent stream show the reason too.
- No more hand-editing `config.toml` or `secrets.toml`. Keys are typed hidden (`/secret set <name>`,
  `jumabek secret set|list|remove`, or asked for by the agent through `RequestSecret`) and never
  shown in the chat, events, memory or logs. Ordinary settings change through `SetSetting`
  or `/set`, `/config`: in `auto` the model applies them and says so, in `manual` it asks you.
  Skills declare the settings they need; a missing one yields a setup request instead of a crash.
  A snapshot of `config.toml` is taken before every change (`/backups`, `/restore`). Changing
  Grants, the ceiling, inbox, preflight and safety settings stay out of reach, and a key a skill
  declares secret is never written to `config.toml`. In `auto` a job or inbox run may change
  settings too; in any other mode it cannot. In `auto` the model also has full control of
  secrets (`RequestSecret` with `op` = `get`, `set`, `remove` or `list`); its values are kept out of
  events, logs and memory. Elsewhere it can only list names or ask you to type one. A background
  run can never ask you to type one.
- Cockpit views for agents and sessions. Agents (`F5`, `/agents`): everybody under the one that
  started them, with role, state, current action and age; enter attaches, and then the agent's
  live stream (its reasoning included, which never appears in the conversation) is shown and what
  you type goes to it. `ctrl-p` pauses, `ctrl-r` resumes, `ctrl-x` stops (after a confirmation).
  Sessions (`F6`, `/sessions`): search, read, resume a topic, rewrite its summary (earlier wording
  is kept). Also `/doctor`, `/skills`, `/memory <query>`, `/backups`, `/restore <id>` (asks first,
  default no) and `/mic`, all listed in the palette and `/help`.
- Work modes `plan`, `auto`, `manual` (default) and `watch`: `[agent] mode`, `--mode`, `/mode`.
- Roles: `orchestrator`, `reader`, `thinker`, `doer` and `builder`, each with a model level and
  enforced limits. Override per role under `[roles.<name>]`.
- Per-method `read_only` flag for skills, in the SDK and the Python and Node helpers.
- Live control of running agents: `MessageAgent`, `AgentStatus`, `StopAgent`, `PauseAgent`,
  `ResumeAgent`, `AttachContext`, `NotifyParent`. Agents survive a restart.
- `AnswerAgent` for agent-to-agent questions, board claims, and `Decide` authorization.
- In `manual` mode, per-command confirmations, safety-rule matches, skill-build approvals and
  sub-agents' `PermissionRequest` and `PromptToUser` go to you as user-only requests
  (`/allow`, `/deny`, `/answer`, `/waiting`); agents cannot answer them. Unattended jobs and
  inbox runs (and their sub-agents): in `manual`, commands inside the grant run without asking,
  while a safety-rule match, a skill build and a permission request are refused; in `auto`,
  permission requests are granted and a safety-rule match is still refused.
- Terminal commands `/agents`, `/attach`, `/detach`, `/stop`, `/pause`, `/resume`, `/watch`,
  `/sessions`, `/session`, `/mode`, `/interface`.
- Context compression at `[llm] compress_at_percent` (70 by default).
- Topic-based sessions with summaries: `SearchSessions`, `ResumeSession`, `UpdateSessionSummary`.
- `[agent] history_days` (30 by default) prunes the record of ended agents.
- Rewritten README, plus `docs/writing-skills.md` and `docs/safety.md`.
