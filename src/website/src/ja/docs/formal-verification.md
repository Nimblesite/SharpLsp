---
layout: layouts/docs.njk
title: 形式検証
description: "SharpLsp による F# と C# の形式検証：Muro v0.28.23、Lean 4 のバッチ健全性監査、LeanTesting、コンパイル済み .dll に対する LeanCIL、C# 向け Sizzle 契約。"
lang: ja
---

# 形式検証

SharpLsp は、プロプライエタリな依存関係やロックインなしで、**F# と C#** プロジェクトにマルチプロバイダー形式検証をもたらします。ワークフロー、スキャフォールディング、生成テストの連携はすべて F# を第一級として扱い、すべての判定と診断は標準 LSP を通じて配信されるため、VS Code だけでなくあらゆるエディターで利用できます。

> **状況（[#717](https://github.com/Nimblesite/SharpLsp/issues/717)）。** **現在利用可能：**
> - `.muro` の構文ハイライト、コメント切り替え、折りたたみ
> - ソリューションエクスプローラーの `Proofs` フォルダー
> - Muro 生成テストと LeanTesting `[VerifiesLaw]` テストからの **証明の定義へ移動**
> - **形式検証を追加** ウィザード
> - `[verify]` 設定（現在受け付け、エンジン提供後に適用）
>
> **`lsp-verify` エンジンとともに提供予定：** 検証器の実行、判定バッジと診断、および以下の .NET コードブリッジ。

## 対応する検証器と .NET コードブリッジ

SharpLsp は、独立した証明言語と、コンパイル済み F# / C# メソッドを形式定理に結び付ける **.NET コードブリッジ**を明確に区別します。

| ツール | 役割 | 対応言語 | 成果物・CLI |
| --- | --- | --- | --- |
| **[Muro](https://github.com/murolang/muro/releases/tag/v0.28.23)（`v0.28.23`）** | 仕様、実行可能な `run`、明示的な `evidence` 証明、セッション／コレオグラフィプロトコル | **F# と C#**（両方へ xUnit テストおよび Lean 4 を出力） | `.muro`、`muro check --json [--fuel N]`、`muro emit --backend fsharp-test` / `--backend csharp-test` / `--backend lean` |
| **Lean 4** | バッチ定理検証 + `sorry` / `admit` / カスタム公理の健全性監査 | 独立した `.lean` モデル（LeanTesting または LeanCIL 経由で F# / C# に連携） | `.lean`、`lakefile.toml`、`lean --json`、`lake build` |
| **[LeanTesting](https://github.com/wieslawsoltes/LeanTesting)** | Lean 4 上のコードブリッジ＆差分適合性プロバイダー | **F# と C#** | `leantesting.json`、`laws-manifest.json`、`method_inventory.json`、`method_coverage_baseline.json`、`conformance_vectors.json` |
| **[LeanCIL](https://github.com/NethermindEth/LeanCIL)** | コンパイル済み `.dll` の CIL バイトコードに対する直接的な Lean 4 証明 | **F# と C#** | Release `.dll` + `.lean` 定理 + `verified.json` |
| **[Sizzle](https://github.com/simon-ai-labs/sizzle)** | LeanCIL で証明されるインライン C# `[Rule]` / `[Requires]` / `[Ensures]` / `[Example]` 契約 | **C# のみ**（`net11.0` Release） | `Sizzle.Sdk` / `Sizzle.Contracts`、`dotnet build -c Release -p:SizzleVerifyOnBuild=true`、`SZ2001`–`SZ40xx` |

### モデルのみの証明とコンパイル済み .NET コードの証明

独立した `.muro` ファイルや `.lean` ファイルは形式モデルの性質を証明します。コードブリッジ（**LeanTesting**、**LeanCIL**、**Sizzle**）でコンパイル済み .NET メソッドに紐付いていない限り、SharpLsp はそれを **モデルのみ（.NET コード未連携）** として明示します。

- 生成された xUnit テスト（`muro emit --backend fsharp-test`、`--backend csharp-test`、LeanTesting の適合性テスト）が通っても、形式証明のメソッドカバレッジは**絶対に増えません**。
- カバレッジの分母には、未証明のメソッドを含むプロジェクト内のすべてのコンパイル済みメソッド（`method_inventory.json` またはコンパイル済みアセンブリ）が含まれます。
- ブリッジされたメソッドが証明済みとしてカウントされるのは、判定が `Proved`、鮮度が `Current`、ブリッジにドリフトがなく、検証済みアセンブリのリビジョンが現在のソースと一致している場合**のみ**です。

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

## .NET コードブリッジ

*予定：これらのブリッジは `lsp-verify` エンジンとともに提供されます。*

### LeanTesting（F#・C# 対応）

プロジェクトの隣に `leantesting.json` または `laws-manifest.json` を配置します。SharpLsp は Rust 側で直接 `laws-manifest.json`、`method_inventory.json`、`method_coverage_baseline.json`、`conformance_vectors.json` を解析し、以下を表示します。

- 全メソッドを分母とした F#・C# メソッド単位の証明カバレッジ。
- ドリフト診断（`LT0001`–`LT0004`、特にメソッド本体が Lean 定理と乖離したときの `LT0002`）。
- xUnit の `[LeanVectors]` / `[VerifiesLaw]` スイートへの適合性ベクターリンク。

### LeanCIL（F#・C# 対応）

LeanCIL はコンパイル済みの `.dll` CIL バイトコードを直接証明するため、F# と C# を同等に扱えます。SharpLsp は `verified.json` を読み込み、アセンブリのリビジョン一致を確認し、`sorry` やカスタム公理を検出した上で、証明済みメソッドを F# / C# ソース行に対応付けます。LeanCIL は証明を生成します（SMT 反例は生成しません）。

### Sizzle（C# 専用）

`Sizzle.Sdk` または `Sizzle.Contracts` を参照する C# `net11.0` Release プロジェクトでは、SharpLsp が Sizzle のビルド診断を C# メソッド範囲に対応付けます。

- `SZ2001` / `SZ2002` → `Failed`（Sizzle がコンパイル済み DLL から具体的な反例を提供した場合のみ証人を表示）。
- `SZ3001` → `Unknown (MissingEvidence)`（`-p:SizzleUnproved=true` で警告に下げられても `Proved` にはなりません）。
- `SZ40xx` → `Unknown (Unsupported)`。

Sizzle は C# 専用であり、`.fsproj` や `.fs` ファイルでは有効化されません。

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
leantesting = ""
leancil = ""
sizzle = ""
```

- **ゼロフットプリント規定：** `verifiers` が空で、ワークスペース内に証明ファイルやマニフェストが存在しない場合、検証プロセスは一切起動されません。
- **Workspace Trust：** すべての `sharplsp.verify.paths.*` 実行ファイルパス設定は信頼されていないワークスペースでは制限され、拒否時には `-32015`（`UNTRUSTED_WORKSPACE`）を返します。
