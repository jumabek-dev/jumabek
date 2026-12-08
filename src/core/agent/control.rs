//! Steering a running agent from outside: the mailbox it reads at its
//! checkpoints, the instructions that go into it, and the stop / pause / resume
//! that reach it — and everything underneath it — without waiting for it to
//! finish.

use super::*;
use crate::core::agents::Kind;
use crate::core::events::{Event, EventKind, Subscription};
use crate::core::mailbox::{Mail, MailKind, NewMail, Priority, SYSTEM, USER};
use crate::core::task::LlmMessage;

/// Up to this many tokens of what an agent did are handed over as they are.
/// Beyond it, the agent that did them writes a short account of its own.
pub(super) const STATUS_RAW_TOKENS: usize = 4_000;

/// What a model is shown when it is asked to account for itself: the tail end
/// of its own steps, which is the part that says where it is.
const STATUS_INPUT_CHARS: usize = 60_000;

/// What is kept of one step in the record. The full output is in the
/// transcript; the record is for watching.
const EVENT_TEXT_LIMIT: usize = 4_000;

/// How long a skill call is given to notice it was stopped, and kill its own
/// process, before the agent stops waiting for it.
const STOP_GRACE: std::time::Duration = std::time::Duration::from_secs(3);

pub(super) const STOPPED: &str = "[STOPPED] this agent was told to stop, so it did.";

const RESUMED: &str = "[RESUMED] the program was restarted while you were working. Everything \
     you did before is in your history. Check what state things are in before repeating a step \
     that changes anything, then carry on with your task.";

tokio::task_local! {
    /// Set for a turn the root takes on its own, with nobody at the keyboard.
    pub(super) static UNATTENDED: bool;
}

/// Whether the turn running here is one nobody is watching.
pub(super) fn unattended() -> bool {
    UNATTENDED.try_with(|v| *v).unwrap_or(false)
}

const URGENT_WHILE_IDLE: &str = "An urgent note reached you from one of your agents while you \
     were idle. Read it and act on it.";

const STATUS_PROMPT: &str = "STATUS REPORT. Somebody wants to know how your work is going. Below \
     are the steps you took since you last reported. Write a short account of them: what you \
     have done, what you found, what you are doing now, and anything that is blocking you. Under \
     120 words. Reply with one JSON object — {\"message\": \"<your account>\", \"is_done\": true, \
     \"actions\": []} — and nothing else. Do not take any action.";

/// What is kept of one agent's events, however long it ran.
const EVENTS_KEPT_PER_AGENT: usize = 5_000;

/// An event with the agent it belongs to.
#[derive(Debug, Clone)]
pub struct Seen {
    pub event: Event,
    pub kind: Kind,
    pub role: Option<String>,
}

/// Everybody's events: the recent past, and then what happens next.
pub struct Overview {
    pub history: Vec<Seen>,
    inner: crate::core::events::AllSubscription,
    agents: Arc<crate::core::agents::AgentRegistry>,
}

impl Overview {
    pub async fn next(&mut self) -> Option<Seen> {
        let event = self.inner.next().await?;
        Some(attribute(&self.agents, event).await)
    }
}

async fn attribute(agents: &crate::core::agents::AgentRegistry, event: Event) -> Seen {
    let entry = agents.get(&event.agent_id).await;
    Seen {
        kind: entry.as_ref().map(|e| e.kind).unwrap_or_default(),
        role: entry.and_then(|e| e.role),
        event,
    }
}

pub(super) enum Flow {
    Go,
    Stop,
}

fn cap(text: &str, limit: usize) -> String {
    match text.char_indices().nth(limit) {
        Some((at, _)) => format!(
            "{}… [{} more characters]",
            &text[..at],
            text.chars().count() - limit
        ),
        None => text.to_string(),
    }
}

fn tail(text: &str, limit: usize) -> &str {
    let count = text.chars().count();
    if count <= limit {
        return text;
    }
    match text.char_indices().nth(count - limit) {
        Some((at, _)) => &text[at..],
        None => text,
    }
}

/// Whether what this agent does is bounded by a grant of some kind: its own,
/// or the one of the job or inbox run it belongs to.
pub(super) fn is_confined(task: &TaskObject) -> bool {
    task.grant.is_some() || matches!(kind_of(task), Kind::Job | Kind::Inbox)
}

pub(super) fn kind_of(task: &TaskObject) -> Kind {
    if task.agent_id.starts_with("job:") {
        Kind::Job
    } else if task.agent_id.starts_with("inbox:") {
        Kind::Inbox
    } else if task.depth > 0 {
        Kind::Sub
    } else {
        Kind::Main
    }
}

