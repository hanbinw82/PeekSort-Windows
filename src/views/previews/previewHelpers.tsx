import React, { useEffect, useMemo, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { AlertTriangle, ExternalLink, FolderOpen, RefreshCw } from "lucide-react";
import { isTauriRuntime, tauriApi } from "../../services/tauriBridge";
import { t, tf } from "../../i18n";
import type { AppLanguage } from "../../types/peeksort";

/** Subtle transparency checkerboard style (adapts to light/dark via alpha neutral squares). */
export const CHECKERBOARD_STYLE: React.CSSProperties = {
  backgroundImage:
    "linear-gradient(45deg, rgba(128,128,128,0.11) 25%, transparent 25%), " +
    "linear-gradient(-45deg, rgba(128,128,128,0.11) 25%, transparent 25%), " +
    "linear-gradient(45deg, transparent 75%, rgba(128,128,128,0.11) 75%), " +
    "linear-gradient(-45deg, transparent 75%, rgba(128,128,128,0.11) 75%)",
  backgroundSize: "16px 16px",
  backgroundPosition: "0 0, 0 8px, 8px -8px, -8px 0px",
};

/** Compact segmented toggle matching macOS PeekSortTheme (Restrained Graphite & Cobalt). */
export function CompactSegmentedToggle<T extends string | number | boolean>({
  options,
  value,
  onChange,
}: {
  options: Array<{ value: T; label: string; icon?: React.ReactNode }>;
  value: T;
  onChange: (next: T) => void;
}) {
  return (
    <div
      className="inline-flex items-center gap-0.5 p-0.5 rounded-[8px] shrink-0"
      style={{
        background: "var(--ck-surface-container)",
        border: "1px solid var(--ck-outline-variant)",
      }}
    >
      {options.map((opt, idx) => {
        const active = opt.value === value;
        return (
          <button
            key={idx}
            type="button"
            onClick={(e) => {
              e.currentTarget.blur();
              onChange(opt.value);
            }}
            className="inline-flex items-center gap-1 px-2.5 py-1 rounded-[6px] text-[12px] font-medium transition-colors cursor-pointer"
            style={{
              background: active ? "var(--ck-surface)" : "transparent",
              color: active ? "var(--ck-on-surface)" : "var(--ck-on-surface-variant)",
              boxShadow: active ? "0 1px 2px rgba(0,0,0,0.08)" : "none",
              border: active ? "1px solid var(--ck-outline-variant)" : "1px solid transparent",
            }}
          >
            {opt.icon}
            <span>{opt.label}</span>
          </button>
        );
      })}
    </div>
  );
}

/** Styled truncation banner matching macOS `TextTruncationNoticeBanner`. */
export const TruncationBanner: React.FC<{
  lineCount: number;
  encodingName: string;
  lang: AppLanguage;
}> = ({ lineCount, encodingName, lang }) => (
  <div
    className="inline-flex items-center gap-2 px-3 py-1.5 rounded-[9px] text-[12px] font-mono-ck"
    style={{
      background: "var(--ck-surface)",
      color: "var(--ck-on-surface-muted)",
      border: "1px solid var(--ck-outline-variant)",
    }}
  >
    <span>{t("preview.truncated", lang)}</span>
    <span style={{ opacity: 0.45 }}>·</span>
    <span>
      {lineCount.toLocaleString()} · {encodingName}
    </span>
  </div>
);

// MARK: - Zero-Dependency 4-Color PeekSort Semantic Syntax & Diff Highlighter

const CODE_EXTS = new Set([
  "swift", "py", "js", "jsx", "ts", "tsx", "mjs", "cjs", "vue", "svelte",
  "json", "jsonl", "ndjson", "yaml", "yml", "toml", "ini", "env", "conf", "cfg",
  "xml", "html", "htm", "xhtml", "svg", "plist", "css", "scss", "sass", "less",
  "c", "cpp", "cc", "cxx", "h", "hpp", "m", "mm", "cs", "java", "kt", "kts",
  "go", "rs", "rb", "php", "sql", "r", "lua", "dart", "zig",
  "sh", "zsh", "bash", "fish", "ps1", "bat", "cmd", "diff", "patch", "graphql", "proto",
  "md", "markdown", "mdx",
]);

const CODE_KEYWORDS = new Set([
  "func", "let", "var", "struct", "class", "enum", "protocol", "extension", "actor",
  "import", "return", "if", "else", "switch", "case", "default", "for", "while", "guard",
  "async", "await", "try", "catch", "throw", "throws", "public", "private", "internal",
  "static", "final", "override", "init", "deinit", "self", "Self", "nil", "true", "false",
  "def", "from", "as", "with", "yield", "lambda", "None", "True", "False", "pass", "raise",
  "const", "function", "export", "interface", "type", "new", "null", "undefined", "void",
  "fn", "pub", "mut", "impl", "trait", "match", "use", "mod", "package", "go", "defer",
  "SELECT", "FROM", "WHERE", "INSERT", "UPDATE", "DELETE", "CREATE", "TABLE", "JOIN", "ORDER", "BY", "LIMIT",
  "select", "from", "where", "insert", "update", "delete", "create", "table", "join",
]);

const CONFIG_EXTS = new Set(["json", "jsonl", "ndjson", "yaml", "yml", "toml", "ini", "env", "conf", "cfg"]);
const MARKUP_EXTS = new Set(["xml", "html", "htm", "xhtml", "svg", "plist"]);
const HASH_COMMENT_EXTS = new Set(["py", "sh", "zsh", "bash", "yaml", "yml", "toml", "rb", "env", "ps1"]);

interface TokenSpan {
  text: string;
  color?: string;
  bold?: boolean;
}

function tokenizeLine(line: string, ext: string): TokenSpan[] {
  if (!line || !CODE_EXTS.has(ext) || line.length > 480) {
    return [{ text: line || " " }];
  }

  if (ext === "diff" || ext === "patch") {
    if (line.startsWith("+") && !line.startsWith("+++")) {
      return [{ text: line, color: "var(--ck-on-success-container)" }];
    }
    if (line.startsWith("-") && !line.startsWith("---")) {
      return [{ text: line, color: "var(--ck-on-danger-container)" }];
    }
    if (line.startsWith("@@")) {
      return [{ text: line, color: "var(--ck-on-accent-container)", bold: true }];
    }
    if (
      line.startsWith("diff ") ||
      line.startsWith("index ") ||
      line.startsWith("+++") ||
      line.startsWith("---")
    ) {
      return [{ text: line, color: "var(--ck-on-surface-muted)" }];
    }
    return [{ text: line }];
  }

  if (ext === "md" || ext === "markdown" || ext === "mdx") {
    const t = line.trimStart();
    if (t.startsWith("#")) {
      return [{ text: line, color: "var(--ck-accent)", bold: true }];
    }
    if (t.startsWith(">")) {
      return [{ text: line, color: "var(--ck-on-surface-muted)" }];
    }
    if (t.startsWith("```") || t.startsWith("~~~")) {
      return [{ text: line, color: "var(--ck-warning)", bold: true }];
    }
    return tokenizeRegex(line, /`[^`]+`|\[[^\]]+\]\([^)]+\)/g, (m) => {
      if (m.startsWith("`")) return { text: m, color: "var(--ck-success)" };
      return { text: m, color: "var(--ck-accent)" };
    });
  }

  const trimmed = line.trimStart();
  if (
    trimmed.startsWith("//") ||
    (HASH_COMMENT_EXTS.has(ext) && trimmed.startsWith("#")) ||
    (ext === "sql" && trimmed.startsWith("--"))
  ) {
    return [{ text: line, color: "var(--ck-on-surface-muted)" }];
  }

  if (MARKUP_EXTS.has(ext)) {
    return tokenizeRegex(line, /<!--.*?-->|<\/?[A-Za-z0-9_:-]+|"[^"]*"/g, (m) => {
      if (m.startsWith("<!--")) return { text: m, color: "var(--ck-on-surface-muted)" };
      if (m.startsWith("<")) return { text: m, color: "var(--ck-accent)" };
      return { text: m, color: "var(--ck-success)" };
    });
  }

  if (CONFIG_EXTS.has(ext)) {
    return tokenizeRegex(
      line,
      /"(?:[^"\\]|\\.)*"(?=\s*:)|"(?:[^"\\]|\\.)*"|\b(?:true|false|null)\b|-?\b\d+(?:\.\d+)?\b/g,
      (m, offset) => {
        if (m.startsWith('"')) {
          const after = line.slice(offset + m.length).trimStart();
          if (after.startsWith(":")) {
            return { text: m, color: "var(--ck-accent)" };
          }
          return { text: m, color: "var(--ck-success)" };
        }
        if (m === "true" || m === "false" || m === "null") {
          return { text: m, color: "var(--ck-warning)", bold: true };
        }
        return { text: m, color: "var(--ck-warning)" };
      }
    );
  }

  // General code tokenizer (comments, strings, numbers, keywords)
  return tokenizeRegex(
    line,
    /\/\/.*$|"(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)*'|\b\d+(?:\.\d+)?\b|\b[A-Za-z_][A-Za-z0-9_]*\b/g,
    (m) => {
      if (m.startsWith("//")) return { text: m, color: "var(--ck-on-surface-muted)" };
      if (m.startsWith('"') || m.startsWith("'")) return { text: m, color: "var(--ck-success)" };
      if (/^\d/.test(m)) return { text: m, color: "var(--ck-warning)" };
      if (CODE_KEYWORDS.has(m)) return { text: m, color: "var(--ck-accent)", bold: true };
      return { text: m };
    }
  );
}

