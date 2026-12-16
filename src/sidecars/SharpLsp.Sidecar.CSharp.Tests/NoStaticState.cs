using System.CodeDom.Compiler;
using System.Collections.Frozen;
using System.Collections.Immutable;
using System.Reflection;
using System.Runtime.CompilerServices;

namespace SharpLsp.Sidecar.CSharp.Tests;

/// <summary>
/// Finds state a process shares by accident: a static that can change, by rebinding or in
/// place, in an assembly we ship. It reads compiled metadata, so C# fields and F# module
/// values are held to one rule. Implements [SHARPLSP-ARCHITECTURE-STATE].
/// </summary>
internal static class NoStaticState
{
    private const BindingFlags Statics =
        BindingFlags.Static
        | BindingFlags.Public
        | BindingFlags.NonPublic
        | BindingFlags.DeclaredOnly;

    private const BindingFlags Fields =
        BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic;

    /// <summary>Types a caller cannot change, though their own fields are writable.</summary>
    private static readonly FrozenSet<Type> Constants = FrozenSet.Create(
        typeof(string),
        typeof(Version),
        typeof(Type),
        typeof(Uri),
        typeof(StringComparer),
        typeof(System.Text.Encoding),
        typeof(System.Text.CompositeFormat),
        typeof(System.Text.RegularExpressions.Regex),
        typeof(System.Text.Json.JsonSerializerOptions),
        typeof(System.Text.Json.JsonEncodedText),
        typeof(Microsoft.CodeAnalysis.CSharp.CSharpParseOptions),
        typeof(Assembly)
    );

    /// <summary>Ambient state: a static that holds another value on every flow or thread.</summary>
    private static readonly FrozenSet<Type> Ambient = FrozenSet.Create(
        typeof(AsyncLocal<>),
        typeof(ThreadLocal<>)
    );

    private static readonly FrozenSet<string> WritableInterfaces = FrozenSet.Create(
        StringComparer.Ordinal,
        "ICollection`1",
        "IDictionary`2",
        "IList`1",
        "ISet`1",
        "IDictionary",
        "IList"
    );

    /// <summary>Every static of <paramref name="assembly"/> that can change, and why.</summary>
    public static ImmutableArray<string> In(Assembly assembly)
    {
        return
        [
            .. assembly
                .GetTypes()
                .SelectMany(StaticsOf)
                .Where(held => !IsConstant(held.Type, []) || held.Reassignable)
                .Select(held =>
                    held.Reassignable
                        ? $"{held.Name} can be reassigned"
                        : $"{held.Name}: a {held.Type.Name} can change in place"
                )
                .Distinct(StringComparer.Ordinal)
                .Order(StringComparer.Ordinal),
        ];
    }

    private readonly record struct Held(string Name, Type Type, bool Reassignable);

    /// <summary>
    /// The statics a person wrote in <paramref name="type"/>. The compilers' own (cached
    /// lambdas, closures, switch tables) hold no program state. F# initializes a module's
    /// values from outside it, so their fields never read as <c>initonly</c>; whether one can
    /// be reassigned is whether its property has a setter.
    /// </summary>
    private static IEnumerable<Held> StaticsOf(Type type)
    {
        if (
            type.FullName is null
            || type.FullName.Contains('<', StringComparison.Ordinal)
            || IsGenerated(type)
        )
        {
            return [];
        }

        var module = (SourceConstruct(type) & 31) == 7;
        var properties = type.GetProperties(Statics)
            .Where(property => module && property.GetIndexParameters().Length == 0)
            .Select(property => new Held(
                $"{type}.{property.Name}",
                property.PropertyType,
                property.CanWrite
            ));
        var fields = type.GetFields(Statics)
            .Where(field =>
                !field.IsLiteral && !(module && field.Name.Contains('@', StringComparison.Ordinal))
            )
            .Select(field => new Held(
                $"{type}.{field.Name}",
                field.FieldType,
                !field.IsInitOnly && !module
            ));
        return fields.Concat(properties);
    }

    /// <summary>What F# says <paramref name="type"/> was in source, or 0 for C#.</summary>
    private static int SourceConstruct(Type type)
    {
        return type
            .CustomAttributes.Where(attribute =>
                attribute.AttributeType.Name == "CompilationMappingAttribute"
            )
            .Select(attribute =>
                attribute.ConstructorArguments is [{ Value: int flags }, ..] ? flags : 0
            )
            .FirstOrDefault();
    }

    private static bool IsGenerated(MemberInfo member)
    {
        return member.IsDefined(typeof(CompilerGeneratedAttribute), inherit: false)
            || member.IsDefined(typeof(GeneratedCodeAttribute), inherit: false)
            || (member.DeclaringType is { } outer && IsGenerated(outer));
    }

    private static bool IsConstant(Type type, ImmutableHashSet<Type> seen)
    {
        if (seen.Contains(type) || type.IsPrimitive || type.IsEnum || Constants.Contains(type))
        {
            return true;
        }

        if (type.IsArray || type.IsPointer || type == typeof(object) || IsAmbient(type))
        {
            return false;
        }

        if (type.IsInterface)
        {
            return !WritableInterfaces.Contains(type.Name);
        }

        if (typeof(Delegate).IsAssignableFrom(type))
        {
            return true;
        }

        var inside = seen.Add(type);
        return IsImmutableCollection(type)
            ? type.GetGenericArguments().All(held => IsConstant(held, inside))
            : type.GetFields(Fields)
                .All(field => IsFixed(type, field) && IsConstant(field.FieldType, inside));
    }

    private static bool IsAmbient(Type type)
    {
        return type.IsGenericType && Ambient.Contains(type.GetGenericTypeDefinition());
    }

    /// <summary>
    /// Whether nothing rebinds <paramref name="field"/> once its object exists. A value held by a
    /// constant is never written through it. F# never marks a record's or union's fields
    /// <c>initonly</c>: one declared <c>mutable</c> shows as a property with a setter.
    /// </summary>
    private static bool IsFixed(Type type, FieldInfo field)
    {
        return field.IsInitOnly
            || type.IsValueType
            || (IsRecordOrUnion(type) && !type.GetProperties().Any(property => property.CanWrite));
    }

    /// <summary>F#'s <c>CompilationMapping</c> of a union (1) or a record (2).</summary>
    private static bool IsRecordOrUnion(Type type)
    {
        return (SourceConstruct(type) & 31) is 1 or 2;
    }

    private static bool IsImmutableCollection(Type type)
    {
        return type.Namespace
                is "System.Collections.Immutable"
                    or "System.Collections.Frozen"
                    or "Microsoft.FSharp.Collections"
            && !type.Name.EndsWith("Builder", StringComparison.Ordinal);
    }
}
