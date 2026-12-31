import React, { useCallback, useEffect, useRef, useState } from "react";
import { Camera, ExternalLink, ImageOff, Minus, Plus } from "lucide-react";
import type { ImageExifSummary } from "../../types/peeksort";
import { toAssetUrl } from "../../services/tauriBridge";
import { useWorkbenchStore } from "../../store/workbenchStore";
import { t } from "../../i18n";
import { CHECKERBOARD_STYLE, extFromPath } from "./previewHelpers";

interface ImageStageProps {
  path: string;
  pixelWidth?: number | null;
  pixelHeight?: number | null;
  colorModel?: string | null;
  frameCount?: number;
  isAnimated?: boolean;
  exif?: ImageExifSummary | null;
  embeddedPreviewDataUrl?: string | null;
  shellThumbnailDataUrl?: string | null;
  compact?: boolean;
}

const TRANSPARENT_EXTS = new Set(["png", "webp", "gif", "ico", "svg", "avif"]);

export const ImagePreviewStage: React.FC<ImageStageProps> = ({
  path,
  pixelWidth,
  pixelHeight,
  colorModel,
  frameCount = 1,
  isAnimated,
  exif,
  embeddedPreviewDataUrl,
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

  const viewportRef = useRef<HTMLDivElement | null>(null);
  const imgRef = useRef<HTMLImageElement | null>(null);

  const [pan, setPan] = useState({ x: 0, y: 0 });
  const [isDragging, setIsDragging] = useState(false);
  const [naturalSize, setNaturalSize] = useState<{ w: number; h: number } | null>(null);
  const [viewportSize, setViewportSize] = useState<{ w: number; h: number } | null>(null);
  const [isOneToOne, setIsOneToOne] = useState(false);
  const [imgLoadFailed, setImgLoadFailed] = useState(false);
  const [useShellFallback, setUseShellFallback] = useState(false);
  const [isCanvasHovered, setIsCanvasHovered] = useState(false);
  const [isZoomControlHovered, setIsZoomControlHovered] = useState(false);

  const dragOriginRef = useRef<{ x: number; y: number; panX: number; panY: number } | null>(null);
  const lastZoomRef = useRef<number>(stageZoom);
  const panRef = useRef(pan);
  panRef.current = pan;
  const stageZoomRef = useRef(stageZoom);
  stageZoomRef.current = stageZoom;
  const lastHandledSignalSeqRef = useRef<number>(stageSignal.seq);

  // Measure actual viewport container size so tall portrait images never clip inside Chromium flexbox
  // and Fit/1:1/pan calculations match exact rendered CSS pixels (without upscaling small images).
  useEffect(() => {
    const vp = viewportRef.current;
    if (!vp) return;
    const update = () => {
      const w = vp.clientWidth;
      const h = vp.clientHeight;
      if (w > 0 && h > 0) {
        setViewportSize((prev) => (prev && prev.w === w && prev.h === h ? prev : { w, h }));
      }
    };
    update();
    if (typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(update);
    ro.observe(vp);
    return () => ro.disconnect();
  }, []);

  // Reset pan, zoom mode & error state when switching files
  useEffect(() => {
    lastHandledSignalSeqRef.current = useWorkbenchStore.getState().stageSignal.seq;
    setPan({ x: 0, y: 0 });
    setIsOneToOne(false);
    setNaturalSize(null);
    setImgLoadFailed(false);
    setUseShellFallback(false);
    setLocalZoom(1);
    lastZoomRef.current = 1;
  }, [path]);

  const computeFitSize = useCallback(() => {
    const vp = viewportRef.current;
    const vpW = vp?.clientWidth || viewportSize?.w || 800;
    const vpH = vp?.clientHeight || viewportSize?.h || 600;
    const availW = Math.max(1, vpW - (compact ? 24 : 56));
    const availH = Math.max(1, vpH - (compact ? 24 : 108));
    const natW = Math.max(1, naturalSize?.w ?? pixelWidth ?? 1200);
    const natH = Math.max(1, naturalSize?.h ?? pixelHeight ?? 800);
    // Fit mode shrinks oversized images to fit availW x availH but never upscales small images past 1x CSS px.
    const fitScale = Math.min(1, availW / natW, availH / natH);
    return { fitW: natW * fitScale, fitH: natH * fitScale, vpW, vpH, availW, availH };
  }, [viewportSize, naturalSize, pixelWidth, pixelHeight, compact]);

  const computeOneToOneTarget = useCallback((): { scale: number; exactOneToOne: boolean } => {
    const { fitW } = computeFitSize();
    const natW = naturalSize?.w ?? pixelWidth ?? 0;
    if (!natW || fitW <= 1) return { scale: 2.0, exactOneToOne: false };
    const dpr = window.devicePixelRatio || 1;
    const logical1to1 = natW / dpr;
    const ratio = logical1to1 / fitW;
    if (ratio > 1.05) {
      return { scale: Math.min(16, Number(ratio.toFixed(2))), exactOneToOne: true };
    }
    return { scale: 2.0, exactOneToOne: false };
  }, [computeFitSize, naturalSize, pixelWidth]);

  const clampPan = useCallback(
    (raw: { x: number; y: number }, scale: number) => {
      if (scale <= 1.01) return { x: 0, y: 0 };
      const { fitW, fitH, vpW, vpH } = computeFitSize();
      const availW = Math.max(1, vpW - 32);
      const availH = Math.max(1, vpH - (compact ? 32 : 96));
      const maxX = Math.max(0, (fitW * scale - availW) / 2);
      const maxY = Math.max(0, (fitH * scale - availH) / 2);
      return {
        x: Math.max(-maxX, Math.min(maxX, raw.x)),
        y: Math.max(-maxY, Math.min(maxY, raw.y)),
      };
    },
    [computeFitSize, compact]
  );

  // Sync pan when zoom changes via toolbar buttons or keyboard +/-/0
  useEffect(() => {
    const prev = lastZoomRef.current;
    if (Math.abs(stageZoom - prev) < 0.001) return;
    lastZoomRef.current = stageZoom;
    if (stageZoom <= 1.01) {
      setPan({ x: 0, y: 0 });
      setIsOneToOne(false);
    } else {
      const ratio = stageZoom / Math.max(0.1, prev);
      setPan((p) => clampPan({ x: p.x * ratio, y: p.y * ratio }, stageZoom));
    }
  }, [stageZoom, clampPan]);

  // Toggle Fit <-> 1:1 on Space (`primary`) or reset on `resetZoom`
  const toggleFitOrOneToOne = useCallback(
    (anchorClient?: { x: number; y: number }) => {
      if (stageZoom > 1.02) {
        lastZoomRef.current = 1;
        setPan({ x: 0, y: 0 });
        setIsOneToOne(false);
        setStageZoom(1);
      } else {
        const { scale: target, exactOneToOne } = computeOneToOneTarget();
        let nextPan = { x: 0, y: 0 };
        if (anchorClient && viewportRef.current) {
          const rect = viewportRef.current.getBoundingClientRect();
          const vx = anchorClient.x - (rect.left + rect.width / 2);
          const vy = anchorClient.y - (rect.top + rect.height / 2);
          nextPan = clampPan({ x: vx - vx * target, y: vy - vy * target }, target);
        }
        lastZoomRef.current = target;
        setPan(nextPan);
        setIsOneToOne(exactOneToOne);
        setStageZoom(target);
      }
    },
    [stageZoom, computeOneToOneTarget, clampPan, setStageZoom]
  );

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
      toggleFitOrOneToOne();
    } else if (stageSignal.kind === "resetZoom") {
      lastZoomRef.current = 1;
      setPan({ x: 0, y: 0 });
      setIsOneToOne(false);
    }
  }, [stageSignal, compact, toggleFitOrOneToOne]);

  // Native non-passive wheel listener so Ctrl+Wheel / Trackpad Pinch actually prevents WebView2 page zoom!
  useEffect(() => {
    const vp = viewportRef.current;
    if (!vp) return;
    const onNativeWheel = (e: WheelEvent) => {
      const currentZoom = stageZoomRef.current;
      const currentPan = panRef.current;
      if (e.ctrlKey || e.metaKey || e.altKey) {
        e.preventDefault();
        const factor = Math.exp(-e.deltaY * 0.0045);
        const oldScale = currentZoom;
        const nextScale = Math.max(0.25, Math.min(16, Number((oldScale * factor).toFixed(3))));
        if (Math.abs(nextScale - oldScale) < 0.001) return;

        const rect = vp.getBoundingClientRect();
        const vx = e.clientX - (rect.left + rect.width / 2);
        const vy = e.clientY - (rect.top + rect.height / 2);
        const ratio = nextScale / Math.max(0.01, oldScale);
        const rawPan = {
          x: vx - (vx - currentPan.x) * ratio,
          y: vy - (vy - currentPan.y) * ratio,
        };
        const clamped = clampPan(rawPan, nextScale);
        lastZoomRef.current = nextScale;
        panRef.current = clamped;
        setPan(clamped);
        const oneToOne = computeOneToOneTarget();
        setIsOneToOne(oneToOne.exactOneToOne && Math.abs(nextScale - oneToOne.scale) < 0.06);
        setStageZoom(nextScale);
        return;
      }

      if (currentZoom > 1.02) {
        e.preventDefault();
        const next = clampPan(
          { x: currentPan.x - e.deltaX, y: currentPan.y - e.deltaY },
          currentZoom
        );
        panRef.current = next;
        setPan(next);
      }
    };
    vp.addEventListener("wheel", onNativeWheel, { passive: false });
    return () => vp.removeEventListener("wheel", onNativeWheel);
  }, [clampPan, computeOneToOneTarget, setStageZoom]);

  const canPan = stageZoom > 1.02;

  const handlePointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0 || !canPan) return;
    e.preventDefault();
    try {
      e.currentTarget.setPointerCapture(e.pointerId);
    } catch {
      // ignore
    }
    setIsDragging(true);
    dragOriginRef.current = { x: e.clientX, y: e.clientY, panX: pan.x, panY: pan.y };
  };

  const handlePointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    if (!isDragging || !dragOriginRef.current) return;
    const dx = e.clientX - dragOriginRef.current.x;
    const dy = e.clientY - dragOriginRef.current.y;
    const next = clampPan(
      { x: dragOriginRef.current.panX + dx, y: dragOriginRef.current.panY + dy },
      stageZoom
    );
    panRef.current = next;
    setPan(next);
  };

  const endDrag = (e?: React.PointerEvent<HTMLDivElement>) => {
    if (e && isDragging) {
      try {
        e.currentTarget.releasePointerCapture(e.pointerId);
      } catch {
        // ignore
      }
    }
    setIsDragging(false);
    dragOriginRef.current = null;
  };

  const ext = extFromPath(path);
  const preferShellFirst =
    !embeddedPreviewDataUrl &&
    Boolean(shellThumbnailDataUrl) &&
    ["heic", "heif", "heics", "hif", "icns", "tif", "tiff", "jxl", "jp2", "tga", "hdr", "exr"].includes(ext);
  const usingShellThumb = !embeddedPreviewDataUrl && (preferShellFirst || useShellFallback) && Boolean(shellThumbnailDataUrl);
  const src =
    embeddedPreviewDataUrl ??
    (usingShellThumb ? shellThumbnailDataUrl : null) ??
    toAssetUrl(path);
  const showCheckerboard = TRANSPARENT_EXTS.has(ext);
  // Prefer browser-decoded naturalWidth/Height when rendering the full original file (respects EXIF orientation);
  // prefer Rust pixelWidth/Height when displaying a downscaled Windows Shell thumbnail.
  const maxImgW = viewportSize ? Math.max(1, viewportSize.w - (compact ? 24 : 56)) : undefined;
  const maxImgH = viewportSize ? Math.max(1, viewportSize.h - (compact ? 24 : 108)) : undefined;

  const exifParts = [
    exif?.cameraModel,
    exif?.lensModel,
    exif?.focalLengthMm,
    exif?.aperture,
    exif?.shutterSpeed,
    exif?.iso ? `ISO ${exif.iso}` : null,
    exif?.capturedAt,
  ].filter(Boolean);

  const isZoomed = stageZoom > 1.02 || isOneToOne;
  const showFloatingControls = !compact && !imgLoadFailed && (isZoomed || isCanvasHovered || isZoomControlHovered);
  const floatBottomClass = (viewportSize?.w ?? 800) >= 760 ? "bottom-6" : "bottom-[76px]";
  const cornerRadius = stageZoom > 1.02 ? "6px" : "8px";
  const animatedLabel = isAnimated && frameCount > 1 ? `${t("preview.animated", lang)} · ${frameCount}f` : null;
  const stageCaptionParts = [animatedLabel, ...exifParts].filter(Boolean);

  return (
    <div
      className="w-full h-full flex flex-col relative overflow-hidden"
      style={{ background: "var(--ck-surface-container)" }}
      onMouseEnter={() => setIsCanvasHovered(true)}
      onMouseLeave={() => setIsCanvasHovered(false)}
    >
      {/* Pure Gallery Interactive Pan/Zoom Canvas (1:1 macOS ImagePreviewStageView — zero top sub-bar) */}
      <div
        ref={viewportRef}
        onPointerDown={handlePointerDown}
        onPointerMove={handlePointerMove}
        onPointerUp={endDrag}
        onPointerCancel={endDrag}
        onDoubleClick={(e) => toggleFitOrOneToOne({ x: e.clientX, y: e.clientY })}
        className={`flex-1 min-w-0 min-h-0 relative overflow-hidden flex items-center justify-center select-none ${
          compact ? "p-3" : "px-7 pt-5 pb-[88px]"
        }`}
        style={{
          cursor: canPan ? (isDragging ? "grabbing" : "grab") : "default",
          touchAction: "none",
        }}
      >
        {imgLoadFailed ? (
          <div
            className="max-w-[380px] rounded-[16px] p-6 flex flex-col items-center text-center gap-3"
            style={{
              background: "var(--ck-surface)",
              border: "1px solid var(--ck-outline-variant)",
            }}
          >
            <div
              className="w-11 h-11 rounded-[12px] flex items-center justify-center"
              style={{ background: "var(--ck-surface-container)", color: "var(--ck-on-surface-muted)" }}
            >
              <ImageOff size={22} />
            </div>
            <p className="text-[13px] leading-relaxed" style={{ color: "var(--ck-on-surface-muted)" }}>
              {t("preview.image_load_error", lang)}
            </p>
            {!compact && (
              <button
                type="button"
                onClick={() => void openActiveInDefaultApp(path)}
                className="ck-pressable inline-flex items-center gap-1.5 px-3.5 py-1.5 rounded-full text-[12px] font-medium cursor-pointer"
                style={{
                  background: "var(--ck-accent-container)",
                  color: "var(--ck-on-accent-container)",
                }}
              >
                <ExternalLink size={12} />
                <span>{t("action.open_default", lang)}</span>
              </button>
            )}
          </div>
        ) : (
          <div
            className="inline-flex items-center justify-center overflow-hidden"
            style={{
              ...(showCheckerboard ? CHECKERBOARD_STYLE : {}),
              borderRadius: cornerRadius,
              transform: `translate3d(${pan.x}px, ${pan.y}px, 0) scale(${stageZoom})`,
              transformOrigin: "center center",
              transition: isDragging ? "none" : "transform 140ms cubic-bezier(0.22, 1, 0.36, 1)",
              willChange: isDragging || isZoomed ? "transform" : undefined,
              boxShadow:
                stageZoom > 1.5
                  ? "0 8px 24px rgba(0, 0, 0, 0.06)"
                  : "0 12px 32px rgba(0, 0, 0, 0.08), 0 2px 6px rgba(0, 0, 0, 0.04)",
              border: "1px solid var(--ck-outline-variant)",
            }}
          >
            <img
              ref={imgRef}
              src={src}
              alt={path}
              decoding="async"
              draggable={false}
              onLoad={(e) => {
                const im = e.currentTarget;
                setImgLoadFailed(false);
                if (im.naturalWidth > 0 && im.naturalHeight > 0) {
                  setNaturalSize({ w: im.naturalWidth, h: im.naturalHeight });
                }
              }}
              onError={() => {
                if (!useShellFallback && shellThumbnailDataUrl && src !== shellThumbnailDataUrl) {
                  setUseShellFallback(true);
                } else {
                  setImgLoadFailed(true);
                }
              }}
              className="object-contain block"
              style={{
                maxWidth: maxImgW ? `${maxImgW}px` : "100%",
                maxHeight: maxImgH ? `${maxImgH}px` : "100%",
              }}
            />
          </div>
        )}
      </div>

      {/* Hover-only Bottom-Left EXIF / Animated Info Capsule (quiet at rest so gallery stays pure) */}
      {!compact && stageCaptionParts.length > 0 && (
        <div
          className={`pointer-events-none absolute left-5 ${floatBottomClass} z-20 max-w-[320px] ck-floating-glass rounded-full px-2.5 py-1 inline-flex items-center gap-1.5 font-mono-ck text-[11px]`}
          style={{
            color: "var(--ck-on-surface-variant)",
            opacity: showFloatingControls ? 1 : 0,
            transform: showFloatingControls ? "scale(1)" : "scale(0.96)",
            transformOrigin: "bottom left",
            transition:
              "opacity 180ms cubic-bezier(0.22, 1, 0.36, 1), transform 180ms cubic-bezier(0.22, 1, 0.36, 1)",
          }}
          title={stageCaptionParts.join(" · ")}
        >
          <Camera size={12} className="shrink-0" style={{ color: "var(--ck-accent)" }} />
          <span className="truncate">{stageCaptionParts.join(" · ")}</span>
        </div>
      )}

      {/* 1:1 macOS Floating Liquid Glass Zoom Capsule (bottom-right, reveals on hover or when zoomed) */}
      {!compact && !imgLoadFailed && (
        <div
          onMouseEnter={() => setIsZoomControlHovered(true)}
          onMouseLeave={() => setIsZoomControlHovered(false)}
          className={`absolute right-5 ${floatBottomClass} z-20 ck-floating-glass rounded-full px-1.5 py-[5px] inline-flex items-center gap-0.5`}
          style={{
            opacity: showFloatingControls ? 1 : 0,
            transform: showFloatingControls ? "scale(1)" : "scale(0.96)",
            transformOrigin: "bottom right",
            pointerEvents: showFloatingControls ? "auto" : "none",
            transition:
              "opacity 180ms cubic-bezier(0.22, 1, 0.36, 1), transform 180ms cubic-bezier(0.22, 1, 0.36, 1)",
          }}
        >
          <button
            type="button"
            onClick={(e) => {
              e.currentTarget.blur();
              setStageZoom(stageZoom / 1.25);
            }}
            disabled={stageZoom <= 0.26}
            title="Ctrl+-"
            aria-label="Zoom out"
            className="w-6 h-6 rounded-full flex items-center justify-center hover:bg-[var(--ck-hover-fill)] disabled:opacity-35 cursor-pointer"
            style={{ color: "var(--ck-on-surface-variant)" }}
          >
            <Minus size={12} strokeWidth={2.2} />
          </button>

          <button
            type="button"
            onClick={(e) => {
              e.currentTarget.blur();
              toggleFitOrOneToOne();
            }}
            className="ck-pressable px-2 h-6 rounded-full text-[11px] font-mono-ck font-semibold inline-flex items-center justify-center cursor-pointer tabular-nums"
            style={{
              background: isZoomed ? "var(--ck-accent-container)" : "transparent",
              color: isZoomed ? "var(--ck-on-accent-container)" : "var(--ck-on-surface)",
            }}
            title={`${t("preview.fit", lang)} / ${t("preview.actual_size", lang)} (Space)`}
          >
            {isOneToOne
              ? "1:1"
              : isZoomed
                ? `${Math.round(stageZoom * 100)}%`
                : t("preview.fit", lang)}
          </button>

          <button
            type="button"
            onClick={(e) => {
              e.currentTarget.blur();
              setStageZoom(stageZoom * 1.25);
            }}
            disabled={stageZoom >= 15.9}
            title="Ctrl++"
            aria-label="Zoom in"
            className="w-6 h-6 rounded-full flex items-center justify-center hover:bg-[var(--ck-hover-fill)] disabled:opacity-35 cursor-pointer"
            style={{ color: "var(--ck-on-surface-variant)" }}
          >
            <Plus size={12} strokeWidth={2.2} />
          </button>
        </div>
      )}
    </div>
  );
};
