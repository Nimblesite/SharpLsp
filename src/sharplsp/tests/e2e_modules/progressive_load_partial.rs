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

/// [DIAG-RESTORE] Opening a folder with a broken F# project isolates that project and its
/// dependents (project diagnostic `SLSPF0001` + `failed` progress) while healthy F# projects
/// load and answer hover, code lenses and clean diagnostics (#770).
#[test]
fn one_failed_restore_in_folder_leaves_other_fsharp_project_usable() {
    require_dotnet();
    let dir = tempfile::tempdir().expect("folder");
    let root = std::fs::canonicalize(dir.path()).expect("canonical folder");
    write_empty_nuget_feed(&root);
    let healthy_src = "module Healthy\n\nlet answer = 42\n\nlet twice () = answer * 2\n";
    let broken_src = "module Broken\n\nlet value = 1\n";
    let dep_src = "module Dependent\n\nlet other = 2\n";
    write_fsharp_partial_project(&root, "Healthy", healthy_src, None, None);
    write_fsharp_partial_project(
        &root,
        "Broken",
        broken_src,
        Some("SharpLsp.E2E.Missing.FSharp"),
        None,
    );
    write_fsharp_partial_project(
        &root,
        "Dependent",
        dep_src,
        None,
        Some("../Broken/Broken.fsproj"),
    );

    let mut client = LspClient::spawn_in(Stdio::null(), Some(&root));
    assert_rpc_ok(
        &client.initialize_with_options(
            json!(path_to_file_uri(&root)),
            json!({"solutionPicker": true}),
        ),
        "initialize",
    );
    let progress = wait_for_language_terminal(&mut client, "fsharp");
    let failed = progress.of("fsharp", "failed");
    assert_eq!(failed.len(), 2, "broken + dependent fail: {:?}", progress.0);
    assert_has_event_path(&failed, &root.join("Broken/Broken.fsproj"));
    assert_has_event_path(&failed, &root.join("Dependent/Dependent.fsproj"));
    let loaded = progress.of("fsharp", "loaded");
    assert_eq!(loaded.len(), 1, "healthy project only: {:?}", progress.0);
    assert_event_path(&loaded[0]["project"], &root.join("Healthy/Healthy.fsproj"));
    assert!(progress.ready("fsharp"), "F# stays usable");

    let file = path_to_file_uri(&root.join("Healthy/Healthy.fs"));
    client.open_document(&file, healthy_src);
    let hover = poll_hover_until_ready(&mut client, &file, 2, 5, COLD);
    assert!(hover.to_string().contains("int"), "F# hover: {hover}");
    let lens = client.request(
        "textDocument/codeLens",
        json!({ "textDocument": { "uri": file } }),
    );
    assert_rpc_ok(&lens, "F# codeLens on healthy project");

    assert_restore_diagnostics(
        &mut client,
        &root.join("Broken/Broken.fsproj"),
        &root.join("Dependent/Dependent.fsproj"),
        &root.join("Healthy/Healthy.fsproj"),
        "SLSPF0001",
    );
    client.shutdown_and_exit();
    client.wait_with_timeout();
}

/// [DIAG-RESTORE] Opening a folder without a solution file isolates a broken C# project and
/// its dependents (project diagnostic `SLSPC0001` + `failed` progress) while healthy C#
/// projects load and answer (#770).
#[test]
fn one_failed_restore_in_folder_leaves_other_csharp_project_usable() {
    require_dotnet();
    let dir = tempfile::tempdir().expect("folder");
    let root = std::fs::canonicalize(dir.path()).expect("canonical folder");
    write_empty_nuget_feed(&root);
    write_csharp_project(&root, "Healthy", 1);
    write_csharp_partial_project(&root, "Broken", Some("SharpLsp.E2E.Missing.CSharp"), None);
    write_csharp_partial_project(&root, "Dependent", None, Some("../Broken/Broken.csproj"));

    let mut client = LspClient::spawn_in(Stdio::null(), Some(&root));
    assert_rpc_ok(
        &client.initialize_with_options(
            json!(path_to_file_uri(&root)),
            json!({"solutionPicker": true}),
        ),
        "initialize",
    );
    let progress = wait_for_language_terminal(&mut client, "csharp");
    let failed = progress.of("csharp", "failed");
    assert_eq!(failed.len(), 2, "broken + dependent fail: {:?}", progress.0);
    assert_has_event_path(&failed, &root.join("Broken/Broken.csproj"));
    assert_has_event_path(&failed, &root.join("Dependent/Dependent.csproj"));
    let loaded = progress.of("csharp", "loaded");
    assert_eq!(loaded.len(), 1, "healthy project only: {:?}", progress.0);
    assert_event_path(&loaded[0]["project"], &root.join("Healthy/Healthy.csproj"));
    assert!(progress.ready("csharp"), "C# stays usable");

    let file = path_to_file_uri(&root.join("Healthy/Widget0.cs"));
    client.open_document(&file, &csharp_file("Healthy", 0));
    let hover = poll_hover_until_ready(&mut client, &file, 4, 16, COLD);
    assert!(hover.to_string().contains("int"), "C# hover: {hover}");
    let lens = client.request(
        "textDocument/codeLens",
        json!({ "textDocument": { "uri": file } }),
    );
    assert_rpc_ok(&lens, "C# codeLens on healthy project");

    assert_restore_diagnostics(
        &mut client,
        &root.join("Broken/Broken.csproj"),
        &root.join("Dependent/Dependent.csproj"),
        &root.join("Healthy/Healthy.csproj"),
        "SLSPC0001",
    );
    client.shutdown_and_exit();
    client.wait_with_timeout();
}

