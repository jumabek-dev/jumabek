use super::*;
use crate::core::asking::Ask;
use crate::knowledge::actions::{self, Draft, Patch, ScopeOp};
use crate::knowledge::{Kb, Settings};

fn is_write(action: &ActionType) -> bool {
    matches!(
        action,
        ActionType::KnowledgeWrite { .. }
            | ActionType::KnowledgeUpdate { .. }
            | ActionType::KnowledgeDelete { .. }
            | ActionType::KnowledgeScope { .. }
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
            format!("{} {}: {}", id.trim(), title.trim(), first_line(body)),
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
        ActionType::KnowledgeScope {
            op, scope, name, ..
        } => (
            format!("{} a knowledge scope", op.trim().to_lowercase()),
            format!("{} {}", scope.trim(), name.trim()),
            "low",
        ),
        _ => (String::new(), String::new(), "low"),
    }
}

fn run(kb: &mut Kb, action: &ActionType) -> Result<String, String> {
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
        _ => Err("that is not a knowledge action".to_string()),
    }
}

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

        if writes {
            if task.mode.is_read_only() {
                return Ok(format!(
                    "[{} MODE] writing to the knowledge base is not allowed: this agent is in {} \
                     mode, which is read-only.",
                    task.mode.id().to_uppercase(),
                    task.mode
                ));
            }

            if !task.mode.grants_permission_requests() {
                let unattended = task.grant.is_some() || !self.user_is_behind(task).await;
                if unattended {
                    return Ok(
                        "[KNOWLEDGE REFUSED] this is a background run in manual mode: nobody can \
                         confirm the write. Leave it out, or mention it in your answer."
                            .to_string(),
                    );
                }

                let (what, detail, risk) = describe(action);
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

                if !allowed {
                    return Ok(
                        "[KNOWLEDGE REFUSED] the user said no to this change. Do not ask again \
                         in this conversation."
                            .to_string(),
                    );
                }
                confirmed = true;
            }
        }

        ui.show_status(&action.label()).await?;

        let mut kb = match Kb::open(settings) {
            Ok(kb) => kb,
            Err(why) => return Ok(format!("[KNOWLEDGE REFUSED] {}", why)),
        };

        let unreviewed = !confirmed
            && matches!(
                action,
                ActionType::KnowledgeWrite { provenance, .. } if provenance.trim() == "agent-web"
            );

        Ok(match run(&mut kb, action) {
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
            _ => {
                let args = args.to_string();
                return tokio::task::spawn_blocking(move || {
                    crate::knowledge::command::lines_of(crate::knowledge::command::execute(
                        &settings, &args,
                    ))
                })
                .await
                .unwrap_or_else(|e| vec![format!("the knowledge base failed: {}", e)]);
            }
        };
        outcome.unwrap_or_else(|why| vec![why])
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
        let id = kb
            .library()
            .graph
            .resolve(reference)
            .unwrap_or_else(|_| reference.to_string());
        let removed = self
            .memory
            .kb_detach(&id)
            .await
            .map_err(|e| e.to_string())?;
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
            .map(|id| match library.graph.get(id) {
                Some(scope) => format!("{}  {}", library.graph.path(id), scope.description),
                None => format!("{}  (this scope no longer exists)", id),
            })
            .collect();
        lines.sort();
        Ok(lines)
    }
}

pub(super) fn table_of_contents(settings: &Settings, attached: &[String]) -> Option<String> {
    let kb = Kb::open(settings).ok()?;
    let text = actions::toc(kb.library(), attached, KB_BUDGET);
    (!text.is_empty()).then_some(text)
}
