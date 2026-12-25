#!/usr/bin/env bash
# [PROOF-GUARD] Shows that `proof-guard.sh --audit` believes what Kani finds in a crate, not what the manifest says of it.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
export PROOF_GUARD_ROOT PROOF_GUARD_CONFIG
PROOF_GUARD_ROOT=$(mktemp -d)
trap 'rm -rf "$PROOF_GUARD_ROOT"' EXIT
PROOF_GUARD_CONFIG=$PROOF_GUARD_ROOT/guard
crate=$PROOF_GUARD_ROOT/crates/demo
mkdir -p "$PROOF_GUARD_CONFIG" "$crate/src"
: > "$PROOF_GUARD_CONFIG/allow.txt"
# A newer rustc's lint, which Kani's own compiler does not know, must not hide the harnesses.
printf '[package]\nname = "demo"\nversion = "0.1.0"\nedition = "2021"\n[workspace]\n[lints.rust]\nunknown_lints = "deny"\nnewer_than_kani = "deny"\n' > "$crate/Cargo.toml"
harness() { printf '#[kani::proof]\nfn %s() { let n: u8 = kani::any(); assert!(crate::half(n) <= n); }\n' "$1"; }
cases=0
kind=kani
# expect pass|fail TEXT NAME: the audit of crates/demo ends so and says TEXT. The manifest lists the files in $listed.
expect() {
  local out status=pass path
  for path in $listed; do echo "crates/demo/src/$path | $kind | crates/demo/Cargo.toml | kani"; done > "$PROOF_GUARD_CONFIG/manifest.txt"
  out=$(bash "$here/../proof-guard.sh" --audit kani 2>&1) || status=fail
  if [ "$status" != "$1" ] || ! grep -qF -- "$2" <<< "$out"; then printf 'kani.test: %s: expected %s with "%s", got %s:\n%s\n' "$3" "$1" "$2" "$status" "$out"; exit 1; fi
  cases=$((cases + 1))
}
printf 'pub fn half(n: u8) -> u8 { n / 2 }\n#[cfg(kani)]\nmod proofs;\n' > "$crate/src/lib.rs"
harness half_is_smaller > "$crate/src/proofs.rs"
listed=proofs.rs
expect pass 'crates/demo/src/proofs.rs holds Kani harnesses' 'a file Kani finds harnesses in'
listed='proofs.rs lib.rs'
expect fail 'crates/demo/src/lib.rs holds no Kani harness' 'shipped code listed as if it held a proof'
listed=proofs.rs
sed 's/^#\[kani::proof\]/\/\/ &/' "$crate/src/proofs.rs" > "$crate/src/commented.rs"
mv "$crate/src/commented.rs" "$crate/src/proofs.rs"
expect fail 'crates/demo/src/proofs.rs holds no Kani harness' 'a harness that was commented out'
harness half_is_smaller > "$crate/src/proofs.rs"
harness unlisted > "$crate/src/more.rs"
printf '#[cfg(kani)]\nmod more;\n' >> "$crate/src/lib.rs"
expect fail "crates/demo/src/more.rs holds Kani harnesses and has no 'kani' line" 'a harness file the manifest leaves out'
listed='proofs.rs more.rs'
expect pass 'crates/demo/src/more.rs holds Kani harnesses' 'the same file, listed'
kind=unfinished
expect pass 'crates/demo/src/more.rs holds Kani harnesses' 'harnesses Kani has not finished'
listed='proofs.rs more.rs lib.rs'
expect fail 'crates/demo/src/lib.rs holds no Kani harness' 'an unfinished proof with nothing to finish'
listed='proofs.rs more.rs'
printf 'mod missing;\n' >> "$crate/src/lib.rs"
expect fail 'Kani could not list the harnesses of crates/demo/Cargo.toml' 'a crate that does not compile'
echo "kani.test: $cases cases, each one held"
