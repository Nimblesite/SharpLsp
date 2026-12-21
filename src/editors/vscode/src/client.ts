import { joinPath, samePath } from './paths';
import * as fs from 'node:fs';
import {
  type Disposable,
  type ExtensionContext,
  Hover,
  MarkdownString,
  type Memento,
  window,
  workspace,
} from 'vscode';
import {
  CloseAction,
  ErrorAction,
  type CloseHandlerResult,
  type ErrorHandlerResult,
  type DynamicFeature,
  type Executable,
  ExecuteCommandRequest,
  LanguageClient,
  type LanguageClientOptions,
  type Message,
  type Middleware,
  type ServerOptions,
  TransportKind,
  State,
  RevealOutputChannelOn,
  type StaticFeature,
} from 'vscode-languageclient/node';
import {
  CONFIG_LOGGING_LEVEL,
  CONFIG_SECTION,
  EXTENSION_ID,
  EXTENSION_NAME,
  SERVER_BINARY,
  SERVER_BINARY_WIN,
} from './constants.js';

import { getErrorMessage } from './utils.js';
import * as config from './config.js';
import * as log from './log.js';
import { createOpenSync, type OpenSync } from './open-sync.js';
import { createRazorHtml, RAZOR_LANGUAGES, serverProjection } from './razor-html.js';
import { createAnsiStrippingChannel } from './output-filter.js';
import { serverStdioOptions } from './server-stderr.js';
import { createCodeActionFailureMiddleware } from './code-action-failures.js';
import { detectRuntimePlatform } from './platform.js';
import {
  loadingHoverMessage,
  type LoadProgressNotification,
  parseLoadProgressNotification,
} from './load-progress.js';
import {
  buildInitializationOptions,
  resolveInitialSolutionPath,
  trustGrantSettings,
} from './solution-load.js';
import * as state from './state.js';
import { wireBuildDiscovery } from './test-builds.js';
import { type SharpLspStatusBar, ServerState } from './status.js';
import { dotnetHostEnvironment } from './dotnetRuntime.js';
import { observeResponses } from './tutorial/detect.js';
import type { App } from './app.js';

/**
 * The language client, without the stock `workspace/executeCommand` feature.
 *
 * The server advertises the profiler's protocol commands in
 * `executeCommandProvider` ([PROFILER-SHARED-LIBRARY-HOST]), and the profiler UI
 * calls them over `workspace/executeCommand` itself
 * ([PROFILER-SHARED-LIBRARY-VSCODE]). The stock feature would also register
 * each advertised command as a VS Code command: one no menu reaches, that a
 * second client collides with, and that nothing calls. Every SharpLsp editor
 * command is contributed and registered by the extension instead.
 */
export class SharpLspClient extends LanguageClient {
  public override registerFeature(feature: StaticFeature | DynamicFeature<unknown>): void {
    if (
      'registrationType' in feature &&
      feature.registrationType.method === ExecuteCommandRequest.method
    ) {
      return;
    }
    super.registerFeature(feature);
  }
}

/** One kind of document the client syncs: by language, or by path whatever the language. */
interface DocumentFilter {
  readonly scheme: string;
  readonly language?: string;
  readonly pattern?: string;
}

/**
 * The documents the client syncs to the server, and holds requests about. A Razor
 * file is only ever a file: one no project lists has no semantics ([RAZOR-EDITORS]).
 */
export const DOCUMENT_SELECTOR: readonly DocumentFilter[] = [
  { scheme: 'file', language: 'csharp' },
  { scheme: 'file', language: 'fsharp' },
  { scheme: 'untitled', language: 'csharp' },
  { scheme: 'untitled', language: 'fsharp' },
  ...RAZOR_LANGUAGES.map((language) => ({ scheme: 'file', language })),
  // Project and props files, whatever language they open as: the host owns their
  // vulnerable-package diagnostics and update fixes ([PKG-VULN-DIAG], #578).
  { scheme: 'file', pattern: '**/*.{csproj,fsproj,props}' },
];

