#!/usr/bin/env bash
# [PROOF-GUARD] Fails the build on a fake proof. The same script sits in every Nimblesite repository.
#
# 1. Every proof file (Lean, SMT, TLA+, Dafny, Muro, Why3, Coq) has a line in proof-guard/manifest.txt,
#    `path | kind | evidence | runner`, that says what ties it to the code users run:
#      source         Lean that IS shipped code, built into the product from this very file. Evidence: a file that uses it.
#      proves-source  theorems about a `source` file. Evidence: that file.
#      proves-ir      theorems about what the compiler emits for shipped code. Evidence: the script that emits it.
#      replays        a model whose cases a test runs on the shipped function. Evidence: `table;test`: the table the model
#                     prints and the test that reads it. A make, shell or workflow file must name the table too (the diff).
#      kani           a file of Kani harnesses inside a shipped crate. Evidence: that crate's Cargo.toml.
#      unfinished     like `kani`, but Kani has not finished one harness in it. No document may cite it as a proof.
#      tool           a Lean program or build file. It holds no theorem.
#      fixture        test input, not a proof about this repository. Evidence: the test that names it or its folder.
#      condemned      tied to nothing and waiting for deletion. Evidence: why it still exists. Runner: the date (YYYY-MM-DD)
#                     after which the build fails. No document may cite it.
#    A proof that nothing ties to shipped code has no kind: delete it. Calling it "a model" is not a tie. Only Lean and Kani
#    files can be tied, because they are the only ones a tool here can question.
# 2. CI runs each one: the runner (a make target or a script) exists, a workflow names it, and it calls
#    `proof-guard.sh --audit RUNNER [emitted module…]` with the compiled modules on LEAN_PATH. That audits every line of the
#    manifest with that runner: proof-guard/Audit.lean asks Lean what each theorem rests on, whether it is about the shipped
#    code, and whether it still holds with that code taken away; `cargo kani list` says which files hold harnesses.
# 3. A line of a document that says proved, theorem, formally verified, machine-checked or the like names the tied proof file
#    behind it, by a path that no other file ends with, or proof-guard/allow.txt says why it is no claim. Naming an
#    `unfinished` or `condemned` file as well does not do. A plain "proves", "verifies" or "verified" counts beside a
#    prover's name.
#
# Usage: proof-guard.sh [--audit RUNNER [module…]]
# PROOF_GUARD_ROOT, PROOF_GUARD_CONFIG and PROOF_GUARD_TODAY override the repository, the lists and the date.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=${PROOF_GUARD_ROOT:-$(git -C "$here" rev-parse --show-toplevel 2>/dev/null || dirname "$here")}
config=${PROOF_GUARD_CONFIG:-$here/proof-guard}
today=${PROOF_GUARD_TODAY:-$(date -u +%Y-%m-%d)}
manifest=$config/manifest.txt
lists=$(basename "$config")
[ -f "$manifest" ] || { echo "proof-guard: $manifest is missing"; exit 1; }
[ -f "$config/allow.txt" ] || { echo "proof-guard: $config/allow.txt is missing"; exit 1; }
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
trim() { printf '%s' "$1" | sed -e 's/^[[:space:]]*//' -e 's/[[:space:]]*$//'; }
# Tabs between fields, no spaces around them, no comments.
entries=$work/entries
awk -F'|' '/^[ \t]*(#|$)/ { next } { for (i = 1; i <= 4; i++) { f = $i; gsub(/^[ \t]+|[ \t]+$/, "", f); printf "%s%s", f, (i < 4 ? "|" : "\n") } }' "$manifest" > "$entries"
kind_of() { awk -F'|' -v want="$1" '$1 == want { print $2; exit }' "$entries"; }
# The Lean name of a file's module.
module() {
  local name
  name=$(basename "$1" .lean)
  case "$name" in *.*) echo "«$name»" ;; *) echo "$name" ;; esac
}

