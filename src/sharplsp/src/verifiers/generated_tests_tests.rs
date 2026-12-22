//! Holds the shipped placement to the table `src/proofs/GeneratedTests.lean` proves, on real
//! folders. Tests [VERIFY-UI-GENERATE-TESTS], [VERIFY-PROOFS] (#742).

use serde_json::Value;

use super::*;

/// The proved table.
const PROVED: &str = include_str!("../../../../docs/models/generated-tests-conformance.json");

/// A project with xUnit or without, that references `library` when it is named.
fn project(xunit: bool, library: Option<&str>) -> String {
    let xunit = if xunit {
        "<PackageReference Include=\"xunit\" Version=\"2.9.3\" />"
    } else {
        ""
    };
    let library = library.map_or_else(String::new, |library| {
        format!("<ProjectReference Include=\"{library}\" />")
    });
    format!("<Project Sdk=\"Microsoft.NET.Sdk\"><ItemGroup>{xunit}{library}</ItemGroup></Project>")
}

/// Build the workspace of `row` in `root`.
fn build(row: &Value, root: &Path) -> std::io::Result<()> {
    let fact = |name: &str| row[name] == true;
    let (folder, library) = if fact("nested") {
        ("Orders/Tests", "..\\Orders.csproj")
    } else {
        ("Orders.Tests", "..\\Orders\\Orders.csproj")
    };
    let library = fact("references").then_some(library);
    std::fs::create_dir_all(root.join("Orders/proofs"))?;
    std::fs::create_dir_all(root.join(folder))?;
    std::fs::write(
        root.join("Orders/Orders.csproj"),
        project(fact("library_xunit"), None),
    )?;
    std::fs::write(
        root.join(folder).join("Tests.csproj"),
        project(fact("tests_xunit"), library),
    )
}

/// The folder `place` chooses for `row`, relative to `root`; `None` when it refuses.
fn placed(row: &Value, root: &Path) -> anyhow::Result<Option<String>> {
    let proof = root.join("Orders/proofs/Orders.muro");
    let chosen = root.join("Orders/proofs/Mine.cs");
    let chosen = (row["chosen"] == true).then_some(chosen);
    let params = serde_json::from_value(serde_json::json!({
        "file_path": proof, "target_language": { "kind": "CSharp" }, "output_path": chosen,
    }))?;
    let Ok(params) = place(params, root) else {
        return Ok(None);
    };
    let file = params.output_path.map_or(proof, PathBuf::from);
    let folder = paths::directory_of(file).unwrap_or_default();
    let folder = folder.strip_prefix(root)?.to_string_lossy();
    Ok(Some(paths::slashed(&folder)))
}

#[test]
fn every_small_workspace_gets_its_tests_where_the_proof_puts_them() -> anyhow::Result<()> {
    let rows: Vec<Value> = serde_json::from_str(PROVED)?;
    anyhow::ensure!(rows.len() == 32, "every combination of five facts");
    for row in rows {
        let disk = tempfile::tempdir()?;
        let root = paths::canonical_buf(disk.path()).unwrap_or_default();
        build(&row, &root)?;
        let placed = placed(&row, &root)?;
        anyhow::ensure!(
            row["placed"].as_str() == placed.as_deref(),
            "{row} is not {placed:?}"
        );
    }
    Ok(())
}
