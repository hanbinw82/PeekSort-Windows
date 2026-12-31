import React, { useCallback, useEffect, useRef, useState } from "react";
import {
  AlertTriangle,
  ChevronLeft,
  ChevronRight,
  ExternalLink,
  Film,
  Loader2,
  Pause,
  Play,
  SkipForward,
  Sparkles,
  Volume2,
  VolumeX,
} from "lucide-react";
import type { VideoFallbackResult, VideoKeyframe } from "../../types/peeksort";
import { isTauriRuntime, tauriApi, toAssetUrl } from "../../services/tauriBridge";
import { useWorkbenchStore } from "../../store/workbenchStore";
import { formatDuration, t, tf } from "../../i18n";
import { CompactSegmentedToggle } from "./previewHelpers";

function tl(key: string, fallback: string, lang: Parameters<typeof t>[1]): string {
  const translated = t(key, lang);
  return translated === key ? fallback : translated;
}

const EMPTY_KEYFRAMES: VideoKeyframe[] = [];

/**
 * Explicitly halts decoding and drops Chromium/WebView2's local `asset://` range stream handle
 * so Windows never returns `ERROR_SHARING_VIOLATION` when deleting (`D`), archiving (`M`), or renaming (`F2`).
 */
function releaseMediaElement(el: HTMLMediaElement | null): void {
  if (!el) return;
  try {
    el.pause();
    el.removeAttribute("src");
    el.load();
  } catch {
    // ignore media reset errors on detached elements
  }
}

// MARK: - 1. Focus-Safe Video Preview Stage + 6-Card Filmstrip + Legacy Codec Storyboard/Proxy Fallback

