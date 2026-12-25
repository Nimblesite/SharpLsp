// Implements [SIDECAR-PROCESS-MEMORY]: the sidecar memory setting gate, over
// synthetic repos and over this repository.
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

test("rejects a sidecar without the conserve-memory setting, and names it", (t) => {
    const csharp = "src/sidecars/SharpLsp.Sidecar.CSharp/SharpLsp.Sidecar.CSharp.csproj";
    const fsharp = "src/sidecars/SharpLsp.Sidecar.FSharp/SharpLsp.Sidecar.FSharp.fsproj";
    const set = '<Project><ItemGroup><RuntimeHostConfigurationOption Include="System.GC.ConserveMemory" Value="7" /></ItemGroup></Project>\n';
    const found = violations(makeRepo(t, { [csharp]: "<Project />\n", [fsharp]: set }));
    assert.equal(found.length, 1, String(found));
    assert.ok(found[0].startsWith(csharp), String(found));
    assert.ok(found[0].includes("System.GC.ConserveMemory"), String(found));
    assert.deepEqual(violations(makeRepo(t, { [csharp]: set, [fsharp]: set })), []);
});

test("CLI passes on this repository", () => {
    const own = spawnSync(process.execPath, [GATE], { encoding: "utf8" });
    assert.equal(own.status, 0, own.stderr || own.stdout);
    assert.match(own.stdout, /System\.GC\.ConserveMemory/);
});
