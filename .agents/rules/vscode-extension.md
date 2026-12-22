---
paths:
  - "src/editors/vscode/**"
---

# 🧩 VS Code extension

- ⛔️ **No half-baked UI** [SHARPLSP-ARCHITECTURE-NO-HALF-BAKED]: every command, menu, button, prompt, dismissal and error path is driven end to end, caked in assertions and input permutations, with its state logic formally verified. Otherwise it is not in the PR
- **Screens are 100% reactive**; state lives in Signals
- ⛔️ **No module state**: no module-level `let`, `Map`, `Set` or cache. State is a `Signal` on `App` (`src/app.ts`), passed in; tests build their own with `testApp()`
- Every path operation goes through `src/editors/vscode/src/paths.ts` — never `node:path` directly
- Log through the channel logger (state-folder file + Output Channel), never `console.log`
