//! Where generated C# tests go: a project that built before still builds. The real host and
//! the real generator. Tests [VERIFY-UI-GENERATE-TESTS] (#742).
#![expect(
    clippy::panic_in_result_fn,
    reason = "tests assert and propagate fixture I/O errors with `?`"
)]
use super::*;

/// A C# library with no test framework.
const LIBRARY: &str = "<Project Sdk=\"Microsoft.NET.Sdk\" />\n";
/// A project that references xUnit.
const XUNIT: &str = "<Project Sdk=\"Microsoft.NET.Sdk\"><ItemGroup><PackageReference Include=\"xunit\" Version=\"2.9.3\" /></ItemGroup></Project>\n";
/// An xUnit project that tests the library, spelled as Visual Studio spells it.
const TESTS: &str = "<Project Sdk=\"Microsoft.NET.Sdk\"><ItemGroup><PackageReference Include=\"xunit.v3\" Version=\"3.2.2\" /><ProjectReference Include=\"..\\Orders\\Orders.csproj\" /></ItemGroup></Project>\n";
/// A book with one closed equation.
const BOOK: &str = "def keep : run Π (%1 value : Nat) → Nat :=\n  λ (%1 value : Nat) → value\n\ndef keep-unchanged : evidence {keep 1 ≡ 1 : Nat} := refl\n";
/// Where the book lies.
const PROOF: &str = "Orders/proofs/Orders.muro";

/// A trusted host open on `files` and the book.
fn open(files: &[(&str, &str)]) -> anyhow::Result<(tempfile::TempDir, LspClient)> {
    let folder = tempfile::TempDir::new()?;
    let settings = (
        "sharplsp.toml",
        "[csharp]\nenabled=false\n[fsharp]\nenabled=false\n",
    );
    for (name, text) in files.iter().chain(&[settings, (PROOF, BOOK)]) {
        let path = folder.path().join(name);
        std::fs::create_dir_all(path.parent().expect("a fixture folder"))?;
        std::fs::write(path, text)?;
    }
    let mut client = LspClient::spawn_in(Stdio::null(), Some(folder.path()));
    let uri = path_to_file_uri(folder.path());
    let ready = client.initialize_with_params(json!({
        "processId": null, "capabilities": {}, "rootUri": uri,
        "workspaceFolders": [{ "uri": uri, "name": "Shop" }]
    }));
    assert_rpc_ok(&ready, "the host starts");
    client.notify(
        "workspace/didChangeConfiguration",
        json!({ "settings": { "workspaceTrusted": true } }),
    );
    Ok((folder, client))
}

/// Generate `language` tests from the book, into `output` when it is given.
fn generate(client: &mut LspClient, folder: &Path, language: &str, output: Option<&str>) -> Value {
    let mut params =
        json!({ "file_path": folder.join(PROOF), "target_language": { "kind": language } });
    if let Some(output) = output {
        params["output_path"] = json!(folder.join(output));
    }
    client.request(
        "workspace/executeCommand",
        json!({ "command": "sharplsp.lspVerify.generateTests", "arguments": [params] }),
    )
}

