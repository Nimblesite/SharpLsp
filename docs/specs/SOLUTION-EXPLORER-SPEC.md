# Solution Explorer Specification `[SE-SOLUTION-EXPLORER]`

> 🔥 **Config yes, feature flags never.** Configuration that lets a user turn something **off** is fine. A flag that keeps **backwards compatibility or legacy behaviour** alive is burned with max prejudice, together with the code it guards: there is no backwards compatibility. **Legacy code is illegal, and so is building on it:** replace or delete it first. **"Experimental" is banned:** a feature works, or it does not go into the PR. **No half-baked features:** every workflow, UI included, is caked in assertions and input permutations and formally verified. ([SHARPLSP-ARCHITECTURE-NO-FEATURE-FLAGS], [SHARPLSP-ARCHITECTURE-NO-EXPERIMENTAL], [SHARPLSP-ARCHITECTURE-NO-HALF-BAKED])

## Overview `[SE-OVERVIEW]`

The Solution Explorer is a VS Code tree view that displays the full code hierarchy of a .NET solution: solutions, projects, namespaces, types, and members. It accepts legacy `.sln` and XML `.slnx` solution files. It is powered by custom LSP requests (`sharplsp/workspaceSymbols` with `lazy: true` for the project list, and `sharplsp/projectSymbols` per expanded project) served off-loop by a single coalescing explorer worker thread (`workspace_symbols/worker.rs`), backed by the read-ahead explorer cache (`explorer_cache.rs`), the sidecar `solution/read` model, tree-sitter parsing in the Rust host for C#, and the FCS sidecar's batched `textDocument/documentSymbols` for F# ([SE-FSHARP-SYMBOLS], [PERF-PROGRESSIVE-LOAD]).

## Architecture `[SE-ARCHITECTURE]`

```mermaid
flowchart TB
    VIEW["VS Code Tree View"] --> PROVIDER["SolutionExplorerProvider<br/>TypeScript"]
    PROVIDER --> REQUEST["sharplsp/workspaceSymbols request"]
    REQUEST --> WORKER["Rust Host Explorer Worker<br/>(coalescing, off-loop)"]
    WORKER --> CACHE["explorer_cache.rs<br/>(read-ahead before workspace/open)"]
    CACHE --> SLN["solution/read sidecar request"]
    WORKER --> TS["tree-sitter parsing (C#)"]
    CACHE --> FCS["FCS sidecar batched documentSymbols (F#)"]
    SLN --> SLNOUT[".sln / .slnx → projects, folders, solution items"]
    TS --> CSOUT[".csproj → .cs files"]
    FCS --> FSOUT[".fsproj → .fs files"]
```

### Language-Specific Symbol Extraction [SE-FSHARP-SYMBOLS]

Per-file symbols are sourced by language, never by a single parser:

| Language | Source | Rationale |
|----------|--------|-----------|
| C# (`.cs`) | tree-sitter parsing in the Rust host | The host owns the C# grammar. |
| F# (`.fs`) | FCS sidecar batched `textDocument/documentSymbols` (read ahead into `explorer_cache.rs`) | The host has no F# grammar; every `.fs` file and its symbols MUST appear under an `.fsproj` exactly as C# does under `.csproj`, parsed in parallel in one batched sidecar request ahead of compiler load. |

The F# path sends uncached `.fs` files in ONE batched `textDocument/documentSymbols` request that the FCS sidecar parses in parallel, mapping nested FCS modules, namespaces, types, DU cases, and members into the shared `FileSymbol`/`SymbolNode` tree using full ranges. Before `workspace/open` runs, the host prefetches the solution model, F# Compile items, and F# file symbols into `explorer_cache.rs` so the explorer tree renders immediately while compilers restore and evaluate ([PERF-PROGRESSIVE-LOAD]). When the F# sidecar is unavailable, `.fs` files contribute no symbols without failing the request.

