//! Where each checker comes from. `verifiers.lock.json` is the one source of every version,
//! URL and hash, for CI and for the editor alike, compiled in so that nothing in a workspace
//! can change it. Implements [VERIFY-INSTALL-PINS].

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::Deserialize;

use crate::config_verify::VerifierId;
use crate::paths;

/// The pins this build ships with.
const LOCK: &str = include_str!("../../../../build/verifiers/verifiers.lock.json");

/// How a download becomes a tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum Kind {
    /// The download is the executable.
    #[serde(rename = "file")]
    File,
    /// A gzipped tar archive.
    #[serde(rename = "tar.gz")]
    TarGz,
    /// A zip archive.
    #[serde(rename = "zip")]
    Zip,
    /// A `NuGet` package holding a .NET tool.
    #[serde(rename = "dotnet-tool")]
    DotnetTool,
}

/// One download.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Pin {
    /// Where it is.
    pub url: String,
    /// What its bytes hash to, in lower-case hexadecimal.
    pub sha256: String,
}

/// One tool: a system's own checker.
#[derive(Debug, Clone, Deserialize)]
pub struct Tool {
    /// Its display name.
    pub name: String,
    /// The pinned version.
    pub version: String,
    /// How it is unpacked.
    pub kind: Kind,
    /// The executable inside it, without a platform's extension.
    pub executable: String,
    /// The systems whose tools it runs.
    #[serde(default)]
    pub requires: Vec<VerifierId>,
    /// The `NuGet` package, for a .NET tool.
    #[serde(default)]
    pub package: String,
    /// The download of each platform.
    #[serde(default)]
    platforms: BTreeMap<String, Pin>,
    /// The download that serves every platform.
    #[serde(flatten)]
    anywhere: Option<Pin>,
}

impl Tool {
    /// The name its executable is found by on `PATH`.
    pub fn command(&self) -> &str {
        self.executable
            .rsplit_once('/')
            .map_or(&self.executable, |(_, name)| name)
    }

    /// The download for `platform`.
    pub fn pin(&self, platform: &str) -> Option<&Pin> {
        self.platforms.get(platform).or(self.anywhere.as_ref())
    }

    /// The executable, relative to where the tool is unpacked.
    pub fn program(&self) -> PathBuf {
        PathBuf::from(paths::executable_name(&self.executable))
    }
}

/// Every pinned tool, and the platform they are for.
#[derive(Debug, Clone, Default)]
pub struct Catalog {
    /// The tools by system.
    tools: BTreeMap<VerifierId, Tool>,
    /// This computer, as the pins spell it: `linux-x64`.
    pub platform: String,
}

impl Catalog {
    /// The tools `lock` pins, for `platform`.
    pub fn read(lock: &str, platform: String) -> serde_json::Result<Self> {
        let tools = serde_json::from_str(lock)?;
        Ok(Self { tools, platform })
    }

    /// The tools this build ships pins for, on this computer.
    pub fn pinned() -> Self {
        let read = Self::read(LOCK, this_platform());
        read.inspect_err(|error| tracing::error!(%error, "no checker can be installed"))
            .unwrap_or_default()
    }

    /// The tool of `system`.
    pub fn tool(&self, system: VerifierId) -> Option<&Tool> {
        self.tools.get(&system)
    }

    /// Every system whose tool `system` runs, its own last.
    pub fn needs(&self, system: VerifierId) -> Vec<VerifierId> {
        let required = self.tool(system).map(|tool| tool.requires.clone());
        let required = required.into_iter().flatten().filter(|id| *id != system);
        required.chain([system]).collect()
    }
}

/// This computer, as the pins spell it.
fn this_platform() -> String {
    let system = match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    };
    let chip = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    };
    format!("{system}-{chip}")
}

/// `platform` in words.
pub fn in_words(platform: &str) -> String {
    let (system, chip) = platform.split_once('-').unwrap_or((platform, ""));
    let system = match system {
        "darwin" => "macOS",
        "win32" => "Windows",
        "linux" => "Linux",
        other => other,
    };
    match (system, chip) {
        ("macOS", "x64") => "macOS on Intel".to_owned(),
        ("macOS", "arm64") => "macOS on Apple silicon".to_owned(),
        _ => format!("{system} {chip}").trim_end().to_owned(),
    }
}

#[cfg(test)]
#[path = "catalog_tests.rs"]
mod tests;
