<div align="center">

<img src="public/peeksort-icon-light.svg" alt="PeekSort" width="72" height="72" />

# PeekSort for Windows

**Keyboard-first, 100% offline file triage & cleanup workbench for Windows.**

Preview, sort, archive, deduplicate, and safely clean thousands of files without ever touching your mouse.

[![License: GPL-3.0](https://img.shields.io/badge/License-GPL--3.0-2563EB.svg)](LICENSE)
[![Platform: Windows 10/11](https://img.shields.io/badge/Platform-Windows%2010%2F11-18181B.svg)](https://github.com/hanbinw82/PeekSort-Windows/releases)
[![Tauri 2 + Rust](https://img.shields.io/badge/Built%20with-Tauri%202%20%2B%20Rust-18181B.svg)](https://v2.tauri.app/)
[![100% Offline](https://img.shields.io/badge/Network-Zero%20Requests-167930.svg)](#privacy--safety)

[English](README.md) · [简体中文](README.zh-CN.md)

</div>

---

## Why PeekSort?

Most disk cleaners only show treemaps or blind file lists — forcing you to guess what a file actually contains before deleting or organizing it. PeekSort turns file cleanup into a **zero-latency, keyboard-driven review flow**:

- **100% Pure Local & Offline** — Zero AI models, zero telemetry, zero HTTP client dependencies, zero network requests. Every parser runs locally on your machine.
- **Instant Multi-Format Preview Engine** — Inspect 20+ file families in milliseconds without launching external apps:
  - **Images & Camera RAW**: PNG, JPEG, WebP, animated GIF/WebP, SVG, TIFF, BMP, ICO, PSD, plus embedded preview & EXIF extraction for Camera RAW (`CR2`, `CR3`, `NEF`, `ARW`, `DNG`, etc.)
  - **PDF & Office Documents**: Fully offline PDF.js canvas viewer (with bundled Adobe CMaps & standard fonts for CJK documents), `DOCX`, `PPTX`, `XLSX` / `XLS` / `ODS` / `CSV` / `TSV` multi-sheet tables, `ODT`, `ODP`, `RTF`, `EML`, Outlook `.msg`, Korean `HWP` / `HWPX`, Japanese Ichitaro `.jtd`
  - **Archives (Single-File Direct Preview)**: Browse and preview files *inside* `ZIP` (with automatic `Shift_JIS` / `CP949` / `Big5` / `GB18030` filename decoding), `7Z`, `RAR`, `TAR`, `TGZ`, `ZST`, `XZ`, `LZH`, `ISO`, and more via session-isolated temp slots with automatic cleanup
  - **Creative, Dev & eBook Formats**: Clip Studio Paint (`.clip`), Affinity (`.afdesign` / `.afphoto` / `.afpub`), Procreate, GoodNotes, Notability, MindNode, XMind, Jupyter Notebook (`.ipynb`), EPUB, Kindle (`.mobi` / `.azw3`), JSON / JSONL / Plist tree, read-only SQLite table inspector, Markdown, syntax-highlighted code with O(1) virtualized scrolling, subtitles (`SRT` / `VTT` / `ASS`), 3D models (`GLB` / `GLTF` / `OBJ` / `STL`), fonts, and `.exe` / `.msi` installed-app detection via Windows Registry
  - **Audio & Video**: Streaming playback, Symphonia waveform & leading-silence detection, keyframe fallback, and playback speed control
- **Duplicate & Similar File Comparison**: Side-by-side comparison stage for exact duplicates and visually similar files, with keep-recommended presets and synchronized zoom / PDF paging.
- **Keyboard-First & IME-Immune**: Hardware scan-code routing works seamlessly under Chinese, Japanese, and Korean IMEs as well as QWERTY / QWERTZ / AZERTY layouts. All core single-key bindings are customizable with automatic conflict swapping.
- **7 Built-in UI Languages**: English, 简体中文, 繁體中文, 日本語, 한국어, Deutsch, Français.

---

## Core Keyboard Shortcuts

| Shortcut | Action |
| :--- | :--- |
| `↑` / `↓` or `K` / `J` | Previous / Next file |
| `←` / `→` or `H` / `L` | Step PDF page / Spreadsheet sheet / Archive entry / Media seek |
| `Shift` + `←` / `→` | Fast jump (±5 pages) |
| `0` – `9` | Switch dynamic file-type slices (`0` = All files) |
| `D` / `Delete` | Move to Windows Recycle Bin (undoable) |
| `M` | Open Miller Columns archive picker (`1–9` quick slots, `/` search, `N` new folder) |
| `Shift+M` | Repeat last archive destination |
| `Z` / `Ctrl+Z` | Atomic undo (restores from Recycle Bin, moves back, or reverses rename) |
| `F2` / `Ctrl+E` | Inline rename |
| `Space` | Play / Pause media, zoom toggle, or keep toggle in comparison mode |
| `Ctrl+A` / `Shift+↑↓` | Multi-select files |
| `Ctrl+Shift+E` | Dehydrate cloud placeholder (`CfDehydratePlaceholder` for OneDrive / cloud drives) |
| `Ctrl+R` | Rescan current scope |
| `Ctrl+O` | Pick custom folder(s) |
| `Ctrl+,` | Open Settings |
| `?` | Toggle shortcut cheat sheet |

---

## Privacy & Safety

PeekSort is engineered with strict safety invariants:

1. **Recycle Bin First, Atomic Undo**: Deletions use Windows COM `IFileOperation` (`FOFX_RECYCLEONDELETE`) and track `$I`/`$R` Recycle Bin entries so pressing `Z` restores files to their exact original paths.
2. **Scoped Session Empty**: PeekSort **never** calls `SHEmptyRecycleBin`. Emptying inside PeekSort only touches items moved to the Recycle Bin by PeekSort during the current session.
3. **Locking Process Detection**: Uses Windows Restart Manager (`RmGetList`) to identify the exact process locking a file on `ERROR_SHARING_VIOLATION`.
4. **Cloud Placeholder Protection**: Uses Windows Cloud Filter APIs to detect OneDrive/cloud placeholders without triggering unwanted downloads, and warns before trashing cloud-synced files.
5. **Out-of-Process Sandboxed Worker**: Heavy binary/format inspection can run inside an isolated `peeksort-preview-worker` sidecar process with length-prefixed JSON IPC and panic isolation.
6. **Zero Network Footprint**: No HTTP client crate, no analytics SDK, no update checker phone-home, and zero outbound requests.

---

## Installation

Download the latest Windows installer from the [Releases](https://github.com/hanbinw82/PeekSort-Windows/releases) page:

- **NSIS Installer** (`PeekSort_*_x64-setup.exe`) — Recommended for most users
- **MSI Package** (`PeekSort_*_x64_en-US.msi`) — For enterprise / winget-style deployment

> **System Requirements**: Windows 10 (1809+) or Windows 11 (x64) with Microsoft Edge WebView2 Runtime (pre-installed on Windows 11 and modern Windows 10).

---

## Building from Source

### Prerequisites

- **Windows 10 / 11 (x64)**
- [Rust (stable)](https://rustup.rs/)
- [Node.js 22+](https://nodejs.org/)
- [Visual Studio Build Tools 2022](https://visualstudio.microsoft.com/visual-cpp-build-tools/) with **Desktop development with C++**

### Development & Testing

```bash
git clone https://github.com/hanbinw82/PeekSort-Windows.git
cd PeekSort-Windows
npm ci

# Frontend type-check, production bundle, and Vitest suite
npm run build
npm test

# Preview engine Rust unit & integration tests
cargo test --manifest-path preview-engine/Cargo.toml

# Tauri backend Rust tests
cargo test --manifest-path src-tauri/Cargo.toml

# Launch desktop app in dev mode
npm run tauri dev
```

### Production Build (with Sandboxed Preview Worker Sidecar)

```bash
npm run build:with-worker
```

Installers will be generated under `src-tauri/target/release/bundle/{nsis,msi}/`.

---

## Project Architecture

```text
PeekSort-Windows/
├── src/                    # React 19 + TypeScript + Tailwind CSS 4 + Zustand UI
│   ├── components/         # Design primitives, Liquid Space Tank, TitleBar
│   ├── i18n/               # 7-language lazy-loaded locale engine
│   ├── keyboard/           # Scan-code IME-immune keyboard router
│   ├── services/           # Typed Tauri IPC bridge
│   ├── store/              # Workbench state & atomic undo orchestration
│   └── views/              # Main workbench, comparison stage, Miller archive, 20+ preview stages
├── src-tauri/              # Rust + Tauri 2 desktop backend & Win32/COM integrations
│   └── src/
│       ├── actions/        # Atomic Trash/Archive/Rename & transaction undo engine
│       ├── parsers/        # Office, OLE2, Archive, Rich/International format parsers
│       ├── platform/       # Win32 COM IFileOperation, Restart Manager, Cloud Filters, Preview Handler
│       ├── preview/        # Preview router & media fallback decoder
│       └── scanner/        # Parallel multi-root filesystem scanner & deduplicator
├── preview-engine/         # Shared O(1) Rust preview core & sandboxed sidecar worker
│   ├── formats.json        # Single source of truth for format & persona presets
│   └── crates/
│       ├── peeksort-preview-core/
│       ├── peeksort-preview-worker/
│       └── peeksort-preview-bench/
└── scripts/
    └── prepare-worker-sidecar.mjs
```

---

## Contributing

Contributions are welcome! Please read [CONTRIBUTING.md](CONTRIBUTING.md) before opening a pull request, and check [SECURITY.md](SECURITY.md) for reporting security issues.

## License

Copyright © 2026 PeekSort Contributors.

Licensed under the **GNU General Public License v3.0** (`GPL-3.0-only`). See [LICENSE](LICENSE) for full terms.
