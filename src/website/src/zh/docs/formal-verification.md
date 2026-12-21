---
layout: layouts/docs.njk
title: 形式化验证
description: "在 SharpLsp 中为 F# 和 C# 进行形式化验证：Muro v0.28.23、Lean 4 批量健全性审计、LeanTesting、面向已编译 .dll 的 LeanCIL 以及 C# Sizzle 契约。"
lang: zh
---

# 形式化验证

SharpLsp 为 **F# 和 C#** 项目提供多验证器形式化验证，无任何专有依赖或厂商锁定。工作流、脚手架与生成测试联动均以 F# 为一等公民，所有核心判定与诊断通过标准 LSP 输出，VS Code 及其他编辑器均可直接受益。

> **状态（[#717](https://github.com/Nimblesite/SharpLsp/issues/717)）。** **现已可用：**
> - `.muro` 语法高亮、注释切换与折叠
> - 解决方案资源管理器中的 `Proofs` 文件夹
> - 从 Muro 生成的测试和 LeanTesting `[VerifiesLaw]` 测试 **转到证明定义**
> - **添加形式化验证** 向导
> - `[verify]` 设置（现已接受，引擎发布后生效）
>
> **随 `lsp-verify` 引擎提供：** 运行验证器、判定徽章与诊断，以及下文的 .NET 代码桥接。

## 支持的验证器与 .NET 代码桥接

SharpLsp 严格区分独立的证明语言与将已编译 F# / C# 方法绑定到形式化定理的 **.NET 代码桥接**。

| 工具 | 定位 | 支持语言 | 产物与 CLI |
| --- | --- | --- | --- |
| **[Muro](https://github.com/murolang/muro/releases/tag/v0.28.23)（`v0.28.23`）** | 规范、可执行 `run`、显式 `evidence` 证明与会话／编排协议 | **F# 与 C#**（同时生成两者 xUnit 测试及 Lean 4） | `.muro`、`muro check --json [--fuel N]`、`muro emit --backend fsharp-test` / `--backend csharp-test` / `--backend lean` |
| **Lean 4** | 批量定理检查 + `sorry` / `admit` / 自定义公理健全性审计 | 独立 `.lean` 模型（通过 LeanTesting 或 LeanCIL 桥接到 F#/C#） | `.lean`、`lakefile.toml`、`lean --json`、`lake build` |
| **[LeanTesting](https://github.com/wieslawsoltes/LeanTesting)** | 基于 Lean 4 的代码桥接与差分一致性提供者 | **F# 与 C#** | `leantesting.json`、`laws-manifest.json`、`method_inventory.json`、`method_coverage_baseline.json`、`conformance_vectors.json` |
| **[LeanCIL](https://github.com/NethermindEth/LeanCIL)** | 直接针对已编译 `.dll` CIL 字节码的 Lean 4 证明 | **F# 与 C#** | Release `.dll` + `.lean` 定理 + `verified.json` |
| **[Sizzle](https://github.com/simon-ai-labs/sizzle)** | 通过 LeanCIL 证明的内联 C# `[Rule]` / `[Requires]` / `[Ensures]` / `[Example]` 契约 | **仅限 C#**（`net11.0` Release） | `Sizzle.Sdk` / `Sizzle.Contracts`、`dotnet build -c Release -p:SizzleVerifyOnBuild=true`、`SZ2001`–`SZ40xx` |

### 仅模型证明 vs. 已编译 .NET 代码证明

独立的 `.muro` 或 `.lean` 文件证明的是形式化模型的性质。除非代码桥接（**LeanTesting**、**LeanCIL** 或 **Sizzle**）将定理绑定到已编译的 .NET 方法，否则 SharpLsp 会明确标注为 **仅模型，未关联到 .NET 代码**。

- 通过生成的 xUnit 测试（`muro emit --backend fsharp-test`、`--backend csharp-test` 或 LeanTesting 一致性向量测试）**绝不会**增加形式化方法证明覆盖率。
- 覆盖率分母包含项目中的所有已编译方法（来自 `method_inventory.json` 或程序集），包括尚未证明的方法。
- 仅当判定为 `Proved`、新鲜度为 `Current`、桥接未发生漂移且已验证程序集版本与当前源码一致时，桥接方法才计入已证明数量。

## 健全性优先的判定（Verdict）与新鲜度（Freshness）

SharpLsp 将 **判定（Verdict）** 与 **新鲜度（Freshness）** 严格分离：

- **Verdict：** `Proved`、`Failed` 或 `Unknown(reason)`，其中 `reason` 为 `MissingEvidence`、`Hole`、`AxiomDependency`、`OutOfFuel`、`Timeout`、`Unsupported` 或 `ToolError`。
  - 未填补的空洞（`?`、`sorry`、`admit`）、自定义公理、超时和 fuel 耗尽**绝不会**归类为 `Proved`。
  - `OutOfFuel` 与 `Timeout` 在所有统计、聚合与 CI 门禁中均归为 `Unknown`。
- **Freshness：** `Current`、`Running` 或 `Stale`。
  - 编辑文件会立即将缓存的新鲜度降级为 `Stale`。处于 `Stale` 或 `Running` 状态的证明绝不会显示或计为当前已证明。

## Muro 工作流（F# 优先）

SharpLsp 内置 `.muro` 语法高亮、`--` 注释切换和缩进折叠（基于 Muro `v0.28.23`）。

1. 在 `.fsproj` 或 `.csproj` 旁编写 `.muro` 规范与证明文件。
2. 使用 Muro 检查（`muro check --json --fuel 2000`，默认设置 `MURO_NO_UPDATE_CHECK=1` 避免网络请求）。多方协议冲突会将双方端点映射到诊断的关联位置。
3. 生成 F#（`muro emit Ledger.muro --backend fsharp-test`）或 C#（`--backend csharp-test`）xUnit 测试，或导出 Lean 4 交叉校验文件（`--backend lean`）。每条生成测试都包含 `DisplayName = "<file>:<line> <def>"`，便于从测试资源管理器直接跳回原始 `.muro` 等式所在行。

## .NET 代码桥接

*计划中：这些桥接将随 `lsp-verify` 引擎提供。*

### LeanTesting（支持 F# 与 C#）

在项目旁放置 `leantesting.json` 或 `laws-manifest.json`。SharpLsp 在 Rust 宿主中直接解析 `laws-manifest.json`、`method_inventory.json`、`method_coverage_baseline.json` 与 `conformance_vectors.json`，呈现以下内容：

- 以全部编译方法为分母的 F# / C# 方法证明覆盖率；
- 漂移诊断（`LT0001`–`LT0004`，含方法体与 Lean 定理脱节时的 `LT0002`）；
- 指向 xUnit `[LeanVectors]` / `[VerifiesLaw]` 测试套件的一致性向量链接。

### LeanCIL（支持 F# 与 C#）

LeanCIL 直接验证编译后的 `.dll` CIL 字节码，因此 F# 与 C# 程序集享有完全一致的验证能力。SharpLsp 读取 `verified.json`，校验程序集版本匹配、审计 `sorry` 与自定义公理，并将已证明的 CIL 方法映射回 F#/C# 源码位置。LeanCIL 产出证明而非 SMT 反例。

### Sizzle（仅限 C#）

对于引用 `Sizzle.Sdk` 或 `Sizzle.Contracts` 的 C# `net11.0` Release 项目，SharpLsp 将 Sizzle 诊断映射到 C# 方法范围：

- `SZ2001` / `SZ2002` → `Failed`，仅在 Sizzle 从已编译 DLL 提供具体反例时展示反例见证；
- `SZ3001` → `Unknown (MissingEvidence)`，即使 `-p:SizzleUnproved=true` 将其降级为警告，也绝不视为 `Proved`；
- `SZ40xx` → `Unknown (Unsupported)`。

Sizzle 仅支持 C#，绝不会在 `.fsproj` 或 `.fs` 文件上激活。

## 配置与工作区信任

在 `sharplsp.toml`（见 [配置](/zh/docs/configuration/)）或 VS Code `sharplsp.verify.*` 设置中进行配置：

```toml
[verify]
verifiers = []
verify_on_save = true
timeout_secs = 30
default_fuel = 2000
generate_tests_on_verify = false

[verify.paths]
muro = ""
lean = ""
lake = ""
leantesting = ""
leancil = ""
sizzle = ""
```

- **零开销默认行为：** 当 `verifiers` 为空且工作区不存在证明或清单文件时，SharpLsp 不会启动任何验证器进程。
- **工作区信任：** 所有 `sharplsp.verify.paths.*` 可执行文件路径设置在不受信任的工作区中均受限制，拒绝时返回 `-32015`（`UNTRUSTED_WORKSPACE`）。
