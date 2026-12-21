---
layout: layouts/docs.njk
title: 形式化验证
description: "在 SharpLsp 中为 F# 和 C# 进行形式化验证：在编辑器中检查 Muro v0.28.23 与 Lean 4 证明，查看如实的判定，并生成 xUnit 测试。"
lang: zh
---

# 形式化验证

SharpLsp 为 **F# 和 C#** 项目提供多验证器形式化验证，无任何专有依赖或厂商锁定。工作流、脚手架与生成测试联动均以 F# 为一等公民，所有核心判定与诊断通过标准 LSP 输出，VS Code 及其他编辑器均可直接受益。

SharpLsp 会为您运行 **Muro** 和 **Lean 4**（[#717](https://github.com/Nimblesite/SharpLsp/issues/717)）。所有编辑器均可使用：

- 针对被证伪的证明、空洞和协议不匹配的诊断
- 每个声明上显示判定的 CodeLens
- 验证文件以及生成 F# 或 C# 测试的代码操作
- 保存时重新验证；一旦编辑，旧结果立即标记为 `Stale`

VS Code 还提供证明资源管理器、文件徽章、解决方案资源管理器中的 `Proofs` 文件夹、从生成的测试 **转到证明定义**、`.muro` 语法高亮以及 **添加形式化验证** 向导。

## 支持的验证器

| 工具 | 定位 | 支持语言 | 产物与 CLI |
| --- | --- | --- | --- |
| **[Muro](https://github.com/murolang/muro/releases/tag/v0.28.23)（`v0.28.23`）** | 规范、可执行 `run`、显式 `evidence` 证明与会话／编排协议 | **F# 与 C#**（同时生成两者 xUnit 测试及 Lean 4） | `.muro`、`muro check --json [--fuel N]`、`muro emit --backend fsharp-test` / `--backend csharp-test` / `--backend lean` |
| **Lean 4** | 批量定理检查 + `sorry` / `admit` / 自定义公理健全性审计 | 独立 `.lean` 模型 | `.lean`、`lakefile.toml`、`lean --json`、`lake build` |

### 仅模型证明

`.muro` 或 `.lean` 文件证明的是形式化模型的性质，而不是已编译 .NET 代码的性质。因此 SharpLsp 将所有证明标注为 **仅模型，未关联到代码**。生成的 xUnit 测试通过**绝不会**计为证明。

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
```

- **零开销默认行为：** 当 `verifiers` 为空且工作区不存在证明或清单文件时，SharpLsp 不会启动任何验证器进程。
- **工作区信任：** 所有 `sharplsp.verify.paths.*` 可执行文件路径设置在不受信任的工作区中均受限制，拒绝时返回 `-32015`（`UNTRUSTED_WORKSPACE`）。
