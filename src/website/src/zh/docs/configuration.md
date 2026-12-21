---
layout: layouts/docs.njk
title: 配置
description: "配置 SharpLsp：sharplsp.toml 中的工作区服务器设置、VS Code 中的 sharplsp.* 客户端设置、文件位置，以及 monorepo 模式。"
lang: zh
eleventyNavigation:
  key: 配置（中文）
  order: 9
---

# 配置

<img src="/assets/screenshots/docs/configuration.webp" alt="在 Shop 解决方案旁打开的 sharplsp.toml，包含 server、csharp、fsharp、diagnostics 和 analyzers 各节" width="2400" height="1500">

SharpLsp 有两类配置入口：

{% video "configuration" %}

- `sharplsp.toml` 中的工作区级服务器设置；
- VS Code 中 `sharplsp.*` 下的客户端和界面设置。

两者不能互换。尤其要注意，FSI 参数和内联提示显示设置属于 VS Code 设置，而不是 TOML 字段。

## sharplsp.toml 的位置

将 `sharplsp.toml` 放在解决方案或项目旁边。SharpLsp 从工作区根目录开始向上查找，并使用找到的第一个文件。在单文件模式下，它从服务器的当前目录开始查找。

该模式使用 `deny_unknown_fields`。键名拼写错误或使用不受支持的键会导致启动错误。

## 完整 TOML 模式

```toml
[testing]
configuration = "Debug"

[debug.exceptions]
break_on = "editor"
just_my_code = true
external_code = "throw-site"
ignore = []

[server]
log_level = "info"
debounce_ms = 150

[csharp]
enabled = true
solution_path = ""

[fsharp]
enabled = true
script_arguments = []

[diagnostics]
analyzers_enabled = true
solution_wide_analysis = true
project_filter = []
min_severity = "hint"
max_per_file = 0
refresh_debounce_ms = 2000
auto_restore_on_open = true

[analyzers]
dead_code = true
monorepo = false

[profiler]
max_concurrent_sessions = 5
output_directory = ".sharplsp/profiles"

[nuget.vulnerabilities]
critical = "error"
high = "error"
moderate = "warning"
low = "information"
enforce_in_build = false

[templates]
extensions = []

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

每个字段都是可选的。省略字段时会使用上面显示的值。

## 测试和调试

`testing.configuration` 选择测试发现、执行、覆盖率和调试所用的 MSBuild 配置。即使项目默认为 Release，此设置也默认为 `Debug`。需要时可改为 `Release` 或自定义配置名，更改会在下一次操作时生效。运行选定测试时，仅增量构建所属项目及其依赖项，不构建无关的测试项目。构建失败时不会运行旧程序集。

将 `debug.exceptions.break_on` 设为 `all` 可在已处理的异常处暂停；`unhandled` 仅在未处理的终止异常处暂停，`editor` 则遵循调试器的异常复选框。Just My Code 会跳过外部代码内部处理的异常。设置 `just_my_code = false` 后，外部异常也会触发暂停：`external_code = "throw-site"` 显示原始源码，`"user-boundary"` 显示用户代码中的调用位置，并保留异常详情。显式指定的启动 `cwd` 定义用户源码根目录；未指定时使用工作区文件夹。

`user-unhandled` 仅在异常逃出你自己的处理程序时暂停，并启用 Just My Code。`ignore` 列出要跳过的 CLR 类型的完全限定名（精确匹配），例如 `System.OperationCanceledException`；导致进程终止的未处理异常仍会暂停。要只为一次调试会话更改策略，请在其 `launch.json` 配置中添加字段名相同的 `exceptionPolicy` 对象。

测试平台自己的 DLL 可能预先以 Release 模式构建。相关警告不表示用户的测试程序集也使用了 Release 模式。

## 模板文件

通过源生成器编译的模板语言，可以像 Razor 一样，在自己的文件中获得 C# 的悬停、补全、转到定义、引用、重命名和诊断。列出它的文件扩展名：

```toml
[templates]
extensions = [".nwui"]
```

前提是模板是项目的 `AdditionalFiles` 项，并且生成器把你的每段 C# 代码输出在指向该模板的 `#line` 指令之下，列位置保持一致，生成器自己的脚手架代码放在 `#line hidden` 之下。标记相关的功能由该语言自己的编辑器扩展提供。在 VS Code 中，改为设置 `sharplsp.templates.extensions`：扩展会把这些文件发送给服务器，并把列表一并传过去。

