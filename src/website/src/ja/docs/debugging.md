---
layout: layouts/docs.njk
lang: ja
title: "C# と F# を同じセッションでデバッグ"
description: "SharpLsp で VS Code から C# と F# を同じセッションでデバッグ。launch.json の設定、ブレークポイント、C# から F# ライブラリへのステップイン、Just My Code による変数確認を解説します。"
---

# C# と F# を同じセッションでデバッグ

C# の呼び出し元から F# ライブラリへ移動し、同じデバッグセッションで戻ります。映像は .NET 10 と実際の VS Code を使用しています。英語のナレーションと字幕があります。

{% video "debugging" %}

両プロジェクトの共通の親フォルダーを開き、`dotnet build Checkout/Checkout.csproj` を実行します。次の設定を `.vscode/launch.json` に保存し、`program` を実際の Debug アセンブリに合わせてください。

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

1. C# から F# を呼ぶ行で **F9** を押し、**F5** で起動します。
2. **Variables > Locals** と **Watch** で値を確認します。
3. **F11** で F# に入り、**F10** で各文を実行します。
4. **Shift+F11** で C# に戻り、**F5** で続行します。

## 起動オプション

`"request": "launch"` の `sharplsp-coreclr` 構成では、次のオプションを指定できます。必須なのは `program` だけです。

| オプション | 既定値 | 設定する内容 |
|---|---|---|
| `program` |  | デバッグ対象の .NET アセンブリへのパス |
| `args` | `[]` | コマンドライン引数 |
| `cwd` |  | 作業ディレクトリ |
| `env` |  | 環境変数 |
| `stopAtEntry` | `false` | エントリポイントで停止する |
| `console` | `integratedTerminal` | プログラムのコンソール出力と入力の送り先: `internalConsole`、`integratedTerminal`、`externalTerminal` |
| `justMyCode` | `true` | ステップ実行とブレークポイントを自分のコードに限定する |
| `hotReload` | `false` | 実行中のプロセスを再起動せずに、ソースの編集を適用する |
| `requireExactSource` | `true` | ソースが読み込まれたシンボルと一致する場合にのみ、ブレークポイントをバインドする |
| `symbolOptions` |  | デバッグ シンボルを探す場所: `searchPaths` と `searchMicrosoftSymbolServer` |
| `exceptionPolicy` | `sharplsp.toml` の `[debug.exceptions]` | このセッションで停止する例外。[設定](/ja/docs/configuration/)を参照 |

すでに実行中のプロセスをデバッグするには、`"request": "attach"` とその `processId` を使います。アタッチ構成では `justMyCode` と `exceptionPolicy` も指定できます。

## ホットリロード

起動構成で `"hotReload": true` を設定します。セッションの実行中に、デバッグ対象プロジェクトの C# または Razor ファイルを保存すると、その編集が実行中のプロセスに適用され、以降の呼び出しは新しいコードを実行します。SharpLsp は [.NET ホットリロード](https://learn.microsoft.com/ja-jp/dotnet/core/tools/dotnet-watch#hot-reload)を使うため、Windows、macOS、Linux で同じように動作します。

| 編集 | 再起動なしで適用 |
|---|---|
| メソッド本体の変更 | はい |
| メソッド、静的フィールド、非ジェネリック クラスの追加 | はい（.NET 8 以降） |
| メソッド シグネチャの変更 | いいえ |
| ジェネリック型パラメーターの追加・削除 | いいえ |
| ラムダがキャプチャする変数の変更 | いいえ |
| 型の基底クラスやインターフェイスの変更 | いいえ |

適用できない編集は理由が報告され、反映するには再起動が必要です。

デバッガーを使わない場合は、**SharpLsp: ホットリロードを開始 (dotnet watch)** がターミナルで `dotnet watch` を実行し、**ホットリロードを停止** がそれを終了します。

## ビルド タスク

SharpLsp は **Tasks: Run Task** に **Build**、**Rebuild**、**Clean** を追加します。いずれもターミナルで `dotnet` を実行し、コンパイル エラーを［問題］パネルに一覧表示します。`.vscode/tasks.json` で、たとえば `preLaunchTask` として指定するには、`sharplsp-build` タイプを使い、`command` を `build`、`rebuild`、`clean` のいずれかにします:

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

ブレークポイントで停止しない場合は Debug 構成で再ビルドし、アセンブリと `.pdb` を同じ場所に置いてください。`cwd` は両プロジェクトの共通ルートにします。映像にはローカルビルドの SharpLsp を使用しています。