fn write_empty_nuget_feed(root: &Path) {
    let feed = root.join("feed");
    std::fs::create_dir_all(&feed).expect("empty feed");
    std::fs::write(
        root.join("nuget.config"),
        format!(
            "<configuration><packageSources><clear /><add key=\"local\" value=\"{}\" /></packageSources></configuration>",
            feed.display()
        ),
    )
    .expect("nuget.config");
}

fn write_fsharp_partial_project(
    root: &Path,
    name: &str,
    code: &str,
    package: Option<&str>,
    reference: Option<&str>,
) {
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).expect("project dir");
    let pkg = package.map_or_else(String::new, |p| {
        format!("<ItemGroup><PackageReference Include=\"{p}\" Version=\"1.0.0\" /></ItemGroup>")
    });
    let proj_ref = reference.map_or_else(String::new, |r| {
        format!("<ItemGroup><ProjectReference Include=\"{r}\" /></ItemGroup>")
    });
    let xml = format!(
        "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net10.0</TargetFramework>\
         <NuGetAudit>false</NuGetAudit><DisableImplicitFSharpCoreReference>true</DisableImplicitFSharpCoreReference>\
         </PropertyGroup><ItemGroup><Compile Include=\"{name}.fs\" /></ItemGroup>{pkg}{proj_ref}</Project>"
    );
    std::fs::write(dir.join(format!("{name}.fsproj")), xml).expect("fsproj");
    std::fs::write(dir.join(format!("{name}.fs")), code).expect("fs source");
}

fn write_csharp_partial_project(
    root: &Path,
    name: &str,
    package: Option<&str>,
    reference: Option<&str>,
) {
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).expect("project dir");
    let pkg = package.map_or_else(String::new, |p| {
        format!("<ItemGroup><PackageReference Include=\"{p}\" Version=\"1.0.0\" /></ItemGroup>")
    });
    let proj_ref = reference.map_or_else(String::new, |r| {
        format!("<ItemGroup><ProjectReference Include=\"{r}\" /></ItemGroup>")
    });
    let xml = format!(
        "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net10.0</TargetFramework>\
         <NuGetAudit>false</NuGetAudit></PropertyGroup>{pkg}{proj_ref}</Project>"
    );
    std::fs::write(dir.join(format!("{name}.csproj")), xml).expect("csproj");
    std::fs::write(dir.join(format!("{name}.cs")), csharp_file(name, 0)).expect("cs source");
}

fn wait_for_language_terminal(client: &mut LspClient, language: &str) -> Progress {
    let mut progress = Progress::default();
    let deadline = Instant::now() + COLD;
    while !progress.ready(language)
        && !progress
            .of(language, "failed")
            .iter()
            .any(|step| step["project"].is_null())
    {
        assert!(
            Instant::now() < deadline,
            "{language} must emit a terminal event: {:?}",
            progress.0
        );
        progress.keep([client.recv()]);
    }
    progress
}

fn assert_has_event_path(events: &[&Value], expected: &Path) {
    let expected = std::fs::canonicalize(expected).expect("fixture exists");
    assert!(
        events.iter().any(|event| {
            event["project"]
                .as_str()
                .and_then(|p| std::fs::canonicalize(p).ok())
                .is_some_and(|p| p == expected)
        }),
        "expected {} in {events:?}",
        expected.display()
    );
}

fn assert_restore_diagnostics(
    client: &mut LspClient,
    broken: &Path,
    dependent: &Path,
    healthy: &Path,
    expected_code: &str,
) {
    let resp = client.request("workspace/diagnostic", json!({ "previousResultIds": [] }));
    assert_rpc_ok(&resp, "workspace/diagnostic");
    let items = resp["result"]["items"].as_array().expect("items array");
    let broken_uri = path_to_file_uri(broken);
    let dep_uri = path_to_file_uri(dependent);
    let healthy_uri = path_to_file_uri(healthy);
    let has_code = |uri: &str| {
        items.iter().any(|item| {
            item["uri"].as_str() == Some(uri)
                && item["items"].as_array().is_some_and(|diags| {
                    diags
                        .iter()
                        .any(|d| d["code"].as_str() == Some(expected_code))
                })
        })
    };
    assert!(
        has_code(&broken_uri),
        "broken project diagnostic ({expected_code}) missing in {items:?}"
    );
    assert!(
        has_code(&dep_uri),
        "dependent project diagnostic ({expected_code}) missing in {items:?}"
    );
    assert!(
        !has_code(&healthy_uri),
        "healthy project must not fail restore: {items:?}"
    );
}

fn assert_event_path(actual: &Value, expected: &Path) {
    let actual = actual.as_str().expect("the progress event names its path");
    assert_eq!(
        std::fs::canonicalize(actual).expect("the reported path exists"),
        std::fs::canonicalize(expected).expect("the fixture exists"),
    );
}
