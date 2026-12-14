/// Metadata-as-source navigation for the F# sidecar.
///
/// When a resolved symbol is defined in another assembly — the BCL, a NuGet
/// package, or (for cross-language go-to-definition) a referenced C# project —
/// it has no F# source declaration, so FCS reports it as an external symbol.
/// This decompiles the outermost containing type via the shared [MetadataDecompiler]
/// and locates the symbol's own declaration through the decompiled C# syntax tree
/// via [DecompiledDeclaration], mirroring the C# sidecar so both engines land on
/// the exact declared name and matching overload.
/// Implements [DEFINITION-CROSSLANG], [DEFINITION-METADATA-DECLARATION] (GitHub #714).
module SharpLsp.Sidecar.FSharp.FSharpMetadataNavigator

open System
open FSharp.Compiler.Symbols
open SharpLsp.Sidecar.Common

let private plainName (name: string) = name.Split('`')[0]

/// Walk up nested types to the outermost declaring type for decompilation.
[<TailCall>]
let rec private outermostType (entity: FSharpEntity) =
    match entity.DeclaringEntity with
    | Some parent when not parent.IsNamespace -> outermostType parent
    | _ -> entity

/// Build the ICSharpCode.Decompiler type name (`Namespace.Outer` or `Namespace.Outer+Nested`).
let rec private decompilerTypeName (entity: FSharpEntity) : string option =
    match entity.DeclaringEntity with
    | Some parent when not parent.IsNamespace ->
        decompilerTypeName parent |> Option.map (fun outer -> $"{outer}+{entity.CompiledName}")
    | _ -> entity.TryFullName

let private ownerName (entity: FSharpEntity) : string option =
    entity.DeclaringEntity
    |> Option.filter (fun parent -> not parent.IsNamespace)
    |> Option.map (fun parent -> plainName parent.CompiledName)

let rec private describeType (entity: FSharpEntity) : DecompiledSymbol =
    let containing =
        entity.DeclaringEntity
        |> Option.filter (fun parent -> not parent.IsNamespace)
        |> Option.map describeType
    DecompiledSymbol(DecompiledSymbolKind.NamedType, plainName entity.CompiledName, ownerName entity |> Option.toObj, Array.empty, containing |> Option.toObj)

let private primitiveCSharpName (fullName: string) =
    match fullName with
    | "System.Void" | "Microsoft.FSharp.Core.unit" -> Some "void"
    | "System.Boolean" -> Some "bool"
    | "System.Byte" -> Some "byte"
    | "System.SByte" -> Some "sbyte"
    | "System.Char" -> Some "char"
    | "System.Decimal" -> Some "decimal"
    | "System.Double" -> Some "double"
    | "System.Single" -> Some "float"
    | "System.Int32" -> Some "int"
    | "System.UInt32" -> Some "uint"
    | "System.Int64" -> Some "long"
    | "System.UInt64" -> Some "ulong"
    | "System.Object" -> Some "object"
    | "System.Int16" -> Some "short"
    | "System.UInt16" -> Some "ushort"
    | "System.String" -> Some "string"
    | "System.IntPtr" -> Some "nint"
    | "System.UIntPtr" -> Some "nuint"
    | _ -> None

/// Format an FCS type into the minimally-qualified C# syntax written by ICSharpCode.Decompiler.
let rec private formatCSharpType (ty: FSharpType) : string =
    if ty.IsGenericParameter then ty.GenericParameter.Name
    elif ty.IsTupleType then
        let parts = ty.GenericArguments |> Seq.map formatCSharpType |> String.concat ", "
        $"({parts})"
    elif ty.HasTypeDefinition then
        let def = ty.TypeDefinition
        if def.IsArrayType && ty.GenericArguments.Count > 0 then
            let rank = if def.ArrayRank > 1 then String(',', def.ArrayRank - 1) else ""
            $"{formatCSharpType ty.GenericArguments[0]}[{rank}]"
        elif def.IsByRef && ty.GenericArguments.Count > 0 then
            formatCSharpType ty.GenericArguments[0]
        else
            match def.TryFullName |> Option.bind primitiveCSharpName with
            | Some keyword -> keyword
            | None ->
                let simple = plainName def.CompiledName
                if ty.GenericArguments.Count > 0 then
                    let args = ty.GenericArguments |> Seq.map formatCSharpType |> String.concat ", "
                    $"{simple}<{args}>"
                else simple
    else
        ty.ToString() |> Option.ofObj |> Option.defaultValue "" |> plainName

