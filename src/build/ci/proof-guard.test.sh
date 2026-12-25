#!/usr/bin/env bash
# [PROOF-GUARD] The guard fires. Each case builds a small clean repository, plants one fake in it and expects
# proof-guard.sh to fail with the words that name the fake; the clean repository itself must pass. The fakes that only Lean
# can see are planted in proof-guard/audit.test.sh.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
repo=$work/repo
cases=0
failed=0

put() { mkdir -p "$(dirname "$repo/$1")"; cat > "$repo/$1"; }
clean() {
  mkdir -p "$repo"
  git -C "$repo" init -q
  put src/Math.lean <<'EOF'
def double (n : Nat) : Nat := n + n
EOF
  put src/app.osp <<'EOF'
import Math
EOF
  put proofs/MathProofs.lean <<'EOF'
import Math
theorem double_even (n : Nat) : double n % 2 = 0 := by unfold double; omega
EOF
  put proofs/Model.lean <<'EOF'
def next (busy : Bool) : Bool := !busy
theorem next_twice (busy : Bool) : next (next busy) = busy := by cases busy <;> rfl
def printTables : IO Unit := IO.println s!"{next true} {next false}"
EOF
  put docs/model-table.json <<'EOF'
[{"busy": true, "next": false}, {"busy": false, "next": true}]
EOF
  put tests/model_replay.rs <<'EOF'
const TABLE: &str = include_str!("../docs/model-table.json");
EOF
  put proofs/Bytes.lean <<'EOF'
import AppIR
theorem digit (byte : Fin 256) : AppIR.isDigit byte = (48 ≤ byte.val && byte.val ≤ 57) := by revert byte; decide
EOF
  put scripts/prove-bytes.sh <<'EOF'
emit-ir src/app.osp > target/AppIR.lean && lean -o target/Bytes.olean proofs/Bytes.lean
scripts/proof-guard.sh --audit scripts/prove-bytes.sh AppIR
EOF
  put guard/Audit.lean <<'EOF'
def main : IO Unit := pure ()
EOF
  put crates/core/Cargo.toml <<'EOF'
[package]
name = "core"
EOF
  put crates/core/src/proofs.rs <<'EOF'
#[kani::proof]
fn add_never_overflows() {}
EOF
  put tests/fixtures/sample.lean <<'EOF'
theorem unfinished : 1 = 2 := by sorry
EOF
  put tests/fixture_test.sh <<'EOF'
check tests/fixtures/sample.lean
EOF
  put Makefile <<'EOF'
proofs:
	lean proofs/MathProofs.lean && lean --run proofs/Model.lean | diff - docs/model-table.json
	scripts/proof-guard.sh --audit proofs
kani:
	cargo kani
	scripts/proof-guard.sh --audit kani
EOF
  put .github/workflows/ci.yml <<'EOF'
jobs:
  proofs:
    steps:
      - run: make proofs
      - run: scripts/prove-bytes.sh
      - run: make kani
EOF
  put README.md <<'EOF'
`double` is proved even in `MathProofs.lean`.
Nothing else here is formally verified.
EOF
  put guard/manifest.txt <<'EOF'
# path | kind | evidence | runner
src/Math.lean | source | src/app.osp |
proofs/MathProofs.lean | proves-source | src/Math.lean | make proofs
proofs/Model.lean | replays | docs/model-table.json;tests/model_replay.rs | proofs
proofs/Bytes.lean | proves-ir | scripts/prove-bytes.sh | scripts/prove-bytes.sh
guard/Audit.lean | tool | the auditor | make proofs
crates/core/src/proofs.rs | kani | crates/core/Cargo.toml | make kani
tests/fixtures/sample.lean | fixture | tests/fixture_test.sh |
EOF
  put guard/allow.txt <<'EOF'
# path | phrase | reason
README.md | Nothing else here is formally verified | says the opposite of a claim
EOF
}
clean
git -C "$repo" add -A
git -C "$repo" -c user.name=test -c user.email=test@example.invalid commit -qm clean
fresh() { git -C "$repo" reset -q --hard; git -C "$repo" clean -qfdx; }
run() { PROOF_GUARD_ROOT=$repo PROOF_GUARD_CONFIG=$repo/guard PROOF_GUARD_TODAY=2026-12-25 bash "$here/proof-guard.sh" "$@" > "$work/out" 2>&1; }
bad() { failed=$((failed + 1)); echo "FAIL: $1"; sed 's/^/    /' "$work/out"; }
# passes NAME [WORDS]: the guard succeeds, and prints WORDS when given.
passes() {
  cases=$((cases + 1))
  if ! run; then bad "$1: the guard failed on a repository with nothing wrong"; elif [ -n "${2:-}" ] && ! grep -qF -- "$2" "$work/out"; then bad "$1: the guard did not print '$2'"; fi
}
# fails NAME WORDS: the guard fails and its report holds WORDS.
fails() {
  cases=$((cases + 1))
  if run; then bad "$1: the guard passed"; elif ! grep -qF -- "$2" "$work/out"; then bad "$1: the guard failed without saying '$2'"; fi
}
edit() { sed "$2" "$repo/$1" > "$work/edit" && cat "$work/edit" > "$repo/$1"; }
line() { echo "$2" >> "$repo/$1"; }

