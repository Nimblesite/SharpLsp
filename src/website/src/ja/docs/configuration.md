---
layout: layouts/docs.njk
title: 設定
description: "SharpLsp の設定：sharplsp.toml のワークスペース用サーバー設定、VS Code の sharplsp.* クライアント設定、ファイルの置き場所、monorepo モード。"
lang: ja
eleventyNavigation:
  key: 設定（日本語）
  order: 9
---

# 設定

<img src="/assets/screenshots/docs/configuration.webp" alt="Shop ソリューションの隣で開いた sharplsp.toml。server、csharp、fsharp、diagnostics、analyzers の各セクション" width="2400" height="1500">

SharpLsp には 2 つの設定方法があります。

{% video "configuration" %}

- `sharplsp.toml` に記述するワークスペース単位のサーバー設定
- VS Code の `sharplsp.*` 以下にあるクライアントおよび UI 設定

これらを相互に置き換えることはできません。特に、FSI の引数とインレイヒントの表示設定は VS Code の設定であり、TOML フィールドではありません。

## sharplsp.toml の場所

`sharplsp.toml` はソリューションまたはプロジェクトと同じ場所に置きます。SharpLsp はワークスペースルートから開始して上位ディレクトリへたどり、最初に見つかったファイルを使用します。単一ファイルモードでは、サーバーの現在のディレクトリから開始します。

スキーマは `deny_unknown_fields` を使用します。キーのスペルが誤っている場合やサポートされていない場合は、起動エラーになります。

## 完全な TOML スキーマ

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

すべてのフィールドは任意です。省略したフィールドには、上記の値が使われます。

## テストとデバッグ

`testing.configuration` は、テストの検出、実行、カバレッジ、デバッグに使う MSBuild 構成です。プロジェクトの既定値が Release でも、既定では `Debug` を使用します。必要に応じて `Release` や独自の構成名を指定できます。変更は次の操作から反映されます。選択したテストのプロジェクトと依存先だけを増分ビルドし、無関係なテストプロジェクトはビルドしません。ビルドに失敗した場合、古いアセンブリは実行しません。

例外で停止するには `debug.exceptions.break_on` を `all` にします。`unhandled` は未処理の例外だけで停止し、`editor` はデバッガーのチェックボックスに従います。Just My Code は外部コード内で処理される例外をスキップします。`just_my_code = false` では外部の例外でも停止し、`external_code = "throw-site"` は元のソースを、`"user-boundary"` はユーザーコードの呼び出し元を表示します。例外の詳細は保持されます。起動設定の `cwd` が指定されていればユーザーソースのルートとなり、未指定ならワークスペースのフォルダーを使います。

`user-unhandled` は、例外が自分のコードのハンドラーをすり抜けたときだけ停止し、Just My Code を有効にします。`ignore` には、スキップする CLR 型の完全修飾名を `System.OperationCanceledException` のように完全一致で並べます。プロセスを終了させる未処理の例外では引き続き停止します。1 回のデバッグ セッションだけポリシーを変えるには、その `launch.json` の構成に、同じフィールド名を持つ `exceptionPolicy` オブジェクトを追加します。

テストプラットフォーム自身の DLL は Release ビルドの場合があります。その警告は、ユーザーのテストアセンブリが Release でビルドされたことを意味しません。

## テンプレートファイル

ソースジェネレーターでコンパイルされるテンプレート言語でも、Razor と同じように、そのファイル内で C# のホバー、補完、定義へ移動、参照、名前の変更、診断を利用できます。ファイルの拡張子を指定します。

```toml
[templates]
extensions = [".nwui"]
```

テンプレートがプロジェクトの `AdditionalFiles` 項目であり、ジェネレーターがユーザーの C# の各断片を、テンプレートを指す `#line` ディレクティブの下に同じ列位置で出力し、自身の足場コードを `#line hidden` の下に置いている場合に動作します。マークアップの機能は、その言語のエディター拡張機能が担当します。VS Code では、代わりに `sharplsp.templates.extensions` を設定します。拡張機能がこれらのファイルをサーバーへ送り、一覧も渡します。

## 実行時の動作に影響する設定