/** Build the LSP document selector including any configured `#line`-mapped template extensions (#619). */
export function documentSelectorFor(
  templateExtensions: readonly string[],
): readonly DocumentFilter[] {
  const seen = new Set<string>();
  const extra = templateExtensions
    .map((raw) => raw.trim().replace(/^\.+/, '').toLowerCase())
    .filter((ext) => ext.length > 0 && !seen.has(ext) && (seen.add(ext), true))
    .map((ext) => ({ scheme: 'file', pattern: `**/*.${ext}` }));
  return [...DOCUMENT_SELECTOR, ...extra];
}

export interface DeploymentPaths {
  readonly serverPath?: string;
  readonly csharpSidecarPath?: string;
  readonly fsharpSidecarPath?: string;
}

/** Create, start, and return a new `LanguageClient`. */
export async function start(
  app: App,
  context: ExtensionContext,
  statusBar: SharpLspStatusBar,
  deploymentPaths: DeploymentPaths = {},
  dotnetPath?: string,
): Promise<LanguageClient | undefined> {
  const serverPath = deploymentPaths.serverPath ?? resolveServerPath(context);
  if (serverPath === undefined) {
    const msg =
      'SharpLsp binary not found. Install via `cargo install sharplsp` or set `sharplsp.lspPath`.';
    log.info(app, msg);
    window.showErrorMessage(msg);
    statusBar.setState(ServerState.Error);
    return undefined;
  }

  log.info(app, `Server binary: ${serverPath}`);

  const run: Executable = {
    command: serverPath,
    args: [...config.serverExtraArgs()],
    transport: TransportKind.stdio,
    options: {
      env: {
        ...process.env,
        RUST_LOG: config.loggingLevel(),
        ...sidecarEnv(deploymentPaths, dotnetPath),
      },
    },
  };

  const serverOptions: ServerOptions = { run, debug: run };
  const templateExts = config.templateExtensions();
  const documentSelector = [...documentSelectorFor(templateExts)];
  const openSync = createOpenSync(documentSelector, app.openDocumentSync);
  // The middleware is built before the client it forwards for, and asks it for
  // projections only once requests flow through it. [RAZOR-FEATURES-HTML]
  const razorHtml = createRazorHtml(serverProjection(app, () => client));

  const memory: Memento | undefined = context.workspaceState;
  const initializationOptions = (): Record<string, unknown> => {
    const activeUri = window.activeTextEditor?.document.uri;
    const activeFile = activeUri?.scheme === 'file' ? activeUri.fsPath : undefined;
    return buildInitializationOptions(
      templateExts,
      app.solutionPath.peek() ?? resolveInitialSolutionPath(memory),
      config.verifySettings(),
      workspace.isTrusted,
      config.explicitLoggingLevel(),
      activeFile,
    );
  };

  const clientOptions: LanguageClientOptions = {
    documentSelector,
    diagnosticPullOptions: { onChange: true, onSave: true, onFocus: true },
    // The Solution Explorer's picker settles a root holding several solutions,
    // so the server shows no error for one
    // ([SHARPLSP-ARCHITECTURE-PROJECTS-SOLUTION-PATH]).
    initializationOptions,
    // Never auto-reveal / steal focus to the Output panel when the server logs an
    // error. vscode-languageclient defaults this to RevealOutputChannelOn.Error,
    // which yanks the user's focus on every server-side diagnostic — intrusive UX,
    // and in the e2e suite it stole window.activeTextEditor mid-test (folding /
    // scaffolding / copy-name focus-race flakiness). Users open logs explicitly
    // via the Show Output / Show Trace commands.
    revealOutputChannelOn: RevealOutputChannelOn.Never,
    // Strip ANSI escape codes from the server's raw stderr before it reaches
    // the user-facing Output panel (issue #78). The host gates ANSI on whether
    // stderr is a TTY, but this is defence-in-depth against any leaked codes.
    outputChannel: createAnsiStrippingChannel(log.output(app)),
    // The host writes every tracing level to stderr (stdout is the protocol),
    // and the client's default handler tags each stderr line `error`. Read the
    // level off the line instead, so the channel's level column means
    // something ([DIST-CLEAN-OUTPUT]).
    stdioOptions: serverStdioOptions(),
    traceOutputChannel: log.trace(app),
    errorHandler: makeErrorHandler(app, statusBar),
    // After every (re)start a request waits for its document's didOpen, so it
    // never reaches a fresh server ahead of the document it is about. Razor
    // markup adds the HTML service's completion and hover answers. The tutorial
    // watches the answers that come back ([TUTORIAL-DETECT-LSP]).
    middleware: {
      ...openSync.middleware,
      ...razorHtml.middleware,
      provideHover: withLoadingHover(app, razorHtml.middleware.provideHover),
      // A failed code action must tell the user it failed, exactly once.
      // [REFACTOR-NEVER-SILENT]
      ...createCodeActionFailureMiddleware(app),
      sendRequest: observeResponses(app, openSync.middleware.sendRequest),
    },
  };

  const client = new SharpLspClient(EXTENSION_ID, EXTENSION_NAME, serverOptions, clientOptions);

  wireClientState(app, client, statusBar, openSync, context);
  const buildDiscovery = wireBuildDiscovery(app, client);
  const loadProgressSub = wireLoadProgressNotifications(app, client);
  const trustSub = workspace.onDidGrantWorkspaceTrust(() => {
    void client.sendNotification('workspace/didChangeConfiguration', {
      settings: trustGrantSettings(initializationOptions()),
    });
  });
  const loggingSub = workspace.onDidChangeConfiguration((event) => {
    if (!event.affectsConfiguration(`${CONFIG_SECTION}.${CONFIG_LOGGING_LEVEL}`)) return;
    void client.sendNotification('workspace/didChangeConfiguration', {
      settings: { sharplsp: initializationOptions().sharplsp ?? {} },
    });
  });

  statusBar.setState(ServerState.Starting);
  try {
    await client.start();
  } catch (error: unknown) {
    buildDiscovery.dispose();
    loadProgressSub.dispose();
    trustSub.dispose();
    loggingSub.dispose();
    // A server that never started serves no projections. [RAZOR-FEATURES-HTML]
    razorHtml.provider.dispose();
    throw error;
  }
  context.subscriptions.push(
    buildDiscovery,
    loadProgressSub,
    trustSub,
    loggingSub,
    razorHtml.provider,
  );
  return client;
}

