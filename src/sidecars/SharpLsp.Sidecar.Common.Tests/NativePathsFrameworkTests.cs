using System.Runtime.InteropServices;

namespace SharpLsp.Sidecar.Common.Tests;

/// <summary>
/// [DEFINITION-METADATA-IMPLEMENTATION] (GitHub #391): a targeting pack's reference
/// assembly maps to the installed runtime's implementation of it. Each test lays a
/// real .NET root out on disk — <c>packs</c> beside <c>shared</c> — and asks the path
/// module which file implements a reference in it.
/// </summary>
public sealed class NativePathsFrameworkTests : IDisposable
{
    private const string Library = "Probe.Library.dll";
    private readonly string _root = NativePaths.Temp(
        "sharplsp-framework-tests",
        Guid.NewGuid().ToString("N")
    );

    public void Dispose()
    {
        Directory.Delete(_root, recursive: true);
    }

    private string Touch(params string[] segments)
    {
        var file = NativePaths.Resolve(_root, segments);
        _ = Directory.CreateDirectory(NativePaths.DirectoryOf(file));
        File.WriteAllText(file, string.Empty);
        return file;
    }

    private string Reference(string pack, string version, string file = Library)
    {
        return Touch("packs", pack, version, "ref", "net10.0", file);
    }

    private string Runtime(string framework, string version, string file = Library)
    {
        return Touch("shared", framework, version, file);
    }

    [Fact]
    public void A_reference_maps_to_the_newest_runtime_of_its_own_release()
    {
        var reference = Reference("Microsoft.NETCore.App.Ref", "10.0.0");
        var older = Runtime("Microsoft.NETCore.App", "10.0.3");
        var newest = Runtime("Microsoft.NETCore.App", "10.0.11");
        _ = Runtime("Microsoft.NETCore.App", "9.0.20");
        _ = Runtime("Microsoft.NETCore.App", "10.1.0");
        _ = Runtime("Microsoft.NETCore.App", "11.0.0");
        _ = Runtime("Microsoft.NETCore.App", "not-a-version");

        // Patches order as numbers: 10.0.11 is newer than 10.0.3.
        Assert.Equal(newest, NativePaths.ImplementationOf(reference));

        // A runtime that does not carry the file is passed over for the next one.
        File.Delete(newest);
        Assert.Equal(older, NativePaths.ImplementationOf(reference));

        // No runtime of the release left: another major or minor is another API,
        // so the reference assembly itself is all there is to read.
        File.Delete(older);
        Assert.Equal(reference, NativePaths.ImplementationOf(reference));

        // A prerelease runtime is a runtime of its release.
        var preview = Runtime("Microsoft.NETCore.App", "10.0.0-rc.2.25502.107");
        Assert.Equal(preview, NativePaths.ImplementationOf(reference));
        var previewPack = Reference("Microsoft.NETCore.App.Ref", "10.0.0-preview.7.25380.108");
        Assert.Equal(preview, NativePaths.ImplementationOf(previewPack));

        // SemVer build metadata (+...) still parses as its release patch.
        var withMeta = Runtime("Microsoft.NETCore.App", "10.0.12+abc123");
        Assert.Equal(withMeta, NativePaths.ImplementationOf(reference));
        var metaPack = Reference("Microsoft.NETCore.App.Ref", "10.0.0+def456");
        Assert.Equal(withMeta, NativePaths.ImplementationOf(metaPack));
    }

    [Fact]
    public void A_pack_maps_only_to_its_own_shared_framework()
    {
        var core = Reference("Microsoft.NETCore.App.Ref", "10.0.0");
        var web = Reference("Microsoft.AspNetCore.App.Ref", "10.0.0");
        var coreRuntime = Runtime("Microsoft.NETCore.App", "10.0.5");

        Assert.Equal(coreRuntime, NativePaths.ImplementationOf(core));
        Assert.Equal(web, NativePaths.ImplementationOf(web));

        var webRuntime = Runtime("Microsoft.AspNetCore.App", "10.0.5");
        Assert.Equal(webRuntime, NativePaths.ImplementationOf(web));
        Assert.Equal(coreRuntime, NativePaths.ImplementationOf(core));

        // A pack with no shared framework at all (netstandard) stays a reference.
        var standard = Touch(
            "packs",
            "NETStandard.Library.Ref",
            "2.1.0",
            "ref",
            "netstandard2.1",
            Library
        );
        Assert.Equal(standard, NativePaths.ImplementationOf(standard));
    }

