// Implements the editor boundary in [NUGET-WEBVIEW-EXTENSION] and
// [VSCODE-REACTIVITY-SURFACES-NUGET]. All state lives in centralized Signals
// (`nuget-browser/store.ts`), and ONE `effect()` paints the webview HTML.
import * as vscode from 'vscode';
import { type LanguageClient } from 'vscode-languageclient/node';
import { nugetIncludePrerelease } from './config.js';
import * as log from './log.js';
import { buildHtml } from './nuget-browser/html.js';
import {
  fetchInstalled,
  fetchVersions,
  installPackage,
  type LspResult,
  searchPackages,
  uninstallPackage,
} from './nuget-browser/lsp.js';
import {
  applyOptimisticInstall,
  applyOptimisticUninstall,
  buildInstallToast,
  buildUninstallToast,
  enrichPackageMetadata,
  fetchInstalledMetadata,
  findOrSynthesizePackage,
  revertOptimisticInstall,
  revertOptimisticUninstall,
} from './nuget-browser/mutate.js';
import { showMutationResult } from './nuget-browser/mutation-result.js';
import { restoreEffect } from './nuget-browser/restore-progress.js';
import * as store from './nuget-browser/store.js';
import { loadTargetsWithDefaults, persistTargetSelection } from './nuget-browser/target-store.js';
import {
  type InitialLoadOutcome,
  installKey,
  type LoadingKey,
  type NuGetSearchResult,
  type NuGetTarget,
  type RestoreProgressParams,
  uninstallKey,
  type WebviewMessage,
} from './nuget-browser/types.js';
import { runBrowserUpdate } from './nuget-update.js';
import { resolvePath } from './paths';
import * as projectDeps from './project-deps-store.js';
import { effect } from './signals.js';
import * as solutionState from './state.js';

export type {
  InitialLoadOutcome,
  NuGetSearchResult,
  WebviewMessage,
} from './nuget-browser/types.js';

export class NuGetBrowserPanel {
  private readonly panel: vscode.WebviewPanel;
  private readonly context: vscode.ExtensionContext;
  private readonly initialProjectPath: string;
  private readonly getClient: () => LanguageClient | undefined;
  private readonly disposables: vscode.Disposable[] = [];
  private readonly initialLoadDone: Promise<InitialLoadOutcome>;
  private disposed = false;

  private constructor(
    context: vscode.ExtensionContext,
    projectPath: string,
    projectName: string,
    getClient: () => LanguageClient | undefined,
  ) {
    this.context = context;
    this.initialProjectPath = projectPath;
    this.getClient = getClient;

    store.resetNuGetBrowserState(projectName);
    projectDeps.initProjectDepsStore(context);
    projectDeps.setTrackedProjects(store.nugetDependencyOwner, [projectPath]);

    log.info(`NuGetBrowserPanel: creating panel for ${projectName}`);
    this.panel = vscode.window.createWebviewPanel(
      'nugetBrowser',
      `NuGet: ${projectName}`,
      vscode.ViewColumn.One,
      { enableScripts: true, retainContextWhenHidden: true, localResourceRoots: [] },
    );

    const stopRender = effect(() => {
      if (this.disposed) return;
      const renderState = store.readNuGetRenderState();
      log.info(
        `NuGetBrowserPanel: rendering tab=${renderState.currentTab} packages=${String(renderState.searchResults.length)} installed=${String(renderState.installedPackages.size)} loading=${String(renderState.loading.size)}`,
      );
      this.panel.webview.html = buildHtml(renderState);
    });
    const stopDeps = projectDeps.projectDependencies.subscribe(() => {
      log.info('NuGetBrowserPanel: projectDependencies changed, refreshing installed');
      if (!this.syncInstalledPackagesFromTrackedProject()) {
        void this.loadInstalledPackages();
      }
    });
    const stopSolution = solutionState.symbolsState.subscribe(() => {
      log.info('NuGetBrowserPanel: solution changed, reloading targets');
      void this.loadTargets();
    });

    this.disposables.push(
      new vscode.Disposable(stopRender),
      new vscode.Disposable(stopDeps),
      new vscode.Disposable(stopSolution),
      this.panel.webview.onDidReceiveMessage((message: WebviewMessage) => {
        void this.handleMessage(message);
      }),
    );
    this.subscribeToRestoreProgress();

    this.context.subscriptions.push(
      this.panel.onDidDispose(() => {
        log.info('NuGetBrowserPanel: panel disposed');
        this.disposed = true;
        store.nugetTargetRequest.value = undefined;
        store.clearNuGetToastTimer();
        for (const disposable of this.disposables) disposable.dispose();
        this.disposables.length = 0;
        projectDeps.setTrackedProjects(store.nugetDependencyOwner, []);
        if (store.nugetPanelInstance.peek() === this) {
          store.nugetPanelInstance.value = undefined;
        }
      }),
    );

    this.initialLoadDone = this.initialLoad();
  }

