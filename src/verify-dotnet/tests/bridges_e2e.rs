//! End-to-end integration tests for `SharpLsp`'s .NET formal verification bridges
//! across real F# and C# project fixtures.
//! Covers [VERIFY-TESTING], [VERIFY-ADAPTERS-LEANTESTING], [VERIFY-ADAPTERS-LEANCIL],
//! [VERIFY-ADAPTERS-SIZZLE], and [VERIFY-PROOFS].

use std::path::Path;

use anyhow::{Context, Result};
use sharplsp_verify_dotnet::coverage::{
    BridgeOutcome, DotNetLanguage, EvidenceOrigin, MethodEvidence, compute_coverage,
    counts_toward_method_coverage,
};
use sharplsp_verify_dotnet::leancil::{analyze_verified_json, is_leancil_report};
use sharplsp_verify_dotnet::leantesting::{analyze_manifest, is_leantesting_manifest};
use sharplsp_verify_dotnet::sizzle::{
    SizzleOutcome, detect_sizzle_project, is_sizzle_eligible_path, parse_sizzle_output,
};

#[test]
fn leantesting_full_workspace_and_direct_manifest_enforce_drift_holes_and_baseline() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let config_path = dir.path().join("leantesting.json");
    let laws_path = dir.path().join("laws-manifest.json");
    anyhow::ensure!(is_leantesting_manifest(&config_path));
    anyhow::ensure!(is_leantesting_manifest(&laws_path));
    anyhow::ensure!(!is_leantesting_manifest(Path::new("verified.json")));

    // Interaction 1: full leantesting.json workspace with inventory, baseline, conformance vectors,
    // one proved F# law, one drifted C# law (LT0002), and one sorry F# law.
    std::fs::write(
        &config_path,
        r#"{"lawsManifest":"laws-manifest.json","methodInventory":"method_inventory.json","coverageBaseline":"method_coverage_baseline.json","conformanceVectors":"conformance_vectors.json"}"#,
    )?;
    std::fs::write(
        &laws_path,
        r#"{
          "laws": [
            {"id":"fs-clamp","sourceFile":"src/Limits.fs","sourceLine":8,"symbol":"Ledger.Limits.clamp","theoremFile":"proofs/Limits.lean","theoremLine":12,"theoremName":"clamp_within","status":"proved","drifted":false,"revisionMatches":true},
            {"id":"cs-fee","sourceFile":"src/Fees.cs","sourceLine":15,"symbol":"Ledger.Fees.Compute","theoremFile":"proofs/Fees.lean","theoremLine":9,"theoremName":"fee_nonneg","status":"proved","drifted":true,"driftCode":"LT0002","driftReason":"line 15 edited"},
            {"id":"fs-sorry","sourceFile":"src/Limits.fs","sourceLine":24,"symbol":"Ledger.Limits.round","theoremFile":"proofs/Limits.lean","theoremLine":30,"theoremName":"round_mono","status":"proved","hasSorry":true}
          ]
        }"#,
    )?;
    std::fs::write(
        dir.path().join("method_inventory.json"),
        r#"{"methods":[
          {"symbol":"Ledger.Limits.clamp","sourceFile":"src/Limits.fs","line":8},
          {"symbol":"Ledger.Fees.Compute","sourceFile":"src/Fees.cs","line":15},
          {"symbol":"Ledger.Limits.round","sourceFile":"src/Limits.fs","line":24},
          {"symbol":"Ledger.Limits.scale","sourceFile":"src/Limits.fs","line":40}
        ]}"#,
    )?;
    std::fs::write(
        dir.path().join("method_coverage_baseline.json"),
        r#"{"minCoveragePercent": 50}"#,
    )?;
    std::fs::write(
        dir.path().join("conformance_vectors.json"),
        r#"{"suites":[{"name":"LimitsVectors","lawIds":["fs-clamp"],"testFile":"tests/LimitsVectors.fs","vectorCount":128}]}"#,
    )?;

    let before = analyze_manifest(&config_path)?;
    anyhow::ensure!(before.laws.len() == 3);
    anyhow::ensure!(before.laws.first().map(|l| l.language) == Some(DotNetLanguage::FSharp));
    anyhow::ensure!(before.laws.first().map(|l| &l.outcome) == Some(&BridgeOutcome::Proved));
    anyhow::ensure!(before.laws.get(1).map(|l| l.language) == Some(DotNetLanguage::CSharp));
    anyhow::ensure!(matches!(
        before.laws.get(1).map(|l| &l.outcome),
        Some(BridgeOutcome::DriftedOrStale { code, .. }) if code == "LT0002"
    ));
    anyhow::ensure!(before.laws.get(2).map(|l| &l.outcome) == Some(&BridgeOutcome::Hole));
    anyhow::ensure!(before.conformance_suites.len() == 1);
    anyhow::ensure!(before.coverage.total_methods == 4);
    anyhow::ensure!(before.coverage.proved_methods == 1);
    anyhow::ensure!(before.coverage.drifted_links == 1);
    anyhow::ensure!(before.coverage.coverage_percent == 25);
    anyhow::ensure!(before.below_baseline);
    anyhow::ensure!(before.unproved_methods.len() == 3);

    // Interaction 2: Fix C# drift and add custom-axiom/failed/unknown cases directly on laws-manifest.json.
    std::fs::write(
        &laws_path,
        r#"{
          "laws": [
            {"id":"fs-clamp","sourceFile":"src/Limits.fs","sourceLine":8,"symbol":"Ledger.Limits.clamp","theoremFile":"proofs/Limits.lean","theoremLine":12,"theoremName":"clamp_within","status":"proved"},
            {"id":"cs-fee","sourceFile":"src/Fees.cs","sourceLine":15,"symbol":"Ledger.Fees.Compute","theoremFile":"proofs/Fees.lean","theoremLine":9,"theoremName":"fee_nonneg","status":"proved"},
            {"id":"fs-axiom","sourceFile":"src/Limits.fs","sourceLine":24,"symbol":"Ledger.Limits.round","theoremFile":"proofs/Limits.lean","theoremLine":30,"theoremName":"round_mono","status":"proved","axioms":["Classical.choice"]},
            {"id":"fs-fail","sourceFile":"src/Limits.fs","sourceLine":40,"symbol":"Ledger.Limits.scale","theoremFile":"proofs/Limits.lean","theoremLine":44,"theoremName":"scale_ok","status":"failed"}
          ]
        }"#,
    )?;
    let after = analyze_manifest(&laws_path)?;
    anyhow::ensure!(after.coverage.proved_methods == 2);
    anyhow::ensure!(after.coverage.coverage_percent == 50);
    anyhow::ensure!(!after.below_baseline);
    anyhow::ensure!(after.laws.get(2).map(|l| &l.outcome) == Some(&BridgeOutcome::AxiomDependency));
    anyhow::ensure!(after.laws.get(3).map(|l| &l.outcome) == Some(&BridgeOutcome::Failed));
    Ok(())
}

