---
layout: layouts/blog.njk
title: "VS Code 中的 C# 与 F#：.NET 反编译器与即时加载解决方案"
description: "SharpLsp 0.40–0.41 在 VS Code 中约一秒显示大型 C# 和 F# 解决方案，为转到定义内置 .NET 反编译器，并修复 F# 编译器的内存问题。"
date: 2026-12-14
author: SharpLsp Team
image: /assets/images/blog/csharp-vs-code-decompiled-source-instant-solution-load.webp
imageAlt: "F12 键抬起，露出与三个项目方块相连的源代码。"
lang: zh
tags:
  - posts
  - csharp
  - fsharp
  - dotnet-lsp
  - performance
  - navigation
category: engineering
excerpt: "SharpLsp 0.40 在 VS Code 中立即显示大型解决方案的所有项目，其余部分在后台加载。0.41 在转到定义时反编译 .NET 运行时的真实实现，C# 和 F# 均适用，并让 F# sidecar 不再循环重新加载。"
faq:
  - question: "为什么对 .NET 类型转到定义时显示 throw null？"
    answer: "因为反编译器读取的是项目编译所用的引用程序集，其中没有方法体。SharpLsp 0.41 改为反编译已安装运行时的实现程序集；如果编译器拿到的是 NuGet 包的 ref 程序集，则读取其 lib 程序集，因此你看到的是真实代码。"
  - question: "不用 C# Dev Kit，能在 VS Code 中转到框架或 NuGet 类型的定义吗？"
    answer: "可以。SharpLsp 是 MIT 许可的 C# 和 F# 语言服务器。在框架或 NuGet 符号上按 F12，会打开只读的反编译源码，并按参数选出你调用的重载，定位到其声明。C# 和 F# 都一样。"
  - question: "SharpLsp 在 VS Code 中打开大型 .NET 解决方案有多快？"
    answer: "解决方案资源管理器会立即列出所有项目，每个项目在展开时才加载其符号。在 SharpLsp 自身的 sidecar 解决方案上，树的显示从 111 秒缩短到 1.5 秒；一个 45 个项目的解决方案在上一版本中 400 秒都没有响应，现在 0.4–0.65 秒即可响应。"
  - question: "SharpLsp 在大型解决方案上占用多少内存？"
    answer: "在生成的 80 个项目、2,000 个文件的解决方案上，整个进程树的冷启动峰值从 8.8 GB 降到 1.8–2.6 GB；一个曾超过 10 GB 的 104 个项目解决方案，峰值现在为 1.9 GB。还原只使用一个 MSBuild 节点，在两个解决方案之间切换 30 次也不会残留内存。"
  - question: "SharpLsp 能在 Cursor、VSCodium 和 Zed 中使用吗？"
    answer: "可以。在 VS Code、Cursor、Windsurf 和 VSCodium 中从 VS Code Marketplace 或 Open VSX 安装；在 Zed 和任何支持 LSP 3.17 的编辑器中运行独立服务器。扩展的大部分界面也已翻译为日语和简体中文。"
---

**SharpLsp 0.40** 改变了在 VS Code 中打开解决方案的方式：解决方案资源管理器立即显示所有项目，其余部分在后台加载。**SharpLsp 0.41** 让转到 .NET 框架和 NuGet 代码的定义时显示真实实现，C# 和 F# 都是如此；同时 F# sidecar 不再反复重新加载同一个工作区。

下面所有数字都是在 macOS arm64 上用真实解决方案测得的，并附上了 PR 和 Issue 链接，方便核对。

## 用数字看变化

| 场景 | 之前 | 之后 | 版本 |
|---|---|---|---|
| SharpLsp.Sidecars.sln，解决方案资源管理器树 | 111 秒 | 1.5 秒 | 0.40.0 |
| DataProvider.sln（45 个项目），解决方案资源管理器树 | 400 秒无响应 | 0.4–0.65 秒 | 0.40.0 |
| 80 个项目 × 25 个文件，进程树冷启动峰值内存 | 8.8 GB | 1.8–2.6 GB | 0.40.0 |
| 同一解决方案，宿主内存 | 700 MB | 32 MB | 0.40.0 |
| 104 个项目，峰值内存 | 超过 10 GB 后中止 | 1.9 GB | 0.40.0 |
| 对框架方法转到定义 | `throw null;` | 方法的真实方法体 | 0.41.0 |

## 在 VS Code 中渐进式加载 C# 和 F# 解决方案

