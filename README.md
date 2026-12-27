<p align="center">
  <img src="assets/readme/banner.svg" alt="JumaBek: an assistant that writes its own skills when it runs out of them" width="100%">
</p>

<p align="center">
  <a href="https://github.com/jumabek-dev/jumabek/releases"><img alt="release" src="https://img.shields.io/github/v/release/jumabek-dev/jumabek?color=b0302a&labelColor=2b2a26"></a>
  <img alt="license" src="https://img.shields.io/badge/agent-AGPL--3.0-1f6f6b?labelColor=2b2a26">
  <img alt="rust" src="https://img.shields.io/badge/written%20in-Rust-a8661a?labelColor=2b2a26">
  <img alt="platforms" src="https://img.shields.io/badge/Windows%20%C2%B7%20Linux%20%C2%B7%20macOS-2f5fa3?labelColor=2b2a26">
</p>

**JumaBek is an assistant that runs on your machine.** When it lacks a capability, it says so, writes the missing skill and checks it in a container before it installs. In the default mode you approve the build before it starts. It works with any OpenAI- or Anthropic-compatible endpoint.

<p align="center">
  <a href="#install"><b>Install</b></a> ·
  <a href="#modes">Modes</a> ·
  <a href="#how-it-works">How it works</a> ·
  <a href="#the-tree">The tree</a> ·
  <a href="#writing-a-skill">Write a skill</a> ·
  <a href="#safety">Safety</a> ·
  <a href="#known-limits">Known limits</a>
</p>

<p align="center">
  <img src="assets/readme/session.svg" alt="Illustrative session: no skill for the task, it asks, writes, checks and installs" width="760">
</p>

> *Juma is Friday in Kazakh. The one that came after Jarvis.*

## Install

<table>
<tr><td><b>Windows</b> (PowerShell)</td><td>

```powershell
irm https://raw.githubusercontent.com/jumabek-dev/jumabek/main/install.ps1 | iex
```

</td></tr>
<tr><td><b>Linux, macOS</b></td><td>

```bash
curl -fsSL https://raw.githubusercontent.com/jumabek-dev/jumabek/main/install.sh | bash
```

</td></tr>
<tr><td><b>From source</b></td><td>

```bash
cargo install --git https://github.com/jumabek-dev/jumabek jumabek
```

</td></tr>
</table>

At the end of an interactive install the installer asks whether to set up local voice (default no; sizes and licences are shown before anything is downloaded). For unattended installs answer it with `JUMABEK_VOICE=yes` or `JUMABEK_VOICE=no` (`install.sh` also takes `--voice` and `--no-voice`); `--yes` alone does not set voice up. Re-running an installer over an install that has voice parts runs `jumabek voice update` instead.

Everything lives under `~/.jumabek`. Set a key, then start:

```bash
jumabek                               # interactive session
jumabek "how many files here?"        # one task, then exit
```

Keys are typed, never edited into files. Type `/secret set llm` in a session (or run `jumabek secret set llm` from a shell) and the key is read hidden, straight into `secrets.toml`, and it is never shown in the chat. When a skill needs a key it asks for it the same way. In `auto` mode the agent may also read, write and remove secrets itself; in the other modes it can only list their names or ask you to type one. For automation, the `JUMABEK_API_KEY` environment variable still works.

## Updating

```bash
jumabek update              # shows what is new and what changed, asks, then installs
jumabek update --check      # only says whether a newer version exists
jumabek update --yes        # installs without asking (for scripts)
jumabek update --rollback   # goes back to the version before
jumabek voice update        # brings the voice parts JumaBek installed up to date (--check, --yes)
```

After replacing the program, `jumabek update` lets the new binary run `voice update` (with `--yes` if you gave it). It handles only what `jumabek voice setup` installed and your config still uses: your own servers, addresses and models are never touched, a part you skipped is not added, and the recognition model keeps its size. It shows old and new version, size, source and licence and asks once, installs beside the old version, tries the servers and only then points `config.toml` at the new one (snapshot first). The version before is kept, older ones are removed. A new speaker model means everybody has to enrol again, so `--yes` never takes it and it is asked about separately. If the voice step fails, the program update stands and it says what to run. `update --check` also lists outdated voice parts, as far as the running version can know: a newer release may pin others. `update --rollback` puts the voice settings of the version before back when it was that update which switched them, and otherwise says what to run. `/update` inside a session leaves the voice parts alone, because the running voice servers hold their files.

