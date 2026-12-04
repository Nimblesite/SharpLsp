---
layout: layouts/docs.njk
title: 全部修复与规则强制
description: "在成员、文档、项目或解决方案范围内一键修复所有 F# 与 C# 代码风格或 NuGet 漏洞诊断，并在 dotnet build 中强制执行规则。"
lang: zh
eleventyNavigation:
  key: 全部修复与规则强制（中文）
  order: 8
---

# 全部修复与规则强制

在成员、类型、文档、项目或整个解决方案范围内一步应用快速修复，并可选择强制执行对应规则，使修复后的代码风格在编辑器和 `dotnet build` 中同时生效。

每个支持批量修复的操作只会在代码操作菜单中显示一项 **Fix all: &lt;title&gt;…**，执行 `sharplsp.fixAll`。宿主会询问修复范围以及是否强制执行规则，在可取消的进度条下计算编辑，通过单次原子工作区编辑应用更改，并重新拉取诊断来报告已修复的数量与剩余项。

## 支持的范围

| 范围 | F# 引擎（FCS） | C# 引擎（Roslyn） |
|---|---|---|
| 所在成员／类型 | 外层绑定或类型的 AST 范围 | `FixAllScope.ContainingMember` / `ContainingType` |
| 文档 | 当前文件中的所有命中项 | `FixAllScope.Document` |
| 项目 | 所属 `FSharpProjectOptions` 中的所有文件 | `FixAllScope.Project` |
| 解决方案 | 已加载解决方案中的所有 F# 项目 | `FixAllScope.Solution` |

仅会提供底层提供程序支持的范围。项目级和解决方案级编辑附带 `needsConfirmation: true` 更改注解，支持重构预览的编辑器可以统一检查或原子撤销所有更改。

## F# 批量修复

| 规则 | 修复动作 | 构建强制方式 |
|---|---|---|
| `SLSPF0102` | 移除未使用的 `open` | 在 `[*.{fs,fsi,fsx}]` 中写入 `dotnet_diagnostic.SLSPF0102.severity = error` |
| `SLSPF0103` | 简化冗余的限定名称 | 在 `[*.{fs,fsi,fsx}]` 中写入 `dotnet_diagnostic.SLSPF0103.severity = error` |
| `SLSPF0101` | 移除未使用的声明 | `dotnet_diagnostic.SLSPF0101.severity = error`；`sharplsp.toml` `[diagnostics] dead_code = true` |
| `FS1182` | 为未使用的值添加 `_` 前缀 | `Directory.Build.props` `OtherFlags += --warnon:1182`、`WarningsAsErrors += FS1182` |
| `FS0760` | 为 `IDisposable` 添加 `new` | `Directory.Build.props` `WarningsAsErrors += FS0760` |

F# 分析器规则（`SLSPF0101`–`SLSPF0103`）直接从 `.editorconfig` 读取 `dotnet_diagnostic.<id>.severity`（支持 `root = true`、glob 和 `none`），因此强制启用 `SLSPF0102` 后，后续新增的未使用 `open` 会立刻显示为错误。

## C# 全部修复与互斥规则

每个公开 `FixAllProvider` 的 Roslyn `CodeFixProvider` 都在其支持的范围内提供全部修复。提升为可见级别的风格诊断（`IDE0007`、`IDE0008`、`IDE0160`、`IDE0161`）使用 `quickfix` 类别，因此悬停快速修复和灯泡菜单都会直接提供单处修复与全部修复。选择 **Fix and enforce** 时，SharpLsp 会写入风格选项、将诊断提升为 `error`、在 `Directory.Build.props` 中设置 `<EnforceCodeStyleInBuild>true</EnforceCodeStyleInBuild>`，并自动禁用互斥规则：

- 强制 `IDE0007`（使用 `var`）会将 `IDE0008`（使用显式类型）设为 `none`，反之亦然。
- 强制 `IDE0161`（文件范围命名空间）会将 `IDE0160`（块范围命名空间）设为 `none`，反之亦然。
- 强制 `IDE0003`（移除 `this.`）会将 `IDE0009`（要求 `this.`）设为 `none`。

SharpLsp 通过无损 `.editorconfig` CST 写入器保留原有注释、顺序、BOM、CRLF 换行符及无关配置项，并通过 XML DOM 合并 `Directory.Build.props` 中的列表属性（`WarningsAsErrors`、`OtherFlags`），而非整文件覆盖。如果现有配置文件无法读取，强制操作会拒绝覆盖。

## 存在漏洞的 NuGet 包

在 `.fsproj`、`.csproj`、`Directory.Packages.props` 及共享 `.props` 文件中，`source.fixAll.sharplsp` 和 `sharplsp.nuget.fixAllVulnerable` 会将项目或解决方案中所有存在漏洞的包更新到已知安全的最低版本（优先更新父包而非直接或集中锁定版本）。选择 **and enforce in build** 会将 `NU1903;NU1904` 写入 `Directory.Build.props` 的 `WarningsAsErrors`，并在 `sharplsp.toml` 中设置 `[nuget.vulnerabilities] enforce_in_build = true`。严重级别配置请参阅 [NuGet 包管理器](/zh/docs/nuget/)和[诊断](/zh/docs/diagnostics/)。

## 保存时自动修复

可以在编辑器中配置保存时运行 `source.fixAll.sharplsp`，仅执行不修改规则配置的文档范围修复（按修复键去重为单一操作）：

```json
{
  "editor.codeActionsOnSave": {
    "source.fixAll.sharplsp": "explicit"
  }
}
```

单处快速修复与重构快捷键请参阅[重构与代码操作](/zh/docs/refactoring/)。
