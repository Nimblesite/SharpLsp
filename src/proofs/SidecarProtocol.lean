/-!
Formal model of sidecar IPC response-ID correlation and lock-held idle health
probing ([SIDECAR-IPC-CORRELATION], [SIDECAR-HEALTH-ACTIVITY], GitHub #164).

Proves:
1. Monotonic request-ID allocation never yields 0 (even across wraparound).
2. Any response with a missing or mismatched ID, or any transport fault,
   always disconnects the transport so no desynced frame can reach a later
   caller, whereas a correlated refusal or drained cancellation preserves the
   connection.
3. A lock-held idle health probe never sends a ping or spawns a sidecar when
   shutting down, disconnected, busy, or recently active; when a probe runs
   and sees a wrong-ID pong or fault, the transport disconnects.
-/

namespace SharpLsp.SidecarProtocol

set_option warningAsError true

/-- Matches `next_request_id`: skip 0 on wraparound. -/
def allocateId (raw : Nat) : Nat :=
  if raw = 0 then 1 else raw

theorem allocatedIdNeverZero (raw : Nat) : allocateId raw ≠ 0 := by
  unfold allocateId
  split
  · decide
  · assumption

inductive ReplyOutcome where
  | ok (replyId : Option Nat)
  | refusal (replyId : Option Nat)
  | cancelled (replyId : Option Nat)
  | transportFault
  deriving DecidableEq

inductive TransportState where
  | connected
  | disconnected
  deriving DecidableEq

/-- Matches `exchange_cancellable` in `src/sharplsp/src/sidecar/manager/exchange.rs`. -/
def afterExchange (activeId : Nat) (outcome : ReplyOutcome) : TransportState :=
  match outcome with
  | .ok replyId => if replyId = some activeId then .connected else .disconnected
  | .refusal replyId => if replyId = some activeId then .connected else .disconnected
  | .cancelled replyId => if replyId = some activeId then .connected else .disconnected
  | .transportFault => .disconnected

theorem mismatchAlwaysDisconnects (activeId : Nat) (replyId : Option Nat)
    (mismatch : replyId ≠ some activeId) :
    afterExchange activeId (.ok replyId) = .disconnected ∧
    afterExchange activeId (.refusal replyId) = .disconnected ∧
    afterExchange activeId (.cancelled replyId) = .disconnected := by
  simp [afterExchange, mismatch]

theorem missingIdAlwaysDisconnects (activeId : Nat) :
    afterExchange activeId (.ok none) = .disconnected ∧
    afterExchange activeId (.refusal none) = .disconnected ∧
    afterExchange activeId (.cancelled none) = .disconnected := by
  simp [afterExchange]

theorem transportFaultAlwaysDisconnects (activeId : Nat) :
    afterExchange activeId .transportFault = .disconnected := by
  rfl

theorem correlatedRefusalKeepsConnection (activeId : Nat) :
    afterExchange activeId (.refusal (some activeId)) = .connected := by
  simp [afterExchange]

theorem correlatedCancelKeepsConnection (activeId : Nat) :
    afterExchange activeId (.cancelled (some activeId)) = .connected := by
  simp [afterExchange]

structure ProbeDecision where
  sentPing : Bool
  spawned : Bool
  nextState : TransportState
  deriving DecidableEq

/-- Matches `probe_idle_health` in `src/sharplsp/src/sidecar/manager/health.rs`:
    checks shuttingDown, idle threshold, and non-blocking `try_lock` ownership
    before exchanging a ping under that same lock. -/
def probeStep (shuttingDown busy : Bool) (state : TransportState)
    (idleMs intervalMs activeId : Nat) (pingOutcome : ReplyOutcome) : ProbeDecision :=
  if shuttingDown ∨ busy ∨ state = .disconnected ∨ idleMs < intervalMs then
    { sentPing := false, spawned := false, nextState := state }
  else
    { sentPing := true, spawned := false, nextState := afterExchange activeId pingOutcome }

theorem probeNeverSpawns (shuttingDown busy : Bool) (state : TransportState)
    (idleMs intervalMs activeId : Nat) (pingOutcome : ReplyOutcome) :
    (probeStep shuttingDown busy state idleMs intervalMs activeId pingOutcome).spawned = false := by
  unfold probeStep
  split <;> rfl

theorem busyTransportSkipsPing (shuttingDown : Bool) (state : TransportState)
    (idleMs intervalMs activeId : Nat) (pingOutcome : ReplyOutcome) :
    (probeStep shuttingDown true state idleMs intervalMs activeId pingOutcome).sentPing = false := by
  simp [probeStep]

theorem recentActivitySkipsPing (shuttingDown busy : Bool) (state : TransportState)
    (idleMs intervalMs activeId : Nat) (recent : idleMs < intervalMs)
    (pingOutcome : ReplyOutcome) :
    (probeStep shuttingDown busy state idleMs intervalMs activeId pingOutcome).sentPing = false := by
  simp [probeStep, recent]

theorem disconnectedSkipsPing (shuttingDown busy : Bool)
    (idleMs intervalMs activeId : Nat) (pingOutcome : ReplyOutcome) :
    (probeStep shuttingDown busy .disconnected idleMs intervalMs activeId pingOutcome).sentPing = false := by
  simp [probeStep]

theorem wrongPongIdDisconnects (idleMs intervalMs activeId : Nat)
    (isIdle : ¬ idleMs < intervalMs) (replyId : Option Nat) (mismatch : replyId ≠ some activeId) :
    (probeStep false false .connected idleMs intervalMs activeId (.ok replyId)).nextState =
      .disconnected := by
  simp [probeStep, isIdle, afterExchange, mismatch]

-- ── [SIDECAR-RECOVERY-EXITED]: a request is acted on at most once ──

/-- How one attempt to send a request ended. -/
inductive Attempt where
  | undelivered
  | received
  deriving DecidableEq

/-- Matches `deliver` in `src/sharplsp/src/sidecar/manager/request.rs`: the
    attempts it makes, given how each would end and whether a connection was held. -/
def retryStep (held : Bool) (first second : Attempt) : List Attempt :=
  if held ∧ first = .undelivered then [first, second] else [first]

theorem actedOnAtMostOnce (held : Bool) (first second : Attempt) :
    (retryStep held first second).count .received ≤ 1 := by
  cases held <;> cases first <;> cases second <;> decide

theorem aDeadPipeNeverLosesTheRequest (first : Attempt) :
    Attempt.received ∈ retryStep true first .received := by
  cases first <;> decide

theorem aNewCompilerIsAskedOnce (first second : Attempt) :
    retryStep false first second = [first] := by
  simp [retryStep]

-- ── #692: Sidecar preemption strict partial order (livelock-freedom) ──

inductive MethodClass where
  | interactive
  | passiveTextDoc
  | docDiagnostics
  | projectDiagnostics
  | codeLens
  | warmUp
  | readAhead
  | polling
  | workspaceIndependent
  | otherWorkspace
  deriving DecidableEq

/-- Exact decision model of `preemption::preempts` in
    `src/sharplsp/src/sidecar/manager/preemption.rs` (#504, #513, #681, #692). -/
def methodPreempts (incoming background : MethodClass) : Bool :=
  let speculative := incoming = .warmUp || incoming = .readAhead || incoming = .polling
  match background with
  | .warmUp => !speculative
  | .readAhead => !speculative && incoming != .workspaceIndependent
  | .docDiagnostics | .projectDiagnostics => incoming = .interactive
  | .codeLens =>
      incoming = .docDiagnostics || incoming = .interactive || incoming = .passiveTextDoc
  | _ => false

theorem preemptsIrreflexive (m : MethodClass) : methodPreempts m m = false := by
  cases m <;> rfl

theorem preemptsAsymmetric (a b : MethodClass) :
    methodPreempts a b = true → methodPreempts b a = false := by
  cases a <;> cases b <;> decide

theorem docDiagnosticsPreemptsCodeLens :
    methodPreempts .docDiagnostics .codeLens = true := by
  rfl

theorem codeLensNeverPreemptsDocDiagnostics :
    methodPreempts .codeLens .docDiagnostics = false := by
  rfl

theorem projectDiagnosticsNeverPreemptsCodeLens :
    methodPreempts .projectDiagnostics .codeLens = false := by
  rfl

theorem pollingNeverPreemptsAnything (b : MethodClass) :
    methodPreempts .polling b = false := by
  cases b <;> rfl

end SharpLsp.SidecarProtocol
