pub const MIC_SECONDS: u64 = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    Cockpit,
    Console,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Both,
    CockpitOnly,
    ConsoleOnly,
}

impl Scope {
    pub fn covers(self, surface: Surface) -> bool {
        matches!(
            (self, surface),
            (Scope::Both, _)
                | (Scope::CockpitOnly, Surface::Cockpit)
                | (Scope::ConsoleOnly, Surface::Console)
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Chat,
    Agents,
    Sessions,
    Settings,
    Skills,
    Interface,
}

impl Group {
    pub const ALL: [Group; 6] = [
        Group::Chat,
        Group::Agents,
        Group::Sessions,
        Group::Settings,
        Group::Skills,
        Group::Interface,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Group::Chat => "Chat & modes",
            Group::Agents => "Agents",
            Group::Sessions => "Sessions & memory",
            Group::Settings => "Settings & secrets",
            Group::Skills => "Skills & system",
            Group::Interface => "Interface",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Agents,
    Sessions,
    Backups,
    Waiting,
    Skills,
    Modes,
    Interfaces,
    Settings,
    Secrets,
    Speakers,
    Commands,
    Words(&'static [&'static str]),
}

pub struct Command {
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    pub args: &'static str,
    pub summary: &'static str,
    pub help: &'static str,
    pub needs: &'static str,
    pub group: Group,
    pub scope: Scope,
    pub source: &'static [Source],
}

impl Command {
    pub fn usage(&self) -> String {
        if self.args.is_empty() {
            format!("/{}", self.name)
        } else {
            format!("/{} {}", self.name, self.args)
        }
    }

    fn matches(&self, word: &str) -> bool {
        self.name == word || self.aliases.contains(&word)
    }
}

const NONE: &[Source] = &[];

macro_rules! command {
    ($name:expr, $aliases:expr, $args:expr, $summary:expr, $help:expr, $needs:expr, $group:expr, $scope:expr, $source:expr $(,)?) => {
        Command {
            name: $name,
            aliases: $aliases,
            args: $args,
            summary: $summary,
            help: $help,
            needs: $needs,
            group: $group,
            scope: $scope,
            source: $source,
        }
    };
}

pub const MODES: [(&str, &str); 4] = [
    (
        "plan",
        "only plans: reads and thinks, changes nothing (you approve the plan, then switch)",
    ),
    (
        "auto",
        "full autonomy: acts without asking, settings and secrets included",
    ),
    (
        "manual",
        "asks you before every command, risky action, setting or secret",
    ),
    (
        "watch",
        "observe only: reads, never changes anything and never interrupts you",
    ),
];

pub const GLOSSARY: [(&str, &str); 5] = [
    (
        "role",
        "what an agent is for: orchestrator (plans and delegates), reader, thinker, doer, builder",
    ),
    (
        "snapshot",
        "a saved copy of your settings and skills, made before a change; also called a backup",
    ),
    (
        "grant",
        "what a background job or an outside caller is allowed to use; it can never ask for more",
    ),
    (
        "preflight",
        "the safety check a new skill goes through in a container before it is installed",
    ),
    (
        "skill",
        "a plugin Juma uses to act (run commands, search, send messages); Juma writes missing ones",
    ),
];

const AGENT: &[Source] = &[Source::Agents];
const WAITING: &[Source] = &[Source::Waiting];

pub const COMMANDS: &[Command] = &[
    command!(
        "help",
        &["?"],
        "[command]",
        "what every command does",
        "Lists every command by topic. `/help <command>` explains one in full, for example \
         `/help attach`. Tab completes command names after the slash. Enter sends; Shift+Enter \
         (or Alt+Enter, Ctrl+J where the terminal cannot report Shift+Enter) adds a new line, \
         and pasted multi-line text stays in the input until you press Enter.",
        "",
        Group::Chat,
        Scope::Both,
        &[Source::Commands],
    ),
    command!(
        "mode",
        &[],
        "[plan|auto|manual|watch]",
        "how much Juma may do on its own",
        "Without an argument: the current mode and what each mode allows. With one: switch to it. \
         The mode applies to every agent, and a new session starts in the one set in the config.",
        "one of plan, auto, manual, watch; /mode alone explains them",
        Group::Chat,
        Scope::Both,
        &[Source::Modes],
    ),
    command!(
        "allow",
        &[],
        "[id]",
        "say yes to a waiting request",
        "Answers yes to a request that waits for permission. Without an id it answers the one on \
         screen. Ids are in /waiting.",
        "the id of a waiting request; /waiting lists them",
        Group::Chat,
        Scope::Both,
        WAITING,
    ),
    command!(
        "deny",
        &["refuse"],
        "[id]",
        "say no to a waiting request",
        "Answers no to a request that waits for permission. Without an id it answers the one on \
         screen. Ids are in /waiting.",
        "the id of a waiting request; /waiting lists them",
        Group::Chat,
        Scope::Both,
        WAITING,
    ),
    command!(
        "answer",
        &[],
        "[id] <words>",
        "answer a question in words",
        "Answers a question an agent asked you, in your own words. Without an id it answers the \
         question on screen. Ids are in /waiting.",
        "the answer after the id; /waiting lists the questions",
        Group::Chat,
        Scope::Both,
        WAITING,
    ),
    command!(
        "waiting",
        &["asks"],
        "",
        "what is waiting for you",
        "Lists permissions, questions and secrets that wait for you, with the id each one is \
         answered by.",
        "",
        Group::Chat,
        Scope::Both,
        NONE,
    ),
    command!(
        "quit",
        &["exit", "q"],
        "",
        "leave JumaBek",
        "Leaves. Agents that are still working pick up where they were the next time JumaBek \
         starts.",
        "",
        Group::Chat,
        Scope::Both,
        NONE,
    ),
    command!(
        "agents",
        &[],
        "",
        "who is working (cockpit: F5)",
        "Lists every agent, each under the one that started it, with its role (what it is for), \
         state and what it is doing. The first letters of an id are enough wherever an agent is \
         asked for.",
        "",
        Group::Agents,
        Scope::Both,
        NONE,
    ),
    command!(
        "attach",
        &[],
        "<agent>",
        "watch one agent live; what you type goes to it",
        "Streams one agent's steps, and sends it what you type until you /detach.",
        "an agent id or its first letters; /agents lists them",
        Group::Agents,
        Scope::Both,
        AGENT,
    ),
    command!(
        "detach",
        &[],
        "",
        "stop watching, back to the conversation",
        "Leaves the agent you attached to (or stops /watch).",
        "",
        Group::Agents,
        Scope::Both,
        NONE,
    ),
    command!(
        "watch",
        &[],
        "",
        "follow every agent's events as they happen",
        "Prints what every agent does, live, until /detach. In the cockpit the activity screen \
         (/activity) and /agents do this.",
        "",
        Group::Agents,
        Scope::ConsoleOnly,
        NONE,
    ),
    command!(
        "pause",
        &[],
        "<agent>",
        "hold an agent at its next checkpoint",
        "Holds an agent where it next checks in. /resume lets it carry on.",
        "an agent id or its first letters; /agents lists them",
        Group::Agents,
        Scope::Both,
        AGENT,
    ),
    command!(
        "resume",
        &[],
        "<agent>",
        "let a paused agent carry on",
        "Lets an agent that was paused go on working.",
        "an agent id or its first letters; /agents lists them",
        Group::Agents,
        Scope::Both,
        AGENT,
    ),
    command!(
        "stop",
        &[],
        "<agent>",
        "stop an agent and everything it started",
        "Stops an agent and every agent below it. This cannot be undone, so the cockpit asks first.",
        "an agent id or its first letters; /agents lists them",
        Group::Agents,
        Scope::Both,
        AGENT,
    ),
    command!(
        "sessions",
        &["topics"],
        "",
        "earlier topics (cockpit: F6)",
        "Lists the topics of earlier conversations, newest first. In the cockpit you can search, \
         read, resume and correct them there. A session id is the number after #.",
        "",
        Group::Sessions,
        Scope::Both,
        NONE,
    ),
    command!(
        "session",
        &[],
        "[resume|edit] <id> [new summary]",
        "read, resume or correct one topic",
        "`/session 3` reads session #3. `/session resume 3` goes back to it. \
         `/session edit 3 <text>` rewrites its summary (what Juma remembers about it).",
        "a session id (the number after #); /sessions lists them",
        Group::Sessions,
        Scope::Both,
        &[Source::Sessions, Source::Words(&["resume", "edit"])],
    ),
    command!(
        "memory",
        &[],
        "<words>",
        "search what is remembered (read only)",
        "Searches the facts Juma remembered and what was said in earlier sessions. It only reads.",
        "something to look for, for example /memory birthday",
        Group::Sessions,
        Scope::Both,
        NONE,
    ),
    command!(
        "project",
        &[],
        "[init|add|search|stale|log] [text]",
        "this folder's project notes (.jumabek/)",
        "`/project` shows the project found from the folder JumaBek was started in, the size of \
         its project.md, the notes by status and the index. `/project init` creates .jumabek/ \
         with a project.md to fill in. `/project add <title>: <body>` keeps a note of yours \
         (the agent never rewrites it). `/project search <words>` looks through the notes. \
         `/project stale <entry>` retires one. `/project log <text>` keeps a log line for 30 \
         days. The project is the folder JumaBek was started in.",
        "init, add, search, stale or log; /project alone shows the notes",
        Group::Sessions,
        Scope::Both,
        &[Source::Words(&["init", "add", "search", "stale", "log"])],
    ),
    command!(
        "kb",
        &["knowledge"],
        "[list|show|search|new|edit|exclude|include|usage|rm|restore|trash|move|link|unlink|scope|playbook|state|remind|review|export|attach|detach|attached|tree|match|accept|open|refactor|undo|snapshots|doctor|reindex] [text]",
        "the knowledge base: scopes and entries",
        "The knowledge base keeps what was learned about a domain, as files in \
         ~/.jumabek/knowledge, filed under scopes that form a tree (a scope can have several \
         parents). Attaching a scope sees the entries of its ancestors too. `/kb` shows the \
         counts. `/kb list [scope]` lists entries; `/kb show <entry>` reads one; `/kb search \
         <words>` looks through them. `/kb new <scope> [kind=<k>] <title>: <body>` adds one; \
         `/kb edit <entry> title|body|kind|source|review <text>` changes it (review takes \
         YYYY-MM-DD or none); `/kb exclude <entry> <scope>` hides it in one scope and below, \
         `/kb include` shows it again, `/kb usage <entry>` counts how it helped, did not fit or \
         was rejected; `/kb rm <entry>` moves it \
         to the trash and `/kb restore <entry>` brings it back. `/kb move <entry> <scopes>` \
         refiles it, `/kb link` and `/kb unlink` add or drop one scope. `/kb scope new|show|\
         rename|parent|link|between|merge|rm` reshapes the tree and keeps old paths working. \
         `/kb attach <scope>` puts that scope's table of contents (titles and one-liners, with \
         what it inherits) in front of the model for this conversation, `/kb detach <scope>` \
         takes it away, `/kb attached` lists them; a resumed session gets its attachments back. \
         `/kb tree [scope]` draws the tree, or one scope with what it inherits. `/kb refactor` \
         proposes taxonomy changes from how entries were used (a method that fits some sibling \
         scopes and not others gets an intermediate scope), as a batch with a diff; `/kb \
         refactor apply [id,id]` applies them. Before every taxonomy change a snapshot of the \
         files is taken: `/kb undo` restores the latest (refused when files changed since, \
         naming them; `/kb undo force` restores anyway), `/kb snapshots` lists them (the last 20 \
         are kept). `/kb doctor` \
         reports broken files, orphans, empty, single-entry and look-alike scopes, similar \
         entries and resources past their review date; `/kb reindex` rebuilds the search index \
         from the files. A scope's body is its playbook, how to work in that domain, inherited \
         down the tree with the nearest scope winning where headings clash: `/kb playbook show \
         <scope>` reads it, `/kb playbook set <scope>: <text>` replaces it (\\n is a new line, \
         undoable with `/kb undo`), `/kb playbook clear <scope>` empties it; a playbook you \
         wrote is never changed by the agent. An entry of kind `state` is your private status \
         (progress, a program): `/kb state [scope]` lists them, they are never exported. \
         `/kb remind <state entry>` schedules a background spaced-repetition review, `/kb \
         review` lists entries past their review date and `/kb review schedule` starts a weekly \
         job that re-checks them. `/kb export [file]` writes the knowledge as markdown without \
         state. `/kb match <task>` ranks the scopes that fit a task by their names, descriptions \
         and entry titles and attaches nothing; JumaBek also says which scopes may fit when you \
         start a task (never in watch mode or a background run; `suggest = false` under \
         [knowledge] turns it off), and `/kb accept` (Ctrl-Y in the cockpit) attaches what it \
         suggested. With the embedding model installed, `/kb search` and the suggestions also \
         work by meaning, across languages. `/kb open [scope]` is the cockpit view (F7).",
        "list, show, search, new, edit, exclude, include, usage, rm, restore, trash, move, link, \
         unlink, scope, playbook, state, remind, review, export, attach, detach, attached, tree, \
         match, accept, open, refactor, undo, snapshots, doctor or reindex; /kb alone shows the \
         counts and the usage",
        Group::Sessions,
        Scope::Both,
        &[Source::Words(&[
            "list",
            "show",
            "search",
            "new",
            "edit",
            "exclude",
            "include",
            "usage",
            "rm",
            "restore",
            "trash",
            "move",
            "link",
            "unlink",
            "scope",
            "playbook",
            "state",
            "remind",
            "review",
            "export",
            "attach",
            "detach",
            "attached",
            "tree",
            "match",
            "accept",
            "open",
            "refactor",
            "undo",
            "snapshots",
            "doctor",
            "reindex"
        ])],
    ),
    command!(
        "accept",
        &[],
        "[scope]",
        "attach the knowledge scopes just suggested (Ctrl-Y)",
        "When a task fits a knowledge scope, JumaBek says so in the status line and attaches \
         nothing. `/accept` (or Ctrl-Y in the cockpit, or `/kb accept`) attaches exactly the \
         scopes it named, for this conversation; `/accept <scope>` attaches only that one of \
         them. Without a suggestion it says so and changes nothing. Suggestions use meaning \
         when the embedding model is installed (any language) and plain words otherwise.",
        "one of the suggested scopes; without one all of them are attached",
        Group::Sessions,
        Scope::Both,
        NONE,
    ),
    command!(
        "secret",
        &[],
        "<set|list|remove|answer> [name]",
        "keys and tokens, typed hidden",
        "`/secret set llm` asks for the key in a hidden field and keeps it in secrets.toml, never \
         in config.toml and never shown in the chat. `/secret list` shows names only. \
         `/secret remove <name>` forgets one. Names: llm, llm.low, llm.medium, llm.high, voice, \
         skills.<skill>.<key>. Never type a key after the name.",
        "set, list, remove or answer; /secret list shows the names",
        Group::Settings,
        Scope::Both,
        &[Source::Words(&["set", "list", "remove", "answer"])],
    ),
    command!(
        "set",
        &[],
        "<path> <value>",
        "change a setting",
        "Changes one setting in config.toml after saving a snapshot (a backup you can /restore). \
         Only settings on the allow-list can be changed; /config lists them with their values. \
         In manual mode it asks you first.",
        "a setting path and its new value; /config lists the paths",
        Group::Settings,
        Scope::Both,
        &[Source::Settings],
    ),
    command!(
        "config",
        &[],
        "",
        "the settings that can be changed, and their values",
        "Shows every setting that /set can change, its current value, and the names of secrets \
         (never their values).",
        "",
        Group::Settings,
        Scope::Both,
        NONE,
    ),
    command!(
        "skills",
        &[],
        "",
        "the skills that are installed",
        "Lists the installed skills. A skill is a plugin Juma uses to act; when one is missing \
         Juma can write it, check it in a container (preflight) and install it, asking first.",
        "",
        Group::Skills,
        Scope::Both,
        NONE,
    ),
    command!(
        "doctor",
        &[],
        "",
        "check the environment: model, Docker, languages",
        "Checks that the model answers, that Docker is there (needed to build new skills safely), \
         and that Rust, Python and Node are found, and says what to fix.",
        "",
        Group::Skills,
        Scope::Both,
        NONE,
    ),
    command!(
        "backups",
        &[],
        "",
        "snapshots of the install, newest first",
        "Lists snapshots: copies of your settings and skills made before every change. \
         /restore <id> goes back to one.",
        "",
        Group::Skills,
        Scope::Both,
        NONE,
    ),
    command!(
        "restore",
        &[],
        "<backup>",
        "go back to a snapshot (asks first, default no)",
        "Goes back to a snapshot. What is installed now is saved first, so a restore can be \
         undone with another restore.",
        "a snapshot id; /backups lists them",
        Group::Skills,
        Scope::Both,
        &[Source::Backups],
    ),
    command!(
        "update",
        &[],
        "[check]",
        "update JumaBek to the latest release",
        "Looks up the latest release on GitHub, shows what changed and asks before installing it. \
         `/update check` only looks. A snapshot is taken first; restart JumaBek afterwards. \
         From a terminal, `jumabek update` does the same and then updates the voice parts \
         JumaBek installed, and `jumabek update --rollback` goes back to the version before. \
         Inside a session the voice parts are left alone: close JumaBek and run \
         `jumabek voice update`.",
        "nothing, or check",
        Group::Skills,
        Scope::Both,
        &[Source::Words(&["check"])],
    ),
    command!(
        "mic",
        &[],
        "",
        "microphone level check",
        "Listens for ten seconds and shows the level, to find out whether voice will hear you.",
        "",
        Group::Skills,
        Scope::Both,
        NONE,
    ),
    command!(
        "tree",
        &[],
        "",
        "skill tree, full screen (F2)",
        "The skills, jobs and agents as a tree.",
        "",
        Group::Interface,
        Scope::CockpitOnly,
        NONE,
    ),
    command!(
        "activity",
        &[],
        "",
        "what the agents did, with times (F3)",
        "A log of what every agent does: wall-clock time, who, what, and why something failed. \
         Up and down select a line; the full text is shown below the list.",
        "",
        Group::Interface,
        Scope::CockpitOnly,
        NONE,
    ),
    command!(
        "status",
        &[],
        "",
        "mode, roles, tokens, layout (F4)",
        "The work mode, which model each role (what an agent is for) uses, what the provider \
         counted, and what is hidden at this window size.",
        "",
        Group::Interface,
        Scope::CockpitOnly,
        NONE,
    ),
    command!(
        "kbview",
        &[],
        "[scope]",
        "knowledge scopes and their entries (F7)",
        "The knowledge base as a screen: the scope tree on one side (a scope under several \
         parents is listed under each, marked 'also' after the first), the entries the selected \
         scope sees on the other. Up and down select a scope, enter reloads it. `/kbview \
         <scope>` opens it on that scope. `/kb open` does the same; /kb tree and /kb list draw \
         it in the plain terminal.",
        "a scope name or path; without one the first scope is selected",
        Group::Interface,
        Scope::CockpitOnly,
        NONE,
    ),
    command!(
        "interface",
        &[],
        "<cli|voice>",
        "leave the cockpit for another interface",
        "Switches how Juma is shown: cli is plain text, voice speaks and listens (needs a Groq \
         key, /secret set voice, or a local whisper-server: [agent] stt_provider = \"local\"). Start with `jumabek` to get the cockpit back.",
        "cli or voice",
        Group::Interface,
        Scope::Both,
        &[Source::Interfaces],
    ),
    command!(
        "cli",
        &[],
        "",
        "switch to plain text",
        "Same as /interface cli.",
        "",
        Group::Interface,
        Scope::Both,
        NONE,
    ),
    command!(
        "voice",
        &[],
        "[enroll <name>|speakers|forget <name>]",
        "turn the microphone on or off; who is speaking",
        "Without an argument turns voice on or off. It needs a Groq key (/secret set voice) \
         or, with [agent] stt_provider = \"local\", a running whisper-server; /mic checks the \
         microphone first. `jumabek voice setup` installs local recognition and speech output \
         (it asks before downloading) and `jumabek voice update` keeps what it installed up to \
         date. Replies are spoken by the system voice, or with [agent] \
         tts_provider = \"local\" by a speech server at tts_url (needs ffplay). With [agent] \
         speaker_provider = \"local\" each phrase also gets a name label, computed inside \
         JumaBek (get the model once with `jumabek voice setup speaker`) or, if speaker_url \
         is set, by your own fingerprint server. `/voice enroll <name>` asks for three phrases of 4 to 6 \
         seconds and stores a fingerprint of that voice; `/voice speakers` lists who is \
         enrolled; `/voice forget <name>` deletes a person's fingerprint. The label is only \
         a hint to the model: it never grants or denies anything, and recordings are never \
         stored, only the fingerprint vectors.",
        "enroll, speakers or forget; a name for enroll and forget",
        Group::Interface,
        Scope::Both,
        &[Source::Words(&["enroll", "speakers", "forget"])],
    ),
];

pub fn find(word: &str) -> Option<&'static Command> {
    let word = word.trim_start_matches('/').to_lowercase();
    COMMANDS.iter().find(|c| c.matches(&word))
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Candidate {
    pub value: String,
    pub args: String,
    pub note: String,
}

impl Candidate {
    pub fn new(value: impl Into<String>, note: impl Into<String>) -> Candidate {
        Candidate {
            value: value.into(),
            args: String::new(),
            note: note.into(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hints {
    pub agents: Vec<Candidate>,
    pub sessions: Vec<Candidate>,
    pub backups: Vec<Candidate>,
    pub waiting: Vec<Candidate>,
    pub skills: Vec<Candidate>,
    pub settings: Vec<Candidate>,
    pub secrets: Vec<Candidate>,
    pub speakers: Vec<Candidate>,
}

fn words_of(list: &[&str]) -> Vec<Candidate> {
    list.iter().map(|w| Candidate::new(*w, "")).collect()
}

impl Hints {
    fn values(&self, source: Source, surface: Surface) -> Vec<Candidate> {
        match source {
            Source::Agents => self.agents.clone(),
            Source::Sessions => self.sessions.clone(),
            Source::Backups => self.backups.clone(),
            Source::Waiting => self.waiting.clone(),
            Source::Skills => self.skills.clone(),
            Source::Settings => self.settings.clone(),
            Source::Secrets => self.secrets.clone(),
            Source::Speakers => self.speakers.clone(),
            Source::Modes => MODES.iter().map(|(n, d)| Candidate::new(*n, *d)).collect(),
            Source::Interfaces => vec![
                Candidate::new("cli", "plain text"),
                Candidate::new("voice", "speak and listen"),
            ],
            Source::Commands => COMMANDS
                .iter()
                .filter(|c| c.scope.covers(surface))
                .map(|c| Candidate::new(c.name, c.summary))
                .collect(),
            Source::Words(list) => words_of(list),
        }
    }
}

fn sources_after(cmd: &Command, done: &[&str]) -> Vec<Source> {
    match (cmd.name, done) {
        (_, []) => cmd.source.to_vec(),
        ("session", ["resume" | "edit"]) => vec![Source::Sessions],
        ("secret", ["set" | "remove"]) => vec![Source::Secrets],
        ("secret", ["answer"]) => vec![Source::Waiting],
        ("voice", ["forget"]) => vec![Source::Speakers],
        _ => vec![],
    }
}

fn rank(query: &str, name: &str) -> Option<u8> {
    if query.is_empty() || name.starts_with(query) {
        Some(0)
    } else if name.contains(query) {
        Some(1)
    } else {
        let mut letters = name.chars();
        query.chars().all(|q| letters.any(|n| n == q)).then_some(2)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Command,
    Argument,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Completion {
    pub stage: Stage,
    pub start: usize,
    pub options: Vec<Candidate>,
}

impl Completion {
    pub fn apply(&self, line: &str, at: usize) -> Option<String> {
        let option = self.options.get(at)?;
        let kept: String = line.chars().take(self.start).collect();
        let more = match self.stage {
            Stage::Command => !option.args.is_empty(),
            Stage::Argument => true,
        };
        Some(format!(
            "{kept}{}{}",
            option.value,
            if more { " " } else { "" }
        ))
    }

    pub fn completes_on_enter(&self, line: &str, at: usize) -> bool {
        let Some(option) = self.options.get(at) else {
            return false;
        };
        let typed: String = line.chars().skip(self.start).collect();
        let typed = typed.to_lowercase();
        self.stage == Stage::Command && option.value.starts_with(&typed) && option.value != typed
    }
}

pub fn complete(line: &str, hints: &Hints, surface: Surface) -> Option<Completion> {
    let body = line.strip_prefix('/')?;
    let trailing = body.ends_with(char::is_whitespace);
    let words: Vec<&str> = body.split_whitespace().collect();
    let partial = if trailing {
        ""
    } else {
        words.last().copied().unwrap_or("")
    };
    let start = line.chars().count() - partial.chars().count();
    let query = partial.to_lowercase();

    if words.is_empty() || (words.len() == 1 && !trailing) {
        let mut found: Vec<(u8, usize)> = COMMANDS
            .iter()
            .enumerate()
            .filter(|(_, c)| c.scope.covers(surface))
            .filter_map(|(i, c)| {
                std::iter::once(c.name)
                    .chain(c.aliases.iter().copied())
                    .filter_map(|n| rank(&query, n))
                    .min()
                    .map(|r| (r, i))
            })
            .collect();
        found.sort();
        let options = found
            .into_iter()
            .map(|(_, i)| {
                let c = &COMMANDS[i];
                Candidate {
                    value: c.name.to_string(),
                    args: c.args.to_string(),
                    note: c.summary.to_string(),
                }
            })
            .collect();
        return Some(Completion {
            stage: Stage::Command,
            start,
            options,
        });
    }

    let cmd = find(words[0])?;
    let typed = &words[1..];
    let done = if trailing {
        typed
    } else {
        &typed[..typed.len() - 1]
    };
    let mut found: Vec<(u8, Candidate)> = Vec::new();
    for source in sources_after(cmd, done) {
        for candidate in Hints::values(hints, source, surface) {
            let by_value = rank(&query, &candidate.value.to_lowercase());
            let by_note = candidate
                .note
                .to_lowercase()
                .contains(&query)
                .then_some(3u8);
            if let Some(r) = by_value.or(by_note) {
                found.push((r, candidate));
            }
        }
    }
    found.sort_by_key(|(r, _)| *r);
    Some(Completion {
        stage: Stage::Argument,
        start,
        options: found.into_iter().map(|(_, c)| c).collect(),
    })
}

pub fn hint(line: &str, surface: Surface) -> Option<String> {
    let body = line.strip_prefix('/')?;
    let trailing = body.ends_with(char::is_whitespace);
    let words: Vec<&str> = body.split_whitespace().collect();
    let cmd = find(words.first()?)?;
    if !cmd.scope.covers(surface) {
        return None;
    }
    let typed = words.len() - 1;
    let tokens: Vec<&str> = cmd.args.split_whitespace().collect();
    let rest = tokens.get(typed.min(tokens.len())..).unwrap_or(&[]);
    let lead = if trailing { "" } else { " " };
    if typed > 0 && rest.is_empty() {
        return None;
    }
    let syntax = rest.join(" ");
    Some(if syntax.is_empty() {
        format!("{lead}{}", cmd.summary)
    } else {
        format!("{lead}{syntax}  {}", cmd.summary)
    })
}

fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = (diagonal + usize::from(ca != cb))
                .min(row[j] + 1)
                .min(above + 1);
            diagonal = above;
        }
    }
    row[b.len()]
}

pub fn closest(word: &str, surface: Surface) -> Option<&'static str> {
    let word = word.trim_start_matches('/').to_lowercase();
    if word.is_empty() {
        return None;
    }
    let near = |name: &str| {
        let d = edit_distance(&word, name);
        let loose = word.len() >= 3 && (name.starts_with(&word) || name.contains(&word));
        (d <= (word.chars().count() / 3).max(1) || loose).then_some(d)
    };
    COMMANDS
        .iter()
        .filter(|c| c.scope.covers(surface))
        .filter_map(|c| {
            std::iter::once(c.name)
                .chain(c.aliases.iter().copied())
                .filter_map(near)
                .min()
                .map(|d| (d, c.name))
        })
        .min_by_key(|(d, _)| *d)
        .map(|(_, name)| name)
}

pub fn unknown(word: &str, surface: Surface) -> String {
    let word = word.trim_start_matches('/');
    match closest(word, surface) {
        Some(near) => format!("unknown command /{word} — did you mean /{near}? (/help lists all)"),
        None => format!("unknown command /{word} (/help lists all)"),
    }
}

pub fn elsewhere(cmd: &Command, surface: Surface) -> String {
    match surface {
        Surface::Cockpit => format!("/{} is for the plain terminal: {}", cmd.name, cmd.help),
        Surface::Console => format!(
            "/{} is a screen of the cockpit: run `jumabek` (or restart with --interface tui) and \
             use it there. {}",
            cmd.name, cmd.summary
        ),
    }
}

pub fn usage_error(cmd: &Command) -> String {
    if cmd.needs.is_empty() {
        format!("usage: {}", cmd.usage())
    } else {
        format!("usage: {} — needs {}", cmd.usage(), cmd.needs)
    }
}

pub fn mode_lines(current: &str) -> Vec<String> {
    let mut lines = vec![format!("work mode: {current}")];
    for (name, what) in MODES {
        let mark = if name == current { "*" } else { " " };
        lines.push(format!("{mark} {name:<7} {what}"));
    }
    lines.push("/mode <name> switches".to_string());
    lines
}

fn list_row(cmd: &Command) -> String {
    let usage = cmd.usage();
    format!("  {usage:<34} {}", cmd.summary)
}

pub fn overview(surface: Surface) -> Vec<String> {
    let mut lines = vec![
        "Type / to see the commands; Tab completes the one selected, /help <command> explains it."
            .to_string(),
    ];
    for group in Group::ALL {
        let members: Vec<&Command> = COMMANDS
            .iter()
            .filter(|c| c.group == group && c.scope.covers(surface))
            .collect();
        if members.is_empty() {
            continue;
        }
        lines.push(String::new());
        lines.push(group.title().to_string());
        lines.extend(members.into_iter().map(list_row));
    }
    let other: Vec<&Command> = COMMANDS
        .iter()
        .filter(|c| !c.scope.covers(surface))
        .collect();
    if !other.is_empty() {
        lines.push(String::new());
        lines.push(match surface {
            Surface::Cockpit => "Plain terminal only".to_string(),
            Surface::Console => "Cockpit only (run `jumabek`)".to_string(),
        });
        lines.extend(other.into_iter().map(list_row));
    }
    lines.push(String::new());
    lines.push("Words used here".to_string());
    lines.extend(GLOSSARY.iter().map(|(w, d)| format!("  {w:<10} {d}")));
    lines
}

pub fn detail(word: &str, surface: Surface) -> Vec<String> {
    let Some(cmd) = find(word) else {
        return vec![unknown(word, surface)];
    };
    let mut lines = vec![cmd.usage(), format!("  {}", cmd.summary), String::new()];
    lines.push(cmd.help.to_string());
    if !cmd.needs.is_empty() {
        lines.push(String::new());
        lines.push(format!("Needs: {}", cmd.needs));
    }
    if !cmd.aliases.is_empty() {
        let names: Vec<String> = cmd.aliases.iter().map(|a| format!("/{a}")).collect();
        lines.push(format!("Also written: {}", names.join(", ")));
    }
    if !cmd.scope.covers(surface) {
        lines.push(String::new());
        lines.push(elsewhere(cmd, surface));
    }
    if cmd.name == "mode" {
        lines.push(String::new());
        lines.extend(mode_lines("-").into_iter().skip(1));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_two_commands_answer_to_the_same_name() {
        let mut seen = std::collections::HashSet::new();
        for c in COMMANDS {
            for name in std::iter::once(&c.name).chain(c.aliases) {
                assert!(seen.insert(*name), "/{name} is registered twice");
            }
        }
    }

    #[test]
    fn a_slash_alone_lists_every_command_of_the_surface() {
        let all = complete("/", &Hints::default(), Surface::Cockpit).unwrap();
        let wanted = COMMANDS
            .iter()
            .filter(|c| c.scope.covers(Surface::Cockpit))
            .count();
        assert_eq!(all.options.len(), wanted);
    }

    #[test]
    fn commands_that_start_with_the_letters_come_before_the_ones_that_only_contain_them() {
        let found = complete("/s", &Hints::default(), Surface::Cockpit).unwrap();
        let names: Vec<&str> = found.options.iter().map(|o| o.value.as_str()).collect();
        let first_loose = names
            .iter()
            .position(|n| !n.starts_with('s'))
            .unwrap_or(names.len());
        assert!(names[..first_loose].iter().all(|n| n.starts_with('s')));
        assert!(names[first_loose..].iter().all(|n| !n.starts_with('s')));
        assert!(names.contains(&"status") && names.contains(&"restore"));
    }

    #[test]
    fn letters_in_order_find_a_command_that_is_not_spelled_out() {
        let found = complete("/bkp", &Hints::default(), Surface::Cockpit).unwrap();
        assert_eq!(found.options[0].value, "backups");
    }

    #[test]
    fn the_hint_after_a_command_name_says_what_comes_next() {
        let shown = hint("/attach ", Surface::Cockpit).unwrap();
        assert!(shown.starts_with("<agent>") && shown.contains("watch one agent live"));
        assert!(hint("/attach a1b2 ", Surface::Cockpit).is_none());
        assert!(hint("/atta", Surface::Cockpit).is_none());
        assert!(
            hint("/attach", Surface::Cockpit)
                .unwrap()
                .starts_with(" <agent>")
        );
    }

    #[test]
    fn arguments_come_from_the_source_the_command_names() {
        let hints = Hints {
            backups: vec![Candidate::new("2026-01-01", "before update")],
            ..Hints::default()
        };
        let found = complete("/restore ", &hints, Surface::Console).unwrap();
        assert_eq!(found.stage, Stage::Argument);
        assert_eq!(found.options[0].value, "2026-01-01");

        let second = complete("/secret set l", &hints, Surface::Console);
        assert!(
            second.is_some_and(|c| c.options.is_empty()),
            "no names given"
        );
    }

    #[test]
    fn voice_completes_its_sub_commands_and_the_names_of_enrolled_voices() {
        let hints = Hints {
            speakers: vec![Candidate::new("Айбар", "enrolled voice")],
            ..Hints::default()
        };

        let words = complete("/voice ", &hints, Surface::Console).unwrap();
        let values: Vec<&str> = words.options.iter().map(|c| c.value.as_str()).collect();
        assert_eq!(values, vec!["enroll", "speakers", "forget"]);

        let names = complete("/voice forget ", &hints, Surface::Console).unwrap();
        assert_eq!(names.options[0].value, "Айбар");

        let enrolling = complete("/voice enroll ", &hints, Surface::Console).unwrap();
        assert!(
            enrolling.options.is_empty(),
            "a new name is typed, not picked"
        );
    }

    #[test]
    fn an_unknown_word_is_answered_with_the_closest_command() {
        let said = unknown("/atach", Surface::Cockpit);
        assert!(said.contains("did you mean /attach") && said.contains("/help lists all"));
        assert!(!unknown("/zzzzzz", Surface::Cockpit).contains("did you mean"));
    }

    #[test]
    fn help_lists_every_registered_command() {
        for surface in [Surface::Cockpit, Surface::Console] {
            let text = overview(surface).join("\n");
            for c in COMMANDS {
                assert!(
                    text.contains(&format!("/{}", c.name)),
                    "/{} is missing from the help of {surface:?}",
                    c.name
                );
            }
            for group in Group::ALL {
                assert!(text.contains(group.title()), "{}", group.title());
            }
        }
    }

    #[test]
    fn help_for_one_command_gives_its_long_text_and_where_to_get_ids() {
        let text = detail("attach", Surface::Console).join("\n");
        assert!(text.contains("/attach <agent>") && text.contains("/agents lists them"));
        let mode = detail("mode", Surface::Console).join("\n");
        assert!(mode.contains("full autonomy"));
    }

    #[test]
    fn every_command_that_takes_an_id_says_where_to_find_it() {
        for c in COMMANDS {
            if c.args.contains("<agent>")
                || c.args.contains("<id>")
                || c.args.contains("<backup>")
                || c.args.contains("[id]")
            {
                assert!(
                    c.needs.contains("lists") || c.needs.contains("list"),
                    "/{} does not say how to list its ids",
                    c.name
                );
            }
        }
    }

    #[test]
    fn the_modes_are_explained_one_line_each() {
        let lines = mode_lines("manual");
        assert!(lines[0].contains("manual"));
        for (name, _) in MODES {
            assert!(lines.iter().any(|l| l.contains(name)));
        }
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with('*') && l.contains("manual"))
        );
    }

    #[test]
    fn completing_puts_the_option_in_place_of_the_word_typed() {
        let found = complete("/att", &Hints::default(), Surface::Cockpit).unwrap();
        assert_eq!(found.apply("/att", 0).as_deref(), Some("/attach "));
        let found = complete("/wai", &Hints::default(), Surface::Cockpit).unwrap();
        assert_eq!(found.apply("/wai", 0).as_deref(), Some("/waiting"));
    }
}
