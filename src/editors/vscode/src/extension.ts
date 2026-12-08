/** Implements [SE-COMMANDS], [SE-ACTIONS], [SE-SOLUTION], and [SE-NAVIGATION]. */
import type * as vscode from 'vscode';
import { type ExtensionContext, commands, window, workspace } from 'vscode';
import { type LanguageClient } from 'vscode-languageclient/node';
import { getErrorMessage } from './utils.js';
import {
  CMD_RESTART_SERVER,
  CMD_RETRY_DOTNET_ACQUISITION,
  CMD_SHOW_OUTPUT,
  CMD_SHOW_TRACE,
  CMD_SELECT_SOLUTION,
  CMD_REFRESH_EXPLORER,
  CMD_SORT_NATURAL,
  CMD_SORT_ALPHABETICAL,
  CMD_SORT_ACCESSIBILITY,
  CMD_OPEN_SOLUTION,
  VIEW_SOLUTION_EXPLORER,
} from './constants.js';
import { acquireDotnet10Sdk, showAcquireFailureNotification } from './dotnetRuntime.js';
import { verifyDeployment } from './deployment.js';
import * as activationState from './activation-state.js';
import * as client from './client.js';
import { wireActiveEditorReveal, wireFsProjectContext } from './explorer-state.js';
import { type Signal } from './signals.js';
import * as sharedState from './state.js';
import { registerEditorNavigation } from './editor-navigation.js';
import { registerExplorerCommands } from './explorer-commands.js';
import { type SolutionLoaderDeps, solutionLoader } from './solution-load.js';
import { wireLoadProgressBar } from './load-progress.js';
import * as log from './log.js';
import { registerProfiler, type SharpLspProfiler } from './profiler-host.js';
import { SharpLspStatusBar, ServerState } from './status.js';
import { registerNamespaceLayout } from './tree-namespaces.js';
import { registerBuildCommands } from './build.js';
import { registerNuGetCommands } from './nuget.js';
import { SolutionExplorerProvider } from './tree.js';
import { type ExplorerNode } from './tree-nodes.js';
import { registerScaffoldingCommands } from './scaffolding.js';
import { registerFsiCommands } from './fsi.js';
import { hotReloadRunning } from './hot-reload-state.js';
import { registerHotReloadCommands } from './hot-reload.js';
import { registerDebugAdapter } from './debug.js';
import { registerTestExplorer, SharpLspTestController } from './testing.js';
import { registerTestStatusLens } from './test-lens.js';
import {
  registerTargetFramework,
  type TargetFrameworkStatus,
  type TargetFrameworkUi,
} from './target-framework.js';
import { initProjectDepsStore } from './project-deps-store.js';
import { registerTutorial, type TutorialApi } from './tutorial/register.js';

/** Public API exported from activate() for tests and other extensions. */
export interface SharpLspExtensionApi {
  readonly explorerProvider: SolutionExplorerProvider;
  /** The shared profiler UI ([PROFILER-SHARED-LIBRARY-VSCODE]); its store is the test seam. */
  readonly profiler: SharpLspProfiler | undefined;
  /** Get the active LSP client, if started. Used by tests. */
  readonly getLspClient: () => LanguageClient | undefined;
  /** The Test Explorer controller. Exposed so tests can drive/observe discovery. */
  readonly testController: SharpLspTestController;
  /**
   * Where the workbench writes this extension's log channels (`<name>.log`).
   * Exposed so tests can read the SharpLsp channel back ([DIST-CLEAN-OUTPUT]).
   */
  readonly logUri: vscode.Uri;
  /** The focused project's active target framework, as the status bar shows it. [NETFX-CONTEXT] */
  readonly targetFrameworkStatus?: TargetFrameworkStatus;
  /** The interactive tutorial's progress and panel ([TUTORIAL-TESTING]). */
  readonly tutorial?: TutorialApi;
  /** The live SharpLsp status bar item ([SE-LOADING-FEEDBACK]). */
  readonly statusBar?: SharpLspStatusBar;
  /** The live centralized load-progress Signal ([PERF-PROGRESSIVE-LOAD]). */
  readonly loadProgress?: Signal<sharedState.SolutionLoadProgress | undefined>;
  /** The live centralized hot-reload running Signal ([VSCODE-REACTIVITY-STATE]). */
  readonly hotReloadRunning?: Signal<boolean>;
}

/** Accessors backed by centralized Signals ([VSCODE-REACTIVITY-STATE]). */
const explorerDeps: SolutionLoaderDeps = {
  client: (): LanguageClient | undefined => sharedState.client.peek(),
  explorer: (): SolutionExplorerProvider | undefined => activationState.explorerProvider.peek(),
  get memory(): vscode.Memento | undefined {
    return activationState.workspaceMemory.peek();
  },
};
const solutions = solutionLoader(explorerDeps);

