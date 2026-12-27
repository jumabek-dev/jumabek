# Changelog

## 3.4.0

Updating from 3.3.0 does not run the voice step: run `jumabek voice update` once after it.

### Added

- `jumabek voice update [--check] [--yes]` brings the voice parts `voice setup` installed to the
  versions this binary pins. It never touches your own servers, addresses, sections or models, adds
  no part you skipped and keeps the size of the recognition model. It shows old and new version,
  size, source and licence, asks once, installs beside the old version, tries the servers and only
  then edits the paths in `~/.jumabek/config.toml` (snapshot first). The version before is kept,
  older ones are removed. A new speaker model is never taken by `--yes`: it has its own question,
  because every voice must be enrolled again.
- `jumabek update` has the new binary run `voice update` after the swap; a failed voice step does
  not fail the update. `--check` also lists outdated voice parts as far as the running version
  knows. `--rollback` puts the voice settings back. `/update` in a session leaves voice alone and
  says what to run.
- The installers ask "Set up local voice now?" (default no) at the end of an interactive install,
  and run `voice update` when voice parts are already there. `JUMABEK_VOICE=yes|no` (and
  `--voice`, `--no-voice` in `install.sh`) answers it for unattended installs.

## 3.3.0

Local voice setup on Linux and macOS has not yet been tried on real machines. The installers and
`jumabek update` do not handle voice components yet: set them up with `jumabek voice setup`.

### Added

- `jumabek voice setup [stt|tts|speaker] [--yes] [--model small|medium|turbo]` sets up local voice
  from nothing: the whisper.cpp server and a model, Piper in a private Python with Russian, English
  and Kazakh voices, the speaker model, and on Windows ffmpeg if it is missing. It shows source,
  size and licence of every download, checks disk space, asks once, verifies pinned SHA-256, tries
  the servers with a real request and only then writes `~/.jumabek/config.toml` (comments kept,
  snapshot first). Your own server can be named instead; your settings are not replaced without a
  question. Every provider it will change (`stt_provider: groq -> local`, also with `--yes`) is
  printed before the download question. The configured whisper-server answers only under a random
  `--request-path` that is part of `stt_url`, because it allows any web origin and `/load` takes a
  file path; if you run your own, start it with `--request-path` too. Files are kept under `~/.jumabek/voice/` with a record of what was installed, and
  `doctor` reports each part. No macOS recognition download; macOS speech output on Apple silicon
  only. The speech server's `Origin` and `Host` checks and 64 KB body limit apply; it listens on
  127.0.0.1 only. Downloaded: piper-tts is GPL-3.0-or-later, voices CC0 and CC BY 4.0 (`issai`:
  ISSAI Kazakh_TTS dataset), ffmpeg GPL-3.0; see the README.
- Optional `[voice_servers.stt|tts|speaker]` sections (`command`, `args`, `dir`): an interactive
  session starts the local voice servers in the background and stops those it started, and only
  those, when it ends. The sections are read only from `~/.jumabek/config.toml`, never from a
  `config.toml` in the current folder. `jumabek doctor` shows whether each local server answers.
- Voice survives a speech recognition error, in the cockpit and in plain voice mode: one notice,
  then it keeps listening.

### Changed

- `message` is optional: the model writes it only when it addresses the person (the final answer, a
  question, something they need mid-task); working turns carry none and nothing is shown or spoken.
  The response schema no longer requires it. `prompt.md` changed (the installer asks before replacing
  an edited copy): it also tells the orchestrator to send anything that changes something (starting a
  program, opening a URL or an app, any shell command) straight to a doer instead of trying it first.
  The same prompt gives noise, sound tags and overheard speech a silent path (`is_done` with an
  empty `message`), forbids emoji in replies, keeps the speaker hint and its score out of replies,
  and forbids announcing steps or claiming a check that was never made.
- Message rhythm in `prompt.md`: a task with actions opens with one short line, the middle turns are
  silent, the last turn gives the result; an instant answer is just the answer. Results are
  reported as observed: a launch that exited cleanly is "started", not "opened", unless the window
  was checked.
- A read-only role that can spawn helpers (the orchestrator) sees a skill with no read-only method
  marked `"for_you": "delegate to a doer"`, and a skill with both kinds (the shell) marked
  `"read-only methods only; anything that changes something: delegate to a doer"`, in its still
  lazy skills list; a skill with only read-only methods and other roles' task objects are unchanged.

### Fixed

