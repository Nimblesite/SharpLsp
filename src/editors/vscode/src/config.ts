import { workspace } from 'vscode';
import {
  CONFIG_SECTION,
  CONFIG_SERVER_PATH,
  CONFIG_SERVER_EXTRA_ARGS,
  CONFIG_LOGGING_LEVEL,
  CONFIG_FSI_EXTRA_ARGS,
} from './constants.js';

function section(): ReturnType<typeof workspace.getConfiguration> {
  return workspace.getConfiguration(CONFIG_SECTION);
}

/**
 * User-configured path to the sharplsp binary, or empty string.
 *
 * Implements [DIST-WORKSPACE-TRUST]: this value selects which executable is
 * spawned as the language server, so an untrusted workspace must never be able
 * to supply it. `package.json` already lists `sharplsp.lspPath` under
 * `capabilities.untrustedWorkspaces.restrictedConfigurations`, which makes
 * VS Code ignore workspace-scoped values until trust is granted; this guard is
 * defence-in-depth so the dangerous path is never honoured in an untrusted
 * window even if the declarative restriction is ever lifted.
 */
export function serverPath(): string {
  if (!workspace.isTrusted) return '';
  return section().get<string>(CONFIG_SERVER_PATH) ?? '';
}

/**
 * Extra CLI arguments to pass to the server process.
 *
 * Implements [DIST-WORKSPACE-TRUST]: extra args are applied to whatever server
 * binary runs, so an untrusted workspace must not be able to inject them.
 */
export function serverExtraArgs(): readonly string[] {
  if (!workspace.isTrusted) return [];
  return section().get<string[]>(CONFIG_SERVER_EXTRA_ARGS) ?? [];
}

/** Logging level or mode (`quiet`, `normal`, `verbose`, `trace`, or tracing level) forwarded to the server (#564). */
export function loggingLevel(): string {
  return section().get<string>(CONFIG_LOGGING_LEVEL) ?? 'info';
}

/** Explicitly configured `sharplsp.logging.level` when set by the user or workspace, else `undefined` (#564). */
export function explicitLoggingLevel(): string | undefined {
  const inspected = section().inspect<string>(CONFIG_LOGGING_LEVEL);
  const explicit = [
    inspected?.globalValue,
    inspected?.workspaceValue,
    inspected?.workspaceFolderValue,
  ].some((value) => value !== undefined);
  return explicit ? loggingLevel() : undefined;
}

/**
 * Extra arguments passed to `dotnet fsi` when starting F# Interactive.
 *
 * Implements [DIST-WORKSPACE-TRUST]: these are CLI arguments applied to a
 * spawned process, so — like `serverExtraArgs` — an untrusted workspace must
 * not be able to inject them. `package.json` lists this key under
 * `restrictedConfigurations`; this guard is defence-in-depth.
 */
export function fsiExtraArgs(): readonly string[] {
  if (!workspace.isTrusted) return [];
  return section().get<string[]>(CONFIG_FSI_EXTRA_ARGS) ?? [];
}

/** Whether to show parameter name inlay hints. */
export function inlayHintsParameterNames(): boolean {
  return section().get<boolean>('inlayHints.parameterNames') ?? true;
}

/** Whether to show type inference inlay hints. */
export function inlayHintsTypeInference(): boolean {
  return section().get<boolean>('inlayHints.typeInference') ?? true;
}

/** Whether to show F# pipeline type hints. */
export function inlayHintsPipelineTypes(): boolean {
  return section().get<boolean>('inlayHints.pipelineTypes') ?? true;
}

/** Whether to include prerelease NuGet packages. */
export function nugetIncludePrerelease(): boolean {
  return section().get<boolean>('nuget.includePrerelease') ?? false;
}

/** Whether hot reload on save is enabled. */
export function hotReloadOnSave(): boolean {
  return section().get<boolean>('hotReload.onSave') ?? false;
}

/** Additional template file extensions mapped to C# by source-generator `#line` directives (#619). */
export function templateExtensions(): readonly string[] {
  return section().get<string[]>('templates.extensions') ?? [];
}

/** The `[verify]` TOML key of each shared `sharplsp.verify.*` setting ([VERIFY-GENERIC-SETTINGS]). */
const VERIFY_SETTINGS = [
  ['verifiers', 'verifiers'],
  ['verifyOnSave', 'verify_on_save'],
  ['timeoutSecs', 'timeout_secs'],
  ['generateTestsOnVerify', 'generate_tests_on_verify'],
] as const;

/**
 * The `[verify]` layer the user set explicitly, keyed as `sharplsp.toml` keys it.
 * Unset settings are left out so they never shadow the workspace's `sharplsp.toml`;
 * `paths` is a generic map of tool name -> executable path and is ignored in
 * untrusted workspaces ([VERIFY-GENERIC-SETTINGS], [VERIFY-INVARIANTS-SAFETY]).
 */
export function verifySettings(): Record<string, unknown> {
  const verify = workspace.getConfiguration(`${CONFIG_SECTION}.verify`);
  const explicit = (key: string): boolean => {
    const set = verify.inspect(key);
    return [set?.globalValue, set?.workspaceValue, set?.workspaceFolderValue].some(
      (value) => value !== undefined,
    );
  };
  const shared = Object.fromEntries(
    VERIFY_SETTINGS.filter(([setting]) => explicit(setting)).map(([setting, toml]) => [
      toml,
      verify.get(setting),
    ]),
  );
  const paths = explicit('paths') && workspace.isTrusted ? readVerifyPaths(verify) : {};
  return { ...shared, ...(Object.keys(paths).length > 0 ? { paths } : {}) };
}

function readVerifyPaths(
  verify: ReturnType<typeof workspace.getConfiguration>,
): Record<string, string> {
  const raw = verify.get<Record<string, unknown>>('paths');
  if (raw === undefined || typeof raw !== 'object') return {};
  return Object.fromEntries(
    Object.entries(raw).filter(
      (entry): entry is [string, string] =>
        entry[0].trim() !== '' && typeof entry[1] === 'string' && entry[1].trim() !== '',
    ),
  );
}
