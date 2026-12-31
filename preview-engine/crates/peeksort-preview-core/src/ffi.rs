use crate::byte_source::{BudgetedByteSource, FileByteSource};
use crate::format_registry::{
    FileCategory, FormatRegistry, PersonaPreset, PreviewTier, ScanFileType,
};
use crate::provider::{
    PreviewPayload, PreviewProviderRegistry, PreviewSource, PreviewStage,
    DEFAULT_PREVIEW_READ_BUDGET,
};
use crate::providers::{
    VirtualHexInspector, VirtualHexWindow, VirtualTextOptions, VirtualTextViewportProvider,
    VirtualTextWindow, DEFAULT_HEX_BYTES_PER_ROW, DEFAULT_HEX_WINDOW_BYTES,
    DEFAULT_VIRTUAL_TEXT_MAX_LINES, DEFAULT_VIRTUAL_TEXT_WINDOW_BYTES, MAX_HEX_WINDOW_BYTES,
    MAX_VIRTUAL_TEXT_WINDOW_BYTES,
};
use serde::Serialize;
use std::ffi::{CStr, CString};
use std::os::raw::c_char;
use std::panic::{self, AssertUnwindSafe};

static ENGINE_VERSION_CSTR: &[u8] = concat!(env!("CARGO_PKG_VERSION"), "\0").as_bytes();

/// Exact JSON envelope matching `FormatClassifyResponse` in ARCHITECTURE.md Section 6.2.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FormatClassifyResponse {
    ok: bool,
    extension: String,
    known: bool,
    category: FileCategory,
    scan_type: ScanFileType,
    is_document_package: bool,
    preview_tier: PreviewTier,
    #[serde(skip_serializing_if = "Option::is_none")]
    notes: Option<String>,
}

/// Exact JSON envelope matching `PersonaPresetsResponse` in ARCHITECTURE.md Section 6.2.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PersonaPresetsResponse<'a> {
    ok: bool,
    presets: &'a [PersonaPreset],
}

/// Exact JSON envelope matching `PreviewInspectResponse` in ARCHITECTURE.md Section 6.2.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PreviewInspectResponse {
    ok: bool,
    provider_id: String,
    stage: PreviewStage,
    bytes_read: u64,
    payload: PreviewPayload,
}

/// Exact JSON envelope matching `VirtualTextWindowResponse` in ARCHITECTURE.md Section 6.2.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct VirtualTextWindowResponse {
    ok: bool,
    window: VirtualTextWindow,
}

/// Exact JSON envelope matching `VirtualHexWindowResponse` in ARCHITECTURE.md Section 8.2.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct VirtualHexWindowResponse {
    ok: bool,
    window: VirtualHexWindow,
}

#[derive(Serialize)]
struct ErrEnvelope {
    ok: bool,
    error: String,
}

fn into_c_json<T: Serialize>(value: &T) -> *mut c_char {
    match serde_json::to_string(value) {
        Ok(json) => CString::new(json)
            .map(CString::into_raw)
            .unwrap_or(std::ptr::null_mut()),
        Err(e) => err_c_json(&format!("serialization failed: {e}")),
    }
}

fn err_c_json(msg: &str) -> *mut c_char {
    let payload = ErrEnvelope {
        ok: false,
        error: msg.to_owned(),
    };
    let json = serde_json::to_string(&payload)
        .unwrap_or_else(|_| r#"{"ok":false,"error":"internal json error"}"#.to_owned());
    CString::new(json)
        .map(CString::into_raw)
        .unwrap_or(std::ptr::null_mut())
}

unsafe fn read_c_str<'a>(ptr: *const c_char) -> Result<&'a str, &'static str> {
    if ptr.is_null() {
        return Err("null pointer argument");
    }
    CStr::from_ptr(ptr)
        .to_str()
        .map_err(|_| "argument is not valid UTF-8")
}

/// Returns a static, NUL-terminated crate version string (do NOT free).
#[no_mangle]
pub extern "C" fn ps_engine_version() -> *const c_char {
    ENGINE_VERSION_CSTR.as_ptr() as *const c_char
}

