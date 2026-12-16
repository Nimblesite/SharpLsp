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
import type { App } from './app.js';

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
    private readonly app: App,
    context: vscode.ExtensionContext,
    projectPath: string,
    projectName: string,
    getClient: () => LanguageClient | undefined,
  ) {
    this.context = context;
    this.initialProjectPath = projectPath;
    this.getClient = getClient;

    store.resetNuGetBrowserState(app, projectName);
    projectDeps.initProjectDepsStore(app, context);
    projectDeps.setTrackedProjects(app, store.nugetDependencyOwner, [projectPath]);

    log.info(app, `NuGetBrowserPanel: creating panel for ${projectName}`);
    this.panel = vscode.window.createWebviewPanel(
      'nugetBrowser',
      `NuGet: ${projectName}`,
      vscode.ViewColumn.One,
      { enableScripts: true, retainContextWhenHidden: true, localResourceRoots: [] },
    );

    const stopRender = effect(() => {
      if (this.disposed) return;
      const renderState = store.readNuGetRenderState(app);
      log.info(
        app,
        `NuGetBrowserPanel: rendering tab=${renderState.currentTab} packages=${String(renderState.searchResults.length)} installed=${String(renderState.installedPackages.size)} loading=${String(renderState.loading.size)}`,
      );
      this.panel.webview.html = buildHtml(renderState);
    });
    const stopDeps = app.projectDependencies.subscribe(() => {
      log.info(app, 'NuGetBrowserPanel: projectDependencies changed, refreshing installed');
      if (!this.syncInstalledPackagesFromTrackedProject()) {
        void this.loadInstalledPackages();
      }
    });
    const stopSolution = app.symbolsState.subscribe(() => {
      log.info(app, 'NuGetBrowserPanel: solution changed, reloading targets');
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
        log.info(app, 'NuGetBrowserPanel: panel disposed');
        this.disposed = true;
        app.nugetTargetRequest.value = undefined;
        store.clearNuGetToastTimer(app);
        for (const disposable of this.disposables) disposable.dispose();
        this.disposables.length = 0;
        projectDeps.setTrackedProjects(app, store.nugetDependencyOwner, []);
        if (app.nugetPanelInstance.peek() === this) {
          app.nugetPanelInstance.value = undefined;
        }
      }),
    );

    this.initialLoadDone = this.initialLoad();
  }

  public static open(
    app: App,
    context: vscode.ExtensionContext,
    projectPath: string,
    projectName: string,
    getClient: () => LanguageClient | undefined,
  ): NuGetBrowserPanel {
    const existing = app.nugetPanelInstance.peek();
    if (existing !== undefined) {
      log.info(app, 'NuGetBrowserPanel: reusing existing panel, revealing');
      existing.panel.reveal(vscode.ViewColumn.One);
      return existing;
    }
    log.info(app, `NuGetBrowserPanel: creating new instance for ${projectName}`);
    const created = new NuGetBrowserPanel(app, context, projectPath, projectName, getClient);
    app.nugetPanelInstance.value = created;
    return created;
  }

  public dispose(): void {
    if (this.app.nugetPanelInstance.peek() === this) {
      this.app.nugetPanelInstance.value = undefined;
    }
    this.panel.dispose();
  }

  // ── Test accessors (pure reads over centralized Signals) ────
  public async waitForInitialLoad(): Promise<InitialLoadOutcome> {
    return await this.initialLoadDone;
  }
  public getSearchResultsCount(): number {
    return this.app.nugetSearchResults.peek().length;
  }
  public getSearchResultIds(): string[] {
    return this.app.nugetSearchResults.peek().map((pkg) => pkg.id);
  }
  public getInstalledPackageIds(): string[] {
    return Array.from(this.app.nugetInstalledPackages.peek().keys());
  }
  public getSelectedPackageId(): string | undefined {
    return this.app.nugetSelectedPackage.peek()?.id;
  }
  public getCurrentTab(): 'browse' | 'installed' {
    return this.app.nugetCurrentTab.peek();
  }
  public getRenderedHtml(): string {
    return this.panel.webview.html;
  }
  public getSelectedTargetId(): string | undefined {
    return this.app.nugetSelectedTargetId.peek();
  }
  public getTargetIds(): string[] {
    return this.app.nugetTargets.peek().map((t) => t.id);
  }
  public getActiveLoadingKeys(): string[] {
    return Array.from(this.app.nugetLoading.peek());
  }
  public async simulateWebviewMessage(m: WebviewMessage): Promise<void> {
    await this.handleMessage(m);
  }

  // ── Initial load ────────────────────────────────────────────

  private async initialLoad(): Promise<InitialLoadOutcome> {
    await this.loadTargets();
    if (this.disposed) return 'unresolved';
    if (this.app.nugetSelectedTargetId.peek() === undefined) {
      log.warn(this.app, 'NuGetBrowserPanel: initial load unresolved, no target project selected');
      return 'unresolved';
    }
    await this.loadInstalledPackages();
    await this.performSearch('');
    log.info(this.app, 'NuGetBrowserPanel: initial load complete');
    return 'loaded';
  }

  private subscribeToRestoreProgress(): void {
    const lsp = this.getClient();
    if (lsp === undefined) return;
    try {
      this.disposables.push(
        lsp.onNotification('sharplsp/nuget/restoreProgress', (params: RestoreProgressParams) => {
          const outcome = restoreEffect(params);
          if (outcome.spinning) store.addNuGetLoading(this.app, outcome.key);
          else store.removeNuGetLoading(this.app, outcome.key);
          store.setNuGetToast(this.app, outcome.toast, outcome.clearMs);
        }),
      );
    } catch (err: unknown) {
      log.error(
        this.app,
        `NuGetBrowserPanel: failed to subscribe to restoreProgress: ${String(err)}`,
      );
    }
  }

  // ── Message handling ────────────────────────────────────────

  private async handleMessage(message: WebviewMessage): Promise<void> {
    log.info(this.app, `NuGetBrowserPanel: received message command=${message.command}`);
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
        await this.performSearch(this.app.nugetSearchQuery.peek());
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
    this.app.nugetTargetRequest.value = request;
    this.app.nugetTargetsLoading.value = true;
    const lsp = this.getClient();
    if (lsp === undefined) {
      this.app.nugetTargetsLoading.value = false;
      store.setNuGetToast(this.app, { kind: 'error', text: 'LSP client not available' });
      return;
    }
    const result = await loadTargetsWithDefaults(
      this.app,
      lsp,
      this.context,
      this.initialProjectPath,
    );
    if (this.app.nugetTargetRequest.peek() !== request) return;
    this.app.nugetTargetsLoading.value = false;
    this.app.nugetTargets.value = result.targets;
    this.app.nugetSelectedTargetId.value = result.selectedTargetId;
    projectDeps.setTrackedProjects(this.app, store.nugetDependencyOwner, [
      this.initialProjectPath,
      ...result.targets.map((target) => target.path),
    ]);
    if (result.error !== undefined) {
      store.setNuGetToast(this.app, {
        kind: 'error',
        text: `Failed to load targets: ${result.error}`,
      });
    }
  }

  private async handleChangeTarget(targetId: string): Promise<void> {
    if (targetId === '' || targetId === this.app.nugetSelectedTargetId.peek()) return;
    log.info(this.app, `NuGetBrowserPanel: switching target to ${targetId}`);
    this.app.nugetSelectedTargetId.value = targetId;
    await persistTargetSelection(this.context, targetId);
    store.clearNuGetTargetState(this.app);
    await this.loadInstalledPackages();
    await this.performSearch(this.app.nugetSearchQuery.peek());
  }

  // ── LSP-backed actions ──────────────────────────────────────

  private async loadInstalledPackages(): Promise<void> {
    if (this.syncInstalledPackagesFromTrackedProject()) return;
    const result = await this.loadFromServer(
      'installed',
      'Failed to load installed',
      async (lsp, target) => await fetchInstalled(this.app, lsp, target),
    );
    if (result === undefined) return;
    const next = new Map<string, string>();
    for (const pkg of result.packages) next.set(pkg.id, pkg.resolvedVersion);
    this.app.nugetInstalledPackages.value = next;
    log.info(this.app, `NuGetBrowserPanel: loaded ${String(next.size)} installed packages`);
    void this.enrichInstalled();
  }

  private async loadFromServer<T>(
    key: LoadingKey,
    errorPrefix: string,
    fetch: (lsp: LanguageClient, target: NuGetTarget) => Promise<LspResult<T>>,
  ): Promise<T | undefined> {
    const target = store.currentNuGetTarget(this.app);
    const lsp = this.getClient();
    if (target === undefined || lsp === undefined) return undefined;
    store.addNuGetLoading(this.app, key);
    const result = await fetch(lsp, target);
    store.removeNuGetLoading(this.app, key);
    if (result.ok) return result.value;
    store.setNuGetToast(this.app, { kind: 'error', text: `${errorPrefix}: ${result.error}` });
    return undefined;
  }

  private syncInstalledPackagesFromTrackedProject(): boolean {
    const target = store.currentNuGetTarget(this.app);
    if (target?.kind !== 'project') return false;
    const parsed =
      projectDeps.refreshTracked(this.app, target.path) ??
      this.app.projectDependencies.peek().get(resolvePath(target.path));
    if (parsed === undefined) return false;
    store.removeNuGetLoading(this.app, 'installed');
    if (store.replaceNuGetInstalledPackages(this.app, parsed.nugetPackages)) {
      void this.enrichInstalled();
    }
    return true;
  }

  private async enrichInstalled(): Promise<void> {
    if (this.isDisposed()) return;
    const target = store.currentNuGetTarget(this.app);
    const lsp = this.getClient();
    if (target === undefined || lsp === undefined) return;
    const ids = Array.from(this.app.nugetInstalledPackages.peek().keys());
    if (ids.length === 0) {
      store.setNuGetInstalledMetadata(this.app, new Map());
      return;
    }
    const metadata = await fetchInstalledMetadata(this.app, lsp, target, ids);
    if (this.isDisposed()) return;
    store.setNuGetInstalledMetadata(this.app, metadata);
    log.info(
      this.app,
      `NuGetBrowserPanel: enriched ${String(metadata.size)}/${String(ids.length)} installed packages`,
    );
  }

  private isDisposed(): boolean {
    return this.disposed;
  }

  private async performSearch(query: string): Promise<void> {
    this.app.nugetSearchQuery.value = query;
    const result = await this.loadFromServer(
      'search',
      'Search failed',
      async (lsp, target) => await searchPackages(this.app, lsp, target, query),
    );
    if (result === undefined) return;
    this.app.nugetSearchResults.value = result.packages;
    log.info(
      this.app,
      `NuGetBrowserPanel: search returned ${String(result.packages.length)} results`,
    );
  }

  private async handleSelectPackage(packageId: string): Promise<void> {
    const pkg = findOrSynthesizePackage(
      this.app.nugetSearchResults.peek(),
      this.app.nugetInstalledPackages.peek(),
      packageId,
    );
    if (pkg === undefined) return;
    this.app.nugetSelectedPackage.value = pkg;
    const target = store.currentNuGetTarget(this.app);
    const lsp = this.getClient();
    if (target !== undefined && lsp !== undefined && pkg.description.length === 0) {
      await enrichPackageMetadata(this.app, lsp, target, pkg);
      if (this.app.nugetSelectedPackage.peek() === pkg) this.app.nugetSelectedPackage.notify();
    }
    await this.loadPackageVersions(pkg);
  }

  private async loadPackageVersions(pkg: NuGetSearchResult): Promise<void> {
    const lsp = this.getClient();
    if (lsp === undefined) return;
    store.addNuGetLoading(this.app, 'versions');
    const result = await fetchVersions(lsp, pkg.id);
    // Drop stale version replies if the user selected another package mid-flight.
    if (this.app.nugetSelectedPackage.peek() !== pkg) return;
    store.removeNuGetLoading(this.app, 'versions');
    if (!result.ok) {
      log.error(
        this.app,
        `NuGetBrowserPanel: failed to load versions for ${pkg.id}: ${result.error}`,
      );
      return;
    }
    pkg._versions = result.value.versions.filter(
      (version) => nugetIncludePrerelease() || !version.includes('-'),
    );
    this.app.nugetSelectedPackage.notify();
  }

  private async handleInstall(packageId: string, version: string): Promise<void> {
    const target = store.currentNuGetTarget(this.app);
    const lsp = this.getClient();
    if (target === undefined || lsp === undefined) return;

    const installed = new Map(this.app.nugetInstalledPackages.peek());
    const snapshot = applyOptimisticInstall(
      installed,
      this.app.nugetSearchResults.peek(),
      packageId,
      version,
    );
    this.app.nugetInstalledPackages.value = installed;
    const installLoadKey = installKey(packageId);
    store.addNuGetLoading(this.app, installLoadKey);
    store.setNuGetToast(this.app, {
      kind: 'info',
      text: buildInstallToast(target, packageId, version),
    });

    const result = await installPackage(this.app, lsp, target, packageId, version);
    store.removeNuGetLoading(this.app, installLoadKey);

    if (
      showMutationResult(result, 'install', packageId, (toast, clearMs) => {
        store.setNuGetToast(this.app, toast, clearMs);
      })
    ) {
      await this.loadInstalledPackages();
    } else {
      const reverted = new Map(this.app.nugetInstalledPackages.peek());
      revertOptimisticInstall(reverted, packageId, snapshot);
      this.app.nugetInstalledPackages.value = reverted;
    }
  }

  private async handleUninstall(packageId: string): Promise<void> {
    const target = store.currentNuGetTarget(this.app);
    const lsp = this.getClient();
    if (target === undefined || lsp === undefined) return;

    const installed = new Map(this.app.nugetInstalledPackages.peek());
    const snapshot = applyOptimisticUninstall(
      installed,
      this.app.nugetSearchResults.peek(),
      packageId,
    );
    this.app.nugetInstalledPackages.value = installed;
    const uninstallLoadKey = uninstallKey(packageId);
    store.addNuGetLoading(this.app, uninstallLoadKey);
    store.setNuGetToast(this.app, { kind: 'info', text: buildUninstallToast(target, packageId) });

    const result = await uninstallPackage(this.app, lsp, target, packageId);
    store.removeNuGetLoading(this.app, uninstallLoadKey);

    if (
      showMutationResult(result, 'uninstall', packageId, (toast, clearMs) => {
        store.setNuGetToast(this.app, toast, clearMs);
      })
    ) {
      await this.loadInstalledPackages();
    } else {
      const reverted = new Map(this.app.nugetInstalledPackages.peek());
      revertOptimisticUninstall(reverted, packageId, snapshot);
      this.app.nugetInstalledPackages.value = reverted;
    }
  }

  private async handleUpdate(packageId: string, version?: string): Promise<void> {
    const target = store.currentNuGetTarget(this.app);
    const lsp = this.getClient();
    if (target === undefined || lsp === undefined) return;
    if (await runBrowserUpdate(this.app, lsp, target, packageId, version)) {
      await this.loadInstalledPackages();
    }
  }

  private async handleSwitchTab(tabValue: string): Promise<void> {
    const nextTab = tabValue === 'installed' ? 'installed' : 'browse';
    this.app.nugetCurrentTab.value = nextTab;
    if (nextTab === 'installed') await this.loadInstalledPackages();
  }
}

function str(value: unknown, defaultValue = ''): string {
  return typeof value === 'string' ? value : defaultValue;
}