#[test]
fn leancil_maps_fsharp_and_csharp_assemblies_and_rejects_stale_or_unproved() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let report_path = dir.path().join("verified.json");
    anyhow::ensure!(is_leancil_report(&report_path));

    // Interaction 1: Fresh Release assembly mixing F# + C#, proved, sorry, axiom, failed, missing.
    std::fs::write(
        &report_path,
        r#"{
          "assembly": "bin/Release/net10.0/Ledger.dll",
          "assemblyRevisionMatches": true,
          "totalMethods": 5,
          "methods": [
            {"method":"Ledger.Limits::clamp","sourceFile":"Limits.fs","sourceLine":10,"theoremFile":"proofs/Limits.lean","theoremLine":5,"theoremName":"clamp_ok","status":"proved","guarantee":"lo <= result <= hi","assumptions":["lo <= hi"]},
            {"method":"Ledger.Limits::scale","sourceFile":"Limits.fs","sourceLine":20,"theoremFile":"proofs/Limits.lean","theoremLine":18,"theoremName":"scale_ok","status":"proved","hasSorry":true},
            {"method":"Ledger.Fees::Apply","sourceFile":"Fees.cs","sourceLine":14,"theoremFile":"proofs/Fees.lean","theoremLine":7,"theoremName":"apply_ok","status":"failed"},
            {"method":"Ledger.Fees::Cap","sourceFile":"Fees.cs","sourceLine":30,"theoremFile":"proofs/Fees.lean","theoremLine":25,"theoremName":"cap_ok","status":"proved","axioms":["customAxiom"]},
            {"method":"Ledger.Fees::Draft","sourceFile":"Fees.cs","sourceLine":42,"theoremFile":"proofs/Fees.lean","theoremLine":35,"theoremName":"draft_ok","status":"pending"}
          ]
        }"#,
    )?;
    let report = analyze_verified_json(&report_path)?;
    anyhow::ensure!(report.methods.len() == 5);
    anyhow::ensure!(report.methods.first().map(|m| m.language) == Some(DotNetLanguage::FSharp));
    anyhow::ensure!(report.methods.first().map(|m| &m.outcome) == Some(&BridgeOutcome::Proved));
    anyhow::ensure!(report.methods.get(1).map(|m| &m.outcome) == Some(&BridgeOutcome::Hole));
    anyhow::ensure!(report.methods.get(2).map(|m| &m.outcome) == Some(&BridgeOutcome::Failed));
    anyhow::ensure!(
        report.methods.get(3).map(|m| &m.outcome) == Some(&BridgeOutcome::AxiomDependency)
    );
    anyhow::ensure!(
        report.methods.get(4).map(|m| &m.outcome) == Some(&BridgeOutcome::MissingEvidence)
    );
    anyhow::ensure!(report.coverage.proved_methods == 1);
    anyhow::ensure!(report.coverage.coverage_percent == 20);

    // Interaction 2: Stale assembly revision must drop proved count to 0.
    std::fs::write(
        &report_path,
        r#"{
          "assembly": "bin/Release/net10.0/Ledger.dll",
          "assemblyRevisionMatches": false,
          "methods": [
            {"method":"Ledger.Limits::clamp","sourceFile":"Limits.fs","sourceLine":10,"theoremFile":"proofs/Limits.lean","theoremLine":5,"theoremName":"clamp_ok","status":"proved"}
          ]
        }"#,
    )?;
    let stale = analyze_verified_json(&report_path)?;
    anyhow::ensure!(stale.coverage.proved_methods == 0);
    anyhow::ensure!(matches!(
        stale.methods.first().map(|m| &m.outcome),
        Some(BridgeOutcome::DriftedOrStale { code, .. }) if code == "LEANCIL_STALE"
    ));
    Ok(())
}