| フィールド | 動作 |
|---|---|
| `csharp.enabled` | C# サイドカーを起動するかスキップします |
| `csharp.solution_path` | ワークスペースからの絶対パスまたは相対パスで `.sln` または `.slnx` を選択します |
| `fsharp.enabled` | F# サイドカーを起動するかスキップします |
| `fsharp.script_arguments` | すべての F# スクリプトの検査に渡す追加のコンパイラー引数です。`dotnet fsi` の起動引数と同じもの (`--define:CI`、`--langversion:preview` など) を指定します。既定は空で、変更は再起動なしで反映されます |
| `diagnostics.analyzers_enabled` | F# と C# のアナライザー診断を有効にします。コンパイラーエラーは無効になりません |
| `diagnostics.solution_wide_analysis` | 開いていない F# と C# のファイルもソリューションの診断に含めます。既定で有効です |
| `diagnostics.project_filter` | F# と C# のワークスペース結果をプロジェクト名または選択したソリューションからの相対パスで絞り込みます。直接の文書プルは除外されません |
| `diagnostics.min_severity` | `error`、`warning`、`info`、`hint` で最低の重要度を指定します。既定は `hint` です |
| `diagnostics.max_per_file` | 重要度で絞り込んだ後、ファイルごとの件数を制限します。`0` は無制限です |
| `server.debounce_ms` | 編集の直後、ホバーとナビゲーションの要求はコンパイラーに届く前にこのミリ秒数だけ待機し、次のキー入力で置き換えられた場合はそこで終了します。既定は `150` で、変更は即時反映されます |
| `diagnostics.refresh_debounce_ms` | 指定したミリ秒の間に発生した診断更新要求をまとめます。既定は `2000` で、変更は即時反映されます |
| `diagnostics.auto_restore_on_open` | ワークスペースを開く前に、不足または古い SDK アセットとパッケージファイルを復元します。既定は `true` で、変更は次回のワークスペース読み込み時に反映されます |
| `server.log_level` | 再起動なしで反映されるログモード（`quiet`、`normal`/`info`、`verbose`、`trace`）またはトレースフィルター。C# および F# サイドカーにも同期されます |
| `analyzers.dead_code` | SharpLsp の C# および F# デッドコードアナライザーを有効にします |
| `analyzers.monorepo` | 未使用の public シンボルをデッドコードとして扱い、エラーとして報告します |
| `profiler.max_concurrent_sessions` | 同時に実行できるプロファイラーセッション数を制限します |
| `nuget.vulnerabilities.*` | NuGet の脆弱性勧告の重要度（`critical`、`high`、`moderate`、`low`）を `error`、`warning`、`information`、`hint`、`none` にマッピングします。`enforce_in_build` はエラー割り当てコードで `dotnet build` を失敗させます |

`solution_path` が空の場合、SharpLsp はワークスペース探索を使用します。複数のソリューションを含むワークスペースは曖昧であり、1 つを選択するまでは何も読み込まれない場合があります。設定したパスがファイルを指していない場合、サーバーは警告をログに記録し、ワークスペース探索へフォールバックします。

言語を無効にすると、そのサイドカーは起動しません。C# では構文のみを扱うホスト側の動作が残る場合がありますが、無効にした言語へのセマンティックリクエストから有用な結果は返りません。

## 受け付けられるが未適用の設定

次のフィールドは互換性のために解析および保持されますが、値を変更しても現在は該当する動作が変わりません。

