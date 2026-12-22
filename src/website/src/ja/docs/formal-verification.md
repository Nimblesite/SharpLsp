---
layout: layouts/docs.njk
title: 形式検証
description: "SharpLsp における F#・C# 向けの単一の汎用形式検証 UI：Lean 4、LeanTesting、Muro、Osprey など複数の証明システムを平等にサポートします。"
lang: ja
---

# 形式検証

SharpLsp は、プロプライエタリな依存関係やロックインなしで、**F# と C#** プロジェクトに形式保証と証明を追加するための**単一の汎用 UI** を提供します。複数の証明言語・システムをサポートし、**特定のシステムを優遇しません**。すべてのシステムが同じウィザード、証明エクスプローラー、ソリューションエクスプローラーの `Proofs` フォルダー、診断、CodeLens 判定、**証明の定義へ移動** ワークフローを共有します（[#717](https://github.com/Nimblesite/SharpLsp/issues/717)）。

{% video "formal-verification" %}

すべての LSP エディターで利用できる機能：

- 反証された証明、未解決のホール、カスタム公理、ドリフト、プロトコル不一致の診断
- 宣言ごとの判定を示す CodeLens とコード・証明間のジャンプ
- ファイルの検証、および対応システム向けの F# / C# テスト生成コードアクション
- 保存時の再検証（編集するとキャッシュ済み結果は即座に `Stale` になります）

VS Code ではさらに、証明エクスプローラー、ファイルバッジ、ソリューションエクスプローラーの `Proofs` フォルダー、テストエクスプローラーからの **証明の定義へ移動**、**保証を追加…** ウィザードを利用できます。

## 対応する証明システム（A–Z）

初回リリースでは 4 つの証明システムをアルファベット順・完全平等に扱います。次は **Coq（Rocq）**、続いて LeanCIL、Sizzle、Dafny、F\*、CsVerify などが同じホストバックエンド契約で追加され、**エディター側の変更は不要**です。

