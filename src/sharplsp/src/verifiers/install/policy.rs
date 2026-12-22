//! What happens when a check needs a tool: the pure rules `src/proofs/ToolInstall.lean`
//! proves, row for row. Implements [VERIFY-INSTALL-RULES].

/// What is known about one tool before a check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "six independent facts, each combination of which the proof covers"
)]
pub struct Facts {
    /// The settings name its executable.
    pub configured: bool,
    /// The user has it: on `PATH`, or where its own installer puts it.
    pub found: bool,
    /// `SharpLsp` installed the pinned version before.
    pub placed: bool,
    /// The pinned version has a build for this computer.
    pub supported: bool,
    /// The user trusts the workspace.
    pub trusted: bool,
    /// `[verify] install_tools`.
    pub enabled: bool,
}

/// What to do about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Run the user's own.
    Theirs,
    /// Run the one `SharpLsp` installed.
    Ours,
    /// Say that there is no build.
    Unsupported,
    /// Say that installing is turned off.
    Off,
    /// Say that the workspace is not trusted.
    Untrusted,
    /// Install it, then run it.
    Install,
}

/// The step for `facts`: the user's own tool always wins, and only a trusted workspace with
/// installing turned on ever installs.
pub const fn decide(facts: Facts) -> Step {
    if facts.configured || facts.found {
        Step::Theirs
    } else if facts.placed {
        Step::Ours
    } else if !facts.supported {
        Step::Unsupported
    } else if !facts.enabled {
        Step::Off
    } else if !facts.trusted {
        Step::Untrusted
    } else {
        Step::Install
    }
}

/// The `install` field of a system whose tool is missing: what choosing it leads to. An
/// editor shows it before the user picks ([VERIFY-GENERIC-NO-IDS]).
pub const fn offer(step: Step) -> &'static str {
    match step {
        Step::Install => "automatic",
        Step::Unsupported => "unsupported",
        Step::Theirs | Step::Ours | Step::Off | Step::Untrusted => "manual",
    }
}

#[cfg(test)]
#[path = "policy_tests.rs"]
mod tests;
