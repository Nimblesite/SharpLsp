---
layout: layouts/docs.njk
title: Contributing
description: "Build SharpLsp from source and contribute: the prerequisites (Rust, .NET 10, Node.js), the dev container, the repository layout, and how to build and test."
eleventyNavigation:
  key: Contributing
  order: 13
---

# Contributing and Building from Source

This page is for contributors. VS Code users should normally install the Marketplace extension, which bundles the host and sidecars.

{% video "contributing" %}

## Prerequisites

- Rust 1.100.1, pinned in `rust-toolchain.toml` and installed by [rustup](https://rustup.rs) on first build
- .NET 10 SDK (the repository pins 10.0.404 in `src/global.json`, rolling forward to the latest patch)
- Node.js 24
- Git

## Dev Container

The included dev container supplies the Rust, .NET, Node, and test tooling used by the project. Open the repository in VS Code and choose **Dev Containers: Reopen in Container**.

## Repository Layout

```mermaid
flowchart LR
    ROOT["SharpLsp/"]
    ROOT --> SRC["src/"]
    SRC --> EDITORS["editors/"]
    ROOT --> CARGO["Cargo.toml<br/>Root Rust workspace manifest"]
    ROOT --> DOCS["docs/<br/>Technical specifications and plans"]
    SRC --> BUILD["build/<br/>Build, packaging, coverage, and release helpers"]
    SRC --> HOST["sharplsp/<br/>Rust host, build script, and Rust E2E tests"]
    SRC --> SIDECARS["sidecars/<br/>C#, F#, and shared .NET sidecars/tests"]
    SRC --> EXAMPLES["examples/<br/>Example solutions and configuration"]
    SRC --> FIXTURES["fixtures/<br/>Test and real-world fixtures"]
    SRC --> WEBSITE["website/<br/>Eleventy documentation site"]
    EDITORS --> VSCODE["vscode/<br/>VS Code extension"]
    EDITORS --> ZED["zed/<br/>Zed integration source"]
    EDITORS --> RIDER["rider/<br/>Rider integration source"]
```

## Build and Test

Run commands from the repository root.

```sh
# Rust host
cargo build
cargo clippy --all-targets
cargo test

# .NET sidecars
dotnet test src/sidecars/SharpLsp.Sidecars.sln

# VS Code extension
npm --prefix src/editors/vscode ci
npm --prefix src/editors/vscode run lint
npm --prefix src/editors/vscode run package

# Website
npm --prefix src/website ci
npm --prefix src/website run build
npm --prefix src/website test
```

The extension's end-to-end suite stages real SharpLsp binaries and launches a VS Code test host. It is heavier than the TypeScript checks; use the repository's Make targets and CI workflow as the source of truth for the complete matrix.

## Configuration, never feature flags

A setting that lets users turn something off belongs in `sharplsp.toml` or the editor settings. A flag that keeps backwards compatibility or legacy behaviour alive is never accepted: delete it together with the code it guards. SharpLsp keeps no backwards compatibility.

## Architecture

SharpLsp has three runtime tiers:

- the Rust LSP host;
- the Roslyn C# sidecar;
- the FCS F# sidecar.

IPC uses MessagePack over named pipes on Windows and Unix domain sockets on Linux/macOS. Read [Architecture](/docs/architecture/) before changing cross-tier behavior.

## Documentation Sources

Public website documentation lives under `src/website/src/docs` with Japanese and Simplified Chinese counterparts under `src/website/src/ja/docs` and `src/website/src/zh/docs`.

Technical behavior specifications live in `docs/specs`; implementation plans live in `docs/plans`. Update public docs and both translations whenever user-visible behavior changes.

<p class="next-link"><a href="/docs/architecture/">Architecture <span aria-hidden="true">→</span></a></p>