interface DeploymentDiagnostic {
  readonly componentId: string;
  readonly resolution: {
    readonly path?: string | null;
  };
}

interface DeploymentResult {
  readonly diagnostics: readonly DeploymentDiagnostic[];
}

// Implements [DIST-FAILURE-UX]: activate() MUST always resolve, never reject.
// Any unhandled error becomes a non-modal error notification + degraded API,
// not a re-throw. VS Code logs uncaught activation rejections to the developer
// console where users do not see them — that is the failure mode this prevents.
export async function activate(context: ExtensionContext): Promise<SharpLspExtensionApi> {
  log.info('SharpLsp activating…');
  activationState.workspaceMemory.value = context.workspaceState;
  log.info(`File log: ${log.logFilePath()}`);
  try {
    return await activateInner(context);
  } catch (err: unknown) {
    const msg = getErrorMessage(err);
    log.error(`activate() caught unhandled error: ${msg}`);
    if (err instanceof Error && err.stack !== undefined) {
      log.error(err.stack);
    }
    activationState.statusBar.peek()?.setState(ServerState.Error);
    void notifyActivationFailure(
      'SharpLsp failed to activate. The language server will not start.',
      msg,
    );
    return degradedApi(context);
  }
}

async function activateInner(context: ExtensionContext): Promise<SharpLspExtensionApi> {
  log.info('step 1: SharpLspStatusBar');
  const bar = new SharpLspStatusBar();
  activationState.statusBar.value = bar;
  context.subscriptions.push(bar);
  const { provider, solutionTreeView } = createSolutionExplorer(context);
  log.info('step 4: profiler UI');
  const profiler = registerProfiler(context);
  activationState.profilerUi.value = profiler;
  const features = registerFeatureModules(context, solutionTreeView);

  log.info('step 10c: acquireDotnet10Sdk');
  const dotnetPath = await acquireSdk(bar);
  if (dotnetPath === undefined) return degradedApi(context);

  log.info('step 11: activateShipwright');
  const started = await startLanguageServer(context, bar, dotnetPath);
  if (started === undefined) return degradedApi(context);
  sharedState.client.value = started;

  log.info('step 12: post-start wiring');
  wirePostStart(context, started);
  log.info('step 13: activate complete');
  return {
    explorerProvider: provider,
    profiler,
    getLspClient: () => sharedState.client.peek(),
    testController: features.testController,
    logUri: context.logUri,
    targetFrameworkStatus: features.targetFrameworks.status,
    tutorial: features.tutorial,
    statusBar: bar,
    loadProgress: sharedState.loadProgress,
    hotReloadRunning,
  };
}

/** The Solution Explorer view, its provider and the editor wiring around it. */
function createSolutionExplorer(context: ExtensionContext): {
  provider: SolutionExplorerProvider;
  solutionTreeView: vscode.TreeView<ExplorerNode>;
} {
  log.info('step 2: SolutionExplorerProvider');
  const provider = new SolutionExplorerProvider();
  activationState.explorerProvider.value = provider;
  log.info('step 3: createTreeView SOLUTION_EXPLORER');
  const solutionTreeView = window.createTreeView<ExplorerNode>(VIEW_SOLUTION_EXPLORER, {
    treeDataProvider: provider,
    showCollapseAll: true,
  });
  context.subscriptions.push(
    provider,
    solutionTreeView,
    wireLoadProgressBar(
      sharedState.loadPhase,
      sharedState.loadProgress,
      sharedState.pendingLoadLanguages,
      sharedState.solutionPath,
    ),
  );
  wireActiveEditorReveal(context, solutionTreeView);
  wireFsProjectContext(context, solutionTreeView);
  log.info('step 7: initSortContext');
  provider.initSortContext();
  return { provider, solutionTreeView };
}

/** Every feature module's commands, providers and stores; none needs the server yet. */
function registerFeatureModules(
  context: ExtensionContext,
  solutionTreeView: vscode.TreeView<ExplorerNode>,
): {
  testController: SharpLspTestController;
  targetFrameworks: TargetFrameworkUi;
  tutorial: TutorialApi;
} {
  log.info('step 8: registerCommands');
  registerCommands(context);
  const tour = registerTutorial(context, solutionTreeView);
  activationState.tutorial.value = tour;
  log.info('step 9: registerAllModuleCommands');
  registerBuildCommands(context);
  registerNuGetCommands(context, () => sharedState.client.peek());
  registerScaffoldingCommands(context);
  registerFsiCommands(context);
  registerHotReloadCommands(context);
  const frameworks = registerTargetFramework(context, () => sharedState.client.peek());
  activationState.targetFrameworks.value = frameworks;
  registerDebugAdapter(context, frameworks.answerFor);
  const controller = registerTestExplorer(context);
  activationState.testController.value = controller;
  registerTestStatusLens(context, controller);
  log.info('step 10: wireDocumentChangeRefresh');
  solutions.wireRefresh(context);
  log.info('step 10b: initProjectDepsStore');
  initProjectDepsStore(context);
  return { testController: controller, targetFrameworks: frameworks, tutorial: tour };
}

