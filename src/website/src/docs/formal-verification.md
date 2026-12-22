---
layout: layouts/docs.njk
title: Formal Verification
description: "Formal verification for .NET developers: prove a C# or F# rule holds for every input, and see the result in your editor beside your tests and errors."
---

# Formal Verification

A unit test checks the inputs you thought of. A **proof** checks every input there is. SharpLsp lets you add proofs to a C# or F# solution and shows the results in your editor, next to your compiler errors and tests.

{% video "formal-verification" %}

## What a proof gives you that a test does not

Here is a discount rule in F#, with the kind of xUnit test you already write:

```fsharp
let discounted (price: uint64) (percent: uint64) =
    price - price * min percent 100UL / 100UL

[<Theory>]
[<InlineData(1000UL, 10UL)>]
[<InlineData(1000UL, 100UL)>]
let ``a discount never raises a price`` price percent =
    Assert.True(discounted price percent <= price)
```

The test passes, but it tried two pairs of numbers. A bug at any other price or percent goes unnoticed.

A proof makes the same claim about all of them: *for every price and every percent, the discounted price is never more than the price*. You write the claim down, and a program called a **proof checker** confirms that it follows from the rule. The compiler does something similar when it checks your types: it doesn't run your code, it works out that a mistake is impossible.

Checking code this way is called **formal verification**. It suits small rules that must never be wrong, such as money, permissions, limits and order states. You don't need it for a whole application, and it doesn't replace your tests.

## What the UI is for

Proof checkers are separate tools, with their own languages and command lines. SharpLsp runs them for you, so you can add a proof, see whether it holds, and find out when a change breaks it without leaving your code. In VS Code it works like this.

### 1. Add a guarantee

Right-click in a C# or F# file and choose **Add a Guarantee…**. The same command is on projects in Solution Explorer and in the Command Palette.

<img src="/assets/screenshots/docs/guarantee-menu.webp" alt="The right-click menu on the F# function discounted in Pricing.fs, with Add a Guarantee… highlighted" width="2400" height="1500">

### 2. Pick a proof system

A **proof system** is a language for writing proofs and the checker that reads it. The list is alphabetical, and each entry says what it is good at and whether it is installed. If you pick one that isn't, SharpLsp installs it for you.

<img src="/assets/screenshots/docs/guarantee-systems.webp" alt="The list of proof systems in alphabetical order, Lean 4, LeanTesting, Muro and Osprey, each marked Installed" width="2400" height="1500">

### 3. Write your rule

A small starter proof opens beside your code, already checked. Replace it with your own rule and the promise you want to make about it, then save. This example uses Lean 4:

```lean
/-- The rule in Pricing.fs. -/
def discounted (price percent : Nat) : Nat :=
  price - price * min percent 100 / 100

/-- No discount ever raises a price. -/
theorem never_more (price percent : Nat) :
    discounted price percent <= price := Nat.sub_le _ _
```

`def` is the rule, copied from the F#. `theorem` is the promise: the discounted price is at most the price. The part after the last `:=` is the reason, here a fact Lean already knows: subtracting never makes a number bigger.

<img src="/assets/screenshots/docs/guarantee-proved.webp" alt="Pricing.fs beside its Lean proof, marked Proved, with the proof in the Proofs folder and in Proof Explorer" width="2400" height="1500">

The result shows up in four places:

- **Above the promise**, as `✓ Proved` or `✗ Failed`.
- **In Solution Explorer**, on the proof file in the project's `Proofs` folder.
- **In Proof Explorer**, which lists every promise in the solution in plain words.
- **In the status bar**, which counts what is proved, failed and unknown.

### 4. See it fail when the rule is wrong

Type `+` instead of `-` and save. The discount now raises the price, so the proof fails, and the error appears in the **Problems** panel like a compiler error.

<img src="/assets/screenshots/docs/guarantee-failed.webp" alt="The failed proof after minus became plus, with the checker's error in the Problems panel" width="2400" height="1500">

