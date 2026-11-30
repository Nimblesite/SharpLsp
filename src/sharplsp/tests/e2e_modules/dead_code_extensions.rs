//! [ANALYZERS-REFERENCE-MODEL] through the real host and C# sidecar (#580): a
//! static class whose extension methods are called only through extension
//! syntax is used — the call binds to the member and never names the type —
//! including when the method's body lives in another partial declaration.
use super::configuration_live::{write_project, LiveSession};
use super::*;

/// Two extension classes: `Log` used only as `21.Twice()`, its body in a second
/// partial; `Unused`, whose extension nobody calls.
const EXTENSIONS: &str = "namespace Demo;\n\n\
    internal static partial class Log\n{\n    public static partial int Twice(this int value);\n}\n\n\
    internal static class Unused\n{\n    public static int Thrice(this int value) => value * 3;\n}\n";

#[test]
fn an_extension_class_used_only_through_extension_calls_is_not_dead() {
    require_dotnet();
    let workspace = tempfile::tempdir().expect("real C# workspace");
    let root = workspace.path();
    let source = write_project(
        root,
        "Demo",
        "cs",
        ["<OutputType>Library</OutputType>", ""],
        EXTENSIONS,
    );
    let project = source.parent().expect("the project folder");
    std::fs::write(
        project.join("Log.Impl.cs"),
        "namespace Demo;\n\ninternal static partial class Log\n{\n    public static partial int Twice(this int value) => value * 2;\n}\n",
    )
    .expect("write the implementing partial");
    std::fs::write(
        project.join("Consumer.cs"),
        "namespace Demo;\n\npublic sealed class Consumer\n{\n    public int Run() => 21.Twice();\n}\n",
    )
    .expect("write the consumer");
    let mut session = LiveSession::start(root, &source, "SLSPC0101");

    // `Log` is used through `21.Twice()`; only `Unused` is dead, a warning.
    session.await_dead(&[("Unused", 2)]);
    session.client.shutdown_and_exit();
}
