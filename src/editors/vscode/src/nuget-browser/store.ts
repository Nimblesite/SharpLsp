/**
 * Centralized reactive Signals store for the NuGet Browser webview
 * ([VSCODE-REACTIVITY-STATE], [VSCODE-REACTIVITY-SURFACES-NUGET]).
 */
import { Signal } from '../signals.js';
import type { NuGetBrowserPanel } from '../nuget-browser.js';
import type { RenderState, ToastState } from './html.js';
import type { LoadingKey, NuGetSearchResult, NuGetTarget } from './types.js';

/** Active singleton NuGet Browser panel instance, if open. */
export const nugetPanelInstance = new Signal<NuGetBrowserPanel | undefined>(undefined);

/** Display name of the initial project the panel was opened for. */
export const nugetProjectName = new Signal<string>('');

/** Available target projects / Directory.Packages.props in the solution. */
export const nugetTargets = new Signal<NuGetTarget[]>([]);

/** Whether targets are currently loading from the LSP server. */
export const nugetTargetsLoading = new Signal<boolean>(false);
export const nugetTargetRequest = new Signal<symbol | undefined>(undefined);
export const nugetDependencyOwner = Symbol();

/** Selected target id in the target picker. */
export const nugetSelectedTargetId = new Signal<string | undefined>(undefined);

/** Active tab (`browse` | `installed`). */
export const nugetCurrentTab = new Signal<'browse' | 'installed'>('browse');

/** Latest search input query string. */
export const nugetSearchQuery = new Signal<string>('');

/** Latest NuGet search results. */
export const nugetSearchResults = new Signal<NuGetSearchResult[]>([]);

/** Installed packages (`id -> version`) for the selected target. */
export const nugetInstalledPackages = new Signal<Map<string, string>>(new Map());

/** Enriched metadata for installed packages, keyed by package id. */
export const nugetInstalledMetadata = new Signal<Map<string, NuGetSearchResult>>(new Map());

/** Currently selected package in the details pane. */
export const nugetSelectedPackage = new Signal<NuGetSearchResult | undefined>(undefined);

/** Active spinner keys (`targets`, `search`, `versions`, `install:<id>`, etc.). */
export const nugetLoading = new Signal<Set<LoadingKey>>(new Set());

/** Active toast banner in the panel. */
export const nugetToast = new Signal<ToastState | undefined>(undefined);

/** Monotonic generation guarding timed toast clears against clearing a newer toast. */
export const nugetToastGeneration = new Signal<number>(0);

const toastTimer = new Signal<ReturnType<typeof setTimeout> | undefined>(undefined);

/** Currently selected `NuGetTarget`, derived from centralized Signals. */
export function currentNuGetTarget(): NuGetTarget | undefined {
  const id = nugetSelectedTargetId.peek();
  return nugetTargets.peek().find((t) => t.id === id);
}

/** Add a loading spinner key reactively. */
export function addNuGetLoading(key: LoadingKey): void {
  const next = new Set(nugetLoading.peek());
  if (next.has(key)) return;
  next.add(key);
  nugetLoading.value = next;
}

/** Remove a loading spinner key reactively; returns whether it was present. */
export function removeNuGetLoading(key: LoadingKey): boolean {
  const current = nugetLoading.peek();
  if (!current.has(key)) return false;
  const next = new Set(current);
  next.delete(key);
  nugetLoading.value = next;
  return true;
}

/** Publish a toast banner with optional generation-guarded auto-clear. */
export function setNuGetToast(toast: ToastState | undefined, clearMs?: number): void {
  clearNuGetToastTimer();
  const generation = nugetToastGeneration.peek() + 1;
  nugetToastGeneration.value = generation;
  nugetToast.value = toast;
  if (toast === undefined || clearMs === undefined) return;
  toastTimer.value = setTimeout(() => {
    toastTimer.value = undefined;
    if (nugetToastGeneration.peek() === generation) {
      nugetToast.value = undefined;
    }
  }, clearMs);
}

/** Cancel any pending toast auto-clear timer. */
export function clearNuGetToastTimer(): void {
  const timer = toastTimer.peek();
  if (timer === undefined) return;
  clearTimeout(timer);
  toastTimer.value = undefined;
}

/** Clear target-scoped results when switching target projects. */
export function clearNuGetTargetState(): void {
  nugetInstalledPackages.value = new Map();
  nugetInstalledMetadata.value = new Map();
  nugetSearchResults.value = [];
  nugetSelectedPackage.value = undefined;
}

/** Publish enriched metadata for the current installed packages. */
export function setNuGetInstalledMetadata(metadata: Map<string, NuGetSearchResult>): void {
  nugetInstalledMetadata.value = metadata;
}

/** Replace installed packages when changed; returns whether the map changed. */
export function replaceNuGetInstalledPackages(
  packages: readonly { readonly name: string; readonly version: string }[],
): boolean {
  const current = nugetInstalledPackages.peek();
  if (
    current.size === packages.length &&
    packages.every((pkg) => current.get(pkg.name) === pkg.version)
  ) {
    return false;
  }
  const next = new Map<string, string>();
  for (const pkg of packages) next.set(pkg.name, pkg.version);
  nugetInstalledPackages.value = next;
  return true;
}

/** Reset every NuGet Browser signal for a fresh panel session or disposal. */
export function resetNuGetBrowserState(projectName = ''): void {
  clearNuGetToastTimer();
  nugetToastGeneration.value = nugetToastGeneration.peek() + 1;
  nugetProjectName.value = projectName;
  nugetTargets.value = [];
  nugetTargetsLoading.value = false;
  nugetTargetRequest.value = undefined;
  nugetSelectedTargetId.value = undefined;
  nugetCurrentTab.value = 'browse';
  nugetSearchQuery.value = '';
  nugetSearchResults.value = [];
  nugetInstalledPackages.value = new Map();
  nugetInstalledMetadata.value = new Map();
  nugetSelectedPackage.value = undefined;
  nugetLoading.value = new Set();
  nugetToast.value = undefined;
}

/** Read every centralized Signal into a `RenderState` (subscribes the active `effect()`). */
export function readNuGetRenderState(): RenderState {
  return {
    projectName: nugetProjectName.value,
    currentTab: nugetCurrentTab.value,
    currentSearchQuery: nugetSearchQuery.value,
    targets: nugetTargets.value,
    selectedTargetId: nugetSelectedTargetId.value,
    targetsLoading: nugetTargetsLoading.value,
    searchResults: nugetSearchResults.value,
    installedPackages: nugetInstalledPackages.value,
    installedMetadata: nugetInstalledMetadata.value,
    selectedPackage: nugetSelectedPackage.value,
    loading: nugetLoading.value,
    toast: nugetToast.value,
  };
}
