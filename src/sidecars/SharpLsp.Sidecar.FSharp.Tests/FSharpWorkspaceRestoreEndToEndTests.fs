/// Real SDK restoration through compiler IPC. [DIAG-RESTORE] [DIAG-IPC-INITIALIZED]
module SharpLsp.Sidecar.FSharp.Tests.FSharpWorkspaceRestoreEndToEndTests

open System
open System.IO
open System.Xml.Linq
open MessagePack
open Xunit
open SharpLsp.Sidecar.Common
open SharpLsp.Sidecar.Common.Messages
open SharpLsp.Sidecar.FSharp
open SharpLsp.Sidecar.FSharp.Tests.FSharpDiagnosticsDocumentsTests

type WorkspaceRestoreTests(fixture: EngineDiagnosticsFixture) =
    let assets = NativePaths.Resolve(fixture.Dir, "obj", "project.assets.json")
    let marker = NativePaths.Resolve(fixture.Dir, "restore.marker")

    interface IClassFixture<EngineDiagnosticsFixture>

    member private _.Configure(enabled: bool, refresh: bool) = task {
        let request = DiagnosticsConfiguration(AnalyzersEnabled = false, RefreshSupported = refresh,
                                              AutoRestoreOnOpen = Nullable(enabled))
        let! response = fixture.Send("diagnostics/configure", MessagePackSerializer.Serialize(request))
        Assert.Null(response.Error)
    }

    member private _.Completions =
        fixture.Notifications
        |> Array.filter (fun item -> item.Method = "workspace/initializationComplete")
        |> Array.length

    member private this.Open(succeeds: bool, announces: bool) = task {
        let before = this.Completions
        let! response = fixture.SendFor("workspace/open", fixture.Project)
        if succeeds then Assert.Null(response.Error)
        else Assert.Contains("Package restore failed", response.Error)
        Assert.Equal(before + (if announces then 1 else 0), this.Completions)
        let! ping = fixture.Send("ping", [||])
        Assert.Null(ping.Error)
    }

    member private _.Build() =
        FSharpDesignTimeTests.dotnet fixture.Dir $"build \"{fixture.Project}\" --nologo --disable-build-servers"

    member private _.CleanCompiler() = task {
        let! diagnostics = fixture.Diagnostics(fixture.Valid)
        Assert.DoesNotContain(diagnostics, fun item -> item.Severity = "Error")
        let! documents = fixture.Documents()
        Assert.Contains(documents, fun item -> NativePaths.AreEqual(item.FilePath, fixture.Valid))
        Assert.Contains(documents, fun item -> NativePaths.AreEqual(item.FilePath, fixture.Extra))
    }

    member private _.PrepareProject() =
        let document = XDocument.Load(fixture.Project)
        let root = Assert.IsType<XElement>(document.Root)
        document.Descendants(XName.Get "DisableImplicitFSharpCoreReference")
        |> Seq.iter (fun property -> property.Value <- "false")
        let writer = XElement(XName.Get "WriteLinesToFile",
                              XAttribute(XName.Get "File", marker),
                              XAttribute(XName.Get "Lines", "restored"))
        root.Add(XElement(XName.Get "Target", XAttribute(XName.Get "Name", "RecordRestore"),
                                   XAttribute(XName.Get "BeforeTargets", "Restore"), writer))
        document.Save(fixture.Project)

    member private _.SetRestoreFailure(fails: bool) =
        let document = XDocument.Load(fixture.Project)
        let root = Assert.IsType<XElement>(document.Root)
        if fails then
            root.Add(XElement(XName.Get "Target", XAttribute(XName.Get "Name", "FailRestore"),
                                       XAttribute(XName.Get "BeforeTargets", "Restore"),
                                       XElement(XName.Get "Error", XAttribute(XName.Get "Text", "intentional fixture restore failure"))))
        else
            document.Descendants(XName.Get "Target")
            |> Seq.filter (fun target -> target.Attribute(XName.Get "Name") |> Option.ofObj
                                        |> Option.exists (fun name -> name.Value = "FailRestore"))
            |> Seq.toArray |> Array.iter _.Remove()
        document.Save(fixture.Project)

    member private _.RemoveAssets() =
        File.Delete(assets)
        File.Delete(marker)
        Assert.False(File.Exists(assets))
        Assert.False(File.Exists(marker))

    member private this.RestoreMissing() = task {
        this.RemoveAssets()
        do! this.Configure(false, true)
        do! this.Open(true, true)
        Assert.False(File.Exists(assets))
        Assert.False(File.Exists(marker))
        do! this.Configure(true, true)
        do! this.Open(true, true)
        Assert.True(File.Exists(assets))
        Assert.Equal("restored", File.ReadAllText(marker).Trim())
        this.Build()
        do! this.CleanCompiler()
    }

    member private this.RestoreInvalidAssets(contents: string) = task {
        File.Delete(marker)
        File.WriteAllText(assets, contents)
        do! this.Open(true, true)
        Assert.True(FileInfo(assets).Length > int64 contents.Length)
        Assert.True(File.Exists(marker))
        this.Build()
        do! this.CleanCompiler()
    }

    member private this.RecoverFailedRestore() = task {
        this.SetRestoreFailure(true)
        this.RemoveAssets()
        do! this.Open(false, false)
        Assert.False(File.Exists(assets))
        Assert.True(File.Exists(marker))
        this.SetRestoreFailure(false)
        do! this.Open(true, true)
        Assert.True(File.Exists(assets))
        this.Build()
        do! this.CleanCompiler()
    }

    [<Fact>]
    member this.``workspace open restores real SDK inputs and recovers without restarting the compiler``() = task {
        this.PrepareProject()
        this.Build()
        do! this.Configure(true, true)
        do! this.Open(true, true)
        do! this.CleanCompiler()
        do! this.RestoreMissing()
        do! this.RestoreInvalidAssets("{")
        do! this.RestoreInvalidAssets("{}")
        do! this.RecoverFailedRestore()
        do! this.Configure(true, false)
        do! this.Open(true, false)
        do! this.CleanCompiler()
    }

    [<Fact>]
    member _.``partial restore failure isolates broken F# projects in folder and solution opens and recovers``() = task {
        let root = NativePaths.Temp($"sharplsp-fs-partial-{Guid.NewGuid():N}")
        try
            let feed = NativePaths.Resolve(root, "feed")
            Directory.CreateDirectory(feed) |> ignore
            File.WriteAllText(
                NativePaths.Resolve(root, "nuget.config"),
                $"<configuration><packageSources><clear /><add key=\"local\" value=\"{feed}\" /></packageSources></configuration>")

            let writeProj (name: string) (pkg: string option) (refProj: string option) (code: string) =
                let folder = NativePaths.Resolve(root, name)
                Directory.CreateDirectory(folder) |> ignore
                let pkgXml = pkg |> Option.map (fun p -> $"<ItemGroup><PackageReference Include=\"{p}\" Version=\"1.0.0\" /></ItemGroup>") |> Option.defaultValue ""
                let refXml = refProj |> Option.map (fun r -> $"<ItemGroup><ProjectReference Include=\"{r}\" /></ItemGroup>") |> Option.defaultValue ""
                let proj = NativePaths.Resolve(folder, $"{name}.fsproj")
                let src = NativePaths.Resolve(folder, $"{name}.fs")
                File.WriteAllText(proj,
                    $"<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net10.0</TargetFramework><DisableImplicitFSharpCoreReference>true</DisableImplicitFSharpCoreReference></PropertyGroup><ItemGroup><Compile Include=\"{name}.fs\" /></ItemGroup>{pkgXml}{refXml}</Project>")
                File.WriteAllText(src, code)
                proj, src

            let missingPkg = "SharpLsp.FSharp.Restore.Missing"
            let healthyProj, healthySrc = writeProj "Healthy" None None "module Healthy\n\nlet answer = 42\n"
            let brokenProj, brokenSrc = writeProj "Broken" (Some missingPkg) None "module Broken\n\nlet value = 1\n"
            let depProj, depSrc = writeProj "Dependent" None (Some "../Broken/Broken.fsproj") "module Dependent\n\nlet other = 2\n"
            let slnx = NativePaths.Resolve(root, "Partial.slnx")
            File.WriteAllText(slnx, "<Solution><Project Path=\"Broken/Broken.fsproj\" /><Project Path=\"Healthy/Healthy.fsproj\" /><Project Path=\"Dependent/Dependent.fsproj\" /></Solution>")

            let partialFixture = EngineDiagnosticsFixture()
            try
                do! (partialFixture :> IAsyncLifetime).InitializeAsync()
                let! cfg = partialFixture.Send("diagnostics/configure", MessagePackSerializer.Serialize(DiagnosticsConfiguration(AnalyzersEnabled = false, RefreshSupported = true, AutoRestoreOnOpen = Nullable(true))))
                Assert.Null(cfg.Error)

                let assertPartial (target: string) = task {
                    let! opened = partialFixture.SendFor("workspace/open", target)
                    Assert.Null(opened.Error)
                    let! docs = partialFixture.Documents()
                    Assert.Contains(docs, fun d -> NativePaths.AreEqual(d.FilePath, healthySrc))
                    Assert.DoesNotContain(docs, fun d -> NativePaths.AreEqual(d.FilePath, brokenSrc))
                    Assert.DoesNotContain(docs, fun d -> NativePaths.AreEqual(d.FilePath, depSrc))

                    let! projects = partialFixture.Documents(projects = true)
                    Assert.Contains(projects, fun d -> NativePaths.AreEqual(d.FilePath, healthyProj))
                    Assert.Contains(projects, fun d -> NativePaths.AreEqual(d.FilePath, brokenProj))
                    Assert.Contains(projects, fun d -> NativePaths.AreEqual(d.FilePath, depProj))

                    let! brokenDiags = partialFixture.Diagnostics(brokenProj, project = true)
                    let brokenDiag = Assert.Single(brokenDiags)
                    Assert.Equal("SLSPF0001", brokenDiag.Code)
                    Assert.Equal("Error", brokenDiag.Severity)
                    Assert.Contains(missingPkg, brokenDiag.Message, StringComparison.Ordinal)

                    let! depDiags = partialFixture.Diagnostics(depProj, project = true)
                    let depDiag = Assert.Single(depDiags)
                    Assert.Equal("SLSPF0001", depDiag.Code)
                    Assert.Equal("Error", depDiag.Severity)
                    Assert.True(
                        depDiag.Message.Contains(brokenProj, StringComparison.Ordinal)
                        || depDiag.Message.Contains(missingPkg, StringComparison.Ordinal),
                        depDiag.Message)

                    let! healthyDiags = partialFixture.Diagnostics(healthyProj, project = true)
                    Assert.DoesNotContain(healthyDiags, fun d -> d.Severity = "Error")

                    let! hoverResp = partialFixture.Send("textDocument/hover", MessagePackSerializer.Serialize({ PositionRequest.FilePath = healthySrc; Line = 2; Character = 5 }))
                    Assert.Null(hoverResp.Error)
                    let hover = MessagePackSerializer.Deserialize<HoverResult>(ReadOnlySpan<byte>(hoverResp.Payload))
                    Assert.NotNull(hover)
                    Assert.Contains("int", hover.Contents, StringComparison.Ordinal)

                    let! brokenFileResp = partialFixture.SendFor("workspace/diagnostics", brokenSrc)
                    Assert.NotNull(brokenFileResp.Error)
                }

                // Interaction 1 — folder open (no solution file) isolates Broken + Dependent.
                do! assertPartial root
                // Interaction 2 — solution open isolates Broken + Dependent identically.
                do! assertPartial slnx

                // Interaction 3 — repairing Broken and reopening loads all three and clears SLSPF0001.
                writeProj "Broken" None None "module Broken\n\nlet value = 1\n" |> ignore
                let! reopened = partialFixture.SendFor("workspace/open", root)
                Assert.Null(reopened.Error)
                let! docsAfter = partialFixture.Documents()
                Assert.Contains(docsAfter, fun d -> NativePaths.AreEqual(d.FilePath, healthySrc))
                Assert.Contains(docsAfter, fun d -> NativePaths.AreEqual(d.FilePath, brokenSrc))
                Assert.Contains(docsAfter, fun d -> NativePaths.AreEqual(d.FilePath, depSrc))
                let! brokenAfter = partialFixture.Diagnostics(brokenProj, project = true)
                Assert.DoesNotContain(brokenAfter, fun d -> d.Code = "SLSPF0001")
            finally
                (partialFixture :> IAsyncLifetime).DisposeAsync().GetAwaiter().GetResult()
        finally
            if Directory.Exists(root) then Directory.Delete(root, true)
    }