### What each result means

- **Proved:** the promise holds for every input.
- **Failed:** the checker rejected the proof. Either the rule is wrong, or the reason you gave doesn't show that it is right.
- **Unknown:** there is no answer yet. The proof has a gap, or the checker ran out of time. SharpLsp never counts this as proved.
- **Stale:** you edited the file after the last check. Save it to check again.

## How SharpLsp connects C# and F# to proof systems

Most proof systems have never heard of .NET. They can't read `Pricing.fs` or `Orders.cs`; they only check files in their own language. That leaves a gap between your code and the proof, and SharpLsp deals with it in three ways.

```mermaid
flowchart TD
    code["Your C# or F# rule"] -->|you copy the rule| proof["Proof file"]
    proof -->|SharpLsp runs| checker["Proof checker"]
    checker -->|SharpLsp shows the result| editor["Your editor"]
    code -.->|a link reports changes| editor
```

### It turns checker output into editor results

When you save a proof, SharpLsp runs the right checker and turns its output into errors, ticks and lists you already know how to read. Every proof system uses the same screens. Errors and results above the code also work in other editors that use SharpLsp.

### It tells you when a proof is only about a copy

The rule in the proof file is a copy that you wrote by hand, called a **model**. The proof is about the model, not your compiled code. If you change the F# and forget the proof, the proof still passes. SharpLsp marks these proofs **model only, not linked to code**, so a tick never claims more than was checked.

Models can also be simpler than the real thing. Lean's `Nat` has no largest value, for example, while a `uint64` overflows.

### It can link a proof to a method

LeanTesting closes part of that gap. You tell it which C# or F# method a proof is about, and SharpLsp shows the guarantee on that method.

<img src="/assets/screenshots/docs/guarantee-linked.webp" alt="The C# method Refund marked Proved: A refund is never more than the customer paid. Proof Explorer lists the method" width="2400" height="1500">

If someone later changes the method, the guarantee stops counting as proved until the proof is reviewed. The link spots that the code changed. It doesn't translate C# or F# into a proof for you.

<img src="/assets/screenshots/docs/guarantee-linked-failed.webp" alt="The same C# method after an edit, marked Failed because the code changed since the proof was reviewed" width="2400" height="1500">

## The proof systems

You can use any of these, and more than one in the same solution. They are listed alphabetically because SharpLsp doesn't prefer one.

### Lean 4

A general-purpose proof language with a large community and library. You write a model of your rule and prove promises about it. Proofs are model only.

Learn more: [Lean website](https://lean-lang.org/) and [Theorem Proving in Lean](https://lean-lang.org/theorem_proving_in_lean4/).

### LeanTesting

Links C# and F# methods to Lean 4 proofs and reports when the code changes. For C#, it also shows how many of your methods have a proof.

Learn more: [LeanTesting on GitHub](https://github.com/wieslawsoltes/LeanTesting).

### Muro

A language for rules and for conversations between programs, such as who sends which message next. It can generate xUnit tests from a proof, which need a test project that references xUnit. Those tests repeat the proof's own examples; they don't call your method. Proofs are model only.

Learn more: [Muro website](https://muro-lang.dev).

### Osprey

A programming language where you write promises above ordinary functions, such as "the result stays between 0 and 100". It proves that they hold, that functions finish, and that they have no side effects. Proofs are model only.

Learn more: [Osprey's guide to formal verification](https://www.ospreylang.dev/docs/proofs/formal-verification/).

## Settings

SharpLsp checks proofs when you save, and stops a check after 30 seconds. You can change both in `sharplsp.toml`:

```toml
[verify]
verify_on_save = true
timeout_secs = 30
```

If a solution has no proofs, SharpLsp runs no checkers. Some proofs can run code while they are checked, so SharpLsp won't check those until you trust the workspace. See [Configuration](/docs/configuration/) for every setting.
