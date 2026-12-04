---
layout: layouts/blog.njk
title: "SharpLsp 0.38：全部修复与规则强制、更轻更快的 .NET LSP"
description: "SharpLsp 0.35–0.38.2 新增 F# 与 C# 全部修复和 .editorconfig 构建强制、NuGet 漏洞包一键修复、按语言门控 sidecar、空闲堆压缩以及更快的 F# 补全和单文件应用。"
date: 2026-12-05
author: SharpLsp Team
image: /assets/images/blog/fix-all-rule-enforcement-smaller-faster-dotnet-lsp.webp
imageAlt: "米白工作室台面上，象牙白陶瓷方块在祖母绿精密标尺旁整齐排列"
lang: zh
tags:
  - posts
  - csharp
  - fsharp
  - dotnet-lsp
  - performance
  - code-actions
  - nuget
  - file-based-apps
category: engineering
excerpt: "从 v0.35 到 v0.38.2，SharpLsp 带来了 F# 与 C# 全部修复及无损 .editorconfig 构建强制、一键 NuGet 漏洞包修复、按语言门控 sidecar、空闲堆压缩和 32 ms 中位延迟的 F# 补全。"
faq:
  - question: "SharpLsp 是否在 VS Code 中支持 .NET 10 单文件 C# 应用？"
    answer: "支持。SharpLsp 0.38.1 无论是否打开文件夹，都能可靠加载独立的 .NET 10 单文件 C# 应用（带或不带 #:package、#:sdk 指令的 .cs 文件），在多个应用间共享引用程序集，且编辑未加载文件时仅解析前导 trivia。"
  - question: "如何在 VS Code 中把 C# 或 F# 代码风格规则强制到 dotnet build？"
    answer: "将光标放在可修复的 F# 或 C# 诊断上，打开快速修复（Ctrl+. 或 Cmd+.），选择 Fix all，指定文档、项目或解决方案范围并选择 Fix and enforce。SharpLsp 会通过无损 CST 写入器更新 .editorconfig，通过 XML DOM 合并 Directory.Build.props，并自动关闭互斥规则。"
  - question: "SharpLsp 如何降低 C# 和 F# 语言服务器的内存占用？"
    answer: "SharpLsp 按语言门控 sidecar 启动（不含 F# 的工作区不启动 F# sidecar，不含 C# 的工作区不启动 Roslyn），在空闲窗口自动对两个 sidecar 执行堆压缩（在 SharpLsp 自身解决方案上将 F# sidecar 稳定内存从 1,087 MB 降至 798 MB），并在单文件 C# 应用间共享元数据引用。"
  - question: "SharpLsp 能否自动修复存在漏洞的 NuGet 包？"
    answer: "可以。SharpLsp 按 MSBuild 审计语义直接在 .fsproj、.csproj、Directory.Packages.props 和共享 .props 文件中报告 NU1901–NU1904 公告。运行 source.fixAll.sharplsp 或 sharplsp.nuget.fixAllVulnerable 会将漏洞包升级到已知安全的最低版本（优先更新父包而非直接锁定），并可将 NU1903 和 NU1904 写入 WarningsAsErrors。"
  - question: "SharpLsp 能否作为开源的 C# Dev Kit 替代品用于 VSCodium、Cursor、Windsurf 和 Zed？"
    answer: "可以。SharpLsp 采用 MIT 许可，没有专有核心或订阅限制。在 VS Code、Cursor、Windsurf 和 VSCodium 中可从 VS Code Marketplace 或 Open VSX 安装扩展，也可在 Zed 或任何支持 LSP 3.17 的编辑器中运行独立 Rust 宿主和 sidecar。"
---

从 **SharpLsp 0.35.0** 到 **0.38.2**，我们交付了两项核心工作流能力——**带构建强制的全部修复（Fix All）** 与 **NuGet 漏洞包一键修复**——并针对 F#（F# Compiler Service）和 C#（Roslyn）两个 sidecar 系统性地压低了每一兆空闲内存和每一毫秒输入延迟。