function tokenizeRegex(
  line: string,
  regex: RegExp,
  classify: (match: string, offset: number) => TokenSpan
): TokenSpan[] {
  const spans: TokenSpan[] = [];
  let lastIdx = 0;
  regex.lastIndex = 0;
  let m: RegExpExecArray | null;
  while ((m = regex.exec(line)) !== null) {
    if (m.index > lastIdx) {
      spans.push({ text: line.slice(lastIdx, m.index) });
    }
    spans.push(classify(m[0], m.index));
    lastIdx = m.index + m[0].length;
    if (m[0].length === 0) regex.lastIndex++;
  }
  if (lastIdx < line.length) {
    spans.push({ text: line.slice(lastIdx) });
  }
  return spans.length > 0 ? spans : [{ text: " " }];
}

function diffLineBg(line: string): string | undefined {
  if (line.startsWith("+++") || line.startsWith("---")) return "var(--ck-surface)";
  if (line.startsWith("+")) return "var(--ck-success-container)";
  if (line.startsWith("-")) return "var(--ck-danger-container)";
  if (line.startsWith("@@")) return "var(--ck-accent-container)";
  return undefined;
}

const MAX_DISPLAY_LINE_CHARS = 2000;
const VIRTUALIZE_LINE_THRESHOLD = 250;
const MAX_HARD_RENDER_LINES = 25_000;

