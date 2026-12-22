use crate::core::prompt_sections;
use crate::core::roles::Role;
use crate::core::task::{LlmMessage, TaskObject};
use crate::core::usage::Composition;
use crate::error::{JumabekError, JumabekResult};
use crate::memory::StoredMessage;
use crate::token_counter;

const BUDGET_PERCENT: usize = 85;

#[derive(Clone)]
pub struct ContextBuilder {
    system_prompt: String,
    budget: usize,
}

#[derive(Debug, Clone, Default)]
pub struct Profile {
    pub stable: String,
    pub volatile: String,
}

#[derive(Debug, Clone)]
pub struct BuiltContext {
    pub messages: Vec<LlmMessage>,
    pub total_tokens: usize,
    pub trimmed_messages: usize,
    pub composition: Composition,
}

impl ContextBuilder {
    pub fn new(system_prompt: impl Into<String>, context_token_limit: u32) -> Self {
        ContextBuilder {
            system_prompt: system_prompt.into(),
            budget: context_token_limit as usize * BUDGET_PERCENT / 100,
        }
    }

    pub fn for_turn(&self, context_token_limit: u32, role: &Role) -> Self {
        ContextBuilder {
            system_prompt: prompt_sections::render(&self.system_prompt, role),
            budget: context_token_limit as usize * BUDGET_PERCENT / 100,
        }
    }

    #[cfg(test)]
    pub fn build(
        &self,
        history: &[StoredMessage],
        current: &TaskObject,
    ) -> JumabekResult<BuiltContext> {
        self.build_with_profile(history, current, &Profile::default())
    }

    #[cfg(test)]
    pub fn build_with_profile(
        &self,
        history: &[StoredMessage],
        current: &TaskObject,
        profile: &Profile,
    ) -> JumabekResult<BuiltContext> {
        self.build_with_blocks(history, current, profile, &[])
    }

    pub fn budget(&self) -> usize {
        self.budget
    }

    pub fn fold_candidate(
        &self,
        history: &[StoredMessage],
        blocks: &[String],
        percent: u32,
    ) -> Option<Folding> {
        if percent == 0 {
            return None;
        }

        let threshold = self.budget * percent.min(100) as usize / 100;
        let groups = group_by_turn(history);
        let carried: usize = blocks
            .iter()
            .map(|b| token_counter::count_message("user", b))
            .sum();
        let total: usize = groups.iter().map(Group::cost).sum::<usize>() + carried;

        if total <= threshold || groups.len() < 2 {
            return None;
        }

        let room = (threshold / 2).saturating_sub(carried);
        let mut kept = 0usize;
        let mut used = 0usize;
        for group in groups.iter().rev() {
            if kept > 0 && used + group.cost() > room {
                break;
            }
            used += group.cost();
            kept += 1;
        }

        let folded = groups.len() - kept;
        if folded == 0 {
            return None;
        }

        let old = &groups[..folded];
        Some(Folding {
            upto_id: old.last()?.last_id,
            messages: old.iter().map(|g| g.rows.len()).sum(),
            transcript: old
                .iter()
                .flat_map(|g| g.rows.iter())
                .map(|row| (row.role.clone(), row.content.clone()))
                .collect(),
        })
    }

