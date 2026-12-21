//! Sizzle C#-only contract bridge discovery and diagnostic/counterexample parser.
//! Implements [VERIFY-ADAPTERS-SIZZLE] and RULINGS R3/R6.
//!
//! Sizzle (`Sizzle.Sdk` / `Sizzle.Contracts`, C#-only) proves `[Rule]`,
//! `[Requires]`, `[Ensures]`, and `[Example]` contracts against compiled
//! `net11.0` Release `.dll` assemblies via `LeanCIL`:
//! - `SZ2001` / `SZ2002` (refuted against compiled DLL) → `Refuted` with
//!   verifier-supplied concrete counterexample (never fabricated).
//! - `SZ3001` (missing or drifted proof under `proofs/`) → `MissingEvidence`
//!   even when `-p:SizzleUnproved=true` downgrades the build error to a warning.
//! - `SZ40xx` (not checkable) → `Unsupported`.
//! - Strictly C#-only: refuses `.fsproj` and `.fs` files.

use std::path::Path;

use anyhow::{Context, Result};
use quick_xml::Reader;
use quick_xml::events::Event;

use crate::paths;

/// Detected Sizzle metadata from a `.csproj` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SizzleProjectInfo {
    /// Normalized `.csproj` path.
    pub project_path: String,
    /// Detected `TargetFramework` (e.g. `net11.0`), when declared.
    pub target_framework: Option<String>,
    /// True when `Sizzle.Sdk` is referenced.
    pub has_sdk: bool,
    /// True when `Sizzle.Contracts` is referenced.
    pub has_contracts: bool,
}

/// Concrete binding in a verifier-supplied `SZ2001`/`SZ2002` counterexample.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SizzleBinding {
    /// Parameter or variable name.
    pub name: String,
    /// Concrete counterexample value.
    pub value: String,
}

/// Verifier-supplied counterexample witness from `SZ2001` / `SZ2002`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SizzleCounterexample {
    /// Concrete parameter bindings (e.g. `lo=0`, `hi=10`, `x=12`).
    pub inputs: Vec<SizzleBinding>,
    /// Expected postcondition or value, when reported by Sizzle.
    pub expected: Option<String>,
    /// Actual compiled DLL return value, when reported by Sizzle.
    pub actual: Option<String>,
}

/// Soundness-classified outcome of a Sizzle build diagnostic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SizzleOutcome {
    /// Refuted against the compiled Release DLL (`SZ2001` / `SZ2002`).
    Refuted {
        /// Structured counterexample witness ONLY when supplied by Sizzle.
        counterexample: Option<SizzleCounterexample>,
    },
    /// Unproved or drifted proof (`SZ3001`), even if reported as a warning.
    MissingEvidence,
    /// Construct not checkable by Sizzle (`SZ40xx`).
    Unsupported,
}

/// One parsed Sizzle diagnostic bound to a C# source location.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SizzleDiagnostic {
    /// Normalized C# source file path.
    pub file_path: String,
    /// One-based source line.
    pub line: u32,
    /// One-based source column.
    pub column: u32,
    /// Diagnostic code (`SZ2001`, `SZ2002`, `SZ3001`, `SZ40xx`).
    pub code: String,
    /// Raw diagnostic message text.
    pub message: String,
    /// Soundness-classified outcome.
    pub outcome: SizzleOutcome,
}

/// True iff `path` is a C# project or source file eligible for Sizzle (never F#).
#[must_use]
pub fn is_sizzle_eligible_path(path: &Path) -> bool {
    paths::has_extension(path, &["csproj", "cs"])
}

/// Inspect a `.csproj` file via `quick-xml` for `Sizzle.Sdk` or `Sizzle.Contracts`.
/// Returns `Ok(None)` for `.fsproj` files or projects without Sizzle references.
///
/// # Errors
/// Returns an error if a `.csproj` file cannot be read or contains invalid XML.
pub fn detect_sizzle_project(project_path: &Path) -> Result<Option<SizzleProjectInfo>> {
    if !paths::has_extension(project_path, &["csproj"]) {
        return Ok(None);
    }
    let xml = std::fs::read_to_string(project_path)
        .with_context(|| format!("failed to read {}", project_path.display()))?;
    parse_sizzle_csproj(project_path, &xml)
}

/// Parse Sizzle `SZ*` diagnostics from `dotnet build` / `sizzle verify` output.
#[must_use]
pub fn parse_sizzle_output(output: &str, base_dir: Option<&Path>) -> Vec<SizzleDiagnostic> {
    output
        .lines()
        .filter_map(|line| parse_msbuild_sizzle_line(line, base_dir))
        .collect()
}

