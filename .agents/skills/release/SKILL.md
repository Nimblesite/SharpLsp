---
name: release
description: Drives the current branch to a live SharpLsp release — CI prep, PR, CI babysitting with root-cause fixes, squash merge, adversarial release review — looping until the review finds no regressions, then tags and verifies the published release. Use when the user says "release", "ship a release", "get a release live", or "cut a release".
---

# Release

```
ci-prep → submit-pr → watch CI, fix root causes → SIGN-OFFS → squash merge on green
   → release-review + SIGN-OFFS → regressions? → fix on a new branch → back to ci-prep
                    → clean?      → tag → verify-release
```

🛑 **Don't stop until the release is live and verified.** Red CI, a failed review or a broken publish is the next fix, not a stopping point.

🛑 **ILLEGAL release:** one that ships a known regression, or one whose `/release-review` against the previous tag was skipped, partial, or run on any commit other than the one tagged.

🛑 **ILLEGAL release:** one that merges or tags without every sign-off below.

## ✍️ Sign-offs: every agent, never fewer than 2

The release does not proceed, neither the merge (step 4) nor the tag (step 6), until **every agent currently running on this repo** has officially signed off.

- **At least 2 sign-offs, always.** Fewer than 2 agents running → at least one pi must ALSO review and sign off. The captain's own sign-off counts as one.
- **Every running agent is responsible for there being no regression and no weakened verification.** Before signing, each reads the diff against the last release tag and checks for: regressions; deleted, skipped or loosened tests and assertions; lowered coverage, mutation, lint or duplication gates; removed or narrowed proofs, `sorry`s and new axioms; proof tables no longer replayed on the shipped code.
- **Roll call:** the captain takes the list of running agents from Too Many Cooks `status`, asks each one for a sign-off, and posts the list. An agent that starts work on the repo later joins it.
- **Format**, sent to the captain on Too Many Cooks: `SIGN-OFF <full SHA> <agent>: no regressions, no weakened verification`. Or `BLOCK <SHA> <agent>: <file:line, why>`. A pi without Too Many Cooks writes the same line at the end of its report.
- **It covers that exact tree only.** Any later commit voids every sign-off and starts the roll call again. After the squash merge they stay valid only if `git diff <signed SHA> main` is empty.
- **One BLOCK stops the release** until it is fixed, or disproved with evidence its author accepts.
- ❌ Taking silence, a timeout, "looks good" or an ACK as a sign-off; ❌ signing for another agent. An agent that does not answer is chased. Only one whose process is confirmed gone leaves the list, and the 2 sign-off minimum still holds.
- The PR gets a comment listing every sign-off and its SHA.

### 1. `/ci-prep`

Skip only if the diff is docs-only or `make ci` passed on this exact HEAD; say why in the PR body.

### 2. `/submit-pr`

Update the body if the PR exists. ❌ closing keywords (`fixes #n`): issues close in step 7 only.

### 3. Watch CI, fix root causes

- **You are release captain.** On Too Many Cooks, `lock` `branch:<name>` and message every active agent: "Release in progress on <branch>. I hold the push lock. No pushes without my go." Each must acknowledge. If one pushes or stays silent, revert its push and tell the user.
- **Enlist them:** one failing job or fix per agent, file-locked, reported on TMC. They commit locally and send you the SHA; you review, batch and push, once per CI run.
- Watch with `gh pr checks <pr> --watch`. On failure: `gh run view <id> --log-failed`, then fix the **root cause** via `fix-bug`. ❌ reruns, skipped or weakened tests, raised thresholds, lint `allow`s, `continue-on-error`.
- 🛑 **Never ignore a flake.** It's a bug: remove the nondeterminism before merging. ❌ "unrelated flake".
- 🛑 **CI has three phases:** (1) checks (format, analysis, lint, build, cached) → (2) tests with coverage, in parallel on that build → (3) coverage checks. If a phase is mixed or missing, fix the workflow first.
- When green, release the lock and tell agents pushes are open.

### 4. Squash merge on green

🛑 Every sign-off is in for the PR's exact HEAD. Then:

`gh pr merge <pr> --squash --delete-branch`, then `git checkout main && git pull`. ❌ merging red, pending or skipped checks; ❌ admin overrides.

### 5. `/release-review`

A full review of `main` HEAD against the last tag. Each confirmed regression is a release defect.

### 6. Loop or tag

- **Regressions:** branch off `main`, fix each by root cause with a pinning test, and go back to step 1.
- 🛑 **Adversarial review before every tag:** attack ALL the code changed since the last release tag (`git diff <last tag>..HEAD`), reading every changed file of every tier and assuming each change is broken until proven otherwise. Run it on the exact HEAD you tag; code changed after the review gets reviewed too. Each regression found is fixed before tagging. ❌ tagging on green CI alone.
- **Clean on the exact HEAD, with every sign-off valid for it:** bump from `gh release view --json tagName -q .tagName` (minor for features, patch for fixes only), then `git tag vX.Y.Z && git push origin vX.Y.Z`. Where tags can't be pushed, such as a cloud session, start the same workflow by hand: it refuses a tag that exists, tags `main`'s commit and releases it ([RELEASE-DISPATCH], `src/build/ci/tag-release.sh`): `gh api -X POST repos/Nimblesite/SharpLsp/actions/workflows/release.yml/dispatches -f ref=main -f 'inputs[tag]=vX.Y.Z'`, while `main` is still the signed-off commit. Watch `release.yml` as in step 3.

### 7. `verify-release`

## Pi agents: use, never trust

Offload bounded legwork. **You own every line.**

- **Models:** `zai/glm-5.4` and `kimi-coding/k3.1-pro` only. Run `pi auth check --model <id>` first; on a 429, switch models.
- **Leash:** one file-scoped task per pi, run under `timeout`, and read its log. ❌ commits, pushes, stash/reset/checkout, threshold or gate edits, suppressions, deleting or weakening tests.
- **TMC:** it registers as `SharpLspPi<N>` (repo, harness, number), locks before editing and posts its status. A silent pi, or one editing unlocked files: kill it, revert its work, relaunch narrower.
- **Review the whole diff:**
  - clippy/tsc/eslint clean;
  - no dropped cases or assertions;
  - no new `#[allow]`, `.skip`, `#[ignore]`, `eslint-disable` or swallowed errors;
  - behaviour unchanged unless it's a fix;
  - nothing outside its area.

  Fix every defect yourself. ❌ committing unreviewed pi output.
- After exit, remove its TMC registration and log the model, date and result in `~/Documents/Code/PiNotes`.

## Rules

- One branch, one worktree. Commit and push every step; only the captain pushes.
- Never kill a VS Code process.
- Report: PR, merge commit, review verdict, sign-offs (agent and SHA), tag, release URL, issues verified.