    pub fn build_with_blocks(
        &self,
        history: &[StoredMessage],
        current: &TaskObject,
        profile: &Profile,
        blocks: &[String],
    ) -> JumabekResult<BuiltContext> {
        let current_json = serde_json::to_string(current)
            .map_err(|e| JumabekError::ParseError(format!("cannot encode task object: {}", e)))?;

        let profile_tokens = [profile.stable.as_str(), profile.volatile.as_str()]
            .iter()
            .filter(|part| !part.is_empty())
            .map(|part| token_counter::count_message("system", part))
            .sum::<usize>();

        let system_tokens =
            token_counter::count_message("system", &self.system_prompt) + profile_tokens;
        let current_tokens = token_counter::count_message("user", &current_json);
        let anchors = system_tokens + current_tokens;

        if anchors > self.budget {
            return Err(JumabekError::InternalError(format!(
                "system prompt and task object alone need {} tokens, budget is {}",
                anchors, self.budget
            )));
        }

        let block_tokens: usize = blocks
            .iter()
            .map(|b| token_counter::count_message("user", b))
            .sum();
        let blocks: &[String] = if anchors + block_tokens > self.budget {
            &[]
        } else {
            blocks
        };
        let anchors = if blocks.is_empty() {
            anchors
        } else {
            anchors + block_tokens
        };

        let groups = group_by_task(history);
        let (kept, trimmed_messages) = fit_groups(groups, self.budget - anchors, &current.task_id);

        let mut messages = Vec::with_capacity(kept.len() + 4 + blocks.len());
        messages.push(LlmMessage::new("system", self.system_prompt.clone()).unchanging());

        if !profile.stable.is_empty() {
            messages.push(LlmMessage::new("system", profile.stable.clone()).unchanging());
        }

        if !profile.volatile.is_empty() {
            messages.push(LlmMessage::new("system", profile.volatile.clone()));
        }

        let preamble = messages.len();

        for block in blocks {
            messages.push(LlmMessage::new("user", block.clone()));
        }

        if trimmed_messages > 0 {
            messages.push(LlmMessage::new(
                "user",
                format!(
                    "[{} earlier messages were trimmed from this context. \
                     They are still stored — use RequestData with source \"memory\" to recall them.]",
                    trimmed_messages
                ),
            ));
        }

        messages.extend(kept);
        let carried = messages.len();
        messages.push(LlmMessage::new("user", current_json));

        let cost = |m: &LlmMessage| token_counter::count_message(&m.role, &m.content);
        let total_tokens: usize = messages.iter().map(cost).sum();

        let prompt = cost(&messages[0]);
        let skills = serde_json::to_string(&current.skills)
            .map(|json| token_counter::count_message("user", &json))
            .unwrap_or(0);
        let context = messages[preamble..carried].iter().map(cost).sum::<usize>()
            + token_counter::count_message("user", &current.message)
            + current
                .knowledge
                .as_deref()
                .map(|text| token_counter::count_message("user", text))
                .unwrap_or(0)
            + current
                .speaker
                .as_deref()
                .map(|text| token_counter::count_message("user", text))
                .unwrap_or(0)
            + current
                .system_response
                .as_deref()
                .map(|text| token_counter::count_message("user", text))
                .unwrap_or(0);
        let other = total_tokens.saturating_sub(prompt + skills + context);

        Ok(BuiltContext {
            messages,
            total_tokens,
            trimmed_messages,
            composition: Composition {
                prompt: prompt as u32,
                skills: skills as u32,
                context: context as u32,
                other: other as u32,
            },
        })
    }
}

fn llm_role(stored: &StoredMessage) -> Option<&'static str> {
    match stored.role.as_str() {
        "user" => Some("user"),
        "assistant" => Some("assistant"),
        _ => None,
    }
}

#[derive(Debug, Clone)]
pub struct Folding {
    pub upto_id: i64,
    pub messages: usize,
    pub transcript: Vec<(String, String)>,
}

struct Group<'a> {
    rows: Vec<&'a StoredMessage>,
    messages: Vec<LlmMessage>,
    last_id: i64,
}

impl Group<'_> {
    fn cost(&self) -> usize {
        self.messages
            .iter()
            .map(|m| token_counter::count_message(&m.role, &m.content))
            .sum()
    }
}

fn per_turn_part(stored: &StoredMessage) -> String {
    stored
        .raw_json
        .as_deref()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
        .and_then(|task| {
            task.get("system_response")
                .and_then(|text| text.as_str())
                .map(str::to_string)
        })
        .unwrap_or_else(|| stored.content.clone())
}

fn group_by_task(history: &[StoredMessage]) -> Vec<Group<'_>> {
    group_rows(history, false)
}

fn group_by_turn(history: &[StoredMessage]) -> Vec<Group<'_>> {
    group_rows(history, true)
}

