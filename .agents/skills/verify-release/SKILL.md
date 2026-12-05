---
name: verify-release
description: After a SharpLsp release, tests every open issue the release may have fixed against the RELEASED released binaries, logs the evidence on each issue, and closes only the ones that pass. Use after a release goes live, or when the user says "verify the release", "close fixed issues", or "check tickets against the release".
---

# Verify Release

Issues close only on evidence from the **released** SharpLsp. A dev build, local `target/` binary or sideloaded VSIX proves nothing: its evidence is void and the issue stays open.

## 1. Install the release

```
V=$(gh release view --json tagName -q .tagName | sed 's/^v//')
brew upgrade nimblesite/tap/sharplsp || brew install nimblesite/tap/sharplsp
code --install-extension nimblesite.sharplsp@$V --force
```

On Windows: `scoop bucket add nimblesite https://github.com/Nimblesite/scoop-bucket`, then `scoop update sharplsp`. **Prove what you're testing:** `$(brew --prefix)/bin/sharplsp --version` must print `sharplsp $V`, and the VSIX directory `~/.vscode/extensions/nimblesite.sharplsp-$V-*` must exist. Use those absolute paths for every run, never a bare `sharplsp` from `PATH`. On a mismatch, 🛑 stop and report.

## 2. Collect candidates

Open issues touched since the previous tag: those referenced in PRs or commits between the two tags (`git log v<prev>..v$V`, `gh pr list --state merged --search "merged:>=<prev-date>"`), plus any open issue whose area the diff touched. Skip nothing because it looks unrelated.

## 3. Test each issue against the release

- Reproduce using the issue's own **Steps To Reproduce** and acceptance criteria, exactly, with the released binaries.
- Run every release regression against the installed binaries: `make _test-release SHARPLSP_RELEASE_VERSION=$V SHARPLSP_RELEASE_BUNDLE=<host dir> SHARPLSP_RELEASE_VSIX=<extracted extension>`.
- Run the pinning test named in the fix PR, and confirm it exists on the release tag (`git show v$V:<path>`). No pinning test means the fix isn't verified: write one, land it through the `release` skill, and leave the issue open.
- Repeat with permutations: the original input plus variants (other inputs, edge sizes, platforms) where the issue allows.

## 4. Log evidence on the issue (always, pass or fail)

```
gh issue comment <n> --body-file <file>
```

The comment holds:
- **Version tested:** the pasted version proof from step 1, OS, and install channel
- **Steps:** the exact commands and UI actions
- **Inputs:** the repo or fixture, and its commit
- **Observed:** the actual output, figures and screenshots, not "works"
- **Verdict:** ✅ fixed in X.Y.Z / 🔴 still reproduces in X.Y.Z

## 5. Close or keep

- ✅ Close only when every step passed on the released version: `gh issue close <n> --reason completed`.
- 🔴 Keep it open, add the `regression` label if the issue was said to be fixed, and feed it into the next `release` loop.
- ❌ Closing via PR keywords, closing without a version-stamped evidence comment, or closing on a dev build's result.

Pi agents may run repros; their evidence counts only after you rerun it yourself on the released binaries (see `release` → Pi agents).

Report: version tested, issues closed, issues still open with the reason.
