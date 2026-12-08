using System.Collections.Concurrent;
using Microsoft.CodeAnalysis.CSharp;
using Microsoft.CodeAnalysis.CSharp.Syntax;
using Microsoft.CodeAnalysis.MSBuild;
using Outcome;
using Serilog;
using SharpLsp.Sidecar.Common;
using VoidResult = Outcome.Result<Outcome.Unit, string>;

namespace SharpLsp.Sidecar.CSharp.Workspace;

/// <summary>
/// Loads the project that owns a C# file no loaded project compiles, beside the workspace's
/// own projects, so a file opened from outside the solution still answers (GitHub #414).
/// Implements [SHARPLSP-ARCHITECTURE-PROJECTS-CSHARP-OWNING].
/// </summary>
internal sealed partial class WorkspaceManager
{
    /// <summary>The owning-project loads in flight, so a burst of edits loads each owner once.</summary>
    private readonly ConcurrentDictionary<string, Task> _owningLoads = new(NativePaths.Comparer);

    /// <summary>
    /// Start loading the project that owns <paramref name="filePath"/>, holding
    /// <paramref name="newText"/> until it lands. A failure when no unloaded project owns it,
    /// or when its owner was never restored: opening a file never restores or builds a
    /// project the workspace did not load ([DIAG-RESTORE]). The caller holds
    /// <see cref="_solutionMutationLock" />.
    /// </summary>
    private VoidResult AdoptOwner(string filePath, string newText)
    {
        var workspace = _workspace;
        var owner =
            workspace is null || !NativePaths.HasExtension(filePath, ".cs")
                ? null
                : OwningProject(filePath);
        if (owner is null || _solution!.Projects.Any(p => NativePaths.AreEqual(p.FilePath, owner)))
        {
            return VoidResult.Failure($"Document not found: {filePath}");
        }

        if (_restoreFailures?.TryGetValue(owner, out var failed) == true)
        {
            return VoidResult.Failure(failed);
        }

        if (!Restored(owner))
        {
            return VoidResult.Failure(NeverRestored(filePath, owner));
        }

        _pendingTextEdits[filePath] = newText;
        // Loaded as the user's restore spelled it, so its obj stays as their build wrote it.
        var solution = _solution!;
        _ = _owningLoads.GetOrAdd(owner, _ =>
            Task.Run(() => AdoptNowAsync(workspace!, solution, owner, filePath))
        );
        return new VoidResult.Ok<Unit, string>(Unit.Value);
    }

    /// <summary>
    /// In a folder with no C# project, a file a <c>.csproj</c> owns opens that project, so
    /// it compiles as its build does rather than as a file-based app (#470). <c>null</c> when
    /// no project owns it, or it declares itself a file-based app, so it stays one. In a
    /// workspace opened on a file-based app it opens nothing, so the app is never replaced.
    /// [SHARPLSP-ARCHITECTURE-PROJECTS-CSHARP-OWNING] [SCRIPT-FILEBASED-DIRECTIVES]
    /// </summary>
    private async Task<VoidResult?> OpenOwnerInsteadAsync(
        string filePath,
        string text,
        CancellationToken ct
    )
    {
        var owner =
            NativePaths.HasExtension(filePath, ".cs") && !DeclaresFileBasedApp(text)
                ? OwningProject(filePath)
                : null;
        return owner switch
        {
            null => null,
            // Opened on a file-based app, the workspace keeps it: the source stays outside,
            // as one no loaded project compiles always has. [SCRIPT-MULTIROOT]
            _ when !_isProjectlessDirectory => new VoidResult.Ok<Unit, string>(Unit.Value),
            _ when !Restored(owner) => VoidResult.Failure(NeverRestored(filePath, owner)),
            _ => await OpenCoreAsync(owner, ct).ConfigureAwait(false),
        };
    }