/**
 * The .NET 10 SDK every dotnet child runs on, published to the shared state
 * and the process spawner; `undefined` once the failure has been shown.
 * Implements [DIST-FAILURE-UX] and [DIST-RUNTIME-ACQUIRE].
 */
async function acquireSdk(bar: SharpLspStatusBar): Promise<string | undefined> {
  const dotnetResult = await acquireDotnet10Sdk(bar);
  if (!dotnetResult.ok) {
    bar.setState(ServerState.Error);
    void showAcquireFailureNotification(dotnetResult.error, CMD_RETRY_DOTNET_ACQUISITION);
    return undefined;
  }
  const dotnetPath = dotnetResult.value;
  // Features that spawn dotnet (e.g. F# Interactive) use the resolved SDK even
  // when `dotnet` is not on $PATH, and builds, discovery and test runs point at
  // it too: the PATH SDK may be exactly the one `global.json` rejects (exit 155).
  sharedState.dotnetPath.value = dotnetPath;
  return dotnetPath;
}

/**
 * Verify the bundled binaries and start the language client; `undefined` once
 * a failure has been shown. Implements [DIST-FAILURE-UX] and [BINARY-VSCODE].
 */
async function startLanguageServer(
  context: ExtensionContext,
  bar: SharpLspStatusBar,
  dotnetPath: string,
): Promise<LanguageClient | undefined> {
  const deployResult = await verifyDeployment(context.extensionPath, dotnetPath);
  const blocking = deployResult.diagnostics.filter((diagnostic) => diagnostic.blocking);
  if (blocking.length > 0) {
    for (const diagnostic of blocking) {
      log.error(`Deployment toolkit (${diagnostic.componentId}): ${diagnostic.message}`);
    }
    bar.setState(ServerState.Error);
    void notifyActivationFailure(
      'SharpLsp could not start: required binaries are missing or version-mismatched.',
      blocking.map((diagnostic) => diagnostic.message).join(' '),
    );
    return undefined;
  }
  log.info('step 11b: client.start (await)');
  try {
    return await client.start(context, bar, deploymentPaths(deployResult), dotnetPath);
  } catch (err: unknown) {
    const msg = getErrorMessage(err);
    log.error(`Failed to start server: ${msg}`);
    bar.setState(ServerState.Error);
    void notifyActivationFailure('SharpLsp could not start the language server.', msg);
    return undefined;
  }
}

/** Hand the started client to the views, load the solution, and restart on trust. */
function wirePostStart(context: ExtensionContext, started: LanguageClient): void {
  activationState.explorerProvider.peek()?.setClient(started);
  activationState.profilerUi.peek()?.setClient(started);
  activationState.targetFrameworks.peek()?.attach(started);
  // Fire-and-forget — don't block activation on solution loading.
  void solutions.selectAndLoad().catch((err: unknown) => {
    log.error(`Auto-select solution failed: ${getErrorMessage(err)}`);
  });
  // Implements [DIST-WORKSPACE-TRUST]: granting trust activates the previously
  // restricted executable-path/extra-args settings, so restart the client
  // rather than require a window reload.
  context.subscriptions.push(
    workspace.onDidGrantWorkspaceTrust(() => {
      log.info(
        'Workspace trust granted — restarting language server to apply trusted configuration.',
      );
      void sharedState.client
        .peek()
        ?.restart()
        .catch((err: unknown) => {
          log.error(`Restart after trust grant failed: ${getErrorMessage(err)}`);
        });
    }),
  );
}

function deploymentPaths(deployResult: DeploymentResult): client.DeploymentPaths {
  const serverPath = resolvedComponentPath(deployResult, 'sharplsp');
  const csharpSidecarPath = resolvedComponentPath(deployResult, 'sharplsp-sidecar-csharp');
  const fsharpSidecarPath = resolvedComponentPath(deployResult, 'sharplsp-sidecar-fsharp');
  return {
    ...(serverPath !== undefined ? { serverPath } : {}),
    ...(csharpSidecarPath !== undefined ? { csharpSidecarPath } : {}),
    ...(fsharpSidecarPath !== undefined ? { fsharpSidecarPath } : {}),
  };
}

function resolvedComponentPath(
  deployResult: DeploymentResult,
  componentId: string,
): string | undefined {
  const resolvedPath = deployResult.diagnostics.find(
    (diagnostic) => diagnostic.componentId === componentId,
  )?.resolution.path;
  return typeof resolvedPath === 'string' && resolvedPath !== '' ? resolvedPath : undefined;
}

