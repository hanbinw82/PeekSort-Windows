import React, { useCallback, useEffect, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import {
  AlertCircle,
  ChevronLeft,
  ChevronRight,
  ExternalLink,
  FileText,
  Loader2,
  PanelLeft,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import * as pdfjsLib from "pdfjs-dist";
import pdfWorkerUrl from "pdfjs-dist/build/pdf.worker.min.mjs?url";
import { tauriApi } from "../../services/tauriBridge";
import { useWorkbenchStore } from "../../store/workbenchStore";
import { t, tf } from "../../i18n";
import { CompactSegmentedToggle } from "./previewHelpers";
import { detectOfficeRichKind, OfficeRichStage } from "./OfficeRichStage";

function resolveAppAssetUrl(relativeOrUrl: string): string {
  if (typeof window === "undefined") return relativeOrUrl;
  try {
    return new URL(relativeOrUrl, window.location.href).href;
  } catch {
    return relativeOrUrl;
  }
}

pdfjsLib.GlobalWorkerOptions.workerSrc = resolveAppAssetUrl(pdfWorkerUrl);

/** Threshold above which PDF.js uses on-demand byte-range streaming via `PDFDataRangeTransport` (zero size limit!). */
const PDF_RANGE_STREAM_THRESHOLD_BYTES = 4 * 1024 * 1024;
/** Cap per-page backing canvas pixel area (~48 MB RGBA) so 350% zoom on 200% DPI never hits WebView2 GPU OOM/blank canvas. */
const MAX_PDF_CANVAS_PIXELS = 12_000_000;
const PDF_BASE_URL = (import.meta.env.BASE_URL || "/").replace(/\/?$/, "/");
const PDF_CMAP_URL = resolveAppAssetUrl(`${PDF_BASE_URL}pdfjs/cmaps/`);
const PDF_STANDARD_FONTS_URL = resolveAppAssetUrl(`${PDF_BASE_URL}pdfjs/standard_fonts/`);

/**
 * Unbounded streaming range transport for PDF.js backed by Tauri raw-binary IPC (`read_local_file_range`).
 * Opens & closes the OS file handle per 64 KB chunk so multi-GB PDFs render Page 1 in < 200 ms with zero Windows file locks.
 */
class TauriPdfRangeTransport extends pdfjsLib.PDFDataRangeTransport {
  private readonly filePath: string;
  private aborted = false;

  constructor(filePath: string, length: number, initialData?: Uint8Array) {
    super(length, initialData ?? null);
    this.filePath = filePath;
  }

  override requestDataRange(begin: number, end: number): void {
    if (this.aborted) return;
    const len = Math.max(0, end - begin);
    void tauriApi
      .readLocalFileRange(this.filePath, begin, len)
      .then((buf) => {
        if (this.aborted) return;
        this.onDataRange(begin, new Uint8Array(buf));
      })
      .catch(() => {
        if (this.aborted) return;
        this.onDataRange(begin, new Uint8Array(0));
      });
  }

  override abort(): void {
    this.aborted = true;
  }
}

function computePdfOutputScale(cssW: number, cssH: number, dpr: number): number {
  const safeArea = Math.max(1, cssW * cssH);
  const maxScaleForMemory = Math.sqrt(MAX_PDF_CANVAS_PIXELS / safeArea);
  return Math.max(0.5, Math.min(dpr, maxScaleForMemory));
}

export interface DocumentStageProps {
  path: string;
  formatLabel: string;
  isPdf: boolean;
  pageCount?: number | null;
  snippet?: string | null;
  embeddedThumbnailDataUrl?: string | null;
  shellThumbnailDataUrl?: string | null;
  compact?: boolean;
  controlledPage?: number;
  /** Optional static slot for Windows native COM IPreviewHandler host (legacy .doc/.ppt/.wps/.dps). */
  nativePreviewSlot?: React.ReactNode;
  /** Optional render-prop slot receiving PeekSort's extracted thumbnail/text fallback UI for seamless NativePreviewHost fallback. */
  renderNativePreview?: (opts: { fallback: React.ReactNode }) => React.ReactNode;
  /** Default to the native preview slot when provided (defaults to true). */
  preferNativePreview?: boolean;
}

const PdfThumbnailItem: React.FC<{
  pdfDoc: pdfjsLib.PDFDocumentProxy;
  pageNumber: number;
  active: boolean;
  onSelect: () => void;
}> = React.memo(({ pdfDoc, pageNumber, active, onSelect }) => {
  const thumbCanvasRef = useRef<HTMLCanvasElement | null>(null);
  const activeTaskRef = useRef<pdfjsLib.RenderTask | null>(null);
  const [thumbSize, setThumbSize] = useState<{ w: number; h: number }>({ w: 82, h: 106 });

  useEffect(() => {
    const canvas = thumbCanvasRef.current;
    if (!canvas) return;
    let cancelled = false;
    let renderedPage: pdfjsLib.PDFPageProxy | null = null;

    (async () => {
      // Wait for any previous render task on this canvas to finish cancelling cleanly
      const prevTask = activeTaskRef.current;
      if (prevTask) {
        activeTaskRef.current = null;
        try {
          prevTask.cancel();
          await prevTask.promise;
        } catch {
          // expected RenderingCancelledException
        }
      }
      if (cancelled || !thumbCanvasRef.current) return;

      try {
        const page = await pdfDoc.getPage(pageNumber);
        if (cancelled || !thumbCanvasRef.current) return;
        renderedPage = page;
        const dpr = Math.min(window.devicePixelRatio || 1, 2);
        const base = page.getViewport({ scale: 1 });
        const scale = Math.min(86 / Math.max(1, base.width), 112 / Math.max(1, base.height));
        const vp = page.getViewport({ scale });
        const cssW = Math.max(1, Math.round(vp.width));
        const cssH = Math.max(1, Math.round(vp.height));
        const targetCanvas = thumbCanvasRef.current;
        const ctx = targetCanvas.getContext("2d");
        if (!ctx) return;
        targetCanvas.width = Math.max(1, Math.round(cssW * dpr));
        targetCanvas.height = Math.max(1, Math.round(cssH * dpr));
        targetCanvas.style.width = `${cssW}px`;
        targetCanvas.style.height = `${cssH}px`;
        setThumbSize((prev) => (prev.w === cssW && prev.h === cssH ? prev : { w: cssW, h: cssH }));
        const transform = dpr !== 1 ? [dpr, 0, 0, dpr, 0, 0] : undefined;
        const task = page.render({ canvasContext: ctx, viewport: vp, transform });
        activeTaskRef.current = task;
        await task.promise;
        if (activeTaskRef.current === task) {
          activeTaskRef.current = null;
        }
      } catch {
        // cancelled or destroyed doc
      }
    })();

    return () => {
      cancelled = true;
      const task = activeTaskRef.current;
      if (task) {
        activeTaskRef.current = null;
        try {
          task.cancel();
        } catch {
          // ignore
        }
      }
      try {
        renderedPage?.cleanup();
      } catch {
        // ignore
      }
      if (canvas) {
        canvas.width = 0;
        canvas.height = 0;
      }
    };
  }, [pdfDoc, pageNumber]);

  return (
    <button
      type="button"
      onClick={(e) => {
        e.currentTarget.blur();
        onSelect();
      }}
      className="flex flex-col items-center gap-1 p-1.5 rounded-[8px] cursor-pointer transition-colors w-full"
      style={{
        background: active ? "var(--ck-accent-container)" : "transparent",
        border: active ? "1.5px solid var(--ck-accent)" : "1px solid transparent",
      }}
    >
      <canvas
        ref={thumbCanvasRef}
        className="rounded-[4px] bg-white shadow-sm"
        style={{
          border: "1px solid var(--ck-outline-variant)",
          width: `${thumbSize.w}px`,
          height: `${thumbSize.h}px`,
        }}
      />
      <span
        className="font-mono-ck text-[10px]"
        style={{
          color: active ? "var(--ck-on-accent-container)" : "var(--ck-on-surface-muted)",
        }}
      >
        {pageNumber}
      </span>
    </button>
  );
});

/// Virtualized page canvas for Continuous Scroll mode (only visible pages are mounted; offscreen canvases are unmounted & freed automatically)
const PdfContinuousPageItem: React.FC<{
  pdfDoc: pdfjsLib.PDFDocumentProxy;
  pageNumber: number;
  scaleZoom: number;
  targetWidth: number;
  compact: boolean;
}> = React.memo(({ pdfDoc, pageNumber, scaleZoom, targetWidth, compact }) => {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const activeTaskRef = useRef<pdfjsLib.RenderTask | null>(null);
  const [boxSize, setBoxSize] = useState<{ w: number; h: number } | null>(null);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    let cancelled = false;
    let renderedPage: pdfjsLib.PDFPageProxy | null = null;

    (async () => {
      const prevTask = activeTaskRef.current;
      if (prevTask) {
        activeTaskRef.current = null;
        try {
          prevTask.cancel();
          await prevTask.promise;
        } catch {
          // expected cancellation
        }
      }
      if (cancelled || !canvasRef.current) return;

      try {
        const page = await pdfDoc.getPage(pageNumber);
        if (cancelled || !canvasRef.current) return;
        renderedPage = page;
        const dpr = window.devicePixelRatio || 1;
        const baseViewport = page.getViewport({ scale: 1 });
        const scale = Math.min(1.8, targetWidth / Math.max(1, baseViewport.width)) * scaleZoom;
        const viewport = page.getViewport({ scale });

        const targetCanvas = canvasRef.current;
        const ctx = targetCanvas.getContext("2d");
        if (!ctx) return;

        const cssW = Math.max(1, Math.round(viewport.width));
        const cssH = Math.max(1, Math.round(viewport.height));
        const outputScale = computePdfOutputScale(cssW, cssH, dpr);
        targetCanvas.width = Math.max(1, Math.round(cssW * outputScale));
        targetCanvas.height = Math.max(1, Math.round(cssH * outputScale));
        targetCanvas.style.width = `${cssW}px`;
        targetCanvas.style.height = `${cssH}px`;
        setBoxSize((prev) =>
          prev && prev.w === cssW && prev.h === cssH ? prev : { w: cssW, h: cssH }
        );

        const transform =
          Math.abs(outputScale - 1) > 0.001
            ? [outputScale, 0, 0, outputScale, 0, 0]
            : undefined;
        const task = page.render({ canvasContext: ctx, viewport, transform });
        activeTaskRef.current = task;
        await task.promise;
        if (activeTaskRef.current === task) {
          activeTaskRef.current = null;
        }
      } catch {
        // cancelled or destroyed
      }
    })();

    return () => {
      cancelled = true;
      const task = activeTaskRef.current;
      if (task) {
        activeTaskRef.current = null;
        try {
          task.cancel();
        } catch {
          // ignore
        }
      }
      try {
        renderedPage?.cleanup();
      } catch {
        // ignore
      }
      if (canvas) {
        canvas.width = 0;
        canvas.height = 0;
      }
    };
  }, [pdfDoc, pageNumber, scaleZoom, targetWidth, compact]);

  const fallbackW = Math.round((compact ? 240 : Math.min(targetWidth, 680)) * scaleZoom);
  const fallbackH = Math.round(fallbackW * 1.294);

  return (
    <div className="flex flex-col items-center gap-1.5 pb-5">
      <canvas
        ref={canvasRef}
        className="rounded-[6px] shadow-md bg-white"
        style={{
          border: "1px solid var(--ck-outline-variant)",
          width: boxSize ? `${boxSize.w}px` : `${fallbackW}px`,
          height: boxSize ? `${boxSize.h}px` : `${fallbackH}px`,
        }}
      />
      <span className="font-mono-ck text-[10px]" style={{ color: "var(--ck-on-surface-muted)" }}>
        {pageNumber}
      </span>
    </div>
  );
});

