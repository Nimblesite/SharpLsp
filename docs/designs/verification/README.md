# Formal verification and contracts in VS Code

These 14 screenshots are design proposals for [SharpLsp #717](https://github.com/Nimblesite/SharpLsp/issues/717). They use an illustrative Ledger solution. File names, results and timings are examples. The [editor spec](../../specs/FORMAL-VERIFICATION-SPEC.md) defines the surfaces. The [design review](RULINGS.md) narrows the first release and separates verdicts from freshness.

## Inspect an F# guarantee

![F# method with LeanCIL proof details and the compiled assembly](fsharp.png)

**[VERIFY-ADAPTERS-LEANCIL] [VERIFY-UI-DECORATIONS] [VERIFY-UI-EXPLORER]** Select a proof in the tree or use CodeLens above the F# method. The panel identifies the assembly, assumptions and guarantee. Open the [LeanCIL](https://github.com/NethermindEth/LeanCIL) theorem or its verification report to inspect the evidence. The range guarantee alone leaves open what happens to an input already inside the range.

## Configure verification and edit a contract

| Choose providers for the F# project | Preview a C# contract change |
| --- | --- |
| [![Select installed verifiers for Ledger.Core](setup.png)](setup.png) | [![Draft an additional postcondition in a Sizzle rule](contract.png)](contract.png) |
| **[VERIFY-UI-WIZARD]** Detect installed tools before writing configuration. | **[VERIFY-ADAPTERS-LEANCIL] [VERIFY-UI-DECORATIONS]** The proposed editor previews changes to C# attributes. A draft has no proof. |

## Follow a failing guarantee through a fix

![C# Sizzle counterexample with inputs and a jump to the faulty branch](failure.png)

**[VERIFY-UI-DECORATIONS] [VERIFY-UI-STATUS]** In this [Sizzle](https://github.com/simon-ai-labs/sizzle) example, the caller satisfies `lo ≤ hi`. The compiled method returns 12 for `Clamp(0, 10, 12)`, violating the upper bound. Line 12 must return `hi` when `x > hi`. Display a witness only when the verifier supplies one.

| After the edit | During the rebuild | After verification |
| --- | --- | --- |
| [![Stale evidence after line 12 changes](stale.png)](stale.png) | [![A cancellable check of the rebuilt assembly](checking.png)](checking.png) | [![Current proof for the corrected compiled method](proved.png)](proved.png) |
| **[VERIFY-MODEL-STATUS]** Retire the previous verdict immediately. | **[VERIFY-INVARIANTS-STATE]** Keep editing available. A cancelled or superseded run cannot restore an old badge. | **[VERIFY-UI-STATUS]** Count the proof only when its assembly and source revision match. |

## Follow generated tests back to their equation

| F# Test Explorer | C# Test Explorer |
| --- | --- |
| [![F# identity test linked to its Muro equation](fsharp-tests.png)](fsharp-tests.png) | [![C# boundary case with inputs and expected and actual values](tests.png)](tests.png) |
| **[VERIFY-UI-TEST-EXPLORER]** Go to Proof Definition returns to the Muro equation. | **[VERIFY-UI-TEST-EXPLORER]** Each result describes one call. Passing tests never increase the proof count. |

## Proof Workbench concepts

These five views explore the broader **[VERIFY-UI-WORKBENCH]** proposal. The [first-release scope](RULINGS.md#r2--cut-v1-scope-to-what-sharplsp-uniquely-adds) defers the full tabbed interface. Show actions only when the active providers support them.

![Obligations and compiled method coverage with an unknown timeout](overview.png)

**[VERIFY-UI-SOLUTION-EXPLORER] [VERIFY-UI-EXPLORER] [VERIFY-MODEL-STATUS]** The dashboard separates compiled methods from model-only results. A model proof has no link to the .NET implementation unless a bridge establishes one. A timeout counts as Unknown. The coverage denominator includes methods without proofs.

| Live proof state | Protocol trace |
| --- | --- |
| [![Lean cursor goal, hypothesis and unfinished proof](state.png)](state.png) | [![Muro client and server disagree on an extra reply](protocol.png)](protocol.png) |
| **[VERIFY-UI-WORKBENCH]** Inspect the changed goal. A remaining `sorry` keeps the theorem unknown. | **[VERIFY-UI-MURO-LANG] [VERIFY-UI-WORKBENCH]** Step to the unexpected send and open either endpoint. |
| **Query console** | **Generated artifacts** |
| [![Lean query result beside the unfinished theorem](query.png)](query.png) | [![Muro equation with F# and C# tests and Lean output](artifacts.png)](artifacts.png) |
| **[VERIFY-UI-WORKBENCH]** Running a query leaves the proof open. | **[VERIFY-UI-WORKBENCH] [VERIFY-UI-TEST-EXPLORER]** Open generated files, run tests or check model evidence separately. |

**[VERIFY-INVARIANTS-STATE]** The editor, tree, status bar, panel and workbench project the same signals on the extension's App root. The host owns verdicts and aggregation. Selection and filtering change only the view.
