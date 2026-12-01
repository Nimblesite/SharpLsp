// Implements [SIDECAR-PROCESS-MEMORY]: formal verification and sidecar
// refinement gate tests (runs over synthetic repos and over this repository).
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";
import { violations } from "./memory-invariants.mjs";

const GATE = join(dirname(fileURLToPath(import.meta.url)), "memory-invariants.mjs");

function makeRepo(t, files) {
    const root = mkdtempSync(join(tmpdir(), "sharplsp-memory-inv-"));
    t.after(() => rmSync(root, { recursive: true, force: true }));
    for (const [rel, content] of Object.entries(files)) {
        const full = join(root, rel);
        mkdirSync(dirname(full), { recursive: true });
        writeFileSync(full, content, "utf8");
    }
    return root;
}

test("rejects unproven sorry in Lean proof and missing sidecar invariants", (t) => {
    const root = makeRepo(t, {
        "docs/proofs/MemoryBounds.lean": "theorem bad : True := by sorry\n",
        "src/sidecars/SharpLsp.Sidecar.CSharp/SharpLsp.Sidecar.CSharp.csproj": "<Project />\n",
        "src/sidecars/SharpLsp.Sidecar.CSharp/Workspace/CodeActionResolver.cs":
            "class CodeActionResolver { ConcurrentDictionary<int, int> _pendingActions = new(); }\n",
        "src/sidecars/SharpLsp.Sidecar.CSharp/Workspace/WorkspaceManager.cs":
            "        _workspace = MSBuildWorkspace.Create(properties);\n",
    });
    const found = violations(root);
    assert.ok(found.some((v) => v.includes("sorry")), String(found));
    assert.ok(found.some((v) => v.includes("System.GC.ConserveMemory")), String(found));
    assert.ok(found.some((v) => v.includes("_pendingActions")), String(found));
    assert.ok(found.some((v) => v.includes("overwrites _workspace")), String(found));
});

test("CLI passes on this repository (Lean 4 proof + all sidecar refinement invariants)", () => {
    const own = spawnSync(process.execPath, [GATE], { encoding: "utf8" });
    assert.equal(own.status, 0, own.stderr || own.stdout);
    assert.match(own.stdout, /verified/);
});
