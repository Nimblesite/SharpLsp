---
paths:
  - "src/sidecars/**"
---

# 🟣 .NET sidecars

- C# sidecar targets net10.0
- Nullable reference types everywhere (`<Nullable>enable</Nullable>`)
- No unjustified `#pragma warning disable`
- AOT-compatible MessagePack serialization
- 💥 **A sidecar crash never takes down the Rust host**