    /// <summary>
    /// Whether <paramref name="text"/> opens with a shebang or a <c>#:</c> directive, read
    /// from the CST of its leading trivia only: a directive counts before the first token
    /// alone ([SCRIPT-FILEBASED-DIRECTIVES]), and this runs on every edit of a source kept
    /// outside the workspace, so the rest of the file is never parsed (#677).
    /// </summary>
    private static bool DeclaresFileBasedApp(string text)
    {
        return SyntaxFactory
            .ParseLeadingTrivia(text)
            .Any(trivia =>
                trivia.GetStructure()
                    is IgnoredDirectiveTriviaSyntax
                        or ShebangDirectiveTriviaSyntax
            );
    }

    /// <summary>Whether <paramref name="owner"/> was restored: opening a file never restores ([DIAG-RESTORE]).</summary>
    private static bool Restored(string owner)
    {
        return File.Exists(
            NativePaths.Join(NativePaths.DirectoryOf(owner), "obj", "project.assets.json")
        );
    }

    private static string NeverRestored(string filePath, string owner)
    {
        return $"{filePath} belongs to {owner}, which was never restored: run `dotnet restore {owner}`.";
    }

    /// <summary>
    /// The first <c>.csproj</c>, in name order, of the nearest directory at or above
    /// <paramref name="filePath"/>'s that holds one: an SDK project compiles every
    /// <c>.cs</c> file beneath it.
    /// </summary>
    private static string? OwningProject(string filePath)
    {
        var directory = NativePaths.DirectoryOf(filePath);
        while (directory.Length > 0)
        {
            if (ProjectsIn(directory).FirstOrDefault() is { } owner)
            {
                return owner;
            }
            var parent = NativePaths.DirectoryOf(directory);
            directory = NativePaths.AreEqual(parent, directory) ? "" : parent;
        }
        return null;
    }

    /// <summary>The <c>.csproj</c> files in <paramref name="directory"/>, in name order.</summary>
    private static IEnumerable<string> ProjectsIn(string directory)
    {
        try
        {
            return Directory.GetFiles(directory, "*.csproj").Order(NativePaths.Comparer);
        }
        catch (IOException)
        {
            return [];
        }
        catch (UnauthorizedAccessException)
        {
            return [];
        }
    }

    /// <summary>Load <paramref name="owner"/> beside the workspace, logging the outcome.</summary>
    private async Task AdoptNowAsync(
        MSBuildWorkspace workspace,
        Microsoft.CodeAnalysis.Solution solution,
        string owner,
        string filePath
    )
    {
        try
        {
            var infos = await RoslynProjectLoading
                .LoadBesideAsync(
                    workspace,
                    solution,
                    PackageAssets.RestoredSpelling(owner),
                    CancellationToken.None
                )
                .ConfigureAwait(false);
            if (await AddOwnerAsync(workspace, infos).ConfigureAwait(false))
            {
                Log.Information(
                    "C# loaded {Project}, which owns {File}, beside the workspace",
                    owner,
                    filePath
                );
            }
        }
        catch (Exception ex)
        {
            Log.Warning(ex, "C# could not load {Project}, which owns {File}", owner, filePath);
        }
        finally
        {
            _ = _owningLoads.TryRemove(owner, out _);
        }
    }

    /// <summary>The loaded projects into the live solution, then the edits held for them.</summary>
    private async Task<bool> AddOwnerAsync(
        MSBuildWorkspace workspace,
        IReadOnlyList<Microsoft.CodeAnalysis.ProjectInfo> infos
    )
    {
        await _solutionMutationLock.WaitAsync().ConfigureAwait(false);
        try
        {
            if (!ReferenceEquals(workspace, _workspace) || infos.Any(HasFailedRestore))
            {
                return false;
            }
            _solution = AddCrossLanguageMetadataReferences(
                RoslynProjectLoading.WithNew(_solution!, infos)
            );
            ReplayPendingTextEdits();
            return true;
        }
        finally
        {
            _ = _solutionMutationLock.Release();
        }
    }

    private bool HasFailedRestore(Microsoft.CodeAnalysis.ProjectInfo info)
    {
        return info.FilePath is { } path && _restoreFailures?.ContainsKey(path) == true;
    }
}