| システム | 役割 | F#・C# 連携 | ファイル・CLI |
| --- | --- | --- | --- |
| **[Lean 4](https://lean-lang.org/)** | バッチ定理検証と健全性監査を備えた依存型定理証明器 | F# / C# プロジェクト横の独立 `.lean` モデル（未連携時は *モデルのみ* と表示） | `.lean`、`lakefile.toml`、`lean --json`、`lake build` |
| **[LeanTesting](https://github.com/wieslawsoltes/LeanTesting)** | .NET メソッドと Lean 4 定理を結ぶコードブリッジおよび差分適合性プロバイダー | F#・C# メソッドを Lean 定理へ連携。C# メソッド証明カバレッジ、`LT0001`–`LT0004` ドリフト診断、xUnit 適合性テスト（インベントリは `*.cs` のみ対象） | `leantesting.json`、`laws-manifest.json`、`method_inventory.json`、`conformance_vectors.json` |
| **[Muro](https://muro-lang.dev)** | 独立した仕様・実行可能 `run`・明示的 `evidence`・セッション／コレオグラフィプロトコル検証器 | F# / C# 向け xUnit テスト生成（`DisplayName` で証明行へ逆引き）および Lean 4 クロスチェック（モデル証明は *モデルのみ* と表示） | `.muro`、`muro.toml`、`muro check --json`、`muro emit --backend fsharp-test` / `csharp-test` / `lean` |
| **[Osprey](https://www.ospreylang.dev/docs/proofs/formal-verification/)** | `@bound` / `@requires` / `@ensures` 保証（`types=bounded`）および `theorem` 証明（`types=dependent`） | F#・C# プロジェクト横の独立した Osprey 証明（*コード未連携* として表示、テスト生成は未対応） | `.osp`、`.ospml`、`osprey.toml`、`osprey <project> --check` |

### Lean 4

- **役割：** `sorry`・`admit`・カスタム公理の健全性監査を伴うバッチ定理検証。
- **.NET 連携：** F# / C# プロジェクト横の独立モデルや状態機械を証明し、コードブリッジと組み合わせて .NET 実装へ結び付けます。
- **ファイル・CLI：** `.lean`、`lakefile.toml` / `lakefile.lean`（`lean --json`、`lake build` で検証）。

### LeanTesting

- **役割：** .NET コードと Lean 4 証明スイートを同期させるコードブリッジおよび差分適合性プロバイダー。
- **.NET 連携：** `[LeanLaw]`・`[LeanVectors]`・`[VerifiesLaw]` を通じて C# メソッドの証明カバレッジを追跡し、`LT0001`–`LT0004` ドリフト診断を表示し、テストエクスプローラーで適合性テストを連携します（インベントリは `*.cs` のみ読み取ります）。
- **ファイル・CLI：** `leantesting.json`、`laws-manifest.json`、`method_inventory.json`、`conformance_vectors.json`。

### Muro

- **役割：** 独立した仕様、実行可能 `run`、明示的 `evidence`、マルチパーティセッション／コレオグラフィプロトコル検証器。
- **.NET 連携：** `DisplayName = "<file>:<line> <def>"` を持つ F# / C# の xUnit テストを生成してテストエクスプローラーから元の証明行へ直接移動でき、`.muro` の構文ハイライト・`--` コメント・フォールディングを同梱します。
- **ファイル・CLI：** `.muro`、`muro.toml`、`muro check --json`（`MURO_NO_UPDATE_CHECK=1`）、`muro emit --backend fsharp-test` / `csharp-test` / `lean`。

### Osprey

- **役割：** Osprey の証明カーネルで検証される組み込みの[保証](https://www.ospreylang.dev/docs/guarantees/)（`types=bounded` の `@bound`・`@requires`・`@ensures`）と[形式検証証明](https://www.ospreylang.dev/docs/proofs/formal-verification/)（`types=dependent` の `theorem`）。
- **.NET 連携：** F# / C# プロジェクトと同じ証明エクスプローラー、ソリューションエクスプローラーの `Proofs` フォルダー、診断、CodeLens ワークフローに参加します（現時点では*コード未連携*として表示され、テスト生成は未対応です）。
- **ファイル・CLI：** `.osp`・`.ospml` および最も近い `osprey.toml`（`osprey <project> --check` で検証）。

## すべてのシステムで共通のワークフロー

1. コマンドパレット、C#・F# エディターの右クリック、ソリューションエクスプローラー、または証明エクスプローラーから **SharpLsp: 保証を追加…** を実行します。
2. プロジェクトや開いているファイルから起動していない場合（かつ複数プロジェクトがある場合）、F# または C# プロジェクトを選択します（F# プロジェクトを先頭に表示）。
3. アルファベット順の中立な一覧から証明システムを **1 つ** 選択します（事前選択はありません）。各項目には、チェッカーが導入済み（**Installed**）か、自動でインストールされる（**Installs automatically**）か、お使いのコンピューターでは利用できない（**Not available**）かが表示されます。
4. ホストが既存ファイルを上書きせずにそのプロジェクトのフォルダーへスターター証明を作成し、`sharplsp.toml` の `[verify]` を更新してコードの横に開き、初回検証を実行します。チェッカーがない場合は、先にダウンロードしてインストールします。進行状況が表示され、キャンセルもできます。

### モデルのみの証明とコードブリッジ

独立した証明ファイルが証明するのは形式モデルの性質であり、コンパイル済み .NET コードの性質ではありません。未連携の証明は **モデルのみ（コード未連携）** と表示されます。生成されたテストが通っても、形式証明や .NET メソッド証明カバレッジとしては**決して**計上されません。

## 健全性優先の判定（Verdict）と鮮度（Freshness）

SharpLsp は **判定（Verdict）** と **鮮度（Freshness）** を厳密に分離します。

- **Verdict：** `Proved`、`Failed`、または `Unknown(reason)`（`MissingEvidence`、`Hole`、`AxiomDependency`、`OutOfFuel`、`Timeout`、`Unsupported`、`ToolError`）。
  - 未解決のホール（`?`、`sorry`、`admit`）、カスタム公理、タイムアウト、fuel 不足は**決して** `Proved` になりません。
  - `OutOfFuel` と `Timeout` は集計・カバレッジ・CI ゲートのすべてにおいて `Unknown` として計上されます。
- **Freshness：** `Current`、`Running`、`Stale`。
  - ファイルを編集すると、キャッシュされた鮮度は即座に `Stale` になります。`Stale` または `Running` の証明は現在証明済みとして表示・計上されません。

## 設定とワークスペースの信頼

`sharplsp.toml`（[設定](/ja/docs/configuration/) を参照）と VS Code の `sharplsp.verify.*` の共有設定は、登録されたすべての証明システムに等しく適用されます。特定システム専用のオプションは各システム独自の設定ファイルまたは `[verify.options.<id>]` に記述します。

```toml
[verify]
verifiers = []
verify_on_save = true
timeout_secs = 30
install_tools = true

[verify.paths]
# 任意のツール名を実行ファイルパスへマップします。未指定のツールは PATH から解決されます。
```

- **ゼロフットプリント規定：** `verifiers` が空で、対応する証明ファイルやマニフェストがワークスペースに存在しない場合、検証プロセスは一切起動されません。
- **自動インストール：** チェッカーが必要で見つからないとき、SharpLsp はバージョンを固定したものを専用フォルダーにインストールし、実行前に SHA-256 を確認します。`PATH` やシェルのプロファイルは変更しません。`PATH` や `[verify.paths]` にある自分のツールが常に優先されます。自分でインストールする場合は `install_tools = false` を設定するか、`sharplsp.verify.installTools` をオフにします。信頼されていないワークスペースでは何もインストールしません。LeanTesting は .NET ツールのため、.NET SDK が必要です。
- **Workspace Trust：** `sharplsp.verify.paths` は信頼されていないワークスペースでは制限され、信頼されていないリポジトリから指定された場合は `-32015`（`UNTRUSTED_WORKSPACE`）で拒否されます。