  public static open(
    context: vscode.ExtensionContext,
    projectPath: string,
    projectName: string,
    getClient: () => LanguageClient | undefined,
  ): NuGetBrowserPanel {
    const existing = store.nugetPanelInstance.peek();
    if (existing !== undefined) {
      log.info('NuGetBrowserPanel: reusing existing panel, revealing');
      existing.panel.reveal(vscode.ViewColumn.One);
      return existing;
    }
    log.info(`NuGetBrowserPanel: creating new instance for ${projectName}`);
    const created = new NuGetBrowserPanel(context, projectPath, projectName, getClient);
    store.nugetPanelInstance.value = created;
    return created;
  }

  public dispose(): void {
    if (store.nugetPanelInstance.peek() === this) {
      store.nugetPanelInstance.value = undefined;
    }
    this.panel.dispose();
  }

  // ── Test accessors (pure reads over centralized Signals) ────
  public async waitForInitialLoad(): Promise<InitialLoadOutcome> {
    return await this.initialLoadDone;
  }
  public getSearchResultsCount(): number {
    return store.nugetSearchResults.peek().length;
  }
  public getSearchResultIds(): string[] {
    return store.nugetSearchResults.peek().map((pkg) => pkg.id);
  }
  public getInstalledPackageIds(): string[] {
    return Array.from(store.nugetInstalledPackages.peek().keys());
  }
  public getSelectedPackageId(): string | undefined {
    return store.nugetSelectedPackage.peek()?.id;
  }
  public getCurrentTab(): 'browse' | 'installed' {
    return store.nugetCurrentTab.peek();
  }
  public getRenderedHtml(): string {
    return this.panel.webview.html;
  }
  public getSelectedTargetId(): string | undefined {
    return store.nugetSelectedTargetId.peek();
  }
  public getTargetIds(): string[] {
    return store.nugetTargets.peek().map((t) => t.id);
  }
  public getActiveLoadingKeys(): string[] {
    return Array.from(store.nugetLoading.peek());
  }
  public async simulateWebviewMessage(m: WebviewMessage): Promise<void> {
    await this.handleMessage(m);
  }

  // ── Initial load ────────────────────────────────────────────

  private async initialLoad(): Promise<InitialLoadOutcome> {
    await this.loadTargets();
    if (this.disposed) return 'unresolved';
    if (store.nugetSelectedTargetId.peek() === undefined) {
      log.warn('NuGetBrowserPanel: initial load unresolved, no target project selected');
      return 'unresolved';
    }
    await this.loadInstalledPackages();
    await this.performSearch('');
    log.info('NuGetBrowserPanel: initial load complete');
    return 'loaded';
  }

  private subscribeToRestoreProgress(): void {
    const lsp = this.getClient();
    if (lsp === undefined) return;
    try {
      this.disposables.push(
        lsp.onNotification('sharplsp/nuget/restoreProgress', (params: RestoreProgressParams) => {
          const outcome = restoreEffect(params);
          if (outcome.spinning) store.addNuGetLoading(outcome.key);
          else store.removeNuGetLoading(outcome.key);
          store.setNuGetToast(outcome.toast, outcome.clearMs);
        }),
      );
    } catch (err: unknown) {
      log.error(`NuGetBrowserPanel: failed to subscribe to restoreProgress: ${String(err)}`);
    }
  }

  // ── Message handling ────────────────────────────────────────

  private async handleMessage(message: WebviewMessage): Promise<void> {
    log.info(`NuGetBrowserPanel: received message command=${message.command}`);
    const data = message.data;
    switch (message.command) {
      case 'search':
        await this.performSearch(str(data?.query));
        break;
      case 'selectPackage':
        await this.handleSelectPackage(str(data?.packageId));
        break;
      case 'install':
        await this.handleInstall(str(data?.packageId), str(data?.version));
        break;
      case 'update':
        await this.handleUpdate(str(data?.packageId));
        break;
      case 'uninstall':
        await this.handleUninstall(str(data?.packageId));
        break;
      case 'changeVersion':
        await this.handleUpdate(str(data?.packageId), str(data?.version));
        break;
      case 'switchTab':
        await this.handleSwitchTab(str(data?.tab, 'browse'));
        break;
      case 'changeTarget':
        await this.handleChangeTarget(str(data?.targetId));
        break;
      case 'refresh':
        await this.loadInstalledPackages();
        await this.performSearch(store.nugetSearchQuery.peek());
        break;
      case 'openExternal': {
        const url = str(data?.url);
        if (url.length > 0) void vscode.env.openExternal(vscode.Uri.parse(url));
        break;
      }
    }
  }

