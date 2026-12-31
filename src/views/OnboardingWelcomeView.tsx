import React, { useEffect, useRef, useState } from "react";
import { ArrowRight, CheckCircle2, Circle, Eye } from "lucide-react";
import { PeekSortAppLogo } from "../components/DesignPrimitives";
import { handleWindowDragMouseDown } from "../components/WindowTitleBar";
import { useWorkbenchStore } from "../store/workbenchStore";
import { t } from "../i18n";
import psdArtwork from "../assets/onboarding/onboarding_psd.jpg";
import pptxArtwork from "../assets/onboarding/onboarding_pptx.jpg";
import photoArtwork from "../assets/onboarding/onboarding_photo.jpg";
import videoArtwork from "../assets/onboarding/onboarding_video.jpg";

/**
 * Gemini Design x Restrained Graphite & Cobalt Interactive Onboarding Screen (1:1 with macOS):
 * - Borderless top bar (naked logo wordmark + single floating glass Skip Esc pill)
 * - Architectural centered headline + single-line safety & speed subheadline
 * - 3-layer stacked interactive live preview stage with 4 bespoke generated artworks
 *   and animated format-specific side panels (PSD layers, PPTX slides, similar photo strip, video filmstrip)
 * - Opening idle auto-demo (D -> Toast -> Z spring restore) that yields immediately on user interaction
 * - 4 compact physical mechanical keycaps (D / M / Z / Down) + single Cobalt Blue primary CTA + offline promise
 */
