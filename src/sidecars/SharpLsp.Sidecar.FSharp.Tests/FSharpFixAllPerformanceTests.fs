/// Performance and parallel-per-project execution tests for F# Fix All.
/// Verifies the [FIXALL-PERFORMANCE] target: 10,000 occurrences across 200 real
/// F# source files in a multi-project solution complete in under 10 seconds with
/// exact edit counts and deterministic file ordering.
module SharpLsp.Sidecar.FSharp.Tests.FSharpFixAllPerformanceTests

open System
open System.Diagnostics
open System.IO
open System.Text
open System.Threading
open System.Threading.Tasks
open Xunit
open SharpLsp.Sidecar.Common
open SharpLsp.Sidecar.FSharp
open SharpLsp.Sidecar.FSharp.Tests.FSharpCoverageTests

let private writeUnusedValueProject (root: string) (projectName: string) (fileCount: int) (occurrencesPerFile: int) =
    let dir = NativePaths.Join(root, projectName)
    Directory.CreateDirectory(dir) |> ignore
    let compileIncludes = StringBuilder()
    let paths = ResizeArray<string>(fileCount)

    for index in 0 .. fileCount - 1 do
        let fileName = $"File{index:D3}.fs"
        let filePath = NativePaths.Join(dir, fileName)
        let body = StringBuilder()
        body.AppendLine($"module {projectName}.File{index:D3}") |> ignore
        body.AppendLine("let run () =") |> ignore

        for occ in 0 .. occurrencesPerFile - 1 do
            body.AppendLine($"    let unused{occ:D2} = {occ}") |> ignore

        body.AppendLine("    ()") |> ignore
        File.WriteAllText(filePath, body.ToString())
        compileIncludes.AppendLine($"    <Compile Include=\"{fileName}\" />") |> ignore
        paths.Add(filePath)

    let fsproj =
        String.Join(
            "\n",
            [ "<Project Sdk=\"Microsoft.NET.Sdk\">"
              "  <PropertyGroup><TargetFramework>net10.0</TargetFramework><WarnOn>1182</WarnOn></PropertyGroup>"
              "  <ItemGroup>"
              compileIncludes.ToString().TrimEnd()
              "  </ItemGroup>"
              "</Project>" ]
        )

    File.WriteAllText(NativePaths.Join(dir, $"{projectName}.fsproj"), fsproj)
    paths.ToArray()

/// [FIXALL-PERFORMANCE]: solution-scope Fix All runs per project in parallel and
/// resolves 10,000 occurrences across 200 real F# files under the 10-second target.
[<Fact>]
let ``solution fix all resolves 10k occurrences across 200 files across 4 projects under 10s`` () =
    task {
        let projectCount = 4
        let filesPerProject = 50
        let occurrencesPerFile = 50
        let expectedFiles = projectCount * filesPerProject
        let expectedEdits = expectedFiles * occurrencesPerFile
        let root = NativePaths.Temp($"sharplsp-fixall-bench-{Guid.NewGuid():N}")

        try
            let projectFiles =
                [| for p in 0 .. projectCount - 1 ->
                       writeUnusedValueProject root $"Proj{p}" filesPerProject occurrencesPerFile |]

            let state = FSharpWorkspace.create ()
            let! loaded = FSharpWorkspaceLoading.loadProject state root
            Assert.True(Result.isOk loaded, $"fixture must load: {loaded}")
            Assert.Equal(projectCount, state.Projects.Value.Count)

            // Fallback project options (no restore) do not run MSBuild for <WarnOn>; enable FS1182 per project.
            let addWarn1182 (opts: FSharp.Compiler.CodeAnalysis.FSharpProjectOptions) =
                { opts with OtherOptions = Array.append opts.OtherOptions [| "--warnon:1182" |] }

            state.ProjectOptions.Value <- state.ProjectOptions.Value |> Option.map addWarn1182

            for entry in state.Projects.Value.Values do
                entry.Answer.Value <- { entry.Answer.Value with Options = addWarn1182 entry.Options }

            // Warm the incremental checker once on the last file of each project, matching an
            // open solution where the user already sees diagnostics before invoking Fix All.
            let! _ =
                projectFiles
                |> Array.map (fun files ->
                    FSharpWorkspace.checkFileWithParseWithCancellation state files[files.Length - 1] CancellationToken.None)
                |> Task.WhenAll

            let anchor = projectFiles[0][0]
            let sw = Stopwatch.StartNew()
            let! outcome =
                FSharpFixAll.fixAll state None anchor FSharpCodeFixes.FixAllKeys.PrefixUnusedValue "solution" CancellationToken.None
            sw.Stop()

            match outcome with
            | FSharpFixAll.Refused reason -> failwith $"expected Applied, got Refused: {reason}"
            | FSharpFixAll.Applied(documents, droppedOverlaps) ->
                Assert.Equal(0, droppedOverlaps)
                Assert.Equal(expectedFiles, documents.Length)
                let totalEdits = documents |> List.sumBy (fun doc -> doc.Edits.Length)
                Assert.Equal(expectedEdits, totalEdits)
                Assert.True(
                    sw.Elapsed < TimeSpan.FromSeconds(10.0),
                    $"Fix All over {expectedEdits} occurrences / {expectedFiles} files took {sw.Elapsed.TotalSeconds:F2}s (target < 10s)"
                )
                // Deterministic sorted file paths across concurrent project completions.
                let sorted =
                    documents
                    |> List.map _.FilePath
                    |> List.sortWith (fun a b -> NativePaths.Comparer.Compare(a, b))
                Assert.Equal<string list>(sorted, documents |> List.map _.FilePath)
        finally
            cleanup root
    }
