//! The `workspace/progress` wire contract with both compilers, and the editor's
//! `sharplsp/loadProgress` shape. [PERF-PROGRESSIVE-LOAD]

use super::*;
use crate::host_state::Host;

/// The bytes a compiler sends for a step of the open of `/w/S.sln`: a
/// positional `MessagePack` array, as declared in the typeDiagram model.
fn wire(phase: &str, project: &str, done: u32, total: u32) -> Vec<u8> {
    wire_for("/w/S.sln", phase, project, done, total)
}

/// [`wire`] for the open of `target`.
fn wire_for(target: &str, phase: &str, project: &str, done: u32, total: u32) -> Vec<u8> {
    rmp_serde::to_vec(&(phase, project, done, total, target)).unwrap()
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
        assert_eq!(notification.params["solutionPath"], "/w/S.sln");
    }
}

#[test]
fn a_malformed_step_is_refused_and_nothing_is_sent() {
    let (sender, receiver) = crossbeam_channel::unbounded();
    for payload in [
        Vec::new(),
        vec![0xC1],
        rmp_serde::to_vec(&("loaded", "/w/A.csproj")).unwrap(),
        rmp_serde::to_vec(&("loaded", "/w/A.csproj", 1, 2)).unwrap(),
        rmp_serde::to_vec(&(1, 2, 3, 4)).unwrap(),
        rmp_serde::to_vec(&("loaded", "/w/A.csproj", -1, 2, "/w/S.sln")).unwrap(),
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
        target: "/w/Big.sln".to_owned(),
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
            target: "/w/S.sln".to_owned(),
        }
    );
}

#[test]
fn each_step_names_the_solution_its_own_open_loads_through_a_switch() {
    let host = &Host::default();
    let root = std::env::temp_dir();
    let (csharp, fsharp) = (
        SidecarManager::csharp(host, &root),
        SidecarManager::fsharp(host, &root),
    );
    assert_eq!(language_name(&csharp), "csharp");
    assert_eq!(language_name(&fsharp), "fsharp");
    let (sender, receiver) = crossbeam_channel::unbounded();
    let solution_of = |receiver: &crossbeam_channel::Receiver<Message>| match receiver.try_recv() {
        Ok(Message::Notification(notification)) => notification.params["solutionPath"].clone(),
        other => panic!("one notification, not {other:?}"),
    };

    // Two opens in flight, then a late step of A after the editor switched to
    // B, then a step without a target: each names its own open, or none.
    let steps = [
        (
            "/w/A.sln",
            "loaded",
            "/w/A/A.csproj",
            1,
            2,
            "csharp",
            json!("/w/A.sln"),
        ),
        (
            "/w/B.sln",
            "loaded",
            "/w/B/B.fsproj",
            1,
            1,
            "fsharp",
            json!("/w/B.sln"),
        ),
        (
            "/w/A.sln",
            "loaded",
            "/w/A/C.csproj",
            2,
            2,
            "csharp",
            json!("/w/A.sln"),
        ),
        (
            "",
            "restoring",
            "/w/B/B.fsproj",
            1,
            1,
            "fsharp",
            Value::Null,
        ),
    ];
    for (target, phase, project, done, total, language, expected) in steps {
        forward(
            &wire_for(target, phase, project, done, total),
            language,
            &sender,
        )
        .unwrap();
        assert_eq!(
            solution_of(&receiver),
            expected,
            "{language} step of {target:?}"
        );
    }
    assert!(
        receiver.try_recv().is_err(),
        "exactly one notification per step"
    );

    // Closing a load names the solution it closes and the phase.
    finished(&csharp, "/w/B.sln", true);
    finished(&fsharp, "/w/B.sln", false);
    let closes: Vec<Value> = [csharp, fsharp]
        .iter()
        .map(
            |manager| match manager.take_notification_receiver().unwrap().try_recv() {
                Ok(crate::sidecar::manager::CompilerEvent::LoadProgress(notification)) => {
                    notification.params
                }
                _ => panic!("expected a terminal progress event"),
            },
        )
        .collect();
    assert_eq!(closes.len(), 2);
    assert_eq!(closes[0]["phase"], "ready");
    assert_eq!(closes[0]["language"], "csharp");
    assert_eq!(closes[1]["phase"], "failed");
    assert_eq!(closes[1]["language"], "fsharp");
    assert!(
        closes
            .iter()
            .all(|close| close["solutionPath"] == "/w/B.sln")
    );
    assert!(closes.iter().all(|close| close.get("project").is_none()));
}
