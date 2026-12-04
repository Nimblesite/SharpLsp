---
layout: layouts/docs.njk
title: はじめに
description: "VS Code、Cursor、Windsurf、VSCodium に SharpLsp をインストール。1 つの拡張機能に Rust ホストと、C# 用の Roslyn・F# 用の F# Compiler Service のサイドカーが同梱されています。"
lang: ja
eleventyNavigation:
  key: はじめに（日本語）
  order: 1
---

# SharpLsp を始める

SharpLsp は、1 つの Rust ホストから C# と F# のセマンティックエンジンを利用する、オープンソースの .NET 向け Language Server Protocol 実装です。プロプライエタリな言語サービスやユーザー単位のライセンスなしで、Visual Studio や Rider に匹敵するツールの実現を目指しています。現在も活発に開発されており、現時点でサポートされるエディター統合は VS Code です。

{% video "getting-started" %}

## インストール

### VS Code

[VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=nimblesite.sharplsp) から SharpLsp 拡張機能をインストールします。Cursor・Windsurf・VSCodium では [Open VSX](https://open-vsx.org/extension/nimblesite/sharplsp) からインストールできます。

VSIX には `sharplsp` ホストと両方の .NET サイドカーが同梱されています。Rust ツールチェーンや SharpLsp バイナリを別途用意する必要はありません。`.sln`、`.slnx`、`.csproj`、`.fsproj` を含むワークスペースを開くか、フォルダーの有無にかかわらず単体の .NET 10 ファイルベース C# アプリ（`.cs`）や F# スクリプト（`.fsx`）を開くと、SharpLsp はワークスペースが実際に使うコンパイラーサイドカーだけを起動します。

<section class="callout">
  <h2>.NET の自動セットアップ</h2>
  <ul class="requirement-list">
    <li><span class="requirement-icon" aria-hidden="true">.NET</span><div><h3>.NET 10 SDK</h3><p>SharpLsp が MSBuild とコンパイラーサービスを利用するには SDK が必要です。アクティベーション時に、拡張機能が互換性のある SDK を検出するか、Microsoft の .NET Install Tool に取得を依頼します。言語サービスと F# Interactive は、<code>dotnet</code> があらかじめ PATH 上になくても、取得した SDK を使用できます。ビルド／テストコマンドと一部の NuGet 操作は、引き続き <code>dotnet</code> を名前で起動するため、PATH 上にあることが必要です。</p></div></li>
  </ul>
</section>

SharpLsp は初回起動時に[インタラクティブ チュートリアル](/ja/docs/tutorial/)を開きます。ステップごとの短い映像（F# が先）を見ながら、自分のエディターでホバー、補完、定義へ移動、コードの修正を試せます。

現在のリリースには、C# と F# の補完、ホバー、ナビゲーション、診断、シンボル、コードアクション、[一括修正とルール強制](/ja/docs/fix-all/)、名前変更、セマンティックトークン、インレイヒントに加え、ソリューションツール、NuGet ワークフロー（脆弱なパッケージの修正を含む）、デバッグ、プロファイリングが含まれます。.NET Framework 4.6.2〜4.8.1 を対象とするプロジェクトも、すべての OS で同じ言語機能を利用でき、Windows ではデスクトップ CLR で[実行・テスト](/ja/blog/dotnet-framework-windows-vs-code/)もできます。一部の機能はまだ部分的な実装です。現在の制限事項は各ページで説明しています。

### その他のエディター

サーバーは可能な限り標準 LSP を使用します。各 GitHub リリースではスタンドアロンのサーバーアーカイブと Rider プラグインを公開しており、[Zed](/ja/docs/zed/) では開発用拡張機能で SharpLsp を動かせます。Neovim、Helix、Emacs 向けのパッケージ化された統合はまだリリースされていません。

<p class="next-link"><a href="/ja/docs/tutorial/">次へ: チュートリアル <span aria-hidden="true">→</span></a></p>