/** Implements [DIST-FAILURE-UX]: empty/inert API returned when activation fails. */
function degradedApi(context: ExtensionContext): SharpLspExtensionApi {
  const frameworks = activationState.targetFrameworks.peek();
  const tour = activationState.tutorial.peek();
  const bar = activationState.statusBar.peek();
  return {
    explorerProvider: activationState.explorerProvider.peek() ?? new SolutionExplorerProvider(),
    profiler: activationState.profilerUi.peek(),
    getLspClient: () => sharedState.client.peek(),
    testController: activationState.testController.peek() ?? new SharpLspTestController(),
    logUri: context.logUri,
    ...(frameworks === undefined ? {} : { targetFrameworkStatus: frameworks.status }),
    ...(tour === undefined ? {} : { tutorial: tour }),
    ...(bar === undefined ? {} : { statusBar: bar }),
    loadProgress: sharedState.loadProgress,
    hotReloadRunning,
  };
}

/**
 * Implements [DIST-FAILURE-UX]: every activation failure MUST display a
 * non-modal error notification with [Show Log] and [Restart] convenience
 * buttons, plus full diagnostic detail in the output channel.
 */
export async function notifyActivationFailure(headline: string, detail: string): Promise<void> {
  log.error(`Activation failure: ${headline} — ${detail}`);
  const showLog = 'Show Log';
  const restart = 'Restart Window';
  const choice = await window.showErrorMessage(`${headline} ${detail}`, showLog, restart);
  if (choice === showLog) {
    log.output().show();
    return;
  }
  if (choice === restart) {
    await commands.executeCommand('workbench.action.reloadWindow');
  }
}

export async function deactivate(): Promise<void> {
  // Take the handle and clear it in one synchronous step. Assigning after the
  // await instead lets an activate() that runs during the stop install a NEW
  // client, which this function would then discard — leaving a live client
  // nobody can reach and a `client` of undefined.
  const running = sharedState.client.peek();
  sharedState.client.value = undefined;
  if (running !== undefined) {
    await running.stop();
  }
  log.dispose();
}

function registerCommands(context: ExtensionContext): void {
  const cycleSort = (): void => {
    activationState.explorerProvider.peek()?.cycleSortOrder();
  };
  const handlers: Record<string, (...args: never[]) => unknown> = {
    [CMD_RESTART_SERVER]: restartServer,
    [CMD_RETRY_DOTNET_ACQUISITION]: retryDotnetAcquisition,
    [CMD_SHOW_OUTPUT]: () => {
      log.output().show();
    },
    [CMD_SHOW_TRACE]: () => {
      log.trace().show();
    },
    [CMD_SELECT_SOLUTION]: solutions.pickAndLoad,
    [CMD_OPEN_SOLUTION]: async (target?: unknown) => {
      await solutions.open(target);
    },
    [CMD_REFRESH_EXPLORER]: async () => await activationState.explorerProvider.peek()?.refresh(),
    [CMD_SORT_NATURAL]: cycleSort,
    [CMD_SORT_ALPHABETICAL]: cycleSort,
    [CMD_SORT_ACCESSIBILITY]: cycleSort,
  };
  context.subscriptions.push(
    ...Object.entries(handlers).map(([id, handler]) => commands.registerCommand(id, handler)),
  );
  registerNamespaceLayout(context);
  registerExplorerCommands(context, explorerDeps);
  registerEditorNavigation(context);
}

async function restartServer(): Promise<void> {
  const bar = activationState.statusBar.peek();
  if (bar === undefined) return;
  log.info('Restarting server…');
  bar.setState(ServerState.Starting);
  try {
    const running = sharedState.client.peek();
    if (running !== undefined) await client.restart(running);
    log.info('Server restarted.');
  } catch (err: unknown) {
    log.info(`Restart failed: ${getErrorMessage(err)}`);
    bar.setState(ServerState.Error);
  }
}

/** Implements [DIST-FAILURE-UX]: Result-based retry with a toast on failure. */
async function retryDotnetAcquisition(): Promise<void> {
  const bar = activationState.statusBar.peek();
  if (bar === undefined) return;
  log.info('Retrying .NET 10 SDK acquisition…');
  const retryResult = await acquireDotnet10Sdk(bar);
  if (!retryResult.ok) {
    await showAcquireFailureNotification(retryResult.error, CMD_RETRY_DOTNET_ACQUISITION);
    return;
  }
  sharedState.dotnetPath.value = retryResult.value;
  const reload = 'Reload Window';
  const choice = await window.showInformationMessage(
    'SharpLsp: .NET 10 SDK acquired. Reload the window to start the language server.',
    reload,
  );
  if (choice === reload) {
    await commands.executeCommand('workbench.action.reloadWindow');
  }
}
