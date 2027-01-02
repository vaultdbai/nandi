use std::sync::Arc;

use serde_json::Value;

use super::*;
use crate::db::Db;
use crate::services::events::tests::RecordingSink;
use crate::services::images::SandboxImage;

fn recorded() -> (Problems, Arc<RecordingSink>) {
    let sink = Arc::new(RecordingSink::default());
    let problems = Problems::new();
    problems.attach(&EventBus::new(Db::in_memory(), sink.clone()));
    (problems, sink)
}

fn pull_failed(message: &str) -> Report {
    Report::new("image:runtime", ProblemCode::ImagePullFailed, message).retry(
        RetryAction::PullImage {
            image: SandboxImage::Runtime,
        },
    )
}

#[test]
fn a_report_is_listed_with_its_help_topic_and_retry() {
    let (problems, sink) = recorded();
    problems.report(pull_failed("Couldn't download it (timed out)"));
    let list = problems.list();
    assert_eq!(list.len(), 1);
    let problem = &list[0];
    assert_eq!(problem.id, "image:runtime:ImagePullFailed");
    assert_eq!(problem.help_topic.as_deref(), Some("image-pull-failed"));
    assert!(problem.retry.is_some());
    assert_eq!(sink.names(), vec!["problems://changed"]);
}

#[test]
fn the_same_problem_again_is_one_problem_and_one_announcement() {
    let (problems, sink) = recorded();
    problems.report(pull_failed("timed out"));
    let first = problems.list()[0].first_seen;
    problems.report(pull_failed("timed out"));
    assert_eq!(problems.list().len(), 1);
    assert_eq!(problems.list()[0].first_seen, first);
    assert_eq!(sink.names().len(), 1, "nothing new to announce");
    problems.report(pull_failed("a different reason"));
    assert_eq!(problems.list()[0].message, "a different reason");
    assert_eq!(sink.names().len(), 2);
}

#[test]
fn a_step_that_works_clears_its_own_problem_only() {
    let (problems, sink) = recorded();
    problems.report(pull_failed("timed out"));
    problems.report(Report::new(
        "network:agents",
        ProblemCode::NetworkCreateFailed,
        "Could not create the network",
    ));
    sink.take();
    problems.clear_source("image:runtime");
    let left = problems.list();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].source, "network:agents");
    assert_eq!(sink.names(), vec!["problems://changed"]);
    problems.clear_source("image:runtime");
    assert_eq!(sink.names().len(), 1, "clearing nothing announces nothing");
    problems.clear_source("network:agents");
    assert!(problems.list().is_empty());
}

#[test]
fn dismiss_removes_it_and_a_new_failure_brings_it_back() {
    let (problems, _sink) = recorded();
    problems.report(pull_failed("timed out"));
    let id = problems.list()[0].id.clone();
    assert!(problems.dismiss(&id));
    assert!(!problems.dismiss(&id));
    problems.report(pull_failed("timed out"));
    assert_eq!(problems.list().len(), 1);
}

#[test]
fn the_errors_own_words_pick_the_known_fix() {
    let cases = [
        (
            "write /var/lib: no space left on device",
            ProblemCode::NoDiskSpace,
        ),
        (
            "Bind for 0.0.0.0:3000 failed: port is already allocated",
            ProblemCode::PortInUse,
        ),
        (
            "Egress proxy could not bind: Address already in use (os error 98)",
            ProblemCode::PortInUse,
        ),
        (
            "Docker isn't running. Start Docker Desktop, then try again.",
            ProblemCode::DockerNotRunning,
        ),
        (
            "Could not create the nandi-agents network: error trying to connect: pipe",
            ProblemCode::DockerNotRunning,
        ),
        (
            "Docker is not available: no socket",
            ProblemCode::DockerNotInstalled,
        ),
        ("unauthorized: denied", ProblemCode::ImagePullFailed),
    ];
    for (message, expected) in cases {
        let found = ProblemCode::from_message(ProblemCode::ImagePullFailed, message);
        assert_eq!(found, expected, "{message}");
    }
}

