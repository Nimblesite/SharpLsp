/// `#r "nuget: …"` resolution off the request path. A script whose packages are not
/// resolved yet is given the options of its text without its package directives, so the
/// editor answers at once; the whole text resolves in the background and `Resolved` fires
/// when it lands. Implements [SCRIPT-FSX-NUGET].
module internal SharpLsp.Sidecar.FSharp.FSharpScriptPackages

open System
open System.Collections.Immutable
open System.Threading
open System.Threading.Tasks
open FSharp.Compiler.CodeAnalysis
open FSharp.Compiler.Syntax
open FSharp.Compiler.Text
open Serilog
open SharpLsp.Sidecar.Common

/// The code of the notice a script carries while its packages are being restored.
[<Literal>]
let PendingCode = "SLSPF0002"

/// What a script's options are resolved from right now.
type Plan =
    /// Its whole text: it names no package, or its packages are resolved.
    | Whole
    /// Its text with the package directives blanked, while they resolve.
    | WithoutPackages of source: string

/// The restore a script is running: its directive set and how to cancel it.
[<NoComparison; ReferenceEquality>]
type Restore =
    { Key: string
      Cancellation: CancellationTokenSource }

/// What the sidecar's scripts are resolved from, part of its root.
/// [SHARPLSP-ARCHITECTURE-STATE]
type Scripts(checker: FSharpChecker) =
    /// The compiler they are resolved with.
    member _.Checker = checker

    /// Extra compiler arguments every script is checked with, from the host's
    /// `fsharp.script_arguments`. [SCRIPT-FSX-ARGUMENTS]
    member val Arguments = Signal<string list>([])

    /// Directive sets already resolved once: FCS's dependency manager answers them from its
    /// own cache from then on. Keys only, never compiler results.
    member val Settled = Signal(ImmutableHashSet.Create<string>(StringComparer.Ordinal))

    /// The restore each script is running. A later directive set supersedes it, so typing a
    /// package name never piles up restores.
    member val Restores = Signal(ImmutableDictionary.Create<string, Restore>(StringComparer.Ordinal))

    /// The script whose package directives were resolved last.
    member val Resolved = Signal<string option>(None)

/// A `#r` or `#i` directive that names a package manager.
let private packageDirective (directive: ParsedHashDirective) =
    match directive with
    | ParsedHashDirective(("r" | "i"), [ ParsedHashDirectiveArgument.String(value, _, _) ], range)
        when value.TrimStart().StartsWith("nuget:", StringComparison.OrdinalIgnoreCase) -> Some(range, value)
    | _ -> None

/// The directive a declaration is, when it is one.
let private declared (declaration: SynModuleDecl) =
    match declaration with
    | SynModuleDecl.HashDirective(directive, _) -> Some directive
    | _ -> None

/// The package directives of `source`, from its syntax tree: those that open the file
/// and those among its declarations.
let private directives (checker: FSharpChecker) (scriptPath: string) (source: string) =
    task {
        let options = { FSharpParsingOptions.Default with SourceFiles = [| scriptPath |]; IsInteractive = true }
        let! parsed = checker.ParseFile(scriptPath, SourceText.ofString source, options) |> Async.StartAsTask
        return
            match parsed.ParseTree with
            | ParsedInput.ImplFile(ParsedImplFileInput(hashDirectives = leading; contents = modules)) ->
                let inner = modules |> List.collect (fun (SynModuleOrNamespace(decls = declarations)) -> declarations |> List.choose declared)
                leading @ inner |> List.choose packageDirective |> List.distinct
            | ParsedInput.SigFile _ -> []
    }

/// `source` with every range in `ranges` blanked, so every other position is unchanged.
let private blank (source: string) (ranges: range list) =
    let lines = source.Split('\n')
    for range in ranges do
        for line in range.StartLine .. range.EndLine do
            let text = lines[line - 1]
            let first = if line = range.StartLine then range.StartColumn else 0
            let last = if line = range.EndLine then min range.EndColumn text.Length else text.Length
            let kept = text.TrimEnd('\r').Length
            let last = min last kept
            if last > first then
                lines[line - 1] <- text.Substring(0, first) + String(' ', last - first) + text.Substring(last)
    String.Join("\n", lines)

let private keyOf (scriptPath: string) (found: (range * string) list) =
    String.Join("\n", NativePaths.NormalizeFullPath scriptPath :: (found |> List.map snd))

/// Put `next` in place of the restore `script` is running and cancel that one, unless it
/// is for the same packages; the restores running afterwards.
let private supersede (scripts: Scripts) (script: string) (next: Restore option) =
    let mutable stopped = None

    let running =
        scripts.Restores.Update(fun running ->
            let current =
                match running.TryGetValue script with
                | true, held -> Some held
                | _ -> None

            if current.IsSome && Option.map _.Key current = Option.map _.Key next then
                stopped <- None
                running
            else
                stopped <- current
                next |> Option.fold (fun (held: ImmutableDictionary<_, _>) restore -> held.Add(script, restore)) (running.Remove script))

    stopped |> Option.iter _.Cancellation.Cancel()
    running

/// Whether `restore` is still the one `script` is running.
let private runs (script: string) (restore: Restore) (running: ImmutableDictionary<string, Restore>) =
    match running.TryGetValue script with
    | true, current -> Object.ReferenceEquals(current, restore)
    | _ -> false

/// Resolve the whole text once, then let every later request use it. A restore a later
/// directive set superseded is cancelled and reports nothing.
let private settle (scripts: Scripts) (scriptPath: string) (restore: Restore) (resolve: CancellationToken -> Task) : Task =
    task {
        try
            try
                do! resolve restore.Cancellation.Token
            with ex ->
                if not restore.Cancellation.IsCancellationRequested then
                    Log.Warning(ex, "F# script package resolution failed for {Script}", scriptPath)
        finally
            let script = NativePaths.NormalizeFullPath scriptPath
            scripts.Restores.Update(fun running -> if runs script restore running then running.Remove script else running) |> ignore

            if not restore.Cancellation.IsCancellationRequested then
                scripts.Settled.Add restore.Key |> ignore
                Log.Information("F# script packages resolved for {Script}", scriptPath)
                scripts.Resolved.Value <- Some scriptPath
    }

/// Start resolving `key` for the script unless it already is, cancelling any other.
let private start (scripts: Scripts) (key: string) (scriptPath: string) (resolve: CancellationToken -> Task) =
    let script = NativePaths.NormalizeFullPath scriptPath
    let restore = { Key = key; Cancellation = new CancellationTokenSource() }

    if supersede scripts script (Some restore) |> runs script restore then
        Task.Run<unit>(fun () -> task { do! settle scripts scriptPath restore resolve }) |> ignore

/// Decide what `source` is resolved from, starting the background resolution of its
/// packages when they are not resolved yet. `resolve` resolves the whole text.
let plan (scripts: Scripts) (scriptPath: string) (source: string) (resolve: CancellationToken -> Task) =
    task {
        let! found = directives scripts.Checker scriptPath source
        let key = keyOf scriptPath found
        if found.IsEmpty || scripts.Settled.Value.Contains key then
            supersede scripts (NativePaths.NormalizeFullPath scriptPath) None |> ignore
            return Whole
        else
            start scripts key scriptPath resolve
            return WithoutPackages(blank source (found |> List.map fst))
    }
