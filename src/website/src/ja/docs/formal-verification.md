---
layout: layouts/docs.njk
title: 形式検証
description: "SharpLsp による F# と C# の形式検証：Muro v0.28.23 と Lean 4 の証明をエディターで検証し、正直な判定を確認し、xUnit テストを生成します。"
lang: ja
---

# 形式検証

SharpLsp は、プロプライエタリな依存関係やロックインなしで、**F# と C#** プロジェクトにマルチプロバイダー形式検証をもたらします。ワークフロー、スキャフォールディング、生成テストの連携はすべて F# を第一級として扱い、すべての判定と診断は標準 LSP を通じて配信されるため、VS Code だけでなくあらゆるエディターで利用できます。

SharpLsp は **Muro** と **Lean 4** を実行します（[#717](https://github.com/Nimblesite/SharpLsp/issues/717)）。すべてのエディターで次の機能を利用できます。

- 反証された証明、ホール、プロトコル不一致の診断
- 各宣言の判定を示す CodeLens
- ファイルの検証、および F# / C# テスト生成のコードアクション
- 保存時の再検証（編集すると以前の結果は即座に `Stale` になります）

VS Code ではさらに、証明エクスプローラー、ファイルバッジ、ソリューションエクスプローラーの `Proofs` フォルダー、生成テストからの **証明の定義へ移動**、`.muro` の構文ハイライト、**形式検証を追加** ウィザードを利用できます。

## 対応する検証器

| ツール | 役割 | 対応言語 | 成果物・CLI |
| --- | --- | --- | --- |
| **[Muro](https://github.com/murolang/muro/releases/tag/v0.28.23)（`v0.28.23`）** | 仕様、実行可能な `run`、明示的な `evidence` 証明、セッション／コレオグラフィプロトコル | **F# と C#**（両方へ xUnit テストおよび Lean 4 を出力） | `.muro`、`muro check --json [--fuel N]`、`muro emit --backend fsharp-test` / `--backend csharp-test` / `--backend lean` |
| **Lean 4** | バッチ定理検証 + `sorry` / `admit` / カスタム公理の健全性監査 | 独立した `.lean` モデル | `.lean`、`lakefile.toml`、`lean --json`、`lake build` |

### モデルのみの証明

`.muro` ファイルや `.lean` ファイルが証明するのは形式モデルの性質であり、コンパイル済み .NET コードの性質ではありません。そのため SharpLsp はすべての証明を **モデルのみ（コード未連携）** と表示します。生成された xUnit テストが通っても、証明としては**決して**数えません。

## 健全性優先の判定（Verdict）と鮮度（Freshness）

SharpLsp は **判定（Verdict）** と **鮮度（Freshness）** を厳密に分離します。

- **Verdict：** `Proved`、`Failed`、または `Unknown(reason)`（`MissingEvidence`、`Hole`、`AxiomDependency`、`OutOfFuel`、`Timeout`、`Unsupported`、`ToolError`）。
  - 未解決のホール（`?`、`sorry`、`admit`）、カスタム公理、タイムアウト、fuel 不足は**決して** `Proved` になりません。
  - `OutOfFuel` と `Timeout` は、集計・カバレッジ・CI ゲートのすべてにおいて `Unknown` として計上されます。
- **Freshness：** `Current`、`Running`、`Stale`。
  - ファイルを編集すると、キャッシュされた鮮度は即座に `Stale` に降格されます。`Stale` または `Running` の証明は、現在証明済みとして表示・計上されることはありません。

## Muro ワークフロー（F# ファースト）

SharpLsp には `.muro` ファイル向けのシンタックスハイライト、`--` コメントトグル、オフサイドフォールディングが組み込まれています（Muro `v0.28.23` 準拠）。

1. `.fsproj` または `.csproj` の隣に `.muro` ファイルを配置して仕様と証明を記述します。
2. Muro で検証します（`muro check --json --fuel 2000`、`MURO_NO_UPDATE_CHECK=1` で外部通信なし）。マルチパーティプロトコルの不一致は、双方のエンドポイントを診断の関連情報にマッピングします。
3. F#（`muro emit Ledger.muro --backend fsharp-test`）または C#（`--backend csharp-test`）の xUnit テスト、あるいは Lean 4 カーネル確認用ファイル（`--backend lean`）を生成します。各テストの `DisplayName = "<file>:<line> <def>"` により、テストエクスプローラーから元の `.muro` の行へ直接移動できます。

## 設定とワークスペースの信頼

`sharplsp.toml`（[設定](/ja/docs/configuration/) を参照）または VS Code の `sharplsp.verify.*` 設定で構成します。

```toml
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
```

- **ゼロフットプリント規定：** `verifiers` が空で、ワークスペース内に証明ファイルやマニフェストが存在しない場合、検証プロセスは一切起動されません。
- **Workspace Trust：** すべての `sharplsp.verify.paths.*` 実行ファイルパス設定は信頼されていないワークスペースでは制限され、拒否時には `-32015`（`UNTRUSTED_WORKSPACE`）を返します。
