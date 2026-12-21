// Generates the EN, JA, and ZH Command Reference pages directly from
// src/editors/vscode/package.json and package.nls*.json so every contributed
// command is documented and can never drift (GitHub #716).
//
//   node src/build/vsix/sync-command-reference.mjs [--check]
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, "../../..");
const extensionDir = path.join(repoRoot, "src/editors/vscode");
const websiteDocsDir = path.join(repoRoot, "src/website/src");

const GROUPS = [
  {
    id: "server",
    titles: { en: "Language Server & Diagnostics", ja: "言語サーバーと診断", zh: "语言服务器与诊断" },
    ids: ["sharplsp.restartServer", "sharplsp.retryDotnetAcquisition", "sharplsp.showOutput", "sharplsp.showTraceOutput"],
  },
  {
    id: "solution",
    titles: { en: "Solution & Scaffolding", ja: "ソリューションとスキャフォールディング", zh: "解决方案与脚手架" },
    ids: [
      "sharplsp.selectSolution",
      "sharplsp.openSolution",
      "sharplsp.selectTargetFramework",
      "sharplsp.openProjectFile",
      "sharplsp.newSolution",
      "sharplsp.newProject",
      "sharplsp.newFile",
      "sharplsp.addProjectToSolution",
      "sharplsp.addProjectReference",
      "sharplsp.removeProjectReference",
    ],
  },
  {
    id: "explorer",
    titles: { en: "Solution Explorer", ja: "ソリューションエクスプローラー", zh: "解决方案资源管理器" },
    ids: [
      "sharplsp.refreshExplorer",
      "sharplsp.sortNatural",
      "sharplsp.sortAlphabetical",
      "sharplsp.sortAccessibility",
      "sharplsp.nestNamespaces",
      "sharplsp.flattenNamespaces",
      "sharplsp.copyQualifiedName",
      "sharplsp.copyName",
      "sharplsp.revealInExplorer",
      "sharplsp.addFSharpSourceFile",
      "sharplsp.removeFSharpSourceFile",
    ],
  },
  {
    id: "navigation",
    titles: { en: "Navigation & Refactoring", ja: "ナビゲーションとリファクタリング", zh: "导航与重构" },
    ids: [
      "sharplsp.goToRelatedFile",
      "sharplsp.goToNextMember",
      "sharplsp.goToPreviousMember",
      "sharplsp.sortMembers",
      "sharplsp.addReferenceAndImport",
      "sharplsp.fixAll",
      "sharplsp.codeStyle.fixAll",
      "sharplsp.codeStyle.fixAllAndEnforce",
    ],
  },
  {
    id: "build",
    titles: { en: "Build, Run & Debug", ja: "ビルド・実行・デバッグ", zh: "构建、运行与调试" },
    ids: [
      "sharplsp.build",
      "sharplsp.rebuild",
      "sharplsp.clean",
      "sharplsp.runProgram",
      "sharplsp.debugProgram",
      "sharplsp.hotReload.start",
      "sharplsp.hotReload.stop",
      "sharplsp.hotReload.toggle",
    ],
  },
  {
    id: "nuget",
    titles: { en: "NuGet Packages", ja: "NuGet パッケージ", zh: "NuGet 包管理" },
    ids: [
      "sharplsp.browseNuGetPackages",
      "sharplsp.nuget.add",
      "sharplsp.nuget.addFromExplorer",
      "sharplsp.nuget.update",
      "sharplsp.nuget.updateVulnerable",
      "sharplsp.nuget.restore",
      "sharplsp.removeNuGetPackage",
      "sharplsp.removeUnusedPackages",
      "sharplsp.consolidatePackages",
    ],
  },
  {
    id: "fsharp",
    titles: { en: "F# Interactive & Signatures", ja: "F# Interactive とシグネチャ", zh: "F# 交互式环境与签名" },
    ids: [
      "sharplsp.fsi.send",
      "sharplsp.fsi.sendFile",
      "sharplsp.fsi.start",
      "sharplsp.fsi.generateSignature",
    ],
  },
  {
    id: "testing",
    titles: { en: "Testing & Formal Verification", ja: "テストと形式検証", zh: "测试与形式化验证" },
    ids: [
      "sharplsp.test.runAtCursor",
      "sharplsp.test.debugAtCursor",
      "sharplsp.test.goToProofDefinition",
      "sharplsp.verify.add",
      "sharplsp.verify.file",
      "sharplsp.verify.workspace",
      "sharplsp.verify.generateTests",
      "sharplsp.verify.detectTools",
    ],
  },
  {
    id: "profiler",
    titles: { en: "CPU & Memory Profiler", ja: "CPU・メモリプロファイラー", zh: "CPU 与内存性能分析器" },
    prefix: "sharplsp.profiler.",
  },
  {
    id: "tutorial",
    titles: { en: "Interactive Tutorial", ja: "インタラクティブチュートリアル", zh: "交互式教程" },
    prefix: "sharplsp.tutorial.",
  },
];

