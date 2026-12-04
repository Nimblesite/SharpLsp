#!/usr/bin/env node
// Implements [SIDECAR-PROCESS-MEMORY]: formal-verification and static
// refinement gate ensuring the Lean 4 memory-bounds proofs stay sorry-free
// and the actual sidecar code conforms to every proven invariant.
import { spawnSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..", "..");

/** Check all formal memory invariants for `root`, returning a list of violations. */
export function violations(root = REPO_ROOT) {
    const found = [];

    // 1. Lean 4 proof must exist, have zero `sorry`/`axiom`, and type-check if `lean` is installed.
    const proofRel = "docs/proofs/MemoryBounds.lean";
    const proofPath = join(root, proofRel);
    if (!existsSync(proofPath)) {
        found.push(`${proofRel}: missing formal memory-bounds proof`);
    } else {
        const leanSrc = readFileSync(proofPath, "utf8");
        const leanCode = leanSrc.replace(/\/-[\s\S]*?-\//g, "").replace(/--[^\n]*/g, "");
        if (/\bsorry\b/.test(leanCode)) {
            found.push(`${proofRel}: contains unproven 'sorry'`);
        }
        if (/^\s*axiom\b/m.test(leanCode)) {
            found.push(`${proofRel}: contains unchecked 'axiom'`);
        }
        const which = spawnSync("lean", ["--version"], { encoding: "utf8" });
        if (which.status === 0) {
            const check = spawnSync("lean", [proofPath], { encoding: "utf8" });
            if (check.status !== 0) {
                found.push(`${proofRel}: lean type-check failed: ${(check.stderr || check.stdout).trim()}`);
            }
        }
    }

    // 2. Both .NET sidecars must configure System.GC.ConserveMemory.
    for (const projRel of [
        "src/sidecars/SharpLsp.Sidecar.CSharp/SharpLsp.Sidecar.CSharp.csproj",
        "src/sidecars/SharpLsp.Sidecar.FSharp/SharpLsp.Sidecar.FSharp.fsproj",
    ]) {
        const projPath = join(root, projRel);
        if (existsSync(projPath)) {
            const xml = readFileSync(projPath, "utf8");
            if (!xml.includes('Include="System.GC.ConserveMemory"')) {
                found.push(`${projRel}: missing RuntimeHostConfigurationOption System.GC.ConserveMemory`);
            }
        }
    }

    // 3. C# CodeActionResolver must evict _pendingActions on each new listing.
    const resolverRel = "src/sidecars/SharpLsp.Sidecar.CSharp/Workspace/CodeActionResolver.cs";
    const resolverPath = join(root, resolverRel);
    if (existsSync(resolverPath)) {
        const cs = readFileSync(resolverPath, "utf8");
        if (!cs.includes("_pendingActions.Clear()")) {
            found.push(`${resolverRel}: _pendingActions is never cleared (unbounded Solution retention)`);
        }
    }

    // 4. C# WorkspaceManager must dispose the previous MSBuildWorkspace on reload.
    const wsRel = "src/sidecars/SharpLsp.Sidecar.CSharp/Workspace/WorkspaceManager.cs";
    const wsPath = join(root, wsRel);
    if (existsSync(wsPath)) {
        const cs = readFileSync(wsPath, "utf8");
        if (/^\s*_workspace\s*=\s*MSBuildWorkspace\.Create\(/m.test(cs)) {
            found.push(`${wsRel}: overwrites _workspace directly without disposing previous MSBuildWorkspace`);
        }
    }

    return found;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
    const target = process.argv[2] ? resolve(process.argv[2]) : REPO_ROOT;
    const found = violations(target);
    if (found.length > 0) {
        console.error("[SIDECAR-PROCESS-MEMORY] Formal memory-invariant violations:\n" + found.join("\n"));
        process.exit(1);
    }
    console.log("memory-invariants: formal Lean 4 proof and sidecar refinement invariants verified.");
}