const CodeLineRow: React.FC<{
  line: string;
  lineNumber: number;
  ext: string;
  isDiff: boolean;
  wrapLines: boolean;
}> = React.memo(({ line, lineNumber, ext, isDiff, wrapLines }) => {
  const safeLine =
    line.length > MAX_DISPLAY_LINE_CHARS
      ? `${line.slice(0, MAX_DISPLAY_LINE_CHARS)} … (+${(line.length - MAX_DISPLAY_LINE_CHARS).toLocaleString()} chars)`
      : line;
  const bg = isDiff ? diffLineBg(safeLine) : undefined;
  const spans = useMemo(() => tokenizeLine(safeLine, ext), [safeLine, ext]);

  return (
    <div
      className="flex gap-4 px-2 rounded-[4px] hover:bg-[var(--ck-hover-fill)]"
      style={{ background: bg }}
    >
      <span
        className="w-10 text-right select-none shrink-0 tabular-nums"
        style={{ color: "var(--ck-on-surface-muted)", opacity: 0.55 }}
      >
        {lineNumber}
      </span>
      <span
        className={`${wrapLines ? "whitespace-pre-wrap break-all" : "whitespace-pre"} select-text`}
        style={{ color: "var(--ck-on-surface)" }}
      >
        {spans.map((sp, si) => (
          <span
            key={si}
            style={{
              color: sp.color,
              fontWeight: sp.bold ? 600 : undefined,
            }}
          >
            {sp.text}
          </span>
        ))}
      </span>
    </div>
  );
});

