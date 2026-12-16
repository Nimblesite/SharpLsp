//! A `.globalconfig` that the SDK discovers beside a project or above it reaches the
//! running compiler when it is created, edited and deleted (#238).
//! Implements [DIAG-LSP-REFRESH].

use super::language_gated_start::{CSPROJ, close, opened, workspace};
use super::*;

const UNUSED: &str = "namespace Gate;\npublic static class Widget { public static void Run() { int unused = 42; } }\n";

/// Pull `uri` until its unused local is reported at `severity`, or not at all.
fn until_severity(client: &mut LspClient, uri: &str, severity: Option<u64>, label: &str) {
    let unused = |items: &[Value]| {
        items
            .iter()
            .find(|item| item["code"] == "CS0219")
            .and_then(|item| item["severity"].as_u64())
    };
    let items = poll_diagnostics_until(client, uri, label, Duration::from_mins(1), |items| {
        unused(items) == severity
    });
    assert_eq!(unused(&items), severity, "{label}: {items:?}");
}

#[test]
fn a_globalconfig_created_edited_and_deleted_reaches_the_running_compiler() {
    require_dotnet();
    let (_dir, root) = workspace(&[("App/App.csproj", CSPROJ), ("App/Widget.cs", UNUSED)]);
    let mut client = opened(&root);
    let uri = path_to_file_uri(&root.join("App/Widget.cs"));
    client.open_document(&uri, UNUSED);
    until_severity(&mut client, &uri, Some(2), "the compiler's own warning");

    for config in [root.join("App/.globalconfig"), root.join(".globalconfig")] {
        let label = config.display().to_string();
        for (severity, expected) in [("error", Some(1)), ("none", None)] {
            let text =
                format!("is_global = true\ndotnet_diagnostic.CS0219.severity = {severity}\n");
            std::fs::write(&config, text).expect("write the globalconfig");
            until_severity(
                &mut client,
                &uri,
                expected,
                &format!("{severity} in {label}"),
            );
        }
        std::fs::remove_file(&config).expect("delete the globalconfig");
        until_severity(&mut client, &uri, Some(2), &format!("without {label}"));
    }
    close(client);
}
