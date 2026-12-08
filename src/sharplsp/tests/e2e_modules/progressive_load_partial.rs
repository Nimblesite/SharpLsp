use super::*;

/// [DIAG-RESTORE] Partial C# loads publish individual failure before language readiness.
#[test]
fn one_failed_restore_leaves_the_other_csharp_project_usable() {
    require_dotnet();
    let dir = tempfile::tempdir().expect("solution folder");
    let root = std::fs::canonicalize(dir.path()).expect("canonical folder");
    for project in ["Healthy", "Broken"] {
        write_csharp_project(&root, project, 1);
    }
    std::fs::write(
        root.join("Broken/Directory.Build.targets"),
        r#"
        <Project><Target Name="RejectRestore" BeforeTargets="Restore">
          <Error Text="The fixture rejects only this project's restore." />
        </Target></Project>
        "#,
    )
    .expect("offline restore failure in one SDK project");
    Solution::write_slnx(
        &root,
        "Partial.slnx",
        &[],
        &["Healthy".into(), "Broken".into()],
    );
    let solution = root.join("Partial.slnx");
    let mut client = LspClient::spawn_in(Stdio::null(), Some(&root));
    assert_rpc_ok(
        &client.initialize_with_options(
            json!(path_to_file_uri(&root)),
            json!({"solutionPicker": true, "solutionPath": solution}),
        ),
        "initialize",
    );
    let mut progress = Progress::default();
    let deadline = Instant::now() + COLD;
    while !progress.ready("csharp")
        && !progress
            .of("csharp", "failed")
            .iter()
            .any(|step| step["project"].is_null())
    {
        assert!(
            Instant::now() < deadline,
            "C# must emit a terminal event: {:?}",
            progress.0
        );
        progress.keep([client.recv()]);
    }
    let failed = progress.of("csharp", "failed");
    assert_eq!(failed.len(), 1, "one failure: {:?}", progress.0);
    assert_event_path(&failed[0]["project"], &root.join("Broken/Broken.csproj"));
    assert_event_path(&failed[0]["solutionPath"], &solution);
    let loaded = progress.of("csharp", "loaded");
    assert_eq!(loaded.len(), 1, "healthy project only");
    assert_event_path(&loaded[0]["project"], &root.join("Healthy/Healthy.csproj"));
    assert!(progress.ready("csharp"), "the language stays usable");

    let file = path_to_file_uri(&root.join("Healthy/Widget0.cs"));
    client.open_document(&file, &csharp_file("Healthy", 0));
    let hover = poll_hover_until_ready(&mut client, &file, 4, 16, COLD);
    assert!(
        hover.to_string().contains("int"),
        "healthy compiler hover: {hover}"
    );
    client.shutdown_and_exit();
    client.wait_with_timeout();
}

fn assert_event_path(actual: &Value, expected: &Path) {
    let actual = actual.as_str().expect("the progress event names its path");
    assert_eq!(
        std::fs::canonicalize(actual).expect("the reported path exists"),
        std::fs::canonicalize(expected).expect("the fixture exists"),
    );
}