Which files a project lists differs by language too. A `.csproj` lists the `.cs` and `.fs` files under its folder, and so does a `.fsproj` whose sources are just that. A `.fsproj` that turns `EnableDefaultCompileItems` off, or names a Compile include outside its folder, lists its evaluated Compile items instead, in compile order and wherever they sit on disk. A project kept in `.vscode/` that compiles `../Source/Main.fs` (#493) therefore lists `Main.fs`. The F# sidecar's `project/compileItems` decides from the project XML and evaluates only such a project, answering none for any other; results are cached in `explorer_cache.rs` stamped by the project file and implicit `Directory.Build.props`/`Directory.Build.targets`/`Directory.Packages.props` ancestors. Signature files are not listed: their symbols are their `.fs` file's. When the sidecar cannot evaluate the project, the host logs why and lists the project's folder instead. Implementations: `src/sharplsp/src/project_sources.rs`, `src/sharplsp/src/explorer_cache.rs`, and `src/sharplsp/src/workspace_symbols/worker.rs`.

Function bindings with parameters and lambda-valued bindings use the `Function` kind,
including when FCS supplies a field glyph. Classification uses the FCS binding AST;
ordinary value bindings keep their field kind. The outline and standard workspace
symbol search share this classification.

### Live-Buffer Path Identity [SE-LIVE-BUFFER]

`sharplsp/workspaceSymbols` MUST parse the latest open VFS text, including unsaved successive edits; disk content is used only when no open document denotes the source file.

Editor URIs and project models can name one file differently: for example, Windows can supply `C:\Users\RUNNER~1\...` while the sidecar supplies `C:\Users\runneradmin\...`. On open, the VFS stores the resolved editor path as document state, then native-path lookup compares both the original URI path and its canonical path. Comparison ignores Windows verbatim prefixes and casing. The VS Code explorer tests cover unsaved and burst edits; VFS regression tests cover reverse-alias lookup. Implementations: `src/sharplsp/src/vfs.rs`, `src/sharplsp/src/workspace_symbols.rs`, and `src/editors/vscode/src/test/suite/solution-explorer.test.ts`.

### Request: `sharplsp/workspaceSymbols` and `sharplsp/projectSymbols` `[SE-WORKSPACE-SYMBOLS-REQUEST]`

**Params (`sharplsp/workspaceSymbols`):**
```json
{ "solution": "/path/to/Solution.slnx", "lazy": true }
```

`lazy` is optional and defaults to `false` (returning every project's symbols inline for non-lazy callers). When `lazy: true` (used by the VS Code Solution Explorer so large solutions never serialize or retain an entire symbol tree in host or extension memory at once, [PERF-PROGRESSIVE-LOAD]), every project entry is returned with `symbols: []` — carrying only names, paths, `parentFolder`, and `solutionFolders`.

**Params (`sharplsp/projectSymbols`):**
```json
{ "solution": "/path/to/Solution.slnx", "project": "/absolute/path/to/Project.csproj" }
```

Returns a single `ProjectNode` (`{ name, path, parentFolder, symbols }`) identical to the project's entry in the full response, answered by the coalescing explorer worker thread (`workspace_symbols/worker.rs`) from the read-ahead cache (`explorer_cache.rs`) and live VFS buffers ([SE-LIVE-BUFFER]). Requesting an unknown project path returns an LSP error.

`solution` may also name a single `.csproj`/`.fsproj`, which stands for itself, or a folder,
which stands for every C# and F# project under it (build output skipped, in path order). Both
answer with no `solutionFolders`. This is what a workspace without a solution discovers its tests
from ([TEST-GOTO-SOURCE]).

**Response:**
```json
{
  "solutionFolders": [
    {
      "name": "src",
      "guid": "/src/",
      "parentGuid": null
    }
  ],
  "projects": [
    {
      "name": "ProjectName",
      "path": "/absolute/path/to/Project.csproj",
      "parentFolder": "src",
      "symbols": [
        {
          "file": "/absolute/path/to/File.cs",
          "symbols": [
            {
              "name": "MyNamespace",
              "kind": "Namespace",
              "detail": null,
              "access": null,
              "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 10, "character": 1 } },
              "selectionRange": { "start": { "line": 0, "character": 10 }, "end": { "line": 0, "character": 21 } },
              "children": [
                {
                  "name": "MyClass",
                  "kind": "Class",
                  "detail": "BaseClass",
                  "access": "public",
                  "range": { ... },
                  "children": [ ... ]
                }
              ]
            }
          ]
        }
      ]
    }
  ]
}
```

`range` spans the whole declaration, attributes included. `selectionRange` is the declared name
alone: the C# tree-sitter name node, or the F# identifier FCS reports. An F# namespace has kind
`Namespace` and a module `Module`, since they compile differently; F# lists each module and type as
its own top-level entry, named relative to the file's root namespace or module (`Inner.Deeper`). A reveal lands on
`selectionRange`, so an attributed member opens on its name, not on its `[Fact]` line
([TEST-GOTO-SOURCE]).

### Symbol Kinds `[SE-SYMBOL-KINDS]`

| Kind | Tree-sitter Node | Icon | Theme Color |
|------|-----------------|------|-------------|
| Namespace | `namespace_declaration`, `file_scoped_namespace_declaration` | `symbol-namespace` | `symbolIcon.namespaceForeground` |
| Class | `class_declaration`, `record_declaration` | `symbol-class` | `symbolIcon.classForeground` |
| Struct | `struct_declaration` | `symbol-struct` | `symbolIcon.structForeground` |
| Interface | `interface_declaration` | `symbol-interface` | `symbolIcon.interfaceForeground` |
| Enum | `enum_declaration` | `symbol-enum` | `symbolIcon.enumeratorForeground` |
| EnumMember | `enum_member_declaration` | `symbol-enum-member` | `symbolIcon.enumeratorMemberForeground` |
| Method | `method_declaration` | `symbol-method` | `symbolIcon.methodForeground` |
| Constructor | `constructor_declaration` | `symbol-constructor` | `symbolIcon.constructorForeground` |
| Property | `property_declaration` | `symbol-property` | `symbolIcon.propertyForeground` |
| Field | `field_declaration` | `symbol-field` | `symbolIcon.fieldForeground` |
| Event | `event_declaration` | `symbol-event` | `symbolIcon.eventForeground` |
| Function | `delegate_declaration` | `symbol-method` | `symbolIcon.functionForeground` |
| Constant | — | `symbol-constant` | `symbolIcon.constantForeground` |

### Special Node Icons `[SE-SYMBOL-ICONS]`

| Node | Icon | Color |
|------|------|-------|
| Solution (.sln/.slnx) | `package` | `terminal.ansiGreen` |
| Project (.csproj/.fsproj) | `project` | `terminal.ansiCyan` |

### Access Modifier Extraction `[SE-SYMBOL-ACCESS]`

The `access` field is extracted from tree-sitter `modifier` child nodes. Recognized values:

- `public`
- `private`
- `protected`
- `internal`
- `protected internal` (two modifiers joined)
- `private protected` (two modifiers joined)

When no access modifier is present, `access` is `null`.

## Tree Hierarchy `[SE-TREE]`

```mermaid
flowchart LR
    SLN["Solution<br/>SharpLsp.Sidecars.sln"] --> PROJ["Project<br/>SharpLsp.Sidecar.Common"]
    PROJ --> NSROOT["Namespace<br/>SharpLsp.Sidecar.Common"]
    NSROOT --> NSMESSAGES["Namespace<br/>Messages"]
    NSROOT --> NSIPC["Namespace<br/>Ipc"]
    NSMESSAGES --> ENVELOPE["Class<br/>Envelope"]
    NSMESSAGES --> SIDECARHOST["Class<br/>SidecarHost"]
    ENVELOPE --> PROPID["Property<br/>Id : uint?"]
    ENVELOPE --> PROPMETHOD["Property<br/>Method : string?"]
    NSIPC --> ROUTER["Class<br/>MessageRouter"]
    ROUTER --> REGISTER["Method<br/>Register"]
    ROUTER --> HANDLE["Method<br/>HandleAsync"]
```

### File-Scoped Namespace Handling `[SE-TREE-FILE-NAMESPACE]`

`tree-sitter-c-sharp` 0.23 emits `file_scoped_namespace_declaration` without nesting subsequent type declarations as children. The Rust host detects this pattern and reparents root-level types into the single file-scoped namespace.

### Namespace Merging `[SE-TREE-NAMESPACE-MERGE]`

Symbols from multiple files sharing the same namespace within a project are merged into a single namespace node. A namespace declared inside another (`namespace A { namespace B { } }`) merges under its full name `A.B`, into the same node a `namespace A.B` declaration lands in.

### Namespace Nesting `[SE-TREE-NAMESPACE-NEST]`

Namespaces nest on `.` like folders, in C# and F# alike: `Serilog.Core` is a child row `Core` under `Serilog`, and `Serilog.Core.Sinks` a child `Sinks` under that.

1. A namespace row lists its child namespaces first, then the types it declares itself — folders before files.
2. A segment that declares no types of its own and has exactly one child folds into that child's row: a project whose code all lives under `SharpLsp.Sidecar.Common` shows one `SharpLsp.Sidecar.Common` row, not three nested clicks. A segment with two or more children, or with types of its own, is its own row (`SharpLsp.TestFixtures` over `Refactors` and `RenameCoverage`).
3. Every row keeps a parent link to the row above it, so [SE-ACTIVE-EDITOR-SYNC] reveal walks an unbroken chain, and **Copy Qualified Name** joins the rows' names back into the full name (`TestFixtures.Nested.Outer`).
4. The layout is the `sharplsp.solutionExplorer.nestNamespaces` setting (boolean, default **true**). `false` restores one flat row per namespace, under its full name.
5. The view's title bar carries the toggle: **Flatten Namespaces** (`$(list-flat)`, `sharplsp.flattenNamespaces`) while nested and **Nest Namespaces** (`$(list-tree)`, `sharplsp.nestNamespaces`) while flat, each shown by a `config.sharplsp.solutionExplorer.nestNamespaces` when-clause. A toggle writes the setting where it takes effect: the workspace when the workspace pins a value, else the user settings. The tree re-renders from the reactive `nestNamespaces` signal without a new LSP request.

### Loading Feedback `[SE-LOADING-FEEDBACK]`

Solution loading MUST run in the background with a visible progress bar, and the Solution Explorer and editor UI MUST remain usable throughout ([PERF-PROGRESSIVE-LOAD]). The tree MUST NEVER sit blank, and once a solution's projects are known it MUST NEVER be replaced by a single solution-wide spinner row.

1. **Reactive load state (`state.ts`, `project-symbols.ts`):**
   - `loadPhase` tracks the client-side pipeline phase: `discovering` while scanning for `.sln`/`.slnx` files, `loading` (with `solutionPath`) while fetching initial workspace structure, and `idle` otherwise.
   - `loadProgress` tracks live per-language and per-project background load state populated reactively from `sharplsp/loadProgress` notifications ([PERF-PROGRESSIVE-LOAD]), matched by normalized path ([SHARPLSP-ARCHITECTURE-PATHS]).
   - `projectSymbols` tracks per-project lazy symbol load state (`Map<normalizedProjectPath, 'loading' | 'loaded' | 'error'>`). Switching solutions or clearing state clears `projectSymbols` and drops late `sharplsp/projectSymbols` replies. Each request has a unique token. A reply for a removed project stays stale if the same project path returns.
2. **Non-blocking lazy tree rendering (`tree.ts`, `tree-build.ts`, `explorer-state.ts`):**
   - Only while `loadPhase` is `discovering`, or while `loadPhase` is `loading` and NO projects are known yet for that solution (neither from `sharplsp/workspaceSymbols` nor from `sharplsp/loadProgress`), the tree shows a single spinner root (`loading~spin`, `contextValue: feedback`) reading `Searching for solutions…` or `Loading <solution file name>…`.
   - The moment projects are known — whether from `sharplsp/workspaceSymbols` (`lazy: true`) or from early `sharplsp/loadProgress` notifications — the tree displays the solution root and its project nodes immediately and NEVER collapses back to a solution-wide spinner during background sidecar loading or subsequent refreshes. Unloaded projects render collapsed (`Collapsed`) with an expand arrow even before their symbols are fetched.
   - Expanding an unloaded project (`getChildren(projectNode)`) writes `'loading'` into `projectSymbols`, displays a `loading~spin` child row (`Loading symbols…`), requests `sharplsp/projectSymbols` for that single project, and on completion writes `'loaded'` and rebuilds ONLY that project node via granular `onDidChangeTreeData(projectNode)`.
   - Active-editor sync ([SE-ACTIVE-EDITOR-SYNC]) fetches ONLY the active document's owning unloaded project before revealing the node; source document edits re-fetch ONLY the edited file's owning loaded project via `sharplsp/projectSymbols` without calling `sharplsp/workspaceSymbols`, while structural `.sln`/`.slnx`/`.csproj`/`.fsproj` changes or manual refreshes re-fetch the lazy project list and already-loaded projects without loading collapsed projects.
   - Each project node reflects its own live load phase from `loadProgress`:
     - `restoring`: `loading~spin` icon, description `restoring…`
     - `loading`: `loading~spin` icon, description `loading…`
     - `loaded` (or no active load): cyan `project` icon, full navigable namespaces and symbols usable immediately while sibling projects continue loading
     - `failed`: `warning` icon (`list.warningForeground`), description `load failed`, with the failure detail in its tooltip
   - Progress bursts MUST NOT trigger full tree rebuilds or collapse expanded nodes once projects are rendered: `SolutionExplorerProvider` coalesces updates and refreshes only changed project nodes in-place (`onDidChangeTreeData.fire(projectNode)`), and `project-deps-store` batches initial project tracking into one signal emission so loading an N-project solution builds the tree once instead of N+1 times.
3. **Progress bar and status bar (`solution-load.ts`, `status.ts`, `load-progress.ts`):**
   - Every solution load path — configured, remembered, auto-selected, user-picked, explicitly opened, or server-initiated via `sharplsp/loadProgress` — drives VS Code's native progress bar on the Solution Explorer view (`window.withProgress` with `{ location: { viewId: VIEW_SOLUTION_EXPLORER } }`) for the entire active span (discovery, initial symbols fetch, and background sidecar loading), reporting progress messages and percentage increments (`Loading N/M projects`).
   - A Signal owns each native bar's target, reporter identity, and progress. Switching to a different solution settles the previous bar and starts its replacement from zero. A late reporter from the previous bar leaves the replacement untouched. [Progress bar proof](../../src/proofs/ProgressiveExplorer.lean)
   - `SharpLspStatusBar` reactively displays compact background progress (`$(loading~spin) SharpLsp · Loading N/M` or `Restoring N/M`, with a tooltip naming the solution, counts, and active project) and returns cleanly to its normal `ServerState` (`$(flame) SharpLsp`) once loading finishes or stops.
4. **Guaranteed teardown and stale-load isolation:** Every client load phase ends in `finally` with identity-checking so a superseded load never clears a newer load's feedback. A load whose fetch is overtaken by a refresh of the same solution ends with the refresh's answer, never before it (`newestFetch`). The client checks its centralized selection generation before showing the selected tree, remembering the selection, or clearing progress after a failed load request. [The Lean model](../../src/proofs/SolutionSelection.lean) verifies that a superseded generation can no longer make those writes. Delayed `sharplsp/workspaceSymbols` responses and late `sharplsp/loadProgress` notifications belonging to a superseded solution are discarded. Background progress bars and per-project spinners terminate on terminal `sharplsp/loadProgress` (`ready` / `failed`), `state.clear()`, switching solutions, or server stop.
   - Startup configuration discovery captures the selection generation before asking the server. If the user selects a solution before the reply arrives, the reply must leave the manual selection and its progress intact.

## Sort Order `[SE-SORT]`

Three sort modes are available, cycled via a toolbar button:

| Mode | Behavior | Icon |
|------|----------|------|
| Natural (default) | Source file order — symbols appear as declared | `$(list-ordered)` |
| Alphabetical | A-Z by symbol name at every level | `$(case-sensitive)` |
| Accessibility | Grouped by access modifier, then alphabetical | `$(shield)` |

### Accessibility Sort Priority `[SE-SORT-ACCESS]`

| Priority | Access Level |
|----------|-------------|
| 0 | `public` |
| 1 | `protected internal` |
| 2 | `internal` |
| 3 | `protected` |
| 4 | `private protected` |
| 5 | `private` |
| 6 | No modifier (implicit) |

Within each access group, symbols are sorted alphabetically.

### Sort Scope `[SE-SORT-SCOPE]`

- Sorting applies recursively to namespace children, type children, and nested members
- Namespace rows sort before every other row at the same level, in every mode, like folders before files ([SE-TREE-NAMESPACE-NEST])
- Project order within a solution is preserved (follows `.sln` or `.slnx` declaration order)
- Sorting is client-side only — the current LSP response remains in shared reactive state and is re-sorted without a new request

### Context Key `[SE-SORT-CONTEXT]`

The current sort order is exposed via VS Code context key `sharplsp.sortOrder` (values: `natural`, `alphabetical`, `accessibility`). This controls which toolbar icon is visible.

## Commands `[SE-COMMANDS]`

| Command | Title | Icon | When |
|---------|-------|------|------|
| `sharplsp.selectSolution` | Select Solution | `$(folder-opened)` | Always |
| `sharplsp.refreshExplorer` | Refresh Explorer | `$(refresh)` | Always |
| `sharplsp.sortNatural` | Sort: Source Order | `$(list-ordered)` | `sharplsp.sortOrder == natural` |
| `sharplsp.sortAlphabetical` | Sort: Alphabetical | `$(case-sensitive)` | `sharplsp.sortOrder == alphabetical` |
| `sharplsp.sortAccessibility` | Sort: Accessibility | `$(shield)` | `sharplsp.sortOrder == accessibility` |
| `sharplsp.flattenNamespaces` | Flatten Namespaces | `$(list-flat)` | `config.sharplsp.solutionExplorer.nestNamespaces` |
| `sharplsp.nestNamespaces` | Nest Namespaces | `$(list-tree)` | `!config.sharplsp.solutionExplorer.nestNamespaces` |

All three sort commands cycle to the next sort mode.

## Retry Logic `[SE-REQUEST-RETRY]`

The workspace symbols request retries up to three times with a two-second delay when the LSP client is unavailable or the connection fails transiently.

## Hover / Quick Info `[SE-HOVER]`

On symbol hover, the extension sends `textDocument/hover` at the declaration position and renders the response as a tree-item `MarkdownString`, reusing the editor pipeline specified by [HOVER-SPEC.md](HOVER-SPEC.md).

## Context Menus `[SE-CONTEXT-MENUS]`

`view/item/context` contributions are scoped by each node's `contextValue`.

### Sort Members `[SE-CONTEXT-SORT-MEMBERS]`

**Sort Members** reorders source members for Class, Struct, Interface, Enum, and Record nodes.

| Property | Value |
|----------|-------|
| Command | `sharplsp.sortMembers` |
| Title | Sort Members |
| When | `view == sharplsp.solutionExplorer && viewItem =~ /^symbol\.(class\|struct\|interface\|enum\|record)$/` |
| Group | `1_modification` |

#### Sort Hierarchy `[SE-CONTEXT-SORT-HIERARCHY]`

1. **Accessibility** — members are grouped by access modifier using [SE-SORT-ACCESS]
2. **Category** — within each accessibility group, members are grouped by kind:

| Priority | Category |
|----------|----------|
| 0 | Constants |
| 1 | Fields |
| 2 | Constructors |
| 3 | Finalizers (destructors) |
| 4 | Delegates |
| 5 | Events |
| 6 | Enums |
| 7 | Interfaces |
| 8 | Properties |
| 9 | Indexers |
| 10 | Operators |
| 11 | Methods |
| 12 | Structs |
| 13 | Classes |
| 14 | Records |

3. **Alphabetical** — within each category group, members are sorted A-Z by name

#### Settings `[SE-CONTEXT-SORT-SETTINGS]`

The sort hierarchy is configurable via the `sharplsp.memberSortOrder` setting:

```json
{
  "sharplsp.memberSortOrder": {
    "hierarchy": ["accessibility", "category", "alphabetical"],
    "accessibilityOrder": [
      "public",
      "protected internal",
      "internal",
      "protected",
      "private protected",
      "private"
    ],
    "categoryOrder": [
      "constant",
      "field",
      "constructor",
      "finalizer",
      "delegate",
      "event",
      "enum",
      "interface",
      "property",
      "indexer",
      "operator",
      "method",
      "struct",
      "class",
      "record"
    ]
  }
}
```

| Setting | Type | Default | Description |
|---------|------|---------|-------------|
| `sharplsp.memberSortOrder.hierarchy` | `string[]` | `["accessibility", "category", "alphabetical"]` | Sort tiebreaker order. Valid values: `accessibility`, `category`, `alphabetical` |
| `sharplsp.memberSortOrder.accessibilityOrder` | `string[]` | See above | Access modifier priority (first = highest) |
| `sharplsp.memberSortOrder.categoryOrder` | `string[]` | See above | Member kind priority (first = highest) |

#### Implementation `[SE-CONTEXT-SORT-IMPLEMENTATION]`

Sort Members edits the source file:

1. User right-clicks a type node → selects "Sort Members"
2. Extension reads the type's `range` from the symbol data
3. Extension sends a `sharplsp/sortMembers` LSP request with the document URI and the type's range
4. Rust host uses tree-sitter to parse the type body, identify member declarations, and compute the sorted order
5. Rust host returns a `TextEdit[]` that reorders the members
6. Extension applies the edits via `workspace.applyEdit`

The tree view auto-refreshes after the edit (existing `onDidChangeTextDocument` listener).

#### Directive Blocks `[SE-CONTEXT-SORT-DIRECTIVES]`

A sort MUST NOT part a preprocessor directive from the one it pairs with. `#if … #endif` and `#region … #endregion`, with everything between them, move as one member. The block sorts by the first member it holds, and the members inside keep their order. In an `enum`, where a comma inside the block parts it from the next member, the block travels with that next member instead. A conditional that opens inside a member travels with that member. A sorted file holds exactly the text it held before.

### Copy Qualified Name `[SE-CONTEXT-COPY-QUALIFIED]`

**Copy Qualified Name** copies `Namespace.Type.Member` for any symbol node.

| Property | Value |
|----------|-------|
| Command | `sharplsp.copyQualifiedName` |
| Title | Copy Qualified Name |
| When | `view == sharplsp.solutionExplorer && viewItem =~ /^symbol\./ ` |
| Group | `9_cutcopypaste` |

The qualified name is built by walking the tree from the node to the root, collecting namespace and type names.

### Copy Name `[SE-CONTEXT-COPY-NAME]`

**Copy Name** copies the unqualified name of a symbol, project, or solution.

| Property | Value |
|----------|-------|
| Command | `sharplsp.copyName` |
| Title | Copy Name |
| When | `view == sharplsp.solutionExplorer && viewItem =~ /^(symbol\.\|solution\|project)/ ` |
| Group | `9_cutcopypaste` |

### Reveal in File Explorer `[SE-CONTEXT-REVEAL]`

**Reveal in File Explorer** reveals a symbol's source file in VS Code's file explorer.

| Property | Value |
|----------|-------|
| Command | `sharplsp.revealInExplorer` |
| Title | Reveal in File Explorer |
| When | `view == sharplsp.solutionExplorer && viewItem =~ /^symbol\./ ` |
| Group | `3_open` |

### Collapse All Children `[SE-CONTEXT-COLLAPSE]`

**Collapse All Children** collapses every descendant of a collapsible node.

| Property | Value |
|----------|-------|
| Command | `sharplsp.collapseChildren` |
| Title | Collapse All Children |
| When | `view == sharplsp.solutionExplorer` |
| Group | `inline` |

## Build, Run, and Debug Actions `[SE-ACTIONS]`

### Build and Rebuild `[SE-ACTIONS-BUILD]`

Solution and project nodes expose **Build** and **Rebuild**.

| Property | Value |
|----------|-------|
| Command | `sharplsp.build` |
| Title | Build |
| When | `view == sharplsp.solutionExplorer && viewItem =~ /^(solution\|project)$/` |
| Group | `2_build@1` |

| Property | Value |
|----------|-------|
| Command | `sharplsp.rebuild` |
| Title | Rebuild |
| When | `view == sharplsp.solutionExplorer && viewItem =~ /^(solution\|project)$/` |
| Group | `2_build@2` |

**Build Behavior:**
- On solution: runs `dotnet build <solution.sln|solution.slnx>` with configured extra args
- On project: runs `dotnet build <project.csproj>` with configured extra args
- Output appears in VS Code terminal
- Progress notification shown during build

### Buildable Fixture Solutions `[SE-ACTIONS-BUILD-FIXTURES]`

Every solution offered by the checked-in VS Code fixture workspace MUST build all
three declared projects in Debug and Release. `.sln` and `.slnx` must produce the
same F# and C# assemblies from a copy without `bin` or `obj`; a zero exit code
without those assemblies is not a successful build. The `.sln` MUST declare both
solution configurations and each project's active/build mapping.

These projects are semantic-test libraries, not .NET test projects. An empty test
listing for these libraries is correct; their names do not imply test-framework
references. Actual Test Explorer discovery is covered by [TEST-DISCOVERY-FQN] and
[TEST-MTP-DISCOVERY]. `fixture-solutions.test.ts` protects the build contract in
both platform workspace chunks. It exists because a `.sln` with no configuration
mappings made `dotnet build` warn "Unable to find a project to restore!", build
nothing and still exit zero with "Build succeeded"
([#273](https://github.com/Nimblesite/SharpLsp/issues/273)).

### Run and Debug `[SE-ACTIONS-RUN-DEBUG]`

Project nodes expose **Run** and **Debug**. Both reuse the single launch-target
resolver of [DEBUG-FEATURES-LAUNCH-TARGET] — the tree node supplies the project,
nothing else differs — and both are the same commands the editor title bar and
the Command Palette contribute, per [DEBUG-FEATURES-LAUNCH-CONTRIBUTIONS].

| Property | Value |
|----------|-------|
| Command | `sharplsp.runProgram` |
| Title | Run Without Debugging |
| When | `view == sharplsp.solutionExplorer && viewItem == project` |
| Group | `3_run@1` |

| Property | Value |
|----------|-------|
| Command | `sharplsp.debugProgram` |
| Title | Debug Program |
| When | `view == sharplsp.solutionExplorer && viewItem == project` |
| Group | `3_run@2` |

**Run Behavior:**
- Runs `dotnet run --project <project.csproj>` with configured extra args
- Output appears in VS Code terminal

**Debug Behavior:**
- Starts a debug session using VS Code's debug API
- Uses the `sharplsp` debug configuration type
- Attaches debugger to the running process

### Configure Extra Arguments `[SE-ACTIONS-ARGS]`

| Property | Value |
|----------|-------|
| Command | `sharplsp.configureBuildArgs` |
| Title | Configure Build Arguments... |
| When | `view == sharplsp.solutionExplorer && viewItem =~ /^(solution\|project)$/` |
| Group | `9_configure@1` |

| Property | Value |
|----------|-------|
| Command | `sharplsp.configureRunArgs` |
| Title | Configure Run Arguments... |
| When | `view == sharplsp.solutionExplorer && viewItem == project` |
| Group | `9_configure@2` |

**Configuration Storage:**
- Per-project args stored in workspace state: `sharplsp.buildArgs.${projectPath}` and `sharplsp.runArgs.${projectPath}`
- Global defaults configured via settings:
  - `sharplsp.build.extraArgs` — default args for all build operations
  - `sharplsp.run.extraArgs` — default args for all run operations
  - `sharplsp.test.extraArgs` — default args for test operations

**Argument Precedence:**
1. Per-project configured args (highest priority)
2. Global setting `sharplsp.*.extraArgs`
3. No extra args (lowest priority)

## Solution Management `[SE-SOLUTION]`

### Add Project to Solution `[SE-SOLUTION-ADD]`

When a solution is loaded, `.csproj` and `.fsproj` files expose **Add to Solution**.

| Property | Value |
|----------|-------|
| Command | `sharplsp.addToSolution` |
| Title | Add to Solution |
| When | `resourceExtname == .csproj \|\| resourceExtname == .fsproj` |
| Group | `2_solution@1` |

**Behavior:**
- Runs `dotnet sln <current-solution> add <project-path>`
- Refreshes Solution Explorer after adding
- Shows error if no solution is loaded

### Add Existing Project from a Tree Row `[SE-SOLUTION-ADD-CONTEXT]`

`sharplsp.addProjectToSolution` appears on solution and project rows in `2_solution@1`,
and each `when` clause must match the `contextValue` the live row really carries
(`solution`, `project`) — the manifest and the tree provider are pinned together by tests.
A solution row opens a `.fsproj`/`.csproj` file picker and adds the chosen project to that solution.
A project row keeps that project's path and selects a workspace solution, including when the project has no solution parent.
The command palette retains its project-then-solution selection. The target picker also offers
**Create New Solution…**: it scaffolds a solution via `dotnet new sln` in the workspace root, adds the
project to it, and makes the new solution the loaded one. A workspace with no solution offers
**Create Solution** on a warning instead of dead-ending. Cancelling any picker makes no edit;
successful additions refresh the explorer. Tests exercise real F# and C# projects and verify solution membership.

### Remove Project from Solution `[SE-SOLUTION-REMOVE]`

Project nodes expose **Remove from Solution**.

| Property | Value |
|----------|-------|
| Command | `sharplsp.removeFromSolution` |
| Title | Remove from Solution |
| When | `view == sharplsp.solutionExplorer && viewItem == project` |
| Group | `7_modification@3` |

**Behavior:**
- Shows confirmation dialog before removing
- Runs `dotnet sln <solution> remove <project-path>`
- Refreshes Solution Explorer after removing

### Context Value Mapping `[SE-CONTEXT-VALUES]`

Nodes set `contextValue` by kind:

| Symbol Kind | contextValue |
|-------------|-------------|
| Class | `symbol.class` |
| Struct | `symbol.struct` |
| Interface | `symbol.interface` |
| Enum | `symbol.enum` |
| Record | `symbol.record` |
| Method | `symbol.method` |
| Property | `symbol.property` |
| Field | `symbol.field` |
| Event | `symbol.event` |
| Constructor | `symbol.constructor` |
| Constant | `symbol.constant` |
| EnumMember | `symbol.enumMember` |
| Namespace | `symbol.namespace` |
| Delegate | `symbol.delegate` |
| Solution | `solution` |
| Project | `project` |
| NuGet Package | `nugetPackage` |
| Project Reference | `projectReference` |
| Dependency Folder | `dependencyFolder` |

## Add Source File `[SE-ADD-FILE]`

In F#, compile ORDER matters: every new source file must land at a chosen
position in the `.fsproj`'s `<Compile>` list or the project stops compiling.
This feature adds source files without hand-editing the project file — F#
first ([SHARPLSP-ARCHITECTURE] Aim #2); there is intentionally no C#-only
variant.

### Request: `sharplsp/project/addCompileItem` `[SE-ADD-FILE-REQUEST]`

The XML mutation NEVER happens as text in any tier. The Rust host exposes
`sharplsp/project/addCompileItem` beside the NuGet requests and routes it to
the C# sidecar (an `MSBuild` edit is language-agnostic: `.csproj`, `.fsproj`,
`.props` alike), which inserts the item through
`Microsoft.Build.Construction.ProjectRootElement` with formatting preservation
— the same model as [NUGET-XML-DOM].

| Property | Value |
|----------|-------|
| Method | `sharplsp/project/addCompileItem` |
| Params | `projectPath`, `include`, optional `anchorInclude` + `position` |
| Position | `before` \| `after` the anchor, or `default` |
| Result | `{ success, message, modified }` (camelCase) |
| Errors | Domain failures (missing anchor, unreadable file) return `success: false` + message, never protocol errors |

**Behavior:**

- Inserts `<Compile Include="…" />` before the anchor (`before`), after it
  (`after`), or — `default` — **before the project's LAST Compile item**, so an
  F# entry point stays last.
- The extension spells `include` relative to the project directory with `/`
  separators on every OS, so a project shared across platforms reads the same.
- A no-op when the include already exists (separator-spelling-insensitive
  match) — the file is left byte-identical.
- A no-op when the project declares no explicit Compile items (glob-managed):
  one explicit item in a glob project changes ordering semantics, so the edit
  declines with a message.
- Comments, whitespace, attribute order, BOM, and line endings of untouched
  content are preserved byte-for-byte; the inserted line matches sibling
  indentation.
- The host logs the request and outcome with structured fields (project,
  include, position, modified, ms) and reports `C# sidecar is not available…`
  when no sidecar can serve the edit.

### Compile-Order Rules `[SE-ADD-FILE-ORDER]`

- On a **file node** (a symbol in an F# file), the command offers *Above* /
  *Below* that file; the new file is created in the anchor file's directory.
- On a **project or folder (namespace) node**, or from the command palette, the
  default position applies and the file is created in the project directory.
- When the user opts into a matching **signature file**, `.fsi` precedes `.fs`
  in compile order: `default`/`before` insert the `.fsi` first; `after` inserts
  the `.fs` first so the signature still lands immediately after the anchor.

### Command: `sharplsp.addFSharpSourceFile` `[SE-ADD-FILE-COMMAND]`

| Property | Value |
|----------|-------|
| Command | `sharplsp.addFSharpSourceFile` |
| Title | Add F# Source File |
| When | `view == sharplsp.solutionExplorer && (viewItem == project \|\| viewItem =~ /^symbol\./) && sharplsp.fsProjectSelected` — group `1_add@1` |
| Palette | Always available (prompts for the project) |

**Behavior:**

- Prompts in order: file name (without extension), signature-file choice, and —
  on file nodes — the position. Cancelling any prompt writes nothing.
- The new file goes beside the file node it ran on, which can be any Compile item
  of the project, inside its folder or not. Without a file node it goes beside
  the project's last Compile item, read from `sharplsp/project/compileItems`, and
  beside the project file only when the project has none. The name prompt names
  that folder (#493).
- Creates the `.fs` (and `.fsi` first when chosen) with a `module` stub on disk
  *before* the project edit, so the reload never sees a dangling include.
- Sends one `addCompileItem` per file, then refreshes the Solution Explorer and
  opens the new `.fs`; the host's native watchers reload the project so the F#
  compiler owns the new file (proved by FCS hover/diagnostics, never mocked).
- The `sharplsp.fsProjectSelected` context key follows the tree selection
  (parent chain to an `.fsproj`), so menu entries appear exactly on F# project,
  folder, and file nodes.

### C# `newFile` Auto-Add `[SE-ADD-FILE-CSHARP]`

`sharplsp.newFile` (C# scaffolding) rides the SAME edit path: after creating a
`.cs`, it sends `sharplsp/project/addCompileItem` for the nearest `.csproj`. No
tier splices project XML as text; the glob-project decision belongs to the
`MSBuild` DOM, not a string probe.

If the target file already exists, creation fails without changing its saved
content or unsaved editor buffer, and without adding it to a project.

## Remove Source File `[SE-REMOVE]`

The counterpart of [SE-ADD-FILE]: a file leaves its project's compile order without anyone editing the project file by hand (#493).

### Request: `sharplsp/project/removeCompileItem` `[SE-REMOVE-FILE-REQUEST]`

Params `{ projectPath, include }`, where `include` is project-relative as in [SE-ADD-FILE-REQUEST]. The host routes it to the C# sidecar's `project/removeCompileItem`, which removes the matching `Compile` item through the `MSBuild` DOM; the two separator spellings match. Every other item, comment, BOM and line ending stays byte for byte. An include the project lacks changes nothing and still succeeds (`modified: false`). The response is the same `{ success, message, modified }` as adding.

### Command: `sharplsp.removeFSharpSourceFile` `[SE-REMOVE-FILE-COMMAND]`

| Property | Value |
|----------|-------|
| Command | `sharplsp.removeFSharpSourceFile` |
| Title | Remove F# Source File |
| When | `view == sharplsp.solutionExplorer && viewItem =~ /^symbol\./ && sharplsp.fsProjectSelected` — group `7_modification` |

A modal question names the file and the project, and offers **Remove from Project** (the file stays on disk) or **Remove and Delete File**. Dismissing it changes nothing. The Compile item is removed first; the file is deleted only after the project no longer names it. The Solution Explorer then refreshes.

## Reorder Source File `[SE-REORDER]`

F# compiles files in project order, so fixing a forward dependency means moving a `Compile` item. Nobody edits the project file by hand, and no tier splices its text.

### Request: `sharplsp/project/reorderCompileItems` `[SE-REORDER-FILE-REQUEST]`

Params `{ projectPath, include, anchorInclude, position }`: `include` is the existing item to move, `anchorInclude` the existing item it lands next to, `position` is `after` or (any other value) `before`. The host routes it to the C# sidecar's `project/reorderCompileItems`, which moves the element itself through the `MSBuild` DOM, so its `Condition`, metadata children such as `<Link>` and wrapped attributes travel with it. Comments, BOM and line endings of untouched content stay as they were; the two separator spellings match. An item already on that side of the anchor, or anchored to itself, changes nothing and succeeds (`modified: false`). An unknown item or anchor fails with a message naming it and writes nothing. The response is the same `{ success, message, modified }` as adding.

## Navigation `[SE-NAVIGATION]`

Clicking a symbol node opens the file and navigates to the symbol's declaration position.

## Active Editor Synchronization `[SE-ACTIVE-EDITOR-SYNC]`

When a C# or F# document becomes active through open, focus, navigation, Quick Open, or tab switch, the tree MUST expand its ancestors, reveal its node, and select it without stealing focus. This editor-to-tree behavior is the inverse of [SE-CONTEXT-REVEAL].

### Requirements `[SE-ACTIVE-EDITOR-SYNC-REQUIREMENTS]`

| # | Requirement |
|---|-------------|
| 1 | A reference to the `TreeView` returned by `createTreeView` MUST be retained so `TreeView.reveal()` can be called. |
| 2 | `SolutionExplorerProvider` MUST implement `getParent()` (VS Code requires it for `reveal()`). |
| 3 | A `window.onDidChangeActiveTextEditor` listener MUST locate the node whose file URI (`symbolUri`) matches the active document and call `treeView.reveal(node, { select: true, focus: false, expand: true })`. |
| 4 | Sync MUST re-run after the tree is (re)populated (`onDidChangeTreeData`) so a newly loaded tree still reveals the current editor — per [VSCODE-REACTIVITY-SPEC](VSCODE-REACTIVITY-SPEC.md). |
| 5 | A setting (mirroring `explorer.autoReveal`, default **on**) MUST gate the behaviour so users can disable it. |
| 6 | Revealing MUST NOT steal editor focus (`focus: false`) and MUST be a no-op when the active document has no corresponding node (e.g. files outside the loaded solution). |

## Key Files `[SE-FILES]`

| File | Purpose |
|------|---------|
| [tree.ts](../../src/editors/vscode/src/tree.ts) | Tree data provider, node construction |
| [tree-namespaces.ts](../../src/editors/vscode/src/tree-namespaces.ts) | Namespace nesting and the nest/flatten toggle ([SE-TREE-NAMESPACE-NEST]) |
| [tree-sort.ts](../../src/editors/vscode/src/tree-sort.ts) | Sort modes ([SE-SORT]) |
| [add-source-file.ts](../../src/editors/vscode/src/add-source-file.ts) | Add F# Source File command + `addCompileItem` client ([SE-ADD-FILE]) |
| [extension.ts](../../src/editors/vscode/src/extension.ts) | Activation, tree view creation, server commands |
| [explorer-commands.ts](../../src/editors/vscode/src/explorer-commands.ts) | Solution Explorer row and dependency commands |
| [solution-load.ts](../../src/editors/vscode/src/solution-load.ts) | Solution selection, loading and debounced tree refresh |
| [load-progress.ts](../../src/editors/vscode/src/load-progress.ts) | Reactive `sharplsp/loadProgress` state, progress summary, and view progress bar ([SE-LOADING-FEEDBACK], [PERF-PROGRESSIVE-LOAD]) |
| [constants.ts](../../src/editors/vscode/src/constants.ts) | Command and view ID constants |
| [package.json](../../src/editors/vscode/package.json) | VS Code contribution points |
| [workspace_symbols.rs](../../src/sharplsp/src/workspace_symbols.rs) | Rust handler: sidecar solution model routing, tree-sitter symbol extraction |
| [project_edit.rs](../../src/sharplsp/src/project_edit.rs) | Rust handler: `sharplsp/project/addCompileItem` routing ([SE-ADD-FILE-REQUEST]) |
| [CompileItemEditor.cs](../../src/sidecars/SharpLsp.Sidecar.CSharp/CompileItemEditor.cs) | Sidecar `<Compile>` insert through the `MSBuild` DOM ([SE-ADD-FILE-REQUEST]) |
| [solution-explorer.test.ts](../../src/editors/vscode/src/test/suite/solution-explorer.test.ts) | Coarse tree, command, reactivity, and live-buffer coverage |
| [solution-explorer-namespaces.test.ts](../../src/editors/vscode/src/test/suite/solution-explorer-namespaces.test.ts) | Nested and flat namespaces over the C# and F# fixture projects |
| [solution-explorer-add-fsharp-file.test.ts](../../src/editors/vscode/src/test/suite/solution-explorer-add-fsharp-file.test.ts) | Add F# Source File e2e: compile order, FCS ownership, menus ([SE-ADD-FILE]) |
