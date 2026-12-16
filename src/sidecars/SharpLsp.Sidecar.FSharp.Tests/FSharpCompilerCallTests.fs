/// A cancelled check must never stop the ones after it. FCS can keep a project's lock when a
/// cancellation lands just after it took it, which froze every F# request until the host
/// restarted the compiler two minutes later. [DIAG-ANALYSIS-CANCELLATION-LOCK] (GitHub #735)
module SharpLsp.Sidecar.FSharp.Tests.FSharpCompilerCallTests

open System
open System.Threading
open System.Threading.Tasks
open Xunit
open FSharp.Compiler.CodeAnalysis
open SharpLsp.Sidecar.FSharp
open SharpLsp.Sidecar.FSharp.Tests.FSharpCoverageTests

let private text = "module Locked\nlet first = 1\nlet second = first + 1\n"

/// A loaded, checked one-file project: its state, directory, file and lock.
let private checkedProject () = task {
    let! (state, dir, _, paths) = loadWorkspace [ ("Locked.fs", text) ]
    let options = (FSharpWorkspace.optionsFor state paths[0]).Value
    Assert.True((FSharpWorkspaceRuntime.builderLock state.Checker options).IsNone, "no build yet, so no lock")
    let! first = FSharpWorkspace.checkFile state paths[0]
    Assert.True first.IsSome
    let held = (FSharpWorkspaceRuntime.builderLock state.Checker options).Value
    Assert.Equal(1, held.CurrentCount)
    return state, dir, paths[0], held
}

/// Cancel a check of `path`: it ends cancelled, whatever the compiler had reached.
let private cancelOne state path = task {
    use cancelled = new CancellationTokenSource()
    let check = FSharpWorkspace.checkAllWithCancellation state (FSharpWorkspace.queryScope state path) cancelled.Token
    cancelled.Cancel()
    let! _ = Assert.ThrowsAnyAsync<OperationCanceledException>(fun () -> check :> Task)
    ()
}

/// The lock is taken and nothing will ever release it, exactly as FCS leaves it.
[<Fact>]
let ``a lock a cancelled check kept is freed, and later checks answer`` () = task {
    let! state, dir, path, held = checkedProject ()
    try
        for round in 1 .. 2 do
            FSharpWorkspace.applyDidChange state path (text + $"let edit{round} = {round}\n")
            Assert.True(held.Wait 0, "the lock is free before it is lost")
            do! cancelOne state path
            Assert.Equal(1, held.CurrentCount)

            let next = FSharpReferences.getReferences state path 1 5 true CancellationToken.None
            let! finished = Task.WhenAny(next :> Task, Task.Delay(TimeSpan.FromSeconds 60.0))
            Assert.True(Object.ReferenceEquals(finished, next), "the next request must answer, not wait for ever")
            let! found = next
            Assert.Equal<(int * int) list>([ 1, 4; 2, 13 ], found |> List.map (fun place -> place.Line, place.Character) |> List.sort)
    finally
        cleanup dir
}

/// A lock another call holds is that call's to release: the cancelled one waits for it, and
/// takes nothing from it.
[<Fact>]
let ``a lock another check still holds is left to it`` () = task {
    let! state, dir, path, held = checkedProject ()
    try
        Assert.True(held.Wait 0)
        let release = Task.Delay(TimeSpan.FromMilliseconds 300.0).ContinueWith(fun (_: Task) -> held.Release())
        do! cancelOne state path
        let! before = release
        Assert.Equal(0, before)
        Assert.Equal(1, held.CurrentCount)
        Assert.True(held.Wait 0, "the lock is free again, once")
        Assert.Equal(0, held.CurrentCount)
        held.Release() |> ignore
    finally
        cleanup dir
}

/// Thirty layers of two projects, each reading both below it, is a billion paths and sixty
/// builds: each is visited once, and each framework of one project is a build of its own.
[<Fact>]
let ``shared projects are visited once and each framework of a project on its own`` () = task {
    let! state, dir, path, _ = checkedProject ()
    try
        let bare = { (FSharpWorkspace.optionsFor state path).Value with ReferencedProjects = [||] }
        let reads layer (below: FSharpProjectOptions list) =
            below
            |> List.mapi (fun index options ->
                FSharpReferencedProject.FSharpReference($"/out/net{index}/Layer{layer}.dll", options))
            |> Array.ofList
        let layerOver below layer =
            [ for _ in 1 .. 2 ->
                { bare with ProjectFileName = $"/src/Layer{layer}.fsproj"; ReferencedProjects = reads (layer - 1) below } ]
        let top = [ 1 .. 30 ] |> List.fold layerOver [ bare; bare ]
        let root = { bare with ProjectFileName = "/src/Root.fsproj"; ReferencedProjects = reads 30 top }

        let visited = FSharpCompilerCall.withReferences root
        Assert.Equal(63, visited.Length)
        Assert.Equal(2, visited |> List.filter (fun options -> options.ProjectFileName = "/src/Layer7.fsproj") |> List.length)
        Assert.Single(visited |> List.filter (fun options -> options.ProjectFileName = "/src/Root.fsproj")) |> ignore
        Assert.Single(FSharpCompilerCall.withReferences bare) |> ignore
    finally
        cleanup dir
}
