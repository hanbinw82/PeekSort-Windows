import React, { useDeferredValue, useEffect, useMemo, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { Search, X } from "lucide-react";
import type { SheetPreview } from "../../types/peeksort";
import { useWorkbenchStore } from "../../store/workbenchStore";
import { t, tf } from "../../i18n";

const MAX_VISIBLE_COLS = 120;
const MAX_CELL_DISPLAY_CHARS = 500;
const ROW_HEIGHT_PX = 31;

function isNumericCell(val: string): boolean {
  const stripped = val.replace(/[,%¥$€£\s]/g, "");
  return stripped.length > 0 && !Number.isNaN(Number(stripped));
}

export const SpreadsheetStage: React.FC<{
  sheets: SheetPreview[];
  compact?: boolean;
}> = ({ sheets, compact = false }) => {
  const lang = useWorkbenchStore((s) => s.settings.languageCode);
  const stageSignal = useWorkbenchStore((s) => s.stageSignal);
  const [activeIdx, setActiveIdx] = useState(0);
  const [query, setQuery] = useState("");
  const deferredQuery = useDeferredValue(query);
  const scrollContainerRef = useRef<HTMLDivElement | null>(null);
  const lastHandledSignalSeqRef = useRef<number>(stageSignal.seq);

  useEffect(() => {
    lastHandledSignalSeqRef.current = useWorkbenchStore.getState().stageSignal.seq;
    setActiveIdx(0);
    setQuery("");
    if (scrollContainerRef.current) {
      scrollContainerRef.current.scrollTop = 0;
      scrollContainerRef.current.scrollLeft = 0;
    }
  }, [sheets]);

  useEffect(() => {
    if (scrollContainerRef.current) {
      scrollContainerRef.current.scrollTop = 0;
    }
  }, [activeIdx]);

  useEffect(() => {
    if (
      stageSignal.seq === 0 ||
      stageSignal.seq === lastHandledSignalSeqRef.current ||
      compact
    ) {
      return;
    }
    lastHandledSignalSeqRef.current = stageSignal.seq;
    if (sheets.length <= 1) return;
    if (stageSignal.kind === "next") setActiveIdx((i) => Math.min(sheets.length - 1, i + 1));
    if (stageSignal.kind === "prev") setActiveIdx((i) => Math.max(0, i - 1));
  }, [stageSignal, sheets.length, compact]);

  const sheet = sheets[activeIdx] ?? sheets[0];

  const filteredRows = useMemo(() => {
    if (!sheet) return [];
    const q = deferredQuery.trim().toLowerCase();
    if (!q) return sheet.rows.map((row, idx) => ({ row, origIdx: idx }));
    return sheet.rows
      .map((row, idx) => ({ row, origIdx: idx }))
      .filter(({ row }) => row.some((cell) => cell.toLowerCase().includes(q)));
  }, [sheet, deferredQuery]);

  const rowVirtualizer = useVirtualizer({
    count: filteredRows.length,
    getScrollElement: () => scrollContainerRef.current,
    estimateSize: () => ROW_HEIGHT_PX,
    overscan: 14,
  });

  if (!sheet) return null;

  const totalCols = Math.max(1, sheet.headers.length);
  const visibleHeaders = sheet.headers.slice(0, MAX_VISIBLE_COLS);
  const colCount = Math.max(1, visibleHeaders.length);
  const truncatedCols = totalCols > MAX_VISIBLE_COLS;

  const virtualRows = rowVirtualizer.getVirtualItems();
  const paddingTop = virtualRows.length > 0 ? virtualRows[0].start : 0;
  const paddingBottom =
    virtualRows.length > 0
      ? Math.max(0, rowVirtualizer.getTotalSize() - virtualRows[virtualRows.length - 1].end)
      : 0;

  return (
    <div className="w-full h-full flex flex-col overflow-hidden">
      {/* Multi-Sheet Tab Bar + Quick Search Filter */}
      <div
        className="px-4 py-2 flex items-center justify-between gap-3 shrink-0 flex-wrap"
        style={{
          background: "var(--ck-surface)",
          borderBottom: "1px solid var(--ck-outline-variant)",
        }}
      >
        <div className="ck-no-scrollbar flex items-center gap-1.5 overflow-x-auto min-w-0">
          {sheets.map((sh, idx) => {
            const active = idx === activeIdx;
            return (
              <button
                key={sh.id}
                type="button"
                onClick={(e) => {
                  e.currentTarget.blur();
                  setActiveIdx(idx);
                }}
                className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-[7px] text-[12px] shrink-0 cursor-pointer transition-colors"
                style={{
                  background: active ? "var(--ck-surface-container)" : "transparent",
                  color: active ? "var(--ck-on-surface)" : "var(--ck-on-surface-variant)",
                  fontWeight: active ? 600 : 400,
                  border: active
                    ? "1px solid var(--ck-outline-variant)"
                    : "1px solid transparent",
                }}
              >
                <span>{sh.name}</span>
                <span
                  className="font-mono-ck text-[10px]"
                  style={{ color: "var(--ck-on-surface-muted)" }}
                >
                  {sh.totalEstimatedRows.toLocaleString()}
                </span>
              </button>
            );
          })}
        </div>

        <div className="flex items-center gap-2.5 shrink-0">
          {!compact && (
            <div
              className="flex items-center gap-1.5 px-2.5 h-7 rounded-[7px]"
              style={{
                background: "var(--ck-surface-container)",
                border: "1px solid var(--ck-outline-variant)",
              }}
            >
              <Search size={12} style={{ color: "var(--ck-on-surface-muted)" }} />
              <input
                type="text"
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Escape") {
                    e.preventDefault();
                    e.stopPropagation();
                    e.currentTarget.blur();
                  }
                }}
                placeholder={t("preview.search_table", lang)}
                className="w-[140px] bg-transparent outline-none text-[12px]"
                style={{ color: "var(--ck-on-surface)" }}
              />
              {query && (
                <button
                  type="button"
                  onClick={(e) => {
                    e.currentTarget.blur();
                    setQuery("");
                  }}
                  className="cursor-pointer opacity-60 hover:opacity-100"
                >
                  <X size={11} />
                </button>
              )}
            </div>
          )}

          <span
            className="font-mono-ck text-[11px] shrink-0"
            style={{ color: "var(--ck-on-surface-muted)" }}
          >
            {tf("preview.rows_cols", [sheet.totalEstimatedRows, sheet.headers.length], lang)}
          </span>
        </div>
      </div>

      {/* Virtualized Tabular Data Grid (Pure-CSS hover, zebra striping, numeric right-alignment, truncation footer) */}
      <div
        ref={scrollContainerRef}
        className={`flex-1 overflow-auto ${compact ? "pb-4" : "pb-24"}`}
      >
        <table className="w-full border-collapse text-[12px] tabular-nums">
          <thead className="sticky top-0 z-10">
            <tr style={{ background: "var(--ck-surface)" }}>
              <th
                className="font-mono-ck text-[11px] font-medium px-2.5 py-2 text-right w-11"
                style={{
                  color: "var(--ck-on-surface-muted)",
                  borderBottom: "1px solid var(--ck-outline)",
                  borderRight: "1px solid var(--ck-outline-variant)",
                }}
              >
                #
              </th>
              {visibleHeaders.map((h, i) => (
                <th
                  key={i}
                  title={h}
                  className="px-3 py-2 text-left font-semibold whitespace-nowrap max-w-[260px] truncate"
                  style={{
                    color: "var(--ck-on-surface)",
                    borderBottom: "1px solid var(--ck-outline)",
                    borderRight: "1px solid var(--ck-outline-variant)",
                  }}
                >
                  {h}
                </th>
              ))}
              {truncatedCols && (
                <th
                  className="px-3 py-2 text-left font-mono-ck text-[11px] whitespace-nowrap"
                  style={{
                    color: "var(--ck-on-surface-muted)",
                    borderBottom: "1px solid var(--ck-outline)",
                  }}
                >
                  +{totalCols - MAX_VISIBLE_COLS}
                </th>
              )}
            </tr>
          </thead>
          <tbody>
            {paddingTop > 0 && (
              <tr aria-hidden="true">
                <td colSpan={colCount + 1 + (truncatedCols ? 1 : 0)} style={{ height: `${paddingTop}px`, padding: 0, border: 0 }} />
              </tr>
            )}
            {virtualRows.map((vRow) => {
              const rIdx = vRow.index;
              const entry = filteredRows[rIdx];
              if (!entry) return null;
              const { row, origIdx } = entry;
              const zebraBg =
                rIdx % 2 === 0 ? "var(--ck-surface-container)" : "var(--ck-surface)";

              return (
                <tr
                  key={origIdx}
                  className="transition-colors hover:!bg-[var(--ck-accent-container)]"
                  style={{
                    height: `${ROW_HEIGHT_PX}px`,
                    background: zebraBg,
                    borderBottom: "1px solid var(--ck-outline-variant)",
                  }}
                >
                  <td
                    className="font-mono-ck text-[11px] px-2.5 py-1.5 text-right select-none"
                    style={{
                      color: "var(--ck-on-surface-muted)",
                      borderRight: "1px solid var(--ck-outline-variant)",
                    }}
                  >
                    {origIdx + 1}
                  </td>
                  {Array.from({ length: colCount }, (_, cIdx) => {
                    const cell = cIdx < row.length ? row[cIdx] : "";
                    const empty = cell.trim().length === 0;
                    const rawDisplay = cell.includes("\n")
                      ? cell.replace(/\r?\n+/g, " · ")
                      : cell;
                    const displayCell =
                      rawDisplay.length > MAX_CELL_DISPLAY_CHARS
                        ? `${rawDisplay.slice(0, MAX_CELL_DISPLAY_CHARS)}…`
                        : rawDisplay;
                    const numeric = !empty && !cell.includes("\n") && isNumericCell(cell);
                    return (
                      <td
                        key={cIdx}
                        title={cell.length > 1000 ? `${cell.slice(0, 1000)}…` : cell}
                        className={`px-3 py-1.5 whitespace-nowrap max-w-[280px] truncate select-text ${
                          numeric ? "font-mono-ck text-right" : "text-left"
                        }`}
                        style={{
                          color: empty ? "var(--ck-on-surface-muted)" : "var(--ck-on-surface)",
                          opacity: empty ? 0.4 : 1,
                          borderRight: "1px solid var(--ck-outline-variant)",
                        }}
                      >
                        {empty ? "—" : displayCell}
                      </td>
                    );
                  })}
                  {truncatedCols && (
                    <td
                      className="px-3 py-1.5 font-mono-ck text-[11px]"
                      style={{ color: "var(--ck-on-surface-muted)", opacity: 0.55 }}
                    >
                      …
                    </td>
                  )}
                </tr>
              );
            })}
            {paddingBottom > 0 && (
              <tr aria-hidden="true">
                <td colSpan={colCount + 1 + (truncatedCols ? 1 : 0)} style={{ height: `${paddingBottom}px`, padding: 0, border: 0 }} />
              </tr>
            )}
          </tbody>
        </table>

        {(sheet.totalEstimatedRows > sheet.rows.length || truncatedCols) && (
          <div className="px-6 py-4 flex items-center gap-2 flex-wrap">
            {sheet.totalEstimatedRows > sheet.rows.length && (
              <span
                className="inline-flex items-center px-3 py-1 rounded-[8px] font-mono-ck text-[11px]"
                style={{
                  background: "var(--ck-surface)",
                  color: "var(--ck-on-surface-muted)",
                  border: "1px solid var(--ck-outline-variant)",
                }}
              >
                {t("preview.truncated", lang)} · {sheet.rows.length.toLocaleString()} /{" "}
                {sheet.totalEstimatedRows.toLocaleString()}
              </span>
            )}
            {truncatedCols && (
              <span
                className="inline-flex items-center px-3 py-1 rounded-[8px] font-mono-ck text-[11px]"
                style={{
                  background: "var(--ck-surface)",
                  color: "var(--ck-on-surface-muted)",
                  border: "1px solid var(--ck-outline-variant)",
                }}
              >
                {MAX_VISIBLE_COLS} / {totalCols.toLocaleString()} cols
              </span>
            )}
          </div>
        )}
      </div>
    </div>
  );
};
