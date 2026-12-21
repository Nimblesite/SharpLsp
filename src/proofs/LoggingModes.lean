/-!
Formal verification of config-controlled logging modes (#564).
Implements [SIDECAR-OBSERVABILITY].

Mirrors `utils::log_filter_directive` and `utils::sidecar_log_level_for` in
`src/sharplsp/src/utils.rs` and `SidecarLog.HostLevel` in
`src/sidecars/SharpLsp.Sidecar.Common/Logging/SidecarLog.cs`.

Proves:
  1. `modes_strictly_ordered_on_host_and_sidecar`: `quiet < normal < verbose < trace`
     strictly increases verbosity on both host IPC and sidecar Serilog levels.
  2. `quiet_and_normal_never_enable_ipc_or_salsa_chatter`: neither `quiet` nor
     `normal` enables per-request `Debug` IPC or Salsa `Info` chatter.
  3. `verbose_enables_ipc_while_quieting_salsa`: `verbose` turns on per-request
     `Debug` logging on host and sidecars while keeping Salsa at `Warn`.
  4. `trace_enables_full_host_and_sidecar_tracing`: `trace` enables `Trace`
     across host, Salsa, and sidecar `Verbose`.
  5. `lifecycle_always_visible`: every mode keeps sidecar lifecycle logs enabled
     at `Info` or higher verbosity.
-/

namespace SharpLsp.LoggingModes

set_option warningAsError true

/-- Named logging modes configured via `[server] log_level` / `sharplsp.logging.level`. -/
inductive LogMode where
  | quiet
  | normal
  | verbose
  | trace
  deriving Repr, DecidableEq

/-- Ordered verbosity rank (0 = Error, 1 = Warn, 2 = Info, 3 = Debug, 4 = Trace/Verbose). -/
inductive Level where
  | error
  | warn
  | info
  | debug
  | trace
  deriving Repr, DecidableEq

def Level.rank : Level → Nat
  | .error => 0
  | .warn => 1
  | .info => 2
  | .debug => 3
  | .trace => 4

/-- Effective per-area levels produced by a `LogMode`. -/
structure EffectiveLevels where
  hostDefault : Level
  hostLifecycle : Level
  salsa : Level
  sidecar : Level
  deriving Repr, DecidableEq

/-- Exact model of `log_filter_directive` + `sidecar_log_level_for` for named modes. -/
def effective : LogMode → EffectiveLevels
  | .quiet => { hostDefault := .warn, hostLifecycle := .info, salsa := .error, sidecar := .warn }
  | .normal => { hostDefault := .info, hostLifecycle := .info, salsa := .warn, sidecar := .info }
  | .verbose => { hostDefault := .debug, hostLifecycle := .debug, salsa := .warn, sidecar := .debug }
  | .trace => { hostDefault := .trace, hostLifecycle := .trace, salsa := .trace, sidecar := .trace }

def modeRank : LogMode → Nat
  | .quiet => 0
  | .normal => 1
  | .verbose => 2
  | .trace => 3

theorem modes_strictly_ordered_on_host_and_sidecar (a b : LogMode)
    (hLt : modeRank a < modeRank b) :
    (effective a).hostDefault.rank < (effective b).hostDefault.rank ∧
    (effective a).sidecar.rank < (effective b).sidecar.rank := by
  cases a <;> cases b <;> simp [modeRank, effective, Level.rank] at hLt ⊢

theorem quiet_and_normal_never_enable_ipc_or_salsa_chatter (m : LogMode)
    (hCalm : m = .quiet ∨ m = .normal) :
    (effective m).hostDefault.rank < Level.debug.rank ∧
    (effective m).sidecar.rank < Level.debug.rank ∧
    (effective m).salsa.rank < Level.info.rank := by
  rcases hCalm with rfl | rfl <;> decide

theorem verbose_enables_ipc_while_quieting_salsa :
    (effective .verbose).hostDefault = .debug ∧
    (effective .verbose).sidecar = .debug ∧
    (effective .verbose).salsa.rank < Level.info.rank := by
  decide

theorem trace_enables_full_host_and_sidecar_tracing :
    (effective .trace).hostDefault = .trace ∧
    (effective .trace).salsa = .trace ∧
    (effective .trace).sidecar = .trace := by
  decide

theorem lifecycle_always_visible (m : LogMode) :
    Level.info.rank ≤ (effective m).hostLifecycle.rank := by
  cases m <;> decide

end SharpLsp.LoggingModes
