//! The install target every `sharplsp/nuget/*` package request names. [NUGET-REQUESTS]

use std::path::Path;

use serde_json::{Value, json};

/// The project-kind target for the `.csproj` or `.fsproj` at `path`.
pub fn project_target(path: impl AsRef<Path>) -> Value {
    let path = path.as_ref();
    let fsharp = path
        .extension()
        .is_some_and(|extension| extension == "fsproj");
    json!({
        "id": path,
        "kind": "project",
        "displayName": path.file_name().map(|name| name.to_string_lossy()),
        "path": path,
        "language": if fsharp { "fsharp" } else { "csharp" },
    })
}
