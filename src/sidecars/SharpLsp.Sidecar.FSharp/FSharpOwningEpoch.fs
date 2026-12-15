/// Owner-adoption epoch helpers: the workspace generation that retires a background
/// adoption whose workspace was replaced before it committed.
/// [SHARPLSP-ARCHITECTURE-PROJECTS-FSHARP-OWNING]
module SharpLsp.Sidecar.FSharp.FSharpOwningEpoch

open SharpLsp.Sidecar.Common
open SharpLsp.Sidecar.FSharp.FSharpWorkspace

/// Begin replacing the workspace's project graph: advance its generation before any
/// await so an adoption already in flight against the old graph is retired.
/// [SHARPLSP-ARCHITECTURE-PROJECTS-FSHARP-OWNING]
let internal beginReplacement (state: FSharpWorkspaceState) = state.Epoch.Advance() |> ignore

/// Put `entry` beside the workspace's projects, or in place of an empty selection.
let private adopt (state: FSharpWorkspaceState) (owner: string) (entry: FSharpDesignTime.FSharpProjectEntry) =
    let key = NativePaths.NormalizeFullPath owner
    state.References.Set(key, FSharpProjectGraph.fsharpReferences owner)
    state.Projects.Set(key, entry)

    if state.LastLoadWasEmpty.Value then
        state.ProjectOptions.Value <- Some entry.Options
        state.LastLoadWasEmpty.Value <- false
        state.IsLoaded.Value <- true

/// Apply an owner adoption's final mutation only when the workspace generation that
/// requested it is still current; checked and applied atomically, since the generation is
/// held meanwhile. False means a replacement superseded it.
/// [SHARPLSP-ARCHITECTURE-PROJECTS-FSHARP-OWNING]
let internal commitAdoption (state: FSharpWorkspaceState) (epoch: int64) (owner: string) entry : bool =
    let current =
        state.Epoch.Update(fun current ->
            if current = epoch then adopt state owner entry
            current)

    current = epoch
