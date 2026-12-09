use std::path::Path;

use super::*;
use crate::core::asking::Ask;
use crate::core::project::{self, Author, Note};

impl Agent {
    pub(super) async fn project_note(
        &self,
        ui: &mut dyn UserInterface,
        task: &TaskObject,
        note: &Note,
    ) -> JumabekResult<String> {
        let root = std::env::current_dir()
            .ok()
            .and_then(|cwd| project::find_root(&cwd));
        self.project_note_in(ui, task, root.as_deref(), note).await
    }

    pub(super) async fn project_note_in(
        &self,
        ui: &mut dyn UserInterface,
        task: &TaskObject,
        root: Option<&Path>,
        note: &Note,
    ) -> JumabekResult<String> {
        let Some(root) = root else {
            return Ok(
                "[PROJECT NOTE REFUSED] there is no project here: no .jumabek/ or .git above the \
                 working directory. Tell the user that /project init creates one."
                    .to_string(),
            );
        };

        let op = note.op.trim().to_lowercase();
        let writes = project::is_write(&op);

        if writes {
            if task.mode.is_read_only() {
                return Ok(format!(
                    "[{} MODE] writing a project note is not allowed: this agent is in {} mode, \
                     which is read-only.",
                    task.mode.id().to_uppercase(),
                    task.mode
                ));
            }

            if !task.mode.grants_permission_requests() {
                let unattended = task.grant.is_some() || !self.user_is_behind(task).await;
                if unattended {
                    return Ok(
                        "[PROJECT NOTE REFUSED] this is a background run in manual mode: nobody \
                         can confirm the write. Leave the note out, or mention it in your answer."
                            .to_string(),
                    );
                }

                let about = [&note.title, &note.id]
                    .into_iter()
                    .find(|text| !text.trim().is_empty())
                    .cloned()
                    .unwrap_or_default();
                let action = format!("{} a project note", op);
                let detail = format!("{}: {}", about.trim(), first_line(&note.body));

                self.agents.waiting(&task.agent_id, true).await;
                let allowed = if nobody_to_ask(task) {
                    let reply = self
                        .ask_the_user(
                            task,
                            Ask::Permission {
                                action: action.clone(),
                                description: detail,
                                risk_level: "low".to_string(),
                            },
                        )
                        .await;
                    crate::core::asking::granted(reply.as_ref())
                } else {
                    ui.ask_permission(&action, &detail, "low").await?
                };
                self.agents.waiting(&task.agent_id, false).await;

                if !allowed {
                    return Ok(
                        "[PROJECT NOTE REFUSED] the user said no to this note. Do not ask again \
                         in this conversation."
                            .to_string(),
                    );
                }
            }
        }

        ui.show_status(&format!("project note · {}", op)).await?;

        let today = chrono::Local::now().date_naive();
        Ok(match project::apply(root, today, note, Author::Agent) {
            Ok(text) => format!("[PROJECT NOTE] {}", text),
            Err(why) => format!("[PROJECT NOTE REFUSED] {}", why),
        })
    }
}