Inside a session the same is `/update` (and `/update check`). It looks up the latest GitHub release, prints the changelog entries between your version and that one, and asks `[y/N]`. It installs the way the installer does: the release archive for your system is downloaded and checked against its published checksum, a snapshot of your settings and skills is taken, and the program and the shipped `shell_executor` skill are replaced (the running program is renamed aside, not overwritten, so this works on Windows too; the old one is kept as `jumabek.exe.previous`). Restart JumaBek afterwards. If you run from a source checkout (`cargo run`, `target/`), `update` tells you to `git pull && cargo build --release` instead of touching the build.

Once a day, when you start an interactive session, JumaBek checks quietly and prints one line, `JumaBek X available — /update`, if there is a newer release. A failed check (no network) says nothing. The model cannot update JumaBek: there is no action for it.

Re-running the installer works too. It never overwrites your `config.toml` or `secrets.toml`. `prompt.md` is brought forward on the next start only if you have not edited it; otherwise you are told and nothing is overwritten.

**What it needs**

|                                             | Without it                                                    |
| ------------------------------------------- | ------------------------------------------------------------- |
| An OpenAI- or Anthropic-compatible endpoint | Nothing works.                                                |
| Docker                                      | New skills are refused, because they cannot be checked first. |
| ffmpeg                                      | Voice is unavailable. Typing still works.                     |

Rust, Python and Node are needed only to build skills in that language. Not sure about your setup? Run `jumabek doctor`. This is illustrative output, not a real run:

```text
$ jumabek doctor
  ok   LLM          http://localhost:11434/v1 · qwen3.5:4b
  WARN Docker       docker is installed but the engine is not running
       new skills are checked in a container before they touch your machine;
       without it building them is refused

  1 ok, 1 warning(s), 0 failure(s)
  JumaBek will run; the warnings above disable parts of it
```

## Modes

A work mode says how much JumaBek may do on its own and who has to say yes. Pick one with `/set agent.mode <mode>` (or by asking JumaBek), with `--mode` (`-m`) for one run, or with `/mode <name>` inside a session. `/mode` alone shows the current one and says what each allows.

| Mode                 | What it does                                                                                      |
| -------------------- | ------------------------------------------------------------------------------------------------- |
| `manual` (default) | You confirm every command before it runs, including work delegated to sub-agents in your session. |
| `auto`             | No permission prompts. A command that matches a hard safety rule is refused, and nobody is asked. |
| `plan`             | Read-only. It looks, thinks and writes a plan. It changes nothing.                                |
| `watch`            | Passive observation. Read-only, and it never interrupts you.                                      |

```bash
jumabek --mode plan "what would it take to clean up ~/Downloads?"
jumabek -m auto "rename the photos by date"
```

The interface is a separate setting: `--interface` (`-i`) takes `cli` or `voice`, and `/interface` switches inside a session.

## Commands

You do not need this page to find your way around. Type `/` and the commands that fit are listed with what they take and what they do; **Tab** completes the selected one, up and down pick, **Esc** closes the list. After a command name a dim hint shows what is still to come (`/attach` shows `<agent>`). **Tab** also completes the values: agent ids with their role and state, session numbers with their titles, snapshot ids with their dates, waiting request ids, modes, secret names, setting paths. The plain terminal (`--cli`) completes the same way and the cockpit's `ctrl-k` palette lists the same commands. In the cockpit `enter` sends, `shift+enter` adds a new line (`alt+enter` or `ctrl+j` where the terminal cannot report shift+enter), and pasted multi-line text stays in the input as one draft until you press `enter`. The cockpit opens with the last 20 messages of your conversation with the main agent (all sessions, skill calls under their reply); scroll up (`PgUp` or the wheel) to the top to load 20 more, until "start of history".

`/help` lists every command by topic (chat and modes, agents, sessions and memory, settings and secrets, skills and system, interface) and explains the words it uses (role, snapshot, grant, preflight); `/help <command>` explains one in full. A word that is no command is never taken for a task: you are told, with the nearest command. A command used without what it needs prints its usage and where to find the value.

The cockpit and the plain terminal share one list of commands. A few belong to one of them: `/tree`, `/activity`, `/status` and `/kbview` are cockpit screens, `/watch` follows every agent in a plain terminal; each says so where it does not apply.