/// Classifies a file extension (case-insensitive) using the embedded `formats.json` registry.
///
/// Returns a heap-allocated UTF-8 JSON matching `FormatClassifyResponse`.
/// Caller MUST release the returned pointer using [`ps_string_free`].
#[no_mangle]
pub unsafe extern "C" fn ps_format_classify_json(ext_utf8: *const c_char) -> *mut c_char {
    let outcome = panic::catch_unwind(AssertUnwindSafe(|| {
        let ext = match read_c_str(ext_utf8) {
            Ok(s) => s,
            Err(e) => return err_c_json(e),
        };
        let c = FormatRegistry::global().classify_extension(ext);
        into_c_json(&FormatClassifyResponse {
            ok: true,
            extension: c.extension,
            known: c.known,
            category: c.category,
            scan_type: c.scan_type,
            is_document_package: c.is_document_package,
            preview_tier: c.preview_tier,
            notes: c.notes,
        })
    }));
    outcome.unwrap_or_else(|_| err_c_json("panic in ps_format_classify_json"))
}

/// Returns the 5 canonical persona presets from `formats.json` as UTF-8 JSON (`PersonaPresetsResponse`).
///
/// Caller MUST release the returned pointer using [`ps_string_free`].
#[no_mangle]
pub extern "C" fn ps_persona_presets_json() -> *mut c_char {
    let outcome = panic::catch_unwind(AssertUnwindSafe(|| {
        let presets = FormatRegistry::global().persona_presets();
        into_c_json(&PersonaPresetsResponse { ok: true, presets })
    }));
    outcome.unwrap_or_else(|_| err_c_json("panic in ps_persona_presets_json"))
}

/// Runs O(1) preview inspection on `path_utf8` with an optional byte read budget (`0` = 2 MiB default).
///
/// Returns a heap-allocated UTF-8 JSON matching `PreviewInspectResponse`.
/// Caller MUST release the returned pointer using [`ps_string_free`].
#[no_mangle]
pub unsafe extern "C" fn ps_preview_inspect_json(
    path_utf8: *const c_char,
    max_budget_bytes: u64,
) -> *mut c_char {
    let outcome = panic::catch_unwind(AssertUnwindSafe(|| {
        let path = match read_c_str(path_utf8) {
            Ok(s) => s,
            Err(e) => return err_c_json(e),
        };
        let budget = if max_budget_bytes == 0 {
            DEFAULT_PREVIEW_READ_BUDGET
        } else {
            max_budget_bytes
        };
        let source = match PreviewSource::from_path(path) {
            Ok(s) => s.with_budget(budget),
            Err(e) => return err_c_json(&e.to_string()),
        };
        let registry = PreviewProviderRegistry::with_defaults();
        match registry.inspect(&source) {
            Ok(result) => into_c_json(&PreviewInspectResponse {
                ok: true,
                provider_id: result.provider_id,
                stage: result.stage,
                bytes_read: result.bytes_read,
                payload: result.payload,
            }),
            Err(e) => err_c_json(&e.to_string()),
        }
    }));
    outcome.unwrap_or_else(|_| err_c_json("panic in ps_preview_inspect_json"))
}

/// Reads an O(1) byte-offset virtual text viewport from `path_utf8`.
///
/// Passing `0` for `max_bytes` or `max_lines` uses defaults (64 KiB / 400 lines).
/// Returns a heap-allocated UTF-8 JSON matching `VirtualTextWindowResponse`.
/// Caller MUST release the returned pointer using [`ps_string_free`].
#[no_mangle]
pub unsafe extern "C" fn ps_virtual_text_window_json(
    path_utf8: *const c_char,
    byte_offset: u64,
    max_bytes: u32,
    max_lines: u32,
) -> *mut c_char {
    let outcome = panic::catch_unwind(AssertUnwindSafe(|| {
        let path = match read_c_str(path_utf8) {
            Ok(s) => s,
            Err(e) => return err_c_json(e),
        };
        let file_src = match FileByteSource::open(path) {
            Ok(s) => s,
            Err(e) => return err_c_json(&e.to_string()),
        };
        let req_bytes = if max_bytes == 0 {
            DEFAULT_VIRTUAL_TEXT_WINDOW_BYTES
        } else {
            (max_bytes as usize).min(MAX_VIRTUAL_TEXT_WINDOW_BYTES)
        };
        let req_lines = if max_lines == 0 {
            DEFAULT_VIRTUAL_TEXT_MAX_LINES
        } else {
            max_lines as usize
        };
        // Allow 2x window + alignment overhead because ratio == 1.0 scans the tail once
        // backwards to align on the final `max_lines` lines before decoding the viewport.
        let budgeted = BudgetedByteSource::new(file_src, (req_bytes * 2 + 8192) as u64);
        match VirtualTextViewportProvider::read_window(
            &budgeted,
            VirtualTextOptions {
                offset: byte_offset,
                max_bytes: req_bytes,
                max_lines: req_lines,
                align_to_line_boundary: true,
            },
        ) {
            Ok(window) => into_c_json(&VirtualTextWindowResponse { ok: true, window }),
            Err(e) => err_c_json(&e.to_string()),
        }
    }));
    outcome.unwrap_or_else(|_| err_c_json("panic in ps_virtual_text_window_json"))
}

