//! Regression proofs for #713: failed ambiguous-solution opens never retry on
//! rescans or unrelated project edits, never abort the peer compiler's reload,
//! and saving an already-open source file never triggers a full workspace reload.
//! [DIAG-LSP-REFRESH] [SIDECAR-PROCESS-MEMORY]
#![expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture I/O errors"
)]

use std::sync::Arc;

use anyhow::Result;
use lsp_types::{FileChangeType, FileEvent};

use super::ReloadBatch;
use super::contract::{apply_over, graph, pull_session_over, rescan, select_and_open};
use super::rescan::{workspace, write_later};
use crate::host_state::Host;
use crate::paths;
use crate::sidecar::fake_compiler::{Fake, Fault, answering, empty};
use crate::tree_sitter_parse::LangId;
use crate::workspace_open::open_workspace;

/// Connect a fake C# compiler that refuses `workspace/open` while `extra_sln` exists.
fn ambiguous_csharp(
    host: &Host,
    runtime: &tokio::runtime::Runtime,
    extra_sln: std::path::PathBuf,
) -> Fake {
    Fake::connect_faulting(
        host,
        runtime,
        LangId::CSharp,
        answering(empty()),
        Arc::new(move |method, _| {
            if method == "workspace/open" && extra_sln.exists() {
                Some(Fault::Refuse(
                    "Found 2 solutions under root, so which one to load is ambiguous.".to_owned(),
                ))
            } else {
                None
            }
        }),
    )
}

/// A failed ambiguous-solution C# open leaves `settled = None`: rescans and
/// `.csproj` edits must not retry a guaranteed-to-fail open or short-circuit
/// F# reloads, and removing the duplicate solution lets C# retry and succeed. (#713)
#[test]
fn ambiguous_failed_open_does_not_retry_on_rescan_or_block_fsharp_reload() -> Result<()> {
    let host = &Host::default();
    let runtime = tokio::runtime::Runtime::new()?;
    let dir = workspace(&[
        ("One.sln", "sln 1"),
        ("Two.sln", "sln 2"),
        ("App/App.csproj", "<Project/>"),
        ("Fs/Fs.fsproj", "<Project/>"),
        ("Fs/Program.fs", "module Program"),
        ("Fs/obj/project.assets.json", "{}"),
    ])?;
    let path = |rel: &str| dir.path().join(rel).to_string_lossy().into_owned();

    let two_sln = dir.path().join("Two.sln");
    let csharp = ambiguous_csharp(host, &runtime, two_sln.clone());
    let fsharp = Fake::connect_as(
        host,
        &runtime,
        LangId::FSharp,
        answering(graph(&[(&path("Fs/Program.fs"), &path("Fs/Fs.fsproj"))])),
    );
    let compilers = [Some(&csharp.manager), Some(&fsharp.manager)];
    pull_session_over(host, &runtime, compilers)?;

    let root = path("");
    let csharp_open = runtime.block_on(open_workspace(&csharp.manager, &root));
    assert!(csharp_open.is_err(), "initial ambiguous C# open fails");
    select_and_open(host, &runtime, &fsharp, &root)?;

    let (cs_mark, fs_mark) = (csharp.mark()?, fsharp.mark()?);

    // Interaction 1 — repeated idle rescans retry neither C# nor F#.
    for round in 0..3 {
        apply_over(host, &runtime, compilers, &rescan())?;
        assert_eq!(
            csharp.opened(cs_mark)?.len(),
            0,
            "idle rescan round {round} must not retry ambiguous failed C# open"
        );
        assert_eq!(
            fsharp.opened(fs_mark)?.len(),
            0,
            "idle rescan round {round} must not reload untouched F#"
        );
    }

    // Interaction 2 — editing a .csproj cannot resolve 2 ambiguous .sln files.
    write_later(
        &dir.path().join("App/App.csproj"),
        "<Project Sdk=\"Microsoft.NET.Sdk\"/>",
    )?;
    let csproj_batch = ReloadBatch {
        rescan: false,
        changes: vec![FileEvent {
            uri: paths::path_to_lsp_uri(&path("App/App.csproj"))?,
            typ: FileChangeType::CHANGED,
        }],
        restore: false,
    };
    apply_over(host, &runtime, compilers, &csproj_batch)?;
    apply_over(host, &runtime, compilers, &rescan())?;
    assert_eq!(
        csharp.opened(cs_mark)?.len(),
        0,
        "editing a .csproj under ambiguous solutions must not retry C# open"
    );

    // Interaction 3 — F# project change still reloads F# even while C# failed.
    write_later(
        &dir.path().join("Fs/Fs.fsproj"),
        "<Project Sdk=\"Microsoft.NET.Sdk\"/>",
    )?;
    apply_over(host, &runtime, compilers, &rescan())?;
    assert_eq!(
        fsharp.opened(fs_mark)?.len(),
        1,
        "F# reloads cleanly without being blocked by C#'s failed open"
    );
    assert_eq!(
        csharp.opened(cs_mark)?.len(),
        0,
        "C# still stays quiet while ambiguity persists"
    );

    // Interaction 4 — removing the extra solution lets C# retry and settle.
    std::fs::remove_file(&two_sln)?;
    apply_over(host, &runtime, compilers, &rescan())?;
    assert_eq!(
        csharp.opened(cs_mark)?.len(),
        1,
        "removing the second solution resolves ambiguity and retries C# open once"
    );
    apply_over(host, &runtime, compilers, &rescan())?;
    assert_eq!(
        csharp.opened(cs_mark)?.len(),
        1,
        "subsequent idle rescan after C# settled retries nothing"
    );
    Ok(())
}

