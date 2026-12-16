using System.Collections.Immutable;
using System.Xml.Linq;
using Microsoft.Build.Evaluation;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.MSBuild;
using Serilog;
using SharpLsp.Sidecar.Common;

namespace SharpLsp.Sidecar.CSharp.Workspace;

/// <summary>Load a mixed solution's C# roots through one BuildHost without loading its F# roots.
/// [PERF-PROGRESSIVE-LOAD] [SHARPLSP-ARCHITECTURE-PROJECTS-OWNERSHIP]</summary>
internal static class RoslynProjectBatch
{
    // The wrapper is compiler input only. A project-file watcher must not reload it.
    private const string Extension = "sharplspbatch";

    /// <summary>Use one ordinary SDK project to feed the public Roslyn loader all roots.
    /// Keep the wrapper below the first project's ignored build output so it sees the same
    /// SDK pin. The loader keeps the actual solution directory and its F# placeholder map.</summary>
    internal static async Task<ImmutableArray<ProjectInfo>?> TryLoadAsync(
        Solution solution,
        MSBuildProjectLoader loader,
        IReadOnlyList<string> projects,
        CancellationToken ct
    )
    {
        if (projects.Count < 2 || !ShareSdkPin(projects))
        {
            return null;
        }
        var directory = NativePaths.Join(
            NativePaths.DirectoryOf(NativePaths.ProjectAssetsFile(projects[0])),
            $"sharplsp-batch-{Guid.NewGuid():N}"
        );
        try
        {
            return await ReadBatchAsync(solution, loader, projects, directory, ct)
                .ConfigureAwait(false);
        }
        catch (Exception error)
            when (error is IOException or UnauthorizedAccessException or InvalidOperationException)
        {
            Log.Debug(error, "Could not batch solution projects");
            return null;
        }
        finally
        {
            BuildScratch.Remove(directory);
        }
    }

    private static bool ShareSdkPin(IReadOnlyList<string> projects)
    {
        var pin = NativePaths.AncestorFiles(projects[0], "global.json").FirstOrDefault();
        return projects
            .Skip(1)
            .All(project =>
                NativePaths.Comparer.Equals(
                    pin,
                    NativePaths.AncestorFiles(project, "global.json").FirstOrDefault()
                )
            );
    }

    private static async Task<ImmutableArray<ProjectInfo>?> ReadBatchAsync(
        Solution solution,
        MSBuildProjectLoader loader,
        IReadOnlyList<string> projects,
        string directory,
        CancellationToken ct
    )
    {
        _ = Directory.CreateDirectory(directory);
        var wrapper = NativePaths.Join(directory, $"SharpLsp.Batch.{Extension}");
        WriteBatchProject(wrapper, projects);
        loader.AssociateFileExtensionWithLanguage(Extension, LanguageNames.CSharp);
        var infos = await loader
            .LoadProjectInfoAsync(wrapper, ProjectMap.Create(solution), cancellationToken: ct)
            .ConfigureAwait(false);
        var paths = NativePaths.Comparer;
        var actual = infos
            .Where(info => !paths.AreEqual(info.FilePath, wrapper))
            .ToImmutableArray();
        var loaded = actual
            .Select(info => info.FilePath)
            .OfType<string>()
            .ToHashSet(NativePaths.Comparer);
        return projects.All(loaded.Contains) ? actual : null;
    }

    private static void WriteBatchProject(string path, IReadOnlyList<string> projects)
    {
        var project = XElement.Parse(
            """
            <Project>
              <PropertyGroup>
                <ImportDirectoryBuildProps>false</ImportDirectoryBuildProps>
                <ImportDirectoryBuildTargets>false</ImportDirectoryBuildTargets>
                <ImportDirectoryPackagesProps>false</ImportDirectoryPackagesProps>
                <EnableDefaultCompileItems>false</EnableDefaultCompileItems>
                <TargetFramework>net10.0</TargetFramework>
              </PropertyGroup>
              <Import Project="Sdk.props" Sdk="Microsoft.NET.Sdk" />
              <Import Project="Sdk.targets" Sdk="Microsoft.NET.Sdk" />
            </Project>
            """
        );
        project
            .Elements("Import")
            .Last()
            .AddBeforeSelf(
                new XElement(
                    "ItemGroup",
                    projects.Select(project => new XElement(
                        "ProjectReference",
                        new XAttribute("Include", ProjectCollection.Escape(project))
                    ))
                )
            );
        project.Save(path);
    }
}