## 会影响运行时行为的设置

| 字段 | 行为 |
|---|---|
| `csharp.enabled` | 启动或跳过 C# sidecar |
| `csharp.solution_path` | 选择一个 `.sln` 或 `.slnx`；可使用绝对路径或相对于工作区的路径 |
| `fsharp.enabled` | 启动或跳过 F# sidecar |
| `fsharp.script_arguments` | 检查每个 F# 脚本时附加的编译器参数，与启动 `dotnet fsi` 时传入的参数相同，例如 `--define:CI` 或 `--langversion:preview`；默认为空，修改后无需重启即可生效 |
| `diagnostics.analyzers_enabled` | 启用 F# 和 C# 分析器诊断；不会隐藏编译器错误 |
| `diagnostics.solution_wide_analysis` | 解决方案诊断包含未打开的 F# 和 C# 文件；默认启用 |
| `diagnostics.project_filter` | 按项目名称或相对于所选解决方案的项目路径筛选 F# 和 C# 工作区结果；直接文档拉取不受影响 |
| `diagnostics.min_severity` | 设置最低严重级别：`error`、`warning`、`info` 或 `hint`；默认为 `hint` |
| `diagnostics.max_per_file` | 先按严重级别筛选，再限制每个文件的数量；`0` 表示不限制 |
| `server.debounce_ms` | 编辑之后，悬停和导航请求会先等待指定的毫秒数再发送给编译器；如果下一次按键取代了它们，请求就在等待中结束。默认为 `150`，支持实时更改 |
| `diagnostics.refresh_debounce_ms` | 在指定的毫秒窗口内合并诊断刷新请求；默认为 `2000`，支持实时更改 |
| `diagnostics.auto_restore_on_open` | 打开工作区前还原缺失或过期的 SDK 资产和包文件，默认为 `true`；更改在下次打开工作区时生效 |
| `server.log_level` | 可实时热重载的日志模式（`quiet`、`normal`/`info`、`verbose`、`trace`）或追踪过滤器，同步至 C# 和 F# sidecar |
| `analyzers.dead_code` | 启用 SharpLsp 的 C# 和 F# 死代码分析器 |
| `analyzers.monorepo` | 将未使用的公共符号视为死代码，并将其报告为错误 |
| `profiler.max_concurrent_sessions` | 限制同时运行的性能分析器会话数 |
| `nuget.vulnerabilities.*` | 将 NuGet 漏洞公告级别（`critical`、`high`、`moderate`、`low`）映射为 `error`、`warning`、`information`、`hint` 或 `none`；`enforce_in_build` 会让映射为错误的代码使 `dotnet build` 失败 |

如果 `solution_path` 为空，SharpLsp 会使用工作区发现。包含多个解决方案的工作区存在歧义，在你选择一个解决方案之前可能不会加载任何解决方案。如果配置的路径不是文件，服务器会记录警告，然后回退到工作区发现。

禁用某种语言会阻止其 sidecar 启动。C# 可能仍可使用宿主中只涉及语法的行为，但对已禁用语言的语义请求不会返回有用结果。

## 已接受但尚未应用

以下字段会被解析并保留以确保兼容性，但更改它们目前不会改变所述行为：

