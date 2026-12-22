// Verifies that sync-command-reference.mjs covers every contributed VS Code
// command across EN, JA, and ZH and fails on unmapped commands (GitHub #716).
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";
import { renderCommandReference, runSync } from "./sync-command-reference.mjs";

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../..");

test("committed EN/JA/ZH command reference pages match package.json with zero drift", () => {
  assert.deepStrictEqual(runSync(true), []);
  const manifest = JSON.parse(
    fs.readFileSync(path.join(repoRoot, "src/editors/vscode/package.json"), "utf8"),
  );
  const enDoc = fs.readFileSync(path.join(repoRoot, "src/website/src/docs/commands.md"), "utf8");
  for (const cmd of manifest.contributes.commands) {
    assert.ok(enDoc.includes(`\`${cmd.command}\``), `missing ${cmd.command} in EN commands.md`);
  }
});

test("fails closed when a command is not mapped to any documentation group", () => {
  const fakeManifest = {
    contributes: {
      commands: [{ command: "sharplsp.unmapped.mystery", title: "Mystery" }],
      keybindings: [],
    },
  };
  assert.throws(
    () =>
      renderCommandReference(fakeManifest, {}, {}, {
        code: "en",
        frontmatter: [],
        heading: "# Command Reference",
        intro: "",
        headers: ["Title", "Command ID", "Shortcut"],
      }),
    /Unmapped command/,
  );
});

test("escapes both backslashes and pipes in command titles", () => {
  const manifest = {
    contributes: {
      commands: [{ command: "sharplsp.fixAll", title: "Fix A\\B | C" }],
      keybindings: [],
    },
  };
  const rendered = renderCommandReference(manifest, {}, {}, {
    code: "en",
    frontmatter: [],
    heading: "# Command Reference",
    intro: "",
    headers: ["Title", "Command ID", "Shortcut"],
  });
  assert.ok(rendered.includes("| Fix A\\\\B \\| C | `sharplsp.fixAll` |"));
});
