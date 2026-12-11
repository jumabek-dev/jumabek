# Safety

Self-improvement means running code that did not exist a minute ago. These controls are enforced by the core, in code, whatever the model decides. Where they overlap, the strictest one wins.

## Work modes

A work mode says how much the agent may do on its own. Set it with `[agent] mode`, `--mode` (`-m`) or `/mode`. The default is `manual`.

| Mode | Permission prompts | Safety rule match | Writes allowed |
|---|---|---|---|
| `manual` | You confirm every command, including work delegated to sub-agents in your session. Skill builds are put to you too. | You see it and decide. | Yes, once you confirm. |
| `auto` | None. Requests are granted at once. | Refused outright. Nobody is asked. | Yes. |
| `plan` | Nothing is changed, so nothing to confirm. It may still ask you a question. | Refused. | No. Only methods declared read-only run. |
| `watch` | Never. It may not ask you anything, request permission or request a wider grant. | Refused. | No. Read-only, and it may `Remember` what it saw. |

In `plan` and `watch`, writing a skill, scheduling a job, stopping or pausing one, and issuing an inbox key are refused too. Listing jobs is allowed.

There are no iteration caps: an agent works until it is done or you stop it. In `auto`, only the hard rules below stand between a command and your machine.

## Hard safety rules

`src/core/safety.rs` holds a static table of command patterns, matched on the command text. A match is rated medium or high. The categories are:

- recursive delete of a root or home directory (high), or of any directory tree (medium)
- filesystem or partition destruction, such as `mkfs`, `diskpart`, `format c:` (high)
- boot or registry modification, such as `bcdedit` (high)
- shutting down or rebooting the machine (high)
- a downloaded script piped straight into a shell (high)
- privilege escalation, force-killing processes, removing installed software, changing firewall rules, and rewriting git history or discarding work (medium)

The table is a substring match. It is a net for common mistakes, not a proof that a command is safe.

## Roles

Each agent has a role that limits what it may call, and the limit holds even if the model asks otherwise.

| Role | Calls |
|---|---|
| `orchestrator` | Read-only methods. Delegates the rest. |
| `reader` | Read-only methods. |
| `thinker` | None. |
| `doer` | Any method. |
| `builder` | Any method, and the only role that may write skills. |

Jobs and inbox runs act as a `doer`, or as a `builder` when their grant allows new skills. Role limits combine with the work mode.

## Read-only methods

Skills declare per method whether it is `read_only`. The default is false. `plan` and `watch` modes, and the `orchestrator` and `reader` roles, call only read-only methods. See [writing skills](writing-skills.md).

The bundled skills ship read-only methods so these modes have something to call:

| Skill | Read-only methods | Not read-only |
|---|---|---|
| `shell_executor` | `read_file`, `list_dir`, `stat`, `grep`, `pwd` | `execute_command` |
| `telegram` | `config`, `status`, `list_dialogs`, `read_chat`, `peek` | `login`, `submit_code`, `submit_password`, `watch`, `unwatch`, `drain`, `send_message` |
| `telegram_bot` | `config`, `status`, `whoami` | `serve`, `send` |
| `searxng_search` | `search`, `search_news` | none |

The `shell_executor` read-only methods never start a program and never pass the argument to a shell: they are plain file reads, so redirects, pipes and `;` in an argument are just odd file names. `read_file` refuses anything that is not a regular file. `execute_command` stays non-read-only, because a shell command can do anything. `peek` shows what `watch` collected without clearing it (`drain` clears it, so it is not read-only). The Telegram Bot API has no way to read a chat's history, so `telegram_bot` has nothing more to offer in these modes. Calling `whoami` while `serve` is running makes `serve`'s long poll error and retry (Telegram allows one `getUpdates` poller); no data is lost.

