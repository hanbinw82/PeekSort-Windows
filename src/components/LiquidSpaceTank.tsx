import React, { useEffect, useRef, useState } from "react";
import { formatBytes, t, tf } from "../i18n";
import type { AppLanguage } from "../types/peeksort";

interface LiquidSpaceTankProps {
  freedBytes: number;
  totalBytes: number;
  trashedCount: number;
  totalItemCount?: number;
  isTrashActive: boolean;
  surgeSeq: number;
  lastDeltaBytes: number;
  language: AppLanguage;
  onClick: () => void;
}

const BUBBLE_SPECS = [
  { left: "22%", size: 5, bottomOffset: 10, delayMs: 0 },
  { left: "38%", size: 7, bottomOffset: 16, delayMs: 55 },
  { left: "56%", size: 4, bottomOffset: 22, delayMs: 110 },
  { left: "72%", size: 6, bottomOffset: 10, delayMs: 35 },
  { left: "84%", size: 5, bottomOffset: 16, delayMs: 85 },
];

const DEFAULT_TANK_PALETTE = {
  waveBack: "rgba(16,185,129,0.16)",
  waveTop: "rgba(52,211,153,0.22)",
  waveBottom: "rgba(5,150,105,0.32)",
  topLine: "rgba(5,150,105,0.55)",
};

function readTankPalette() {
  if (typeof window === "undefined") return DEFAULT_TANK_PALETTE;
  const style = getComputedStyle(document.documentElement);
  return {
    waveBack: style.getPropertyValue("--ck-tank-wave-back").trim() || DEFAULT_TANK_PALETTE.waveBack,
    waveTop:
      style.getPropertyValue("--ck-tank-wave-front-top").trim() || DEFAULT_TANK_PALETTE.waveTop,
    waveBottom:
      style.getPropertyValue("--ck-tank-wave-front-bottom").trim() ||
      DEFAULT_TANK_PALETTE.waveBottom,
    topLine:
      style.getPropertyValue("--ck-tank-wave-top-line").trim() || DEFAULT_TANK_PALETTE.topLine,
  };
}

/**
 * 1:1 port of macOS LiquidSpaceTankView.swift:
 * - Dual out-of-phase emerald waves (normal 6.0s / 4.2s, surge 1.8s / 1.3s)
 * - Elastic bump (420ms, without remounting canvas!), 5 rising bubbles (900ms), +XX MB floating delta pill (1100ms)
 * - Reduced-motion static fill fallback, right-edge 3 tick marks, total item count & hover chevron nudge
 */