passes "a repository whose every proof is tied" "4 proofs tied to shipped code, 6 proof files, 2 claim lines checked"

# Proof files
put proofs/Lookalike.lean <<'EOF'
def double (n : Nat) : Nat := n + n
theorem double_even (n : Nat) : double n % 2 = 0 := by unfold double; omega
EOF
fails "a new Lean file about a hand-written copy" "proofs/Lookalike.lean is a proof file with no line in guard/manifest.txt"

fresh; put specs/Queue.smt2 <<'EOF'
(assert (= 1 1))
(check-sat)
EOF
fails "a new SMT file that asserts a tautology" "specs/Queue.smt2 is a proof file with no line"

line guard/manifest.txt 'specs/Queue.smt2 | proves-ir | scripts/prove-bytes.sh | scripts/prove-bytes.sh'
fails "an SMT file listed as a proof" "specs/Queue.smt2: 'proves-ir' is for Lean files"

fresh; edit guard/manifest.txt 's#proves-source | src/Math.lean#proves-source | proofs/Model.lean#'
fails "a proof whose subject is not shipped source" "'proofs/Model.lean' is not a 'source' line"

fresh; echo '// nothing' > "$repo/src/app.osp"
fails "a source file nothing ships" "'src/app.osp' never uses this file"

fresh; edit scripts/prove-bytes.sh 's/Bytes/Other/g'
fails "an IR proof its script never checks" "must exist and name Bytes.lean"

fresh; echo 'const TABLE: &str = "[]";' > "$repo/tests/model_replay.rs"
fails "a model no test replays on the shipped code" "tests/model_replay.rs never reads docs/model-table.json"

fresh; edit Makefile 's# | diff - docs/model-table.json##'
fails "a table nothing regenerates from the model" "regenerates docs/model-table.json"

fresh; edit guard/manifest.txt 's#docs/model-table.json;tests/model_replay.rs#tests/model_replay.rs#'
fails "a model with a test and no table" "evidence must be 'table;test'"

fresh; edit .github/workflows/ci.yml '/make proofs/d'
fails "a proof CI never runs" "proofs/MathProofs.lean: CI never questions it: no workflow names its runner 'make proofs'"

fresh; edit Makefile 's/^proofs:/checks:/'
fails "a runner that is no make target" "its runner 'make proofs' is no make target"

fresh; edit Makefile '/--audit proofs/d'
fails "a make recipe that compiles proofs and never audits them" "no make recipe runs 'proof-guard.sh --audit proofs'"

fresh; edit scripts/prove-bytes.sh '/--audit/d'
fails "a script that compiles proofs and never audits them" "its runner 'scripts/prove-bytes.sh' never calls proof-guard.sh --audit"

fresh; edit guard/manifest.txt 's#scripts/prove-bytes.sh$#scripts/gone.sh#'
fails "a runner script that does not exist" "its runner 'scripts/gone.sh' is no file"

fresh; edit guard/manifest.txt 's#| make kani#|#'
fails "a Kani file with no runner" "crates/core/src/proofs.rs: CI never questions it: it names no runner"

fresh; edit guard/manifest.txt 's#kani | crates/core/Cargo.toml#kani | crates/other/Cargo.toml#'
fails "a Kani harness outside the shipped crate" "crates/core/src/proofs.rs is not inside the crate of crates/other/Cargo.toml"

fresh; edit guard/manifest.txt '/Audit.lean/d'; rm "$repo/guard/Audit.lean"
fails "Lean proofs with no auditor beside the guard" "guard/Audit.lean is missing"

