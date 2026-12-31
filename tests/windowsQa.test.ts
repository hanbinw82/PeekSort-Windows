import fs from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";

const PROJECT_ROOT = path.resolve(process.cwd());
const SRC_ROOT = path.join(PROJECT_ROOT, "src");
const RUST_ROOT = path.join(PROJECT_ROOT, "src-tauri", "src");

function walkFiles(dir: string, exts: string[]): string[] {
  const out: string[] = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      out.push(...walkFiles(full, exts));
    } else if (exts.some((ext) => entry.name.endsWith(ext))) {
      out.push(full);
    }
  }
  return out;
}

describe("Windows Design System, Typography & Zero-Purple Guardrails", () => {
  it("enforces zero fractional (.5px) font sizes across all Windows UI source files", () => {
    const files = walkFiles(SRC_ROOT, [".ts", ".tsx", ".css"]);
    const violations: string[] = [];
    const fracRe = /text-\[\d+\.\d+px\]|font-size\s*:\s*\d+\.\d+px|fontSize\s*:\s*["']\d+\.\d+px["']/g;

    for (const file of files) {
      if (file.endsWith(".test.ts")) continue;
      const content = fs.readFileSync(file, "utf-8");
      const matches = content.match(fracRe);
      if (matches) {
        violations.push(`${path.relative(PROJECT_ROOT, file)}: ${matches.join(", ")}`);
      }
    }
    expect(violations).toEqual([]);
  });

  it("defines all 11 Windows integer-grid typography tokens, ClearType rules & CJK font stacks in tokens.css", () => {
    const css = fs.readFileSync(path.join(SRC_ROOT, "styles", "tokens.css"), "utf-8");
    const requiredTokens = [
      "--ck-font-sans",
      "--ck-font-mono",
      "--ck-text-display-lg",
      "--ck-text-headline-lg",
      "--ck-text-headline-md",
      "--ck-text-title-md",
      "--ck-text-body-md",
      "--ck-text-label-lg",
      "--ck-text-body-sm",
      "--ck-text-label-sm",
      "--ck-text-mono-lg",
      "--ck-text-mono-md",
      "--ck-text-mono-sm",
      ".ck-type-headline-lg",
      ".ck-type-body-sm",
      ".ck-type-mono-sm",
      ":root:lang(ja)",
      ":root:lang(ko)",
      ":root:lang(zh-Hant)",
      "text-rendering: auto",
      "min-resolution: 192dpi",
      "tabular-nums",
    ];
    for (const token of requiredTokens) {
      expect(css, `tokens.css missing ${token}`).toContain(token);
    }
  });

  it("strictly enforces Zero-Purple PeekSort Graphite & Cobalt palette in UI components", () => {
    const files = walkFiles(SRC_ROOT, [".tsx", ".css"]);
    const purpleRe = /\b(?:bg|text|border|ring|from|to|via)-(?:purple|violet|fuchsia|indigo)-\d{2,3}\b/g;
    const violations: string[] = [];

    for (const file of files) {
      const content = fs.readFileSync(file, "utf-8");
      const matches = content.match(purpleRe);
      if (matches) {
        violations.push(`${path.relative(PROJECT_ROOT, file)}: ${matches.join(", ")}`);
      }
    }
    expect(violations).toEqual([]);
  });
});

describe("Unbounded <1s Preview Architecture & Offline Compliance", () => {
  it("removes all legacy preview file-size limits and wires raw-binary streaming IPC", () => {
    const pdfStage = fs.readFileSync(
      path.join(SRC_ROOT, "views", "previews", "DocumentAndPdfStage.tsx"),
      "utf-8"
    );
    const officeStage = fs.readFileSync(
      path.join(SRC_ROOT, "views", "previews", "OfficeRichStage.tsx"),
      "utf-8"
    );
    const modelStage = fs.readFileSync(
      path.join(SRC_ROOT, "views", "previews", "Model3DStage.tsx"),
      "utf-8"
    );
    const mediaStage = fs.readFileSync(
      path.join(SRC_ROOT, "views", "previews", "MediaPreviewStage.tsx"),
      "utf-8"
    );
    const richStages = fs.readFileSync(
      path.join(SRC_ROOT, "views", "previews", "RichAndTextStages.tsx"),
      "utf-8"
    );
    const pptxParser = fs.readFileSync(
      path.join(SRC_ROOT, "views", "previews", "pptxParser.ts"),
      "utf-8"
    );

    expect(pdfStage).not.toContain("MAX_PDF_BYTES");
    expect(officeStage).not.toContain("OFFICE_RICH_MAX_BYTES");
    expect(modelStage).not.toContain("MAX_3D_FILE_BYTES");

    expect(pdfStage).toContain("TauriPdfRangeTransport");
    expect(pdfStage).toContain("readLocalFileRange");
    expect(officeStage).toContain("prepareOfficePreviewBytes");
    expect(pptxParser).toContain("onProgress");
    expect(modelStage).toContain("prepare3dPreviewBytes");
    expect(richStages).toContain("readFontPreviewBytes");
    expect(mediaStage).toContain("extractVideoKeyframes(targetPath, 1)");
  });

  it("maintains 100% offline preview stages with zero fetch/XHR network calls", () => {
    const previewFiles = walkFiles(path.join(SRC_ROOT, "views", "previews"), [".ts", ".tsx"]);
    const violations: string[] = [];
    const netRe = /\b(?:window\.)?fetch\s*\(|\bnew\s+XMLHttpRequest\s*\(/g;

    for (const file of previewFiles) {
      const content = fs
        .readFileSync(file, "utf-8")
        .replace(/\/\*[\s\S]*?\*\//g, "")
        .replace(/\/\/[^\n]*/g, "");
      const matches = content.match(netRe);
      if (matches) {
        violations.push(`${path.relative(PROJECT_ROOT, file)}: ${matches.join(", ")}`);
      }
    }
    expect(violations).toEqual([]);
  });

  it("verifies 1:1 parity between every tauriBridge invoke() command and Rust generate_handler![]", () => {
    const bridge = fs.readFileSync(path.join(SRC_ROOT, "services", "tauriBridge.ts"), "utf-8");
    const rustLib = fs.readFileSync(path.join(RUST_ROOT, "lib.rs"), "utf-8");

    const handlerMatch = rustLib.match(/tauri::generate_handler!\[([\s\S]*?)\]/);
    expect(handlerMatch, "tauri::generate_handler! not found in lib.rs").toBeTruthy();
    const registered = new Set(
      (handlerMatch?.[1] ?? "")
        .split(",")
        .map((s: string) => s.trim())
        .filter((s: string) => s.length > 0 && !s.startsWith("//"))
    );

    const invokedCommands = new Set<string>();
    const invokeRe = /invoke(?:<[^>]*>)?\(\s*"([a-z0-9_]+)"/g;
    let m: RegExpExecArray | null;
    while ((m = invokeRe.exec(bridge)) !== null) {
      invokedCommands.add(m[1]);
    }

    expect(invokedCommands.size).toBeGreaterThanOrEqual(35);
    const missingInRust = Array.from(invokedCommands).filter((cmd) => !registered.has(cmd));
    expect(missingInRust, "Frontend invokes unregistered Rust commands").toEqual([]);
  });
});

describe("7-Language i18n Integrity & Legacy Limit Copy Cleanup", () => {
  const locales = ["en", "zh-Hans", "zh-Hant", "ja", "ko", "de", "fr"] as const;

  it("keeps all 7 sharded locale packs complete with zero empty strings and zero 32 MB / 48 MB preview cap copy", () => {
    const localesDir = path.join(SRC_ROOT, "i18n", "locales");
    const manifest = JSON.parse(
      fs.readFileSync(path.join(localesDir, "manifest.json"), "utf-8")
    ) as { languages: Array<{ code: string; file: string; keyCount: number }> };
    expect(manifest.languages.length).toBe(7);

    const packs: Record<string, { strings: Record<string, string> }> = {};
    for (const loc of locales) {
      packs[loc] = JSON.parse(
        fs.readFileSync(path.join(localesDir, `${loc}.json`), "utf-8")
      ) as { strings: Record<string, string> };
    }

    const keys = Object.keys(packs.en.strings);
    expect(keys.length).toBeGreaterThan(200);

    const missing: string[] = [];
    const legacyCapStrings: string[] = [];

    for (const key of keys) {
      for (const loc of locales) {
        const val = packs[loc].strings[key];
        if (typeof val !== "string" || val.trim().length === 0) {
          missing.push(`${key}.${loc}`);
        } else if (
          key.startsWith("preview.") &&
          /(?:32\s*(?:MB|Mo)|48\s*(?:MB|Mo))/i.test(val)
        ) {
          legacyCapStrings.push(`${key}.${loc}: ${val}`);
        }
      }
    }

    expect(missing).toEqual([]);
    expect(legacyCapStrings).toEqual([]);
  });

  it("enforces scroll-to-reveal scrollbars (transparent at rest, revealed via data-ck-scrolling)", () => {
    const css = fs
      .readFileSync(path.join(SRC_ROOT, "styles", "tokens.css"), "utf-8")
      .replace(/\r\n/g, "\n");
    const mainTsx = fs.readFileSync(path.join(SRC_ROOT, "main.tsx"), "utf-8");

    expect(css).toContain('::-webkit-scrollbar-thumb {\n  background: transparent;');
    expect(css).toContain('[data-ck-scrolling="true"]::-webkit-scrollbar-thumb');
    expect(css).not.toContain('.ck-quiet-scroll:hover::-webkit-scrollbar-thumb');
    expect(mainTsx).toContain("installScrollRevealListener()");
  });
});
