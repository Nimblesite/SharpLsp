---
paths:
  - "**/*.rs"
  - "**/Cargo.toml"
---

# 🦀 Rust

- Run clippy and fmt routinely, fixing violations immediately; all lints at highest strictness (Cargo.toml `[lints]`)
- ⛔️ **Config yes, feature flags never** [SHARPLSP-ARCHITECTURE-NO-FEATURE-FLAGS]: a setting that lets the user turn something off is fine; a flag for backwards compatibility or legacy behaviour is deleted with what it guards. No `[features]`, `optional = true`, `#[cfg(feature = …)]`, `--features`/`--all-features`, or `features = [...]` on an lspkit dependency. ⚡ **Breaking the build is MANDATED**: change the code outright, let the compiler find every caller, fix them all in the same change. **Never** add a flag, shim or alias to keep things compiling
- **`unsafe` and `unwrap()` are forbidden** (`unsafe_code = "deny"`)
- ⛔️ **No global state**: no mutable `static`, `OnceLock`, `LazyLock` or `thread_local!`. State is a `Signal` in `HostState`, reached through the `Host` you were handed
- **No `panic!`, `todo!`, `unimplemented!`** — return `Result<T,E>` and use `?`
