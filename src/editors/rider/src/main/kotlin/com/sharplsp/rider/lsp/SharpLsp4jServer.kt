package com.sharplsp.rider.lsp

import org.eclipse.lsp4j.jsonrpc.services.JsonRequest
import org.eclipse.lsp4j.services.LanguageServer
import java.util.concurrent.CompletableFuture

/**
 * Custom LSP server interface for sharplsp's sharplsp/ extensions.
 *
 * JetBrains's LSP API lets us override `LspServerDescriptor.lsp4jServerClass`
 * with a subinterface of [LanguageServer] that adds `@JsonRequest` methods.
 * Method names match exactly what the Rust host in `src/sharplsp/src/main.rs` routes
 * under `handle_custom_request()`.
 *
 * All DTO fields are camelCase to match the Rust wire format — no Gson
 * `@SerializedName` needed because the names already line up, and we'd
 * rather not take a transitive dependency on a specific Gson version.
 * Implements [RIDER-LSP-INTERFACE].
 */
interface SharpLsp4jServer : LanguageServer {
    @JsonRequest("sharplsp/workspaceSymbols")
    fun workspaceSymbols(
        params: WorkspaceSymbolsParams,
    ): CompletableFuture<WorkspaceSymbolsResponse>

    @JsonRequest("sharplsp/nuget/installed")
    fun nugetInstalled(
        params: NuGetInstalledParams,
    ): CompletableFuture<NuGetInstalledResponse>

    @JsonRequest("sharplsp/nuget/targets")
    fun nugetTargets(
        params: NuGetTargetsParams,
    ): CompletableFuture<NuGetTargetsResponse>

    @JsonRequest("sharplsp/nuget/search")
    fun nugetSearch(
        params: NuGetSearchParams,
    ): CompletableFuture<NuGetSearchResponse>

    @JsonRequest("sharplsp/nuget/versions")
    fun nugetVersions(
        params: NuGetVersionsParams,
    ): CompletableFuture<NuGetVersionsResponse>

    @JsonRequest("sharplsp/nuget/install")
    fun nugetInstall(
        params: NuGetInstallParams,
    ): CompletableFuture<NuGetInstallResponse>

    @JsonRequest("sharplsp/nuget/uninstall")
    fun nugetUninstall(
        params: NuGetUninstallParams,
    ): CompletableFuture<NuGetUninstallResponse>

    @JsonRequest("sharplsp/loadSolution")
    fun loadSolution(
        params: LoadSolutionParams,
    ): CompletableFuture<LoadSolutionResponse>
}

// ── DTOs ────────────────────────────────────────────────────────

data class WorkspaceSymbolsParams(
    val solution: String,
)

data class WorkspaceSymbolsResponse(
    val projects: List<ProjectNode> = emptyList(),
)

data class ProjectNode(
    val name: String,
    val path: String,
    val symbols: List<FileSymbol> = emptyList(),
)

data class FileSymbol(
    val file: String,
    val symbols: List<SymbolNode> = emptyList(),
)

data class SymbolNode(
    val name: String,
    val kind: String,
    val detail: String? = null,
    val access: String? = null,
    val range: SymbolRange,
    val children: List<SymbolNode> = emptyList(),
)

data class SymbolRange(
    val start: SymbolPosition,
    val end: SymbolPosition,
)

data class SymbolPosition(
    val line: Int,
    val character: Int,
)

data class NuGetInstalledParams(
    val target: NuGetTarget,
)

data class NuGetInstalledResponse(
    val packages: List<InstalledPackage> = emptyList(),
)

data class InstalledPackage(
    val id: String,
    val requestedVersion: String,
    val resolvedVersion: String,
)

data class NuGetTargetsParams(
    val workspaceRoot: String,
)

data class NuGetTargetsResponse(
    val targets: List<NuGetTarget> = emptyList(),
    val defaultTargetId: String? = null,
    val cpmEnabled: Boolean = false,
    val cpmFile: String? = null,
)

data class NuGetTarget(
    val id: String,
    val kind: String,
    val displayName: String,
    val path: String,
    val language: String? = null,
    val framework: List<String> = emptyList(),
) {
    companion object {
        /** The project-kind target for the `.csproj` or `.fsproj` at [path]. */
        fun ofProject(path: String) = NuGetTarget(
            id = path,
            kind = "project",
            displayName = java.io.File(path).name,
            path = path,
            language = if (path.endsWith(".fsproj", ignoreCase = true)) "fsharp" else "csharp",
        )
    }
}

data class LoadSolutionParams(
    val solutionPath: String,
)

data class LoadSolutionResponse(
    val success: Boolean,
)

// ── sharplsp/nuget/search ──────────────────────────────────────────

data class NuGetSearchParams(
    val query: String,
    val target: NuGetTarget,
    val prerelease: Boolean = false,
    val take: Int = 50,
    val skip: Int = 0,
)

data class NuGetSearchResponse(
    val packages: List<PackageInfo> = emptyList(),
    val totalHits: Long = 0,
)

data class PackageInfo(
    val id: String,
    val version: String,
    val description: String = "",
    val authors: String = "",
    val iconUrl: String? = null,
    val licenseUrl: String? = null,
    val projectUrl: String? = null,
    val published: String? = null,
    val downloadCount: Long = 0,
    val tags: List<String> = emptyList(),
    val isInstalled: Boolean = false,
    val installedVersion: String? = null,
)

// ── sharplsp/nuget/versions ────────────────────────────────────────

data class NuGetVersionsParams(
    val packageId: String,
)

data class NuGetVersionsResponse(
    val versions: List<String> = emptyList(),
)

// ── sharplsp/nuget/install ─────────────────────────────────────────

data class NuGetInstallParams(
    val target: NuGetTarget,
    val packageId: String,
    val version: String,
)

data class NuGetInstallResponse(
    val success: Boolean,
    val message: String = "",
    val modifiedFiles: List<String> = emptyList(),
)

// ── sharplsp/nuget/uninstall ───────────────────────────────────────

data class NuGetUninstallParams(
    val target: NuGetTarget,
    val packageId: String,
)

data class NuGetUninstallResponse(
    val success: Boolean,
    val message: String = "",
    val modifiedFiles: List<String> = emptyList(),
)
