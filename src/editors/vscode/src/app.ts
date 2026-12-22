/**
 * The one root of extension state ([SHARPLSP-ARCHITECTURE-STATE]).
 *
 * Every mutable value the extension keeps is a signal of one `App`. `activate`
 * creates it and passes it down. No module holds state of its own, so two apps
 * never see each other and a disposed app takes its state with it.
 */
import type * as fs from 'node:fs';
import type * as vscode from 'vscode';
import type { verify } from '@nimblesite/lsp-profiler-ui';
import type { LanguageClient } from 'vscode-languageclient/node';
import type { BlazorWasmHost, LaunchRegistry } from './blazor-wasm-launch.js';
import type { DapRouter } from './dap-router.js';
import type { ActiveFrameworkReader } from './launch-framework-run.js';
import type { ProjectDependencies } from './dependencies.js';
import type { ExplorerTreeSnapshot } from './explorer-state.js';
import type { ProgressBar } from './load-progress-bar-state.js';
import type { LoadPhase, LoadProgressLanguage, SolutionLoadProgress } from './load-progress.js';
import type { NuGetBrowserPanel } from './nuget-browser.js';
import type { ToastState } from './nuget-browser/html.js';
import type { LoadingKey, NuGetSearchResult, NuGetTarget } from './nuget-browser/types.js';
import type { OpenDocumentSync } from './open-sync.js';
import type { SharpLspProfiler } from './profiler-host.js';
import type { SharpLspVerifyUi } from './verify-host.js';
import type { WatchScope } from './project-deps-store.js';
import type {
  ProjectRequest,
  ProjectSymbolsEntry,
  ProjectSymbolsUpdate,
} from './project-symbols.js';
import { Signal } from './signals.js';
import type { SolutionSelection } from './solution.js';
import {
  type LoadProgressViewUpdate,
  ServerState,
  SortOrder,
  type SymbolsState,
  trackExplorerProjects,
} from './state.js';
import type { SharpLspStatusBar } from './status.js';
import type { ShownFramework, TargetFrameworkUi } from './target-framework.js';
import type { CachedTestResult } from './test-reporting.js';
import type { FailedDiscoveryState, TestTreeSnapshot } from './test-state.js';
import type { SharpLspTestController } from './testing.js';
import type { SolutionExplorerProvider } from './tree.js';
import type { ExplorerNode } from './tree-nodes.js';
import type { TutorialProgress } from './tutorial/model.generated.js';
import { EMPTY_PROGRESS } from './tutorial/progress.js';
import type { TutorialApi } from './tutorial/register.js';

/** All the state of one activation. */
export class App {
  // ── Log sinks ──

  /** The main output channel, created on first write. */
  public readonly outputChannel = new Signal<vscode.LogOutputChannel | undefined>(undefined);

  /** The LSP trace channel, created on first write. */
  public readonly traceChannel = new Signal<vscode.LogOutputChannel | undefined>(undefined);

  /** The file log, opened on first write. */
  public readonly logStream = new Signal<fs.WriteStream | undefined>(undefined);

  // ── Language server ──

  /** The active LSP language client. */
  public readonly client = new Signal<LanguageClient | undefined>(undefined);

  /** Whether that client's server is Running: what serves the tree and test locations. */
  public readonly serverRunning = new Signal<boolean>(false);

  /** Centralized server lifecycle state rendered by the status bar ([VSCODE-REACTIVITY-STATE]). */
  public readonly serverState = new Signal<ServerState>(ServerState.Starting);

  /** Absolute path to the resolved .NET 10 SDK `dotnet` executable ([DIST-RUNTIME-ACQUIRE]). */
  public readonly dotnetPath = new Signal<string | undefined>(undefined);

  /** The language client's current document synchronization state. */
  public readonly openDocumentSync = new Signal<OpenDocumentSync>({
    session: 0,
    synced: new Set(),
  });

  // ── Solution selection and symbols ──

  /** Path to the currently loaded solution file. */
  public readonly solutionPath = new Signal<string | undefined>(undefined);

  /** Successful task builds and host-observed output changes invalidate test discovery. */
  public readonly buildCompleted = new Signal<number>(0);

  /** A workspace folder gained or lost a top-level project or solution. [TEST-DISCOVERY-TARGETS] */
  public readonly buildableFilesChanged = new Signal<number>(0);

  /** Workspace symbols — empty, loaded, or error. */
  public readonly symbolsState = new Signal<SymbolsState>({ kind: 'empty' });

