/// Go-to-definition on an IMPORTED F# symbol must land in metadata-as-source that
/// exists on this machine. FCS reports a phantom declaration for imported
/// entities — `startup` for a framework type, the build server's path for an
/// FSharp.Core function — and that phantom used to win over the decompiled
/// source, so the editor opened a file the user does not have (GitHub #220).
/// [DEFINITION-CROSSLANG]
module SharpLsp.Sidecar.FSharp.Tests.FSharpMetadataDefinitionTests

open System
open System.IO
open Xunit
open SharpLsp.Sidecar.FSharp
open SharpLsp.Sidecar.FSharp.Tests.FSharpCoverageTests
open SharpLsp.Sidecar.Common

/// Definition two characters into the first `needle` on `line` of `src`.
let private definitionOf (src: string) line (needle: string) = task {
    let! (state, dir, _, paths) = loadWorkspace [ ("M.fs", src) ]

    try
        let text = src.Split('\n')[line]
        let character = text.IndexOf(needle, StringComparison.Ordinal) + 2
        let! definition = FSharpWorkspace.getDefinition state paths[0] line character
        return definition, paths[0]
    finally
        cleanup dir
}

[<Fact>]
let ``a framework type's definition is decompiled source that exists, not FCS's startup range`` () = task {
    let! (definition, _) =
        definitionOf "module M\nlet started: System.DateTime = System.DateTime.UtcNow\n" 1 "DateTime"

    Assert.True(definition.IsSome, "an imported type must still navigate somewhere")
    let location = definition.Value
    Assert.NotEqual<string>("startup", location.FilePath)
    Assert.True(File.Exists location.FilePath, $"the definition must be a file this machine has: {location.FilePath}")
    Assert.Contains("sharplsp-decompiled", location.FilePath)
    Assert.Contains("struct DateTime", File.ReadAllText location.FilePath)
}

[<Fact>]
let ``an FSharp.Core function's definition is decompiled source that exists, not the build server's path`` () = task {
    let! (definition, _) = definitionOf "module M\nlet total = List.sum [ 1; 2; 3 ]\n" 1 "sum"

    Assert.True(definition.IsSome, "an FSharp.Core function must still navigate somewhere")
    let location = definition.Value
    Assert.True(File.Exists location.FilePath, $"the definition must be a file this machine has: {location.FilePath}")
    Assert.Contains("sharplsp-decompiled", location.FilePath)
    Assert.EndsWith(".cs", location.FilePath)
}

/// A constructor, a type, a property and a method each land on their declared
/// name: the range covers the name and nothing else, on the line that declares it
/// ([DEFINITION-METADATA-DECLARATION], GitHub #391, #714).
[<Theory>]
[<InlineData("module M\nlet built = System.Text.StringBuilder(16)\n", "StringBuilder", "public StringBuilder(int capacity)")>]
[<InlineData("module M\nlet started: System.DateTime = System.DateTime.UtcNow\n", "DateTime", "struct DateTime")>]
[<InlineData("module M\nlet now = System.DateTime.UtcNow\n", "UtcNow", "DateTime UtcNow")>]
[<InlineData("module M\nlet text = System.String.Concat(\"a\", \"b\")\n", "Concat", "Concat(string")>]
[<InlineData("module M\nlet printed = System.Console.WriteLine(\"hi\")\n", "WriteLine", "WriteLine(string")>]
[<InlineData("module M\nlet empty = System.String.Empty\n", "Empty", "string Empty")>]
[<InlineData("module M\nlet ok, _ = System.Int32.TryParse(\"42\")\n", "TryParse", "TryParse(")>]
[<InlineData("module M\nlet arr = [| 1; 2 |]\nlet _ = System.Array.Reverse(arr)\n", "Reverse", "Reverse<T>(T[] array)")>]
[<InlineData("module M\nlet folder = System.Environment.SpecialFolder.Desktop\n", "SpecialFolder", "enum SpecialFolder")>]
[<InlineData("module M\nlet xs = System.Collections.Generic.List<int>()\nlet _ = xs.Add(1)\n", "Add", "Add(")>]
[<InlineData("module M\nlet ev = System.AppDomain.CurrentDomain.UnhandledException\n", "UnhandledException", "UnhandledException")>]
let ``an imported symbol's definition range is its declared name and matching overload`` (src: string, name: string, written: string) = task {
    let targetLine = src.Split('\n') |> Array.findIndex (fun l -> l.Contains(name, StringComparison.Ordinal))
    let! (definition, _) = definitionOf src targetLine name

    Assert.True(definition.IsSome, $"{name} must navigate somewhere")
    let location = definition.Value
    let line = (File.ReadAllLines location.FilePath)[location.Line]
    Assert.Contains(written, line)
    Assert.Equal(name, line.Substring(location.Character, location.EndCharacter - location.Character))
    Assert.Equal(location.Line, location.EndLine)
    Assert.True(location.Line > 0, $"{name} is declared on line {location.Line}")
}

[<Fact>]
let ``a symbol declared in the project's own source still lands in that source`` () = task {
    let! (definition, sourceFile) =
        definitionOf "module M\nlet helper value = value + 1\nlet answer = helper 41\n" 2 "helper"

    Assert.True(definition.IsSome, "a source symbol navigates to its declaration")
    let location = definition.Value
    Assert.Equal(NativePaths.NormalizeFullPath sourceFile, NativePaths.NormalizeFullPath location.FilePath)
    Assert.Equal(1, location.Line)
}
