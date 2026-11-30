---
paths:
  - "src/editors/vscode/**"
---

# 🧩 VS Code extension

- **Screens are 100% reactive**; state lives in Signals
- Every path operation goes through `src/editors/vscode/src/paths.ts` — never `node:path` directly
- Log through the channel logger (state-folder file + Output Channel), never `console.log`