/// Reads an O(1) virtual text viewport jumped directly to normalized byte ratio `0.0..=1.0`.
///
/// Passing `0` for `max_bytes` or `max_lines` uses defaults (64 KiB / 400 lines).
/// Returns a heap-allocated UTF-8 JSON matching `VirtualTextWindowResponse`.
/// Caller MUST release the returned pointer using [`ps_string_free`].
#[no_mangle]
pub unsafe extern "C" fn ps_virtual_text_ratio_json(
    path_utf8: *const c_char,
    ratio: f64,
    max_bytes: u32,
    max_lines: u32,
) -> *mut c_char {
    let outcome = panic::catch_unwind(AssertUnwindSafe(|| {
        let path = match read_c_str(path_utf8) {
            Ok(s) => s,
            Err(e) => return err_c_json(e),
        };
        let file_src = match FileByteSource::open(path) {
            Ok(s) => s,
            Err(e) => return err_c_json(&e.to_string()),
        };
        let req_bytes = if max_bytes == 0 {
            DEFAULT_VIRTUAL_TEXT_WINDOW_BYTES
        } else {
            (max_bytes as usize).min(MAX_VIRTUAL_TEXT_WINDOW_BYTES)
        };
        let req_lines = if max_lines == 0 {
            DEFAULT_VIRTUAL_TEXT_MAX_LINES
        } else {
            max_lines as usize
        };
        // Allow 2x window + alignment overhead because ratio == 1.0 scans the tail once
        // backwards to align on the final `max_lines` lines before decoding the viewport.
        let budgeted = BudgetedByteSource::new(file_src, (req_bytes * 2 + 8192) as u64);
        match VirtualTextViewportProvider::read_window_at_ratio(
            &budgeted, ratio, req_bytes, req_lines,
        ) {
            Ok(window) => into_c_json(&VirtualTextWindowResponse { ok: true, window }),
            Err(e) => err_c_json(&e.to_string()),
        }
    }));
    outcome.unwrap_or_else(|_| err_c_json("panic in ps_virtual_text_ratio_json"))
}

/// Reads an O(1) bounded virtual hex + Shannon entropy + printable strings viewport from `path_utf8`.
///
/// Passing `0` for `max_bytes` uses default 4 KiB (capped at 64 KiB); passing `0` for `bytes_per_row`
/// uses default 16 B/row (clamped to 8..=32).
/// Returns a heap-allocated UTF-8 JSON matching `VirtualHexWindowResponse`.
/// Caller MUST release the returned pointer using [`ps_string_free`].
#[no_mangle]
pub unsafe extern "C" fn ps_virtual_hex_window_json(
    path_utf8: *const c_char,
    byte_offset: u64,
    max_bytes: u32,
    bytes_per_row: u32,
) -> *mut c_char {
    let outcome = panic::catch_unwind(AssertUnwindSafe(|| {
        let path = match read_c_str(path_utf8) {
            Ok(s) => s,
            Err(e) => return err_c_json(e),
        };
        let file_src = match FileByteSource::open(path) {
            Ok(s) => s,
            Err(e) => return err_c_json(&e.to_string()),
        };
        let req_bytes = if max_bytes == 0 {
            DEFAULT_HEX_WINDOW_BYTES
        } else {
            (max_bytes as usize).min(MAX_HEX_WINDOW_BYTES)
        };
        let req_row = if bytes_per_row == 0 {
            DEFAULT_HEX_BYTES_PER_ROW
        } else {
            bytes_per_row
        };
        let budgeted = BudgetedByteSource::new(file_src, (req_bytes + 4096) as u64);
        match VirtualHexInspector::read_window(&budgeted, byte_offset, req_bytes, req_row) {
            Ok(window) => into_c_json(&VirtualHexWindowResponse { ok: true, window }),
            Err(e) => err_c_json(&e.to_string()),
        }
    }));
    outcome.unwrap_or_else(|_| err_c_json("panic in ps_virtual_hex_window_json"))
}

/// Frees a UTF-8 JSON string returned by any `ps_*_json` function. Safe to pass `NULL`.
#[no_mangle]
pub unsafe extern "C" fn ps_string_free(ptr: *mut c_char) {
    if !ptr.is_null() {
        let _ = panic::catch_unwind(AssertUnwindSafe(|| {
            drop(CString::from_raw(ptr));
        }));
    }
}
