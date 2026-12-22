//! Turn a verified download into a folder that holds the tool. Implements
//! [VERIFY-INSTALL-WHOLE].

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use lspkit_server::verify::VerifyError;
use lspkit_server::verify::process::run_command_bounded;

use super::catalog::{Kind, Tool};
use super::claim::Claim;
use super::problem::Problem;
use crate::paths;

/// How long the .NET SDK may take to unpack one package.
const SDK_SECS: u64 = 300;

/// Settings for the .NET SDK while it installs: it leaves the user's `PATH`, shell profile,
/// certificates and package cache alone, and says nothing home.
const SDK_ENV: [(&str, &str); 5] = [
    ("DOTNET_ADD_GLOBAL_TOOLS_TO_PATH", "false"),
    ("DOTNET_GENERATE_ASPNET_CERTIFICATE", "false"),
    ("DOTNET_CLI_TELEMETRY_OPTOUT", "1"),
    ("DOTNET_NOLOGO", "1"),
    ("DOTNET_CLI_UI_LANGUAGE", "en"),
];

/// The only package source the SDK may use: the folder with the verified package.
const SOURCES: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<configuration>
  <packageSources>
    <clear />
    <add key="verified" value="." />
  </packageSources>
</configuration>
"#;

/// Unpack `archive`, a download of `tool`, and return the folder it is in now.
pub async fn unpack(claim: &Arc<Claim>, tool: &Tool, archive: PathBuf) -> Result<PathBuf, Problem> {
    let folder = claim.work("tool");
    if tool.kind == Kind::DotnetTool {
        dotnet_tool(claim, tool, &archive, &folder).await?;
        return Ok(folder);
    }
    // The thread keeps the claim. A cancelled unpack still runs to its end, and until then
    // nobody else may use the folder.
    let (held, kind, program) = (Arc::clone(claim), tool.kind, tool.program());
    let into = folder.clone();
    let work = move || {
        let done = files(kind, &archive, &into, &program);
        drop(held);
        done
    };
    let done = tokio::task::spawn_blocking(work).await;
    done.map_err(|_stopped| Problem::Stopped)??;
    Ok(folder)
}

/// Unpack an archive that holds plain files.
fn files(kind: Kind, archive: &Path, folder: &Path, program: &Path) -> Result<(), Problem> {
    std::fs::create_dir(folder)?;
    match kind {
        Kind::File => {
            let tool = folder.join(program);
            std::fs::rename(archive, &tool)?;
            paths::make_executable(&tool)?;
        }
        Kind::TarGz => {
            let bytes = flate2::read::GzDecoder::new(File::open(archive)?);
            let unpacked = tar::Archive::new(bytes).unpack(folder);
            unpacked.map_err(Problem::unpacking)?;
        }
        Kind::Zip => {
            let opened = zip::ZipArchive::new(File::open(archive)?);
            let unpacked = opened.and_then(|mut zip| zip.extract(folder));
            unpacked.map_err(|error| Problem::unpacking(error.into()))?;
        }
        Kind::DotnetTool => {}
    }
    Ok(())
}

/// Let the .NET SDK install the verified package, and nothing else, into `folder`.
async fn dotnet_tool(
    claim: &Claim,
    tool: &Tool,
    archive: &Path,
    folder: &Path,
) -> Result<(), Problem> {
    let feed = claim.work("feed");
    std::fs::create_dir(&feed)?;
    let package = format!("{}.{}.nupkg", tool.package.to_lowercase(), tool.version);
    std::fs::rename(archive, feed.join(package))?;
    std::fs::write(feed.join("NuGet.Config"), SOURCES)?;
    let folder = folder.to_string_lossy();
    let args = ["tool", "install", &tool.package, "--version", &tool.version];
    let args = args.into_iter().chain(["--tool-path", &folder]);
    let args = args
        .chain(["--configfile", "NuGet.Config"])
        .map(str::to_owned);
    let args: Vec<String> = args.collect();
    let cache = claim.work("packages");
    let cache = cache.to_string_lossy();
    let mut env = SDK_ENV.to_vec();
    env.push(("NUGET_PACKAGES", &cache));
    let dotnet = paths::dotnet_command();
    let run = run_command_bounded(&dotnet, &args, Some(&feed), &env, SDK_SECS).await;
    match run {
        Ok(output) if output.success => Ok(()),
        Ok(output) => Err(Problem::Sdk(said(&output.stderr, &output.stdout))),
        Err(error @ VerifyError::Timeout { .. }) => Err(Problem::Sdk(error.to_string())),
        Err(error) => Err(Problem::NoSdk(error.to_string())),
    }
}

/// The first thing the SDK said, its errors before its other output.
fn said(errors: &str, output: &str) -> String {
    let mut lines = errors.lines().chain(output.lines()).map(str::trim);
    let line = lines.find(|line| !line.is_empty());
    line.unwrap_or("it gave no reason")
        .trim_end_matches('.')
        .to_owned()
}

#[cfg(test)]
#[path = "unpack_tests.rs"]
mod tests;
