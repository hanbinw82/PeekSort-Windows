import React, { useEffect, useRef, useState } from "react";
import { Folder, HardDrive } from "lucide-react";
import { PhysicalKeycap } from "./DesignPrimitives";
import { formatBytes, t, tf } from "../i18n";
import type { AppLanguage, ScanProgress } from "../types/peeksort";

interface FileScanStageProps {
  sourceTitle: string;
  progress: ScanProgress | null;
  isFullDiskMode?: boolean;
  isOverlay?: boolean;
  language: AppLanguage;
  onCancel?: () => void;
}

const ORBITAL_NODES: Array<{ radius: number; angle: number; green: boolean }> = [
  { radius: 0.74, angle: 0.55, green: false },
  { radius: 0.52, angle: 1.72, green: true },
  { radius: 0.82, angle: 2.68, green: false },
  { radius: 0.6, angle: 3.84, green: false },
  { radius: 0.76, angle: 4.92, green: true },
  { radius: 0.46, angle: 5.78, green: false },
];

const DEFAULT_RADAR_PALETTE = {
  isDark: false,
  accent: "#2563EB",
  success: "#167930",
  outline: "#D4D4D8",
  outlineVariant: "#E4E4E7",
};

function readRadarPalette() {
  if (typeof window === "undefined") return DEFAULT_RADAR_PALETTE;
  const root = document.documentElement;
  const style = getComputedStyle(root);
  return {
    isDark: root.classList.contains("dark"),
    accent: style.getPropertyValue("--ck-accent").trim() || DEFAULT_RADAR_PALETTE.accent,
    success: style.getPropertyValue("--ck-success").trim() || DEFAULT_RADAR_PALETTE.success,
    outline: style.getPropertyValue("--ck-outline").trim() || DEFAULT_RADAR_PALETTE.outline,
    outlineVariant:
      style.getPropertyValue("--ck-outline-variant").trim() ||
      DEFAULT_RADAR_PALETTE.outlineVariant,
  };
}

/**
 * 1:1 port of macOS FileScanStageView.swift:
 * - 60fps concentric precision optical radar (60 ticks, dashed/hairline rings, crosshairs,
 *   cobalt sweep cone, sharp leading laser + tip bead, orbital blips with expanding ripple rings)
 * - Elevated 54px center core disc with HardDrive / Folder icon + breathing halo
 * - 2px indeterminate cobalt light beam
 * - Twin monospaced counters (value on top, label below) + newest-at-top 3-line trail feed with dots + Esc cancel pill
 */