export const OnboardingWelcomeView: React.FC<{ isDark: boolean }> = ({ isDark }) => {
  const settings = useWorkbenchStore((s) => s.settings);
  const sampleIdx = useWorkbenchStore((s) => s.onboardingSampleIndex);
  const flyDir = useWorkbenchStore((s) => s.onboardingFlyDirection);
  const pressedKey = useWorkbenchStore((s) => s.onboardingPressedKey);
  const toastKey = useWorkbenchStore((s) => s.onboardingToastKey);
  const toastTone = useWorkbenchStore((s) => s.onboardingToastTone);
  const demoAction = useWorkbenchStore((s) => s.onboardingDemoAction);
  const completeOnboarding = useWorkbenchStore((s) => s.completeOnboarding);
  const closeOnboardingOverlay = useWorkbenchStore((s) => s.closeOnboardingOverlay);

  const [hoveredKey, setHoveredKey] = useState<string | null>(null);
  const [mousePressedKey, setMousePressedKey] = useState<string | null>(null);
  const [activeLayerRow, setActiveLayerRow] = useState(0);
  const [playheadPct, setPlayheadPct] = useState(24);
  const autoDemoStartedRef = useRef(false);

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

  // Ambient micro-motion for PSD layer highlight & video timeline playhead
  useEffect(() => {
    if (reduceMotion) return;
    const timer = window.setInterval(() => {
      setActiveLayerRow((r) => (r + 1) % 8);
      setPlayheadPct((p) => (p + 14 > 86 ? 16 : p + 14));
    }, 1200);
    return () => window.clearInterval(timer);
  }, [reduceMotion]);

  // Opening auto-demo: D -> Undo toast -> Z spring restore (yields immediately on user input)
  useEffect(() => {
    if (reduceMotion || autoDemoStartedRef.current) return;
    autoDemoStartedRef.current = true;
    const t1 = window.setTimeout(() => {
      const s = useWorkbenchStore.getState();
      if (!s.onboardingUserInteracted) {
        s.onboardingDemoAction("trash", true);
      }
    }, 1500);
    const t2 = window.setTimeout(() => {
      const s = useWorkbenchStore.getState();
      if (!s.onboardingUserInteracted) {
        s.onboardingDemoAction("undo", true);
      }
    }, 3250);
    return () => {
      window.clearTimeout(t1);
      window.clearTimeout(t2);
    };
  }, [reduceMotion]);

  const lang = settings.languageCode;

  const dismissOrStart = () => {
    if (settings.hasCompletedOnboarding) {
      closeOnboardingOverlay();
    } else {
      void completeOnboarding();
    }
  };

  const samples = [
    {
      kind: "psd" as const,
      name: t("onboarding.s1.name", lang),
      sub: t("onboarding.s1.sub", lang),
      artwork: psdArtwork,
    },
    {
      kind: "pptx" as const,
      name: t("onboarding.s2.name", lang),
      sub: t("onboarding.s2.sub", lang),
      artwork: pptxArtwork,
    },
    {
      kind: "photo" as const,
      name: t("onboarding.s3.name", lang),
      sub: t("onboarding.s3.sub", lang),
      artwork: photoArtwork,
    },
    {
      kind: "video" as const,
      name: t("onboarding.s4.name", lang),
      sub: t("onboarding.s4.sub", lang),
      artwork: videoArtwork,
    },
  ];

  const active = samples[sampleIdx % samples.length];

  const toastDotColor =
    toastTone === "danger"
      ? "var(--ck-danger)"
      : toastTone === "success"
        ? "var(--ck-success)"
        : "var(--ck-accent)";

  const activeCardBorder =
    flyDir < 0
      ? "color-mix(in srgb, var(--ck-danger) 45%, transparent)"
      : flyDir > 0
        ? "color-mix(in srgb, var(--ck-accent) 45%, transparent)"
        : "var(--ck-outline-variant)";

  const renderCompactKeycap = (opts: {
    keyLabel: string;
    label: string;
    dotColor?: string;
    onClick: () => void;
  }) => {
    const isPressed = mousePressedKey === opts.keyLabel || pressedKey === opts.keyLabel;
    const isHovered = hoveredKey === opts.keyLabel;
    const borderColor =
      isPressed || isHovered
        ? opts.dotColor
          ? `color-mix(in srgb, ${opts.dotColor} 60%, transparent)`
          : "var(--ck-outline)"
        : "var(--ck-outline)";

    return (
      <div key={opts.keyLabel} className="flex flex-col items-center gap-[8px] min-w-[60px]">
        <button
          type="button"
          onClick={opts.onClick}
          onMouseEnter={() => setHoveredKey(opts.keyLabel)}
          onMouseLeave={() => {
            setHoveredKey((cur) => (cur === opts.keyLabel ? null : cur));
            setMousePressedKey((cur) => (cur === opts.keyLabel ? null : cur));
          }}
          onMouseDown={() => setMousePressedKey(opts.keyLabel)}
          onMouseUp={() => setMousePressedKey(null)}
          className="relative w-[54px] h-[54px] rounded-[11px] flex items-stretch justify-stretch cursor-pointer select-none"
          style={{
            paddingTop: isPressed ? "5px" : "3px",
            paddingBottom: isPressed ? "5px" : "8px",
            paddingLeft: "4px",
            paddingRight: "4px",
            background: isDark
              ? "linear-gradient(180deg, var(--ck-surface-container-high) 0%, var(--ck-surface) 100%)"
              : "linear-gradient(180deg, #ECECEF 0%, #D9D9DF 100%)",
            border: `1px solid ${borderColor}`,
            boxShadow: isPressed
              ? "0 1px 2px rgba(0,0,0,0.06)"
              : isDark
                ? "0 3px 8px rgba(0,0,0,0.45), 0 1px 2px rgba(0,0,0,0.35)"
                : "0 3px 7px rgba(0,0,0,0.12), 0 1px 2px rgba(0,0,0,0.09)",
            transform: !reduceMotion && isPressed ? "translateY(1px)" : "translateY(0)",
            transition: reduceMotion
              ? "none"
              : "transform 80ms ease-out, box-shadow 80ms ease-out, padding 80ms ease-out, border-color 120ms ease",
          }}
        >
          <span
            className="relative w-full h-full rounded-[8px] flex items-center justify-center"
            style={{
              background: isDark
                ? "linear-gradient(180deg, var(--ck-surface-container-high) 0%, var(--ck-surface-container) 100%)"
                : isHovered && !isPressed
                  ? "linear-gradient(180deg, #FFFFFF 0%, #F1F1F4 100%)"
                  : "linear-gradient(180deg, #FFFFFF 0%, #F5F5F7 100%)",
              border: isDark
                ? "1px solid rgba(255,255,255,0.10)"
                : "1px solid rgba(255,255,255,0.92)",
              boxShadow: isDark
                ? "inset 0 1px 0 rgba(255,255,255,0.12), 0 1px 2px rgba(0,0,0,0.30)"
                : "inset 0 1px 0 rgba(255,255,255,1), 0 1px 2px rgba(0,0,0,0.08)",
            }}
          >
            <span
              className="text-[17px] font-medium leading-none"
              style={{ color: "var(--ck-on-surface)" }}
            >
              {opts.keyLabel}
            </span>
            {opts.dotColor && (
              <span
                className="absolute top-[5px] right-[5px] w-[6px] h-[6px] rounded-full"
                style={{ background: opts.dotColor }}
              />
            )}
          </span>
        </button>
        <span
          className="text-[12px] leading-[16px] truncate max-w-[84px]"
          style={{ color: "var(--ck-on-surface-variant)" }}
        >
          {opts.label}
        </span>
      </div>
    );
  };

  const renderSampleVisual = () => {
    if (active.kind === "psd") {
      return (
        <div className="flex flex-1 min-h-0">
          <div className="flex-1 p-3.5 min-w-0">
            <img
              src={active.artwork}
              alt=""
              draggable={false}
              className="w-full h-full object-cover rounded-[8px]"
              style={{ border: "1px solid var(--ck-outline-variant)" }}
            />
          </div>
          <div className="w-[1px] shrink-0" style={{ background: "var(--ck-outline-variant)" }} />
          <div className="w-[244px] shrink-0 flex flex-col">
            {[0, 1, 2, 3, 4, 5, 6, 7].map((idx) => {
              const highlighted = activeLayerRow % 8 === idx;
              return (
                <div
                  key={idx}
                  className="flex-1 flex items-center gap-2.5 px-3.5"
                  style={{
                    background: highlighted
                      ? "color-mix(in srgb, var(--ck-accent-container) 60%, transparent)"
                      : "transparent",
                    borderBottom:
                      idx < 7
                        ? "1px solid color-mix(in srgb, var(--ck-outline-variant) 55%, transparent)"
                        : "none",
                    transition: reduceMotion ? "none" : "background-color 200ms ease-out",
                  }}
                >
                  <span
                    className="w-[11px] h-[11px] rounded-[3px] flex items-center justify-center shrink-0"
                    style={{
                      border: `1px solid ${highlighted ? "var(--ck-accent)" : "var(--ck-outline)"}`,
                    }}
                  >
                    {highlighted && (
                      <span
                        className="w-[5px] h-[5px] rounded-[1px]"
                        style={{ background: "var(--ck-accent)" }}
                      />
                    )}
                  </span>
                  <span
                    className="w-[20px] h-[15px] rounded-[3px] shrink-0 relative overflow-hidden flex items-center justify-center"
                    style={{
                      backgroundImage:
                        "linear-gradient(45deg, rgba(0,0,0,0.08) 25%, transparent 25%), linear-gradient(-45deg, rgba(0,0,0,0.08) 25%, transparent 25%), linear-gradient(45deg, transparent 75%, rgba(0,0,0,0.08) 75%), linear-gradient(-45deg, transparent 75%, rgba(0,0,0,0.08) 75%)",
                      backgroundSize: "8px 8px",
                      backgroundPosition: "0 0, 0 4px, 4px -4px, -4px 0",
                      backgroundColor: isDark ? "#27272A" : "#FFFFFF",
                      border: "1px solid var(--ck-outline-variant)",
                    }}
                  >
                    {idx === 0 && (
                      <span
                        className="w-[14px] h-[9px] rounded-[2px]"
                        style={{ background: "var(--ck-primary)" }}
                      />
                    )}
                    {idx === 2 && (
                      <span
                        className="w-[7px] h-[7px] rounded-[2px]"
                        style={{ background: "var(--ck-primary)", opacity: 0.85 }}
                      />
                    )}
                    {(idx === 3 || idx === 4) && (
                      <span
                        className="w-[6px] h-[6px] rounded-full"
                        style={{ background: "var(--ck-accent)", opacity: 0.75 }}
                      />
                    )}
                  </span>
                  <span
                    className="h-[6px] rounded-[3px]"
                    style={{
                      width: idx % 3 === 0 ? "92px" : idx % 2 === 0 ? "68px" : "80px",
                      background: highlighted
                        ? "color-mix(in srgb, var(--ck-on-surface) 26%, transparent)"
                        : "var(--ck-outline-variant)",
                    }}
                  />
                  <Eye
                    size={11}
                    className="ml-auto shrink-0"
                    style={{
                      color: highlighted ? "var(--ck-on-surface-variant)" : "var(--ck-on-surface-muted)",
                      opacity: highlighted ? 1 : 0.75,
                    }}
                  />
                </div>
              );
            })}
          </div>
        </div>
      );
    }

    if (active.kind === "pptx") {
      return (
        <div className="flex flex-1 min-h-0">
          <div className="flex-1 p-3.5 min-w-0">
            <img
              src={active.artwork}
              alt=""
              draggable={false}
              className="w-full h-full object-cover rounded-[8px]"
              style={{ border: "1px solid var(--ck-outline-variant)" }}
            />
          </div>
          <div className="w-[1px] shrink-0" style={{ background: "var(--ck-outline-variant)" }} />
          <div className="w-[168px] shrink-0 px-3 py-3.5 flex flex-col justify-center gap-2">
            {[0, 1, 2].map((idx) => {
              const current = activeLayerRow % 3 === idx;
              return (
                <div key={idx} className="flex items-center gap-1.5">
                  <span
                    className="font-mono-ck tabular-nums text-[11px] w-[14px] text-right shrink-0"
                    style={{
                      color: current ? "var(--ck-accent)" : "var(--ck-on-surface-muted)",
                    }}
                  >
                    {idx + 1}
                  </span>
                  <div
                    className="flex-1 h-[54px] rounded-[6px] p-[7px] flex flex-col gap-[5px]"
                    style={{
                      background: "var(--ck-surface)",
                      border: current
                        ? "2px solid var(--ck-accent)"
                        : "1px solid var(--ck-outline-variant)",
                      transition: reduceMotion ? "none" : "border-color 200ms ease-out",
                    }}
                  >
                    <span
                      className="h-[5px] rounded-[2px]"
                      style={{
                        width: idx === 0 ? "46px" : "34px",
                        background: current
                          ? "var(--ck-accent)"
                          : "color-mix(in srgb, var(--ck-on-surface-muted) 35%, transparent)",
                      }}
                    />
                    <div className="flex gap-1 flex-1">
                      <span
                        className="flex-1 rounded-[2px]"
                        style={{ background: "var(--ck-outline-variant)" }}
                      />
                      <span
                        className="flex-1 rounded-[2px]"
                        style={{
                          background: current
                            ? "var(--ck-accent-container)"
                            : "color-mix(in srgb, var(--ck-outline-variant) 70%, transparent)",
                        }}
                      />
                    </div>
                  </div>
                </div>
              );
            })}
          </div>
        </div>
      );
    }

    if (active.kind === "photo") {
      return (
        <div className="flex flex-1 min-h-0">
          <div className="flex-1 p-3.5 min-w-0">
            <img
              src={active.artwork}
              alt=""
              draggable={false}
              className="w-full h-full object-cover rounded-[8px]"
              style={{ border: "1px solid var(--ck-outline-variant)" }}
            />
          </div>
          <div className="w-[1px] shrink-0" style={{ background: "var(--ck-outline-variant)" }} />
          <div className="w-[186px] shrink-0 p-3 flex flex-col justify-center gap-2">
            {[0, 1, 2].map((idx) => {
              const best = idx === 0;
              return (
                <div
                  key={idx}
                  className="flex items-center gap-2 p-1.5 rounded-[8px]"
                  style={{
                    background: best
                      ? "color-mix(in srgb, var(--ck-success-container) 70%, transparent)"
                      : "transparent",
                  }}
                >
                  <img
                    src={active.artwork}
                    alt=""
                    draggable={false}
                    className="w-[56px] h-[40px] object-cover rounded-[5px] shrink-0"
                    style={{
                      opacity: best ? 1 : 0.65,
                      border: best
                        ? "2px solid var(--ck-success)"
                        : "1px solid var(--ck-outline-variant)",
                    }}
                  />
                  <div className="flex flex-col gap-1 flex-1 min-w-0">
                    <span
                      className="h-[6px] w-[50px] rounded-[2px]"
                      style={{
                        background: best
                          ? "color-mix(in srgb, var(--ck-on-surface) 32%, transparent)"
                          : "var(--ck-outline-variant)",
                      }}
                    />
                    <span
                      className="h-[5px] w-[34px] rounded-[2px]"
                      style={{ background: "var(--ck-outline-variant)" }}
                    />
                  </div>
                  {best ? (
                    <CheckCircle2 size={13} style={{ color: "var(--ck-success)" }} />
                  ) : (
                    <Circle size={13} style={{ color: "var(--ck-outline)" }} />
                  )}
                </div>
              );
            })}
          </div>
        </div>
      );
    }

    // Video frame + animated filmstrip scrubber
    return (
      <div className="flex flex-col flex-1 min-h-0 p-3.5 gap-2.5">
        <div className="flex-1 min-h-0">
          <img
            src={active.artwork}
            alt=""
            draggable={false}
            className="w-full h-full object-cover rounded-[8px]"
            style={{ border: "1px solid var(--ck-outline-variant)" }}
          />
        </div>
        <div
          className="relative h-[30px] rounded-[6px] overflow-hidden flex gap-[3px]"
          style={{ border: "1px solid var(--ck-outline-variant)" }}
        >
          {[0, 1, 2, 3, 4, 5].map((f) => (
            <img
              key={f}
              src={active.artwork}
              alt=""
              draggable={false}
              className="flex-1 h-full object-cover"
              style={{ opacity: f % 2 === 0 ? 0.68 : 0.84 }}
            />
          ))}
          <span
            className="absolute top-0 bottom-0 w-[3px] rounded-[2px]"
            style={{
              left: `${playheadPct}%`,
              background: "var(--ck-accent)",
              boxShadow: "0 0 8px color-mix(in srgb, var(--ck-accent) 55%, transparent)",
              transition: reduceMotion ? "none" : "left 850ms cubic-bezier(0.22, 1, 0.36, 1)",
            }}
          />
        </div>
      </div>
    );
  };

  return (
    <div
      className="fixed inset-0 z-40 flex flex-col justify-between overflow-hidden"
      style={{
        background: `radial-gradient(circle at 50% 44%, color-mix(in srgb, var(--ck-accent) ${isDark ? "10%" : "6%"}, transparent), transparent 56%), var(--ck-surface)`,
      }}
    >
      {/* Borderless top header bar with crisp 1px divider */}
      <div
        data-tauri-drag-region
        onMouseDown={handleWindowDragMouseDown}
        className="flex items-center justify-between pl-8 pr-[144px] h-[52px] shrink-0 select-none"
        style={{
          background: `color-mix(in srgb, var(--ck-surface-window-bar) ${isDark ? "65%" : "85%"}, transparent)`,
          borderBottom: "1px solid color-mix(in srgb, var(--ck-outline-variant) 85%, transparent)",
        }}
      >
        <div className="inline-flex items-center gap-2">
          <PeekSortAppLogo size={22} dark={isDark} />
          <span
            className="text-[15px] font-semibold tracking-tight"
            style={{ color: "var(--ck-on-surface)" }}
          >
            PeekSort
          </span>
        </div>

        <button
          type="button"
          onClick={dismissOrStart}
          className="ck-pressable inline-flex items-center gap-2 px-3 py-1.5 rounded-[8px] text-[13px] font-medium cursor-pointer"
          style={{
            color: "var(--ck-on-surface)",
            background: `color-mix(in srgb, var(--ck-surface-container) ${isDark ? "55%" : "78%"}, transparent)`,
            border: "1px solid color-mix(in srgb, var(--ck-outline) 85%, transparent)",
          }}
        >
          <span>
            {settings.hasCompletedOnboarding ? t("common.close", lang) : t("common.skip", lang)}
          </span>
          <span
            className="font-mono-ck text-[12px]"
            style={{ color: "var(--ck-on-surface-muted)" }}
          >
            Esc
          </span>
        </button>
      </div>

      {/* Center: Single clear headline (zero subhead clutter) + 3-layer live preview stage */}
      <div className="flex flex-col items-center px-8">
        <h1
          className="text-[38px] font-bold tracking-tight text-center leading-[1.2] max-w-[780px]"
          style={{ color: "var(--ck-on-surface)" }}
        >
          {t("onboarding.headline", lang).replace(/\n/g, " ")}
        </h1>

        {/* 3-layer stacked interactive stage */}
        <div className="relative w-full max-w-[740px] h-[342px] mt-8">
          {/* Depth Card 2 */}
          <div
            className="absolute inset-x-[26px] h-[324px] rounded-[12px]"
            style={{
              top: flyDir === 0 ? "18px" : "10px",
              background: `color-mix(in srgb, var(--ck-surface-container) ${isDark ? "42%" : "62%"}, transparent)`,
              border: "1px solid color-mix(in srgb, var(--ck-outline-variant) 85%, transparent)",
              transition: reduceMotion ? "none" : "top 240ms cubic-bezier(0.22, 1, 0.36, 1)",
            }}
          />

          {/* Depth Card 1 */}
          <div
            className="absolute inset-x-[13px] h-[324px] rounded-[12px]"
            style={{
              top: flyDir === 0 ? "9px" : "4px",
              background: `color-mix(in srgb, var(--ck-surface-container) ${isDark ? "72%" : "86%"}, transparent)`,
              border: "1px solid var(--ck-outline-variant)",
              boxShadow: isDark ? "0 4px 12px rgba(0,0,0,0.25)" : "0 4px 10px rgba(0,0,0,0.05)",
              transition: reduceMotion ? "none" : "top 240ms cubic-bezier(0.22, 1, 0.36, 1)",
            }}
          />

          {/* Active Front Card (Opaque Calm Surface) */}
          <div
            className="absolute inset-x-0 top-0 h-[324px] rounded-[12px] flex flex-col overflow-hidden"
            style={{
              background: "var(--ck-surface-container)",
              border: `1px solid ${activeCardBorder}`,
              boxShadow: isDark
                ? "0 12px 32px rgba(0,0,0,0.42)"
                : "0 12px 28px rgba(0,0,0,0.085)",
              transform: reduceMotion
                ? "none"
                : `translateX(${flyDir * 116}px) rotate(${flyDir * 4}deg) scale(${flyDir === 0 ? 1 : 0.94})`,
              opacity: flyDir === 0 ? 1 : 0,
              transition: reduceMotion
                ? "opacity 140ms ease-out"
                : "transform 240ms cubic-bezier(0.22, 1, 0.36, 1), opacity 200ms ease-out, border-color 140ms ease",
            }}
          >
            {/* Clean typographic header (zero floating badge) */}
            <div className="flex items-center justify-between gap-3 px-[18px] py-3 shrink-0">
              <span
                className="font-mono-ck text-[13px] font-semibold truncate"
                style={{ color: "var(--ck-on-surface)" }}
              >
                {active.name}
              </span>
              <span
                className="text-[12px] tabular-nums shrink-0"
                style={{ color: "var(--ck-on-surface-variant)" }}
              >
                {active.sub}
              </span>
            </div>
            <div className="h-[1px] shrink-0" style={{ background: "var(--ck-outline-variant)" }} />
            {renderSampleVisual()}
          </div>

          {/* Floating Dark Graphite Undo Toast */}
          {toastKey && (
            <div
              className="absolute left-1/2 bottom-[-2px] -translate-x-1/2 inline-flex items-center gap-2 px-4 py-2 rounded-[8px] pointer-events-none"
              style={{
                background: "var(--ck-primary)",
                color: "var(--ck-on-primary)",
                boxShadow: "0 8px 20px rgba(0,0,0,0.24)",
              }}
            >
              <span
                className="w-[7px] h-[7px] rounded-full shrink-0"
                style={{ background: toastDotColor }}
              />
              <span className="text-[13px] font-medium whitespace-nowrap">
                {t(toastKey, lang)}
              </span>
            </div>
          )}
        </div>
      </div>

      {/* Bottom: 4 compact mechanical keycaps + single Cobalt CTA + quiet offline line */}
      <div className="flex flex-col items-center gap-4 px-8 pb-7">
        <div className="flex items-start justify-center gap-4">
          {renderCompactKeycap({
            keyLabel: "D",
            label: t("onboarding.key.trash_short", lang),
            dotColor: "var(--ck-danger)",
            onClick: () => demoAction("trash"),
          })}
          {renderCompactKeycap({
            keyLabel: "M",
            label: t("onboarding.key.move", lang),
            dotColor: "var(--ck-accent)",
            onClick: () => demoAction("move"),
          })}
          {renderCompactKeycap({
            keyLabel: "Z",
            label: t("onboarding.key.undo", lang),
            dotColor: "var(--ck-success)",
            onClick: () => demoAction("undo"),
          })}
          {renderCompactKeycap({
            keyLabel: "↓",
            label: t("onboarding.key.next_short", lang),
            onClick: () => demoAction("next"),
          })}
        </div>

        <div className="flex flex-col items-center gap-2.5">
          <button
            type="button"
            onClick={dismissOrStart}
            onMouseEnter={() => setHoveredKey("Enter")}
            onMouseLeave={() => {
              setHoveredKey((cur) => (cur === "Enter" ? null : cur));
              setMousePressedKey((cur) => (cur === "Enter" ? null : cur));
            }}
            onMouseDown={() => setMousePressedKey("Enter")}
            onMouseUp={() => setMousePressedKey(null)}
            className="inline-flex items-center gap-3 px-6 h-[40px] rounded-[8px] cursor-pointer select-none"
            style={{
              background:
                hoveredKey === "Enter" && mousePressedKey !== "Enter"
                  ? "color-mix(in srgb, var(--ck-accent) 92%, white)"
                  : "var(--ck-accent)",
              color: "var(--ck-on-accent)",
              boxShadow:
                mousePressedKey === "Enter"
                  ? "0 3px 8px color-mix(in srgb, var(--ck-accent) 14%, transparent)"
                  : "0 6px 14px color-mix(in srgb, var(--ck-accent) 22%, transparent)",
              transform: !reduceMotion && mousePressedKey === "Enter" ? "scale(0.985)" : "scale(1)",
              transition: reduceMotion
                ? "none"
                : "transform 80ms ease-out, box-shadow 80ms ease-out, background-color 120ms ease",
            }}
          >
            <span className="text-[15px] font-semibold">
              {t("onboarding.key.start", lang)}
            </span>
            <span className="inline-flex items-center gap-1 font-mono-ck text-[12px] opacity-85">
              <span>Enter</span>
              <ArrowRight size={13} />
            </span>
          </button>

          <p className="text-[12px] leading-[18px]" style={{ color: "var(--ck-on-surface-muted)" }}>
            {t("onboarding.privacy_line", lang)}
          </p>
        </div>
      </div>
    </div>
  );
};