#[test]
fn sizzle_detects_csharp_projects_parses_witnesses_and_blocks_fsharp() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let pkg_csproj = dir.path().join("PkgStyle.csproj");
    std::fs::write(
        &pkg_csproj,
        r#"<Project Sdk="Microsoft.NET.Sdk">
          <PropertyGroup><TargetFramework>net11.0</TargetFramework></PropertyGroup>
          <ItemGroup>
            <PackageReference Include="Sizzle.Sdk" Version="0.1.0-pilot.1" />
            <PackageReference Include="Sizzle.Contracts" Version="0.1.0-pilot.1" />
          </ItemGroup>
        </Project>"#,
    )?;
    let pkg_info = detect_sizzle_project(&pkg_csproj)?.context("pkg-style sizzle project")?;
    anyhow::ensure!(pkg_info.has_sdk && pkg_info.has_contracts);
    anyhow::ensure!(pkg_info.target_framework.as_deref() == Some("net11.0"));

    let sdk_csproj = dir.path().join("SdkStyle.csproj");
    std::fs::write(&sdk_csproj, r#"<Project Sdk="Sizzle.Sdk" />"#)?;
    let sdk_info = detect_sizzle_project(&sdk_csproj)?.context("sdk-style sizzle project")?;
    anyhow::ensure!(sdk_info.has_sdk && !sdk_info.has_contracts);

    let plain_csproj = dir.path().join("Plain.csproj");
    std::fs::write(&plain_csproj, r#"<Project Sdk="Microsoft.NET.Sdk" />"#)?;
    anyhow::ensure!(detect_sizzle_project(&plain_csproj)?.is_none());

    let fsproj = dir.path().join("FSharpOnly.fsproj");
    std::fs::write(&fsproj, r#"<Project Sdk="Sizzle.Sdk" />"#)?;
    anyhow::ensure!(detect_sizzle_project(&fsproj)?.is_none());
    anyhow::ensure!(!is_sizzle_eligible_path(&fsproj));
    anyhow::ensure!(!is_sizzle_eligible_path(Path::new("Limits.fs")));
    anyhow::ensure!(is_sizzle_eligible_path(Path::new("Limits.cs")));

    let output = "\
src/Clamp.cs(12,5): error SZ2001: Contract refuted without concrete witness [/w/SdkStyle.csproj]
src/Clamp.cs(22,5): error SZ2002: Postcondition failed; counterexample: lo=0, hi=10, x=12; expected result <= 10; actual 12 [/w/SdkStyle.csproj]
src/Clamp.cs(28,5): error SZ2002: Postcondition failed; inputs: (lo=0, hi=5, x=9); expected 5; returned 9 [/w/SdkStyle.csproj]
src/Clamp.cs(35,5): warning SZ3001: Unproved rule under -p:SizzleUnproved=true [/w/SdkStyle.csproj]
src/Clamp.cs(45,5): warning SZ4001: Floating-point contract not checkable [/w/SdkStyle.csproj]
src/Limits.fs(12,5): error SZ2002: Must never emit for F# [/w/FSharpOnly.fsproj]
";
    let diags = parse_sizzle_output(output, Some(dir.path()));
    anyhow::ensure!(diags.len() == 5);
    anyhow::ensure!(matches!(
        diags.first().map(|d| &d.outcome),
        Some(SizzleOutcome::Refuted {
            counterexample: None
        })
    ));
    anyhow::ensure!(matches!(
        diags.get(1).map(|d| &d.outcome),
        Some(SizzleOutcome::Refuted {
            counterexample: Some(cx)
        }) if cx.inputs.len() == 3
            && cx.expected.as_deref() == Some("result <= 10")
            && cx.actual.as_deref() == Some("12")
    ));
    anyhow::ensure!(matches!(
        diags.get(2).map(|d| &d.outcome),
        Some(SizzleOutcome::Refuted {
            counterexample: Some(cx)
        }) if cx.inputs.len() == 3
            && cx.expected.as_deref() == Some("5")
            && cx.actual.as_deref() == Some("9")
    ));
    anyhow::ensure!(diags.get(3).map(|d| &d.outcome) == Some(&SizzleOutcome::MissingEvidence));
    anyhow::ensure!(diags.get(4).map(|d| &d.outcome) == Some(&SizzleOutcome::Unsupported));
    Ok(())
}

#[test]
fn generated_tests_and_model_only_proofs_never_increase_method_coverage() -> Result<()> {
    let metrics = compute_coverage(
        &[
            MethodEvidence {
                proved: true,
                current: true,
                origin: EvidenceOrigin::GeneratedTest,
            },
            MethodEvidence {
                proved: true,
                current: true,
                origin: EvidenceOrigin::ModelOnly,
            },
        ],
        2,
    );
    anyhow::ensure!(metrics.proved_methods == 0);
    anyhow::ensure!(metrics.coverage_percent == 0);
    anyhow::ensure!(!counts_toward_method_coverage(MethodEvidence {
        proved: true,
        current: true,
        origin: EvidenceOrigin::GeneratedTest,
    }));
    Ok(())
}
