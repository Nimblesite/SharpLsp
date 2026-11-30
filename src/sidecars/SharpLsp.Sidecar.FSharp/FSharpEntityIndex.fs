/// The entities a file's check can reach: its own project's, and the public ones
/// of every assembly the project references. Completion offers them from
/// namespaces the file has not opened, and an undefined name's "Add 'open'" fix
/// looks its namespace up among them. Each referenced assembly's content is built
/// once per workspace, rebuilt when that assembly changes, and built ahead by the
/// background warm-up. Implements [SHARPLSP-FEATURES-INTELLIGENCE-COMPLETION-OPEN] (GitHub #122).
module SharpLsp.Sidecar.FSharp.FSharpEntityIndex

open System
open System.Threading
open FSharp.Compiler.CodeAnalysis
open FSharp.Compiler.EditorServices

/// A project's referenced assemblies, grouped by the file each one is read from.
let internal referencedFiles (context: FSharpProjectContext) =
    context.GetReferencedAssemblies() |> List.groupBy _.FileName

/// One referenced assembly file's public entities, from the workspace's cache once built.
let private contentOf (state: FSharpWorkspace.FSharpWorkspaceState) (fileName, assemblies) =
    AssemblyContent.GetAssemblyContent state.Entities.Locking AssemblyContentType.Public fileName assemblies

/// The entities `checkResults` can reach: the project's own, and its references' public ones.
let entities state (checkResults: FSharpCheckFileResults) () : AssemblySymbol list =
    let own = AssemblyContent.GetAssemblySignatureContent AssemblyContentType.Full checkResults.PartialAssemblySignature
    own @ (referencedFiles checkResults.ProjectContext |> List.collect (contentOf state))

/// The entities `checkResults` can reach whose name starts with `prefix`: the only ones
/// completion lists from namespaces the file has not opened, so FCS never ranks the
/// thousands it would drop. None before a prefix is typed (#221).
/// [SHARPLSP-FEATURES-INTELLIGENCE-COMPLETION-OPEN]
let named state (checkResults: FSharpCheckFileResults) (prefix: string) : AssemblySymbol list =
    let startsWith (symbol: AssemblySymbol) =
        symbol.CleanedIdents.Length > 0
        && symbol.CleanedIdents[symbol.CleanedIdents.Length - 1].StartsWith(prefix, StringComparison.OrdinalIgnoreCase)
    if prefix = "" then [] else entities state checkResults () |> List.filter startsWith

/// The types a file can reach: its own and every referenced assembly's.
/// [REFACTOR-IMPORT-FSHARP] `open type` searches these FCS symbols.
let types (checkResults: FSharpCheckFileResults) =
    let own = FSharpSemanticNavigation.allNested checkResults.PartialAssemblySignature.Entities
    let referenced =
        checkResults.ProjectContext.GetReferencedAssemblies()
        |> Seq.collect (fun assembly -> FSharpSemanticNavigation.allNested assembly.Contents.Entities)
    Seq.append own referenced |> List.ofSeq

/// Build a checked project's referenced entities ahead of its first completion, one
/// assembly at a time so a cancelled `ct` stops between them. [SHARPLSP-FEATURES-WARM-UP]
let warm state (context: FSharpProjectContext) (ct: CancellationToken) =
    referencedFiles context
    |> List.iter (fun reference ->
        ct.ThrowIfCancellationRequested()
        contentOf state reference |> ignore)
