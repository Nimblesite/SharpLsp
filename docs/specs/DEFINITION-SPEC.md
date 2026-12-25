# Go to Definition Specification `[DEFINITION-NAVIGATION]`

> 🔥 **Config yes, feature flags never.** Configuration that lets a user turn something **off** is fine. A flag that keeps **backwards compatibility or legacy behaviour** alive is burned with max prejudice, together with the code it guards: there is no backwards compatibility. **Legacy code is illegal, and so is building on it:** replace or delete it first. **"Experimental" is banned:** a feature works, or it does not go into the PR. **No half-baked features:** every workflow, UI included, must have its assertions, input permutations and tied proofs before it goes in. ([SHARPLSP-ARCHITECTURE-NO-FEATURE-FLAGS], [SHARPLSP-ARCHITECTURE-NO-EXPERIMENTAL], [SHARPLSP-ARCHITECTURE-NO-HALF-BAKED])

**Parent:** [SHARPLSP-SPEC.md](SHARPLSP-SPEC.md)

## Overview `[DEFINITION-OVERVIEW]`

Go to Definition navigates the user from a symbol usage to its declaration site. SharpLsp implements `textDocument/definition` ([LSP 3.17 §3.17.4](https://microsoft.github.io/language-server-protocol/specifications/lsp/3.17/specification/#textDocument_definition)), `textDocument/typeDefinition` ([§3.17.7](https://microsoft.github.io/language-server-protocol/specifications/lsp/3.17/specification/#textDocument_typeDefinition)), `textDocument/declaration` ([§3.17.3](https://microsoft.github.io/language-server-protocol/specifications/lsp/3.17/specification/#textDocument_declaration)), and `textDocument/implementation` ([§3.17.8](https://microsoft.github.io/language-server-protocol/specifications/lsp/3.17/specification/#textDocument_implementation)) for both C# and F# as equal first-class citizens.

## LSP Protocol `[DEFINITION-PROTOCOL]`

All four methods accept their corresponding `DefinitionParams`, `TypeDefinitionParams`, `DeclarationParams`, or `ImplementationParams`, each containing a `TextDocumentIdentifier` and `Position`.

### `textDocument/definition` `[DEFINITION-PROTOCOL-DEFINITION]`

```typescript
result: Definition | DefinitionLink[] | null

type Definition = Location | Location[]

interface DefinitionLink {
    originSelectionRange?: Range;
    targetUri: DocumentUri;
    targetRange: Range;
    targetSelectionRange: Range;
}
```

- Single `Location` when the symbol has exactly one definition site.
- `Location[]` when multiple definitions exist (partial classes, partial methods).
- `DefinitionLink[]` when the server advertises `definitionProvider: { linkSupport: true }` and the client supports it — provides richer origin/target ranges for peek preview.
- `null` when no definition can be resolved (unresolved symbol, error recovery).

### `textDocument/typeDefinition` `[DEFINITION-PROTOCOL-TYPE]`

Same response shape as `textDocument/definition`. Navigates to the type of the symbol at the cursor rather than the symbol itself. For example, on a variable `var x = new Foo()`, go-to-definition navigates to the constructor; go-to-type-definition navigates to `class Foo`.

### `textDocument/declaration` `[DEFINITION-PROTOCOL-DECLARATION]`

Same response shape. Navigates to the declaration site (interface member, partial declaration, abstract method) rather than the implementation.

### `textDocument/implementation` `[DEFINITION-PROTOCOL-IMPLEMENTATION]`

Same response shape. Navigates from an interface member or abstract/virtual method to all concrete implementations. Returns `Location[]` when multiple implementations exist.

## Request Routing `[DEFINITION-ROUTING]`

All four definition-family requests are **semantic** requests. The Rust host routes them to the appropriate sidecar based on document language.

| Step | Component | Action |
|---|---|---|
| 1 | Rust host | Receives request, identifies language from VFS |
| 2 | Rust host | Checks salsa cache for matching `(uri, version, position, method)` |
| 3 | Rust host | On cache miss, dispatches to C# sidecar (Roslyn) or F# sidecar (FCS) via IPC |
| 4 | Sidecar | Resolves symbol at position, finds definition location(s) |
| 5 | Rust host | Records the query result in salsa and returns the LSP response |

The Rust host MAY use tree-sitter to pre-validate the position (e.g., reject whitespace, comments, string literals) and short-circuit with `null` before dispatching to the sidecar.

Implementations: [semantic.rs](../../src/sharplsp/src/semantic.rs), [semantic/navigation.rs](../../src/sharplsp/src/semantic/navigation.rs) and [syntax.rs](../../src/sharplsp/src/syntax.rs).

## C# Implementation (Roslyn) `[DEFINITION-CSHARP]`

### `textDocument/definition` `[DEFINITION-CSHARP-DEFINITION]`

1. Obtain `Document` from the current `Solution` snapshot for the given URI.
2. Get the source text and convert `(line, character)` to an absolute position via [`SourceText.Lines.GetPosition()`](https://learn.microsoft.com/en-us/dotnet/api/microsoft.codeanalysis.text.textlinecollection.getposition).
3. Get `SemanticModel` via [`Document.GetSemanticModelAsync()`](https://learn.microsoft.com/en-us/dotnet/api/microsoft.codeanalysis.document.getsemanticmodelasync).
4. Get the syntax root and find the token at position via [`SyntaxTree.GetRoot().FindToken()`](https://learn.microsoft.com/en-us/dotnet/api/microsoft.codeanalysis.syntaxtree).
5. Resolve the symbol via [`SemanticModel.GetSymbolInfo()`](https://learn.microsoft.com/en-us/dotnet/api/microsoft.codeanalysis.semanticmodel.getsymbolinfo) on the token's parent node.
6. If `GetSymbolInfo().Symbol` is null, fall back to `GetSymbolInfo().CandidateSymbols` and take the first candidate.
7. For each resolved symbol, extract source locations from [`ISymbol.Locations`](https://learn.microsoft.com/en-us/dotnet/api/microsoft.codeanalysis.isymbol.locations) where `Location.IsInSource` is true.
8. Map each `Location` back to `(filePath, line, character)` via the location's `SourceSpan` and `SyntaxTree`.

### `textDocument/typeDefinition` `[DEFINITION-CSHARP-TYPE]`

1. Steps 1–4 as above.
2. Get the type via [`SemanticModel.GetTypeInfo()`](https://learn.microsoft.com/en-us/dotnet/api/microsoft.codeanalysis.semanticmodel.gettypeinfo).
3. Use `TypeInfo.Type` (or `TypeInfo.ConvertedType` as fallback).
4. A declaration's name or a method's name has no type of its own. There, use the type the resolved symbol carries: a variable's, field's, property's, parameter's or event's type, or a method's return type unless it returns `void`.
5. Navigate to the type symbol's `Locations` as in step seven of [DEFINITION-CSHARP-DEFINITION].

### `textDocument/declaration` `[DEFINITION-CSHARP-DECLARATION]`

1. Resolve the symbol through steps one through six of [DEFINITION-CSHARP-DEFINITION].
2. For the resolved symbol, find the declaration that is an interface member or partial declaration:
   - If the symbol is an override, navigate to the base virtual/abstract member via `IMethodSymbol.OverriddenMethod` or `IPropertySymbol.OverriddenProperty`.
   - If the symbol implements an interface member, navigate to the interface member via [`ISymbol.FindImplementationForInterfaceMember()`](https://learn.microsoft.com/en-us/dotnet/api/microsoft.codeanalysis.isymbol) (reverse lookup via `INamedTypeSymbol.Interfaces`).
   - If the symbol is a partial method/class, navigate to the defining partial declaration via [`IMethodSymbol.PartialDefinitionPart`](https://learn.microsoft.com/en-us/dotnet/api/microsoft.codeanalysis.imethodsymbol.partialdefinitionpart).

### `textDocument/implementation` `[DEFINITION-CSHARP-IMPLEMENTATION]`

1. Resolve the symbol through steps one through six of [DEFINITION-CSHARP-DEFINITION].
2. Use [`SymbolFinder.FindImplementationsAsync()`](https://learn.microsoft.com/en-us/dotnet/api/microsoft.codeanalysis.findusages.symbolfinder.findimplementationsasync) to find all concrete implementations.
3. Return `Location[]` with one entry per implementation.

### Special Cases `[DEFINITION-CSHARP-CASES]`

| Symbol at Cursor | definition | typeDefinition | declaration | implementation |
|---|---|---|---|---|
| Variable (`var x = new Foo()`) | Variable declaration site | `Foo` class definition | Same as definition | N/A |
| Method call (`bar.Baz()`) | `Baz()` method body | Return type of `Baz()` | Interface/abstract `Baz()` | All overrides/implementations |
| Interface member | Interface declaration | Member return type | Same as definition | All implementing classes |
| Override method | Override declaration | Return type | Base virtual/abstract method | All sibling overrides |
| Constructor (`new Foo()`) | Constructor declaration | `Foo` class definition | Same as definition | N/A |
| Property access (`obj.Name`) | Property declaration | Property type definition | Interface property (if any) | All implementing properties |
| Partial class/method | Every `partial` declaration (step 7) | The type itself | Defining partial part | All partial parts |
| Generic type parameter (`T`) | Type parameter declaration | Constraint type (if any) | Same as definition | N/A |
| `using` alias (`using X = Y`) | Alias declaration | Aliased type `Y` | Same as definition | N/A |
| `nameof(Foo)` | `Foo` definition | `Foo` type definition | Same as definition | N/A |
| Metadata symbol (no source) | Decompiled source (P1) | Decompiled source (P1) | Same as definition | N/A |
| Implicitly declared symbol | Generated source (if available) | Type definition | Same as definition | N/A |

### Metadata and Decompiled Source Navigation `[DEFINITION-CSHARP-METADATA]`

When a symbol is declared in metadata (a framework assembly, a NuGet package, a referenced DLL)
and has no source declaration:

1. `MetadataNavigator` finds the reference that declares the symbol and the symbol's outermost
   containing type.
2. The shared `MetadataDecompiler` decompiles that type with
   [ICSharpCode.Decompiler](https://github.com/icsharpcode/ILSpy) into a `.cs` file under the temp
   directory's `sharplsp-decompiled`, from the implementation assembly
   ([DEFINITION-METADATA-IMPLEMENTATION]). The file is an ordinary one the editor opens; there is
   no custom request. A type already decompiled from the same assembly build is reused.
3. The answer is a `Location` on the symbol's own declaration in that file
   ([DEFINITION-METADATA-DECLARATION]).

A symbol with no containing assembly (a namespace) has no location, and the answer is empty.

Implementation: [MetadataNavigator.cs](../../src/sidecars/SharpLsp.Sidecar.CSharp/Workspace/MetadataNavigator.cs),
[MetadataDecompiler.cs](../../src/sidecars/SharpLsp.Sidecar.Common/MetadataDecompiler.cs).

## F# Implementation (FCS) `[DEFINITION-FSHARP]`

### `textDocument/definition` `[DEFINITION-FSHARP-DEFINITION]`

1. Get `FSharpCheckFileResults` for the document via `FSharpChecker.CheckFileInProject()`.
2. Call [`GetDeclarationLocation(line, col, lineText, names)`](https://fsharp.github.io/fsharp-compiler-docs/) to obtain the declaration location.
3. `GetDeclarationLocation` returns `FindDeclResult`:
   - `FindDeclResult.DeclFound(range)` — return the location.
   - `FindDeclResult.DeclNotFound(reason)` — return `null`.
   - `FindDeclResult.ExternalDecl(assembly, fullName)` — decompiled through the shared `MetadataDecompiler` ([DEFINITION-CROSSLANG]).

### `textDocument/typeDefinition` `[DEFINITION-FSHARP-TYPE]`

1. Get `FSharpCheckFileResults`.
2. Call `GetSymbolUseAtLocation(line, col, lineText, names)` to obtain `FSharpSymbolUse`.
3. From `FSharpSymbolUse.Symbol`, extract the type:
   - For `FSharpMemberOrFunctionOrValue`: use `.ReturnParameter.Type` or `.FullType`.
   - For `FSharpField`: use `.FieldType`.
   - For `FSharpEntity`: use the entity itself.
4. Navigate to the type's declaration range.

### `textDocument/declaration` `[DEFINITION-FSHARP-DECLARATION]`

1. Same as definition for most F# symbols (F# does not have partial classes).
2. For interface implementations, navigate to the interface member declaration.

### `textDocument/implementation` `[DEFINITION-FSHARP-IMPLEMENTATION]`

1. Use `GetSymbolUseAtLocation()` to find the symbol.
2. For abstract members in abstract classes or interfaces, search the project for implementing types.
3. Return `Location[]` for each implementation found.

### F#-Specific Cases `[DEFINITION-FSHARP-CASES]`

| Symbol at Cursor | Behavior |
|---|---|
| Discriminated union case | Navigate to the case declaration in the DU definition |
| Record field | Navigate to the field declaration in the record type |
| Active pattern | Navigate to the active pattern function definition |
| Computation expression keyword (`let!`, `do!`) | Navigate to the CE builder method |
| Type provider generated type | Navigate to the declaration that instantiates the provider ([DEFINITION-FSHARP-PROVIDED]) |
| Module function | Navigate to the `let` binding |
| Pattern binding (`let (x, y) = ...`) | Navigate to the binding site |

Implementation: [FSharpWorkspace.fs](../../src/sidecars/SharpLsp.Sidecar.FSharp/FSharpWorkspace.fs).

### Type Provider Symbols `[DEFINITION-FSHARP-PROVIDED]`

A provided type and its members have no source of their own: FCS reports their declaration in a file named `unknown` or `startup`, which is not a place. Their definition is the declaration that instantiates the provider — `type Weather = JsonProvider<...>` — found among the project's entities up to the current file: the type abbreviation whose provided type is, or nests, the symbol's declaring type. So `Weather.Parse`, `sample.City` (declared by the nested `Root`) and the type definition of `sample` all land on `Weather`, and with two providers in one file each symbol lands on its own. A provided symbol with no such declaration (`JsonProvider<...>.GetSamples()` inline) answers nothing. No definition ever names a file that does not exist: every location FCS returns, the identifier fallback included, must be on disk (#220).

Implementation: `fromProvider` in [FSharpSemanticNavigation.fs](../../src/sidecars/SharpLsp.Sidecar.FSharp/FSharpSemanticNavigation.fs); `FSharpTypeProviderNavigationTests.fs` runs FSharp.Data's `JsonProvider`.

## Cross-Language Navigation `[DEFINITION-CROSSLANG]`

Both directions land in source. An F# project reads a referenced C# project compiled in memory,
so F# → C# navigation lands in the C# source, unbuilt. A C# project sees a referenced F# project
only as its built DLL, so the C# sidecar resolves an F# symbol as metadata; the host then asks the
F# sidecar for that symbol's F# declaration by its identity, so C# → F# navigation lands in the
`.fs` file too ([DEFINITION-CROSSLANG-IDENTITY]). Razor files take the same route, through their
C# projection ([RAZOR-FSHARP]).

| Scenario | Approach |
|---|---|
| F# code references C# type | The F# sidecar compiles the referenced C# project with Roslyn in memory, for the framework MSBuild picked for that reference, and FCS reads the image as a `PEReference` under MSBuild's own `-r:` ([SHARPLSP-ARCHITECTURE-PROJECTS-FSHARP-CSHARP-REFERENCES]). Definition, type definition and declaration resolve the symbol's documentation id in that Roslyn compilation, with the editor's open C# buffers on top (`workspace/csharpBuffers`, sent with each navigation request, never per keystroke), and land in the `.cs` file and range that declares it. A C# reference the options do not carry keeps the DLL route below |
| F# code references a type in a DLL | `FSharpMetadataNavigator` decompiles the external symbol's type through the shared `MetadataDecompiler` and lands in the metadata-as-source file |
| C# code references F# type | Roslyn drops the F# `<ProjectReference>` (loads it as an empty stub); `WorkspaceManager.AddCrossLanguageMetadataReferences` re-attaches the built F# DLL as a metadata reference and removes the stub, then `MetadataNavigator` decompiles the resolved symbol, and the decompiled location carries the symbol's identity. The host replaces it with the F# declaration ([DEFINITION-CROSSLANG-IDENTITY]). The F# project must be built for resolution to succeed |

Before a symbol is decompiled, the sidecar resolves what it stands for:

- **Abbreviations.** An F# type abbreviation (`string`, `int`, `seq<_>`) has no source of its own.
  Navigation follows `AbbreviatedType` to the entity it names (`System.String`) and decompiles
  that; FSharp.Core's abbreviations never land in FSharp.Core.
- **Type forwarders.** FCS names the assembly a symbol was compiled against, which for the BCL is a
  facade (`netstandard.dll`, `mscorlib.dll`) that only forwards the type. `MetadataDecompiler`
  resolves the type through the facade's type system and decompiles from the assembly that
  declares it (`System.Private.CoreLib.dll`), so the result is the type's source, not an empty
  forwarder.

### Reference Assemblies `[DEFINITION-METADATA-IMPLEMENTATION]`

A project compiles against its targeting pack (`packs/Microsoft.NETCore.App.Ref/<version>/ref/<tfm>/`,
or the same pack in the NuGet cache), whose assemblies declare every member with the body
`throw null`. Metadata as source MUST show the implementation: `MetadataDecompiler` reads the same
file from the shared framework the pack describes (`shared/Microsoft.NETCore.App/<version>/`), at
the newest installed patch of the pack's own major and minor version, in the pack's .NET root first
and the sidecar's own second. A NuGet package that ships `ref/<tfm>/` beside `lib/<tfm>/` is read
from its `lib` for the same framework. The type-forwarder step then runs on that file. Only when no
implementation of the file is on disk is the reference assembly decompiled. The mapping is the path
module's (`NativePaths.ImplementationOf`).

### Decompiled Declaration Landing `[DEFINITION-METADATA-DECLARATION]`

Both the C# and F# sidecars land on the symbol's own declaration in the decompiled source, found
through that source's syntax tree (`SharpLsp.Sidecar.Common.DecompiledDeclaration`): the name token
of the declaration of the symbol's kind and name, in the type that holds it. An overload is the one
whose parameter types are the symbol's; failing that, the one whose parameter names are, then the
one with as many parameters. An F# abbreviation is compared as the type it names: `float` is C#'s
`double`. The range is the declared name — a constructor's is its type's name,
an indexer's is `this`. A member with no name of its own (an operator) lands on its type. A call
to the member in another member's body is never a landing.

Both directions compare paths only through the tier's path module
([SHARPLSP-ARCHITECTURE-PATHS]). Requirement: navigating from a use site in one language onto a
symbol defined in the other resolves to the declaring C# source (F# → C#) or the declaring F#
source (C# → F#), falls back to a decompiled metadata-as-source location only when a loaded F#
sidecar cannot place the symbol or the F# sidecar failed, and never answers `null` because the target was an abbreviation or a
forwarded type.

### Identity Navigation `[DEFINITION-CROSSLANG-IDENTITY]`

A symbol's **identity** is the simple name of the assembly that declares it and its XML doc
signature (`T:Domain.Player`, `P:Domain.Player.Score`,
`M:Domain.Scoring.total(System.Collections.Generic.IEnumerable{Domain.Player})`). Roslyn
(`DocumentationCommentId`) and FCS (`XmlDocSig`) give a symbol the same signature, so identity is
the one name both sidecars share. No cross-sidecar index is kept: each request resolves it.

- **Which symbols carry one:** a metadata symbol whose assembly is the built DLL of an F# project
  that the using C# project references. A constructor is named by its type, because F# declares a
  record's or union's constructor nowhere but in the type. A framework or package symbol carries
  none.
- **C# sidecar:** definition, type definition and declaration still decompile the symbol, and the
  decompiled `LocationResult` carries its identity (`Symbol`).
- **Host:** for each location that carries an identity, it sends `workspace/declarationForeign`
  (`{ assemblyName, xmlDocSig, includeDeclaration }`) to the F# sidecar and answers the F#
  declarations it returns in that location's place.
- **F# sidecar:** it searches only the F# project that builds the assembly and the projects reading
  that one in memory ([SHARPLSP-ARCHITECTURE-PROJECTS-FSHARP-REFERENCES]), and answers the name of
  each defining use of the symbol. A symbol it does not declare has none.
- **Compiled names:** C# reads what F# compiles, and those names have no F# declaration of their
  own, so each lands on the construct it stands for:

  | C# reads | Lands on |
  |---|---|
  | A union case's property, `Is` test, `New` factory or nested class | The case |
  | A union case's named field | The field |
  | An enum member (`F:`, where FCS writes `P:`) | The member |
  | A generic use (`Pick<int>`) | The generic declaration (`Pick``1(``0)`) |
  | Anything else F# generates (`Equals`, `Tag`, `Data0`, `Item`) | The nearest enclosing type or case |

- **While loading:** until the F# sidecar's first `workspace/open` has answered, a symbol it cannot
  place yet answers nothing, never decompiled source, and the answer is not cached.
- **Last resort:** after that, a location the F# sidecar cannot place keeps the decompiled source, so
  a load that failed or found nothing never leaves F12 dead. It is cached only when a loaded sidecar
  answered that it declares no such symbol. With no F# sidecar running, it is final and cached.

## Caching Strategy `[DEFINITION-CACHE]`

Definition results are cached via the [salsa](https://salsa-rs.github.io/salsa/) incremental computation database in the Rust host.

| Cache Key | Invalidation Trigger |
|---|---|
| `(document_uri, document_version, position, method)` | Any document's edit or close: an answer can point into any file |
| Semantic model snapshot | Any document change in the project |

The `method` component distinguishes between `definition`, `typeDefinition`, `declaration`, and `implementation` results for the same position.

The salsa query returns its memoized result when document, method, position, and version inputs match. Stale requests for superseded document versions MUST be cancelled: they answer `ContentModified` per [SHARPLSP-ARCHITECTURE-ROUTING]. No second navigation cache is permitted.

The workspace generation is the query's other input. It moves on any document's open, edit or close, a solution or target-framework switch, a compiler `WorkspaceChanged` event and a compiler (re)connect, so an answer given by a compiler that has since restarted, or while it was down, is never reused. An empty answer, an answer still showing decompiled source for an unplaced F# symbol ([DEFINITION-CROSSLANG-IDENTITY]) and a failed round trip are never memoized. Closing a document releases every input and answer, and the question table is bounded.

## Performance Requirements `[DEFINITION-PERFORMANCE]`

| Metric | Target | Measurement |
|---|---|---|
| Definition latency (p50) | <100ms | Time from click/shortcut to navigation |
| Definition latency (p95) | <250ms | Time from click/shortcut to navigation |
| Cached definition lookup | <1ms | salsa cache hit |
| Tree-sitter pre-validation | <1ms | Whitespace/comment/literal rejection |
| Find implementations (100 impls) | <500ms | Time to enumerate all implementations |

## Error Handling `[DEFINITION-ERRORS]`

| Condition | Response |
|---|---|
| Position is whitespace or comment | Return `null` (no definition) |
| Sidecar not ready / loading | Return `null` with `window/showMessage` notification |
| Symbol resolution fails | Return `null` |
| Symbol is in metadata | Return decompiled source location |
| Sidecar crashes during request | Return `null` and trigger [SIDECAR-RECOVERY](SIDECAR-LIFECYCLE-SPEC.md) |
| Multiple partial definitions | Return `Location[]` with all partial sites |

Definition requests MUST NOT block, hang, or return errors to the client. On any failure, return `null`.

## Wire Types (IPC) `[DEFINITION-IPC]`

### Request `[DEFINITION-IPC-REQUEST]`

Reuses `PositionRequest` shared with hover:

```csharp
[MessagePackObject]
public class PositionRequest
{
    [Key(0)] public string FilePath { get; set; }
    [Key(1)] public int Line { get; set; }
    [Key(2)] public int Character { get; set; }
}
```

### Response `[DEFINITION-IPC-RESPONSE]`

```csharp
[MessagePackObject]
public class LocationResult
{
    [Key(0)] public string FilePath { get; set; }
    [Key(1)] public int Line { get; set; }
    [Key(2)] public int Character { get; set; }
}
```

For multi-location responses (partial classes, implementations):

```csharp
[MessagePackObject]
public class LocationListResult
{
    [Key(0)] public List<LocationResult> Locations { get; set; }
}
```

### IPC Methods `[DEFINITION-IPC-METHODS]`

| IPC Method | LSP Method | Response Type |
|---|---|---|
| `textDocument/definition` | `textDocument/definition` | `LocationResult` or `LocationListResult` |
| `textDocument/typeDefinition` | `textDocument/typeDefinition` | `LocationResult` or `LocationListResult` |
| `textDocument/declaration` | `textDocument/declaration` | `LocationResult` or `LocationListResult` |
| `textDocument/implementation` | `textDocument/implementation` | `LocationListResult` |
