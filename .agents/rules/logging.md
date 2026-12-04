---
paths:
  - "**/*.rs"
  - "**/*.cs"
  - "**/*.fs"
  - "**/*.fsi"
  - "**/*.ts"
  - "**/*.mjs"
  - "**/*.js"
---

# 📜 Logging

**Structured loggers only**: `tracing` (Rust), Serilog (sidecars), channel logger (editors) — never `println!`, `Console.WriteLine`, `printfn`, `console.log`.

- ⛔️ **Never log PII, secrets or file contents** — only presence, URIs, ranges, lengths
- Structured fields, *never* interpolation: `{ method, uri, ms }`
- Log LSP request entry/exit, sidecar spawn/restart, workspace load, IPC round-trips. **No silent failures**
- Async sinks never block requests or the UI thread. VS Code: state-folder file + Output Channel
