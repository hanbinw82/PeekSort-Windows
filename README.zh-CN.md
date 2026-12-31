<div align="center">

<img src="public/peeksort-icon-light.svg" alt="PeekSort" width="72" height="72" />

# PeekSort for Windows

**纯键盘驱动、100% 纯本地离线的 Windows 文件速览与清理工作台**

像刷卡片一样纯键盘极速审阅、秒开预览、去重对比并安全清理成千上万个本地文件 —— **Rust + Tauri 2** 打造，**零 AI · 零遥测 · 零网络依赖**。

[![License: GPL-3.0](https://img.shields.io/badge/License-GPL--3.0-2563EB.svg)](LICENSE)
[![Platform: Windows 10/11](https://img.shields.io/badge/Platform-Windows%2010%2F11-18181B.svg)](https://github.com/hanbinw82/PeekSort-Windows/releases)
[![Built with Rust + Tauri 2](https://img.shields.io/badge/Built%20with-Rust%20%2B%20Tauri%202-18181B.svg)](https://v2.tauri.app/)
[![100% 离线](https://img.shields.io/badge/%E7%BD%91%E7%BB%9C%E8%AF%B7%E6%B1%82-%E9%9B%B6%E8%AF%B7%E6%B1%82-167930.svg)](#隐私与安全保障)
[![macOS App Store](https://img.shields.io/badge/macOS-Mac%20App%20Store-18181B.svg)](https://apps.apple.com/us/app/photo-video-file-cleaner/id6844834485)

[English](README.md) · [简体中文](README.zh-CN.md) · [下载 Windows 安装包](https://github.com/hanbinw82/PeekSort-Windows/releases) · [Mac App Store](https://apps.apple.com/us/app/photo-video-file-cleaner/id6844834485)

<br />

<img src="docs/screenshots/01-workbench.jpg" alt="PeekSort for Windows 主工作台" width="100%" />

</div>

---

## 为什么做 PeekSort？

在 Windows 上清理塞满几千个文件的「下载」或「桌面」一直很痛苦，因为现有工具往往只解决了一半问题：

| 工具 | 擅长什么 | 真正清理时的痛点 |
| :--- | :--- | :--- |
| **WizTree / TreeSize** | 极速扫描磁盘占用树状图 | 只看得到文件名和大小，删之前还是得一个个打开确认内容 |
| **QuickLook / 资源管理器预览** | 单个文件空格预览 | 遇到 RAW / PSD / 压缩包内部 / 超大文本容易卡死或不支持，缺少连续清理与原子撤销流 |
| **PeekSort** | **纯键盘流式决策 + 20+ 格式毫秒直览** | 连按 `J`/`K` 秒看文件内容，`D` 安全进回收站，`M` 多栏归档，`Z` 随时原路撤回 |

### 核心特性

- **100% 纯本地离线 · 可审计零联网**：不包含任何大模型推理、不集成任何统计上报、桌面端编译零 HTTP 客户端依赖，直接查看 `Cargo.toml` 即可验证。
- **毫秒级全格式预览引擎（20+ 类格式免开外部软件）**：
  - **图片与相机 RAW**：PNG、JPEG、WebP、动图 GIF/WebP、SVG、TIFF、BMP、ICO、PSD，以及相机 RAW（`CR2`、`CR3`、`NEF`、`ARW`、`DNG` 等）O(1) 内嵌预览图与 EXIF 提取
  - **PDF 与办公文档**：内置离线 PDF.js 渲染（打包 Adobe CMaps 与标准字体，完整支持中文电子发票/合同与日韩文档）；`DOCX`、`PPTX`、`XLSX` / `XLS` / `ODS` / `CSV` / `TSV` 多工作表预览；`ODT`、`ODP`、`RTF`、`EML`、Outlook `.msg`、韩文 `HWP` / `HWPX`、日文一太郎 `.jtd`
  - **免解压直览压缩包内单文件**：直接浏览并预览 `ZIP`（自动识别 `GB18030` / `Shift_JIS` / `CP949` / `Big5` 编码防乱码）、`7Z`、`RAR`、`TAR`、`TGZ`、`ZST`、`XZ`、`LZH`、`ISO` 等压缩包内文件，通过会话隔离临时目录解压并在切换后自动清理
  - **设计、开发、数据与电子书格式**：Clip Studio Paint (`.clip`)、Affinity 系列、Procreate、GoodNotes、Notability、MindNode、XMind、Jupyter Notebook (`.ipynb`)、EPUB、Kindle (`.mobi` / `.azw3`)、Parquet 表结构与样本行、GGUF / Safetensors 模型头元信息、JSON / JSONL / Plist 树、只读 SQLite 数据表浏览器、Markdown、支持数 GB 超大文件的 O(1) 虚拟文本/十六进制视图、字幕 (`SRT` / `VTT` / `ASS`)、3D 模型 (`GLB` / `GLTF` / `OBJ` / `STL`)、字体样本，以及 `.exe` / `.msi` 安装包对比 Windows 注册表已安装软件状态
  - **音视频**：流式播放、Symphonia 音频波形与前导静音检测、视频关键帧回退及倍速控制
- **重复与相似文件并排对比**：自动聚合同内容重复文件与相似版本，支持并排画布、推荐保留标记、图片同步缩放与 PDF 同步翻页。
- **全键盘操作 + 输入法免疫**：基于硬件扫描码路由，在中/日/韩输入法及 QWERTY / QWERTZ / AZERTY 键盘下均不受干扰；核心决策键位支持自定义并自动处理冲突互换。
- **内置 7 种界面语言**：简体中文、繁體中文、English、日本語、한국어、Deutsch、Français。

---

## 界面预览

<table>
  <tr>
    <td width="50%">
      <img src="docs/screenshots/02-miller-archive.jpg" alt="Miller 多栏归档选择器" width="100%" />
      <p align="center"><b>Miller 多栏归档选择器（按 <code>M</code>）</b><br />方向键逐层浏览目录、<code>/</code> 模糊搜索、<code>N</code> 新建文件夹、<code>Enter</code> 一键归档。</p>
    </td>
    <td width="50%">
      <img src="docs/screenshots/03-keyboard-shortcuts.jpg" alt="可视化键盘快捷键设置" width="100%" />
      <p align="center"><b>可视化键位自定义 &amp; 输入法免疫</b><br />硬件扫描码底层路由，中文/日韩输入法下直接生效，改键自动互换冲突键位。</p>
    </td>
  </tr>
  <tr>
    <td width="50%">
      <img src="docs/screenshots/04-file-types.jpg" alt="9 大文件类型切片与场景预设" width="100%" />
      <p align="center"><b>9 大文件切片 &amp; 场景预设</b><br />左侧 <code>0–9</code> 快捷键动态映射图片、音视频、文档、压缩包、设计源文件与自定义扩展名。</p>
    </td>
    <td width="50%">
      <img src="docs/screenshots/05-scan-scope.jpg" alt="扫描范围与永不扫描白名单" width="100%" />
      <p align="center"><b>多模式扫描范围 &amp; 排除保护</b><br />支持全量扫描、常用目录、外接磁盘与自定义文件夹，并配置永不扫描白名单。</p>
    </td>
  </tr>
</table>

---

## 常用快捷键

| 快捷键 | 功能说明 |
| :--- | :--- |
| `↑` / `↓` 或 `K` / `J` | 上一个 / 下一个文件 |
| `←` / `→` 或 `H` / `L` | PDF 翻页 / 表格切换工作表 / 压缩包条目切换 / 音视频快进退 |
| `Shift` + `←` / `→` | 快速跳转（±5 页） |
| `0` – `9` | 切换动态文件类型切片（`0` 固定为全部文件） |
| `D` / `Delete` | 安全移入 Windows 回收站（支持撤销） |
| `M` | 打开 Miller 多栏归档选择器（`1–9` 快捷槽位、`/` 模糊搜索、`N` 新建文件夹） |
| `Shift+M` | 重复归档到上一次目标目录 |
| `Z` / `Ctrl+Z` | 事务级原子撤销（从回收站原路还原、移回原位或还原重命名） |
| `F2` / `Ctrl+E` | 原地重命名 |
| `Space` | 播放/暂停音视频、缩放切换或对比模式下切换保留状态 |
| `Ctrl+A` / `Shift+↑↓` | 批量多选 |
| `Ctrl+Shift+E` | 释放云盘本地副本（调用 `CfDehydratePlaceholder`） |
| `Ctrl+R` | 重新扫描当前范围 |
| `Ctrl+O` | 选择自定义扫描文件夹 |
| `Ctrl+,` | 打开设置 |
| `?` | 打开快捷键速查表 |

---

## 隐私与安全保障

1. **只进回收站 + 原子撤销**：删除调用 Windows COM `IFileOperation` (`FOFX_RECYCLEONDELETE`) 并追踪回收站 `$I`/`$R` 记录，按 `Z` 可原路无损还原。
2. **仅清理本次会话移入项**：绝不调用 `SHEmptyRecycleBin` 清空系统回收站，仅操作 PeekSort 当前会话移入的文件。
3. **文件占用进程定位**：遇到 `ERROR_SHARING_VIOLATION` 时通过 Windows Restart Manager (`RmGetList`) 精确提示占用文件的进程名称。
4. **云盘占位符保护**：集成 Windows Cloud Filter API，扫描和预览绝不误触发 OneDrive 等云盘强制下载，删除云同步文件前弹出安全提醒。
5. **独立进程沙盒 Worker**：将重型二进制/格式解析隔离在 `peeksort-preview-worker` 独立子进程中运行，畸形文件触发超时或崩溃时自动隔离自愈，不拖垮主程序。
6. **零网络依赖**：桌面端完全移除 HTTP 客户端依赖，纯本地运行。

---

## 下载安装

前往 [Releases](https://github.com/hanbinw82/PeekSort-Windows/releases) 页面下载最新 Windows 安装包：

- **NSIS 安装版**（`PeekSort_*_x64-setup.exe`）— 推荐普通用户使用
- **MSI 安装包**（`PeekSort_*_x64_en-US.msi`）— 适合企业批量部署

> **系统要求**：Windows 10 (1809+) 或 Windows 11 (x64)，需 Microsoft Edge WebView2 运行时（Windows 11 及新版 Windows 10 已内置）。
>
> **SmartScreen 提示说明**：GitHub 社区构建暂未购买昂贵的 EV 代码签名证书，首次运行可能触发 Windows SmartScreen 拦截提示。可通过 Release 附带的 `SHA256SUMS.txt` 校验哈希，或按下方步骤自行从源码编译。

---

## 从源码构建

### 环境要求

- **Windows 10 / 11 (x64)**
- [Rust (stable)](https://rustup.rs/)
- [Node.js 22+](https://nodejs.org/)
- [Visual Studio Build Tools 2022](https://visualstudio.microsoft.com/visual-cpp-build-tools/)（勾选「使用 C++ 的桌面开发」）

### 开发与测试命令

```bash
git clone https://github.com/hanbinw82/PeekSort-Windows.git
cd PeekSort-Windows
npm ci

# 前端类型检查、构建与 Vitest 单元测试
npm run build
npm test

# 预览引擎 Rust 单元测试
cargo test --manifest-path preview-engine/Cargo.toml

# Tauri 后端 Rust 单元测试
cargo test --manifest-path src-tauri/Cargo.toml

# 启动桌面开发模式
npm run tauri dev
```

### 构建生产安装包（含沙盒 Worker Sidecar）

```bash
npm run build:with-worker
```

生成的安装包位于 `src-tauri/target/release/bundle/{nsis,msi}/`。

---

## macOS 原生版

如果你同时也在用 Mac，PeekSort 还提供基于 Swift + SwiftUI 打造的 **macOS 原生版**（共享同一套纯本地离线理念与 Rust O(1) 预览内核，并深度集成 macOS QuickLook、VideoToolbox 硬件解码与访达废纸篓）。

👉 前往 **[Mac App Store 下载](https://apps.apple.com/us/app/photo-video-file-cleaner/id6844834485)**

---

## 参与贡献与联系作者

欢迎提交 Issue 和 Pull Request！请先阅读 [CONTRIBUTING.md](CONTRIBUTING.md)；如发现安全漏洞，请查看 [SECURITY.md](SECURITY.md)。

- **问题反馈 / 功能建议**：[GitHub Issues](https://github.com/hanbinw82/PeekSort-Windows/issues)
- **微信联系作者 / 交流反馈**（添加请备注 `PeekSort`）：

<img src="docs/contact-wechat.jpg" alt="作者微信二维码" width="200" />

## 开源协议

本项目基于 **GNU General Public License v3.0 (`GPL-3.0-only`)** 开源，完整条款见 [LICENSE](LICENSE)。
