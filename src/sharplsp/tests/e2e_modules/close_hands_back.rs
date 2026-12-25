//! Closing a document hands its file back to disk, whichever way the client
//! takes its diagnostics: the compiler drops the unsaved text and answers
//! from the disk text again, and once the file is deleted and the document
//! closed, nothing in that file answers any more. C# and F#, real compilers.
//! [HOVER-FSHARP-OVERLAY] [SHARPLSP-ARCHITECTURE-ROUTING] (#753, #754)
use super::*;

/// How long a compiler may take to settle on an answer.
const PATIENCE: Duration = Duration::from_secs(120);
/// How many polls in a row must agree: one answer may still be the last one.
const STEADY: usize = 3;
/// The line the declaration stands on, on disk and in the unsaved buffer.
const DECLARED: (u64, u64) = (2, 4);

/// One language's project: `Caller` uses what `Ghost` declares.
struct Haunted {
    /// The source file extension.
    extension: &'static str,
    /// The project file's name and text.
    project: (&'static str, &'static str),
    /// `Ghost` on disk, declaring on line 2.
    ghost: &'static str,
    /// `Ghost` edited and not saved: the same declaration on line 4.
    unsaved: &'static str,
    /// `Caller`, which uses the declaration.
    caller: &'static str,
    /// Where `Caller` uses it.
    used_at: (u32, u32),
}

const CSHARP: Haunted = Haunted {
    extension: "cs",
    project: (
        "Haunted.csproj",
        "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net9.0</TargetFramework><OutputType>Library</OutputType></PropertyGroup></Project>",
    ),
    ghost: "namespace Haunted;\n\npublic class Ghost\n{\n    public static int Haunt() => 1;\n}\n",
    unsaved: "namespace Haunted;\n\n\n\npublic class Ghost\n{\n    public static int Haunt() => 1;\n}\n",
    caller: "namespace Haunted;\n\npublic class Caller\n{\n    public int Call() => Ghost.Haunt();\n}\n",
    used_at: (4, 26),
};

const FSHARP: Haunted = Haunted {
    extension: "fs",
    project: (
        "Haunted.fsproj",
        "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net9.0</TargetFramework><OutputType>Library</OutputType></PropertyGroup><ItemGroup><Compile Include=\"Ghost.fs\" /><Compile Include=\"Caller.fs\" /></ItemGroup></Project>",
    ),
    ghost: "module Haunted.Ghost\n\nlet haunt () = 1\n",
    unsaved: "module Haunted.Ghost\n\n\n\nlet haunt () = 1\n",
    caller: "module Haunted.Caller\n\nlet call () = Ghost.haunt ()\n",
    used_at: (2, 21),
};

/// The project on disk: its folder, and `Ghost`'s and `Caller`'s paths.
struct Site {
    /// Keeps the folder alive.
    _tmp: tempfile::TempDir,
    /// The workspace root.
    root: PathBuf,
    /// `Ghost`'s file.
    ghost: PathBuf,
    /// `Caller`'s file.
    caller: PathBuf,
}

/// Write `language`'s project to a fresh folder and restore it.
fn site(language: &Haunted) -> Site {
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap().join("Haunted");
    std::fs::create_dir_all(&root).unwrap();
    let file = |name: &str| root.join(format!("{name}.{}", language.extension));
    let (ghost, caller) = (file("Ghost"), file("Caller"));
    std::fs::write(root.join(language.project.0), language.project.1).unwrap();
    std::fs::write(&ghost, language.ghost).unwrap();
    std::fs::write(&caller, language.caller).unwrap();
    restore_project(&root);
    Site {
        _tmp: tmp,
        root,
        ghost,
        caller,
    }
}

/// Whether `response` resolves into `Ghost`'s file, on `line` when given.
fn in_ghost(response: &Value, ghost: &Path, line: Option<u64>) -> bool {
    let location = first_location(&response["result"]);
    let name = ghost.file_name().and_then(|name| name.to_str());
    let there = location["uri"]
        .as_str()
        .zip(name)
        .is_some_and(|(uri, name)| uri.ends_with(&format!("/{name}")));
    there && line.is_none_or(|line| location["range"]["start"]["line"] == json!(line))
}

/// Ask where `Caller`'s use is defined until [`STEADY`] answers in a row
/// satisfy `accepted`; the last answer otherwise.
fn settles(
    client: &mut LspClient,
    caller: &str,
    used_at: (u32, u32),
    accepted: impl Fn(&Value) -> bool,
) -> Result<Value, Value> {
    let deadline = Instant::now() + PATIENCE;
    let mut agreed = 0;
    loop {
        let response = definition(client, caller, used_at.0, used_at.1);
        agreed = if accepted(&response) { agreed + 1 } else { 0 };
        if agreed == STEADY {
            return Ok(response);
        }
        if Instant::now() >= deadline {
            return Err(response);
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// Open `Ghost` and edit it without saving, until the compiler answers from
/// the unsaved text.
fn edit_unsaved(client: &mut LspClient, language: &Haunted, site: &Site) {
    let (ghost, caller) = (
        path_to_file_uri(&site.ghost),
        path_to_file_uri(&site.caller),
    );
    client.open_document(&ghost, language.ghost);
    client.change_document(&ghost, 2, language.unsaved);
    let moved = settles(client, &caller, language.used_at, |response| {
        in_ghost(response, &site.ghost, Some(DECLARED.1))
    });
    assert!(moved.is_ok(), "the unsaved text answers: {moved:?}");
}

/// The whole journey for one language, as a client that takes pushed
/// diagnostics drives it.
fn a_closed_document_is_handed_back(language: &Haunted) {
    require_dotnet();
    let site = site(language);
    let (ghost, caller) = (
        path_to_file_uri(&site.ghost),
        path_to_file_uri(&site.caller),
    );
    let mut client = LspClient::start_verbose();
    drop(client.initialize_with_root(json!(path_to_file_uri(&site.root))));
    client.open_document(&caller, language.caller);

    // 1. The use resolves to the declaration as it stands on disk.
    let on_disk = |response: &Value| in_ghost(response, &site.ghost, Some(DECLARED.0));
    let declared = settles(&mut client, &caller, language.used_at, on_disk);
    assert!(declared.is_ok(), "declared in Ghost on disk: {declared:?}");

    // 2. An unsaved edit moves the declaration: the buffer answers.
    edit_unsaved(&mut client, language, &site);

    // 3. Closed without saving: the disk text answers again.
    client.close_document(&ghost);
    let back = settles(&mut client, &caller, language.used_at, on_disk);
    assert!(
        back.is_ok(),
        "a closed document answers from disk: {back:?}"
    );

    // 4. Edited again, deleted on disk, then closed: nothing in that file
    //    answers any more.
    edit_unsaved(&mut client, language, &site);
    std::fs::remove_file(&site.ghost).unwrap();
    client.close_document(&ghost);
    let gone = settles(&mut client, &caller, language.used_at, |response| {
        !in_ghost(response, &site.ghost, None)
    });
    assert!(
        gone.is_ok(),
        "the deleted file's unsaved text still answers: {gone:?}"
    );

    client.shutdown_and_exit();
    client.wait_with_timeout();
}

#[test]
fn test_full_stack_fsharp_closing_a_document_hands_it_back_to_disk_even_when_the_file_is_gone() {
    a_closed_document_is_handed_back(&FSHARP);
}

#[test]
fn test_full_stack_csharp_closing_a_document_hands_it_back_to_disk_even_when_the_file_is_gone() {
    a_closed_document_is_handed_back(&CSHARP);
}