const LOCALES = [
  {
    code: "en",
    nlsFile: "package.nls.json",
    outFile: path.join(websiteDocsDir, "docs/commands.md"),
    frontmatter: [
      "---",
      "layout: layouts/docs.njk",
      "title: Command Reference",
      'description: "Complete reference of every SharpLsp VS Code command ID, localized title, and keyboard shortcut for F# and C# development."',
      "---",
    ],
    heading: "# Command Reference",
    intro:
      "Every command contributed by the SharpLsp VS Code extension, generated directly from `package.json` so this list always matches the shipped manifest. Open the Command Palette (`Ctrl+Shift+P` / `Cmd+Shift+P`) and search by title or command ID.",
    headers: ["Title", "Command ID", "Shortcut"],
  },
  {
    code: "ja",
    nlsFile: "package.nls.ja.json",
    outFile: path.join(websiteDocsDir, "ja/docs/commands.md"),
    frontmatter: [
      "---",
      "layout: layouts/docs.njk",
      "title: コマンドリファレンス",
      'description: "F# と C# 開発向けの SharpLsp VS Code 拡張機能が提供する全コマンド ID、日本語タイトル、キーボードショートカットの一覧。"',
      "lang: ja",
      "---",
    ],
    heading: "# コマンドリファレンス",
    intro:
      "SharpLsp VS Code 拡張機能が提供するすべてのコマンドの一覧です。`package.json` から自動生成されているため、常に最新の拡張機能マニフェストと一致します。コマンドパレット（`Ctrl+Shift+P` / `Cmd+Shift+P`）からタイトルまたはコマンド ID で検索できます。",
    headers: ["タイトル", "コマンド ID", "ショートカット"],
  },
  {
    code: "zh",
    nlsFile: "package.nls.zh-cn.json",
    outFile: path.join(websiteDocsDir, "zh/docs/commands.md"),
    frontmatter: [
      "---",
      "layout: layouts/docs.njk",
      "title: 命令参考",
      'description: "SharpLsp VS Code 扩展面向 F# 与 C# 开发提供的全部命令 ID、中文标题及快捷键完整参考。"',
      "lang: zh",
      "---",
    ],
    heading: "# 命令参考",
    intro:
      "此处列出 SharpLsp VS Code 扩展贡献的全部命令，直接由 `package.json` 生成，确保与发布清单保持完全一致。打开命令面板（`Ctrl+Shift+P` / `Cmd+Shift+P`），即可按标题或命令 ID 搜索。",
    headers: ["标题", "命令 ID", "快捷键"],
  },
];

function readJson(filePath) {
  return JSON.parse(fs.readFileSync(filePath, "utf8"));
}

function resolveTitle(raw, localeNls, enNls) {
  if (typeof raw !== "string") return "";
  if (raw.startsWith("%") && raw.endsWith("%")) {
    const key = raw.slice(1, -1);
    return localeNls[key] ?? enNls[key] ?? raw;
  }
  return raw;
}

function formatKeybinding(binding) {
  if (!binding) return "—";
  const win = binding.key ? `\`${binding.key}\`` : "";
  const mac = binding.mac ? `\`${binding.mac}\` (macOS)` : "";
  return [win, mac].filter(Boolean).join(" / ") || "—";
}

function assignGroup(commandId) {
  for (const group of GROUPS) {
    if (group.ids && group.ids.includes(commandId)) return group.id;
    if (group.prefix && commandId.startsWith(group.prefix)) return group.id;
  }
  throw new Error(`Unmapped command in sync-command-reference.mjs: ${commandId}`);
}

export function renderCommandReference(manifest, enNls, localeNls, locale) {
  const keyMap = new Map(
    (manifest.contributes.keybindings ?? []).map((kb) => [kb.command, kb]),
  );
  const buckets = new Map(GROUPS.map((g) => [g.id, []]));
  for (const entry of manifest.contributes.commands ?? []) {
    const groupId = assignGroup(entry.command);
    buckets.get(groupId).push({
      id: entry.command,
      title: resolveTitle(entry.title, localeNls, enNls),
      shortcut: formatKeybinding(keyMap.get(entry.command)),
    });
  }
  const sections = GROUPS.flatMap((group) => renderGroup(group, buckets.get(group.id), locale));
  return [
    ...locale.frontmatter,
    "",
    "<!-- Generated by src/build/vsix/sync-command-reference.mjs from package.json. Do not edit by hand. -->",
    "",
    locale.heading,
    "",
    locale.intro,
    "",
    ...sections,
  ].join("\n");
}

function renderGroup(group, commands, locale) {
  if (!commands || commands.length === 0) return [];
  const [hTitle, hId, hKey] = locale.headers;
  const rows = commands.map(
    (cmd) => `| ${escapeCell(cmd.title)} | \`${cmd.id}\` | ${cmd.shortcut} |`,
  );
  return [`## ${group.titles[locale.code]}`, "", `| ${hTitle} | ${hId} | ${hKey} |`, "| --- | --- | --- |", ...rows, ""];
}

function escapeCell(text) {
  return text.replace(/\\/g, "\\\\").replace(/\|/g, "\\|");
}

function normalizeText(text) {
  return text.replace(/^\uFEFF/, "").replace(/\r\n/g, "\n");
}

export function runSync(checkOnly) {
  const manifest = readJson(path.join(extensionDir, "package.json"));
  const enNls = readJson(path.join(extensionDir, "package.nls.json"));
  const stale = [];
  for (const locale of LOCALES) {
    const localeNls = readJson(path.join(extensionDir, locale.nlsFile));
    const rendered = renderCommandReference(manifest, enNls, localeNls, locale);
    if (checkOnly) {
      const current = fs.existsSync(locale.outFile)
        ? normalizeText(fs.readFileSync(locale.outFile, "utf8"))
        : "";
      if (current !== rendered) stale.push(path.relative(repoRoot, locale.outFile));
    } else {
      fs.writeFileSync(locale.outFile, rendered, "utf8");
    }
  }
  return stale;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const checkOnly = process.argv.includes("--check");
  const stale = runSync(checkOnly);
  if (checkOnly && stale.length > 0) {
    console.error(
      `Command reference docs are stale (${stale.join(", ")}): run node src/build/vsix/sync-command-reference.mjs`,
    );
    process.exit(1);
  }
  if (!checkOnly) {
    console.log(`Synced command reference docs for ${LOCALES.map((l) => l.code).join(", ")}.`);
  }
}
