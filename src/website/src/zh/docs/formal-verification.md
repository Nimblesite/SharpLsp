---
layout: layouts/docs.njk
title: 形式化验证
description: "面向 .NET 开发者的形式化验证：证明 C# 或 F# 规则对每一种输入都成立，并在编辑器中与测试和错误一起查看结果。"
lang: zh
---

# 形式化验证

单元测试只检查你想到的输入，而**证明**检查所有可能的输入。SharpLsp 让你为 C# 或 F# 解决方案添加证明，并在编辑器中把结果与编译错误和测试显示在一起。

{% video "formal-verification" %}

## 证明能给你而测试不能给你的

下面是一条用 F# 写的折扣规则，以及你平时会写的那种 xUnit 测试：

```fsharp
let discounted (price: uint64) (percent: uint64) =
    price - price * min percent 100UL / 100UL

[<Theory>]
[<InlineData(1000UL, 10UL)>]
[<InlineData(1000UL, 100UL)>]
let ``a discount never raises a price`` price percent =
    Assert.True(discounted price percent <= price)
```

测试通过了，但它只试了两组数字。其他价格或折扣率下的错误不会被发现。

证明对所有数字做出同样的断言：*对任何价格和任何折扣率，折后价都不会高于原价*。你写下这个断言，一个叫做**证明检查器**的程序会确认它能从规则推出。编译器检查类型时做的事与此类似：它不运行你的代码，而是推断出某种错误不可能发生。

以这种方式检查代码称为**形式化验证**。它适合那些绝不能出错的小规则，例如金额、权限、限额和订单状态。你不需要对整个应用使用它，它也不会取代你的测试。

## UI 的用途

各个证明检查器是独立的工具，有自己的语言和命令行。SharpLsp 替你运行它们，让你不离开代码就能添加证明、查看它是否成立，并在某次修改破坏它时及时得知。在 VS Code 中的流程如下。

### 1. 添加保证

在 C# 或 F# 文件中单击右键，选择**添加保证…**。解决方案资源管理器中的项目和命令面板里也有同一个命令。

<img src="/assets/screenshots/docs/guarantee-menu.webp" alt="Pricing.fs 中 F# 函数 discounted 的右键菜单，突出显示 Add a Guarantee…" width="2400" height="1500">

### 2. 选择证明系统

**证明系统**是一种编写证明的语言，加上读取它的检查器。列表按字母顺序排列，每一项都说明它擅长什么、是否已安装。如果你选择的系统尚未安装，SharpLsp 会为你安装。

<img src="/assets/screenshots/docs/guarantee-systems.webp" alt="按字母顺序排列的证明系统列表：Lean 4、LeanTesting、Muro 和 Osprey，均已安装" width="2400" height="1500">

### 3. 编写你的规则

一个已检查过的小型入门证明会在代码旁边打开。把它换成你自己的规则，以及你想对它做出的承诺，然后保存。此示例使用 Lean 4：

```lean
/-- The rule in Pricing.fs. -/
def discounted (price percent : Nat) : Nat :=
  price - price * min percent 100 / 100

/-- No discount ever raises a price. -/
theorem never_more (price percent : Nat) :
    discounted price percent <= price := Nat.sub_le _ _
```

`def` 是从 F# 抄来的规则。`theorem` 是承诺：折后价不高于原价。最后一个 `:=` 之后的部分是理由，这里用的是 Lean 已经知道的事实：减法不会让数字变大。

<img src="/assets/screenshots/docs/guarantee-proved.webp" alt="Pricing.fs 与旁边标记为 Proved 的 Lean 证明，证明也出现在 Proofs 文件夹和证明资源管理器中" width="2400" height="1500">

结果会显示在四个地方：

- **承诺上方**：显示 `✓ Proved` 或 `✗ Failed`。
- **解决方案资源管理器**：显示在项目 `Proofs` 文件夹中的证明文件上。
- **证明资源管理器**：用通俗的语言列出解决方案中的每一个承诺。
- **状态栏**：统计已证明、失败和未知的数量。

### 4. 看看规则出错时它如何失败

把 `-` 改成 `+` 并保存。现在折扣会抬高价格，因此证明失败，错误会像编译错误一样出现在**问题**面板中。

<img src="/assets/screenshots/docs/guarantee-failed.webp" alt="把减号改成加号后失败的证明，问题面板中显示检查器的错误" width="2400" height="1500">

### 每种结果的含义

