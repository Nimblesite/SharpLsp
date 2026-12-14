---
layout: layouts/docs.njk
title: Architecture
description: "How SharpLsp works: a Rust LSP host with tree-sitter parsing routes C# requests to a Roslyn sidecar and F# requests to an F# Compiler Service sidecar."
eleventyNavigation:
  key: Architecture
  order: 2
---

# Architecture

<img src="/assets/screenshots/docs/architecture.webp" alt="SharpLsp in VS Code with a C# hover open and the SharpLsp log filtered to hover requests: one went to the F# (FCS) sidecar, one to the C# (Roslyn) sidecar" width="2400" height="1500">

SharpLsp separates editor protocol handling from compiler-backed semantic analysis.

{% video "architecture" %}

{% include "partials/architecture-diagram.njk" %}

## Tier 1 — Rust LSP Host

The host process owns:

- LSP 3.17 JSON-RPC over stdio;
- full-text document synchronization and the in-memory VFS;
- tree-sitter parsing: folding and selection ranges for C# and F#, plus C# document symbols and syntax pre-validation;
- routing to the correct language sidecar;
- sidecar startup, health checks, restart backoff, and shutdown;
- diagnostic delivery, NuGet request handling, and profiler request handling.

The host loads both the C# and F# tree-sitter grammars, so F# folding and selection ranges are served from syntax too. F# document and workspace symbols route to FCS; while the F# workspace is still loading, F# document symbols come from the host's tree-sitter grammar.

The host uses `salsa` to memoize diagnostic state and cancellable semantic hover and navigation queries, and shares configuration discovery, framed sidecar transport, and the profiler core through `lspkit`. Tree-sitter handles fast syntax operations directly in Rust without waiting on a sidecar.

## Tier 2 — C# Sidecar

A long-running .NET 10 process hosts Roslyn and `MSBuildWorkspace`. It provides C# completion, hover, diagnostics, navigation, references, rename, code actions, semantic tokens, inlay hints, code lens, and hierarchy queries. C# document and workspace symbols are produced by the Rust host's tree-sitter path instead.

A shared ICSharpCode.Decompiler component produces metadata-as-source locations for many BCL and referenced-assembly symbols.

## Tier 3 — F# Sidecar

A separate .NET 10 process hosts `FSharpChecker`. It loads F# project information through SharpLsp's own project/options code and provides F# completion, hover, signature help, diagnostics, navigation, references, rename, symbols, code actions, semantic tokens, inlay hints, code lens, and hierarchy queries.

Fantomas formatting code exists inside the sidecar but is intentionally not routed or advertised by the host. FSharpLint runs on each checked file when analyzers are enabled and reports its `FLxxxx` rules as diagnostics.

## IPC

The host communicates with each sidecar using:

- MessagePack payloads;
- named pipes on Windows or Unix domain sockets on Linux and macOS;
- a 4-byte little-endian length prefix;
- correlated request/response envelopes.

A sidecar failure does not take down the host. The lifecycle manager marks the failed connection unavailable, applies restart backoff, starts a replacement when the next request needs the sidecar, and automatically restores the session by replaying analyzer and diagnostic configuration, reopening the remembered workspace, replaying open editor buffers from the VFS, and telling the editor to refresh diagnostics.

## Language-Gated Startup and Memory Footprint

SharpLsp starts only the compilers a workspace needs and keeps idle memory bounded:

- **Language-gated sidecar startup:** no F# code means no F# sidecar, no C# code means no C# sidecar, and a workspace with no .NET code starts neither. A picked `.sln` or `.slnx` inspects its listed project extensions so cross-folder solutions start every required compiler, and opening a file of the missing language starts its sidecar lazily.
- **Quiet-time heap compaction:** both the C# and F# sidecars share host-supervised idle compaction. Every 30 seconds a sidecar checks total allocated bytes; once idle (under 16 MB allocated over 30 seconds after at least 256 MB since the last compaction), it runs one compacting collection across all generations to reclaim stranded Gen 2 compiler data.
- **Progressive background solution load:** the Solution Explorer lists every project at once and loads each project's symbols only when it is shown, while `sharplsp/loadProgress` reports each project as restoring, loaded or failed. Restores run one MSBuild node at a time, and one project's failed restore no longer fails the whole open.
- **Shared references for file-based C# apps:** `SharedMetadataReferences` reuses one `PortableExecutableReference` per assembly path across file-based apps (invalidated by last-write time), and directive detection on unloaded `.cs` edits parses only leading trivia rather than the entire file.

## Request Routing

| Request type | Current route | Examples |
|---|---|---|
| C# syntax | Rust + tree-sitter | document symbols, folding, selection range |
| F# symbols | F# sidecar + FCS | document symbols, workspace symbols |
| C# semantics | C# sidecar + Roslyn | completion, hover, definition, code actions |
| F# semantics | F# sidecar + FCS | completion, hover, definition, signature help |
| Host services | Rust | diagnostics delivery, NuGet orchestration, profiling |

Formatting is not advertised for either language. Use CSharpier for C# and a dedicated Fantomas integration for F#.

Latency values elsewhere in the project are engineering targets, not guarantees for every repository, machine, or cold-start state.