fn group_rows(history: &[StoredMessage], by_turn: bool) -> Vec<Group<'_>> {
    let mut groups: Vec<Group<'_>> = Vec::new();
    let mut current_key: Option<String> = None;

    for stored in history {
        let Some(role) = llm_role(stored) else {
            continue;
        };

        let key = stored
            .task_id
            .clone()
            .unwrap_or_else(|| format!("__msg_{}", stored.id));

        let message = LlmMessage::new(role, stored.llm_content());

        let next_call = by_turn
            && role == "assistant"
            && groups
                .last()
                .is_some_and(|g| g.messages.iter().any(|m| m.role == "assistant"));

        if current_key.as_deref() == Some(key.as_str())
            && !next_call
            && let Some(last) = groups.last_mut()
        {
            let message = if role == "user" {
                LlmMessage::new(role, per_turn_part(stored))
            } else {
                message
            };
            last.rows.push(stored);
            last.messages.push(message);
            last.last_id = stored.id;
            continue;
        }

        groups.push(Group {
            rows: vec![stored],
            messages: vec![message],
            last_id: stored.id,
        });
        current_key = Some(key);
    }

    groups
}

fn iterations(messages: Vec<LlmMessage>) -> Vec<Vec<LlmMessage>> {
    let mut found: Vec<Vec<LlmMessage>> = Vec::new();

    for message in messages {
        let starts_new = match found.last() {
            Some(last) => message.role == "user" && last.iter().any(|m| m.role == "assistant"),
            None => true,
        };

        if starts_new {
            found.push(vec![message]);
        } else if let Some(last) = found.last_mut() {
            last.push(message);
        }
    }

    found
}

