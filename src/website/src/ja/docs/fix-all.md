---
layout: layouts/docs.njk
title: 一括修正とルール強制
description: "F#・C# のコードスタイル診断や NuGet 脆弱性診断をメンバー・ファイル・プロジェクト・ソリューション全体で一括修正し、ビルドでルールを強制する方法。"
lang: ja
eleventyNavigation:
  key: 一括修正とルール強制（日本語）
  order: 8
---

# 一括修正とルール強制

メンバー、型、ドキュメント、プロジェクト、またはソリューション全体にわたってクイックフィックスを 1 ステップで適用し、必要に応じて関連ルールを強制してエディターと `dotnet build` の両方でスタイルを必須にできます。

一括修正に対応した各アクションは、コードアクションメニューに **Fix all: &lt;title&gt;…** として 1 つだけ表示され、`sharplsp.fixAll` を実行します。ホストは適用範囲とルールを強制するかどうかを確認し、キャンセル可能な進捗表示のもとで編集を計算して 1 つのアトミックなワークスペース編集として適用し、診断を再取得して修正件数と残件数を報告します。

## 対応する適用範囲

| 範囲 | F# エンジン（FCS） | C# エンジン（Roslyn） |
|---|---|---|
| 含むメンバー／型 | 囲んでいるバインディングまたは型の AST 範囲 | `FixAllScope.ContainingMember` / `ContainingType` |
| ドキュメント | 現在のファイル内のすべての検出箇所 | `FixAllScope.Document` |
| プロジェクト | 所属する `FSharpProjectOptions` 内のすべてのファイル | `FixAllScope.Project` |
| ソリューション | 読み込まれたソリューション内のすべての F# プロジェクト | `FixAllScope.Solution` |

プロバイダーが対応している範囲のみが提示されます。プロジェクトおよびソリューション全体の編集には `needsConfirmation: true` の変更注釈が付与されるため、リファクタリングプレビュー対応エディターでは変更を確認して一括で元に戻せます。

## F# の一括修正

| ルール | 修正内容 | ビルドでの強制 |
|---|---|---|
| `SLSPF0102` | 未使用の `open` を削除 | `[*.{fs,fsi,fsx}]` に `dotnet_diagnostic.SLSPF0102.severity = error` |
| `SLSPF0103` | 冗長な修飾名を簡略化 | `[*.{fs,fsi,fsx}]` に `dotnet_diagnostic.SLSPF0103.severity = error` |
| `SLSPF0101` | 未使用の宣言を削除 | `dotnet_diagnostic.SLSPF0101.severity = error`、`sharplsp.toml` の `[diagnostics] dead_code = true` |
| `FS1182` | 未使用の値に `_` プレフィックスを追加 | `Directory.Build.props` の `OtherFlags += --warnon:1182`、`WarningsAsErrors += FS1182` |
| `FS0760` | `IDisposable` に `new` を追加 | `Directory.Build.props` の `WarningsAsErrors += FS0760` |

F# アナライザールール（`SLSPF0101`–`SLSPF0103`）は `.editorconfig` の `dotnet_diagnostic.<id>.severity`（`root = true`、glob、`none` を含む）を直接読み取るため、`SLSPF0102` を強制すると、それ以降の未使用 `open` は即座にエラーになります。

## C# の一括修正と相反ルール

`FixAllProvider` を公開するすべての Roslyn `CodeFixProvider` が、通知された範囲での一括修正に対応します。重要度を引き上げたスタイル診断（`IDE0007`、`IDE0008`、`IDE0160`、`IDE0161`）は `quickfix` 種別を返すため、ホバーのクイックフィックスと電球メニューの両方に単一箇所の修正と一括修正が表示されます。**Fix and enforce** を選ぶと、SharpLsp はスタイルオプションを書き込み、診断を `error` に引き上げ、`Directory.Build.props` に `<EnforceCodeStyleInBuild>true</EnforceCodeStyleInBuild>` を設定し、相反するルールを自動で無効化します。

- `IDE0007`（`var` を使用）を強制すると `IDE0008`（明示的な型を使用）が `none` に設定され、逆も同様です。
- `IDE0161`（ファイルスコープ名前空間）を強制すると `IDE0160`（ブロックスコープ）が `none` に設定され、逆も同様です。
- `IDE0003`（`this.` を削除）を強制すると `IDE0009`（`this.` を必須化）が `none` に設定されます。

既存の `.editorconfig` のコメント、並び順、BOM、CRLF 改行コード、無関係なキーは SharpLsp のロスレス `.editorconfig` CST ライターで保持され、`Directory.Build.props` のリストプロパティ（`WarningsAsErrors`、`OtherFlags`）は上書きではなく XML DOM でマージされます。既存の設定ファイルが読み取れない場合、強制処理は上書きを拒否します。

## 脆弱な NuGet パッケージ

`.fsproj`、`.csproj`、`Directory.Packages.props`、共有 `.props` ファイルでは、`source.fixAll.sharplsp` と `sharplsp.nuget.fixAllVulnerable` がプロジェクトまたはソリューション内のすべての脆弱なパッケージを既知の安全な最小バージョンへ更新します（直接ピン留めや中央ピン留めより親パッケージの更新を優先します）。**and enforce in build** を選ぶと、`Directory.Build.props` の `WarningsAsErrors` に `NU1903;NU1904` が追加され、`sharplsp.toml` に `[nuget.vulnerabilities] enforce_in_build = true` が設定されます。重要度の設定については [NuGet パッケージマネージャー](/ja/docs/nuget/)と[診断](/ja/docs/diagnostics/)を参照してください。

## 保存時の自動修正

ルール強制を行わないドキュメント範囲の修正を保存時に実行するには、`source.fixAll.sharplsp` を設定します（修正キーごとに 1 アクションへ重複排除されます）。

```json
{
  "editor.codeActionsOnSave": {
    "source.fixAll.sharplsp": "explicit"
  }
}
```

単一箇所のクイックフィックスやリファクタリングのショートカットについては、[リファクタリングとコードアクション](/ja/docs/refactoring/)を参照してください。
