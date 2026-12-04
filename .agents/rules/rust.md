---
paths:
  - "**/*.rs"
  - "**/Cargo.toml"
---

# 🦀 Rust

- Run clippy and fmt routinely, fixing violations immediately; all lints at highest strictness (Cargo.toml `[lints]`)
- **`unsafe` and `unwrap()` are forbidden** (`unsafe_code = "deny"`)
- **No `panic!`, `todo!`, `unimplemented!`** — return `Result<T,E>` and use `?`
