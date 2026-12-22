/-!
# When a checker is installed, and what an installation may leave behind

The rules `src/sharplsp/src/verifiers/install` ships, for every proof system alike
([VERIFY-INSTALL-RULES], [VERIFY-INSTALL-PINS], [VERIFY-INSTALL-WHOLE],
[VERIFY-INSTALL-FAILURES]):

1. the user's own tool always wins, and only a trusted workspace with installing turned on,
   on a computer the pinned version has a build for, ever downloads anything;
2. a configuration layer that turns installing off is not overruled by any other;
3. whatever happens, in whatever order, the tool in place is the pinned one or the one that
   was there before;
4. a download that was cut goes on without a byte twice or missing;
5. a reason is told once.

`printTables` prints the decision table. `docs/models/tool-install-conformance.json` holds
it, and a Rust test checks every row against the shipped functions.
-/

namespace ToolInstall

/-- `policy::Facts`: what is known about one tool before a check. -/
structure Facts where
  configured : Bool
  found : Bool
  placed : Bool
  supported : Bool
  trusted : Bool
  enabled : Bool

/-- `policy::Step`. -/
inductive Step where
  | theirs | ours | unsupported | off | untrusted | install
  deriving DecidableEq, Repr

/-- `policy::decide`. -/
def decide (facts : Facts) : Step :=
  if facts.configured || facts.found then .theirs
  else if facts.placed then .ours
  else if !facts.supported then .unsupported
  else if !facts.enabled then .off
  else if !facts.trusted then .untrusted
  else .install

/-- Exactly when something is downloaded. -/
theorem installs_iff (facts : Facts) :
    decide facts = .install ↔
      facts.configured = false ∧ facts.found = false ∧ facts.placed = false ∧
        facts.supported = true ∧ facts.trusted = true ∧ facts.enabled = true := by
  obtain ⟨configured, found, placed, supported, trusted, enabled⟩ := facts
  cases configured <;> cases found <;> cases placed <;> cases supported <;> cases trusted <;>
    cases enabled <;> simp [decide]

/-- The user's own tool is what runs whenever there is one, and only then. -/
theorem theirs_iff (facts : Facts) :
    decide facts = .theirs ↔ facts.configured = true ∨ facts.found = true := by
  obtain ⟨configured, found, placed, supported, trusted, enabled⟩ := facts
  cases configured <;> cases found <;> cases placed <;> cases supported <;> cases trusted <;>
    cases enabled <;> simp [decide]

/-- No build is said before anything else that stands in the way: trusting the workspace or
turning installing on would not help. -/
theorem no_build_is_said_first (facts : Facts) (theirs : decide facts ≠ .theirs)
    (placed : facts.placed = false) (none : facts.supported = false) :
    decide facts = .unsupported := by
  obtain ⟨configured, found, _, _, trusted, enabled⟩ := facts
  subst placed none
  cases configured <;> cases found <;> simp_all [decide]

/-- What an editor shows for a system before the user picks it. -/
inductive Offer where
  | automatic | manual | unsupported
  deriving DecidableEq, Repr

/-- `policy::offer`. -/
def offer : Step → Offer
  | .install => .automatic
  | .unsupported => .unsupported
  | _ => .manual

/-- "Installs automatically" is never an empty promise, and never missing. -/
theorem automatic_iff (step : Step) : offer step = .automatic ↔ step = .install := by
  cases step <;> simp [offer]

/-- "Not available" is said exactly where there is no build. -/
theorem unsupported_iff (step : Step) : offer step = .unsupported ↔ step = .unsupported := by
  cases step <;> simp [offer]

/-- `configuration::resolve`: the layers' `verify.install_tools`, where they set it. -/
def allowed (layers : List (Option Bool)) : Bool := layers.all (· ≠ some false)

/-- One layer turns installing off, wherever it stands. -/
theorem off_stands (layers : List (Option Bool)) (off : some false ∈ layers) :
    allowed layers = false := by
  simpa [allowed] using off

/-- Nothing but a layer that says so turns it off. -/
theorem on_unless_off (layers : List (Option Bool)) (on : some false ∉ layers) :
    allowed layers = true := by
  simp only [allowed, List.all_eq_true, decide_eq_true_eq]
  exact fun layer inLayers isOff => on (isOff ▸ inLayers)

section Disk

variable {Content : Type} [DecidableEq Content]

/-- One tool's folder: the version in place, and the unfinished work beside it. -/
structure Folder (Content : Type) where
  placed : Option Content
  download : Option Content
  unpacked : Option Content

/-- What can happen to it: bytes arrive, a whole download is unpacked or refused, the
unpacked tool is put in place, or everything ends at any point: an error, the user, a crash. -/
inductive Event (Content : Type) where
  | arrive (content : Content)
  | unpack
  | place
  | stop

/-- `job::work`: `unpack` compares hashes first, `place` moves what was unpacked, and
`Claim`'s drop, or the next `Claim::take`, clears the work. -/
def step (pin : Content) (folder : Folder Content) : Event Content → Folder Content
  | .arrive content => { folder with download := some content, unpacked := none }
  | .unpack =>
    if folder.download = some pin then { folder with unpacked := some pin }
    else { folder with download := none, unpacked := none }
  | .place =>
    match folder.unpacked with
    | some content => { placed := some content, download := none, unpacked := none }
    | none => folder
  | .stop => { folder with download := none, unpacked := none }

/-- Only the pinned content is ever unpacked. -/
def Sound (pin : Content) (before : Option Content) (folder : Folder Content) : Prop :=
  (folder.unpacked = none ∨ folder.unpacked = some pin) ∧
    (folder.placed = before ∨ folder.placed = some pin)

