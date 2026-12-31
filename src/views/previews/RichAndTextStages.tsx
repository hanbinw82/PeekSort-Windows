import React, { useEffect, useMemo, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import {
  AlertTriangle,
  BookOpen,
  Check,
  CheckCircle2,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  Cloud,
  Code2,
  Copy,
  Download,
  ExternalLink,
  Eye,
  FileText,
  GitBranch,
  ImageOff,
  Info,
  Lightbulb,
  List,
  Mail,
  OctagonAlert,
  Paperclip,
  Square,
  CheckSquare,
  Subtitles,
  Type,
  WrapText,
} from "lucide-react";
import type {
  EmailMessagePreview,
  EpubBookPreview,
  MarkdownBlock,
  StructuredDataNode,
  StructuredDataResult,
  StructuredInfoCard,
  SubtitleCue,
  VirtualTextWindow,
  XMindPreview,
} from "../../types/peeksort";
import { isTauriRuntime, tauriApi, toAssetUrl } from "../../services/tauriBridge";
import { useWorkbenchStore } from "../../store/workbenchStore";
import { formatBytes, localizeBackendText, t, tf } from "../../i18n";
import { SpreadsheetStage } from "./SpreadsheetStage";
import { VirtualHexInspectorPanel } from "./HexAndGeometryStages";
import {
  CHECKERBOARD_STYLE,
  CompactSegmentedToggle,
  MarkdownInlineText,
  MonospacedCodeLines,
  TruncationBanner,
  extFromPath,
} from "./previewHelpers";

// MARK: - 1. Markdown Stage (TOC + Frontmatter + Alerts + Code Copy + Math + Aligned Tables + Footnotes + Details)

const CodeBlockCard: React.FC<{ language?: string | null; code: string }> = ({
  language,
  code,
}) => {
  const lang = useWorkbenchStore((s) => s.settings.languageCode);
  const [copied, setCopied] = useState(false);
  const timerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (timerRef.current !== null) window.clearTimeout(timerRef.current);
    };
  }, []);

  const handleCopy = () => {
    void tauriApi.copyText(code);
    setCopied(true);
    if (timerRef.current !== null) window.clearTimeout(timerRef.current);
    timerRef.current = window.setTimeout(() => setCopied(false), 1500);
  };

  return (
    <div
      className="rounded-[10px] overflow-hidden"
      style={{
        background: "var(--ck-surface)",
        border: "1px solid var(--ck-outline-variant)",
      }}
    >
      <div
        className="px-3.5 py-1.5 flex items-center justify-between"
        style={{
          background: "var(--ck-surface-container)",
          borderBottom: "1px solid var(--ck-outline-variant)",
        }}
      >
        <span className="font-mono-ck text-[11px] uppercase" style={{ color: "var(--ck-on-surface-muted)" }}>
          {language || "CODE"}
        </span>
        <button
          type="button"
          onClick={handleCopy}
          className="inline-flex items-center gap-1 px-2 py-0.5 rounded-full text-[11px] font-medium cursor-pointer transition-colors"
          style={{
            background: copied ? "var(--ck-success-container)" : "var(--ck-surface)",
            color: copied ? "var(--ck-on-success-container)" : "var(--ck-on-surface-variant)",
            border: "1px solid var(--ck-outline-variant)",
          }}
        >
          {copied ? <Check size={11} /> : <Copy size={11} />}
          <span>{copied ? t("common.copied", lang) : t("common.copy", lang)}</span>
        </button>
      </div>
      <pre
        className="font-mono-ck text-[12px] p-3.5 overflow-x-auto leading-relaxed select-text"
        style={{ color: "var(--ck-on-surface)" }}
      >
        {code || " "}
      </pre>
    </div>
  );
};

/// Renders nested fenced code blocks, bullet/ordered/task lists, and paragraphs inside blockquote/alert/details.
const MarkdownNestedContent: React.FC<{ text: string }> = ({ text }) => {
  const lines = text.split("\n");
  const segments: React.ReactNode[] = [];
  let i = 0;
  let segKey = 0;

  while (i < lines.length) {
    const trimmed = lines[i].trim();
    if (!trimmed) {
      i++;
      continue;
    }

    // Fenced code block inside quote/alert/details
    if (trimmed.startsWith("```") || trimmed.startsWith("~~~")) {
      const fence = trimmed.slice(0, 3);
      const lang = trimmed.slice(3).trim();
      const codeLines: string[] = [];
      i++;
      while (i < lines.length && !lines[i].trim().startsWith(fence)) {
        codeLines.push(lines[i]);
        i++;
      }
      if (i < lines.length) i++;
      segments.push(
        <pre
          key={`nc-${segKey++}`}
          className="font-mono-ck text-[12px] p-3 rounded-[8px] overflow-x-auto leading-relaxed select-text my-1.5"
          style={{
            background: "var(--ck-surface-container)",
            color: "var(--ck-on-surface)",
            border: "1px solid var(--ck-outline-variant)",
          }}
        >
          {lang && (
            <div
              className="text-[10px] uppercase mb-1 opacity-70"
              style={{ color: "var(--ck-on-surface-muted)" }}
            >
              {lang}
            </div>
          )}
          {codeLines.join("\n") || " "}
        </pre>
      );
      continue;
    }

    // Bullet / task list
    if (/^[-*+]\s+/.test(trimmed)) {
      const items: { text: string; checked?: boolean }[] = [];
      while (i < lines.length && /^[-*+]\s+/.test(lines[i].trim())) {
        const rest = lines[i].trim().replace(/^[-*+]\s+/, "");
        if (/^\[x\]\s+/i.test(rest)) {
          items.push({ text: rest.slice(4), checked: true });
        } else if (/^\[\s\]\s+/.test(rest)) {
          items.push({ text: rest.slice(4), checked: false });
        } else {
          items.push({ text: rest });
        }
        i++;
      }
      segments.push(
        <ul key={`nul-${segKey++}`} className="flex flex-col gap-1 my-1">
          {items.map((it, idx) => (
            <li key={idx} className="flex items-start gap-2 text-[13px] leading-[1.65]">
              {it.checked !== undefined ? (
                it.checked ? (
                  <CheckSquare size={13.5} className="mt-1 shrink-0" style={{ color: "var(--ck-accent)" }} />
                ) : (
                  <Square size={13.5} className="mt-1 shrink-0" style={{ color: "var(--ck-on-surface-muted)" }} />
                )
              ) : (
                <span className="mt-2 w-1.5 h-1.5 rounded-full shrink-0" style={{ background: "var(--ck-on-surface-muted)" }} />
              )}
              <span className={it.checked ? "line-through opacity-65" : ""}>
                <MarkdownInlineText text={it.text} />
              </span>
            </li>
          ))}
        </ul>
      );
      continue;
    }

    // Ordered list
    if (/^\d+\.\s+/.test(trimmed)) {
      const items: string[] = [];
      while (i < lines.length && /^\d+\.\s+/.test(lines[i].trim())) {
        items.push(lines[i].trim().replace(/^\d+\.\s+/, ""));
        i++;
      }
      segments.push(
        <ol key={`nol-${segKey++}`} className="flex flex-col gap-1 my-1 list-decimal pl-5">
          {items.map((it, idx) => (
            <li key={idx} className="text-[13px] leading-[1.65]">
              <MarkdownInlineText text={it} />
            </li>
          ))}
        </ol>
      );
      continue;
    }

    // Regular paragraph lines
    const para: string[] = [];
    while (
      i < lines.length &&
      lines[i].trim() !== "" &&
      !lines[i].trim().startsWith("```") &&
      !lines[i].trim().startsWith("~~~") &&
      !/^[-*+]\s+/.test(lines[i].trim()) &&
      !/^\d+\.\s+/.test(lines[i].trim())
    ) {
      para.push(lines[i]);
      i++;
    }
    segments.push(
      <p key={`np-${segKey++}`} className="leading-[1.7] whitespace-pre-wrap">
        <MarkdownInlineText text={para.join("\n")} />
      </p>
    );
  }

  return <div className="flex flex-col gap-1.5">{segments}</div>;
};

const MarkdownImageBlockView: React.FC<{
  localSrc: string | null;
  altText: string;
  rawTarget?: string | null;
}> = ({ localSrc, altText, rawTarget }) => {
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    setFailed(false);
  }, [localSrc]);

  if (!localSrc || failed) {
    return (
      <div
        className="px-3.5 py-2.5 rounded-[10px] inline-flex items-center gap-2 font-mono-ck text-[12px] max-w-full"
        style={{
          background: "var(--ck-surface)",
          color: "var(--ck-on-surface-muted)",
          border: "1px solid var(--ck-outline-variant)",
        }}
      >
        <ImageOff size={14} className="shrink-0" />
        <span className="truncate">
          {altText || rawTarget || "Image"}
          {altText && rawTarget ? ` · ${rawTarget}` : ""}
        </span>
      </div>
    );
  }

  return (
    <figure className="flex flex-col gap-1.5">
      <img
        src={localSrc}
        alt={altText}
        onError={() => setFailed(true)}
        className="max-w-[720px] max-h-[420px] object-contain rounded-[10px]"
        style={{ border: "1px solid var(--ck-outline-variant)" }}
      />
      {altText && (
        <figcaption className="text-[12px]" style={{ color: "var(--ck-on-surface-muted)" }}>
          {altText}
        </figcaption>
      )}
    </figure>
  );
};

const DetailsBlockCard: React.FC<{ summary: string; body: string }> = ({ summary, body }) => {
  const [open, setOpen] = useState(false);
  return (
    <div
      className="rounded-[10px] overflow-hidden"
      style={{
        background: "var(--ck-surface)",
        border: "1px solid var(--ck-outline-variant)",
      }}
    >
      <button
        type="button"
        onClick={() => setOpen((v) => !v)}
        className="w-full px-3.5 py-2.5 flex items-center gap-2 text-left text-[13px] font-medium cursor-pointer hover:bg-[var(--ck-hover-fill)]"
        style={{ color: "var(--ck-on-surface)" }}
      >
        {open ? <ChevronDown size={13} /> : <ChevronRight size={13} />}
        <span>{summary}</span>
      </button>
      {open && body && (
        <div
          className="px-4 py-3 text-[13px] select-text"
          style={{
            borderTop: "1px solid var(--ck-outline-variant)",
            color: "var(--ck-on-surface-variant)",
          }}
        >
          <MarkdownNestedContent text={body} />
        </div>
      )}
    </div>
  );
};

const MAX_MARKDOWN_BLOCKS = 500;
const MAX_MD_TABLE_ROWS = 300;
const MAX_INLINE_HTML_CHARS = 2_000_000;
const INITIAL_PROSE_LINES = 2000;
const JSON_CHILDREN_PAGE_SIZE = 200;

