//! [SHARPLSP-ARCHITECTURE-STATE] The root owns every piece of state: two roots in one
//! process share nothing, and every handle on one root sees the same state.
use lsp_types::{ClientCapabilities, Uri};
use serde_json::json;

use super::Host;
use crate::config::{DiagnosticsConfig, SharpLspConfig};
use crate::pull_diagnostics::state;
use crate::semantic_memo::Key;

/// A configuration that differs from the default in everything read live.
fn configured() -> SharpLspConfig {
    let mut config = SharpLspConfig::default();
    config.server.debounce_ms += 7;
    config.fsharp.script_arguments = vec!["--define:ONE".to_owned()];
    config.templates.extensions = vec![".nwui".to_owned()];
    config
}

/// Open a pull session on `host`, select `workspace` and count one load.
fn connect(host: &Host, runtime: &tokio::runtime::Runtime, workspace: &str) -> anyhow::Result<()> {
    let capabilities: ClientCapabilities =
        serde_json::from_value(json!({"textDocument":{"diagnostic":{}}}))?;
    let (sender, _client) = crossbeam_channel::unbounded();
    let config = DiagnosticsConfig::default();
    state::initialize(host, &capabilities, &config, runtime, [None, None], sender)?;
    state::select_workspace(host, workspace)?;
    state::load_started(host);
    Ok(())
}

#[test]
fn two_roots_in_one_process_share_nothing() -> anyhow::Result<()> {
    let (one, other) = (Host::default(), Host::default());
    let uri: Uri = "file:///app/Shared.cs".parse()?;
    let question = Key {
        uri: uri.as_str().to_owned(),
        method: "textDocument/hover",
        line: 0,
        character: 0,
    };

    // The same document, settings and question, on one root only.
    anyhow::ensure!(
        !one.workspace_trusted.get(),
        "trust fails closed by default"
    );
    one.set_workspace_trusted(true);
    anyhow::ensure!(one.workspace_trusted.get() && !other.workspace_trusted.get());
    one.vfs.open(uri.clone(), 3, "class One {}".to_owned());
    one.configure(&configured());
    let _answer = one
        .memo
        .answer(&question, 3, Box::new(|| Ok((json!("one"), true))))?;
    let _result = crate::semantic_tokens::remember_tokens(&one, uri.as_str(), &[0, 0, 3, 0, 0]);
    anyhow::ensure!(one.vfs.get_version(&uri) == Some(3));
    anyhow::ensure!(one.templates.holds("NWUI") && one.memo.held() == 1);
    anyhow::ensure!(one.script_arguments.get() == ["--define:ONE"]);

    anyhow::ensure!(other.vfs.get_content(&uri).is_none(), "documents leaked");
    anyhow::ensure!(!other.templates.holds("NWUI"), "templates leaked");
    anyhow::ensure!(other.memo.held() == 0, "a semantic answer leaked");
    anyhow::ensure!(other.script_arguments.get().is_empty(), "arguments leaked");
    anyhow::ensure!(
        one.requests.debounce_ms.get() != other.requests.debounce_ms.get(),
        "the debounce leaked"
    );

    // Two sessions at once: each root has its own mode, workspace and loads.
    let runtime = tokio::runtime::Runtime::new()?;
    connect(&one, &runtime, "/w/One.sln")?;
    anyhow::ensure!(!state::is_pull(&other) && !state::loading(&other));
    connect(&other, &runtime, "/w/Other.sln")?;
    anyhow::ensure!(state::workspace(&one)?.as_deref() == Some("/w/One.sln"));
    anyhow::ensure!(state::workspace(&other)?.as_deref() == Some("/w/Other.sln"));

    // Ending one session leaves the other running.
    state::shutdown(&one);
    anyhow::ensure!(!state::is_pull(&one) && !state::loading(&one));
    anyhow::ensure!(state::is_pull(&other) && state::loading(&other));
    state::shutdown(&other);
    Ok(())
}

#[test]
fn every_handle_on_a_root_sees_the_same_state() -> anyhow::Result<()> {
    let host = Host::default();
    let handle = host.clone();
    let uri: Uri = "file:///app/Handle.fs".parse()?;

    let editor = std::thread::spawn({
        let uri = uri.clone();
        move || {
            handle.vfs.open(uri, 1, "module Handle".to_owned());
            handle.configure(&configured());
            handle.endpoints.advance()
        }
    });
    let named = editor
        .join()
        .map_err(|_panic| anyhow::anyhow!("the editor thread panicked"))?;

    anyhow::ensure!(host.vfs.get_content(&uri).as_deref() == Some("module Handle"));
    anyhow::ensure!(host.templates.holds("NWUI"));
    anyhow::ensure!(
        host.endpoints.advance() == named + 1,
        "one count, two handles"
    );

    // Reconfiguring replaces every live setting, dropping what the last one named.
    host.configure(&SharpLspConfig::default());
    anyhow::ensure!(!host.templates.holds("NWUI"));
    anyhow::ensure!(host.script_arguments.get().is_empty());
    Ok(())
}

/// State dies with its root: a connection that ends frees everything it held.
#[test]
fn dropping_the_last_handle_frees_the_state() {
    let host = Host::default();
    let alive = std::sync::Arc::downgrade(&host.0);
    let handle = host.clone();
    drop(host);
    assert!(alive.upgrade().is_some(), "a handle keeps the root");
    drop(handle);
    assert!(
        alive.upgrade().is_none(),
        "nothing outlives the last handle"
    );
}

/// Every `static` item in a source, however deeply nested.
struct Statics(Vec<String>);

impl<'ast> syn::visit::Visit<'ast> for Statics {
    fn visit_item_static(&mut self, item: &'ast syn::ItemStatic) {
        self.0.push(item.ident.to_string());
    }
}

/// The statics `source` declares.
fn statics(source: &str) -> anyhow::Result<Vec<String>> {
    let mut found = Statics(Vec::new());
    syn::visit::Visit::visit_file(&mut found, &syn::parse_file(source)?);
    Ok(found.0)
}

#[test]
fn the_gate_finds_a_static_wherever_it_hides() -> anyhow::Result<()> {
    let hidden = "static A: u8 = 1; mod inner { impl S { fn f() { static B: Mutex<u8> = X; } } }";
    anyhow::ensure!(statics(hidden)? == ["A", "B"]);
    let clean = "const A: &'static str = \"static B: u8\"; // static C\nfn f(_: &'static u8) {}";
    anyhow::ensure!(
        statics(clean)?.is_empty(),
        "lifetimes and text are no statics"
    );
    Ok(())
}

/// No Rust in the repository declares a `static`, its tests included.
#[test]
fn no_source_declares_a_static() -> anyhow::Result<()> {
    let manifest = std::env::var("CARGO_MANIFEST_DIR")?;
    let mut sources = Vec::new();
    for tree in ["src", "tests", "build", "../load-state", "../editors/zed"] {
        let directory = std::path::Path::new(&manifest).join(tree);
        crate::source_walk::collect_files(
            &directory,
            |path| {
                crate::paths::has_extension(path, &["rs"])
                    && !path.components().any(|part| part.as_os_str() == "target")
            },
            &mut sources,
        );
    }
    anyhow::ensure!(sources.len() > 300, "only {} sources", sources.len());
    for source in sources {
        let found = statics(&std::fs::read_to_string(&source)?)?;
        anyhow::ensure!(
            found.is_empty(),
            "{source} declares {found:?}: put it in HostState [SHARPLSP-ARCHITECTURE-STATE]"
        );
    }
    Ok(())
}
