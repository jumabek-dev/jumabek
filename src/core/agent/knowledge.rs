use super::*;
use crate::core::asking::Ask;
use crate::knowledge::actions::{self, Draft, Patch, ScopeOp};
use crate::knowledge::library::Library;
use crate::knowledge::vectors::{self, Semantic};
use crate::knowledge::{Kb, Settings};
use crate::knowledge::{playbook, schedule, suggest, view};

fn is_write(action: &ActionType) -> bool {
    matches!(
        action,
        ActionType::KnowledgeWrite { .. }
            | ActionType::KnowledgeUpdate { .. }
            | ActionType::KnowledgeDelete { .. }
            | ActionType::KnowledgeScope { .. }
            | ActionType::KnowledgePlaybook { .. }
            | ActionType::KnowledgeRefactor { apply: true, .. }
    )
}

fn describe(action: &ActionType) -> (String, String, &'static str) {
    match action {
        ActionType::KnowledgeWrite {
            title,
            scopes,
            sources,
            provenance,
            body,
            ..
        } if provenance.trim() == "agent-web" => (
            "add web-sourced knowledge".to_string(),
            format!(
                "From the web, shown to future sessions as data: '{}' in {} (sources: {}). {}",
                title.trim(),
                scopes.join(", "),
                sources.join(", "),
                first_line(body)
            ),
            "medium",
        ),
        ActionType::KnowledgeWrite {
            title,
            scopes,
            body,
            ..
        } => (
            "add a knowledge entry".to_string(),
            format!(
                "'{}' in {}: {}",
                title.trim(),
                scopes.join(", "),
                first_line(body)
            ),
            "low",
        ),
        ActionType::KnowledgeUpdate {
            id, title, body, ..
        } => (
            "change a knowledge entry".to_string(),
            format!(
                "{} {}: {}. If this is your own state entry, a snapshot is taken first and \
                 /kb undo takes it back.",
                id.trim(),
                title.trim(),
                first_line(body)
            ),
            "low",
        ),
        ActionType::KnowledgeDelete { id } => (
            "delete a knowledge entry".to_string(),
            format!(
                "{} goes to the trash; /kb restore brings it back",
                id.trim()
            ),
            "low",
        ),
        ActionType::KnowledgeUsage { id, scope, .. } => (
            "hide a knowledge entry the user rejected".to_string(),
            format!("{} stops showing in {} and below", id.trim(), scope.trim()),
            "low",
        ),
        ActionType::KnowledgeScope {
            op, scope, name, ..
        } => (
            format!("{} a knowledge scope", op.trim().to_lowercase()),
            format!("{} {}", scope.trim(), name.trim()),
            "low",
        ),
        ActionType::KnowledgePlaybook { scope, .. } => (
            "change a playbook".to_string(),
            format!(
                "The playbook of {} steers how the agent works in that domain, like prompt.md \
                 does. A snapshot is taken first and /kb undo takes it back.",
                scope.trim()
            ),
            "medium",
        ),
        ActionType::KnowledgeRefactor { .. } => (
            "reorganise the knowledge scopes".to_string(),
            "Apply these suggestions, taken from how entries were used. A snapshot is taken first \
             and /kb undo takes it back."
                .to_string(),
            "low",
        ),
        _ => (String::new(), String::new(), "low"),
    }
}

fn rejects(action: &ActionType) -> bool {
    matches!(action, ActionType::KnowledgeUsage { outcome, .. } if actions::rejects(outcome))
}

