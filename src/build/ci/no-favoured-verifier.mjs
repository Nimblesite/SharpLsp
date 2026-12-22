#!/usr/bin/env node
// Implements [VERIFY-GENERIC-NO-IDS], [VERIFY-GENERIC-NEUTRAL].
//
// The verification UI adds formal guarantees to C# and F# code through many proof
// systems and favours none. Editor source therefore never names one: every name,
// install step, file type and starter proof comes from the host's `VerifierInfo`.
// A name in editor source is how one system gets preselected, listed first or
// special-cased, so the gate fails on the name itself.
//
// Tests drive real systems by name, so they are not scanned.
//
// Usage: node src/build/ci/no-favoured-verifier.mjs [repository root, default this one]
import { spawnSync } from "node:child_process";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

/** Every proof system the host registers, and the ones specified to follow. */
const SYSTEMS = [
    "coq", "csverify", "dafny", "fstar", "lake", "lean", "lean4", "leancil", "leantesting", "muro", "osprey", "rocq", "sizzle",
];

const NAMED = new RegExp(String.raw`(?<![a-z0-9])(${SYSTEMS.join("|")})(?![a-z0-9])`, "i");

/** Editor source of every editor, without its tests and dependencies. */
const EDITOR_SOURCE = [
    "src/editors/vscode/src/*.ts",
    "src/editors/rider/src/main/*.kt",
    "src/editors/zed/src/*.rs",
    ":!**/test/**",
    ":!**/node_modules/**",
];

/** Whether one line of editor source names a proof system. */
export function namesSystem(line) {
    return NAMED.test(line);
}

/** Every `path:line:text` of tracked or new editor source under `root` that names one. */
export function violations(root) {
    const grep = spawnSync(
        "git",
        ["grep", "--untracked", "-n", "-I", "-i", "-E", SYSTEMS.join("|"), "--", ...EDITOR_SOURCE],
        { cwd: root, encoding: "utf8" },
    );
    if (grep.status === 1) return [];
    if (grep.status !== 0) throw new Error(`git grep failed: ${grep.stderr}`);
    return grep.stdout
        .split("\n")
        .filter((hit) => namesSystem(hit.split(":").slice(2).join(":")));
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
    const root =
        process.argv[2] ?? resolve(dirname(fileURLToPath(import.meta.url)), "..", "..", "..");
    const found = violations(root);
    if (found.length > 0) {
        process.stderr.write(
            `Editor source names a proof system. Read it from the host's VerifierInfo ` +
                `([VERIFY-GENERIC-NO-IDS]):\n${found.join("\n")}\n`,
        );
        process.exit(1);
    }
    process.stdout.write("Verification UI: no proof system named in editor source.\n");
}
