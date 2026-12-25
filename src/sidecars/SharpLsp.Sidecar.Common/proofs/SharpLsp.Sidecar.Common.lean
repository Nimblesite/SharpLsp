/-!
Guarantees for `SharpLsp.Sidecar.Common`, the code both .NET sidecars share.

* `Framing` models `Ipc/FramedTransport.cs`: whatever one side writes, the other
  side reads back exactly, and a cut-off or oversized frame is never delivered.
* `Paths` models the pure text rules of `NativePaths*.cs` ([SHARPLSP-ARCHITECTURE-PATHS]).
* `Offers` models `OfferedLists.cs`: a choice from a list is answered from that list or
  not at all ([SHARPLSP-FEATURES-INTELLIGENCE-COMPLETION-OPEN], #756).

These are models of the C#, not the C# itself. `printTables` writes what the
models answer for many inputs, and `ProofConformanceTests.cs` checks that the
shipped code gives the same answers.
-/

namespace SharpLsp.Sidecar.Common

namespace Framing

/-- One byte on the wire. -/
abbrev Byte := Fin 256

/-- `MaxFrameLength`: 64 MiB. -/
def maxFrameLength : Nat := 64 * 1024 * 1024

/-- `WriteUInt32LittleEndian`: the low byte first. -/
def prefixOf (length : Nat) : List Byte :=
  [ ⟨length % 256, by omega⟩, ⟨length / 256 % 256, by omega⟩,
    ⟨length / 65536 % 256, by omega⟩, ⟨length / 16777216 % 256, by omega⟩ ]

/-- `ReadUInt32LittleEndian`. -/
def lengthOf (a b c d : Byte) : Nat :=
  a.val + 256 * b.val + 65536 * c.val + 16777216 * d.val

/-- What `ReadFrameAsync` does: the stream ended, it throws, or it returns a frame. -/
inductive Read where
  | ended
  | refused
  | frame (payload rest : List Byte)
  deriving DecidableEq, Repr

/-- `ReadFrameAsync` on the bytes still to come. -/
def read : List Byte → Read
  | a :: b :: c :: d :: rest =>
    let length := lengthOf a b c d
    if length > maxFrameLength then .refused
    else if rest.length < length then .ended
    else .frame (rest.take length) (rest.drop length)
  | _ => .ended

/-- `WriteFrameAsync`: the bytes sent, or nothing when the payload is too long. -/
def write (payload : List Byte) : Option (List Byte) :=
  if payload.length > maxFrameLength then none
  else some (prefixOf payload.length ++ payload)

/-- The four length bytes carry every length a frame may have. -/
theorem length_survives_the_wire (length : Nat) (fits : length < 4294967296) :
    lengthOf ⟨length % 256, by omega⟩ ⟨length / 256 % 256, by omega⟩
      ⟨length / 65536 % 256, by omega⟩ ⟨length / 16777216 % 256, by omega⟩ = length := by
  simp only [lengthOf]
  omega

/-- A written frame reads back as the same payload, and what follows it is untouched. -/
theorem written_frame_reads_back (payload rest wire : List Byte)
    (written : write payload = some wire) : read (wire ++ rest) = .frame payload rest := by
  unfold write at written
  split at written
  · contradiction
  · rename_i fits
    have small : payload.length < 4294967296 := by unfold maxFrameLength at fits; omega
    cases written
    simp [prefixOf, read, length_survives_the_wire _ small, fits]

/-- `write` for several messages, one after another on one stream. -/
def writeAll : List (List Byte) → Option (List Byte)
  | [] => some []
  | payload :: later => do return (← write payload) ++ (← writeAll later)

/-- Read `count` frames in turn. -/
def readMany : Nat → List Byte → Option (List (List Byte))
  | 0, _ => some []
  | count + 1, wire =>
    match read wire with
    | .frame payload rest => (readMany count rest).map (payload :: ·)
    | _ => none

/-- A whole conversation arrives complete, in order, with no message split or merged. -/
theorem conversation_reads_back (payloads : List (List Byte)) (wire : List Byte)
    (written : writeAll payloads = some wire) :
    readMany payloads.length wire = some payloads := by
  induction payloads generalizing wire with
  | nil => rfl
  | cons payload later ih =>
    simp only [writeAll, Option.bind_eq_bind, Option.bind_eq_some_iff] at written
    obtain ⟨first, firstWritten, others, othersWritten, joined⟩ := written
    cases joined
    simp [readMany, written_frame_reads_back _ _ _ firstWritten, ih _ othersWritten]

/-- A frame cut off anywhere, even by one byte, is never delivered as a message. -/
theorem cut_frame_is_never_delivered (payload wire : List Byte) (cut : Nat)
    (written : write payload = some wire) (short : cut < wire.length) :
    read (wire.take cut) = .ended := by
  unfold write at written
  split at written
  · contradiction
  · rename_i fits
    have small : payload.length < 4294967296 := by unfold maxFrameLength at fits; omega
    cases written
    match cut with
    | 0 | 1 | 2 | 3 => simp [prefixOf, read]
    | kept + 4 =>
      simp only [prefixOf, List.length_append, List.length_cons, List.length_nil] at short
      simp only [prefixOf, List.cons_append, List.nil_append, List.take_succ_cons, read,
        length_survives_the_wire _ small, fits, List.length_take]
      have missing : min kept payload.length < payload.length := by omega
      simp [missing]

/-- A length over the cap is refused, whatever follows, so nothing is allocated for it. -/
theorem oversized_length_is_refused (a b c d : Byte) (rest : List Byte)
    (over : lengthOf a b c d > maxFrameLength) : read (a :: b :: c :: d :: rest) = .refused := by
  simp [read, over]

/-- A delivered message never exceeds the cap. -/
theorem delivered_message_is_bounded (wire payload rest : List Byte)
    (delivered : read wire = .frame payload rest) : payload.length ≤ maxFrameLength := by
  unfold read at delivered
  split at delivered
  · dsimp only at delivered
    split at delivered
    · contradiction
    · split at delivered
      · contradiction
      · cases delivered
        simp only [List.length_take]
        omega
  · contradiction

/-- Nothing is invented: a delivered message is exactly what a writer would have sent. -/
theorem delivered_message_was_sent (wire payload rest : List Byte)
    (delivered : read wire = .frame payload rest) :
    ∃ sent, write payload = some sent ∧ wire = sent ++ rest := by
  have bounded := delivered_message_is_bounded wire payload rest delivered
  refine ⟨prefixOf payload.length ++ payload, by simp [write, Nat.not_lt.mpr bounded], ?_⟩
  unfold read at delivered
  split at delivered
  · rename_i a b c d after
    dsimp only at delivered
    split at delivered
    · contradiction
    · split at delivered
      · contradiction
      · rename_i enough
        cases delivered
        have length : (after.take (lengthOf a b c d)).length = lengthOf a b c d := by
          simp only [List.length_take]; omega
        rw [length, List.append_assoc, List.take_append_drop]
        have := a.isLt; have := b.isLt; have := c.isLt; have := d.isLt
        simp only [prefixOf, lengthOf, List.cons_append, List.nil_append, List.cons.injEq,
          Fin.ext_iff, and_true]
        omega
  · contradiction

end Framing

namespace Paths

/-- A path as its characters. -/
abbrev Text := List Char

/-- `Slashed`: every backslash becomes a forward slash. -/
def slashed (path : Text) : Text :=
  path.map fun letter => if letter = '\\' then '/' else letter

/-- No backslash survives `Slashed`. -/
theorem slashed_has_no_backslash (path : Text) : '\\' ∉ slashed path := by
  simp only [slashed, List.mem_map, not_exists, not_and]
  intro letter _
  split
  · decide
  · assumption

/-- `Slashed` twice is `Slashed` once. -/
theorem slashed_is_stable (path : Text) : slashed (slashed path) = slashed path := by
  simp only [slashed, List.map_map]
  apply List.map_congr_left
  intro letter _
  by_cases back : letter = '\\' <;> simp [back]

/-- `TrimStart('/')`. -/
def trimSlashes : Text → Text
  | '/' :: rest => trimSlashes rest
  | path => path

/-- Nothing `TrimStart('/')` returns starts with a slash. -/
theorem trimmed_has_no_leading_slash (path : Text) : (trimSlashes path).head? ≠ some '/' := by
  fun_induction trimSlashes path with
  | case1 _ ih => exact ih
  | case2 path other =>
    cases path with
    | nil => simp
    | cons first rest =>
      simp only [List.head?_cons, ne_eq, Option.some.injEq]
      intro same
      exact other rest (by rw [same])

/-- Trimming what has no leading slash changes nothing. -/
theorem trim_keeps_unslashed (path : Text) (plain : path.head? ≠ some '/') :
    trimSlashes path = path := by
  fun_cases trimSlashes path with
  | case1 _ => simp at plain
  | case2 => rfl

/-- `ToRazorProjectPath`: rooted, with forward slashes. -/
def razorPath (target : Text) : Text := '/' :: trimSlashes (slashed target)

/-- A Razor path has exactly one leading slash. -/
theorem razor_path_has_one_leading_slash (target : Text) :
    ∃ rest, razorPath target = '/' :: rest ∧ rest.head? ≠ some '/' :=
  ⟨_, rfl, trimmed_has_no_leading_slash _⟩

/-- Trimming never brings a backslash back. -/
theorem trim_keeps_membership (path : Text) (letter : Char) (kept : letter ∈ trimSlashes path) :
    letter ∈ path := by
  fun_induction trimSlashes path with
  | case1 _ ih => exact List.mem_cons_of_mem _ (ih kept)
  | case2 => exact kept

/-- A file has one Razor path: naming a Razor path again gives the same one. -/
theorem razor_path_is_stable (target : Text) : razorPath (razorPath target) = razorPath target := by
  have clean : slashed (trimSlashes (slashed target)) = trimSlashes (slashed target) := by
    have same : ∀ letter ∈ trimSlashes (slashed target),
        (if letter = '\\' then '/' else letter) = letter := by
      intro letter kept
      have notBack : letter ≠ '\\' := fun back =>
        slashed_has_no_backslash target (back ▸ trim_keeps_membership _ _ kept)
      simp [notBack]
    exact (List.map_congr_left same).trans (List.map_id' _)
  have unrolled : slashed ('/' :: trimSlashes (slashed target)) =
      '/' :: slashed (trimSlashes (slashed target)) := by simp [slashed]
  simp only [razorPath, unrolled, clean, trimSlashes]
  rw [trim_keeps_unslashed _ (trimmed_has_no_leading_slash _)]

/-- `AppRelative`: a module path without the app's base path. -/
def appRelative : Text → Text
  | '.' :: '/' :: rest => appRelative rest
  | '/' :: rest => appRelative rest
  | path => path

/-- `./a.js`, `/a.js` and `a.js` name the same file. -/
theorem base_path_spellings_agree (path : Text) :
    appRelative ('.' :: '/' :: path) = appRelative path ∧
      appRelative ('/' :: path) = appRelative path := by
  constructor <;> simp [appRelative]

/-- The result is never rooted, so it always resolves inside the project it is joined to. -/
theorem app_relative_is_never_rooted (path : Text) : (appRelative path).head? ≠ some '/' := by
  fun_induction appRelative path with
  | case1 _ ih => exact ih
  | case2 _ ih => exact ih
  | case3 path _ other =>
    cases path with
    | nil => simp
    | cons first rest =>
      simp only [List.head?_cons, ne_eq, Option.some.injEq]
      intro same
      exact other rest (by rw [same])

/-- Only leading characters are removed: the rest of the path is kept as written. -/
theorem app_relative_keeps_the_end (path : Text) : appRelative path <:+ path := by
  fun_induction appRelative path with
  | case1 rest ih => exact ih.trans ⟨['.', '/'], rfl⟩
  | case2 rest ih => exact ih.trans ⟨['/'], rfl⟩
  | case3 => exact List.suffix_refl _

/-- The characters `SafeName` replaces everywhere, besides those the platform forbids. -/
def alwaysUnsafe : List Char := ['<', '>', ':', ',', ' ']

/-- `SafeName`, where `forbidden` is the platform's own list of invalid characters. -/
def safeName (forbidden : Char → Bool) (name : Text) : Text :=
  name.map fun letter => if letter ∈ alwaysUnsafe ∨ forbidden letter then '_' else letter

/-- On every platform that allows `_`, a safe name holds no character that must be replaced. -/
theorem safe_name_is_safe (forbidden : Char → Bool) (allowed : forbidden '_' = false)
    (name : Text) :
    ∀ letter ∈ safeName forbidden name, letter ∉ alwaysUnsafe ∧ forbidden letter = false := by
  intro letter kept
  simp only [safeName, List.mem_map] at kept
  obtain ⟨source, _, replaced⟩ := kept
  split at replaced
  · exact replaced ▸ ⟨by decide, allowed⟩
  · rename_i fine
    subst replaced
    simpa using fine

/-- A safe name is as long as the name it came from. -/
theorem safe_name_keeps_length (forbidden : Char → Bool) (name : Text) :
    (safeName forbidden name).length = name.length := by
  simp [safeName]

/-- Windows' `\\?\` prefix. -/
def verbatim : Text := ['\\', '\\', '?', '\\']

/-- `UNC\`, which follows it for a network share. -/
def share : Text := ['U', 'N', 'C', '\\']

/-- `StripVerbatim`: the spelling without Windows' extended-length prefix. -/
def stripVerbatim : Text → Text
  | '\\' :: '\\' :: '?' :: '\\' :: 'U' :: 'N' :: 'C' :: '\\' :: rest => '\\' :: '\\' :: rest
  | '\\' :: '\\' :: '?' :: '\\' :: rest => rest
  | path => path

/-- A network share in extended form gets its ordinary spelling back. -/
theorem verbatim_share_is_an_alias (path : Text) :
    stripVerbatim (verbatim ++ share ++ path) = '\\' :: '\\' :: path := by
  simp [verbatim, share, stripVerbatim]

/-- Any other path in extended form gets its ordinary spelling back. -/
theorem verbatim_path_is_an_alias (path : Text) (local_ : ¬ share <+: path) :
    stripVerbatim (verbatim ++ path) = path := by
  simp only [verbatim, List.cons_append, List.nil_append]
  unfold stripVerbatim
  split
  · rename_i rest same
    simp only [List.cons.injEq, true_and] at same
    exact absurd ⟨rest, by simp [share, same]⟩ local_
  · rename_i same
    simpa using same.symm
  · rename_i none
    exact absurd rfl (none path)

/-- A path without the prefix is left alone. -/
theorem ordinary_path_is_untouched (path : Text) (ordinary : ¬ verbatim <+: path) :
    stripVerbatim path = path := by
  unfold stripVerbatim
  split
  · rename_i rest
    exact absurd ⟨share ++ rest, rfl⟩ ordinary
  · rename_i rest _
    exact absurd ⟨rest, rfl⟩ ordinary
  · rfl

end Paths

namespace Offers

variable {Value : Type}

/-- `OfferedList`: a list the editor was given, its items numbered from `first`. -/
structure Offered (Value : Type) where
  first : Nat
  count : Nat
  value : Value

/-- `OfferedLists`: the lists held, oldest first, and the number the next one starts at. -/
structure Lists (Value : Type) where
  next : Nat
  newest : List (Offered Value)

/-- `Kept`. -/
def kept : Nat := 4

/-- Whether `number` is one of the list's items. -/
def Offered.has (list : Offered Value) (number : Nat) : Bool :=
  decide (list.first ≤ number) && decide (number < list.first + list.count)

/-- `Holding`. -/
def holding (lists : Lists Value) (number : Nat) : Option (Offered Value) :=
  lists.newest.find? (·.has number)

/-- The list an offer adds. -/
def added (lists : Lists Value) (offer : Nat × Value) : Offered Value :=
  { first := lists.next, count := offer.1, value := offer.2 }

/-- `With`: one more list of `offer.1` items, without the oldest once there are too many. -/
def offered (lists : Lists Value) (offer : Nat × Value) : Lists Value :=
  { next := lists.next + offer.1,
    newest := (lists.newest ++ [added lists offer]).drop (lists.newest.length + 1 - kept) }

/-- Later offers, in turn. -/
def run (lists : Lists Value) (later : List (Nat × Value)) : Lists Value :=
  later.foldl offered lists

/-- Nothing was offered yet. -/
def start : Lists Value := { next := 0, newest := [] }

/-- Every number held was given out already. -/
def Given (lists : Lists Value) : Prop :=
  ∀ list ∈ lists.newest, list.first + list.count ≤ lists.next

/-- What an offer leaves was held before, or is the new list. -/
theorem offered_holds_old_or_new (lists : Lists Value) (offer : Nat × Value)
    (list : Offered Value) (held : list ∈ (offered lists offer).newest) :
    list ∈ lists.newest ∨ list = added lists offer := by
  simpa using List.mem_of_mem_drop held

/-- Numbers are only given out once, whatever is offered. -/
theorem run_keeps_given (later : List (Nat × Value)) (lists : Lists Value)
    (given : Given lists) : Given (run lists later) := by
  induction later generalizing lists with
  | nil => exact given
  | cons offer rest ih =>
    refine ih _ fun list held => ?_
    rcases offered_holds_old_or_new lists offer list held with old | rfl
    · exact Nat.le_trans (given list old) (Nat.le_add_right _ _)
    · exact Nat.le_refl _

/-- Only `own` has the item `number`, among the lists held and those still to come. -/
def Owned (lists : Lists Value) (number : Nat) (own : Offered Value) : Prop :=
  number < lists.next ∧ ∀ list ∈ lists.newest, list.has number = true → list = own

/-- A new list owns its numbers. -/
theorem offer_owns_its_numbers (lists : Lists Value) (given : Given lists)
    (offer : Nat × Value) (number : Nat) (has : (added lists offer).has number = true) :
    Owned (offered lists offer) number (added lists offer) := by
  simp only [Offered.has, added, Bool.and_eq_true, decide_eq_true_eq] at has
  refine ⟨has.2, fun list held hasToo => ?_⟩
  rcases offered_holds_old_or_new lists offer list held with old | new
  · have before := given list old
    simp only [Offered.has, Bool.and_eq_true, decide_eq_true_eq] at hasToo
    omega
  · exact new

/-- It goes on owning them, whatever is offered later. -/
theorem run_keeps_owned (later : List (Nat × Value)) (lists : Lists Value) (number : Nat)
    (own : Offered Value) (owned : Owned lists number own) : Owned (run lists later) number own := by
  induction later generalizing lists with
  | nil => exact owned
  | cons offer rest ih =>
    refine ih _ ⟨Nat.lt_of_lt_of_le owned.1 (Nat.le_add_right _ _), fun list held has => ?_⟩
    rcases offered_holds_old_or_new lists offer list held with old | rfl
    · exact owned.2 list old has
    · simp only [Offered.has, added, Bool.and_eq_true, decide_eq_true_eq] at has
      exact absurd owned.1 (Nat.not_lt.mpr has.1)

/-- The defect of #756 cannot happen: whatever was offered before and after a list, an item
of that list is answered from it or not at all, never from another list. -/
theorem never_answered_from_another_list (before later : List (Nat × Value))
    (offer : Nat × Value) (number : Nat)
    (has : (added (run start before) offer).has number = true) (answer : Offered Value)
    (found : holding (run (offered (run start before) offer) later) number = some answer) :
    answer = added (run start before) offer := by
  have given : Given (run (start : Lists Value) before) := by
    refine run_keeps_given before start fun list held => ?_
    simp [start] at held
  unfold holding at found
  exact (run_keeps_owned later _ number _ (offer_owns_its_numbers _ given offer number has)).2
    answer (List.mem_of_find?_eq_some found) (by simpa using List.find?_some found)

/-- Fewer than `kept` later lists leave a list held. -/
theorem run_keeps_recent (later : List (Nat × Value)) (lists : Lists Value)
    (old newer : List (Offered Value)) (own : Offered Value)
    (shape : lists.newest = old ++ own :: newer) (recent : newer.length + later.length < kept) :
    own ∈ (run lists later).newest := by
  induction later generalizing lists old newer with
  | nil => simp [run, shape]
  | cons offer rest ih =>
    simp only [List.length_cons] at recent
    have few : lists.newest.length + 1 - kept ≤ old.length := by
      simp only [shape, List.length_append, List.length_cons]; omega
    refine ih (offered lists offer) (old.drop (lists.newest.length + 1 - kept))
      (newer ++ [added lists offer]) ?_ ?_
    · simp only [offered]
      generalize lists.newest.length + 1 - kept = gone at few
      simp [shape, List.drop_append_of_le_length few]
    · simp only [List.length_append, List.length_cons, List.length_nil]
      omega

/-- An item is answered from its own list while fewer than `kept` lists followed it. -/
theorem recent_item_is_answered (before later : List (Nat × Value)) (offer : Nat × Value)
    (number : Nat) (has : (added (run start before) offer).has number = true)
    (recent : later.length < kept) :
    holding (run (offered (run start before) offer) later) number =
      some (added (run start before) offer) := by
  let lists := run (start : Lists Value) before
  have few : lists.newest.length + 1 - kept ≤ lists.newest.length := by unfold kept; omega
  have held : added lists offer ∈ (run (offered lists offer) later).newest :=
    run_keeps_recent later _ (lists.newest.drop (lists.newest.length + 1 - kept)) [] _
      (by simp only [offered]; rw [List.drop_append_of_le_length few]) (by simpa using recent)
  cases found : holding (run (offered lists offer) later) number with
  | none => exact absurd has (by simpa using List.find?_eq_none.mp found _ held)
  | some answer =>
    exact congrArg some
      (never_answered_from_another_list before later offer number has answer found)

/-- Never more than `kept` lists are held, so what they keep alive is bounded. -/
theorem holds_at_most_kept (lists : Lists Value) (offer : Nat × Value) :
    (offered lists offer).newest.length ≤ kept := by
  simp only [offered, List.length_drop, List.length_append, List.length_cons, List.length_nil]
  omega

end Offers

/-! ## The answers the C# must give -/

section Tables

open Framing Paths Offers

private def quoted (text : Text) : String := (text.foldl String.push "").quote

private def bytes (wire : List Byte) : String := toString (wire.map (·.val))

private def readRow (wire : List Byte) : String :=
  let answer := match read wire with
    | .ended => "\"outcome\": \"ended\", \"payload\": [], \"rest\": 0"
    | .refused => "\"outcome\": \"refused\", \"payload\": [], \"rest\": 0"
    | .frame payload rest =>
      s!"\"outcome\": \"frame\", \"payload\": {bytes payload}, \"rest\": {rest.length}"
  s!"\{\"wire\": {bytes wire}, {answer}}"

private def sample (length : Nat) : List Byte :=
  (List.range length).map fun index => Fin.ofNat 256 (index * 37 + 250)

/-- Whole frames, every way to cut one short, two frames together, and lengths at the cap. -/
private def wires : List (List Byte) :=
  let whole := [0, 1, 2, 5, 255, 256, 257, 300].filterMap fun length => write (sample length)
  let cut := (write (sample 5)).toList.flatMap fun wire => (List.range wire.length).map wire.take
  let joined := (writeAll [sample 3, sample 2]).toList
  let atCap := [maxFrameLength, maxFrameLength + 1, 4294967295].map (prefixOf · ++ sample 2)
  whole ++ cut ++ joined ++ atCap

/-- Messages written one after another, the bytes on the wire, and the messages read back. -/
private def talkRow (lengths : List Nat) : Option String := do
  let sent := lengths.map sample
  let wire ← writeAll sent
  let read ← readMany sent.length wire
  return s!"\{\"sent\": {sent.map bytes}, \"wire\": {bytes wire}, \"read\": {read.map bytes}}"

private def talks : List (List Nat) :=
  let lengths := [0, 1, 4]
  [] :: lengths.flatMap fun first => [first] :: lengths.flatMap fun second =>
    [first, second] :: lengths.map fun third => [first, second, third]

/-- Every text of up to `length` characters from `letters`. -/
private def texts (letters : List Char) : Nat → List Text
  | 0 => [[]]
  | length + 1 =>
    let shorter := texts letters length
    shorter ++ (shorter.filter (·.length = length)).flatMap fun text => letters.map (text ++ [·])

private def pathRow (path : Text) : String :=
  s!"\{\"path\": {quoted path}, \"slashed\": {quoted (slashed path)}, " ++
    s!"\"razor\": {quoted (razorPath path)}, \"module\": {quoted (appRelative (slashed path))}}"

private def nameRow (name : Text) : String :=
  s!"\{\"name\": {quoted name}, \"safe\": {quoted (safeName (· = '/') name)}}"

private def verbatimRow (path : Text) : String :=
  s!"\{\"path\": {quoted path}, \"stripped\": {quoted (stripVerbatim path)}}"

private def verbatimPaths : List Text :=
  let ordinary := ["", "C:\\a", "\\\\?", "\\\\host\\share", "/home/a", "a\\\\?\\b"].map (·.toList)
  let extended := ["", "C:\\a", "UNC", "unc\\host", "UNCLE\\a"].map (verbatim ++ ·.toList)
  let shared := ["", "host\\share"].map (verbatim ++ share ++ ·.toList)
  ordinary ++ extended ++ shared

/-- Every way to offer `more` lists of up to two items. -/
private def sizes : Nat → List (List Nat)
  | 0 => [[]]
  | more + 1 => (sizes more).flatMap fun counts => [0, 1, 2].map (counts ++ [·])

/-- Lists of these sizes, each valued by its place, and the place and first number of the
list every number given out, and the one after them, is answered from. -/
private def offerRow (counts : List Nat) : String :=
  let lists := run start counts.zipIdx
  let answers := (List.range (lists.next + 1)).map fun number =>
    (holding lists number).elim "null" fun list => s!"[{list.value}, {list.first}]"
  s!"\{\"counts\": {counts}, \"answers\": [{", ".intercalate answers}]}"

private def table (name : String) (rows : List String) : String :=
  s!"  \"{name}\": [\n    " ++ ",\n    ".intercalate rows ++ "\n  ]"

/-- Everything `ProofConformanceTests.cs` replays on the shipped code. -/
def printTables : IO Unit :=
  IO.println <| "{\n" ++ ",\n".intercalate
    [ table "reads" (wires.map readRow),
      table "talks" (talks.filterMap talkRow),
      table "paths" ((texts ['.', '/', '\\', 'a'] 4).map pathRow),
      table "names" ((texts ['<', '>', ':', ',', ' ', '_', '/', 'a'] 2).map nameRow),
      table "verbatim" (verbatimPaths.map verbatimRow),
      table "offers" (([0, 1, 5, 6].flatMap sizes).map offerRow) ] ++ "\n}"

end Tables

end SharpLsp.Sidecar.Common
