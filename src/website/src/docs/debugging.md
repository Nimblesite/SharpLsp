---
layout: layouts/docs.njk
title: "Debug C# and F# together"
description: "Debug C# and F# together in VS Code with SharpLsp: configure launch.json, set breakpoints, step from C# into F# libraries, and inspect locals with Just My Code."
---

# Debug C# and F# together

Start in a C# console app, step into its F# library and return to the caller in the same session. The film uses .NET 10 and shows the actual VS Code debugger.

{% video "debugging" %}

## Build and launch

Install SharpLsp and the .NET 10 SDK. Open the common parent folder of both projects. Build the C# project, which also builds its referenced F# library.

```sh
dotnet build Checkout/Checkout.csproj
```

Add the configuration below to `.vscode/launch.json`. Adjust `program` to your application's Debug assembly. Keep `cwd` at the common solution root so Just My Code includes both languages.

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

## Follow the call

1. Open the C# caller and press **F9** on the call into F#.
2. Press **F5**. At the breakpoint, expand **Variables > Locals** and add an expression under **Watch**.
3. Press **F11** to step into the F# function. The call stack shows the F# frame above its C# caller.
4. Press **F10** to execute each statement and inspect bindings after their definitions.
5. Press **Shift+F11** to return to C#. Press F10 if the assignment has not completed, then F5 to finish.

The sample calculates `3 * 20 - 5` and prints `Total: 55`. Function keys may require Fn on your keyboard. The Command Palette provides the same debugger actions.

## Launch options

A `sharplsp-coreclr` configuration with `"request": "launch"` takes these options. Only `program` is required.

| Option | Default | What it sets |
|---|---|---|
| `program` |  | Path to the .NET assembly to debug |
| `args` | `[]` | Command line arguments |
| `cwd` |  | Working directory |
| `env` |  | Environment variables |
| `stopAtEntry` | `false` | Break at the entry point |
| `console` | `integratedTerminal` | Where the program's console output and input go: `internalConsole`, `integratedTerminal` or `externalTerminal` |
| `justMyCode` | `true` | Restrict stepping and breakpoints to your own code |
| `hotReload` | `false` | Apply source edits to the running process without restarting it |
| `requireExactSource` | `true` | Only bind breakpoints when the source matches the loaded symbols |
| `symbolOptions` |  | Where to look for debug symbols: `searchPaths` and `searchMicrosoftSymbolServer` |
| `exceptionPolicy` | `[debug.exceptions]` in `sharplsp.toml` | Which exceptions stop this session. See [Configuration](/docs/configuration/) |

To debug a process that is already running, use `"request": "attach"` with its `processId`. An attach configuration also takes `justMyCode` and `exceptionPolicy`.

## Hot Reload

Set `"hotReload": true` in the launch configuration. While the session runs, saving a C# or Razor file of the debugged project applies the edit to the running process, and later calls run the new code. SharpLsp uses [.NET Hot Reload](https://learn.microsoft.com/en-us/dotnet/core/tools/dotnet-watch#hot-reload), so it works the same on Windows, macOS and Linux.

| Edit | Applies without a restart |
|---|---|
| Change a method body | Yes |
| Add a method, a static field or a non-generic class | Yes, on .NET 8 and later |
| Change a method signature | No |
| Add or remove a generic type parameter | No |
| Change the variables a lambda captures | No |
| Change a type's base class or interfaces | No |

An edit that cannot be applied reports the reason and needs a restart to take effect.

Without the debugger, **SharpLsp: Start Hot Reload (dotnet watch)** runs `dotnet watch` in a terminal, and **Stop Hot Reload** ends it.

## Build tasks

SharpLsp adds **Build**, **Rebuild** and **Clean** to **Tasks: Run Task**. Each runs `dotnet` in the terminal and lists compiler errors in the Problems panel. To name one in `.vscode/tasks.json`, for example as a `preLaunchTask`, use the `sharplsp-build` type with `command` set to `build`, `rebuild` or `clean`:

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

## If a breakpoint does not stop

Rebuild in Debug and keep the `.pdb` files beside the assemblies. Open the real solution directory if a symbolic link changes source paths. Confirm the yellow execution line and paused call-stack status.

The film was recorded with a local SharpLsp build. Its [runnable sample and recording notes](https://github.com/MelbourneDeveloper/Videos/tree/feat/deslop-narrated-demo/projects/sharplsp/videos/debugging) are available in the video repository.