theorem step_sound (pin : Content) (before : Option Content) (folder : Folder Content)
    (event : Event Content) (sound : Sound pin before folder) :
    Sound pin before (step pin folder event) := by
  obtain ⟨placed, download, unpacked⟩ := folder
  obtain ⟨work, place⟩ := sound
  cases event with
  | arrive => exact ⟨.inl rfl, place⟩
  | stop => exact ⟨.inl rfl, place⟩
  | unpack =>
    simp only [step]
    split
    · exact ⟨.inr rfl, place⟩
    · exact ⟨.inl rfl, place⟩
  | place =>
    cases unpacked with
    | none => exact ⟨.inl rfl, place⟩
    | some content => exact ⟨.inl rfl, .inr (by simpa [step] using work)⟩

/-- After any events in any order, the tool in place is the one from before or the pinned
one: a wrong, partial or cancelled download never replaces a tool. -/
theorem placed_is_pinned (pin : Content) (before : Option Content)
    (events : List (Event Content)) :
    let after := events.foldl (step pin) { placed := before, download := none, unpacked := none }
    after.placed = before ∨ after.placed = some pin := by
  have all : ∀ (events : List (Event Content)) (folder : Folder Content),
      Sound pin before folder → Sound pin before (events.foldl (step pin) folder) := by
    intro events
    induction events with
    | nil => exact fun _ sound => sound
    | cons event rest rest_sound =>
      exact fun folder sound => rest_sound _ (step_sound pin before folder event sound)
  exact (all events _ ⟨.inl rfl, .inl rfl⟩).2

/-- After any failure, trying again with a good download ends with the pinned tool. -/
theorem retry_works (pin : Content) (folder : Folder Content) :
    ([.stop, .arrive pin, .unpack, .place].foldl (step pin) folder).placed = some pin := by
  simp [step]

end Disk

section Download

variable {Byte : Type}

/-- `Fetch::rest`: what one answer of `size` bytes adds to what already arrived. -/
def resume (file arrived : List Byte) (size : Nat) : List Byte :=
  arrived ++ (file.drop arrived.length).take size

/-- However often a download is cut, what arrived is the beginning of the file. -/
theorem resume_is_prefix (file arrived : List Byte) (size : Nat) (sound : arrived <+: file) :
    resume file arrived size <+: file := by
  obtain ⟨rest, rfl⟩ := sound
  simp only [resume, List.drop_left, List.prefix_append_right_inj]
  exact List.take_prefix size rest

/-- And once the server sends all that is left, it is the file. -/
theorem resume_completes (file arrived : List Byte) (sound : arrived <+: file) :
    resume file arrived file.length = file := by
  obtain ⟨rest, rfl⟩ := sound
  simp only [resume, List.drop_left, List.length_append]
  rw [List.take_of_length_le (Nat.le_add_left _ _)]

end Download

section Told

/-- `super::Refusal`: a reason, and whether the user heard it. -/
structure Refusal where
  message : String
  told : Bool

/-- `Installer::refuse`. -/
def refuse (known : Option Refusal) (message : String) : Option Refusal :=
  some { message, told := known.any fun known => known.told && known.message == message }

/-- `Installer::tell`: what is shown, and what is known after. -/
def tell (known : Option Refusal) : Option String × Option Refusal :=
  (known.bind fun known => if known.told then none else some known.message,
    known.map fun known => { known with told := true })

/-- A reason nobody heard is told. -/
theorem news_is_told (message : String) : (tell (refuse none message)).1 = some message := by
  simp [tell, refuse]

/-- However often the same check fails for the same reason, it is told once. -/
theorem told_once (known : Option Refusal) (message : String) :
    (tell (refuse (tell (refuse known message)).2 message)).1 = none := by
  simp [tell, refuse]

end Told

def Step.name : Step → String
  | .theirs => "Theirs"
  | .ours => "Ours"
  | .unsupported => "Unsupported"
  | .off => "Off"
  | .untrusted => "Untrusted"
  | .install => "Install"

def Offer.name : Offer → String
  | .automatic => "automatic"
  | .manual => "manual"
  | .unsupported => "unsupported"

/-- Every combination of `count` facts. -/
def combinations : Nat → List (List Bool)
  | 0 => [[]]
  | count + 1 => [false, true].flatMap fun fact => (combinations count).map (fact :: ·)

theorem combinations_complete (facts : List Bool) : facts ∈ combinations facts.length := by
  induction facts with
  | nil => simp [combinations]
  | cons fact rest rest_in =>
    simp only [List.length_cons, combinations, List.mem_flatMap, List.mem_map]
    exact ⟨fact, by cases fact <;> simp, rest, rest_in, rfl⟩

def row : List Bool → Option String
  | [configured, found, placed, supported, trusted, enabled] =>
    let step := decide { configured, found, placed, supported, trusted, enabled }
    some <| s!"\{\"configured\": {configured}, \"found\": {found}, \"placed\": {placed}, " ++
      s!"\"supported\": {supported}, \"trusted\": {trusted}, \"enabled\": {enabled}, " ++
      s!"\"step\": \"{step.name}\", \"offer\": \"{(offer step).name}\"}"
  | _ => none

/-- Print the table (`make _proofs-lean`). -/
def printTables : IO Unit :=
  IO.println ("[\n  " ++ ",\n  ".intercalate ((combinations 6).filterMap row) ++ "\n]")

end ToolInstall
