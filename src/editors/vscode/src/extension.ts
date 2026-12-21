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
import * as client from './client.js';
import { wireActiveEditorReveal, wireFsProjectContext } from './explorer-state.js';
import { registerEditorNavigation } from './editor-navigation.js';
import { registerExplorerCommands } from './explorer-commands.js';
import { type SolutionLoader, type SolutionLoaderDeps, solutionLoader } from './solution-load.js';
import { wireLoadProgressBar } from './load-progress.js';
import * as log from './log.js';
import { registerProfiler, type SharpLspProfiler } from './profiler-host.js';
import { registerVerify, type SharpLspVerifyUi } from './verify-host.js';
import { SharpLspStatusBar, ServerState } from './status.js';
import { registerNamespaceLayout } from './tree-namespaces.js';
import { registerBuildCommands } from './build.js';
import { registerNuGetCommands } from './nuget.js';
import { SolutionExplorerProvider } from './tree.js';
import { type ExplorerNode } from './tree-nodes.js';
import { registerScaffoldingCommands } from './scaffolding.js';
import { registerFsiCommands } from './fsi.js';

import { registerHotReloadCommands } from './hot-reload.js';
import { registerDebugAdapter } from './debug.js';
import { registerTestExplorer, SharpLspTestController } from './testing.js';
import { registerTestStatusLens } from './test-lens.js';
import { registerGoToProof } from './test-proof-origin.js';
import { registerVerifyWizard } from './verify-wizard.js';
import { registerFixAll } from './fix-all-rules-view.js';
import {
  registerTargetFramework,
  type TargetFrameworkStatus,
  type TargetFrameworkUi,
} from './target-framework.js';
import { initProjectDepsStore } from './project-deps-store.js';
import { watchProofFiles } from './proof-files.js';
import { registerTutorial, type TutorialApi } from './tutorial/register.js';
import { App } from './app.js';

/** Public API exported from activate() for tests and other extensions. */
export interface SharpLspExtensionApi {
  readonly explorerProvider: SolutionExplorerProvider;
  /** The shared profiler UI ([PROFILER-SHARED-LIBRARY-VSCODE]); its store is the test seam. */
  readonly profiler: SharpLspProfiler | undefined;
  /** The shared verification UI ([VERIFY-UI-EXPLORER]); its store is the test seam. */
  readonly verify?: SharpLspVerifyUi;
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
  /** Every signal of this activation ([SHARPLSP-ARCHITECTURE-STATE]). */
  readonly app: App;
}

/**
 * The extension's one root ([SHARPLSP-ARCHITECTURE-STATE]). Only the entry points
 * VS Code calls read it here, since `deactivate` is handed nothing; everything
 * else is passed it.
 */
const root = new App();

/** Accessors backed by centralized Signals ([VSCODE-REACTIVITY-STATE]). */
function explorerDeps(app: App): SolutionLoaderDeps {
  return {
    client: (): LanguageClient | undefined => app.client.peek(),
    explorer: (): SolutionExplorerProvider | undefined => app.explorerProvider.peek(),
    get memory(): vscode.Memento | undefined {
      return app.workspaceMemory.peek();
    },
  };
}

function solutions(app: App): SolutionLoader {
  return solutionLoader(app, explorerDeps(app));
}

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
  const app = root;
  log.info(app, 'SharpLsp activating…');
  app.workspaceMemory.value = context.workspaceState;
  log.info(app, `File log: ${log.logFilePath()}`);
  try {
    return await activateInner(app, context);
  } catch (err: unknown) {
    const msg = getErrorMessage(err);
    log.error(app, `activate() caught unhandled error: ${msg}`);
    if (err instanceof Error && err.stack !== undefined) {
      log.error(app, err.stack);
    }
    app.statusBar.peek()?.setState(ServerState.Error);
    void notifyActivationFailure(
      app,
      'SharpLsp failed to activate. The language server will not start.',
      msg,
    );
    return degradedApi(app, context);
  }
}

