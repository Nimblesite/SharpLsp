---
layout: layouts/blog.njk
title: "SharpLsp 0.38：一括修正とルール強制、より軽量・高速な .NET LSP"
description: "SharpLsp 0.35〜0.38.2 では F#・C# の一括修正と .editorconfig 強制、NuGet 脆弱性修正、言語別サイドカー起動、アイドル時ヒープ圧縮、F# 補完とファイルベースアプリの高速化を実現しました。"
date: 2026-12-05
author: SharpLsp Team
image: /assets/images/blog/fix-all-rule-enforcement-smaller-faster-dotnet-lsp.webp
imageAlt: "オフホワイトのスタジオ面上で、エメラルドグリーンの精密マーカーの横に整然と並んだアイボリーのセラミックブロック"
lang: ja
tags:
  - posts
  - csharp
  - fsharp
  - dotnet-lsp
  - performance
  - code-actions
  - nuget
  - file-based-apps
category: engineering
excerpt: "v0.35 から v0.38.2 にかけて、SharpLsp は F#・C# の一括修正とロスレスな .editorconfig ビルド強制、ワンクリックの NuGet 脆弱性修正、言語別サイドカー起動、アイドル時ヒープ圧縮、中央値 32 ms の F# 補完を追加しました。"
faq:
  - question: "SharpLsp は VS Code で .NET 10 のファイルベース C# アプリに対応していますか？"
    answer: "はい。SharpLsp 0.38.1 は、プロジェクトのないフォルダーを開いている場合もフォルダーを開いていない場合も、単体の .NET 10 ファイルベース C# アプリ（#:package や #:sdk ディレクティブの有無を問わない .cs ファイル）を読み込み、参照アセンブリをアプリ間で共有し、未読み込みファイルの編集時は先頭トリビアのみを解析します。"
  - question: "VS Code から C# や F# のコードスタイルルールを dotnet build で強制するにはどうすればよいですか？"
    answer: "修正可能な F# または C# の診断にカーソルを置いてクイックフィックス（Ctrl+. または Cmd+.）を開き、Fix all を選んでドキュメント・プロジェクト・ソリューション範囲を指定し、Fix and enforce を選択します。SharpLsp はロスレス CST ライターで .editorconfig を更新し、XML DOM で Directory.Build.props をマージし、相反ルールを自動で無効化します。"
  - question: "SharpLsp はどのように C#・F# 言語サーバーのメモリ使用量を削減していますか？"
    answer: "言語別の起動制御により F# のないワークスペースでは F# サイドカーを起動せず C# のないワークスペースでは Roslyn を起動しません。またアイドル時に両サイドカーのヒープを自動圧縮し（SharpLsp 自身のソリューションで F# サイドカーの安定時メモリを 1,087 MB から 798 MB に削減）、ファイルベース C# アプリ間でメタデータ参照を共有します。"
  - question: "SharpLsp は脆弱な NuGet パッケージを自動で修正できますか？"
    answer: "はい。MSBuild の監査規則に従って .fsproj、.csproj、Directory.Packages.props、共有 .props ファイル上に NU1901〜NU1904 を報告します。source.fixAll.sharplsp または sharplsp.nuget.fixAllVulnerable を実行すると、直接ピン留めより親パッケージ更新を優先して既知の安全な最小バージョンへアップグレードし、必要に応じて WarningsAsErrors に NU1903・NU1904 を強制できます。"
  - question: "SharpLsp はオープンソースの C# Dev Kit 代替として VSCodium、Cursor、Windsurf、Zed で使えますか？"
    answer: "はい。SharpLsp は MIT ライセンスでプロプライエタリなコアやサブスクリプションはありません。VS Code、Cursor、Windsurf、VSCodium 向けには VS Code Marketplace または Open VSX からインストールでき、Zed やその他の LSP 3.17 エディターではスタンドアロンの Rust ホストとサイドカーを実行できます。"
---

**SharpLsp 0.35.0** から **0.38.2** にかけて、二つの大きなワークフロー機能——**ビルド強制付きの一括修正（Fix All）** と **脆弱な NuGet パッケージの自動修正**——を追加すると同時に、F#（F# Compiler Service）と C#（Roslyn）の両サイドカー全体でアイドル時のメモリ消費と入力レイテンシを徹底的に削減しました。