  /** Monotonic generation guarding solution selection (`pickAndLoad` / `load`). */
  public readonly selectionGeneration = new Signal<number>(0);

  /** Monotonic generation guarding async `workspaceSymbols` fetches ([VSCODE-REACTIVITY-STATE]). */
  public readonly fetchGeneration = new Signal<number>(0);

  /** The newest `workspaceSymbols` fetch; a superseded one ends with it ([SE-LOADING-FEEDBACK]). */
  public readonly newestFetch = new Signal<Promise<void> | undefined>(undefined);

  /** Discovered solutions shown as tree rows when the picker is dismissed ([SE-SOLUTION]). */
  public readonly solutionChoices = new Signal<readonly SolutionSelection[]>([]);

  /** Per-project lazy symbol cache keyed by normalized project path ([VSCODE-REACTIVITY-STATE]). */
  public readonly projectSymbols = new Signal<Map<string, ProjectSymbolsEntry>>(new Map());

  /** Granular change signal so expanding one project rebuilds only that project node. */
  public readonly projectSymbolsView = new Signal<ProjectSymbolsUpdate>({ projectKeys: undefined });

  /** Monotonic revision triggered after debounced source or solution/project file changes. */
  public readonly refreshRevision = new Signal<number>(0);

  /** Project symbol requests in flight, keyed by normalized project path. */
  public readonly projectRequests = new Signal<Map<string, ProjectRequest>>(new Map());

  /** The pending debounced tree refresh. */
  public readonly refreshDebounceTimer = new Signal<ReturnType<typeof setTimeout> | undefined>(
    undefined,
  );

  /** Documents edited since the last tree refresh. */
  public readonly pendingChangedDocuments = new Signal<Set<string>>(new Set());

  /** Whether a solution or project file changed since the last tree refresh. */
  public readonly pendingStructuralRefresh = new Signal<boolean>(false);

  // ── Solution load progress ──

  /** What the solution-loading pipeline is currently doing. */
  public readonly loadPhase = new Signal<LoadPhase>({ kind: 'idle' });

  /** Active `sharplsp/loadSolution` request id; unaffected by cancelled picker scans. */
  public readonly activeLoadId = new Signal<number>(0);

  /** Per-language and per-project background load progress ([PERF-PROGRESSIVE-LOAD]). */
  public readonly loadProgress = new Signal<SolutionLoadProgress | undefined>(undefined);

  /** Coalesced view of `loadProgress` for tree progress icons (flushed immediately on terminal events). */
  public readonly loadProgressView = new Signal<LoadProgressViewUpdate>({
    progress: undefined,
    dirtyProjects: undefined,
  });

  /** Languages awaiting terminal `ready`/`failed` after `sharplsp/loadSolution` ([HOVER-ERRORS]). */
  public readonly pendingLoadLanguages = new Signal<ReadonlySet<LoadProgressLanguage>>(new Set());

  /** Projects whose load icon is stale, awaiting the next coalesced flush. */
  public readonly pendingDirtyProjects = new Signal<Set<string>>(new Set());

  /** The pending coalesced progress flush. */
  public readonly progressCoalesceTimer = new Signal<ReturnType<typeof setTimeout> | undefined>(
    undefined,
  );

  /** The open Solution Explorer progress bars, keyed by whoever presents each. */
  public readonly loadProgressBars = new Signal<ReadonlyMap<symbol, ProgressBar>>(new Map());

  // ── Project dependencies ──

  /** Per-project parsed dependencies, keyed by absolute project path. */
  public readonly projectDependencies = new Signal<Map<string, ProjectDependencies>>(new Map());

  /** Absolute paths of the workspace's proof files ([VERIFY-UI-SOLUTION-EXPLORER]). */
  public readonly proofFiles = new Signal<readonly string[]>([]);

  public readonly proofScan = new Signal<vscode.CancellationTokenSource | undefined>(undefined);

  /** The running project-file watchers and their debounce timers. */
  public readonly projectWatchScope = new Signal<WatchScope | undefined>(undefined);

  /** Input timestamp associated with each parsed project snapshot. */
  public readonly projectMtimes = new Signal<Map<string, number>>(new Map());

  /** Which consumer tracks which projects; a project none tracks is released. */
  public readonly projectOwners = new Signal<ReadonlyMap<symbol, ReadonlySet<string>>>(new Map());

  // ── Solution Explorer ──

  /** Current sort order for the solution explorer tree. */
  public readonly sortOrder = new Signal<SortOrder>(SortOrder.Alphabetical);