async function activateInner(app: App, context: ExtensionContext): Promise<SharpLspExtensionApi> {
  log.info(app, 'step 1: SharpLspStatusBar');
  const bar = new SharpLspStatusBar(app);
  app.statusBar.value = bar;
  context.subscriptions.push(bar);
  const { provider, solutionTreeView } = createSolutionExplorer(app, context);
  log.info(app, 'step 4: profiler UI');
  const profiler = registerProfiler(app, context);
  app.profilerUi.value = profiler;
  log.info(app, 'step 4b: verification UI');
  const verify = registerVerify(app, context);
  app.verifyUi.value = verify;
  const features = registerFeatureModules(app, context, solutionTreeView);

  log.info(app, 'step 10c: acquireDotnet10Sdk');
  const dotnetPath = await acquireSdk(app, bar);
  if (dotnetPath === undefined) return degradedApi(app, context);

  log.info(app, 'step 11: activateShipwright');
  const started = await startLanguageServer(app, context, bar, dotnetPath);
  if (started === undefined) return degradedApi(app, context);
  log.info(app, 'step 12: post-start wiring');
  wirePostStart(app, context, started);
  log.info(app, 'step 13: activate complete');
  return {
    explorerProvider: provider,
    profiler,
    verify,
    getLspClient: () => app.client.peek(),
    testController: features.testController,
    logUri: context.logUri,
    targetFrameworkStatus: features.targetFrameworks.status,
    tutorial: features.tutorial,
    statusBar: bar,
    app,
  };
}

/** The Solution Explorer view, its provider and the editor wiring around it. */
function createSolutionExplorer(
  app: App,
  context: ExtensionContext,
): {
  provider: SolutionExplorerProvider;
  solutionTreeView: vscode.TreeView<ExplorerNode>;
} {
  log.info(app, 'step 2: SolutionExplorerProvider');
  const provider = new SolutionExplorerProvider(app);
  app.explorerProvider.value = provider;
  log.info(app, 'step 3: createTreeView SOLUTION_EXPLORER');
  const solutionTreeView = window.createTreeView<ExplorerNode>(VIEW_SOLUTION_EXPLORER, {
    treeDataProvider: provider,
    showCollapseAll: true,
  });
  context.subscriptions.push(
    provider,
    solutionTreeView,
    wireLoadProgressBar(
      app,
      app.loadPhase,
      app.loadProgress,
      app.pendingLoadLanguages,
      app.solutionPath,
    ),
  );
  wireActiveEditorReveal(app, context, solutionTreeView);
  wireFsProjectContext(app, context, solutionTreeView);
  log.info(app, 'step 7: initSortContext');
  provider.initSortContext();
  return { provider, solutionTreeView };
}

/** Every feature module's commands, providers and stores; none needs the server yet. */
function registerFeatureModules(
  app: App,
  context: ExtensionContext,
  solutionTreeView: vscode.TreeView<ExplorerNode>,
): {
  testController: SharpLspTestController;
  targetFrameworks: TargetFrameworkUi;
  tutorial: TutorialApi;
} {
  log.info(app, 'step 8: registerCommands');
  registerCommands(app, context);
  const tour = registerTutorial(app, context, solutionTreeView);
  app.tutorial.value = tour;
  log.info(app, 'step 9: registerAllModuleCommands');
  registerBuildCommands(app, context);
  registerNuGetCommands(app, context, () => app.client.peek());
  registerScaffoldingCommands(app, context);
  registerFsiCommands(app, context);
  registerHotReloadCommands(app, context);
  const frameworks = registerTargetFramework(app, context, () => app.client.peek());
  app.targetFrameworks.value = frameworks;
  registerDebugAdapter(app, context, frameworks.answerFor);
  const controller = registerTestExplorer(app, context);
  app.testController.value = controller;
  registerTestStatusLens(app, context, controller);
  registerGoToProof(app, context);
  registerVerifyWizard(app, context);
  registerFixAll(app, context);
  log.info(app, 'step 10: wireDocumentChangeRefresh');
  solutions(app).wireRefresh(context);
  log.info(app, 'step 10b: initProjectDepsStore');
  initProjectDepsStore(app, context);
  context.subscriptions.push(watchProofFiles(app));
  return { testController: controller, targetFrameworks: frameworks, tutorial: tour };
}

/**
 * The .NET 10 SDK every dotnet child runs on, published to the shared state
 * and the process spawner; `undefined` once the failure has been shown.
 * Implements [DIST-FAILURE-UX] and [DIST-RUNTIME-ACQUIRE].
 */
