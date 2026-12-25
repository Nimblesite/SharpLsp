#!/usr/bin/env node
// Implements [SIDECAR-PROCESS-MEMORY]: both sidecars run under the garbage
// collector setting that keeps their memory down.
import { existsSync, readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..", "..");

/** Check the sidecars' memory settings under `root`, returning a list of violations. */
export function violations(root = REPO_ROOT) {
    const found = [];

    // Both .NET sidecars must configure System.GC.ConserveMemory.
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

    // What the running sidecars release is tested by running them: CSharpMemoryRetentionTests
    // and FSharpMemoryRetentionTests bound every retained offer and watch a replaced workspace
    // being collected.
    return found;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
    const target = process.argv[2] ? resolve(process.argv[2]) : REPO_ROOT;
    const found = violations(target);
    if (found.length > 0) {
        console.error("[SIDECAR-PROCESS-MEMORY] Sidecar memory setting violations:\n" + found.join("\n"));
        process.exit(1);
    }
    console.log("memory-invariants: both sidecars set System.GC.ConserveMemory.");
}