- Voice no longer reads emoji aloud ("smiling face with smiling eyes"): emoji, pictographs, flags, keycaps and their selectors are dropped from spoken text for both engines; the chat text is unchanged.
- Voice: knocks, taps and claps no longer open an utterance (an utterance needs about 240 ms of sustained voice and is not a decaying impact), and whisper noise output (tags like [музыка] or *смех*, subtitle credits, «Спасибо за просмотр», no_speech_prob above 0.6 together with avg_logprob below -1.0 on the local server) is dropped silently.

### Added

- Voice can tell who is speaking. `[agent] speaker_provider = "off" | "local"` (default `off`:
  nothing changes, nothing is loaded or sent), `speaker_url` (optional), `speaker_threshold`
  (default 0.45) and `speaker_margin` (default 0.15; the best score must beat the second person by
  this much). Without `speaker_url` the fingerprint is computed by a built-in engine (CAM++ run in
  Rust, loaded in the background when voice is turned on; the audio never leaves the process or
  touches the disk). If you used `speaker_provider = "local"` without `speaker_url` before, note that
  this no longer means `http://127.0.0.1:8091/v1/audio/embeddings`: run `jumabek voice setup
  speaker`, or set `speaker_url` to that address to keep your server; enrolled fingerprints stay
  valid. `jumabek voice setup speaker [--yes]` shows the source, size and licence note
  (Apache-2.0 weights, training data undisclosed, commercial use unconfirmed), asks, downloads the
  one pinned model and checks its size and SHA-256. A missing model gives one notice naming that
  command and speech goes on as unknown. With `speaker_url`, your own fingerprint server is used
  instead: `POST` multipart, field `file` (WAV PCM16 mono), answers `200 {"model":"<id>","embedding":[...]}` or a non-2xx with `{"error":{"message":"..."}}`.
  `/voice enroll <name>` (three phrases of 4 to 6 s) and `jumabek voice enroll <name> --file
  <wav>...` store the person's fingerprint (normalised mean), `/voice speakers` lists and `/voice
  forget <name>` deletes. Each recognised phrase gets `speaker: <name> (<score>)` or `speaker:
  unknown` as an unconfirmed hint in the last message of the turn (the request prefix is
  unchanged) and a line in the activity log. It only labels: no permission depends on it. Only
  vectors are stored (new tables `speakers`, `speaker_fingerprints`; never audio); a fingerprint
  of another model is never compared and you are told to enrol again. An engine or server that
  fails or is slower than 1 s after the text is ready gives an unknown speaker and one note.
  `[voice_servers.speaker]` is started only when `speaker_url` is set (one notice otherwise), and
  `doctor` reports the built-in engine or the server.
  The keys are config-file only, like `stt_*`. Defaults threshold 0.45 and margin 0.15 come from a
  benchmark of CAM++ (`campplus-zh_en-16k-192`, EER about 5.4%; ECAPA 7.8%, WeSpeaker ResNet34
  11.8%). Enrol with three phrases in different
  languages if you speak several. The licence of CAM++'s training data is unconfirmed.
- Voice can recognise speech locally. `[agent] stt_provider = "groq" | "local"` (default `groq`,
  nothing changes for existing configs) and `[agent] stt_url` (default
  `http://127.0.0.1:8080/v1/audio/transcriptions`) point voice at a whisper.cpp `whisper-server`
  (`whisper-server -m ggml-large-v3-turbo-q5_0.bin -l auto --host 127.0.0.1 --port 8080
  --inference-path /v1/audio/transcriptions`). With `local` no Groq key is needed or sent, the
  request timeout is 300 s, and an unreachable server is an error naming its host and port, never a silent
  fallback to Groq. Both keys are edited in `config.toml` only: `/set` and the model's
  `SetSetting` refuse them, so the model cannot redirect microphone audio.
- Voice can speak through a local server. `[agent] tts_provider = "system" | "local"` (default
  `system`, nothing changes for existing configs), `tts_url` (default
  `http://127.0.0.1:8090/v1/audio/speech`) and `tts_voices = { kk = "...", ru = "...", en = "..." }`.
  Contract so any engine can be plugged in: `POST {tts_url}` with JSON `{"model":"local","input":
  "<sentence>","voice":"<tts_voices entry, else the language code>","language":"kk|ru|en",
  "response_format":"wav"}`; `200` returns a WAV (PCM16 mono, any rate), an error is a non-2xx with
  `{"error":{"message":"..."}}`. Each reply is split into sentences, the language is chosen per
  sentence from its words (Kazakh letters in an ordinary word make it Kazakh; in a name alone they
  do not), and the first sentence plays while the next is synthesised (through
  `ffplay`, no temp files). A server that is down or answers badly gives one error naming the URL;
  the reply stays as text and nothing falls back to the system voice or a cloud. No proxies, no
  redirects, no credentials, 120 s per sentence. The keys are config-file only, like `stt_*`.