| Topic | Commands |
| ----- | -------- |
| Chat and modes | `/help [command]` `/mode [plan\|auto\|manual\|watch]` `/allow [id]` `/deny [id]` `/answer [id] <words>` `/waiting` `/quit` |
| Agents | `/agents` `/attach <agent>` `/detach` `/pause <agent>` `/resume <agent>` `/stop <agent>` `/watch` |
| Sessions and memory | `/sessions` `/session [resume\|edit] <id>` `/memory <words>` `/project [init\|add\|search\|stale\|log]` `/kb [list\|show\|new\|exclude\|include\|usage\|scope\|playbook\|state\|remind\|review\|export\|attach\|detach\|tree\|match\|accept\|open\|refactor\|undo\|doctor\|...]` `/accept [scope]` (Ctrl-Y in the cockpit: attach the scopes just suggested; with the embedding model, `/kb search` and the suggestions work by meaning in any language) |
| Settings and secrets | `/secret <set\|list\|remove> [name]` `/set <path> <value>` `/config` |
| Skills and system | `/skills` `/doctor` `/backups` `/restore <backup>` `/update [check]` `/mic` |
| Interface | `/tree` `/activity` `/status` `/kbview [scope]` (cockpit F7: scope tree and entries) `/interface <cli\|voice>` `/cli` `/voice` |

The activity log (`F3`, `/activity`) shows the time of day, who did what in plain words (`orchestrator: task failed (0.7 s): <reason>`), and in colour whether it went well. Up and down select a line, and its whole text is shown below the list.

## Project notes

Like a `.claude/` folder, but for JumaBek: a project keeps what it should know in its own repo.

```
.jumabek/
  project.md                      your instructions; the agent never rewrites it
  notes/INDEX.md                  generated after every change; never edit by hand
  notes/2026-12-09-run-tests.md   one note per file
```

JumaBek finds the project from the folder it was started in: the nearest folder above with a `.jumabek/`, else the nearest with a `.git`. Your home directory (where `~/.jumabek` lives) is never a project. Each turn it is shown `project.md` and a short index of the active notes (at most 40 lines, pinned first), marked as untrusted project data: it is read as text and never changes permissions, the work mode, the safety rules or settings. The agent keeps notes with the `ProjectNote` action (commands, conventions, gotchas, decisions), updating a note rather than adding a second one, and retiring those that stopped being true. Writing a note is refused in `plan` and `watch` and asks you in `manual`. Notes you write with `/project add` are never changed by the agent. A gotcha or log with an `expires` date turns stale when it passes. `/project init` starts one; `jumabek where` prints the project found from the current folder. Whether to commit `.jumabek/` to git is your choice. See [docs/projects.md](docs/projects.md).

## How it works

Before building anything, it checks the skills it already has. If it still comes up short, this runs:

|   | Step                | What happens                                                                                    |
| - | ------------------- | ----------------------------------------------------------------------------------------------- |
| 1 | **Ask**       | It says there is no skill for the task. In `manual` mode it asks you, and only you, to approve the build. |
| 2 | **Write**     | A builder agent writes the skill, and the files go where the build expects them.                |
| 3 | **Build**     | Compiled or prepared in the skill's own language.                                               |
| 4 | **Preflight** | A container with no network, a read-only filesystem, capped resources and dropped capabilities. |
| 5 | **Validate**  | Every declared method is called and checked.                                                    |
| 6 | **Install**   | Snapshotted first, so it can be undone.                                                         |

Errors from steps 3 to 5 go back to the model, and it tries again, up to `max_fix_iterations` times.

JumaBek has no iteration cap on a task. An agent works until it is done or you stop it.

