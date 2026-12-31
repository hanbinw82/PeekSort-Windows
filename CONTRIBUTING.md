# Contributing to PeekSort for Windows

Thank you for your interest in contributing to **PeekSort for Windows**!

## Core Principles

Please keep these non-negotiable project invariants in mind when proposing changes:

1. **100% Pure Local & Offline** — Do not introduce telemetry, analytics, cloud APIs, AI models, or outbound network dependencies (`reqwest`, `fetch`, `XMLHttpRequest`, etc.).
2. **Safety First** — File deletion must always route through Windows Recycle Bin (`IFileOperation`) with transaction-level undo. Never call `SHEmptyRecycleBin` or perform silent permanent deletion of arbitrary user files.
3. **Keyboard-First & IME-Immune** — New interactive flows should support full keyboard navigation and respect hardware scan-code routing so CJK IMEs and non-US layouts continue to work seamlessly.
4. **Restrained Graphite & Cobalt Design System** — Use the CSS design tokens in `src/styles/tokens.css` (zero fractional font sizes, zero purple palette classes, tabular numerals for counters/sizes).
5. **7-Language i18n Parity** — Any new user-facing string must be added across all 7 locale packs under `src/i18n/locales/` (`en`, `zh-Hans`, `zh-Hant`, `ja`, `ko`, `de`, `fr`).

## Local Development Workflow

1. Fork the repository and create a feature branch:
   ```bash
   git checkout -b feat/your-feature-name
   ```
2. Install dependencies:
   ```bash
   npm ci
   ```
3. Run all verification checks before opening a PR:
   ```bash
   npm run build
   npm test
   cargo test --manifest-path preview-engine/Cargo.toml
   cargo test --manifest-path src-tauri/Cargo.toml
   ```
4. Open a Pull Request describing the motivation, changes, and test results.

## Licensing

By contributing to PeekSort for Windows, you agree that your contributions will be licensed under the **GNU General Public License v3.0 (`GPL-3.0-only`)**.