fn fit_groups(
    groups: Vec<Group<'_>>,
    budget: usize,
    current_task: &str,
) -> (Vec<LlmMessage>, usize) {
    let mut kept_rev: Vec<Vec<LlmMessage>> = Vec::new();
    let mut used = 0usize;
    let mut trimmed = 0usize;
    let mut exhausted = false;

    for group in groups.into_iter().rev() {
        let cost = group.cost();
        let in_flight = group
            .rows
            .first()
            .is_some_and(|row| row.task_id.as_deref() == Some(current_task));

        if !exhausted && used + cost <= budget {
            used += cost;
            kept_rev.push(group.messages);
        } else if !exhausted && in_flight {
            exhausted = true;
            let mut kept_tail: Vec<Vec<LlmMessage>> = Vec::new();
            let mut full = false;

            for turn in iterations(group.messages).into_iter().rev() {
                let turn_cost: usize = turn
                    .iter()
                    .map(|m| token_counter::count_message(&m.role, &m.content))
                    .sum();

                if !full && used + turn_cost <= budget {
                    used += turn_cost;
                    kept_tail.push(turn);
                } else {
                    full = true;
                    trimmed += turn.len();
                }
            }

            kept_tail.reverse();
            kept_rev.push(kept_tail.into_iter().flatten().collect());
        } else {
            exhausted = true;
            trimmed += group.messages.len();
        }
    }

    kept_rev.reverse();
    (kept_rev.into_iter().flatten().collect(), trimmed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::task::{Constraints, InterfaceMode, SystemInfo};

    fn stored(id: i64, task: &str, role: &str, content: &str) -> StoredMessage {
        StoredMessage {
            id,
            task_id: Some(task.to_string()),
            role: role.to_string(),
            content: content.to_string(),
            raw_json: None,
        }
    }

    fn task_object() -> TaskObject {
        TaskObject {
            task_id: "t-now".to_string(),
            agent_id: "a".to_string(),
            parent_task_id: None,
            message: "открой doc.txt".to_string(),
            system_info: SystemInfo {
                os: "Windows 11".to_string(),
                shell: "powershell".to_string(),
                current_time: "2026-07-28T00:00:00Z".to_string(),
                cwd: "C:\\Users\\test".to_string(),
                jumabek_home: "C:\\Users\\test\\.jumabek".to_string(),
            },
            system_response: None,
            role: None,
            group: None,
            skills: Vec::new(),
            capabilities: vec!["execute_module".to_string()],
            constraints: Constraints {
                max_fix_iterations: 5,
            },
            iteration: 0,
            fix_iteration: 0,
            depth: 0,
            grant: None,
            origin: None,
            intelligence: None,
            interface_mode: InterfaceMode::Cli,
            mode: Default::default(),
            unattended: false,
            knowledge: None,
            speaker: None,
        }
    }

    fn stable(text: &str) -> Profile {
        Profile {
            stable: text.to_string(),
            volatile: String::new(),
        }
    }

    #[test]
    fn the_profile_rides_along_with_the_system_prompt() {
        let built = ContextBuilder::new("you are jumabek", 10_000)
            .build_with_profile(&[], &task_object(), &stable("олжас — alias: балык"))
            .unwrap();

        assert_eq!(built.messages[0].role, "system");
        assert_eq!(built.messages[1].role, "system");
        assert!(built.messages[1].content.contains("балык"));
    }

    #[test]
    fn an_empty_profile_adds_no_message() {
        let built = ContextBuilder::new("you are jumabek", 10_000)
            .build_with_profile(&[], &task_object(), &stable(""))
            .unwrap();

        assert_eq!(
            built.messages.iter().filter(|m| m.role == "system").count(),
            1
        );
    }

    #[test]
    fn a_profile_too_big_for_the_budget_is_refused_rather_than_silently_dropped() {
        let huge = "fact ".repeat(20_000);
        let result = ContextBuilder::new("short", 1_000).build_with_profile(
            &[],
            &task_object(),
            &stable(&huge),
        );

        assert!(
            result.is_err(),
            "an oversized profile was quietly ignored instead of reported"
        );
    }

    #[test]
    fn a_turn_changes_the_budget_but_keeps_a_prompt_without_markers() {
        let huge = "fact ".repeat(20_000);
        let narrow = ContextBuilder::new("short", 1_000);
        assert!(
            narrow
                .build_with_profile(&[], &task_object(), &stable(&huge))
                .is_err()
        );

        let widened = narrow.for_turn(200_000, &role("doer"));
        assert!(
            widened
                .build_with_profile(&[], &task_object(), &stable(&huge))
                .is_ok()
        );
        assert_eq!(widened.system_prompt, narrow.system_prompt);
    }

    fn role(name: &str) -> Role {
        let config: crate::configs::Config =
            toml::from_str("[memory]\n[llm]\nmodel = 'm'\nbase_uri = 'http://x'\n[agent]\n")
                .expect("the test config did not parse");
        crate::core::roles::resolve(&config, name).expect("the role does not exist")
    }

    #[test]
    fn the_system_prompt_is_byte_identical_across_turns() {
        let builder = ContextBuilder::new(crate::core::prompt_version::RELEASE, 200_000);
        let history = vec![
            stored(1, "t-1", "user", "открой файл"),
            stored(2, "t-1", "assistant", "открываю"),
        ];
        let profile = stable("олжас — alias: балык");
        let mut later = task_object();
        later.iteration = 7;
        later.fix_iteration = 2;
        later.system_info.current_time = "2026-07-28T09:41:17+05:00".to_string();
        later.system_response = Some("[SUBAGENT] done, 41 files".to_string());

        for name in ["orchestrator", "reader", "thinker", "doer", "builder"] {
            let role = role(name);
            let first = builder
                .for_turn(100_000, &role)
                .build_with_profile(&history, &task_object(), &profile)
                .unwrap();
            let second = builder
                .for_turn(100_000, &role)
                .build_with_profile(&history, &later, &profile)
                .unwrap();

            let (fixed_first, last_first) = first.messages.split_at(first.messages.len() - 1);
            let (fixed_second, last_second) = second.messages.split_at(second.messages.len() - 1);
            assert_eq!(
                fixed_first, fixed_second,
                "the {name}'s cacheable prefix moved between turns"
            );
            assert_ne!(last_first, last_second, "the test proved nothing");
        }
    }

    #[test]
    fn the_measured_parts_of_a_turn_add_up_to_the_whole() {
        let mut task = task_object();
        task.skills = vec![crate::core::task::TaskObjectSkill {
            name: "shell_executor".to_string(),
            description: "runs commands".to_string(),
            available_methods: Vec::new(),
            for_you: None,
        }];
        task.system_response = Some("a long result ".repeat(40));
        let history = vec![stored(1, "t-1", "user", "открой файл")];

        let built = ContextBuilder::new("the system prompt", 10_000)
            .build_with_profile(&history, &task, &stable("a pinned fact"))
            .unwrap();
        let parts = built.composition;

        assert_eq!(
            (parts.prompt + parts.skills + parts.context + parts.other) as usize,
            built.total_tokens
        );
        assert!(parts.skills > 0 && parts.context > 0 && parts.prompt > 0);
    }

    #[test]
    fn the_attached_knowledge_is_counted_as_context_and_leaves_the_prefix_alone() {
        let history = vec![stored(1, "t-1", "user", "открой файл")];
        let builder = ContextBuilder::new("the system prompt", 20_000);
        let plain = builder
            .build_with_profile(&history, &task_object(), &stable("a pinned fact"))
            .unwrap();

        let mut attached = task_object();
        attached.knowledge = Some("scope learning.rust ".repeat(60));
        let with = builder
            .build_with_profile(&history, &attached, &stable("a pinned fact"))
            .unwrap();

        assert!(with.composition.context > plain.composition.context);
        assert!(
            with.composition.other.abs_diff(plain.composition.other) <= 12,
            "the knowledge was counted as other overhead"
        );
        let prefix = |built: &BuiltContext| {
            built
                .messages
                .iter()
                .filter(|m| m.role == "system")
                .map(|m| m.content.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(prefix(&plain), prefix(&with));
        assert!(
            with.messages
                .last()
                .unwrap()
                .content
                .contains("scope learning.rust")
        );
    }

    #[test]
    fn the_speaker_hint_reaches_only_the_last_message_and_the_prefix_stays_the_same() {
        let history = vec![stored(1, "t-1", "user", "открой файл")];
        let builder = ContextBuilder::new("the system prompt", 20_000);
        let plain = builder
            .build_with_profile(&history, &task_object(), &stable("a pinned fact"))
            .unwrap();

        let mut heard = task_object();
        heard.speaker = Some("speaker: Айбар (0.82) [unconfirmed hint]".to_string());
        let with = builder
            .build_with_profile(&history, &heard, &stable("a pinned fact"))
            .unwrap();

        let (last, before) = with.messages.split_last().unwrap();
        let (_, plain_before) = plain.messages.split_last().unwrap();
        assert_eq!(before, plain_before);
        assert!(last.content.contains("speaker: Айбар (0.82)"), "{last:?}");
        assert!(
            before
                .iter()
                .all(|message| !message.content.contains("speaker: Айбар")),
            "the hint leaked into the prefix"
        );
    }

    #[test]
    fn a_turn_nobody_spoke_carries_no_speaker_line() {
        let built = ContextBuilder::new("the system prompt", 20_000)
            .build_with_profile(&[], &task_object(), &stable("a pinned fact"))
            .unwrap();

        assert!(
            built
                .messages
                .iter()
                .all(|message| !message.content.contains("speaker")),
            "a speaker line appeared without a voice"
        );
    }

    #[test]
    fn keeps_everything_when_it_fits() {
        let history = vec![
            stored(1, "t-1", "user", "открой файл"),
            stored(2, "t-1", "assistant", "открываю"),
        ];
        let built = ContextBuilder::new("SYSTEM", 128_000)
            .build(&history, &task_object())
            .unwrap();

        assert_eq!(built.trimmed_messages, 0);
        assert_eq!(built.messages.len(), 4);
        assert_eq!(built.messages[0].role, "system");
        assert_eq!(built.messages.last().unwrap().role, "user");
    }

    #[test]
    fn skips_skill_and_system_rows() {
        let history = vec![
            stored(1, "t-1", "user", "собери проект"),
            stored(2, "t-1", "skill", "cargo build ... 9000 lines"),
            stored(3, "t-1", "system", "internal note"),
            stored(4, "t-1", "assistant", "готово"),
        ];
        let built = ContextBuilder::new("SYSTEM", 128_000)
            .build(&history, &task_object())
            .unwrap();

        let bodies: Vec<&str> = built.messages.iter().map(|m| m.content.as_str()).collect();
        assert!(!bodies.iter().any(|b| b.contains("9000 lines")));
        assert!(!bodies.iter().any(|b| b.contains("internal note")));
    }

    #[test]
    fn prefers_raw_json_over_content() {
        let mut row = stored(1, "t-1", "assistant", "готово");
        row.raw_json = Some(r#"{"message":"готово","actions":[]}"#.to_string());

        let built = ContextBuilder::new("SYSTEM", 128_000)
            .build(&[row], &task_object())
            .unwrap();

        assert!(built.messages[1].content.contains("\"actions\""));
    }

    #[test]
    fn trims_oldest_and_marks_it() {
        let big = "x ".repeat(400);
        let history: Vec<StoredMessage> = (1..=20)
            .map(|i| {
                stored(
                    i,
                    &format!("t-{}", i),
                    if i % 2 == 0 { "assistant" } else { "user" },
                    &big,
                )
            })
            .collect();

        let built = ContextBuilder::new("SYSTEM", 5_000)
            .build(&history, &task_object())
            .unwrap();

        assert!(built.trimmed_messages > 0, "nothing was trimmed");
        assert!(built.total_tokens <= 5_000 * BUDGET_PERCENT / 100);
        assert!(built.messages[1].content.contains("were trimmed"));
        assert!(
            built
                .messages
                .last()
                .unwrap()
                .content
                .contains("открой doc.txt")
        );
    }

    #[test]
    fn never_splits_a_task_group() {
        let big = "y ".repeat(300);
        let history = vec![
            stored(1, "t-old", "user", &big),
            stored(2, "t-old", "assistant", &big),
            stored(3, "t-new", "user", "коротко"),
            stored(4, "t-new", "assistant", "ок"),
        ];

        let built = ContextBuilder::new("SYSTEM", 2_000)
            .build(&history, &task_object())
            .unwrap();

        let kept: Vec<&str> = built.messages.iter().map(|m| m.content.as_str()).collect();
        let kept_old = kept.iter().filter(|c| c.starts_with("y ")).count();
        assert!(
            kept_old == 0 || kept_old == 2,
            "task group was split: {} of 2 kept",
            kept_old
        );
    }

    fn long_running_task(iterations: i64) -> Vec<StoredMessage> {
        let filler = "x ".repeat(120);
        (1..=iterations)
            .flat_map(|i| {
                [
                    stored(2 * i - 1, "t-now", "user", &format!("CALL{i} {filler}")),
                    stored(2 * i, "t-now", "assistant", &format!("REPLY{i} {filler}")),
                ]
            })
            .collect()
    }

    fn history_part(built: &BuiltContext) -> Vec<&LlmMessage> {
        let mut part: Vec<&LlmMessage> = built
            .messages
            .iter()
            .filter(|m| m.role != "system" && !m.content.contains("were trimmed"))
            .collect();
        part.pop();
        part
    }

    #[test]
    fn an_oversized_current_task_keeps_its_latest_iterations() {
        let history = long_running_task(12);

        let built = ContextBuilder::new("SYSTEM", 2_000)
            .build(&history, &task_object())
            .unwrap();

        let kept: Vec<&LlmMessage> = history_part(&built);
        assert!(built.trimmed_messages > 0, "nothing was trimmed");
        assert!(!kept.is_empty(), "the whole in-flight task was dropped");
        assert!(
            kept.last().unwrap().content.starts_with("REPLY12"),
            "the model cannot see what it said last"
        );
        assert!(!kept.iter().any(|m| m.content.starts_with("CALL1 ")));
    }

    #[test]
    fn a_pair_of_the_current_task_is_never_split() {
        for limit in [1_500, 1_800, 2_100, 2_400, 3_000] {
            let built = ContextBuilder::new("SYSTEM", limit)
                .build(&long_running_task(12), &task_object())
                .unwrap();

            let kept = history_part(&built);
            assert_eq!(kept.len() % 2, 0, "half a pair was kept at {limit}");
            for pair in kept.chunks(2) {
                assert_eq!(pair[0].role, "user");
                assert_eq!(pair[1].role, "assistant");
            }
        }
    }

    #[test]
    fn an_older_task_is_dropped_before_the_current_one_loses_anything() {
        let filler = "y ".repeat(400);
        let mut history = vec![
            stored(1, "t-old", "user", &format!("OLD {filler}")),
            stored(2, "t-old", "assistant", &format!("OLD {filler}")),
        ];
        history.push(stored(3, "t-now", "user", "CALL1 short"));
        history.push(stored(4, "t-now", "assistant", "REPLY1 short"));

        let built = ContextBuilder::new("SYSTEM", 700)
            .build(&history, &task_object())
            .unwrap();

        let kept = history_part(&built);
        assert!(kept.iter().any(|m| m.content.starts_with("REPLY1")));
        assert!(!kept.iter().any(|m| m.content.starts_with("OLD")));
    }

    #[test]
    fn a_prior_iteration_does_not_resend_the_task_object() {
        let mut first = stored(1, "t-now", "user", "открой файл");
        first.raw_json = Some(r#"{"task":"FULL-CATALOG"}"#.to_string());
        let mut second = stored(3, "t-now", "user", "result of the call");
        second.raw_json = Some(r#"{"task":"FULL-CATALOG"}"#.to_string());
        let history = vec![
            first,
            stored(2, "t-now", "assistant", "calling"),
            second,
            stored(4, "t-now", "assistant", "calling again"),
        ];

        let built = ContextBuilder::new("SYSTEM", 20_000)
            .build(&history, &task_object())
            .unwrap();

        let catalogs = built
            .messages
            .iter()
            .filter(|m| m.content.contains("FULL-CATALOG"))
            .count();
        assert_eq!(catalogs, 1);
        assert!(
            built
                .messages
                .iter()
                .any(|m| m.content == "result of the call")
        );
    }

    #[test]
    fn a_previous_iterations_long_result_reaches_the_context_whole() {
        let long = "line of output ".repeat(300);
        let mut second = stored(3, "t-now", "user", "result cut for the index");
        second.raw_json = Some(
            serde_json::json!({"system_response": long, "skills": "FULL-CATALOG"}).to_string(),
        );
        let history = vec![
            stored(1, "t-now", "user", "открой файл"),
            stored(2, "t-now", "assistant", "calling"),
            second,
            stored(4, "t-now", "assistant", "calling again"),
        ];

        let built = ContextBuilder::new("SYSTEM", 50_000)
            .build(&history, &task_object())
            .unwrap();

        assert!(built.messages.iter().any(|m| m.content == long));
        assert!(
            !built
                .messages
                .iter()
                .any(|m| m.content.contains("FULL-CATALOG"))
        );
    }

    #[test]
    fn a_fold_never_separates_a_call_from_its_result() {
        let big = "x ".repeat(300);
        let history: Vec<StoredMessage> = (1..=16)
            .map(|i| {
                stored(
                    i,
                    "t-one",
                    if i % 2 == 1 { "user" } else { "assistant" },
                    &big,
                )
            })
            .collect();

        let fold = ContextBuilder::new("SYSTEM", 5_000)
            .fold_candidate(&history, &[], 70)
            .expect("nothing was folded");

        let cut = history
            .iter()
            .position(|m| m.id == fold.upto_id)
            .expect("the cut is not in the history");
        assert_eq!(
            history[cut].role, "user",
            "the last row folded is a call whose result stays behind"
        );
        assert_eq!(
            history[cut + 1].role,
            "assistant",
            "what is kept starts with a result whose call was folded"
        );
    }

    #[test]
    fn errors_when_anchors_alone_overflow() {
        let huge = "z ".repeat(5_000);
        let result = ContextBuilder::new(huge, 1_000).build(&[], &task_object());
        assert!(result.is_err());
    }
}
