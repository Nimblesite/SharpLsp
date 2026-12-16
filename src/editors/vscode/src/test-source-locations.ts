/**
 * Where each discovered test is declared, read from the target's syntax tree.
 *
 * VSTest reports no source location, and neither does MTP's NUnit, so those
 * tests carried the project folder: "Go to Test" was offered and opened
 * nothing. The host's workspace symbols are parsed from the source itself —
 * tree-sitter for C#, FCS for F# — so a test's declaration is found by its
 * qualified name and lands on the declared name, never on its attributes.
 *
 * Implements [TEST-GOTO-SOURCE].
 */

import * as vscode from 'vscode';
import { State, type LanguageClient } from 'vscode-languageclient/node';
import { info } from './log.js';
import {
  directoryOf,
  fileStemOf,
  isWithin,
  normalizePath,
  sameFileName,
  samePath,
} from './paths.js';
import { frameworkSources, withDeclaredFrameworks } from './test-declared-frameworks.js';
import { listTests } from './test-discovery.js';
import { BUILDABLE_FILE_GLOB } from './test-mtp-modules.js';
import type { LspPosition, ProjectNode, SymbolNode, WorkspaceSymbolsResponse } from './state.js';
import type { TestAssemblyListing, TestListing, TestLocation } from './test-listing-model.js';
import { getErrorMessage } from './utils.js';
import type { App } from './app.js';

/**
 * Kinds the runtime names as types, so what nests inside joins with `+`
 * (`Outer+Inner`). An F# module compiles to a static class, so it is one.
 */
const TYPE_KINDS: ReadonlySet<string> = new Set([
  'Class',
  'Struct',
  'Interface',
  'Record',
  'Enum',
  'Module',
]);

/** One enclosing declaration on the way down the symbol tree. */
interface Scope {
  readonly name: string;
  readonly isType: boolean;
}

/**
 * Call `rediscover` whenever what discovery reads changes: the loaded solution,
 * the top-level files that make a folder a target, or the server whose symbols
 * locate the tests coming (back) up. Returns the unsubscribe.
 */
export function onDiscoveryInputs(app: App, rediscover: () => void): () => void {
  const buildableFiles = watchBuildableFiles(app);
  const stops = [
    () => {
      buildableFiles.dispose();
    },
    app.solutionPath.subscribe(rediscover),
    app.buildableFilesChanged.subscribe(rediscover),
    app.serverRunning.subscribe((running) => {
      if (running) rediscover();
    }),
  ];
  return () => {
    for (const stop of stops) stop();
  };
}

/** Bump {@link state.buildableFilesChanged} as top-level project files come and go. */
function watchBuildableFiles(app: App): vscode.Disposable {
  const watcher = vscode.workspace.createFileSystemWatcher(BUILDABLE_FILE_GLOB, false, true, false);
  const bump = (file: vscode.Uri): void => {
    const parent = directoryOf(file.fsPath);
    const folders = vscode.workspace.workspaceFolders ?? [];
    if (folders.some((folder) => samePath(folder.uri.fsPath, parent))) {
      app.buildableFilesChanged.value += 1;
    }
  };
  return vscode.Disposable.from(watcher, watcher.onDidCreate(bump), watcher.onDidDelete(bump));
}

/** Max projects fetched in the display-name fallback when no assembly was attributed. */
const MAX_FALLBACK_PROJECTS = 8;

interface LoadedDeclarations {
  readonly response: WorkspaceSymbolsResponse;
  readonly projectPaths: readonly string[];
}

/**
 * Enumerate `target`, locating every test it declares and accounting for every
 * framework each test project builds. [NETFX-TEST-DISCOVERY] [TEST-GOTO-SOURCE]
 */
export async function listLocatedTests(
  app: App,
  target: string,
  noBuild = false,
): Promise<TestListing> {
  const listing = await listTests(app, target, undefined, noBuild);
  if (listing.names.length === 0) return listing;
  const { response, projectPaths } = await declarations(app, target, listing);
  const located = locate(listing, response);
  return await withDeclaredFrameworks(located, projectPaths, frameworkSources(app, target));
}

/**
 * `listing`, with a declaration for every test its runner did not locate. A
 * runner-reported location always wins. The target is a solution, a project or
 * a folder, which the host resolves the same way discovery does.
 */
export async function withSourceLocations(
  app: App,
  target: string,
  listing: TestListing,
): Promise<TestListing> {
  if (listing.names.length === 0) return listing;
  const { response } = await declarations(app, target, listing);
  return locate(listing, response);
}