export const VideoPreviewStage: React.FC<{
  path: string;
  durationSeconds: number;
  width?: number | null;
  height?: number | null;
  initialKeyframes?: VideoKeyframe[];
  shellThumbnailDataUrl?: string | null;
  compact?: boolean;
}> = ({
  path,
  durationSeconds,
  initialKeyframes = EMPTY_KEYFRAMES,
  shellThumbnailDataUrl,
  compact = false,
}) => {
  const lang = useWorkbenchStore((s) => s.settings.languageCode);
  const stageSignal = useWorkbenchStore((s) => s.stageSignal);
  const openActiveInDefaultApp = useWorkbenchStore((s) => s.openActiveInDefaultApp);
  const shouldReleaseMedia = useWorkbenchStore(
    (s) =>
      s.isPerformingBatchDiskAction ||
      s.isRenamingInline ||
      s.stageFlyState === "flyingToArchive"
  );

  const videoRef = useRef<HTMLVideoElement | null>(null);
  const trackRef = useRef<HTMLDivElement | null>(null);
  const sessionIdRef = useRef<string>(
    `vid-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`
  );
  const hasTranscodedRef = useRef(false);
  const unmountedRef = useRef(false);
  const lastHandledSignalSeqRef = useRef(stageSignal.seq);
  const fallbackRequestedForPathRef = useRef<string | null>(null);
  const activePathRef = useRef<string>(path);
  activePathRef.current = path;

  const [isPlaying, setIsPlaying] = useState(false);
  // Default muted on load (matches macOS WorkbenchStore.swift:455)
  const [isMuted, setIsMuted] = useState(true);
  const [currentTime, setCurrentTime] = useState(0);
  const [duration, setDuration] = useState(durationSeconds);
  const [originalDuration, setOriginalDuration] = useState(durationSeconds);
  const [isScrubbing, setIsScrubbing] = useState(false);
  const [hoverRatio, setHoverRatio] = useState<number | null>(null);
  const [keyframes, setKeyframes] = useState<VideoKeyframe[]>(initialKeyframes);
  const [videoError, setVideoError] = useState(false);

  // Tiered backend fallback state (Media Foundation / FFmpeg Storyboard / On-demand 60s Proxy)
  const [fallbackLoading, setFallbackLoading] = useState(false);
  const [fallbackResult, setFallbackResult] = useState<VideoFallbackResult | null>(null);
  const [activeKeyframeIdx, setActiveKeyframeIdx] = useState(0);
  const [proxyPath, setProxyPath] = useState<string | null>(null);
  const [proxyError, setProxyError] = useState<string | null>(null);
  const [isTranscoding, setIsTranscoding] = useState(false);
  const [preferStoryboard, setPreferStoryboard] = useState(false);
  const [readyMediaSrc, setReadyMediaSrc] = useState<string | undefined>(undefined);

  const activeMediaSrc = toAssetUrl(proxyPath ?? path);
  const isUsingProxy = Boolean(proxyPath);
  const inStoryboardMode = (videoError && !isUsingProxy) || (isUsingProxy && preferStoryboard);

  // Reset per-file state cleanly on path change & release previous video handle + temp proxy immediately
  useEffect(() => {
    lastHandledSignalSeqRef.current = useWorkbenchStore.getState().stageSignal.seq;
    fallbackRequestedForPathRef.current = null;
    releaseMediaElement(videoRef.current);
    if (hasTranscodedRef.current && isTauriRuntime()) {
      hasTranscodedRef.current = false;
      void tauriApi.cleanupVideoPreviewTemp(sessionIdRef.current).catch(() => {});
    }
    setIsPlaying(false);
    setCurrentTime(0);
    setDuration(durationSeconds);
    setOriginalDuration(durationSeconds);
    setKeyframes(initialKeyframes);
    setVideoError(false);
    setFallbackLoading(false);
    setFallbackResult(null);
    setActiveKeyframeIdx(0);
    setProxyPath(null);
    setProxyError(null);
    setIsTranscoding(false);
    setPreferStoryboard(false);
  }, [path, durationSeconds, initialKeyframes]);

  // Debounce attaching <video src> on rapid J/K switching, and immediately detach file handle before Delete/Archive/Rename
  useEffect(() => {
    if (shouldReleaseMedia || inStoryboardMode || !activeMediaSrc) {
      setReadyMediaSrc(undefined);
      releaseMediaElement(videoRef.current);
      setIsPlaying(false);
      return;
    }
    if (compact || isUsingProxy) {
      setReadyMediaSrc(activeMediaSrc);
      return;
    }
    setReadyMediaSrc(undefined);
    const timer = window.setTimeout(() => {
      setReadyMediaSrc(activeMediaSrc);
    }, 25);
    return () => {
      window.clearTimeout(timer);
    };
  }, [activeMediaSrc, shouldReleaseMedia, inStoryboardMode, compact, isUsingProxy]);

  // Cleanup <video> handle & any session-scoped transcoded video proxies on unmount
  useEffect(() => {
    unmountedRef.current = false;
    const sid = sessionIdRef.current;
    return () => {
      unmountedRef.current = true;
      releaseMediaElement(videoRef.current);
      if (hasTranscodedRef.current && isTauriRuntime()) {
        hasTranscodedRef.current = false;
        void tauriApi.cleanupVideoPreviewTemp(sid).catch(() => {});
      }
    };
  }, []);

  // Trigger tiered backend keyframe extraction (Media Foundation -> FFmpeg -> Shell) once per path.
  // Two-stage progressive load: fetch Frame 1 immediately (< 400 ms) so the stage renders under 1s,
  // then populate the full 6-frame storyboard in the background!
  const triggerBackendFallback = useCallback(
    (targetPath: string) => {
      if (!isTauriRuntime()) return;
      if (fallbackRequestedForPathRef.current === targetPath) return;
      fallbackRequestedForPathRef.current = targetPath;
      setFallbackLoading(true);

      const applyResult = (res: VideoFallbackResult, isFinal: boolean) => {
        if (activePathRef.current !== targetPath) return;
        setFallbackResult(res);
        if (isFinal) {
          setFallbackLoading(false);
        }
        if (res.durationSeconds > 0) {
          setDuration((prev) => (prev > 0 ? prev : res.durationSeconds));
          setOriginalDuration((prev) => (prev > 0 ? prev : res.durationSeconds));
        }
        if (res.keyframes.length > 0) {
          setKeyframes(res.keyframes);
          if (isFinal || res.keyframes.length === 1) {
            setActiveKeyframeIdx((prev) => Math.min(prev, res.keyframes.length - 1));
          }
          setFallbackLoading(false);
        }
        if (res.playableProxyPath) {
          setProxyPath(res.playableProxyPath);
          setVideoError(false);
        }
      };

      // Stage 1: Single instant frame (< 400 ms)
      void tauriApi
        .extractVideoKeyframes(targetPath, 1)
        .then((firstRes) => {
          if (activePathRef.current !== targetPath) return;
          applyResult(firstRes, compact);
          if (compact || firstRes.playableProxyPath) return;
          // Stage 2: Full 6-card storyboard in background
          void tauriApi
            .extractVideoKeyframes(targetPath, 6)
            .then((fullRes) => applyResult(fullRes, true))
            .catch(() => {
              if (activePathRef.current !== targetPath) return;
              setFallbackLoading(false);
            });
        })
        .catch(() => {
          if (activePathRef.current !== targetPath) return;
          setFallbackLoading(false);
        });
    },
    [compact]
  );

  // Fast 450 ms metadata watchdog for containers WebView2 may stall on (e.g. MKV/MOV/HEVC/ProRes):
  // kicks off backend 1st-frame extraction immediately so the user sees a visual frame in < 1 second!
  useEffect(() => {
    if (!readyMediaSrc || inStoryboardMode || isUsingProxy || shouldReleaseMedia) return;
    const targetPath = path;
    const watchdog = window.setTimeout(() => {
      if (activePathRef.current !== targetPath) return;
      const v = videoRef.current;
      if (v && (v.readyState < 1 || (v.readyState >= 1 && v.videoWidth === 0))) {
        triggerBackendFallback(targetPath);
      }
    }, 450);
    return () => {
      window.clearTimeout(watchdog);
    };
  }, [readyMediaSrc, inStoryboardMode, isUsingProxy, shouldReleaseMedia, path, triggerBackendFallback]);

  // On-demand 60s quick playback proxy generation via FFmpeg
  const handleGenerateQuickPlayback = useCallback(() => {
    if (!isTauriRuntime() || isTranscoding) return;
    const targetPath = path;
    const sid = sessionIdRef.current;
    hasTranscodedRef.current = true;
    setIsTranscoding(true);
    setProxyError(null);
    void tauriApi
      .transcodeVideoPreview(targetPath, sid)
      .then((outPath) => {
        if (unmountedRef.current) {
          void tauriApi.cleanupVideoPreviewTemp(sid).catch(() => {});
          return;
        }
        if (activePathRef.current !== targetPath) return;
        setProxyPath(outPath);
        setPreferStoryboard(false);
        setVideoError(false);
        setCurrentTime(0);
        setIsTranscoding(false);
      })
      .catch(() => {
        if (unmountedRef.current) {
          void tauriApi.cleanupVideoPreviewTemp(sid).catch(() => {});
          return;
        }
        if (activePathRef.current !== targetPath) return;
        setIsTranscoding(false);
        setProxyError(
          tl(
            "preview.quick_playback_failed",
            "Quick playback generation failed. Open in default app instead.",
            lang
          )
        );
      });
  }, [path, isTranscoding, lang]);

  const togglePlay = useCallback(() => {
    const v = videoRef.current;
    if (!v || inStoryboardMode || shouldReleaseMedia) return;
    if (!readyMediaSrc && activeMediaSrc) {
      setReadyMediaSrc(activeMediaSrc);
      v.src = activeMediaSrc;
    }
    if (v.paused) {
      void v.play().catch(() => {});
    } else {
      v.pause();
    }
  }, [inStoryboardMode, shouldReleaseMedia, readyMediaSrc, activeMediaSrc]);

  const toggleMute = useCallback(() => {
    setIsMuted((prev) => {
      const next = !prev;
      if (videoRef.current) videoRef.current.muted = next;
      return next;
    });
  }, []);

  const seekTo = useCallback(
    (targetSecs: number) => {
      const v = videoRef.current;
      const maxDur = (v && Number.isFinite(v.duration) && v.duration > 0 ? v.duration : duration) || 0;
      const clamped = Math.max(0, Math.min(maxDur, targetSecs));
      if (v) v.currentTime = clamped;
      setCurrentTime(clamped);
    },
    [duration]
  );

  const stepStoryboardFrame = useCallback(
    (delta: number) => {
      setActiveKeyframeIdx((prev) => {
        if (keyframes.length === 0) return 0;
        return (prev + delta + keyframes.length) % keyframes.length;
      });
    },
    [keyframes.length]
  );

  // Keyboard stage signals:
  // - Playable video: Space play/pause, ←/→ ±15s, Shift+←/→ ±30s
  // - Storyboard Inspector mode: ←/→ step through extracted keyframes smoothly
  useEffect(() => {
    if (stageSignal.seq === 0 || stageSignal.seq === lastHandledSignalSeqRef.current || compact) {
      return;
    }
    lastHandledSignalSeqRef.current = stageSignal.seq;
    if (inStoryboardMode) {
      if (keyframes.length > 1) {
        if (stageSignal.kind === "next" || stageSignal.kind === "nextFast") {
          stepStoryboardFrame(1);
        } else if (stageSignal.kind === "prev" || stageSignal.kind === "prevFast") {
          stepStoryboardFrame(-1);
        }
      }
      return;
    }

    const v = videoRef.current;
    if (!v) return;
    if (stageSignal.kind === "primary") {
      togglePlay();
    } else if (stageSignal.kind === "next") {
      seekTo(v.currentTime + 15);
    } else if (stageSignal.kind === "prev") {
      seekTo(v.currentTime - 15);
    } else if (stageSignal.kind === "nextFast") {
      seekTo(v.currentTime + 30);
    } else if (stageSignal.kind === "prevFast") {
      seekTo(v.currentTime - 30);
    }
  }, [stageSignal, compact, inStoryboardMode, keyframes.length, stepStoryboardFrame, togglePlay, seekTo]);

  // Ensure entering Storyboard mode always pauses video playback and resets play state
  useEffect(() => {
    if (inStoryboardMode) {
      videoRef.current?.pause();
      setIsPlaying(false);
    }
  }, [inStoryboardMode]);

  // `V` shortcut for Mute/Unmute (strictly guarded against all modals, popovers, rebinds & text inputs)
  useEffect(() => {
    if (compact) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.isComposing || e.keyCode === 229 || e.repeat) return;
      if (e.code !== "KeyV" || inStoryboardMode) return;
      if (e.metaKey || e.ctrlKey || e.altKey || e.shiftKey) return;
      const target = e.target as HTMLElement | null;
      const tag = target?.tagName;
      if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || target?.isContentEditable) return;
      const s = useWorkbenchStore.getState();
      if (
        s.isSettingsOpen ||
        s.isArchivePopoverOpen ||
        s.isScopePopoverOpen ||
        s.isTypeFilterPopoverOpen ||
        s.isHelpOverlayOpen ||
        s.isEmptyTrashSheetOpen ||
        s.isOnboardingOverlayOpen ||
        !s.settings.hasCompletedOnboarding ||
        s.isRenamingInline ||
        s.isSearchFocused ||
        s.isRebindingKey ||
        s.openLocalOverlayCount > 0 ||
        Boolean(s.pendingCloudTrashItems && s.pendingCloudTrashItems.length > 0) ||
        Boolean(s.comparisonState.isScalePopoverOpen)
      ) {
        return;
      }
      const isVBoundInMap = Object.values(s.settings.keyBindings.map).some(
        (k) => k.toLowerCase() === "v"
      );
      if (isVBoundInMap) return;
      e.preventDefault();
      toggleMute();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [compact, inStoryboardMode, toggleMute]);

  const computeTrackRatio = (clientX: number): number => {
    const rect = trackRef.current?.getBoundingClientRect();
    if (!rect || rect.width <= 0) return 0;
    return Math.max(0, Math.min(1, (clientX - rect.left) / rect.width));
  };

  const handleTrackPointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (duration <= 0) return;
    e.currentTarget.setPointerCapture(e.pointerId);
    setIsScrubbing(true);
    const ratio = computeTrackRatio(e.clientX);
    setHoverRatio(ratio);
    seekTo(ratio * duration);
  };

  const handleTrackPointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    const ratio = computeTrackRatio(e.clientX);
    setHoverRatio(ratio);
    if (isScrubbing && duration > 0) {
      seekTo(ratio * duration);
    }
  };

  const handleTrackPointerUp = (e: React.PointerEvent<HTMLDivElement>) => {
    if (!isScrubbing) return;
    try {
      e.currentTarget.releasePointerCapture(e.pointerId);
    } catch {
      // ignore if capture was already released
    }
    setIsScrubbing(false);
  };

  const progress = duration > 0 ? Math.max(0, Math.min(1, currentTime / duration)) : 0;
  const activeStoryboardFrame =
    keyframes.length > 0
      ? keyframes[Math.min(activeKeyframeIdx, keyframes.length - 1)]
      : null;

  const backendBadgeLabel = isUsingProxy
    ? tl("preview.quick_playback_badge", "60s Preview Proxy", lang)
    : fallbackResult?.decoderBackend === "mediaFoundation"
      ? tl("preview.backend_media_foundation", "Media Foundation", lang)
      : fallbackResult?.decoderBackend === "ffmpeg"
        ? tl("preview.backend_ffmpeg_storyboard", "FFmpeg Storyboard", lang)
        : null;

  const displayDuration = originalDuration > 0 ? originalDuration : duration;

  return (
    <div
      className={`w-full h-full flex flex-col overflow-hidden ${compact ? "" : "pb-[78px]"}`}
      style={{ background: "var(--ck-surface-container)" }}
    >
      {/* Full-Height Focus-Safe Video Canvas / Storyboard Inspector Stage (bottom clearance keeps scrubber above floating dock) */}
      <div className="flex-1 min-h-0 relative bg-black flex items-center justify-center overflow-hidden">
        {/* Whisper-light Top-Right Floating Overlay ONLY for fallback/proxy decoder modes */}
        {!compact && (backendBadgeLabel || (isUsingProxy && keyframes.length > 0)) && (
          <div className="absolute top-3 right-3 z-20 flex items-center gap-1.5">
            {backendBadgeLabel && (
              <span
                className="font-mono-ck text-[11px] font-medium px-2.5 py-1 rounded-full text-white/90"
                style={{
                  background: "rgba(9, 9, 11, 0.72)",
                  backdropFilter: "blur(10px)",
                  border: "1px solid rgba(255, 255, 255, 0.16)",
                }}
              >
                {backendBadgeLabel}
              </span>
            )}
            {isUsingProxy && keyframes.length > 0 && (
              <div
                className="inline-flex items-center rounded-full p-0.5 text-[11px] font-medium"
                style={{
                  background: "rgba(9, 9, 11, 0.72)",
                  backdropFilter: "blur(10px)",
                  border: "1px solid rgba(255, 255, 255, 0.16)",
                }}
              >
                <button
                  type="button"
                  onClick={() => setPreferStoryboard(false)}
                  className="px-2.5 py-0.5 rounded-full cursor-pointer transition-colors"
                  style={{
                    background: !preferStoryboard ? "rgba(255, 255, 255, 0.2)" : "transparent",
                    color: !preferStoryboard ? "#FFFFFF" : "rgba(255, 255, 255, 0.7)",
                  }}
                >
                  {t("preview.play", lang)}
                </button>
                <button
                  type="button"
                  onClick={() => {
                    videoRef.current?.pause();
                    setIsPlaying(false);
                    setPreferStoryboard(true);
                  }}
                  className="px-2.5 py-0.5 rounded-full cursor-pointer transition-colors"
                  style={{
                    background: preferStoryboard ? "rgba(255, 255, 255, 0.2)" : "transparent",
                    color: preferStoryboard ? "#FFFFFF" : "rgba(255, 255, 255, 0.7)",
                  }}
                >
                  {tl("preview.storyboard_mode", "Storyboard", lang)}
                </button>
              </div>
            )}
          </div>
        )}
        {inStoryboardMode ? (
          activeStoryboardFrame ? (
            /* Storyboard Inspector Mode (Media Foundation or FFmpeg extracted keyframes) */
            <>
              <img
                src={activeStoryboardFrame.dataUrl}
                alt={formatDuration(activeStoryboardFrame.timestampSeconds)}
                className="max-w-full max-h-full object-contain select-none"
                draggable={false}
              />

              {/* Subtle Top-Right Compact Badge in Comparison Mode */}
              {compact && backendBadgeLabel && (
                <div
                  className="absolute top-2.5 right-2.5 px-2 py-0.5 rounded-full font-mono-ck text-[10px] text-white/90"
                  style={{
                    background: "rgba(9,9,11,0.72)",
                    border: "1px solid rgba(255,255,255,0.16)",
                  }}
                >
                  {backendBadgeLabel}
                </div>
              )}

              {/* Storyboard Controls & Quick Transcode Overlay */}
              {!compact && (
                <div
                  className="absolute inset-x-0 bottom-0 px-6 pt-10 pb-3.5 flex flex-col gap-2"
                  style={{
                    background:
                      "linear-gradient(to top, rgba(0,0,0,0.84) 0%, rgba(0,0,0,0.42) 60%, transparent 100%)",
                  }}
                >
                  {proxyError && (
                    <div
                      className="self-start inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full text-[11px]"
                      style={{
                        background: "var(--ck-warning-container)",
                        color: "var(--ck-on-warning-container)",
                      }}
                    >
                      <AlertTriangle size={12} />
                      <span>{proxyError}</span>
                    </div>
                  )}

                  <div className="flex items-center justify-between gap-3 flex-wrap">
                    <div className="flex items-center gap-2">
                      {keyframes.length > 1 && (
                        <>
                          <button
                            type="button"
                            onClick={() => stepStoryboardFrame(-1)}
                            className="ck-pressable w-7 h-7 rounded-full flex items-center justify-center text-white cursor-pointer"
                            style={{
                              background: "rgba(255,255,255,0.16)",
                              border: "1px solid rgba(255,255,255,0.2)",
                            }}
                            aria-label="Previous keyframe"
                          >
                            <ChevronLeft size={14} />
                          </button>
                          <button
                            type="button"
                            onClick={() => stepStoryboardFrame(1)}
                            className="ck-pressable w-7 h-7 rounded-full flex items-center justify-center text-white cursor-pointer"
                            style={{
                              background: "rgba(255,255,255,0.16)",
                              border: "1px solid rgba(255,255,255,0.2)",
                            }}
                            aria-label="Next keyframe"
                          >
                            <ChevronRight size={14} />
                          </button>
                        </>
                      )}

                      <span className="font-mono-ck text-[12px] text-white/90 ml-1">
                        {Math.min(activeKeyframeIdx + 1, keyframes.length)} / {keyframes.length} ·{" "}
                        {formatDuration(activeStoryboardFrame.timestampSeconds)}
                        {displayDuration > 0 ? ` / ${formatDuration(displayDuration)}` : ""}
                      </span>
                    </div>

                    <div className="flex items-center gap-2 flex-wrap">
                      {isUsingProxy ? (
                        <button
                          type="button"
                          onClick={() => setPreferStoryboard(false)}
                          className="ck-pressable inline-flex items-center gap-1.5 px-3.5 py-1.5 rounded-full text-[12px] font-semibold cursor-pointer"
                          style={{
                            background: "var(--ck-accent)",
                            color: "var(--ck-on-accent)",
                          }}
                        >
                          <Play size={12.5} />
                          <span>{tl("preview.quick_playback_badge", "60s Preview Proxy", lang)}</span>
                        </button>
                      ) : (
                        fallbackResult?.ffmpegAvailable && (
                          <button
                            type="button"
                            disabled={isTranscoding}
                            onClick={handleGenerateQuickPlayback}
                            className="ck-pressable inline-flex items-center gap-1.5 px-3.5 py-1.5 rounded-full text-[12px] font-semibold cursor-pointer disabled:opacity-70"
                            style={{
                              background: "var(--ck-accent)",
                              color: "var(--ck-on-accent)",
                            }}
                          >
                            {isTranscoding ? (
                              <Loader2 size={12.5} className="animate-spin" />
                            ) : (
                              <Sparkles size={12.5} />
                            )}
                            <span>
                              {isTranscoding
                                ? tl(
                                    "preview.generating_quick_playback",
                                    "Generating quick playback…",
                                    lang
                                  )
                                : tl(
                                    "preview.quick_playback_60s",
                                    "Generate Quick Playback (60s)",
                                    lang
                                  )}
                            </span>
                          </button>
                        )
                      )}

                      <button
                        type="button"
                        onClick={() => void openActiveInDefaultApp(path)}
                        className="ck-pressable inline-flex items-center gap-1.5 px-3 py-1.5 rounded-full text-[12px] font-medium text-white cursor-pointer"
                        style={{
                          background: "rgba(255,255,255,0.16)",
                          border: "1px solid rgba(255,255,255,0.22)",
                        }}
                      >
                        <ExternalLink size={12} />
                        <span>{t("action.open_default", lang)}</span>
                      </button>
                    </div>
                  </div>
                </div>
              )}
            </>
          ) : (
            /* Shell Fallback / Keyframe Extraction Loading State */
            <div className="w-full h-full flex flex-col items-center justify-center gap-4 p-6 pb-20 text-center relative">
              {shellThumbnailDataUrl ? (
                <img
                  src={shellThumbnailDataUrl}
                  alt={path}
                  className="max-w-full max-h-[60%] object-contain rounded-[10px] shadow-md"
                  style={{ border: "1px solid rgba(255,255,255,0.16)" }}
                />
              ) : (
                <div
                  className="w-12 h-12 rounded-[14px] flex items-center justify-center"
                  style={{ background: "rgba(255,255,255,0.12)", color: "#FFFFFF" }}
                >
                  <Film size={24} />
                </div>
              )}

              {fallbackLoading ? (
                <div className="inline-flex items-center gap-2 text-[12px] font-mono-ck text-white/80">
                  <Loader2 size={14} className="animate-spin" />
                  <span>{tl("preview.extracting_keyframes", "Decoding video keyframes…", lang)}</span>
                </div>
              ) : (
                <p className="text-[13px] max-w-[380px] leading-relaxed text-white/80">
                  {t("preview.codec_unsupported", lang)}
                </p>
              )}

              {proxyError && (
                <div
                  className="inline-flex items-center gap-1.5 px-3 py-1 rounded-full text-[12px]"
                  style={{
                    background: "var(--ck-warning-container)",
                    color: "var(--ck-on-warning-container)",
                  }}
                >
                  <AlertTriangle size={12.5} />
                  <span>{proxyError}</span>
                </div>
              )}

              {!compact && (
                <div className="flex items-center justify-center gap-2.5 flex-wrap">
                  {fallbackResult?.ffmpegAvailable && (
                    <button
                      type="button"
                      disabled={isTranscoding}
                      onClick={handleGenerateQuickPlayback}
                      className="ck-pressable inline-flex items-center gap-1.5 px-4 py-1.5 rounded-full text-[12px] font-semibold cursor-pointer disabled:opacity-70"
                      style={{
                        background: "var(--ck-accent)",
                        color: "var(--ck-on-accent)",
                      }}
                    >
                      {isTranscoding ? (
                        <Loader2 size={12.5} className="animate-spin" />
                      ) : (
                        <Sparkles size={12.5} />
                      )}
                      <span>
                        {isTranscoding
                          ? tl("preview.generating_quick_playback", "Generating quick playback…", lang)
                          : tl("preview.quick_playback_60s", "Generate Quick Playback (60s)", lang)}
                      </span>
                    </button>
                  )}

                  <button
                    type="button"
                    onClick={() => void openActiveInDefaultApp(path)}
                    className="ck-pressable inline-flex items-center gap-1.5 px-4 py-1.5 rounded-full text-[12px] font-semibold cursor-pointer"
                    style={
                      fallbackResult?.ffmpegAvailable
                        ? {
                            background: "rgba(255,255,255,0.16)",
                            color: "#FFFFFF",
                            border: "1px solid rgba(255,255,255,0.22)",
                          }
                        : {
                            background: "var(--ck-accent)",
                            color: "var(--ck-on-accent)",
                          }
                    }
                  >
                    <ExternalLink size={12.5} />
                    <span>{t("action.open_default", lang)}</span>
                  </button>
                </div>
              )}
            </div>
          )
        ) : (
          <>
            <video
              ref={videoRef}
              src={readyMediaSrc}
              poster={shellThumbnailDataUrl ?? undefined}
              preload="metadata"
              muted={isMuted}
              playsInline
              tabIndex={-1}
              onClick={togglePlay}
              onLoadedMetadata={(e) => {
                const v = e.currentTarget;
                if (v.videoWidth === 0 || v.videoHeight === 0) {
                  // Audio-only container parse (e.g. HEVC/H.265 without Windows HEVC Extensions):
                  // trigger Media Foundation / FFmpeg storyboard fallback instead of showing a black box.
                  setIsPlaying(false);
                  if (!isUsingProxy) {
                    setVideoError(true);
                    triggerBackendFallback(path);
                  }
                  return;
                }
                setVideoError(false);
                if (Number.isFinite(v.duration) && v.duration > 0) {
                  setDuration(v.duration);
                  if (!isUsingProxy) {
                    setOriginalDuration(v.duration);
                  }
                }
              }}
              onError={() => {
                if (!readyMediaSrc || shouldReleaseMedia) return;
                setIsPlaying(false);
                if (isUsingProxy) {
                  // Proxy playback failed — revert cleanly back to Storyboard Inspector without infinite loop
                  setProxyPath(null);
                  setVideoError(true);
                  setProxyError(
                    tl(
                      "preview.quick_playback_failed",
                      "Quick playback generation failed. Open in default app instead.",
                      lang
                    )
                  );
                } else {
                  setVideoError(true);
                  triggerBackendFallback(path);
                }
              }}
              onTimeUpdate={(e) => {
                if (!isScrubbing) setCurrentTime(e.currentTarget.currentTime);
              }}
              onPlay={() => setIsPlaying(true)}
              onPause={() => setIsPlaying(false)}
              onEnded={() => {
                setIsPlaying(false);
                setCurrentTime(0);
              }}
              className="max-w-full max-h-full cursor-pointer"
            />

            {/* Custom Gradient Scrubber & Controls Overlay */}
            <div
              className="absolute inset-x-0 bottom-0 px-6 pt-8 pb-3.5 flex flex-col gap-2.5"
              style={{
                background:
                  "linear-gradient(to top, rgba(0,0,0,0.82) 0%, rgba(0,0,0,0.36) 60%, transparent 100%)",
              }}
            >
              {/* Interactive Drag Scrubber Track */}
              <div
                ref={trackRef}
                onPointerDown={handleTrackPointerDown}
                onPointerMove={handleTrackPointerMove}
                onPointerUp={handleTrackPointerUp}
                onPointerCancel={handleTrackPointerUp}
                onPointerLeave={() => {
                  if (!isScrubbing) setHoverRatio(null);
                }}
                className="relative h-5 flex items-center cursor-pointer select-none"
              >
                {/* Hover Timestamp Tooltip */}
                {hoverRatio !== null && duration > 0 && (
                  <div
                    className="pointer-events-none absolute -top-6 px-1.5 py-0.5 rounded-full font-mono-ck text-[11px] text-white"
                    style={{
                      background: "rgba(0,0,0,0.8)",
                      left: `clamp(24px, ${hoverRatio * 100}%, calc(100% - 24px))`,
                      transform: "translateX(-50%)",
                    }}
                  >
                    {formatDuration(hoverRatio * duration)}
                  </div>
                )}

                <div
                  className="w-full rounded-full relative overflow-hidden transition-all"
                  style={{
                    height: isScrubbing || hoverRatio !== null ? 7 : 5,
                    background: "rgba(255,255,255,0.25)",
                  }}
                >
                  {hoverRatio !== null && (
                    <div
                      className="absolute inset-y-0 left-0 rounded-full"
                      style={{
                        width: `${hoverRatio * 100}%`,
                        background: "rgba(255,255,255,0.32)",
                      }}
                    />
                  )}
                  <div
                    className="absolute inset-y-0 left-0 rounded-full"
                    style={{
                      width: `${progress * 100}%`,
                      background: "var(--ck-accent)",
                    }}
                  />
                </div>

                {(isScrubbing || hoverRatio !== null) && (
                  <div
                    className="pointer-events-none absolute w-3 h-3 rounded-full bg-white shadow"
                    style={{
                      left: `calc(${progress * 100}% - 6px)`,
                    }}
                  />
                )}
              </div>

              <div className="flex items-center justify-between gap-3">
                <div className="flex items-center gap-2">
                  <button
                    type="button"
                    onClick={(e) => {
                      e.currentTarget.blur();
                      togglePlay();
                    }}
                    className="inline-flex items-center gap-1.5 px-3 py-1 rounded-full text-[12px] font-semibold text-white cursor-pointer transition-colors"
                    style={{
                      background: "rgba(255,255,255,0.18)",
                      backdropFilter: "blur(10px)",
                      border: "1px solid rgba(255,255,255,0.22)",
                    }}
                  >
                    {isPlaying ? <Pause size={12} /> : <Play size={12} />}
                    <span>{isPlaying ? t("preview.pause", lang) : t("preview.play", lang)}</span>
                  </button>

                  <button
                    type="button"
                    onClick={(e) => {
                      e.currentTarget.blur();
                      toggleMute();
                    }}
                    title={`${isMuted ? t("preview.unmute", lang) : t("preview.mute", lang)} (V)`}
                    className="w-7 h-7 rounded-full flex items-center justify-center text-white cursor-pointer"
                    style={{
                      background: "rgba(255,255,255,0.16)",
                      border: "1px solid rgba(255,255,255,0.2)",
                    }}
                  >
                    {isMuted ? <VolumeX size={13} /> : <Volume2 size={13} />}
                  </button>

                  <span className="font-mono-ck text-[12px] text-white/90 ml-1">
                    {formatDuration(currentTime)} / {formatDuration(duration)}
                  </span>
                </div>
              </div>
            </div>
          </>
        )}
      </div>
    </div>
  );
};