在 0.40 之前，打开解决方案时，整个解决方案资源管理器都藏在一个加载图标后面，直到每个项目都还原完毕、每个符号都读取完毕。在 SharpLsp 自身的 sidecar 解决方案上这需要 111 秒，而一个 45 个项目的解决方案根本显示不出树（[#698](https://github.com/Nimblesite/SharpLsp/pull/698)）。

现在树会立即列出所有项目：

- 每个项目显示自己的状态（还原中、已加载或失败），视图标题和状态栏中有进度条；
- 项目的类型和成员在展开时才加载；
- 编译器还原期间，语法功能照常响应；
- 单个项目还原失败不再导致整个打开失败。

内存也随之下降。`dotnet restore` 过去每个核心启动一个 MSBuild 工作进程，在 80 个项目的解决方案上工作进程达到 9 GB；SharpLsp 现在只用一个节点还原。在 macOS 和 Linux 上，sidecar 运行在自己的进程组中，宿主停止或崩溃后不会再留下孤立的 `dotnet restore` 进程。在两个解决方案之间切换 30 次，内存保持平稳。

0.40.1 和 0.40.2 的后续修复让树与解决方案选择始终保持一致（[#707](https://github.com/Nimblesite/SharpLsp/pull/707)、[#710](https://github.com/Nimblesite/SharpLsp/pull/710)、[#712](https://github.com/Nimblesite/SharpLsp/pull/712)）。

## VS Code 转到定义内置 .NET 反编译器

SharpLsp 以元数据源码的形式显示框架和 NuGet 代码：在没有源码的类型上按 F12，会打开一个只读的反编译文件。但在旧版本中对 `JsonSerializer` 按 F12，源码里每个方法体都是 `throw null;`。原因是反编译器读取的是目标包中只含签名的引用程序集（[#391](https://github.com/Nimblesite/SharpLsp/issues/391)）。

SharpLsp 0.41 反编译已安装运行时自己的程序集，因此你读到的是真正运行的代码。在 `lib` 程序集旁附带 `ref` 程序集的 NuGet 包也按同样方式读取。只有找不到实现时，才回退到引用程序集。

定位也更准确。声明通过反编译文件的语法树查找：按符号的种类、名称和声明类型，并按参数选出重载。这取代了原来的文本搜索，后者会选中文件里的第一个重载，还可能落在声明之前写的某次调用上。F# 也获得了与 C# 相同的语法树定位（[#714](https://github.com/Nimblesite/SharpLsp/issues/714)），因为在 SharpLsp 中 F# 优先，而不是排在后面。请参阅[转到定义](/zh/docs/go-to-definition/)。

## F# 编译器内存：不再循环重新加载

在 SharpLsp 自身仓库上进行的 50 分钟会话中，宿主重新打开工作区 19 次，F# sidecar 增长到 2 GB 以上（[#713](https://github.com/Nimblesite/SharpLsp/issues/713)）。两个原因已修复：

- 包含多个解决方案的文件夹会让每次受监视文件的变化都尝试一次无法确定目标的重新加载，因此永远停不下来；现在这些重新加载会停止；
- 内存修剪或工作区重新加载现在会压缩它本应释放的 F# 缓存。

在被引用项目中做了未保存编辑后立即发起的 F# 引用、CodeLens 和层次结构查询，现在会复用缓存的后台引用，而不再重新检查每个读取该项目的未保存文件（[#314](https://github.com/Nimblesite/SharpLsp/issues/314)）。F# Compiler Service 已更新到 43.13.405（[#602](https://github.com/Nimblesite/SharpLsp/issues/602)）。

文件监视也有修复（[#694](https://github.com/Nimblesite/SharpLsp/issues/694)）：在已存在的文件夹中新建的项目现在能被识别，连续的文件事件会合并为一次重新扫描，重新扫描也不再取消所有进行中的请求。

## dotnet test、诊断与语言服务器

- **适用于 xUnit、NUnit 和 MSTest 的测试资源管理器。** `dotnet test` 发现失败后，若生成输出没有变化，就不会再次运行同样失败的发现；连续失败时间隔从 5 秒退避到 60 秒。成功运行或手动刷新会清除退避。
- **诊断优先。** 新编辑的诊断现在可以抢在仍在运行的 CodeLens 请求之前处理，输入时错误随之更新（[#692](https://github.com/Nimblesite/SharpLsp/issues/692)）。
- **模板文件。** 源生成器输出 `#line` 指令的模板语言，可以像 Razor 一样在自己的文件中获得 C# 悬停、补全、转到定义、引用、重命名和诊断（[#619](https://github.com/Nimblesite/SharpLsp/issues/619)）。设置 `sharplsp.templates.extensions`，请参阅[配置](/zh/docs/configuration/)。
- **日语和简体中文。** 新翻译了 29 项命令标题、调试器标签和设置；仍为英文的字符串在 [#715](https://github.com/Nimblesite/SharpLsp/issues/715) 中跟踪。

## 不只是测试，还有证明

这些改动背后的加载逻辑在 CI 中经过形式化验证。Kani 证明了已发布的、负责跟踪待处理预读数量和合并请求的 Rust 代码；Lean 模型证明了进度顺序、解决方案选择、内存上限、进程组归属、监视重新扫描、F# 读取器缓存和测试资源管理器退避。这些修复都附带在真实 `.sln`、`.slnx`、`.csproj` 和 `.fsproj` 文件上运行的端到端测试。

## 新文档：Blazor WebAssembly、dotnet watch 与 .NET 热重载

- [调试](/zh/docs/debugging/)列出了所有启动和附加选项以及异常设置，并说明了调试时和 `dotnet watch` 下的 .NET 热重载。
- [Blazor](/zh/docs/blazor/) 展示了如何启动和调试 Blazor WebAssembly 应用。
- [配置](/zh/docs/configuration/)列出了所有 VS Code 设置。
- 说明了 Build、Rebuild 和 Clean 任务，以及如何在 `tasks.json` 中为其命名。

## 立即试用

从 [VS Code Marketplace 安装 SharpLsp](https://marketplace.visualstudio.com/items?itemName=nimblesite.sharplsp)，或在 Cursor、Windsurf 和 VSCodium 中从 [Open VSX](https://open-vsx.org/extension/nimblesite/sharplsp) 安装。它是 MIT 许可的 C# Dev Kit 替代方案，无需账户，也无需订阅。如遇问题，请在 [GitHub](https://github.com/Nimblesite/SharpLsp/issues) 上报告。