/// The job a target names, if it names one: `job:3` or just `3`.
fn job_named(target: &str) -> Option<i64> {
    target
        .strip_prefix("job:")
        .unwrap_or(target)
        .trim()
        .parse()
        .ok()
}

pub(super) fn steps_as_text(steps: &[Event]) -> String {
    steps
        .iter()
        .map(|step| format!("{}: {}", step.kind.id(), step.text))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Runs a skill call so that stopping the agent reaches it. The skill layer
/// watches the same switch and kills the process; the wait here only makes sure
/// that a skill which ignores the switch cannot keep a stopped agent alive.
pub(super) async fn run_stoppably(
    call: impl std::future::Future<Output = Result<SkillOutput, SkillError>>,
) -> Result<SkillOutput, SkillError> {
    tokio::select! {
        outcome = call => outcome,
        _ = async {
            crate::core::control::cancelled_here().await;
            tokio::time::sleep(STOP_GRACE).await;
        } => Err(SkillError::ExecutionFailed(
            "the agent was stopped while this was running".to_string(),
        )),
    }
}

impl Agent {
    // ---------------------------------------------------------------- record

    pub(super) async fn note(&self, agent_id: &str, kind: EventKind, text: &str) {
        self.events
            .record(agent_id, kind, &cap(text.trim(), EVENT_TEXT_LIMIT))
            .await;
    }

    /// How the person reading a message should be told who sent it.
    async fn who(&self, id: &str) -> String {
        match id {
            USER => "the user".to_string(),
            SYSTEM => "the system".to_string(),
            _ => match self.agents.get(id).await {
                Some(entry) => format!(
                    "agent {}{}",
                    short_id(id),
                    entry
                        .role
                        .map(|role| format!(" the {}", role))
                        .unwrap_or_default()
                ),
                None => format!("agent {}", short_id(id)),
            },
        }
    }

    // ------------------------------------------------------------------ mail

    /// Puts a message in an agent's mailbox. An agent that has already ended
    /// will never read it, and the sender is told so rather than left to wait
    /// for an answer.
    pub(super) async fn deliver(&self, mail: NewMail) -> Result<(), String> {
        if let Some(entry) = self.agents.get(&mail.to).await
            && entry.state.is_over()
        {
            return Err(format!(
                "[UNDELIVERABLE] agent {} is {} and will not read anything more.",
                short_id(&mail.to),
                entry.state
            ));
        }

        let to = mail.to.clone();
        let line = format!("{} · {}", mail.kind.id(), first_line(&mail.text));
        let from = mail.from.clone();

        self.mailbox
            .post(mail)
            .await
            .map_err(|e| format!("[MESSAGE ERROR] the mailbox: {}", e))?;

        self.note(
            &to,
            EventKind::Inbound,
            &format!("from {} · {}", from, line),
        )
        .await;

        if let Some(handle) = self.agents.handle(&to) {
            handle.wake();
        }
        Ok(())
    }

    /// A line from the core to an agent: a right granted, a group opened, a
    /// question waiting. Nobody to complain to if it cannot be delivered.
    /// `confined` is for a line that carries what a confined agent asked or
    /// wrote: it must not set an unattended turn of the root going.
    pub(super) async fn leave_report(&self, for_agent: &str, text: String, confined: bool) {
        let _ = self
            .deliver(NewMail::new(for_agent, SYSTEM, MailKind::Notify, text).confined(confined))
            .await;
    }

    /// What a mail says, as the model should read it.
    async fn read_aloud(&self, mail: &Mail) -> String {
        match mail.kind {
            MailKind::ChildReport => format!("[SUBAGENT] {}", mail.text),
            MailKind::Instruction => format!(
                "[INSTRUCTION from {}] {}",
                self.who(&mail.from).await,
                mail.text
            ),
            MailKind::Context => {
                format!(
                    "[CONTEXT from {}] {}",
                    self.who(&mail.from).await,
                    mail.text
                )
            }
            _ if mail.from == SYSTEM => mail.text.clone(),
            _ if mail.priority == Priority::Urgent => {
                format!("[URGENT from {}] {}", self.who(&mail.from).await, mail.text)
            }
            _ => format!("[NOTE from {}] {}", self.who(&mail.from).await, mail.text),
        }
    }

    /// Everything that arrived while the agent was busy, read in one go as the
    /// start of its next turn. Urgent first; nothing is dropped.
    pub(super) async fn intake(&self, task: &mut TaskObject) {
        let waiting = match self
            .mailbox
            .take_kinds(
                &task.agent_id,
                &[
                    MailKind::Instruction,
                    MailKind::Context,
                    MailKind::ChildReport,
                    MailKind::Notify,
                ],
            )
            .await
        {
            Ok(waiting) => waiting,
            Err(e) => {
                self.tell(format!("  x mail · {}", e));
                return;
            }
        };

        if waiting.is_empty() {
            return;
        }

        apply_mail(task, &waiting);

        let mut lines = Vec::with_capacity(waiting.len());
        for mail in &waiting {
            lines.push(self.read_aloud(mail).await);
        }
        task.system_response = Some(join_reports(task.system_response.take(), lines));
    }

    // ------------------------------------------------------------ checkpoint

    /// A boundary the agent stops at on its own terms: after an action has
    /// finished and before the model is asked again. Here it ends if it was
    /// told to, waits if it was told to wait, and answers anybody who asked how
    /// it is doing. Nothing reaches it between two checkpoints.
    pub(super) async fn checkpoint(&self, task: &TaskObject) -> Flow {
        let Some(handle) = self.agents.handle(&task.agent_id) else {
            return Flow::Go;
        };
        let id = task.agent_id.as_str();
        let mut said_so = false;

        loop {
            let control = self
                .mailbox
                .take_kinds(id, &[MailKind::Stop, MailKind::Pause, MailKind::Resume])
                .await
                .unwrap_or_default();
            for mail in control {
                match mail.kind {
                    MailKind::Stop => handle.stop(),
                    MailKind::Pause => handle.set_paused(true),
                    _ => handle.set_paused(false),
                }
            }

            if handle.cancel.is_cancelled() {
                return Flow::Stop;
            }

            let asked = self
                .mailbox
                .take_kinds(id, &[MailKind::StatusRequest])
                .await
                .unwrap_or_default();
            for request in asked {
                self.answer_status_request(task, &request).await;
            }

            if !handle.is_paused() {
                if said_so {
                    self.agents.hold(id, false).await;
                    self.note(id, EventKind::Status, "resumed").await;
                }
                return Flow::Go;
            }

            if !said_so {
                said_so = true;
                self.agents.hold(id, true).await;
                self.agents.doing(id, "paused").await;
                self.note(id, EventKind::Status, "paused at a checkpoint")
                    .await;
            }

            tokio::select! {
                _ = handle.woken() => {}
                _ = handle.cancel.cancelled() => {}
            }
        }
    }

    // ---------------------------------------------------------------- status

    /// What `id` did since it last gave an account, oldest first.
    async fn steps_since_last_report(&self, id: &str) -> Vec<Event> {
        let cursor = self.agents.status_cursor(id).await;
        self.events
            .after(id, cursor)
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|event| event.kind.is_a_step())
            .collect()
    }

    async fn reported_up_to(&self, id: &str, steps: &[Event]) {
        if let Some(last) = steps.last() {
            self.agents.set_status_cursor(id, last.id).await;
        }
    }

    /// The agent was asked how it is doing, and the steps are too many to hand
    /// over raw. It writes the account itself, with its own model, and sends it
    /// to whoever asked.
    async fn answer_status_request(&self, task: &TaskObject, request: &Mail) {
        let id = task.agent_id.as_str();
        let steps = self.steps_since_last_report(id).await;
        let raw = steps_as_text(&steps);

        let account = match self.account_for(task, &raw).await {
            Some(account) => account,
            None => format!(
                "(it could not write a summary, so this is the end of its steps)\n{}",
                tail(&raw, 6_000)
            ),
        };

        self.reported_up_to(id, &steps).await;
        self.note(id, EventKind::Status, "wrote a status report")
            .await;

        let delivered = self
            .deliver(NewMail::new(
                request.from.clone(),
                id,
                MailKind::Notify,
                format!("status report: {}", account),
            ))
            .await;
        if let Err(why) = delivered {
            self.tell(format!(
                "  · status report for nobody: {}",
                first_line(&why)
            ));
        }
    }

    async fn account_for(&self, task: &TaskObject, steps: &str) -> Option<String> {
        let role = self.role_of(task).await;
        let target = target_for(
            &*self.config.read().await,
            role.level,
            role.model.as_deref(),
        );

        let messages = vec![
            LlmMessage::new("system", STATUS_PROMPT),
            LlmMessage::new(
                "user",
                format!(
                    "Your task:\n{}\n\nYour steps since you last reported:\n{}",
                    task.message,
                    tail(steps, STATUS_INPUT_CHARS)
                ),
            ),
        ];

        let client = self.llm.read().await.clone();
        let reply = client.ask_as(&messages, &target).await.ok()?;
        let said = reply.response.message.trim().to_string();
        (!said.is_empty()).then_some(said)
    }

    // --------------------------------------------------------------- actions

    /// The agent `wanted` names, if `task` is allowed to steer it: anything
    /// below it, and for the orchestrator the jobs and inbox runs too.
    async fn addressable(&self, task: &TaskObject, wanted: &str) -> Result<String, String> {
        let Some(id) = self.agents.resolve(wanted).await else {
            return Err(format!(
                "[AGENT ERROR] there is no single agent called '{}'. RequestData source 'agents' \
                 lists the ones running.",
                wanted.trim()
            ));
        };

        if id == task.agent_id {
            return Err("[AGENT ERROR] that is you.".to_string());
        }

        if self.agents.is_below(&id, &task.agent_id).await {
            return Ok(id);
        }

        let detached = self
            .agents
            .get(&id)
            .await
            .is_some_and(|entry| entry.kind.outlives_a_turn());
        if detached && self.role_of(task).await.name == roles::ORCHESTRATOR {
            return Ok(id);
        }

        Err(format!(
            "[AGENT ERROR] {} is not one of yours. You may steer the agents you started, and \
             the ones they started.",
            short_id(&id)
        ))
    }

    pub(super) async fn message_agent(
        &self,
        task: &TaskObject,
        wanted: &str,
        text: &str,
    ) -> String {
        if text.trim().is_empty() {
            return "[MESSAGE ERROR] say something".to_string();
        }

        let id = match self.addressable(task, wanted).await {
            Ok(id) => id,
            Err(why) => return why,
        };

        match self
            .deliver(
                NewMail::new(
                    id.clone(),
                    task.agent_id.clone(),
                    MailKind::Instruction,
                    text.trim(),
                )
                .confined(is_confined(task)),
            )
            .await
        {
            Ok(()) => format!(
                "[MESSAGE] sent to {}. It reads it at its next checkpoint — after the step it is \
                 on, not in the middle of it.",
                short_id(&id)
            ),
            Err(why) => why,
        }
    }

    pub(super) async fn agent_status(&self, task: &TaskObject, wanted: &str) -> String {
        let id = match self.addressable(task, wanted).await {
            Ok(id) => id,
            Err(why) => return why,
        };
        let Some(entry) = self.agents.get(&id).await else {
            return format!("[STATUS ERROR] nothing is known about {}", short_id(&id));
        };

        let header = format!(
            "{} · {} · iteration {} · {}",
            entry.line().lines().next().unwrap_or_default(),
            entry.state,
            entry.iteration,
            entry.doing
        );

        let steps = self.steps_since_last_report(&id).await;
        let raw = steps_as_text(&steps);
        let size = crate::token_counter::count(&raw);

        if size <= STATUS_RAW_TOKENS || entry.state.is_over() {
            self.reported_up_to(&id, &steps).await;
            let shown = if size <= STATUS_RAW_TOKENS {
                raw
            } else {
                format!("(only the end of it; it is over)\n{}", tail(&raw, 12_000))
            };
            return format!(
                "[STATUS] {}\n{}",
                header,
                if shown.is_empty() {
                    "nothing new since the last report".to_string()
                } else {
                    shown
                }
            );
        }

        match self
            .deliver(NewMail::new(
                id.clone(),
                task.agent_id.clone(),
                MailKind::StatusRequest,
                "how is it going?",
            ))
            .await
        {
            Ok(()) => format!(
                "[STATUS] {}\nIt has taken about {} tokens of steps since it last reported, too \
                 many to list. It writes a summary itself at its next checkpoint, and that \
                 reaches you as a note on a later turn.",
                header, size
            ),
            Err(why) => why,
        }
    }

    pub(super) async fn control_agent(
        &self,
        task: &TaskObject,
        wanted: &str,
        what: MailKind,
    ) -> String {
        let id = match self.addressable(task, wanted).await {
            Ok(id) => id,
            Err(why) => return why,
        };

        match what {
            MailKind::Stop => {
                let stopped = self.stop_tree(&id, false, false).await;
                format!(
                    "[STOP] {} and {} below it were told to stop. Whatever skill they were \
                     running is killed.",
                    short_id(&id),
                    stopped.len().saturating_sub(1)
                )
            }
            MailKind::Pause => {
                self.set_held(&id, true).await;
                format!(
                    "[PAUSE] {} holds at its next checkpoint, after the step it is on.",
                    short_id(&id)
                )
            }
            _ => {
                self.set_held(&id, false).await;
                format!("[RESUME] {} carries on.", short_id(&id))
            }
        }
    }

    pub(super) async fn attach_context(
        &self,
        task: &TaskObject,
        target: &str,
        text: &str,
    ) -> String {
        let target = target.trim();
        if text.trim().is_empty() || target.is_empty() {
            return "[CONTEXT ERROR] say who it is for and what it is".to_string();
        }
        let text = text.trim();

        // `inbox:<source>:<who>` is a conversation; with a third colon it is
        // one run of it, which is addressable like any agent.
        let is_thread = target.starts_with("inbox:") && target.matches(':').count() == 2;
        let job = job_named(target).filter(|_| !is_thread);

        if job.is_some() || is_thread {
            if self.role_of(task).await.name != roles::ORCHESTRATOR {
                return "[CONTEXT ERROR] only the orchestrator may leave notes for jobs and \
                        inbox threads."
                    .to_string();
            }

            let key = match job {
                Some(id) => {
                    if !matches!(self.jobs.get(id).await, Ok(Some(_))) {
                        return format!("[CONTEXT ERROR] there is no job {}", id);
                    }
                    format!("job:{}", id)
                }
                None => target.to_lowercase(),
            };

            if let Err(e) = self.mailbox.leave_note(&key, text).await {
                return format!("[CONTEXT ERROR] the note was not kept: {}", e);
            }

            // Runs of that job or thread that are going right now hear it as
            // well, and no others: every run has an id of its own, made of the
            // key and something unique.
            let prefix = format!("{}:", key);
            let going: Vec<String> = self
                .agents
                .all()
                .await
                .into_iter()
                .filter(|entry| !entry.state.is_over() && entry.agent_id.starts_with(&prefix))
                .map(|entry| entry.agent_id)
                .collect();
            for run in going {
                let _ = self
                    .deliver(NewMail::new(
                        run,
                        task.agent_id.clone(),
                        MailKind::Context,
                        text,
                    ))
                    .await;
            }

            return format!(
                "[CONTEXT] kept for {}. Every run from now on starts with it.",
                key
            );
        }

        let id = match self.addressable(task, target).await {
            Ok(id) => id,
            Err(why) => return why,
        };

        match self
            .deliver(
                NewMail::new(id.clone(), task.agent_id.clone(), MailKind::Context, text)
                    .confined(is_confined(task)),
            )
            .await
        {
            Ok(()) => format!(
                "[CONTEXT] sent to {}. It has it from its next checkpoint on.",
                short_id(&id)
            ),
            Err(why) => why,
        }
    }

    pub(super) async fn notify_parent(
        &self,
        task: &TaskObject,
        priority: &str,
        text: &str,
    ) -> String {
        if text.trim().is_empty() {
            return "[NOTIFY ERROR] say something".to_string();
        }

        let Some(parent) = self
            .agents
            .get(&task.agent_id)
            .await
            .and_then(|entry| entry.parent_id)
        else {
            return "[NOTIFY ERROR] nothing started you, so there is nobody to tell. Say it in \
                    your answer."
                .to_string();
        };

        let priority = Priority::parse(priority);
        // Only a plain sub-agent of the root, with no grant, may wake it: what
        // carries a grant (or came from a job or inbox run) acts under that
        // grant, which a turn of the root's own would not.
        let unconfined_sub = task.grant.is_none() && kind_of(task) == Kind::Sub;
        let delivered = self
            .deliver(
                NewMail::new(
                    parent.clone(),
                    task.agent_id.clone(),
                    MailKind::Notify,
                    text.trim(),
                )
                .priority(priority)
                .waking(unconfined_sub)
                .confined(is_confined(task)),
            )
            .await;

        if let Err(why) = delivered {
            return why;
        }

        if priority == Priority::Urgent
            && parent == self.session_id
            && self
                .agents
                .get(&parent)
                .await
                .is_some_and(|entry| entry.state == AgentState::Waiting)
        {
            self.tell(format!(
                "{}  ! urgent from {} · {}",
                BELL,
                self.who(&task.agent_id).await,
                first_line(text)
            ));
            // Only something the root itself started may wake it: a job or an
            // inbox run is confined to its grant, and a turn the root takes on
            // its own has none. Those notes wait for the user's next turn.
            if unconfined_sub {
                self.urgent.notify_one();
            } else {
                self.tell("  · it stays unread until you next speak: it came from a job or an inbox run, whose rights a turn of its own would not carry.".to_string());
            }
        }

        format!(
            "[NOTIFY] {} will read it {}. Carry on with your own work; you do not wait for an \
             answer.",
            short_id(&parent),
            if priority == Priority::Urgent {
                "first, at its next checkpoint"
            } else {
                "at its next checkpoint"
            }
        )
    }

    // ------------------------------------------------------- stop, pause, run

    /// Tells an agent, and everything it started, to stop. A skill that is
    /// running has its process killed. `from_a_turn` leaves jobs and inbox runs
    /// alone: they do not belong to the turn that was interrupted.
    pub(super) async fn stop_tree(
        &self,
        root: &str,
        from_a_turn: bool,
        leave_root_alone: bool,
    ) -> Vec<String> {
        let all = self.agents.all().await;
        let mut ids: Vec<String> = Vec::new();
        let mut frontier = vec![root.to_string()];
        if !leave_root_alone {
            ids.push(root.to_string());
        }

        while let Some(parent) = frontier.pop() {
            for child in all
                .iter()
                .filter(|entry| entry.parent_id.as_deref() == Some(parent.as_str()))
            {
                if from_a_turn && child.kind.outlives_a_turn() {
                    continue;
                }
                if !ids.contains(&child.agent_id) && child.agent_id != root {
                    ids.push(child.agent_id.clone());
                    frontier.push(child.agent_id.clone());
                }
            }
        }

        let mut told = Vec::new();
        for id in ids {
            let Some(entry) = self.agents.get(&id).await else {
                continue;
            };
            if entry.state.is_over() && entry.kind != Kind::Main {
                continue;
            }

            match self.agents.handle(&id) {
                Some(handle) if !entry.state.is_over() => handle.stop(),
                _ if entry.kind == Kind::Main => {}
                _ => {
                    self.agents.finished(&id, AgentState::Stopped).await;
                }
            }
            self.note(&id, EventKind::Status, "told to stop").await;
            told.push(id);
        }

        told
    }

    async fn set_held(&self, id: &str, held: bool) {
        match self.agents.handle(id) {
            Some(handle) => handle.set_paused(held),
            None => {
                let kind = if held {
                    MailKind::Pause
                } else {
                    MailKind::Resume
                };
                let _ = self.mailbox.post(NewMail::new(id, SYSTEM, kind, "")).await;
            }
        }

        self.agents.hold(id, held).await;
        self.note(
            id,
            EventKind::Status,
            if held {
                "told to pause"
            } else {
                "told to resume"
            },
        )
        .await;
    }

    // ------------------------------------------------------ for a future CLI

    /// Every agent there is a record of, each under the one that started it.
    pub async fn agent_tree(&self) -> Vec<crate::core::agents::AgentEntry> {
        let all = self.agents.all().await;
        let mut ordered = Vec::with_capacity(all.len());

        fn walk(
            parent: Option<&str>,
            all: &[crate::core::agents::AgentEntry],
            out: &mut Vec<crate::core::agents::AgentEntry>,
            seen: &mut std::collections::HashSet<String>,
        ) {
            for entry in all
                .iter()
                .filter(|entry| entry.parent_id.as_deref() == parent)
            {
                if seen.insert(entry.agent_id.clone()) {
                    out.push(entry.clone());
                    walk(Some(&entry.agent_id), all, out, seen);
                }
            }
        }

        let mut seen = std::collections::HashSet::new();
        walk(None, &all, &mut ordered, &mut seen);
        // Whatever hangs from a parent that is no longer on record.
        for entry in &all {
            if !seen.contains(&entry.agent_id) {
                seen.insert(entry.agent_id.clone());
                ordered.push(entry.clone());
                walk(Some(&entry.agent_id), &all, &mut ordered, &mut seen);
            }
        }
        ordered
    }

    /// What an agent has done so far, and then what it does next.
    pub async fn subscribe(&self, agent_id: &str) -> JumabekResult<Subscription> {
        let id = self
            .agents
            .resolve(agent_id)
            .await
            .unwrap_or_else(|| agent_id.to_string());
        self.events.subscribe(&id).await
    }

    /// The user says something to an agent while it works.
    pub async fn send_as_user(&self, agent_id: &str, text: &str) -> Result<String, String> {
        let Some(id) = self.agents.resolve(agent_id).await else {
            return Err(format!("no single agent starts with '{}'", agent_id));
        };
        self.deliver(NewMail::new(
            id.clone(),
            USER,
            MailKind::Instruction,
            text.trim(),
        ))
        .await?;
        Ok(id)
    }

    pub async fn pause_agent(&self, agent_id: &str) -> Result<String, String> {
        let id = self.resolved(agent_id).await?;
        self.set_held(&id, true).await;
        Ok(id)
    }

    pub async fn resume_agent(&self, agent_id: &str) -> Result<String, String> {
        let id = self.resolved(agent_id).await?;
        self.set_held(&id, false).await;
        Ok(id)
    }

    /// Stops an agent and everything below it.
    pub async fn stop_agent(&self, agent_id: &str) -> Result<usize, String> {
        let id = self.resolved(agent_id).await?;
        Ok(self.stop_tree(&id, false, false).await.len())
    }

    async fn resolved(&self, agent_id: &str) -> Result<String, String> {
        self.agents
            .resolve(agent_id)
            .await
            .ok_or_else(|| format!("no single agent starts with '{}'", agent_id))
    }

    /// Ctrl-C: whatever the root was working on, and everything it started for
    /// that, stops — skill processes included. Jobs and inbox runs carry on.
    pub async fn interrupt(&self) {
        let stopped = self.stop_tree(&self.session_id, true, true).await;
        self.agents
            .finished(&self.session_id, AgentState::Waiting)
            .await;
        self.note(
            &self.session_id,
            EventKind::Status,
            &format!("interrupted, {} below it told to stop", stopped.len()),
        )
        .await;
    }

    /// The root is always there to be written to, even before its first turn.
    pub(super) async fn ensure_root(&self) {
        if self.agents.get(&self.session_id).await.is_none() {
            self.agents
                .register(
                    AgentEntry::new(&self.session_id, "the conversation")
                        .of_kind(Kind::Main)
                        .starting_as(AgentState::Waiting),
                )
                .await;
        }
    }

    /// While the root has nothing to do, an urgent note from one of its agents
    /// starts a turn of its own, so that it is not left lying until somebody
    /// happens to type.
    pub fn answer_urgent_notes(self: &Arc<Self>, notifier: Arc<dyn Notifier>) {
        let me = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                me.urgent.notified().await;

                let idle = me
                    .agents
                    .get(&me.session_id)
                    .await
                    .is_some_and(|entry| entry.state == AgentState::Waiting);
                let mut urgent = false;
                let mut confined = false;
                for mail in me.mailbox.pending(&me.session_id).await.unwrap_or_default() {
                    if mail.priority == Priority::Urgent && mail.may_wake {
                        urgent = true;
                    }
                    // Mail from anything confined is for the user's own turn.
                    if mail.confined {
                        confined = true;
                    }
                }

                if idle && urgent && !confined {
                    let mut ui = crate::core::scheduler::root_ui(Arc::clone(&notifier));
                    let turn = me.handle(&mut ui, URGENT_WHILE_IDLE.to_string());
                    if let Err(e) = UNATTENDED.scope(true, turn).await {
                        me.tell(format!("  x urgent note · {}", e));
                    }
                }
            }
        });
    }

    // ----------------------------------------------------------- running them

    /// Starts an agent on its own task and sees to it that whoever started it
    /// hears how it ended — by mail, at its next checkpoint, as a summary and
    /// never as a transcript.
    pub(super) async fn launch(
        self: &Arc<Self>,
        child: TaskObject,
        parent: String,
        errand: String,
        starting: AgentState,
    ) {
        let me = Arc::clone(self);
        let child_id = child.agent_id.clone();
        let parent_task = child.parent_task_id.clone();
        let confined = is_confined(&child);
        let handle = self
            .register_task(&child, Some(parent.clone()), starting)
            .await;

        // Whatever an unattended turn starts is unattended too: nobody is
        // there to answer for the user further down either.
        let quiet = unattended();

        tokio::spawn(UNATTENDED.scope(
            quiet,
            crate::skill_layer::CALLER.scope(parent.clone(), async move {
                // Children outlive the turn that started them: they hold the
                // restore gate themselves, for as long as they work.
                let _gate = me.restoring.clone().read_owned().await;
                let mut detached =
                    crate::core::scheduler::subagent_ui(me.notifier_handle(), &child_id);
                let started = std::time::Instant::now();
                let outcome = me.run_registered(&mut detached, child, handle).await;

                let stopped = me
                    .agents
                    .get(&child_id)
                    .await
                    .is_some_and(|entry| entry.state == AgentState::Stopped);
                let report = if stopped {
                    stopped_report(&errand, started.elapsed())
                } else {
                    child_report(&errand, started.elapsed(), &outcome)
                };

                me.tell(format!("  · {}", first_line(&report)));

                let sent = me
                    .deliver(
                        NewMail::new(
                            parent.clone(),
                            child_id.clone(),
                            MailKind::ChildReport,
                            report.clone(),
                        )
                        .confined(confined),
                    )
                    .await;
                if let Err(why) = sent {
                    me.tell(format!(
                        "  x subagent · its report had nowhere to go: {}",
                        first_line(&why)
                    ));
                }

                if let Some(parent_task) = parent_task
                    && let Err(e) = me
                        .memory
                        .log(NewMessage::new(Role::System, &report).task(&parent_task))
                        .await
                {
                    me.tell(format!("  x subagent · its report was not kept: {}", e));
                }

                if let Some(job) = child_id
                    .strip_prefix("job:")
                    .and_then(|rest| rest.split(':').next())
                    .and_then(|id| id.parse().ok())
                    && let Ok(ended) = &outcome
                {
                    let _ = me.jobs.finish_run(job, &ended.text).await;
                }
            }),
        ));
    }

    /// Picks up the agents a previous run left going: the same ids, their own
    /// history, their unread mail. The root of the previous run is not among
    /// them — its conversation is over — so those agents now report to this
    /// run's root.
    pub async fn resume_agents(self: &Arc<Self>) -> usize {
        self.prune_history().await;
        self.agents.close_old_roots().await;
        self.ensure_root().await;

        let left = self.agents.left_running().await;
        let alive: std::collections::HashSet<String> = left
            .iter()
            .map(|(entry, _)| entry.agent_id.clone())
            .collect();
        let mut resumed = 0;

        for (entry, json) in left {
            let parent = match &entry.parent_id {
                Some(parent) if alive.contains(parent) => parent.clone(),
                Some(old) => {
                    let _ = self.mailbox.redirect(old, &self.session_id).await;
                    self.session_id.clone()
                }
                None => self.session_id.clone(),
            };

            let task = json.and_then(|raw| serde_json::from_str::<TaskObject>(&raw).ok());
            let Some(mut task) = task else {
                self.agents
                    .finished(&entry.agent_id, AgentState::Failed)
                    .await;
                self.tell(format!(
                    "  x agent {} could not be resumed: nothing was kept of what it was given",
                    short_id(&entry.agent_id)
                ));
                continue;
            };

            task.agent_id = entry.agent_id.clone();
            task.skills = self.skill_descriptions().await;
            task.system_response = Some(RESUMED.to_string());
            self.agents.reparent(&entry.agent_id, &parent).await;

            let held = if entry.state == AgentState::Paused {
                AgentState::Paused
            } else {
                AgentState::Running
            };
            self.launch(task, parent, first_line(&entry.task), held)
                .await;
            resumed += 1;
        }

        resumed
    }

    /// Forgets what is past keeping: agents that ended more than
    /// `[agent] history_days` ago, their events, the mail that was read, and
    /// all but the newest few thousand events of any one agent. Returns how
    /// many rows went.
    pub async fn prune_history(&self) -> usize {
        let days = self.config.read().await.agent.history_days;
        let cutoff = (chrono::Utc::now() - chrono::Duration::days(i64::from(days))).to_rfc3339();

        // Events first: which of them are old is told by the agents' own rows.
        let events = self
            .events
            .prune(&cutoff, EVENTS_KEPT_PER_AGENT)
            .await
            .unwrap_or(0);
        let mail = self.mailbox.prune(&cutoff).await.unwrap_or(0);
        let board = self.board.prune(&cutoff).await.unwrap_or(0);
        let asked = self.questions.prune(&cutoff).await.unwrap_or(0);
        // Before the agents' rows go: they are what says whose messages are whose.
        let summaries = self.memory.retire_old_agents(&cutoff).await.unwrap_or(0);
        self.agents.prune(days).await;
        events + mail + board + asked + summaries
    }

    /// Every agent's events at once — the last `tail` of them, then each new
    /// one as it happens — each carrying who it belongs to.
    pub async fn subscribe_all(&self, tail: usize) -> JumabekResult<Overview> {
        let inner = self.events.subscribe_all(tail).await?;
        let mut history = Vec::with_capacity(inner.history.len());
        for event in &inner.history {
            history.push(attribute(&self.agents, event.clone()).await);
        }
        Ok(Overview {
            history,
            inner,
            agents: Arc::clone(&self.agents),
        })
    }

    /// Notes left for a job, as they are read at the top of each of its runs.
    pub(super) async fn notes_block(&self, key: &str) -> String {
        match self.mailbox.notes_for(key).await {
            Ok(notes) if !notes.is_empty() => format!(
                "\n\nNotes attached to this work, which count as part of the task:\n{}",
                notes
                    .iter()
                    .map(|note| format!("- {}", note))
                    .collect::<Vec<_>>()
                    .join("\n")
            ),
            _ => String::new(),
        }
    }
}

pub(super) fn stopped_report(errand: &str, took: std::time::Duration) -> String {
    format!(
        "the agent you spawned for '{}' was stopped after {:.0}s, before it finished. Whatever it \
         had done up to then stays done.",
        errand,
        took.as_secs_f64()
    )
}

pub(super) fn apply_mail(task: &mut TaskObject, delivered: &[Mail]) {
    for mail in delivered {
        if let Some(tighter) = &mail.narrow {
            task.grant = Some(match &task.grant {
                Some(current) => current.narrow(tighter),
                None => tighter.clone(),
            });
        }

        if let Some(wider) = &mail.widen {
            task.grant = Some(match &task.grant {
                Some(current) => widen(current, wider),
                None => wider.clone(),
            });
        }
    }
}