この記事の数値はすべて SharpLsp 自身のテストフィクスチャとリリースバンドルで実測したものであり、すべての不具合修正は実際の `.sln`、`.slnx`、`.csproj`、`.fsproj` ファイルに対する失敗する E2E テストから始めています。

## 数値で見る主な改善

| 項目 | 以前 | 改善後 | バージョン |
|---|---|---|---|
| F# 補完レイテンシ（p50） | 172 ms | 32 ms（p95: 122 ms） | v0.36.0 |
| ファイルベースアプリ横の未読み込み `.cs` 編集（1.1 MB、Roslyn 5.9.0） | 53 ms / キー入力 | 0.002 ms / キー入力 | v0.38.1 |
| F# サイドカー安定時メモリ（SharpLsp サイドカーソリューション） | 1,087 MB | 798 MB（C# にも共通アイドル GC を導入） | v0.36.0–v0.37.0 |
| ファイルベース C# アプリのメタデータ参照（209 アプリ） | 38,016 個の `MetadataReader`（2.8 GB） | アセンブリパスごとに 1 参照を共有 | v0.38.0 |
| 単一言語または非 .NET ワークスペースで起動するサイドカー | 両方（F# なしでも約 70 MB の待機 F# プロセス） | 存在する言語のみ（.NET なしなら 0） | v0.38.0 |
| 既定のアイドル時ホストログ | 約 95% が 5 秒ごとの ping とリクエストログ | ライフサイクルとユーザー操作のみ（`RUST_LOG=debug` で復元） | v0.36.0–v0.38.0 |

## F# ファースト：一括修正、`.editorconfig` 重要度、ビルド強制

未使用の `open` や明示的な型を 1 箇所ずつ修正するのはソリューション規模では現実的ではなく、ルールを有効にしなければ次のコミットで元に戻ってしまいます。SharpLsp は、一括修正に対応した各 F#・C# 診断に対して範囲ごとの項目を並べる代わりに、**1 つだけ** `Fix all: <title>…`（`sharplsp.fixAll`）アクションを提示します。

実行すると単一のフローで進みます。**含むメンバー／型**、**ドキュメント**、**プロジェクト**、または **ソリューション** の範囲を選び、**Fix only** または **Fix and enforce** を選択します。SharpLsp はキャンセル可能な進捗表示のもとで編集を計算し、プロジェクト・ソリューション範囲の変更には `needsConfirmation: true` のプレビュー注釈を付けて 1 つのアトミックな `workspace/applyEdit` を適用し、診断を再取得して `Fixed N occurrences of <rule> in M files; K remain` を報告します。

### F# の一括修正と `.editorconfig` 対応

パイプラインの先頭は F# です。SharpLsp の F# アナライザー（`SLSPF0101`–`SLSPF0103`）は、Roslyn 自身の `.editorconfig` 評価器を使って `.editorconfig` の `dotnet_diagnostic.<id>.severity`（`root = true`、glob セクション、`none` を含む）を評価するようになり、エディター上の重要度が `dotnet build` と一致します。

| ルール | F# の一括修正 | ビルドでの強制 |
|---|---|---|
| `SLSPF0102` | 未使用の `open` を削除 | `[*.{fs,fsi,fsx}]` に `dotnet_diagnostic.SLSPF0102.severity = error` |
| `SLSPF0103` | 冗長な修飾名を簡略化 | `[*.{fs,fsi,fsx}]` に `dotnet_diagnostic.SLSPF0103.severity = error` |
| `SLSPF0101` | 未使用の宣言を削除 | `dotnet_diagnostic.SLSPF0101.severity = error`、`sharplsp.toml` の `[diagnostics] dead_code = true` |
| `FS1182` | 未使用の値に `_` プレフィックスを追加 | `Directory.Build.props` の `OtherFlags += --warnon:1182`、`WarningsAsErrors += FS1182` |
| `FS0760` | `IDisposable` に `new` を追加 | `Directory.Build.props` の `WarningsAsErrors += FS0760` |

### C# の一括修正、相反ルール、ロスレスな設定書き込み

