<div align="center">
  <img alt="Novel AI Writer Logo" src="public/vite.svg" width="120" height="120" />

  <h1>Novel AI Writer</h1>

  <p>
    <strong>AIを搭載したモダンでインテリジェントな執筆アシスタント</strong>
  </p>

  <p>
    <a href="https://github.com/tauri-apps/tauri"><img alt="Tauri" src="https://img.shields.io/badge/Tauri-2.0-FFC131?logo=tauri&logoColor=white" /></a>
    <a href="https://react.dev/"><img alt="React" src="https://img.shields.io/badge/React-18.0-61DAFB?logo=react&logoColor=white" /></a>
    <a href="https://www.typescriptlang.org/"><img alt="TypeScript" src="https://img.shields.io/badge/TypeScript-5.0-3178C6?logo=typescript&logoColor=white" /></a>
    <a href="https://tailwindcss.com/"><img alt="Tailwind CSS" src="https://img.shields.io/badge/Tailwind_CSS-3.0-38B2AC?logo=tailwind-css&logoColor=white" /></a>
  </p>

  <p>
    <a href="README.md">English</a> | <a href="README.zh-CN.md">简体中文</a> | <a href="README.ja.md">日本語</a>
  </p>
</div>

---

## 📖 はじめに

Novel AI Writerは、Tauri、React、TypeScriptで構築されたクロスプラットフォームのデスクトップアプリケーションです。最新のWeb技術とRustの力を組み合わせ、AIアシスタンスを内蔵した高速でネイティブな執筆体験を提供します。

## ✨ 主な機能

- 🚀 **高性能**: TauriとRustベースで、ネイティブレベルのパフォーマンスと低リソース消費を実現します。
- 💻 **クロスプラットフォーム**: Windows、macOS、Linuxでシームレスに動作します。
- 🤖 **AI搭載**: インテリジェントな執筆提案とテキスト生成機能を提供します。
- 🎨 **モダンなUI**: ReactとTailwind CSSを使用したクリーンで直感的なインターフェース。
- 🔒 **プライバシー重視**: ローカルファーストのアーキテクチャにより、あなたの執筆データはデバイス内に保持されます。

## 🛠️ 技術スタック

- **フロントエンド**: React, TypeScript, Vite, Tailwind CSS
- **バックエンド**: Rust, Tauri
- **状態管理**: Zustand / Redux (カスタマイズ可能)

## 🚀 はじめ方

### 前提条件

開始する前に、以下のソフトウェアがインストールされていることを確認してください：
- [Node.js](https://nodejs.org/) (v16+)
- [Rust](https://www.rust-lang.org/tools/install)
- [Tauri Dependencies](https://tauri.app/v1/guides/getting-started/prerequisites)

### インストール手順

1. リポジトリをクローンします:
   ```bash
   git clone https://github.com/yourusername/novel-ai-writer.git
   cd novel-ai-writer
   ```

2. 依存関係をインストールします:
   ```bash
   npm install
   ```

3. 開発モードで実行します:
   ```bash
   npm run tauri dev
   ```

4. 本番用にビルドします:
   ```bash
   npm run tauri build
   ```

## 💻 推奨IDE設定

- [VS Code](https://code.visualstudio.com/)
- [Tauri Extension](https://marketplace.visualstudio.com/items?itemName=tauri-apps.tauri-vscode)
- [rust-analyzer](https://marketplace.visualstudio.com/items?itemName=rust-lang.rust-analyzer)
- [Tailwind CSS IntelliSense](https://marketplace.visualstudio.com/items?itemName=bradlc.vscode-tailwindcss)

## 🤝 貢献について

コントリビューションは大歓迎です！お気軽にPull Requestを送信してください。

1. プロジェクトをForkする
2. フィーチャーブランチを作成する (`git checkout -b feature/AmazingFeature`)
3. 変更をコミットする (`git commit -m 'Add some AmazingFeature'`)
4. ブランチにプッシュする (`git push origin feature/AmazingFeature`)
5. Pull Requestを開く

## 📄 ライセンス

このプロジェクトはMITライセンスの下でライセンスされています。詳細については[LICENSE](LICENSE)ファイルをご覧ください。