本文中的每一项数据均实测自 SharpLsp 自身的测试夹具与发布包，每一个缺陷修复都从针对真实 `.sln`、`.slnx`、`.csproj` 和 `.fsproj` 文件的失败端到端测试开始。

## 关键改进数据一览

| 项目 | 改进前 | 改进后 | 版本 |
|---|---|---|---|
| F# 补全延迟（p50） | 172 ms | 32 ms（p95 为 122 ms） | v0.36.0 |
| 单文件应用旁编辑未加载 `.cs`（1.1 MB 文件，Roslyn 5.9.0） | 53 ms / 按键 | 0.002 ms / 按键 | v0.38.1 |
| F# sidecar 稳定内存（SharpLsp sidecar 解决方案） | 1,087 MB | 798 MB（C# 现已共享同一空闲 GC） | v0.36.0–v0.37.0 |
| 单文件 C# 应用元数据引用（209 个应用） | 38,016 个 `MetadataReader`（2.8 GB） | 每个程序集路径共享 1 份引用 | v0.38.0 |
| 单语言或非 .NET 工作区启动的 sidecar | 两个全启动（无 F# 也占约 70 MB） | 仅启动实际存在的语言（无 .NET 则为 0） | v0.38.0 |
| 默认空闲宿主日志 | 约 95% 为 5 秒心跳 ping 与单请求噪音 | 仅记录生命周期与用户操作（`RUST_LOG=debug` 恢复全部） | v0.36.0–v0.38.0 |

## F# 优先：全部修复、`.editorconfig` 严重级别与构建强制

在大型解决方案里逐处修复未使用的 `open` 或显式类型根本无法扩展，而只修复不启用规则又会在下一次提交时立刻回退。SharpLsp 现在为每个支持批量修复的 F# 和 C# 诊断仅提供**一项** `Fix all: <title>…` 代码操作（`sharplsp.fixAll`），避免按范围铺满灯泡菜单。

选中后进入统一流程：选择**所在成员／类型**、**文档**、**项目**或**解决方案**范围，再决定 **Fix only** 还是 **Fix and enforce**。SharpLsp 在可取消的进度条下计算编辑，通过单次原子 `workspace/applyEdit` 应用更改（项目和解决方案范围附带 `needsConfirmation: true` 预览注解），随后重新拉取诊断并报告 `Fixed N occurrences of <rule> in M files; K remain`。

### F# 批量修复与 `.editorconfig` 支持

F# 率先跑通完整管线。SharpLsp 的 F# 分析器（`SLSPF0101`–`SLSPF0103`）现已使用 Roslyn 自身的 `.editorconfig` 求值器读取 `dotnet_diagnostic.<id>.severity`（完整支持 `root = true`、glob 节与 `none`），让编辑器里的严重级别与 `dotnet build` 保持一致。

| 规则 | F# 批量修复 | 构建强制方式 |
|---|---|---|
| `SLSPF0102` | 移除未使用的 `open` | 在 `[*.{fs,fsi,fsx}]` 中写入 `dotnet_diagnostic.SLSPF0102.severity = error` |
| `SLSPF0103` | 简化冗余的限定名称 | 在 `[*.{fs,fsi,fsx}]` 中写入 `dotnet_diagnostic.SLSPF0103.severity = error` |
| `SLSPF0101` | 移除未使用的声明 | `dotnet_diagnostic.SLSPF0101.severity = error`；`sharplsp.toml` `[diagnostics] dead_code = true` |
| `FS1182` | 为未使用的值添加 `_` 前缀 | `Directory.Build.props` `OtherFlags += --warnon:1182`、`WarningsAsErrors += FS1182` |
| `FS0760` | 为 `IDisposable` 添加 `new` | `Directory.Build.props` `WarningsAsErrors += FS0760` |

