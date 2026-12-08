// F# sidecar: hosts FSharp.Compiler.Service.
// Registers handlers for workspace loading, hover, etc.
namespace SharpLsp.Sidecar.FSharp

open System
open System.Threading
open System.Threading.Tasks
open SharpLsp.Sidecar.Common
open SharpLsp.Sidecar.Common.Messages
open SharpLsp.Sidecar.Common.Solutions
open MessagePack
open Serilog

type FSharpSidecar() as this =
    inherit SidecarHost("fsharp")

    let workspace = FSharpWorkspace.create ()
    let codeFixState = FSharpCodeFixes.createState ()
    let mutable analyzerConfig = FSharpAnalyzers.AnalyzerConfig.Default
    // The analyzer gate from `diagnostics/configure` ([DIAG-CATEGORIES-ANALYZER]):
    // when false the F# file analyzers and the dead-code analyzer fall silent, but
    // the FCS compiler diagnostics always stand. Default on.
    let mutable analyzersEnabled = true
    let mutable refreshSupported = false
    let mutable autoRestoreOnOpen = true

    let diagnosticMetadata enumerate =
        Func<byte[], CancellationToken, Task<ByteResult>>(fun _payload ct ->
            try Task.FromResult(Helpers.serializeOk (enumerate workspace) ct)
            with ex -> Task.FromResult(ByteResult.Failure(ex.Message)))

    /// One fix's edits as the wire-shaped workspace edit the host applies.
    let toWorkspaceEditResult (edits: FSharpCodeFixes.DocumentEdit list) : WorkspaceEditResult =
        { DocumentChanges =
            edits
            |> List.map (fun dc ->
                { FilePath = dc.FilePath
                  Edits =
                    dc.Edits
                    |> List.map (fun e ->
                        { StartLine = e.StartLine
                          StartCharacter = e.StartCharacter
                          EndLine = e.EndLine
                          EndCharacter = e.EndCharacter
                          NewText = e.NewText })
                    |> Array.ofList })
            |> Array.ofList }

    do
        // A script's packages landed off the request path. [SCRIPT-FSX-NUGET]
        FSharpScriptPackages.Resolved.Add(fun path -> this.ScriptPackagesResolvedAsync(path) |> ignore)
        // Analyzer configuration push from the host ([analyzers] in sharplsp.toml).
        base.Register("analyzers/configure", Func<byte[], CancellationToken, Task<ByteResult>>(fun payload ct ->
            try
                let req = MessagePackSerializer.Deserialize<AnalyzerConfigRequest>(payload, cancellationToken = ct)
                analyzerConfig <- FSharpAnalyzers.AnalyzerConfig.Create(req.DeadCode, req.Monorepo)
                Task.FromResult<ByteResult>(Helpers.serializeOk "ok" ct)
            with ex ->
                Task.FromResult<ByteResult>(ByteResult.Failure(ex.Message))))
        base.RegisterWorkspaceOpen(Func<byte[], CancellationToken, Task<ByteResult>>(fun payload ct ->
            task {
                try
                    let path = MessagePackSerializer.Deserialize<string>(payload, cancellationToken = ct)
                    // Extended-length (`\\?\`) spellings from canonicalizing
                    // callers break MSBuild-style project resolution —
                    // normalize at the boundary. [GitHub #110]
                    let path = NativePaths.NormalizeFullPath path
                    let! result = FSharpWorkspaceLoading.loadWorkspaceWithCancellation workspace path autoRestoreOnOpen ct
                    // A source or signature file opened with no workspace root arrived
                    // before this workspace existed: load the project that compiles it
                    // now. [SCRIPT-DETECT] [SHARPLSP-ARCHITECTURE-PROJECTS-FSHARP-OWNING]
                    do! this.AdoptOwnerAsync(path, ct)
                    match result with
                    | Ok () ->
                        return Helpers.serializeOk "ok" ct
                    | Error _ when workspace.LastLoadWasEmpty ->
                        // An empty language slice is a successful server-workspace selection.
                        return Helpers.serializeOk "ok" ct
                    | Error msg ->
                        return ByteResult.Failure(msg)
                with ex ->
                    return ByteResult.Failure(ex.Message)
            }), Func<bool>(fun () -> refreshSupported))

        base.Register("solution/read", Func<byte[], CancellationToken, Task<ByteResult>>(fun payload ct ->
            task {
                try
                    let path = MessagePackSerializer.Deserialize<string>(payload, cancellationToken = ct)
                    let! result = SolutionFileReader.ReadAsync(path, ct)
                    if result.IsError then
                        return ByteResult.Failure(result.Match((fun _ -> String.Empty), (fun err -> err)))
                    else
                        let model = result.Match((fun value -> value), invalidOp)
                        return Helpers.serializeOk model ct
                with ex ->
                    return ByteResult.Failure(ex.Message)
            }))

        // The active target framework of a multi-targeted project. [NETFX-CONTEXT]
        base.Register("workspace/targetFramework", Helpers.handle (fun (request: TargetFrameworkRequest) ->
            Task.FromResult(FSharpTargetFrameworks.current workspace request.FilePath)) Helpers.resultOf)
        base.Register("workspace/setTargetFramework", Helpers.handle (fun (request: TargetFrameworkRequest) ->
            FSharpTargetFrameworks.switch workspace request.FilePath (string request.TargetFramework) CancellationToken.None) Helpers.resultOf)

        base.Register("workspace/status", Func<byte[], CancellationToken, Task<ByteResult>>(fun _payload ct ->
            try
                let status = if workspace.IsLoaded then "loaded" else "not_loaded"
                Task.FromResult<ByteResult>(Helpers.serializeOk status ct)
            with ex ->
                Task.FromResult<ByteResult>(ByteResult.Failure(ex.Message))))

        base.Register("textDocument/hover", Helpers.atPosition (FSharpWorkspace.getHover workspace) (Helpers.optionOf (fun (markdown, sl, sc, el, ec) ->
            { Contents = markdown
              StartLine = Nullable sl
              StartCharacter = Nullable sc
              EndLine = Nullable el
              EndCharacter = Nullable ec })))

        // Records the editor's in-memory buffer so per-file analyses (hover,
        // completion, …) reflect unsaved edits instead of stale on-disk text.
        // Mirrors the C# sidecar's didChange overlay. [HOVER-FSHARP-OVERLAY]
        base.Register("textDocument/didChange", Func<byte[], CancellationToken, Task<ByteResult>>(fun payload ct ->
            task {
                try
                    let request = MessagePackSerializer.Deserialize<DidChangeRequest>(payload, cancellationToken = ct)
                    FSharpWorkspace.applyDidChange workspace request.FilePath request.NewText
                    let! changed = FSharpDiagnosticQueries.refreshInputs workspace request.FilePath ct
                    let! notified = this.NotifyScopeChangeAsync(changed, ct)
                    // A file no loaded project compiles loads its own project, in the
                    // background: the host waits on this reply. [SHARPLSP-ARCHITECTURE-PROJECTS-FSHARP-OWNING]
                    this.AdoptOwnerAsync(request.FilePath, ct) |> ignore
                    return if notified then Helpers.serializeOk "ok" ct
                           else ByteResult.Failure("F# script input invalidation delivery failed.")
                with ex ->
                    return ByteResult.Failure(ex.Message)
            }))

        // didClose hands the file back to disk: the overlay must not outlive its
        // document, or a closed file checks against a buffer nobody edits anymore.
        // [HOVER-FSHARP-OVERLAY]
        base.Register("textDocument/didClose", Func<byte[], CancellationToken, Task<ByteResult>>(fun payload ct ->
            task {
                try
                    let request = MessagePackSerializer.Deserialize<DidChangeRequest>(payload, cancellationToken = ct)
                    FSharpWorkspace.removeOverlay workspace request.FilePath
                    return Helpers.serializeOk "ok" ct
                with ex ->
                    return ByteResult.Failure(ex.Message)
            }))

        // The analyzer gate from the host's `[diagnostics] analyzers_enabled`.
        base.Register("diagnostics/configure", Func<byte[], CancellationToken, Task<ByteResult>>(fun payload ct ->
            try
                let request = MessagePackSerializer.Deserialize<DiagnosticsConfiguration>(payload, cancellationToken = ct)
                analyzersEnabled <- request.AnalyzersEnabled
                refreshSupported <- request.RefreshSupported
                autoRestoreOnOpen <- request.AutoRestoreOnOpen.GetValueOrDefault(true)
                workspace.ScriptArguments <- request.ScriptArguments |> Option.ofObj |> Option.map Array.ofSeq |> Option.defaultValue [||]
                Task.FromResult<ByteResult>(Helpers.serializeOk "ok" ct)
            with ex ->
                Task.FromResult<ByteResult>(ByteResult.Failure(ex.Message))))

        // Enumeration only: the host pulls per document afterwards. The payload is
        // reserved; the answer never compiles anything ([DIAG-ARCHITECTURE-EAGER-SCAN]).
        base.Register("workspace/diagnostics/documents", diagnosticMetadata FSharpDocuments.sourceDocuments)
        base.Register("workspace/diagnostics/projects", diagnosticMetadata FSharpDocuments.projectDocuments)
        base.Register("workspace/diagnostics/project", Helpers.handleWithCancellation
            (FSharpProjectDiagnostics.getDiagnostics workspace) Helpers.resultOf)

        // A project's evaluated Compile items, full paths in compile order, when they are
        // anything but the files under its folder; none otherwise. [SE-FSHARP-SYMBOLS]
        base.Register("project/compileItems", Helpers.handleWithCancellation (fun (fsprojPath: string) ct ->
            FSharpWorkspace.linkedCompileSources workspace fsprojPath ct) Helpers.resultOf)

        // Unused-package detection [PKG-UNUSED-DETECT-FS].
        base.Register("project/unusedPackages", Helpers.handle (FSharpPackages.getReferenceUsage workspace) (fun usage ct ->
            Helpers.serializeOk { UsedPaths = usage.Used; AllPaths = usage.All; PackagesRoot = usage.Root } ct))

        base.Register("textDocument/definition", Helpers.locationOptionHandler workspace FSharpWorkspace.getDefinition)
        base.Register("textDocument/typeDefinition", Helpers.locationOptionHandler workspace FSharpWorkspace.getTypeDefinition)
        base.Register("textDocument/declaration", Helpers.locationOptionHandler workspace FSharpWorkspace.getDeclaration)
        base.Register("textDocument/implementation", Helpers.locationListHandler workspace FSharpImplementations.getImplementations)

        // References
        base.Register("textDocument/references", Helpers.handleWithCancellation (fun (request: ReferencesRequest) ct ->
            FSharpReferences.getReferences
                workspace request.FilePath request.Line request.Character request.IncludeDeclaration ct) (fun results ct ->
            Helpers.serializeOk { Locations = results |> List.map Helpers.toLocationResult |> Array.ofList } ct))

        // Document highlights
        base.Register("textDocument/documentHighlight", Helpers.atPosition (FSharpReferences.getDocumentHighlights workspace) (fun results ct ->
            let highlights =
                results
                |> List.map (fun h ->
                    { DocumentHighlightResult.StartLine = h.StartLine
                      StartCharacter = h.StartCharacter
                      EndLine = h.EndLine
                      EndCharacter = h.EndCharacter
                      Kind = h.Kind })
                |> Array.ofList
            Helpers.serializeOk { Highlights = highlights } ct))

        // Formatting via Fantomas
        base.Register("textDocument/formatting", Helpers.handle (fun (request: PositionRequest) ->
            FSharpFeatures.formatDocument workspace request.FilePath) Helpers.serializeOk)

        // Range formatting via Fantomas
        base.Register("textDocument/rangeFormatting", Helpers.handle (fun (request: RangeRequest) ->
            FSharpFeatures.formatRange workspace request.FilePath request.StartLine request.StartCharacter request.EndLine request.EndCharacter) Helpers.serializeOk)

        // Semantic tokens
        base.Register("textDocument/semanticTokens/full", Helpers.handle (fun (request: PositionRequest) ->
            FSharpFeatures.getSemanticTokens workspace request.FilePath) (fun data ct -> Helpers.serializeOk { Data = data } ct))

        // Semantic tokens range
        base.Register("textDocument/semanticTokens/range", Helpers.handle (fun (request: RangeRequest) ->
            FSharpFeatures.getSemanticTokensRange workspace request.FilePath request.StartLine request.EndLine) (fun data ct ->
            Helpers.serializeOk { Data = data } ct))

        // Code actions (F# code fixes via FCS diagnostics)
        base.Register("textDocument/codeAction", Func<byte[], CancellationToken, Task<ByteResult>>(fun payload ct ->
            task {
                try
                    let request = MessagePackSerializer.Deserialize<CodeActionRequest>(payload, cancellationToken = ct)
                    let analyzers = if analyzersEnabled then Some analyzerConfig else None
                    let! actions =
                        FSharpCodeFixes.getCodeActions
                            codeFixState workspace analyzers
                            request.FilePath
                            request.StartLine request.StartCharacter
                            request.EndLine request.EndCharacter ct
                    let results =
                        actions
                        |> List.map (fun a ->
                            { Id = a.Id; Title = a.Title
                              Kind = a.Kind; IsPreferred = a.IsPreferred; Reference = a.Reference
                              FixKey = a.FixKey
                              FixAllScopes = a.FixAllScopes |> Option.ofObj |> Option.map Array.ofList |> Option.toObj })
                        |> Array.ofList
                    return Helpers.serializeOk results ct
                with ex ->
                    return ByteResult.Failure(ex.Message)
            }))

        // Fix all ([FIXALL-SCOPES], GitHub #577): one fix, every occurrence of the
        // scope, as one workspace edit. A fix-all that fixes nothing fails with
        // its reason in plain words — never an empty edit. [REFACTOR-NEVER-SILENT]
        base.Register("codeAction/fixAll", Func<byte[], CancellationToken, Task<ByteResult>>(fun payload ct ->
            task {
                try
                    let request = MessagePackSerializer.Deserialize<FixAllRequest>(payload, cancellationToken = ct)
                    let analyzers = if analyzersEnabled then Some analyzerConfig else None

                    match! FSharpFixAll.fixAll workspace analyzers request.FilePath request.FixKey request.Scope ct with
                    | FSharpFixAll.Applied(edits, dropped) ->
                        if dropped > 0 then
                            Log.Warning(
                                "F# fix-all {FixKey} at {Scope} dropped {Dropped} overlapping edits",
                                request.FixKey,
                                request.Scope,
                                dropped
                            )

                        return Helpers.serializeOk (toWorkspaceEditResult edits) ct
                    | FSharpFixAll.Refused reason ->
                        Log.Warning("F# fix-all {FixKey} at {Scope} refused: {Reason}", request.FixKey, request.Scope, reason)
                        return ByteResult.Failure(reason)
                with ex ->
                    return ByteResult.Failure(ex.Message)
            }))

        // Code action resolve
        base.Register("codeAction/resolve", Func<byte[], CancellationToken, Task<ByteResult>>(fun payload ct ->
            try
                let request = MessagePackSerializer.Deserialize<CodeActionResolveRequest>(payload, cancellationToken = ct)
                match FSharpCodeFixes.resolveCodeAction codeFixState request.Id with
                | Some edit -> Task.FromResult<ByteResult>(Helpers.serializeOk (toWorkspaceEditResult edit.DocumentChanges) ct)
                | None ->
                    // [REFACTOR-NEVER-SILENT] Never turn an expired action into an empty edit.
                    let reason = "the code action is no longer available: the document changed after it was offered; invoke the quick fix again"
                    Log.Warning("F# code action {ActionId} cannot resolve: {Reason}", request.Id, reason)
                    Task.FromResult<ByteResult>(ByteResult.Failure(reason))
            with ex ->
                Task.FromResult<ByteResult>(ByteResult.Failure(ex.Message))))

        // Inlay hints
        base.Register("textDocument/inlayHint", Helpers.handle (fun (request: InlayHintRequest) ->
            FSharpInlayHints.getInlayHints workspace request.FilePath request.StartLine request.EndLine) (Helpers.listOf id))

        // Compiler truth and analyzers share one uncached query boundary.
        base.Register("workspace/diagnostics", Helpers.handleWithCancellation (fun (requestPath: string) ct ->
            FSharpDiagnosticQueries.get
                { Workspace = workspace
                  AnalyzersEnabled = analyzersEnabled
                  Analyzers = analyzerConfig
                  NotifyScopeChanged = fun changed token -> this.NotifyScopeChangeAsync(changed, token) }
                requestPath ct) Helpers.resultOf)

        // Formatting preview (Fantomas diff)
        base.Register("textDocument/formattingPreview", Func<byte[], CancellationToken, Task<ByteResult>>(fun payload ct ->
            task {
                try
                    let request = MessagePackSerializer.Deserialize<PositionRequest>(payload, cancellationToken = ct)
                    let! preview = FSharpFeatures.formatPreview workspace request.FilePath
                    match preview with
                    | Some result ->
                        return Helpers.serializeOk { Original = result.Original; Formatted = result.Formatted } ct
                    | None -> return Helpers.nilResult ()
                with ex ->
                    return ByteResult.Failure(ex.Message)
            }))

        // Completion [SHARPLSP-FEATURES-INTELLIGENCE]
        base.Register("textDocument/completion", Helpers.atPosition (FSharpCompletion.getCompletions workspace) (Helpers.listOf Helpers.toCompletionItem))

        // Completion resolve: the `open` an unopened item needs [SHARPLSP-FEATURES-INTELLIGENCE-COMPLETION-OPEN]
        base.Register("completionItem/resolve", Helpers.handle (fun (request: CompletionResolveRequest) ->
            FSharpCompletion.resolve workspace request.FilePath request.Index) (fun edits ct ->
            Helpers.serializeOk { AdditionalEdits = edits |> List.map Helpers.toTextEditResult |> Array.ofList } ct))

        // Code lens [SHARPLSP-FEATURES-CODE-LENS]
        base.Register("textDocument/codeLens", Helpers.handleWithCancellation (fun (request: FileRequest) ct ->
            FSharpCodeLens.getCodeLensesWithCancellation workspace request.FilePath ct) (Helpers.listOf (fun (lens: FSharpCodeLens.CodeLensEntry) ->
            { CodeLensItemResult.Line = lens.Line
              Character = lens.Character
              Title = lens.Title })))

        // Background warm-up, one project per request [SHARPLSP-FEATURES-WARM-UP]
        base.Register("workspace/warm", Helpers.handleWithCancellation (fun (index: int) ct ->
            FSharpWarmUp.warmProject workspace index ct) Helpers.serializeOk)

        // Document symbols [SE-FSHARP-SYMBOLS]
        base.Register("textDocument/documentSymbol", Helpers.handle (fun (request: FileRequest) ->
            FSharpSymbols.documentSymbols workspace request.FilePath) (Helpers.listOf Helpers.toDocumentSymbol))
        base.Register("textDocument/documentSymbols", Helpers.handleWithCancellation (fun (request: FilesRequest) ct ->
            FSharpSymbols.documentSymbolsOf workspace request.FilePaths ct) (fun files ct ->
            Helpers.serializeOk
                (files |> Array.map (fun (path, symbols) ->
                    { FilePath = path; Symbols = symbols |> List.map Helpers.toDocumentSymbol |> Array.ofList })) ct))

        // Signature help [SHARPLSP-FEATURES-INTELLIGENCE]
        base.Register("textDocument/signatureHelp", Helpers.atPosition (FSharpSignature.signatureHelp workspace) (Helpers.optionOf Helpers.toSignatureHelp))

        // Prepare rename [RENAME-FSHARP-PREPARE]
        base.Register("textDocument/prepareRename", Helpers.prepareRenameHandler workspace)

        // Rename [RENAME-FSHARP-APPLY]
        base.Register("textDocument/rename", Helpers.renameHandler workspace)
        base.Register("textDocument/renameIdentity", Helpers.renameIdentityHandler workspace)
        base.Register("workspace/renameForeign", Helpers.renameForeignHandler workspace)

        // A symbol C# or Razor uses, named by identity: where F# declares it and every F#
        // use. [DEFINITION-CROSSLANG-IDENTITY] [REFERENCES-CROSS-LANGUAGE]
        // Live C# text, so definition lands where the editor shows the declaration. [DEFINITION-CROSSLANG]
        base.Register("workspace/csharpBuffers", Func<byte[], CancellationToken, Task<ByteResult>>(fun payload ct ->
            let request = MessagePackSerializer.Deserialize<CSharpBuffersRequest>(payload, cancellationToken = ct)
            workspace.CSharpBuffers.Clear()
            for buffer in request.Buffers do
                workspace.CSharpBuffers[buffer.FilePath] <- buffer.NewText
            Task.FromResult(Helpers.serializeOk "ok" ct)))

        base.Register("workspace/declarationForeign", Helpers.foreignLocationsHandler (FSharpForeignSymbols.declarations workspace))
        base.Register("workspace/referencesForeign", Helpers.foreignLocationsHandler (FSharpForeignSymbols.uses workspace))

        // Call hierarchy prepare [SHARPLSP-FEATURES-NAVIGATION]
        base.Register("textDocument/prepareCallHierarchy", Helpers.atPosition (FSharpHierarchy.prepareCall workspace) (Helpers.optionOf Helpers.toHierItem))

        // Incoming calls [SHARPLSP-FEATURES-NAVIGATION]
        base.Register("callHierarchy/incomingCalls", Helpers.atPositionWithCancellation (FSharpHierarchy.incomingCallsWithSites workspace) (Helpers.listOf Helpers.toHierCall))

        // Outgoing calls [SHARPLSP-FEATURES-NAVIGATION]
        base.Register("callHierarchy/outgoingCalls", Helpers.atPosition (FSharpHierarchy.outgoingCallsWithSites workspace) (Helpers.listOf Helpers.toHierCall))

        // Type hierarchy prepare [SHARPLSP-FEATURES-NAVIGATION]
        base.Register("textDocument/prepareTypeHierarchy", Helpers.atPosition (FSharpHierarchy.prepareType workspace) (Helpers.optionOf Helpers.toHierItem))

        // Supertypes [SHARPLSP-FEATURES-NAVIGATION]
        base.Register("typeHierarchy/supertypes", Helpers.atPosition (FSharpHierarchy.supertypes workspace) (Helpers.listOf Helpers.toHierItem))

        // Subtypes [SHARPLSP-FEATURES-NAVIGATION]
        base.Register("typeHierarchy/subtypes", Helpers.atPositionWithCancellation (FSharpHierarchy.subtypes workspace) (Helpers.listOf Helpers.toHierItem))

    /// The owning project changes compiler inputs after didChange has returned.
    /// Invalidate the host query even when the IPC request stream is idle. [DIAG-IPC-REFRESH]
    member private this.NotifyDiagnosticChange(ct: CancellationToken) =
        this.NotifyAsync("diagnostics/refresh", String.Empty, ct)

    /// Keep the process under its memory budget for the life of the returned timer; the
    /// process entry point starts it, so in-process test hosts never exit on it.
    /// [SIDECAR-PROCESS-MEMORY]
    member _.StartMemoryBudget() = FSharpMemoryBudget.start workspace

    member private this.NotifyScopeChangeAsync(changed: bool, ct: CancellationToken) =
        task {
            if changed && refreshSupported then
                let! result = this.NotifyDiagnosticChange(ct)
                return not result.IsError
            else return true
        }

    /// A script's packages are resolved: its options are resolved again, now from its
    /// whole text, and the host is told its diagnostics changed. [SCRIPT-FSX-NUGET]
    member private this.ScriptPackagesResolvedAsync(path: string) =
        task {
            try
                let! _ = FSharpDiagnosticQueries.refreshInputs workspace path CancellationToken.None
                if refreshSupported then
                    let! result = this.NotifyDiagnosticChange(CancellationToken.None)
                    if result.IsError then
                        Serilog.Log.Warning("F# diagnostic invalidation delivery failed")
            with ex ->
                Serilog.Log.Warning(ex, "F# script package completion was not delivered")
        }

    member private this.AdoptOwnerAsync(filePath: string, ct: CancellationToken) =
        task {
            match! FSharpOwningProject.adoptOwner workspace filePath with
            | None -> ()
            | Some adoption ->
                do! adoption
                if refreshSupported then
                    let! result = this.NotifyDiagnosticChange(ct)
                    if result.IsError then
                        Serilog.Log.Warning("F# diagnostic invalidation delivery failed")
        }