async function acquireSdk(app: App, bar: SharpLspStatusBar): Promise<string | undefined> {
  const dotnetResult = await acquireDotnet10Sdk(app, bar);
  if (!dotnetResult.ok) {
    bar.setState(ServerState.Error);
    void showAcquireFailureNotification(app, dotnetResult.error, CMD_RETRY_DOTNET_ACQUISITION);
    return undefined;
  }
  publishSdk(app, dotnetResult.value);
  return dotnetResult.value;
}

/**
 * Features that spawn dotnet (e.g. F# Interactive) use the resolved SDK even when
 * `dotnet` is not on $PATH, and builds, discovery and test runs point at it too:
 * the PATH SDK may be exactly the one `global.json` rejects (exit 155).
 */
function publishSdk(app: App, dotnetPath: string): void {
  app.dotnetPath.value = dotnetPath;
}

/**
 * Verify the bundled binaries and start the language client; `undefined` once
 * a failure has been shown. Implements [DIST-FAILURE-UX] and [BINARY-VSCODE].
 */
async function startLanguageServer(
  app: App,
  context: ExtensionContext,
  bar: SharpLspStatusBar,
  dotnetPath: string,
): Promise<LanguageClient | undefined> {
  const deployResult = await verifyDeployment(context.extensionPath, dotnetPath);
  const blocking = deployResult.diagnostics.filter((diagnostic) => diagnostic.blocking);
  if (blocking.length > 0) {
    for (const diagnostic of blocking) {
      log.error(app, `Deployment toolkit (${diagnostic.componentId}): ${diagnostic.message}`);
    }
    bar.setState(ServerState.Error);
    void notifyActivationFailure(
      app,
      'SharpLsp could not start: required binaries are missing or version-mismatched.',
      blocking.map((diagnostic) => diagnostic.message).join(' '),
    );
    return undefined;
  }
  log.info(app, 'step 11b: client.start (await)');
  try {
    return await client.start(app, context, bar, deploymentPaths(deployResult), dotnetPath);
  } catch (err: unknown) {
    const msg = getErrorMessage(err);
    log.error(app, `Failed to start server: ${msg}`);
    bar.setState(ServerState.Error);
    void notifyActivationFailure(app, 'SharpLsp could not start the language server.', msg);
    return undefined;
  }
}

