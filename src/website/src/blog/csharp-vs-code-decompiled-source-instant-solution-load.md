---
layout: layouts/blog.njk
title: "C# & F# in VS Code: .NET Decompiler & Instant Solution Load"
description: "SharpLsp 0.40–0.41 opens big C# and F# solutions in VS Code in a second, adds a built-in .NET decompiler to Go to Definition, and fixes F# compiler memory."
date: 2026-12-14
author: SharpLsp Team
image: /assets/images/blog/csharp-vs-code-decompiled-source-instant-solution-load.webp
imageAlt: "An F12 key lifts to reveal source code connected to three project tiles."
tags:
  - posts
  - csharp
  - fsharp
  - dotnet-lsp
  - performance
  - navigation
category: engineering
excerpt: "SharpLsp 0.40 shows a large solution's projects in VS Code at once and loads the rest in the background. 0.41 decompiles the .NET runtime's real implementation on Go to Definition, in C# and F#, and stops the F# sidecar reloading in a loop."
faq:
  - question: "Why does Go to Definition on a .NET type show throw null?"
    answer: "Because the decompiler read the reference assembly the project compiles against, which has no method bodies. SharpLsp 0.41 decompiles the installed runtime's implementation assembly instead, and reads a NuGet package's lib assembly when the compiler was given its ref assembly, so you see the real code."
  - question: "Can I go to the definition of a framework or NuGet type in VS Code without C# Dev Kit?"
    answer: "Yes. SharpLsp is an MIT-licensed C# and F# language server. F12 on a framework or NuGet symbol opens read-only decompiled source and lands on the declaration you called, chosen by its parameters, in both C# and F#."
  - question: "How fast does SharpLsp open a large .NET solution in VS Code?"
    answer: "The Solution Explorer lists every project at once and each project loads its symbols when you expand it. On SharpLsp's own sidecar solution the tree took 1.5 s instead of 111 s, and a 45-project solution answered in 0.4–0.65 s where the previous release gave no answer in 400 s."
  - question: "How much memory does SharpLsp use on a big solution?"
    answer: "On a generated 80-project, 2,000-file solution the cold peak for the whole process tree fell from 8.8 GB to 1.8–2.6 GB, and a 104-project solution that passed 10 GB now peaks at 1.9 GB. Restores run one MSBuild node at a time, and switching between two solutions 30 times retains no memory."
  - question: "Does SharpLsp work in Cursor, VSCodium and Zed?"
    answer: "Yes. Install it from the VS Code Marketplace or Open VSX for VS Code, Cursor, Windsurf and VSCodium, or run the standalone server in Zed and any LSP 3.17 editor. Most of the extension's interface is also translated into Japanese and Simplified Chinese."
---

**SharpLsp 0.40** changed how a solution opens in VS Code: the Solution Explorer shows every project at once and loads the rest in the background. **SharpLsp 0.41** makes Go to Definition into .NET framework and NuGet code show the real implementation, in C# and in F#, and stops the F# sidecar reloading the same workspace over and over.

Every number below was measured on real solutions on macOS arm64, and the PRs and issues are linked so you can check them.

## What changed by the numbers

| Case | Before | After | Release |
|---|---|---|---|
| SharpLsp.Sidecars.sln, Solution Explorer tree | 111 s | 1.5 s | 0.40.0 |
| DataProvider.sln (45 projects), Solution Explorer tree | no answer in 400 s | 0.4–0.65 s | 0.40.0 |
| 80 projects × 25 files, cold peak memory of the process tree | 8.8 GB | 1.8–2.6 GB | 0.40.0 |
| Same solution, host memory | 700 MB | 32 MB | 0.40.0 |
| 104 projects, peak memory | over 10 GB, aborted | 1.9 GB | 0.40.0 |
| Go to Definition on a framework method | `throw null;` | the method's real body | 0.41.0 |

## Progressive solution load for C# and F# in VS Code

Before 0.40, opening a solution put the whole Solution Explorer behind one spinner until every project had restored and every symbol had been read. On SharpLsp's own sidecar solution that took 111 seconds, and on a 45-project solution the tree never appeared ([#698](https://github.com/Nimblesite/SharpLsp/pull/698)).

Now the tree lists every project straight away:

- each project shows its own state (restoring, loaded or failed), with a progress bar in the view title and the status bar;
- a project's types and members load when you expand it, not before;
- syntax features answer while the compilers are still restoring;
- one project's failed restore no longer fails the whole open.

Memory fell with it. `dotnet restore` used to start one MSBuild worker per core, which reached 9 GB of workers on an 80-project solution; SharpLsp now restores with one node. Sidecars run in their own process group on macOS and Linux, so a stopped or crashed host no longer leaves orphaned `dotnet restore` processes behind. Switching between two solutions 30 times keeps memory flat.