/** `listing` located against the declarations in `response` in one pass. */
function locate(listing: TestListing, response: WorkspaceSymbolsResponse): TestListing {
  const declared = new Map<string, TestLocation>();
  const projects = new Map(listing.projects);
  for (const project of response.projects) {
    for (const [name, location] of indexDeclarations({ projects: [project] })) {
      if (!declared.has(name)) declared.set(name, location);
      projects.set(name, project.path);
    }
  }
  const locations = new Map(listing.locations);
  for (const name of listing.names) {
    const found = declared.get(name) ?? declared.get(withoutArguments(name));
    if (found !== undefined && !locations.has(name)) locations.set(name, found);
    const project = projects.get(name) ?? projects.get(withoutArguments(name));
    if (project !== undefined) projects.set(name, project);
  }
  const byAssembly = listing.byAssembly.map((assembly) => {
    const projectFile = assembly.names.flatMap((id) => projects.get(id) ?? [])[0];
    return projectFile === undefined ? assembly : { ...assembly, projectFile };
  });
  return { ...listing, byAssembly, locations, projects };
}

/** Every declaration in `response`, by each qualified name it can be reported as. */
export function indexDeclarations(
  response: WorkspaceSymbolsResponse,
): ReadonlyMap<string, TestLocation> {
  const index = new Map<string, TestLocation>();
  for (const project of response.projects) {
    for (const file of project.symbols) indexFile(file.symbols, file.file, index);
  }
  return index;
}

/**
 * Fetch the lightweight lazy project list and load `sharplsp/projectSymbols`
 * ONLY for projects that own discovered tests ([TEST-GOTO-SOURCE], #563).
 */
async function declarations(
  app: App,
  target: string,
  listing: TestListing,
): Promise<LoadedDeclarations> {
  const lsp = app.client.value;
  if (lsp?.state !== State.Running) return { response: { projects: [] }, projectPaths: [] };
  try {
    const lazy = await lsp.sendRequest<WorkspaceSymbolsResponse>('sharplsp/workspaceSymbols', {
      solution: target,
      lazy: true,
    });
    const projectPaths = lazy.projects.map((project) => project.path);
    const selected = selectTestProjects(lazy.projects, listing);
    const projects = await Promise.all(
      selected.map(async (project) => await loadProjectNode(app, lsp, target, project)),
    );
    return { response: { projects }, projectPaths };
  } catch (error: unknown) {
    info(app, `Test discovery: no source locations for ${target}: ${getErrorMessage(error)}`);
    return { response: { projects: [] }, projectPaths: [] };
  }
}

/** Load one project's symbols unless the server already returned them inline. */
async function loadProjectNode(
  app: App,
  lsp: LanguageClient,
  solution: string,
  project: ProjectNode,
): Promise<ProjectNode> {
  if (project.symbols.length > 0) return project;
  try {
    return await lsp.sendRequest<ProjectNode>('sharplsp/projectSymbols', {
      solution,
      project: project.path,
    });
  } catch (error: unknown) {
    info(app, `Test discovery: no project symbols for ${project.path}: ${getErrorMessage(error)}`);
    return project;
  }
}

/** Select only the projects that own assemblies or tests in `listing`. */
function selectTestProjects(
  projects: readonly ProjectNode[],
  listing: TestListing,
): readonly ProjectNode[] {
  const chosen = new Map<string, ProjectNode>();
  addKnownProjects(projects, listing, chosen);
  for (const assembly of listing.byAssembly) {
    const match = matchAssemblyProject(projects, assembly);
    if (match !== undefined) chosen.set(normalizePath(match.path), match);
  }
  if (chosen.size > 0 || listing.byAssembly.length > 0) return [...chosen.values()];
  return fallbackTestProjects(projects, listing);
}

function addKnownProjects(
  projects: readonly ProjectNode[],
  listing: TestListing,
  chosen: Map<string, ProjectNode>,
): void {
  const known = new Set<string>([
    ...(listing.projects?.values() ?? []),
    ...listing.byAssembly.flatMap((a) => (a.projectFile === undefined ? [] : [a.projectFile])),
  ]);
  for (const project of projects) {
    if ([...known].some((path) => samePath(path, project.path))) {
      chosen.set(normalizePath(project.path), project);
    }
  }
}

