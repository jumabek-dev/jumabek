use crate::core::roles::Role;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Audience {
    Everyone,
    Nobody,
    Roles(Vec<String>),
    Actions(Vec<String>),
}

fn names(list: &str) -> Vec<String> {
    list.split(',')
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .collect()
}

fn marker(line: &str) -> Option<Audience> {
    let inner = line
        .trim()
        .strip_prefix("<!--")?
        .strip_suffix("-->")?
        .trim();

    if inner == "all" {
        return Some(Audience::Everyone);
    }
    if inner == "doc" {
        return Some(Audience::Nobody);
    }
    if let Some(list) = inner.strip_prefix("roles:") {
        return Some(Audience::Roles(names(list)));
    }
    inner
        .strip_prefix("actions:")
        .map(|list| Audience::Actions(names(list)))
}

fn shown(audience: &Audience, role: &Role, actions: &[&str]) -> bool {
    match audience {
        Audience::Nobody => false,
        Audience::Everyone => true,
        _ if !role.built_in => true,
        Audience::Roles(wanted) => wanted.iter().any(|name| name == &role.name),
        Audience::Actions(wanted) => wanted
            .iter()
            .any(|action| actions.contains(&action.as_str())),
    }
}

pub fn render(prompt: &str, role: &Role) -> String {
    let actions = role.actions();
    let mut audience = Audience::Everyone;
    let mut text = String::with_capacity(prompt.len());
    let mut blank_before = true;

    for line in prompt.lines() {
        if let Some(next) = marker(line) {
            audience = next;
            continue;
        }
        if !shown(&audience, role, &actions) {
            continue;
        }

        let blank = line.trim().is_empty();
        if blank && blank_before {
            continue;
        }
        blank_before = blank;
        text.push_str(line);
        text.push('\n');
    }

    text.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configs::Config;
    use crate::core::agent::CAPABILITIES;
    use crate::core::prompt_version::RELEASE;
    use crate::core::roles::{self, BUILDER, DOER, ORCHESTRATOR, READER, THINKER};

    fn role(name: &str) -> Role {
        let text = "[memory]\n[llm]\nmodel = 'm'\nbase_uri = 'http://x'\n[agent]\n\
                    [roles.cook]\nprompt = 'cook'\n";
        let config: Config = toml::from_str(text).expect("the test config did not parse");
        roles::resolve(&config, name).expect("the role does not exist")
    }

    fn tokens(text: &str) -> usize {
        crate::token_counter::count_message("system", text)
    }

    #[test]
    fn each_role_gets_only_the_prompt_sections_it_needs() {
        let [orchestrator, reader, thinker, doer, builder] =
            [ORCHESTRATOR, READER, THINKER, DOER, BUILDER].map(|name| render(RELEASE, &role(name)));

        assert!(builder.contains("### Rust: the SDK") && builder.contains("GenerateChunk"));
        for (name, prompt) in [
            (ORCHESTRATOR, &orchestrator),
            (READER, &reader),
            (THINKER, &thinker),
            (DOER, &doer),
        ] {
            assert!(
                !prompt.contains("### Rust: the SDK") && !prompt.contains("GenerateChunk"),
                "the {name} was handed the skill-writing manual"
            );
        }

        assert!(orchestrator.contains("SpawnAgent") && orchestrator.contains("PostToBoard"));
        for (name, prompt) in [(READER, &reader), (THINKER, &thinker)] {
            assert!(
                !prompt.contains("SpawnAgent"),
                "the {name} was handed the delegation manual"
            );
        }

        assert!(reader.contains("ExecuteModule"));
        assert!(
            !thinker.contains("ExecuteModule"),
            "a thinker was told how to call skills it may not call"
        );

        for prompt in [&orchestrator, &reader, &thinker, &doer, &builder] {
            assert!(prompt.starts_with("You are JumaBek"));
            assert!(
                !prompt.contains("<!--"),
                "a marker reached the model: {}",
                prompt.lines().find(|l| l.contains("<!--")).unwrap_or("")
            );
        }

        let size = |prompt: &String| tokens(prompt);
        assert!(
            size(&thinker) < size(&reader),
            "a thinker needs less than a reader"
        );
        assert!(size(&reader) < size(&doer));
        assert!(size(&doer) < size(&orchestrator));
        assert!(size(&orchestrator) < tokens(RELEASE));
        assert!(size(&builder) < tokens(RELEASE));
    }

    #[test]
    fn every_action_a_role_may_use_is_documented_in_its_prompt() {
        for name in [ORCHESTRATOR, READER, THINKER, DOER, BUILDER] {
            let role = role(name);
            let prompt = render(RELEASE, &role);
            let allowed = role.actions();

            for action in CAPABILITIES {
                let documented = prompt.contains(&format!("\"type\":\"{action}\""))
                    || prompt.contains(&format!("**{action}**"));
                let refused = roles::refusal(&role, &roles::sample_action(action), Some(true));

                assert_eq!(
                    allowed.contains(&action),
                    documented,
                    "the {name} and {action} disagree: allowed or documented, not both"
                );
                assert_eq!(
                    refused.is_none(),
                    allowed.contains(&action),
                    "the {name} and {action}: the dispatcher disagrees with actions()"
                );
            }
        }
    }

    #[test]
    fn the_knowledge_sections_reach_only_the_roles_that_have_the_actions() {
        let shown = |name: &str, needle: &str| render(RELEASE, &role(name)).contains(needle);

        for name in [ORCHESTRATOR, READER, DOER, BUILDER, "cook"] {
            assert!(
                shown(name, "\"type\":\"KnowledgeSearch\""),
                "{name} cannot read"
            );
        }
        for name in [DOER, BUILDER, "cook"] {
            assert!(
                shown(name, "\"type\":\"KnowledgeWrite\""),
                "{name} cannot write"
            );
        }
        for name in [ORCHESTRATOR, READER] {
            assert!(
                !shown(name, "\"type\":\"KnowledgeWrite\""),
                "the {name} was shown how to write knowledge"
            );
        }
        assert!(
            !shown(THINKER, "knowledge base"),
            "a thinker was told about the knowledge base"
        );
    }

    #[test]
    fn every_role_is_told_how_to_write_a_memory_query() {
        for name in [ORCHESTRATOR, READER, THINKER, DOER, BUILDER, "cook"] {
            let prompt = render(RELEASE, &role(name));
            assert!(prompt.contains("The index is lexical"), "{name}");
        }
    }

    #[test]
    fn the_actions_a_role_may_use_follow_from_its_powers() {
        let allowed = |name: &str| role(name).actions();

        assert!(allowed(THINKER).iter().all(|a| *a != "ExecuteModule"));
        assert!(allowed(READER).contains(&"ExecuteModule"));
        assert!(allowed(BUILDER).contains(&"GenerateChunk"));
        for name in [ORCHESTRATOR, READER, THINKER, DOER] {
            assert!(
                !allowed(name).contains(&"GenerateChunk"),
                "{name} may write skills"
            );
        }
        assert!(allowed(ORCHESTRATOR).contains(&"SpawnAgent"));
        assert!(allowed(DOER).contains(&"SpawnAgent"));
        assert!(allowed(BUILDER).contains(&"SpawnAgent"));
        for name in [READER, THINKER] {
            assert!(!allowed(name).contains(&"SpawnAgent"), "{name} may spawn");
            assert!(
                allowed(name).contains(&"PostToBoard"),
                "{name} cannot report"
            );
        }
    }

    #[test]
    fn a_custom_role_gets_the_full_prompt() {
        let cook = role("cook");
        assert!(!cook.built_in);

        let prompt = render(RELEASE, &cook);

        for action in CAPABILITIES {
            assert!(
                prompt.contains(&format!("\"type\":\"{action}\"")),
                "a custom role is not shown {action}"
            );
        }
        assert!(prompt.contains("### Rust: the SDK"));
        assert!(!prompt.contains("<!--"));
        assert_eq!(cook.actions(), CAPABILITIES.to_vec());
        assert!(tokens(&prompt) > tokens(&render(RELEASE, &role(ORCHESTRATOR))));
    }

    #[test]
    fn a_prompt_without_markers_is_sent_whole_to_every_role() {
        let plain = "You are JumaBek.\n\nA user's own prompt.\n\n\nWith their own rules.";

        for name in [ORCHESTRATOR, READER, THINKER, DOER, BUILDER, "cook"] {
            assert_eq!(
                render(plain, &role(name)),
                "You are JumaBek.\n\nA user's own prompt.\n\nWith their own rules.",
                "{name}"
            );
        }
    }

    #[test]
    fn a_marker_shows_the_text_below_it_to_the_roles_it_names_until_the_next_one() {
        let prompt = "top\n<!-- roles: reader -->\nonly readers\n<!-- all -->\nbottom";

        assert_eq!(render(prompt, &role(READER)), "top\nonly readers\nbottom");
        assert_eq!(render(prompt, &role(DOER)), "top\nbottom");
        assert_eq!(render(prompt, &role("cook")), "top\nonly readers\nbottom");
    }

    #[test]
    fn a_documentation_block_is_never_sent_to_anybody() {
        let prompt = "<!-- doc -->\nhow this file works\n<!-- all -->\nYou are JumaBek.";

        for name in [ORCHESTRATOR, THINKER, "cook"] {
            assert_eq!(render(prompt, &role(name)), "You are JumaBek.", "{name}");
        }
    }

    #[test]
    fn the_same_role_gets_the_same_bytes_every_time() {
        let first = render(RELEASE, &role(DOER));
        let second = render(RELEASE, &role(DOER));

        assert_eq!(first, second);
    }

    #[test]
    #[ignore]
    fn how_big_is_each_roles_prompt() {
        println!("whole file: {} tokens", tokens(RELEASE));
        for name in [ORCHESTRATOR, READER, THINKER, DOER, BUILDER, "cook"] {
            let prompt = render(RELEASE, &role(name));
            println!("{name}: {} chars, {} tokens", prompt.len(), tokens(&prompt));
        }
    }
}
