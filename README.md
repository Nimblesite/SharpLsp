# SharpLsp

<p align="center">
  <a href="https://discord.gg/QR6jWJjgKv"><img src="https://img.shields.io/badge/Join%20our%20Discord-00A85A?style=for-the-badge&amp;logo=discord&amp;logoColor=white" alt="Join the SharpLsp Discord community"></a>
</p>

**Build a better .NET experience with us. [Join our Discord →](https://discord.gg/QR6jWJjgKv)** to get help with F# and C#, share your setup, and help shape SharpLsp.

<p align="center">
  <img src="src/website/src/assets/images/marketplace/sharplsp-tour.gif" width="100%" alt="SharpLsp tour: the open-source alternative to Visual Studio and Rider — Solution Explorer, NuGet browser, C# and F#, debugging, profiling and testing in VS Code, Cursor and Windsurf">
</p>

<p align="center">
  <strong>The open-source alternative to Visual Studio and Rider. Full C# and F#, in the editor you already use.</strong><br>
  Available today for VS Code, Cursor, Windsurf, and VSCodium, plus a Rider plugin and a standalone server for any LSP client. Packaged Zed, Neovim, Helix, and Emacs integrations are on the way.
</p>

<div style="display:grid;grid-template-columns:repeat(auto-fit,minmax(190px,1fr));gap:12px;margin:24px 0;">
  <section style="border:1px solid var(--border,#d0d7de);border-radius:8px;padding:16px;background:var(--surface-low,transparent);">
    <h3 style="margin-top:0;">Any Editor</h3>
    <p style="margin-bottom:0;">Use the editor you already like. SharpLsp provides the same C# and F# intelligence behind the scenes.</p>
  </section>
  <section style="border:1px solid var(--border,#d0d7de);border-radius:8px;padding:16px;background:var(--surface-low,transparent);">
    <h3 style="margin-top:0;">C# + F#</h3>
    <p style="margin-bottom:0;">Roslyn powers C# semantics. FSharp.Compiler.Service powers F#. F# is a first-class target, not a bolt-on.</p>
  </section>
  <section style="border:1px solid var(--border,#d0d7de);border-radius:8px;padding:16px;background:var(--surface-low,transparent);">
    <h3 style="margin-top:0;">No Lock-In</h3>
    <p style="margin-bottom:0;">MIT licensed. No per-seat licenses, no Windows VM requirement, no editor-specific language engine.</p>
  </section>
</div>

SharpLsp is building the .NET development stack that should already exist: Visual Studio/Rider-grade language intelligence, solution awareness, diagnostics, refactoring, package management, debugging, and profiling without forcing every developer into the same IDE. That includes the .NET Framework 4.x code many teams still ship: analysed on every OS, and run and tested on Windows.

## Why This Exists

.NET tooling is powerful, but the experience is fragmented:

- **Visual Studio** still sets the benchmark for .NET tooling, but it is Windows-only.
- **C# Dev Kit** is tied to VS Code, carries enterprise licensing constraints, and does not replace Visual Studio's profiler or performance tooling.
- **Rider** is excellent, but its .NET intelligence lives inside Rider and cannot be reused by the rest of your team's editors.
- **F#** too often trails behind C# instead of receiving equal first-class tooling.
- **Neovim, Zed, Helix, Emacs, and other editors** are left stitching together partial community workflows.

SharpLsp treats language tooling as infrastructure. The editor should be a preference, not the place where the .NET language engine is trapped.

## Architecture

SharpLsp is split into three parts:

- **Rust host**: owns editor communication, request routing, virtual files, tree-sitter syntax work, and sidecar lifecycle.
- **C# sidecar**: hosts Roslyn for semantic C# features.
- **F# sidecar**: hosts FSharp.Compiler.Service for semantic F# features.

That split keeps the editor protocol fast and portable while letting the .NET compilers do the semantic work they are built for.

## Install

### VS Code

Install the SharpLsp extension from the [VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=nimblesite.sharplsp), or from [Open VSX](https://open-vsx.org/extension/nimblesite/sharplsp) in Cursor, Windsurf, and VSCodium. The extension ships with the SharpLsp engine, both sidecars, and the debugger — no Rust toolchain or separate install required. On Windows on Arm, install `netcoredbg` yourself and put it on `PATH` or set `sharplsp.debug.netcoredbgPath`.

### Any other editor

Every [release](https://github.com/Nimblesite/sharplsp/releases) publishes a
standalone server archive per platform — `sharplsp-<platform>.tar.gz` on
Linux/macOS, `sharplsp-<platform>.zip` on Windows. Unpack it anywhere and point
your editor's LSP client at the `sharplsp` binary inside; the C# and F# sidecars
sit beside it and are found automatically. `SHA256SUMS` on the same release
covers every asset.

The archive needs the .NET 10 SDK on the machine. Only the VS Code extension
acquires that for you.

### Rider

Download `sharplsp-rider.zip` from a
[release](https://github.com/Nimblesite/sharplsp/releases) and install it with
**Settings → Plugins → ⚙ → Install Plugin from Disk…**. The plugin does not
bundle the language server, so install a standalone archive first (above) and
either put `sharplsp` on your `PATH` or set **Settings → Tools → SharpLsp →
sharplsp path**.

Rider's LSP API ships only in the paid IDEs — the plugin will not load on
IntelliJ Community or Android Studio.

### Zed

Install the dev extension from `src/editors/zed`: see [SharpLsp in Zed](https://sharplsp.dev/docs/zed/).

### Neovim, Helix, Emacs

Support is in progress. In the meantime the standalone archive above works with
any editor that can launch an LSP server over stdio.

## Documentation

### Opening a trace file

The current profiler does not import standalone `.nettrace` files. Instead, use **SharpLsp: Start Profiling** and **SharpLsp: Stop Profiling** on a running .NET process. Stopping opens the flame-graph results in VS Code and writes SpeedScope, flame-graph, and `.cpuprofile` artifacts; **SharpLsp: Show Profile Results** reopens the panel. The profiler engine ships with SharpLsp and uses EventPipe directly, so no `dotnet-trace` installation is required.

Full documentation is available at [sharplsp.dev/docs](https://sharplsp.dev/docs).

The repository includes a [`sharplsp.toml` configuration template](src/examples/config/sharplsp.example.toml).

For the full argument behind the project, read [Why .NET Needs Editor-Agnostic Tooling](https://sharplsp.dev/blog/editor-agnostic-dotnet-lsp/).

## Contributing

**[Join the SharpLsp Discord →](https://discord.gg/QR6jWJjgKv)** to meet other users and contributors, discuss ideas, and share what you're building.

Want to build from source or contribute? See the [Contributing guide](https://sharplsp.dev/docs/contributing/) or [set up SharpLsp in Claude's cloud](CLOUD-SETUP.md).

## License

[MIT](LICENSE)