export const MonospacedCodeLines: React.FC<{
  lines: string[];
  extension?: string;
  truncated?: boolean;
  encodingName?: string;
  lang: AppLanguage;
  bottomPadding?: boolean;
  wrapLines?: boolean;
}> = ({
  lines,
  extension = "",
  truncated,
  encodingName = "UTF-8",
  lang,
  bottomPadding = true,
  wrapLines = false,
}) => {
  const ext = extension.toLowerCase();
  const isDiff = ext === "diff" || ext === "patch";
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const [expandedHardCap, setExpandedHardCap] = useState(false);

  useEffect(() => {
    setExpandedHardCap(false);
    if (scrollRef.current) {
      scrollRef.current.scrollTop = 0;
      scrollRef.current.scrollLeft = 0;
    }
  }, [lines]);

  const isHardCapped = !expandedHardCap && lines.length > MAX_HARD_RENDER_LINES;
  const effectiveLines = useMemo(
    () => (isHardCapped ? lines.slice(0, MAX_HARD_RENDER_LINES) : lines),
    [lines, isHardCapped]
  );

  const shouldVirtualize = effectiveLines.length > VIRTUALIZE_LINE_THRESHOLD;

  const virtualizer = useVirtualizer({
    count: shouldVirtualize ? effectiveLines.length : 0,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => 20,
    overscan: 24,
  });

  if (!shouldVirtualize) {
    return (
      <div className="w-full h-full overflow-auto">
        <div
          className={`font-mono-ck text-[12px] leading-[1.65] p-4 ${bottomPadding ? "pb-24" : "pb-6"} ${
            wrapLines ? "" : "min-w-max"
          }`}
        >
          {effectiveLines.map((line, i) => (
            <CodeLineRow
              key={i}
              line={line}
              lineNumber={i + 1}
              ext={ext}
              isDiff={isDiff}
              wrapLines={wrapLines}
            />
          ))}
          {(truncated || isHardCapped) && (
            <div className="mt-4 pl-14 flex items-center gap-2 flex-wrap">
              <TruncationBanner
                lineCount={effectiveLines.length}
                encodingName={encodingName}
                lang={lang}
              />
            </div>
          )}
        </div>
      </div>
    );
  }

  const virtualItems = virtualizer.getVirtualItems();

  return (
    <div ref={scrollRef} className="w-full h-full overflow-auto">
      <div
        className={`font-mono-ck text-[12px] leading-[1.65] p-4 ${bottomPadding ? "pb-24" : "pb-6"} ${
          wrapLines ? "w-full" : "min-w-max"
        }`}
      >
        <div
          style={{
            height: `${virtualizer.getTotalSize()}px`,
            width: "100%",
            position: "relative",
          }}
        >
          {virtualItems.map((vItem) => (
            <div
              key={vItem.key}
              data-index={vItem.index}
              ref={wrapLines ? virtualizer.measureElement : undefined}
              style={{
                position: "absolute",
                top: 0,
                left: 0,
                width: wrapLines ? "100%" : "max-content",
                minWidth: "100%",
                transform: `translateY(${vItem.start}px)`,
              }}
            >
              <CodeLineRow
                line={effectiveLines[vItem.index] ?? ""}
                lineNumber={vItem.index + 1}
                ext={ext}
                isDiff={isDiff}
                wrapLines={wrapLines}
              />
            </div>
          ))}
        </div>

        {(truncated || isHardCapped) && (
          <div className="mt-4 pl-14 flex items-center gap-2 flex-wrap">
            <TruncationBanner
              lineCount={effectiveLines.length}
              encodingName={encodingName}
              lang={lang}
            />
            {isHardCapped && (
              <button
                type="button"
                onClick={(e) => {
                  e.currentTarget.blur();
                  setExpandedHardCap(true);
                }}
                className="px-2.5 py-1 rounded-[7px] text-[11px] font-medium cursor-pointer hover:bg-[var(--ck-hover-fill)] tabular-nums"
                style={{
                  background: "var(--ck-surface)",
                  color: "var(--ck-accent)",
                  border: "1px solid var(--ck-outline-variant)",
                }}
              >
                +{(lines.length - MAX_HARD_RENDER_LINES).toLocaleString()}
              </button>
            )}
          </div>
        )}
      </div>
    </div>
  );
};

