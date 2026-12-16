/**
 * Centralized reactive Signals store for the NuGet Browser webview
 * ([VSCODE-REACTIVITY-STATE], [VSCODE-REACTIVITY-SURFACES-NUGET]).
 */
import type { RenderState, ToastState } from './html.js';
import type { LoadingKey, NuGetSearchResult, NuGetTarget } from './types.js';
import type { App } from '../app.js';
export const nugetDependencyOwner = Symbol();

/** Currently selected `NuGetTarget`, derived from centralized Signals. */
export function currentNuGetTarget(app: App): NuGetTarget | undefined {
  const id = app.nugetSelectedTargetId.peek();
  return app.nugetTargets.peek().find((t) => t.id === id);
}

/** Add a loading spinner key reactively. */
export function addNuGetLoading(app: App, key: LoadingKey): void {
  const next = new Set(app.nugetLoading.peek());
  if (next.has(key)) return;
  next.add(key);
  app.nugetLoading.value = next;
}

/** Remove a loading spinner key reactively; returns whether it was present. */
export function removeNuGetLoading(app: App, key: LoadingKey): boolean {
  const current = app.nugetLoading.peek();
  if (!current.has(key)) return false;
  const next = new Set(current);
  next.delete(key);
  app.nugetLoading.value = next;
  return true;
}

/** Publish a toast banner with optional generation-guarded auto-clear. */
export function setNuGetToast(app: App, toast: ToastState | undefined, clearMs?: number): void {
  clearNuGetToastTimer(app);
  const generation = app.nugetToastGeneration.peek() + 1;
  app.nugetToastGeneration.value = generation;
  app.nugetToast.value = toast;
  if (toast === undefined || clearMs === undefined) return;
  app.nugetToastTimer.value = setTimeout(() => {
    app.nugetToastTimer.value = undefined;
    if (app.nugetToastGeneration.peek() === generation) {
      app.nugetToast.value = undefined;
    }
  }, clearMs);
}

/** Cancel any pending toast auto-clear timer. */
export function clearNuGetToastTimer(app: App): void {
  const timer = app.nugetToastTimer.peek();
  if (timer === undefined) return;
  clearTimeout(timer);
  app.nugetToastTimer.value = undefined;
}

/** Clear target-scoped results when switching target projects. */
export function clearNuGetTargetState(app: App): void {
  app.nugetInstalledPackages.value = new Map();
  app.nugetInstalledMetadata.value = new Map();
  app.nugetSearchResults.value = [];
  app.nugetSelectedPackage.value = undefined;
}

/** Publish enriched metadata for the current installed packages. */
export function setNuGetInstalledMetadata(
  app: App,
  metadata: Map<string, NuGetSearchResult>,
): void {
  app.nugetInstalledMetadata.value = metadata;
}

/** Replace installed packages when changed; returns whether the map changed. */
export function replaceNuGetInstalledPackages(
  app: App,
  packages: readonly { readonly name: string; readonly version: string }[],
): boolean {
  const current = app.nugetInstalledPackages.peek();
  if (
    current.size === packages.length &&
    packages.every((pkg) => current.get(pkg.name) === pkg.version)
  ) {
    return false;
  }
  const next = new Map<string, string>();
  for (const pkg of packages) next.set(pkg.name, pkg.version);
  app.nugetInstalledPackages.value = next;
  return true;
}

/** Reset every NuGet Browser signal for a fresh panel session or disposal. */
export function resetNuGetBrowserState(app: App, projectName = ''): void {
  clearNuGetToastTimer(app);
  app.nugetToastGeneration.value = app.nugetToastGeneration.peek() + 1;
  app.nugetProjectName.value = projectName;
  app.nugetTargets.value = [];
  app.nugetTargetsLoading.value = false;
  app.nugetTargetRequest.value = undefined;
  app.nugetSelectedTargetId.value = undefined;
  app.nugetCurrentTab.value = 'browse';
  app.nugetSearchQuery.value = '';
  app.nugetSearchResults.value = [];
  app.nugetInstalledPackages.value = new Map();
  app.nugetInstalledMetadata.value = new Map();
  app.nugetSelectedPackage.value = undefined;
  app.nugetLoading.value = new Set();
  app.nugetToast.value = undefined;
}

/** Read every centralized Signal into a `RenderState` (subscribes the active `effect()`). */
export function readNuGetRenderState(app: App): RenderState {
  return {
    projectName: app.nugetProjectName.value,
    currentTab: app.nugetCurrentTab.value,
    currentSearchQuery: app.nugetSearchQuery.value,
    targets: app.nugetTargets.value,
    selectedTargetId: app.nugetSelectedTargetId.value,
    targetsLoading: app.nugetTargetsLoading.value,
    searchResults: app.nugetSearchResults.value,
    installedPackages: app.nugetInstalledPackages.value,
    installedMetadata: app.nugetInstalledMetadata.value,
    selectedPackage: app.nugetSelectedPackage.value,
    loading: app.nugetLoading.value,
    toast: app.nugetToast.value,
  };
}