fn run(kb: &mut Kb, action: &ActionType, may_exclude: bool) -> Result<String, String> {
    match action {
        ActionType::KnowledgeSearch { query, scope } => actions::search(kb, query, scope),
        ActionType::KnowledgeRead { id } => actions::read(kb, id),
        ActionType::KnowledgeWrite {
            title,
            kind,
            body,
            scopes,
            sources,
            provenance,
        } => actions::write(
            kb,
            &Draft {
                title,
                kind,
                body,
                scopes,
                sources,
                provenance,
            },
        ),
        ActionType::KnowledgeUpdate {
            id,
            title,
            kind,
            body,
            scopes,
            sources,
        } => actions::update(
            kb,
            &Patch {
                id,
                title,
                kind,
                body,
                scopes,
                sources,
            },
        ),
        ActionType::KnowledgeDelete { id } => actions::delete(kb, id),
        ActionType::KnowledgeUsage { id, outcome, scope } => {
            actions::usage(kb, &actions::Report { id, outcome, scope }, may_exclude)
        }
        ActionType::KnowledgeScope {
            op,
            scope,
            name,
            description,
            parents,
            children,
            entries,
            from,
        } => actions::scope_op(
            kb,
            &ScopeOp {
                op,
                scope,
                name,
                description,
                parents,
                children,
                entries,
                from,
            },
        ),
        ActionType::KnowledgePlaybook { scope, body } => {
            actions::playbook_set(kb, &actions::PlaybookEdit { scope, body })
        }
        ActionType::KnowledgeRefactor { apply: true, ids } => {
            actions::refactor_apply(kb, ids, true)
        }
        ActionType::KnowledgeRefactor { ids, .. } => {
            actions::refactor_preview(kb, ids).map(|lines| lines.join("\n"))
        }
        _ => Err("that is not a knowledge action".to_string()),
    }
}

const PREVIEW_CHARS: usize = 3000;
const SEARCH_PATIENCE: std::time::Duration = std::time::Duration::from_secs(10);
const SUGGEST_PATIENCE: std::time::Duration = std::time::Duration::from_millis(1500);

impl Agent {
    async fn knowledge_settings(&self) -> Result<Settings, String> {
        if let Some(own) = self.knowledge.read().await.clone() {
            return Ok(own);
        }
        Settings::from_config(&*self.config.read().await)
    }

    pub(super) async fn knowledge(
        &self,
        ui: &mut dyn UserInterface,
        task: &TaskObject,
        action: &ActionType,
    ) -> JumabekResult<String> {
        match self.knowledge_settings().await {
            Ok(settings) => self.knowledge_in(ui, task, &settings, action).await,
            Err(why) => Ok(format!("[KNOWLEDGE REFUSED] {}", why)),
        }
    }