// MARK: - 2. Audio Waveform Stage (Skip Leading Silence + Drag Scrub + Hover Playhead + 1.0×/1.5×/2.0×)

const AUDIO_RATES = [1.0, 1.5, 2.0] as const;

export const AudioPreviewStage: React.FC<{
  path: string;
  durationSeconds: number;
  waveformPeaks: number[];
  leadingSilenceSeconds: number;
  compact?: boolean;
}> = ({ path, durationSeconds, waveformPeaks, leadingSilenceSeconds, compact = false }) => {
  const lang = useWorkbenchStore((s) => s.settings.languageCode);
  const stageSignal = useWorkbenchStore((s) => s.stageSignal);
  const showToast = useWorkbenchStore((s) => s.showToast);
  const openActiveInDefaultApp = useWorkbenchStore((s) => s.openActiveInDefaultApp);
  const shouldReleaseMedia = useWorkbenchStore(
    (s) =>
      s.isPerformingBatchDiskAction ||
      s.isRenamingInline ||
      s.stageFlyState === "flyingToArchive"
  );

  const audioRef = useRef<HTMLAudioElement | null>(null);
  const waveRef = useRef<HTMLDivElement | null>(null);
  const lastHandledSignalSeqRef = useRef<number>(stageSignal.seq);

  const [isPlaying, setIsPlaying] = useState(false);
  const [currentTime, setCurrentTime] = useState(0);
  const [duration, setDuration] = useState(durationSeconds);
  const [rate, setRate] = useState<number>(1.0);
  const [isScrubbing, setIsScrubbing] = useState(false);
  const [hoverRatio, setHoverRatio] = useState<number | null>(null);
  const [audioError, setAudioError] = useState(false);
  const [readyAudioSrc, setReadyAudioSrc] = useState<string | undefined>(undefined);

  const rawAudioSrc = toAssetUrl(path);

  useEffect(() => {
    lastHandledSignalSeqRef.current = useWorkbenchStore.getState().stageSignal.seq;
    releaseMediaElement(audioRef.current);
    setIsPlaying(false);
    setCurrentTime(0);
    setDuration(durationSeconds);
    setRate(1.0);
    setAudioError(false);
  }, [path, durationSeconds]);

  // Debounce attaching <audio src> on rapid J/K switching & immediately release file handle before Delete/Archive/Rename
  useEffect(() => {
    if (shouldReleaseMedia || !rawAudioSrc) {
      setReadyAudioSrc(undefined);
      releaseMediaElement(audioRef.current);
      setIsPlaying(false);
      return;
    }
    if (compact) {
      setReadyAudioSrc(rawAudioSrc);
      return;
    }
    setReadyAudioSrc(undefined);
    const timer = window.setTimeout(() => {
      setReadyAudioSrc(rawAudioSrc);
    }, 80);
    return () => {
      window.clearTimeout(timer);
    };
  }, [rawAudioSrc, shouldReleaseMedia, compact]);

  // Always stop audio and drop OS file handle on unmount
  useEffect(() => {
    return () => {
      releaseMediaElement(audioRef.current);
    };
  }, []);

  const applyRate = useCallback(
    (nextRate: number, notify = false) => {
      setRate(nextRate);
      if (audioRef.current) {
        audioRef.current.playbackRate = nextRate;
      }
      if (notify) {
        showToast(tf("toast.audio_rate", [nextRate.toFixed(1)], lang), "neutral");
      }
    },
    [showToast, lang]
  );

  const togglePlay = useCallback(() => {
    const a = audioRef.current;
    if (!a || audioError || shouldReleaseMedia) return;
    if (!readyAudioSrc && rawAudioSrc) {
      setReadyAudioSrc(rawAudioSrc);
      a.src = rawAudioSrc;
    }
    a.playbackRate = rate;
    if (a.paused) {
      void a.play().catch(() => setAudioError(true));
    } else {
      a.pause();
    }
  }, [rate, audioError, shouldReleaseMedia, readyAudioSrc, rawAudioSrc]);

  useEffect(() => {
    if (
      stageSignal.seq === 0 ||
      stageSignal.seq === lastHandledSignalSeqRef.current ||
      compact
    ) {
      return;
    }
    lastHandledSignalSeqRef.current = stageSignal.seq;
    const a = audioRef.current;
    if (!a) return;
    if (stageSignal.kind === "primary") {
      togglePlay();
    } else if (stageSignal.kind === "next") {
      const idx = AUDIO_RATES.indexOf(rate as (typeof AUDIO_RATES)[number]);
      const next = AUDIO_RATES[((idx < 0 ? 0 : idx) + 1) % AUDIO_RATES.length];
      applyRate(next, true);
    } else if (stageSignal.kind === "prev") {
      const idx = AUDIO_RATES.indexOf(rate as (typeof AUDIO_RATES)[number]);
      const next = AUDIO_RATES[((idx < 0 ? 0 : idx) - 1 + AUDIO_RATES.length) % AUDIO_RATES.length];
      applyRate(next, true);
    }
  }, [stageSignal, rate, compact, togglePlay, applyRate]);

  const bars =
    waveformPeaks.length > 0
      ? waveformPeaks
      : Array.from({ length: 84 }, () => 0.25);
  const progress = duration > 0 ? Math.max(0, Math.min(1, currentTime / duration)) : 0;

  const ratioFromClientX = (clientX: number): number => {
    const rect = waveRef.current?.getBoundingClientRect();
    if (!rect || rect.width <= 0) return 0;
    return Math.max(0, Math.min(1, (clientX - rect.left) / rect.width));
  };

  const seekRatio = (ratio: number) => {
    if (duration <= 0) return;
    const target = ratio * duration;
    setCurrentTime(target);
    if (audioRef.current) {
      audioRef.current.currentTime = target;
    }
  };

  const handleWavePointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (duration <= 0) return;
    e.currentTarget.setPointerCapture(e.pointerId);
    setIsScrubbing(true);
    const ratio = ratioFromClientX(e.clientX);
    setHoverRatio(ratio);
    seekRatio(ratio);
  };

  const handleWavePointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    const ratio = ratioFromClientX(e.clientX);
    setHoverRatio(ratio);
    if (isScrubbing) seekRatio(ratio);
  };

  const handleWavePointerUp = (e: React.PointerEvent<HTMLDivElement>) => {
    if (!isScrubbing) return;
    try {
      e.currentTarget.releasePointerCapture(e.pointerId);
    } catch {
      // ignore if capture was already released
    }
    setIsScrubbing(false);
  };

  const skipLeadingSilence = () => {
    const a = audioRef.current;
    if (!a) return;
    const target = Math.min(duration || leadingSilenceSeconds, leadingSilenceSeconds);
    a.currentTime = target;
    setCurrentTime(target);
    a.playbackRate = rate;
    if (a.paused) {
      void a.play().catch(() => {});
    }
  };

  return (
    <div className="w-full h-full flex flex-col overflow-hidden">
      <div className={`flex-1 flex flex-col items-center justify-center ${compact ? "p-4" : "p-8 pb-24"}`}>
        <audio
          ref={audioRef}
          src={readyAudioSrc}
          preload="metadata"
          onTimeUpdate={(e) => {
            if (!isScrubbing) setCurrentTime(e.currentTarget.currentTime);
          }}
          onLoadedMetadata={(e) => {
            setAudioError(false);
            if (Number.isFinite(e.currentTarget.duration) && e.currentTarget.duration > 0) {
              setDuration(e.currentTarget.duration);
            }
          }}
          onError={() => {
            if (!readyAudioSrc || shouldReleaseMedia) return;
            setAudioError(true);
            setIsPlaying(false);
          }}
          onPlay={() => setIsPlaying(true)}
          onPause={() => setIsPlaying(false)}
          onEnded={() => {
            setIsPlaying(false);
            setCurrentTime(0);
          }}
        />

        <div
          className="w-full max-w-[680px] rounded-[20px] p-6 flex flex-col gap-6"
          style={{
            background: "var(--ck-surface)",
            border: "1px solid var(--ck-outline-variant)",
          }}
        >
          {audioError && (
            <div
              className="rounded-[12px] px-4 py-3 flex items-center justify-between gap-3 flex-wrap"
              style={{
                background: "var(--ck-warning-container)",
                color: "var(--ck-on-warning-container)",
              }}
            >
              <div className="inline-flex items-center gap-2 text-[12px] font-medium">
                <AlertTriangle size={14} className="shrink-0" />
                <span>{t("preview.codec_unsupported", lang)}</span>
              </div>
              {!compact && (
                <button
                  type="button"
                  onClick={() => void openActiveInDefaultApp(path)}
                  className="ck-pressable inline-flex items-center gap-1.5 px-3 py-1 rounded-full text-[12px] font-semibold cursor-pointer"
                  style={{ background: "var(--ck-accent)", color: "#FFFFFF" }}
                >
                  <ExternalLink size={12} />
                  <span>{t("action.open_default", lang)}</span>
                </button>
              )}
            </div>
          )}
          <div className="flex items-center justify-between gap-3 flex-wrap">
            <div className="flex items-center gap-4">
              <button
                type="button"
                onClick={(e) => {
                  e.currentTarget.blur();
                  togglePlay();
                }}
                title={`${isPlaying ? t("preview.pause", lang) : t("preview.play", lang)} (Space)`}
                className="ck-pressable w-[50px] h-[50px] rounded-full flex items-center justify-center cursor-pointer shrink-0"
                style={{ background: "var(--ck-accent)", color: "#FFFFFF" }}
              >
                {isPlaying ? <Pause size={19} /> : <Play size={19} className="ml-0.5" />}
              </button>

              <div className="font-mono-ck text-[16px] font-semibold" style={{ color: "var(--ck-on-surface)" }}>
                {formatDuration(currentTime)} / {formatDuration(duration)}
              </div>
            </div>

            <div className="flex items-center gap-2.5 flex-wrap">
              {leadingSilenceSeconds >= 2.0 && (
                <button
                  type="button"
                  onClick={(e) => {
                    e.currentTarget.blur();
                    skipLeadingSilence();
                  }}
                  className="ck-pressable inline-flex items-center gap-1.5 px-3 py-1.5 rounded-full text-[12px] font-semibold cursor-pointer"
                  style={{
                    background: "var(--ck-warning-container)",
                    color: "var(--ck-on-warning-container)",
                  }}
                >
                  <SkipForward size={13} strokeWidth={1.6} />
                  <span>{tf("preview.skip_silence", [leadingSilenceSeconds.toFixed(1)], lang)}</span>
                </button>
              )}
              {!compact && (
                <CompactSegmentedToggle
                  value={rate}
                  onChange={(r) => applyRate(r, false)}
                  options={AUDIO_RATES.map((r) => ({ value: r, label: `${r.toFixed(1)}×` }))}
                />
              )}
            </div>
          </div>

          {/* Interactive 84-Bar Waveform with Drag Scrub, Hover Playhead & Floating Timestamp */}
          <div
            ref={waveRef}
            onPointerDown={handleWavePointerDown}
            onPointerMove={handleWavePointerMove}
            onPointerUp={handleWavePointerUp}
            onPointerCancel={handleWavePointerUp}
            onPointerLeave={() => {
              if (!isScrubbing) setHoverRatio(null);
            }}
            className="relative h-[128px] flex items-center gap-[3px] cursor-pointer select-none px-0.5"
          >
            {hoverRatio !== null && duration > 0 && (
              <>
                <div
                  className="pointer-events-none absolute inset-y-0 w-[1.5px] z-10"
                  style={{
                    left: `${hoverRatio * 100}%`,
                    background: "var(--ck-accent)",
                    opacity: 0.65,
                  }}
                />
                <div
                  className="pointer-events-none absolute -top-6 px-2 py-0.5 rounded-full font-mono-ck text-[11px] z-10"
                  style={{
                    background: "var(--ck-primary)",
                    color: "var(--ck-on-primary)",
                    left: `clamp(26px, ${hoverRatio * 100}%, calc(100% - 26px))`,
                    transform: "translateX(-50%)",
                  }}
                >
                  {formatDuration(hoverRatio * duration)}
                </div>
              </>
            )}

            {bars.map((peak, idx) => {
              const barProgress = idx / Math.max(1, bars.length);
              const isPlayed = barProgress <= progress;
              const isHoveredRegion = hoverRatio !== null && barProgress <= hoverRatio;
              const isSilent = peak < 0.08;
              const pct = Math.max(6, Math.round(peak * 94));

              return (
                <div
                  key={idx}
                  className="flex-1 rounded-full transition-colors duration-75"
                  style={{
                    height: `${pct}%`,
                    background: isPlayed
                      ? "var(--ck-accent)"
                      : isHoveredRegion
                        ? "color-mix(in srgb, var(--ck-accent) 45%, transparent)"
                        : isSilent
                          ? "var(--ck-outline)"
                          : "color-mix(in srgb, var(--ck-on-surface-variant) 45%, transparent)",
                  }}
                />
              );
            })}
          </div>
        </div>
      </div>
    </div>
  );
};
