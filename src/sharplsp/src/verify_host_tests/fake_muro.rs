//! Stand-ins for the `muro` binary that print one fixed report.

use std::path::{Path, PathBuf};

/// A fake `muro` that proves every definition, so the test sees real engine state.
pub(super) fn proving_muro(dir: &Path) -> anyhow::Result<PathBuf> {
    fake_muro(
        dir,
        r#"{"schema":"muro.check/v1","version":"0.28.23","files":[{"path":"Book.muro","version":"0.28.23","status":"proved","diagnostics":[],"definitions":[{"name":"ok","kind":"evidence","status":"proved","range":{"start":{"line":1,"column":1},"end":{"line":2,"column":1}},"messages":[],"reason":null,"parties":null}]}]}"#,
    )
}

/// A fake `muro` whose protocol `meet` diverges between client and server.
pub(super) fn refuting_muro(dir: &Path) -> anyhow::Result<PathBuf> {
    fake_muro(
        dir,
        r#"{"schema":"muro.check/v1","version":"0.28.23","files":[{"path":"Book.muro","version":"0.28.23","status":"failed","diagnostics":[],"definitions":[{"name":"handshake","kind":"meet","status":"failed","range":{"start":{"line":3,"column":1},"end":{"line":4,"column":1}},"messages":[{"severity":"error","text":"sessions diverge","range":{"start":{"line":3,"column":5},"end":{"line":3,"column":9}}}],"reason":null,"parties":[{"name":"Client","side":"left","range":{"start":{"line":1,"column":1},"end":{"line":1,"column":7}}},{"name":"Server","side":"right","range":{"start":{"line":2,"column":1},"end":{"line":2,"column":7}}}]}]}]}"#,
    )
}

/// A fake `muro` at `dir` printing `report` for every check.
fn fake_muro(dir: &Path, report: &str) -> anyhow::Result<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let script = dir.join("fake-muro.sh");
    let probes = dir.join("probes.log");
    let log = probes.to_string_lossy();
    let body = format!(
        "#!/bin/sh\n[ \"$1\" = --version ] && echo probe >> '{log}' && echo 'Muro v0.28.23' && exit 0\nprintf '%s\\n' '{report}'\n"
    );
    std::fs::write(&script, body)?;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))?;
    Ok(script)
}