/** Prompt non-blocking hover notice while the document's language sidecar is loading ([PERF-PROGRESSIVE-LOAD]). */
function withLoadingHover(
  app: App,
  inner: Middleware['provideHover'],
): NonNullable<Middleware['provideHover']> {
  return async (document, position, token, next) => {
    if (document.lineAt(position.line).text.trim().length > 0) {
      const notice = loadingHoverMessage(
        app.loadPhase.peek(),
        app.loadProgress.peek(),
        document.languageId,
        app.pendingLoadLanguages.peek(),
      );
      if (notice !== undefined) {
        return new Hover(new MarkdownString(notice));
      }
    }
    return inner !== undefined
      ? await inner(document, position, token, next)
      : await next(document, position, token);
  };
}

/** Subscribe to host `sharplsp/loadProgress` notifications ([PERF-PROGRESSIVE-LOAD]). */
function wireLoadProgressNotifications(app: App, client: LanguageClient): Disposable {
  return client.onNotification('sharplsp/loadProgress', (raw: unknown) => {
    const event = parseLoadProgressNotification(raw);
    if (event === undefined) return;
    state.recordLoadProgress(app, event);
    if (shouldRefreshAfterLoad(app, event)) {
      void state.refresh(app);
    }
  });
}

function shouldRefreshAfterLoad(app: App, event: LoadProgressNotification): boolean {
  if (event.language !== 'fsharp' || event.phase !== 'ready') return false;
  const active = app.solutionPath.value;
  return (
    active !== undefined &&
    (event.solutionPath.length === 0 || samePath(active, event.solutionPath))
  );
}