fresh; rm "$repo/tests/fixture_test.sh"
fails "a fixture no test names" "'tests/fixture_test.sh' must exist and name this fixture"

fresh; line guard/manifest.txt 'proofs/Gone.lean | tool | deleted long ago | make proofs'
fails "a manifest line for a file that is gone" "names proofs/Gone.lean, which is not a tracked file"

fresh; line guard/manifest.txt 'guard/Audit.lean | tool | twice | make proofs'
fails "a file listed twice" "lists a file twice: guard/Audit.lean"

fresh; edit guard/manifest.txt 's#proofs/Model.lean | replays#proofs/Model.lean | model#'
fails "an invented kind" "proofs/Model.lean: unknown kind 'model'"

fresh; cases=$((cases + 1))
if run --audit nothing; then bad "an audit of a runner with no proofs: the guard passed"; elif ! grep -qF "has the runner nothing" "$work/out"; then bad "an audit of a runner with no proofs: no reason given"; fi

# Claims
fresh; line README.md 'The parser is formally verified.'
fails "a document that claims a proof nobody wrote" "README.md:3:The parser is formally verified. <- claims a proof and names no tied proof file"

fresh; edit guard/manifest.txt 's#proofs.rs | kani#proofs.rs | unfinished#'; line README.md 'Adding never overflows, proved in crates/core/src/proofs.rs.'
fails "a claim that rests on a harness Kani has not finished" "README.md:3:Adding never overflows"

fresh; put site/index.html <<'EOF'
<p>Every route is PROVED correct by Lean.</p>
EOF
fails "a site page that claims a proof" "site/index.html:1:"

fresh; line README.md 'The ledger is machine-checked in Ledger.lean.'
fails "a claim that cites a proof file the manifest does not tie" "README.md:3:"

fresh; line README.md 'The auditor is machine-checked in Audit.lean.'
fails "a claim that cites a tool" "README.md:3:"

fresh; line README.md 'Lean proves that the queue never drops a message.'
fails "a claim in the name of a prover" "README.md:3:Lean proves"

fresh; line README.md 'The model proves the parser total, checked by Z3.'
fails "a claim with the prover named after it" "README.md:3:The model proves"

for claim in 'The index is verified by Kani.' 'Kani verifies the index.' 'The index is Kani-verified.'; do
  fresh; line README.md "$claim"
  fails "a claim that a prover verified something: $claim" "README.md:3:$claim"
done

fresh; line README.md 'A running frame proves the backend draws.'; line README.md 'The kernel verifies each signature.'; line README.md 'Set verify.lean to the path of Lean (VERIFY-LEAN).'
passes "an everyday use of the words"

fresh; line README.md 'Halving is the inverse of doubling: the theorem is in MathProofs.lean.'
passes "a claim that names its tied proof file"

fresh; line README.md 'Adding never overflows, proved in crates/core/src/proofs.rs.'
passes "a claim that names a file of harnesses Kani finished"

# Two files share a name, and Kani has finished the harnesses of only one of them.
twins() {
  fresh; put crates/core/src/index/proofs.rs <<< '#[kani::proof] fn index_is_sound() {}'
  line guard/manifest.txt 'crates/core/src/index/proofs.rs | unfinished | crates/core/Cargo.toml | kani'
}
twins; line README.md "The index is formally verified: \`crates/core/src/index/proofs.rs\`."
fails "a claim that cites an unfinished file with a finished one's name" "names crates/core/src/index/proofs.rs, which proves nothing"
twins; line README.md 'The index is formally verified in index/proofs.rs.'
fails "the same claim with the end of the path" "names crates/core/src/index/proofs.rs, which proves nothing"
twins; line README.md 'The index is formally verified in proofs.rs.'
fails "a claim that cites a name two files share" "names proofs.rs, which is not the path of one file"
twins; line README.md 'Adding is proved in crates/core/src/proofs.rs, and so is the index in index/proofs.rs.'
fails "a claim that cites an unfinished file beside a finished one" "names crates/core/src/index/proofs.rs, which proves nothing"
twins; line README.md 'The index is formally verified in proofs.rs, like MathProofs.lean.'
fails "a shared name beside a tied file" "names proofs.rs, which is not the path of one file"
twins; line README.md 'Adding never overflows, proved in [the harnesses](../crates/core/src/proofs.rs#L2).'
passes "a claim that links to the finished file of the two"
twins; line README.md 'Adding never overflows, proved in https://github.com/nimblesite/core/blob/main/crates/core/src/proofs.rs.'
passes "a claim that links to its page on the host"