The `shell_executor` read-only methods refuse files that hold secrets (`secrets.toml`, `.env` and `.env.*`, `id_*` private keys, `*.pem`, `*.key`, `*.session` (a Telegram login), `.netrc`, and anything under `.ssh`, `.gnupg` or `.aws`), also when reached through a symlink, and `grep` skips them. They refuse `/proc`, `/dev` and `/sys` as well (`/proc/<pid>/environ` holds a skill's secrets), and on Windows any path with an alternate data stream (`secrets.toml::$DATA`). `list_dir` and `stat` still show their names.

## Grants

A grant is a list of skills the holder may call, plus a `new_skills` flag (may write skills). The old `risky` flag is gone; old configs that still carry it load. No grant can override a safety rule.

- **Jobs and inbox requests**, and their sub-agents, run unattended, with nobody to prompt. Their grant is fixed before they run. Approving a job means approving its list of skills, and separately whether it may write skills. Anything outside the grant is refused and reported. In `manual` mode, commands inside the grant run without asking; a safety-rule match, a skill build and a permission request are refused because nobody is there. In `auto` permission requests are granted; a safety-rule match is still refused.
- **Inbox grants** live in `config.toml` under `[inbox.grants.<name>]`. The grant belongs to the caller's token, never to the request, so a caller cannot widen its own rights by asking.
- **Sub-agents** inherit the grant that spawned them, narrowed further by their role. A spawned agent's skill grant is never wider than its parent's, and apart from the orchestrator no agent may spawn a role that can do more than it can.
- **Asking for more.** An agent can send `RequestGrant`, naming what it needs and why. A request inside the ceiling (`[grants] ceiling` in `config.toml`) that is not marked critical is settled by the main agent. A critical one goes to you if you are present, and up to whoever spawned the agent if you are not. Nothing at runtime can raise the ceiling: that takes editing the file and restarting. In `auto` the model changes any allowed setting (a skill's settings and `base_uri` included) without asking and tells you; in the other modes it asks first. Secrets work the same way: in `auto` the model can list, read, write and remove them in `secrets.toml` itself (`RequestSecret` with an `op`), a background run included, and the value stays out of events, the activity log, `Debug` output and what is written to memory; in the other modes it can only list names or ask you to type a value into a hidden field. The model cannot change grants, the ceiling, the inbox, preflight or safety settings through `SetSetting` either. `jumabek rights` lists every verdict.

The inbox is bound to `127.0.0.1` only. The address is a constant, with a test that fails if it changes. Each caller needs its own token (kept in `secrets.toml`, at least 24 characters).

## Decide rules

When an agent stops to ask for permission or to put a question, someone must answer with `Decide` (or you with `/allow`, `/deny` and `/answer`). Who may:

- only the agent that spawned the asker, or the root agent while you are present;
- anyone else is refused with `[DECIDE REFUSED]`;
- a turn that began on its own (a job, an inbox message, an urgent note to an idle root) has nobody present, so neither it nor anything it spawns may `Decide` for you.

In `manual` mode, a per-command confirmation, a safety-rule match, a skill-build approval, and a sub-agent's `PermissionRequest` or `PromptToUser` go to you as user-only requests. A permission shows as `? <agent id> the <role> wants to <action> (<risk> risk) — <details> · /allow <id> · /deny <id>`. A question shows as `? <agent id> the <role> asks: <message> [options] · /answer <id> <your answer>`. `/waiting` lists them. No agent, the orchestrator included, can answer them. The asking agent waits until you answer, and Stop cancels it. Requests are shown when the current root turn ends, because input is not read mid-turn.

A question that nobody answers in time is reported as unanswered, not as a refusal.

## Generated code

New skills are not trusted:

1. **Preflight.** The skill is built in a container, then run with no network, a read-only filesystem, capped CPU and memory, and dropped capabilities. Without Docker the build is refused, unless `allow_without_docker` is set.
2. **Validation.** Every declared method is called, plus one name the skill never declared. A skill that answers the two differently fails.
3. **Snapshot.** Every install is preceded by a snapshot. `jumabek backups` lists them and `jumabek restore <id>` rolls back. A rollback removes a skill that did not exist at that point, and is itself snapshotted first.

The container is a check, not a jail. It catches broken and misbehaving code before installation. It does not protect against a malicious build script in a dependency, because the binary that is finally installed is compiled natively afterwards. That is why the config section is called `preflight` and not `sandbox`.

## Processes and environment

Each skill runs in a Windows job object or a Unix process group that is killed as a unit, so a shell command it started does not outlive it when the skill is stopped. On Windows the children also end with the agent. On Unix a hard kill (SIGKILL) of the agent can leave children behind. A skill gets a stripped environment: only its own `[skills.<name>]` settings reach it, never the agent's credentials.