`FixAllProvider` を備えたすべての Roslyn `CodeFixProvider` が同じコマンドで動作します。重要度を引き上げたスタイル診断（`IDE0007`、`IDE0008`、`IDE0160`、`IDE0161`）は `quickfix` 種別を通知するようになったため、ホバーのクイックフィックスと電球メニューの両方に単一修正と一括修正が表示されます。

ルールを強制する際、ビルドが矛盾しないよう相反するルールを自動で無効化します。

- `IDE0007`（`var` を使用）を強制すると `IDE0008`（明示的な型を使用）が `none` に設定され、逆も同様です。
- `IDE0161`（ファイルスコープ名前空間）を強制すると `IDE0160`（ブロックスコープ）が `none` に設定され、逆も同様です。
- `IDE0003`（`this.` を削除）を強制すると `IDE0009`（`this.` を必須化）が `none` に設定されます。

設定の更新では文字列連結や正規表現を一切使いません。`.editorconfig` はコメント、キー順序、BOM、CRLF 改行コード、無関係な設定を保持するロスレス CST ライターで更新され、`Directory.Build.props` は XML DOM を通じてリストプロパティ（`WarningsAsErrors`、`OtherFlags`、`EnforceCodeStyleInBuild`）をマージします。既存の設定ファイルが読み取れない場合は上書きを拒否します。

ルール設定を変えずに保存時だけドキュメント範囲を自動修正するには、`source.fixAll.sharplsp`（修正キーごとに重複排除済み）を設定します。

```json
{
  "editor.codeActionsOnSave": {
    "source.fixAll.sharplsp": "explicit"
  }
}
```

全ルール一覧は[一括修正とルール強制](/ja/docs/fix-all/)および[リファクタリングとコードアクション](/ja/docs/refactoring/)を参照してください。

## 脆弱な NuGet パッケージの診断とワンクリック更新

セキュリティ勧告はプッシュ後の CI ログではなく、依存関係を編集しているその場で気づけるべきです。SharpLsp は MSBuild と同じ監査規則（最後の無条件代入、props よりプロジェクトを優先）で評価した脆弱性診断（`NU1901`–`NU1904`）を、`.fsproj`、`.csproj`、`Directory.Packages.props`、共有 `.props` ファイル上に直接表示します。

既定では critical（`NU1904`）と high（`NU1903`）がエラー、moderate（`NU1902`）が警告、low（`NU1901`）が情報です。`sharplsp.toml` でマッピングを変更できます。

```toml
[nuget.vulnerabilities]
critical = "error"
high = "error"
moderate = "warning"
low = "information"
enforce_in_build = false
```

`source.fixAll.sharplsp` または `sharplsp.nuget.fixAllVulnerable` を実行すると、推移的依存の直接ピン留めより親パッケージの更新を優先しながら、プロジェクトまたはソリューション内のすべての脆弱なパッケージを既知の安全な最小バージョンへ引き上げます。必要に応じて `Directory.Build.props` の `WarningsAsErrors` に `NU1903;NU1904` を書き込むこともできます。[NuGet パッケージマネージャー](/ja/docs/nuget/)と[設定](/ja/docs/configuration/)を参照してください。

## .NET 言語サーバーの RAM 削減：言語別起動制御とアイドル時圧縮

言語サーバーは一日中、しかも 3〜4 枚のウィンドウで同時に動き続けます。v0.37.0 と v0.38.0 の二つの変更で定常メモリ使用量を大きく抑えました。

### 使わないコンパイラープロセスを起動しない

実機で 3 つの VS Code ウィンドウ（F# を含まないリポジトリを含む）を開いて計測したところ、どのウィンドウも C# と F# の両サイドカーを起動しており、F# コードがゼロのワークスペースでも待機中の F# プロセスに約 70 MB を使っていました。起動を漏らしていた 4 つの経路——起動時の積極オープン、非 .NET ファイル（`.md`、`.rs`、`.json`）のルーティング、コールド時の言語横断フォールバック、ワークスペース診断の列挙——をすべて修正しました。

現在は 4 経路すべてが言語別に制御されます。