- **Proved（已证明）：** 承诺对每一种输入都成立。
- **Failed（失败）：** 检查器拒绝了证明。要么规则有误，要么你给出的理由不足以说明规则正确。
- **Unknown（未知）：** 还没有答案。证明中有缺口，或者检查器超时。SharpLsp 绝不会把它算作已证明。
- **Stale（已过期）：** 你在上次检查之后编辑了文件。保存即可再次检查。

## SharpLsp 如何把 C# 和 F# 与证明系统连接起来

大多数证明系统对 .NET 一无所知。它们读不懂 `Pricing.fs` 或 `Orders.cs`，只检查自己语言的文件。这就在你的代码和证明之间留下了空隙，SharpLsp 用三种方式处理它。

```mermaid
flowchart TD
    code["你的 C# 或 F# 规则"] -->|你抄写规则| proof["证明文件"]
    proof -->|SharpLsp 运行| checker["证明检查器"]
    checker -->|SharpLsp 显示结果| editor["你的编辑器"]
    code -.->|链接报告改动| editor
```

### 把检查器的输出变成编辑器中的结果

保存证明时，SharpLsp 会运行对应的检查器，把输出变成你早已熟悉的错误、对勾和列表。每个证明系统使用相同的界面。错误和代码上方的结果在其他使用 SharpLsp 的编辑器中同样有效。

### 告诉你证明何时只针对副本

证明文件中的规则是你手写的副本，称为**模型**。证明针对的是模型，而不是编译后的代码。如果你改了 F# 却忘了改证明，证明仍会通过。SharpLsp 会把这类证明标记为 **model only, not linked to code**（仅模型，未关联到代码），所以对勾绝不会宣称超出已检查的内容。

模型也可能比真实代码简单。例如，Lean 的 `Nat` 没有最大值，而 `uint64` 会溢出。

### 可以把证明链接到方法

LeanTesting 弥合了其中一部分空隙。你告诉它某个证明针对哪个 C# 或 F# 方法，SharpLsp 就会在该方法上显示这项保证。

<img src="/assets/screenshots/docs/guarantee-linked.webp" alt="标记为 Proved 的 C# 退款方法，证明资源管理器中列出了该方法" width="2400" height="1500">

如果之后有人修改了该方法，在重新审查证明之前，这项保证不再算作已证明。链接能发现代码有改动，但不会替你把 C# 或 F# 翻译成证明。

<img src="/assets/screenshots/docs/guarantee-linked-failed.webp" alt="编辑后的同一方法，因审查证明后代码有改动而标记为 Failed" width="2400" height="1500">

## 证明系统

你可以使用其中任何一个，也可以在同一个解决方案中使用多个。它们按字母顺序排列，因为 SharpLsp 不偏向任何一个。

### Lean 4

一种通用证明语言，拥有庞大的社区和库。你编写规则的模型，并证明关于它的承诺。证明仅针对模型。

了解更多：[Lean 官网](https://lean-lang.org/)和 [Theorem Proving in Lean](https://lean-lang.org/theorem_proving_in_lean4/)。

### LeanTesting

把 C# 和 F# 方法链接到 Lean 4 证明，并在代码改动时报告。对于 C#，它还会显示有多少方法拥有证明。

了解更多：[GitHub 上的 LeanTesting](https://github.com/wieslawsoltes/LeanTesting)。

### Muro

一种用于描述规则以及程序间会话的语言，例如接下来由谁发送哪条消息。它可以从证明生成 xUnit 测试，这需要一个引用 xUnit 的测试项目。这些测试重复的是证明自身的示例，不会调用你的方法。证明仅针对模型。

了解更多：[Muro 官网](https://muro-lang.dev)。

### Osprey

一种编程语言，你可以在普通函数上方写下承诺，例如“结果保持在 0 到 100 之间”。它证明这些承诺成立、函数会结束，并且没有副作用。证明仅针对模型。

了解更多：[Osprey 的形式化验证指南](https://www.ospreylang.dev/docs/proofs/formal-verification/)。

## 设置

SharpLsp 在你保存时检查证明，并在 30 秒后停止检查。两者都可以在 `sharplsp.toml` 中更改：

```toml
[verify]
verify_on_save = true
timeout_secs = 30
```

如果解决方案中没有证明，SharpLsp 不会运行任何检查器。有些证明在检查时可以运行代码，因此在你信任工作区之前，SharpLsp 不会检查它们。所有设置请参阅[配置](/zh/docs/configuration/)。
