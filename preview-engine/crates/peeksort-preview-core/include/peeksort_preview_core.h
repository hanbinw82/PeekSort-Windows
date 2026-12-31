#ifndef PEEKSORT_PREVIEW_CORE_H
#define PEEKSORT_PREVIEW_CORE_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/**
 * Returns a static NUL-terminated UTF-8 version string for peeksort-preview-core.
 * Do NOT pass the returned pointer to ps_string_free().
 */
const char *ps_engine_version(void);

/**
 * Classifies a file extension (case-insensitive, optional leading '.') against the
 * embedded SharedPreviewEngine/formats.json registry.
 *
 * Returns a heap-allocated NUL-terminated UTF-8 JSON string (FormatClassifyResponse):
 *   {"ok":true,"extension":"gguf","known":true,"category":"installer","scanType":"installers","isDocumentPackage":false,"previewTier":"L2","notes":"..."}
 * or {"ok":false,"error":"..."}.
 *
 * Caller MUST free the returned pointer with ps_string_free().
 */
char *ps_format_classify_json(const char *ext_utf8);

/**
 * Returns the 5 canonical user-persona presets embedded from SharedPreviewEngine/formats.json.
 *
 * Returns a heap-allocated NUL-terminated UTF-8 JSON string (PersonaPresetsResponse):
 *   {"ok":true,"presets":[{"id":"daily","titleEn":"...","titleZh":"...","enabledScanTypes":[...],"descriptionEn":"...","descriptionZh":"..."}]}
 *
 * Caller MUST free the returned pointer with ps_string_free().
 */
char *ps_persona_presets_json(void);

/**
 * Inspects a local file path using the 4-tier O(1) preview provider chain
 * (GGUF, Safetensors, Torrent, Parquet, VirtualText, Binary/Container Inspector).
 *
 * @param path_utf8         UTF-8 filesystem path to inspect.
 * @param max_budget_bytes  Hard total byte read cap (0 uses the default 2 MiB cap).
 *
 * Returns a heap-allocated NUL-terminated UTF-8 JSON string (PreviewInspectResponse).
 * Caller MUST free the returned pointer with ps_string_free().
 */
char *ps_preview_inspect_json(const char *path_utf8, uint64_t max_budget_bytes);

/**
 * Reads a bounded, UTF-8 & line-boundary-aligned virtual text window from a file
 * of arbitrary size (10GB+ safe in O(1) memory and <50ms latency), including
 * navigation metadata (prevOffset, nextOffset, hasMoreBefore, hasMoreAfter,
 * progressRatio, lineCount).
 *
 * @param path_utf8    UTF-8 filesystem path.
 * @param byte_offset  Starting byte offset in the file.
 * @param max_bytes    Maximum bytes to return (0 uses default 64 KiB; capped at 1 MiB).
 * @param max_lines    Maximum lines to return (0 uses default 400 lines).
 *
 * Returns a heap-allocated NUL-terminated UTF-8 JSON string (VirtualTextWindowResponse).
 * Caller MUST free the returned pointer with ps_string_free().
 */
char *ps_virtual_text_window_json(
    const char *path_utf8,
    uint64_t byte_offset,
    uint32_t max_bytes,
    uint32_t max_lines
);

/**
 * Jumps directly to a normalized byte ratio (0.0..=1.0, clamped safely) and reads
 * a bounded, UTF-8 & line-boundary-aligned virtual text window in O(1) time.
 *
 * @param path_utf8  UTF-8 filesystem path.
 * @param ratio      Progress ratio in [0.0, 1.0] (1.0 reads the trailing tail window).
 * @param max_bytes  Maximum bytes to return (0 uses default 64 KiB; capped at 1 MiB).
 * @param max_lines  Maximum lines to return (0 uses default 400 lines).
 *
 * Returns a heap-allocated NUL-terminated UTF-8 JSON string (VirtualTextWindowResponse).
 * Caller MUST free the returned pointer with ps_string_free().
 */
char *ps_virtual_text_ratio_json(
    const char *path_utf8,
    double ratio,
    uint32_t max_bytes,
    uint32_t max_lines
);

/**
 * Reads an O(1) bounded hex, Shannon entropy, and printable strings window from a file
 * of arbitrary size (10GB+ safe in O(1) memory).
 *
 * @param path_utf8      UTF-8 filesystem path.
 * @param byte_offset    Requested starting byte offset (aligned down to bytes_per_row).
 * @param max_bytes      Maximum bytes to read (0 uses default 4 KiB; capped at 64 KiB).
 * @param bytes_per_row  Bytes per row (0 uses default 16; clamped to 8..=32).
 *
 * Returns a heap-allocated NUL-terminated UTF-8 JSON string (VirtualHexWindowResponse).
 * Caller MUST free the returned pointer with ps_string_free().
 */
char *ps_virtual_hex_window_json(
    const char *path_utf8,
    uint64_t byte_offset,
    uint32_t max_bytes,
    uint32_t bytes_per_row
);

/**
 * Releases a UTF-8 JSON string returned by any ps_*_json() function.
 * Passing NULL is a safe no-op.
 */
void ps_string_free(char *ptr);

#ifdef __cplusplus
}
#endif

#endif /* PEEKSORT_PREVIEW_CORE_H */
