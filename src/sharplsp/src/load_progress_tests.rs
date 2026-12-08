//! The `workspace/progress` wire contract with both compilers, and the editor's
//! `sharplsp/loadProgress` shape. [PERF-PROGRESSIVE-LOAD]

use super::*;

/// The bytes a compiler sends: a positional `MessagePack` array, as
/// `LoadProgressEvent` serializes with `[Key(0..3)]`.
fn wire(phase: &str, project: &str, done: u32, total: u32) -> Vec<u8> {
    rmp_serde::to_vec(&(phase, project, done, total)).unwrap()
}

#[test]
fn every_compiler_step_reaches_the_editor_unchanged_with_its_language() {
    let (sender, receiver) = crossbeam_channel::unbounded();
    let steps = [
        ("restoring", "/w/A/A.csproj", 1, 3, "csharp"),
        ("restoring", "/w/B/B.fsproj", 2, 3, "fsharp"),
        ("loaded", "/w/C/C.fsproj", 3, 3, "fsharp"),
    ];
    for (phase, project, done, total, language) in steps {
        forward(&wire(phase, project, done, total), language, &sender).unwrap();
    }
    let sent: Vec<Notification> = receiver
        .try_iter()
        .map(|message| match message {
            Message::Notification(notification) => notification,
            other => panic!("only notifications are sent, not {other:?}"),
        })
        .collect();
    assert_eq!(sent.len(), steps.len(), "one notification per step");
    for (notification, (phase, project, done, total, language)) in sent.iter().zip(steps) {
        assert_eq!(notification.method, METHOD);
        assert_eq!(notification.params["phase"], phase);
        assert_eq!(notification.params["project"], project);
        assert_eq!(notification.params["done"], done);
        assert_eq!(notification.params["total"], total);
        assert_eq!(notification.params["language"], language);
        assert!(
            notification.params.get("solutionPath").is_some(),
            "the solution field is always present, null before a selection"
        );
    }
}

#[test]
fn a_malformed_step_is_refused_and_nothing_is_sent() {
    let (sender, receiver) = crossbeam_channel::unbounded();
    for payload in [
        Vec::new(),
        vec![0xC1],
        rmp_serde::to_vec(&("loaded", "/w/A.csproj")).unwrap(),
        rmp_serde::to_vec(&(1, 2, 3, 4)).unwrap(),
    ] {
        assert!(forward(&payload, "csharp", &sender).is_err(), "{payload:?}");
    }
    assert_eq!(
        receiver.try_iter().count(),
        0,
        "a refused step reaches no one"
    );
}

#[test]
fn the_editor_shape_names_solution_language_and_counts() {
    let step = Step {
        phase: "loaded".to_owned(),
        project: "/w/App/App.fsproj".to_owned(),
        done: 7,
        total: 52,
    };
    let selected = params(&step, "fsharp", Some("/w/Big.sln"));
    assert_eq!(selected["solutionPath"], "/w/Big.sln");
    assert_eq!(selected["language"], "fsharp");
    assert_eq!(selected["phase"], "loaded");
    assert_eq!(selected["project"], "/w/App/App.fsproj");
    assert_eq!(selected["done"], 7);
    assert_eq!(selected["total"], 52);
    let unselected = params(&step, "csharp", None);
    assert!(unselected["solutionPath"].is_null());
    assert_eq!(unselected["language"], "csharp");
    assert_eq!(unselected.as_object().map(serde_json::Map::len), Some(6));
}

#[test]
fn a_decoded_step_round_trips_every_field() {
    let decoded: Step = rmp_serde::from_slice(&wire("restoring", "/w/X.fsproj", 0, 60)).unwrap();
    assert_eq!(
        decoded,
        Step {
            phase: "restoring".to_owned(),
            project: "/w/X.fsproj".to_owned(),
            done: 0,
            total: 60,
        }
    );
}
