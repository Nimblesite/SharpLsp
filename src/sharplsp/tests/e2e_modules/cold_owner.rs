//! The first C# document of a window whose folder holds no C# loads the project
//! that owns it, so the project's unopened files report their errors (#470).
//! Implements [SCRIPT-CONE], [SCRIPT-ROUTE-LAZY] and [DIAG-TRUTH-GUARANTEES].

use super::language_gated_start::{CS_LIB, CSPROJ, FS_LIB, FSPROJ, close, opened, workspace};
use super::lazy_routing::hover_answered;
use super::*;

const CLOSED: &str =
    "namespace Gate;\npublic static class Closed { public static int Answer => \"wrong\"; }\n";

/// `folder`'s closed file reports exactly its one `CS0029`.
fn assert_wrong_type(client: &mut LspClient, folder: &Path) {
    let uri = path_to_file_uri(&folder.join("Closed.cs"));
    let errors = pull_error_diagnostics(client, &uri, &uri);
    assert_eq!(errors.len(), 1, "{uri}: {errors:?}");
    assert_eq!(errors[0]["code"], "CS0029", "{uri}");
    assert_eq!(errors[0]["range"]["start"]["line"], 1, "{uri}: in place");
}

/// Open `folder`'s source and wait for the compiler to answer it.
fn open_source(client: &mut LspClient, folder: &Path) {
    let uri = path_to_file_uri(&folder.join("Library.cs"));
    client.open_document(&uri, CS_LIB);
    let hover = hover_answered(client, &uri, 1, 48);
    assert!(hover.contains("Value"), "Roslyn answers {uri}: {hover}");
}

#[test]
fn a_csharp_source_opened_beside_an_fsharp_folder_loads_its_project() {
    require_dotnet();
    let (_dir, root) = workspace(&[
        ("fs/Lib.fsproj", FSPROJ),
        ("fs/Library.fs", FS_LIB),
        ("one/One.csproj", CSPROJ),
        ("one/Library.cs", CS_LIB),
        ("one/Closed.cs", CLOSED),
        ("two/Two.csproj", CSPROJ),
        ("two/Library.cs", CS_LIB),
        ("two/Closed.cs", CLOSED),
    ]);
    for project in ["one", "two"] {
        let restored = std::process::Command::new("dotnet")
            .args(["restore", "--verbosity", "quiet"])
            .current_dir(root.join(project))
            .status()
            .expect("run dotnet restore");
        assert!(restored.success(), "{project} restores");
    }
    let mut client = opened(&root.join("fs"));
    client.open_document(&path_to_file_uri(&root.join("fs/Library.fs")), FS_LIB);

    // Interaction 1 — the first C# source loads its project, closed files included.
    open_source(&mut client, &root.join("one"));
    assert_wrong_type(&mut client, &root.join("one"));

    // Interaction 2 — a second project loads beside it, and the first keeps its error.
    open_source(&mut client, &root.join("two"));
    assert_wrong_type(&mut client, &root.join("two"));
    assert_wrong_type(&mut client, &root.join("one"));
    close(client);
}