- **F# コードがなければ F# サイドカーを起動せず、C# コードがなければ C# サイドカーを起動しません。** .NET コードがないワークスペースではどちらも起動しません。
- **別フォルダー参照のソリューションも漏れなく読み込みます。** `.sln` や `.slnx` を選択・設定した場合、記載されたプロジェクト拡張子を先に確認するため、C# のみのフォルダーから `../lib/Lib.fsproj` を参照していても必要なコンパイラーを両方起動します。
- **必要な瞬間には遅延起動します。** これまでなかった言語の `.fsx` や `.cs` を開けばその場でサイドカーが起動します。ソリューションを切り替えると、以前のソリューションの診断も確実に消去されます。

### 両サイドカー共通のアイドル時ヒープ圧縮

ソリューションの読み込みとウォームアップ後、Gen 2 には不要になったコンパイラー構造体が残り、アイドル状態の言語サーバーは自力でフルコンパクト GC を起こすほどメモリを割り当てません。共有の `QuietCompaction` が F# と C# の両サイドカーで動作するようになり、30 秒ごとに総割り当て量を確認して、前回の圧縮から 256 MB 以上割り当てられた後に 30 秒間の割り当てが 16 MB 未満になった時点で全世代のコンパクト GC を 1 回実行します。

SharpLsp 自身のサイドカーソリューションでは、F# サイドカーの安定時メモリが **1,087 MB から 798 MB** に減少し、v0.37.0 では C# の Roslyn サイドカーにも同じ仕組みを適用しました。ホスト監視、Salsa によるメモ化、クラッシュ時の自動セッション復旧については[アーキテクチャ](/ja/docs/architecture/)を参照してください。

## .NET 10 ファイルベース C# アプリのメモリ急増と入力遅延を解消

.NET 10 のファイルベースアプリでは、`.csproj` なしで `#:package` や `#:sdk` ディレクティブを含む単体の `.cs` ファイルを実行できます。v0.38.0 と v0.38.1 で、スケーリングと信頼性の大きな課題を 3 点解決しました。

- **参照アセンブリの共有。** 以前はファイルベースアプリごとに参照パックの複製を保持しており、プロファイラーでは **209 アプリで 38,016 個の `MetadataReader` と 2.8 GB のメモリ** が計測されていました。`SharedMetadataReferences` によりアセンブリパスごとに単一の `PortableExecutableReference` を共有します（最終更新時刻で無効化）。
- **フォルダーの有無を問わない安定した読み込み。** プロジェクトのないフォルダーを開いた場合も、フォルダーなしで複数の単一ファイルを開いた場合もすべてのアプリが正しく読み込まれ、選択に失敗しても後続アプリが壊れず、隣でプロジェクト所属の `.cs` を開いてもアプリが置き換わりません。
- **先頭トリビアによるディレクティブ検出（53 ms → 0.002 ms）。** ファイルベースアプリの横で未読み込みの `.cs` ファイルを編集するたび、shebang や `#:` ディレクティブの有無を調べるためだけにファイル全体を再解析していました。ディレクティブは最初のトークン前でのみ有効なため、Roslyn 構文木のまま `SyntaxFactory.ParseLeadingTrivia` のみを解析するよう変更し、1.1 MB のソースで 1 キー入力あたり **53 ms から 0.002 ms** に短縮しました。

## F# の応答性向上と日々の安定性改善

v0.35 から v0.38.2 の間に、細かなフリーズやエッジケースもまとめて解消しました。

