---
layout: layouts/docs.njk
title: コントリビュート
description: "SharpLsp をソースからビルドして貢献する：前提条件（Rust、.NET 10、Node.js）、Dev Container、リポジトリの構成、ビルドとテストの方法。"
lang: ja
eleventyNavigation:
  key: コントリビュート（日本語）
  order: 13
---

# コントリビュートとソースからのビルド

このページはコントリビューター向けです。通常、VS Code ユーザーはホストとサイドカーが同梱された Marketplace 拡張機能をインストールしてください。

{% video "contributing" %}

## 前提条件

- Rust 1.100.1（`rust-toolchain.toml` で固定され、初回ビルド時に [rustup](https://rustup.rs) がインストールします）
- .NET 10 SDK（リポジトリでは `src/global.json` で 10.0.404 を固定し、最新のパッチへロールフォワードします）
- Node.js 24
- Git

## Dev Container

同梱の dev container には、プロジェクトで使用する Rust、.NET、Node、テストツールが用意されています。VS Code でリポジトリを開き、**Dev Containers: Reopen in Container** を選択します。

## リポジトリ構成

```mermaid
flowchart LR
    ROOT["SharpLsp/"]
    ROOT --> SRC["src/"]
    SRC --> EDITORS["editors/"]
    ROOT --> CARGO["Cargo.toml<br/>ルートの Rust ワークスペースマニフェスト"]
    ROOT --> DOCS["docs/<br/>技術仕様と計画"]
    SRC --> BUILD["build/<br/>ビルド、パッケージング、カバレッジ、リリース用ヘルパー"]
    SRC --> HOST["sharplsp/<br/>Rust ホスト、ビルドスクリプト、Rust E2E テスト"]
    SRC --> SIDECARS["sidecars/<br/>C#、F#、共有 .NET サイドカー／テスト"]
    SRC --> EXAMPLES["examples/<br/>サンプルソリューションと設定"]
    SRC --> FIXTURES["fixtures/<br/>テスト用および実環境用フィクスチャ"]
    SRC --> WEBSITE["website/<br/>Eleventy ドキュメントサイト"]
    EDITORS --> VSCODE["vscode/<br/>VS Code 拡張機能"]
    EDITORS --> ZED["zed/<br/>Zed 連携のソース"]
    EDITORS --> RIDER["rider/<br/>Rider 連携のソース"]
```

## ビルドとテスト

コマンドはリポジトリルートで実行します。

```sh
# Rust ホスト
cargo build
cargo clippy --all-targets
cargo test

# .NET サイドカー
dotnet test src/sidecars/SharpLsp.Sidecars.sln

# VS Code 拡張機能
npm --prefix src/editors/vscode ci
npm --prefix src/editors/vscode run lint
npm --prefix src/editors/vscode run package

# ウェブサイト
npm --prefix src/website ci
npm --prefix src/website run build
npm --prefix src/website test
```

拡張機能のエンドツーエンドテストスイートは、実際の SharpLsp バイナリをステージングし、VS Code テストホストを起動します。TypeScript のチェックより負荷が高いため、完全なマトリックスについてはリポジトリの Make ターゲットと CI ワークフローを信頼できる情報源として使用してください。

## 設定は可、フィーチャーフラグは不可

ユーザーが機能をオフにできるようにする設定は `sharplsp.toml` またはエディター設定に置きます。後方互換性やレガシー動作を残すためのフラグは一切受け付けません。そのフラグと、それが守るコードを削除してください。SharpLsp は後方互換性を維持しません。

## アーキテクチャ

SharpLsp には 3 つのランタイム層があります。

- Rust LSP ホスト
- Roslyn C# サイドカー
- FCS F# サイドカー

IPC は、Windows では名前付きパイプ、Linux／macOS では Unix ドメインソケット上の MessagePack を使用します。層をまたぐ動作を変更する前に、[アーキテクチャ](/ja/docs/architecture/)を読んでください。

## ドキュメントのソース

公開ウェブサイトのドキュメントは `src/website/src/docs` にあり、日本語版と簡体字中国語版はそれぞれ `src/website/src/ja/docs` と `src/website/src/zh/docs` にあります。

技術的な動作仕様は `docs/specs` に、実装計画は `docs/plans` にあります。ユーザーから見える動作を変更するときは、公開ドキュメントと両方の翻訳を更新してください。

<p class="next-link"><a href="/ja/docs/architecture/">アーキテクチャ <span aria-hidden="true">→</span></a></p>