/// Saving a source file the editor holds open in VFS (including atomic-save
/// temp files that bump the parent directory's mtime) must not trigger a full
/// workspace reload on a rescan; adding a new source or editing a closed source
/// still reloads. (#713)
#[test]
fn rescan_after_saving_an_open_source_file_does_not_reload_workspace() -> Result<()> {
    let host = &Host::default();
    let runtime = tokio::runtime::Runtime::new()?;
    let dir = workspace(&[
        ("App/App.fsproj", "<Project/>"),
        ("App/Program.fs", "module Program\nlet v = 1"),
        ("App/obj/project.assets.json", "{}"),
    ])?;
    let path = |rel: &str| dir.path().join(rel).to_string_lossy().into_owned();

    let program = path("App/Program.fs");
    let fsharp = Fake::connect_as(
        host,
        &runtime,
        LangId::FSharp,
        answering(graph(&[(&program, &path("App/App.fsproj"))])),
    );
    let compilers = [None, Some(&fsharp.manager)];
    pull_session_over(host, &runtime, compilers)?;
    select_and_open(host, &runtime, &fsharp, &path("App/App.fsproj"))?;
    let mark = fsharp.mark()?;

    let program_uri = paths::path_to_lsp_uri(&program)?;
    host.vfs.open(
        program_uri.clone(),
        1,
        "module Program\nlet v = 2".to_owned(),
    );

    // Interaction 1 — editor saves open file (plus atomic temp file touching dir mtime).
    write_later(&dir.path().join("App/.Program.fs.tmp"), "tmp")?;
    std::fs::remove_file(dir.path().join("App/.Program.fs.tmp"))?;
    write_later(
        &dir.path().join("App/Program.fs"),
        "module Program\nlet v = 2",
    )?;
    apply_over(host, &runtime, compilers, &rescan())?;
    assert_eq!(
        fsharp.opened(mark)?.len(),
        0,
        "saving an open-in-VFS source file (even with dir mtime bump) must not reload workspace"
    );

    // Interaction 2 — adding a genuinely new source file in the same directory reloads.
    write_later(&dir.path().join("App/Added.fs"), "module Added")?;
    apply_over(host, &runtime, compilers, &rescan())?;
    assert_eq!(
        fsharp.opened(mark)?.len(),
        1,
        "a newly added source file in the directory still reloads"
    );

    // Interaction 3 — closing the file and editing it externally on disk reloads.
    host.vfs.close(&program_uri);
    write_later(
        &dir.path().join("App/Program.fs"),
        "module Program\nlet v = 3",
    )?;
    apply_over(host, &runtime, compilers, &rescan())?;
    assert_eq!(
        fsharp.opened(mark)?.len(),
        2,
        "a closed source edited on disk still reloads on rescan"
    );
    Ok(())
}

/// A rescan stands in for events that may have carried sources created in a
/// directory new to a loaded project. An SDK-style C# project compiles them
/// with no project edit, so only the project's own directories can tell; build
/// output in a new directory is no source and reloads nothing. [DIAG-LSP-REFRESH]
#[test]
fn a_rescan_reloads_for_sources_in_a_directory_new_to_a_loaded_project() -> Result<()> {
    let host = &Host::default();
    let runtime = tokio::runtime::Runtime::new()?;
    let dir = workspace(&[
        ("App/App.csproj", "<Project/>"),
        ("App/Program.cs", "class Program {}"),
    ])?;
    let path = |rel: &str| dir.path().join(rel).to_string_lossy().into_owned();
    let loaded = graph(&[(&path("App/Program.cs"), &path("App/App.csproj"))]);
    let csharp = Fake::connect_as(host, &runtime, LangId::CSharp, answering(loaded));
    let compilers = [Some(&csharp.manager), None];
    pull_session_over(host, &runtime, compilers)?;
    select_and_open(host, &runtime, &csharp, &path("App/App.csproj"))?;
    let mark = csharp.mark()?;
    let reopens = || -> Result<usize> {
        apply_over(host, &runtime, compilers, &rescan())?;
        Ok(csharp.opened(mark)?.len())
    };

    assert_eq!(reopens()?, 0, "an idle rescan reloads nothing");
    write_later(&dir.path().join("App/bin/Debug/App.dll"), "build output")?;
    write_later(
        &dir.path().join("App/obj/App.AssemblyInfo.cs"),
        "// generated",
    )?;
    assert_eq!(
        reopens()?,
        0,
        "build output in new directories is no source"
    );

    write_later(&dir.path().join("App/Models/Order.cs"), "class Order {}")?;
    assert_eq!(
        reopens()?,
        1,
        "a source in a directory new to the project reloads"
    );
    assert_eq!(reopens()?, 1, "and that reload's open consumed it");

    write_later(&dir.path().join("App/Assets/logo.svg"), "<svg/>")?;
    assert_eq!(
        reopens()?,
        1,
        "a new directory holding no source reloads nothing"
    );
    write_later(
        &dir.path().join("App/Features/Billing/Invoice.cs"),
        "class Invoice {}",
    )?;
    assert_eq!(reopens()?, 2, "a source nested in a new tree reloads");
    assert_eq!(reopens()?, 2, "exactly once");
    Ok(())
}