  /** Whether the solution explorer nests namespaces on `.` ([SE-TREE-NAMESPACE-NEST]). */
  public readonly nestNamespaces = new Signal<boolean>(true);

  /** Single source of truth for the rendered Solution Explorer tree. A new snapshot repaints it whole. */
  public readonly explorerTree = new Signal<ExplorerTreeSnapshot>({
    roots: [],
    projectNodes: new Map(),
    uriIndex: new Map(),
    projectDirs: [],
    dependencies: new Map(),
    proofFiles: [],
  });

  /** Rows changed in place by the newest load progress. Only that derivation writes it (#743). */
  public readonly explorerProgressRows = new Signal<readonly ExplorerNode[]>([]);

  /** Rows changed in place by the newest project symbols. Only that derivation writes it (#743). */
  public readonly explorerSymbolRows = new Signal<readonly ExplorerNode[]>([]);

  /** Bumped ONLY on structural rebuilds or loaded symbol arrivals — never icon-only ticks (pi13 #3). */
  public readonly explorerRevealTick = new Signal<number>(0);

  /** How many holders keep the explorer derivation mounted. */
  public readonly derivationRefCount = new Signal<number>(0);

  /** Tears the mounted explorer derivation down. */
  public readonly derivationDisposer = new Signal<(() => void) | undefined>(undefined);

  /** URI string of the currently focused text editor (`undefined` when none). */
  public readonly activeEditorUri = new Signal<string | undefined>(undefined);

  /** Whether the Solution Explorer tree view is currently visible. */
  public readonly explorerVisible = new Signal<boolean>(false);

  /** Whether `sharplsp.solutionExplorer.autoReveal` is enabled. */
  public readonly autoRevealEnabled = new Signal<boolean>(true);

  /** Current selection in the Solution Explorer tree view. */
  public readonly treeSelection = new Signal<readonly ExplorerNode[]>([]);

  // ── Test Explorer ──

  /** The visible Test Explorer tree with its runner and framework plans. */
  public readonly testTree = new Signal<TestTreeSnapshot | undefined>(undefined);

  /** Whether a discovery sweep is running. */
  public readonly testDiscoveryActive = new Signal<boolean>(false);

  /** Monotonic generation guarding superseded discovery sweeps. */
  public readonly testDiscoveryGeneration = new Signal<number>(0);

  /** Last result of each test, keyed by test id. */
  public readonly testResults = new Signal<ReadonlyMap<string, CachedTestResult>>(new Map());

  /** Whether the status CodeLens is enabled. */
  public readonly testLensEnabled = new Signal<boolean>(true);

  /** Per-line coverage, keyed by source URI. */
  public readonly testCoverageDetails = new Signal<
    ReadonlyMap<string, readonly vscode.StatementCoverage[]>
  >(new Map());

  /** Backoff of each target whose last `noBuild` discovery failed (#697). */
  public readonly failedBuildDiscovery = new Signal<ReadonlyMap<string, FailedDiscoveryState>>(
    new Map(),
  );

  // ── Debugging and hot reload ──

  /** How many debug sessions have claimed a handle range. */
  public readonly dapSessions = new Signal<number>(0);

  /** The live router of each debug session, so a caller can await its configuration. */
  public readonly debugRouters = new Signal<ReadonlyMap<string, DapRouter>>(new Map());

  /** Reads a document's active framework for Run; set when the adapter registers. [NETFX-DEBUG] */
  public readonly activeFrameworkReader = new Signal<ActiveFrameworkReader | undefined>(undefined);

  /** Blazor WebAssembly launches in flight, and the process each owns. */
  public readonly blazorLaunches = new Signal<LaunchRegistry>({
    running: new Map(),
    processes: new Map(),
  });

  /** Overrides on the Blazor WebAssembly launch environment. */
  public readonly blazorHost = new Signal<Partial<BlazorWasmHost>>({});

  /** Whether a `dotnet watch` hot-reload session is currently active. */
  public readonly hotReloadRunning = new Signal<boolean>(false);

  /** The active `dotnet watch` terminal handle, if any. */
  public readonly hotReloadTerminal = new Signal<vscode.Terminal | undefined>(undefined);

  // ── NuGet Browser ──

  /** Active singleton NuGet Browser panel instance, if open. */
  public readonly nugetPanelInstance = new Signal<NuGetBrowserPanel | undefined>(undefined);

  /** Display name of the initial project the panel was opened for. */
  public readonly nugetProjectName = new Signal<string>('');

