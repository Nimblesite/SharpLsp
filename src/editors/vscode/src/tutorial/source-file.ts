// Implements [TUTORIAL-OPEN-FILE]: the file the tutorial opens is one the server has loaded,
// so hover, completion and navigation answer in it.
import * as vscode from 'vscode';
import { directoryOf, fileUri, hasExtension, normalizePath } from '../paths.js';
import { type FileSymbol, loadProjectSymbols, type ProjectNode } from '../state.js';
import { type LanguageKind, projectExtension, sourceExtension } from './steps.js';
import type { App } from '../app.js';

const OPEN_FILE_EXCLUDE = '**/{bin,obj,node_modules,.git}/**';

/** Where the tutorial finds a file: in the loaded solution, or a workspace project when none is loaded. */
export type SourceFile =
  | { readonly kind: 'found'; readonly uri: vscode.Uri }
  | { readonly kind: 'none'; readonly where: 'solution' | 'workspace' };

function firstDeclaredFile(
  files: readonly FileSymbol[],
  extension: string,
): FileSymbol | undefined {
  return files.find((entry) => entry.symbols.length > 0 && hasExtension(entry.file, extension));
}

function cachedProjectFiles(app: App, project: ProjectNode): readonly FileSymbol[] {
  if (project.symbols.length > 0) return project.symbols;
  const entry = app.projectSymbols.peek().get(normalizePath(project.path));
  return entry?.kind === 'loaded' ? entry.symbols : [];
}

async function firstSourceInDir(
  directory: vscode.Uri,
  extension: string,
): Promise<vscode.Uri | undefined> {
  const sources = new vscode.RelativePattern(directory, `**/*${extension}`);
  const [uri] = await vscode.workspace.findFiles(sources, OPEN_FILE_EXCLUDE, 1);
  return uri;
}

async function loadProjectSource(
  app: App,
  project: ProjectNode,
  extension: string,
): Promise<vscode.Uri | undefined> {
  await loadProjectSymbols(app, project.path);
  const hit = firstDeclaredFile(cachedProjectFiles(app, project), extension);
  if (hit !== undefined) return fileUri(hit.file);
  return await firstSourceInDir(fileUri(directoryOf(project.path)), extension);
}

/** The loaded solution's first `language` file that declares something (supports lazy explorer symbols). */
async function solutionFile(app: App, language: LanguageKind): Promise<SourceFile | undefined> {
  const symbols = app.symbolsState.value;
  if (symbols.kind !== 'loaded') return undefined;
  const extension = sourceExtension(language);
  const matching = symbols.response.projects.filter((project) =>
    hasExtension(project.path, projectExtension(language)),
  );
  for (const project of matching) {
    const hit = firstDeclaredFile(cachedProjectFiles(app, project), extension);
    if (hit !== undefined) return { kind: 'found', uri: fileUri(hit.file) };
  }
  for (const project of matching) {
    const uri = await loadProjectSource(app, project, extension);
    if (uri !== undefined) return { kind: 'found', uri };
  }
  return { kind: 'none', where: 'solution' };
}

/** The first `language` file under a `language` project's directory: one the server can load. */
async function workspaceFile(language: LanguageKind): Promise<SourceFile> {
  const glob = `**/*${projectExtension(language)}`;
  const projects = await vscode.workspace.findFiles(glob, OPEN_FILE_EXCLUDE);
  for (const project of projects.sort((a, b) => a.fsPath.localeCompare(b.fsPath))) {
    const uri = await firstSourceInDir(
      vscode.Uri.joinPath(project, '..'),
      sourceExtension(language),
    );
    if (uri !== undefined) return { kind: 'found', uri };
  }
  return { kind: 'none', where: 'workspace' };
}

/** The `language` file `sharplsp.tutorial.openFile` opens. */
export async function tutorialSourceFile(app: App, language: LanguageKind): Promise<SourceFile> {
  return (await solutionFile(app, language)) ?? (await workspaceFile(language));
}
