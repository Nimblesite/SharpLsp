//! The wizard's requests against the real host: every system added is checked at once, and
//! adding one never switches another off. Tests [VERIFY-UI-WIZARD], [VERIFY-CONFIG],
//! [VERIFY-GENERIC-NEUTRAL].
#![expect(
    clippy::panic_in_result_fn,
    reason = "tests assert and propagate fixture I/O errors with `?`"
)]
use super::*;

/// Every system the wizard offers.
const SYSTEMS: [&str; 4] = ["muro", "leantesting", "osprey", "lean"];

/// A host open on a folder with one F# and one C# project, and `config` when there is one.
fn open(config: Option<&str>, trusted: bool) -> anyhow::Result<(tempfile::TempDir, LspClient)> {
    let folder = tempfile::TempDir::new()?;
    for project in ["Pricing.fsproj", "Orders.csproj"] {
        std::fs::write(
            folder.path().join(project),
            "<Project Sdk=\"Microsoft.NET.Sdk\" />\n",
        )?;
    }
    let sidecar_free = "[csharp]\nenabled=false\n[fsharp]\nenabled=false\n";
    std::fs::write(
        folder.path().join("sharplsp.toml"),
        format!("{}{sidecar_free}", config.unwrap_or_default()),
    )?;
    let mut client = LspClient::spawn_in(Stdio::null(), Some(folder.path()));
    let uri = path_to_file_uri(folder.path());
    let ready = client.initialize_with_params(json!({
        "processId": null, "capabilities": {}, "rootUri": uri,
        "workspaceFolders": [{ "uri": uri, "name": "Shop" }]
    }));
    assert_rpc_ok(&ready, "the host starts");
    client.notify(
        "workspace/didChangeConfiguration",
        json!({ "settings": { "workspaceTrusted": trusted } }),
    );
    Ok((folder, client))
}

/// Add `system` to `project`, as the wizard does.
fn add(client: &mut LspClient, folder: &Path, project: &str, system: &str) -> Value {
    client.request(
        "sharplsp/verify/add",
        json!({ "workspaceRoot": folder, "projectPath": folder.join(project), "verifier": system }),
    )
}

/// Check `file` now, without waiting for anything first.
fn verdict(client: &mut LspClient, file: &Value) -> Value {
    let answer = client.request(
        "workspace/executeCommand",
        json!({ "command": "sharplsp.lspVerify.verifyFile", "arguments": [{ "file_path": file }] }),
    );
    answer
        .pointer("/result/verdict/kind")
        .cloned()
        .unwrap_or(answer)
}

/// Add every system to both projects, checking each new proof at once and all of them after.
fn every_system_joins(config: Option<&str>) -> anyhow::Result<String> {
    let (folder, mut client) = open(config, true)?;
    let mut proofs = Vec::new();
    for system in SYSTEMS {
        for project in ["Pricing.fsproj", "Orders.csproj"] {
            let added = add(&mut client, folder.path(), project, system);
            assert_rpc_ok(&added, system);
            let file = added["result"]["verifyFile"].clone();
            assert_eq!(
                verdict(&mut client, &file),
                "Proved",
                "{system} in {project}"
            );
            proofs.push((system, file));
        }
    }
    for (system, file) in proofs {
        let kept = verdict(&mut client, &file);
        assert_eq!(kept, "Proved", "{system} was switched off by a later one");
    }
    Ok(std::fs::read_to_string(
        folder.path().join("sharplsp.toml"),
    )?)
}

#[test]
fn automatic_systems_stay_automatic() -> anyhow::Result<()> {
    let text = every_system_joins(None)?;
    assert!(!text.contains("verif"), "nothing needed writing: {text}");
    Ok(())
}

#[test]
fn a_chosen_list_grows_and_applies_before_the_answer() -> anyhow::Result<()> {
    let text = every_system_joins(Some("[verify]\nverifiers = [\"lean\"] # ours\n"))?;
    assert!(
        text.contains("verifiers = [\"lean\", \"muro\", \"leantesting\", \"osprey\"] # ours"),
        "{text}"
    );
    Ok(())
}

#[test]
fn an_untrusted_workspace_gets_nothing() -> anyhow::Result<()> {
    let (folder, mut client) = open(None, false)?;
    for system in SYSTEMS {
        let refused = add(&mut client, folder.path(), "Pricing.fsproj", system);
        let message = refused.pointer("/error/message").and_then(Value::as_str);
        assert!(
            message.is_some_and(|message| message.contains("trust this workspace")),
            "{refused}"
        );
    }
    let mut left: Vec<_> = std::fs::read_dir(folder.path())?
        .filter_map(|entry| Some(entry.ok()?.file_name()))
        .collect();
    left.sort();
    assert_eq!(left, ["Orders.csproj", "Pricing.fsproj", "sharplsp.toml"]);
    Ok(())
}