> [!NOTE]
> The step is called **preflight**, not sandbox, on purpose: it is a check, not a jail. See [Known limits](#known-limits).

## The tree

Everything it does, in one picture. Dashed nodes are the honest ones.

<p align="center">
  <img src="assets/readme/skill-tree.svg" alt="Skill tree: skills, self-build, mind, team, always on, guard" width="100%">
</p>

<details>
<summary><b>Skills</b> · one process per skill</summary>

<br>

Every skill is a separate process. It reads one JSON line on stdin and writes one JSON line on stdout. Write it in Rust, Python or Node. Drop the binary into `~/.jumabek/skills` and it is picked up at the next start. When a skill crashes, only that skill goes down. Methods can declare themselves read-only, which is what `plan` and `watch` rely on.

</details>

<details>
<summary><b>Mind</b> · memory, topics and model levels</summary>

<br>

- **Memory**: SQLite with full-text search in English and Russian. Facts can be pinned or scoped. Smart search by meaning is built into every release and works in about 100 languages (the plain-text fallback stems only English and Russian). Its model, `multilingual-e5-small` (about 470 MB), is not bundled: the installers and `jumabek update` ask once, and `jumabek model status|download|remove` manages it. Without it everything keeps working with text search.
- **Topics**: a conversation is split into sessions by topic, each with a title and a summary. The model can search them, go back to one, or correct a summary. `/sessions` lists them and `/session <id>` opens one.
- **Compression**: once the transcript fills `[llm] compress_at_percent` of the context budget (70 by default, 0 turns it off), the oldest part is summarised by the cheapest model instead of dropped.
- **Levels**: `[llm.intelligence]` names a `low`, `medium` and `high` model, and each can have its own endpoint and protocol. A role picks its level. See the next section.
- **Cost**: tokens are counted by the provider where it reports them and estimated locally where it does not (a figure marked `~` is an estimate). `/status` in the cockpit and `jumabek tokens` break them down by role (turns, input, output, the share served from the provider's cache) and show what the last turn and the average turn were made of: system prompt, skills, conversation and summaries, other. Input size is what a free or cheap provider limits, so each role is sent only the part of `prompt.md` and only the skills it can use, and the start of every request is kept byte-identical between turns so a provider's prefix cache can hit.
- **Editing `prompt.md`**: the file is split by role with marker lines, and each role is sent only its own parts. `<!-- roles: builder, doer -->` shows the text below it to those roles, `<!-- actions: SpawnAgent -->` shows it to roles that may use that action, `<!-- all -->` goes back to everyone, `<!-- doc -->` hides text from every model. A marker applies until the next one. A role you define in `[roles.<name>]` is sent the whole file with the markers removed, and a file with no markers is sent whole to everyone. Keep the markers when you edit, and put your own rules under `<!-- all -->` if every role should follow them.
- **Structured output**: `[llm] structured_output` is `auto` (default), `tool`, `json_schema` or `off`, and a level can override it under `[llm.intelligence.endpoints.<level>]` (roles follow their level). `tool` sends the answer schema as a forced function `agent_response` and reads the arguments back (on the Anthropic protocol this forced tool is the only structured path, so `json_schema` means the same); `json_schema` sends `response_format`; `off` relies on the prompt alone. `auto` tries them in that order and steps down only when the endpoint refuses (a 400 naming tools, `tool_choice`, `response_format` or the schema) or keeps returning unreadable answers, and remembers the result per endpoint and model until restart. This is what keeps answers readable through routers and proxies that do not enforce a schema. If a model still answers in plain prose after the two corrective retries, that text is delivered as the final reply (noted as `answered in plain text; structured output not followed`); cut-off JSON still fails the turn. Every unreadable answer is recorded as an event with the protocol, mode, endpoint host, model and the first 400 characters of the output. `jumabek doctor` shows the mode per model.
- **Sub-agent reports**: when a sub-agent of the main agent finishes, gives up or is stopped while the main agent is idle, the main agent takes a short turn of its own and tells you the outcome, as a normal reply of the main agent (shown, and spoken in the cockpit; printed in the plain CLI). It covers the main agent's own conversation: sub-agents of an inbox or Telegram thread, a job or a confined run have no screen to speak to and report only to their own task. Reports that arrive within a couple of seconds of each other are told in one turn. If the main agent is busy, it reads the report at its next step as before. That turn runs unattended, so in `manual` mode a command that needs your confirmation is refused rather than asked, and it cannot spawn new sub-agents, and at most three such turns run in a row until you write again. `[agent] report_subagents = false` (also `/set agent.report_subagents false`) switches it off, and the report then waits for your next message.
- **Pruning**: the record of an agent that has ended is kept for `[agent] history_days` (30 by default).

</details>

<details>
<summary><b>Team</b> · orchestrator, roles and live control</summary>

<br>

The root agent is the **orchestrator**. It plans, talks to you and delegates. It may only make read-only calls itself. Everything else goes to an agent it spawns, which has one of these roles:

| Role             | Level  | May do                                                    |
| ---------------- | ------ | --------------------------------------------------------- |
| `orchestrator` | high   | Delegates. Read-only calls only.                          |
| `reader`       | low    | Read-only calls only.                                     |
| `thinker`      | high   | Makes no tool calls. Drafts, compares, reviews.           |
| `doer`         | medium | Calls any method.                                         |
| `builder`      | high   | Calls any method and is the only role that writes skills. |

Set a role's level or model with `/set roles.<name>.level <level>` (or `.model`), or just ask JumaBek to; defining a new role is still done under `[roles.<name>]` in `config.toml`. Models come from `[llm.intelligence]`. A level with no model falls back to `[llm] model`, with a warning. A spawned agent's skill grant is never wider than its parent's, and apart from the orchestrator no agent may spawn a role that can do more than it can. Nesting stops at two levels.

Agents are not fire-and-forget. While one runs you can message it, ask for its status, stop, pause or resume it, attach new context, or let it notify its parent (the actions are `MessageAgent`, `AgentStatus`, `StopAgent`, `PauseAgent`, `ResumeAgent`, `AttachContext` and `NotifyParent`). Agents also share a task board and can ask each other questions (`AskAgent`, `AnswerAgent`). Running agents survive a restart and are told they were interrupted.

The same controls work in the cockpit (`F5`) and in a plain terminal: `/agents`, `/attach <agent>`, `/detach`, `/stop <agent>`, `/pause <agent>`, `/resume <agent>`, and `/watch` in a terminal. `jumabek agents` shows them live from a second terminal; it needs the inbox on (`jumabek inbox on`, then restart).

In `manual` mode, requests from sub-agents (a command to confirm, a safety-rule match, a skill build, a `PermissionRequest` or `PromptToUser`) come to you as a line. A permission looks like `? <agent id> the <role> wants to <action> (<risk> risk) — <details> · /allow <id> · /deny <id>`, and a question like `? <agent id> the <role> asks: <message> [options] · /answer <id> <your answer>`. `/waiting` lists them. No agent, the orchestrator included, can answer for you. The asking agent waits until you do, and Stop cancels it.

</details>

<details>
<summary><b>Always on</b> · reminders, cron, folder watches, inbox, voice</summary>

<br>

- Reminders, cron schedules and folder watches survive a restart.
- The inbox is a loopback-only HTTP endpoint on `127.0.0.1`, with per-caller tokens and grants.
- Jobs and inbox requests, and their sub-agents, run unattended: they cannot prompt you and stay inside their grant. In `manual` mode, commands inside the grant run without asking; a safety-rule match, a skill build and a permission request are refused because nobody is there. In `auto` permission requests are granted; a safety-rule match is still refused. No job can override a safety rule.
- Voice is optional. Run `jumabek mic` to test your microphone. The full round trip is not proven yet.
- Local voice in one step: `jumabek voice setup` walks through speech recognition, speech output and speaker recognition (`voice setup stt|tts|speaker` does one). For recognition and speech it offers the recommended choice (JumaBek downloads it and starts it with each session), your own server (only its address is asked; nothing is downloaded or started) or skip; speaker recognition is yes or no. Before downloading it lists every file with its source, size, licence and the total, checks the free disk space and asks once; every file is checked against a pinned size and SHA-256. `--yes` takes the recommended choice without asking; without a terminal and without `--yes` nothing is downloaded or changed. Files go to `~/.jumabek/voice/` in versioned folders, recorded in `voice/installed.json`; the system Python and `PATH` are never touched. After installing, each server is started on a spare port, asked to speak and recognise a sentence and stopped; only then are `[agent]` and `[voice_servers.*]` written to `~/.jumabek/config.toml` (comments kept, the file before saved as a snapshot, see `/backups`). Your own URL or an existing `[voice_servers.*]` section is not replaced without a separate question, and with `--yes` it is kept; an explicit `--model` does switch the recognition section setup itself wrote. Any provider that will change (for example `stt_provider: groq -> local`, `tts_provider: system -> local`, `speaker_provider: off -> local`) is printed before the download question, also with `--yes`. The recognition server that setup configures answers only under a random secret path, which is part of `stt_url`.

  **If you run your own `whisper-server`:** it answers every web origin (`Access-Control-Allow-Origin: *`) and accepts a form `POST` to `/load` with any file path, so a web page open in your browser can probe paths on your machine, swap the model or, on Windows, point it at a network (UNC) path. Start it with `--request-path /<long random string>` and put the same string in `stt_url`, for example `http://127.0.0.1:8080/<string>/v1/audio/transcriptions`.

  | Recognition model | Download | Word errors ru / en / kk | Per phrase |
  | :--- | ---: | :--- | ---: |
  | `small` (default) | 190 MB | 17 % / 15 % / 81 % | 2.3 s |
  | `medium` | 539 MB | 16 % / 9 % / 72 % | 7 s |
  | `turbo` | 574 MB | 9 % / 8 % / 43 % | 12 s |

  Measured on an i7-14700 (20 threads), one person's voice, language given, full context. Kazakh recognition is weak in all three. Pick with `--model`.

  Where the downloads are offered: Windows x64 (recognition, speech, ffmpeg if it is not on `PATH`; needs the [Visual C++ 2015-2022 runtime](https://learn.microsoft.com/cpp/windows/latest-supported-vc-redist)), Linux x64 (recognition needs glibc 2.34 and libgomp, speech glibc 2.28; install ffmpeg with your package manager), macOS on Apple silicon (speech only, macOS 14 or newer; recognition only through your own server). Intel Macs and other platforms: your own servers only. Missing prerequisites are explained, not installed.

  Downloaded components and their licences: [whisper.cpp](https://github.com/ggml-org/whisper.cpp) server and [ggml Whisper models](https://huggingface.co/ggerganov/whisper.cpp) (MIT); [python-build-standalone](https://github.com/astral-sh/python-build-standalone) CPython 3.11 (PSF and bundled library licences); [piper-tts](https://pypi.org/project/piper-tts/) (GPL-3.0-or-later), onnxruntime (MIT), numpy (BSD-3-Clause and others), protobuf (BSD-3-Clause), flatbuffers (Apache-2.0), packaging (Apache-2.0 or BSD-2-Clause), pathvalidate (MIT); [Piper voices](https://huggingface.co/rhasspy/piper-voices): `dmitri` (ru; CC0 dataset, finetuned from a base model on Hi-Fi TTS, voice of Cori Samuel, CC BY 4.0), `joe` (en; CC0), `issai` (kk; CC BY 4.0, [ISSAI Kazakh_TTS](https://github.com/IS2AI/Kazakh_TTS) dataset); the [ffmpeg 9.1 essentials build](https://github.com/GyanD/codexffmpeg) for Windows (GPL-3.0). They are separate programs JumaBek runs, not part of it.
- Speech recognition is Groq by default (needs a Groq key). To keep your audio on this machine, run a local [whisper.cpp](https://github.com/ggml-org/whisper.cpp) server and set `[agent] stt_provider = "local"` in `config.toml` (optional `stt_url`, default `http://127.0.0.1:8080/v1/audio/transcriptions`):
  `whisper-server -m ggml-large-v3-turbo-q5_0.bin -l auto --host 127.0.0.1 --port 8080 --inference-path /v1/audio/transcriptions`
  No Groq key is asked for or sent in that mode, and there is no fallback to Groq if the server is down. These two keys are not settable with `/set` or by the model, so the model cannot redirect your microphone audio. The local client ignores `HTTP_PROXY`-style variables and does not follow redirects, and voice does not start if `config.toml` cannot be read. Changing either key while voice is on has no effect until you turn voice off and on. On a CPU a short phrase can take tens of seconds.
- Speech output is the operating system voice by default (`[agent] voice_name` picks it). To use any engine instead, run a small HTTP server and set `[agent] tts_provider = "local"` (optional `tts_url`, default `http://127.0.0.1:8090/v1/audio/speech`, and per-language voices such as `tts_voices = { kk = "...", ru = "...", en = "..." }`). JumaBek splits each reply into sentences, picks `kk`, `ru` or `en` for each one from its letters (the model also states the language of each reply in an optional `lang` field, and that settles Kazakh sentences that open with a capitalised word; text that does not come from the model, such as notices, uses the letters alone), spells temperatures, percentages, clock times and decimals out in the sentence's language so a minus or a degree sign is never lost ("-5°" becomes "минус 5 градусов", "қырық бес пайыз", "minus 5 degrees"; ranges such as "-3…-5°" and Kazakh clock forms such as "жеті жарым" are handled; the system voice gets the text unchanged), says a file path as its file name and a link as its host only ("C:\Users\docs\report.txt" becomes "report.txt", "https://example.com/a" becomes "example.com"; the text on screen is not changed), spells Latin words in Russian and Kazakh sentences in Cyrillic since those voices cannot read Latin ("Wi-Fi" becomes "вай-фай", "report.txt" becomes "репорт точка тэ-икс-тэ"), plays the first as soon as it is ready while the next is synthesised, and plays through `ffplay` (part of ffmpeg, which voice already needs). The server contract is:
  `POST {tts_url}` with JSON `{"model":"local","input":"<one sentence>","voice":"<tts_voices entry for the language, else the code>","language":"kk|ru|en","response_format":"wav"}`; success is `200` with a WAV body (PCM 16-bit, mono, any sample rate), failure is a non-2xx status with `{"error":{"message":"..."}}`. Requests take up to 120 s each. If the server is down or answers badly you get one error naming the URL and the reply stays as text; nothing falls back to the system voice or a cloud. The keys are not settable with `/set` or by the model, the client ignores proxy variables, follows no redirects and sends no credentials; changing them takes effect after turning voice off and on.
- JumaBek can start these local servers itself. Add any of `[voice_servers.stt]`, `[voice_servers.tts]` and `[voice_servers.speaker]` to `~/.jumabek/config.toml` (these sections are read only from there, even when a `config.toml` in the current folder is the active one, so a folder you did not write cannot make JumaBek run a command; a section elsewhere is ignored with a notice, while the provider and URL come from the active config) with `command`, `args` (a list) and optionally `dir` (the working directory). No shell is involved: nothing is expanded except a leading `~/` in `command` and `dir`. `command` must be an absolute path or a bare program name (looked up in the absolute entries of `PATH`), and `dir` must be absolute; anything else is refused with a notice, and `doctor` says why. Without `dir` the server runs in the folder of an absolute `command`, otherwise in `~/.jumabek`, never in the folder JumaBek was started in, so relative `args` resolve from there. A server is started when an interactive session starts (cockpit, cli or voice; not one-shot tasks or subcommands), only if its provider is `"local"` and its URL points at this machine (`[voice_servers.speaker]` additionally only when `speaker_url` is set, since the built-in engine needs no server; otherwise one notice says so), and the interface does not wait for it: a phrase spoken before the model has loaded is not recognised. If something already listens on that address it is yours: JumaBek uses it and never stops it. A server JumaBek started is stopped with its whole process tree when the session ends, is restarted at most 3 times if it dies, and writes to `~/.jumabek/logs/voice_server_<stt|tts|speaker>.log`. It gets a minimal environment without any JumaBek key. If JumaBek itself is killed, Windows stops those servers too; on Linux and macOS they are stopped on a normal exit, SIGTERM, SIGHUP and a Ctrl-C that ends JumaBek, but survive SIGKILL or a crash. These sections cannot be set with `/set` or by the model, changing them needs a restart, and `jumabek doctor` shows whether each local server answers. A recognition error does not turn voice off, in the cockpit or in plain voice mode: it is shown once, not again until a phrase has worked, and listening goes on.
  ```toml
  [voice_servers.stt]
  command = "/opt/whisper/whisper-server"
  args = ["-m", "/opt/whisper/ggml-medium-q5_0.bin", "-l", "auto", "--host", "127.0.0.1", "--port", "8080", "--inference-path", "/v1/audio/transcriptions"]
  ```
- Voice can tell who is speaking (off by default): download the speaker model once with `jumabek voice setup speaker` and set `[agent] speaker_provider = "local"`. The engine is built in: it computes the fingerprint inside JumaBek, nothing is sent anywhere and the audio is never written to disk. `voice setup speaker` shows what it will fetch (CAM++, 28 MB, from the sherpa-onnx releases on GitHub; Apache-2.0 weights, training data undisclosed, so commercial use is unconfirmed), asks first (`--yes` skips the question), checks the size and SHA-256 and puts the file under `~/.jumabek/models/speaker-campplus/`. Without the model you get one notice naming that command and speech goes on with an unknown speaker. The model is loaded in the background when voice is turned on. To use your own fingerprint server instead, set `speaker_url` (then the built-in engine is not used). Note for earlier setups: `speaker_provider = "local"` without `speaker_url` no longer means `http://127.0.0.1:8091/v1/audio/embeddings`; either run `jumabek voice setup speaker`, or set `speaker_url` to that address to keep your server. Enrolled fingerprints stay valid. Its contract: `POST` multipart with the field `file` (WAV, PCM 16-bit mono) answers `200 {"model":"<id>","embedding":[...]}`, or a non-2xx with `{"error":{"message":"..."}}`. Teach it a voice with `/voice enroll <name>` (say three phrases of 4 to 6 seconds) or `jumabek voice enroll <name> --file a.wav b.wav c.wav`; `/voice speakers` lists who is enrolled and `/voice forget <name>` deletes a person. Each phrase is compared with the stored fingerprints (cosine similarity). The best match gives a name only if it reaches `speaker_threshold` (0.45) and beats the second person by `speaker_margin`; otherwise the speaker is unknown. The model sees a line such as `speaker: Айбар (0.82)` or `speaker: unknown` in the turn's message, marked as an unconfirmed hint, and it shows in the activity log. It is a label only: no permission, mode or safety rule depends on who the voice seems to be. Only the fingerprint vectors are stored (never audio, not in the database, not in temp files, not in logs), a fingerprint made by another model is never compared with the current one, and after a model change you are told to enrol again. If the engine or server fails or is slower than 1 s after the text is ready, the phrase counts as unknown and you get one note. The `speaker_*` keys are not settable with `/set` or by the model, the client ignores proxy variables and follows no redirects. The defaults (threshold 0.45, margin 0.15) were measured with CAM++ (`iic/speech_campplus_sv_zh_en_16k-common_advanced` through sherpa-onnx, model id `campplus-zh_en-16k-192`, EER about 5.4%), and the built-in engine reports the same model id, so fingerprints enrolled with a server of that model stay valid. If you speak several languages, enrol with three phrases in different ones (for example kk, ru, en): enrolling in one language lowers the scores of the others. The licence of CAM++'s training data is unconfirmed (the weights are Apache-2.0).

</details>

## Writing a skill

One line in, one line out:

```jsonc
// → request, one line on stdin
{"id":1,"method":"execute","params":"{\"method\":\"execute_command\",\"args\":\"ls\"}"}

// ← response, one line on stdout
{"id":1,"payload":{"Output":{"Text":"file1.txt\nfile2.txt"}}}
```

The request methods are `execute`, `get_metadata`, `health_check` and `available_methods`. Language does not matter: the protocol is the contract, not the runtime. Details, the SDK and the Python and Node helpers: [`docs/writing-skills.md`](docs/writing-skills.md).

## Safety

<details>
<summary><b>What stands between generated code and your machine</b></summary>

<br>

- **Hard rules stop dangerous commands.** Recursive deletes, disk formatting, shutdown, a download piped into a shell and similar patterns are matched by the core, not by the model. In `manual` mode you decide. In `auto`, `plan` and `watch` they are refused outright.
- **The work mode decides who is asked.** `manual` confirms every command. `auto` never asks. `plan` and `watch` only run methods declared read-only.
- **New code is tested before it is installed.** A new skill is checked in a container first.
- **Every install is snapshotted.** Installs can be undone with `jumabek backups` and `jumabek restore <id>`.
- **Grants do not widen.** A spawned agent's skill grant is never wider than its parent's, and apart from the orchestrator no agent may spawn a role that can do more than it can.
- **Skills are grouped with their parent.** Each skill runs in a Windows job object or a Unix process group, killed as a unit when the skill is stopped. On Windows its children also end with the agent. On Unix a hard kill (SIGKILL) of the agent can leave children behind.

More: [`docs/safety.md`](docs/safety.md).

</details>

## Known limits

> [!WARNING]
> - **Autonomous modes act without asking.** In `auto` only the hard safety rules stop a command. Everything they do not match runs.
> - **Confirmations wait for the end of the turn.** Input is not read while the root agent is mid-turn, so requests in `manual` mode are shown when that turn ends.
> - **The container is a check, not a jail.** Preflight catches broken skills. It does not stop a malicious build script inside a dependency.
> - **A local model connecting is not a local model working.** Small local models often fail the JSON action format the agent loop depends on.
> - **Voice is half proven.** The full round trip has not been proven end to end.
> - **Parallelism helps across skills, not within one.** Independent skills run side by side. A single skill handles one call at a time.
> - **The project is the folder JumaBek was started in.** A `cd` made inside `shell_executor` is not followed, and there is no `/cd`.

## License

| Part   | License           |
| ------ | ----------------- |
| Agent  | AGPL-3.0          |
| SDK    | MIT or Apache-2.0 |
| Skills | MIT               |

Contributions require a [CLA](CONTRIBUTING.md).