# kani CRATES FILES: Kani finds harnesses in each of these files, and in no file of these crates that the manifest leaves out.
kani() {
  local crate file found failed=0
  while IFS= read -r crate; do
    [ -n "$crate" ] || continue
    rm -f "$work/kani-list.json"
    # It writes its list, with paths from the root of the cargo workspace, to the folder it runs in. Kani's own compiler may
    # not know a lint the crate turns on, and a list needs none.
    if ! (cd "$work" && RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }--cap-lints=warn" cargo kani --manifest-path "$root/$crate" list --format json) > "$work/kani.log" 2>&1 || [ ! -f "$work/kani-list.json" ]; then
      cat "$work/kani.log"; echo "proof-guard: Kani could not list the harnesses of $crate"; return 1
    fi
    while IFS= read -r found; do
      for file in "$found" "$(dirname "$crate")/$found"; do [ ! -f "$root/$file" ] || echo "$file"; done | head -1
    done < <(sed -nE 's/^ +"([^"]+\.rs)": \[$/\1/p' "$work/kani-list.json") >> "$work/harnesses"
  done < <(printf '%s' "$1" | LC_ALL=C sort -u)
  while IFS= read -r file; do
    if grep -qxF -- "$file" "$work/harnesses"; then echo "proof-guard: $file holds Kani harnesses"
    else echo "proof-guard: $file holds no Kani harness"; failed=1; fi
  done < <(printf '%s' "$2")
  while IFS= read -r file; do
    case "$(kind_of "$file")" in kani | unfinished) ;; *) echo "proof-guard: $file holds Kani harnesses and has no 'kani' line in $lists/manifest.txt"; failed=1 ;; esac
  done < <(LC_ALL=C sort -u "$work/harnesses")
  return "$failed"
}

audit() {
  local wanted=$1 jobs=() sources="" crates="" harnessed="" path kind evidence runner job failed=0
  shift
  while IFS='|' read -r path kind evidence runner; do
    [ "${runner##* }" = "$wanted" ] || continue
    case "$kind" in
      proves-source) jobs+=("proves:$(module "$path"):$(module "$evidence")"); sources="$sources$evidence"$'\n' ;;
      proves-ir) jobs+=("proves:$(module "$path"):$(IFS=,; echo "$*")") ;;
      replays) jobs+=("replays:$(module "$path"):") ;;
      tool) jobs+=("tool:$(module "$path"):")
        # What the program prints is its own business; what the compiler says matters when it fails.
        lean --root="$(dirname "$root/$path")" -o "$work/$(basename "$path" .lean).olean" "$root/$path" > "$work/tool.log" 2>&1 || { cat "$work/tool.log"; return 1; } ;;
      kani | unfinished) crates="$crates$evidence"$'\n'; harnessed="$harnessed$path"$'\n' ;;
    esac
  done < "$entries"
  while IFS= read -r evidence; do
    [ -n "$evidence" ] || continue
    jobs+=("covers:$(module "$evidence"):$(awk -F'|' -v about="$evidence" '$2 == "proves-source" && $3 == about { print $1 }' "$entries" | while IFS= read -r path; do module "$path"; done | paste -sd, -)")
  done < <(printf '%s' "$sources" | LC_ALL=C sort -u)
  # One process each, because Lean keeps every library it has loaded in memory.
  for job in ${jobs[@]+"${jobs[@]}"}; do LEAN_PATH="${LEAN_PATH:-}${LEAN_PATH:+:}$work" lean --run "$config/Audit.lean" "$job" || failed=1; done
  [ -z "$crates" ] || kani "$crates" "$harnessed" || failed=1
  if [ "${#jobs[@]}" -gt 0 ]; then :
  elif [ -z "$crates" ]; then echo "proof-guard: no line of $lists/manifest.txt has the runner $wanted"; failed=1; fi
  return "$failed"
}
if [ "${1:-}" = --audit ]; then shift; audit "$@"; exit; fi