- The model can state the language of its reply: an optional `lang` (`"kk"`, `"ru"` or `"en"`) on
  the answer, asked for in `prompt.md` for the orchestrator and doer. It is carried to the voice in
  the cockpit and in terminal voice. With `kk` every Cyrillic sentence is spoken as Kazakh unless it is clearly Russian; with
  `ru` a sentence with a clear lowercase Kazakh word still is; Latin-only sentences are English in
  both. A missing, unknown or wrongly typed `lang` is ignored and never costs a retry, and a
  stated language that contradicts the script (`kk` for Latin-only text) is not trusted. Replies
  that do not come from the model (notices, permission questions, jobs) keep using the letters.
  Without `lang`, Kazakh sentences that open with a capitalised Kazakh word ("Қазір жасаймын.",
  "Рахмет!") or end in a question particle ("Сізге шай керек пе?") are now recognised.
- The local voice speaks numbers in the sentence's language, so no minus or degree sign is lost:
  negatives, temperatures (`-5°`, `−5 °C`, `+20°C`), percentages (`45%`, `2,5%`), clock times
  (`7:30`, `07:05`, `0:00`), decimals and ranges (`18–22°`). Russian agrees with the number (1
  градус, 2 градуса, 5 градусов, 21 градус; процент/процента/процентов), Kazakh is spelled in words
  with singular nouns (минус бес градус, қырық бес пайыз; "Цельсий" is dropped, Fahrenheit is
  named), English says degree/degrees and Celsius only when a C is written. A dash before a
  number is a minus when a degree or percent follows (also after a time: "18:00 -5°"), a range
  needs the same spacing on both sides of its dash and may have a sign on either end, with `-`, `–`,
  `…`, `..` or `...` between ("-3...-5°" is "от минус 3 до минус 5 градусов"). Space-grouped
  numbers ("12 000%", "1 250,5") are one number, `℃`/`℉`/`º` count as degrees, and a suffix after
  a unit ("50%-ный", "5°С-ден") keeps the text readable. Kazakh clock times: 7:30 "жеті жарым"
  (hours 1-12), otherwise a pair ("жеті қырық бес", "жеті нөл бес"), 7:00 "сағат жеті", and
  "Қазір 7:05" "жетіден бес минут өтті" (only when "қазір" leads straight to the time, with at
  most сағат, уақыт, тура, дәл, таңғы, түнгі, кешкі between, and the clause ends right after it;
  "Қазір кездесу 7:05" is the pair); a case suffix is attached ("7:30-да" "жеті жарымда"). A range
  does not repeat the preposition before it: after "от" or "с" it reads "от минус 5 до минус 10",
  after до, около, в, на, к and the like it reads "около 5, 7 градусов" (values joined by a comma,
  every minus and unit kept), in English "between … and …". "-10-15°" with a tight hyphen or en
  dash is read as a forecast, "от минус 10 до минус 15"; "-5…5°C" and "-5–5°" are not.
  Time ranges ("7:00-9:30") and scores ("счёт 2:10") are handled. Plain integers, dates, phone
  numbers, `GPT-4`, versions, IP addresses, file names and URLs are left alone. The system voice
  text is unchanged.
- The local voice no longer sends a Russian sentence to the Kazakh voice. In a Kazakh reply, or
  with `lang` `kk`, a sentence with no Kazakh evidence and clear Russian evidence (common Russian
  function words, Russian-only endings and prefixes, verbs in -ть) is spoken as Russian
  ("Приглушить свет, как обычно вечером?", "Включить свет?", "Хорошо."); words both languages use
  (да, а, бар, свет, температура, градус) and loanwords and names (Пароль, Камила) are not evidence, so Kazakh written without special letters stays Kazakh, and
  any Kazakh evidence in the sentence keeps it Kazakh.
- The local voice speaks a path as its file name (Windows, UNC, Unix, `~/`, quoted with spaces,
  inside code) and a link as its host only; the backslashes of Windows paths are no longer lost on
  the way. E-mail addresses, "и/или", "км/ч", "1/2" and dates are left alone. A file name or host
  stays one word that is not split, not renumbered and does not change the sentence language. The
  system voice text is unchanged.