function sidecarEnv(deploymentPaths: DeploymentPaths, dotnetPath?: string): Record<string, string> {
  const env: Record<string, string> = {};
  if (deploymentPaths.csharpSidecarPath !== undefined) {
    env.SHARPLSP_CSHARP_SIDECAR_PATH = deploymentPaths.csharpSidecarPath;
  }
  if (deploymentPaths.fsharpSidecarPath !== undefined) {
    env.SHARPLSP_FSHARP_SIDECAR_PATH = deploymentPaths.fsharpSidecarPath;
  }
  if (dotnetPath !== undefined && dotnetPath !== '') {
    Object.assign(env, dotnetHostEnvironment(dotnetPath));
  }
  return env;
}

/** Wire client state changes to the status bar indicator and the request hold. */
function wireClientState(
  app: App,
  client: LanguageClient,
  statusBar: SharpLspStatusBar,
  openSync: OpenSync,
  context: ExtensionContext,
): void {
  const listener = client.onDidChangeState((event) => {
    openSync.observe(event.newState);
    app.serverRunning.value = event.newState === State.Running;
    switch (event.newState) {
      case State.Starting:
        statusBar.setState(ServerState.Starting);
        break;
      case State.Running:
        statusBar.setState(ServerState.Running);
        log.info(app, 'Server is running.');
        break;
      case State.Stopped:
        state.clearLoadProgress(app);
        statusBar.setState(ServerState.Stopped);
        log.info(app, 'Server stopped.');
        break;
      // vscode-languageclient 10 added this state: the server never reached
      // Running because `start()` itself failed. Reporting it as Stopped would
      // render a failure as the clean shutdown the user asked for, and leave
      // the one indicator they have showing a dimmed circle. Error is the state
      // whose tooltip offers the click-to-restart that recovers it.
      case State.StartFailed:
        state.clearLoadProgress(app);
        statusBar.setState(ServerState.Error);
        log.error(app, 'Server failed to start.');
        break;
    }
  });
  context.subscriptions.push(listener);
}

/**
 * Custom error handler that restarts sharplsp with exponential backoff.
 *
 * The default vscode-languageclient handler shows an error notification
 * on every unexpected close, including the transient kills that happen
 * when VS Code restarts the extension host or when a dev workflow
 * replaces the binary on disk. This handler:
 *
 *   - Suppresses the modal error dialog on close (uses `handled: true`)
 *   - Allows up to MAX_RESTARTS automatic restarts
 *   - After MAX_RESTARTS, stops and shows one actionable message
 *   - Never lets a connection ERROR end the session while restarts remain,
 *     because `ErrorAction.Shutdown` is the one decision `closed()` can never
 *     recover from
 */
function makeErrorHandler(
  app: App,
  statusBar: SharpLspStatusBar,
): {
  error(error: Error, message: Message | undefined, count: number | undefined): ErrorHandlerResult;
  closed(): CloseHandlerResult;
} {
  const MAX_RESTARTS = 5;
  // Two crashes further apart than this are unrelated, not a loop. Without it
  // the budget is a lifetime allowance: a server that dies once every couple of
  // hours exhausts it in a working day and then never restarts again.
  const CRASH_WINDOW_MS = 3 * 60 * 1_000;
  let restartCount = 0;
  let lastClosedAt = 0;

  return {
    error(
      _error: Error,
      _message: Message | undefined,
      count: number | undefined,
    ): ErrorHandlerResult {
      if ((count ?? 0) <= 3) {
        return { action: ErrorAction.Continue };
      }
      // `Shutdown` stops the client outright, and a stopped client never calls
      // `closed()` — so escalating here would forfeit every restart below. A
      // dead transport closes on its own; recovery belongs to `closed()`.
      if (restartCount < MAX_RESTARTS) {
        return { action: ErrorAction.Continue };
      }
      return { action: ErrorAction.Shutdown };
    },

    closed(): CloseHandlerResult {
      const now = Date.now();
      if (now - lastClosedAt > CRASH_WINDOW_MS) {
        restartCount = 0;
      }
      lastClosedAt = now;
      restartCount += 1;
      if (restartCount <= MAX_RESTARTS) {
        log.info(
          app,
          `sharplsp closed unexpectedly (restart ${String(restartCount)}/${String(MAX_RESTARTS)})`,
        );
        return { action: CloseAction.Restart, handled: true };
      }
      log.error(app, `sharplsp closed ${String(MAX_RESTARTS)} times — giving up`);
      statusBar.setState(ServerState.Error);
      void window
        .showErrorMessage(
          'SharpLsp: language server failed to start after multiple attempts. Check the SharpLsp output channel for details.',
          'Show Output',
        )
        .then((choice) => {
          if (choice === 'Show Output') {
            log.output(app).show();
          }
        });
      restartCount = 0;
      return { action: CloseAction.DoNotRestart, handled: true };
    },
  };
}

