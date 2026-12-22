# Guarantees in VS Code

Design mockups for [#717](https://github.com/Nimblesite/SharpLsp/issues/717). Each example shows one check in isolation. [Editor spec](../../specs/FORMAL-VERIFICATION-SPEC.md) · [Design decisions](RULINGS.md)

## Add a guarantee

Choose **Add a Guarantee…** from an F# or C# project. If you start without a project selected, choose one first. Pick one system. [VERIFY-UI-WIZARD]

![Alphabetical picker with no default selection](setup.png)

SharpLsp opens the starter beside your code and checks it if the tool is installed. Otherwise, choose **Set Up** for installation instructions. An existing starter opens unchanged.

The starter checks a model. To claim a guarantee about a method, the proof needs a checked link to that method.

## See what a method guarantees

Open **Proof Explorer** and expand the project and method. Here the guarantee covers the upper bound only. **Open Linked Proof** takes you to the theorem. [VERIFY-UI-EXPLORER] [VERIFY-UI-DECORATIONS]

| F# · Current proof | C# · Broken contract |
|---|---|
| [![F# clamp guarantees a result at most 100](fsharp.png)](fsharp.png) | [![C# Clamp returns x when x exceeds 100. Problems links to Limits.cs.](failure.png)](failure.png) |

For C#, follow the link in **Problems** and change line 9 to return `100` when `x > 100`. Editing retires the old result. The check mark returns only after verification succeeds for the current code. [VERIFY-MODEL-STATUS] [VERIFY-UI-SOLUTION-EXPLORER] [VERIFY-UI-STATUS]

| Edited | Checking | Proved |
|---|---|---|
| [![Previous result retired](stale.png)](stale.png) | [![Check running](checking.png)](checking.png) | [![Current upper bound proved](proved.png)](proved.png) |

## Know what was checked

| System | Example | Scope |
|---|---|---|
| Lean 4 | [Starter beside F#](lean.png) | Replacing `rfl` with `sorry` makes the proof of `keep` unknown. The F# method has no badge. |
| LeanTesting | [Linked method](fsharp.png) | A source contract links the theorem to F# or C#. Method coverage is C# only. |
| Muro | [Identity equation](muro.png) | The equation proves one case in the model. |
| Osprey | [Percentage bound](osprey.png) | The range applies to the Osprey parameter. |

**Not linked to code** groups standalone proofs. Their badges stay on the proof files. [VERIFY-GENERIC] [VERIFY-INVARIANTS-SOUNDNESS]

## Trace a generated test

Right-click a test in **Test Explorer** and choose **Go to Proof Definition**. Both examples open [the equation on line 5](muro.png). Passing the test leaves the proof count unchanged. [VERIFY-UI-TEST-EXPLORER]

| F# | C# |
|---|---|
| [![F# test context menu](fsharp-tests.png)](fsharp-tests.png) | [![C# test context menu](tests.png)](tests.png) |
