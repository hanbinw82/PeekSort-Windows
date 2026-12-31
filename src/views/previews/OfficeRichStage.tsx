import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import {
  AlertCircle,
  ChevronLeft,
  ChevronRight,
  ExternalLink,
  FileText,
  LayoutGrid,
  Loader2,
  Maximize2,
  PanelLeft,
  Presentation,
  StickyNote,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import { renderAsync } from "docx-preview";
import { tauriApi } from "../../services/tauriBridge";
import { useWorkbenchStore } from "../../store/workbenchStore";
import { t, tf } from "../../i18n";
import type { AppLanguage } from "../../types/peeksort";
import { CompactSegmentedToggle, extFromPath } from "./previewHelpers";
import {
  parsePptxBytes,
  revokePptxDeck,
  type PptxDeck,
  type PptxElement,
  type PptxParagraph,
  type PptxSlide,
} from "./pptxParser";

export type OfficeRichKind = "docx" | "pptx";
const MAX_DOCX_SECTIONS = 80;

/**
 * Sanitizes detached DOM nodes produced by `docx-preview` before mounting:
 * - Strips active/embedded elements (`<script>`, `<iframe>`, `<object>`, `<embed>`, `<form>`, `<meta>`, `<link>`, `<base>`).
 * - Strips inline `on*` event attributes and `javascript:` / `vbscript:` URLs.
 * - Blocks remote network URLs in `<img>` / CSS `@import` / `url(http...)` to preserve PeekSort's 100% offline guarantee.
 * - Caps rendered sections at `MAX_DOCX_SECTIONS` to prevent DOM bloat freezing WebView2 on massive 500-page docs.
 */
function sanitizeDocxDom(
  bodyHost: HTMLElement,
  styleHost: HTMLElement
): { totalSections: number; truncatedSections: boolean } {
  const forbiddenSelector = "script, iframe, object, embed, form, meta, link, base";
  for (const el of Array.from(bodyHost.querySelectorAll(forbiddenSelector))) {
    el.remove();
  }
  for (const el of Array.from(styleHost.querySelectorAll(forbiddenSelector))) {
    el.remove();
  }

  for (const styleEl of Array.from(styleHost.querySelectorAll("style"))) {
    const rawCss = styleEl.textContent ?? "";
    if (rawCss) {
      styleEl.textContent = rawCss
        .replace(/@import\s+[^;]+;?/gi, "")
        .replace(/url\(\s*(['"]?)\s*(?:https?:|ftp:|\/\/)[^)]*\1\s*\)/gi, "none");
    }
  }

  for (const el of Array.from(bodyHost.querySelectorAll("*"))) {
    for (const attr of Array.from(el.attributes)) {
      const nameLower = attr.name.toLowerCase();
      const valTrim = attr.value.trim();
      if (nameLower.startsWith("on")) {
        el.removeAttribute(attr.name);
        continue;
      }
      if (
        (nameLower === "href" || nameLower === "src" || nameLower === "xlink:href") &&
        /^(?:javascript:|vbscript:|data:text\/html)/i.test(valTrim)
      ) {
        el.removeAttribute(attr.name);
        continue;
      }
      if (
        (nameLower === "src" || nameLower === "xlink:href") &&
        /^(?:https?:|ftp:|\/\/)/i.test(valTrim)
      ) {
        el.removeAttribute(attr.name);
      }
    }
    const inlineStyle = el.getAttribute("style");
    if (inlineStyle && /url\(\s*['"]?\s*(?:https?:|ftp:|\/\/)/i.test(inlineStyle)) {
      el.setAttribute(
        "style",
        inlineStyle.replace(/url\(\s*(['"]?)\s*(?:https?:|ftp:|\/\/)[^)]*\1\s*\)/gi, "none")
      );
    }
  }

  const sections = Array.from(bodyHost.querySelectorAll("section.ck-docx"));
  const totalSections = sections.length;
  let truncatedSections = false;
  if (totalSections > MAX_DOCX_SECTIONS) {
    truncatedSections = true;
    for (let i = MAX_DOCX_SECTIONS; i < totalSections; i++) {
      sections[i].remove();
    }
  }
  return { totalSections, truncatedSections };
}

export function detectOfficeRichKind(
  path: string,
  formatLabel?: string
): OfficeRichKind | null {
  const ext = extFromPath(path);
  if (ext === "docx") return "docx";
  if (ext === "pptx") return "pptx";
  const label = (formatLabel ?? "").trim().toLowerCase();
  if (label === "docx") return "docx";
  if (label === "pptx") return "pptx";
  return null;
}

function isAbsoluteLocalPath(path: string): boolean {
  if (!path) return false;
  return /^([a-zA-Z]:[\\/]|\\\\|\/)/.test(path);
}

type OfficeViewMode = "rich" | "text" | "thumbnail";
type FallbackReason = "parseError" | "notLocal" | null;

export interface OfficeRichStageProps {
  path: string;
  kind: OfficeRichKind;
  formatLabel: string;
  pageCount?: number | null;
  snippet?: string | null;
  embeddedThumbnailDataUrl?: string | null;
  shellThumbnailDataUrl?: string | null;
  compact?: boolean;
}

// Scoped styling for docx-preview rendered sheets inside PeekSort's Restrained Graphite & Cobalt theme (zero purple)
const DOCX_SCOPED_CSS = `
.ck-docx-host .ck-docx-wrapper {
  background: transparent !important;
  padding: 0 !important;
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 20px;
}
.ck-docx-host .ck-docx-wrapper > section.ck-docx {
  background-color: #ffffff;
  color: #18181b;
  border: 1px solid var(--ck-outline-variant);
  border-radius: 6px;
  box-shadow: 0 4px 18px rgba(0, 0, 0, 0.08), 0 1px 3px rgba(0, 0, 0, 0.04);
  margin-bottom: 0 !important;
  box-sizing: border-box;
  overflow: hidden;
}
.ck-docx-host .ck-docx-wrapper a {
  color: var(--ck-accent);
  text-decoration: underline;
}
.ck-docx-host .ck-docx-wrapper img,
.ck-docx-host .ck-docx-wrapper svg {
  display: inline-block;
  vertical-align: baseline;
  max-width: 100%;
}
.ck-docx-host .ck-docx-wrapper table {
  border-collapse: collapse;
}
`;

// MARK: - PPTX Slide Vector/DOM Renderer

const PptxParagraphList: React.FC<{ paragraphs: PptxParagraph[] }> = ({ paragraphs }) => (
  <>
    {paragraphs.map((p, pi) => (
      <div
        key={pi}
        style={{
          textAlign: p.align,
          paddingLeft: p.level > 0 ? `${p.level * 22}px` : undefined,
          marginTop: p.spaceBeforePx > 0 ? `${p.spaceBeforePx}px` : undefined,
          marginBottom: p.spaceAfterPx > 0 ? `${p.spaceAfterPx}px` : undefined,
          lineHeight: p.lineHeight,
          display: p.bulletChar ? "flex" : "block",
          alignItems: p.bulletChar ? "baseline" : undefined,
          gap: p.bulletChar ? "6px" : undefined,
          wordBreak: "break-word",
        }}
      >
        {p.bulletChar && (
          <span
            style={{
              flexShrink: 0,
              fontSize: `${p.runs[0]?.fontSizePx ?? 16}px`,
              color: p.runs[0]?.color,
            }}
          >
            {p.bulletChar}
          </span>
        )}
        <div style={{ flex: p.bulletChar ? 1 : undefined, minWidth: 0 }}>
          {p.runs.map((run, ri) =>
            run.text === "\n" ? (
              <br key={ri} />
            ) : (
              <span
                key={ri}
                style={{
                  fontSize: `${run.fontSizePx}px`,
                  fontWeight: run.bold ? 700 : 400,
                  fontStyle: run.italic ? "italic" : "normal",
                  textDecoration:
                    [
                      run.underline ? "underline" : "",
                      run.strikethrough ? "line-through" : "",
                    ]
                      .filter(Boolean)
                      .join(" ") || undefined,
                  color: run.color,
                  fontFamily: run.fontFamily
                    ? `${run.fontFamily}, var(--ck-font-sans)`
                    : "var(--ck-font-sans)",
                  whiteSpace: "pre-wrap",
                }}
              >
                {run.text}
              </span>
            )
          )}
        </div>
      </div>
    ))}
  </>
);

function elementTransform(rotationDeg: number, flipH: boolean, flipV: boolean): string | undefined {
  const parts: string[] = [];
  if (Math.abs(rotationDeg) > 0.01) parts.push(`rotate(${rotationDeg}deg)`);
  if (flipH) parts.push("scaleX(-1)");
  if (flipV) parts.push("scaleY(-1)");
  return parts.length > 0 ? parts.join(" ") : undefined;
}

const PptxElementNode: React.FC<{ el: PptxElement }> = ({ el }) => {
  if (el.kind === "image") {
    return (
      <div
        style={{
          position: "absolute",
          left: `${el.x}px`,
          top: `${el.y}px`,
          width: `${el.w}px`,
          height: `${el.h}px`,
          transform: elementTransform(el.rotationDeg, el.flipH, el.flipV),
          overflow: "hidden",
        }}
      >
        <img
          src={el.src}
          alt={el.alt}
          draggable={false}
          style={{
            width: "100%",
            height: "100%",
            objectFit: el.objectFit,
            display: "block",
          }}
        />
      </div>
    );
  }

  if (el.kind === "line") {
    return (
      <svg
        width={Math.max(2, el.w + el.strokeWidthPx)}
        height={Math.max(2, el.h + el.strokeWidthPx)}
        style={{
          position: "absolute",
          left: `${el.x}px`,
          top: `${el.y}px`,
          transform: elementTransform(el.rotationDeg, el.flipH, el.flipV),
          overflow: "visible",
          pointerEvents: "none",
        }}
      >
        <line
          x1={0}
          y1={0}
          x2={el.w}
          y2={el.h}
          stroke={el.strokeColor}
          strokeWidth={el.strokeWidthPx}
        />
      </svg>
    );
  }

  if (el.kind === "table") {
    return (
      <div
        style={{
          position: "absolute",
          left: `${el.x}px`,
          top: `${el.y}px`,
          width: `${el.w}px`,
          minHeight: `${el.h}px`,
          overflow: "hidden",
        }}
      >
        <table
          style={{
            width: "100%",
            height: "100%",
            borderCollapse: "collapse",
            tableLayout: "fixed",
          }}
        >
          {el.colWidthsPx.length > 0 && (
            <colgroup>
              {el.colWidthsPx.map((cw, ci) => (
                <col key={ci} style={{ width: `${cw}px` }} />
              ))}
            </colgroup>
          )}
          <tbody>
            {el.rows.map((row, ri) => (
              <tr key={ri} style={{ height: `${row.heightPx}px` }}>
                {row.cells.map((cell, ci) => {
                  if (cell.hidden) return null;
                  return (
                    <td
                      key={ci}
                      colSpan={cell.colSpan > 1 ? cell.colSpan : undefined}
                      rowSpan={cell.rowSpan > 1 ? cell.rowSpan : undefined}
                      style={{
                        backgroundColor: cell.fillColor,
                        border: `1px solid ${cell.borderColor ?? "rgba(24, 24, 27, 0.16)"}`,
                        padding: "5px 7px",
                        verticalAlign: cell.verticalAlign,
                        overflow: "hidden",
                      }}
                    >
                      <PptxParagraphList paragraphs={cell.paragraphs} />
                    </td>
                  );
                })}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    );
  }

  if (el.kind === "placeholder") {
    return (
      <div
        style={{
          position: "absolute",
          left: `${el.x}px`,
          top: `${el.y}px`,
          width: `${el.w}px`,
          height: `${el.h}px`,
          borderRadius: "8px",
          border: "1.5px dashed rgba(37, 99, 235, 0.42)",
          backgroundColor: "rgba(239, 246, 255, 0.72)",
          color: "#18181b",
          display: "flex",
          flexDirection: "column",
          alignItems: "center",
          justifyContent: "center",
          padding: "12px 16px",
          gap: "6px",
          overflow: "hidden",
          boxSizing: "border-box",
          textAlign: "center",
        }}
      >
        <span
          style={{
            fontSize: "10px",
            fontWeight: 700,
            letterSpacing: "0.06em",
            padding: "2px 8px",
            borderRadius: "9999px",
            backgroundColor: "rgba(37, 99, 235, 0.14)",
            color: "#1d4ed8",
          }}
        >
          {el.badge}
        </span>
        <div
          style={{
            fontSize: "14px",
            fontWeight: 600,
            color: "#18181b",
            maxWidth: "100%",
            overflow: "hidden",
            textOverflow: "ellipsis",
            whiteSpace: "nowrap",
          }}
        >
          {el.title}
        </div>
        {el.items && el.items.length > 0 && (
          <div
            style={{
              fontSize: "12px",
              color: "#52525b",
              display: "flex",
              flexWrap: "wrap",
              justifyContent: "center",
              gap: "4px 8px",
              maxWidth: "100%",
              overflow: "hidden",
            }}
          >
            {el.items.map((item, idx) => (
              <span key={idx}>• {item}</span>
            ))}
          </div>
        )}
      </div>
    );
  }

  // Shape / text box
  const justify =
    el.verticalAlign === "middle"
      ? "center"
      : el.verticalAlign === "bottom"
        ? "flex-end"
        : "flex-start";

  return (
    <div
      style={{
        position: "absolute",
        left: `${el.x}px`,
        top: `${el.y}px`,
        width: `${el.w}px`,
        height: `${el.h}px`,
        transform: elementTransform(el.rotationDeg, el.flipH, el.flipV),
        backgroundColor: el.fillColor,
        backgroundImage: el.fillGradient,
        border: el.strokeColor
          ? `${el.strokeWidthPx}px solid ${el.strokeColor}`
          : undefined,
        borderRadius: el.borderRadius,
        display: "flex",
        flexDirection: "column",
        justifyContent: justify,
        padding: `${el.insets.t}px ${el.insets.r}px ${el.insets.b}px ${el.insets.l}px`,
        overflow: "visible",
        boxSizing: "border-box",
      }}
    >
      <PptxParagraphList paragraphs={el.paragraphs} />
    </div>
  );
};

const PptxSlideCanvas: React.FC<{
  slide: PptxSlide;
  deck: PptxDeck;
  scale: number;
  rounded?: number;
  interactive?: boolean;
}> = React.memo(({ slide, deck, scale, rounded = 8, interactive = true }) => {
  const scaledW = Math.max(1, Math.round(deck.slideWidthPx * scale));
  const scaledH = Math.max(1, Math.round(deck.slideHeightPx * scale));

  return (
    <div
      style={{
        width: `${scaledW}px`,
        height: `${scaledH}px`,
        position: "relative",
        overflow: "hidden",
        borderRadius: `${rounded}px`,
        border: "1px solid var(--ck-outline-variant)",
        boxShadow: interactive
          ? "0 6px 22px rgba(0, 0, 0, 0.1), 0 1px 4px rgba(0, 0, 0, 0.05)"
          : "0 1px 4px rgba(0, 0, 0, 0.08)",
        backgroundColor: "#ffffff",
        flexShrink: 0,
        userSelect: interactive ? "text" : "none",
      }}
    >
      <div
        style={{
          width: `${deck.slideWidthPx}px`,
          height: `${deck.slideHeightPx}px`,
          transform: `scale(${scale})`,
          transformOrigin: "top left",
          position: "relative",
          overflow: "hidden",
          backgroundColor: slide.backgroundColor,
          backgroundImage: slide.backgroundImageUrl
            ? `url("${slide.backgroundImageUrl}")`
            : slide.backgroundGradient,
          backgroundSize: "cover",
          backgroundPosition: "center",
          pointerEvents: interactive ? "auto" : "none",
        }}
      >
        {slide.elements.map((el) => (
          <PptxElementNode key={el.id} el={el} />
        ))}
      </div>
    </div>
  );
});

const LazyOverviewSlideCard: React.FC<{
  slide: PptxSlide;
  deck: PptxDeck;
  scale: number;
  active: boolean;
  totalSlides: number;
  onSelect: () => void;
}> = React.memo(({ slide, deck, scale, active, totalSlides, onSelect }) => {
  const cardRef = useRef<HTMLButtonElement | null>(null);
  const [inView, setInView] = useState(slide.index <= 12);

  useEffect(() => {
    const el = cardRef.current;
    if (!el || typeof IntersectionObserver === "undefined") {
      setInView(true);
      return;
    }
    const obs = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          setInView(entry.isIntersecting);
        }
      },
      { rootMargin: "320px 0px" }
    );
    obs.observe(el);
    return () => obs.disconnect();
  }, []);

  const scaledW = Math.max(1, Math.round(deck.slideWidthPx * scale));
  const scaledH = Math.max(1, Math.round(deck.slideHeightPx * scale));

  return (
    <button
      ref={cardRef}
      type="button"
      onClick={(e) => {
        e.currentTarget.blur();
        onSelect();
      }}
      className="flex flex-col items-center gap-2 p-2.5 rounded-[12px] cursor-pointer transition-colors"
      style={{
        background: active ? "var(--ck-accent-container)" : "var(--ck-surface)",
        border: active ? "1.5px solid var(--ck-accent)" : "1px solid var(--ck-outline-variant)",
      }}
    >
      {inView ? (
        <PptxSlideCanvas
          slide={slide}
          deck={deck}
          scale={scale}
          rounded={6}
          interactive={false}
        />
      ) : (
        <div
          style={{
            width: `${scaledW}px`,
            height: `${scaledH}px`,
            borderRadius: "6px",
            border: "1px solid var(--ck-outline-variant)",
            backgroundColor: slide.backgroundColor || "#ffffff",
            flexShrink: 0,
          }}
        />
      )}
      <span
        className="font-mono-ck text-[11px] font-medium"
        style={{
          color: active ? "var(--ck-on-accent-container)" : "var(--ck-on-surface-variant)",
        }}
      >
        {slide.index} / {totalSlides}
      </span>
    </button>
  );
});

// MARK: - Main OfficeRichStage Component

export const OfficeRichStage: React.FC<OfficeRichStageProps> = ({
  path,
  kind,
  formatLabel,
  pageCount,
  snippet,
  embeddedThumbnailDataUrl,
  shellThumbnailDataUrl,
  compact = false,
}) => {
  const lang = useWorkbenchStore((s) => s.settings.languageCode);
  const storeStageZoom = useWorkbenchStore((s) => s.stageZoom);
  const setStoreStageZoom = useWorkbenchStore((s) => s.setStageZoom);
  const stageSignal = useWorkbenchStore((s) => s.stageSignal);
  const openActiveInDefaultApp = useWorkbenchStore((s) => s.openActiveInDefaultApp);

  const [localZoom, setLocalZoom] = useState(1);
  const stageZoom = compact ? localZoom : storeStageZoom;
  const setStageZoom = compact ? setLocalZoom : setStoreStageZoom;

  const displayThumb = embeddedThumbnailDataUrl ?? shellThumbnailDataUrl ?? null;

  const [viewMode, setViewMode] = useState<OfficeViewMode>("rich");
  const [loading, setLoading] = useState<boolean>(true);
  const [fallbackReason, setFallbackReason] = useState<FallbackReason>(null);

  // DOCX state & refs
  const docxViewportRef = useRef<HTMLDivElement | null>(null);
  const docxHostRef = useRef<HTMLDivElement | null>(null);
  const docxStyleRef = useRef<HTMLDivElement | null>(null);
  const [docxNaturalSize, setDocxNaturalSize] = useState<{ w: number; h: number }>({ w: 0, h: 0 });
  const [docxViewportWidth, setDocxViewportWidth] = useState<number>(840);
  const [docxPageCount, setDocxPageCount] = useState<number | null>(null);
  const [docxTruncated, setDocxTruncated] = useState<boolean>(false);

  // PPTX state & refs
  const deckRef = useRef<PptxDeck | null>(null);
  const pptxThumbStripRef = useRef<HTMLDivElement | null>(null);
  const cancelSlideJumpOnBlurRef = useRef<boolean>(false);
  const [deck, setDeck] = useState<PptxDeck | null>(null);
  const [slideIdx, setSlideIdx] = useState<number>(0);
  const [slideInput, setSlideInput] = useState<string>("1");
  const [showThumbStrip, setShowThumbStrip] = useState<boolean>(false);
  const [overviewMode, setOverviewMode] = useState<boolean>(false);
  const [showNotes, setShowNotes] = useState<boolean>(true);
  const pptxViewportRef = useRef<HTMLDivElement | null>(null);
  const [pptxViewportSize, setPptxViewportSize] = useState<{ w: number; h: number }>({
    w: 840,
    h: 520,
  });
  const lastHandledSignalSeqRef = useRef<number>(stageSignal.seq);

  // Reset UI state cleanly when switching files
  useEffect(() => {
    lastHandledSignalSeqRef.current = useWorkbenchStore.getState().stageSignal.seq;
    setViewMode("rich");
    setFallbackReason(null);
    setLocalZoom(1);
    setSlideIdx(0);
    setSlideInput("1");
    setOverviewMode(false);
    setDocxPageCount(null);
    setDocxTruncated(false);
    setDocxNaturalSize({ w: 0, h: 0 });
  }, [path, kind]);

  useEffect(() => {
    setSlideInput(String(slideIdx + 1));
  }, [slideIdx]);

  // Measure DOCX viewport & rendered paper dimensions for crisp zoom without clipping
  useEffect(() => {
    if (kind !== "docx") return;
    const vp = docxViewportRef.current;
    const host = docxHostRef.current;
    const obs = new ResizeObserver(() => {
      if (vp) {
        setDocxViewportWidth(Math.max(240, vp.clientWidth - (compact ? 24 : 48)));
      }
      if (host) {
        const w = host.scrollWidth;
        const h = host.scrollHeight;
        if (w > 0 && h > 0) {
          setDocxNaturalSize((prev) =>
            prev.w === w && prev.h === h ? prev : { w, h }
          );
        }
      }
    });
    if (vp) obs.observe(vp);
    if (host) obs.observe(host);
    return () => obs.disconnect();
  }, [kind, compact, loading, viewMode]);

  // Measure PPTX viewport for accurate aspect-ratio fitting
  useEffect(() => {
    if (kind !== "pptx") return;
    const vp = pptxViewportRef.current;
    if (!vp) return;
    const update = () => {
      setPptxViewportSize({
        w: Math.max(220, vp.clientWidth - (compact ? 24 : 56)),
        h: Math.max(160, vp.clientHeight - (compact ? 56 : 120)),
      });
    };
    update();
    const obs = new ResizeObserver(update);
    obs.observe(vp);
    return () => obs.disconnect();
  }, [kind, compact, showThumbStrip, overviewMode, viewMode, deck]);

  // Load & render DOCX or parse PPTX (debounced on rapid J/K + strict cancellation + ObjectURL revocation)
  useEffect(() => {
    let cancelled = false;
    let layoutRafId: number | null = null;
    const abortCtrl = new AbortController();

    // Release previous PPTX deck ObjectURLs immediately on path/kind change
    if (deckRef.current) {
      revokePptxDeck(deckRef.current);
      deckRef.current = null;
    }
    setDeck(null);

    if (docxHostRef.current) docxHostRef.current.replaceChildren();
    if (docxStyleRef.current) docxStyleRef.current.replaceChildren();

    if (!isAbsoluteLocalPath(path)) {
      setLoading(false);
      setFallbackReason("notLocal");
      return () => {
        cancelled = true;
        abortCtrl.abort();
      };
    }

    setLoading(true);
    setFallbackReason(null);

    const debounceTimer = window.setTimeout(() => {
      void (async () => {
        try {
          // Raw-binary IPC with Rust-side on-the-fly ZIP media optimizer for > 24 MB files (zero size limit!)
          const arrayBuf = await tauriApi.prepareOfficePreviewBytes(path, kind);
          if (cancelled) return;

          if (arrayBuf.byteLength === 0) {
            setFallbackReason("parseError");
            setLoading(false);
            return;
          }

          const uint8 = new Uint8Array(arrayBuf);

          if (kind === "docx") {
            // Render into detached DOM nodes first so rapid J/K switching can NEVER interleave stale renders
            const tempBody = document.createElement("div");
            const tempStyle = document.createElement("div");

            await renderAsync(arrayBuf, tempBody, tempStyle, {
              className: "ck-docx",
              inWrapper: true,
              ignoreWidth: false,
              ignoreHeight: false,
              ignoreFonts: false,
              breakPages: true,
              ignoreLastRenderedPageBreak: false,
              renderHeaders: true,
              renderFooters: true,
              renderFootnotes: true,
              renderEndnotes: true,
              trimXmlDeclaration: true,
              useBase64URL: true,
              experimental: false,
              debug: false,
            });

            if (cancelled) {
              tempBody.replaceChildren();
              tempStyle.replaceChildren();
              return;
            }

            const { totalSections, truncatedSections } = sanitizeDocxDom(tempBody, tempStyle);

            const bodyHost = docxHostRef.current;
            const styleHost = docxStyleRef.current;
            if (!bodyHost || !styleHost) return;

            styleHost.replaceChildren(...Array.from(tempStyle.childNodes));
            bodyHost.replaceChildren(...Array.from(tempBody.childNodes));

            if (totalSections > 0) {
              setDocxPageCount(totalSections);
            }
            setDocxTruncated(truncatedSections);

            // Capture natural paper size on next frame after layout settles
            layoutRafId = requestAnimationFrame(() => {
              layoutRafId = null;
              if (cancelled || !docxHostRef.current) return;
              const w = docxHostRef.current.scrollWidth;
              const h = docxHostRef.current.scrollHeight;
              if (w > 0 && h > 0) setDocxNaturalSize({ w, h });
            });

            setLoading(false);
          } else {
            let emittedInitial = false;
            const parsed = await parsePptxBytes(uint8, abortCtrl.signal, (partial) => {
              if (cancelled) return;
              deckRef.current = partial;
              setDeck(partial);
              if (!emittedInitial) {
                emittedInitial = true;
                setSlideIdx(0);
                setLoading(false);
              }
            });
            if (cancelled) {
              revokePptxDeck(parsed);
              return;
            }
            deckRef.current = parsed;
            setDeck(parsed);
            if (!emittedInitial) {
              setSlideIdx(0);
              setLoading(false);
            }
          }
        } catch (err) {
          if (cancelled || (err instanceof DOMException && err.name === "AbortError")) {
            return;
          }
          setFallbackReason("parseError");
          setLoading(false);
        }
      })();
    }, compact ? 20 : 30);

    return () => {
      cancelled = true;
      window.clearTimeout(debounceTimer);
      if (layoutRafId !== null) {
        cancelAnimationFrame(layoutRafId);
        layoutRafId = null;
      }
      abortCtrl.abort();
      if (deckRef.current) {
        revokePptxDeck(deckRef.current);
        deckRef.current = null;
      }
      if (docxHostRef.current) docxHostRef.current.replaceChildren();
      if (docxStyleRef.current) docxStyleRef.current.replaceChildren();
    };
  }, [path, kind, compact]);

  const totalSlides = deck?.slides.length ?? 0;

  const pptxThumbEstimateHeight = useMemo(() => {
    if (!deck) return 104;
    const thumbScale = 122 / Math.max(1, deck.slideWidthPx);
    return Math.max(64, Math.round(deck.slideHeightPx * thumbScale) + 38);
  }, [deck]);

  const pptxThumbVirtualizer = useVirtualizer({
    count:
      kind === "pptx" && !compact && !overviewMode && showThumbStrip && deck && totalSlides > 1
        ? totalSlides
        : 0,
    getScrollElement: () => pptxThumbStripRef.current,
    estimateSize: () => pptxThumbEstimateHeight,
    overscan: 4,
  });

  useEffect(() => {
    if (
      kind === "pptx" &&
      !compact &&
      !overviewMode &&
      showThumbStrip &&
      deck &&
      totalSlides > 1
    ) {
      pptxThumbVirtualizer.scrollToIndex(slideIdx, { align: "auto" });
    }
  }, [kind, compact, overviewMode, showThumbStrip, deck, totalSlides, slideIdx, pptxThumbVirtualizer]);

  const goToSlide = useCallback(
    (targetIdx: number) => {
      if (totalSlides <= 0) return;
      const clamped = Math.max(0, Math.min(totalSlides - 1, targetIdx));
      setSlideIdx(clamped);
    },
    [totalSlides]
  );

  // Stage keyboard signal support (←/→, Shift+←/→, Space) — never fires in compact mode
  useEffect(() => {
    if (
      stageSignal.seq === 0 ||
      stageSignal.seq === lastHandledSignalSeqRef.current ||
      compact
    ) {
      return;
    }
    lastHandledSignalSeqRef.current = stageSignal.seq;

    if (kind === "pptx" && viewMode === "rich" && !fallbackReason && totalSlides > 0) {
      if (stageSignal.kind === "next") goToSlide(slideIdx + 1);
      else if (stageSignal.kind === "prev") goToSlide(slideIdx - 1);
      else if (stageSignal.kind === "nextFast") goToSlide(slideIdx + 5);
      else if (stageSignal.kind === "prevFast") goToSlide(slideIdx - 5);
      else if (stageSignal.kind === "primary") {
        setOverviewMode((v) => !v);
      }
      return;
    }

    if (kind === "docx" && viewMode === "rich" && !fallbackReason) {
      const vp = docxViewportRef.current;
      if (vp) {
        const step = Math.max(240, vp.clientHeight * 0.82);
        if (stageSignal.kind === "next") vp.scrollBy({ top: step, behavior: "smooth" });
        else if (stageSignal.kind === "prev") vp.scrollBy({ top: -step, behavior: "smooth" });
        else if (stageSignal.kind === "nextFast") vp.scrollBy({ top: step * 3, behavior: "smooth" });
        else if (stageSignal.kind === "prevFast") vp.scrollBy({ top: -step * 3, behavior: "smooth" });
      }
      if (stageSignal.kind === "primary" && snippet) {
        setViewMode("text");
      }
      return;
    }

    if (stageSignal.kind === "primary") {
      if (!fallbackReason) {
        setViewMode("rich");
      } else if (snippet && displayThumb) {
        setViewMode((m) => (m === "text" ? "thumbnail" : "text"));
      }
    }
  }, [stageSignal, compact, kind, viewMode, fallbackReason, totalSlides, slideIdx, goToSlide, snippet, displayThumb]);

  const commitSlideJump = () => {
    const parsed = Number.parseInt(slideInput, 10);
    if (Number.isFinite(parsed) && parsed >= 1 && parsed <= totalSlides) {
      goToSlide(parsed - 1);
    } else {
      setSlideInput(String(slideIdx + 1));
    }
  };

  // Intercept anchor clicks inside docx-preview so WebView never navigates away from PeekSort
  const handleDocxClick = useCallback((e: React.MouseEvent<HTMLDivElement>) => {
    const anchor = (e.target as HTMLElement | null)?.closest("a");
    if (!anchor) return;
    const href = anchor.getAttribute("href") ?? "";
    e.preventDefault();
    if (/^(https?:|mailto:)/i.test(href)) {
      void tauriApi.openExternalUrl(href);
    }
  }, []);

  const viewOptions = useMemo(() => {
    const opts: Array<{ value: OfficeViewMode; label: string }> = [
      { value: "rich", label: t("preview.rich_layout", lang) },
    ];
    if (snippet) {
      opts.push({ value: "text", label: t("preview.reading_mode", lang) });
    }
    if (displayThumb) {
      opts.push({ value: "thumbnail", label: t("preview.thumbnail", lang) });
    }
    return opts;
  }, [snippet, displayThumb, lang]);

  // Compute DOCX zoom scale (auto-fit narrow panes at 100%, then scale by stageZoom)
  const docxFitScale =
    docxNaturalSize.w > 0 && docxViewportWidth > 0 && docxNaturalSize.w > docxViewportWidth
      ? docxViewportWidth / docxNaturalSize.w
      : 1;
  const docxScale = docxFitScale * stageZoom;

  // Compute PPTX active slide scale
  const activeSlide = deck?.slides[slideIdx] ?? null;
  const pptxFitScale = useMemo(() => {
    if (!deck) return 1;
    const sx = pptxViewportSize.w / deck.slideWidthPx;
    const sy = pptxViewportSize.h / deck.slideHeightPx;
    return Math.max(0.15, Math.min(sx, sy, 1.35));
  }, [deck, pptxViewportSize]);
  const pptxScale = pptxFitScale * stageZoom;

  const badgeCountText = useMemo(() => {
    if (kind === "pptx") {
      const count = deck?.totalSlideCount ?? pageCount ?? 0;
      return count > 0
        ? tf("preview.slides_count", [count], lang)
        : null;
    }
    const count = docxPageCount ?? pageCount ?? 0;
    return count > 0 ? tf("preview.pages_count", [count], lang) : null;
  }, [kind, deck, pageCount, docxPageCount, lang]);

  const showZoomControls = viewMode === "rich" && !fallbackReason && !overviewMode;
  const effectiveDisplayMode: OfficeViewMode =
    viewMode === "rich" && fallbackReason && (snippet || displayThumb)
      ? fallbackReason === "notLocal"
        ? displayThumb
          ? "thumbnail"
          : "text"
        : snippet
          ? "text"
          : "thumbnail"
      : viewMode;

  return (
    <div className="w-full h-full flex flex-col overflow-hidden relative">
      {/* Top Toolbar */}
      {!compact && (
        <div
          className="px-4 py-2 flex items-center justify-between gap-2 shrink-0 flex-wrap"
          style={{
            background: "var(--ck-surface)",
            borderBottom: "1px solid var(--ck-outline-variant)",
          }}
        >
          <div className="flex items-center gap-2">
            {kind === "pptx" && viewMode === "rich" && !fallbackReason && totalSlides > 1 && (
              <button
                type="button"
                onClick={(e) => {
                  e.currentTarget.blur();
                  setOverviewMode(false);
                  setShowThumbStrip((v) => !v);
                }}
                className="w-7 h-7 rounded-[7px] flex items-center justify-center cursor-pointer transition-colors"
                style={{
                  background:
                    showThumbStrip && !overviewMode
                      ? "var(--ck-accent-container)"
                      : "var(--ck-surface-container)",
                  color:
                    showThumbStrip && !overviewMode
                      ? "var(--ck-accent)"
                      : "var(--ck-on-surface-variant)",
                  border: "1px solid var(--ck-outline-variant)",
                }}
                title={t("preview.thumbnail", lang)}
              >
                <PanelLeft size={13.5} />
              </button>
            )}

            {kind === "pptx" ? (
              <Presentation size={14} style={{ color: "var(--ck-accent)" }} />
            ) : (
              <FileText size={14} style={{ color: "var(--ck-accent)" }} />
            )}

            <span
              className="font-mono-ck text-[11px] font-semibold px-2.5 py-0.5 rounded-full"
              style={{
                background: "var(--ck-primary-container)",
                color: "var(--ck-on-primary-container)",
              }}
            >
              {formatLabel}
              {badgeCountText ? ` · ${badgeCountText}` : ""}
            </span>

            {viewOptions.length > 1 && (
              <CompactSegmentedToggle
                value={viewMode}
                onChange={setViewMode}
                options={viewOptions}
              />
            )}
          </div>

          <div className="flex items-center gap-2">
            {/* PPTX Overview Grid Toggle & Slide Stepper */}
            {kind === "pptx" && viewMode === "rich" && !fallbackReason && totalSlides > 0 && (
              <>
                {totalSlides > 1 && (
                  <button
                    type="button"
                    onClick={(e) => {
                      e.currentTarget.blur();
                      setOverviewMode((v) => !v);
                    }}
                    className="inline-flex items-center gap-1 px-2.5 h-7 rounded-[7px] text-[12px] font-medium cursor-pointer transition-colors"
                    style={{
                      background: overviewMode
                        ? "var(--ck-accent-container)"
                        : "var(--ck-surface-container)",
                      color: overviewMode
                        ? "var(--ck-on-accent-container)"
                        : "var(--ck-on-surface-variant)",
                      border: overviewMode
                        ? "1px solid var(--ck-accent-border)"
                        : "1px solid var(--ck-outline-variant)",
                    }}
                    title={t("preview.slide_overview", lang)}
                  >
                    {overviewMode ? <Maximize2 size={12.5} /> : <LayoutGrid size={12.5} />}
                    <span>
                      {overviewMode
                        ? t("preview.slide_single", lang)
                        : t("preview.slide_overview", lang)}
                    </span>
                  </button>
                )}

                {!overviewMode && (
                  <div
                    className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded-[8px]"
                    style={{
                      background: "var(--ck-surface-container)",
                      border: "1px solid var(--ck-outline-variant)",
                    }}
                  >
                    <button
                      type="button"
                      disabled={slideIdx <= 0}
                      onClick={(e) => {
                        e.currentTarget.blur();
                        goToSlide(slideIdx - 1);
                      }}
                      className="w-6 h-6 rounded-[6px] flex items-center justify-center hover:bg-[var(--ck-hover-fill)] disabled:opacity-35 cursor-pointer"
                    >
                      <ChevronLeft size={14} />
                    </button>
                    <input
                      type="text"
                      inputMode="numeric"
                      value={slideInput}
                      onChange={(e) => setSlideInput(e.target.value.replace(/[^0-9]/g, ""))}
                      onBlur={() => {
                        if (cancelSlideJumpOnBlurRef.current) {
                          cancelSlideJumpOnBlurRef.current = false;
                          setSlideInput(String(slideIdx + 1));
                          return;
                        }
                        commitSlideJump();
                      }}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") {
                          e.preventDefault();
                          e.stopPropagation();
                          e.currentTarget.blur();
                        } else if (e.key === "Escape") {
                          e.preventDefault();
                          e.stopPropagation();
                          cancelSlideJumpOnBlurRef.current = true;
                          setSlideInput(String(slideIdx + 1));
                          e.currentTarget.blur();
                        }
                      }}
                      className="w-9 text-center font-mono-ck text-[12px] bg-transparent outline-none rounded px-1"
                      style={{ color: "var(--ck-on-surface)" }}
                    />
                    <span
                      className="font-mono-ck text-[12px] pr-1"
                      style={{ color: "var(--ck-on-surface-muted)" }}
                    >
                      / {totalSlides}
                    </span>
                    <button
                      type="button"
                      disabled={slideIdx >= totalSlides - 1}
                      onClick={(e) => {
                        e.currentTarget.blur();
                        goToSlide(slideIdx + 1);
                      }}
                      className="w-6 h-6 rounded-[6px] flex items-center justify-center hover:bg-[var(--ck-hover-fill)] disabled:opacity-35 cursor-pointer"
                    >
                      <ChevronRight size={14} />
                    </button>
                  </div>
                )}
              </>
            )}

            {/* Shared Stage Zoom Controls (consistent with PDF stage) */}
            {showZoomControls && (
              <div
                className="inline-flex items-center gap-0.5 p-0.5 rounded-[8px]"
                style={{
                  background: "var(--ck-surface-container)",
                  border: "1px solid var(--ck-outline-variant)",
                }}
              >
                <button
                  type="button"
                  onClick={(e) => {
                    e.currentTarget.blur();
                    setStageZoom(Math.max(0.4, stageZoom - 0.2));
                  }}
                  disabled={stageZoom <= 0.4}
                  className="w-6 h-6 rounded-[6px] flex items-center justify-center hover:bg-[var(--ck-hover-fill)] disabled:opacity-35 cursor-pointer"
                >
                  <ZoomOut size={13} />
                </button>
                <button
                  type="button"
                  onClick={(e) => {
                    e.currentTarget.blur();
                    setStageZoom(1);
                  }}
                  className="px-1.5 font-mono-ck text-[11px] cursor-pointer"
                  style={{ color: "var(--ck-on-surface-variant)" }}
                >
                  {Math.round(stageZoom * 100)}%
                </button>
                <button
                  type="button"
                  onClick={(e) => {
                    e.currentTarget.blur();
                    setStageZoom(Math.min(3.5, stageZoom + 0.2));
                  }}
                  disabled={stageZoom >= 3.5}
                  className="w-6 h-6 rounded-[6px] flex items-center justify-center hover:bg-[var(--ck-hover-fill)] disabled:opacity-35 cursor-pointer"
                >
                  <ZoomIn size={13} />
                </button>
              </div>
            )}
          </div>
        </div>
      )}

      {/* Fallback Notice Banner (parse failure) */}
      {!compact && fallbackReason && fallbackReason !== "notLocal" && (
        <div
          className="px-4 py-2 flex items-center justify-between gap-3 shrink-0 text-[12px]"
          style={{
            background: "var(--ck-warning-container)",
            color: "var(--ck-on-warning-container)",
            borderBottom: "1px solid var(--ck-outline-variant)",
          }}
        >
          <div className="flex items-center gap-2 min-w-0">
            <AlertCircle size={14} className="shrink-0" />
            <span className="truncate">
              {tf("preview.office_parse_fallback", [formatLabel], lang)}
            </span>
          </div>
          {path && isAbsoluteLocalPath(path) && (
            <button
              type="button"
              onClick={() => void openActiveInDefaultApp(path)}
              className="ck-pressable inline-flex items-center gap-1 px-2.5 py-1 rounded-full text-[11px] font-medium shrink-0 cursor-pointer"
              style={{
                background: "var(--ck-surface)",
                color: "var(--ck-on-surface)",
                border: "1px solid var(--ck-outline-variant)",
              }}
            >
              <ExternalLink size={11.5} />
              <span>{t("action.open_default", lang)}</span>
            </button>
          )}
        </div>
      )}

      {/* Main Content Stage */}
      <div className="flex-1 flex min-h-0 overflow-hidden relative">
        {/* DOCX Scoped CSS + Persistent Rendered Container (kept mounted while on same path to avoid re-parsing) */}
        {kind === "docx" && (
          <>
            <style>{DOCX_SCOPED_CSS}</style>
            <div ref={docxStyleRef} style={{ display: "none" }} />
            <div
              ref={docxViewportRef}
              className={`flex-1 overflow-auto ${compact ? "p-3" : "p-6 pb-24"}`}
              style={{
                background: "var(--ck-surface-container)",
                display:
                  effectiveDisplayMode === "rich" && !fallbackReason ? "block" : "none",
              }}
            >
              <div className="w-fit min-w-full flex flex-col items-center">
                {loading && (
                  <div className="flex flex-col items-center justify-center gap-2.5 py-16">
                    <Loader2
                      size={20}
                      className="animate-spin"
                      style={{ color: "var(--ck-accent)" }}
                    />
                    <span
                      className="text-[12px]"
                      style={{ color: "var(--ck-on-surface-muted)" }}
                    >
                      {tf("preview.office_rendering", [formatLabel], lang)}
                    </span>
                  </div>
                )}

                <div
                  className="mx-auto"
                  style={{
                    width:
                      docxNaturalSize.w > 0
                        ? `${Math.ceil(docxNaturalSize.w * docxScale)}px`
                        : "auto",
                    height:
                      docxNaturalSize.h > 0
                        ? `${Math.ceil(docxNaturalSize.h * docxScale)}px`
                        : "auto",
                    position: "relative",
                    flexShrink: 0,
                    opacity: loading ? 0 : 1,
                    transition: "opacity 140ms ease",
                  }}
                >
                  <div
                    ref={docxHostRef}
                    onClick={handleDocxClick}
                    className="ck-docx-host"
                    style={{
                      transform:
                        Math.abs(docxScale - 1) > 0.005
                          ? `scale(${docxScale})`
                          : undefined,
                      transformOrigin: "top left",
                      position: docxNaturalSize.w > 0 ? "absolute" : "relative",
                      top: 0,
                      left: 0,
                    }}
                  />
                </div>
                {!loading && docxTruncated && (
                  <div
                    className="mt-5 px-3.5 py-2 rounded-[9px] font-mono-ck text-[12px]"
                    style={{
                      background: "var(--ck-surface)",
                      color: "var(--ck-on-surface-muted)",
                      border: "1px solid var(--ck-outline-variant)",
                    }}
                  >
                    {t("preview.truncated", lang)} · {MAX_DOCX_SECTIONS} / {docxPageCount ?? MAX_DOCX_SECTIONS}
                  </div>
                )}
              </div>
            </div>
          </>
        )}

        {/* PPTX Rich Slide Deck Stage */}
        {kind === "pptx" && effectiveDisplayMode === "rich" && !fallbackReason && (
          <div className="flex-1 flex min-h-0 overflow-hidden">
            {/* Optional Left Slide Thumbnail Strip (virtualized for 100+ slide decks) */}
            {!compact && !overviewMode && showThumbStrip && deck && totalSlides > 1 && (
              <div
                ref={pptxThumbStripRef}
                className="w-[156px] shrink-0 overflow-y-auto p-2.5 pb-24"
                style={{
                  background: "var(--ck-surface)",
                  borderRight: "1px solid var(--ck-outline-variant)",
                }}
              >
                <div
                  style={{
                    height: `${pptxThumbVirtualizer.getTotalSize()}px`,
                    width: "100%",
                    position: "relative",
                  }}
                >
                  {pptxThumbVirtualizer.getVirtualItems().map((vItem) => {
                    const idx = vItem.index;
                    const sl = deck.slides[idx];
                    if (!sl) return null;
                    const active = idx === slideIdx;
                    const thumbScale = 122 / deck.slideWidthPx;
                    return (
                      <div
                        key={vItem.key}
                        style={{
                          position: "absolute",
                          top: 0,
                          left: 0,
                          width: "100%",
                          paddingBottom: "8px",
                          transform: `translateY(${vItem.start}px)`,
                        }}
                      >
                        <button
                          type="button"
                          onClick={(e) => {
                            e.currentTarget.blur();
                            goToSlide(idx);
                          }}
                          className="flex flex-col items-center gap-1 p-1.5 rounded-[8px] cursor-pointer transition-colors w-full"
                          style={{
                            background: active ? "var(--ck-accent-container)" : "transparent",
                            border: active
                              ? "1.5px solid var(--ck-accent)"
                              : "1px solid transparent",
                          }}
                        >
                          <PptxSlideCanvas
                            slide={sl}
                            deck={deck}
                            scale={thumbScale}
                            rounded={4}
                            interactive={false}
                          />
                          <span
                            className="font-mono-ck text-[10px]"
                            style={{
                              color: active
                                ? "var(--ck-on-accent-container)"
                                : "var(--ck-on-surface-muted)",
                            }}
                          >
                            {sl.index}
                          </span>
                        </button>
                      </div>
                    );
                  })}
                </div>
              </div>
            )}

            {/* Main Slide Viewport or Overview Grid */}
            <div
              ref={pptxViewportRef}
              className={`flex-1 overflow-auto ${compact ? "p-3" : "p-6 pb-24"}`}
              style={{ background: "var(--ck-surface-container)" }}
            >
              <div className="w-fit min-w-full min-h-full flex flex-col items-center justify-center">
              {loading ? (
                <div className="flex flex-col items-center justify-center gap-2.5 py-16">
                  <Loader2
                    size={20}
                    className="animate-spin"
                    style={{ color: "var(--ck-accent)" }}
                  />
                  <span
                    className="text-[12px]"
                    style={{ color: "var(--ck-on-surface-muted)" }}
                  >
                    {tf("preview.office_rendering", [formatLabel], lang)}
                  </span>
                </div>
              ) : deck && overviewMode && !compact ? (
                <div className="w-full max-w-[1080px] grid grid-cols-2 lg:grid-cols-3 gap-4">
                  {deck.slides.map((sl, idx) => {
                    const cardSlideScale = Math.min(280 / deck.slideWidthPx, 0.34);
                    return (
                      <LazyOverviewSlideCard
                        key={sl.index}
                        slide={sl}
                        deck={deck}
                        scale={cardSlideScale}
                        active={idx === slideIdx}
                        totalSlides={totalSlides}
                        onSelect={() => {
                          goToSlide(idx);
                          setOverviewMode(false);
                        }}
                      />
                    );
                  })}
                </div>
              ) : deck && activeSlide ? (
                <div className="flex flex-col items-center gap-4 my-auto">
                  <PptxSlideCanvas
                    slide={activeSlide}
                    deck={deck}
                    scale={pptxScale}
                    rounded={compact ? 6 : 8}
                    interactive={!compact}
                  />

                  {/* Subtle Speaker Notes Card (when present on active slide) */}
                  {!compact && activeSlide.notesText && (
                    <div
                      className="w-full rounded-[10px] overflow-hidden"
                      style={{
                        maxWidth: `${Math.max(420, Math.round(deck.slideWidthPx * pptxScale))}px`,
                        background: "var(--ck-surface)",
                        border: "1px solid var(--ck-outline-variant)",
                      }}
                    >
                      <button
                        type="button"
                        onClick={() => setShowNotes((v) => !v)}
                        className="w-full px-3.5 py-2 flex items-center justify-between text-[12px] font-medium cursor-pointer hover:bg-[var(--ck-hover-fill)]"
                        style={{ color: "var(--ck-on-surface-variant)" }}
                      >
                        <span className="inline-flex items-center gap-1.5">
                          <StickyNote size={12.5} style={{ color: "var(--ck-accent)" }} />
                          <span>
                            {t("preview.speaker_notes", lang)}
                          </span>
                        </span>
                        <span className="font-mono-ck text-[11px]" style={{ color: "var(--ck-on-surface-muted)" }}>
                          {showNotes ? "−" : "+"}
                        </span>
                      </button>
                      {showNotes && (
                        <div
                          className="px-3.5 pb-3 pt-0.5 text-[13px] leading-[1.65] whitespace-pre-wrap select-text"
                          style={{ color: "var(--ck-on-surface)" }}
                        >
                          {activeSlide.notesText}
                        </div>
                      )}
                    </div>
                  )}
                </div>
              ) : null}
              </div>
            </div>
          </div>
        )}

        {/* Reading Text Mode (or Fallback when rich preview unavailable) */}
        {effectiveDisplayMode === "text" && (
          <div
            className={`flex-1 overflow-auto ${compact ? "p-4" : "p-6 pb-24"} flex flex-col items-center gap-5`}
            style={{ background: "var(--ck-surface-container)" }}
          >
            {snippet ? (
              <div
                className="w-full max-w-[760px] rounded-[14px] p-6 whitespace-pre-wrap text-[14px] leading-[1.78] select-text"
                style={{
                  background: "var(--ck-surface)",
                  color: "var(--ck-on-surface)",
                  border: "1px solid var(--ck-outline-variant)",
                }}
              >
                {snippet}
              </div>
            ) : (
              <div className="flex flex-col items-center gap-3 py-12 text-center">
                <div className="text-[13px]" style={{ color: "var(--ck-on-surface-muted)" }}>
                  {tf("preview.no_text_doc", [formatLabel], lang)}
                </div>
                {!compact && path && isAbsoluteLocalPath(path) && (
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
        )}

        {/* Thumbnail Mode */}
        {effectiveDisplayMode === "thumbnail" && (
          <div
            className={`flex-1 overflow-auto ${compact ? "p-4" : "p-6 pb-24"} flex flex-col items-center justify-center`}
            style={{ background: "var(--ck-surface-container)" }}
          >
            {displayThumb ? (
              <div
                className="w-full max-w-[760px] rounded-[14px] p-4 flex justify-center"
                style={{
                  background: "var(--ck-surface)",
                  border: "1px solid var(--ck-outline-variant)",
                }}
              >
                <img
                  src={displayThumb}
                  alt={formatLabel}
                  className="max-h-[520px] object-contain rounded-[8px] shadow-sm"
                />
              </div>
            ) : (
              <div className="text-[13px]" style={{ color: "var(--ck-on-surface-muted)" }}>
                {tf("preview.no_text_doc", [formatLabel], lang)}
              </div>
            )}
          </div>
        )}

        {/* Total Fallback when rich failed AND neither snippet nor thumbnail exists */}
        {effectiveDisplayMode === "rich" && fallbackReason && !snippet && !displayThumb && (
          <div
            className={`flex-1 overflow-auto ${compact ? "p-4" : "p-6 pb-24"} flex flex-col items-center justify-center gap-3 text-center`}
            style={{ background: "var(--ck-surface-container)" }}
          >
            <div className="text-[13px] max-w-[420px]" style={{ color: "var(--ck-on-surface-muted)" }}>
              {tf("preview.no_text_doc", [formatLabel], lang)}
            </div>
            {!compact && path && isAbsoluteLocalPath(path) && (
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

      {/* Compact Slide Stepper Pill (for side-by-side comparison / compact panes) */}
      {compact && kind === "pptx" && !fallbackReason && totalSlides > 1 && (
        <div
          className="absolute bottom-3 left-1/2 -translate-x-1/2 inline-flex items-center gap-1 px-2 py-1 rounded-full shadow-md"
          style={{
            background: "var(--ck-surface)",
            border: "1px solid var(--ck-outline-variant)",
          }}
        >
          <button
            type="button"
            disabled={slideIdx <= 0}
            onClick={() => goToSlide(slideIdx - 1)}
            className="w-5 h-5 rounded-full flex items-center justify-center hover:bg-[var(--ck-hover-fill)] disabled:opacity-35 cursor-pointer"
          >
            <ChevronLeft size={12} />
          </button>
          <span
            className="font-mono-ck text-[11px] px-1"
            style={{ color: "var(--ck-on-surface)" }}
          >
            {slideIdx + 1} / {totalSlides}
          </span>
          <button
            type="button"
            disabled={slideIdx >= totalSlides - 1}
            onClick={() => goToSlide(slideIdx + 1)}
            className="w-5 h-5 rounded-full flex items-center justify-center hover:bg-[var(--ck-hover-fill)] disabled:opacity-35 cursor-pointer"
          >
            <ChevronRight size={12} />
          </button>
        </div>
      )}
    </div>
  );
};
