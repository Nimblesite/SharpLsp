---
layout: layouts/docs.njk
title: 形式化验证
description: "SharpLsp 中面向 F# 与 C# 的统一通用形式化验证 UI：平等支持 Lean 4、LeanTesting、Muro、Osprey 等多种证明系统，不偏向任何一家。"
lang: zh
---

# 形式化验证

SharpLsp 为 **F# 与 C#** 项目提供**统一的通用形式化验证 UI**，无任何专有依赖或厂商锁定。它支持多种证明语言与验证系统且**不偏向任何一种**：所有系统共用相同的向导、证明资源管理器、解决方案资源管理器 `Proofs` 文件夹、诊断、CodeLens 判定与**转到证明定义**工作流（[#717](https://github.com/Nimblesite/SharpLsp/issues/717)）。

{% video "formal-verification" %}

所有 LSP 编辑器均可获得：

- 针对被证伪的证明、未填补空洞、自定义公理、漂移与协议不匹配的诊断
- 声明上的判定 CodeLens 以及代码与证明之间的跳转
- 验证文件以及（在系统支持时）生成 F# 或 C# 测试的代码操作
- 保存时重新验证，一旦编辑即将缓存结果立即标记为 `Stale`

VS Code 还提供证明资源管理器、文件徽章、解决方案资源管理器中的 `Proofs` 文件夹、测试资源管理器中的**转到证明定义**以及**添加保证…**向导。

## 支持的证明系统（A–Z）

首个版本按字母顺序平等支持以下四种证明系统。接下来是 **Coq（Rocq）**，随后依次接入 LeanCIL、Sizzle、Dafny、F\*、CsVerify 等——新增系统只需在宿主端添加一个后端，**无需修改任何编辑器**。