export const FileScanStage: React.FC<FileScanStageProps> = ({
  sourceTitle,
  progress,
  isFullDiskMode = false,
  isOverlay = false,
  language,
  onCancel,
}) => {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const paletteRef = useRef(DEFAULT_RADAR_PALETTE);
  const staticRedrawRef = useRef<(() => void) | null>(null);
  const [reduceMotion, setReduceMotion] = useState(
    () =>
      typeof window !== "undefined" &&
      window.matchMedia("(prefers-reduced-motion: reduce)").matches
  );

  useEffect(() => {
    const mq = window.matchMedia("(prefers-reduced-motion: reduce)");
    const listener = (e: MediaQueryListEvent) => setReduceMotion(e.matches);
    mq.addEventListener("change", listener);
    return () => mq.removeEventListener("change", listener);
  }, []);

  // Cache CSS radar tokens on mount + theme class changes (avoids 60fps getComputedStyle)
  useEffect(() => {
    paletteRef.current = readRadarPalette();
    if (typeof MutationObserver === "undefined") return;
    const observer = new MutationObserver(() => {
      paletteRef.current = readRadarPalette();
      staticRedrawRef.current?.();
    });
    observer.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["class"],
    });
    return () => observer.disconnect();
  }, []);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    let rafId = 0;
    const t0 = performance.now();

    const draw = (now: number) => {
      const size = 196;
      const dpr = window.devicePixelRatio || 1;
      if (canvas.width !== size * dpr) {
        canvas.width = size * dpr;
        canvas.height = size * dpr;
      }

      ctx.save();
      ctx.scale(dpr, dpr);
      ctx.clearRect(0, 0, size, size);

      const { isDark, accent, success, outline, outlineVariant } = paletteRef.current;

      const elapsed = (now - t0) / 1000;
      const sweep = reduceMotion ? -Math.PI / 4 : (elapsed * 2.15) % (Math.PI * 2);
      const cx = size / 2;
      const cy = size / 2;
      const maxR = size * 0.47;

      // 60 outer mechanical dial ticks
      for (let i = 0; i < 60; i++) {
        const angle = (i / 60) * Math.PI * 2;
        const isMajor = i % 5 === 0;
        let diff = (sweep - angle) % (Math.PI * 2);
        if (diff < 0) diff += Math.PI * 2;
        const highlight = reduceMotion ? 0 : Math.max(0, 1 - diff / 1.15);
        const rIn = maxR - (isMajor ? 6.5 : 3.5);

        ctx.beginPath();
        ctx.moveTo(cx + Math.cos(angle) * rIn, cy + Math.sin(angle) * rIn);
        ctx.lineTo(cx + Math.cos(angle) * maxR, cy + Math.sin(angle) * maxR);
        ctx.lineWidth = isMajor ? 1.25 : 0.85;
        ctx.lineCap = "round";
        ctx.strokeStyle = highlight > 0.15 ? accent : outline;
        ctx.globalAlpha =
          highlight > 0.15
            ? 0.25 + highlight * 0.65
            : isMajor
              ? isDark
                ? 0.55
                : 0.72
              : isDark
                ? 0.28
                : 0.42;
        ctx.stroke();
      }
      ctx.globalAlpha = 1;

      // Mid dashed ring + inner hairline ring
      ctx.save();
      ctx.setLineDash([3, 4]);
      ctx.beginPath();
      ctx.arc(cx, cy, maxR * 0.72, 0, Math.PI * 2);
      ctx.strokeStyle = outlineVariant;
      ctx.globalAlpha = isDark ? 0.75 : 0.95;
      ctx.lineWidth = 1;
      ctx.stroke();
      ctx.restore();

      ctx.beginPath();
      ctx.arc(cx, cy, maxR * 0.46, 0, Math.PI * 2);
      ctx.strokeStyle = outlineVariant;
      ctx.globalAlpha = isDark ? 0.65 : 0.85;
      ctx.lineWidth = 1;
      ctx.stroke();

      // Precision alignment crosshairs
      const crossInset = 34;
      const crossOut = maxR - 10;
      ctx.beginPath();
      ctx.moveTo(cx - crossOut, cy);
      ctx.lineTo(cx - crossInset, cy);
      ctx.moveTo(cx + crossInset, cy);
      ctx.lineTo(cx + crossOut, cy);
      ctx.moveTo(cx, cy - crossOut);
      ctx.lineTo(cx, cy - crossInset);
      ctx.moveTo(cx, cy + crossInset);
      ctx.lineTo(cx, cy + crossOut);
      ctx.strokeStyle = outlineVariant;
      ctx.globalAlpha = isDark ? 0.42 : 0.65;
      ctx.lineWidth = 0.75;
      ctx.stroke();

      if (!reduceMotion) {
        // Cobalt trailing optical sweep cone
        const sectorSpan = Math.PI * 0.52;
        const sweepRadius = maxR - 8;
        const steps = 22;
        for (let s = 0; s < steps; s++) {
          const a0 = sweep - (sectorSpan * s) / steps;
          const a1 = sweep - (sectorSpan * (s + 1)) / steps;
          ctx.beginPath();
          ctx.moveTo(cx, cy);
          ctx.arc(cx, cy, sweepRadius, a1, a0);
          ctx.closePath();
          ctx.fillStyle = accent;
          const falloff = Math.pow(1 - s / steps, 1.5);
          ctx.globalAlpha = falloff * (isDark ? 0.2 : 0.14);
          ctx.fill();
        }

        // Sharp leading laser ray
        const rayStartX = cx + Math.cos(sweep) * 28;
        const rayStartY = cy + Math.sin(sweep) * 28;
        const rayEndX = cx + Math.cos(sweep) * sweepRadius;
        const rayEndY = cy + Math.sin(sweep) * sweepRadius;
        const rayGrad = ctx.createLinearGradient(rayStartX, rayStartY, rayEndX, rayEndY);
        rayGrad.addColorStop(0, "transparent");
        rayGrad.addColorStop(1, accent);
        ctx.globalAlpha = 0.88;
        ctx.beginPath();
        ctx.moveTo(rayStartX, rayStartY);
        ctx.lineTo(rayEndX, rayEndY);
        ctx.strokeStyle = rayGrad;
        ctx.lineWidth = 1.5;
        ctx.lineCap = "round";
        ctx.stroke();

        // Bright micro-bead at ray tip
        ctx.globalAlpha = 1;
        ctx.beginPath();
        ctx.arc(rayEndX, rayEndY, 2.5, 0, Math.PI * 2);
        ctx.fillStyle = accent;
        ctx.fill();
      }

      // Orbital discovery blips with expanding ripple rings
      for (const node of ORBITAL_NODES) {
        let diff = (sweep - node.angle) % (Math.PI * 2);
        if (diff < 0) diff += Math.PI * 2;
        const decayWindow = 2.4;
        if (diff >= decayWindow) continue;
        const prog = diff / decayWindow;
        const alpha = Math.pow(1 - prog, 1.8);
        const nx = cx + Math.cos(node.angle) * (maxR * node.radius);
        const ny = cy + Math.sin(node.angle) * (maxR * node.radius);
        const dotColor = node.green ? success : accent;

        // Expanding ripple ring
        const rippleR = 3 + prog * 11;
        ctx.beginPath();
        ctx.arc(nx, ny, rippleR, 0, Math.PI * 2);
        ctx.strokeStyle = dotColor;
        ctx.globalAlpha = alpha * 0.45;
        ctx.lineWidth = 1;
        ctx.stroke();

        // Core glowing dot
        ctx.beginPath();
        ctx.arc(nx, ny, 2.6, 0, Math.PI * 2);
        ctx.fillStyle = dotColor;
        ctx.globalAlpha = Math.min(1, alpha * 1.15);
        ctx.fill();
      }

      ctx.restore();
      if (!reduceMotion && !document.hidden) {
        rafId = requestAnimationFrame(draw);
      } else {
        rafId = 0;
      }
    };

    const onVisibilityChange = () => {
      if (reduceMotion) return;
      if (document.hidden) {
        if (rafId) {
          cancelAnimationFrame(rafId);
          rafId = 0;
        }
      } else if (!rafId) {
        rafId = requestAnimationFrame(draw);
      }
    };

    staticRedrawRef.current = reduceMotion ? () => draw(performance.now()) : null;
    document.addEventListener("visibilitychange", onVisibilityChange);
    if (!document.hidden || reduceMotion) {
      rafId = requestAnimationFrame(draw);
    }
    return () => {
      staticRedrawRef.current = null;
      document.removeEventListener("visibilitychange", onVisibilityChange);
      if (rafId) cancelAnimationFrame(rafId);
    };
  }, [reduceMotion]);

  const scannedItems = progress?.scannedItems ?? 0;
  const scannedBytes = progress?.scannedBytes ?? 0;
  const currentRootName = progress?.currentRootName ?? "";
  // Newest at top (1:1 macOS FileScanStageView.swift:403-417)
  const rawTrail = progress?.recentTrail ?? [];
  const newestTrail = [...rawTrail].reverse().slice(0, 3);

  const inner = (
    <div
      className={`flex flex-col items-center justify-center px-9 ${
        isOverlay ? "py-8 rounded-[20px] ck-floating-glass" : "py-10 pb-[68px]"
      }`}
    >
      {/* Precision Optical Radar + Elevated Center Core Disc */}
      <div className="relative w-[196px] h-[196px] flex items-center justify-center">
        <canvas ref={canvasRef} width={196} height={196} className="w-[196px] h-[196px]" />

        {/* Center elevated disc (54px) with halo & drive/folder icon */}
        <div
          className="absolute w-[66px] h-[66px] rounded-full pointer-events-none"
          style={{
            background: "color-mix(in srgb, var(--ck-accent) 9%, transparent)",
          }}
        />
        <div
          className="absolute w-[54px] h-[54px] rounded-full flex items-center justify-center pointer-events-none"
          style={{
            background: "var(--ck-surface-container)",
            border: "1px solid var(--ck-outline-variant)",
            boxShadow: "0 4px 12px rgba(0, 0, 0, 0.08)",
            color: "var(--ck-accent)",
          }}
        >
          {isFullDiskMode ? <HardDrive size={19} /> : <Folder size={19} />}
        </div>
      </div>

      {/* Title */}
      <h3
        className="mt-6 text-[15px] font-semibold max-w-[360px] truncate"
        style={{ color: "var(--ck-on-surface)" }}
      >
        {tf("win.scanning_title", [sourceTitle], language)}
      </h3>

      {/* 2px cobalt indeterminate beam */}
      <div
        className="mt-2.5 w-[184px] h-[2px] rounded-full overflow-hidden relative"
        style={{ background: "var(--ck-surface-container-high)" }}
      >
        <div
          className="ck-beam-slide absolute inset-y-0 left-0 w-[38%] rounded-full"
          style={{
            background:
              "linear-gradient(90deg, color-mix(in srgb, var(--ck-accent) 15%, transparent), var(--ck-accent), color-mix(in srgb, var(--ck-accent) 15%, transparent))",
          }}
        />
      </div>

      {/* Twin monospaced counters (value on top, label below — 1:1 macOS) */}
      <div className="mt-[22px] flex items-center">
        <div className="min-w-[118px] px-3 flex flex-col items-center gap-[3px]">
          <span
            className="font-mono-ck text-[20px] font-semibold leading-tight tabular-nums"
            style={{ color: "var(--ck-on-surface)" }}
          >
            {scannedItems.toLocaleString()}
          </span>
          <span className="text-[11px] font-medium" style={{ color: "var(--ck-on-surface-muted)" }}>
            {t("win.scanned_files", language)}
          </span>
        </div>

        <div className="w-[1px] h-7" style={{ background: "var(--ck-outline-variant)" }} />

        <div className="min-w-[132px] px-3 flex flex-col items-center gap-[3px]">
          <span
            className="font-mono-ck text-[20px] font-semibold leading-tight tabular-nums"
            style={{ color: "var(--ck-on-surface)" }}
          >
            {formatBytes(scannedBytes)}
          </span>
          <span className="text-[11px] font-medium" style={{ color: "var(--ck-on-surface-muted)" }}>
            {t("win.scanned_volume", language)}
          </span>
        </div>
      </div>

      {/* 3-line newest-at-top live trail feed with dot indicators */}
      <div className="mt-5 w-[340px] h-[56px] flex flex-col items-center justify-start gap-1 overflow-hidden">
        {newestTrail.length === 0 ? (
          <div className="flex items-center gap-1.5 max-w-full">
            <span
              className="w-[5px] h-[5px] rounded-full shrink-0"
              style={{ background: "color-mix(in srgb, var(--ck-accent) 75%, transparent)" }}
            />
            <span
              className="font-mono-ck text-[11px] truncate"
              style={{ color: "var(--ck-on-surface-muted)" }}
            >
              {currentRootName || sourceTitle}
            </span>
          </div>
        ) : (
          newestTrail.map((name, idx) => {
            const opacity = idx === 0 ? 0.85 : idx === 1 ? 0.45 : 0.22;
            return (
              <div
                key={`${idx}-${name}`}
                className="flex items-center gap-1.5 max-w-full"
                style={{ opacity }}
              >
                <span
                  className="rounded-full shrink-0"
                  style={{
                    width: idx === 0 ? "4.5px" : "3.5px",
                    height: idx === 0 ? "4.5px" : "3.5px",
                    background: idx === 0 ? "var(--ck-accent)" : "var(--ck-outline)",
                  }}
                />
                <span
                  className="font-mono-ck text-[11px] truncate"
                  style={{
                    color: idx === 0 ? "var(--ck-on-surface-variant)" : "var(--ck-on-surface-muted)",
                  }}
                >
                  {name}
                </span>
              </div>
            );
          })
        )}
      </div>

      {onCancel && (
        <button
          type="button"
          onClick={onCancel}
          title={`${t("win.cancel_scan", language)} (Esc)`}
          aria-label={t("win.cancel_scan", language)}
          className="ck-pressable mt-3.5 inline-flex items-center gap-2 px-3 py-1.5 rounded-full text-[11px] font-medium cursor-pointer"
          style={{
            background: "var(--ck-surface)",
            color: "var(--ck-on-surface-variant)",
            border: "1px solid var(--ck-outline-variant)",
          }}
        >
          <span>{t("win.cancel_scan", language)}</span>
          <PhysicalKeycap label="Esc" variant="surface" size="xs" />
        </button>
      )}
    </div>
  );

  return (
    <div
      className="w-full h-full flex items-center justify-center"
      style={{
        background: isOverlay
          ? "color-mix(in srgb, var(--ck-surface-container) 50%, transparent)"
          : "var(--ck-surface-container)",
      }}
    >
      {inner}
    </div>
  );
};
