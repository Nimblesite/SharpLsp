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

# 🧹 Duplication — [Deslop](https://deslop.live/docs/for-ai/) (MCP or CLI)

**CI ratchets duplication down**; *never* raise the threshold.

- **Before authoring** any function, method, class, helper, fixture or test setup → `find-similar`:
  `fused ≥ 0.85` or an `identical`/`nearly_identical` bucket → **reuse it**;
  `0.6 ≤ fused < 0.85` → read the canonical occurrence, bias toward reuse; below → proceed
- **After changing code** → `rescan`, `top-offenders`, `cluster-by-id` (`report-for-file`/`report-for-range` for one
  file or selection; `schema-doc` once per session)