- すべての `profiler.*` 既定値（`max_concurrent_sessions` を除く）
- `verify.*`。形式検証の実装中は検証のみ行います（`verifiers` は `muro`、`lean`、`leantesting`、`leancil`、`sizzle` を受け付け、`timeout_secs` と `default_fuel` は正の値が必要）（[#717](https://github.com/Nimblesite/SharpLsp/issues/717)）

VS Code のログでは、`sharplsp.logging.level` が再起動なしで `[server] log_level` をライブ反映します（`quiet`、`normal`/`info`、`verbose`、`trace`、またはトレースレベル）。既定の `normal`/`info`（`info,salsa=warn,lsp_profiler::process=warn`）ではヘルスチェックの ping、文書ごとのイベント、リクエスト単位のログ、プロファイラーのプロセス一覧ポーリングは `debug`／`warn` に抑えられており、調査時は `verbose` でリクエスト単位の IPC とサイドカールーターを、`trace` で Salsa 内部を表示できます。現在、プロファイラーコマンドは各リクエストの既定値を使用し、`.sharplsp/profiles` 以下へ書き込みます。

## テレメトリのエクスポート

SharpLsp は既定では何もエクスポートしません。要求の所要時間を自分の OpenTelemetry コレクターで確認するには、サーバーを起動する環境に標準の変数を設定します。

```sh
OTEL_EXPORTER_OTLP_ENDPOINT=http://localhost:4318
```

サーバーは要求のスパン（`lsp.request`、`sidecar.request`）とメトリック（`sharplsp.request.duration`、`sharplsp.requests`）を OTLP/HTTP で送信します。含まれるのはメソッド名、コンパイラー名、結果、所要時間のみで、ソースコードの内容は含まれません。そのほかの標準 `OTEL_*` 変数（ヘッダー、タイムアウト、エクスポート間隔）も通常どおり適用されます。

## VS Code の主な設定

| 設定 | 用途 |
|---|---|
| `sharplsp.logging.level` | ホストのログフィルター |
| `sharplsp.lspPath` | 信頼されたワークスペースでのサーバーバイナリの上書き |
| `sharplsp.csharpSidecarPath` / `sharplsp.fsharpSidecarPath` | 信頼されたワークスペースでのサイドカーの上書き |
| `sharplsp.server.extraArgs` | 信頼されたワークスペースでの追加サーバー引数 |
| `sharplsp.fsi.extraArgs` | `dotnet fsi` の後に渡す引数 |
| `sharplsp.inlayHints.parameterNames` | パラメーター名ヒントの設定（現在は解析のみ） |
| `sharplsp.inlayHints.typeInference` | 推論型ヒントの設定（現在は解析のみ） |
| `sharplsp.inlayHints.pipelineTypes` | F# のパイプライン型ヒントの設定（現在は解析のみ） |
| `sharplsp.nuget.includePrerelease` | 検索にプレリリースパッケージを含めます |
| `sharplsp.hotReload.onSave` | 保存時にホットリロードを実行します |
| `sharplsp.testLens.enabled` | テストの CodeLens アクションを表示します |
| `sharplsp.solutionExplorer.autoReveal` | ツリーをアクティブなエディターに追従させます |
| `sharplsp.solutionExplorer.nestNamespaces` | ツリーで名前空間を `.` で入れ子にします（`Serilog.Core` は `Serilog` の下）。オフにすると名前空間ごとに 1 行で表示します |
| `sharplsp.templates.extensions` | `#line` ディレクティブを通じて C# の機能を利用するテンプレートファイルの拡張子（「テンプレートファイル」を参照） |
| `sharplsp.memberSortOrder.hierarchy` | **Sort Members** がグループ化に使う基準の順序：accessibility、category、alphabetical |
| `sharplsp.memberSortOrder.accessibilityOrder` | **Sort Members** のアクセス修飾子の優先順位（先頭が最優先） |
| `sharplsp.memberSortOrder.categoryOrder` | **Sort Members** のメンバー種別の優先順位（先頭が最優先） |
| `sharplsp.debug.netcoredbgPath` | netcoredbg 実行ファイルへのパス。空の場合は自動検出します |
| `sharplsp.trace.server` | VS Code とサーバー間の LSP メッセージをトレースします |
| `sharplsp.profiler.preset` | `default` はサンプルレートの設定を使用します。`quick` は 100 Hz で 10 秒、`detailed` は 200 Hz で 60 秒、`longRunning` は 50 Hz で時間制限なしです |
| `sharplsp.profiler.palette` | プロファイラーの色を上書きします：`critical`、`hot`、`warm`、`memory`、`memoryHot`、`memoryWarm`、`memoryCool`、`leak`、`success` |

3 つのインレイヒント設定は拡張機能に登録され、読み取り可能ですが、現在の本番経路では返されるヒントの絞り込みに使用されていません。そのため、設定を変更してもまだ効果はありません。

## .editorconfig

Roslyn は `.editorconfig` からプロジェクトやアナライザーの設定を読み取り、F# の SharpLsp アナライザー（`SLSPF0101`–`SLSPF0103`）も `dotnet_diagnostic.<id>.severity`（`root = true`、glob、`none` を含む）を評価します。[一括修正とルール強制](/ja/docs/fix-all/)はロスレス CST ライターで `.editorconfig` を更新します。`.editorconfig` に重要度が書かれているだけではサードパーティ製アナライザーは実行されません。実装済みのソースは[診断](/ja/docs/diagnostics/)を参照してください。