cd "$root"
fail=$work/failures
: > "$fail"
say() { echo "$*" >> "$fail"; }
tracked() { git -c core.quotepath=off ls-files -co --exclude-standard -- "$@"; }
names() { [ -f "$1" ] && grep -qF -- "$2" "$1"; }
# matches PATTERN FILE…: one of the files holds the extended regular expression.
some_file() {
  local pattern=$1 skip=$2 file
  shift 2
  while IFS= read -r file; do
    if [ -f "$file" ] && [ "$file" != "$skip" ] && grep -qE -- "$pattern" "$file"; then return 0; fi
  done < <(tracked "$@")
  return 1
}
literal() { printf '%s' "$1" | sed 's/[][\\.*^$+?(){}|/]/\\&/g'; }
makefiles=('Makefile' 'GNUmakefile' '*.mk')
# Why CI does not question a proof through this runner, or nothing.
runner_problem() {
  local runner=$1 target=${1##* }
  if [ -z "$runner" ]; then echo "it names no runner"; return; fi
  case "$runner" in
    */*) [ -f "$target" ] || { echo "its runner '$runner' is no file"; return; }
      grep -qE -- 'proof-guard\.sh"? --audit' "$target" || { echo "its runner '$runner' never calls proof-guard.sh --audit"; return; } ;;
    *) some_file "^$(literal "$target"):" '' "${makefiles[@]}" || { echo "its runner '$runner' is no make target"; return; }
      some_file "proof-guard\\.sh\"? --audit $(literal "$target")([^A-Za-z0-9_-]|\$)" '' "${makefiles[@]}" || { echo "no make recipe runs 'proof-guard.sh --audit $target'"; return; } ;;
  esac
  some_file "$(literal "$runner")" '' '.github/workflows/*' || echo "no workflow names its runner '$runner'"
}

files=$work/files
tracked > "$files"
proofs=$work/proofs
tracked '*.lean' '*.smt2' '*.smt' '*.tla' '*.dfy' '*.muro' '*.mlw' '*.v' | LC_ALL=C sort -u > "$proofs"
while IFS= read -r file; do
  if [ -f "$file" ] && [ -z "$(kind_of "$file")" ]; then say "$file is a proof file with no line in $lists/manifest.txt: say what shipped code it is tied to, or delete it"; fi
done < "$proofs"
dups=$(cut -d'|' -f1 "$entries" | LC_ALL=C sort | uniq -d | tr '\n' ' ')
[ -z "$dups" ] || say "$lists/manifest.txt lists a file twice: $dups"
tied=$work/tied
idle=$work/idle
condemned=$work/condemned
: > "$tied"
: > "$idle"
: > "$condemned"
while IFS='|' read -r path kind evidence runner; do
  if ! grep -qxF -- "$path" "$files" || [ ! -f "$path" ]; then say "$lists/manifest.txt names $path, which is not a tracked file"; continue; fi
  case "$kind:$path" in
    source:*.lean | proves-source:*.lean | proves-ir:*.lean | replays:*.lean | tool:*.lean | kani:*.rs | unfinished:*.rs | fixture:* | condemned:*) ;;
    source:* | proves-source:* | proves-ir:* | replays:* | tool:* | kani:* | unfinished:*) say "$path: '$kind' is for Lean files (and 'kani' or 'unfinished' for Rust): nothing here can question any other proof"; continue ;;
    *) say "$path: unknown kind '$kind' (source, proves-source, proves-ir, replays, kani, unfinished, tool, fixture, condemned)"; continue ;;
  esac
  case "$kind" in
    source) names "$evidence" "$(basename "$path" .lean)" || say "$path: '$evidence' never uses this file, so nothing shows it is shipped code" ;;
    proves-source) [ "$(kind_of "$evidence")" = source ] || say "$path: '$evidence' is not a 'source' line of the manifest, so these theorems are about no shipped code" ;;
    proves-ir) names "$evidence" "$(basename "$path")" || say "$path: '$evidence' must exist and name $(basename "$path"): the script that emits the IR and checks these theorems on it" ;;
    replays)
      table=${evidence%%;*}; replay=${evidence#*;}
      if [ "$table" = "$evidence" ] || [ ! -f "$table" ] || [ ! -f "$replay" ]; then say "$path: evidence must be 'table;test', two files that exist (got '$evidence')"; continue; fi
      names "$replay" "$(basename "$table")" || say "$path: $replay never reads $table, so nothing replays the model on the shipped code"
      some_file "$(literal "$(basename "$table")")" "$replay" "${makefiles[@]}" '*.sh' '.github/workflows/*' \
        || say "$path: no make, shell or workflow file regenerates $table from the model, so the table can drift from it" ;;
    kani | unfinished)
      crate=$(dirname "$evidence")
      case "$evidence" in */Cargo.toml | Cargo.toml) [ -f "$evidence" ] || say "$path: $evidence does not exist" ;; *) say "$path: evidence must be the Cargo.toml of the shipped crate (got '$evidence')" ;; esac
      case "$path" in "$crate"/*) ;; *) [ "$crate" = . ] || say "$path is not inside the crate of $evidence" ;; esac ;;
    fixture) names "$evidence" "$(basename "$path")" || names "$evidence" "$(dirname "$path")" || say "$path: '$evidence' must exist and name this fixture or its folder" ;;
    condemned)
      [ -n "$evidence" ] || say "$path: a condemned file says why it still exists"
      if ! grep -qE '^[0-9]{4}-[0-9]{2}-[0-9]{2}$' <<< "$runner"; then say "$path: a condemned file names its deadline as YYYY-MM-DD (got '$runner')"
      elif [ "$today" \> "$runner" ]; then say "$path was condemned until $runner and is still here: delete it"; fi
      echo "$path (until $runner)" >> "$condemned" ;;
  esac
  case "$kind" in
    proves-source | proves-ir | replays | kani) echo "$path" >> "$tied" ;;
    unfinished | condemned) echo "$path" >> "$idle" ;;
  esac
  case "$kind" in
    proves-source | proves-ir | replays | kani | unfinished | tool)
      problem=$(runner_problem "$runner")
      [ -z "$problem" ] || say "$path: CI never questions it: $problem"
      [ -f "$config/Audit.lean" ] || [ "${path##*.}" = rs ] || say "$path: $lists/Audit.lean is missing: copy it from another Nimblesite repository" ;;
  esac
done < "$entries"

claims='formally[ -]verif|formal verification|formal proof|formally prov|machine[- ]checked|kernel[- ]checked|mechani[sz]ed proof|(^|[^A-Za-z])(proved|proven|theorems?|QED)([^A-Za-z]|$)'
# near VERBS PROVERS: one of each on a line, in either order.
near() { printf '%s' "(^|[^a-z])$1([^a-z].*)?[^a-z]$2([^a-z]|\$)|(^|[^a-z])$2([^a-z].*)?[^a-z]$1([^a-z]|\$)"; }
provers='lean|z3|smt|kani|muro|dafny|coq|rocq|tla|isabelle|agda'
claims="$claims|$(near proves "($provers|kernel|solver|formal|formally|axioms?)")|$(near '(verifies|verified)' "($provers)")"
hits=$work/hits
tracked '*.md' '*.mdx' '*.markdown' '*.html' '*.htm' '*.njk' '*.liquid' '*.astro' '*.rst' '*.adoc' 'llms*.txt' '**/llms*.txt' | LC_ALL=C sort -u | while IFS= read -r doc; do
  if [ -f "$doc" ]; then grep -nHiE -- "$claims" "$doc" || [ $? -eq 1 ]; fi
done > "$hits"
awk -v claims="$claims" -v allow="$config/allow.txt" -v tied="$tied" -v idle="$idle" -v files="$files" -v fault='claims a proof and names no tied proof file: cite the file or fix the sentence' \
  -f "$here/proof-guard/explain.awk" "$hits" >> "$fail" || say "the scan of claims crashed"

if [ -s "$fail" ]; then
  echo "proof-guard: FAILED [PROOF-GUARD]"
  sed 's/^/  /' "$fail"
  exit 1
fi
count() { wc -l < "$1" | tr -d ' '; }
echo "proof-guard: $(count "$tied") proofs tied to shipped code, $(count "$proofs") proof files, $(count "$hits") claim lines checked"
if [ -s "$condemned" ]; then
  echo "proof-guard: $(count "$condemned") condemned files prove nothing about shipped code and must be deleted:"
  sed 's/^/  /' "$condemned"
fi