### C# 全部修复、互斥规则与无损配置写入

所有公开 `FixAllProvider` 的 Roslyn `CodeFixProvider` 均复用同一命令。提升为可见级别的代码风格诊断（`IDE0007`、`IDE0008`、`IDE0160`、`IDE0161`）现在声明为 `quickfix` 类别，悬停快速修复与灯泡菜单都会直接呈现单处修复和全部修复。

启用规则强制时，SharpLsp 会自动关闭互斥规则，确保构建永远不会自相矛盾：

- 强制 `IDE0007`（使用 `var`）会将 `IDE0008`（使用显式类型）设为 `none`，反之亦然。
- 强制 `IDE0161`（文件范围命名空间）会将 `IDE0160`（块范围命名空间）设为 `none`，反之亦然。
- 强制 `IDE0003`（移除 `this.`）会将 `IDE0009`（要求 `this.`）设为 `none`。

配置文件的更新绝不使用字符串拼接或正则表达式。`.editorconfig` 通过无损 CST 写入器修改，完整保留注释、键顺序、BOM、CRLF 换行符及无关配置；`Directory.Build.props` 则通过 XML DOM 合并列表属性（`WarningsAsErrors`、`OtherFlags`、`EnforceCodeStyleInBuild`）。如果现有配置文件无法读取，强制流程会拒绝覆盖。

如果只想在保存时自动执行不改写规则的文档范围修复，可配置 `source.fixAll.sharplsp`（已按修复键去重）：

```json
{
  "editor.codeActionsOnSave": {
    "source.fixAll.sharplsp": "explicit"
  }
}
```

完整规则表请参阅[全部修复与规则强制](/zh/docs/fix-all/)和[重构与代码操作](/zh/docs/refactoring/)。

## NuGet 漏洞包诊断与一键升级

安全公告应该出现在编辑依赖项的当下，而不是等推送后才在 CI 日志里看到。SharpLsp 现已按 MSBuild 审计语义（最后一个无条件赋值、项目优先于 props）直接在 `.fsproj`、`.csproj`、`Directory.Packages.props` 及共享 `.props` 文件中报告 NuGet 漏洞诊断（`NU1901`–`NU1904`）。

默认情况下，critical（`NU1904`）和 high（`NU1903`）显示为红色错误，moderate（`NU1902`）为警告，low（`NU1901`）为信息。可在 `sharplsp.toml` 中自定义映射：

```toml
[nuget.vulnerabilities]
critical = "error"
high = "error"
moderate = "warning"
low = "information"
enforce_in_build = false
```

运行 `source.fixAll.sharplsp` 或 `sharplsp.nuget.fixAllVulnerable` 会将项目或解决方案中所有存在漏洞的包升级至已知安全的最低版本——优先升级父包而非直接锁定传递依赖——并可选择将 `NU1903;NU1904` 写入 `Directory.Build.props` 的 `WarningsAsErrors`。请参阅 [NuGet 包管理器](/zh/docs/nuget/)和[配置](/zh/docs/configuration/)。

## 压低 .NET 语言服务器内存：按语言门控 sidecar 与空闲堆压缩

语言服务器通常会全天候运行，甚至同时服务三四个编辑器窗口。v0.37.0 和 v0.38.0 中的两项改动直接降低了稳态内存占用。

### 不启动无用的编译器进程

我们在真实开发机上同时打开三个 VS Code 窗口（含不含 F# 的仓库）实测发现，此前每个窗口都会同时启动 C# 和 F# 两个 sidecar，在零 F# 代码的工作区里为闲置的 F# 进程白白消耗约 70 MB。导致误启动的四条路径——启动时急切打开、非 .NET 文件路由（`.md`、`.rs`、`.json`）、冷启动跨语言回退、以及工作区诊断枚举——现已全部治理。

现在这四条路径均按语言门控：