function matchAssemblyProject(
  projects: readonly ProjectNode[],
  assembly: TestAssemblyListing,
): ProjectNode | undefined {
  if (assembly.projectFile !== undefined) {
    return projects.find((project) => samePath(project.path, assembly.projectFile ?? ''));
  }
  const enclosing = projects
    .filter((project) => isWithin(assembly.path, directoryOf(project.path)))
    .sort((a, b) => compareEnclosing(a, b, assembly.name));
  if (enclosing[0] !== undefined) return enclosing[0];
  return projects.find(
    (project) =>
      sameFileName(fileStemOf(project.path), assembly.name) ||
      sameFileName(project.name, assembly.name),
  );
}

function compareEnclosing(a: ProjectNode, b: ProjectNode, assemblyName: string): number {
  const depthDiff = directoryOf(b.path).length - directoryOf(a.path).length;
  if (depthDiff !== 0) return depthDiff;
  const aMatch = sameFileName(fileStemOf(a.path), assemblyName) ? 1 : 0;
  const bMatch = sameFileName(fileStemOf(b.path), assemblyName) ? 1 : 0;
  return bMatch - aMatch;
}

function fallbackTestProjects(
  projects: readonly ProjectNode[],
  listing: TestListing,
): readonly ProjectNode[] {
  if (projects.length <= 1) return projects;
  const matched = projects.filter(
    (project) =>
      project.symbols.length > 0 ||
      listing.names.some((name) => name.toLowerCase().startsWith(`${project.name.toLowerCase()}.`)),
  );
  if (matched.length > 0) return matched;
  return projects.length <= MAX_FALLBACK_PROJECTS ? projects : [];
}

/**
 * Index one file. F# lists every module and type flat, each named relative to
 * the file's root namespace or module (`Inner.Deeper`), so a declaration a root
 * encloses is re-rooted under it. C#'s tree already nests.
 */
function indexFile(
  symbols: readonly SymbolNode[],
  file: string,
  index: Map<string, TestLocation>,
): void {
  const roots = symbols.filter((symbol) => !symbols.some((other) => encloses(other, symbol)));
  for (const symbol of symbols) {
    const root = roots.find((candidate) => encloses(candidate, symbol));
    if (root === undefined) {
      indexSymbols([symbol], file, [], index);
      continue;
    }
    const segments = symbol.name.split('.');
    const within = segments.slice(0, -1).map((name) => ({ name, isType: true }));
    const leaf = { ...symbol, name: segments.at(-1) ?? symbol.name };
    indexSymbols([leaf], file, [scopeOf(root), ...within], index);
  }
}

function indexSymbols(
  symbols: readonly SymbolNode[],
  file: string,
  scopes: readonly Scope[],
  index: Map<string, TestLocation>,
): void {
  for (const symbol of symbols) {
    const here = [...scopes, scopeOf(symbol)];
    const location = { file, line: symbol.selectionRange.start.line + 1 };
    for (const name of qualifiedNames(here)) {
      if (!index.has(name)) index.set(name, location);
    }
    indexSymbols(symbol.children, file, here, index);
  }
}

/** `Ns.Outer.Inner.M`, and the runtime's `Ns.Outer+Inner.M` when types nest. */
function qualifiedNames(scopes: readonly Scope[]): string[] {
  const dotted = scopes.map((scope) => scope.name).join('.');
  const nested = scopes
    .map(
      (scope, i) =>
        (i > 0 && scope.isType && scopes[i - 1]?.isType === true ? '+' : '.') + scope.name,
    )
    .join('')
    .slice(1);
  return dotted === nested ? [dotted] : [dotted, nested];
}

function scopeOf(symbol: SymbolNode): Scope {
  return { name: symbol.name, isType: TYPE_KINDS.has(symbol.kind) };
}

/** Whether `outer`'s range contains `inner`'s, and they are different symbols. */
function encloses(outer: SymbolNode, inner: SymbolNode): boolean {
  return (
    outer !== inner &&
    before(outer.range.start, inner.range.start) &&
    before(inner.range.end, outer.range.end)
  );
}

/** `a` is at or before `b`. */
function before(a: LspPosition, b: LspPosition): boolean {
  return a.line < b.line || (a.line === b.line && a.character <= b.character);
}

/** A data-row id's method: `M(a: 1)` is declared as `M`. */
function withoutArguments(name: string): string {
  const open = name.indexOf('(');
  return open < 0 ? name : name.slice(0, open);
}
