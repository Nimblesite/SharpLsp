---
paths:
  - "src/sidecars/**"
---

# 🟣 .NET sidecars

- C# sidecar targets net10.0
- Nullable reference types everywhere (`<Nullable>enable</Nullable>`)
- ⛔️ **No static state** (C# `static`, F# module value): only constants. State is a `Signal` in `CSharpState` or `FSharpWorkspaceState`, passed in; `NoStaticStateTests` reads the compiled assemblies
- 🪞 **No reflection** (`GetMethod`, `GetField`, `Invoke`, `Activator`, `BindingFlags`) where a typed call exists: APIs that FCS or Roslyn warn may change are called directly, assemblies are read with `System.Reflection.Metadata`, tests assert through the state root, *never* private members. Allowed only for Roslyn or FCS internals with no public API, isolated in one module that says why
- No unjustified `#pragma warning disable`
- AOT-compatible MessagePack serialization
- 💥 **A sidecar crash never takes down the Rust host**