/// Every generated file under `folder`, relative to it.
fn generated(folder: &Path) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let mut pending = vec![folder.to_path_buf()];
    while let Some(next) = pending.pop() {
        for path in std::fs::read_dir(next).expect("a folder").flatten() {
            let path = path.path();
            if path.is_dir() {
                pending.push(path);
            } else if path
                .extension()
                .is_some_and(|kind| kind == "cs" || kind == "fs")
            {
                let name = path.strip_prefix(folder).expect("beneath the folder");
                found.push(name.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    found
}

/// Generating C# tests writes exactly `expected`, and the answer names it.
fn lands(files: &[(&str, &str)], expected: &str) -> anyhow::Result<()> {
    let (folder, mut client) = open(files)?;
    let answer = generate(&mut client, folder.path(), "CSharp", None);
    assert_rpc_ok(&answer, expected);
    assert_eq!(generated(folder.path()), [expected], "{answer}");
    let artifact = &answer["result"]["artifacts"][0];
    let named = artifact["file_path"].as_str().unwrap_or_default();
    assert!(named.replace('\\', "/").ends_with(expected), "{answer}");
    assert_eq!(artifact["test_count"], 1, "{answer}");
    let text = std::fs::read_to_string(folder.path().join(expected))?;
    assert!(
        text.contains("Orders/proofs/Orders.muro:4 keep-unchanged"),
        "each test still names its proof line: {text}"
    );
    // Generating again replaces the generated file where it is.
    let again = generate(&mut client, folder.path(), "CSharp", None);
    assert_rpc_ok(&again, "again");
    assert_eq!(generated(folder.path()), [expected], "{again}");
    Ok(())
}

/// Generating C# tests is refused, says which project needs them, and writes nothing.
fn refused(files: &[(&str, &str)], output: Option<&str>) -> anyhow::Result<()> {
    let (folder, mut client) = open(files)?;
    let answer = generate(&mut client, folder.path(), "CSharp", output);
    let message = answer.pointer("/error/message").and_then(Value::as_str);
    let message = message.unwrap_or_default();
    assert!(
        message.contains("Orders.csproj") && message.contains("xUnit"),
        "{answer}"
    );
    assert_eq!(generated(folder.path()), Vec::<String>::new(), "{answer}");
    // The refusal is about C#: F# compiles only the files a project lists.
    let fsharp = generate(&mut client, folder.path(), "FSharp", None);
    assert_rpc_ok(&fsharp, "F# tests");
    assert_eq!(
        generated(folder.path()),
        ["Orders/proofs/OrdersTests.fs"],
        "{fsharp}"
    );
    Ok(())
}

const ORDERS: &str = "Orders/Orders.csproj";
const ORDERS_TESTS: &str = "Orders.Tests/Orders.Tests.csproj";

#[test]
fn a_library_without_xunit_is_never_given_tests_it_cannot_compile() -> anyhow::Result<()> {
    refused(&[(ORDERS, LIBRARY)], None)?;
    // xUnit in a project that does not test this one is no place for its tests.
    refused(&[(ORDERS, LIBRARY), ("Other/Other.csproj", XUNIT)], None)?;
    // Commented-out references and malformed XML reference nothing.
    let commented = "<Project Sdk=\"Microsoft.NET.Sdk\"><!-- <PackageReference Include=\"xunit\" /> --></Project>";
    refused(&[(ORDERS, commented)], None)?;
    refused(
        &[(ORDERS, "<Project Sdk=\"Microsoft.NET.Sdk\"><Item")],
        None,
    )
}

#[test]
fn an_explicit_path_inside_the_library_is_refused_too() -> anyhow::Result<()> {
    let projects = [(ORDERS, LIBRARY), (ORDERS_TESTS, TESTS)];
    refused(&projects, Some("Orders/Mine.cs"))
}

#[test]
fn tests_go_to_the_xunit_project_that_references_the_library() -> anyhow::Result<()> {
    let expected = "Orders.Tests/OrdersTests.cs";
    lands(&[(ORDERS, LIBRARY), (ORDERS_TESTS, TESTS)], expected)?;
    lands(
        &[
            ("A.Other/Other.csproj", XUNIT),
            (ORDERS_TESTS, TESTS),
            (ORDERS, LIBRARY),
        ],
        expected,
    )
}

#[test]
fn a_project_that_has_xunit_keeps_its_tests_beside_the_proof() -> anyhow::Result<()> {
    let expected = "Orders/proofs/OrdersTests.cs";
    lands(&[(ORDERS, XUNIT)], expected)?;
    // Referenced for every project beneath a folder.
    lands(
        &[(ORDERS, LIBRARY), ("Directory.Build.props", XUNIT)],
        expected,
    )?;
    // No C# project compiles the folder.
    lands(&[("Orders/Orders.fsproj", LIBRARY)], expected)
}

#[test]
fn a_test_project_inside_the_library_cannot_hide_its_tests_from_it() -> anyhow::Result<()> {
    let nested = TESTS.replace("..\\Orders\\Orders.csproj", "..\\Orders.csproj");
    refused(
        &[(ORDERS, LIBRARY), ("Orders/Tests/Tests.csproj", &nested)],
        None,
    )
}

/// Whether `dotnet build` accepts `project`, and what it said.
fn builds(folder: &Path, project: &str) -> anyhow::Result<(bool, String)> {
    let output = std::process::Command::new("dotnet")
        .args(["build", project, "--nologo"])
        .current_dir(folder)
        .output()?;
    let said = String::from_utf8_lossy(&output.stdout).into_owned();
    Ok((output.status.success(), said))
}

#[test]
fn what_built_before_the_tests_were_generated_still_builds() -> anyhow::Result<()> {
    require_dotnet();
    let sdk = "<Project Sdk=\"Microsoft.NET.Sdk\">";
    let framework = "<PropertyGroup><TargetFramework>net10.0</TargetFramework></PropertyGroup>";
    // xUnit 2 builds as a library; xUnit 3 insists on an executable.
    let tests = TESTS
        .replace(sdk, &format!("{sdk}{framework}"))
        .replace("xunit.v3\" Version=\"3.2.2", "xunit\" Version=\"2.9.3");
    let library = format!("{sdk}{framework}</Project>");
    let class = ("Orders/Order.cs", "public sealed class Order {}\n");
    let name = "Orders.Tests/OrdersTests.cs";
    {
        let (folder, mut client) = open(&[(ORDERS, &library), (ORDERS_TESTS, &tests), class])?;
        let (before, said) = builds(folder.path(), ORDERS_TESTS)?;
        assert!(before, "both projects build before: {said}");
        let answer = generate(&mut client, folder.path(), "CSharp", None);
        assert_rpc_ok(&answer, name);
        assert!(folder.path().join(name).is_file(), "{answer}");
        let (after, said) = builds(folder.path(), ORDERS_TESTS)?;
        assert!(after, "both projects build after: {said}");
        // The defect: the same file beneath the library does break it.
        let wrong = folder.path().join("Orders/proofs/OrdersTests.cs");
        std::fs::rename(folder.path().join(name), wrong)?;
        let (broken, said) = builds(folder.path(), ORDERS)?;
        assert!(!broken && said.contains("Xunit"), "{said}");
    }

    // Refused, the library is as it was.
    let (folder, mut client) = open(&[(ORDERS, &library), class])?;
    let answer = generate(&mut client, folder.path(), "CSharp", None);
    assert!(answer["error"].is_object(), "{answer}");
    let (after, said) = builds(folder.path(), ORDERS)?;
    assert!(after, "a refusal changes nothing: {said}");
    Ok(())
}