- 除 `max_concurrent_sessions` 以外的所有 `profiler.*` 默认值；
- `verify.*`：形式化验证开发期间仅做校验（`verifiers` 接受 `muro`、`lean`、`leantesting`、`leancil` 和 `sizzle`；`timeout_secs` 与 `default_fuel` 必须为正数）（[#717](https://github.com/Nimblesite/SharpLsp/issues/717)）。

在 VS Code 中，`sharplsp.logging.level` 无需重启即可实时映射 `[server] log_level`（`quiet`、`normal`/`info`、`verbose`、`trace` 或追踪级别）。在默认的 `normal`/`info` 级别（`info,salsa=warn,lsp_profiler::process=warn`）下，心跳 ping、单文档事件、单请求日志和性能分析器进程轮询保持在 `debug`/`warn`；排查问题时可切换为 `verbose` 查看单请求 IPC 与 sidecar 路由日志，或切换为 `trace` 查看 Salsa 内部日志。性能分析器命令目前使用请求自身的默认值，并将文件写入 `.sharplsp/profiles`。

## 遥测导出

SharpLsp 默认不导出任何数据。若要在自己的 OpenTelemetry 收集器中查看请求耗时，请在启动服务器的环境中设置标准变量：

```sh
OTEL_EXPORTER_OTLP_ENDPOINT=http://localhost:4318
```

服务器随后通过 OTLP/HTTP 发送请求跨度（`lsp.request`、`sidecar.request`）和指标（`sharplsp.request.duration`、`sharplsp.requests`）。其中只包含方法名、编译器名称、结果和耗时，绝不包含源代码内容。其他标准 `OTEL_*` 变量（请求头、超时、导出间隔）照常生效。

## 常用 VS Code 设置

| 设置 | 用途 |
|---|---|
| `sharplsp.logging.level` | 宿主日志过滤器 |
| `sharplsp.lspPath` | 受信任工作区中的服务器二进制文件替代路径 |
| `sharplsp.csharpSidecarPath` / `sharplsp.fsharpSidecarPath` | 受信任工作区中的 sidecar 替代路径 |
| `sharplsp.server.extraArgs` | 受信任工作区中的额外服务器参数 |
| `sharplsp.fsi.extraArgs` | 传递到 `dotnet fsi` 之后的参数 |
| `sharplsp.inlayHints.parameterNames` | 预留的参数名称提示开关；尚未应用 |
| `sharplsp.inlayHints.typeInference` | 预留的推断类型提示开关；尚未应用 |
| `sharplsp.inlayHints.pipelineTypes` | 预留的 F# 管道提示开关；尚未应用 |
| `sharplsp.nuget.includePrerelease` | 在搜索中包含预发行版包 |
| `sharplsp.hotReload.onSave` | 保存时触发热重载 |
| `sharplsp.testLens.enabled` | 显示测试 CodeLens 操作 |
| `sharplsp.solutionExplorer.autoReveal` | 在树中跟随活动编辑器 |
| `sharplsp.solutionExplorer.nestNamespaces` | 在树中按 `.` 嵌套命名空间，`Serilog.Core` 位于 `Serilog` 之下；关闭后每个命名空间显示为一行 |
| `sharplsp.templates.extensions` | 通过 `#line` 指令获得 C# 功能的模板文件扩展名（见“模板文件”） |
| `sharplsp.memberSortOrder.hierarchy` | **Sort Members** 分组所用条件的顺序：accessibility、category、alphabetical |
| `sharplsp.memberSortOrder.accessibilityOrder` | **Sort Members** 的访问修饰符优先级，最高者在前 |
| `sharplsp.memberSortOrder.categoryOrder` | **Sort Members** 的成员种类优先级，最高者在前 |
| `sharplsp.debug.netcoredbgPath` | netcoredbg 可执行文件的路径；留空则自动检测 |
| `sharplsp.trace.server` | 跟踪 VS Code 与服务器之间的 LSP 消息 |
| `sharplsp.profiler.preset` | `default` 使用采样率设置；`quick` 为 100 Hz 下 10 秒，`detailed` 为 200 Hz 下 60 秒，`longRunning` 为 50 Hz 且不限时长 |
| `sharplsp.profiler.palette` | 覆盖分析器颜色：`critical`、`hot`、`warm`、`memory`、`memoryHot`、`memoryWarm`、`memoryCool`、`leak`、`success` |

这三个内联提示设置已注册，扩展也可以读取它们，但目前没有任何生产路径使用它们来筛选返回的提示。因此，更改这些设置尚不起作用。

## .editorconfig

Roslyn 会从 `.editorconfig` 读取项目与分析器设置，F# 的 SharpLsp 分析器（`SLSPF0101`–`SLSPF0103`）也会求值 `dotnet_diagnostic.<id>.severity`（支持 `root = true`、glob 与 `none`）。[全部修复与规则强制](/zh/docs/fix-all/)通过无损 CST 写入器更新 `.editorconfig`。SharpLsp 不会仅仅因为 `.editorconfig` 中设置了严重级别就运行第三方分析器包；已实现的诊断来源请参阅[诊断](/zh/docs/diagnostics/)。
