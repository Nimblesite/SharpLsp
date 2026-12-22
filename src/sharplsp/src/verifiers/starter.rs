//! The first proof each system starts a project with. Every one states the same
//! guarantee, so choosing a system changes the language and nothing else
//! ([VERIFY-GENERIC-NEUTRAL]). Implements [VERIFY-UI-WIZARD].

use crate::config_verify::VerifierId;

/// The files of one starter, as paths relative to the project's folder.
#[derive(Debug, PartialEq, Eq)]
pub struct Starter {
    /// What to write.
    pub files: Vec<(String, &'static str)>,
    /// The file its system verifies.
    pub verify: String,
    /// The file the author edits.
    pub open: String,
}

impl Starter {
    /// A starter that is one file in the project's `proofs` folder.
    fn single(stem: &str, extension: &str, text: &'static str) -> Self {
        let file = format!("proofs/{stem}.{extension}");
        Self {
            files: vec![(file.clone(), text)],
            verify: file.clone(),
            open: file,
        }
    }
}

/// The starter of `system` for the project named `stem`.
pub fn starter(system: VerifierId, stem: &str) -> Starter {
    match system {
        VerifierId::Lean => Starter::single(stem, "lean", LEAN),
        VerifierId::Muro => Starter::single(stem, "muro", MURO),
        VerifierId::Osprey => Starter::single(stem, "osp", OSPREY),
        VerifierId::LeanTesting => Starter {
            files: [
                (LEANTESTING_SETTINGS_FILE, LEANTESTING_SETTINGS),
                ("formal/laws-manifest.json", LEANTESTING_LAWS),
                ("formal/lakefile.toml", LAKEFILE),
                ("formal/.gitignore", "/.lake\n"),
                (LEANTESTING_PROOF, LEAN),
            ]
            .map(|(file, text)| (file.to_owned(), text))
            .into(),
            verify: LEANTESTING_SETTINGS_FILE.to_owned(),
            open: LEANTESTING_PROOF.to_owned(),
        },
    }
}

/// Lean 4.
const LEAN: &str = "/-! Replace `keep` with a model of the code you want a guarantee about. -/
namespace Model

/-- Returns what it was given. -/
def keep (value : Nat) : Nat := value

/-- For every input, `keep` changes nothing. -/
theorem keep_unchanged (value : Nat) : keep value = value := rfl

end Model
";

/// Muro.
const MURO: &str = "-- Replace `keep` with a model of the code you want a guarantee about.

-- Returns what it was given.
def keep : run Π (%1 value : Nat) → Nat :=
  λ (%1 value : Nat) → value

-- `keep` changes nothing.
def keep-unchanged : evidence {keep 1 ≡ 1 : Nat} := refl
";

/// Osprey.
const OSPREY: &str = "// Replace `keep` with a model of the code you want a guarantee about.

// Returns what it was given. `![]` promises, for every input, that it finishes and has
// no side effects.
fn keep(value: int) -> int ![] = value
";

/// The settings file of the `LeanTesting` starter.
const LEANTESTING_SETTINGS_FILE: &str = super::leantesting::project::SETTINGS_FILE;

/// The proof file of the `LeanTesting` starter.
const LEANTESTING_PROOF: &str = "formal/Laws.lean";

/// `leantesting.json`.
const LEANTESTING_SETTINGS: &str = r#"{
  "$schema": "https://wieslawsoltes.github.io/LeanTesting/schema/leantesting.schema.json",
  "leanDirectory": "formal",
  "leanSources": ["formal"],
  "sources": {
    "roots": ["."],
    "include": ["**/*.cs"],
    "exclude": ["**/obj/**", "**/bin/**"]
  },
  "lawsManifest": "formal/laws-manifest.json"
}
"#;

/// The laws manifest: one law, about a model until `sourceFile` names a method.
const LEANTESTING_LAWS: &str = r#"{
  "suite": "Laws",
  "laws": [
    {
      "theorem": "Model.keep_unchanged",
      "kind": "impl",
      "leanModule": "Laws",
      "leanFile": "formal/Laws.lean",
      "sourceFile": "",
      "sourceLines": "",
      "summary": "For every input, keep changes nothing."
    }
  ]
}
"#;

/// The Lake project of the `LeanTesting` starter.
const LAKEFILE: &str = r#"name = "Laws"
defaultTargets = ["Laws"]

[[lean_lib]]
name = "Laws"
"#;
