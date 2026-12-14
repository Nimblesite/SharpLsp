---
layout: layouts/docs.njk
lang: zh
title: "在同一会话中调试 C# 和 F#"
description: "使用 SharpLsp 在 VS Code 中联合调试 C# 与 F#：配置 launch.json、设置断点、从 C# 单步进入 F# 库，并启用 Just My Code 检查局部变量。"
---

# 在同一会话中调试 C# 和 F#

从 C# 调用方进入 F# 库，再在同一调试会话中返回。视频使用 .NET 10 和真实的 VS Code，配有英语旁白和字幕。

{% video "debugging" %}

打开两个项目的共同父目录，运行 `dotnet build Checkout/Checkout.csproj`。将以下配置保存为 `.vscode/launch.json`，并将 `program` 改为应用的 Debug 程序集路径。

```json
{
  "version": "0.2.0",
  "configurations": [
    {
      "name": "C# + F# checkout",
      "type": "sharplsp-coreclr",
      "request": "launch",
      "program": "${workspaceFolder}/Checkout/bin/Debug/net10.0/Checkout.dll",
      "cwd": "${workspaceFolder}",
      "console": "internalConsole",
      "justMyCode": true,
      "stopAtEntry": false
    }
  ]
}
```

1. 在 C# 调用 F# 的行上按 **F9**，再按 **F5** 启动。
2. 在 **Variables > Locals** 和 **Watch** 中查看值。
3. 按 **F11** 进入 F#，按 **F10** 逐条执行语句。
4. 按 **Shift+F11** 返回 C#，按 **F5** 继续运行。

## 启动选项

`"request": "launch"` 的 `sharplsp-coreclr` 配置支持以下选项。只有 `program` 是必填的。

| 选项 | 默认值 | 作用 |
|---|---|---|
| `program` |  | 要调试的 .NET 程序集的路径 |
| `args` | `[]` | 命令行参数 |
| `cwd` |  | 工作目录 |
| `env` |  | 环境变量 |
| `stopAtEntry` | `false` | 在入口点处中断 |
| `console` | `integratedTerminal` | 程序的控制台输出和输入的去向：`internalConsole`、`integratedTerminal` 或 `externalTerminal` |
| `justMyCode` | `true` | 将单步执行和断点限制在你自己的代码内 |
| `hotReload` | `false` | 无需重启即可将源代码编辑应用到正在运行的进程 |
| `requireExactSource` | `true` | 仅当源代码与已加载的符号匹配时才绑定断点 |
| `symbolOptions` |  | 查找调试符号的位置：`searchPaths` 和 `searchMicrosoftSymbolServer` |
| `exceptionPolicy` | `sharplsp.toml` 中的 `[debug.exceptions]` | 本次会话中哪些异常会暂停。参见[配置](/zh/docs/configuration/) |

要调试已在运行的进程，请使用 `"request": "attach"` 并指定其 `processId`。附加配置还支持 `justMyCode` 和 `exceptionPolicy`。

## 热重载

在启动配置中设置 `"hotReload": true`。会话运行期间，保存被调试项目中的 C# 或 Razor 文件，就会把编辑应用到正在运行的进程，之后的调用将执行新代码。SharpLsp 使用 [.NET 热重载](https://learn.microsoft.com/zh-cn/dotnet/core/tools/dotnet-watch#hot-reload)，因此在 Windows、macOS 和 Linux 上表现一致。

| 编辑 | 无需重启即可应用 |
|---|---|
| 更改方法体 | 是 |
| 添加方法、静态字段或非泛型类 | 是（.NET 8 及更高版本） |
| 更改方法签名 | 否 |
| 添加或移除泛型类型参数 | 否 |
| 更改 lambda 捕获的变量 | 否 |
| 更改类型的基类或接口 | 否 |

无法应用的编辑会报告原因，需要重启才能生效。

不使用调试器时，**SharpLsp: 启动热重载 (dotnet watch)** 会在终端中运行 `dotnet watch`，**停止热重载** 则将其结束。

## 生成任务

SharpLsp 在 **Tasks: Run Task** 中添加 **Build**、**Rebuild** 和 **Clean**。它们都在终端中运行 `dotnet`，并在“问题”面板中列出编译错误。要在 `.vscode/tasks.json` 中引用其中一个（例如用作 `preLaunchTask`），请使用 `sharplsp-build` 类型，并将 `command` 设为 `build`、`rebuild` 或 `clean`：

```json
{
  "version": "2.0.0",
  "tasks": [
    {
      "type": "sharplsp-build",
      "command": "build",
      "label": "build"
    }
  ]
}
```

如果断点未命中，请使用 Debug 配置重新构建，并将 `.pdb` 文件保留在程序集旁。将 `cwd` 设为两个项目的共同根目录。视频使用本地构建的 SharpLsp。