/// Parse `<Project>` XML for `Sizzle.Sdk`, `Sizzle.Contracts`, and `TargetFramework`.
fn parse_sizzle_csproj(project_path: &Path, xml: &str) -> Result<Option<SizzleProjectInfo>> {
    let mut reader = Reader::from_str(xml);
    let mut state = CsprojScan::default();
    let mut buf = Vec::new();
    loop {
        match reader
            .read_event_into(&mut buf)
            .with_context(|| format!("invalid XML in {}", project_path.display()))?
        {
            Event::Start(e) => handle_start_tag(&e, &mut state),
            Event::Empty(e) => handle_empty_tag(&e, &mut state),
            Event::Text(t) if state.in_tfm => {
                let text = t.decode().unwrap_or_default().trim().to_owned();
                if !text.is_empty() {
                    state.target_framework = Some(text);
                }
            }
            Event::End(_) => state.in_tfm = false,
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    if !state.has_sdk && !state.has_contracts {
        return Ok(None);
    }
    Ok(Some(SizzleProjectInfo {
        project_path: paths::normalize_string(project_path),
        target_framework: state.target_framework,
        has_sdk: state.has_sdk,
        has_contracts: state.has_contracts,
    }))
}

/// Mutable state during `quick-xml` `.csproj` scan.
#[derive(Default)]
struct CsprojScan {
    /// True when currently inside `<TargetFramework>`.
    in_tfm: bool,
    /// Captured `TargetFramework` text.
    target_framework: Option<String>,
    /// Found `Sizzle.Sdk`.
    has_sdk: bool,
    /// Found `Sizzle.Contracts`.
    has_contracts: bool,
}

/// Inspect `<Start>` XML tags for `<TargetFramework>`, `<Project Sdk=...>`, `<PackageReference>`, `<Sdk>`.
fn handle_start_tag(tag: &quick_xml::events::BytesStart<'_>, state: &mut CsprojScan) {
    let name = tag.name();
    let local = name.as_ref();
    state.in_tfm = local.eq_ignore_ascii_case(b"TargetFramework");
    inspect_sizzle_attrs(tag, local, state);
}

/// Inspect `<Empty/>` XML tags for `<PackageReference/>` and `<Sdk/>`.
fn handle_empty_tag(tag: &quick_xml::events::BytesStart<'_>, state: &mut CsprojScan) {
    let name = tag.name();
    inspect_sizzle_attrs(tag, name.as_ref(), state);
}

/// Match `Sizzle.Sdk` or `Sizzle.Contracts` in XML attributes.
fn inspect_sizzle_attrs(
    tag: &quick_xml::events::BytesStart<'_>,
    local: &[u8],
    state: &mut CsprojScan,
) {
    let relevant = local.eq_ignore_ascii_case(b"PackageReference")
        || local.eq_ignore_ascii_case(b"Sdk")
        || local.eq_ignore_ascii_case(b"Project");
    if !relevant {
        return;
    }
    for attr in tag.attributes().flatten() {
        let key = attr.key.as_ref();
        let is_ref_attr = key.eq_ignore_ascii_case(b"Include")
            || key.eq_ignore_ascii_case(b"Name")
            || key.eq_ignore_ascii_case(b"Sdk");
        if !is_ref_attr {
            continue;
        }
        let val = String::from_utf8_lossy(&attr.value);
        if val.eq_ignore_ascii_case("Sizzle.Sdk") {
            state.has_sdk = true;
        } else if val.eq_ignore_ascii_case("Sizzle.Contracts") {
            state.has_contracts = true;
        }
    }
}

/// Parse one `MSBuild` line: `<file>(<line>,<col>): (error|warning) SZxxxx: <msg>`.
fn parse_msbuild_sizzle_line(line: &str, base_dir: Option<&Path>) -> Option<SizzleDiagnostic> {
    let trimmed = line.trim();
    let (file_part, rest) = trimmed.split_once('(')?;
    let (coords, after_coords) = rest.split_once("):")?;
    let (line_num, col_num) = parse_coords(coords)?;
    let (code, message) = parse_severity_and_code(after_coords)?;
    let outcome = classify_sizzle_code(&code, message)?;
    let resolved = paths::resolve_normalized(file_part.trim(), base_dir);
    if !paths::has_extension(&resolved, &["cs"]) {
        return None;
    }
    Some(SizzleDiagnostic {
        file_path: paths::normalize_string(&resolved),
        line: line_num,
        column: col_num,
        code,
        message: message.to_owned(),
        outcome,
    })
}

/// Parse `line,col` or `line,col,endLine,endCol`.
fn parse_coords(coords: &str) -> Option<(u32, u32)> {
    let mut parts = coords.split(',');
    let line = parts.next()?.trim().parse::<u32>().ok()?;
    let col = parts.next()?.trim().parse::<u32>().ok()?;
    Some((line, col))
}

/// Parse `(error|warning) SZxxxx: <message>`, ignoring trailing `[path/to.csproj]`.
fn parse_severity_and_code(after_coords: &str) -> Option<(String, &str)> {
    let body = after_coords.trim();
    let after_sev = body
        .strip_prefix("error ")
        .or_else(|| body.strip_prefix("warning "))
        .or_else(|| body.strip_prefix("info "))?;
    let (code_raw, msg_raw) = after_sev.split_once(':')?;
    let code = code_raw.trim();
    if !code.starts_with("SZ") {
        return None;
    }
    let clean_msg = strip_msbuild_project_suffix(msg_raw.trim());
    Some((code.to_owned(), clean_msg))
}

/// Strip `MSBuild`'s trailing ` [/path/to/Project.csproj]` suffix from a diagnostic message.
fn strip_msbuild_project_suffix(msg: &str) -> &str {
    let Some(open) = msg.rfind(" [") else {
        return msg;
    };
    if msg.ends_with(".csproj]") {
        msg.get(..open).map_or(msg, str::trim_end)
    } else {
        msg
    }
}

/// Map `SZ2001`/`SZ2002`/`SZ3001`/`SZ40xx` to soundness-first [`SizzleOutcome`].
fn classify_sizzle_code(code: &str, message: &str) -> Option<SizzleOutcome> {
    match code {
        "SZ2001" | "SZ2002" => Some(SizzleOutcome::Refuted {
            counterexample: extract_counterexample(message),
        }),
        "SZ3001" => Some(SizzleOutcome::MissingEvidence),
        c if c.starts_with("SZ40") => Some(SizzleOutcome::Unsupported),
        _ => None,
    }
}

/// Extract concrete counterexample fields ONLY when Sizzle supplied them in `message`.
fn extract_counterexample(message: &str) -> Option<SizzleCounterexample> {
    let inputs = extract_inputs(message);
    let expected = extract_tagged_clause(message, "expected");
    let actual = extract_tagged_clause(message, "actual")
        .or_else(|| extract_tagged_clause(message, "returned"));
    if inputs.is_empty() && expected.is_none() && actual.is_none() {
        return None;
    }
    Some(SizzleCounterexample {
        inputs,
        expected,
        actual,
    })
}

/// Parse `counterexample: a=1, b=2` or `inputs: (a=1, b=2)` fragments.
fn extract_inputs(message: &str) -> Vec<SizzleBinding> {
    let lower = message.to_ascii_lowercase();
    let start = lower
        .find("counterexample:")
        .map(|idx| idx.saturating_add("counterexample:".len()))
        .or_else(|| {
            lower
                .find("inputs:")
                .map(|idx| idx.saturating_add("inputs:".len()))
        });
    let Some(offset) = start else {
        return Vec::new();
    };
    let tail = message.get(offset..).unwrap_or_default().trim();
    let segment = tail.split(';').next().unwrap_or(tail).trim();
    let unwrapped = segment
        .strip_prefix('(')
        .and_then(|s| s.strip_suffix(')'))
        .unwrap_or(segment);
    unwrapped
        .split(',')
        .filter_map(|pair| {
            let (name, value) = pair.split_once('=')?;
            let n = name.trim();
            let v = value.trim();
            (!n.is_empty() && !v.is_empty()).then(|| SizzleBinding {
                name: n.to_owned(),
                value: v.to_owned(),
            })
        })
        .collect()
}

/// Extract `expected ...` or `actual ...` clause delimited by `;` or end of line.
fn extract_tagged_clause(message: &str, keyword: &str) -> Option<String> {
    let lower = message.to_ascii_lowercase();
    let needle = format!("{keyword} ");
    let pos = lower.find(&needle)?;
    let start = pos.saturating_add(needle.len());
    let rest = message.get(start..)?;
    let value = rest
        .split([';', ','])
        .next()
        .unwrap_or(rest)
        .trim()
        .trim_end_matches('.');
    (!value.is_empty()).then(|| value.to_owned())
}