| 系统 | 定位 | F# 与 C# 集成 | 文件与 CLI |
| --- | --- | --- | --- |
| **[Lean 4](https://lean-lang.org/)** | 支持批量定理检查与健全性审计的依值类型定理证明器 | F# / C# 项目旁的独立 `.lean` 模型（未桥接时标注为*仅模型*） | `.lean`、`lakefile.toml`、`lean --json`、`lake build` |
| **[LeanTesting](https://github.com/wieslawsoltes/LeanTesting)** | 连接 .NET 方法与 Lean 4 定理的代码桥接与差分一致性提供程序 | 将 F# 与 C# 方法关联到 Lean 定理；提供 C# 方法证明覆盖率、`LT0001`–`LT0004` 漂移诊断与 xUnit 一致性测试（清单仅扫描 `*.cs`） | `leantesting.json`、`laws-manifest.json`、`method_inventory.json`、`conformance_vectors.json` |
| **[Muro](https://muro-lang.dev)** | 独立规范、可执行 `run`、显式 `evidence` 与会话／编排协议验证器 | 生成 F# / C# xUnit 测试（通过 `DisplayName` 跳回证明行）与 Lean 4 交叉检查（模型证明标注为*仅模型*） | `.muro`、`muro.toml`、`muro check --json`、`muro emit --backend fsharp-test` / `csharp-test` / `lean` |
| **[Osprey](https://www.ospreylang.dev/docs/proofs/formal-verification/)** | `@bound` / `@requires` / `@ensures` 保证（`types=bounded`）与 `theorem` 证明（`types=dependent`） | 与 F# / C# 项目并列的独立 Osprey 证明（归于*未关联到代码*，暂不支持测试生成） | `.osp`、`.ospml`、`osprey.toml`、`osprey <project> --check` |

### Lean 4

- **定位：** 批量定理检查，附带 `sorry`、`admit` 与自定义公理健全性审计。
- **.NET 集成：** 在 F# 与 C# 项目旁证明独立模型与状态机，并可与代码桥接工具配合将定理绑定到 .NET 实现。
- **文件与 CLI：** `.lean`、`lakefile.toml` / `lakefile.lean`，通过 `lean --json` 与 `lake build` 检查。

### LeanTesting

- **定位：** 使 .NET 代码与 Lean 4 证明套件保持同步的代码桥接与差分一致性提供程序。
- **.NET 集成：** 通过 `[LeanLaw]`、`[LeanVectors]`、`[VerifiesLaw]` 追踪 C# 方法证明覆盖率，报告 `LT0001`–`LT0004` 漂移诊断，并在测试资源管理器中关联一致性测试（清单仅读取 `*.cs`）。
- **文件与 CLI：** `leantesting.json`、`laws-manifest.json`、`method_inventory.json`、`conformance_vectors.json`。

### Muro

- **定位：** 独立规范、可执行 `run`、显式 `evidence` 与多方会话／编排协议检查器。
- **.NET 集成：** 生成带有 `DisplayName = "<file>:<line> <def>"` 的 F# 与 C# xUnit 测试，便于测试资源管理器直接跳回原始证明行；内置 `.muro` 语法高亮、`--` 注释与折叠。
- **文件与 CLI：** `.muro`、`muro.toml`、`muro check --json`（设置 `MURO_NO_UPDATE_CHECK=1`）、`muro emit --backend fsharp-test` / `csharp-test` / `lean`。

### Osprey

- **定位：** 由 Osprey 证明内核校验的内置[保证](https://www.ospreylang.dev/docs/guarantees/)（`types=bounded` 下的 `@bound`、`@requires`、`@ensures`）与[形式化验证证明](https://www.ospreylang.dev/docs/proofs/formal-verification/)（`types=dependent` 下的 `theorem`）。
- **.NET 集成：** 与 F# 和 C# 项目共用同一套证明资源管理器、解决方案资源管理器 `Proofs` 文件夹、诊断与 CodeLens 工作流（目前列在*未关联到代码*下，暂不生成测试）。
- **文件与 CLI：** `.osp`、`.ospml` 以及最近的 `osprey.toml`，通过 `osprey <project> --check` 验证。

## 所有系统统一的通用工作流

1. 从命令面板、C# 或 F# 编辑器右键菜单、解决方案资源管理器或证明资源管理器运行 **SharpLsp: 添加保证…**。
2. 若未在项目或已打开文件上触发（且解决方案包含多个项目），选择一个 F# 或 C# 项目（F# 项目排在前面）。
3. 从按字母顺序严格排列的中立列表中选择 **1 个**证明系统（不预选任何系统）。每一项都会标明其检查器是已安装（**Installed**）、会自动安装（**Installs automatically**），还是不支持你的计算机（**Not available**）。
4. 宿主在不覆盖现有文件的前提下将起始证明写入该项目目录，更新 `sharplsp.toml` 中的 `[verify]`，在代码旁打开证明并运行首次检查。如果缺少检查器，会先下载并安装，过程中显示进度且可以取消。

### 仅模型证明与代码桥接

独立证明文件验证的是形式化模型的性质，而非已编译 .NET 代码的性质。未关联代码的证明会标注为**仅模型，未关联到代码**。生成的测试通过**绝不会**计为形式化证明，也不会增加 .NET 方法的证明覆盖率。

## 健全性优先的判定（Verdict）与新鲜度（Freshness）

SharpLsp 将**判定（Verdict）**与**新鲜度（Freshness）**严格分离：

- **Verdict：** `Proved`、`Failed` 或 `Unknown(reason)`，其中 `reason` 为 `MissingEvidence`、`Hole`、`AxiomDependency`、`OutOfFuel`、`Timeout`、`Unsupported` 或 `ToolError`。
  - 未填补空洞（`?`、`sorry`、`admit`）、自定义公理、超时和 fuel 耗尽**绝不会**归类为 `Proved`。
  - `OutOfFuel` 与 `Timeout` 在所有统计、聚合与 CI 门禁中均归入 `Unknown`。
- **Freshness：** `Current`、`Running` 或 `Stale`。
  - 编辑文件会立即将缓存的新鲜度降级为 `Stale`。处于 `Stale` 或 `Running` 状态的证明绝不会显示或计为当前已证明。

## 配置与工作区信任

`sharplsp.toml`（见[配置](/zh/docs/configuration/)）与 VS Code 的 `sharplsp.verify.*` 共享设置平等适用于所有已注册的证明系统。仅限单一系统的选项应放在该系统自身的配置文件中，或置于 `[verify.options.<id>]` 下。

```toml
[verify]
verifiers = []
verify_on_save = true
timeout_secs = 30
install_tools = true

[verify.paths]
# 将任意工具名称映射到可执行文件路径；未列出的工具从 PATH 中查找。
```

- **零开销默认行为：** 当 `verifiers` 为空且工作区不存在匹配的证明或清单文件时，SharpLsp 不会启动任何验证器进程。
- **自动安装：** 当检查器被需要但缺失时，SharpLsp 会将固定版本安装到自己的文件夹中，并在运行任何内容之前验证其 SHA-256。它不会更改 `PATH` 或 shell 配置文件，`PATH` 或 `[verify.paths]` 中你自己的工具始终优先。若要自行安装检查器，请设置 `install_tools = false` 或关闭 `sharplsp.verify.installTools`。不受信任的工作区绝不会安装任何内容。LeanTesting 是 .NET 工具，需要 .NET SDK。
- **工作区信任：** `sharplsp.verify.paths` 在不受信任的工作区中受到限制，若由不受信任的仓库提供，将以 `-32015`（`UNTRUSTED_WORKSPACE`）拒绝。
