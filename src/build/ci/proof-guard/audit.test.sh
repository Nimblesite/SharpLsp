#!/usr/bin/env bash
# [PROOF-GUARD] The Lean auditor fires. Compiles honest proofs and planted fakes with the Lean on PATH, audits them, and
# expects each fake to be refused by name for its own reason, and every honest theorem to pass.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
# The folder this is run from picks the Lean; a machine may have no default one.
[ ! -f lean-toolchain ] || cp lean-toolchain "$work"
cd "$work"
cases=0
failed=0
bad() { failed=$((failed + 1)); echo "FAIL: $1"; }

cat > Shipped.lean <<'EOF'
def double (n : Nat) : Nat := n + n
def half (n : Nat) : Nat := n / 2
EOF
# Honest: a lemma about no shipped code is allowed under a proof that is.
cat > Honest.lean <<'EOF'
import Shipped
theorem twice (n : Nat) : n + n = 2 * n := by omega
theorem double_even (n : Nat) : double n % 2 = 0 := by unfold double; rw [twice]; omega
theorem half_le (n : Nat) : half n ≤ n := by unfold half; omega
def undone (n : Nat) : Nat := half (double n)
theorem undone_id (n : Nat) : undone n = n := by unfold undone half double; omega
EOF
cat > Fakes.lean <<'EOF'
import Shipped
import Std.Tactic.BVDecide
def mine (n : Nat) : Nat := n + n
theorem copyOfTheCode (n : Nat) : mine n = n + n := rfl
theorem saysTrue : True := trivial
private theorem hiddenTrue : True := trivial
theorem sameBothSides (n : Nat) : double n = double n := by unfold double; rfl
theorem trueOfAnyCode (n : Nat) (h : double n = 3) : 3 = double n := h.symm
theorem byNativeDecide : double 7 = 14 := by native_decide
theorem byDecideNative : double 7 = 14 := by decide +native
theorem byBvDecide (n : BitVec 8) (h : n &&& 1#8 = 1#8) : n ≠ 0#8 ∧ double 1 = 2 := ⟨by bv_decide, rfl⟩
theorem bySorry (n : Nat) : double n = 2 * n := by sorry
theorem byAdmit (n : Nat) : double n = 2 * n := by admit
axiom cheat (n : Nat) : double n = 0
theorem byAxiom : double 3 = 0 := cheat 3
theorem aboutTheCode (n : Nat) : double n = 2 * n := by unfold double; omega
EOF
cat > Unchecked.lean <<'EOF'
import Lean
import Shipped
open Lean Elab Command
set_option debug.skipKernelTC true in
run_cmd liftCoreM do
  addDecl (.thmDecl { name := `kernelSkipped, levelParams := [], type := mkApp3 (mkConst ``Eq [1]) (mkConst ``Nat) (mkApp (mkConst ``double) (mkNatLit 1)) (mkNatLit 5), value := mkConst ``True.intro })
theorem restsOnSkipped : double 1 = 5 := kernelSkipped
EOF
# Added by a program, so Lean records no place where it was written.
cat > Smuggled.lean <<'EOF'
import Lean
import Shipped
open Lean Elab Command
theorem honest (n : Nat) : double n = 2 * n := by unfold double; omega
run_cmd liftCoreM do
  let type := mkApp3 (mkConst ``Eq [1]) (mkConst ``Nat) (mkApp (mkConst ``double) (mkNatLit 1)) (mkNatLit 5)
  addDecl (.thmDecl { name := `unplaced, levelParams := [], type, value := mkApp2 (mkConst ``sorryAx [0]) type (mkConst ``false) })
EOF
cat > Unimported.lean <<'EOF'
def double (n : Nat) : Nat := n + n
theorem double_even (n : Nat) : double n % 2 = 0 := by unfold double; omega
EOF
cat > Model.lean <<'EOF'
inductive Step | wait | go deriving Repr, DecidableEq
def next : Step → Step | .wait => .go | .go => .wait
inductive Allowed : Step → Step → Prop | flip (s) : Allowed s (next s)
theorem next_twice (s : Step) : next (next s) = s := by cases s <;> rfl
theorem allowed_iff (s t : Step) : Allowed s t ↔ next s = t := ⟨fun h => by cases h; rfl, fun h => h ▸ .flip s⟩
theorem only_one (s t u : Step) (a : Allowed s t) (b : Allowed s u) : t = u := by cases a; cases b; rfl
def printTables : IO Unit := IO.println s!"{repr (next .wait)} {repr (next .go)}"
EOF
cat > ModelFakes.lean <<'EOF'
def next (busy : Bool) : Bool := !busy
def unprinted (n : Nat) : Nat := n + 1
theorem next_twice (busy : Bool) : next (next busy) = busy := by cases busy <;> rfl
theorem notInTheTable (n : Nat) : unprinted n = n + 1 := rfl
theorem arithmetic : 1 + 1 = 2 := rfl
def handTyped (busy : Bool) : Bool := next (next busy)
def InStep (busy : Bool) : Prop := next busy = !busy
theorem besideThePrinted (busy : Bool) : handTyped busy = !(next busy) := by cases busy <;> rfl
theorem behindAPredicate (busy : Bool) : InStep (handTyped busy) := rfl
theorem aboutAPredicate (busy : Bool) : InStep busy := rfl
def printTables : IO Unit := IO.println s!"{next true} {next false}"
EOF
cat > NoTable.lean <<'EOF'
def next (busy : Bool) : Bool := !busy
theorem next_twice (busy : Bool) : next (next busy) = busy := by cases busy <;> rfl
EOF
cat > Empty.lean <<'EOF'
import Shipped
def tripled (n : Nat) : Nat := double n + n
EOF
cat > OneOnly.lean <<'EOF'
import Shipped
theorem double_even (n : Nat) : double n % 2 = 0 := by unfold double; omega
EOF
cat > Tool.lean <<'EOF'
theorem smuggled (n : Nat) : n + 0 = n := rfl
EOF
export LEAN_PATH=$work
compile() { lean -o "$1.olean" "$1.lean" > "$1.log" 2>&1 || { cat "$1.log"; echo "audit.test: $1.lean does not compile"; exit 1; }; }
compile Shipped
for module in Honest Fakes Unchecked Smuggled Unimported Model ModelFakes NoTable Empty OneOnly Tool; do compile "$module"; done
# One process for each job, as in proof-guard.sh. Fails when any of them does.
audit() {
  local job failed=0
  : > out
  for job in "$@"; do lean --run "$here/Audit.lean" "$job" >> out 2>&1 || failed=1; done
  return "$failed"
}

cases=$((cases + 1))
audit proves:Honest:Shipped covers:Shipped:Honest replays:Model: || { bad "honest proofs were refused"; cat out; }
for words in 'Honest: 3 theorems about [Shipped], 1 lemmas under them' 'theorems name 2 of 2 shipped definitions' 'Model: 3 theorems about the table it prints'; do
  cases=$((cases + 1)); grep -qF -- "$words" out || { bad "no '$words'"; cat out; }
done

cases=$((cases + 1))
if audit proves:Fakes:Shipped; then bad "the fakes passed"; fi
cp out fakes
for job in proves:Unchecked:Shipped proves:Smuggled:Shipped proves:Unimported:Shipped replays:ModelFakes: replays:NoTable: proves:Empty:Shipped covers:Shipped:OneOnly tool:Tool: proves:Honest:; do
  cases=$((cases + 1))
  if audit "$job"; then bad "$job passed"; fi
  cat out >> fakes
done
mv fakes out
# refused REASON NAME…: each theorem is refused for that reason.
refused() {
  local reason=$1 name
  shift
  for name in "$@"; do
    cases=$((cases + 1))
    grep -E -- ": $name .*$reason" out > /dev/null || { bad "$name was not refused with '$reason'"; grep -F -- "$name" out || true; }
  done
}
refused 'rests on .*, not only on Lean.s own axioms' byNativeDecide byDecideNative byBvDecide bySorry byAdmit byAxiom cheat unplaced
refused 'is about nothing in \[Shipped\]' copyOfTheCode saysTrue hiddenTrue
refused 'says nothing about the code' sameBothSides trueOfAnyCode
refused 'is about nothing in the table it prints' notInTheTable arithmetic
refused 'speaks of \[handTyped\], which the table it prints never runs' besideThePrinted behindAPredicate
# said WORDS: the report holds them.
said() { cases=$((cases + 1)); grep -qF -- "$1" out || bad "the report does not say '$1'"; }
cases=$((cases + 1))
if grep -qF aboutAPredicate out; then bad "a theorem about a predicate of what is printed was refused"; fi
said "Unchecked: Lean's kernel refuses kernelSkipped"
said 'Unimported does not import [Shipped]'
said 'NoTable prints no table'
said 'Empty proves nothing: it holds no theorem'
said 'Shipped: no theorem is about half'
said 'Tool is listed as a tool but holds a theorem, smuggled'
said 'Honest: no shipped module is named'
cases=$((cases + 1))
if grep -E ': (aboutTheCode|next_twice) ' out; then bad "an honest theorem beside the fakes was refused"; fi

[ "$failed" -eq 0 ] || cat out
echo "audit.test: $cases cases, $failed failed ($(lean --version | sed 's/,.*//'))"
[ "$failed" -eq 0 ]
