<div align="center">

<img src="public/peeksort-icon-light.svg" alt="PeekSort" width="72" height="72" />

# PeekSort for Windows

**纯键盘驱动、100% 纯本地离线的 Windows 文件速览与清理工作台**

无需鼠标，毫秒级预览、分类归档、去重对比并安全清理成千上万个本地文件。

[![License: GPL-3.0](https://img.shields.io/badge/License-GPL--3.0-2563EB.svg)](LICENSE)
[![Platform: Windows 10/11](https://img.shields.io/badge/Platform-Windows%2010%2F11-18181B.svg)](https://github.com/hanbinw82/PeekSort-Windows/releases)
[![Tauri 2 + Rust](https://img.shields.io/badge/Built%20with-Tauri%202%20%2B%20Rust-18181B.svg)](https://v2.tauri.app/)
[![100% 离线](https://img.shields.io/badge/%E7%BD%91%E7%BB%9C%E8%AF%B7%E6%B1%82-%E9%9B%B6%E8%AF%B7%E6%B1%82-167930.svg)](#隐私与安全保障)

[English](README.md) · [简体中文](README.zh-CN.md)

</div>

---

## 核心特性

传统磁盘清理工具只展示文件名或体积树状图，让你在删除前无法确认文件内容。PeekSort 将文件整理变为**零延迟、全键盘流式决策体验**：

- **100% 纯本地离线 · 零 AI · 零网络请求**：不包含任何端侧/云端大模型、不集成任何统计上报 SDK、Rust 后端已彻底移除 HTTP 客户端依赖，所有文件解析完全在本地完成。
- **毫秒级全格式预览引擎（20+ 类格式原生速览）**：
  - **图片与相机 RAW**：PNG、JPEG、WebP、动图 GIF/WebP、SVG、TIFF、BMP、ICO、PSD，以及相机 RAW（`CR2`、`CR3`、`NEF`、`ARW`、`DNG` 等）内嵌预览图与 EXIF 解析
  - **PDF 与办公文档**：内置离线 PDF.js 渲染（打包 Adobe CMaps 与标准字体，完整支持中文电子发票/合同与日韩文档）；`DOCX`、`PPTX`、`XLSX` / `XLS` / `ODS` / `CSV` / `TSV` 多工作表预览；`ODT`、`ODP`、`RTF`、`EML`、Outlook `.msg`、韩文 `HWP` / `HWPX`、日文一太郎 `.jtd`
  - **压缩包内单文件直览**：直接浏览并预览 `ZIP`（自动识别 `GB18030` / `Shift_JIS` / `CP949` / `Big5` 编码防乱码）、`7Z`、`RAR`、`TAR`、`TGZ`、`ZST`、`XZ`、`LZH`、`ISO` 等压缩包内文件，通过会话隔离临时目录流式解压并在切换后自动清理
  - **设计、开发与电子书格式**：Clip Studio Paint (`.clip`)、Affinity 系列、Procreate、GoodNotes、Notability、MindNode、XMind、Jupyter Notebook (`.ipynb`)、EPUB、Kindle (`.mobi` / `.azw3`)、JSON / JSONL / Plist 树、只读 SQLite 数据表浏览器、Markdown、支持大文件 O(1) 虚拟滚动的代码视图、字幕 (`SRT` / `VTT` / `ASS`)、3D 模型 (`GLB` / `GLTF` / `OBJ` / `STL`)、字体样本，以及 `.exe` / `.msi` 安装包对比 Windows 注册表已安装软件状态
  - **音视频**：流式播放、Symphonia 音频波形与前导静音检测、视频关键帧回退及倍速控制
- **重复与相似文件并排对比**：自动聚合同内容重复文件与相似文件，支持并排画布、推荐保留标记、图片同步缩放与 PDF 同步翻页。
- **全键盘操作 + 输入法免疫**：基于硬件扫描码路由，在中/日/韩输入法及 QWERTY / QWERTZ / AZERTY 键盘下均不受干扰；核心决策键位支持自定义并自动处理冲突互换。
- **内置 7 种界面语言**：简体中文、繁體中文、English、日本語、한국어、Deutsch、Français。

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
5. **独立进程沙盒 Worker**：支持将解析核心隔离在 `peeksort-preview-worker` 独立子进程中运行，畸形文件不会导致主程序崩溃。
6. **零网络依赖**：移除所有 HTTP/联网依赖，完全本地运行。

---

## 下载安装

前往 [Releases](https://github.com/hanbinw82/PeekSort-Windows/releases) 页面下载最新 Windows 安装包：

- **NSIS 安装版**（`PeekSort_*_x64-setup.exe`）— 推荐普通用户使用
- **MSI 安装包**（`PeekSort_*_x64_en-US.msi`）— 适合企业批量部署

> **系统要求**：Windows 10 (1809+) 或 Windows 11 (x64)，需 Microsoft Edge WebView2 运行时（Windows 11 及新版 Windows 10 已内置）。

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

## 参与贡献

欢迎提交 Issue 和 Pull Request！请先阅读 [CONTRIBUTING.md](CONTRIBUTING.md)；如发现安全漏洞，请查看 [SECURITY.md](SECURITY.md)。

## 开源协议

本项目基于 **GNU General Public License v3.0 (`GPL-3.0-only`)** 开源，完整条款见 [LICENSE](LICENSE)。
