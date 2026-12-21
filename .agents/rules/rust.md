---
paths:
  - "**/*.rs"
  - "**/Cargo.toml"
---

# 🦀 Rust

- Run clippy and fmt routinely, fixing violations immediately; all lints at highest strictness (Cargo.toml `[lints]`)
- ⛔️ **No feature flags** [SHARPLSP-ARCHITECTURE-NO-FEATURE-FLAGS]: no `[features]`, `optional = true`, `#[cfg(feature = …)]` or `--features`/`--all-features`, and no `features = [...]` on an lspkit dependency. Configuration (settings, `sharplsp.toml`) is fine
- **`unsafe` and `unwrap()` are forbidden** (`unsafe_code = "deny"`)
- ⛔️ **No global state**: no mutable `static`, `OnceLock`, `LazyLock` or `thread_local!`. State is a `Signal` in `HostState`, reached through the `Host` you were handed
- **No `panic!`, `todo!`, `unimplemented!`** — return `Result<T,E>` and use `?`