    pub(super) async fn knowledge_in(
        &self,
        ui: &mut dyn UserInterface,
        task: &TaskObject,
        settings: &Settings,
        action: &ActionType,
    ) -> JumabekResult<String> {
        let writes = is_write(action);
        let mut confirmed = false;

        if (writes || matches!(action, ActionType::KnowledgeUsage { .. }))
            && task.mode.is_read_only()
        {
            return Ok(format!(
                "[{} MODE] writing to the knowledge base is not allowed: this agent is in {} \
                 mode, which is read-only.",
                task.mode.id().to_uppercase(),
                task.mode
            ));
        }

        let mut shown: Vec<String> = Vec::new();
        if let ActionType::KnowledgePlaybook { scope, body } = action {
            let planned = Kb::open(settings)
                .and_then(|kb| actions::playbook_plan(&kb, &actions::PlaybookEdit { scope, body }));
            match planned {
                Ok((_, diff)) => shown = diff,
                Err(why) => return Ok(format!("[KNOWLEDGE REFUSED] {}", why)),
            }
        }

        if let ActionType::KnowledgeUpdate {
            id,
            title,
            kind,
            body,
            scopes,
            sources,
        } = action
        {
            let planned = Kb::open(settings).and_then(|kb| {
                actions::state_plan(
                    &kb,
                    &Patch {
                        id,
                        title,
                        kind,
                        body,
                        scopes,
                        sources,
                    },
                )
            });
            match planned {
                Ok(Some(diff)) => shown = diff,
                Ok(None) => {}
                Err(why) => return Ok(format!("[KNOWLEDGE REFUSED] {}", why)),
            }
        }

        let mut may_exclude = true;
        let mut pinned: Option<ActionType> = None;

        if (writes || rejects(action)) && !task.mode.grants_permission_requests() {
            let unattended = task.grant.is_some() || !self.user_is_behind(task).await;
            if unattended && writes {
                return Ok(
                    "[KNOWLEDGE REFUSED] this is a background run in manual mode: nobody can \
                     confirm the write. Leave it out, or mention it in your answer."
                        .to_string(),
                );
            }

            if unattended {
                may_exclude = false;
            } else {
                let (what, mut detail, risk) = describe(action);
                if !shown.is_empty() {
                    detail = format!("{}\n{}", detail, shown.join("\n"));
                }
                if let ActionType::KnowledgeRefactor { ids, .. } = action {
                    let previewed = Kb::open(settings).and_then(|kb| {
                        let batch = actions::refactor_batch(&kb, ids)?;
                        Ok((batch, actions::refactor_preview(&kb, ids)?))
                    });
                    match previewed {
                        Ok((_, lines))
                            if lines.len() == 1 && lines[0] == actions::NO_SUGGESTIONS =>
                        {
                            return Ok(format!("[KNOWLEDGE] {}", actions::NO_SUGGESTIONS));
                        }
                        Ok((batch, lines)) => {
                            let shown: String =
                                lines.join("\n").chars().take(PREVIEW_CHARS).collect();
                            detail = format!("{}\n{}", detail, shown);
                            pinned = Some(ActionType::KnowledgeRefactor {
                                apply: true,
                                ids: batch.into_iter().map(|found| found.id).collect(),
                            });
                        }
                        Err(why) => return Ok(format!("[KNOWLEDGE REFUSED] {}", why)),
                    }
                }
                self.agents.waiting(&task.agent_id, true).await;
                let allowed = if nobody_to_ask(task) {
                    let reply = self
                        .ask_the_user(
                            task,
                            Ask::Permission {
                                action: what.clone(),
                                description: detail,
                                risk_level: risk.to_string(),
                            },
                        )
                        .await;
                    crate::core::asking::granted(reply.as_ref())
                } else {
                    ui.ask_permission(&what, &detail, risk).await?
                };
                self.agents.waiting(&task.agent_id, false).await;

                if allowed {
                    confirmed = true;
                } else if writes {
                    return Ok(
                        "[KNOWLEDGE REFUSED] the user said no to this change. Do not ask again \
                         in this conversation."
                            .to_string(),
                    );
                } else {
                    may_exclude = false;
                }
            }
        }

        let action = pinned.as_ref().unwrap_or(action);
        ui.show_status(&action.label()).await?;

        let mut kb = match Kb::open(settings) {
            Ok(kb) => kb,
            Err(why) => return Ok(format!("[KNOWLEDGE REFUSED] {}", why)),
        };

        if let ActionType::KnowledgeSearch { query, .. } = action {
            kb.with_semantic(self.query_meaning(query, SEARCH_PATIENCE).await);
        }

        let unreviewed = !confirmed
            && matches!(
                action,
                ActionType::KnowledgeWrite { provenance, .. } if provenance.trim() == "agent-web"
            );

        let outcome = run(&mut kb, action, may_exclude);
        if outcome.is_ok() && !confirmed && !shown.is_empty() {
            ui.show_status(&format!("changed: {}", action.label()))
                .await?;
            for line in &shown {
                ui.show_status(line).await?;
            }
        }
        for done in kb.take_journal() {
            self.note(
                &task.agent_id,
                EventKind::Status,
                &format!("knowledge · {}", done),
            )
            .await;
        }
        drop(kb);
        self.kb_warm().await;

        Ok(match outcome {
            Ok(text) if unreviewed => format!(
                "[KNOWLEDGE] {}\nFlagged unreviewed: it came from the web and the user has not \
                 looked at it. Say so when you rely on it.",
                text
            ),
            Ok(text) => format!("[KNOWLEDGE] {}", text),
            Err(why) => format!("[KNOWLEDGE REFUSED] {}", why),
        })
    }

