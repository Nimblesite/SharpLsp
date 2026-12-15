---
paths:
  - "src/sidecars/**"
---

# 🟣 .NET sidecars

- C# sidecar targets net10.0
- Nullable reference types everywhere (`<Nullable>enable</Nullable>`)
- ⛔️ **No static state** (C# `static`, F# module value): only constants. State is a `Signal` in `CSharpState` or `FSharpWorkspaceState`, passed in; `NoStaticStateTests` reads the compiled assemblies
- No unjustified `#pragma warning disable`
- AOT-compatible MessagePack serialization
- 💥 **A sidecar crash never takes down the Rust host**