/**
 * Resolve the sharplsp binary path.
 *
 * Priority:
 *   1. User-configured `sharplsp.lspPath`
 *   2. `SHARPLSP_EXECUTABLE_PATH` for test and development runs
 *   3. Bundled binary in `<extension>/bin/<platform>/`
 *   4. Bundled binary in `<extension>/bin/`
 *   5. Binary name on `$PATH` (client resolves via shell)
 */
function resolveServerPath(context: ExtensionContext): string | undefined {
  const configured = expandPath(config.serverPath());
  if (configured !== '' && fs.existsSync(configured)) {
    return configured;
  }

  const envPath = process.env.SHARPLSP_EXECUTABLE_PATH;
  if (envPath !== undefined && envPath !== '' && fs.existsSync(envPath)) {
    return envPath;
  }

  const binaryName = process.platform === 'win32' ? SERVER_BINARY_WIN : SERVER_BINARY;
  const platform = detectRuntimePlatform();

  const bundled = joinPath(context.extensionPath, 'bin', platform, binaryName);
  if (fs.existsSync(bundled)) {
    return bundled;
  }

  const bundledBinary = joinPath(context.extensionPath, 'bin', binaryName);
  if (fs.existsSync(bundledBinary)) {
    return bundledBinary;
  }

  // Dev fallback: look for a Cargo debug build three levels above the extension dir.
  // Extension lives at <repo>/src/editors/vscode, so ../../../target/debug/<binary> is the repo build.
  const devBuild = joinPath(context.extensionPath, '..', '..', '..', 'target', 'debug', binaryName);
  if (fs.existsSync(devBuild)) {
    return devBuild;
  }

  // Fall back to PATH — the language client resolves the command via the shell.
  return binaryName;
}

/** Expand ${workspaceFolder} in a user-configured path. */
function expandPath(raw: string): string {
  if (!raw.includes('${workspaceFolder}')) return raw;
  const folder = workspace.workspaceFolders?.[0]?.uri.fsPath ?? '';
  return raw.replace('${workspaceFolder}', folder);
}

/** How long a graceful `shutdown` may take before the restart respawns anyway. */
const RESTART_STOP_TIMEOUT_MS = 10_000;

/**
 * Restart the server on the user's behalf. Implements [DIST-FAILURE-UX] rule 6.
 *
 * `LanguageClient.restart()` is `stop()` then `start()`, and the library's
 * `stop()` gives `shutdown` two seconds before it throws WITHOUT starting
 * anything - which turns the recovery command into a way to kill the client.
 * A hung server is the very reason a user reaches for Restart, so the stop
 * gets a real budget and the start happens whether or not the old process
 * bowed out in time.
 */
export async function restart(app: App, lspClient: LanguageClient): Promise<void> {
  try {
    await lspClient.stop(RESTART_STOP_TIMEOUT_MS);
  } catch (err: unknown) {
    log.warn(app, `Graceful stop failed; starting a fresh server anyway: ${getErrorMessage(err)}`);
  }
  await lspClient.start();
}
