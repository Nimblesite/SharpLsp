---
layout: layouts/docs.njk
title: 架构
description: "SharpLsp 的工作原理：基于 tree-sitter 解析的 Rust LSP 宿主把 C# 请求路由到 Roslyn sidecar，把 F# 请求路由到 F# Compiler Service sidecar。"
lang: zh
eleventyNavigation:
  key: 架构（中文）
  order: 2
---

# 架构

<img src="/assets/screenshots/docs/architecture.webp" alt="VS Code 中打开了 C# 悬停的 SharpLsp，SharpLsp 日志按悬停请求过滤：一条发往 F# (FCS) sidecar，一条发往 C# (Roslyn) sidecar" width="2400" height="1500">

SharpLsp 将编辑器协议处理与由编译器提供支持的语义分析分离开来。

{% video "architecture" %}

{% include "partials/architecture-diagram.njk" %}

## 第一层 — Rust LSP 宿主

宿主进程负责：

- 通过标准输入输出使用 LSP 3.17 JSON-RPC；
- 全文档文本同步和内存 VFS；
- 使用 tree-sitter 解析：为 C# 和 F# 提供折叠和选择范围，并为 C# 提供文档符号和语法预验证；
- 将请求路由到正确的语言 sidecar；
- sidecar 的启动、健康检查、重启退避和关闭；
- 诊断传递、NuGet 请求处理和性能分析器请求处理。

宿主同时加载 C# 和 F# 的 tree-sitter 语法，因此 F# 的折叠和选择范围同样由语法树提供。F# 文档符号和工作区符号会路由到 FCS；F# 工作区仍在加载时，F# 文档符号由宿主的 tree-sitter 语法提供。

宿主使用 `salsa` 缓存诊断状态以及可取消的语义悬停与导航查询，并通过 `lspkit` 共享配置发现、分帧 sidecar 传输和性能分析器核心。tree-sitter 直接在 Rust 中完成快速语法操作，无需等待 sidecar。

## 第二层 — C# Sidecar

一个长时间运行的 .NET 10 进程承载 Roslyn 和 `MSBuildWorkspace`。它提供 C# 代码补全、悬停信息、诊断、导航、引用查找、重命名、代码操作、语义令牌、内联提示、Code Lens 和层级查询。C# 文档符号和工作区符号则由 Rust 宿主的 tree-sitter 路径生成。

共享的 ICSharpCode.Decompiler 组件可为许多 BCL 和引用程序集中的符号生成“元数据即源码”位置。

## 第三层 — F# Sidecar

另一个独立的 .NET 10 进程承载 `FSharpChecker`。它通过 SharpLsp 自有的项目/选项代码加载 F# 项目信息，并提供 F# 代码补全、悬停信息、签名帮助、诊断、导航、引用查找、重命名、符号、代码操作、语义令牌、内联提示、CodeLens 和层级查询。

sidecar 内部已有 Fantomas 格式化代码，但宿主有意不对其进行路由或声明支持。启用分析器时，FSharpLint 会在每个已检查的文件上运行，并将其 `FLxxxx` 规则作为诊断报告。

## IPC

宿主使用以下机制与每个 sidecar 通信：

- MessagePack 负载；
- Windows 上的命名管道，或 Linux 和 macOS 上的 Unix 域套接字；
- 4 字节小端序长度前缀；
- 带关联标识的请求/响应信封。

sidecar 故障不会导致宿主退出。生命周期管理器会将失败连接标记为不可用、应用重启退避，并在下一个需要该 sidecar 的请求到来时启动替代进程，然后自动重放分析器与诊断配置、重新打开记住的工作区、从 VFS 重放已打开的编辑器缓冲区，并通知编辑器刷新诊断。

## 按语言门控启动与内存占用控制

SharpLsp 只启动工作区真正需要的编译器，并在空闲时控制内存占用：

- **按语言门控启动 sidecar：** 没有 F# 代码就不启动 F# sidecar，没有 C# 代码就不启动 C# sidecar，不含 .NET 代码的工作区两者都不启动。选中的 `.sln` 或 `.slnx` 会检查其列出的项目扩展名，确保跨目录解决方案启动所需的全部编译器；打开缺失语言的文件时会按需延迟启动。
- **空闲时堆压缩：** C# 和 F# sidecar 共享宿主监督的空闲压缩机制。每 30 秒检查一次总分配字节数；自上次压缩以来累计分配达到 256 MB 且最近 30 秒分配低于 16 MB 时，执行一次全代压缩 GC，回收滞留在 Gen 2 中的编译器数据。
- **后台渐进式加载解决方案：** 解决方案资源管理器会立即列出所有项目，只有在项目展开显示时才加载其符号；`sharplsp/loadProgress` 会报告每个项目处于还原中、已加载或失败。还原每次只使用一个 MSBuild 节点，单个项目还原失败也不再导致整个打开失败。
- **单文件 C# 应用共享引用程序集：** `SharedMetadataReferences` 按程序集路径在多个单文件应用间复用同一个 `PortableExecutableReference`（按最后修改时间失效），且编辑未加载的 `.cs` 文件时只解析前导 trivia 来检测指令，避免整文件重解析。

## 请求路由

| 请求类型 | 当前路由 | 示例 |
|---|---|---|
| C# 语法 | Rust + tree-sitter | 文档符号、折叠、选择范围 |
| F# 符号 | F# sidecar + FCS | 文档符号、工作区符号 |
| C# 语义 | C# sidecar + Roslyn | 代码补全、悬停信息、定义、代码操作 |
| F# 语义 | F# sidecar + FCS | 代码补全、悬停信息、定义、签名帮助 |
| 宿主服务 | Rust | 诊断传递、NuGet 编排、性能分析 |

SharpLsp 不声明支持任何一种语言的格式化。C# 请使用 CSharpier，F# 请使用专门的 Fantomas 集成。

项目其他位置列出的延迟值是工程目标，并非针对每个代码库、机器或冷启动状态的保证。