  // ── Targets ─────────────────────────────────────────────────

  private async loadTargets(): Promise<void> {
    const request = Symbol();
    store.nugetTargetRequest.value = request;
    store.nugetTargetsLoading.value = true;
    const lsp = this.getClient();
    if (lsp === undefined) {
      store.nugetTargetsLoading.value = false;
      store.setNuGetToast({ kind: 'error', text: 'LSP client not available' });
      return;
    }
    const result = await loadTargetsWithDefaults(lsp, this.context, this.initialProjectPath);
    if (store.nugetTargetRequest.peek() !== request) return;
    store.nugetTargetsLoading.value = false;
    store.nugetTargets.value = result.targets;
    store.nugetSelectedTargetId.value = result.selectedTargetId;
    projectDeps.setTrackedProjects(store.nugetDependencyOwner, [
      this.initialProjectPath,
      ...result.targets.map((target) => target.path),
    ]);
    if (result.error !== undefined) {
      store.setNuGetToast({ kind: 'error', text: `Failed to load targets: ${result.error}` });
    }
  }

  private async handleChangeTarget(targetId: string): Promise<void> {
    if (targetId === '' || targetId === store.nugetSelectedTargetId.peek()) return;
    log.info(`NuGetBrowserPanel: switching target to ${targetId}`);
    store.nugetSelectedTargetId.value = targetId;
    await persistTargetSelection(this.context, targetId);
    store.clearNuGetTargetState();
    await this.loadInstalledPackages();
    await this.performSearch(store.nugetSearchQuery.peek());
  }

  // ── LSP-backed actions ──────────────────────────────────────

  private async loadInstalledPackages(): Promise<void> {
    if (this.syncInstalledPackagesFromTrackedProject()) return;
    const result = await this.loadFromServer(
      'installed',
      'Failed to load installed',
      async (lsp, target) => await fetchInstalled(lsp, target),
    );
    if (result === undefined) return;
    const next = new Map<string, string>();
    for (const pkg of result.packages) next.set(pkg.id, pkg.resolvedVersion);
    store.nugetInstalledPackages.value = next;
    log.info(`NuGetBrowserPanel: loaded ${String(next.size)} installed packages`);
    void this.enrichInstalled();
  }

  private async loadFromServer<T>(
    key: LoadingKey,
    errorPrefix: string,
    fetch: (lsp: LanguageClient, target: NuGetTarget) => Promise<LspResult<T>>,
  ): Promise<T | undefined> {
    const target = store.currentNuGetTarget();
    const lsp = this.getClient();
    if (target === undefined || lsp === undefined) return undefined;
    store.addNuGetLoading(key);
    const result = await fetch(lsp, target);
    store.removeNuGetLoading(key);
    if (result.ok) return result.value;
    store.setNuGetToast({ kind: 'error', text: `${errorPrefix}: ${result.error}` });
    return undefined;
  }

  private syncInstalledPackagesFromTrackedProject(): boolean {
    const target = store.currentNuGetTarget();
    if (target?.kind !== 'project') return false;
    const parsed =
      projectDeps.refreshTracked(target.path) ??
      projectDeps.projectDependencies.peek().get(resolvePath(target.path));
    if (parsed === undefined) return false;
    store.removeNuGetLoading('installed');
    if (store.replaceNuGetInstalledPackages(parsed.nugetPackages)) {
      void this.enrichInstalled();
    }
    return true;
  }

  private async enrichInstalled(): Promise<void> {
    if (this.isDisposed()) return;
    const target = store.currentNuGetTarget();
    const lsp = this.getClient();
    if (target === undefined || lsp === undefined) return;
    const ids = Array.from(store.nugetInstalledPackages.peek().keys());
    if (ids.length === 0) {
      store.setNuGetInstalledMetadata(new Map());
      return;
    }
    const metadata = await fetchInstalledMetadata(lsp, target, ids);
    if (this.isDisposed()) return;
    store.setNuGetInstalledMetadata(metadata);
    log.info(
      `NuGetBrowserPanel: enriched ${String(metadata.size)}/${String(ids.length)} installed packages`,
    );
  }

  private isDisposed(): boolean {
    return this.disposed;
  }

