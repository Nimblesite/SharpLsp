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
        typeof(Assembly)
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
        if (type.FullName is null || type.FullName.Contains('<', StringComparison.Ordinal) || IsGenerated(type))
        {
            return [];
        }

        var module = type.CustomAttributes.Any(IsModuleMarker);
        var properties = type.GetProperties(Statics)
            .Where(property => module && property.GetIndexParameters().Length == 0)
            .Select(property => new Held(
                $"{type}.{property.Name}",
                property.PropertyType,
                property.CanWrite
            ));
        var fields = type.GetFields(Statics)
            .Where(field => !field.IsLiteral && !(module && field.Name.Contains('@', StringComparison.Ordinal)))
            .Select(field => new Held(
                $"{type}.{field.Name}",
                field.FieldType,
                !field.IsInitOnly && !module
            ));
        return fields.Concat(properties);
    }

    /// <summary>F#'s <c>CompilationMapping(SourceConstructFlags.Module)</c>.</summary>
    private static bool IsModuleMarker(CustomAttributeData attribute)
    {
        return attribute.AttributeType.Name == "CompilationMappingAttribute"
            && attribute.ConstructorArguments is [{ Value: int flags }, ..]
            && (flags & 31) == 7;
    }

    private static bool IsGenerated(MemberInfo member)
    {
        return member.IsDefined(typeof(CompilerGeneratedAttribute), inherit: false)
            || (member.DeclaringType is { } outer && IsGenerated(outer));
    }

    private static bool IsConstant(Type type, ImmutableHashSet<Type> seen)
    {
        if (seen.Contains(type) || type.IsPrimitive || type.IsEnum || Constants.Contains(type))
        {
            return true;
        }

        if (type.IsArray || type.IsPointer || type == typeof(object))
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
                .All(field => field.IsInitOnly && IsConstant(field.FieldType, inside));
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