- **F# 補完 p50 を 172 ms から 32 ms へ短縮。** 未公開名前空間のエンティティを入力プレフィックスで絞り込んでから FCS に渡すことで、中央値 32 ms（p95 122 ms）を達成しました。
- **未検査 F# プロジェクトの編集ハングを解消（v0.38.2）。** FCS がまだ検査していないプロジェクト内の F# ファイルを編集すると、リクエスト処理スレッド上でインクリメンタルビルダーを同期構築してしまい（Windows CI で最大 120 秒停止）、すべての応答が止まっていました。現在は保持済みのビルドだけを無効化し、後続チェックが最新のバッファを読み取ります。
- **F# ↔ C# の言語横断精度。** F# からの言語横断参照検索で C# のコンストラクター呼び出しやフィールド型の使用箇所を解決でき、言語横断デッドコード検査でも別言語から参照されるシンボルを誤検出しなくなりました。
- **既定ログの静音化。** 5 秒ごとのヘルスチェック ping（アイドル時ログの約 95%）、文書ごとのイベント、プロファイラーのプロセス一覧ポーリングを `debug`／`warn` に移動しました（`info,salsa=warn,lsp_profiler::process=warn`）。詳細が必要なときだけ `RUST_LOG=debug`（または VS Code の `sharplsp.logging.level`）を設定してください。
- **日常ワークフローの改善。** ソースフォルダーをワークスペース外へ移動すると古い診断が自動で消え、`sharplsp.openSolution` はコマンドパレットからファイル選択ダイアログを開き、`$sharplsp-msCompile` 問題マッチャーは `sharplsp-build` 所有となって古い `cpp(IDE0007)` 波線を残さず、ファイル監視の再読み込みが適用前のコードアクションを無効化することもなくなりました。

## FAQ

**SharpLsp は VS Code で .NET 10 のファイルベース C# アプリに対応していますか？** はい。SharpLsp 0.38.1 は、プロジェクトのないフォルダーを開いている場合もフォルダーを開いていない場合も、単体の .NET 10 ファイルベース C# アプリ（`#:package` や `#:sdk` ディレクティブの有無を問わない `.cs` ファイル）を読み込み、参照アセンブリをアプリ間で共有し、未読み込みファイルの編集時は先頭トリビアのみを解析します。

**VS Code から C# や F# のコードスタイルルールを `dotnet build` で強制するにはどうすればよいですか？** 修正可能な F# または C# の診断にカーソルを置いてクイックフィックス（`Ctrl+.` または `Cmd+.`）を開き、**Fix all** を選んでドキュメント・プロジェクト・ソリューション範囲を指定し、**Fix and enforce** を選択します。SharpLsp はロスレス CST ライターで `.editorconfig` を更新し、XML DOM で `Directory.Build.props` をマージし、相反ルールを自動で無効化します。

**SharpLsp はどのように C#・F# 言語サーバーのメモリ使用量を削減していますか？** 言語別の起動制御により F# のないワークスペースでは F# サイドカーを起動せず C# のないワークスペースでは Roslyn を起動しません。またアイドル時に両サイドカーのヒープを自動圧縮し（SharpLsp 自身のソリューションで F# サイドカーの安定時メモリを 1,087 MB から 798 MB に削減）、ファイルベース C# アプリ間でメタデータ参照を共有します。

**SharpLsp は脆弱な NuGet パッケージを自動で修正できますか？** はい。MSBuild の監査規則に従って `.fsproj`、`.csproj`、`Directory.Packages.props`、共有 `.props` ファイル上に `NU1901`–`NU1904` を報告します。`source.fixAll.sharplsp` または `sharplsp.nuget.fixAllVulnerable` を実行すると、直接ピン留めより親パッケージ更新を優先して既知の安全な最小バージョンへアップグレードし、必要に応じて `WarningsAsErrors` に `NU1903`・`NU1904` を強制できます。

**SharpLsp はオープンソースの C# Dev Kit 代替として VSCodium、Cursor、Windsurf、Zed で使えますか？** はい。SharpLsp は MIT ライセンスでプロプライエタリなコアやサブスクリプションはありません。VS Code、Cursor、Windsurf、VSCodium 向けには VS Code Marketplace または Open VSX からインストールでき、Zed やその他の LSP 3.17 エディターではスタンドアロンの Rust ホストとサイドカーを実行できます。

## SharpLsp 0.38.2 を試す

[VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=nimblesite.sharplsp)、Cursor・Windsurf・VSCodium 向けの [Open VSX](https://open-vsx.org/extension/nimblesite/sharplsp) からインストールまたは更新するか、[GitHub Releases](https://github.com/Nimblesite/SharpLsp/releases) からスタンドアロンバイナリと Rider プラグインをダウンロードしてください。まず[一括修正とルール強制ガイド](/ja/docs/fix-all/)を参照し、お手元のソリューションで問題があれば [Issue を報告](https://github.com/Nimblesite/SharpLsp/issues)してください。