  private async performSearch(query: string): Promise<void> {
    store.nugetSearchQuery.value = query;
    const result = await this.loadFromServer(
      'search',
      'Search failed',
      async (lsp, target) => await searchPackages(lsp, target, query),
    );
    if (result === undefined) return;
    store.nugetSearchResults.value = result.packages;
    log.info(`NuGetBrowserPanel: search returned ${String(result.packages.length)} results`);
  }

  private async handleSelectPackage(packageId: string): Promise<void> {
    const pkg = findOrSynthesizePackage(
      store.nugetSearchResults.peek(),
      store.nugetInstalledPackages.peek(),
      packageId,
    );
    if (pkg === undefined) return;
    store.nugetSelectedPackage.value = pkg;
    const target = store.currentNuGetTarget();
    const lsp = this.getClient();
    if (target !== undefined && lsp !== undefined && pkg.description.length === 0) {
      await enrichPackageMetadata(lsp, target, pkg);
      if (store.nugetSelectedPackage.peek() === pkg) store.nugetSelectedPackage.notify();
    }
    await this.loadPackageVersions(pkg);
  }

  private async loadPackageVersions(pkg: NuGetSearchResult): Promise<void> {
    const lsp = this.getClient();
    if (lsp === undefined) return;
    store.addNuGetLoading('versions');
    const result = await fetchVersions(lsp, pkg.id);
    // Drop stale version replies if the user selected another package mid-flight.
    if (store.nugetSelectedPackage.peek() !== pkg) return;
    store.removeNuGetLoading('versions');
    if (!result.ok) {
      log.error(`NuGetBrowserPanel: failed to load versions for ${pkg.id}: ${result.error}`);
      return;
    }
    pkg._versions = result.value.versions.filter(
      (version) => nugetIncludePrerelease() || !version.includes('-'),
    );
    store.nugetSelectedPackage.notify();
  }

  private async handleInstall(packageId: string, version: string): Promise<void> {
    const target = store.currentNuGetTarget();
    const lsp = this.getClient();
    if (target === undefined || lsp === undefined) return;

    const installed = new Map(store.nugetInstalledPackages.peek());
    const snapshot = applyOptimisticInstall(
      installed,
      store.nugetSearchResults.peek(),
      packageId,
      version,
    );
    store.nugetInstalledPackages.value = installed;
    const installLoadKey = installKey(packageId);
    store.addNuGetLoading(installLoadKey);
    store.setNuGetToast({ kind: 'info', text: buildInstallToast(target, packageId, version) });

    const result = await installPackage(lsp, target, packageId, version);
    store.removeNuGetLoading(installLoadKey);

    if (showMutationResult(result, 'install', packageId, store.setNuGetToast)) {
      await this.loadInstalledPackages();
    } else {
      const reverted = new Map(store.nugetInstalledPackages.peek());
      revertOptimisticInstall(reverted, packageId, snapshot);
      store.nugetInstalledPackages.value = reverted;
    }
  }

  private async handleUninstall(packageId: string): Promise<void> {
    const target = store.currentNuGetTarget();
    const lsp = this.getClient();
    if (target === undefined || lsp === undefined) return;

    const installed = new Map(store.nugetInstalledPackages.peek());
    const snapshot = applyOptimisticUninstall(
      installed,
      store.nugetSearchResults.peek(),
      packageId,
    );
    store.nugetInstalledPackages.value = installed;
    const uninstallLoadKey = uninstallKey(packageId);
    store.addNuGetLoading(uninstallLoadKey);
    store.setNuGetToast({ kind: 'info', text: buildUninstallToast(target, packageId) });

    const result = await uninstallPackage(lsp, target, packageId);
    store.removeNuGetLoading(uninstallLoadKey);

    if (showMutationResult(result, 'uninstall', packageId, store.setNuGetToast)) {
      await this.loadInstalledPackages();
    } else {
      const reverted = new Map(store.nugetInstalledPackages.peek());
      revertOptimisticUninstall(reverted, packageId, snapshot);
      store.nugetInstalledPackages.value = reverted;
    }
  }

  private async handleUpdate(packageId: string, version?: string): Promise<void> {
    const target = store.currentNuGetTarget();
    const lsp = this.getClient();
    if (target === undefined || lsp === undefined) return;
    if (await runBrowserUpdate(lsp, target, packageId, version)) {
      await this.loadInstalledPackages();
    }
  }

  private async handleSwitchTab(tabValue: string): Promise<void> {
    const nextTab = tabValue === 'installed' ? 'installed' : 'browse';
    store.nugetCurrentTab.value = nextTab;
    if (nextTab === 'installed') await this.loadInstalledPackages();
  }
}

function str(value: unknown, defaultValue = ''): string {
  return typeof value === 'string' ? value : defaultValue;
}
