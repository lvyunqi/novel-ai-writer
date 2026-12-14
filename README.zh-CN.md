<div align="center">
  <img alt="Novel AI Writer Logo" src="public/vite.svg" width="120" height="120" />

  <h1>Novel AI Writer</h1>

  <p>
    <strong>由 AI 驱动的现代智能写作助手</strong>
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

**[对话创作指南](docs/CONVERSATION_STUDIO.md)**　从项目页选择「一句话开始创作」，或打开旧书后进入「对话创作」。可以边写边插话、补纲和手改，原有向导和编辑器继续可用。

---

## 📖 简介

Novel AI Writer 是一款使用 Tauri、React 和 TypeScript 构建的跨平台桌面应用程序。它结合了现代 Web 技术和 Rust 的强大性能，提供快速、原生的写作体验，并内置了 AI 辅助功能。

## ✨ 特性

- 🚀 **高性能**: 基于 Tauri 和 Rust 构建，提供原生级别的性能和极低的资源消耗。
- 💻 **跨平台**: 在 Windows、macOS 和 Linux 上无缝运行。
- 🤖 **AI 驱动**: 提供智能写作建议和文本生成功能。
- 🎨 **现代界面**: 使用 React 和 Tailwind CSS 打造的清晰、直观的用户界面。
- 🔒 **隐私至上**: 本地优先架构，确保您的创作数据只保留在您的设备上。

## 🛠️ 技术栈

- **前端**: React, TypeScript, Vite, Tailwind CSS
- **后端**: Rust, Tauri
- **状态管理**: Zustand / Redux (可自定义)

## 🚀 快速开始

### 预备环境

在开始之前，请确保您已经安装了以下软件:
- [Node.js](https://nodejs.org/) (v16+)
- [Rust](https://www.rust-lang.org/tools/install)
- [Tauri 依赖](https://tauri.app/v1/guides/getting-started/prerequisites)

### 安装步骤

1. 克隆代码仓库:
   ```bash
   git clone https://github.com/lvyunqi/novel-ai-writer.git
   cd novel-ai-writer
   ```

2. 安装依赖:
   ```bash
   npm install
   ```

3. 运行开发模式:
   ```bash
   npm run tauri dev
   ```

4. 构建生产版本:
   ```bash
   npm run tauri build
   ```

## 写作 Agent 自测

运行 `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib` 可离线检查千章检索、动态记忆、查证、独立审稿和 20 章模拟写作。配置模型环境变量后，运行 `npm run test:agent:live -- signal` 可通过真实接口测试一章，`npm run test:agent:live -- arc20` 会连续生成、审稿并核验 20 章，均可能产生费用。也可在 GitHub Actions 单独发起测试。详见[评测说明](scripts/AGENT_EVALUATION.md)。

## 💻 推荐 IDE 配置

- [VS Code](https://code.visualstudio.com/)
- [Tauri Extension](https://marketplace.visualstudio.com/items?itemName=tauri-apps.tauri-vscode)
- [rust-analyzer](https://marketplace.visualstudio.com/items?itemName=rust-lang.rust-analyzer)
- [Tailwind CSS IntelliSense](https://marketplace.visualstudio.com/items?itemName=bradlc.vscode-tailwindcss)

## 🤝 贡献指南

我们非常欢迎所有的贡献！请随时提交 Pull Request。

1. Fork 本项目
2. 创建您的特性分支 (`git checkout -b feature/AmazingFeature`)
3. 提交您的修改 (`git commit -m 'Add some AmazingFeature'`)
4. 推送到该分支 (`git push origin feature/AmazingFeature`)
5. 开启一个 Pull Request

## 📄 开源协议

本项目基于 MIT 协议开源 - 查看 [LICENSE](LICENSE) 文件了解更多详情。