export const MarkdownStage: React.FC<{
  path?: string;
  blocks: MarkdownBlock[];
  sourceLines: string[];
  truncated?: boolean;
  encodingName: string;
  compact?: boolean;
  externalSourceMode?: boolean;
}> = ({
  path = "",
  blocks,
  sourceLines,
  truncated = false,
  encodingName,
  compact = false,
  externalSourceMode,
}) => {
  const lang = useWorkbenchStore((s) => s.settings.languageCode);
  const stageSignal = useWorkbenchStore((s) => s.stageSignal);
  const [rawMode, setRawMode] = useState(false);
  const [showToc, setShowToc] = useState(false);
  const [blockLimit, setBlockLimit] = useState(MAX_MARKDOWN_BLOCKS);
  const lastHandledSignalSeqRef = useRef<number>(stageSignal.seq);
  const articleContainerRef = useRef<HTMLDivElement | null>(null);

  const isSource = externalSourceMode !== undefined ? externalSourceMode : rawMode;

  useEffect(() => {
    lastHandledSignalSeqRef.current = useWorkbenchStore.getState().stageSignal.seq;
    setRawMode(false);
    setShowToc(false);
    setBlockLimit(MAX_MARKDOWN_BLOCKS);
  }, [path, blocks]);

  useEffect(() => {
    if (
      stageSignal.seq === 0 ||
      stageSignal.seq === lastHandledSignalSeqRef.current ||
      compact ||
      externalSourceMode !== undefined
    ) {
      return;
    }
    lastHandledSignalSeqRef.current = stageSignal.seq;
    if (stageSignal.kind === "primary") {
      setRawMode((v) => !v);
    }
  }, [stageSignal, compact, externalSourceMode]);

  const headings = useMemo(
    () =>
      blocks
        .map((block, blockIdx) => ({ block, blockIdx }))
        .filter(({ block }) => block.kind === "heading" && (block.level ?? 1) <= 3),
    [blocks]
  );

  const isEmpty = blocks.length === 0 && sourceLines.every((l) => l.length === 0);

  const resolveMarkdownImageSrc = (src: string): string | null => {
    if (/^https?:\/\//i.test(src.trim())) return null; // Offline-safe: never fetch remote URLs
    if (!path) return null;
    let clean = src.trim().split(/[?#]/)[0];
    try {
      clean = decodeURIComponent(clean);
    } catch {
      // Keep raw string if percent-encoding is malformed
    }
    if (!clean) return null;
    if (clean.startsWith("/") || /^[A-Za-z]:[\\/]/.test(clean) || clean.startsWith("\\\\")) {
      return toAssetUrl(clean);
    }
    const sep = path.includes("\\") ? "\\" : "/";
    let baseDir = path.replace(/[/\\][^/\\]+$/, "");
    if (path.startsWith("/") && baseDir === "") {
      baseDir = "/";
    }
    const isUnc = baseDir.startsWith("\\\\");
    const driveMatch = baseDir.match(/^([A-Za-z]:)(?:[\\/]|$)/);
    const hasLeadingSlash = !isUnc && !driveMatch && baseDir.startsWith("/");

    let prefix = "";
    let restBase = baseDir;
    if (isUnc) {
      const uncParts = baseDir.slice(2).split(/[\\/]+/).filter(Boolean);
      if (uncParts.length >= 2) {
        prefix = `\\\\${uncParts[0]}\\${uncParts[1]}`;
        restBase = uncParts.slice(2).join("/");
      } else {
        prefix = "\\\\";
        restBase = baseDir.slice(2);
      }
    } else if (driveMatch) {
      prefix = driveMatch[1];
      restBase = baseDir.slice(2);
    } else if (hasLeadingSlash) {
      prefix = "/";
      restBase = baseDir.slice(1);
    }

    const stack = restBase.split(/[\\/]+/).filter(Boolean);
    for (const seg of clean.split(/[\\/]+/)) {
      if (!seg || seg === ".") continue;
      if (seg === "..") {
        if (stack.length > 0) stack.pop();
      } else {
        stack.push(seg);
      }
    }

    const joined = stack.join(sep);
    const resolved =
      prefix === "/"
        ? `/${joined}`
        : prefix
          ? `${prefix}${joined ? `${sep}${joined}` : ""}`
          : joined;
    return toAssetUrl(resolved);
  };

  return (
    <div className="w-full h-full flex flex-col overflow-hidden">
      {!compact && externalSourceMode === undefined && (
        <div
          className="px-5 py-2 flex items-center justify-between gap-2 shrink-0"
          style={{
            background: "var(--ck-surface)",
            borderBottom: "1px solid var(--ck-outline-variant)",
          }}
        >
          <div className="flex items-center gap-2">
            <span className="font-mono-ck text-[11px]" style={{ color: "var(--ck-on-surface-muted)" }}>
              Markdown · {encodingName}
            </span>
            {!isSource && headings.length >= 2 && (
              <button
                type="button"
                onClick={(e) => {
                  e.currentTarget.blur();
                  setShowToc((v) => !v);
                }}
                className="inline-flex items-center gap-1 px-2 py-0.5 rounded-[6px] text-[11px] cursor-pointer"
                style={{
                  background: showToc ? "var(--ck-accent-container)" : "var(--ck-surface-container)",
                  color: showToc ? "var(--ck-on-accent-container)" : "var(--ck-on-surface-variant)",
                  border: "1px solid var(--ck-outline-variant)",
                }}
              >
                <List size={11} />
                <span>{t("preview.table_of_contents", lang)}</span>
              </button>
            )}
          </div>

          <CompactSegmentedToggle
            value={rawMode}
            onChange={setRawMode}
            options={[
              { value: false, label: t("preview.rendered", lang), icon: <Eye size={11.5} /> },
              { value: true, label: t("preview.source", lang), icon: <Code2 size={11.5} /> },
            ]}
          />
        </div>
      )}

      {isEmpty ? (
        <div
          className="flex-1 flex flex-col items-center justify-center gap-2 pb-20"
          style={{ color: "var(--ck-on-surface-muted)" }}
        >
          <FileText size={30} />
          <span className="text-[13px]">{t("preview.empty_file", lang)}</span>
        </div>
      ) : isSource ? (
        <div className="flex-1 min-h-0 overflow-hidden">
          <MonospacedCodeLines
            lines={sourceLines}
            extension="md"
            truncated={truncated}
            encodingName={encodingName}
            lang={lang}
            bottomPadding={!compact}
          />
        </div>
      ) : (
        <div className="flex-1 flex min-h-0 overflow-hidden">
          {showToc && headings.length >= 2 && (
            <aside
              className="w-[210px] shrink-0 overflow-y-auto p-3 pb-24 flex flex-col gap-1"
              style={{
                background: "var(--ck-surface)",
                borderRight: "1px solid var(--ck-outline-variant)",
              }}
            >
              <div
                className="text-[11px] font-semibold uppercase tracking-wider px-2 pb-1"
                style={{ color: "var(--ck-on-surface-muted)" }}
              >
                {t("preview.table_of_contents", lang)}
              </div>
              {headings.map(({ block: h, blockIdx }) => (
                <button
                  key={h.id}
                  type="button"
                  onClick={() => {
                    articleContainerRef.current
                      ?.querySelector(`[data-md-heading-idx="${blockIdx}"]`)
                      ?.scrollIntoView({ behavior: "smooth", block: "start" });
                  }}
                  style={{
                    paddingLeft: `${8 + ((h.level ?? 1) - 1) * 10}px`,
                    color: "var(--ck-on-surface-variant)",
                  }}
                  className="text-left text-[12px] py-1 px-2 rounded-[6px] truncate hover:bg-[var(--ck-hover-fill)] cursor-pointer"
                >
                  {h.text}
                </button>
              ))}
            </aside>
          )}

          <div
            ref={articleContainerRef}
            className={`flex-1 overflow-auto ${compact ? "p-4" : "p-6 pb-24"} flex justify-center`}
          >
            <article className="w-full max-w-[780px] flex flex-col gap-3.5">
              {blocks.slice(0, blockLimit).map((b, blockIdx) => {
                if (b.kind === "frontmatter" && b.items) {
                  return (
                    <div
                      key={b.id}
                      className="rounded-[10px] px-4 py-3 flex flex-col gap-1.5"
                      style={{
                        background: "var(--ck-surface)",
                        border: "1px solid var(--ck-outline-variant)",
                      }}
                    >
                      {b.items.map((line, i) => {
                        const sep = line.indexOf(":");
                        const k = sep >= 0 ? line.slice(0, sep) : "";
                        const v = sep >= 0 ? line.slice(sep + 1).trim() : line;
                        return (
                          <div key={i} className="flex items-baseline gap-3 text-[12px]">
                            {k && (
                              <span
                                className="font-mono-ck min-w-[84px] shrink-0"
                                style={{ color: "var(--ck-on-surface-muted)" }}
                              >
                                {k}
                              </span>
                            )}
                            <span style={{ color: "var(--ck-on-surface-variant)" }}>{v}</span>
                          </div>
                        );
                      })}
                    </div>
                  );
                }

                if (b.kind === "heading") {
                  const lvl = b.level ?? 2;
                  const sz =
                    lvl === 1
                      ? "text-[24px] mt-1.5"
                      : lvl === 2
                        ? "text-[18px] mt-3"
                        : lvl === 3
                          ? "text-[16px] mt-2"
                          : "text-[14px] mt-1.5";
                  return (
                    <div key={b.id} data-md-heading-idx={blockIdx} className="flex flex-col gap-1.5">
                      <h2
                        className={`${sz} font-semibold tracking-tight select-text`}
                        style={{
                          color: lvl <= 4 ? "var(--ck-on-surface)" : "var(--ck-on-surface-variant)",
                        }}
                      >
                        <MarkdownInlineText text={b.text} />
                      </h2>
                      {lvl <= 2 && (
                        <div className="h-[1px]" style={{ background: "var(--ck-outline-variant)" }} />
                      )}
                    </div>
                  );
                }

                if (b.kind === "code") {
                  return <CodeBlockCard key={b.id} language={b.language} code={b.text} />;
                }

                if (b.kind === "math") {
                  return (
                    <div
                      key={b.id}
                      className="rounded-[10px] px-5 py-3.5 text-center overflow-x-auto italic text-[14px] select-text"
                      style={{
                        fontFamily: "Georgia, Cambria, serif",
                        background: "var(--ck-surface)",
                        color: "var(--ck-on-surface)",
                        border: "1px solid var(--ck-outline-variant)",
                      }}
                    >
                      {b.text}
                    </div>
                  );
                }

                if (b.kind === "alert") {
                  const kind = (b.language ?? "note").toLowerCase();
                  const palette =
                    kind === "tip"
                      ? {
                          bar: "var(--ck-success)",
                          bg: "var(--ck-success-container)",
                          fg: "var(--ck-on-success-container)",
                          icon: <Lightbulb size={13} />,
                        }
                      : kind === "warning"
                        ? {
                            bar: "var(--ck-warning)",
                            bg: "var(--ck-warning-container)",
                            fg: "var(--ck-on-warning-container)",
                            icon: <AlertTriangle size={13} />,
                          }
                        : kind === "caution"
                          ? {
                              bar: "var(--ck-danger)",
                              bg: "var(--ck-danger-container)",
                              fg: "var(--ck-on-danger-container)",
                              icon: <OctagonAlert size={13} />,
                            }
                          : {
                              bar: "var(--ck-accent)",
                              bg: "var(--ck-accent-container)",
                              fg: "var(--ck-on-accent-container)",
                              icon: <Info size={13} />,
                            };
                  return (
                    <div
                      key={b.id}
                      className="rounded-[10px] px-4 py-3 flex flex-col gap-1.5"
                      style={{
                        background: palette.bg,
                        borderLeft: `3.5px solid ${palette.bar}`,
                      }}
                    >
                      <div
                        className="inline-flex items-center gap-1.5 text-[12px] font-semibold uppercase"
                        style={{ color: palette.fg }}
                      >
                        {palette.icon}
                        <span>{kind}</span>
                      </div>
                      <div
                        className="text-[14px] select-text"
                        style={{ color: "var(--ck-on-surface)" }}
                      >
                        <MarkdownNestedContent text={b.text} />
                      </div>
                    </div>
                  );
                }

                if (b.kind === "quote") {
                  return (
                    <blockquote
                      key={b.id}
                      className="pl-4 pr-3 py-2 rounded-r-[8px] text-[14px] select-text"
                      style={{
                        borderLeft: "3px solid var(--ck-outline)",
                        background: "var(--ck-surface)",
                        color: "var(--ck-on-surface-variant)",
                      }}
                    >
                      <MarkdownNestedContent text={b.text} />
                    </blockquote>
                  );
                }

                if (b.kind === "image") {
                  const localSrc = b.language ? resolveMarkdownImageSrc(b.language) : null;
                  return (
                    <MarkdownImageBlockView
                      key={b.id}
                      localSrc={localSrc}
                      altText={b.text}
                      rawTarget={b.language}
                    />
                  );
                }

                if (b.kind === "details") {
                  return <DetailsBlockCard key={b.id} summary={b.language || "Details"} body={b.text} />;
                }

                if (b.kind === "list" && b.items) {
                  return (
                    <ul key={b.id} className="flex flex-col gap-1.5 text-[14px] leading-[1.7]" style={{ color: "var(--ck-on-surface)" }}>
                      {b.items.map((raw, idx) => {
                        const leadingSpaces = raw.match(/^(\s*)/)?.[1].length ?? 0;
                        const indentPx = Math.min(4, Math.floor(leadingSpaces / 2)) * 18;
                        const trimmed = raw.trim();
                        const checkedMatch = trimmed.match(/^\[([ xX])\]\s+(.*)$/);
                        if (checkedMatch) {
                          const isChecked = checkedMatch[1].toLowerCase() === "x";
                          return (
                            <li
                              key={idx}
                              style={{ paddingLeft: indentPx }}
                              className="flex items-start gap-2 select-text"
                            >
                              {isChecked ? (
                                <CheckSquare
                                  size={14}
                                  className="mt-1 shrink-0"
                                  style={{ color: "var(--ck-success)" }}
                                />
                              ) : (
                                <Square
                                  size={14}
                                  className="mt-1 shrink-0"
                                  style={{ color: "var(--ck-on-surface-muted)" }}
                                />
                              )}
                              <span
                                className={isChecked ? "line-through opacity-65" : ""}
                              >
                                <MarkdownInlineText text={checkedMatch[2]} />
                              </span>
                            </li>
                          );
                        }
                        return (
                          <li
                            key={idx}
                            style={{ paddingLeft: indentPx }}
                            className="flex items-start gap-2 select-text"
                          >
                            <span className="mt-0.5 select-none" style={{ color: "var(--ck-on-surface-muted)" }}>
                              •
                            </span>
                            <span>
                              <MarkdownInlineText text={trimmed} />
                            </span>
                          </li>
                        );
                      })}
                    </ul>
                  );
                }

                if (b.kind === "orderedList" && b.items) {
                  return (
                    <ol key={b.id} className="flex flex-col gap-1.5 text-[14px] leading-[1.7]" style={{ color: "var(--ck-on-surface)" }}>
                      {b.items.map((it, idx) => (
                        <li key={idx} className="flex items-start gap-2 select-text">
                          <span
                            className="font-mono-ck text-[12px] min-w-[22px] text-right mt-0.5 shrink-0 select-none"
                            style={{ color: "var(--ck-on-surface-muted)" }}
                          >
                            {idx + 1}.
                          </span>
                          <span>
                            <MarkdownInlineText text={it} />
                          </span>
                        </li>
                      ))}
                    </ol>
                  );
                }

                if (b.kind === "table" && b.tableHeaders) {
                  const aligns = (b.language ?? "").split(",");
                  const alignClass = (idx: number) =>
                    aligns[idx] === "center"
                      ? "text-center"
                      : aligns[idx] === "right"
                        ? "text-right"
                        : "text-left";
                  return (
                    <div
                      key={b.id}
                      className="overflow-x-auto rounded-[10px]"
                      style={{ border: "1px solid var(--ck-outline-variant)" }}
                    >
                      <table className="w-full text-[13px] border-collapse">
                        <thead style={{ background: "var(--ck-surface)" }}>
                          <tr>
                            {b.tableHeaders.map((h, i) => (
                              <th
                                key={i}
                                className={`px-3 py-2 font-semibold ${alignClass(i)}`}
                                style={{
                                  borderBottom: "1px solid var(--ck-outline)",
                                  borderRight:
                                    i < b.tableHeaders!.length - 1
                                      ? "1px solid var(--ck-outline-variant)"
                                      : undefined,
                                }}
                              >
                                <MarkdownInlineText text={h} />
                              </th>
                            ))}
                          </tr>
                        </thead>
                        <tbody>
                          {(b.tableRows ?? []).slice(0, MAX_MD_TABLE_ROWS).map((r, ri) => (
                            <tr
                              key={ri}
                              style={{
                                background:
                                  ri % 2 === 0 ? "var(--ck-surface-container)" : "var(--ck-surface)",
                                borderBottom:
                                  ri < (b.tableRows?.length ?? 0) - 1
                                    ? "1px solid var(--ck-outline-variant)"
                                    : undefined,
                              }}
                            >
                              {b.tableHeaders!.map((_, ci) => {
                                const cell = ci < r.length ? r[ci] : "";
                                return (
                                  <td
                                    key={ci}
                                    className={`px-3 py-1.5 select-text ${alignClass(ci)}`}
                                    style={{
                                      borderRight:
                                        ci < b.tableHeaders!.length - 1
                                          ? "1px solid var(--ck-outline-variant)"
                                          : undefined,
                                    }}
                                  >
                                    {cell.trim() ? (
                                      <MarkdownInlineText text={cell} />
                                    ) : (
                                      <span style={{ color: "var(--ck-on-surface-muted)" }}>—</span>
                                    )}
                                  </td>
                                );
                              })}
                            </tr>
                          ))}
                        </tbody>
                      </table>
                      {(b.tableRows?.length ?? 0) > MAX_MD_TABLE_ROWS && (
                        <div
                          className="px-3 py-1.5 font-mono-ck text-[11px]"
                          style={{
                            background: "var(--ck-surface)",
                            color: "var(--ck-on-surface-muted)",
                            borderTop: "1px solid var(--ck-outline-variant)",
                          }}
                        >
                          {t("preview.truncated", lang)} · {MAX_MD_TABLE_ROWS} / {b.tableRows!.length.toLocaleString()}
                        </div>
                      )}
                    </div>
                  );
                }

                if (b.kind === "footnotes" && b.items) {
                  return (
                    <div
                      key={b.id}
                      className="pt-3 mt-2 flex flex-col gap-1.5 text-[12px]"
                      style={{
                        borderTop: "1px solid var(--ck-outline-variant)",
                        color: "var(--ck-on-surface-variant)",
                      }}
                    >
                      {b.items.map((fn, idx) => (
                        <div key={idx} className="select-text">
                          <MarkdownInlineText text={fn} />
                        </div>
                      ))}
                    </div>
                  );
                }

                if (b.kind === "hr") {
                  return <hr key={b.id} style={{ borderColor: "var(--ck-outline-variant)" }} />;
                }

                return (
                  <p
                    key={b.id}
                    className="text-[14px] leading-[1.78] select-text"
                    style={{ color: "var(--ck-on-surface)" }}
                  >
                    <MarkdownInlineText text={b.text} />
                  </p>
                );
              })}

              {blocks.length > blockLimit && (
                <div className="pt-1">
                  <button
                    type="button"
                    onClick={(e) => {
                      e.currentTarget.blur();
                      setBlockLimit((n) => n + MAX_MARKDOWN_BLOCKS);
                    }}
                    className="px-3.5 py-1.5 rounded-[8px] font-mono-ck text-[12px] font-medium cursor-pointer hover:bg-[var(--ck-hover-fill)]"
                    style={{
                      background: "var(--ck-surface)",
                      color: "var(--ck-accent)",
                      border: "1px solid var(--ck-outline-variant)",
                    }}
                  >
                    +{(blocks.length - blockLimit).toLocaleString()} blocks
                  </button>
                </div>
              )}

              {truncated && (
                <div className="pt-2">
                  <TruncationBanner
                    lineCount={sourceLines.length}
                    encodingName={encodingName}
                    lang={lang}
                  />
                </div>
              )}
            </article>
          </div>
        </div>
      )}
    </div>
  );
};

// MARK: - 2. HTML / MHTML / WebArchive Stage

export const HtmlStage: React.FC<{
  title?: string | null;
  sourceLines: string[];
  inlineHtml?: string | null;
  truncated?: boolean;
  encodingName: string;
  compact?: boolean;
  externalSourceMode?: boolean;
}> = ({
  title,
  sourceLines,
  inlineHtml,
  truncated = false,
  encodingName,
  compact = false,
  externalSourceMode,
}) => {
  const lang = useWorkbenchStore((s) => s.settings.languageCode);
  const stageSignal = useWorkbenchStore((s) => s.stageSignal);
  const [sourceMode, setSourceMode] = useState(false);
  const lastHandledSignalSeqRef = useRef<number>(stageSignal.seq);

  const isSource = externalSourceMode !== undefined ? externalSourceMode : sourceMode;

  const reclaimIframeFocus = () => {
    if (document.activeElement?.tagName === "IFRAME") {
      (document.activeElement as HTMLElement).blur();
      window.focus();
    }
  };

  useEffect(() => {
    lastHandledSignalSeqRef.current = useWorkbenchStore.getState().stageSignal.seq;
    setSourceMode(false);
  }, [title, inlineHtml]);

  useEffect(() => {
    return () => {
      if (document.activeElement?.tagName === "IFRAME") {
        (document.activeElement as HTMLElement).blur();
        window.focus();
      }
    };
  }, []);

  useEffect(() => {
    if (
      stageSignal.seq === 0 ||
      stageSignal.seq === lastHandledSignalSeqRef.current ||
      compact ||
      externalSourceMode !== undefined
    ) {
      return;
    }
    lastHandledSignalSeqRef.current = stageSignal.seq;
    if (stageSignal.kind === "primary") {
      setSourceMode((v) => !v);
    }
  }, [stageSignal, compact, externalSourceMode]);

  const htmlTooLarge = (inlineHtml?.length ?? 0) > MAX_INLINE_HTML_CHARS;
  const effectiveSource = isSource || htmlTooLarge;

  return (
    <div
      className="w-full h-full flex flex-col overflow-hidden"
      onMouseDown={reclaimIframeFocus}
    >
      {!compact && externalSourceMode === undefined && (
        <div
          className="px-5 py-2 flex items-center justify-between gap-2 shrink-0"
          style={{
            background: "var(--ck-surface)",
            borderBottom: "1px solid var(--ck-outline-variant)",
          }}
        >
          <span
            className="text-[12px] font-medium truncate"
            style={{ color: "var(--ck-on-surface-variant)" }}
          >
            {title || t("preview.html_document", lang)} · {encodingName}
          </span>
          {!htmlTooLarge && (
            <CompactSegmentedToggle
              value={sourceMode}
              onChange={setSourceMode}
              options={[
                { value: false, label: t("preview.rendered_sandboxed", lang), icon: <Eye size={11.5} /> },
                { value: true, label: t("preview.html_source", lang), icon: <Code2 size={11.5} /> },
              ]}
            />
          )}
        </div>
      )}
      {effectiveSource ? (
        <div className="flex-1 min-h-0 overflow-hidden">
          <MonospacedCodeLines
            lines={sourceLines}
            extension="html"
            truncated={truncated || htmlTooLarge}
            encodingName={encodingName}
            lang={lang}
            bottomPadding={!compact}
          />
        </div>
      ) : (
        <iframe
          title={title || t("preview.html_document", lang)}
          sandbox=""
          tabIndex={-1}
          onMouseLeave={reclaimIframeFocus}
          srcDoc={inlineHtml ?? ""}
          className="flex-1 w-full border-0 bg-white"
          style={{ colorScheme: "light" }}
        />
      )}
    </div>
  );
};

// MARK: - 3. PlainText & Code Stage (Reading <-> LineNumbers + Syntax/Diff Highlight + Empty State)

export const PlainTextStage: React.FC<{
  path?: string;
  lines: string[];
  truncated: boolean;
  encodingName: string;
  characterCount: number;
  isProseDocument: boolean;
  compact?: boolean;
}> = ({
  path = "",
  lines,
  truncated,
  encodingName,
  characterCount,
  isProseDocument,
  compact = false,
}) => {
  const lang = useWorkbenchStore((s) => s.settings.languageCode);
  const stageSignal = useWorkbenchStore((s) => s.stageSignal);
  const [lineNumberMode, setLineNumberMode] = useState(!isProseDocument);
  const [wrapLines, setWrapLines] = useState(false);
  const [proseLineLimit, setProseLineLimit] = useState(INITIAL_PROSE_LINES);
  const [virtualWindow, setVirtualWindow] = useState<VirtualTextWindow | null>(null);
  const [scrubberPermille, setScrubberPermille] = useState<number>(0);
  const [isLoadingWindow, setIsLoadingWindow] = useState(false);
  const lastHandledSignalSeqRef = useRef<number>(stageSignal.seq);
  const windowReqSeqRef = useRef<number>(0);
  const scrubTimerRef = useRef<number | null>(null);

  const canUseVirtualScrubber = Boolean(path && !compact && truncated && isTauriRuntime());

  const loadVirtualOffset = (offset: number, align: boolean) => {
    if (!path || !isTauriRuntime()) return;
    const reqId = ++windowReqSeqRef.current;
    setIsLoadingWindow(true);
    void tauriApi
      .readVirtualTextWindow(path, Math.max(0, Math.floor(offset)), 64 * 1024, 400, align)
      .then((win) => {
        if (windowReqSeqRef.current !== reqId) return;
        setVirtualWindow(win);
        setScrubberPermille(Math.round(Math.max(0, Math.min(1, win.progressRatio)) * 1000));
      })
      .catch(() => {})
      .finally(() => {
        if (windowReqSeqRef.current === reqId) setIsLoadingWindow(false);
      });
  };

  const loadVirtualRatio = (ratio: number) => {
    if (!path || !isTauriRuntime()) return;
    const clamped = Math.max(0, Math.min(1, ratio));
    const reqId = ++windowReqSeqRef.current;
    setIsLoadingWindow(true);
    void tauriApi
      .readVirtualTextWindowAtRatio(path, clamped, 64 * 1024, 400)
      .then((win) => {
        if (windowReqSeqRef.current !== reqId) return;
        setVirtualWindow(win);
        setScrubberPermille(Math.round(Math.max(0, Math.min(1, win.progressRatio)) * 1000));
      })
      .catch(() => {})
      .finally(() => {
        if (windowReqSeqRef.current === reqId) setIsLoadingWindow(false);
      });
  };

  useEffect(() => {
    lastHandledSignalSeqRef.current = useWorkbenchStore.getState().stageSignal.seq;
    setLineNumberMode(!isProseDocument);
    setProseLineLimit(INITIAL_PROSE_LINES);
    windowReqSeqRef.current += 1;
    if (scrubTimerRef.current !== null) {
      window.clearTimeout(scrubTimerRef.current);
      scrubTimerRef.current = null;
    }
    setVirtualWindow(null);
    setScrubberPermille(0);
    setIsLoadingWindow(false);

    if (canUseVirtualScrubber && path) {
      const reqId = ++windowReqSeqRef.current;
      void tauriApi
        .readVirtualTextWindow(path, 0, 64 * 1024, 400, false)
        .then((win) => {
          if (windowReqSeqRef.current !== reqId) return;
          if (win.fileSizeBytes > 0) {
            setVirtualWindow(win);
            setScrubberPermille(Math.round(Math.max(0, Math.min(1, win.progressRatio)) * 1000));
          }
        })
        .catch(() => {});
    }
    return () => {
      if (scrubTimerRef.current !== null) {
        window.clearTimeout(scrubTimerRef.current);
        scrubTimerRef.current = null;
      }
    };
  }, [path, isProseDocument, canUseVirtualScrubber]);

  const activeLines = virtualWindow ? virtualWindow.lines : lines;
  const activeEncoding = virtualWindow ? virtualWindow.encoding : encodingName;
  const activeTruncated = virtualWindow
    ? virtualWindow.hasMoreAfter || virtualWindow.hasMoreBefore
    : truncated;
  const activeCharCount = useMemo(() => {
    if (!virtualWindow) return characterCount;
    return virtualWindow.lines.reduce((acc, l) => acc + l.length, 0);
  }, [virtualWindow, characterCount]);

  const proseText = useMemo(() => {
    if (lineNumberMode) return "";
    return (activeLines.length > proseLineLimit ? activeLines.slice(0, proseLineLimit) : activeLines).join("\n");
  }, [activeLines, lineNumberMode, proseLineLimit]);

  useEffect(() => {
    if (
      stageSignal.seq === 0 ||
      stageSignal.seq === lastHandledSignalSeqRef.current ||
      compact
    ) {
      return;
    }
    lastHandledSignalSeqRef.current = stageSignal.seq;
    if (stageSignal.kind === "primary") {
      setLineNumberMode((v) => !v);
    }
  }, [stageSignal, compact]);

  const isEmpty = activeLines.length === 0 || (activeLines.length === 1 && activeLines[0].length === 0);
  const ext = extFromPath(path);
  const progressPct = ((virtualWindow ? virtualWindow.progressRatio : scrubberPermille / 1000) * 100).toFixed(1);

  return (
    <div className="w-full h-full flex flex-col overflow-hidden">
      <div
        className={`${compact ? "px-3.5 py-1.5" : "px-5 py-2"} flex items-center justify-between gap-2 shrink-0`}
        style={{
          background: "var(--ck-surface)",
          borderBottom: "1px solid var(--ck-outline-variant)",
        }}
      >
        <span
          className="text-[11px] font-mono-ck tabular-nums truncate"
          style={{ color: "var(--ck-on-surface-muted)" }}
        >
          {activeEncoding} · {tf("preview.lines_chars", [activeLines.length, activeCharCount], lang)}
        </span>

        <div className="flex items-center gap-2 shrink-0">
          {lineNumberMode && (
            <button
              type="button"
              onClick={(e) => {
                e.currentTarget.blur();
                setWrapLines((v) => !v);
              }}
              className="inline-flex items-center gap-1 px-2 py-1 rounded-[7px] text-[11px] font-medium cursor-pointer transition-colors"
              style={{
                background: wrapLines ? "var(--ck-accent-container)" : "var(--ck-surface-container)",
                color: wrapLines ? "var(--ck-on-accent-container)" : "var(--ck-on-surface-variant)",
                border: "1px solid var(--ck-outline-variant)",
              }}
            >
              <WrapText size={11.5} />
              <span>{t("preview.wrap_lines", lang)}</span>
            </button>
          )}
          <CompactSegmentedToggle
            value={lineNumberMode}
            onChange={setLineNumberMode}
            options={[
              { value: false, label: t("preview.reading_mode", lang) },
              { value: true, label: t("preview.line_numbers", lang) },
            ]}
          />
        </div>
      </div>

      {/* 10GB Byte-Offset Virtual Scrubber & Chunk Pager (Restrained Graphite & Cobalt, Opaque Calm Surface) */}
      {canUseVirtualScrubber && virtualWindow && virtualWindow.fileSizeBytes > 0 && (
        <div
          className="px-5 py-1.5 flex items-center gap-2.5 shrink-0"
          style={{
            background: "var(--ck-surface-container)",
            borderBottom: "1px solid var(--ck-outline-variant)",
          }}
        >
          <div className="flex items-center gap-1 shrink-0">
            <button
              type="button"
              disabled={!virtualWindow.hasMoreBefore || isLoadingWindow}
              onClick={(e) => {
                e.currentTarget.blur();
                loadVirtualOffset(0, false);
              }}
              className="px-2 py-0.5 rounded-[6px] font-mono-ck text-[11px] cursor-pointer disabled:opacity-40 disabled:cursor-default"
              style={{
                background: "var(--ck-surface)",
                color: "var(--ck-on-surface-variant)",
                border: "1px solid var(--ck-outline-variant)",
              }}
              title={t("preview.virtual_text.jump_start", lang)}
            >
              {t("preview.virtual_text.jump_start", lang)}
            </button>
            <button
              type="button"
              disabled={!virtualWindow.hasMoreBefore || isLoadingWindow}
              onClick={(e) => {
                e.currentTarget.blur();
                loadVirtualOffset(virtualWindow.prevOffset, virtualWindow.prevOffset > 0);
              }}
              className="inline-flex items-center gap-0.5 px-2 py-0.5 rounded-[6px] text-[11px] font-medium cursor-pointer disabled:opacity-40 disabled:cursor-default"
              style={{
                background: "var(--ck-surface)",
                color: "var(--ck-on-surface-variant)",
                border: "1px solid var(--ck-outline-variant)",
              }}
            >
              <ChevronLeft size={12} />
              <span>{t("preview.virtual_text.prev_chunk", lang)}</span>
            </button>
            <button
              type="button"
              disabled={!virtualWindow.hasMoreAfter || isLoadingWindow}
              onClick={(e) => {
                e.currentTarget.blur();
                loadVirtualOffset(virtualWindow.nextOffset, true);
              }}
              className="inline-flex items-center gap-0.5 px-2 py-0.5 rounded-[6px] text-[11px] font-medium cursor-pointer disabled:opacity-40 disabled:cursor-default"
              style={{
                background: "var(--ck-surface)",
                color: "var(--ck-on-surface-variant)",
                border: "1px solid var(--ck-outline-variant)",
              }}
            >
              <span>{t("preview.virtual_text.next_chunk", lang)}</span>
              <ChevronRight size={12} />
            </button>
            <button
              type="button"
              disabled={!virtualWindow.hasMoreAfter || isLoadingWindow}
              onClick={(e) => {
                e.currentTarget.blur();
                loadVirtualRatio(1.0);
              }}
              className="px-2 py-0.5 rounded-[6px] font-mono-ck text-[11px] cursor-pointer disabled:opacity-40 disabled:cursor-default"
              style={{
                background: "var(--ck-surface)",
                color: "var(--ck-on-surface-variant)",
                border: "1px solid var(--ck-outline-variant)",
              }}
              title={t("preview.virtual_text.jump_end", lang)}
            >
              {t("preview.virtual_text.jump_end", lang)}
            </button>
          </div>

          <input
            type="range"
            min={0}
            max={1000}
            step={1}
            value={scrubberPermille}
            aria-label={t("preview.virtual_text.scrubber_label", lang)}
            onChange={(e) => {
              const nextVal = Number(e.target.value);
              setScrubberPermille(nextVal);
              if (scrubTimerRef.current !== null) {
                window.clearTimeout(scrubTimerRef.current);
              }
              scrubTimerRef.current = window.setTimeout(() => {
                loadVirtualRatio(nextVal / 1000);
              }, 35);
            }}
            onMouseUp={(e) => {
              e.currentTarget.blur();
              if (scrubTimerRef.current !== null) {
                window.clearTimeout(scrubTimerRef.current);
                scrubTimerRef.current = null;
              }
              loadVirtualRatio(Number(e.currentTarget.value) / 1000);
            }}
            onKeyUp={(e) => {
              e.currentTarget.blur();
            }}
            className="flex-1 h-1.5 cursor-pointer"
            style={{ accentColor: "var(--ck-accent)" }}
          />

          <span
            className="font-mono-ck tabular-nums text-[11px] px-2 py-0.5 rounded-full shrink-0"
            style={{
              background: "var(--ck-accent-container)",
              color: "var(--ck-on-accent-container)",
              border: "1px solid var(--ck-accent-border)",
            }}
          >
            {formatBytes(virtualWindow.actualStartOffset)} – {formatBytes(virtualWindow.nextOffset)} /{" "}
            {formatBytes(virtualWindow.fileSizeBytes)} · {progressPct}%
          </span>
        </div>
      )}

      {isEmpty ? (
        <div
          className="flex-1 flex flex-col items-center justify-center gap-2 pb-20"
          style={{ color: "var(--ck-on-surface-muted)" }}
        >
          <FileText size={30} />
          <span className="text-[13px]">{t("preview.empty_file", lang)}</span>
        </div>
      ) : lineNumberMode ? (
        <div className="flex-1 min-h-0 overflow-hidden">
          <MonospacedCodeLines
            lines={activeLines}
            extension={ext}
            truncated={activeTruncated}
            encodingName={activeEncoding}
            lang={lang}
            bottomPadding={!compact}
            wrapLines={wrapLines}
          />
        </div>
      ) : (
        <div className="flex-1 overflow-auto">
          <div className={compact ? "p-4" : "p-6 pb-24"}>
            <div
              className="max-w-[740px] mx-auto text-[14px] leading-[1.82] whitespace-pre-wrap select-text"
              style={{ color: "var(--ck-on-surface)" }}
            >
              {proseText}
            </div>
            {activeLines.length > proseLineLimit && (
              <div className="max-w-[740px] mx-auto mt-4">
                <button
                  type="button"
                  onClick={(e) => {
                    e.currentTarget.blur();
                    setProseLineLimit((n) => n + INITIAL_PROSE_LINES);
                  }}
                  className="px-3.5 py-1.5 rounded-[8px] font-mono-ck text-[12px] font-medium cursor-pointer hover:bg-[var(--ck-hover-fill)]"
                  style={{
                    background: "var(--ck-surface)",
                    color: "var(--ck-accent)",
                    border: "1px solid var(--ck-outline-variant)",
                  }}
                >
                  +{(activeLines.length - proseLineLimit).toLocaleString()} lines
                </button>
              </div>
            )}
            {activeTruncated && (
              <div className="max-w-[740px] mx-auto mt-5">
                <TruncationBanner
                  lineCount={activeLines.length}
                  encodingName={activeEncoding}
                  lang={lang}
                />
              </div>
            )}
          </div>
        </div>
      )}
    </div>
  );
};

// MARK: - 4. SVG Stage (Checkerboard + Source Toggle + Space)

export const SvgStage: React.FC<{
  path: string;
  sourceLines: string[];
  truncated?: boolean;
  encodingName: string;
  compact?: boolean;
}> = ({ path, sourceLines, truncated = false, encodingName, compact = false }) => {
  const lang = useWorkbenchStore((s) => s.settings.languageCode);
  const stageSignal = useWorkbenchStore((s) => s.stageSignal);
  const [raw, setRaw] = useState(false);
  const lastHandledSignalSeqRef = useRef<number>(stageSignal.seq);

  useEffect(() => {
    lastHandledSignalSeqRef.current = useWorkbenchStore.getState().stageSignal.seq;
    setRaw(false);
  }, [path]);

  useEffect(() => {
    if (
      stageSignal.seq === 0 ||
      stageSignal.seq === lastHandledSignalSeqRef.current ||
      compact
    ) {
      return;
    }
    lastHandledSignalSeqRef.current = stageSignal.seq;
    if (stageSignal.kind === "primary") {
      setRaw((v) => !v);
    }
  }, [stageSignal, compact]);

  const isPureViewBoxSvg = useMemo(() => {
    const head = sourceLines.slice(0, 24).join(" ");
    const svgMatch = head.match(/<svg\b([^>]*)>/i);
    if (!svgMatch) return false;
    const attrs = svgMatch[1];
    const hasViewBox = /\bviewBox\s*=/i.test(attrs);
    const hasExplicitWidth = /\bwidth\s*=\s*["']\s*\d/i.test(attrs);
    const hasExplicitHeight = /\bheight\s*=\s*["']\s*\d/i.test(attrs);
    return hasViewBox && (!hasExplicitWidth || !hasExplicitHeight);
  }, [sourceLines]);

  return (
    <div className="w-full h-full flex flex-col overflow-hidden">
      {!compact && (
        <div
          className="px-5 py-2 flex items-center justify-between shrink-0"
          style={{
            background: "var(--ck-surface)",
            borderBottom: "1px solid var(--ck-outline-variant)",
          }}
        >
          <span className="font-mono-ck text-[11px]" style={{ color: "var(--ck-on-surface-muted)" }}>
            {t("preview.svg_vector", lang)} · {encodingName}
          </span>
          <CompactSegmentedToggle
            value={raw}
            onChange={setRaw}
            options={[
              { value: false, label: t("preview.rendered", lang), icon: <Eye size={11.5} /> },
              { value: true, label: t("preview.svg_source", lang), icon: <Code2 size={11.5} /> },
            ]}
          />
        </div>
      )}
      {raw ? (
        <div className="flex-1 min-h-0 overflow-hidden">
          <MonospacedCodeLines
            lines={sourceLines}
            extension="svg"
            truncated={truncated}
            encodingName={encodingName}
            lang={lang}
            bottomPadding={!compact}
          />
        </div>
      ) : (
        <div className={`flex-1 flex items-center justify-center ${compact ? "p-3" : "p-8 pb-24"}`}>
          <div
            className="p-5 rounded-[12px] flex items-center justify-center max-w-full max-h-full"
            style={{
              ...CHECKERBOARD_STYLE,
              border: "1px solid var(--ck-outline-variant)",
            }}
          >
            <img
              src={toAssetUrl(path)}
              alt="SVG"
              className={
                isPureViewBoxSvg
                  ? "w-[560px] h-[420px] max-w-full max-h-[60vh] object-contain"
                  : "max-w-full max-h-[60vh] min-w-[80px] min-h-[80px] object-contain"
              }
            />
          </div>
        </div>
      )}
    </div>
  );
};

// MARK: - 5. Structured Data Stage (JSON / JSONL / Plist: Tree <-> Source + Expand/Collapse All + Chevrons + Scalar Copy)

const JsonTreeNode: React.FC<{
  node: StructuredDataNode;
  depth: number;
  expandGen: number;
  forcedOpen: boolean | null;
}> = React.memo(({ node, depth, expandGen, forcedOpen }) => {
  const lang = useWorkbenchStore((s) => s.settings.languageCode);
  const [open, setOpen] = useState(forcedOpen ?? depth < 2);
  const [copied, setCopied] = useState(false);
  const [childLimit, setChildLimit] = useState(JSON_CHILDREN_PAGE_SIZE);
  const copyTimerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
    };
  }, []);

  useEffect(() => {
    if (expandGen > 0 && forcedOpen !== null) {
      setOpen(forcedOpen);
    }
  }, [expandGen, forcedOpen]);

  const hasChildren = node.children.length > 0;
  const isScalar = !hasChildren && node.kind !== "object" && node.kind !== "array";

  const copyScalar = (e: React.MouseEvent) => {
    e.stopPropagation();
    void tauriApi.copyText(node.valueText);
    setCopied(true);
    if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current);
    copyTimerRef.current = window.setTimeout(() => {
      copyTimerRef.current = null;
      setCopied(false);
    }, 1200);
  };

  return (
    <div style={{ paddingLeft: depth > 0 ? 18 : 0 }}>
      <div
        onClick={() => hasChildren && setOpen((v) => !v)}
        className={`group font-mono-ck text-[12px] py-1 px-1.5 rounded-[6px] flex items-baseline gap-1.5 hover:bg-[var(--ck-hover-fill)] ${
          hasChildren ? "cursor-pointer" : ""
        }`}
      >
        <span
          className="w-3.5 h-3.5 inline-flex items-center justify-center shrink-0"
          style={{ color: "var(--ck-on-surface-muted)" }}
        >
          {hasChildren ? (open ? <ChevronDown size={11} /> : <ChevronRight size={11} />) : null}
        </span>

        {node.key && (
          <>
            <span className="font-semibold shrink-0" style={{ color: "var(--ck-accent)" }}>
              {node.key}
            </span>
            <span style={{ color: "var(--ck-on-surface-muted)" }}>:</span>
          </>
        )}

        {node.kind === "object" || node.kind === "array" ? (
          <span
            className="text-[11px] px-2 py-0.5 rounded-full"
            style={{
              background: "var(--ck-surface)",
              color: "var(--ck-on-surface-muted)",
              border: "1px solid var(--ck-outline-variant)",
            }}
          >
            {node.valueText}
          </span>
        ) : node.kind === "bool" ? (
          <span
            className="text-[11px] font-semibold px-1.5 py-0.5 rounded-[4px]"
            style={{
              background:
                node.valueText === "true"
                  ? "var(--ck-success-container)"
                  : "var(--ck-warning-container)",
              color:
                node.valueText === "true"
                  ? "var(--ck-on-success-container)"
                  : "var(--ck-on-warning-container)",
            }}
          >
            {node.valueText}
          </span>
        ) : (
          <span
            className="break-all select-text"
            style={{
              color:
                node.kind === "string"
                  ? "var(--ck-success)"
                  : node.kind === "number"
                    ? "var(--ck-warning)"
                    : node.kind === "date"
                      ? "var(--ck-on-surface-variant)"
                      : "var(--ck-on-surface-muted)",
            }}
          >
            {node.kind === "string" ? `"${node.valueText}"` : node.valueText}
          </span>
        )}

        {isScalar && (
          <button
            type="button"
            onClick={copyScalar}
            title={copied ? t("common.copied", lang) : t("common.copy", lang)}
            className={`ml-auto px-1.5 py-0.5 rounded-[4px] inline-flex items-center cursor-pointer transition-opacity ${
              copied ? "opacity-100" : "opacity-0 group-hover:opacity-100"
            }`}
            style={{
              color: copied ? "var(--ck-success)" : "var(--ck-on-surface-muted)",
            }}
          >
            {copied ? <Check size={11} /> : <Copy size={11} />}
          </button>
        )}
      </div>
      {open && (
        <>
          {node.children.slice(0, childLimit).map((ch) => (
            <JsonTreeNode
              key={ch.id}
              node={ch}
              depth={depth + 1}
              expandGen={expandGen}
              forcedOpen={forcedOpen}
            />
          ))}
          {node.children.length > childLimit && (
            <div style={{ paddingLeft: 18 }} className="py-1">
              <button
                type="button"
                onClick={(e) => {
                  e.stopPropagation();
                  e.currentTarget.blur();
                  setChildLimit((n) => n + JSON_CHILDREN_PAGE_SIZE);
                }}
                className="px-2.5 py-0.5 rounded-[6px] font-mono-ck text-[11px] cursor-pointer hover:bg-[var(--ck-hover-fill)]"
                style={{
                  background: "var(--ck-surface)",
                  color: "var(--ck-accent)",
                  border: "1px solid var(--ck-outline-variant)",
                }}
              >
                +{(node.children.length - childLimit).toLocaleString()} items
              </button>
            </div>
          )}
        </>
      )}
    </div>
  );
});

export const StructuredDataStage: React.FC<{
  path?: string;
  result: StructuredDataResult;
  compact?: boolean;
}> = ({ path = "", result, compact = false }) => {
  const lang = useWorkbenchStore((s) => s.settings.languageCode);
  const stageSignal = useWorkbenchStore((s) => s.stageSignal);
  const [sourceMode, setSourceMode] = useState(false);
  const [expandGen, setExpandGen] = useState(0);
  const [forcedOpen, setForcedOpen] = useState<boolean | null>(null);
  const lastHandledSignalSeqRef = useRef<number>(stageSignal.seq);

  useEffect(() => {
    lastHandledSignalSeqRef.current = useWorkbenchStore.getState().stageSignal.seq;
    setSourceMode(false);
    setForcedOpen(null);
    setExpandGen(0);
  }, [path, result]);

  useEffect(() => {
    if (
      stageSignal.seq === 0 ||
      stageSignal.seq === lastHandledSignalSeqRef.current ||
      compact
    ) {
      return;
    }
    lastHandledSignalSeqRef.current = stageSignal.seq;
    if (stageSignal.kind === "primary") {
      setSourceMode((v) => !v);
    }
  }, [stageSignal, compact]);

  if (result.sqliteTables && result.sqliteTables.length > 0) {
    return <SpreadsheetStage sheets={result.sqliteTables} compact={compact} />;
  }

  return (
    <div className="w-full h-full flex flex-col overflow-hidden">
      {!compact && (
        <div
          className="px-5 py-2 flex items-center justify-between gap-2 shrink-0"
          style={{
            background: "var(--ck-surface)",
            borderBottom: "1px solid var(--ck-outline-variant)",
          }}
        >
          <span className="font-mono-ck text-[11px]" style={{ color: "var(--ck-on-surface-muted)" }}>
            {result.formatLabel} · {tf("preview.nodes_count", [result.totalNodeCount], lang)} ·{" "}
            {result.encodingName}
          </span>

          <div className="flex items-center gap-2">
            {!sourceMode && (
              <div className="flex items-center gap-1">
                <button
                  type="button"
                  onClick={(e) => {
                    e.currentTarget.blur();
                    setForcedOpen(true);
                    setExpandGen((g) => g + 1);
                  }}
                  className="px-2 py-1 rounded-[6px] text-[11px] font-medium cursor-pointer hover:bg-[var(--ck-hover-fill)]"
                  style={{
                    background: "var(--ck-surface-container)",
                    color: "var(--ck-on-surface-variant)",
                    border: "1px solid var(--ck-outline-variant)",
                  }}
                >
                  {t("preview.expand_all", lang)}
                </button>
                <button
                  type="button"
                  onClick={(e) => {
                    e.currentTarget.blur();
                    setForcedOpen(false);
                    setExpandGen((g) => g + 1);
                  }}
                  className="px-2 py-1 rounded-[6px] text-[11px] font-medium cursor-pointer hover:bg-[var(--ck-hover-fill)]"
                  style={{
                    background: "var(--ck-surface-container)",
                    color: "var(--ck-on-surface-variant)",
                    border: "1px solid var(--ck-outline-variant)",
                  }}
                >
                  {t("preview.collapse_all", lang)}
                </button>
              </div>
            )}

            <CompactSegmentedToggle
              value={sourceMode}
              onChange={setSourceMode}
              options={[
                { value: false, label: t("preview.tree", lang) },
                { value: true, label: t("preview.source", lang) },
              ]}
            />
          </div>
        </div>
      )}

      {sourceMode ? (
        <div className="flex-1 min-h-0 overflow-hidden">
          <MonospacedCodeLines
            lines={result.prettyLines}
            extension="json"
            truncated={result.truncated}
            encodingName={result.formatLabel}
            lang={lang}
            bottomPadding={!compact}
          />
        </div>
      ) : (
        <div className={`flex-1 overflow-auto ${compact ? "p-4" : "p-5 pb-24"}`}>
          <div className="max-w-[840px] mx-auto">
            {result.rootNodes.map((n) => (
              <JsonTreeNode
                key={n.id}
                node={n}
                depth={0}
                expandGen={expandGen}
                forcedOpen={forcedOpen}
              />
            ))}
            {result.truncated && (
              <div className="mt-4">
                <TruncationBanner
                  lineCount={result.prettyLines.length}
                  encodingName={result.formatLabel}
                  lang={lang}
                />
              </div>
            )}
          </div>
        </div>
      )}
    </div>
  );
};

// MARK: - 6. EPUB & Kindle E-Book Stage (Cover + Publisher + Description + TOC Chapters + Excerpt)

export const EpubStage: React.FC<{ book: EpubBookPreview; compact?: boolean }> = ({
  book,
  compact = false,
}) => {
  const lang = useWorkbenchStore((s) => s.settings.languageCode);

  return (
    <div className={`w-full h-full overflow-auto ${compact ? "p-4" : "p-7 pb-24"} flex justify-center`}>
      <div className="w-full max-w-[760px] flex flex-col gap-5">
        <div
          className="rounded-[16px] p-5 flex gap-5"
          style={{
            background: "var(--ck-surface)",
            border: "1px solid var(--ck-outline-variant)",
          }}
        >
          {book.coverDataUrl ? (
            <img
              src={book.coverDataUrl}
              alt={book.title}
              className="w-[120px] h-[168px] object-cover rounded-[10px] shadow-sm shrink-0"
              style={{ border: "1px solid var(--ck-outline-variant)" }}
            />
          ) : (
            <div
              className="w-[112px] h-[156px] rounded-[10px] flex items-center justify-center shrink-0"
              style={{
                background: "var(--ck-accent-container)",
                color: "var(--ck-accent)",
              }}
            >
              <BookOpen size={30} />
            </div>
          )}

          <div className="min-w-0 flex flex-col justify-center gap-1.5">
            <span
              className="font-mono-ck text-[11px] font-semibold"
              style={{ color: "var(--ck-accent)" }}
            >
              {t("preview.epub_badge", lang)}
            </span>
            <h2
              className="text-[20px] font-bold leading-snug select-text"
              style={{ color: "var(--ck-on-surface)" }}
            >
              {book.title}
            </h2>
            <div className="flex items-center gap-2 flex-wrap text-[13px]">
              {book.author && (
                <span className="font-medium" style={{ color: "var(--ck-on-surface-variant)" }}>
                  {book.author}
                </span>
              )}
              {book.publisher && (
                <span style={{ color: "var(--ck-on-surface-muted)" }}>· {book.publisher}</span>
              )}
              {book.language && (
                <span
                  className="font-mono-ck text-[10px] uppercase px-2 py-0.5 rounded-full"
                  style={{
                    background: "var(--ck-surface-container)",
                    color: "var(--ck-on-surface-variant)",
                  }}
                >
                  {book.language}
                </span>
              )}
            </div>
            {book.chapters.length > 0 && (
              <div
                className="text-[12px] font-mono-ck"
                style={{ color: "var(--ck-on-surface-muted)" }}
              >
                {tf("preview.chapters_count", [book.chapters.length], lang)}
              </div>
            )}
            {book.description && (
              <p
                className="text-[13px] leading-relaxed line-clamp-4 mt-1 select-text"
                style={{ color: "var(--ck-on-surface-variant)" }}
              >
                {book.description}
              </p>
            )}
          </div>
        </div>

        {/* Rendered Table of Contents (up to 16 chapters matching macOS) */}
        {book.chapters.length > 0 && (
          <div className="flex flex-col gap-2">
            <div
              className="text-[13px] font-semibold px-1"
              style={{ color: "var(--ck-on-surface)" }}
            >
              {t("preview.table_of_contents", lang)} ({book.chapters.length})
            </div>
            <div
              className="rounded-[14px] p-4 flex flex-col gap-1.5"
              style={{
                background: "var(--ck-surface)",
                border: "1px solid var(--ck-outline-variant)",
              }}
            >
              {book.chapters.slice(0, 16).map((ch, idx) => (
                <div key={idx} className="flex items-baseline gap-3 text-[13px]">
                  <span
                    className="font-mono-ck text-[11px] shrink-0"
                    style={{ color: "var(--ck-on-surface-muted)" }}
                  >
                    {String(idx + 1).padStart(2, "0")}
                  </span>
                  <span className="truncate" style={{ color: "var(--ck-on-surface-variant)" }}>
                    {ch}
                  </span>
                </div>
              ))}
            </div>
          </div>
        )}

        {book.excerpt && (
          <div
            className="rounded-[14px] p-5 text-[14px] leading-[1.8] whitespace-pre-wrap select-text"
            style={{
              background: "var(--ck-surface)",
              color: "var(--ck-on-surface)",
              border: "1px solid var(--ck-outline-variant)",
            }}
          >
            {book.excerpt}
          </div>
        )}
      </div>
    </div>
  );
};

// MARK: - 7. XMind & MindNode Stage (Thumbnail <-> Outline Toggle + Space)

export const XMindStage: React.FC<{ mindMap: XMindPreview; compact?: boolean }> = ({
  mindMap,
  compact = false,
}) => {
  const lang = useWorkbenchStore((s) => s.settings.languageCode);
  const stageSignal = useWorkbenchStore((s) => s.stageSignal);
  const hasBoth = Boolean(mindMap.thumbnailDataUrl && mindMap.outline.length > 0);
  const [outlineMode, setOutlineMode] = useState(!mindMap.thumbnailDataUrl);
  const outlineScrollRef = useRef<HTMLDivElement | null>(null);
  const lastHandledSignalSeqRef = useRef<number>(stageSignal.seq);

  const shouldVirtualizeOutline = outlineMode && mindMap.outline.length > 200;
  const outlineVirtualizer = useVirtualizer({
    count: shouldVirtualizeOutline ? mindMap.outline.length : 0,
    getScrollElement: () => outlineScrollRef.current,
    estimateSize: () => 28,
    overscan: 16,
  });

  useEffect(() => {
    lastHandledSignalSeqRef.current = useWorkbenchStore.getState().stageSignal.seq;
    setOutlineMode(!mindMap.thumbnailDataUrl);
  }, [mindMap]);

  useEffect(() => {
    if (
      stageSignal.seq === 0 ||
      stageSignal.seq === lastHandledSignalSeqRef.current ||
      compact
    ) {
      return;
    }
    lastHandledSignalSeqRef.current = stageSignal.seq;
    if (!hasBoth) return;
    if (stageSignal.kind === "primary") {
      setOutlineMode((v) => !v);
    }
  }, [stageSignal, compact, hasBoth]);

  return (
    <div className="w-full h-full flex flex-col overflow-hidden">
      {!compact && (
        <div
          className="px-5 py-2 flex items-center justify-between gap-2 shrink-0"
          style={{
            background: "var(--ck-surface)",
            borderBottom: "1px solid var(--ck-outline-variant)",
          }}
        >
          <div className="flex items-center gap-2 min-w-0">
            <GitBranch size={14} style={{ color: "var(--ck-accent)" }} className="shrink-0" />
            <span className="text-[13px] font-semibold truncate" style={{ color: "var(--ck-on-surface)" }}>
              {mindMap.sheetTitle}
            </span>
            {mindMap.totalNodes > 0 && (
              <span className="font-mono-ck text-[11px] shrink-0" style={{ color: "var(--ck-on-surface-muted)" }}>
                {tf("preview.nodes_count", [mindMap.totalNodes], lang)}
              </span>
            )}
          </div>

          {hasBoth && (
            <CompactSegmentedToggle
              value={outlineMode}
              onChange={setOutlineMode}
              options={[
                { value: false, label: t("preview.thumbnail", lang) },
                { value: true, label: t("preview.outline", lang) },
              ]}
            />
          )}
        </div>
      )}

      {!outlineMode && mindMap.thumbnailDataUrl ? (
        <div className={`flex-1 flex items-center justify-center ${compact ? "p-3" : "p-6 pb-24"}`}>
          <img
            src={mindMap.thumbnailDataUrl}
            alt={mindMap.sheetTitle}
            className="max-w-full max-h-full object-contain rounded-[12px] shadow-md"
            style={{ border: "1px solid var(--ck-outline-variant)" }}
          />
        </div>
      ) : (
        <div
          ref={outlineScrollRef}
          className={`flex-1 overflow-auto ${compact ? "p-4" : "p-6 pb-24"} flex justify-center`}
        >
          <div
            className="w-full max-w-[760px] rounded-[14px] p-5 flex flex-col gap-2 h-fit"
            style={{
              background: "var(--ck-surface)",
              border: "1px solid var(--ck-outline-variant)",
            }}
          >
            {shouldVirtualizeOutline ? (
              <div
                style={{
                  height: `${outlineVirtualizer.getTotalSize()}px`,
                  width: "100%",
                  position: "relative",
                }}
              >
                {outlineVirtualizer.getVirtualItems().map((vItem) => {
                  const n = mindMap.outline[vItem.index];
                  if (!n) return null;
                  return (
                    <div
                      key={vItem.key}
                      data-index={vItem.index}
                      ref={outlineVirtualizer.measureElement}
                      style={{
                        position: "absolute",
                        top: 0,
                        left: 0,
                        width: "100%",
                        paddingBottom: "8px",
                        paddingLeft: `${Math.min(n.depth, 10) * 20}px`,
                        transform: `translateY(${vItem.start}px)`,
                      }}
                      className="flex items-baseline gap-2.5 select-text"
                    >
                      <span
                        className="inline-block rounded-full shrink-0"
                        style={{
                          width: n.depth === 0 ? 8 : 5,
                          height: n.depth === 0 ? 8 : 5,
                          background:
                            n.depth === 0
                              ? "var(--ck-accent)"
                              : n.depth === 1
                                ? "var(--ck-on-surface)"
                                : "var(--ck-on-surface-muted)",
                        }}
                      />
                      <span
                        className={
                          n.depth === 0
                            ? "text-[16px] font-bold"
                            : n.depth === 1
                              ? "text-[14px] font-semibold"
                              : "text-[13px]"
                        }
                        style={{
                          color:
                            n.depth <= 1 ? "var(--ck-on-surface)" : "var(--ck-on-surface-variant)",
                        }}
                      >
                        {n.title}
                      </span>
                    </div>
                  );
                })}
              </div>
            ) : (
              mindMap.outline.map((n) => (
                <div
                  key={n.id}
                  style={{ paddingLeft: `${Math.min(n.depth, 10) * 20}px` }}
                  className="flex items-baseline gap-2.5 select-text"
                >
                  <span
                    className="inline-block rounded-full shrink-0"
                    style={{
                      width: n.depth === 0 ? 8 : 5,
                      height: n.depth === 0 ? 8 : 5,
                      background:
                        n.depth === 0
                          ? "var(--ck-accent)"
                          : n.depth === 1
                            ? "var(--ck-on-surface)"
                            : "var(--ck-on-surface-muted)",
                    }}
                  />
                  <span
                    className={
                      n.depth === 0
                        ? "text-[16px] font-bold"
                        : n.depth === 1
                          ? "text-[14px] font-semibold"
                          : "text-[13px]"
                    }
                    style={{
                      color:
                        n.depth <= 1 ? "var(--ck-on-surface)" : "var(--ck-on-surface-variant)",
                    }}
                  >
                    {n.title}
                  </span>
                </div>
              ))
            )}
          </div>
        </div>
      )}
    </div>
  );
};

// MARK: - 8. Email Stage (Date + HTML <-> PlainText Toggle + Attachments)

export const EmailStage: React.FC<{ message: EmailMessagePreview; compact?: boolean }> = ({
  message,
  compact = false,
}) => {
  const lang = useWorkbenchStore((s) => s.settings.languageCode);
  const stageSignal = useWorkbenchStore((s) => s.stageSignal);
  const hasBoth = Boolean(message.htmlBody && message.plainTextBody);
  const [plainMode, setPlainMode] = useState(!message.htmlBody);
  const lastHandledSignalSeqRef = useRef<number>(stageSignal.seq);

  const reclaimIframeFocus = () => {
    if (document.activeElement?.tagName === "IFRAME") {
      (document.activeElement as HTMLElement).blur();
      window.focus();
    }
  };

  useEffect(() => {
    lastHandledSignalSeqRef.current = useWorkbenchStore.getState().stageSignal.seq;
    setPlainMode(!message.htmlBody);
  }, [message]);

  useEffect(() => {
    return () => {
      if (document.activeElement?.tagName === "IFRAME") {
        (document.activeElement as HTMLElement).blur();
        window.focus();
      }
    };
  }, []);

  useEffect(() => {
    if (
      stageSignal.seq === 0 ||
      stageSignal.seq === lastHandledSignalSeqRef.current ||
      compact
    ) {
      return;
    }
    lastHandledSignalSeqRef.current = stageSignal.seq;
    if (!hasBoth) return;
    if (stageSignal.kind === "primary") {
      setPlainMode((v) => !v);
    }
  }, [stageSignal, compact, hasBoth]);

  return (
    <div
      className="w-full h-full flex flex-col overflow-hidden"
      onMouseDown={reclaimIframeFocus}
    >
      <div
        className="px-6 py-4 flex flex-col gap-2 shrink-0"
        style={{
          background: "var(--ck-surface)",
          borderBottom: "1px solid var(--ck-outline-variant)",
        }}
      >
        <div className="flex items-start justify-between gap-3">
          <div className="flex items-center gap-2 min-w-0">
            <Mail size={15} style={{ color: "var(--ck-accent)" }} className="shrink-0" />
            <h2
              className="text-[16px] font-semibold leading-snug select-text"
              style={{ color: "var(--ck-on-surface)" }}
            >
              {message.subject}
            </h2>
          </div>

          {!compact && hasBoth && (
            <CompactSegmentedToggle
              value={plainMode}
              onChange={setPlainMode}
              options={[
                { value: false, label: t("preview.rendered", lang) },
                { value: true, label: t("preview.reading_mode", lang) },
              ]}
            />
          )}
        </div>

        <div className="flex flex-col gap-1 text-[12px]">
          {message.from && (
            <div className="flex gap-2">
              <span className="w-12 shrink-0" style={{ color: "var(--ck-on-surface-muted)" }}>
                {t("preview.email_from", lang)}
              </span>
              <span className="select-text break-all" style={{ color: "var(--ck-on-surface-variant)" }}>
                {message.from}
              </span>
            </div>
          )}
          {message.to && (
            <div className="flex gap-2">
              <span className="w-12 shrink-0" style={{ color: "var(--ck-on-surface-muted)" }}>
                {t("preview.email_to", lang)}
              </span>
              <span className="select-text break-all" style={{ color: "var(--ck-on-surface-variant)" }}>
                {message.to}
              </span>
            </div>
          )}
          {message.date && (
            <div className="flex gap-2">
              <span className="w-12 shrink-0" style={{ color: "var(--ck-on-surface-muted)" }}>
                {t("preview.email_date", lang)}
              </span>
              <span className="font-mono-ck select-text" style={{ color: "var(--ck-on-surface-muted)" }}>
                {message.date}
              </span>
            </div>
          )}
        </div>

        {message.attachments.length > 0 && (
          <div className="flex items-center gap-1.5 flex-wrap pt-1">
            {message.attachments.map((att, idx) => (
              <span
                key={`${att}-${idx}`}
                className="inline-flex items-center gap-1 text-[11px] font-medium px-2.5 py-0.5 rounded-full"
                style={{
                  background: "var(--ck-accent-container)",
                  color: "var(--ck-on-accent-container)",
                }}
              >
                <Paperclip size={10.5} /> {att}
              </span>
            ))}
          </div>
        )}
      </div>

      {!plainMode && message.htmlBody ? (
        <iframe
          title={message.subject}
          sandbox=""
          tabIndex={-1}
          onMouseLeave={reclaimIframeFocus}
          srcDoc={message.htmlBody}
          className="flex-1 w-full border-0 bg-white"
          style={{ colorScheme: "light" }}
        />
      ) : (
        <div className={`flex-1 overflow-auto ${compact ? "p-4" : "p-6 pb-24"}`}>
          <div
            className="max-w-[740px] mx-auto whitespace-pre-wrap text-[14px] leading-[1.78] select-text"
            style={{ color: "var(--ck-on-surface)" }}
          >
            {message.plainTextBody ?? t("preview.email_no_body", lang)}
          </div>
        </div>
      )}
    </div>
  );
};

// MARK: - 9. Subtitle Stage (Timeline <-> Source Toggle + Zebra Rows + Space)

export const SubtitleStage: React.FC<{
  path?: string;
  cues: SubtitleCue[];
  sourceLines?: string[];
  truncated?: boolean;
  encodingName: string;
  compact?: boolean;
}> = ({
  path = "",
  cues,
  sourceLines = [],
  truncated = false,
  encodingName,
  compact = false,
}) => {
  const lang = useWorkbenchStore((s) => s.settings.languageCode);
  const stageSignal = useWorkbenchStore((s) => s.stageSignal);
  const [sourceMode, setSourceMode] = useState(false);
  const cuesScrollRef = useRef<HTMLDivElement | null>(null);
  const lastHandledSignalSeqRef = useRef<number>(stageSignal.seq);

  const cueVirtualizer = useVirtualizer({
    count: !sourceMode ? cues.length : 0,
    getScrollElement: () => cuesScrollRef.current,
    estimateSize: () => 46,
    overscan: 16,
  });

  useEffect(() => {
    lastHandledSignalSeqRef.current = useWorkbenchStore.getState().stageSignal.seq;
    setSourceMode(false);
  }, [path, cues]);

  useEffect(() => {
    if (
      stageSignal.seq === 0 ||
      stageSignal.seq === lastHandledSignalSeqRef.current ||
      compact
    ) {
      return;
    }
    lastHandledSignalSeqRef.current = stageSignal.seq;
    if (sourceLines.length === 0) return;
    if (stageSignal.kind === "primary") {
      setSourceMode((v) => !v);
    }
  }, [stageSignal, compact, sourceLines.length]);

  return (
    <div className="w-full h-full flex flex-col overflow-hidden">
      {!compact && (
        <div
          className="px-5 py-2 flex items-center justify-between gap-2 shrink-0"
          style={{
            background: "var(--ck-surface)",
            borderBottom: "1px solid var(--ck-outline-variant)",
          }}
        >
          <span
            className="inline-flex items-center gap-2 font-mono-ck text-[11px]"
            style={{ color: "var(--ck-on-surface-muted)" }}
          >
            <Subtitles size={13} />
            <span>
              {tf("preview.cues_count", [cues.length], lang)} · {encodingName}
            </span>
          </span>

          {sourceLines.length > 0 && (
            <CompactSegmentedToggle
              value={sourceMode}
              onChange={setSourceMode}
              options={[
                { value: false, label: t("preview.timeline", lang) },
                { value: true, label: t("preview.source", lang) },
              ]}
            />
          )}
        </div>
      )}

      {sourceMode ? (
        <div className="flex-1 min-h-0 overflow-hidden">
          <MonospacedCodeLines
            lines={sourceLines}
            extension={extFromPath(path)}
            truncated={truncated}
            encodingName={encodingName}
            lang={lang}
            bottomPadding={!compact}
          />
        </div>
      ) : (
        <div ref={cuesScrollRef} className={`flex-1 overflow-auto ${compact ? "p-3" : "p-5 pb-24"}`}>
          <div
            className="max-w-[780px] mx-auto"
            style={{
              height: `${cueVirtualizer.getTotalSize()}px`,
              position: "relative",
            }}
          >
            {cueVirtualizer.getVirtualItems().map((vItem) => {
              const idx = vItem.index;
              const c = cues[idx];
              if (!c) return null;
              return (
                <div
                  key={vItem.key}
                  data-index={idx}
                  ref={cueVirtualizer.measureElement}
                  style={{
                    position: "absolute",
                    top: 0,
                    left: 0,
                    width: "100%",
                    paddingBottom: "6px",
                    transform: `translateY(${vItem.start}px)`,
                  }}
                >
                  <div
                    className="px-3.5 py-2 rounded-[9px] flex gap-4 items-baseline"
                    style={{
                      background: idx % 2 === 0 ? "var(--ck-surface-container)" : "var(--ck-surface)",
                      border: "1px solid var(--ck-outline-variant)",
                    }}
                  >
                    <span
                      className="font-mono-ck text-[11px] w-[178px] shrink-0"
                      style={{ color: "var(--ck-accent)" }}
                    >
                      {c.timeRange}
                    </span>
                    <span
                      className="text-[13px] whitespace-pre-wrap select-text"
                      style={{ color: "var(--ck-on-surface)" }}
                    >
                      {c.text}
                    </span>
                  </div>
                </div>
              );
            })}
          </div>
        </div>
      )}
    </div>
  );
};

// MARK: - 10. Info Card Stage (Card <-> Source Toggle + Open Link Action + Installed Hint)

export const InfoCardStage: React.FC<{
  path?: string;
  card: StructuredInfoCard;
  sourceLines?: string[];
  truncated?: boolean;
  encodingName?: string;
  compact?: boolean;
}> = ({
  path = "",
  card,
  sourceLines = [],
  truncated = false,
  encodingName = "UTF-8",
  compact = false,
}) => {
  const lang = useWorkbenchStore((s) => s.settings.languageCode);
  const stageSignal = useWorkbenchStore((s) => s.stageSignal);
  const [sourceMode, setSourceMode] = useState(false);
  const lastHandledSignalSeqRef = useRef<number>(stageSignal.seq);

  const hasSource = sourceLines.length > 0;
  const canInspectHex = !hasSource && Boolean(path && !compact && encodingName === "Binary" && isTauriRuntime());
  const safeActionUrl =
    card.actionUrl && /^(https?:|mailto:)/i.test(card.actionUrl.trim())
      ? card.actionUrl.trim()
      : null;

  useEffect(() => {
    lastHandledSignalSeqRef.current = useWorkbenchStore.getState().stageSignal.seq;
    setSourceMode(false);
  }, [path, card]);

  useEffect(() => {
    if (
      stageSignal.seq === 0 ||
      stageSignal.seq === lastHandledSignalSeqRef.current ||
      compact
    ) {
      return;
    }
    lastHandledSignalSeqRef.current = stageSignal.seq;
    if (!hasSource && !canInspectHex) return;
    if (stageSignal.kind === "primary") {
      setSourceMode((v) => !v);
    }
  }, [stageSignal, compact, hasSource, canInspectHex]);

  return (
    <div className="w-full h-full flex flex-col overflow-hidden">
      {!compact && (hasSource || canInspectHex) && (
        <div
          className="px-5 py-2 flex items-center justify-between gap-2 shrink-0"
          style={{
            background: "var(--ck-surface)",
            borderBottom: "1px solid var(--ck-outline-variant)",
          }}
        >
          <span className="font-mono-ck text-[11px]" style={{ color: "var(--ck-on-surface-muted)" }}>
            {card.badge} · {encodingName}
          </span>
          <CompactSegmentedToggle
            value={sourceMode}
            onChange={setSourceMode}
            options={[
              { value: false, label: t("preview.rendered", lang) },
              { value: true, label: hasSource ? t("preview.source", lang) : t("preview.hex.toggle", lang) },
            ]}
          />
        </div>
      )}

      {sourceMode && hasSource ? (
        <div className="flex-1 min-h-0 overflow-hidden">
          <MonospacedCodeLines
            lines={sourceLines}
            extension={extFromPath(path)}
            truncated={truncated}
            encodingName={encodingName}
            lang={lang}
            bottomPadding={!compact}
          />
        </div>
      ) : sourceMode && canInspectHex ? (
        <div className="flex-1 min-h-0 overflow-hidden">
          <VirtualHexInspectorPanel path={path} compact={compact} />
        </div>
      ) : (
        <div className={`flex-1 overflow-auto ${compact ? "p-4" : "p-8 pb-24"} flex items-center justify-center`}>
          <div
            className="w-full max-w-[620px] rounded-[16px] p-6 flex flex-col gap-4"
            style={{
              background: "var(--ck-surface)",
              border: "1px solid var(--ck-outline-variant)",
            }}
          >
            <div className="flex items-start justify-between gap-4">
              <div className="flex items-start gap-4 min-w-0">
                {card.previewImageDataUrl && (
                  <img
                    src={card.previewImageDataUrl}
                    alt={card.title}
                    className="w-[84px] h-[116px] object-cover rounded-[10px] shrink-0 shadow-sm"
                  />
                )}
                <div className="min-w-0">
                  <span
                    className="font-mono-ck text-[11px] font-semibold px-2 py-0.5 rounded-full"
                    style={{
                      background: "var(--ck-accent-container)",
                      color: "var(--ck-on-accent-container)",
                    }}
                  >
                    {card.badge}
                  </span>
                  <h2
                    className="text-[18px] font-bold mt-2 break-words select-text"
                    style={{ color: "var(--ck-on-surface)" }}
                  >
                    {card.title}
                  </h2>
                  {card.subtitle && (
                    <p
                      className="text-[13px] mt-1 break-all"
                      style={{ color: "var(--ck-on-surface-muted)" }}
                    >
                      {localizeBackendText(card.subtitle, lang)}
                    </p>
                  )}
                </div>
              </div>

              {safeActionUrl && (
                <button
                  type="button"
                  onClick={() => void tauriApi.openExternalUrl(safeActionUrl)}
                  className="ck-pressable inline-flex items-center gap-1.5 px-3 py-1.5 rounded-full text-[12px] font-semibold shrink-0 cursor-pointer"
                  style={{ background: "var(--ck-accent)", color: "#FFFFFF" }}
                >
                  <ExternalLink size={12} />
                  <span>{t("common.open_link", lang)}</span>
                </button>
              )}
            </div>

            {card.installedHint && (
              <div
                className="rounded-[10px] px-3.5 py-2.5 flex items-center gap-2 text-[12px] font-medium"
                style={{
                  background: "var(--ck-success-container)",
                  color: "var(--ck-on-success-container)",
                }}
              >
                <CheckCircle2 size={15} className="shrink-0" />
                <span>{tf("win.installer_installed_desc", [card.installedHint], lang)}</span>
              </div>
            )}

            {card.fields.length > 0 && (
              <div className="flex flex-col gap-2">
                {card.fields.map((f, i) => (
                  <div
                    key={i}
                    className="flex items-baseline justify-between gap-4 py-1.5 text-[13px]"
                    style={{ borderBottom: "1px solid var(--ck-outline-variant)" }}
                  >
                    <span className="shrink-0" style={{ color: "var(--ck-on-surface-muted)" }}>
                      {localizeBackendText(f.label, lang)}
                    </span>
                    <span
                      className="font-mono-ck font-medium text-right break-all select-text"
                      style={{ color: "var(--ck-on-surface)" }}
                    >
                      {localizeBackendText(f.value, lang)}
                    </span>
                  </div>
                ))}
              </div>
            )}
          </div>
        </div>
      )}
    </div>
  );
};

// MARK: - 11. Font Specimen Stage (Real Metadata + 4 pt Tiers + FontFace Cleanup + Fallback)

export const FontStage: React.FC<{
  path: string;
  format: string;
  familyName: string;
  styleName?: string | null;
  postScriptName?: string | null;
  glyphCount?: number | null;
  compact?: boolean;
}> = ({
  path,
  format,
  familyName,
  styleName,
  postScriptName,
  glyphCount,
  compact = false,
}) => {
  const lang = useWorkbenchStore((s) => s.settings.languageCode);
  const [loadedFamily, setLoadedFamily] = useState<string | null>(null);
  const [loadFailed, setLoadFailed] = useState(false);

  useEffect(() => {
    let active = true;
    let addedFace: FontFace | null = null;
    setLoadedFamily(null);
    setLoadFailed(false);

    const debounceTimer = window.setTimeout(() => {
      void (async () => {
        if (!active) return;
        const unique = `PeekSortFont_${Date.now()}_${Math.random().toString(36).slice(2, 6)}`;
        const ext = extFromPath(path);

        const loadFromBinaryFallback = async (): Promise<boolean> => {
          try {
            const buf = await tauriApi.readFontPreviewBytes(path);
            if (!active || buf.byteLength === 0) return false;
            const face = new FontFace(unique, buf);
            const loaded = await face.load();
            if (!active) return true;
            document.fonts.add(loaded);
            addedFace = loaded;
            setLoadedFamily(unique);
            return true;
          } catch {
            return false;
          }
        };

        // TrueType Collections (.ttc / .otc) cannot be loaded directly via WebView2 url();
        // unpack the first standalone sub-font in Rust (< 30 ms) and load as ArrayBuffer!
        if (ext === "ttc" || ext === "otc") {
          const ok = await loadFromBinaryFallback();
          if (active && !ok) setLoadFailed(true);
          return;
        }

        try {
          const safeUrl = toAssetUrl(path).replace(/["\\]/g, (c) => encodeURIComponent(c));
          const face = new FontFace(unique, `url("${safeUrl}")`);
          const loaded = await face.load();
          if (!active) return;
          document.fonts.add(loaded);
          addedFace = loaded;
          setLoadedFamily(unique);
        } catch {
          // Fallback to raw binary IPC if asset:// URL fails (e.g. non-ASCII paths or UNC shares)
          const ok = await loadFromBinaryFallback();
          if (active && !ok) setLoadFailed(true);
        }
      })();
    }, compact ? 15 : 20);

    return () => {
      active = false;
      window.clearTimeout(debounceTimer);
      if (addedFace) {
        try {
          document.fonts.delete(addedFace);
        } catch {
          // ignore
        }
      }
    };
  }, [path, compact]);

  const specimens = [
    { label: "36 pt", size: 36, text: t("preview.font.specimen_lg", lang) },
    {
      label: "22 pt",
      size: 22,
      text: t("preview.font.specimen_md", lang),
    },
    {
      label: "16 pt",
      size: 16,
      text: "ABCDEFGHIJKLMNOPQRSTUVWXYZ\nabcdefghijklmnopqrstuvwxyz\n0123456789  !@#$%^&*()_+-=[]{}|;:',.<>?/",
    },
    {
      label: "13 pt",
      size: 13,
      text: t("preview.font.specimen_sm", lang),
    },
  ];

  return (
    <div className={`w-full h-full overflow-auto ${compact ? "p-4" : "p-7 pb-24"} flex justify-center`}>
      <div className="w-full max-w-[780px] flex flex-col gap-5 h-fit">
        {/* Metadata Card */}
        <div
          className="rounded-[14px] p-5 flex flex-col gap-3"
          style={{
            background: "var(--ck-surface)",
            border: "1px solid var(--ck-outline-variant)",
          }}
        >
          <div className="flex items-center gap-2.5">
            <Type size={17} style={{ color: "var(--ck-accent)" }} />
            <h2 className="text-[19px] font-bold" style={{ color: "var(--ck-on-surface)" }}>
              {familyName}
            </h2>
          </div>
          <div className="flex items-center gap-2 flex-wrap">
            <span
              className="font-mono-ck text-[11px] px-2.5 py-1 rounded-[7px]"
              style={{
                background: "var(--ck-surface-container)",
                color: "var(--ck-on-surface)",
                border: "1px solid var(--ck-outline-variant)",
              }}
            >
              {format}
            </span>
            {styleName && (
              <span
                className="font-mono-ck text-[11px] px-2.5 py-1 rounded-[7px]"
                style={{
                  background: "var(--ck-surface-container)",
                  color: "var(--ck-on-surface-variant)",
                  border: "1px solid var(--ck-outline-variant)",
                }}
              >
                {styleName}
              </span>
            )}
            {glyphCount && glyphCount > 0 && (
              <span
                className="font-mono-ck text-[11px] px-2.5 py-1 rounded-[7px]"
                style={{
                  background: "var(--ck-surface-container)",
                  color: "var(--ck-on-surface-variant)",
                  border: "1px solid var(--ck-outline-variant)",
                }}
              >
                {glyphCount.toLocaleString()} glyphs
              </span>
            )}
            {postScriptName && (
              <span
                className="font-mono-ck text-[11px] px-2.5 py-1 rounded-[7px]"
                style={{
                  background: "var(--ck-surface-container)",
                  color: "var(--ck-on-surface-muted)",
                  border: "1px solid var(--ck-outline-variant)",
                }}
              >
                {postScriptName}
              </span>
            )}
          </div>
        </div>

        {loadFailed && (
          <div
            className="rounded-[12px] px-4 py-2.5 flex items-center gap-2 text-[12px] font-medium"
            style={{
              background: "var(--ck-warning-container)",
              color: "var(--ck-on-warning-container)",
            }}
          >
            <AlertTriangle size={14} className="shrink-0" />
            <span>{t("preview.font_fallback", lang)}</span>
          </div>
        )}

        {/* 4 Size Tiers */}
        <div
          className="rounded-[14px] p-6 flex flex-col gap-5"
          style={{
            background: "var(--ck-surface)",
            border: "1px solid var(--ck-outline-variant)",
            fontFamily: loadedFamily ? `"${loadedFamily}", sans-serif` : "inherit",
            opacity: loadFailed ? 0.8 : 1,
          }}
        >
          {specimens.map((sp, i) => (
            <div
              key={sp.label}
              className="flex flex-col gap-1.5 pb-4"
              style={{
                borderBottom:
                  i < specimens.length - 1 ? "1px solid var(--ck-outline-variant)" : undefined,
              }}
            >
              <span
                className="font-mono-ck text-[11px]"
                style={{ fontFamily: "var(--ck-font-mono)", color: "var(--ck-on-surface-muted)" }}
              >
                {sp.label}
              </span>
              <p
                className="whitespace-pre-wrap leading-snug select-text"
                style={{ fontSize: `${sp.size}px`, color: "var(--ck-on-surface)" }}
              >
                {sp.text}
              </p>
            </div>
          ))}
        </div>
      </div>
    </div>
  );
};

// MARK: - 12. 3D Model Stage (re-exported from interactive WebGL Model3DStage)

export { Model3DStage } from "./Model3DStage";

// MARK: - 13. Design Source Stage (PSD / PSB / CLIP / Affinity / Procreate / Sketch / Figma)

export const DesignStage: React.FC<{
  path?: string;
  format: string;
  pixelWidth?: number | null;
  pixelHeight?: number | null;
  embeddedThumbnailDataUrl?: string | null;
  shellThumbnailDataUrl?: string | null;
  compact?: boolean;
}> = ({
  path = "",
  format,
  pixelWidth,
  pixelHeight,
  embeddedThumbnailDataUrl,
  shellThumbnailDataUrl,
  compact = false,
}) => {
  const lang = useWorkbenchStore((s) => s.settings.languageCode);
  const openActiveInDefaultApp = useWorkbenchStore((s) => s.openActiveInDefaultApp);
  const displayThumb = embeddedThumbnailDataUrl ?? shellThumbnailDataUrl;

  return (
    <div
      className={`w-full h-full flex flex-col items-center justify-center ${
        compact ? "p-3" : "p-6 pb-24"
      } gap-4`}
    >
      <div className="flex items-center gap-2">
        <span
          className="font-mono-ck text-[11px] font-semibold px-2.5 py-0.5 rounded-full"
          style={{
            background: "var(--ck-accent-container)",
            color: "var(--ck-on-accent-container)",
          }}
        >
          {format}
        </span>
        {pixelWidth && pixelHeight && (
          <span className="font-mono-ck text-[11px]" style={{ color: "var(--ck-on-surface-muted)" }}>
            {pixelWidth} × {pixelHeight}
          </span>
        )}
      </div>

      {displayThumb ? (
        <img
          src={displayThumb}
          alt={format}
          className="max-w-full max-h-[75%] object-contain rounded-[10px] shadow-md"
          style={{ border: "1px solid var(--ck-outline-variant)" }}
        />
      ) : (
        <div className="flex flex-col items-center gap-3 text-center">
          <div className="text-[13px]" style={{ color: "var(--ck-on-surface-muted)" }}>
            {tf("preview.design_no_preview", [format], lang)}
          </div>
          {!compact && path && (
            <button
              type="button"
              onClick={() => void openActiveInDefaultApp(path)}
              className="ck-pressable inline-flex items-center gap-1.5 px-3.5 py-1.5 rounded-full text-[12px] font-medium cursor-pointer"
              style={{
                background: "var(--ck-accent-container)",
                color: "var(--ck-on-accent-container)",
              }}
            >
              <ExternalLink size={12.5} />
              <span>{t("action.open_default", lang)}</span>
            </button>
          )}
        </div>
      )}
    </div>
  );
};

// MARK: - 14. Cloud Placeholder Stage (On-Demand Download Local Copy + Space Trigger)

export const CloudPlaceholderStage: React.FC<{
  filename: string;
  sizeBytes: number;
  cloudProvider?: string | null;
  compact?: boolean;
}> = ({ filename, sizeBytes, cloudProvider, compact = false }) => {
  const lang = useWorkbenchStore((s) => s.settings.languageCode);
  const stageSignal = useWorkbenchStore((s) => s.stageSignal);
  const downloadActiveCloudFile = useWorkbenchStore((s) => s.downloadActiveCloudFile);
  const lastHandledSignalSeqRef = useRef<number>(stageSignal.seq);

  useEffect(() => {
    lastHandledSignalSeqRef.current = useWorkbenchStore.getState().stageSignal.seq;
  }, [filename, sizeBytes, cloudProvider]);

  useEffect(() => {
    if (
      stageSignal.seq === 0 ||
      stageSignal.seq === lastHandledSignalSeqRef.current ||
      compact
    ) {
      return;
    }
    lastHandledSignalSeqRef.current = stageSignal.seq;
    if (stageSignal.kind === "primary") {
      void downloadActiveCloudFile();
    }
  }, [stageSignal, compact, downloadActiveCloudFile]);

  return (
    <div className={`w-full h-full flex items-center justify-center ${compact ? "p-4" : "p-8 pb-24"}`}>
      <div
        className="w-[440px] rounded-[18px] p-6 flex flex-col items-center text-center gap-3.5"
        style={{
          background: "var(--ck-surface)",
          border: "1px solid var(--ck-outline-variant)",
        }}
      >
        <div
          className="w-12 h-12 rounded-[14px] flex items-center justify-center"
          style={{ background: "var(--ck-accent-container)", color: "var(--ck-accent)" }}
        >
          <Cloud size={24} />
        </div>
        <h3 className="text-[15px] font-semibold break-all" style={{ color: "var(--ck-on-surface)" }}>
          {filename}
        </h3>
        <p className="text-[13px] leading-relaxed" style={{ color: "var(--ck-on-surface-muted)" }}>
          {tf(
            "preview.cloud_only_desc",
            [cloudProvider ?? "Cloud Drive", formatBytes(sizeBytes)],
            lang
          )}
        </p>
        {!compact && (
          <button
            type="button"
            onClick={() => void downloadActiveCloudFile()}
            className="ck-pressable inline-flex items-center gap-2 px-4 py-2 rounded-full text-[12px] font-semibold cursor-pointer mt-1"
            style={{
              background: "var(--ck-accent-container)",
              color: "var(--ck-on-accent-container)",
              border: "1px solid var(--ck-accent-border)",
            }}
          >
            <Download size={13.5} />
            <span>{t("action.download_cloud", lang)}</span>
            <span
              className="font-mono-ck text-[10px] px-1.5 py-0.5 rounded-[4px]"
              style={{
                background: "var(--ck-surface)",
                color: "var(--ck-on-surface-variant)",
                border: "1px solid var(--ck-outline-variant)",
              }}
            >
              Space
            </span>
          </button>
        )}
      </div>
    </div>
  );
};