    pub(super) async fn knowledge_block(&self, role: &roles::Role) -> Option<String> {
        if !role.actions().contains(&"KnowledgeRead") {
            return None;
        }
        let attached = self.memory.kb_attached().await.ok()?;
        if attached.is_empty() {
            return None;
        }
        let settings = self.knowledge_settings().await.ok()?;
        table_of_contents(&settings, &attached)
    }

    async fn query_meaning(&self, text: &str, patience: std::time::Duration) -> Option<Semantic> {
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        let embedder = self.kb_embedder.read().await.clone()?;
        tokio::time::timeout(patience, vectors::query_of(&embedder, text))
            .await
            .ok()
            .flatten()
    }

    #[cfg(test)]
    pub(super) async fn kb_catch_up(&self) -> Result<usize, String> {
        let Some(embedder) = self.kb_embedder.read().await.clone() else {
            return Ok(0);
        };
        let settings = self.knowledge_settings().await?;
        vectors::catch_up(settings, embedder).await
    }

    pub(super) async fn kb_warm(&self) {
        let Some(embedder) = self.kb_embedder.read().await.clone() else {
            return;
        };
        let Ok(settings) = self.knowledge_settings().await else {
            return;
        };
        if !settings.root.exists() {
            return;
        }
        let Some(claim) = vectors::claim(&settings.db) else {
            return;
        };
        tokio::spawn(async move {
            let _claim = claim;
            let _ = vectors::catch_up(settings, embedder).await;
        });
    }

    async fn suggested_scopes(
        &self,
        settings: &Settings,
        library: &Library,
        task: &str,
        attached: &[String],
    ) -> Vec<suggest::Suggestion> {
        if let Some(embedder) = self.kb_embedder.read().await.clone()
            && let Some(rows) = vectors::ready_scopes(&settings.db, library, &embedder.model_tag())
            && let Some(semantic) = self.query_meaning(task, SUGGEST_PATIENCE).await
        {
            return vectors::rank_scopes(
                library,
                rows,
                &semantic.vector,
                task,
                attached,
                suggest::SUGGEST_LIMIT,
            );
        }
        suggest::suggest(library, task, attached, suggest::SUGGEST_LIMIT)
    }

    pub(super) async fn scope_suggestion(&self, task: &TaskObject) -> Option<String> {
        self.suggested.write().await.clear();
        if self.work_mode().await.never_prompts()
            || task.grant.is_some()
            || !self.user_is_behind(task).await
        {
            return None;
        }
        if !self.config.read().await.knowledge.suggest {
            return None;
        }
        let settings = self.knowledge_settings().await.ok()?;
        if !settings.root.exists() {
            return None;
        }
        let attached = self.memory.kb_attached().await.ok()?;
        let loaded = crate::knowledge::store::Store::new(settings.root.clone()).load();
        let found = self
            .suggested_scopes(&settings, &loaded.library, &task.message, &attached)
            .await;
        *self.suggested.write().await = found.iter().map(|hit| hit.scope.clone()).collect();
        let cockpit = matches!(*self.mode.read().await, InterfaceMode::Tui);
        suggest::note(&found, cockpit)
    }

    pub async fn kb_scope_lines(&self) -> Result<Vec<view::ScopeLine>, String> {
        let settings = self.knowledge_settings().await?;
        let attached = self.memory.kb_attached().await.unwrap_or_default();
        let kb = Kb::open(&settings)?;
        Ok(view::scope_lines(kb.library(), &attached))
    }

    pub async fn kb_entry_lines(&self, scope: &str) -> Result<Vec<view::EntryLine>, String> {
        let settings = self.knowledge_settings().await?;
        let kb = Kb::open(&settings)?;
        view::entry_lines(kb.library(), scope)
    }

    async fn kb_match(&self, settings: &Settings, task: &str) -> Result<Vec<String>, String> {
        let attached = self.memory.kb_attached().await.map_err(|e| e.to_string())?;
        let kb = Kb::open(settings)?;
        if task.trim().is_empty() {
            return crate::knowledge::command::matching(&kb, task, &attached);
        }
        let found = self
            .suggested_scopes(settings, kb.library(), task, &attached)
            .await;
        Ok(suggest::lines(&found))
    }

