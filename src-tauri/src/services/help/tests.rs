use super::*;

/// A build with every feature (a trial gateway and a public relay set)
const ALL: Offered = Offered {
    free_trial: true,
    public_relay: true,
};

/// A build with neither (no URLs set, as 0.2.0 ships)
const NEITHER: Offered = Offered {
    free_trial: false,
    public_relay: false,
};

fn best(question: &str) -> Option<String> {
    best_in(question, ALL)
}

fn best_in(question: &str, offered: Offered) -> Option<String> {
    answer_for(question, HelpReason::NoModel, None, offered)
        .topic
        .map(|topic| topic.id)
}

#[test]
fn the_guide_file_is_complete() {
    let topics = &guide().topics;
    assert!(topics.len() >= 10);
    let mut ids: Vec<&str> = topics.iter().map(|t| t.id.as_str()).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), topics.len(), "topic IDs are unique");
    for topic in topics {
        for language in ["en", "fr", "es", "ar", "ja"] {
            assert!(
                topic.keywords.get(language).is_some_and(|k| !k.is_empty()),
                "{} has {language} keywords",
                topic.id
            );
        }
        assert!(!topic.links.is_empty(), "{} links somewhere", topic.id);
        for link in &topic.links {
            let known = link.target.starts_with("url:https://")
                || link.target.starts_with("settings")
                || link.target.starts_with("network:")
                || [
                    "nandi",
                    "agents",
                    "library",
                    "automations",
                    "inbox",
                    "history",
                ]
                .contains(&link.target.as_str());
            assert!(known, "{}: {}", topic.id, link.target);
        }
    }
}

#[test]
fn common_questions_find_their_topic() {
    let cases = [
        ("How do I install Docker?", "install-docker"),
        ("Agents need Docker to act — what now?", "install-docker"),
        ("How do I connect a model?", "connect-model"),
        ("Where do I paste my OpenAI API key?", "api-key"),
        ("Can I sign in with Claude Code instead?", "claude-sign-in"),
        ("I want to run a local model with Ollama", "ollama"),
        ("My free tokens are used up", "free-trial"),
        ("How do I join my team's relay?", "join-relay"),
        ("How do I join the public relay?", "public-relay"),
        ("What is an agent?", "agents"),
        ("What are groups for?", "groups"),
        ("What's in the Inbox?", "inbox"),
        ("What needs approval?", "approvals"),
        ("Why does it ask before every command?", "approvals"),
        ("Why does Nandi want to get to know me?", "know-me"),
        ("What is Tell Nandi about you?", "know-me"),
        ("Where is everything?", "find-your-way"),
    ];
    for (question, topic) in cases {
        assert_eq!(best(question).as_deref(), Some(topic), "{question}");
    }
}

#[test]
fn questions_in_every_language_match() {
    assert_eq!(
        best("Comment installer Docker ?").as_deref(),
        Some("install-docker")
    );
    // Accents optional
    assert_eq!(best("ou ajouter ma cle API").as_deref(), Some("api-key"));
    assert_eq!(
        best("Comment rejoindre un relais ?").as_deref(),
        Some("join-relay")
    );
    assert_eq!(
        best("¿Cómo instalo Docker?").as_deref(),
        Some("install-docker")
    );
    // Accents optional
    assert_eq!(
        best("donde agrego mi clave API").as_deref(),
        Some("api-key")
    );
    assert_eq!(best("¿Qué es un grupo?").as_deref(), Some("groups"));
    assert_eq!(
        best("¿Qué hay en la bandeja de entrada?").as_deref(),
        Some("inbox")
    );
    assert_eq!(best("كيف أثبت دوكر؟").as_deref(), Some("install-docker"));
    assert_eq!(best("ما هو الوكيل؟").as_deref(), Some("agents"));
    assert_eq!(
        best("Dockerをインストールするには？").as_deref(),
        Some("install-docker")
    );
    assert_eq!(best("グループとは何ですか").as_deref(), Some("groups"));
}

#[test]
fn keywords_match_whole_words_only() {
    assert!(contains_keyword("my keys are gone", "key"));
    assert!(contains_keyword("add a key.", "key"));
    assert!(!contains_keyword("keyboard shortcuts", "key"));
    assert!(!contains_keyword("monkey", "key"));
    assert!(!contains_keyword("a reagent", "agent"));
}

