<div align="center">

<img src="public/peeksort-icon-light.svg" alt="PeekSort" width="72" height="72" />

# PeekSort for Windows

**Keyboard-first, 100% offline file triage & cleanup workbench for Windows.**

Triage, instant-preview, deduplicate, and safely clean thousands of local files without touching your mouse — built with **Rust + Tauri 2**. Zero AI, zero telemetry, zero outbound HTTP dependencies.

[![License: GPL-3.0](https://img.shields.io/badge/License-GPL--3.0-2563EB.svg)](LICENSE)
[![Platform: Windows 10/11](https://img.shields.io/badge/Platform-Windows%2010%2F11-18181B.svg)](https://github.com/hanbinw82/PeekSort-Windows/releases)
[![Built with Rust + Tauri 2](https://img.shields.io/badge/Built%20with-Rust%20%2B%20Tauri%202-18181B.svg)](https://v2.tauri.app/)
[![100% Offline](https://img.shields.io/badge/Network-Zero%20Requests-167930.svg)](#privacy--safety)
[![macOS App Store](https://img.shields.io/badge/macOS-Mac%20App%20Store-18181B.svg)](https://apps.apple.com/us/app/photo-video-file-cleaner/id6844834485)

[English](README.md) · [简体中文](README.zh-CN.md) · [Download Installer](https://github.com/hanbinw82/PeekSort-Windows/releases) · [Mac App Store](https://apps.apple.com/us/app/photo-video-file-cleaner/id6844834485)

<br />

<img src="docs/screenshots/01-workbench.jpg" alt="PeekSort for Windows Workbench" width="100%" />

</div>

---

## Why PeekSort?

Cleaning a bloated `Downloads`, `Desktop`, or archive drive on Windows is painful because existing tools only solve half the problem:

| Tool | What it's great at | Where triage breaks down |
| :--- | :--- | :--- |
| **WizTree / TreeSize** | Finding huge folders & space hogs | Shows file names and sizes, not file contents — you still have to open each file to decide |
| **QuickLook / Explorer Preview** | Previewing one file at a time | Slow on heavy formats, breaks on RAW/PSD/archive interiors, no batch triage or atomic undo workflow |
| **PeekSort** | **Rapid keyboard triage + instant multi-format preview** | Hold `J`/`K` to inspect 20+ formats in milliseconds, `D` to Recycle Bin, `M` to file away in Miller columns, `Z` to undo anything atomically |

### Key Highlights

- **100% Pure Local & Provably Offline** — No AI models, no cloud APIs, no telemetry SDK, no update phone-home. Desktop builds compile with **zero HTTP client dependencies** (`Cargo.toml` is directly auditable).
- **Zero-Latency Preview Engine (20+ File Families)** — Built in Rust (`preview-engine` + sandboxed worker sidecar) so heavy files open in milliseconds without launching external apps:
  - **Images & Camera RAW**: PNG, JPEG, WebP, animated GIF/WebP, SVG, TIFF, BMP, ICO, PSD, plus O(1) embedded JPEG & EXIF extraction for Camera RAW (`CR2`, `CR3`, `NEF`, `ARW`, `DNG`, etc.)
  - **PDF & Office Documents**: Fully offline PDF.js canvas viewer (with bundled Adobe CMaps & standard fonts for CJK documents), `DOCX`, `PPTX`, `XLSX` / `XLS` / `ODS` / `CSV` / `TSV` multi-sheet tables, `ODT`, `ODP`, `RTF`, `EML`, Outlook `.msg`, Korean `HWP` / `HWPX`, Japanese Ichitaro `.jtd`
  - **Preview *Inside* Archives Without Extracting**: Browse and inspect files directly inside `ZIP` (with automatic `Shift_JIS` / `CP949` / `Big5` / `GB18030` filename decoding), `7Z`, `RAR`, `TAR`, `TGZ`, `ZST`, `XZ`, `LZH`, `ISO`, and more via session-isolated temp slots with automatic cleanup
  - **Creative, Dev, Data & eBook Formats**: Clip Studio Paint (`.clip`), Affinity (`.afdesign` / `.afphoto` / `.afpub`), Procreate, GoodNotes, Notability, MindNode, XMind, Jupyter Notebook (`.ipynb`), EPUB, Kindle (`.mobi` / `.azw3`), Parquet (schema + sample rows), GGUF / Safetensors metadata headers, JSON / JSONL / Plist tree, read-only SQLite table inspector, Markdown, O(1) virtualized code/text & hex viewers for multi-GB files, subtitles (`SRT` / `VTT` / `ASS`), 3D models (`GLB` / `GLTF` / `OBJ` / `STL`), fonts, and `.exe` / `.msi` installed-app status via Windows Registry
  - **Audio & Video**: Streaming playback, Symphonia waveform & leading-silence detection, keyframe fallback, and playback speed control
- **Duplicate & Similar File Comparison**: Side-by-side comparison stage for exact duplicates and similar versions, with keep-recommended presets and synchronized image zoom / PDF paging.
- **Keyboard-First & IME-Immune**: Hardware scan-code routing works reliably under Chinese, Japanese, and Korean IMEs as well as QWERTY / QWERTZ / AZERTY keyboards. Core single-key bindings are customizable with automatic conflict swapping.
- **7 Built-in UI Languages**: English, 简体中文, 繁體中文, 日本語, 한국어, Deutsch, Français.

---

## Screenshots

<table>
  <tr>
    <td width="50%">
      <img src="docs/screenshots/02-miller-archive.jpg" alt="Miller Columns Archive Picker" width="100%" />
      <p align="center"><b>Miller Columns Archive Picker (<code>M</code>)</b><br />Browse folders, fuzzy-filter with <code>/</code>, create folders with <code>N</code>, and move with <code>Enter</code>.</p>
    </td>
    <td width="50%">
      <img src="docs/screenshots/03-keyboard-shortcuts.jpg" alt="Interactive Keyboard Shortcuts" width="100%" />
      <p align="center"><b>Visual IME-Immune Key Rebinding</b><br />Hardware scan-code routing with automatic conflict swapping across QWERTY/QWERTZ/AZERTY/CJK IMEs.</p>
    </td>
  </tr>
  <tr>
    <td width="50%">
      <img src="docs/screenshots/04-file-types.jpg" alt="9 File Type Slices and Persona Presets" width="100%" />
      <p align="center"><b>9 Dynamic File Slices &amp; Persona Presets</b><br />Map <code>0–9</code> shortcuts to media, docs, archives, design files, code, and custom extensions.</p>
    </td>
    <td width="50%">
      <img src="docs/screenshots/05-scan-scope.jpg" alt="Scan Scope and Exclusions" width="100%" />
      <p align="center"><b>Flexible Scan Scopes &amp; Protection Rules</b><br />Scan hot spots, full disk, external drives, or custom folders while protecting cloud/dev directories.</p>
    </td>
  </tr>
</table>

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

PeekSort is engineered with strict local-safety invariants:

1. **Recycle Bin First, Atomic Undo**: Deletions use Windows COM `IFileOperation` (`FOFX_RECYCLEONDELETE`) and track `$I`/`$R` Recycle Bin entries so pressing `Z` restores files to their exact original paths.
2. **Scoped Session Empty**: PeekSort **never** calls `SHEmptyRecycleBin`. Emptying inside PeekSort only touches items moved to the Recycle Bin by PeekSort during the current session.
3. **Locking Process Detection**: Uses Windows Restart Manager (`RmGetList`) to identify the exact process locking a file on `ERROR_SHARING_VIOLATION`.
4. **Cloud Placeholder Protection**: Uses Windows Cloud Filter APIs to detect OneDrive/cloud placeholders without triggering unwanted downloads, and warns before trashing cloud-synced files.
5. **Out-of-Process Sandboxed Worker**: Heavy binary/format inspection runs inside an isolated `peeksort-preview-worker` sidecar process with length-prefixed JSON IPC and panic/timeout auto-recovery.
6. **Zero Network Footprint**: No HTTP client crate, no analytics SDK, no update checker phone-home, and zero outbound requests.

---

## Installation

Download the latest Windows installer from the [Releases](https://github.com/hanbinw82/PeekSort-Windows/releases) page:

- **NSIS Installer** (`PeekSort_*_x64-setup.exe`) — Recommended for most users
- **MSI Package** (`PeekSort_*_x64_en-US.msi`) — For enterprise / scripted deployment

> **System Requirements**: Windows 10 (1809+) or Windows 11 (x64) with Microsoft Edge WebView2 Runtime (pre-installed on Windows 11 and modern Windows 10).
>
> **SmartScreen Notice**: Community GitHub releases are currently unsigned, so Windows SmartScreen may show a "Windows protected your PC" prompt on first run. You can verify the `SHA256SUMS.txt` checksum in the release or build directly from source below.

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

## Also on macOS

Use a Mac too? **PeekSort for macOS** is a native Swift + SwiftUI edition sharing the same offline-first design and O(1) Rust preview core, with macOS QuickLook, VideoToolbox hardware decoding, and Finder Trash integration.

👉 Download on the **[Mac App Store](https://apps.apple.com/us/app/photo-video-file-cleaner/id6844834485)**

---

## Contributing & Contact

Contributions and feedback are welcome! Please read [CONTRIBUTING.md](CONTRIBUTING.md) before opening a pull request, and check [SECURITY.md](SECURITY.md) for reporting security issues.

- **Bug reports & feature requests**: [GitHub Issues](https://github.com/hanbinw82/PeekSort-Windows/issues)

<details>
<summary><b>WeChat (Chinese Community / Contact Author)</b></summary>
<br />
<p>Scan to add the author on WeChat (please note <code>PeekSort</code>):</p>
<img src="docs/contact-wechat.jpg" alt="Author WeChat QR Code" width="200" />
</details>

## License

Copyright © 2026 PeekSort Contributors.

Licensed under the **GNU General Public License v3.0** (`GPL-3.0-only`). See [LICENSE](LICENSE) for full terms.