- The local voice reads Latin words in Russian and Kazakh sentences. Piper's ru and kk voices could
  not read Latin, so brands, tech words, file names, hosts, e-mail addresses, acronyms and units
  are now spoken in Cyrillic just before the request: "Wi-Fi" "вай-фай", "WhatsApp-қа"
  "уатсапқа", "report.txt" "репорт точка тэ-икс-тэ", "example.com" "экзампл точка ком", "USB"
  "ю-эс-би", "5 GB" "5 гигабайт". The dot is "точка" in Russian and "нүкте" in Kazakh, JumaBek
  is "Джумабек" / "Жумабек". English sentences, the screen and the history are unchanged, and so is
  the system voice. `prompt.md` now asks the model to put file paths, file names and commands in
  backticks.
- Russian is also recognised in a Kazakh reply by predicates and participles ("Окно открыто.",
  "Свет горит.", "Сделано.", "Поставила таймер."), while everyday nouns that spoken Kazakh uses
  (окно, дверь, чайник) and nouns in -сть/сеть are not evidence. A code span holding a command or
  two paths is no longer shortened as one path.
- Recognised text has its line breaks and repeated spaces collapsed.

## 3.2.0

### Added

- The main agent now tells you when its sub-agents finish. If it is idle when a sub-agent reports
  (done, gave up, failed or stopped), it takes a short turn of its own and replies through the
  normal reply path of each front-end (a spoken reply in the cockpit, printed in the CLI); the turn is not logged as something you said. Sub-agents of inbox/Telegram threads and jobs are not covered. Reports close
  together share one turn; the turn cannot spawn sub-agents, and at most three run in a row
  until you write again. `[agent] report_subagents = false` (also `/set`) restores the old
  behaviour, where the report waits for your next message.
- `shell_executor` read-only methods `read_file`, `list_dir`, `stat`, `grep` and `pwd`: plain file
  reads with no shell, so plan and watch modes and the reader role can look at files.
  `execute_command` stays non-read-only.
- `telegram` method `peek` shows watched messages without clearing them (`drain` still clears).
- `[llm] structured_output = "auto" | "tool" | "json_schema" | "off"` (also per level under
  `[llm.intelligence.endpoints.<level>]`, and settable with `/set`). `auto` asks for a forced
  `agent_response` function call first, then a JSON-schema `response_format`, then plain prompting,
  stepping down when the endpoint refuses or keeps ignoring the parameters; the outcome is
  remembered per endpoint and model. The old boolean (`false` = `off`) still reads.
- Every unreadable model answer is recorded as an event with protocol, mode, endpoint host, model
  and the first 400 characters of the output.
- `jumabek doctor` shows the structured-output mode of each configured model.

### Fixed

- A model that answers in plain prose instead of the JSON format (common through routers that do
  not enforce a schema) no longer fails the turn with `[PARSE ERROR]`: after the corrective
  retries its text is delivered as the final reply, for the main agent and sub-agents alike.
  Truncated JSON still fails. Quick `complete` calls (query expansion) never send structured
  parameters.
- `jumabek update` no longer needs `sha256sum`, `shasum` or `certutil`: the download is checked
  with a built-in sha256, which fixes "no tool to check the download was found" on macOS.