fresh; line README.md 'The parser is formally verified in crates/parser/src/proofs.rs.'
fails "a claim that cites a file that does not exist" "README.md:3:The parser"
fresh; line README.md 'Halving is proved in NotMathProofs.lean.'
fails "a claim that cites a longer name than the tied file's" "README.md:3:Halving"

# The list of explained lines cannot switch the check off.
fresh; line README.md 'The approach is proven in production.'; line guard/allow.txt 'README.md | proven in production | about experience, not a proof'
passes "a sentence the allow list explains"

# An explanation covers its own words, once: not the rest of its line, nor the next line that uses them.
manual='see the [formal verification](https://example.invalid/) guide'
fresh; line README.md "For proofs $manual."; line guard/allow.txt "README.md | $manual | a link"
passes "a link the allow list explains"
fresh; line README.md "For proofs $manual, and the registry server is formally verified."; line guard/allow.txt "README.md | $manual | a link"
fails "a claim added to an explained line" "README.md:3:For proofs"
fresh; line README.md "Every endpoint is proven safe, $manual."; line guard/allow.txt "README.md | $manual | a link"
fails "a claim in front of explained words" "README.md:3:Every endpoint"
fresh; line README.md "For proofs $manual; for every endpoint too, $manual."; line guard/allow.txt "README.md | $manual | a link"
fails "explained words used twice on a line" "README.md:3:For proofs"
fresh; line README.md "For proofs $manual."; line README.md "For the safety of every endpoint $manual."; line guard/allow.txt "README.md | $manual | a link"
fails "a second line with explained words" "this phrase explains 2 lines, not one"

fresh; line README.md 'The parser is formally verified.'; line guard/allow.txt '* | * | anything'
fails "an allow line for every file and every phrase" "a pattern would explain lines nobody has read"
grep -qF "README.md:3:The parser" "$work/out" || bad "an allow line for every file still hid the claim"

fresh; line README.md 'The parser is formally verified.'; line guard/allow.txt 'README.md | * | anything'
fails "an allow line for every phrase in a file" "the phrase must be at least 12 characters"
grep -qF "README.md:3:The parser" "$work/out" || bad "an allow line for every phrase still hid the claim"

fresh; line README.md 'The parser is formally verified.'; line guard/allow.txt 'docs/*.md | formally verified | a feature'
fails "an allow line for a folder" "a pattern would explain lines nobody has read"

fresh; for part in parser lexer linter printer; do line README.md "The $part is formally verified."; done; line guard/allow.txt 'README.md | is formally verified | a feature'
fails "an allow line whose phrase covers many lines" "this phrase explains 5 lines, not one"

fresh; put docs/provers.md <<'EOF'
The editor shows each theorem.
It lists every theorem that failed.
EOF
line guard/allow.txt 'docs/provers.md | 2 lines | describes the theorem list in the editor'
passes "a document about provers, with its lines counted"

line docs/provers.md 'The editor itself is formally verified.'
fails "a claim added to a document whose lines are counted" "docs/provers.md has 3 such lines, not 2"

fresh; line guard/allow.txt 'docs/old.md | formally verified | left over from a deleted page'
fails "an allow line that matches nothing" "this line matches nothing, remove it"

fresh; line README.md 'The approach is proven in production.'; line guard/allow.txt 'README.md | proven in production |'
fails "an allow line with no reason" "this line gives no reason"

# Condemned files
condemn() { fresh; put proofs/Old.lean <<< 'theorem about_a_copy (n : Nat) : n + 0 = n := rfl'; line guard/manifest.txt "proofs/Old.lean | condemned | waiting for the owner to approve the deletion | $1"; }
condemn 2027-01-08
passes "a condemned file before its deadline" "1 condemned files prove nothing about shipped code"

line README.md 'The queue is proved safe in Old.lean.'
fails "a document that cites a condemned file as a proof" "README.md:3:"

condemn 2026-12-24
fails "a condemned file past its deadline" "proofs/Old.lean was condemned until 2026-12-24 and is still here: delete it"

condemn soon
fails "a condemned file with no deadline" "names its deadline as YYYY-MM-DD"

echo "proof-guard.test: $cases cases, $failed failed"
[ "$failed" -eq 0 ]