- **没有 F# 代码就不启动 F# sidecar；没有 C# 代码就不启动 C# sidecar。** 不含 `.NET` 代码的工作区两者都不启动。
- **跨目录解决方案依然完整加载。** 选中或配置 `.sln`、`.slnx` 时，SharpLsp 会先检查其中列出的项目扩展名，即使解决方案文件位于纯 C# 目录而引用了 `../lib/Lib.fsproj`，也会同时启动两个编译器。
- **按需延迟启动依然即时。** 打开此前不存在该语言的 `.fsx` 或 `.cs` 文件时，对应 sidecar 会按需启动；切换解决方案时也会干净清除前一个解决方案的诊断。

### 双 sidecar 共享空闲时堆压缩

加载并预热解决方案后，Gen 2 会滞留大量失效的编译器数据结构，而空闲状态的语言服务器本身不会分配足够内存来触发全代压缩 GC。现在 F# 和 C# sidecar 共享统一的 `QuietCompaction`：每 30 秒检查一次总分配字节数，只要自上次压缩以来累计分配至少 256 MB 且最近 30 秒分配低于 16 MB，就会执行一次全代阻塞式压缩 GC。

在 SharpLsp 自身的 sidecar 解决方案上，F# sidecar 稳定内存从 **1,087 MB 降至 798 MB**，v0.37.0 已把这套共享压缩机制同样带给 C# Roslyn sidecar。关于宿主监督、Salsa 缓存和崩溃自动会话恢复，请参阅[架构](/zh/docs/architecture/)。

## .NET 10 单文件 C# 应用：告别内存暴涨与按键卡顿

.NET 10 单文件应用允许直接运行带有 `#:package` 和 `#:sdk` 指令的独立 `.cs` 文件，无需 `.csproj` 样板。在 v0.38.0 和 v0.38.1 中，我们解决了它的三项关键扩展性与可靠性问题：

- **共享引用程序集。** 此前每个就绪的单文件应用都持有各自私有的引用包副本——性能分析器在 **209 个应用上测出 38,016 个 `MetadataReader` 和 2.8 GB 内存**。`SharedMetadataReferences` 现在按程序集路径共享同一份 `PortableExecutableReference`（按最后修改时间失效）。
- **无论是否打开文件夹都可靠加载。** 打开不含项目的文件夹或在不打开文件夹时打开多个单文件，现在都会完整加载每个单文件应用；选错不可读文件不会破坏后续应用，在旁打开项目源码文件也不会顶掉已选中的单文件应用。
- **仅解析前导 trivia 检测指令（53 ms → 0.002 ms）。** 此前在单文件应用旁编辑未加载的 `.cs` 文件时，每次按键都会为了检查 shebang 或 `#:` 指令而整文件重解析。由于这些指令仅在首个词法标记之前有效，SharpLsp 现改为调用 `SyntaxFactory.ParseLeadingTrivia`——依然基于真实的 Roslyn 语法树，将 1.1 MB 源码上的单次按键耗时从 **53 ms 降至 0.002 ms**。

## 更快的 F# 响应与更稳的日常体验

v0.35 到 v0.38.2 之间还修复了一批隐蔽的卡顿与边界问题：