let private isUnitParam (parameter: FSharpParameter) =
    parameter.Type.HasTypeDefinition
    && parameter.Type.TypeDefinition.TryFullName = Some "Microsoft.FSharp.Core.unit"

let private parametersOf (mfv: FSharpMemberOrFunctionOrValue) : DecompiledParameter array =
    let flattened = mfv.CurriedParameterGroups |> Seq.collect id |> Seq.toArray
    if flattened.Length = 1 && isUnitParam flattened[0] then
        Array.empty
    else
        flattened
        |> Array.map (fun p -> DecompiledParameter(formatCSharpType p.Type, p.Name |> Option.defaultValue ""))

let private memberKind (mfv: FSharpMemberOrFunctionOrValue) =
    if mfv.IsEvent then DecompiledSymbolKind.Event
    elif mfv.IsProperty || mfv.IsPropertyGetterMethod || mfv.IsPropertySetterMethod then DecompiledSymbolKind.Property
    else DecompiledSymbolKind.Method

let private stripAccessorPrefix (name: string) =
    if name.StartsWith("get_", StringComparison.Ordinal) || name.StartsWith("set_", StringComparison.Ordinal) then
        name.Substring 4
    else name

let private memberDeclaredName (owner: FSharpEntity) (mfv: FSharpMemberOrFunctionOrValue) =
    if mfv.IsConstructor || mfv.IsImplicitConstructor then
        plainName owner.CompiledName
    elif (mfv.IsProperty || mfv.IsPropertyGetterMethod || mfv.IsPropertySetterMethod) then
        let propName = stripAccessorPrefix mfv.CompiledName
        if propName = "Item" && (parametersOf mfv).Length > 0 then "this" else propName
    else plainName mfv.CompiledName

let private symbolDescription (symbol: FSharpSymbol) : (FSharpEntity * DecompiledSymbol) option =
    match symbol with
    | :? FSharpEntity as ent -> Some(ent, describeType ent)
    | :? FSharpMemberOrFunctionOrValue as mfv ->
        mfv.DeclaringEntity
        |> Option.map (fun ent ->
            let owner = plainName ent.CompiledName
            let described =
                DecompiledSymbol(memberKind mfv, memberDeclaredName ent mfv, owner, parametersOf mfv, describeType ent)
            ent, described)
    | :? FSharpField as field ->
        field.DeclaringEntity
        |> Option.map (fun ent ->
            let owner = plainName ent.CompiledName
            let described = DecompiledSymbol(DecompiledSymbolKind.Field, field.Name, owner, Array.empty, describeType ent)
            ent, described)
    | :? FSharpUnionCase as uc ->
        Some(uc.ReturnType.TypeDefinition, describeType uc.ReturnType.TypeDefinition)
    | _ -> None

/// (assemblyFile, outerTypeFullName, symbolDescription) for an external symbol,
/// or None when it is not a decompilable metadata symbol.
let private describe symbol =
    symbolDescription symbol
    |> Option.bind (fun (ent, described) ->
        let outer = outermostType ent
        match outer.Assembly.FileName, decompilerTypeName outer with
        | Some file, Some fullName when not (String.IsNullOrEmpty file) ->
            Some(file, fullName, described)
        | _ -> None)

/// Resolve an external (metadata) symbol to a decompiled source location.
/// Returns (filePath, startLine, startCharacter, endLine, endCharacter), or None
/// when the symbol is not external or decompilation fails.
let tryResolve (symbol: FSharpSymbol) : (string * int * int * int * int) option =
    describe symbol
    |> Option.bind (fun (assemblyFile, typeFullName, described) ->
        MetadataDecompiler.DecompileTypeToFile(assemblyFile, typeFullName, typeFullName)
        |> Option.ofObj
        |> Option.map (fun filePath ->
            let span = DecompiledDeclaration.FindInFile(filePath, described)
            filePath, span.StartLine, span.StartCharacter, span.EndLine, span.EndCharacter))