#[test]
fn every_known_fix_has_a_topic_in_the_guide() {
    let topics: Vec<String> = crate::services::help::topics()
        .into_iter()
        .map(|t| t.id)
        .collect();
    for code in [
        ProblemCode::DockerNotInstalled,
        ProblemCode::DockerNotRunning,
        ProblemCode::ImagePullFailed,
        ProblemCode::NetworkCreateFailed,
        ProblemCode::PortInUse,
        ProblemCode::NoDiskSpace,
        ProblemCode::SettingsUnreadable,
    ] {
        let topic = code.help_topic().expect("a known fix has a topic");
        assert!(
            topics.iter().any(|id| id == topic),
            "{topic} is in the guide"
        );
    }
}

#[test]
fn secrets_in_the_message_are_removed() {
    let (problems, _sink) = recorded();
    problems.report(Report::new(
        "image:runtime",
        ProblemCode::ImagePullFailed,
        "denied for ghp_abcdefghijklmnopqrstuvwxyz0123456789",
    ));
    assert!(!problems.list()[0].message.contains("ghp_abcdefgh"));
}

#[test]
fn a_failure_another_step_already_reported_is_not_listed_twice() {
    let (problems, _sink) = recorded();
    problems.report(pull_failed("Couldn't download it"));
    problems.report_unless_known(Report::new(
        "container:writer",
        ProblemCode::ContainerStartFailed,
        "Couldn't download it",
    ));
    assert_eq!(problems.list().len(), 1);
}

#[test]
fn nandis_tool_shows_each_problem_with_its_known_fix() {
    let (problems, _sink) = recorded();
    problems.report(pull_failed("Couldn't download it (timed out)"));
    problems.report(Report::new(
        "web:server",
        ProblemCode::WebServerFailed,
        "The web access server could not start",
    ));
    let now = crate::db::now_ms() as f64;
    let seen: Vec<Value> = problems
        .list()
        .iter()
        .map(|p| tool::for_model(p, now))
        .collect();
    let pull = seen
        .iter()
        .find(|p| p["id"] == "image:runtime:ImagePullFailed")
        .unwrap();
    assert_eq!(pull["help_topic"], "image-pull-failed");
    assert_eq!(pull["suggestion_title"], "An image didn't download");
    assert!(pull["suggestion"].as_str().unwrap().contains("ghcr.io"));
    assert_eq!(pull["can_retry"], true);
    let web = seen
        .iter()
        .find(|p| p["id"] == "web:server:WebServerFailed")
        .unwrap();
    assert!(web["suggestion"].is_null());
    assert_eq!(web["can_retry"], false);
}

#[test]
fn every_known_fix_has_english_words_for_nandi() {
    for code in [
        ProblemCode::DockerNotInstalled,
        ProblemCode::DockerNotRunning,
        ProblemCode::ImagePullFailed,
        ProblemCode::NetworkCreateFailed,
        ProblemCode::PortInUse,
        ProblemCode::NoDiskSpace,
        ProblemCode::SettingsUnreadable,
    ] {
        let topic = code.help_topic().unwrap();
        let fix = suggestions::suggestion(topic).expect("english words");
        assert!(!fix.answer.is_empty(), "{topic}");
    }
}

#[test]
fn a_step_that_no_longer_exists_is_over() {
    let (problems, _sink) = recorded();
    for id in ["a", "b"] {
        problems.report(Report::new(
            format!("trigger:{id}"),
            ProblemCode::TriggerNotScheduled,
            "bad schedule",
        ));
    }
    problems.report(pull_failed("timed out"));
    problems.keep_only("trigger:", &["trigger:a".to_string()]);
    let sources: Vec<String> = problems.list().into_iter().map(|p| p.source).collect();
    assert!(sources.contains(&"trigger:a".to_string()));
    assert!(!sources.contains(&"trigger:b".to_string()));
    assert!(sources.contains(&"image:runtime".to_string()));
}

#[test]
fn a_run_for_someone_else_gets_no_problems() {
    use crate::model::SourceType;
    assert!(!tool::allowed_in(Some(SourceType::Agent)));
    assert!(tool::allowed_in(None));
}
