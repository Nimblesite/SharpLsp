---
layout: layouts/docs.njk
title: 快速入门
description: "在 VS Code、Cursor、Windsurf 或 VSCodium 中安装 SharpLsp：一个扩展即包含 Rust 宿主，以及用于 C# 的 Roslyn 和用于 F# 的 F# Compiler Service sidecar。"
lang: zh
eleventyNavigation:
  key: 快速入门（中文）
  order: 1
---

# SharpLsp 快速入门

SharpLsp 是一个面向 .NET 的开源语言服务器协议实现，由一个 Rust 宿主承载 C# 和 F# 语义引擎。项目正在努力实现媲美 Visual Studio 和 Rider 的工具体验，同时不依赖专有语言服务，也不按席位收费。SharpLsp 仍处于积极开发阶段，目前受支持的编辑器集成是 VS Code。

{% video "getting-started" %}

## 安装

### VS Code

从 [VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=nimblesite.sharplsp) 安装 SharpLsp 扩展；在 Cursor、Windsurf 和 VSCodium 中可从 [Open VSX](https://open-vsx.org/extension/nimblesite/sharplsp) 安装。

VSIX 内含 `sharplsp` 宿主和两个 .NET sidecar。你不需要 Rust 工具链，也不必单独安装 SharpLsp 二进制文件。打开包含 `.sln`、`.slnx`、`.csproj` 或 `.fsproj` 的工作区，或者无论是否打开文件夹，直接打开独立的 .NET 10 单文件 C# 应用（`.cs`）或 F# 脚本（`.fsx`），SharpLsp 只会启动工作区实际需要的编译器 sidecar。

<section class="callout">
  <h2>自动配置 .NET</h2>
  <ul class="requirement-list">
    <li><span class="requirement-icon" aria-hidden="true">.NET</span><div><h3>.NET 10 SDK</h3><p>SharpLsp 需要 SDK 来运行 MSBuild 和编译器服务。激活时，扩展会查找兼容的 SDK，或要求 Microsoft 的 .NET Install Tool 获取一个。语言服务和 F# Interactive 可以使用该 SDK，无需事先将 <code>dotnet</code> 放入 PATH；但构建／测试命令和部分 NuGet 操作仍会按名称启动 <code>dotnet</code>，因此要求它位于 PATH 中。</p></div></li>
  </ul>
</section>

SharpLsp 首次启动时会打开[交互式教程](/zh/docs/tutorial/)：每一步一段短片（先 F#），你同时在自己的编辑器中尝试悬停、补全、转到定义和修复代码。

当前版本包含 C# 和 F# 代码补全、悬停信息、导航、诊断、符号、代码操作、[全部修复与规则强制](/zh/docs/fix-all/)、重命名、语义令牌、内联提示、解决方案工具、NuGet 工作流（含漏洞包修复）、调试和性能分析。面向 .NET Framework 4.6.2–4.8.1 的项目在每个操作系统上都能获得相同的语言功能，在 Windows 上还能在桌面 CLR 上[运行和测试](/zh/blog/dotnet-framework-windows-vs-code/)。部分功能仍不完整；各功能页面记录了它们目前的限制。

### 其他编辑器

服务器会尽可能使用标准 LSP。每次 GitHub 发布都会提供独立服务器归档和 Rider 插件，[Zed](/zh/docs/zed/) 则通过开发扩展运行 SharpLsp。Neovim、Helix 和 Emacs 的打包集成尚未发布。

<p class="next-link"><a href="/zh/docs/tutorial/">下一节：教程 <span aria-hidden="true">→</span></a></p>