type LegacyDocViewMode = "native" | "thumbnail" | "text";

export const DocumentAndPdfStage: React.FC<DocumentStageProps> = (props) => {
  if (!props.isPdf) {
    const officeKind = detectOfficeRichKind(props.path, props.formatLabel);
    if (officeKind) {
      return (
        <OfficeRichStage
          path={props.path}
          kind={officeKind}
          formatLabel={props.formatLabel}
          pageCount={props.pageCount}
          snippet={props.snippet}
          embeddedThumbnailDataUrl={props.embeddedThumbnailDataUrl}
          shellThumbnailDataUrl={props.shellThumbnailDataUrl}
          compact={props.compact}
        />
      );
    }
  }
  return <DocumentAndPdfStageInner {...props} />;
};

const DocumentAndPdfStageInner: React.FC<DocumentStageProps> = ({
  path,
  formatLabel,
  isPdf,
  pageCount,
  snippet,
  embeddedThumbnailDataUrl,
  shellThumbnailDataUrl,
  compact = false,
  controlledPage,
  nativePreviewSlot,
  renderNativePreview,
  preferNativePreview = true,
}) => {
  const lang = useWorkbenchStore((s) => s.settings.languageCode);
  const storeStageZoom = useWorkbenchStore((s) => s.stageZoom);
  const setStoreStageZoom = useWorkbenchStore((s) => s.setStageZoom);
  const stageSignal = useWorkbenchStore((s) => s.stageSignal);
  const openActiveInDefaultApp = useWorkbenchStore((s) => s.openActiveInDefaultApp);

  const stageZoom = compact ? 1 : storeStageZoom;
  const setStageZoom = setStoreStageZoom;

  const pdfViewportRef = useRef<HTMLDivElement | null>(null);
  const thumbStripRef = useRef<HTMLDivElement | null>(null);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const singleRenderTaskRef = useRef<pdfjsLib.RenderTask | null>(null);
  const pdfDocRef = useRef<pdfjsLib.PDFDocumentProxy | null>(null);
  const scrollSyncRafRef = useRef<number | null>(null);
  const lastHandledSignalSeqRef = useRef<number>(stageSignal.seq);
  const cancelPageJumpOnBlurRef = useRef<boolean>(false);

  const [pdfDoc, setPdfDoc] = useState<pdfjsLib.PDFDocumentProxy | null>(null);
  const [totalPages, setTotalPages] = useState<number>(pageCount ?? 1);
  const [pageNum, setPageNum] = useState<number>(controlledPage ?? 1);
  const [pageInput, setPageInput] = useState<string>(String(controlledPage ?? 1));
  const [showThumbStrip, setShowThumbStrip] = useState(false);
  const [continuousMode, setContinuousMode] = useState<boolean>(!compact);
  const [pdfError, setPdfError] = useState<string | null>(null);
  const [pdfViewportWidth, setPdfViewportWidth] = useState<number>(compact ? 420 : 760);
  const [estimatedPageAspect, setEstimatedPageAspect] = useState<number>(1.294);

  const displayThumb = embeddedThumbnailDataUrl ?? shellThumbnailDataUrl;
  const hasNativeSlot = !compact && Boolean(renderNativePreview || nativePreviewSlot);

  const resolveDefaultDocMode = useCallback((): LegacyDocViewMode => {
    if (hasNativeSlot && preferNativePreview) return "native";
    if (displayThumb) return "thumbnail";
    return "text";
  }, [hasNativeSlot, preferNativePreview, displayThumb]);

  const [docViewMode, setDocViewMode] = useState<LegacyDocViewMode>(resolveDefaultDocMode);

  // Sync controlled page from Comparison Stage synced PDF paging
  useEffect(() => {
    if (controlledPage !== undefined && Number.isFinite(controlledPage)) {
      const clamped = Math.max(1, Math.min(totalPages, Math.floor(controlledPage)));
      setPageNum(clamped);
    }
  }, [controlledPage, totalPages]);

  useEffect(() => {
    setPageInput(String(pageNum));
  }, [pageNum]);

  useEffect(() => {
    lastHandledSignalSeqRef.current = useWorkbenchStore.getState().stageSignal.seq;
    setDocViewMode(resolveDefaultDocMode());
  }, [path, resolveDefaultDocMode]);

  // Report loaded PDF page count to Comparison Stage for synced PDF upper-bound clamping
  const isControlledPdf = controlledPage !== undefined;
  useEffect(() => {
    if (isControlledPdf && isPdf && pdfDoc) {
      useWorkbenchStore.getState().reportComparisonPdfPageCount(pdfDoc.numPages);
    }
  }, [isControlledPdf, isPdf, pdfDoc]);

  // Measure PDF viewport container width so landscape/A3/compact panes fit crisply without shrinking or overflowing
  useEffect(() => {
    if (!isPdf) return;
    const el = pdfViewportRef.current;
    if (!el) return;
    const update = () => {
      const avail = Math.max(220, el.clientWidth - (compact ? 24 : 48));
      const clamped = compact ? Math.min(480, avail) : Math.max(540, Math.min(920, avail));
      setPdfViewportWidth((prev) => (Math.abs(prev - clamped) <= 4 ? prev : clamped));
    };
    update();
    const obs = new ResizeObserver(update);
    obs.observe(el);
    return () => obs.disconnect();
  }, [isPdf, compact, showThumbStrip, pdfError]);

  // Load PDF via zero-copy binary IPC (<= 4 MB) or unbounded PDFDataRangeTransport (> 4 MB, zero file locks!)
  useEffect(() => {
    if (!isPdf || !path) {
      setPdfDoc(null);
      if (pdfDocRef.current) {
        const oldDoc = pdfDocRef.current;
        pdfDocRef.current = null;
        void oldDoc.destroy().catch(() => {});
      }
      return;
    }

    let cancelled = false;
    let activeLoadingTask: pdfjsLib.PDFDocumentLoadingTask | null = null;
    let activeRangeTransport: TauriPdfRangeTransport | null = null;
    setPdfDoc(null);
    setPageNum(controlledPage ?? 1);
    setPdfError(null);

    const debounceTimer = window.setTimeout(() => {
      void (async () => {
        try {
          const storeItem = useWorkbenchStore.getState().items.find((it) => it.path === path);
          const fileSize =
            storeItem && storeItem.sizeBytes > 0
              ? storeItem.sizeBytes
              : await tauriApi.getLocalFileSize(path);
          if (cancelled) return;
          if (fileSize <= 0) {
            setPdfError("Empty PDF file.");
            return;
          }

          let loadingTask: pdfjsLib.PDFDocumentLoadingTask;
          if (fileSize > PDF_RANGE_STREAM_THRESHOLD_BYTES) {
            // Stream large / multi-GB PDFs on demand in 64 KB chunks so Page 1 renders in < 200 ms!
            const transport = new TauriPdfRangeTransport(path, fileSize);
            activeRangeTransport = transport;
            loadingTask = pdfjsLib.getDocument({
              range: transport,
              length: fileSize,
              rangeChunkSize: 65536,
              disableAutoFetch: true,
              disableStream: true,
              cMapUrl: PDF_CMAP_URL,
              cMapPacked: true,
              standardFontDataUrl: PDF_STANDARD_FONTS_URL,
              useSystemFonts: true,
            });
          } else {
            const arrayBuf = await tauriApi.readLocalFileBinary(path);
            if (cancelled) return;
            const data = new Uint8Array(arrayBuf);
            if (data.byteLength === 0) {
              setPdfError("Empty PDF file.");
              return;
            }
            loadingTask = pdfjsLib.getDocument({
              data,
              cMapUrl: PDF_CMAP_URL,
              cMapPacked: true,
              standardFontDataUrl: PDF_STANDARD_FONTS_URL,
              useSystemFonts: true,
            });
          }

          activeLoadingTask = loadingTask;
          const doc = await loadingTask.promise;
          activeLoadingTask = null;
          if (cancelled) {
            void doc.destroy().catch(() => {});
            return;
          }
          if (pdfDocRef.current && pdfDocRef.current !== doc) {
            const prevDoc = pdfDocRef.current;
            pdfDocRef.current = null;
            void prevDoc.destroy().catch(() => {});
          }
          // Sample first page aspect ratio for accurate virtual scroll estimation
          try {
            const firstPage = await doc.getPage(1);
            if (!cancelled) {
              const vp1 = firstPage.getViewport({ scale: 1 });
              if (vp1.width > 0 && vp1.height > 0) {
                setEstimatedPageAspect(Math.max(0.4, Math.min(2.5, vp1.height / vp1.width)));
              }
            }
          } catch {
            // keep default A4/Letter aspect ratio
          }
          if (cancelled) {
            void doc.destroy().catch(() => {});
            return;
          }
          pdfDocRef.current = doc;
          setPdfDoc(doc);
          setTotalPages(doc.numPages);
          if (controlledPage !== undefined) {
            useWorkbenchStore.getState().reportComparisonPdfPageCount(doc.numPages);
            setPageNum(Math.max(1, Math.min(doc.numPages, Math.floor(controlledPage))));
          }
        } catch (err) {
          if (!cancelled) setPdfError(err instanceof Error ? err.message : String(err));
        }
      })();
    }, compact ? 15 : 25);

    return () => {
      cancelled = true;
      window.clearTimeout(debounceTimer);
      setPdfDoc(null);
      if (activeRangeTransport) {
        activeRangeTransport.abort();
        activeRangeTransport = null;
      }
      if (activeLoadingTask) {
        const task = activeLoadingTask;
        activeLoadingTask = null;
        void task.destroy().catch(() => {});
      }
      if (pdfDocRef.current) {
        const oldDoc = pdfDocRef.current;
        pdfDocRef.current = null;
        void oldDoc.destroy().catch(() => {});
      }
    };
  }, [path, isPdf, compact]);

  const effectiveContinuous = !compact && continuousMode && totalPages > 1;

  const estimatedContinuousPageHeight = Math.max(
    200,
    Math.round(Math.min(pdfViewportWidth, 920) * estimatedPageAspect * stageZoom) + 38
  );

  const continuousVirtualizer = useVirtualizer({
    count: isPdf && !pdfError && effectiveContinuous && pdfDoc ? totalPages : 0,
    getScrollElement: () => pdfViewportRef.current,
    estimateSize: () => estimatedContinuousPageHeight,
    overscan: 2,
  });

  const thumbVirtualizer = useVirtualizer({
    count: !compact && showThumbStrip && pdfDoc && totalPages > 1 ? totalPages : 0,
    getScrollElement: () => thumbStripRef.current,
    estimateSize: () => 136,
    overscan: 4,
  });

  // Re-measure continuous virtualizer when zoom or viewport width changes
  useEffect(() => {
    if (effectiveContinuous && pdfDoc) {
      continuousVirtualizer.measure();
    }
  }, [effectiveContinuous, pdfDoc, stageZoom, pdfViewportWidth, estimatedPageAspect, continuousVirtualizer]);

  // Keep thumbnail strip scrolled to active page
  useEffect(() => {
    if (!compact && showThumbStrip && pdfDoc && totalPages > 1 && pageNum >= 1 && pageNum <= totalPages) {
      thumbVirtualizer.scrollToIndex(pageNum - 1, { align: "auto" });
    }
  }, [compact, showThumbStrip, pdfDoc, totalPages, pageNum, thumbVirtualizer]);

  // Release single-page canvas backing store when unmounting or clearing pdfDoc
  useEffect(() => {
    return () => {
      const c = canvasRef.current;
      if (c) {
        c.width = 0;
        c.height = 0;
      }
      if (scrollSyncRafRef.current !== null) {
        window.cancelAnimationFrame(scrollSyncRafRef.current);
        scrollSyncRafRef.current = null;
      }
    };
  }, [pdfDoc]);

  // Render active single PDF page onto canvas (used in Single Page mode & compact/comparison panes)
  useEffect(() => {
    if (!pdfDoc || effectiveContinuous || !canvasRef.current) return;
    let cancelled = false;
    let renderedPage: pdfjsLib.PDFPageProxy | null = null;

    (async () => {
      const prevTask = singleRenderTaskRef.current;
      if (prevTask) {
        singleRenderTaskRef.current = null;
        try {
          prevTask.cancel();
          await prevTask.promise;
        } catch {
          // expected cancellation
        }
      }
      if (cancelled || !canvasRef.current) return;

      try {
        const safePage = Math.max(1, Math.min(pdfDoc.numPages, pageNum));
        const page = await pdfDoc.getPage(safePage);
        if (cancelled || !canvasRef.current) return;
        renderedPage = page;
        const dpr = window.devicePixelRatio || 1;
        const baseViewport = page.getViewport({ scale: 1 });
        const scale = Math.min(1.8, pdfViewportWidth / Math.max(1, baseViewport.width)) * stageZoom;
        const viewport = page.getViewport({ scale });

        const canvas = canvasRef.current;
        const ctx = canvas.getContext("2d");
        if (!ctx) return;

        const cssW = Math.max(1, Math.round(viewport.width));
        const cssH = Math.max(1, Math.round(viewport.height));
        const outputScale = computePdfOutputScale(cssW, cssH, dpr);
        canvas.width = Math.max(1, Math.round(cssW * outputScale));
        canvas.height = Math.max(1, Math.round(cssH * outputScale));
        canvas.style.width = `${cssW}px`;
        canvas.style.height = `${cssH}px`;

        const transform =
          Math.abs(outputScale - 1) > 0.001
            ? [outputScale, 0, 0, outputScale, 0, 0]
            : undefined;
        const task = page.render({ canvasContext: ctx, viewport, transform });
        singleRenderTaskRef.current = task;
        await task.promise;
        if (singleRenderTaskRef.current === task) {
          singleRenderTaskRef.current = null;
        }
      } catch {
        // render cancelled during fast page stepping
      }
    })();

    return () => {
      cancelled = true;
      const task = singleRenderTaskRef.current;
      if (task) {
        singleRenderTaskRef.current = null;
        try {
          task.cancel();
        } catch {
          // ignore
        }
      }
      try {
        renderedPage?.cleanup();
      } catch {
        // ignore
      }
    };
  }, [pdfDoc, pageNum, stageZoom, pdfViewportWidth, compact, effectiveContinuous]);

  const navigateToPage = useCallback(
    (target: number) => {
      const clamped = Math.max(1, Math.min(totalPages, target));
      setPageNum(clamped);
      if (effectiveContinuous && pdfDoc) {
        continuousVirtualizer.scrollToIndex(clamped - 1, { align: "start", behavior: "smooth" });
      }
    },
    [totalPages, effectiveContinuous, pdfDoc, continuousVirtualizer]
  );

  const handleContinuousScroll = useCallback(() => {
    if (!effectiveContinuous || !pdfDoc || scrollSyncRafRef.current !== null) return;
    scrollSyncRafRef.current = window.requestAnimationFrame(() => {
      scrollSyncRafRef.current = null;
      const vp = pdfViewportRef.current;
      if (!vp) return;
      const anchorY = vp.scrollTop + vp.clientHeight * 0.32;
      const vItems = continuousVirtualizer.getVirtualItems();
      for (const v of vItems) {
        if (anchorY >= v.start && anchorY <= v.end) {
          const nextPage = v.index + 1;
          setPageNum((prev) => (prev === nextPage ? prev : nextPage));
          break;
        }
      }
    });
  }, [effectiveContinuous, pdfDoc, continuousVirtualizer]);

  const nativeLabel = t("preview.system_preview", lang);

  const docViewOptions: Array<{ value: LegacyDocViewMode; label: string }> = [];
  if (hasNativeSlot) {
    docViewOptions.push({ value: "native", label: nativeLabel });
  }
  if (displayThumb) {
    docViewOptions.push({ value: "thumbnail", label: t("preview.thumbnail", lang) });
  }
  if (snippet) {
    docViewOptions.push({ value: "text", label: t("preview.reading_mode", lang) });
  }

  // Keyboard ←/→ & Shift+←/→ page turning; Space cycles available view modes for non-PDF docs (NEVER fires when compact)
  useEffect(() => {
    if (
      stageSignal.seq === 0 ||
      stageSignal.seq === lastHandledSignalSeqRef.current ||
      compact
    ) {
      return;
    }
    lastHandledSignalSeqRef.current = stageSignal.seq;
    if (isPdf) {
      if (stageSignal.kind === "next") navigateToPage(pageNum + 1);
      if (stageSignal.kind === "prev") navigateToPage(pageNum - 1);
      if (stageSignal.kind === "nextFast") navigateToPage(pageNum + 5);
      if (stageSignal.kind === "prevFast") navigateToPage(pageNum - 5);
    } else if (stageSignal.kind === "primary" && docViewOptions.length > 1) {
      setDocViewMode((cur) => {
        const idx = docViewOptions.findIndex((o) => o.value === cur);
        const nextIdx = (idx + 1) % docViewOptions.length;
        return docViewOptions[nextIdx].value;
      });
    }
  }, [stageSignal, isPdf, pageNum, navigateToPage, compact, docViewOptions.length, hasNativeSlot, displayThumb, snippet]);

  const commitPageJump = () => {
    const parsed = Number.parseInt(pageInput, 10);
    if (Number.isFinite(parsed) && parsed >= 1 && parsed <= totalPages) {
      navigateToPage(parsed);
    } else {
      setPageInput(String(pageNum));
    }
  };

  if (isPdf && pdfError) {
    const errorHeadline = t("preview.pdf_inline_error", lang);

    return (
      <div className="w-full h-full flex flex-col overflow-hidden">
        <div
          className="px-4 py-2.5 flex items-center justify-between gap-3 shrink-0 text-[12px]"
          style={{
            background: "var(--ck-warning-container)",
            color: "var(--ck-on-warning-container)",
            borderBottom: "1px solid var(--ck-outline-variant)",
          }}
        >
          <div className="flex items-center gap-2 min-w-0">
            <AlertCircle size={14} className="shrink-0" />
            <span className="truncate" title={pdfError}>
              {errorHeadline}
            </span>
          </div>
          {!compact && path && (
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

        <div
          className={`flex-1 overflow-auto ${compact ? "p-4" : "p-6 pb-24"} flex flex-col items-center gap-4`}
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
            <div className="flex flex-col items-center gap-3 py-12 text-center max-w-[460px]">
              <FileText size={28} style={{ color: "var(--ck-on-surface-muted)" }} />
              <div className="text-[13px] font-medium" style={{ color: "var(--ck-on-surface)" }}>
                {errorHeadline}
              </div>
              <div
                className="font-mono-ck text-[11px] break-all px-3 py-1.5 rounded-[8px]"
                style={{
                  background: "var(--ck-surface)",
                  color: "var(--ck-on-surface-muted)",
                  border: "1px solid var(--ck-outline-variant)",
                }}
              >
                {pdfError}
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
      </div>
    );
  }

  if (isPdf && !pdfError) {
    const thumbVirtualItems = thumbVirtualizer.getVirtualItems();
    const continuousVirtualItems = continuousVirtualizer.getVirtualItems();

    return (
      <div className="w-full h-full flex flex-col overflow-hidden relative">
        {!compact && (
          <div
            className="px-4 py-2 flex items-center justify-between gap-2 shrink-0 flex-wrap"
            style={{
              background: "var(--ck-surface)",
              borderBottom: "1px solid var(--ck-outline-variant)",
            }}
          >
            <div className="flex items-center gap-2">
              {totalPages > 1 && (
                <button
                  type="button"
                  onClick={(e) => {
                    e.currentTarget.blur();
                    setShowThumbStrip((v) => !v);
                  }}
                  className="w-7 h-7 rounded-[7px] flex items-center justify-center cursor-pointer transition-colors"
                  style={{
                    background: showThumbStrip
                      ? "var(--ck-accent-container)"
                      : "var(--ck-surface-container)",
                    color: showThumbStrip ? "var(--ck-accent)" : "var(--ck-on-surface-variant)",
                    border: "1px solid var(--ck-outline-variant)",
                  }}
                  title={t("preview.thumbnail", lang)}
                >
                  <PanelLeft size={13.5} />
                </button>
              )}
              <span
                className="font-mono-ck text-[11px] font-semibold px-2.5 py-0.5 rounded-full"
                style={{
                  background: "var(--ck-primary-container)",
                  color: "var(--ck-on-primary-container)",
                }}
              >
                PDF · {tf("preview.pages_count", [totalPages], lang)}
              </span>

              {totalPages > 1 && (
                <CompactSegmentedToggle
                  value={continuousMode}
                  onChange={setContinuousMode}
                  options={[
                    { value: true, label: t("preview.continuous", lang) },
                    { value: false, label: t("preview.single_page", lang) },
                  ]}
                />
              )}
            </div>

            <div className="flex items-center gap-2">
              {/* Page Stepper & Direct Page Jump */}
              <div
                className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded-[8px]"
                style={{
                  background: "var(--ck-surface-container)",
                  border: "1px solid var(--ck-outline-variant)",
                }}
              >
                <button
                  type="button"
                  disabled={pageNum <= 1}
                  onClick={(e) => {
                    e.currentTarget.blur();
                    navigateToPage(pageNum - 1);
                  }}
                  className="w-6 h-6 rounded-[6px] flex items-center justify-center hover:bg-[var(--ck-hover-fill)] disabled:opacity-35 cursor-pointer"
                >
                  <ChevronLeft size={14} />
                </button>
                <input
                  type="text"
                  inputMode="numeric"
                  value={pageInput}
                  onChange={(e) => setPageInput(e.target.value.replace(/[^0-9]/g, ""))}
                  onBlur={() => {
                    if (cancelPageJumpOnBlurRef.current) {
                      cancelPageJumpOnBlurRef.current = false;
                      setPageInput(String(pageNum));
                      return;
                    }
                    commitPageJump();
                  }}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") {
                      e.preventDefault();
                      e.stopPropagation();
                      e.currentTarget.blur();
                    } else if (e.key === "Escape") {
                      e.preventDefault();
                      e.stopPropagation();
                      cancelPageJumpOnBlurRef.current = true;
                      setPageInput(String(pageNum));
                      e.currentTarget.blur();
                    }
                  }}
                  className="w-10 text-center font-mono-ck text-[12px] bg-transparent outline-none rounded px-1"
                  style={{ color: "var(--ck-on-surface)" }}
                />
                <span className="font-mono-ck text-[12px] pr-1" style={{ color: "var(--ck-on-surface-muted)" }}>
                  / {totalPages}
                </span>
                <button
                  type="button"
                  disabled={pageNum >= totalPages}
                  onClick={(e) => {
                    e.currentTarget.blur();
                    navigateToPage(pageNum + 1);
                  }}
                  className="w-6 h-6 rounded-[6px] flex items-center justify-center hover:bg-[var(--ck-hover-fill)] disabled:opacity-35 cursor-pointer"
                >
                  <ChevronRight size={14} />
                </button>
              </div>

              {/* PDF Zoom Sync */}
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
                    setStageZoom(stageZoom - 0.2);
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
                    setStageZoom(stageZoom + 0.2);
                  }}
                  disabled={stageZoom >= 3.5}
                  className="w-6 h-6 rounded-[6px] flex items-center justify-center hover:bg-[var(--ck-hover-fill)] disabled:opacity-35 cursor-pointer"
                >
                  <ZoomIn size={13} />
                </button>
              </div>
            </div>
          </div>
        )}

        <div className="flex-1 flex min-h-0 overflow-hidden">
          {!compact && showThumbStrip && pdfDoc && totalPages > 1 && (
            <div
              ref={thumbStripRef}
              className="w-[118px] shrink-0 overflow-y-auto p-2 pb-24"
              style={{
                background: "var(--ck-surface)",
                borderRight: "1px solid var(--ck-outline-variant)",
              }}
            >
              <div
                style={{
                  height: `${thumbVirtualizer.getTotalSize()}px`,
                  width: "100%",
                  position: "relative",
                }}
              >
                {thumbVirtualItems.map((vItem) => {
                  const n = vItem.index + 1;
                  return (
                    <div
                      key={vItem.key}
                      style={{
                        position: "absolute",
                        top: 0,
                        left: 0,
                        width: "100%",
                        transform: `translateY(${vItem.start}px)`,
                      }}
                    >
                      <PdfThumbnailItem
                        pdfDoc={pdfDoc}
                        pageNumber={n}
                        active={n === pageNum}
                        onSelect={() => navigateToPage(n)}
                      />
                    </div>
                  );
                })}
              </div>
            </div>
          )}

          <div
            ref={pdfViewportRef}
            onScroll={effectiveContinuous ? handleContinuousScroll : undefined}
            className={`flex-1 overflow-auto ${compact ? "p-3" : "p-6 pb-24"}`}
            style={{ background: "var(--ck-surface-container)" }}
          >
            {!pdfDoc ? (
              <div className="w-full h-full flex flex-col items-center justify-center gap-2.5">
                <Loader2
                  size={20}
                  className="animate-spin"
                  style={{ color: "var(--ck-accent)" }}
                />
                <span className="text-[12px]" style={{ color: "var(--ck-on-surface-muted)" }}>
                  {t("preview.loading", lang)}
                </span>
              </div>
            ) : effectiveContinuous ? (
              <div
                className="mx-auto"
                style={{
                  height: `${continuousVirtualizer.getTotalSize()}px`,
                  minWidth: "100%",
                  width: `${Math.max(pdfViewportWidth, Math.round(pdfViewportWidth * stageZoom))}px`,
                  position: "relative",
                }}
              >
                {continuousVirtualItems.map((vItem) => (
                  <div
                    key={vItem.key}
                    data-index={vItem.index}
                    ref={continuousVirtualizer.measureElement}
                    style={{
                      position: "absolute",
                      top: 0,
                      left: 0,
                      width: "100%",
                      transform: `translateY(${vItem.start}px)`,
                    }}
                  >
                    <PdfContinuousPageItem
                      pdfDoc={pdfDoc}
                      pageNumber={vItem.index + 1}
                      scaleZoom={stageZoom}
                      targetWidth={pdfViewportWidth}
                      compact={compact}
                    />
                  </div>
                ))}
              </div>
            ) : (
              <div className="w-fit min-w-full flex flex-col items-center gap-5">
                <canvas
                  ref={canvasRef}
                  className="rounded-[6px] shadow-md bg-white"
                  style={{ border: "1px solid var(--ck-outline-variant)" }}
                />
              </div>
            )}
          </div>
        </div>

        {/* Compact multi-page PDF stepper pill (for archive nested PDFs when not externally controlled) */}
        {compact && controlledPage === undefined && totalPages > 1 && (
          <div
            className="absolute bottom-3 left-1/2 -translate-x-1/2 inline-flex items-center gap-1 px-2 py-1 rounded-full shadow-md"
            style={{
              background: "var(--ck-surface)",
              border: "1px solid var(--ck-outline-variant)",
            }}
          >
            <button
              type="button"
              disabled={pageNum <= 1}
              onClick={() => navigateToPage(pageNum - 1)}
              className="w-5 h-5 rounded-full flex items-center justify-center hover:bg-[var(--ck-hover-fill)] disabled:opacity-35 cursor-pointer"
            >
              <ChevronLeft size={12} />
            </button>
            <span className="font-mono-ck text-[11px] px-1" style={{ color: "var(--ck-on-surface)" }}>
              {pageNum} / {totalPages}
            </span>
            <button
              type="button"
              disabled={pageNum >= totalPages}
              onClick={() => navigateToPage(pageNum + 1)}
              className="w-5 h-5 rounded-full flex items-center justify-center hover:bg-[var(--ck-hover-fill)] disabled:opacity-35 cursor-pointer"
            >
              <ChevronRight size={12} />
            </button>
          </div>
        )}
      </div>
    );
  }

  // Non-PDF Office (legacy .doc/.ppt/.wps/.dps) / HWP / HWPX / JTD / RTF / GoodNotes / Notability / iWork / OLE2 document preview
  const effectiveDocMode: LegacyDocViewMode =
    docViewMode === "native" && !hasNativeSlot
      ? displayThumb
        ? "thumbnail"
        : "text"
      : docViewMode;

  const fallbackDocContent = (
    <div className={`w-full h-full overflow-auto ${compact ? "p-4" : "p-6 pb-24"} flex flex-col items-center gap-5`}>
      {displayThumb && (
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
            className="max-h-[460px] object-contain rounded-[8px] shadow-sm"
          />
        </div>
      )}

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
        !displayThumb && (
          <div className="flex flex-col items-center gap-3 py-12 text-center">
            <div className="text-[13px]" style={{ color: "var(--ck-on-surface-muted)" }}>
              {tf("preview.no_text_doc", [formatLabel], lang)}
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
        )
      )}
    </div>
  );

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
          <div className="flex items-center gap-2">
            <FileText size={14} style={{ color: "var(--ck-accent)" }} />
            <span
              className="font-mono-ck text-[11px] font-semibold px-2 py-0.5 rounded-full"
              style={{
                background: "var(--ck-primary-container)",
                color: "var(--ck-on-primary-container)",
              }}
            >
              {formatLabel}
            </span>
            {pageCount && pageCount > 0 && (
              <span className="font-mono-ck text-[11px]" style={{ color: "var(--ck-on-surface-muted)" }}>
                {tf("preview.pages_slides_count", [pageCount], lang)}
              </span>
            )}
          </div>

          {docViewOptions.length > 1 && (
            <CompactSegmentedToggle
              value={effectiveDocMode}
              onChange={setDocViewMode}
              options={docViewOptions}
            />
          )}
        </div>
      )}

      {effectiveDocMode === "native" && hasNativeSlot ? (
        <div className="flex-1 min-h-0 relative overflow-hidden">
          {renderNativePreview
            ? renderNativePreview({ fallback: fallbackDocContent })
            : nativePreviewSlot}
        </div>
      ) : (
        <div className={`flex-1 overflow-auto ${compact ? "p-4" : "p-6 pb-24"} flex flex-col items-center gap-5`}>
          {displayThumb && effectiveDocMode === "thumbnail" && (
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
                className="max-h-[460px] object-contain rounded-[8px] shadow-sm"
              />
            </div>
          )}

          {snippet && effectiveDocMode === "text" ? (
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
            !(displayThumb && effectiveDocMode === "thumbnail") && (
              <div className="flex flex-col items-center gap-3 py-12 text-center">
                <div className="text-[13px]" style={{ color: "var(--ck-on-surface-muted)" }}>
                  {tf("preview.no_text_doc", [formatLabel], lang)}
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
            )
          )}
        </div>
      )}
    </div>
  );
};
