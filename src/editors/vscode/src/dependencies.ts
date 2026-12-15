import * as fs from 'node:fs';
import { extensionOf, fileNameOf } from './paths';
import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { XMLValidator } from 'fast-xml-parser';
import * as log from './log.js';
import { getErrorMessage } from './utils.js';
import { TypedXmlParser } from './xml-parse.js';
import type { App } from './app.js';

const execFileAsync = promisify(execFile);

// Note: removeNuGetPackage still uses direct CLI here because it's called
// from the solution explorer context menu where the LSP client may not
// be readily available. The NuGet browser panel uses LSP exclusively
// via sharplsp/nuget/* custom requests.

function xmlParser(): TypedXmlParser<XmlDocument> {
  return new TypedXmlParser<XmlDocument>({
    ignoreAttributes: false,
    attributeNamePrefix: '@_',
    isArray: (tagName) => tagName === 'PackageReference' || tagName === 'ProjectReference',
  });
}

// ── Types ────────────────────────────────────────────────────────

export interface NuGetPackage {
  readonly name: string;
  readonly version: string;
}

export interface ProjectReference {
  readonly name: string;
  readonly includePath: string;
}

export interface ProjectDependencies {
  readonly nugetPackages: NuGetPackage[];
  readonly projectReferences: ProjectReference[];
}

/** Shape emitted by fast-xml-parser for a PackageReference/ProjectReference element. */
interface XmlRefElement {
  readonly '@_Include'?: string;
  readonly '@_Version'?: string;
}

/** Shape emitted by fast-xml-parser for an ItemGroup element. */
interface XmlItemGroup {
  readonly PackageReference?: XmlRefElement[];
  readonly ProjectReference?: XmlRefElement[];
}

/** Shape emitted by fast-xml-parser for a Project element. */
interface XmlProject {
  readonly ItemGroup?: XmlItemGroup | XmlItemGroup[];
}

/** Top-level shape emitted by fast-xml-parser for a .csproj/.fsproj. */
interface XmlDocument {
  readonly Project?: XmlProject;
}

// ── Parsing ──────────────────────────────────────────────────────

/** Parse NuGet packages and project references from a .csproj/.fsproj. */
export function parseProjectDependencies(app: App, projectPath: string): ProjectDependencies {
  try {
    const content = fs.readFileSync(projectPath, 'utf-8');
    return parseProjectXml(content);
  } catch (err: unknown) {
    const msg = getErrorMessage(err);
    log.traceInfo(app, `Failed to parse deps for ${projectPath}: ${msg}`);
    return { nugetPackages: [], projectReferences: [] };
  }
}

/** Parse project XML content into dependencies. Exported for testing. */
export function parseProjectXml(content: string): ProjectDependencies {
  if (XMLValidator.validate(content) !== true) {
    return emptyProjectDependencies();
  }
  try {
    const doc = xmlParser().parse(content);
    const itemGroups = collectItemGroups(doc);
    return {
      nugetPackages: extractPackageReferences(itemGroups),
      projectReferences: extractProjectReferences(itemGroups),
    };
  } catch {
    return emptyProjectDependencies();
  }
}

function emptyProjectDependencies(): ProjectDependencies {
  return { nugetPackages: [], projectReferences: [] };
}

function collectItemGroups(doc: XmlDocument): XmlItemGroup[] {
  const project = doc.Project;
  if (project === undefined) return [];
  const groups = project.ItemGroup;
  if (groups === undefined) return [];
  return Array.isArray(groups) ? groups : [groups];
}

function extractPackageReferences(itemGroups: XmlItemGroup[]): NuGetPackage[] {
  const packages: NuGetPackage[] = [];
  for (const group of itemGroups) {
    const refs = group.PackageReference;
    if (refs === undefined) continue;
    for (const ref of refs) {
      const name = ref['@_Include'];
      if (name === undefined) continue;
      const version = ref['@_Version'] ?? '';
      packages.push({ name, version });
    }
  }
  return packages.sort((a, b) => a.name.localeCompare(b.name));
}

function extractProjectReferences(itemGroups: XmlItemGroup[]): ProjectReference[] {
  const refs: ProjectReference[] = [];
  for (const group of itemGroups) {
    const projRefs = group.ProjectReference;
    if (projRefs === undefined) continue;
    for (const ref of projRefs) {
      const includePath = ref['@_Include'];
      if (includePath === undefined) continue;
      const name = fileNameOf(includePath, extensionOf(includePath));
      refs.push({ name, includePath });
    }
  }
  return refs.sort((a, b) => a.name.localeCompare(b.name));
}

// ── Removal ──────────────────────────────────────────────────────

const DOTNET_CLI_TIMEOUT_MS = 60_000;

/** Run a bounded `dotnet` CLI mutation, returning `undefined` on success or an error message. */
async function runDotnetMutation(
  app: App,
  action: string,
  args: readonly string[],
): Promise<string | undefined> {
  try {
    log.info(app, action);
    await execFileAsync('dotnet', [...args], {
      timeout: DOTNET_CLI_TIMEOUT_MS,
      windowsHide: true,
    });
    return undefined;
  } catch (err: unknown) {
    const msg = getErrorMessage(err);
    log.info(app, `Failed (${action}): ${msg}`);
    return msg;
  }
}

/** Remove a NuGet package from a project via `dotnet package remove`. */
export async function removeNuGetPackage(
  app: App,
  projectPath: string,
  packageName: string,
): Promise<string | undefined> {
  // Use `dotnet package remove <name> --project <path>` (the .NET 10 verb-noun
  // form). The older `dotnet remove <path> package <name>` form silently ignores the
  // positional project and resolves against the *current working directory*
  // instead — which, for the extension host, is the workspace root, not the
  // project's folder — so every removal failed with "Could not find any project".
  return await runDotnetMutation(app, `Removing NuGet package ${packageName} from ${projectPath}`, [
    'package',
    'remove',
    packageName,
    '--project',
    projectPath,
  ]);
}

/** Add a project reference to a project via `dotnet add`. */
export async function addProjectReference(
  app: App,
  projectPath: string,
  referencePath: string,
): Promise<string | undefined> {
  return await runDotnetMutation(
    app,
    `Adding project reference ${referencePath} to ${projectPath}`,
    ['add', projectPath, 'reference', referencePath],
  );
}

/** Remove a project reference from a project via `dotnet remove`. */
export async function removeProjectReference(
  app: App,
  projectPath: string,
  referencePath: string,
): Promise<string | undefined> {
  return await runDotnetMutation(
    app,
    `Removing project reference ${referencePath} from ${projectPath}`,
    ['remove', projectPath, 'reference', referencePath],
  );
}
