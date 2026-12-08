# Changelog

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