- `shell_executor` read-only methods on Windows: forward-slash paths under verbatim (`\\?\`)
  directories failed with os error 123, and secret files (e.g. `secrets.toml`) could be read
  because the secret check did not split on `/`. `cd` with forward-slash paths failed there too.

### Security

- The `shell_executor` read-only methods refuse secret files (`secrets.toml`, `.env*`, `id_*`
  private keys, `*.pem`, `*.key`, `*.session`, `~/.ssh`, `~/.gnupg`, `~/.aws`, `.netrc`), also
  through symlinks, and `grep` skips them. They also refuse `/proc`, `/dev` and `/sys` (where
  `/proc/<pid>/environ` holds a skill's secrets) and Windows alternate data streams.

### Changed

- The skill templates in `docs/writing-skills.md` and `prompt.md` now include
  `ModuleMetadata.settings`; `docs/safety.md` lists the read-only methods of the bundled skills.

## 3.1.0

### Added

- Cockpit chat history: opening the cockpit now shows the last 20 messages of your conversation
  with the main agent, across all sessions (replies of sub-agents are left out), with the skill
  calls shown under the reply they belong to; skill calls do not count toward the 20. Scrolling up
  to the top loads the 20 before them, one request at a time, keeping the line you were reading in
  place, until a "start of history" line. Schema 18 adds `kind` and `label` to `messages`; older
  conversations keep their replies and typed messages but show no skill calls.
- Smart search without a special build: an embedding engine written in pure Rust (candle) now ships in
  every release and replaces the optional ONNX `retrieval` feature, which is gone. It uses
  `multilingual-e5-small`, so meaning-based search works in about 100 languages (the plain-text
  fallback still stems only Russian and English). The model (about 470 MB) is not bundled and is
  never fetched silently: `jumabek model status|download|remove` manages it, the installers and
  `jumabek update` ask once (a "no" is remembered until the pinned model changes), and
  `jumabek doctor` reports it. It is downloaded from a pinned Hugging Face revision and every file is
  checked by sha256. Remembered facts are now re-embedded when their text or the model changes
  (schema 17). `[memory] retrieval` now defaults to on and does nothing until the model is installed.
- Knowledge base: the similarity thresholds of smart search and scope suggestions were measured
  against the real `multilingual-e5-small` on a multilingual fixture and tightened (entries 0.83,
  scopes 0.82, best-hit band 0.03, median margin 0.04), so unrelated queries and tasks come back
  empty instead of with junk. A scope literally named in the task now comes first and is never
  pushed out by semantic hits, provided it is also reasonably close in meaning (0.76), so a task
  that merely contains a common word equal to a scope name no longer suggests it. With fewer than
  four scopes (no median to compare with) a scope needs 0.86 to be suggested.
- Cockpit input is multi-line: `shift+enter` adds a new line (`alt+enter` and `ctrl+j` work where
  the terminal cannot report shift+enter) and `enter` sends the whole text. Pasting multi-line text
  now lands in the input as one draft instead of sending each line as a message, including on
  Windows terminals that deliver a paste as a burst of keystrokes.
- Knowledge base: the agent may change the body of your own `state` entry (for example to advance
  `reviewed: N` in spaced repetition), like a playbook edit: `auto` applies it and shows the diff,
  `manual` asks with the diff, `plan`, `watch` and background `manual` runs refuse, and `/kb undo`
  restores the file exactly. Its title, scopes and kind, deleting it, and every other entry you
  wrote stay off limits.
- Knowledge base: if sealing a snapshot fails after a taxonomy change was written, the change is
  reported with a warning instead of as failed, and `/kb undo` of it needs `force`.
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
- Knowledge base, phase 3: the `KnowledgeUsage` action (orchestrator, doer, builder, your own
  roles; refused in `plan` and `watch`) reports `helped`, `did-not-fit` or `user-rejected` for an
  entry in a scope; the outcome is always recorded in the new `kb_usage` table (database schema
  16) and shown by `/kb usage <entry>`. A `user-rejected` report also hides the entry in that
  scope and below, nowhere else, through the write gate: free in `auto`, asked in `manual`
  (a no only records it), recorded without hiding in a background run, and never applied to an
  entry you wrote (the agent is told to suggest `/kb exclude`). `/kb exclude <entry> <scope>` and `/kb include` do the same
  by hand, and an exclusion now reaches the scope's descendants. `/kb edit <entry> review
  <YYYY-MM-DD|none>` sets the review date. `/kb doctor` also reports similar scopes and entries,
  single-entry scopes, entries past their review date and exclusions of vanished scopes.
- Knowledge base, phase 4: `/kb refactor` suggests taxonomy changes from the recorded usage (an
  entry that helped in some child scopes and did not fit in others gets an intermediate scope, or
  moves down into the one scope it fits; at least 3 recorded uses are needed) as a batch with a
  diff of the old and new tree, and `/kb refactor apply [id,id]` applies it. The model gets the
  `KnowledgeRefactor` action (doer, builder, your own roles): `apply` false only proposes, `apply`
  true is asked in `manual`, applied and reported in `auto`, refused in `plan` and `watch` and in a
  background run in `manual`. Every taxonomy change (scope new, rename, parent, link, between,
  merge, rm, a refactoring, an entry delete) first takes a snapshot of the knowledge files under
  `~/.jumabek/knowledge/snapshots/` (the latest 20 are kept); `/kb undo` restores the latest (refused,
  naming the files, if anything changed since the snapshot, so later entries are not lost;
  `/kb undo force` overrides) and `/kb snapshots` lists them. A refactoring you approve in
  `manual` applies exactly the suggestions you were shown. A write that fails half way is rolled back from the snapshot. Each
  change is an event in the activity log. The agent can no longer move, merge away or change which
  scopes show an entry you wrote, through merge, delete, reparent or a refactoring.
- Knowledge base, phase 5: a scope's body is its playbook, how to work in that domain. It is
  inherited down the tree, split into sections by heading, and where headings clash the nearest
  scope wins (ties between parents go to the first path alphabetically). The playbooks of attached
  scopes reach the model in the last message as data (2000 characters at most, separate from the
  table of contents); `KnowledgeRead` with `playbook:<scope>` gives a whole one. The new
  `KnowledgePlaybook` action (doer, builder, your own roles) replaces a playbook: applied in
  `auto` with the diff shown to you, asked with the diff in `manual`, refused in `plan`, `watch`
  and background runs in `manual`; it takes a snapshot, is an event and `/kb undo` reverses it.
  The agent may change any playbook this way, yours included, and `/kb undo` restores the file
  exactly. `/kb playbook show|set|clear` is yours.
- Entries of kind `state` are your private status (progress, a program): the agent may record
  them only from what it worked out, may not change, re-kind or delete the one you wrote (it
  proposes the change to you), and `/kb export [file]` (markdown of scopes, playbooks and entries) leaves
  them out. `/kb state [scope]` lists them.
- Spaced repetition and review jobs on the existing scheduler: `/kb remind <state entry>` adds a
  one-shot job at the next gap (1, 3, 7, 14, 30, 60 days by `reviewed: N` in the entry);
  `/kb review` and `KnowledgeSearch` with `review:due` list entries past their review date, and
  `/kb review schedule` adds a weekly job that re-verifies them. An agent update that re-checks an
  overdue entry moves its review date 90 days on.
- Knowledge base, phase 6: a cockpit view on `F7` (also `/kbview [scope]` and `/kb open [scope]`,
  and the command palette): the scope tree on one side (a scope under several parents is marked
  "also, see above" after its first appearance), the entries the selected scope sees on the other.
  When you start a task, the activity names scopes that may fit it (a word match against scope
  names, descriptions and entry titles, best three); nothing is attached, asked or sent to the
  model until you `/kb attach` one, it stays quiet in `watch` mode and in background runs, and
  `suggest = false` under `[knowledge]` turns it off. `/kb match <task>` shows the ranking on
  demand. No LLM call is involved; with the embedding model installed the match works by meaning
  (see below).
- Knowledge base, by meaning: with the embedding model installed, `KnowledgeSearch` and `/kb search`
  combine the word search with a meaning search (reciprocal rank fusion, with a similarity floor so
  unrelated entries are not returned), so an entry is found without sharing a word with the query, in
  any language the model knows: a Russian question finds an English, Japanese, Arabic or Kazakh
  entry. Entry and scope vectors are stored in the index keyed by model and text, are never
  recomputed for unchanged entries (also across reindexes) and are made in the background; an entry
  without a vector yet is still found by words. Hits must clear a similarity floor and sit close to
  the best hit; a scope you name in the task is always offered too. The cockpit keeps drawing and
  taking keys while the model loads or answers. Scope suggestions use the same vectors (falling back
  to the word match while they are not ready, and without a model everything works as before).
- Knowledge base: accept a suggestion in one action: `Ctrl-Y` in the cockpit, `/accept` or
  `/kb accept` anywhere (`/accept <scope>` for one of them) attaches exactly the scopes JumaBek
  suggested for your last task; with nothing suggested it says so. The status line now says how.
  `Ctrl-Y` no longer answers yes to a permission question by accident.

### Fixed

- An agent no longer loops forever repeating the same answer. In a long task that outgrew the
  context window the whole task was dropped, so the model forgot its own previous turns; now the
  newest whole iterations are kept and only the oldest are trimmed, and earlier iterations no
  longer resend the skills catalog. A turn of only `RespondToUser` with `is_done: false` counts as
  a stall like an empty one, the correction says so, an identical message several turns in a row
  adds a nudge, and after `MAX_IDLE_TURNS` (6) turns in a row that do nothing the run stops with
  "agent stuck repeating itself, stopped". The system prompt now also says that `RespondToUser`
  only displays text, that announcing a plan is not progress (the first real action goes in the
  same turn) and that a finished task is `is_done: true`.
- A scope attached to a conversation and later merged into another (or deleted into its parent)
  still shows in the table of contents instead of vanishing.
- `jumabek kb ...` prints a plain message and exits non-zero on an error instead of
  `ConfigError(...)`.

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