#[test]
fn nothing_matching_offers_every_topic() {
    let answer = answer_for(
        "Bake me a cake",
        HelpReason::ModelFailed,
        Some("offline".into()),
        ALL,
    );
    assert_eq!(answer.topic, None);
    assert_eq!(answer.related.len(), guide().topics.len());
    assert_eq!(answer.reason, HelpReason::ModelFailed);
    assert_eq!(answer.detail.as_deref(), Some("offline"));
}

#[test]
fn an_answer_suggests_the_next_matches() {
    // Docker first; the free trial and models come along
    let answer = answer_for(
        "install docker and connect a model with free tokens",
        HelpReason::NoModel,
        None,
        ALL,
    );
    assert_eq!(answer.topic.unwrap().id, "install-docker");
    let related: Vec<String> = answer.related.into_iter().map(|t| t.id).collect();
    assert!(related.contains(&"connect-model".to_string()));
    assert!(related.contains(&"free-trial".to_string()));
    assert!(related.len() <= MAX_RELATED);
}

#[test]
fn a_build_without_a_feature_never_points_to_it() {
    let ids = |offered| -> Vec<String> { topics_for(offered).into_iter().map(|t| t.id).collect() };
    assert!(ids(ALL).contains(&"free-trial".to_string()));
    assert!(ids(ALL).contains(&"public-relay".to_string()));
    let neither = ids(NEITHER);
    assert!(!neither.contains(&"free-trial".to_string()));
    assert!(!neither.contains(&"public-relay".to_string()));
    assert!(neither.contains(&"join-relay".to_string()));
    // Asked about them, the guide answers with what this Nandi has
    assert_ne!(
        best_in("My free tokens are used up", NEITHER).as_deref(),
        Some("free-trial")
    );
    assert_eq!(
        best_in("How do I join the public relay?", NEITHER).as_deref(),
        Some("join-relay")
    );
    let cake = answer_for("Bake me a cake", HelpReason::NoModel, None, NEITHER);
    assert_eq!(cake.related.len(), neither.len());
    // One feature at a time
    let trial_only = Offered {
        free_trial: true,
        public_relay: false,
    };
    assert!(ids(trial_only).contains(&"free-trial".to_string()));
    assert!(!ids(trial_only).contains(&"public-relay".to_string()));
}

fn problem(topic: Option<&str>) -> Problem {
    Problem {
        id: format!("step:{topic:?}"),
        source: "step".into(),
        code: crate::services::problems::ProblemCode::ImagePullFailed,
        message: "Couldn't download it".into(),
        help_topic: topic.map(str::to_string),
        retry: None,
        first_seen: 1.0,
        last_seen: 2.0,
    }
}

#[test]
fn a_question_that_matches_nothing_gets_the_fix_for_the_problem() {
    let plain = answer_for("something broke", HelpReason::NoModel, None, ALL);
    assert_eq!(plain.topic, None);
    let answer = with_problems(
        plain,
        vec![problem(Some("image-pull-failed")), problem(None)],
        ALL,
    );
    assert_eq!(answer.topic.unwrap().id, "image-pull-failed");
    assert_eq!(answer.problems.len(), 2);
    assert!(answer.related.iter().all(|t| t.id != "image-pull-failed"));
}

#[test]
fn a_matching_question_keeps_its_topic_and_lists_the_fixes_first() {
    let plain = answer_for("how do I join a relay", HelpReason::NoModel, None, ALL);
    let answer = with_problems(plain, vec![problem(Some("port-in-use"))], ALL);
    assert_eq!(answer.topic.unwrap().id, "join-relay");
    assert_eq!(answer.related[0].id, "port-in-use");
}

#[test]
fn no_problems_changes_nothing() {
    let plain = answer_for("how do I join a relay", HelpReason::NoModel, None, ALL);
    let same = with_problems(plain.clone(), Vec::new(), ALL);
    assert_eq!(same, plain);
}

#[test]
fn a_fix_names_this_home_s_own_docker_names() {
    let topic = topics()
        .into_iter()
        .find(|t| t.id == "network-create-failed")
        .expect("the topic");
    assert_eq!(
        topic.values["agentsNetwork"],
        crate::utils::nandi_config::per_home_name("nandi-agents")
    );
    assert_eq!(topic.values["harnessNetwork"], "nandi-harness");
    // Every locale quotes the names through the values, never hard-coded
    for language in ["en", "fr", "es", "ar", "ja"] {
        let path = format!("{}/../locales/{language}.json", env!("CARGO_MANIFEST_DIR"));
        let words: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let answer = words["help.topics.network-create-failed.answer"]
            .as_str()
            .unwrap();
        assert!(answer.contains("{{agentsNetwork}}"), "{language}");
        assert!(!answer.contains("`nandi-agents`"), "{language}");
    }
}