    async fn kb_accept(&self, settings: &Settings, reference: &str) -> Result<Vec<String>, String> {
        let pending = self.suggested.read().await.clone();
        if pending.is_empty() {
            return Err(
                "nothing is suggested right now: JumaBek offers scopes when a task fits one, \
                 /kb match <task> asks, and /kb attach <scope> attaches one yourself"
                    .to_string(),
            );
        }
        let kb = Kb::open(settings)?;
        let library = kb.library();
        let live: Vec<String> = pending
            .iter()
            .filter_map(|id| actions::live_scope(library, id))
            .collect();
        let chosen: Vec<String> = if reference.is_empty() {
            live
        } else {
            let id = library.graph.resolve(reference)?;
            if !live.contains(&id) {
                let paths: Vec<String> = live.iter().map(|id| library.graph.path(id)).collect();
                return Err(format!(
                    "{} was not suggested; the suggestion is {}",
                    reference,
                    paths.join(", ")
                ));
            }
            vec![id]
        };
        if chosen.is_empty() {
            self.suggested.write().await.clear();
            return Err("the suggested scopes no longer exist".to_string());
        }

        let mut lines = Vec::new();
        for id in &chosen {
            lines.extend(self.kb_attach(settings, id).await?);
        }
        self.suggested
            .write()
            .await
            .retain(|id| !chosen.contains(id) && actions::live_scope(library, id).is_some());
        Ok(lines)
    }

    pub async fn kb_command(&self, args: &str) -> Vec<String> {
        let settings = match self.knowledge_settings().await {
            Ok(settings) => settings,
            Err(why) => return vec![why],
        };
        let args = args.trim();
        let (word, rest) = match args.split_once(char::is_whitespace) {
            Some((word, rest)) => (word, rest.trim()),
            None => (args, ""),
        };

        let outcome = match word {
            "attach" => self.kb_attach(&settings, rest).await,
            "detach" => self.kb_detach(&settings, rest).await,
            "attached" => self.kb_attached(&settings).await,
            "match" => self.kb_match(&settings, rest).await,
            "accept" => self.kb_accept(&settings, rest).await,
            "remind" => self.kb_remind(&settings, rest).await,
            "review" if rest == "schedule" => self.kb_review_schedule().await,
            _ => {
                let args = args.to_string();
                let semantic = match word {
                    "search" => self.query_meaning(rest, SEARCH_PATIENCE).await,
                    _ => None,
                };
                let (lines, done) = tokio::task::spawn_blocking(move || {
                    let (outcome, done) =
                        crate::knowledge::command::execute_with(&settings, &args, semantic);
                    (crate::knowledge::command::lines_of(outcome), done)
                })
                .await
                .unwrap_or_else(|e| {
                    (
                        vec![format!("the knowledge base failed: {}", e)],
                        Vec::new(),
                    )
                });
                for text in done {
                    self.note(
                        crate::core::mailbox::USER,
                        EventKind::Status,
                        &format!("knowledge · {} (by the user)", text),
                    )
                    .await;
                }
                self.kb_warm().await;
                return lines;
            }
        };
        outcome.unwrap_or_else(|why| vec![why])
    }

    async fn kb_remind(&self, settings: &Settings, reference: &str) -> Result<Vec<String>, String> {
        if reference.is_empty() {
            return Err("/kb remind <state entry>".to_string());
        }
        let kb = Kb::open(settings)?;
        let plan = schedule::spaced_plan(kb.library(), reference.trim_matches('"'))?;
        self.add_knowledge_job(plan, Grant::default()).await
    }

    async fn kb_review_schedule(&self) -> Result<Vec<String>, String> {
        let ceiling = self.config.read().await.grants.ceiling.clone();
        let wanted = Grant {
            skills: vec![schedule::REVIEW_SKILL.to_string()],
            new_skills: false,
        };
        self.add_knowledge_job(schedule::review_plan(), wanted.narrow(&ceiling))
            .await
    }

