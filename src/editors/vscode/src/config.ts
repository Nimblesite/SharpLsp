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

/** The `[verify]` TOML key of each `sharplsp.verify.*` setting ([VERIFY-CONFIG]). */
const VERIFY_SETTINGS = [
  ['verifiers', 'verifiers'],
  ['verifyOnSave', 'verify_on_save'],
  ['timeoutSecs', 'timeout_secs'],
  ['defaultFuel', 'default_fuel'],
  ['generateTestsOnVerify', 'generate_tests_on_verify'],
] as const;

/** Every `sharplsp.verify.paths.*` tool, trust-restricted in `package.json` ([VERIFY-INVARIANTS-SAFETY]). */
const VERIFY_TOOLS = ['muro', 'lean', 'lake', 'leantesting', 'leancil', 'sizzle'] as const;

/**
 * The `[verify]` layer the user set explicitly, keyed as `sharplsp.toml` keys it.
 * Unset settings are left out so they never shadow the workspace's `sharplsp.toml`;
 * values come from `get`, which already drops a restricted path an untrusted
 * workspace tried to set. Implements [VERIFY-CONFIG].
 */
export function verifySettings(): Record<string, unknown> {
  const verify = workspace.getConfiguration(`${CONFIG_SECTION}.verify`);
  const explicit = (key: string): boolean => {
    const set = verify.inspect(key);
    return [set?.globalValue, set?.workspaceValue, set?.workspaceFolderValue].some(
      (value) => value !== undefined,
    );
  };
  const layer = (keys: readonly (readonly [string, string])[]): Record<string, unknown> =>
    Object.fromEntries(
      keys
        .filter(([setting]) => explicit(setting))
        .map(([setting, toml]) => [toml, verify.get(setting)]),
    );
  const paths = layer(VERIFY_TOOLS.map((tool) => [`paths.${tool}`, tool] as const));
  return { ...layer(VERIFY_SETTINGS), ...(Object.keys(paths).length > 0 ? { paths } : {}) };
}