  /** Available target projects / Directory.Packages.props in the solution. */
  public readonly nugetTargets = new Signal<NuGetTarget[]>([]);

  /** Whether targets are currently loading from the LSP server. */
  public readonly nugetTargetsLoading = new Signal<boolean>(false);

  /** Identity of the target request in flight, so a superseded reply is dropped. */
  public readonly nugetTargetRequest = new Signal<symbol | undefined>(undefined);

  /** Selected target id in the target picker. */
  public readonly nugetSelectedTargetId = new Signal<string | undefined>(undefined);

  /** Active tab (`browse` | `installed`). */
  public readonly nugetCurrentTab = new Signal<'browse' | 'installed'>('browse');

  /** Latest search input query string. */
  public readonly nugetSearchQuery = new Signal<string>('');

  /** Latest NuGet search results. */
  public readonly nugetSearchResults = new Signal<NuGetSearchResult[]>([]);

  /** Installed packages (`id -> version`) for the selected target. */
  public readonly nugetInstalledPackages = new Signal<Map<string, string>>(new Map());

  /** Enriched metadata for installed packages, keyed by package id. */
  public readonly nugetInstalledMetadata = new Signal<Map<string, NuGetSearchResult>>(new Map());

  /** Currently selected package in the details pane. */
  public readonly nugetSelectedPackage = new Signal<NuGetSearchResult | undefined>(undefined);

  /** Active spinner keys (`targets`, `search`, `versions`, `install:<id>`, etc.). */
  public readonly nugetLoading = new Signal<Set<LoadingKey>>(new Set());

  /** Active toast banner in the panel. */
  public readonly nugetToast = new Signal<ToastState | undefined>(undefined);

  /** Monotonic generation guarding timed toast clears against clearing a newer toast. */
  public readonly nugetToastGeneration = new Signal<number>(0);

  /** The pending toast auto-clear. */
  public readonly nugetToastTimer = new Signal<ReturnType<typeof setTimeout> | undefined>(
    undefined,
  );

  // ── Activation handles ──

  /** Workspace-scoped memento from the current activation. */
  public readonly workspaceMemory = new Signal<vscode.Memento | undefined>(undefined);

  /** Active SharpLsp status bar item. */
  public readonly statusBar = new Signal<SharpLspStatusBar | undefined>(undefined);

  /** Active Solution Explorer tree data provider. */
  public readonly explorerProvider = new Signal<SolutionExplorerProvider | undefined>(undefined);

  /** Active profiler UI host handle. */
  public readonly profilerUi = new Signal<SharpLspProfiler | undefined>(undefined);

  /** Active formal verification UI host handle ([VERIFY-UI-EXPLORER]). */
  public readonly verifyUi = new Signal<SharpLspVerifyUi | undefined>(undefined);

  /** Registered formal verifiers advertised by the running host ([VERIFY-GENERIC-NO-IDS]). */
  public readonly verifiers = new Signal<readonly verify.Wire.VerifierInfo[]>([]);

  /** Active Test Explorer controller. */
  public readonly testController = new Signal<SharpLspTestController | undefined>(undefined);

  /** The live F# Interactive terminal used by all FSI commands. */
  public readonly fsiTerminal = new Signal<vscode.Terminal | undefined>(undefined);

  /** Active target framework selector UI. */
  public readonly targetFrameworks = new Signal<TargetFrameworkUi | undefined>(undefined);

  /** The last server context for the focused document. */
  public readonly shownFramework = new Signal<ShownFramework | undefined>(undefined);

  /** The current framework read and scheduled retry, invalidated on focus changes. */
  public readonly frameworkRead = new Signal<{
    readonly generation: number;
    readonly retry: NodeJS.Timeout | undefined;
  }>({ generation: 0, retry: undefined });

  /** Active interactive tutorial API handle. */
  public readonly tutorial = new Signal<TutorialApi | undefined>(undefined);

  /** The live progress. Written only through `record` and `resetProgress`. */
  public readonly tutorialProgress = new Signal<TutorialProgress>(EMPTY_PROGRESS);

  // ── Fix All & Code Style Rules ([FIXALL-VSCODE]) ──

  /** Live violation counts keyed by uppercase diagnostic rule ID. */
  public readonly fixAllViolations = new Signal<ReadonlyMap<string, number>>(new Map());

  /** Whether a Fix All operation is currently computing/applying. */

  constructor() {
    trackExplorerProjects(this);
  }
}