    async fn add_knowledge_job(
        &self,
        plan: schedule::Plan,
        grant: Grant,
    ) -> Result<Vec<String>, String> {
        let existing = self.jobs.all().await.map_err(|e| e.to_string())?;
        if let Some(job) = existing
            .iter()
            .find(|job| job.name == plan.name && job.state != State::Done)
        {
            return Err(format!(
                "job {} already does that ({})",
                job.id,
                job.schedule.describe()
            ));
        }
        let when = Schedule::parse(&plan.schedule).map_err(|e| e.to_string())?;
        let id = self
            .jobs
            .add(NewJob {
                name: plan.name.clone(),
                task: plan.task,
                schedule: when.clone(),
                grant,
            })
            .await
            .map_err(|e| e.to_string())?;
        Ok(vec![format!(
            "job {}: {} ({}); it runs in the background with no way to ask you, and ManageJobs \
             or /jobs stops it",
            id,
            plan.name,
            when.describe()
        )])
    }

    async fn kb_attach(&self, settings: &Settings, reference: &str) -> Result<Vec<String>, String> {
        if reference.is_empty() {
            return self.kb_attached(settings).await;
        }
        let kb = Kb::open(settings)?;
        let id = kb.library().graph.resolve(reference)?;
        let path = kb.library().graph.path(&id);
        let added = self
            .memory
            .kb_attach(&id)
            .await
            .map_err(|e| e.to_string())?;
        Ok(vec![if added {
            format!(
                "attached {}: its table of contents, with what it inherits, goes to the model \
                 from the next message",
                path
            )
        } else {
            format!("{} is already attached", path)
        }])
    }

    async fn kb_detach(&self, settings: &Settings, reference: &str) -> Result<Vec<String>, String> {
        if reference.is_empty() {
            return Err("/kb detach <scope> (/kb attached lists them)".to_string());
        }
        let kb = Kb::open(settings)?;
        let library = kb.library();
        let id = library
            .graph
            .resolve(reference)
            .unwrap_or_else(|_| reference.to_string());
        let mut removed = false;
        for attached in self.memory.kb_attached().await.map_err(|e| e.to_string())? {
            let same = attached == id
                || attached == reference
                || actions::live_scope(library, &attached).as_deref() == Some(id.as_str());
            if same {
                removed |= self
                    .memory
                    .kb_detach(&attached)
                    .await
                    .map_err(|e| e.to_string())?;
            }
        }
        if removed {
            Ok(vec![format!("detached {}", reference)])
        } else {
            Err(format!(
                "{} is not attached (/kb attached lists them)",
                reference
            ))
        }
    }

    async fn kb_attached(&self, settings: &Settings) -> Result<Vec<String>, String> {
        let attached = self.memory.kb_attached().await.map_err(|e| e.to_string())?;
        if attached.is_empty() {
            return Ok(vec![
                "nothing is attached to this conversation: /kb attach <scope>".to_string(),
            ]);
        }
        let kb = Kb::open(settings)?;
        let library = kb.library();
        let mut lines: Vec<String> = attached
            .iter()
            .map(|id| match actions::live_scope(library, id) {
                Some(live) => {
                    let description = library
                        .graph
                        .get(&live)
                        .map(|scope| scope.description.as_str())
                        .unwrap_or_default();
                    format!("{}  {}", library.graph.path(&live), description)
                }
                None => format!("{}  (this scope no longer exists)", id),
            })
            .collect();
        lines.sort();
        lines.dedup();
        Ok(lines)
    }
}

pub(super) fn table_of_contents(settings: &Settings, attached: &[String]) -> Option<String> {
    let kb = Kb::open(settings).ok()?;
    let contents = actions::toc(kb.library(), attached, KB_BUDGET);
    let playbooks = playbook::render(kb.library(), attached, PLAYBOOK_BUDGET);
    let text = [contents, playbooks]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    (!text.is_empty()).then_some(text)
}