// MARK: - Inline CommonMark + GFM + CJK Markdown Renderer

export const MarkdownInlineText: React.FC<{ text: string }> = ({ text }) => {
  if (!text) return null;
  return <>{renderInlineSegments(text, 0)}</>;
};

const INLINE_PATTERN =
  /(\\[\\*_`$~=\[\]<>])|(<br\s*\/?>)|(`[^`]+`)|(\*\*[^*\n]+\*\*|(?<![A-Za-z0-9_])__[^_\n]+__(?![A-Za-z0-9_]))|(~~[^~\n]+~~)|(==[^=\n]+==)|(<kbd>[^<]+<\/kbd>)|(<u>[^<]+<\/u>)|((?<![\\$\d])\$(?!\s)(?:[^$\n]*[^\s$]|[^\s$])\$(?!\d))|(!\[[^\]]*\]\([^)]+\))|(\[[^\]]+\]\([^)]+\))|(\[\^[^\]]+\])|(\*[^*\n]+\*|(?<![A-Za-z0-9_])_[^_\n]+_(?![A-Za-z0-9_]))/gi;

function looksLikeCurrencySpan(inner: string): boolean {
  // Reject currency ranges like "$10 to $20" or "$50,000 and $100,000" from being treated as LaTeX math
  if (/^\d[\d,.]*(?:\s|$)/.test(inner) && /\s/.test(inner)) {
    return true;
  }
  return false;
}

function renderInlineSegments(input: string, depth: number): React.ReactNode[] {
  if (depth > 3 || !input || input.length > 8000) return [input];
  const nodes: React.ReactNode[] = [];
  let lastIdx = 0;
  const re = new RegExp(INLINE_PATTERN.source, "gi");
  let match: RegExpExecArray | null;
  let k = 0;

  while ((match = re.exec(input)) !== null) {
    // Guard currency ranges ("$10 to $20") from being consumed as inline math
    if (match[9] && looksLikeCurrencySpan(match[9].slice(1, -1))) {
      re.lastIndex = match.index + 1;
      continue;
    }

    if (match.index > lastIdx) {
      nodes.push(input.slice(lastIdx, match.index));
    }
    const token = match[0];
    const key = `${depth}-${k++}`;

    if (match[1]) {
      // Backslash escape (\*, \_, \$, etc.) -> render escaped character literally
      nodes.push(token.slice(1));
    } else if (match[2]) {
      // Inline <br> / <br/> (common inside GFM table cells)
      nodes.push(<br key={key} />);
    } else if (match[3]) {
      // Inline code
      nodes.push(
        <code
          key={key}
          className="font-mono-ck text-[0.9em] px-1.5 py-0.5 rounded-[5px]"
          style={{
            background: "var(--ck-primary-container)",
            color: "var(--ck-on-primary-container)",
          }}
        >
          {token.slice(1, -1)}
        </code>
      );
    } else if (match[4]) {
      nodes.push(
        <strong key={key} className="font-semibold">
          {renderInlineSegments(token.slice(2, -2), depth + 1)}
        </strong>
      );
    } else if (match[5]) {
      nodes.push(
        <del key={key} className="opacity-75">
          {renderInlineSegments(token.slice(2, -2), depth + 1)}
        </del>
      );
    } else if (match[6]) {
      nodes.push(
        <mark
          key={key}
          className="px-1 rounded-[4px]"
          style={{
            background: "var(--ck-warning-container)",
            color: "var(--ck-on-warning-container)",
          }}
        >
          {renderInlineSegments(token.slice(2, -2), depth + 1)}
        </mark>
      );
    } else if (match[7]) {
      nodes.push(
        <kbd
          key={key}
          className="font-mono-ck text-[0.85em] font-semibold px-1.5 py-0.5 rounded-[5px]"
          style={{
            background: "var(--ck-surface-container-high)",
            color: "var(--ck-on-primary-container)",
            border: "1px solid var(--ck-outline)",
          }}
        >
          {token.slice(5, -6)}
        </kbd>
      );
    } else if (match[8]) {
      nodes.push(
        <u key={key}>{renderInlineSegments(token.slice(3, -4), depth + 1)}</u>
      );
    } else if (match[9]) {
      nodes.push(
        <span
          key={key}
          className="italic px-1 rounded-[4px]"
          style={{
            fontFamily: "Georgia, Cambria, serif",
            background: "var(--ck-surface)",
          }}
        >
          {token.slice(1, -1)}
        </span>
      );
    } else if (match[10]) {
      // Inline image pill (offline safe)
      const inner = token.slice(2, -1);
      const sep = inner.indexOf("](");
      const alt = sep >= 0 ? inner.slice(0, sep) : "";
      const src = sep >= 0 ? inner.slice(sep + 2) : "";
      nodes.push(
        <span
          key={key}
          className="inline-flex items-center px-1.5 py-0.5 rounded-[5px] text-[11px] font-mono-ck"
          style={{
            background: "var(--ck-surface)",
            color: "var(--ck-on-surface-variant)",
            border: "1px solid var(--ck-outline-variant)",
          }}
        >
          [{alt || src.split("/").pop() || "img"}]
        </span>
      );
    } else if (match[11]) {
      const inner = token.slice(1, -1);
      const sep = inner.indexOf("](");
      const label = sep >= 0 ? inner.slice(0, sep) : inner;
      const dest = sep >= 0 ? inner.slice(sep + 2).split(/\s+/)[0] : "";
      const safe = /^(https?:|mailto:)/i.test(dest);
      if (safe) {
        nodes.push(
          <button
            key={key}
            type="button"
            onClick={(e) => {
              e.stopPropagation();
              void tauriApi.openExternalUrl(dest);
            }}
            className="underline cursor-pointer inline"
            style={{ color: "var(--ck-accent)" }}
            title={dest}
          >
            {renderInlineSegments(label, depth + 1)}
          </button>
        );
      } else {
        nodes.push(
          <span key={key} className="underline" style={{ color: "var(--ck-accent)" }}>
            {renderInlineSegments(label, depth + 1)}
          </span>
        );
      }
    } else if (match[12]) {
      nodes.push(
        <sup
          key={key}
          className="font-mono-ck text-[10px] font-semibold ml-0.5"
          style={{ color: "var(--ck-accent)" }}
        >
          [{token.slice(2, -1)}]
        </sup>
      );
    } else if (match[13]) {
      nodes.push(
        <em key={key} className="italic">
          {renderInlineSegments(token.slice(1, -1), depth + 1)}
        </em>
      );
    }

    lastIdx = match.index + token.length;
  }

  if (lastIdx < input.length) {
    nodes.push(input.slice(lastIdx));
  }
  return nodes;
}