/// A locale file's text, by language
fn locale(language: &str) -> std::collections::HashMap<String, String> {
    let text = match language {
        "en" => include_str!("../../../../locales/en.json"),
        "fr" => include_str!("../../../../locales/fr.json"),
        "es" => include_str!("../../../../locales/es.json"),
        "ar" => include_str!("../../../../locales/ar.json"),
        "ja" => include_str!("../../../../locales/ja.json"),
        other => panic!("no locale {other}"),
    };
    serde_json::from_str(text).expect("the locale is valid")
}

#[test]
fn every_topic_has_its_words_in_every_language_and_no_words_are_orphans() {
    let ids: std::collections::BTreeSet<String> =
        guide().topics.iter().map(|t| t.id.clone()).collect();
    for language in ["en", "fr", "es", "ar", "ja"] {
        let words = locale(language);
        for id in &ids {
            for part in ["title", "answer"] {
                let text = words.get(&format!("help.topics.{id}.{part}"));
                assert!(
                    text.is_some_and(|t| !t.trim().is_empty()),
                    "{language} lacks help.topics.{id}.{part}"
                );
            }
        }
        let in_locale: std::collections::BTreeSet<String> = words
            .keys()
            .filter_map(|k| k.strip_prefix("help.topics."))
            .filter_map(|k| k.rsplit_once('.').map(|(id, _)| id.to_string()))
            .collect();
        for id in &in_locale {
            assert!(
                ids.contains(id),
                "{language} has words for unknown topic {id}"
            );
        }
        for topic in &guide().topics {
            for link in &topic.links {
                assert!(
                    words.contains_key(&format!("help.links.{}", link.label)),
                    "{language} lacks help.links.{}",
                    link.label
                );
            }
        }
    }
}

#[test]
fn the_new_topics_are_found_from_english_and_other_languages() {
    let cases = [
        (
            "agent-images",
            "how do I use my own image for an agent",
            "comment utiliser ma propre image",
        ),
        (
            "shared-folders",
            "how do I share a folder with an agent",
            "ajouter un dossier partagé",
        ),
        ("mcp-servers", "add an MCP server", "añadir un servidor mcp"),
        ("aws", "set up AWS SSO", "تثبيت aws"),
        ("lock-box", "where is the lock box", "ロックボックスはどこ"),
        (
            "delegation",
            "how does an agent delegate to another",
            "子チャットとは",
        ),
        (
            "pilots-and-browser",
            "allow the browser pilot",
            "autoriser un pilote",
        ),
        ("playbooks", "what is a playbook", "手順書とは"),
        (
            "automations-and-triggers",
            "run this every day with a trigger",
            "disparador cada día",
        ),
    ];
    for (id, english, other) in cases {
        assert_eq!(best(english).as_deref(), Some(id), "{english}");
        assert_eq!(best(other).as_deref(), Some(id), "{other}");
    }
}

#[test]
fn the_help_tool_returns_the_matching_topic_with_its_words() {
    let found = tool::lookup("how do I add a shared folder", ALL);
    let topics = found["topics"].as_array().unwrap();
    assert_eq!(topics[0]["id"], "shared-folders");
    assert!(topics[0]["answer"]
        .as_str()
        .unwrap()
        .contains("Add a folder"));
    assert!(topics.len() <= 1 + MAX_RELATED);
    // A question in another language finds the same topic
    let french = tool::lookup("ajouter un dossier partagé", ALL);
    assert_eq!(french["topics"][0]["id"], "shared-folders");
}

#[test]
fn the_help_tool_lists_every_topic_when_nothing_matches() {
    let none = tool::lookup("zzzz qqqq", ALL);
    assert!(none["topics"].as_array().unwrap().is_empty());
    let index = none["index"].as_array().unwrap();
    assert_eq!(index.len(), topics_for(ALL).len());
    assert!(index.iter().any(|t| t["id"] == "lock-box"));
    let outcome = tool::call(&serde_json::json!({}));
    assert!(!outcome.is_error);
}

#[test]
fn the_help_tool_is_offered_only_to_nandi_when_listed() {
    assert!(tool::is_help_tool("help_topics"));
    assert!(!tool::is_help_tool("problems_list"));
    assert_eq!(tool::spec().name, "help_topics");
}
