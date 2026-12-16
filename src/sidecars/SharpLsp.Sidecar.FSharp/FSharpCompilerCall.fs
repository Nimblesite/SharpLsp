/// Every compiler call a request can cancel goes through `run`. FCS 43.12 takes a builder's
/// lock and only then enters the block that gives it back, so a cancellation landing between
/// the two keeps the lock for good, and every later check of that project waits for it
/// forever. `run` gives back a lock its cancelled call kept.
/// Implements [DIAG-ANALYSIS-CANCELLATION-LOCK] (GitHub #735).
module SharpLsp.Sidecar.FSharp.FSharpCompilerCall

open System
open System.Collections.Generic
open System.Threading
open FSharp.Compiler.CodeAnalysis
open Serilog

/// How long a taken lock may still be another call's. Its holder only compares file times,
/// so one held for longer was kept by the call that was cancelled.
let private heldByAnother = TimeSpan.FromSeconds 2.0

/// `options` and every project build it reads in memory, each once however many projects
/// share it: a check of it takes each one's lock. A build is known by the assembly it writes,
/// so two frameworks of one project are two builds.
let internal withReferences (options: FSharpProjectOptions) : FSharpProjectOptions list =
    let seen = HashSet<string>(StringComparer.Ordinal)

    let rec walk (found: FSharpProjectOptions list) (current: FSharpProjectOptions) =
        current.ReferencedProjects
        |> Array.fold
            (fun found reference ->
                match reference with
                | FSharpReferencedProject.FSharpReference(assembly, referenced) when seen.Add assembly -> walk found referenced
                | _ -> found)
            (current :: found)

    walk [] options

/// Free `lock` when a cancelled call kept it. Taking it first proves no call holds it, and
/// releases what was taken; failing to take it in time releases what was kept.
let private giveBack (project: string) (lock: SemaphoreSlim) =
    if lock.CurrentCount = 0 then
        if not (lock.Wait heldByAnother) then
            Log.Warning("F# compiler kept the lock of {Project} after a cancelled check; freed it", project)
        lock.Release() |> ignore

let private freeLocks (checker: FSharpChecker) (options: FSharpProjectOptions) =
    for project in withReferences options do
        FSharpWorkspaceRuntime.builderLock checker project |> Option.iter (giveBack project.ProjectFileName)

/// Run `computation`, a check `checker` makes of `options`, until `ct` cancels it.
let run (checker: FSharpChecker) (options: FSharpProjectOptions) (computation: Async<'T>) (ct: CancellationToken) =
    task {
        try
            return! Async.StartAsTask(computation, cancellationToken = ct)
        finally
            if ct.IsCancellationRequested then
                freeLocks checker options
    }