- **F# 补全 p50 从 172 ms 降至 32 ms。** 在交给 FCS 之前先按已输入前缀过滤未打开命名空间的实体，将中位补全延迟降到 32 ms（p95 为 122 ms）。
- **消除未检查 F# 项目的编辑卡死（v0.38.2）。** 此前编辑 FCS 尚未检查过的 F# 项目文件时，会在请求处理线程上同步构建该项目的增量构建器（Windows CI 上最长阻塞 120 秒）。现在编辑只会失效检查器已持有的构建，后续检查会直接读取最新编辑器缓冲区。
- **F# ↔ C# 跨语言准确度提升。** 跨语言引用查找现已支持从 F# 解析 C# 构造函数调用和字段类型引用，跨语言死代码检查也不会误报被另一种语言使用的符号。
- **默认日志更安静。** 5 秒健康检查 ping（约占空闲日志 95%）、单文档打开/修改事件以及性能分析器进程轮询均移至 `debug`/`warn`（`info,salsa=warn,lsp_profiler::process=warn`）。需要详细追踪时设置 `RUST_LOG=debug`（或 VS Code 中的 `sharplsp.logging.level`）即可。
- **更干净的日常工作流。** 移出工作区的源码文件夹会自动清除过时诊断；从命令面板调用 `sharplsp.openSolution` 会打开文件选择器；`$sharplsp-msCompile` 问题匹配器归属 `sharplsp-build`，不再残留陈旧的 `cpp(IDE0007)` 波浪线；文件监视器触发的重载也不会在应用前使刚生成的代码操作失效。

## FAQ

**SharpLsp 是否在 VS Code 中支持 .NET 10 单文件 C# 应用？** 支持。SharpLsp 0.38.1 无论是否打开文件夹，都能可靠加载独立的 .NET 10 单文件 C# 应用（带或不带 `#:package`、`#:sdk` 指令的 `.cs` 文件），在多个应用间共享引用程序集，且编辑未加载文件时仅解析前导 trivia。

**如何在 VS Code 中把 C# 或 F# 代码风格规则强制到 `dotnet build`？** 将光标放在可修复的 F# 或 C# 诊断上，打开快速修复（`Ctrl+.` 或 `Cmd+.`），选择 **Fix all**，指定文档、项目或解决方案范围并选择 **Fix and enforce**。SharpLsp 会通过无损 CST 写入器更新 `.editorconfig`，通过 XML DOM 合并 `Directory.Build.props`，并自动关闭互斥规则。

**SharpLsp 如何降低 C# 和 F# 语言服务器的内存占用？** SharpLsp 按语言门控 sidecar 启动（不含 F# 的工作区不启动 F# sidecar，不含 C# 的工作区不启动 Roslyn），在空闲窗口自动对两个 sidecar 执行堆压缩（在 SharpLsp 自身解决方案上将 F# sidecar 稳定内存从 1,087 MB 降至 798 MB），并在单文件 C# 应用间共享元数据引用。

**SharpLsp 能否自动修复存在漏洞的 NuGet 包？** 可以。SharpLsp 按 MSBuild 审计语义直接在 `.fsproj`、`.csproj`、`Directory.Packages.props` 和共享 `.props` 文件中报告 `NU1901`–`NU1904` 公告。运行 `source.fixAll.sharplsp` 或 `sharplsp.nuget.fixAllVulnerable` 会将漏洞包升级到已知安全的最低版本（优先更新父包而非直接锁定），并可将 `NU1903` 和 `NU1904` 写入 `WarningsAsErrors`。

**SharpLsp 能否作为开源的 C# Dev Kit 替代品用于 VSCodium、Cursor、Windsurf 和 Zed？** 可以。SharpLsp 采用 MIT 许可，没有专有核心或订阅限制。在 VS Code、Cursor、Windsurf 和 VSCodium 中可从 VS Code Marketplace 或 Open VSX 安装扩展，也可在 Zed 或任何支持 LSP 3.17 的编辑器中运行独立 Rust 宿主和 sidecar。

## 立即体验 SharpLsp 0.38.2

从 [VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=nimblesite.sharplsp) 或 Cursor、Windsurf、VSCodium 的 [Open VSX](https://open-vsx.org/extension/nimblesite/sharplsp) 安装或更新 SharpLsp，或前往 [GitHub Releases](https://github.com/Nimblesite/SharpLsp/releases) 下载独立二进制文件与 Rider 插件。阅读[全部修复与规则强制指南](/zh/docs/fix-all/)快速上手；如果你的解决方案遇到任何问题，欢迎[提交 Issue](https://github.com/Nimblesite/SharpLsp/issues)。
