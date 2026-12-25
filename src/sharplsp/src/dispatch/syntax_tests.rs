//! What the input loop answers from its own syntax tree, and what it leaves to
//! a compiler: Razor has no grammar here, and an F# outline is the compiler's
//! once its workspace is ready. [SHARPLSP-ARCHITECTURE-ROUTING]
//! [SHARPLSP-FEATURES-NAVIGATION] [RAZOR-ARCHITECTURE-ROUTING] (#237)

use anyhow::{Context as _, Result};
use lsp_server::Request;
use serde_json::{Value, json};

use super::{Syntax, settled_without_compiler};
use crate::host_state::Host;
use crate::paths;
use crate::sidecar::fake_compiler::{Fake, answering, empty};
use crate::tree_sitter_parse::{LangId, Trees, TsParsers};

/// The outline request.
const OUTLINE: &str = "textDocument/documentSymbol";
/// The syntax queries that are no outline.
const SHAPES: [&str; 3] = [
    "textDocument/foldingRange",
    "textDocument/selectionRange",
    "textDocument/linkedEditingRange",
];

/// Open `name` holding `text`, and return its URI.
fn open(host: &Host, dir: &std::path::Path, name: &str, text: &str) -> Result<String> {
    let uri = paths::path_to_lsp_uri(&dir.join(name).to_string_lossy())?;
    host.vfs.open(uri.clone(), 1, text.to_owned());
    Ok(uri.as_str().to_owned())
}

/// `method` asked of `uri` at the start of its second line.
fn ask(method: &str, uri: &str) -> Request {
    let position = json!({"line": 1, "character": 4});
    Request {
        id: 1.into(),
        method: method.to_owned(),
        params: json!({"textDocument": {"uri": uri}, "position": position, "positions": [position]}),
    }
}

/// A range as folding ranges spell it.
fn fold(start: (u32, u32), end: (u32, u32)) -> Value {
    json!({"startLine": start.0, "startCharacter": start.1, "endLine": end.0, "endCharacter": end.1})
}

/// What the C# tree answers each shape query at `Ship`: the class, the method
/// and its body fold; the innermost selection is the name; no tag is linked.
fn csharp_shape(method: &str) -> Value {
    match method {
        "textDocument/foldingRange" => json!([
            fold((0, 0), (3, 1)),
            fold((1, 4), (2, 5)),
            fold((1, 16), (2, 5))
        ]),
        "textDocument/selectionRange" => json!([{
            "range": {"start": {"line": 1, "character": 4}, "end": {"line": 1, "character": 8}},
            "parent": {
                "range": {"start": {"line": 1, "character": 4}, "end": {"line": 2, "character": 5}},
                "parent": {
                    "range": {"start": {"line": 0, "character": 12}, "end": {"line": 3, "character": 1}},
                    "parent": {
                        "range": {"start": {"line": 0, "character": 0}, "end": {"line": 3, "character": 1}},
                        "parent": {
                            "range": {"start": {"line": 0, "character": 0}, "end": {"line": 4, "character": 0}}
                        }
                    }
                }
            }
        }]),
        _ => Value::Null,
    }
}

/// The names of an outline's top-level symbols.
fn names(outline: &Value) -> Vec<&str> {
    let symbols = outline.as_array().map_or_default(Vec::as_slice);
    symbols
        .iter()
        .filter_map(|symbol| symbol.get("name")?.as_str())
        .collect()
}

#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture I/O errors"
)]
fn the_loop_answers_syntax_queries_from_its_tree_and_leaves_razor_and_a_ready_fsharp_outline_to_the_compiler()
-> Result<()> {
    let host = Host::default();
    let runtime = tokio::runtime::Runtime::new()?;
    let dir = tempfile::tempdir()?;
    let (parsers, trees) = (TsParsers::new(), Trees::new());
    let fake = Fake::connect_as(&host, &runtime, LangId::FSharp, answering(empty()));
    let ready = Syntax::new(&host, &parsers, &trees, Some(&fake.manager));
    let absent = Syntax::new(&host, &parsers, &trees, None);
    let csharp = open(
        &host,
        dir.path(),
        "Order.cs",
        "class Order {\n    void Ship() {\n    }\n}\n",
    )?;
    let fsharp = open(
        &host,
        dir.path(),
        "Order.fs",
        "module Order\nlet ship () =\n    1\n",
    )?;
    let mark = fake.mark()?;

    // C#: the loop answers all four, whatever the F# compiler does.
    for syntax in [ready, absent] {
        let outline = settled_without_compiler(&ask(OUTLINE, &csharp), syntax);
        let outline = outline.context("the loop draws a C# outline")??;
        assert_eq!(names(&outline), ["Order"]);
        for method in SHAPES {
            let shape = settled_without_compiler(&ask(method, &csharp), syntax);
            let shape = shape.with_context(|| format!("the loop answers C# {method}"))??;
            assert_eq!(shape, csharp_shape(method), "C# {method}");
        }
    }

    // F# ready, or no F# compiler to load: the outline is the compiler's.
    for syntax in [ready, absent] {
        assert!(settled_without_compiler(&ask(OUTLINE, &fsharp), syntax).is_none());
        for method in SHAPES {
            let shape = settled_without_compiler(&ask(method, &fsharp), syntax);
            assert!(shape.is_some(), "the loop answers F# {method}");
        }
    }

    // F# loading: the loop draws the outline from its own tree meanwhile.
    let ticket = fake.manager.begin_workspace_open(None);
    let outline = settled_without_compiler(&ask(OUTLINE, &fsharp), ready);
    let outline = outline.context("the loop draws the outline while F# loads")??;
    assert_eq!(names(&outline), ["Order"], "the F# module");
    let members = outline
        .pointer("/0/children")
        .context("the module's members")?;
    assert_eq!(names(members), ["ship"], "the F# function");
    drop(ticket);

    // Razor has no grammar here: every syntax query is a compiler's.
    for name in ["Page.razor", "View.cshtml"] {
        let razor = open(&host, dir.path(), name, "<h1>@Title</h1>\n")?;
        for method in SHAPES.into_iter().chain([OUTLINE]) {
            let settled = settled_without_compiler(&ask(method, &razor), ready);
            assert!(settled.is_none(), "{method} of {name} is a compiler's");
        }
    }

    // A document nobody opened fails as the loop's own answer, with its reason.
    let missing = paths::path_to_lsp_uri(&dir.path().join("Gone.cs").to_string_lossy())?;
    let failed = settled_without_compiler(&ask(OUTLINE, missing.as_str()), ready);
    let failed = failed.context("the loop answers for a C# file it does not hold")?;
    assert_eq!(
        failed.err().map(|error| error.to_string()),
        Some("document not found in VFS".to_owned())
    );
    assert_eq!(fake.after(mark)?, [], "no compiler was asked");
    Ok(())
}
