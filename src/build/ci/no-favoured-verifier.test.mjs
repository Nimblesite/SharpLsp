// Implements [VERIFY-GENERIC-NO-IDS]: the gate run over a real git repository, and over this one.
import assert from "node:assert/strict";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";
import { repository as gitRepository } from "./git-fixture.mjs";
import { namesSystem, violations } from "./no-favoured-verifier.mjs";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..", "..");

test("naming a proof system is a violation however it is spelled", () => {
    for (const line of [
        `picked: probe.available && probe.descriptor.id === 'muro',`,
        `if (!hasExtension(filePath, '.muro')) return;`,
        `const VERIFY_TOOLS = ['x', "lean"];`,
        `displayName: 'Lean 4',`,
        `'**/{*.lean,leantesting.json}'`,
        `verify.get('paths.lake')`,
        `summary: 'Sizzle contracts'`,
        `// LeanCIL checks compiled code`,
    ]) {
        assert.equal(namesSystem(line), true, line);
    }
});

test("ordinary words that contain a name are not violations", () => {
    for (const line of [
        `const clean: boolean = await cleanOutput();`,
        `readonly success: boolean;`,
        `import { signalClean } from './clean-out';`,
        `verifiers.sort(byDisplayName)`,
        `const flake = true;`,
    ]) {
        assert.equal(namesSystem(line), false, line);
    }
});

test("the gate reads editor source and skips tests", (t) => {
    const root = gitRepository(t, "sharplsp-no-favoured-verifier-", {
        "src/editors/vscode/src/verify-wizard.ts": "export const first = 'muro';\n",
        "src/editors/vscode/src/clean.ts": "export const clean = true;\n",
        "src/editors/vscode/src/test/suite/verify.test.ts": "const id = 'muro';\n",
        "src/sharplsp/src/verify_host.rs": "// muro\n",
    });
    assert.deepEqual(violations(root), [
        "src/editors/vscode/src/verify-wizard.ts:1:export const first = 'muro';",
    ]);
});

test("this repository's editor source favours no proof system", () => {
    assert.deepEqual(violations(ROOT), []);
});