export function extFromPath(path: string): string {
  const base = path.replace(/\/+$/, "").split(/[/\\]/).pop() ?? "";
  const dot = base.lastIndexOf(".");
  return dot > 0 ? base.slice(dot + 1).toLowerCase() : "";
}

export function formatItemsHint(count: number, lang: AppLanguage): string {
  return tf("common.items_count", [count], lang);
}

// MARK: - Per-Stage Error Boundary (isolates malformed PDF/3D/Office/Media/Archive previews)

export interface PreviewErrorBoundaryProps {
  resetKey: string;
  itemName: string;
  itemPath?: string;
  compact?: boolean;
  lang: AppLanguage;
  onOpenDefault?: () => void;
  onRevealExplorer?: () => void;
  children: React.ReactNode;
}

interface PreviewErrorBoundaryState {
  hasError: boolean;
  errorMessage: string;
  retryNonce: number;
}

export class PreviewStageErrorBoundary extends React.Component<
  PreviewErrorBoundaryProps,
  PreviewErrorBoundaryState
> {
  state: PreviewErrorBoundaryState = {
    hasError: false,
    errorMessage: "",
    retryNonce: 0,
  };

  static getDerivedStateFromError(error: unknown): Partial<PreviewErrorBoundaryState> {
    return {
      hasError: true,
      errorMessage: error instanceof Error ? error.message : String(error ?? "Render error"),
    };
  }

  componentDidCatch(error: unknown) {
    console.error("[PeekSort PreviewStageErrorBoundary]", this.props.itemPath ?? this.props.itemName, error);
    // Ensure any Win32 native HWND never stays orphaned if a preview stage throws
    if (isTauriRuntime()) {
      void tauriApi.detachSystemPreview().catch(() => {});
    }
  }

  componentDidUpdate(prevProps: PreviewErrorBoundaryProps) {
    if (prevProps.resetKey !== this.props.resetKey && this.state.hasError) {
      this.setState({ hasError: false, errorMessage: "", retryNonce: 0 });
    }
  }

  render() {
    if (this.state.hasError) {
      const { itemName, itemPath, compact = false, lang, onOpenDefault, onRevealExplorer } = this.props;
      const headline = t("preview.render_caught_error", lang);
      const retryLabel = t("preview.retry", lang);

      return (
        <div
          className={`w-full h-full flex items-center justify-center ${
            compact ? "p-3" : "p-8 pb-24"
          }`}
        >
          <div
            className="w-[440px] max-w-full rounded-[16px] p-5 flex flex-col items-center gap-3 text-center"
            style={{
              background: "var(--ck-surface)",
              border: "1px solid var(--ck-outline-variant)",
            }}
          >
            <div
              className="w-11 h-11 rounded-[12px] flex items-center justify-center"
              style={{
                background: "var(--ck-warning-container)",
                color: "var(--ck-on-warning-container)",
              }}
            >
              <AlertTriangle size={20} />
            </div>
            <div
              className="text-[14px] font-semibold break-all max-w-full"
              style={{ color: "var(--ck-on-surface)" }}
            >
              {itemName}
            </div>
            <p className="text-[12px] leading-relaxed" style={{ color: "var(--ck-on-surface-muted)" }}>
              {headline}
            </p>
            {this.state.errorMessage && (
              <div
                className="font-mono-ck text-[11px] px-2.5 py-1 rounded-[7px] max-w-full truncate"
                style={{
                  background: "var(--ck-surface-container)",
                  color: "var(--ck-on-surface-muted)",
                  border: "1px solid var(--ck-outline-variant)",
                }}
                title={this.state.errorMessage}
              >
                {this.state.errorMessage}
              </div>
            )}
            {!compact && (
              <div className="flex items-center justify-center gap-2 mt-1 flex-wrap">
                <button
                  type="button"
                  onClick={(e) => {
                    e.currentTarget.blur();
                    this.setState((s) => ({
                      hasError: false,
                      errorMessage: "",
                      retryNonce: s.retryNonce + 1,
                    }));
                  }}
                  className="ck-pressable inline-flex items-center gap-1.5 px-3 py-1.5 rounded-full text-[12px] font-medium cursor-pointer"
                  style={{
                    background: "var(--ck-surface-container)",
                    color: "var(--ck-on-surface-variant)",
                    border: "1px solid var(--ck-outline-variant)",
                  }}
                >
                  <RefreshCw size={12} />
                  <span>{retryLabel}</span>
                </button>
                {itemPath && onOpenDefault && (
                  <button
                    type="button"
                    onClick={(e) => {
                      e.currentTarget.blur();
                      onOpenDefault();
                    }}
                    className="ck-pressable inline-flex items-center gap-1.5 px-3 py-1.5 rounded-full text-[12px] font-medium cursor-pointer"
                    style={{
                      background: "var(--ck-accent-container)",
                      color: "var(--ck-on-accent-container)",
                    }}
                  >
                    <ExternalLink size={12} />
                    <span>{t("action.open_default", lang)}</span>
                  </button>
                )}
                {itemPath && onRevealExplorer && (
                  <button
                    type="button"
                    onClick={(e) => {
                      e.currentTarget.blur();
                      onRevealExplorer();
                    }}
                    className="ck-pressable inline-flex items-center gap-1.5 px-3 py-1.5 rounded-full text-[12px] font-medium cursor-pointer"
                    style={{
                      background: "var(--ck-surface)",
                      color: "var(--ck-on-surface-variant)",
                      border: "1px solid var(--ck-outline-variant)",
                    }}
                  >
                    <FolderOpen size={12} />
                    <span>{t("action.reveal_finder", lang)}</span>
                  </button>
                )}
              </div>
            )}
          </div>
        </div>
      );
    }

    return (
      <React.Fragment key={`${this.props.resetKey}::${this.state.retryNonce}`}>
        {this.props.children}
      </React.Fragment>
    );
  }
}