    [Fact]
    public void A_pack_in_the_NuGet_cache_maps_to_the_runtime_this_process_runs_on()
    {
        // NuGet lowercases the pack id and has no `shared` beside it, so the only
        // .NET root to look in is the running one.
        var release = $"{Environment.Version.Major}.{Environment.Version.Minor}";
        var reference = Touch(
            "packages",
            "microsoft.netcore.app.ref",
            $"{release}.0",
            "ref",
            $"net{release}",
            "System.Text.Json.dll"
        );
        var running = NativePaths.DirectoryOf(RuntimeEnvironment.GetRuntimeDirectory());
        var frameworks = NativePaths.DirectoryOf(running);

        var implementation = NativePaths.ImplementationOf(reference);

        Assert.NotEqual(reference, implementation);
        Assert.True(File.Exists(implementation), implementation);
        Assert.Equal("System.Text.Json.dll", NativePaths.NameOf(implementation));
        Assert.True(NativePaths.IsWithin(frameworks, implementation), implementation);
        Assert.StartsWith(
            $"{release}.",
            NativePaths.NameOf(NativePaths.DirectoryOf(implementation)),
            StringComparison.Ordinal
        );
        Assert.True(new FileInfo(implementation).Length > new FileInfo(reference).Length);

        // The running root carries no such file, so the reference is kept.
        var unknown = Touch(
            "packages",
            "microsoft.netcore.app.ref",
            $"{release}.0",
            "ref",
            $"net{release}",
            Library
        );
        Assert.Equal(unknown, NativePaths.ImplementationOf(unknown));
    }

    [Fact]
    public void A_package_reference_maps_to_the_same_framework_in_its_own_lib()
    {
        // A NuGet package may ship `ref` beside `lib`; the compiler is handed `ref`.
        var modern = Touch("packages", "probe.library", "4.5.0", "ref", "net10.0", Library);
        var legacy = Touch("packages", "probe.library", "4.5.0", "ref", "netstandard2.0", Library);
        var other = Touch("packages", "probe.library", "4.4.0", "ref", "net10.0", Library);
        Assert.Equal(modern, NativePaths.ImplementationOf(modern));

        var implementation = Touch("packages", "probe.library", "4.5.0", "lib", "net10.0", Library);
        _ = Touch("packages", "probe.library", "4.5.0", "lib", "net10.0", "Other.dll");
        _ = Runtime("probe.library", "4.5.0");

        Assert.Equal(implementation, NativePaths.ImplementationOf(modern));
        // Another framework's build, and another version's, are other assemblies.
        Assert.Equal(legacy, NativePaths.ImplementationOf(legacy));
        Assert.Equal(other, NativePaths.ImplementationOf(other));
        // An implementation is its own.
        Assert.Equal(implementation, NativePaths.ImplementationOf(implementation));

        File.Delete(implementation);
        Assert.Equal(modern, NativePaths.ImplementationOf(modern));
    }

    [Fact]
    public void An_assembly_outside_a_targeting_pack_is_its_own_implementation()
    {
        _ = Runtime("Microsoft.NETCore.App", "10.0.5");
        _ = Runtime("Newtonsoft.Json", "10.0.5");
        string[] assemblies =
        [
            // A package's implementation folder.
            Touch("packs", "Microsoft.NETCore.App.Ref", "10.0.0", "lib", "net10.0", Library),
            // A package's `ref` folder: its implementation is no shared framework.
            Touch("packs", "Newtonsoft.Json", "10.0.0", "ref", "net10.0", Library),
            // A version directory that names no version.
            Touch("packs", "Microsoft.NETCore.App.Ref", "latest", "ref", "net10.0", Library),
            // A build output and a runtime assembly.
            Touch("bin", "Debug", "net10.0", Library),
            Touch("shared", "Microsoft.NETCore.App", "10.0.5", "Other.dll"),
        ];

        Assert.All(assemblies, assembly =>
            Assert.Equal(assembly, NativePaths.ImplementationOf(assembly))
        );
        Assert.Equal(Library, NativePaths.ImplementationOf(Library));
        Assert.Equal(string.Empty, NativePaths.ImplementationOf(string.Empty));
    }

    [Fact]
    public void Metadata_as_source_reads_the_implementation_of_a_reference_assembly()
    {
        // The reference here is an empty file, which decompiles to nothing; the
        // runtime beside it holds a real assembly, so source can only come from there.
        var reference = Reference("Microsoft.NETCore.App.Ref", "10.0.0", "System.Text.Json.dll");
        var implementation = Runtime("Microsoft.NETCore.App", "10.0.5", "System.Text.Json.dll");
        const string type = "System.Text.Json.JsonSerializer";
        Assert.Null(MetadataDecompiler.DecompileTypeToFile(reference, type, type));

        File.Copy(typeof(System.Text.Json.JsonSerializer).Assembly.Location, implementation, true);
        var source = MetadataDecompiler.DecompileTypeToFile(reference, type, type);

        Assert.NotNull(source);
        Assert.Equal(source, MetadataDecompiler.DecompileTypeToFile(implementation, type, type));
        var declaration = DecompiledDeclaration.FindInFile(
            source,
            new DecompiledSymbol(DecompiledSymbolKind.NamedType, "JsonSerializer", null, [])
        );
        Assert.True(declaration.StartLine > 0, $"declared on line {declaration.StartLine}");
        var line = File.ReadLines(source).ElementAt(declaration.StartLine);
        Assert.Contains("class JsonSerializer", line, StringComparison.Ordinal);
        Assert.Equal("JsonSerializer", line[declaration.StartCharacter..declaration.EndCharacter]);
    }
}
