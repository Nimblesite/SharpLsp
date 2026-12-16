import { type LanguageClient } from 'vscode-languageclient/node';
import * as log from '../log.js';
import { getErrorMessage } from '../utils.js';
import {
  type NuGetInstalledResponse,
  type NuGetMutationResponse,
  type NuGetSearchResponse,
  type NuGetTarget,
  type NuGetTargetsResponse,
  type NuGetUpdatePreview,
  type NuGetVersionsResponse,
} from './types.js';
import type { App } from '../app.js';

// ── LSP request wrappers ──────────────────────────────────────
//
// Every wrapper returns a discriminated `Result<T, E>` so callers can
// surface errors without try/catch sprinkled at call sites.

export type LspResult<T> = { ok: true; value: T } | { ok: false; error: string };

function ok<T>(value: T): LspResult<T> {
  return { ok: true, value };
}

function fail<T>(error: string): LspResult<T> {
  return { ok: false, error };
}

/**
 * Enumerate install targets. `solutionProjects` is the open solution's project
 * files; the host offers only those (and the props MSBuild imports for them),
 * or walks the whole workspace when it is empty ([NUGET-REQUESTS-TARGET-ENUMERATE]).
 */
export async function fetchTargets(
  app: App,
  lsp: LanguageClient,
  workspaceRoot: string,
  solutionProjects: readonly string[] = [],
): Promise<LspResult<NuGetTargetsResponse>> {
  try {
    log.info(
      app,
      `nuget/lsp: fetchTargets workspace=${workspaceRoot} solutionProjects=${solutionProjects.length.toString()}`,
    );
    const result = await lsp.sendRequest<NuGetTargetsResponse>('sharplsp/nuget/targets', {
      workspaceRoot,
      solutionProjects,
    });
    return ok(result);
  } catch (err: unknown) {
    const msg = getErrorMessage(err);
    log.error(app, `nuget/lsp: fetchTargets failed: ${msg}`);
    return fail(msg);
  }
}

export async function fetchInstalled(
  app: App,
  lsp: LanguageClient,
  target: NuGetTarget,
): Promise<LspResult<NuGetInstalledResponse>> {
  try {
    log.info(app, `nuget/lsp: fetchInstalled target=${target.id}`);
    const result = await lsp.sendRequest<NuGetInstalledResponse>('sharplsp/nuget/installed', {
      target,
      projectPath: target.path,
    });
    return ok(result);
  } catch (err: unknown) {
    return fail(getErrorMessage(err));
  }
}

export async function searchPackages(
  app: App,
  lsp: LanguageClient,
  target: NuGetTarget,
  query: string,
  take = 50,
): Promise<LspResult<NuGetSearchResponse>> {
  try {
    log.info(app, `nuget/lsp: searchPackages target=${target.id} query="${query}"`);
    const result = await lsp.sendRequest<NuGetSearchResponse>('sharplsp/nuget/search', {
      query,
      target,
      projectPath: target.path,
      prerelease: false,
      take,
      skip: 0,
    });
    return ok(result);
  } catch (err: unknown) {
    return fail(getErrorMessage(err));
  }
}

export async function fetchVersions(
  lsp: LanguageClient,
  packageId: string,
): Promise<LspResult<NuGetVersionsResponse>> {
  try {
    const result = await lsp.sendRequest<NuGetVersionsResponse>('sharplsp/nuget/versions', {
      packageId,
    });
    return ok(result);
  } catch (err: unknown) {
    return fail(getErrorMessage(err));
  }
}

export async function fetchUpdatePreview(
  lsp: LanguageClient,
  target: NuGetTarget,
  packageId: string,
  selectedVersion?: string,
): Promise<LspResult<NuGetUpdatePreview>> {
  try {
    const result = await lsp.sendRequest<NuGetUpdatePreview>('sharplsp/nuget/updatePreview', {
      target,
      packageId,
      selectedVersion,
    });
    return ok(result);
  } catch (err: unknown) {
    return fail(getErrorMessage(err));
  }
}

export async function installPackage(
  app: App,
  lsp: LanguageClient,
  target: NuGetTarget,
  packageId: string,
  version: string,
  expectedVersion?: string,
  expectedRequestedVersion?: string,
): Promise<LspResult<NuGetMutationResponse>> {
  try {
    log.info(app, `nuget/lsp: install ${packageId} v${version} into ${target.id}`);
    const result = await lsp.sendRequest<NuGetMutationResponse>('sharplsp/nuget/install', {
      target,
      projectPath: target.path,
      packageId,
      version,
      expectedVersion,
      expectedRequestedVersion,
    });
    return ok(result);
  } catch (err: unknown) {
    return fail(getErrorMessage(err));
  }
}

export async function uninstallPackage(
  app: App,
  lsp: LanguageClient,
  target: NuGetTarget,
  packageId: string,
): Promise<LspResult<NuGetMutationResponse>> {
  try {
    log.info(app, `nuget/lsp: uninstall ${packageId} from ${target.id}`);
    const result = await lsp.sendRequest<NuGetMutationResponse>('sharplsp/nuget/uninstall', {
      target,
      projectPath: target.path,
      packageId,
    });
    return ok(result);
  } catch (err: unknown) {
    return fail(getErrorMessage(err));
  }
}
