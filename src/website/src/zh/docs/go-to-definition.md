---
layout: layouts/docs.njk
title: 跳转到定义
description: "SharpLsp 的 C# 与 F# 导航：转到定义、查找引用、转到实现和类型定义，框架类型以反编译源代码显示。"
lang: zh
---

<img src="/assets/screenshots/docs/navigation.webp" alt="在 CheckoutPipeline.cs 中对 Product 记录查找所有引用，速览窗口列出了每一处使用" width="2400" height="1500">

# 导航

SharpLsp 为 C# 和 F# 实现了 LSP 导航请求系列。C# 查询通过 Roslyn 搜索已加载的解决方案；F# 查询通过 FCS 搜索已加载的 F# 项目。

{% video "navigation" %}

## 方法

| LSP 方法 | 结果 |
|---|---|
| `textDocument/definition` | 符号的源代码声明 |
| `textDocument/typeDefinition` | 符号类型的声明 |
| `textDocument/declaration` | 与实现位置不同时，返回基类或接口声明 |
| `textDocument/implementation` | C#：具体实现或重写；F#：目前返回选中符号自身的声明 |
| `textDocument/references` | 已加载解决方案或项目中的符号使用位置 |
| `textDocument/documentHighlight` | 当前文档中的使用位置 |

SharpLsp 不会添加导航快捷键。请使用编辑器的标准 LSP 快捷键。

重命名和调用层级使用 sidecar 的语义符号信息，并各自使用独立的 LSP 方法。C# 文档符号和工作区符号由 Rust 宿主与 tree-sitter 提供；F# 工作区符号则通过 FCS 提供。

## 源码范围

- **C#：** 定义、实现、引用和重命名使用由 `MSBuildWorkspace` 加载的 Roslyn 解决方案。
- **F#：** 导航和重命名使用 FCS 项目检查。在当前已加载的 F# 项目中，引用和重命名均为项目范围。实现查找仍为部分支持，目前会回退到选中符号的声明。
- **未保存的文件：** 执行查询前，两个 sidecar 都会收到编辑器缓冲区中的当前内容。

跨语言的“转到定义”可直接跳转到 C# 与 F# 的原始源码，跨语言引用查找也支持从 F# 解析 C# 构造函数调用和字段类型引用。完整的跨语言类型层次结构仍在开发中。

## 元数据即源码

当符号来自 BCL 或引用程序集时，两个 sidecar 都可以使用共享的 ICSharpCode.Decompiler 集成创建只读源码文件，并导航到相应声明。这适用于许多未加载源码文档的框架和 NuGet 符号。

显示的是实现。框架类型从已安装运行时的程序集反编译，而不是从项目编译时使用的引用程序集反编译，因此方法体是真实代码，而不是 `throw null`。同时附带引用程序集和实现程序集的 NuGet 包也按同样的方式读取。在 C# 中，导航会落在代码所调用的那个重载上。

## 失败行为

如果当前位置无法解析为符号，或所需的 sidecar 不可用，导航会返回空位置。注释和字符串预校验基于宿主的 tree-sitter 语法树，目前识别 C# 的注释和字符串节点；F# 位置直接交给 FCS 解析。