/** Hand the started client to the views, load the solution, and restart on trust. */
function wirePostStart(app: App, context: ExtensionContext, started: LanguageClient): void {
  app.client.value = started;
  app.explorerProvider.peek()?.setClient(started);
  app.profilerUi.peek()?.setClient(started);
  app.verifyUi.peek()?.setClient(started);
  app.targetFrameworks.peek()?.attach(started);
  // Fire-and-forget — don't block activation on solution loading.
  void solutions(app)
    .selectAndLoad()
    .catch((err: unknown) => {
      log.error(app, `Auto-select solution failed: ${getErrorMessage(err)}`);
    });
  // Implements [DIST-WORKSPACE-TRUST]: granting trust activates the previously
  // restricted executable-path/extra-args settings, so restart the client
  // rather than require a window reload.
  context.subscriptions.push(
    workspace.onDidGrantWorkspaceTrust(() => {
      log.info(
        app,
        'Workspace trust granted — restarting language server to apply trusted configuration.',
      );
      void app.client
        .peek()
        ?.restart()
        .catch((err: unknown) => {
          log.error(app, `Restart after trust grant failed: ${getErrorMessage(err)}`);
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
function degradedApi(app: App, context: ExtensionContext): SharpLspExtensionApi {
  const frameworks = app.targetFrameworks.peek();
  const verify = app.verifyUi.peek();
  const tour = app.tutorial.peek();
  const bar = app.statusBar.peek();
  return {
    explorerProvider: app.explorerProvider.peek() ?? new SolutionExplorerProvider(app),
    profiler: app.profilerUi.peek(),
    ...(verify === undefined ? {} : { verify }),
    getLspClient: () => app.client.peek(),
    testController: app.testController.peek() ?? new SharpLspTestController(app),
    logUri: context.logUri,
    ...(frameworks === undefined ? {} : { targetFrameworkStatus: frameworks.status }),
    ...(tour === undefined ? {} : { tutorial: tour }),
    ...(bar === undefined ? {} : { statusBar: bar }),
    app,
  };
}

/**
 * Implements [DIST-FAILURE-UX]: every activation failure MUST display a
 * non-modal error notification with [Show Log] and [Restart] convenience
 * buttons, plus full diagnostic detail in the output channel.
 */
export async function notifyActivationFailure(
  app: App,
  headline: string,
  detail: string,
): Promise<void> {
  log.error(app, `Activation failure: ${headline} — ${detail}`);
  const showLog = 'Show Log';
  const restart = 'Restart Window';
  const choice = await window.showErrorMessage(`${headline} ${detail}`, showLog, restart);
  if (choice === showLog) {
    log.output(app).show();
    return;
  }
  if (choice === restart) {
    await commands.executeCommand('workbench.action.reloadWindow');
  }
}

export async function deactivate(): Promise<void> {
  const app = root;
  // Take the handle and clear it in one synchronous step. Assigning after the
  // await instead lets an activate() that runs during the stop install a NEW
  // client, which this function would then discard — leaving a live client
  // nobody can reach and a `client` of undefined.
  const running = app.client.peek();
  app.client.value = undefined;
  app.verifyUi.peek()?.setClient(undefined);
  if (running !== undefined) {
    await running.stop();
  }
  log.dispose(app);
}

function registerCommands(app: App, context: ExtensionContext): void {
  const cycleSort = (): void => {
    app.explorerProvider.peek()?.cycleSortOrder();
  };
  const handlers: Record<string, (...args: never[]) => unknown> = {
    [CMD_RESTART_SERVER]: async () => {
      await restartServer(app);
    },
    [CMD_RETRY_DOTNET_ACQUISITION]: async () => {
      await retryDotnetAcquisition(app);
    },
    [CMD_SHOW_OUTPUT]: () => {
      log.output(app).show();
    },
    [CMD_SHOW_TRACE]: () => {
      log.trace(app).show();
    },
    [CMD_SELECT_SOLUTION]: solutions(app).pickAndLoad,
    [CMD_OPEN_SOLUTION]: async (target?: unknown) => {
      await solutions(app).open(target);
    },
    [CMD_REFRESH_EXPLORER]: async () => await app.explorerProvider.peek()?.refresh(),
    [CMD_SORT_NATURAL]: cycleSort,
    [CMD_SORT_ALPHABETICAL]: cycleSort,
    [CMD_SORT_ACCESSIBILITY]: cycleSort,
  };
  context.subscriptions.push(
    ...Object.entries(handlers).map(([id, handler]) => commands.registerCommand(id, handler)),
  );
  registerNamespaceLayout(app, context);
  registerExplorerCommands(app, context, explorerDeps(app));
  registerEditorNavigation(app, context);
}

async function restartServer(app: App): Promise<void> {
  const bar = app.statusBar.peek();
  if (bar === undefined) return;
  log.info(app, 'Restarting server…');
  bar.setState(ServerState.Starting);
  try {
    const running = app.client.peek();
    if (running !== undefined) await client.restart(app, running);
    log.info(app, 'Server restarted.');
  } catch (err: unknown) {
    log.info(app, `Restart failed: ${getErrorMessage(err)}`);
    bar.setState(ServerState.Error);
  }
}

/** Implements [DIST-FAILURE-UX]: Result-based retry with a toast on failure. */
async function retryDotnetAcquisition(app: App): Promise<void> {
  const bar = app.statusBar.peek();
  if (bar === undefined) return;
  log.info(app, 'Retrying .NET 10 SDK acquisition…');
  const retryResult = await acquireDotnet10Sdk(app, bar);
  if (!retryResult.ok) {
    await showAcquireFailureNotification(app, retryResult.error, CMD_RETRY_DOTNET_ACQUISITION);
    return;
  }
  publishSdk(app, retryResult.value);
  const reload = 'Reload Window';
  const choice = await window.showInformationMessage(
    'SharpLsp: .NET 10 SDK acquired. Reload the window to start the language server.',
    reload,
  );
  if (choice === reload) {
    await commands.executeCommand('workbench.action.reloadWindow');
  }
}