export const LiquidSpaceTank: React.FC<LiquidSpaceTankProps> = ({
  freedBytes,
  totalBytes,
  trashedCount,
  totalItemCount,
  isTrashActive,
  surgeSeq,
  lastDeltaBytes,
  language,
  onClick,
}) => {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const paletteRef = useRef(DEFAULT_TANK_PALETTE);
  const [isHovered, setIsHovered] = useState(false);
  const [isSurging, setIsSurging] = useState(false);
  const [isBumping, setIsBumping] = useState(false);
  const [bubbleWaveId, setBubbleWaveId] = useState(0);
  const [showBubbles, setShowBubbles] = useState(false);
  const [deltaPill, setDeltaPill] = useState<{ key: number; text: string } | null>(null);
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

  // Cache CSS wave tokens on mount + theme class changes (avoids 60fps getComputedStyle)
  useEffect(() => {
    paletteRef.current = readTankPalette();
    if (typeof MutationObserver === "undefined") return;
    const observer = new MutationObserver(() => {
      paletteRef.current = readTankPalette();
    });
    observer.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["class"],
    });
    return () => observer.disconnect();
  }, []);

  const freedPercent = totalBytes > 0 && freedBytes > 0 ? Math.min(1, freedBytes / totalBytes) : 0;
  const visualFill = freedBytes > 0 ? Math.min(0.92, Math.max(0.22, freedPercent * 1.15)) : 0;

  useEffect(() => {
    if (surgeSeq === 0) return;
    setIsSurging(true);
    if (!reduceMotion) {
      setIsBumping(false);
      // Force reflow-free re-trigger next animation frame without remounting canvas
      const raf = window.requestAnimationFrame(() => setIsBumping(true));
      setShowBubbles(true);
      setBubbleWaveId(surgeSeq);
      const tBump = window.setTimeout(() => setIsBumping(false), 450);
      const tBubbles = window.setTimeout(() => setShowBubbles(false), 1050);
      const tSurge = window.setTimeout(() => setIsSurging(false), 1200);
      if (lastDeltaBytes > 0) {
        setDeltaPill({ key: surgeSeq, text: `+${formatBytes(lastDeltaBytes)}` });
      }
      const tDelta = window.setTimeout(() => setDeltaPill(null), 1150);
      return () => {
        window.cancelAnimationFrame(raf);
        window.clearTimeout(tBump);
        window.clearTimeout(tBubbles);
        window.clearTimeout(tSurge);
        window.clearTimeout(tDelta);
      };
    }

    if (lastDeltaBytes > 0) {
      setDeltaPill({ key: surgeSeq, text: `+${formatBytes(lastDeltaBytes)}` });
    }
    const t1 = window.setTimeout(() => setIsSurging(false), 1200);
    const t2 = window.setTimeout(() => setDeltaPill(null), 1150);
    return () => {
      window.clearTimeout(t1);
      window.clearTimeout(t2);
    };
  }, [surgeSeq, lastDeltaBytes, reduceMotion]);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas || visualFill <= 0 || reduceMotion) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    let rafId = 0;
    const startTime = performance.now();

    const draw = (now: number) => {
      const dpr = window.devicePixelRatio || 1;
      const w = canvas.clientWidth;
      const h = canvas.clientHeight;
      if (w === 0 || h === 0) {
        rafId = requestAnimationFrame(draw);
        return;
      }
      if (canvas.width !== Math.round(w * dpr) || canvas.height !== Math.round(h * dpr)) {
        canvas.width = Math.round(w * dpr);
        canvas.height = Math.round(h * dpr);
      }

      ctx.save();
      ctx.scale(dpr, dpr);
      ctx.clearRect(0, 0, w, h);

      const { waveBack, waveTop, waveBottom, topLine } = paletteRef.current;

      const elapsed = (now - startTime) / 1000;
      const backPeriod = isSurging ? 1.8 : 6.0;
      const frontPeriod = isSurging ? 1.3 : 4.2;
      const backPhase = (elapsed / backPeriod) * Math.PI * 2;
      const frontPhase = -(elapsed / frontPeriod) * Math.PI * 2;

      const fillY = h * (1 - visualFill);
      const ampBack = isSurging ? 4.5 : 3.0;
      const ampFront = isSurging ? 5.0 : 3.5;

      // Back translucent emerald wave
      ctx.beginPath();
      ctx.moveTo(0, h);
      for (let x = 0; x <= w; x += 3) {
        const y = fillY - 4 + Math.sin((x / w) * Math.PI * 2 * 1.8 + backPhase) * ampBack;
        ctx.lineTo(x, y);
      }
      ctx.lineTo(w, h);
      ctx.closePath();
      ctx.fillStyle = waveBack;
      ctx.fill();

      // Front gradient wave
      ctx.beginPath();
      ctx.moveTo(0, h);
      for (let x = 0; x <= w; x += 3) {
        const y = fillY + Math.sin((x / w) * Math.PI * 2 * 2.0 + frontPhase) * ampFront;
        ctx.lineTo(x, y);
      }
      ctx.lineTo(w, h);
      ctx.closePath();
      const grad = ctx.createLinearGradient(0, fillY, 0, h);
      grad.addColorStop(0, waveTop);
      grad.addColorStop(1, waveBottom);
      ctx.fillStyle = grad;
      ctx.fill();

      // Surface highlight stroke
      ctx.beginPath();
      for (let x = 0; x <= w; x += 3) {
        const y = fillY + Math.sin((x / w) * Math.PI * 2 * 2.0 + frontPhase) * ampFront;
        if (x === 0) ctx.moveTo(x, y);
        else ctx.lineTo(x, y);
      }
      ctx.strokeStyle = topLine;
      ctx.lineWidth = 1.25;
      ctx.stroke();

      ctx.restore();
      if (!document.hidden) {
        rafId = requestAnimationFrame(draw);
      } else {
        rafId = 0;
      }
    };

    const onVisibilityChange = () => {
      if (document.hidden) {
        if (rafId) {
          cancelAnimationFrame(rafId);
          rafId = 0;
        }
      } else if (!rafId) {
        rafId = requestAnimationFrame(draw);
      }
    };

    document.addEventListener("visibilitychange", onVisibilityChange);
    if (!document.hidden) {
      rafId = requestAnimationFrame(draw);
    }
    return () => {
      document.removeEventListener("visibilitychange", onVisibilityChange);
      if (rafId) cancelAnimationFrame(rafId);
    };
  }, [visualFill, isSurging, reduceMotion]);

  const borderStyle = isTrashActive
    ? "1.5px solid color-mix(in srgb, var(--ck-danger) 75%, transparent)"
    : isHovered
      ? freedBytes > 0
        ? "1.25px solid color-mix(in srgb, var(--ck-success) 60%, transparent)"
        : "1.25px solid var(--ck-outline)"
      : freedBytes > 0
        ? "1px solid color-mix(in srgb, var(--ck-success) 28%, transparent)"
        : "1px solid var(--ck-outline-variant)";

  return (
    <button
      type="button"
      onClick={onClick}
      onMouseEnter={() => setIsHovered(true)}
      onMouseLeave={() => setIsHovered(false)}
      className={`ck-pressable relative w-full h-[108px] text-left overflow-hidden rounded-[16px] p-3.5 transition-all cursor-pointer flex flex-col justify-between ${
        isBumping ? "ck-tank-bump" : ""
      }`}
      style={{
        background:
          "linear-gradient(180deg, color-mix(in srgb, var(--ck-surface-container) 96%, transparent), color-mix(in srgb, var(--ck-surface) 88%, transparent))",
        border: borderStyle,
        boxShadow: isHovered
          ? "0 5px 16px rgba(0,0,0,0.09)"
          : "0 4px 14px rgba(0,0,0,0.05)",
      }}
      aria-label={`${t("action.trash", language)} (${trashedCount}) · ${formatBytes(freedBytes)}`}
    >
      {/* Dynamic dual wave canvas OR static reduced-motion fill */}
      {visualFill > 0 &&
        (reduceMotion ? (
          <div
            className="absolute inset-x-0 bottom-0 pointer-events-none"
            style={{
              height: `${Math.round(visualFill * 100)}%`,
              background:
                "linear-gradient(180deg, var(--ck-tank-wave-front-top), var(--ck-tank-wave-front-bottom))",
              borderTop: "1.25px solid var(--ck-tank-wave-top-line)",
            }}
          />
        ) : (
          <canvas
            ref={canvasRef}
            className="absolute inset-0 w-full h-full pointer-events-none"
          />
        ))}

      {/* Rising emerald bubbles layer (5 bubbles on surge) */}
      {showBubbles && !reduceMotion && (
        <div key={bubbleWaveId} className="absolute inset-0 pointer-events-none overflow-hidden">
          {BUBBLE_SPECS.map((b, idx) => (
            <span
              key={idx}
              className="ck-tank-bubble absolute rounded-full"
              style={{
                left: b.left,
                bottom: `${b.bottomOffset}px`,
                width: `${b.size}px`,
                height: `${b.size}px`,
                background: "var(--ck-tank-bubble)",
                animationDelay: `${b.delayMs}ms`,
              }}
            />
          ))}
        </div>
      )}

      {/* +XX MB float delta badge */}
      {deltaPill && (
        <span
          key={deltaPill.key}
          className="ck-float-delta font-mono-ck pointer-events-none absolute right-8 top-4 z-20 px-2 py-0.5 rounded-full text-[11px] font-semibold"
          style={{
            background: "color-mix(in srgb, var(--ck-success-container) 95%, transparent)",
            color: "var(--ck-success)",
          }}
        >
          {deltaPill.text}
        </span>
      )}

      {/* Right-side 3 gauge ticks */}
      <div className="pointer-events-none absolute right-2.5 top-3 bottom-3 flex flex-col justify-between items-end opacity-45">
        <span className="block w-1.5 h-[1px]" style={{ background: "var(--ck-on-surface-muted)" }} />
        <span className="block w-2.5 h-[1px]" style={{ background: "var(--ck-on-surface-muted)" }} />
        <span className="block w-1.5 h-[1px]" style={{ background: "var(--ck-on-surface-muted)" }} />
      </div>

      {/* Foreground metrics */}
      <div className="relative z-10 flex flex-col justify-between h-full pr-3">
        <div className="flex items-center justify-between gap-2">
          <span
            className="text-[11px] font-medium truncate"
            style={{ color: "var(--ck-on-surface-variant)" }}
          >
            {t("tank.title", language)}
          </span>
          <span
            className="font-mono-ck text-[11px] font-semibold px-1.5 py-0.5 rounded-[6px] shrink-0"
            style={{
              background:
                freedBytes > 0
                  ? "color-mix(in srgb, var(--ck-success-container) 92%, transparent)"
                  : "color-mix(in srgb, var(--ck-surface) 85%, transparent)",
              color:
                freedBytes > 0 ? "var(--ck-on-success-container)" : "var(--ck-on-surface-muted)",
              border:
                freedBytes > 0
                  ? "0.75px solid color-mix(in srgb, var(--ck-success) 25%, transparent)"
                  : "0.75px solid var(--ck-outline-variant)",
            }}
          >
            {Math.round(freedPercent * 100)}%
          </span>
        </div>

        <div
          className="font-mono-ck text-[22px] font-semibold tracking-tight leading-none tabular-nums"
          style={{
            color: freedBytes > 0 ? "var(--ck-on-success-container)" : "var(--ck-on-surface)",
          }}
        >
          {formatBytes(freedBytes)}
        </div>

        <div className="flex items-center justify-between text-[11px] pt-0.5">
          <span
            className="font-semibold inline-flex items-center gap-1 tabular-nums"
            style={{
              color: isTrashActive ? "var(--ck-danger)" : "var(--ck-on-surface)",
            }}
          >
            <span>
              {t("action.trash", language)} ({trashedCount})
            </span>
            <span
              className="inline-block transition-transform duration-150"
              style={{ transform: isHovered ? "translateX(2px)" : "translateX(0)" }}
            >
              ›
            </span>
          </span>

          {typeof totalItemCount === "number" && (
            <span
              className="font-mono-ck text-[11px] tabular-nums"
              style={{ color: "var(--ck-on-surface-muted)" }}
            >
              {tf("common.items_count", [totalItemCount], language)}
            </span>
          )}
        </div>
      </div>
    </button>
  );
};
