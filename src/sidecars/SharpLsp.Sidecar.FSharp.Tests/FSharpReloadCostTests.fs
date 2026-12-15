/// A workspace reload is on the user's path: every project edit, restore and solution
/// switch waits for it. It drops what it replaces and leaves collecting to the runtime
/// and to the sidecar's quiet compaction; only a budget trim pays for a collection.
/// A reload that asked for a full blocking collection and an aggressive compaction
/// took twice as long on Windows CI (PR #718). Implements [SIDECAR-PROCESS-MEMORY].
[<Xunit.Collection("Forced collections")>]
module SharpLsp.Sidecar.FSharp.Tests.FSharpReloadCostTests

open System
open System.Diagnostics.Tracing
open System.Threading
open System.Threading.Tasks
open Xunit
open SharpLsp.Sidecar.Common
open SharpLsp.Sidecar.FSharp
open SharpLsp.Sidecar.FSharp.FSharpMemoryBudget
open SharpLsp.Sidecar.FSharp.FSharpWorkspace
open SharpLsp.Sidecar.FSharp.Tests.FSharpCoverageTests
open SharpLsp.Sidecar.FSharp.Tests.FSharpMultiProjectTests

/// Nothing else in the process may force a collection while these count them.
[<CollectionDefinition("Forced collections", DisableParallelization = true)>]
type ForcedCollections() = class end

/// The runtime's reasons for a collection the process forced: induced, induced
/// compacting and induced aggressive. One it merely suggested, as memory pressure
/// from a library does, is the collector's own decision and is not among them.
let private forcedReasons = set [ 1; 10; 17 ]

/// Every collection the runtime has started since it was listened to, in order: its
/// ordinal, and whether the process forced it over every generation.
let private started = Collections.Concurrent.ConcurrentQueue<struct (int * bool)>()

/// Records each collection the runtime starts. It holds nothing itself: the base
/// constructor starts the events before a field of this type could be set.
type private CollectionListener() =
    inherit EventListener()

    override this.OnEventSourceCreated(source: EventSource) =
        if source.Name = "Microsoft-Windows-DotNETRuntime" then
            this.EnableEvents(source, EventLevel.Informational, LanguagePrimitives.EnumOfValue 1L)

    override _.OnEventWritten(data: EventWrittenEventArgs) =
        match data.EventId, data.PayloadNames, data.Payload with
        | 1, NonNull names, NonNull payload ->
            let field (name: string) = Convert.ToInt32 payload[names.IndexOf name]
            let forcedFull = forcedReasons.Contains(field "Reason") && field "Depth" = GC.MaxGeneration
            started.Enqueue(struct (field "Count", forcedFull))
        | _ -> ()

/// The process's one listener, kept for its life: a second would write every
/// collection into the record twice.
let private listener = lazy (new CollectionListener())

/// Force a collection and wait to hear of it, returning the collection counts either
/// side of it. A collection's ordinal is the count it brings the youngest generation
/// to, and they are heard in order, so every one started before this has been heard.
let private mark () =
    listener.Force() |> ignore
    let before = GC.CollectionCount 0
    GC.Collect 0
    let after = GC.CollectionCount 0
    let heard () = started |> Seq.exists (fun (struct (ordinal, _)) -> ordinal >= after)
    Assert.True(SpinWait.SpinUntil(heard, TimeSpan.FromSeconds 30.0), "the mark is heard")
    struct (before, after)

/// The full collections forced while `work` ran: those between two marks, which are
/// themselves outside the count whatever generation the collector took them to.
let private fullCollectionsForcedBy (work: unit -> Task<unit>) =
    task {
        let struct (_, first) = mark ()
        do! work ()
        let struct (last, _) = mark ()

        return
            started
            |> Seq.filter (fun (struct (ordinal, forcedFull)) -> forcedFull && ordinal > first && ordinal <= last)
            |> Seq.length
    }

let private source = "module Cost.Program\n\nlet answer = 42\n"

[<Theory>]
[<InlineData(1)>]
[<InlineData(4)>]
let ``a reload forces no collection, a budget trim forces one, and both still answer`` (reloads: int) =
    task {
        let root = NativePaths.Temp($"sharplsp-reload-cost-{Guid.NewGuid():N}")
        let file = writeProject root "Cost" "Program.fs" source []
        let state = FSharpWorkspace.create ()

        try
            let! loaded = FSharpWorkspaceLoading.loadProject state root
            Assert.True(Result.isOk loaded, $"project loads: {loaded}")
            let! first = FSharpWorkspace.checkFile state file
            Assert.True(first.IsSome, "the file checks before any reload")

            // Interaction 1 — replacing a loaded, checked graph never forces a collection.
            let! forced =
                fullCollectionsForcedBy (fun () ->
                    task {
                        for round in 1..reloads do
                            let! reloaded = FSharpWorkspaceLoading.loadProject state root
                            Assert.True(Result.isOk reloaded, $"reload {round} succeeds: {reloaded}")
                            Assert.True(state.Reads.Value.IsEmpty, $"reload {round} dropped the read digests")
                    })

            Assert.Equal(0, forced)
            let! afterReload = FSharpWorkspace.checkFile state file
            Assert.True(afterReload.IsSome, "the file checks after the reloads")
            Assert.Empty((fst afterReload.Value).Diagnostics)

            // Interaction 2 — over its budget the sidecar does pay: that is what a trim is.
            let readings = Collections.Generic.Queue<int64>([ 1500L; 1200L ])
            let stops = Collections.Generic.List<int>()
            let budget = { SoftBytes = 1000L; HardBytes = 2000L }

            let! trimmed =
                fullCollectionsForcedBy (fun () ->
                    task { watch state budget (TimeSpan.FromHours 1.0) readings.Dequeue stops.Add |> ignore })

            Assert.True(trimmed >= 1, $"a trim collects: {trimmed}")
            Assert.Empty(stops)
            Assert.True(state.Reads.Value.IsEmpty, "and drops the read digests")

            // Interaction 3 — and the workspace answers again after it.
            let! afterTrim = FSharpWorkspace.checkFile state file
            Assert.True(afterTrim.IsSome, "the file checks after the trim")
            Assert.Empty((fst afterTrim.Value).Diagnostics)
        finally
            cleanup root
    }