Follow-ups in 0.40.1 and 0.40.2 keep the tree and the solution picker in step ([#707](https://github.com/Nimblesite/SharpLsp/pull/707), [#710](https://github.com/Nimblesite/SharpLsp/pull/710), [#712](https://github.com/Nimblesite/SharpLsp/pull/712)).

## VS Code Go to Definition with a built-in .NET decompiler

SharpLsp shows framework and NuGet code as metadata as source: press F12 on a type you have no source for, and a read-only decompiled file opens. Press F12 on `JsonSerializer` in older releases, though, and that source had `throw null;` in every method body. The decompiler was reading the reference assembly from the targeting pack, which holds signatures only ([#391](https://github.com/Nimblesite/SharpLsp/issues/391)).

SharpLsp 0.41 decompiles the installed runtime's own assembly, so you read the code that actually runs. A NuGet package that ships a `ref` assembly beside its `lib` assembly is read the same way. It falls back to the reference assembly only when no implementation exists.

Landing is exact as well. The declaration is found through the decompiled file's syntax tree: the symbol's kind, name and declaring type, with the overload picked by its parameters. That replaced a text search that picked the first overload in the file and could land on a call written before the declaration. F# got the same syntax-tree landing as C# ([#714](https://github.com/Nimblesite/SharpLsp/issues/714)), because F# comes first in SharpLsp, not second. See [Go to Definition](/docs/go-to-definition/).

## F# compiler memory: no more reload loops

A 50-minute session on SharpLsp's own repository showed the F# sidecar growing past 2 GB while the host reopened the workspace 19 times ([#713](https://github.com/Nimblesite/SharpLsp/issues/713)). Two causes are fixed:

- a folder holding several solutions made every watched-file change try to reload an ambiguous choice, so it never settled; those reloads now stop;
- a memory trim or a workspace reload now compacts the F# caches it is meant to release.

F# references, code lens and hierarchy queries made right after an unsaved edit in a referenced project now reuse cached background references instead of re-checking every unsaved file that reads the edited project ([#314](https://github.com/Nimblesite/SharpLsp/issues/314)). The F# Compiler Service is updated to 43.13.405 ([#602](https://github.com/Nimblesite/SharpLsp/issues/602)).

The file watcher also got fixes ([#694](https://github.com/Nimblesite/SharpLsp/issues/694)): a project created in a folder that already existed is now picked up, bursts of file events are merged into one rescan, and a rescan no longer cancels every request in flight.

## dotnet test, diagnostics and the language server

- **Test Explorer for xUnit, NUnit and MSTest.** When a `dotnet test` discovery run fails, unchanged build output no longer triggers the same failing run again, and repeated failures back off from 5 to 60 seconds. A successful run or a manual refresh clears the backoff.
- **Diagnostics first.** A new edit's diagnostics can now jump ahead of a code lens request that is still running, so errors update while you type ([#692](https://github.com/Nimblesite/SharpLsp/issues/692)).
- **Template files.** A template language whose source generator writes `#line` directives can get C# hover, completion, Go to Definition, references, rename and diagnostics inside its own files, as Razor does ([#619](https://github.com/Nimblesite/SharpLsp/issues/619)). Set `sharplsp.templates.extensions`; see [Configuration](/docs/configuration/).
- **Japanese and Simplified Chinese.** 29 more command titles, debugger labels and settings are translated; the strings still in English are tracked in [#715](https://github.com/Nimblesite/SharpLsp/issues/715).

## Proofs, not just tests

The load logic behind these changes is formally verified in CI. Kani proves the shipped Rust code that tracks pending read-ahead and merges requests, and Lean models prove progress ordering, solution selection, memory bounds, process-group ownership, watcher rescans, the F# reader cache and the Test Explorer backoff. The fixes ship with end-to-end tests that run against real `.sln`, `.slnx`, `.csproj` and `.fsproj` files.

## New docs: Blazor WebAssembly, dotnet watch and .NET Hot Reload

- [Debugging](/docs/debugging/) lists every launch and attach option and the exception settings, and explains .NET Hot Reload while debugging and under `dotnet watch`.
- [Blazor](/docs/blazor/) shows how to launch and debug a Blazor WebAssembly app.
- [Configuration](/docs/configuration/) lists every VS Code setting.
- The Build, Rebuild and Clean tasks are documented, including how to name one in `tasks.json`.

## Try it

Install [SharpLsp from the VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=nimblesite.sharplsp), or from [Open VSX](https://open-vsx.org/extension/nimblesite/sharplsp) for Cursor, Windsurf and VSCodium. It is an MIT-licensed alternative to C# Dev Kit, with no account and no subscription. Report anything that breaks on [GitHub](https://github.com/Nimblesite/SharpLsp/issues).
