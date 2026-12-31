import React, { useEffect, useRef, useState } from "react";
import { Binary, Box, ChevronLeft, ChevronRight, Copy, Layers, Check } from "lucide-react";
import type {
  GeometryBoundingBox,
  InfoCardField,
  VirtualHexWindow,
} from "../../types/peeksort";
import { isTauriRuntime, tauriApi } from "../../services/tauriBridge";
import { useWorkbenchStore } from "../../store/workbenchStore";
import { formatBytes, localizeBackendText, t } from "../../i18n";

const HEX_WINDOW_BYTES = 4096;
const HEX_BYTES_PER_ROW = 16;

function formatHexOffset(offset: number): string {
  return `0x${Math.max(0, Math.floor(offset)).toString(16).toUpperCase().padStart(8, "0")}`;
}

/**
 * 10GB Universal Virtual Hex & Strings Inspector (Restrained Graphite & Cobalt, zero purple).
 * Uses `read_virtual_hex_window` (O(1) <= 64 KiB read cap) so arbitrarily large binary files
 * scrub smoothly across 0%–100% with tabular numerals and extracted ASCII strings.
 */
export const VirtualHexInspectorPanel: React.FC<{
  path: string;
  compact?: boolean;
}> = ({ path, compact = false }) => {
  const lang = useWorkbenchStore((s) => s.settings.languageCode);
  const [hexWindow, setHexWindow] = useState<VirtualHexWindow | null>(null);
  const [scrubberPermille, setScrubberPermille] = useState(0);
  const [loading, setLoading] = useState(false);
  const [copiedStr, setCopiedStr] = useState<string | null>(null);
  const reqSeqRef = useRef(0);
  const scrubTimerRef = useRef<number | null>(null);
  const copyTimerRef = useRef<number | null>(null);

  const loadHexOffset = (byteOffset: number) => {
    if (!path || !isTauriRuntime()) return;
    const reqId = ++reqSeqRef.current;
    setLoading(true);
    void tauriApi
      .readVirtualHexWindow(path, Math.max(0, Math.floor(byteOffset)), HEX_WINDOW_BYTES, HEX_BYTES_PER_ROW)
      .then((win) => {
        if (reqSeqRef.current !== reqId) return;
        setHexWindow(win);
        setScrubberPermille(Math.round(Math.max(0, Math.min(1, win.progressRatio)) * 1000));
      })
      .catch(() => {})
      .finally(() => {
        if (reqSeqRef.current === reqId) setLoading(false);
      });
  };

  useEffect(() => {
    reqSeqRef.current += 1;
    if (scrubTimerRef.current !== null) {
      window.clearTimeout(scrubTimerRef.current);
      scrubTimerRef.current = null;
    }
    setHexWindow(null);
    setScrubberPermille(0);
    setCopiedStr(null);
    if (path && isTauriRuntime()) {
      loadHexOffset(0);
    }
    return () => {
      if (scrubTimerRef.current !== null) window.clearTimeout(scrubTimerRef.current);
      if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current);
    };
  }, [path]);

  const jumpToRatio = (ratio: number) => {
    if (!hexWindow || hexWindow.fileSizeBytes <= 0) return;
    const clamped = Math.max(0, Math.min(1, ratio));
    const maxStart = Math.max(0, hexWindow.fileSizeBytes - HEX_WINDOW_BYTES);
    const rawTarget = clamped >= 1 ? maxStart : Math.floor(clamped * maxStart);
    const aligned = Math.floor(rawTarget / HEX_BYTES_PER_ROW) * HEX_BYTES_PER_ROW;
    loadHexOffset(aligned);
  };

  const handleCopyString = (val: string) => {
    void tauriApi.copyText(val);
    setCopiedStr(val);
    if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current);
    copyTimerRef.current = window.setTimeout(() => setCopiedStr(null), 1400);
  };

  const progressPct = (
    (hexWindow ? hexWindow.progressRatio : scrubberPermille / 1000) * 100
  ).toFixed(1);

  return (
    <div className="w-full h-full flex flex-col overflow-hidden">
      {/* Byte-Offset Virtual Scrubber & Chunk Pager */}
      <div
        className={`${compact ? "px-3 py-1.5" : "px-5 py-2"} flex flex-wrap items-center gap-2 shrink-0`}
        style={{
          background: "var(--ck-surface-container)",
          borderBottom: "1px solid var(--ck-outline-variant)",
        }}
      >
        <div className="flex items-center gap-1 shrink-0">
          <button
            type="button"
            disabled={!hexWindow?.hasMoreBefore || loading}
            onClick={(e) => {
              e.currentTarget.blur();
              loadHexOffset(0);
            }}
            className="px-2 py-0.5 rounded-[6px] font-mono-ck text-[11px] cursor-pointer disabled:opacity-40 disabled:cursor-default"
            style={{
              background: "var(--ck-surface)",
              color: "var(--ck-on-surface-variant)",
              border: "1px solid var(--ck-outline-variant)",
            }}
          >
            {t("preview.virtual_text.jump_start", lang)}
          </button>
          <button
            type="button"
            disabled={!hexWindow?.hasMoreBefore || loading}
            onClick={(e) => {
              e.currentTarget.blur();
              if (hexWindow) loadHexOffset(hexWindow.prevOffset);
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
            disabled={!hexWindow?.hasMoreAfter || loading}
            onClick={(e) => {
              e.currentTarget.blur();
              if (hexWindow) loadHexOffset(hexWindow.nextOffset);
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
            disabled={!hexWindow?.hasMoreAfter || loading}
            onClick={(e) => {
              e.currentTarget.blur();
              jumpToRatio(1.0);
            }}
            className="px-2 py-0.5 rounded-[6px] font-mono-ck text-[11px] cursor-pointer disabled:opacity-40 disabled:cursor-default"
            style={{
              background: "var(--ck-surface)",
              color: "var(--ck-on-surface-variant)",
              border: "1px solid var(--ck-outline-variant)",
            }}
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
          aria-label={t("preview.hex.scrubber_label", lang)}
          onChange={(e) => {
            const nextVal = Number(e.target.value);
            setScrubberPermille(nextVal);
            if (scrubTimerRef.current !== null) window.clearTimeout(scrubTimerRef.current);
            scrubTimerRef.current = window.setTimeout(() => jumpToRatio(nextVal / 1000), 35);
          }}
          onMouseUp={(e) => {
            e.currentTarget.blur();
            if (scrubTimerRef.current !== null) {
              window.clearTimeout(scrubTimerRef.current);
              scrubTimerRef.current = null;
            }
            jumpToRatio(Number(e.currentTarget.value) / 1000);
          }}
          onKeyUp={(e) => e.currentTarget.blur()}
          className="flex-1 min-w-[120px] h-1.5 cursor-pointer"
          style={{ accentColor: "var(--ck-accent)" }}
        />

        {hexWindow && (
          <div className="flex items-center gap-1.5 shrink-0">
            <span
              className="font-mono-ck tabular-nums text-[11px] px-2 py-0.5 rounded-full"
              style={{
                background: "var(--ck-accent-container)",
                color: "var(--ck-on-accent-container)",
                border: "1px solid var(--ck-accent-border)",
              }}
            >
              {formatBytes(hexWindow.actualStartOffset)} – {formatBytes(hexWindow.nextOffset)} /{" "}
              {formatBytes(hexWindow.fileSizeBytes)} · {progressPct}%
            </span>
            <span
              className="font-mono-ck tabular-nums text-[11px] px-2 py-0.5 rounded-full"
              style={{
                background:
                  hexWindow.shannonEntropy >= 7.2
                    ? "var(--ck-warning-container)"
                    : "var(--ck-surface)",
                color:
                  hexWindow.shannonEntropy >= 7.2
                    ? "var(--ck-on-warning-container)"
                    : "var(--ck-on-surface-variant)",
                border: "1px solid var(--ck-outline-variant)",
              }}
            >
              {t("preview.hex.entropy", lang)} {hexWindow.shannonEntropy.toFixed(2)}
            </span>
          </div>
        )}
      </div>

      {/* Hex + ASCII Monospace Columns */}
      <div className="flex-1 min-h-0 overflow-auto p-4 pb-6" style={{ background: "var(--ck-surface-container)" }}>
        {!hexWindow ? (
          <div
            className="w-full h-full flex flex-col items-center justify-center gap-2"
            style={{ color: "var(--ck-on-surface-muted)" }}
          >
            <Binary size={24} />
            <span className="text-[12px]">{t("preview.loading", lang)}</span>
          </div>
        ) : hexWindow.rows.length === 0 ? (
          <div
            className="w-full h-full flex flex-col items-center justify-center gap-2"
            style={{ color: "var(--ck-on-surface-muted)" }}
          >
            <Binary size={24} />
            <span className="text-[12px]">{t("preview.empty_file", lang)}</span>
          </div>
        ) : (
          <div className="font-mono-ck tabular-nums text-[12px] leading-[1.65] select-text">
            {hexWindow.rows.map((row) => (
              <div
                key={row.offset}
                className="flex items-baseline gap-4 px-2 py-0.5 rounded-[5px] hover:bg-[var(--ck-hover-fill)] whitespace-pre"
              >
                <span className="shrink-0" style={{ color: "var(--ck-accent)" }}>
                  {formatHexOffset(row.offset)}
                </span>
                <span className="shrink-0" style={{ color: "var(--ck-on-surface)" }}>
                  {row.hex}
                </span>
                <span
                  className="pl-2 border-l shrink-0"
                  style={{
                    color: "var(--ck-on-surface-muted)",
                    borderColor: "var(--ck-outline-variant)",
                  }}
                >
                  {row.ascii}
                </span>
              </div>
            ))}
          </div>
        )}
      </div>

      {/* Extracted Readable Strings Strip */}
      {hexWindow && !compact && (
        <div
          className="px-5 py-2.5 pb-16 shrink-0 flex flex-col gap-1.5"
          style={{
            background: "var(--ck-surface)",
            borderTop: "1px solid var(--ck-outline-variant)",
          }}
        >
          <div className="flex items-center justify-between">
            <span
              className="text-[11px] font-semibold uppercase tracking-wide"
              style={{ color: "var(--ck-on-surface-muted)" }}
            >
              {t("preview.hex.strings", lang)}
            </span>
            <span
              className="font-mono-ck tabular-nums text-[11px]"
              style={{ color: "var(--ck-on-surface-muted)" }}
            >
              {hexWindow.extractedStrings.length}
            </span>
          </div>
          {hexWindow.extractedStrings.length === 0 ? (
            <span className="text-[11px]" style={{ color: "var(--ck-on-surface-muted)" }}>
              {t("preview.hex.no_strings", lang)}
            </span>
          ) : (
            <div className="flex flex-wrap gap-1.5 max-h-[76px] overflow-auto">
              {hexWindow.extractedStrings.slice(0, 32).map((s, idx) => {
                const isCopied = copiedStr === s;
                return (
                  <button
                    key={`${idx}-${s.slice(0, 12)}`}
                    type="button"
                    onClick={(e) => {
                      e.currentTarget.blur();
                      handleCopyString(s);
                    }}
                    className="inline-flex items-center gap-1 px-2 py-0.5 rounded-[6px] font-mono-ck text-[11px] max-w-[260px] truncate cursor-pointer transition-colors"
                    style={{
                      background: isCopied
                        ? "var(--ck-success-container)"
                        : "var(--ck-surface-container)",
                      color: isCopied
                        ? "var(--ck-on-success-container)"
                        : "var(--ck-on-surface-variant)",
                      border: "1px solid var(--ck-outline-variant)",
                    }}
                    title={s}
                  >
                    {isCopied ? <Check size={10} className="shrink-0" /> : <Copy size={10} className="shrink-0 opacity-60" />}
                    <span className="truncate">{s}</span>
                  </button>
                );
              })}
            </div>
          )}
        </div>
      )}
    </div>
  );
};

/**
 * O(1) 3D / CAD Wireframe Vector Stage (DXF / GCODE / STL / OBJ / PLY).
 * Renders normalized 2D wireframe projection segments in Cobalt on calm opaque Graphite canvas.
 */
export const GeometryWireframeStage: React.FC<{
  format: string;
  fileSizeBytes: number;
  vertexCount?: number | null;
  faceCount?: number | null;
  entityCount?: number | null;
  layerCount?: number | null;
  boundingBox?: GeometryBoundingBox | null;
  isEstimated: boolean;
  units?: string | null;
  fields: InfoCardField[];
  previewSegments2D: [number, number, number, number][];
  compact?: boolean;
}> = ({
  format,
  fileSizeBytes,
  vertexCount,
  faceCount,
  entityCount,
  layerCount,
  boundingBox,
  isEstimated,
  units,
  fields,
  previewSegments2D,
  compact = false,
}) => {
  const lang = useWorkbenchStore((s) => s.settings.languageCode);

  const boundsLabel = boundingBox
    ? `${(boundingBox.max[0] - boundingBox.min[0]).toFixed(1)} × ${(
        boundingBox.max[1] - boundingBox.min[1]
      ).toFixed(1)} × ${(boundingBox.max[2] - boundingBox.min[2]).toFixed(1)}${
        units ? ` ${units}` : ""
      }`
    : null;

  return (
    <div className="w-full h-full flex flex-col overflow-hidden">
      {/* Header & Monospaced Stat Pills */}
      <div
        className={`${compact ? "px-3.5 py-1.5" : "px-5 py-2.5"} flex flex-wrap items-center justify-between gap-2 shrink-0`}
        style={{
          background: "var(--ck-surface)",
          borderBottom: "1px solid var(--ck-outline-variant)",
        }}
      >
        <div className="flex items-center gap-2">
          <span
            className="font-mono-ck text-[11px] font-semibold px-2 py-0.5 rounded-full"
            style={{
              background: "var(--ck-accent-container)",
              color: "var(--ck-on-accent-container)",
              border: "1px solid var(--ck-accent-border)",
            }}
          >
            {format}
          </span>
          <span className="text-[12px] font-medium" style={{ color: "var(--ck-on-surface-variant)" }}>
            {t("preview.geometry.wireframe", lang)}
          </span>
          {isEstimated && (
            <span
              className="font-mono-ck text-[10px] px-1.5 py-0.5 rounded-[5px]"
              style={{
                background: "var(--ck-surface-container)",
                color: "var(--ck-on-surface-muted)",
                border: "1px solid var(--ck-outline-variant)",
              }}
            >
              {t("preview.geometry.estimated", lang)}
            </span>
          )}
        </div>

        <div className="flex flex-wrap items-center gap-1.5 font-mono-ck tabular-nums text-[11px]">
          {typeof vertexCount === "number" && vertexCount > 0 && (
            <span
              className="px-2 py-0.5 rounded-[6px]"
              style={{
                background: "var(--ck-surface-container)",
                color: "var(--ck-on-surface-variant)",
                border: "1px solid var(--ck-outline-variant)",
              }}
            >
              {t("preview.geometry.vertices", lang)}: {vertexCount.toLocaleString()}
            </span>
          )}
          {typeof faceCount === "number" && faceCount > 0 && (
            <span
              className="px-2 py-0.5 rounded-[6px]"
              style={{
                background: "var(--ck-surface-container)",
                color: "var(--ck-on-surface-variant)",
                border: "1px solid var(--ck-outline-variant)",
              }}
            >
              {t("preview.geometry.faces", lang)}: {faceCount.toLocaleString()}
            </span>
          )}
          {typeof entityCount === "number" && entityCount > 0 && (
            <span
              className="px-2 py-0.5 rounded-[6px]"
              style={{
                background: "var(--ck-surface-container)",
                color: "var(--ck-on-surface-variant)",
                border: "1px solid var(--ck-outline-variant)",
              }}
            >
              {t("preview.geometry.entities", lang)}: {entityCount.toLocaleString()}
            </span>
          )}
          {typeof layerCount === "number" && layerCount > 0 && (
            <span
              className="inline-flex items-center gap-1 px-2 py-0.5 rounded-[6px]"
              style={{
                background: "var(--ck-surface-container)",
                color: "var(--ck-on-surface-variant)",
                border: "1px solid var(--ck-outline-variant)",
              }}
            >
              <Layers size={11} />
              {t("preview.geometry.layers", lang)}: {layerCount.toLocaleString()}
            </span>
          )}
          {boundsLabel && (
            <span
              className="px-2 py-0.5 rounded-[6px]"
              style={{
                background: "var(--ck-surface-container)",
                color: "var(--ck-on-surface-variant)",
                border: "1px solid var(--ck-outline-variant)",
              }}
            >
              {t("preview.geometry.bounds", lang)}: {boundsLabel}
            </span>
          )}
          <span
            className="px-2 py-0.5 rounded-[6px]"
            style={{
              background: "var(--ck-surface-container)",
              color: "var(--ck-on-surface-muted)",
              border: "1px solid var(--ck-outline-variant)",
            }}
          >
            {formatBytes(fileSizeBytes)}
          </span>
        </div>
      </div>

      {/* Cobalt 2D Vector Wireframe Canvas on Calm Opaque Graphite Surface */}
      <div
        className={`flex-1 min-h-0 flex items-center justify-center ${compact ? "p-3" : "p-6"}`}
        style={{ background: "var(--ck-surface-container)" }}
      >
        {previewSegments2D.length > 0 ? (
          <div
            className="w-full h-full max-w-[760px] max-h-[560px] rounded-[14px] overflow-hidden flex items-center justify-center p-4"
            style={{
              background: "var(--ck-surface)",
              border: "1px solid var(--ck-outline-variant)",
            }}
          >
            <svg
              viewBox="0 0 1000 1000"
              preserveAspectRatio="xMidYMid meet"
              className="w-full h-full"
            >
              {/* Subtle engineering reference grid */}
              {[200, 400, 600, 800].map((pos) => (
                <g key={pos} stroke="var(--ck-outline-variant)" strokeWidth={1} opacity={0.55}>
                  <line x1={pos} y1={40} x2={pos} y2={960} />
                  <line x1={40} y1={pos} x2={960} y2={pos} />
                </g>
              ))}
              {/* Projected wireframe segments in PeekSort Cobalt */}
              <g
                stroke="var(--ck-accent)"
                strokeWidth={2.2}
                strokeLinecap="round"
                fill="none"
              >
                {previewSegments2D.map(([x1, y1, x2, y2], idx) => (
                  <line
                    key={idx}
                    x1={60 + x1 * 880}
                    y1={60 + (1 - y1) * 880}
                    x2={60 + x2 * 880}
                    y2={60 + (1 - y2) * 880}
                  />
                ))}
              </g>
            </svg>
          </div>
        ) : (
          <div
            className="flex flex-col items-center gap-2"
            style={{ color: "var(--ck-on-surface-muted)" }}
          >
            <Box size={32} />
            <span className="font-mono-ck text-[12px]">{format}</span>
          </div>
        )}
      </div>

      {/* Metadata Fields Strip */}
      {!compact && fields.length > 0 && (
        <div
          className="px-5 py-2.5 pb-16 shrink-0 flex flex-wrap gap-x-5 gap-y-1.5"
          style={{
            background: "var(--ck-surface)",
            borderTop: "1px solid var(--ck-outline-variant)",
          }}
        >
          {fields.slice(0, 8).map((f, idx) => (
            <div key={idx} className="flex items-baseline gap-1.5 text-[11px]">
              <span style={{ color: "var(--ck-on-surface-muted)" }}>
                {localizeBackendText(f.label, lang)}:
              </span>
              <span
                className="font-mono-ck tabular-nums font-medium"
                style={{ color: "var(--ck-on-surface)" }}
              >
                {localizeBackendText(f.value, lang)}
              </span>
            </div>
          ))}
        </div>
      )}
    </div>
  );
};
