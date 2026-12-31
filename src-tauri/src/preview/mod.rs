pub mod video_decoder;

use crate::models::{
    file_ext_lower, ArchiveEntryPreviewContent, CloudSyncStatus, FileCategory, ImageExifSummary,
    InfoCardField, PreviewPayload, SheetPreview, StructuredInfoCard,
};
use crate::parsers::{
    encoding::decode_text_smart,
    international::{
        find_matching_installed_app, parse_affinity_thumbnail, parse_clip_studio,
        parse_installer_card, parse_jupyter_notebook, parse_kindle_ebook, parse_mindnode,
        parse_note_container, parse_procreate_thumbnail, parse_url_or_diagram, parse_webloc,
    },
    office::{parse_delimited_bytes, parse_office_or_hwpx, parse_spreadsheet},
    ole2::{parse_hwp, parse_ichitaro_jtd, parse_ole2_office_doc, parse_outlook_msg},
    rich_formats::{
        extract_html_title, extract_mhtml_body, parse_contact_or_calendar, parse_eml, parse_epub,
        parse_json, parse_json_bytes_smart, parse_jsonl, parse_markdown_blocks, parse_plist,
        parse_sqlite_tables, parse_subtitles, parse_webarchive, parse_xmind, read_bounded,
        strip_html_tags,
    },
    zip_reader::{
        archive_temp_dir, can_inspect_entries, decompress_single_stream_prefix,
        detect_compressed_stream_kind, extract_single_entry_to_file, extract_zip_entry_prefix,
        is_zip_container, list_archive_entries, looks_like_tar_header,
    },
};
use crate::platform;
use base64::Engine;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// Generate structured `PreviewPayload` for any supported file across all 22 PeekSort payload kinds.
/// Shielded with `catch_unwind` so a malformed/corrupt file can never crash the desktop app.
pub fn build_preview(path: &Path, installed_apps: &[String]) -> PreviewPayload {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        build_preview_inner(path, installed_apps)
    })) {
        Ok(payload) => payload,
        Err(_) => PreviewPayload::MetadataFallback {
            path: path.to_string_lossy().to_string(),
            shell_thumbnail_data_url: None,
        },
    }
}

fn build_preview_inner(path: &Path, installed_apps: &[String]) -> PreviewPayload {
    // 0. Guard: never trigger automatic download for pure cloud placeholders
    let (cloud_provider, cloud_status) = platform::detect_cloud_status(path);
    if cloud_status == CloudSyncStatus::CloudOnly {
        let filename = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("Cloud File")
            .to_string();
        let size_bytes = path.metadata().map(|m| m.len()).unwrap_or(0);
        return PreviewPayload::CloudPlaceholder {
            filename,
            size_bytes,
            cloud_provider,
        };
    }

    let path_str = path.to_string_lossy().to_string();
    let ext = file_ext_lower(path);
    let category = FileCategory::from_extension(&ext);

    // 1. Special format overrides regardless of broad category
    match ext.as_str() {
        "gguf" | "safetensors" | "torrent" | "parquet" | "dxf" | "gcode" => {
            if let Some(payload) = build_core_preview_payload(path, &ext, true) {
                return payload;
            }
        }
        "svg" => {
            if let Some(raw) = read_bounded(path, 512 * 1024) {
                let (text, enc) = decode_text_smart(&raw, raw.len() >= 512 * 1024);
                let all_lines: Vec<String> = text.lines().map(|s| s.to_string()).collect();
                let truncated = all_lines.len() > 600 || raw.len() >= 512 * 1024;
                let lines = all_lines.into_iter().take(600).collect();
                return PreviewPayload::Svg {
                    path: path_str,
                    source_lines: lines,
                    truncated,
                    encoding_name: enc,
                };
            }
        }
        "epub" => {
            if let Some(book) = parse_epub(path) {
                return PreviewPayload::Epub {
                    path: path_str,
                    book,
                };
            }
        }
        "mobi" | "azw3" | "azw" => {
            if let Some(book) = parse_kindle_ebook(path) {
                return PreviewPayload::Epub {
                    path: path_str,
                    book,
                };
            }
        }
        "xmind" => {
            if let Some(mind_map) = parse_xmind(path) {
                return PreviewPayload::Xmind {
                    path: path_str,
                    mind_map,
                };
            }
        }
        "mindnode" => {
            if let Some(mind_map) = parse_mindnode(path) {
                return PreviewPayload::Xmind {
                    path: path_str,
                    mind_map,
                };
            }
        }
        "goodnotes" | "note" => {
            if let Some(note) = parse_note_container(path) {
                let shell_thumb = if note.thumbnail_data_url.is_none() {
                    platform::get_shell_thumbnail_png(path, 1024)
                } else {
                    None
                };
                return PreviewPayload::Document {
                    path: path_str,
                    format_label: ext.to_uppercase(),
                    is_pdf: false,
                    page_count: note.page_count,
                    snippet: note.snippet,
                    embedded_thumbnail_data_url: note.thumbnail_data_url,
                    shell_thumbnail_data_url: shell_thumb,
                };
            }
        }
        "msg" => {
            if let Some(message) = parse_outlook_msg(path) {
                return PreviewPayload::Email {
                    path: path_str,
                    message,
                };
            }
        }
        "eml" | "emlx" => {
            if let Some(message) = parse_eml(path) {
                return PreviewPayload::Email {
                    path: path_str,
                    message,
                };
            }
        }
        "mhtml" | "mht" => {
            if let Some((title, html, extracted)) = extract_mhtml_body(path) {
                let all_lines: Vec<String> = html.lines().map(|s| s.to_string()).collect();
                let truncated = all_lines.len() > 600;
                let source_lines = all_lines.into_iter().take(600).collect();
                return PreviewPayload::Html {
                    path: path_str,
                    title,
                    source_lines,
                    extracted_text: extracted,
                    truncated,
                    encoding_name: "MHTML".into(),
                    inline_html: Some(html),
                };
            }
            if let Some(message) = parse_eml(path) {
                return PreviewPayload::Email {
                    path: path_str,
                    message,
                };
            }
        }
        "webarchive" => {
            if let Some((title, inline_html, source_lines, extracted)) = parse_webarchive(path) {
                return PreviewPayload::Html {
                    path: path_str,
                    title,
                    source_lines,
                    extracted_text: extracted,
                    truncated: false,
                    encoding_name: "WebArchive".into(),
                    inline_html: Some(inline_html),
                };
            }
        }
        "hwp" => {
            if let Some(hwp) = parse_hwp(path) {
                let shell_thumb = if hwp.preview_image_data_url.is_none() {
                    platform::get_shell_thumbnail_png(path, 1024)
                } else {
                    None
                };
                return PreviewPayload::Document {
                    path: path_str,
                    format_label: "HWP 5.0".into(),
                    is_pdf: false,
                    page_count: None,
                    snippet: hwp.snippet,
                    embedded_thumbnail_data_url: hwp.preview_image_data_url,
                    shell_thumbnail_data_url: shell_thumb,
                };
            }
        }
        "jtd" => {
            if let Some(snippet) = parse_ichitaro_jtd(path) {
                return PreviewPayload::Document {
                    path: path_str,
                    format_label: "Ichitaro (.jtd)".into(),
                    is_pdf: false,
                    page_count: None,
                    snippet: Some(snippet),
                    embedded_thumbnail_data_url: None,
                    shell_thumbnail_data_url: platform::get_shell_thumbnail_png(path, 1024),
                };
            }
        }
        "clip" => {
            let (thumb, w, h) = match parse_clip_studio(path) {
                Some((t, pw, ph)) => (Some(t), pw, ph),
                None => (None, None, None),
            };
            let shell_thumb = if thumb.is_none() {
                platform::get_shell_thumbnail_png(path, 1024)
            } else {
                None
            };
            return PreviewPayload::Design {
                path: path_str,
                format: "Clip Studio Paint".into(),
                pixel_width: w,
                pixel_height: h,
                is_pdf_compatible: false,
                embedded_thumbnail_data_url: thumb,
                shell_thumbnail_data_url: shell_thumb,
            };
        }
        "afdesign" | "afphoto" | "afpub" => {
            let (thumb, w, h) = match parse_affinity_thumbnail(path) {
                Some((t, pw, ph)) => (Some(t), pw, ph),
                None => (None, None, None),
            };
            let shell_thumb = if thumb.is_none() {
                platform::get_shell_thumbnail_png(path, 1024)
            } else {
                None
            };
            return PreviewPayload::Design {
                path: path_str,
                format: format!("Affinity ({})", ext.to_uppercase()),
                pixel_width: w,
                pixel_height: h,
                is_pdf_compatible: false,
                embedded_thumbnail_data_url: thumb,
                shell_thumbnail_data_url: shell_thumb,
            };
        }
        "procreate" => {
            let (thumb, w, h) = match parse_procreate_thumbnail(path) {
                Some((t, pw, ph)) => (Some(t), pw, ph),
                None => (None, None, None),
            };
            let shell_thumb = if thumb.is_none() {
                platform::get_shell_thumbnail_png(path, 1024)
            } else {
                None
            };
            return PreviewPayload::Design {
                path: path_str,
                format: "PROCREATE".into(),
                pixel_width: w,
                pixel_height: h,
                is_pdf_compatible: false,
                embedded_thumbnail_data_url: thumb,
                shell_thumbnail_data_url: shell_thumb,
            };
        }
        "psd" | "psb" => {
            let (w, h, composite_or_thumb) = parse_psd_preview(path);
            let is_high_res_embedded = composite_or_thumb
                .as_ref()
                .map(|(_, tw, th)| (*tw).max(*th) >= 320)
                .unwrap_or(false);
            let (embedded_thumb, shell_thumb) = if is_high_res_embedded {
                (composite_or_thumb.map(|(url, _, _)| url), None)
            } else {
                // Photoshop 8BIM Resource 1036/1033 thumbnails are typically <= 160x120.
                // Prefer Windows Shell thumbnail (1024px) if installed, falling back to 8BIM thumb.
                let tiny_embedded = composite_or_thumb.map(|(url, _, _)| url);
                let shell = platform::get_shell_thumbnail_png(path, 1024);
                (None, shell.or(tiny_embedded))
            };
            return PreviewPayload::Design {
                path: path_str,
                format: ext.to_uppercase(),
                pixel_width: w,
                pixel_height: h,
                is_pdf_compatible: false,
                embedded_thumbnail_data_url: embedded_thumb,
                shell_thumbnail_data_url: shell_thumb,
            };
        }
        "ipynb" => {
            if let Some((blocks, source_lines, enc)) = parse_jupyter_notebook(path) {
                return PreviewPayload::Markdown {
                    path: path_str,
                    blocks,
                    source_lines,
                    extracted_text: None,
                    truncated: false,
                    encoding_name: enc,
                };
            }
        }
        "webloc" => {
            if let Some((card, source_lines, enc)) = parse_webloc(path) {
                return PreviewPayload::InfoCard {
                    path: path_str,
                    card,
                    source_lines,
                    truncated: false,
                    encoding_name: enc,
                };
            }
        }
        "url" | "excalidraw" | "drawio" => {
            if let Some((card, source_lines, enc)) = parse_url_or_diagram(path) {
                return PreviewPayload::InfoCard {
                    path: path_str,
                    card,
                    source_lines,
                    truncated: false,
                    encoding_name: enc,
                };
            }
        }
        "vcf" | "ics" => {
            if let Some((card, source_lines, enc)) = parse_contact_or_calendar(path) {
                return PreviewPayload::InfoCard {
                    path: path_str,
                    card,
                    source_lines,
                    truncated: false,
                    encoding_name: enc,
                };
            }
        }
        "json" => {
            if let Some(result) = parse_json(path) {
                return PreviewPayload::StructuredData {
                    path: path_str,
                    result,
                };
            }
        }
        "jsonl" | "ndjson" => {
            if let Some(result) = parse_jsonl(path) {
                return PreviewPayload::StructuredData {
                    path: path_str,
                    result,
                };
            }
        }
        "plist" => {
            if let Some(result) = parse_plist(path) {
                return PreviewPayload::StructuredData {
                    path: path_str,
                    result,
                };
            }
        }
        "sqlite" | "sqlite3" | "db" => {
            let tables = parse_sqlite_tables(path, 24, 200);
            if !tables.is_empty() {
                return PreviewPayload::Spreadsheet {
                    path: path_str,
                    sheets: tables,
                };
            }
        }
        "srt" | "vtt" | "ass" | "ssa" | "lrc" => {
            if let Some((cues, source_lines, truncated, enc)) = parse_subtitles(path) {
                return PreviewPayload::Subtitle {
                    path: path_str,
                    cues,
                    source_lines,
                    truncated,
                    encoding_name: enc,
                };
            }
            return build_plain_text_preview(path);
        }
        "ttf" | "otf" | "ttc" | "otc" | "woff" | "woff2" => {
            let meta = inspect_font_metadata(path);
            let fallback_family = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("Font")
                .to_string();
            return PreviewPayload::Font {
                path: path_str,
                format: ext.to_uppercase(),
                family_name: meta.family_name.unwrap_or(fallback_family),
                style_name: meta.style_name,
                post_script_name: meta.post_script_name,
                glyph_count: meta.glyph_count,
            };
        }
        "obj" | "stl" | "glb" | "gltf" | "usdz" | "dae" | "blend" | "ply" => {
            let (verts, faces) = if ext == "obj" {
                inspect_obj_stats(path)
            } else if ext == "stl" {
                inspect_stl_stats(path)
            } else {
                (None, None)
            };
            return PreviewPayload::Model3D {
                path: path_str,
                format: ext.to_uppercase(),
                vertex_count: verts,
                face_count: faces,
            };
        }
        "md" | "markdown" | "mdx" => {
            if let Some(raw) = read_bounded(path, 512 * 1024) {
                let (text, enc) = decode_text_smart(&raw, raw.len() >= 512 * 1024);
                let blocks = parse_markdown_blocks(&text);
                let all_lines: Vec<String> = text.lines().map(|s| s.to_string()).collect();
                let truncated = all_lines.len() > 800 || raw.len() >= 512 * 1024;
                let source_lines = all_lines.into_iter().take(800).collect();
                let extracted = Some(text.chars().take(1600).collect());
                return PreviewPayload::Markdown {
                    path: path_str,
                    blocks,
                    source_lines,
                    extracted_text: extracted,
                    truncated,
                    encoding_name: enc,
                };
            }
        }
        "html" | "htm" | "xhtml" => {
            if let Some(raw) = read_bounded(path, 512 * 1024) {
                let (text, enc) = decode_text_smart(&raw, raw.len() >= 512 * 1024);
                let title = extract_html_title(&text);
                let extracted = Some(strip_html_tags(&text));
                let all_lines: Vec<String> = text.lines().map(|s| s.to_string()).collect();
                let truncated = all_lines.len() > 800 || raw.len() >= 512 * 1024;
                let source_lines = all_lines.into_iter().take(800).collect();
                return PreviewPayload::Html {
                    path: path_str,
                    title,
                    source_lines,
                    extracted_text: extracted,
                    truncated,
                    encoding_name: enc,
                    inline_html: Some(truncate_html_safely(&text, 120_000)),
                };
            }
        }
        _ => {}
    }

    // 2. Category-based routing
    match category {
        FileCategory::Image => build_image_preview(path, &ext),
        FileCategory::Spreadsheet => {
            if ext == "numbers" {
                return build_document_preview(path, &ext);
            }
            let sheets = parse_spreadsheet(path, 200);
            if !sheets.is_empty() {
                PreviewPayload::Spreadsheet {
                    path: path_str,
                    sheets,
                }
            } else if ext == "et" {
                build_document_preview(path, &ext)
            } else {
                PreviewPayload::MetadataFallback {
                    path: path_str,
                    shell_thumbnail_data_url: platform::get_shell_thumbnail_png(path, 1024),
                }
            }
        }
        FileCategory::Document => build_document_preview(path, &ext),
        FileCategory::Video => build_video_preview(path),
        FileCategory::Audio => build_audio_preview(path),
        FileCategory::Archive => build_archive_preview(path),
        FileCategory::Installer => build_installer_preview(path, &ext, installed_apps),
        FileCategory::Design => {
            let is_pdf_compat = matches!(ext.as_str(), "ai" | "eps") && has_pdf_magic(path);
            let mut summary = parse_office_or_hwpx(path);
            // For legacy non-PDF `.ai` / `.eps`, check for DOS binary EPS embedded TIFF preview (`C5 D0 D3 C6`)
            if !is_pdf_compat
                && summary.thumbnail_data_url.is_none()
                && matches!(ext.as_str(), "ai" | "eps")
            {
                if let Some((url, tw, th)) = extract_binary_eps_tiff_preview(path) {
                    summary.thumbnail_data_url = Some(url);
                    summary.thumbnail_width = Some(tw);
                    summary.thumbnail_height = Some(th);
                }
            }
            let shell_thumb = if !is_pdf_compat && summary.thumbnail_data_url.is_none() {
                platform::get_shell_thumbnail_png(path, 1024)
            } else {
                None
            };
            PreviewPayload::Design {
                path: path_str,
                format: ext.to_uppercase(),
                pixel_width: summary.thumbnail_width,
                pixel_height: summary.thumbnail_height,
                is_pdf_compatible: is_pdf_compat,
                embedded_thumbnail_data_url: summary.thumbnail_data_url,
                shell_thumbnail_data_url: shell_thumb,
            }
        }
        FileCategory::PlainText => build_plain_text_preview(path),
        FileCategory::Other => {
            if let Some(payload) = build_core_preview_payload(path, &ext, false) {
                payload
            } else {
                PreviewPayload::MetadataFallback {
                    path: path_str,
                    shell_thumbnail_data_url: platform::get_shell_thumbnail_png(path, 1024),
                }
            }
        }
    }
}

/// Phase 3 Large-Image Subsampled Viewport thresholds (ARCHITECTURE.md Section 3 & 4).
pub const HUGE_IMAGE_FILE_BYTES: u64 = 20 * 1024 * 1024;
pub const HUGE_IMAGE_EDGE_PX: u32 = 4096;
pub const VIEWPORT_PREVIEW_MAX_EDGE_PX: u32 = 2400;
const MAX_IN_PROCESS_RASTER_DECODE_BYTES: u64 = 128 * 1024 * 1024;
const MAX_IN_PROCESS_RASTER_PIXELS: u64 = 64_000_000;

/// Returns `true` when an image exceeds Phase 3 huge-image thresholds (`> 20 MB` or `> 4096 px` edge)
/// and must be served via a subsampled viewport (`<= 2400 px`) instead of full-resolution decode.
pub fn should_use_subsampled_image_viewport(
    file_size_bytes: u64,
    dims: Option<(u32, u32)>,
) -> bool {
    file_size_bytes > HUGE_IMAGE_FILE_BYTES
        || dims.map_or(false, |(w, h)| w > HUGE_IMAGE_EDGE_PX || h > HUGE_IMAGE_EDGE_PX)
}

fn build_image_preview(path: &Path, ext: &str) -> PreviewPayload {
    let path_str = path.to_string_lossy().to_string();
    let (exif, orientation) = extract_exif_and_orientation(path);
    let is_raw = matches!(
        ext,
        "raw" | "cr2" | "cr3" | "nef" | "arw" | "dng" | "raf" | "orf" | "rw2" | "pef" | "srw"
    );

    if is_raw {
        // Tier 1: O(1) seek-first CR3 PRVW / TIFF-IFD JPEG extractor (< 30 ms even on 500 MB RAW!)
        let (mut embedded, mut rw, mut rh) = match extract_raw_embedded_jpeg(path, orientation) {
            Some((url, w, h)) => (Some(url), w, h),
            None => (None, None, None),
        };
        // Tier 2: Windows Imaging Component (WIC Raw Image Extension)
        if embedded.is_none() {
            if let Some((url, w, h)) = platform::decode_image_via_wic_data_url(path, 2048) {
                embedded = Some(url);
                rw = Some(w);
                rh = Some(h);
            }
        }
        // Tier 3: Windows Shell thumbnail fallback
        let shell_thumb = if embedded.is_none() {
            platform::get_shell_thumbnail_png(path, 1024)
        } else {
            None
        };
        return PreviewPayload::Image {
            path: path_str,
            pixel_width: rw,
            pixel_height: rh,
            color_model: Some("RAW".into()),
            frame_count: 1,
            is_animated: false,
            exif,
            embedded_preview_data_url: embedded,
            shell_thumbnail_data_url: shell_thumb,
        };
    }

    // HEIC / HEIF multi-tier Windows decoder (< 250 ms, zero size limit):
    // 1. ISO-BMFF `ispe` dimension probe (< 2 ms)
    // 2. Windows WIC native HEIF codec (crisp <= 2048px JPEG)
    // 3. Embedded JPEG thumbnail inside HEIC EXIF/mdat (works even with ZERO Windows HEIF extensions!)
    // 4. Windows Shell thumbnail (third-party Explorer handlers like CopyTrans / PowerToys)
    // 5. Local FFmpeg single-frame pipe fallback
    if matches!(ext, "heic" | "heif" | "heics" | "hif") {
        let mut dims = probe_heic_ispe_dimensions(path).map(|(w, h)| {
            if matches!(orientation, 5..=8) { (h, w) } else { (w, h) }
        });
        let mut embedded: Option<String> = None;
        if let Some((url, w, h)) = platform::decode_image_via_wic_data_url(path, 2048) {
            embedded = Some(url);
            if dims.is_none() {
                dims = Some((w, h));
            }
        }
        let mut shell_thumb: Option<String> = None;
        if embedded.is_none() {
            shell_thumb = platform::get_shell_thumbnail_png(path, 1024);
        }
        if embedded.is_none() && shell_thumb.is_none() {
            if let Some((url, w, h)) = extract_heic_embedded_jpeg_fallback(path, orientation) {
                embedded = Some(url);
                if dims.is_none() {
                    if let (Some(pw), Some(ph)) = (w, h) {
                        dims = Some((pw, ph));
                    }
                }
            }
        }
        if embedded.is_none() && shell_thumb.is_none() {
            embedded = video_decoder::extract_ffmpeg_still_image_data_url(path, 1600);
        }
        return PreviewPayload::Image {
            path: path_str,
            pixel_width: dims.map(|(w, _)| w),
            pixel_height: dims.map(|(_, h)| h),
            color_model: Some("HEIF".into()),
            frame_count: 1,
            is_animated: false,
            exif,
            embedded_preview_data_url: embedded,
            shell_thumbnail_data_url: shell_thumb,
        };
    }

    let (raw_dims, color_model) = probe_image_dims_and_color(path, ext);
    let mut dims = raw_dims.map(|(w, h)| {
        if matches!(orientation, 5..=8) {
            (h, w)
        } else {
            (w, h)
        }
    });
    let (frame_count, is_animated) = detect_image_animation(path, ext);
    let file_size_bytes = path.metadata().map(|m| m.len()).unwrap_or(0);
    let is_huge_image = should_use_subsampled_image_viewport(file_size_bytes, dims);

    // WebView2 (Chromium) cannot natively decode TIFF; try Windows WIC first (handles huge & CMYK TIFFs
    // with zero size limit!), then bounded Rust `image` crate (never OOMs on 10GB rasters), falling back to Shell thumbnail.
    // For ultra-high-res (> 4096px or > 20 MB) web rasters, prefer WIC streaming <= 2400px viewport downsample
    // (or bounded software downsample) so WebView2 never decodes 100MP+ rasters on the UI thread.
    let embedded_preview = if matches!(ext, "tif" | "tiff") {
        if let Some((url, w, h)) =
            platform::decode_image_via_wic_data_url(path, VIEWPORT_PREVIEW_MAX_EDGE_PX)
        {
            if dims.is_none() {
                dims = Some((w, h));
            }
            Some(url)
        } else {
            transcode_tiff_to_preview_data_url(path, orientation, VIEWPORT_PREVIEW_MAX_EDGE_PX)
        }
    } else if is_huge_image && !is_animated && matches!(ext, "jpg" | "jpeg" | "png" | "webp" | "bmp") {
        if let Some((url, w, h)) =
            platform::decode_image_via_wic_data_url(path, VIEWPORT_PREVIEW_MAX_EDGE_PX)
        {
            if dims.is_none() {
                dims = Some((w, h));
            }
            Some(url)
        } else {
            decode_image_file_bounded(path)
                .map(|img| apply_exif_orientation(img, orientation))
                .and_then(|img| encode_dynamic_image_to_web_data_url(img, VIEWPORT_PREVIEW_MAX_EDGE_PX))
                .map(|(url, _, _)| url)
        }
    } else {
        None
    };

    let needs_shell_fallback = embedded_preview.is_none()
        && (is_huge_image
            || matches!(
                ext,
                "icns" | "tif" | "tiff" | "jxl" | "jp2" | "tga" | "hdr" | "exr"
            ));
    let shell_thumb = if needs_shell_fallback {
        platform::get_shell_thumbnail_png(path, 1024)
    } else {
        None
    };

    PreviewPayload::Image {
        path: path_str,
        pixel_width: dims.map(|(w, _)| w),
        pixel_height: dims.map(|(_, h)| h),
        color_model,
        frame_count,
        is_animated,
        exif,
        embedded_preview_data_url: embedded_preview,
        shell_thumbnail_data_url: shell_thumb,
    }
}

fn build_document_preview(path: &Path, ext: &str) -> PreviewPayload {
    let path_str = path.to_string_lossy().to_string();
    if ext == "pdf" {
        let (pages, snippet) = inspect_pdf_summary(path);
        return PreviewPayload::Document {
            path: path_str,
            format_label: "PDF".into(),
            is_pdf: true,
            page_count: pages,
            snippet,
            embedded_thumbnail_data_url: None,
            shell_thumbnail_data_url: None,
        };
    }
    if ext == "rtf" || ext == "rtfd" {
        let rtf_target = if ext == "rtfd" && path.is_dir() {
            path.join("TXT.rtf")
        } else {
            path.to_path_buf()
        };
        if let Some(raw) = read_bounded(&rtf_target, 512 * 1024) {
            let raw_str = String::from_utf8_lossy(&raw);
            let stripped = strip_rtf(&raw_str, 4000);
            return PreviewPayload::RichText {
                path: path_str,
                plain_text_snippet: if stripped.is_empty() {
                    None
                } else {
                    Some(stripped)
                },
            };
        }
    }

    let summary = if matches!(ext, "doc" | "ppt" | "wps" | "dps" | "et") {
        parse_ole2_office_doc(path).unwrap_or_else(|| parse_office_or_hwpx(path))
    } else {
        parse_office_or_hwpx(path)
    };

    // Apple iWork (`.pages` / `.key` / `.numbers`) with embedded `QuickLook/Preview.pdf`:
    // render full multi-page PDF seamlessly via PeekSort's unbounded streaming PDF viewer!
    if let Some(ref pdf_ref) = summary.embedded_pdf_path {
        if path.is_dir() {
            let pdf_file = PathBuf::from(pdf_ref);
            if pdf_file.is_file() {
                let (pages, snippet) = inspect_pdf_summary(&pdf_file);
                return PreviewPayload::Document {
                    path: pdf_file.to_string_lossy().to_string(),
                    format_label: ext.to_uppercase(),
                    is_pdf: true,
                    page_count: pages.or(summary.page_count),
                    snippet: snippet.or(summary.snippet),
                    embedded_thumbnail_data_url: summary.thumbnail_data_url,
                    shell_thumbnail_data_url: None,
                };
            }
        } else {
            let temp_dir = archive_temp_dir("iwork_pdf");
            let _ = std::fs::create_dir_all(&temp_dir);
            let temp_pdf = temp_dir.join(format!("iwork_{}.pdf", uuid::Uuid::new_v4().simple()));
            if extract_single_entry_to_file(path, pdf_ref, &temp_pdf).is_ok() {
                register_temp_slot("iwork_pdf", &temp_pdf);
                let (pages, snippet) = inspect_pdf_summary(&temp_pdf);
                return PreviewPayload::Document {
                    path: temp_pdf.to_string_lossy().to_string(),
                    format_label: ext.to_uppercase(),
                    is_pdf: true,
                    page_count: pages.or(summary.page_count),
                    snippet: snippet.or(summary.snippet),
                    embedded_thumbnail_data_url: summary.thumbnail_data_url,
                    shell_thumbnail_data_url: None,
                };
            }
        }
    }

    let shell_thumb = if summary.thumbnail_data_url.is_none() {
        platform::get_shell_thumbnail_png(path, 1024)
    } else {
        None
    };

    PreviewPayload::Document {
        path: path_str,
        format_label: ext.to_uppercase(),
        is_pdf: false,
        page_count: summary.page_count,
        snippet: summary.snippet,
        embedded_thumbnail_data_url: summary.thumbnail_data_url,
        shell_thumbnail_data_url: shell_thumb,
    }
}

fn build_video_preview(path: &Path) -> PreviewPayload {
    let path_str = path.to_string_lossy().to_string();
    // O(1) container metadata parse (< 5 ms even on 50 GB MP4/MOV/MKV/WebM).
    // Deliberately skip blocking `get_shell_thumbnail_png` here so video preview renders in < 100 ms;
    // WebView2 `<video>` renders frame 1 directly, and unsupported codecs trigger fast MF/FFmpeg fallback!
    let (duration, width, height) = inspect_video_metadata(path).unwrap_or((0.0, None, None));
    PreviewPayload::Video {
        path: path_str,
        duration_seconds: duration,
        width,
        height,
        keyframes: vec![],
        shell_thumbnail_data_url: None,
    }
}

fn build_audio_preview(path: &Path) -> PreviewPayload {
    let path_str = path.to_string_lossy().to_string();
    let (duration, peaks, silence) = analyze_audio_waveform(path).unwrap_or((0.0, vec![], 0.0));
    PreviewPayload::Audio {
        path: path_str,
        duration_seconds: duration,
        waveform_peaks: peaks,
        leading_silence_seconds: silence,
    }
}

fn build_archive_preview(path: &Path) -> PreviewPayload {
    let path_str = path.to_string_lossy().to_string();
    let ext = file_ext_lower(path);
    let lower_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default();

    // Standalone single-file compressed streams (`.gz` / `.xz` / `.zst`, excluding `.tar.*`):
    // Decompress first 256 KB in pure Rust (< 40 ms even on 50 GB files!).
    // If decompressed payload is a TAR archive, fall through to TAR listing; otherwise preview directly!
    if matches!(ext.as_str(), "gz" | "xz" | "zst")
        && !lower_name.ends_with(".tar.gz")
        && !lower_name.ends_with(".tar.xz")
        && !lower_name.ends_with(".tar.zst")
    {
        if let Some(kind) = detect_compressed_stream_kind(path) {
            if let Some((prefix, truncated)) = decompress_single_stream_prefix(path, kind, 256 * 1024) {
                if !prefix.is_empty() && !looks_like_tar_header(&prefix) {
                    if let Some(payload) =
                        build_standalone_compressed_payload(&path_str, path, &ext, &prefix, truncated)
                    {
                        return payload;
                    }
                }
            }
        }
    }

    let can_inspect = can_inspect_entries(path);
    match list_archive_entries(path, 1200) {
        Ok(listing) => PreviewPayload::Archive {
            path: path_str,
            entries: listing.entries,
            total_uncompressed_bytes: listing.total_uncompressed_bytes,
            is_encrypted: listing.is_encrypted,
            format_note: listing.format_note,
            can_inspect_entries: can_inspect,
        },
        Err(err) => PreviewPayload::Archive {
            path: path_str,
            entries: vec![],
            total_uncompressed_bytes: 0,
            is_encrypted: false,
            format_note: Some(err),
            can_inspect_entries: false,
        },
    }
}

fn build_standalone_compressed_payload(
    path_str: &str,
    path: &Path,
    outer_ext: &str,
    prefix: &[u8],
    truncated: bool,
) -> Option<PreviewPayload> {
    let inner_name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("file")
        .to_string();
    let inner_ext = Path::new(&inner_name)
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default();
    let badge_prefix = outer_ext.to_uppercase();

    if inner_ext == "csv" || inner_ext == "tsv" {
        let delim = if inner_ext == "tsv" { '\t' } else { ',' };
        if let Some(mut sheet) = parse_delimited_bytes(prefix, &inner_name, delim, 200) {
            sheet.name = format!("{} ({badge_prefix})", sheet.name);
            return Some(PreviewPayload::Spreadsheet {
                path: path_str.to_string(),
                sheets: vec![sheet],
            });
        }
    }

    if inner_ext == "json" {
        if let Some(res) = parse_json_bytes_smart(prefix, &format!("{badge_prefix} → JSON"), truncated) {
            return Some(PreviewPayload::StructuredData {
                path: path_str.to_string(),
                result: res,
            });
        }
    }

    if matches!(inner_ext.as_str(), "md" | "markdown" | "mdx") {
        let (text, enc) = decode_text_smart(prefix, truncated);
        let blocks = parse_markdown_blocks(&text);
        let all_lines: Vec<String> = text.lines().map(|s| s.to_string()).collect();
        let line_trunc = all_lines.len() > 800 || truncated;
        let source_lines = all_lines.into_iter().take(800).collect();
        return Some(PreviewPayload::Markdown {
            path: path_str.to_string(),
            blocks,
            source_lines,
            extracted_text: Some(text.chars().take(1600).collect()),
            truncated: line_trunc,
            encoding_name: format!("{badge_prefix} · {enc}"),
        });
    }

    if matches!(inner_ext.as_str(), "html" | "htm" | "xhtml") {
        let (text, enc) = decode_text_smart(prefix, truncated);
        let title = extract_html_title(&text);
        let all_lines: Vec<String> = text.lines().map(|s| s.to_string()).collect();
        let line_trunc = all_lines.len() > 800 || truncated;
        let source_lines = all_lines.into_iter().take(800).collect();
        return Some(PreviewPayload::Html {
            path: path_str.to_string(),
            title,
            source_lines,
            extracted_text: Some(strip_html_tags(&text)),
            truncated: line_trunc,
            encoding_name: format!("{badge_prefix} · {enc}"),
            inline_html: Some(truncate_html_safely(&text, 120_000)),
        });
    }

    // Printable text / log / SQL / XML / YAML / source stream
    let sample = &prefix[..prefix.len().min(4096)];
    let nul_count = sample.iter().filter(|&&b| b == 0).count();
    if !sample.is_empty() && (nul_count <= sample.len() / 20 || looks_like_utf16_text(sample)) {
        let (text, enc) = decode_text_smart(prefix, truncated);
        let char_count = text.chars().filter(|c| *c != '\n' && *c != '\r').count();
        let all_lines: Vec<String> = text.lines().map(|s| s.to_string()).collect();
        let line_trunc = all_lines.len() > 800 || truncated;
        let lines = all_lines.into_iter().take(800).collect();
        return Some(PreviewPayload::PlainText {
            path: path_str.to_string(),
            lines,
            truncated: line_trunc,
            encoding_name: format!("{badge_prefix} · {enc}"),
            character_count: char_count,
            is_prose_document: inner_ext == "txt",
        });
    }

    // Binary single-file compressed payload: show clean single-entry archive view
    let file_size = path.metadata().map(|m| m.len()).unwrap_or(0);
    Some(PreviewPayload::Archive {
        path: path_str.to_string(),
        entries: vec![crate::models::ArchiveEntry {
            id: inner_name.clone(),
            path: inner_name,
            is_directory: false,
            uncompressed_size: prefix.len() as u64,
        }],
        total_uncompressed_bytes: file_size,
        is_encrypted: false,
        format_note: Some(format!("{badge_prefix} compressed binary stream")),
        can_inspect_entries: false,
    })
}

fn build_installer_preview(path: &Path, ext: &str, installed_apps: &[String]) -> PreviewPayload {
    let path_str = path.to_string_lossy().to_string();
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let matched_app = find_matching_installed_app(stem, installed_apps);

    // Inspectable package/image containers (APK / IPA / IPSW / MSIX / APPX / ISO): show Archive view with installed hint
    if matches!(
        ext,
        "apk" | "ipa" | "ipsw" | "msix" | "appx" | "msixbundle" | "appxbundle" | "iso"
    ) {
        if let Ok(listing) = list_archive_entries(path, 500) {
            if !listing.entries.is_empty() {
                let note = match matched_app {
                    Some(app) => format!(
                        "{} package · \"{}\" is already installed on this PC (safe to delete)",
                        ext.to_uppercase(),
                        app
                    ),
                    None => format!(
                        "{} package contents (read-only inspection)",
                        ext.to_uppercase()
                    ),
                };
                return PreviewPayload::Archive {
                    path: path_str,
                    entries: listing.entries,
                    total_uncompressed_bytes: listing.total_uncompressed_bytes,
                    is_encrypted: listing.is_encrypted,
                    format_note: Some(note),
                    can_inspect_entries: can_inspect_entries(path),
                };
            }
        }
    }

    let mut card = parse_installer_card(path, installed_apps);
    enrich_installer_card_with_core(path, &mut card);
    PreviewPayload::InfoCard {
        path: path_str,
        card,
        source_lines: vec![],
        truncated: false,
        encoding_name: "Binary".into(),
    }
}

fn core_preview_registry() -> &'static peeksort_preview_core::PreviewProviderRegistry {
    static REGISTRY: OnceLock<peeksort_preview_core::PreviewProviderRegistry> = OnceLock::new();
    REGISTRY.get_or_init(peeksort_preview_core::PreviewProviderRegistry::with_defaults)
}

/// O(1) byte-offset virtual text viewport reader backed by `peeksort_preview_core`.
/// Safe on 10GB+ log/CSV/JSONL files with constant memory and UTF-8 / line-boundary alignment.
pub fn read_virtual_text_window(
    path: &Path,
    byte_offset: u64,
    max_bytes: usize,
    max_lines: usize,
    align_to_line_boundary: bool,
) -> Result<peeksort_preview_core::VirtualTextWindow, String> {
    let fs_path = platform::to_windows_fs_path(path);
    let source = peeksort_preview_core::FileByteSource::open(&fs_path)
        .map_err(|e| format!("Cannot open file for virtual text window: {e}"))?;
    peeksort_preview_core::VirtualTextViewportProvider::read_window(
        &source,
        peeksort_preview_core::VirtualTextOptions {
            offset: byte_offset,
            max_bytes,
            max_lines,
            align_to_line_boundary,
        },
    )
    .map_err(|e| format!("Virtual text window read failed: {e}"))
}

/// O(1) ratio-based (`0.0..=1.0`) virtual text scrubber backed by `peeksort_preview_core`.
pub fn read_virtual_text_window_at_ratio(
    path: &Path,
    ratio: f64,
    max_bytes: usize,
    max_lines: usize,
) -> Result<peeksort_preview_core::VirtualTextWindow, String> {
    let fs_path = platform::to_windows_fs_path(path);
    let source = peeksort_preview_core::FileByteSource::open(&fs_path)
        .map_err(|e| format!("Cannot open file for virtual text ratio window: {e}"))?;
    peeksort_preview_core::VirtualTextViewportProvider::read_window_at_ratio(
        &source,
        ratio,
        max_bytes,
        max_lines,
    )
    .map_err(|e| format!("Virtual text ratio read failed: {e}"))
}

/// O(1) 10GB-safe virtual hex & printable strings inspector backed by `peeksort_preview_core`.
pub fn read_virtual_hex_window(
    path: &Path,
    byte_offset: u64,
    max_bytes: usize,
    bytes_per_row: u32,
) -> Result<peeksort_preview_core::VirtualHexWindow, String> {
    let fs_path = platform::to_windows_fs_path(path);
    let source = peeksort_preview_core::FileByteSource::open(&fs_path)
        .map_err(|e| format!("Cannot open file for virtual hex window: {e}"))?;
    peeksort_preview_core::VirtualHexInspector::read_window(
        &source,
        byte_offset,
        max_bytes,
        bytes_per_row,
    )
    .map_err(|e| format!("Virtual hex window read failed: {e}"))
}

/// O(1) 3D/CAD geometry wireframe preview (`dxf`, `gcode`, `stl`, `obj`, `ply`) via `peeksort_preview_core`.
pub fn build_geometry_wireframe_preview(path: &Path) -> Option<PreviewPayload> {
    let fs_path = platform::to_windows_fs_path(path);
    let ext = file_ext_lower(path);
    let source = peeksort_preview_core::FileByteSource::open(&fs_path).ok()?;
    let budgeted = peeksort_preview_core::BudgetedByteSource::new(
        source,
        peeksort_preview_core::DEFAULT_PREVIEW_READ_BUDGET,
    );
    let geom = peeksort_preview_core::inspect_geometry(&budgeted, &ext).ok()??;
    Some(PreviewPayload::GeometryWireframe {
        path: path.to_string_lossy().to_string(),
        format: geom.format,
        file_size_bytes: geom.file_size_bytes,
        vertex_count: if geom.vertex_count > 0 { Some(geom.vertex_count) } else { None },
        face_count: if geom.face_count > 0 { Some(geom.face_count) } else { None },
        entity_count: if geom.entity_count > 0 { Some(geom.entity_count) } else { None },
        layer_count: geom.layer_count,
        bounding_box: geom.bounding_box,
        is_estimated: geom.is_estimated,
        units: geom.units,
        fields: geom
            .fields
            .into_iter()
            .map(|f| InfoCardField {
                label: f.label,
                value: f.value,
            })
            .collect(),
        preview_segments_2d: geom.preview_segments_2d,
    })
}

fn detected_encoding_label(enc: peeksort_preview_core::DetectedEncoding) -> String {
    match enc {
        peeksort_preview_core::DetectedEncoding::Utf8 => "UTF-8".into(),
        peeksort_preview_core::DetectedEncoding::Utf8Bom => "UTF-8 (BOM)".into(),
        peeksort_preview_core::DetectedEncoding::Utf16Le => "UTF-16 LE".into(),
        peeksort_preview_core::DetectedEncoding::Utf16Be => "UTF-16 BE".into(),
        peeksort_preview_core::DetectedEncoding::Gb18030 => "GB18030".into(),
        peeksort_preview_core::DetectedEncoding::ShiftJis => "Shift_JIS".into(),
        peeksort_preview_core::DetectedEncoding::Latin1 => "Latin-1".into(),
        peeksort_preview_core::DetectedEncoding::Binary => "Binary".into(),
    }
}

/// Default-first out-of-process sandboxed preview helper backed by `platform::worker_sandbox`.
/// Returns `None` only when no worker binary is available (or when a healthy worker returns
/// an unrecognized generic binary that should fall back to Windows Shell `MetadataFallback`).
/// When a worker crashes or times out, honors the safe L4 fallback directly without retrying in-process.
pub fn build_sandboxed_core_preview(path: &Path) -> Option<PreviewPayload> {
    let fs_path = platform::to_windows_fs_path(path);
    let outcome = platform::worker_sandbox::inspect_path_sandboxed(&fs_path, None)?;
    let ext = file_ext_lower(path);
    convert_core_preview_result(path, &ext, outcome.result, false, outcome.recovered_from.is_some())
}

fn build_core_preview_payload(
    path: &Path,
    ext: &str,
    allow_virtual_text: bool,
) -> Option<PreviewPayload> {
    let fs_path = platform::to_windows_fs_path(path);

    // Default-first out-of-process sandboxed worker routing (Win32 Job Object + crash/hang < 200ms L4 fallback).
    // Only fall back to in-process `peeksort_preview_core` when no worker binary is present on disk —
    // NEVER swallow a real worker crash/timeout into an in-process retry!
    if let Some(outcome) = platform::worker_sandbox::inspect_path_sandboxed(&fs_path, None) {
        let was_recovered = outcome.recovered_from.is_some();
        return convert_core_preview_result(
            path,
            ext,
            outcome.result,
            allow_virtual_text,
            was_recovered,
        );
    }

    build_core_preview_in_process(path, ext, allow_virtual_text)
}

pub(crate) fn build_core_preview_in_process(
    path: &Path,
    ext: &str,
    allow_virtual_text: bool,
) -> Option<PreviewPayload> {
    let fs_path = platform::to_windows_fs_path(path);
    let source = peeksort_preview_core::PreviewSource::from_path(&fs_path).ok()?;
    let result = core_preview_registry().inspect(&source).ok()?;
    convert_core_preview_result(path, ext, result, allow_virtual_text, false)
}

fn convert_core_preview_result(
    path: &Path,
    ext: &str,
    result: peeksort_preview_core::PreviewResult,
    allow_virtual_text: bool,
    force_l4_fallback_card: bool,
) -> Option<PreviewPayload> {
    let path_str = path.to_string_lossy().to_string();
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("File")
        .to_string();

    match result.payload {
        peeksort_preview_core::PreviewPayload::InfoCard {
            badge,
            title,
            subtitle,
            fields,
            items,
        } => Some(PreviewPayload::InfoCard {
            path: path_str,
            card: StructuredInfoCard {
                title,
                subtitle,
                badge,
                fields: fields
                    .into_iter()
                    .map(|f| InfoCardField {
                        label: f.label,
                        value: f.value,
                    })
                    .collect(),
                preview_image_data_url: None,
                installed_hint: None,
                action_url: None,
            },
            source_lines: items,
            truncated: false,
            encoding_name: "Metadata".into(),
        }),
        peeksort_preview_core::PreviewPayload::Torrent {
            name,
            total_bytes,
            file_count,
            announce,
            comment,
            created_at,
            files,
            truncated,
        } => {
            let mut fields = vec![
                InfoCardField {
                    label: "Total Size".into(),
                    value: peeksort_preview_core::format_bytes(total_bytes),
                },
                InfoCardField {
                    label: "Files".into(),
                    value: file_count.to_string(),
                },
            ];
            if let Some(tracker) = announce {
                fields.push(InfoCardField {
                    label: "Tracker".into(),
                    value: tracker,
                });
            }
            if let Some(ts) = created_at {
                if let Some(dt) = chrono::DateTime::from_timestamp(ts, 0) {
                    fields.push(InfoCardField {
                        label: "Created".into(),
                        value: dt.format("%Y-%m-%d %H:%M UTC").to_string(),
                    });
                }
            }
            if let Some(c) = comment {
                if !c.trim().is_empty() {
                    fields.push(InfoCardField {
                        label: "Comment".into(),
                        value: c,
                    });
                }
            }
            let source_lines: Vec<String> = files
                .iter()
                .map(|entry| {
                    format!(
                        "{}  ({})",
                        entry.path,
                        peeksort_preview_core::format_bytes(entry.size_bytes)
                    )
                })
                .collect();
            Some(PreviewPayload::InfoCard {
                path: path_str,
                card: StructuredInfoCard {
                    title: if name.is_empty() { file_name } else { name },
                    subtitle: Some(format!(
                        "{file_count} files · {}",
                        peeksort_preview_core::format_bytes(total_bytes)
                    )),
                    badge: "TORRENT".into(),
                    fields,
                    preview_image_data_url: None,
                    installed_hint: None,
                    action_url: None,
                },
                source_lines,
                truncated,
                encoding_name: "Bencode".into(),
            })
        }
        peeksort_preview_core::PreviewPayload::Parquet {
            file_size_bytes,
            footer_length,
            valid_header_magic,
            valid_footer_magic,
            version,
            num_rows,
            row_group_count,
            created_by,
            total_compressed_bytes,
            total_uncompressed_bytes,
            columns,
            headers,
            sample_rows,
            fields,
            ..
        } => {
            // Phase 3: Map decoded Parquet RowGroup 0 data + Thrift schema directly into interactive Spreadsheet sheets!
            if !columns.is_empty() || (!headers.is_empty() && !sample_rows.is_empty()) {
                let mut sheets: Vec<SheetPreview> = Vec::with_capacity(2);
                if !headers.is_empty() && !sample_rows.is_empty() {
                    let est_rows = num_rows
                        .and_then(|n| usize::try_from(n).ok())
                        .unwrap_or(sample_rows.len());
                    sheets.push(SheetPreview {
                        id: 0,
                        name: "Data Preview".into(),
                        headers,
                        rows: sample_rows,
                        total_estimated_rows: est_rows,
                    });
                }

                if !columns.is_empty() {
                    let mut schema_rows: Vec<Vec<String>> = columns
                        .iter()
                        .map(|c| {
                            vec![
                                c.name.clone(),
                                c.physical_type.clone(),
                                c.converted_type.clone().unwrap_or_else(|| "—".into()),
                                c.repetition.clone().unwrap_or_else(|| "—".into()),
                                c.codec.clone().unwrap_or_else(|| "—".into()),
                                c.compressed_bytes
                                    .and_then(|b| u64::try_from(b).ok())
                                    .map(peeksort_preview_core::format_bytes)
                                    .unwrap_or_else(|| "—".into()),
                                c.uncompressed_bytes
                                    .and_then(|b| u64::try_from(b).ok())
                                    .map(peeksort_preview_core::format_bytes)
                                    .unwrap_or_else(|| "—".into()),
                            ]
                        })
                        .collect();

                    // Append concise dataset summary rows so total rows, row groups, compression & creator are visible at a glance
                    let mut meta_parts = Vec::new();
                    if let Some(nr) = num_rows {
                        meta_parts.push(format!("{nr} rows"));
                    }
                    if let Some(rg) = row_group_count {
                        meta_parts.push(format!("{rg} row groups"));
                    }
                    if let Some(ver) = version {
                        meta_parts.push(format!("Parquet v{ver}"));
                    }
                    let summary_compressed = total_compressed_bytes
                        .and_then(|b| u64::try_from(b).ok())
                        .map(peeksort_preview_core::format_bytes)
                        .unwrap_or_else(|| peeksort_preview_core::format_bytes(file_size_bytes));
                    let summary_uncompressed = total_uncompressed_bytes
                        .and_then(|b| u64::try_from(b).ok())
                        .map(peeksort_preview_core::format_bytes)
                        .unwrap_or_else(|| "—".into());
                    schema_rows.push(vec![
                        "Dataset Summary".into(),
                        meta_parts.join(" · "),
                        created_by.unwrap_or_else(|| "—".into()),
                        format!("Footer {}", peeksort_preview_core::format_bytes(footer_length as u64)),
                        "PAR1".into(),
                        summary_compressed,
                        summary_uncompressed,
                    ]);

                    sheets.push(SheetPreview {
                        id: sheets.len(),
                        name: "Schema & Codecs".into(),
                        headers: vec![
                            "Column".into(),
                            "Physical Type".into(),
                            "Logical Type".into(),
                            "Repetition".into(),
                            "Codec".into(),
                            "Compressed".into(),
                            "Uncompressed".into(),
                        ],
                        rows: schema_rows,
                        total_estimated_rows: columns.len(),
                    });
                }

                if !sheets.is_empty() {
                    return Some(PreviewPayload::Spreadsheet {
                        path: path_str,
                        sheets,
                    });
                }
            }

            let mut card_fields: Vec<InfoCardField> = fields
                .into_iter()
                .map(|f| InfoCardField {
                    label: f.label,
                    value: f.value,
                })
                .collect();
            card_fields.push(InfoCardField {
                label: "Magic Check".into(),
                value: if valid_header_magic && valid_footer_magic {
                    "PAR1 Header & Footer Verified".into()
                } else {
                    "Partial / Unverified Magic".into()
                },
            });
            Some(PreviewPayload::InfoCard {
                path: path_str,
                card: StructuredInfoCard {
                    title: file_name,
                    subtitle: Some(format!(
                        "Apache Parquet · {} · Footer {}",
                        peeksort_preview_core::format_bytes(file_size_bytes),
                        peeksort_preview_core::format_bytes(footer_length as u64)
                    )),
                    badge: "PARQUET".into(),
                    fields: card_fields,
                    preview_image_data_url: None,
                    installed_hint: None,
                    action_url: None,
                },
                source_lines: vec![],
                truncated: false,
                encoding_name: "Parquet".into(),
            })
        }
        peeksort_preview_core::PreviewPayload::GeometrySummary {
            format,
            file_size_bytes,
            vertex_count,
            face_count,
            entity_count,
            layer_count,
            bounding_box,
            is_estimated,
            units,
            fields,
            preview_segments_2d,
        } => Some(PreviewPayload::GeometryWireframe {
            path: path_str,
            format,
            file_size_bytes,
            vertex_count: if vertex_count > 0 { Some(vertex_count) } else { None },
            face_count: if face_count > 0 { Some(face_count) } else { None },
            entity_count: if entity_count > 0 { Some(entity_count) } else { None },
            layer_count,
            bounding_box,
            is_estimated,
            units,
            fields: fields
                .into_iter()
                .map(|f| InfoCardField {
                    label: f.label,
                    value: f.value,
                })
                .collect(),
            preview_segments_2d,
        }),
        peeksort_preview_core::PreviewPayload::BinaryInspector {
            detected_format,
            mime_hint,
            magic_hex,
            architecture,
            fields,
        } => {
            if !force_l4_fallback_card && mime_hint.is_none() && detected_format == "Binary Data" {
                return None;
            }
            let mut card_fields: Vec<InfoCardField> = fields
                .into_iter()
                .map(|f| InfoCardField {
                    label: f.label,
                    value: f.value,
                })
                .collect();
            if let Some(arch) = architecture {
                if !card_fields
                    .iter()
                    .any(|f| f.label.eq_ignore_ascii_case("arch") || f.label.eq_ignore_ascii_case("architecture"))
                {
                    card_fields.push(InfoCardField {
                        label: "Architecture".into(),
                        value: arch,
                    });
                }
            }
            if let Some(mime) = mime_hint {
                card_fields.push(InfoCardField {
                    label: "MIME".into(),
                    value: mime,
                });
            }
            if !magic_hex.is_empty() {
                card_fields.push(InfoCardField {
                    label: "Magic".into(),
                    value: magic_hex,
                });
            }
            let badge = if !ext.is_empty() {
                ext.to_uppercase()
            } else {
                "BINARY".into()
            };
            Some(PreviewPayload::InfoCard {
                path: path_str,
                card: StructuredInfoCard {
                    title: file_name,
                    subtitle: Some(detected_format),
                    badge,
                    fields: card_fields,
                    preview_image_data_url: None,
                    installed_hint: None,
                    action_url: None,
                },
                source_lines: vec![],
                truncated: false,
                encoding_name: "Binary".into(),
            })
        }
        peeksort_preview_core::PreviewPayload::VirtualText { window, .. } if allow_virtual_text => {
            let char_count: usize = window.lines.iter().map(|l| l.chars().count()).sum();
            Some(PreviewPayload::PlainText {
                path: path_str,
                lines: window.lines,
                truncated: !window.eof,
                encoding_name: detected_encoding_label(window.encoding),
                character_count: char_count,
                is_prose_document: ext == "txt",
            })
        }
        _ => None,
    }
}

fn enrich_installer_card_with_core(path: &Path, card: &mut StructuredInfoCard) {
    let fs_path = platform::to_windows_fs_path(path);
    let Ok(source) = peeksort_preview_core::FileByteSource::open(&fs_path) else {
        return;
    };
    let budgeted = peeksort_preview_core::BudgetedByteSource::new(source, 64 * 1024);
    let Ok(info) = peeksort_preview_core::inspect_binary(&budgeted) else {
        return;
    };
    if info.kind == peeksort_preview_core::BinaryFormatKind::Unknown {
        return;
    }
    card.subtitle = Some(match info.sub_format {
        Some(sub) => format!("{} · {}", info.format_name, sub),
        None => info.format_name,
    });
    for (k, v) in info.details {
        let label = match k.as_str() {
            "arch" => "Architecture".to_string(),
            "subsystem" => "Subsystem".to_string(),
            "virtualSize" => "Virtual Capacity".to_string(),
            "version" => "Format Version".to_string(),
            other => other.to_string(),
        };
        if !card
            .fields
            .iter()
            .any(|f| f.label.eq_ignore_ascii_case(&label))
        {
            card.fields.push(InfoCardField { label, value: v });
        }
    }
}

fn build_plain_text_preview(path: &Path) -> PreviewPayload {
    let path_str = path.to_string_lossy().to_string();
    let ext = file_ext_lower(path);
    // Only `.txt` defaults to prose reading mode; `.log` & source files use monospaced line-number mode
    let is_prose = ext == "txt";

    // Primary O(1) path via shared `peeksort_preview_core::VirtualTextViewportProvider`
    // (stateless `pread`/`seek_read`, constant <= 256 KiB memory even on 10GB+ log files).
    if let Ok(window) = read_virtual_text_window(path, 0, 256 * 1024, 800, false) {
        if window.is_binary_likely {
            if let Some(payload) = build_core_preview_payload(path, &ext, false) {
                return payload;
            }
            return PreviewPayload::MetadataFallback {
                path: path_str,
                shell_thumbnail_data_url: platform::get_shell_thumbnail_png(path, 1024),
            };
        }
        if window.encoding != peeksort_preview_core::DetectedEncoding::Latin1 {
            let char_count: usize = window.lines.iter().map(|l| l.chars().count()).sum();
            return PreviewPayload::PlainText {
                path: path_str,
                lines: window.lines,
                truncated: !window.eof,
                encoding_name: detected_encoding_label(window.encoding),
                character_count: char_count,
                is_prose_document: is_prose,
            };
        }
    }

    // Fallback for legacy single-byte / East Asian encodings (e.g. EUC-KR / Big5 via `chardetng`)
    let raw = match read_bounded(path, 256 * 1024) {
        Some(r) => r,
        None => {
            return PreviewPayload::MetadataFallback {
                path: path_str,
                shell_thumbnail_data_url: platform::get_shell_thumbnail_png(path, 1024),
            };
        }
    };
    let (text, enc) = decode_text_smart(&raw, raw.len() >= 256 * 1024);
    let char_count = text.chars().filter(|c| *c != '\n' && *c != '\r').count();
    let all_lines: Vec<String> = text.lines().map(|s| s.to_string()).collect();
    let truncated = all_lines.len() > 800 || raw.len() >= 256 * 1024;
    let lines: Vec<String> = all_lines.into_iter().take(800).collect();

    PreviewPayload::PlainText {
        path: path_str,
        lines,
        truncated,
        encoding_name: enc,
        character_count: char_count,
        is_prose_document: is_prose,
    }
}

// MARK: - Ephemeral 2-Slot Temp Tracker (Matches macOS `ArchiveTempDirectoryManager`)

static ARCHIVE_TEMP_SLOTS: OnceLock<Mutex<HashMap<String, VecDeque<PathBuf>>>> = OnceLock::new();

fn sanitize_archive_session_key(session_id: &str) -> String {
    let safe: String = session_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    if safe.is_empty() {
        "default".to_string()
    } else {
        safe
    }
}

struct EphemeralTempGuard {
    path: Option<PathBuf>,
}

impl EphemeralTempGuard {
    fn new(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }
    fn disarm(&mut self) {
        self.path = None;
    }
}

impl Drop for EphemeralTempGuard {
    fn drop(&mut self) {
        if let Some(p) = self.path.take() {
            let _ = std::fs::remove_file(p);
        }
    }
}

fn register_temp_slot(session_id: &str, temp_path: &Path) {
    let map = ARCHIVE_TEMP_SLOTS.get_or_init(|| Mutex::new(HashMap::new()));
    let key = sanitize_archive_session_key(session_id);
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    if guard.len() > 64 && !guard.contains_key(&key) {
        if let Some(oldest_key) = guard.keys().next().cloned() {
            if let Some(old_q) = guard.remove(&oldest_key) {
                for p in old_q {
                    let _ = std::fs::remove_file(p);
                }
            }
        }
    }
    let queue = guard.entry(key).or_default();
    queue.push_back(temp_path.to_path_buf());
    while queue.len() > 2 {
        if let Some(old) = queue.pop_front() {
            let _ = std::fs::remove_file(old);
        }
    }
}

pub fn clear_archive_temp_slots(session_id: Option<&str>) {
    let Some(map) = ARCHIVE_TEMP_SLOTS.get() else {
        return;
    };
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    match session_id {
        Some(id) => {
            guard.remove(&sanitize_archive_session_key(id));
        }
        None => {
            guard.clear();
        }
    }
}

/// On-demand single archive entry preview (unbounded streaming extraction, session-isolated 2-slot temp sandbox).
/// Shielded with `catch_unwind` so a malformed archive member can never crash the app or leak temp files.
pub fn preview_archive_entry(
    archive_path: &Path,
    entry_path: &str,
    uncompressed_size: u64,
    is_encrypted: bool,
    session_id: &str,
) -> ArchiveEntryPreviewContent {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        preview_archive_entry_inner(
            archive_path,
            entry_path,
            uncompressed_size,
            is_encrypted,
            session_id,
        )
    })) {
        Ok(content) => content,
        Err(_) => ArchiveEntryPreviewContent::Unsupported {
            reason: "Unable to preview this archive entry safely".into(),
        },
    }
}

fn preview_archive_entry_inner(
    archive_path: &Path,
    entry_path: &str,
    _uncompressed_size: u64,
    is_encrypted: bool,
    session_id: &str,
) -> ArchiveEntryPreviewContent {
    if is_encrypted {
        return ArchiveEntryPreviewContent::Unsupported {
            reason: "Encrypted archive — direct preview unavailable".into(),
        };
    }

    let filename = entry_path
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or("entry");
    let ext = Path::new(filename)
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default();

    // Fast zero-disk prefix path for text/structured/CSV/Markdown/HTML/JSON/RTF entries inside ZIP containers:
    // previews even multi-GB CSV/JSON/log entries inside ZIP in < 15 ms with constant 512 KB RAM!
    let archive_ext = file_ext_lower(archive_path);
    let is_text_prefix_eligible = matches!(
        ext.as_str(),
        "csv"
            | "tsv"
            | "md"
            | "markdown"
            | "mdx"
            | "html"
            | "htm"
            | "xhtml"
            | "json"
            | "jsonl"
            | "ndjson"
            | "srt"
            | "vtt"
            | "ass"
            | "ssa"
            | "lrc"
            | "rtf"
            | "txt"
            | "log"
            | "xml"
            | "yaml"
            | "yml"
            | "toml"
            | "ini"
            | "conf"
            | "cfg"
            | "sql"
            | "rs"
            | "ts"
            | "tsx"
            | "js"
            | "jsx"
            | "py"
            | "go"
            | "java"
            | "c"
            | "cpp"
            | "h"
            | "hpp"
            | "cs"
            | "swift"
            | "kt"
            | "rb"
            | "php"
            | "sh"
            | "ps1"
            | "bat"
            | "cmd"
            | "css"
            | "scss"
    );

    if is_zip_container(&archive_ext) && is_text_prefix_eligible {
        if let Ok(prefix) = extract_zip_entry_prefix(archive_path, entry_path, 512 * 1024) {
            let truncated = prefix.len() >= 512 * 1024;
            if let Some(content) = preview_archive_text_or_structured_prefix(
                filename,
                &ext,
                &prefix,
                truncated,
            ) {
                return content;
            }
        }
    }

    // Unbounded streaming extraction to session-isolated 2-slot temp file (zero RAM cap, constant 64 KB buffer).
    let temp_dir = archive_temp_dir(session_id);
    let _ = std::fs::create_dir_all(&temp_dir);
    let safe_ext: String = ext
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(12)
        .collect();
    let safe_name = format!(
        "entry_{}.{}",
        uuid::Uuid::new_v4().simple(),
        if safe_ext.is_empty() { "bin" } else { &safe_ext }
    );
    let temp_path = temp_dir.join(safe_name);
    let extracted_bytes = match extract_single_entry_to_file(archive_path, entry_path, &temp_path) {
        Ok(n) => n,
        Err(reason) => return ArchiveEntryPreviewContent::Unsupported { reason },
    };

    // RAII guard guarantees temp file removal on every early return or panic,
    // except when explicitly disarmed for PDF streaming in the 2-slot ring.
    let mut temp_guard = EphemeralTempGuard::new(temp_path.clone());

    // 1. Standard web & TIFF raster images (unbounded size via WIC / bounded downscale)
    if matches!(
        ext.as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "svg" | "tif" | "tiff" | "avif"
    ) {
        if matches!(ext.as_str(), "tif" | "tiff") {
            if let Some((data_url, w, h)) = platform::decode_image_via_wic_data_url(&temp_path, 2048) {
                return ArchiveEntryPreviewContent::Image {
                    data_url,
                    pixel_width: Some(w),
                    pixel_height: Some(h),
                    format_label: ext.to_uppercase(),
                };
            }
            let orient = extract_exif_orientation(&temp_path);
            if let Some(data_url) = transcode_tiff_to_preview_data_url(&temp_path, orient, 2048) {
                let (dims, _) = probe_image_dims_and_color(&temp_path, &ext);
                return ArchiveEntryPreviewContent::Image {
                    data_url,
                    pixel_width: dims.map(|(w, _)| w),
                    pixel_height: dims.map(|(_, h)| h),
                    format_label: ext.to_uppercase(),
                };
            }
            if let Some(data_url) = platform::get_shell_thumbnail_png(&temp_path, 1024) {
                return ArchiveEntryPreviewContent::Image {
                    data_url,
                    pixel_width: None,
                    pixel_height: None,
                    format_label: ext.to_uppercase(),
                };
            }
            return ArchiveEntryPreviewContent::Unsupported {
                reason: "TIFF color space / compression could not be decoded for inline preview".into(),
            };
        }

        if ext == "svg" {
            if let Some(svg_bytes) = read_bounded(&temp_path, 4 * 1024 * 1024) {
                let b64 = base64::engine::general_purpose::STANDARD.encode(&svg_bytes);
                return ArchiveEntryPreviewContent::Image {
                    data_url: format!("data:image/svg+xml;base64,{b64}"),
                    pixel_width: None,
                    pixel_height: None,
                    format_label: "SVG".into(),
                };
            }
        }

        // Large raster images (> 4 MB, non-GIF): downscale via WIC or Rust decoder so IPC stays tiny & instant
        if extracted_bytes > 4 * 1024 * 1024 && ext != "gif" {
            if let Some((data_url, w, h)) = platform::decode_image_via_wic_data_url(&temp_path, 2048) {
                return ArchiveEntryPreviewContent::Image {
                    data_url,
                    pixel_width: Some(w),
                    pixel_height: Some(h),
                    format_label: ext.to_uppercase(),
                };
            }
            let orient = extract_exif_orientation(&temp_path);
            if let Some(img) = decode_image_file_bounded(&temp_path) {
                let oriented = apply_exif_orientation(img, orient);
                if let Some((data_url, w, h)) = encode_dynamic_image_to_web_data_url(oriented, 2048) {
                    return ArchiveEntryPreviewContent::Image {
                        data_url,
                        pixel_width: Some(w),
                        pixel_height: Some(h),
                        format_label: ext.to_uppercase(),
                    };
                }
            }
        }

        if let Some(data) = read_bounded(&temp_path, 16 * 1024 * 1024) {
            let mime = match ext.as_str() {
                "png" => "image/png",
                "gif" => "image/gif",
                "webp" => "image/webp",
                "bmp" => "image/bmp",
                "ico" => "image/x-icon",
                "avif" => "image/avif",
                _ => "image/jpeg",
            };
            let dims = probe_image_dims_from_bytes(&data).map(|(w, h)| {
                if matches!(extract_exif_orientation_from_bytes(&data), 5..=8) {
                    (h, w)
                } else {
                    (w, h)
                }
            });
            let b64 = base64::engine::general_purpose::STANDARD.encode(&data);
            return ArchiveEntryPreviewContent::Image {
                data_url: format!("data:{mime};base64,{b64}"),
                pixel_width: dims.map(|(w, _)| w),
                pixel_height: dims.map(|(_, h)| h),
                format_label: ext.to_uppercase(),
            };
        }
    }

    // 2. Bounded text/structured/CSV/Markdown/HTML/JSON/RTF path (for non-ZIP archives like TAR/7Z/RAR)
    if is_text_prefix_eligible {
        if let Some(prefix) = read_bounded(&temp_path, 512 * 1024) {
            let truncated = extracted_bytes > prefix.len() as u64;
            if let Some(content) = preview_archive_text_or_structured_prefix(
                filename,
                &ext,
                &prefix,
                truncated,
            ) {
                return content;
            }
        }
    }

    // 3. PDF & PDF-compatible AI (unbounded streaming via PDF.js range transport in 2-slot temp ring)
    if ext == "pdf" || (ext == "ai" && has_pdf_magic(&temp_path)) {
        let (pages, snippet) = inspect_pdf_summary(&temp_path);
        temp_guard.disarm();
        register_temp_slot(session_id, &temp_path);
        return ArchiveEntryPreviewContent::Pdf {
            temp_file_path: temp_path.to_string_lossy().to_string(),
            page_count: pages,
            snippet,
        };
    }

    if matches!(ext.as_str(), "xlsx" | "xlsm" | "xls" | "xlsb" | "ods") {
        let sheets = parse_spreadsheet(&temp_path, 200);
        if !sheets.is_empty() {
            return ArchiveEntryPreviewContent::Spreadsheet {
                sheets,
                format_label: ext.to_uppercase(),
            };
        }
    }

    if matches!(ext.as_str(), "sqlite" | "sqlite3" | "db") {
        let tables = parse_sqlite_tables(&temp_path, 16, 200);
        if !tables.is_empty() {
            return ArchiveEntryPreviewContent::Spreadsheet {
                sheets: tables,
                format_label: "SQLite".into(),
            };
        }
    }

    if matches!(
        ext.as_str(),
        "docx" | "pptx" | "odt" | "odp" | "hwpx" | "pages" | "key" | "numbers" | "sketch" | "fig"
    ) {
        let doc = parse_office_or_hwpx(&temp_path);
        return ArchiveEntryPreviewContent::Document {
            format_label: ext.to_uppercase(),
            page_count: doc.page_count,
            snippet: doc.snippet,
            embedded_thumbnail_data_url: doc.thumbnail_data_url,
        };
    }

    if matches!(ext.as_str(), "doc" | "ppt" | "wps" | "dps" | "et") {
        let doc = parse_ole2_office_doc(&temp_path).unwrap_or_else(|| parse_office_or_hwpx(&temp_path));
        if doc.snippet.is_some() || doc.thumbnail_data_url.is_some() || doc.page_count.is_some() {
            return ArchiveEntryPreviewContent::Document {
                format_label: ext.to_uppercase(),
                page_count: doc.page_count,
                snippet: doc.snippet,
                embedded_thumbnail_data_url: doc.thumbnail_data_url,
            };
        }
    }

    if ext == "hwp" {
        if let Some(h) = parse_hwp(&temp_path) {
            return ArchiveEntryPreviewContent::Document {
                format_label: "HWP 5.0".into(),
                page_count: None,
                snippet: h.snippet,
                embedded_thumbnail_data_url: h.preview_image_data_url,
            };
        }
    }

    if ext == "jtd" {
        if let Some(s) = parse_ichitaro_jtd(&temp_path) {
            return ArchiveEntryPreviewContent::Document {
                format_label: "Ichitaro (.jtd)".into(),
                page_count: None,
                snippet: Some(s),
                embedded_thumbnail_data_url: None,
            };
        }
    }

    if ext == "ipynb" {
        if let Some((blocks, source_lines, enc)) = parse_jupyter_notebook(&temp_path) {
            return ArchiveEntryPreviewContent::Markdown {
                blocks,
                source_lines,
                truncated: false,
                encoding_name: enc,
            };
        }
    }

    if matches!(ext.as_str(), "epub" | "mobi" | "azw3" | "azw") {
        let book = if ext == "epub" {
            parse_epub(&temp_path)
        } else {
            parse_kindle_ebook(&temp_path)
        };
        if let Some(b) = book {
            let mut parts = vec![format!("《{}》", b.title)];
            if let Some(a) = b.author {
                parts.push(format!("Author: {a}"));
            }
            if let Some(pub_name) = b.publisher {
                parts.push(format!("Publisher: {pub_name}"));
            }
            if let Some(desc) = b.description {
                parts.push(format!("\n{desc}"));
            }
            if !b.chapters.is_empty() {
                let toc = b
                    .chapters
                    .iter()
                    .take(24)
                    .enumerate()
                    .map(|(i, c)| format!("{}. {c}", i + 1))
                    .collect::<Vec<_>>()
                    .join("\n");
                parts.push(format!("\nChapters:\n{toc}"));
            }
            if let Some(ex) = b.excerpt {
                parts.push(format!("\n{ex}"));
            }
            return ArchiveEntryPreviewContent::Document {
                format_label: ext.to_uppercase(),
                page_count: if b.chapters.is_empty() {
                    None
                } else {
                    Some(b.chapters.len())
                },
                snippet: Some(parts.join("\n")),
                embedded_thumbnail_data_url: b.cover_data_url,
            };
        }
    }

    if ext == "xmind" || ext == "mindnode" {
        let mm = if ext == "xmind" {
            parse_xmind(&temp_path)
        } else {
            parse_mindnode(&temp_path)
        };
        if let Some(map) = mm {
            let lines: Vec<String> = map
                .outline
                .iter()
                .take(80)
                .map(|n| format!("{}• {}", "  ".repeat(n.depth), n.title))
                .collect();
            return ArchiveEntryPreviewContent::Document {
                format_label: if ext == "xmind" {
                    "XMind".into()
                } else {
                    "MindNode".into()
                },
                page_count: None,
                snippet: if lines.is_empty() {
                    None
                } else {
                    Some(lines.join("\n"))
                },
                embedded_thumbnail_data_url: map.thumbnail_data_url,
            };
        }
    }

    if ext == "eml" || ext == "emlx" || ext == "msg" {
        let msg = if ext == "msg" {
            parse_outlook_msg(&temp_path)
        } else {
            parse_eml(&temp_path)
        };
        if let Some(m) = msg {
            let mut lines = vec![format!("Subject: {}", m.subject)];
            if let Some(f) = m.from {
                lines.push(format!("From: {f}"));
            }
            if let Some(t) = m.to {
                lines.push(format!("To: {t}"));
            }
            if let Some(d) = m.date {
                lines.push(format!("Date: {d}"));
            }
            if !m.attachments.is_empty() {
                lines.push(format!("Attachments: {}", m.attachments.join(", ")));
            }
            if let Some(body) = m.plain_text_body {
                lines.push(format!("\n{body}"));
            } else if let Some(html) = m.html_body {
                let stripped = strip_html_tags(&html);
                if !stripped.is_empty() {
                    lines.push(format!("\n{stripped}"));
                }
            }
            return ArchiveEntryPreviewContent::Document {
                format_label: ext.to_uppercase(),
                page_count: None,
                snippet: Some(lines.join("\n")),
                embedded_thumbnail_data_url: None,
            };
        }
    }

    if ext == "clip" {
        if let Some((data_url, w, h)) = parse_clip_studio(&temp_path) {
            return ArchiveEntryPreviewContent::Image {
                data_url,
                pixel_width: w,
                pixel_height: h,
                format_label: "CLIP".into(),
            };
        }
    }

    if matches!(ext.as_str(), "afdesign" | "afphoto" | "afpub") {
        if let Some((data_url, w, h)) = parse_affinity_thumbnail(&temp_path) {
            return ArchiveEntryPreviewContent::Image {
                data_url,
                pixel_width: w,
                pixel_height: h,
                format_label: ext.to_uppercase(),
            };
        }
    }

    if ext == "procreate" {
        if let Some((data_url, w, h)) = parse_procreate_thumbnail(&temp_path) {
            return ArchiveEntryPreviewContent::Image {
                data_url,
                pixel_width: w,
                pixel_height: h,
                format_label: "PROCREATE".into(),
            };
        }
    }

    if ext == "psd" || ext == "psb" {
        let (w, h, thumb) = parse_psd_preview(&temp_path);
        if let Some((data_url, _, _)) = thumb {
            return ArchiveEntryPreviewContent::Image {
                data_url,
                pixel_width: w,
                pixel_height: h,
                format_label: ext.to_uppercase(),
            };
        }
    }

    if matches!(
        ext.as_str(),
        "raw" | "cr2" | "cr3" | "nef" | "arw" | "dng" | "raf" | "orf" | "rw2" | "pef" | "srw"
    ) {
        let orient = extract_exif_orientation(&temp_path);
        if let Some((data_url, w, h)) = extract_raw_embedded_jpeg(&temp_path, orient) {
            return ArchiveEntryPreviewContent::Image {
                data_url,
                pixel_width: w,
                pixel_height: h,
                format_label: ext.to_uppercase(),
            };
        }
        if let Some((data_url, w, h)) = platform::decode_image_via_wic_data_url(&temp_path, 2048) {
            return ArchiveEntryPreviewContent::Image {
                data_url,
                pixel_width: Some(w),
                pixel_height: Some(h),
                format_label: ext.to_uppercase(),
            };
        }
    }

    if matches!(ext.as_str(), "heic" | "heif" | "heics" | "hif" | "jxl") {
        if let Some((data_url, w, h)) = platform::decode_image_via_wic_data_url(&temp_path, 2048) {
            return ArchiveEntryPreviewContent::Image {
                data_url,
                pixel_width: Some(w),
                pixel_height: Some(h),
                format_label: ext.to_uppercase(),
            };
        }
        if let Some(data_url) = platform::get_shell_thumbnail_png(&temp_path, 1024) {
            return ArchiveEntryPreviewContent::Image {
                data_url,
                pixel_width: None,
                pixel_height: None,
                format_label: ext.to_uppercase(),
            };
        }
        let orient = extract_exif_orientation(&temp_path);
        if let Some((data_url, w, h)) = extract_heic_embedded_jpeg_fallback(&temp_path, orient) {
            return ArchiveEntryPreviewContent::Image {
                data_url,
                pixel_width: w,
                pixel_height: h,
                format_label: ext.to_uppercase(),
            };
        }
        if let Some(data_url) = video_decoder::extract_ffmpeg_still_image_data_url(&temp_path, 1600) {
            return ArchiveEntryPreviewContent::Image {
                data_url,
                pixel_width: None,
                pixel_height: None,
                format_label: ext.to_uppercase(),
            };
        }
    }

    if is_zip_container(&ext)
        || matches!(
            ext.as_str(),
            "tar" | "tgz" | "gz" | "xz" | "txz" | "zst" | "tzst" | "7z" | "rar" | "cbr"
        )
    {
        if let Ok(listing) = list_archive_entries(&temp_path, 200) {
            return ArchiveEntryPreviewContent::NestedArchive {
                entries: listing.entries,
                total_uncompressed_bytes: listing.total_uncompressed_bytes,
                is_encrypted: listing.is_encrypted,
                format_label: ext.to_uppercase(),
            };
        }
    }

    // 5. Text fallback if mostly printable (bounded 256 KB read, zero full-file allocation)
    if let Some(sample_buf) = read_bounded(&temp_path, 256 * 1024) {
        let sample = &sample_buf[..sample_buf.len().min(4096)];
        let nul_count = sample.iter().filter(|&&b| b == 0).count();
        if !sample.is_empty() && (nul_count <= sample.len() / 50 || looks_like_utf16_text(sample)) {
            let truncated_bytes = extracted_bytes > sample_buf.len() as u64;
            let (text, enc) = decode_text_smart(&sample_buf, truncated_bytes);
            let all_lines: Vec<String> = text.lines().map(|s| s.to_string()).collect();
            let truncated = all_lines.len() > 800 || truncated_bytes;
            let lines = all_lines.into_iter().take(800).collect();
            let chars = text.chars().filter(|c| *c != '\n' && *c != '\r').count();
            return ArchiveEntryPreviewContent::PlainText {
                lines,
                truncated,
                encoding_name: enc,
                character_count: chars,
                is_prose_document: ext == "txt",
            };
        }
    }

    ArchiveEntryPreviewContent::Unsupported {
        reason: format!(
            "Binary {} entry ({} bytes)",
            if ext.is_empty() {
                "FILE".to_string()
            } else {
                ext.to_uppercase()
            },
            extracted_bytes
        ),
    }
}

fn preview_archive_text_or_structured_prefix(
    filename: &str,
    ext: &str,
    data: &[u8],
    truncated_input: bool,
) -> Option<ArchiveEntryPreviewContent> {
    if ext == "csv" || ext == "tsv" {
        let sheet_name = Path::new(filename)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Sheet1");
        if let Some(sheet) = parse_delimited_bytes(
            data,
            sheet_name,
            if ext == "tsv" { '\t' } else { ',' },
            200,
        ) {
            return Some(ArchiveEntryPreviewContent::Spreadsheet {
                sheets: vec![sheet],
                format_label: ext.to_uppercase(),
            });
        }
    }

    if matches!(ext, "md" | "markdown" | "mdx") {
        let (text, enc) = decode_text_smart(&data[..data.len().min(262_144)], data.len() > 262_144 || truncated_input);
        let blocks = parse_markdown_blocks(&text);
        let all_lines: Vec<String> = text.lines().map(|s| s.to_string()).collect();
        let truncated = all_lines.len() > 800 || data.len() > 262_144 || truncated_input;
        let lines = all_lines.into_iter().take(800).collect();
        return Some(ArchiveEntryPreviewContent::Markdown {
            blocks,
            source_lines: lines,
            truncated,
            encoding_name: enc,
        });
    }

    if matches!(ext, "html" | "htm" | "xhtml") {
        let (text, enc) = decode_text_smart(&data[..data.len().min(262_144)], data.len() > 262_144 || truncated_input);
        let title = extract_html_title(&text);
        let all_lines: Vec<String> = text.lines().map(|s| s.to_string()).collect();
        let truncated = all_lines.len() > 800 || data.len() > 262_144 || truncated_input;
        let lines = all_lines.into_iter().take(800).collect();
        return Some(ArchiveEntryPreviewContent::Html {
            title,
            source_lines: lines,
            inline_html: Some(truncate_html_safely(&text, 120_000)),
            truncated,
            encoding_name: enc,
        });
    }

    if matches!(ext, "json" | "jsonl" | "ndjson") {
        if ext == "json" {
            if let Some(parsed) = parse_json_bytes_smart(data, "JSON", truncated_input) {
                let chars = parsed
                    .pretty_lines
                    .iter()
                    .map(|l| l.chars().count())
                    .sum();
                return Some(ArchiveEntryPreviewContent::PlainText {
                    lines: parsed.pretty_lines,
                    truncated: parsed.truncated,
                    encoding_name: parsed.encoding_name,
                    character_count: chars,
                    is_prose_document: false,
                });
            }
        }
        let (text, enc) = decode_text_smart(&data[..data.len().min(262_144)], data.len() > 262_144 || truncated_input);
        let all_lines: Vec<String> = text.lines().map(|s| s.to_string()).collect();
        let truncated = all_lines.len() > 800 || data.len() > 262_144 || truncated_input;
        let lines = all_lines.into_iter().take(800).collect();
        let chars = text.chars().filter(|c| *c != '\n' && *c != '\r').count();
        return Some(ArchiveEntryPreviewContent::PlainText {
            lines,
            truncated,
            encoding_name: enc,
            character_count: chars,
            is_prose_document: false,
        });
    }

    if ext == "rtf" {
        let raw_str = String::from_utf8_lossy(&data[..data.len().min(512 * 1024)]);
        let stripped = strip_rtf(&raw_str, 8000);
        return Some(ArchiveEntryPreviewContent::Document {
            format_label: "RTF".into(),
            page_count: None,
            snippet: if stripped.is_empty() {
                None
            } else {
                Some(stripped)
            },
            embedded_thumbnail_data_url: None,
        });
    }

    // Printable plain text / code / subtitles
    let sample = &data[..data.len().min(4096)];
    let nul_count = sample.iter().filter(|&&b| b == 0).count();
    if !sample.is_empty() && (nul_count <= sample.len() / 50 || looks_like_utf16_text(sample)) {
        let (text, enc) = decode_text_smart(&data[..data.len().min(262_144)], data.len() > 262_144 || truncated_input);
        let all_lines: Vec<String> = text.lines().map(|s| s.to_string()).collect();
        let truncated = all_lines.len() > 800 || data.len() > 262_144 || truncated_input;
        let lines = all_lines.into_iter().take(800).collect();
        let chars = text.chars().filter(|c| *c != '\n' && *c != '\r').count();
        return Some(ArchiveEntryPreviewContent::PlainText {
            lines,
            truncated,
            encoding_name: enc,
            character_count: chars,
            is_prose_document: ext == "txt",
        });
    }

    None
}

// MARK: - PSD / PSB Header & Embedded 8BIM Resource 1036/1033 Thumbnail Extractor

fn is_psd_resource_sig(sig: &[u8]) -> bool {
    matches!(
        sig,
        b"8BIM" | b"8B64" | b"MeSa" | b"AgHg" | b"PHUT" | b"DCSR" | b"FXid"
    )
}

/// Swap R and B channels of a Photoshop 4.0 (Resource 1033) BGR-encoded JPEG thumbnail and re-encode as RGB JPEG.
fn swap_bgr_jpeg_to_rgb_jpeg(bgr_jpeg: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    let img = decode_image_bytes_bounded(bgr_jpeg)?;
    let mut rgb = img.to_rgb8();
    let (w, h) = (rgb.width(), rgb.height());
    for px in rgb.pixels_mut() {
        px.0.swap(0, 2);
    }
    let mut out = Vec::with_capacity(bgr_jpeg.len());
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 88)
        .encode(rgb.as_raw(), w, h, image::ExtendedColorType::Rgb8)
        .ok()?;
    Some((out, w, h))
}

fn parse_psd_preview(path: &Path) -> (Option<u32>, Option<u32>, Option<(String, u32, u32)>) {
    let mut f = match File::open(path) {
        Ok(f) => f,
        Err(_) => return (None, None, None),
    };
    let file_len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let mut hdr = [0u8; 26];
    if f.read_exact(&mut hdr).is_err() || &hdr[0..4] != b"8BPS" {
        return (None, None, None);
    }
    let version = u16::from_be_bytes([hdr[4], hdr[5]]);
    let is_psb = version == 2;
    let channels = u16::from_be_bytes([hdr[12], hdr[13]]) as usize;
    let height = u32::from_be_bytes([hdr[14], hdr[15], hdr[16], hdr[17]]);
    let width = u32::from_be_bytes([hdr[18], hdr[19], hdr[20], hdr[21]]);
    let depth = u16::from_be_bytes([hdr[22], hdr[23]]);
    let color_mode = u16::from_be_bytes([hdr[24], hdr[25]]);
    let dims = (
        if width > 0 { Some(width) } else { None },
        if height > 0 { Some(height) } else { None },
    );
    if version != 1 && version != 2 {
        return (dims.0, dims.1, None);
    }

    // Section 2: Color Mode Data
    let mut len4 = [0u8; 4];
    if f.read_exact(&mut len4).is_err() {
        return (dims.0, dims.1, None);
    }
    let color_mode_len = u32::from_be_bytes(len4) as u64;
    let pos_after_color = 30u64.saturating_add(color_mode_len);
    if pos_after_color > file_len || f.seek(SeekFrom::Start(pos_after_color)).is_err() {
        return (dims.0, dims.1, None);
    }

    // Section 3: Image Resources (streaming seek walk — zero size limit!)
    if f.read_exact(&mut len4).is_err() {
        return (dims.0, dims.1, None);
    }
    let resources_len = u32::from_be_bytes(len4) as u64;
    let resources_start = pos_after_color.saturating_add(4);
    let resources_end = resources_start.saturating_add(resources_len);
    if resources_end > file_len {
        return (dims.0, dims.1, None);
    }

    let mut cur = resources_start;
    let mut blocks_walked = 0usize;
    while cur + 12 <= resources_end && blocks_walked < 4096 {
        blocks_walked += 1;
        if f.seek(SeekFrom::Start(cur)).is_err() {
            break;
        }
        let mut sig_id_len = [0u8; 7];
        if f.read_exact(&mut sig_id_len).is_err() {
            break;
        }
        if !is_psd_resource_sig(&sig_id_len[0..4]) {
            break;
        }
        let res_id = u16::from_be_bytes([sig_id_len[4], sig_id_len[5]]);
        let name_len = sig_id_len[6] as u64;
        // Pascal string padded to even total length (including the 1-byte length prefix)
        let name_padded = if (name_len + 1) % 2 == 0 {
            name_len + 1
        } else {
            name_len + 2
        };
        let size_off = cur.saturating_add(6).saturating_add(name_padded);
        if size_off + 4 > resources_end || f.seek(SeekFrom::Start(size_off)).is_err() {
            break;
        }
        if f.read_exact(&mut len4).is_err() {
            break;
        }
        let data_size = u32::from_be_bytes(len4) as u64;
        let data_start = size_off.saturating_add(4);
        let data_end = data_start.saturating_add(data_size);
        if data_end > resources_end {
            break;
        }

        if (res_id == 1036 || res_id == 1033) && data_size > 28 && data_size <= 16 * 1024 * 1024 {
            let jpeg_start = data_start.saturating_add(28);
            let jpeg_len = (data_size - 28) as usize;
            if f.seek(SeekFrom::Start(jpeg_start)).is_ok() {
                let mut jpeg = vec![0u8; jpeg_len];
                if f.read_exact(&mut jpeg).is_ok() && jpeg.starts_with(&[0xFF, 0xD8, 0xFF]) {
                    if res_id == 1033 {
                        if let Some((rgb_jpeg, tw, th)) = swap_bgr_jpeg_to_rgb_jpeg(&jpeg) {
                            let b64 = base64::engine::general_purpose::STANDARD.encode(&rgb_jpeg);
                            return (
                                dims.0,
                                dims.1,
                                Some((format!("data:image/jpeg;base64,{b64}"), tw, th)),
                            );
                        }
                    } else if let Some((tw, th)) = probe_image_dims_from_bytes(&jpeg) {
                        let b64 = base64::engine::general_purpose::STANDARD.encode(&jpeg);
                        return (
                            dims.0,
                            dims.1,
                            Some((format!("data:image/jpeg;base64,{b64}"), tw, th)),
                        );
                    }
                }
            }
        }

        cur = if data_end % 2 == 0 {
            data_end
        } else {
            data_end.saturating_add(1)
        };
    }

    // Section 4: Skip Layer & Mask Information (4-byte len in PSD, 8-byte len in PSB)
    if f.seek(SeekFrom::Start(resources_end)).is_err() {
        return (dims.0, dims.1, None);
    }
    let layer_info_len = if is_psb {
        let mut len8 = [0u8; 8];
        if f.read_exact(&mut len8).is_err() {
            return (dims.0, dims.1, None);
        }
        u64::from_be_bytes(len8)
    } else {
        if f.read_exact(&mut len4).is_err() {
            return (dims.0, dims.1, None);
        }
        u32::from_be_bytes(len4) as u64
    };
    let image_data_off = resources_end
        .saturating_add(if is_psb { 8 } else { 4 })
        .saturating_add(layer_info_len);

    // Section 5: Subsampled Composite Image Data fallback (works on PSD/PSB saved without 8BIM thumbnail!)
    if width > 0 && height > 0 && image_data_off + 2 < file_len {
        if let Some(composite) = decode_psd_composite_preview(
            &mut f,
            file_len,
            image_data_off,
            width,
            height,
            channels,
            depth,
            color_mode,
            is_psb,
            1600,
        ) {
            return (dims.0, dims.1, Some(composite));
        }
    }

    (dims.0, dims.1, None)
}

#[allow(clippy::too_many_arguments)]
fn decode_psd_composite_preview(
    f: &mut File,
    file_len: u64,
    image_data_off: u64,
    width: u32,
    height: u32,
    channels: usize,
    depth: u16,
    color_mode: u16,
    is_psb: bool,
    max_edge: u32,
) -> Option<(String, u32, u32)> {
    // Support 8-bit Grayscale (1), RGB (3), and CMYK (4) composite images
    if depth != 8 || width == 0 || height == 0 || width > 65_536 || height > 65_536 {
        return None;
    }
    let needed_channels = match color_mode {
        1 => 1usize,
        3 => 3usize,
        4 => 4usize,
        _ => return None,
    };
    if channels < needed_channels || channels > 56 {
        return None;
    }

    f.seek(SeekFrom::Start(image_data_off)).ok()?;
    let mut comp_buf = [0u8; 2];
    f.read_exact(&mut comp_buf).ok()?;
    let compression = u16::from_be_bytes(comp_buf);
    if compression != 0 && compression != 1 {
        return None;
    }

    let step = ((width.max(height) + max_edge - 1) / max_edge).max(1);
    let out_w = ((width + step - 1) / step).max(1) as usize;
    let out_h = ((height + step - 1) / step).max(1) as usize;
    let w_usize = width as usize;
    let h_usize = height as usize;

    // Sampled planar buffers for the needed color channels only (<= 1600x1600 * 4 = 10 MB max)
    let mut planes = vec![vec![0u8; out_w * out_h]; needed_channels];
    let payload_start = image_data_off.saturating_add(2);

    if compression == 0 {
        // Raw planar image data: seek directly to each sampled scanline!
        let plane_bytes = (w_usize as u64).saturating_mul(h_usize as u64);
        let mut row_buf = vec![0u8; w_usize];
        for ch in 0..needed_channels {
            let ch_base = payload_start.saturating_add(plane_bytes.saturating_mul(ch as u64));
            for oy in 0..out_h {
                let sy = (oy * step as usize).min(h_usize - 1) as u64;
                let row_off = ch_base.saturating_add(sy.saturating_mul(w_usize as u64));
                if row_off.saturating_add(w_usize as u64) > file_len {
                    return None;
                }
                f.seek(SeekFrom::Start(row_off)).ok()?;
                f.read_exact(&mut row_buf).ok()?;
                let dst = &mut planes[ch][oy * out_w..(oy + 1) * out_w];
                for ox in 0..out_w {
                    dst[ox] = row_buf[(ox * step as usize).min(w_usize - 1)];
                }
            }
        }
    } else {
        // PackBits RLE: read row byte-count table (2 bytes/row PSD, 4 bytes/row PSB),
        // compute exact file offsets, and decode ONLY the sampled rows!
        let total_rows = channels.checked_mul(h_usize)?;
        let entry_bytes = if is_psb { 4usize } else { 2usize };
        let table_bytes = total_rows.checked_mul(entry_bytes)?;
        if table_bytes > 32 * 1024 * 1024
            || payload_start.saturating_add(table_bytes as u64) > file_len
        {
            return None;
        }
        let mut table_raw = vec![0u8; table_bytes];
        f.read_exact(&mut table_raw).ok()?;

        let mut row_lengths = Vec::with_capacity(total_rows);
        if is_psb {
            for chunk in table_raw.chunks_exact(4) {
                row_lengths.push(u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]) as u64);
            }
        } else {
            for chunk in table_raw.chunks_exact(2) {
                row_lengths.push(u16::from_be_bytes([chunk[0], chunk[1]]) as u64);
            }
        }

        // Prefix-sum file offsets for rows belonging to `0..needed_channels`
        let rle_data_start = payload_start.saturating_add(table_bytes as u64);
        let needed_rows = needed_channels * h_usize;
        let mut row_offsets = Vec::with_capacity(needed_rows);
        let mut acc = rle_data_start;
        for &len in row_lengths.iter().take(needed_rows) {
            row_offsets.push(acc);
            acc = acc.saturating_add(len);
        }

        let mut comp_row = Vec::new();
        let mut row_buf = vec![0u8; w_usize];
        for ch in 0..needed_channels {
            for oy in 0..out_h {
                let sy = (oy * step as usize).min(h_usize - 1);
                let idx = ch * h_usize + sy;
                let r_off = row_offsets[idx];
                let r_len = row_lengths[idx] as usize;
                if r_len > w_usize.saturating_mul(2).saturating_add(64)
                    || r_off.saturating_add(r_len as u64) > file_len
                {
                    return None;
                }
                comp_row.resize(r_len, 0);
                f.seek(SeekFrom::Start(r_off)).ok()?;
                f.read_exact(&mut comp_row).ok()?;
                decode_packbits_scanline(&comp_row, &mut row_buf);
                let dst = &mut planes[ch][oy * out_w..(oy + 1) * out_w];
                for ox in 0..out_w {
                    dst[ox] = row_buf[(ox * step as usize).min(w_usize - 1)];
                }
            }
        }
    }

    let mut rgb = vec![0u8; out_w * out_h * 3];
    match color_mode {
        1 => {
            for i in 0..(out_w * out_h) {
                let v = planes[0][i];
                rgb[i * 3] = v;
                rgb[i * 3 + 1] = v;
                rgb[i * 3 + 2] = v;
            }
        }
        3 => {
            for i in 0..(out_w * out_h) {
                rgb[i * 3] = planes[0][i];
                rgb[i * 3 + 1] = planes[1][i];
                rgb[i * 3 + 2] = planes[2][i];
            }
        }
        4 => {
            // Photoshop stores CMYK inverted (255 = 0% ink, 0 = 100% ink)
            for i in 0..(out_w * out_h) {
                let c = planes[0][i] as u32;
                let m = planes[1][i] as u32;
                let y = planes[2][i] as u32;
                let k = planes[3][i] as u32;
                rgb[i * 3] = ((c * k) / 255) as u8;
                rgb[i * 3 + 1] = ((m * k) / 255) as u8;
                rgb[i * 3 + 2] = ((y * k) / 255) as u8;
            }
        }
        _ => return None,
    }

    let mut jpeg_bytes = Vec::with_capacity(64 * 1024);
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg_bytes, 88)
        .encode(&rgb, out_w as u32, out_h as u32, image::ExtendedColorType::Rgb8)
        .ok()?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&jpeg_bytes);
    Some((format!("data:image/jpeg;base64,{b64}"), out_w as u32, out_h as u32))
}

fn decode_packbits_scanline(src: &[u8], dst: &mut [u8]) {
    dst.fill(0);
    let mut i = 0usize;
    let mut o = 0usize;
    while i < src.len() && o < dst.len() {
        let header = src[i] as i8;
        i += 1;
        if header >= 0 {
            let count = (header as usize) + 1;
            let avail = count.min(src.len().saturating_sub(i)).min(dst.len().saturating_sub(o));
            dst[o..o + avail].copy_from_slice(&src[i..i + avail]);
            i += count.min(src.len().saturating_sub(i));
            o += avail;
        } else if header != -128 {
            if i >= src.len() {
                break;
            }
            let val = src[i];
            i += 1;
            let count = ((-header as i32) + 1) as usize;
            let avail = count.min(dst.len().saturating_sub(o));
            dst[o..o + avail].fill(val);
            o += avail;
        }
    }
}

fn looks_like_utf16_text(sample: &[u8]) -> bool {
    if sample.len() < 4 {
        return false;
    }
    if sample.starts_with(&[0xFF, 0xFE]) || sample.starts_with(&[0xFE, 0xFF]) {
        return true;
    }
    let pairs = sample.len() / 2;
    let mut even_nuls = 0usize;
    let mut odd_nuls = 0usize;
    let mut even_printable = 0usize;
    let mut odd_printable = 0usize;
    for chunk in sample.chunks_exact(2) {
        let a = chunk[0];
        let b = chunk[1];
        if a == 0 {
            even_nuls += 1;
        } else if (0x20..=0x7E).contains(&a) || matches!(a, b'\t' | b'\r' | b'\n') {
            even_printable += 1;
        }
        if b == 0 {
            odd_nuls += 1;
        } else if (0x20..=0x7E).contains(&b) || matches!(b, b'\t' | b'\r' | b'\n') {
            odd_printable += 1;
        }
    }
    // UTF-16LE ASCII/Latin text: odd bytes mostly NUL, even bytes mostly printable
    let looks_le = odd_nuls * 3 >= pairs && even_nuls * 20 <= pairs && even_printable * 3 >= pairs;
    // UTF-16BE ASCII/Latin text: even bytes mostly NUL, odd bytes mostly printable
    let looks_be = even_nuls * 3 >= pairs && odd_nuls * 20 <= pairs && odd_printable * 3 >= pairs;
    looks_le || looks_be
}

/// Safely cap inline HTML so we never slice through the middle of a `<style>`, `<script>`,
/// open `<tag ...>`, or inline `data:` URI (which can blank out WebView2 `srcDoc` iframes).
fn truncate_html_safely(html: &str, max_chars: usize) -> String {
    let mut end_byte = html.len();
    let mut count = 0usize;
    for (idx, _) in html.char_indices() {
        if count == max_chars {
            end_byte = idx;
            break;
        }
        count += 1;
    }
    if end_byte == html.len() {
        return html.to_string();
    }

    let mut slice = &html[..end_byte];
    let lower = slice.to_ascii_lowercase();

    // If truncated inside an unclosed `<script ...>`, cut cleanly before `<script`
    if let Some(last_script_open) = lower.rfind("<script") {
        let last_script_close = lower.rfind("</script>");
        if last_script_close.map(|c| c < last_script_open).unwrap_or(true) {
            slice = &slice[..last_script_open];
        }
    }

    // If truncated inside an unclosed `<style ...>`, keep complete CSS rules and close `</style>`
    let lower2 = slice.to_ascii_lowercase();
    if let Some(last_style_open) = lower2.rfind("<style") {
        let last_style_close = lower2.rfind("</style>");
        if last_style_close.map(|c| c < last_style_open).unwrap_or(true) {
            let cut = slice
                .rfind('}')
                .filter(|&p| p > last_style_open)
                .map(|p| p + 1)
                .unwrap_or(last_style_open);
            if cut <= last_style_open {
                return slice[..last_style_open].to_string();
            }
            return format!("{}</style>", &slice[..cut]);
        }
    }

    // Avoid leaving an unclosed `<tag ...` (including mid-attribute `data:...` URIs)
    if let Some(last_lt) = slice.rfind('<') {
        let last_gt = slice.rfind('>');
        if last_gt.map(|g| g < last_lt).unwrap_or(true) {
            slice = &slice[..last_lt];
        }
    }

    slice.to_string()
}

fn has_pdf_magic(path: &Path) -> bool {
    let Some(head) = read_bounded(path, 65_536) else {
        return false;
    };
    head.windows(5).any(|w| w == b"%PDF-")
}

/// Extract embedded TIFF preview from DOS Binary EPS / legacy non-PDF Adobe Illustrator `.ai` files
/// (header starts with `C5 D0 D3 C6`, TIFF offset at bytes 20..24, TIFF length at bytes 24..28).
fn extract_binary_eps_tiff_preview(path: &Path) -> Option<(String, u32, u32)> {
    let mut f = File::open(path).ok()?;
    let file_len = f.metadata().ok()?.len();
    let mut hdr = [0u8; 30];
    f.read_exact(&mut hdr).ok()?;
    if hdr[0..4] != [0xC5, 0xD0, 0xD3, 0xC6] {
        return None;
    }
    let tiff_offset = u32::from_le_bytes([hdr[20], hdr[21], hdr[22], hdr[23]]) as u64;
    let tiff_len = u32::from_le_bytes([hdr[24], hdr[25], hdr[26], hdr[27]]) as u64;
    if tiff_len < 16 || tiff_len > 32 * 1024 * 1024 || tiff_offset.saturating_add(tiff_len) > file_len {
        return None;
    }
    f.seek(SeekFrom::Start(tiff_offset)).ok()?;
    let mut tiff_bytes = vec![0u8; tiff_len as usize];
    f.read_exact(&mut tiff_bytes).ok()?;
    let img = decode_image_bytes_bounded(&tiff_bytes)?;
    encode_dynamic_image_to_web_data_url(img, 1600)
}

/// Probe primary HEIC/HEIF pixel dimensions from ISO-BMFF `ispe` boxes (< 2 ms).
fn probe_heic_ispe_dimensions(path: &Path) -> Option<(u32, u32)> {
    let head = read_bounded(path, 512 * 1024)?;
    let mut best: Option<(u32, u32)> = None;
    let mut pos = 0usize;
    while pos + 16 <= head.len() {
        let Some(rel) = head[pos..].windows(4).position(|w| w == b"ispe") else {
            break;
        };
        let idx = pos + rel;
        if idx >= 4 && idx + 16 <= head.len() {
            let box_size = u32::from_be_bytes([head[idx - 4], head[idx - 3], head[idx - 2], head[idx - 1]]);
            if (20..=32).contains(&box_size) {
                let w = u32::from_be_bytes([head[idx + 8], head[idx + 9], head[idx + 10], head[idx + 11]]);
                let h = u32::from_be_bytes([head[idx + 12], head[idx + 13], head[idx + 14], head[idx + 15]]);
                if (16..=32_768).contains(&w) && (16..=32_768).contains(&h) {
                    let area = (w as u64) * (h as u64);
                    let best_area = best.map(|(bw, bh)| (bw as u64) * (bh as u64)).unwrap_or(0);
                    if area > best_area {
                        best = Some((w, h));
                    }
                }
            }
        }
        pos = idx + 4;
    }
    best
}

/// Fallback for HEIC files on Windows systems without Microsoft HEIF Image Extensions:
/// extract any embedded baseline/progressive JPEG thumbnail stored inside the HEIC EXIF/mdat metadata.
fn extract_heic_embedded_jpeg_fallback(
    path: &Path,
    outer_orientation: u32,
) -> Option<(String, Option<u32>, Option<u32>)> {
    let head = read_bounded(path, 2 * 1024 * 1024)?;
    let mut candidates: Vec<&[u8]> = Vec::new();
    let mut pos = 0usize;
    while pos + 4 < head.len() {
        let Some(rel) = head[pos..].windows(3).position(|w| w == [0xFF, 0xD8, 0xFF]) else {
            break;
        };
        let start = pos + rel;
        if let Some(end) = find_jpeg_eoi(&head, start) {
            let slice = &head[start..end];
            if slice.len() > 1_024 && is_decodable_baseline_or_progressive_jpeg(slice) {
                candidates.push(slice);
            }
            pos = end;
        } else {
            pos = start + 3;
        }
    }
    candidates.sort_by(|a, b| b.len().cmp(&a.len()));
    for jpeg in candidates {
        if let Some((orig_w, orig_h)) = probe_image_dims_from_bytes(jpeg) {
            let inner_orientation = extract_exif_orientation_from_bytes(jpeg);
            if (2..=8).contains(&outer_orientation) && inner_orientation <= 1 {
                if let Some(decoded) = decode_image_bytes_bounded(jpeg) {
                    let oriented = apply_exif_orientation(decoded, outer_orientation);
                    if let Some((url, rw, rh)) = encode_dynamic_image_to_web_data_url(oriented, 2048) {
                        return Some((url, Some(rw), Some(rh)));
                    }
                }
            }
            let b64 = base64::engine::general_purpose::STANDARD.encode(jpeg);
            return Some((format!("data:image/jpeg;base64,{b64}"), Some(orig_w), Some(orig_h)));
        }
    }
    None
}

// MARK: - Image Animation, Color Space, EXIF & Structure-Aware RAW JPEG Extractor

fn strict_image_limits() -> image::Limits {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(128 * 1024 * 1024);
    limits
}

fn probe_image_dims_from_bytes(bytes: &[u8]) -> Option<(u32, u32)> {
    image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()
}

fn decode_image_bytes_bounded(bytes: &[u8]) -> Option<image::DynamicImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    reader.limits(strict_image_limits());
    reader.decode().ok()
}

fn decode_image_file_bounded(path: &Path) -> Option<image::DynamicImage> {
    let file_len = std::fs::metadata(path).ok()?.len();
    if file_len == 0 || file_len > MAX_IN_PROCESS_RASTER_DECODE_BYTES {
        return None;
    }
    let reader = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?;
    if let Ok((w, h)) = reader.into_dimensions() {
        let pixels = (w as u64).saturating_mul(h as u64);
        if pixels == 0 || pixels > MAX_IN_PROCESS_RASTER_PIXELS {
            return None;
        }
    }
    let mut reader = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?;
    reader.limits(strict_image_limits());
    reader.decode().ok()
}

/// Probe both pixel dimensions and color model in a single file open (avoiding redundant Win32 CreateFile calls).
fn probe_image_dims_and_color(path: &Path, ext: &str) -> (Option<(u32, u32)>, Option<String>) {
    if let Ok(reader) = image::ImageReader::open(path) {
        if let Ok(guessed) = reader.with_guessed_format() {
            if let Ok(decoder) = guessed.into_decoder() {
                use image::ImageDecoder;
                let dims = decoder.dimensions();
                let ct = decoder.color_type();
                let label = match ct {
                    image::ColorType::L8 | image::ColorType::L16 => "Grayscale",
                    image::ColorType::La8 | image::ColorType::La16 => "Grayscale + Alpha",
                    image::ColorType::Rgb8 | image::ColorType::Rgb16 | image::ColorType::Rgb32F => {
                        "RGB"
                    }
                    image::ColorType::Rgba8
                    | image::ColorType::Rgba16
                    | image::ColorType::Rgba32F => "RGBA",
                    _ => "RGB",
                };
                return (
                    if dims.0 > 0 && dims.1 > 0 {
                        Some(dims)
                    } else {
                        None
                    },
                    Some(label.to_string()),
                );
            }
        }
    }
    let fallback_color = if ext == "heic" || ext == "heif" || ext == "avif" {
        Some("RGB".into())
    } else {
        None
    };
    (None, fallback_color)
}

fn detect_image_animation(path: &Path, ext: &str) -> (usize, bool) {
    match ext {
        "gif" => {
            if let Some(raw) = read_bounded(path, 4 * 1024 * 1024) {
                // Count GIF Graphic Control Extension blocks (0x21 0xF9 0x04)
                let count = raw
                    .windows(3)
                    .filter(|w| w == &[0x21, 0xF9, 0x04])
                    .count()
                    .max(1);
                return (count, count > 1);
            }
            (1, false)
        }
        "webp" => {
            if let Some(head) = read_bounded(path, 256 * 1024) {
                let has_anim = head.windows(4).any(|w| w == b"ANIM");
                if has_anim {
                    let frames = head.windows(4).filter(|w| w == b"ANMF").count().max(2);
                    return (frames, true);
                }
            }
            (1, false)
        }
        "png" | "apng" => {
            if let Some(head) = read_bounded(path, 65_536) {
                if let Some(pos) = head.windows(4).position(|w| w == b"acTL") {
                    if pos + 8 <= head.len() {
                        let frames = u32::from_be_bytes([
                            head[pos + 4],
                            head[pos + 5],
                            head[pos + 6],
                            head[pos + 7],
                        ]) as usize;
                        if frames > 1 {
                            return (frames, true);
                        }
                    }
                }
            }
            (1, false)
        }
        _ => (1, false),
    }
}

/// Parse EXIF summary and EXIF Orientation in a single file open.
fn extract_exif_and_orientation(path: &Path) -> (Option<ImageExifSummary>, u32) {
    let Ok(file) = File::open(path) else {
        return (None, 1);
    };
    let mut reader = BufReader::new(file);
    let Ok(exif) = exif::Reader::new().read_from_container(&mut reader) else {
        return (None, 1);
    };

    let orientation = exif
        .get_field(exif::Tag::Orientation, exif::In::PRIMARY)
        .and_then(|f| f.value.get_uint(0))
        .unwrap_or(1);

    let get_str = |tag: exif::Tag| -> Option<String> {
        exif.get_field(tag, exif::In::PRIMARY)
            .map(|f| {
                f.display_value()
                    .to_string()
                    .trim_matches('"')
                    .trim()
                    .to_string()
            })
            .filter(|s| !s.is_empty())
    };

    let camera_model = get_str(exif::Tag::Model);
    let lens_model = get_str(exif::Tag::LensModel);
    let focal_length_mm = get_str(exif::Tag::FocalLength).map(|s| format!("{s}mm"));
    let aperture = get_str(exif::Tag::FNumber).map(|s| format!("f/{s}"));
    let shutter_speed = get_str(exif::Tag::ExposureTime).map(|s| format!("{s}s"));
    let iso = exif
        .get_field(exif::Tag::PhotographicSensitivity, exif::In::PRIMARY)
        .and_then(|f| f.value.get_uint(0));
    let captured_at = get_str(exif::Tag::DateTimeOriginal);

    if camera_model.is_none()
        && lens_model.is_none()
        && focal_length_mm.is_none()
        && aperture.is_none()
        && shutter_speed.is_none()
        && iso.is_none()
    {
        return (None, orientation);
    }

    (
        Some(ImageExifSummary {
            camera_model,
            lens_model,
            focal_length_mm,
            aperture,
            shutter_speed,
            iso,
            captured_at,
        }),
        orientation,
    )
}

fn extract_exif_orientation(path: &Path) -> u32 {
    let Ok(file) = File::open(path) else {
        return 1;
    };
    let mut reader = BufReader::new(file);
    exif::Reader::new()
        .read_from_container(&mut reader)
        .ok()
        .and_then(|e| {
            e.get_field(exif::Tag::Orientation, exif::In::PRIMARY)
                .and_then(|f| f.value.get_uint(0))
        })
        .unwrap_or(1)
}

fn extract_exif_orientation_from_bytes(bytes: &[u8]) -> u32 {
    let mut cursor = std::io::Cursor::new(bytes);
    exif::Reader::new()
        .read_from_container(&mut cursor)
        .ok()
        .and_then(|e| {
            e.get_field(exif::Tag::Orientation, exif::In::PRIMARY)
                .and_then(|f| f.value.get_uint(0))
        })
        .unwrap_or(1)
}

fn apply_exif_orientation(img: image::DynamicImage, orientation: u32) -> image::DynamicImage {
    match orientation {
        2 => img.fliph(),
        3 => img.rotate180(),
        4 => img.flipv(),
        5 => img.rotate90().fliph(),
        6 => img.rotate90(),
        7 => img.rotate270().fliph(),
        8 => img.rotate270(),
        _ => img,
    }
}

fn encode_dynamic_image_to_web_data_url(
    mut img: image::DynamicImage,
    max_edge: u32,
) -> Option<(String, u32, u32)> {
    let orig_w = img.width();
    let orig_h = img.height();
    if orig_w == 0 || orig_h == 0 {
        return None;
    }
    if orig_w > max_edge || orig_h > max_edge {
        img = img.resize(max_edge, max_edge, image::imageops::FilterType::Triangle);
    }
    let has_alpha = img.color().has_alpha();
    if has_alpha {
        use image::ImageEncoder;
        let rgba = img.to_rgba8();
        let mut png_bytes = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png_bytes)
            .write_image(
                rgba.as_raw(),
                rgba.width(),
                rgba.height(),
                image::ExtendedColorType::Rgba8,
            )
            .ok()?;
        let b64 = base64::engine::general_purpose::STANDARD.encode(&png_bytes);
        Some((format!("data:image/png;base64,{b64}"), orig_w, orig_h))
    } else {
        let rgb = img.to_rgb8();
        let mut jpeg_bytes = Vec::with_capacity(64 * 1024);
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg_bytes, 90)
            .encode(
                rgb.as_raw(),
                rgb.width(),
                rgb.height(),
                image::ExtendedColorType::Rgb8,
            )
            .ok()?;
        let b64 = base64::engine::general_purpose::STANDARD.encode(&jpeg_bytes);
        Some((format!("data:image/jpeg;base64,{b64}"), orig_w, orig_h))
    }
}

fn transcode_tiff_to_preview_data_url(path: &Path, orientation: u32, max_edge: u32) -> Option<String> {
    let img = apply_exif_orientation(decode_image_file_bounded(path)?, orientation);
    encode_dynamic_image_to_web_data_url(img, max_edge).map(|(url, _, _)| url)
}

/// Inspect JPEG SOF markers to verify the stream is standard baseline/progressive RGB JPEG
/// (`SOF0`/`SOF1`/`SOF2`) and explicitly reject Lossless JPEG (`SOF3`/`SOF7`/`SOF11`/`SOF15`)
/// used by Canon `.CR2` and Lossless-JPEG `.DNG` Bayer RAW sensor strips (undecodable by WebView2).
fn is_decodable_baseline_or_progressive_jpeg(slice: &[u8]) -> bool {
    if slice.len() < 16 || slice[0] != 0xFF || slice[1] != 0xD8 {
        return false;
    }
    let mut i = 2usize;
    while i + 1 < slice.len() {
        if slice[i] != 0xFF {
            return false;
        }
        while i < slice.len() && slice[i] == 0xFF {
            i += 1;
        }
        if i >= slice.len() {
            return false;
        }
        let marker = slice[i];
        i += 1;
        match marker {
            0xC0 | 0xC1 | 0xC2 => return true, // Baseline / Extended Sequential / Progressive DCT
            0xC3 | 0xC5 | 0xC6 | 0xC7 | 0xC9 | 0xCA | 0xCB | 0xCD | 0xCE | 0xCF => {
                // Lossless / Differential / Arithmetic JPEG (CR2/DNG RAW sensor strip)
                return false;
            }
            0xD9 | 0xDA => return false, // Reached EOI/SOS without finding a valid SOF0/1/2
            0x00 | 0x01 | 0xD0..=0xD8 => continue,
            _ => {
                if i + 2 > slice.len() {
                    return false;
                }
                let seg_len = u16::from_be_bytes([slice[i], slice[i + 1]]) as usize;
                if seg_len < 2 || i + seg_len > slice.len() {
                    return false;
                }
                i += seg_len;
            }
        }
    }
    false
}

fn collect_jpeg_candidates<'a>(buf: &'a [u8], out: &mut Vec<&'a [u8]>) {
    let mut pos = 0usize;
    while pos + 4 < buf.len() {
        let Some(rel) = buf[pos..].windows(3).position(|w| w == [0xFF, 0xD8, 0xFF]) else {
            break;
        };
        let start = pos + rel;
        if let Some(end) = find_jpeg_eoi(buf, start) {
            let slice = &buf[start..end];
            if slice.len() > 16_384 && is_decodable_baseline_or_progressive_jpeg(slice) {
                out.push(slice);
            }
            pos = end;
        } else {
            pos = start + 3;
        }
    }
}

fn finalize_raw_jpeg_candidate(
    jpeg: &[u8],
    outer_orientation: u32,
) -> Option<(String, Option<u32>, Option<u32>)> {
    if !is_decodable_baseline_or_progressive_jpeg(jpeg) {
        return None;
    }
    let (orig_w, orig_h) = probe_image_dims_from_bytes(jpeg)?;
    let inner_orientation = extract_exif_orientation_from_bytes(jpeg);
    let needs_rotation = (2..=8).contains(&outer_orientation) && inner_orientation <= 1;
    let needs_downscale = jpeg.len() > 4 * 1024 * 1024 || orig_w > 2560 || orig_h > 2560;

    if needs_rotation || needs_downscale {
        let decoded = decode_image_bytes_bounded(jpeg)?;
        let oriented = if needs_rotation {
            apply_exif_orientation(decoded, outer_orientation)
        } else {
            apply_exif_orientation(decoded, inner_orientation)
        };
        if let Some((url, rw, rh)) = encode_dynamic_image_to_web_data_url(oriented, 2048) {
            return Some((url, Some(rw), Some(rh)));
        }
    }

    let (w, h) = if matches!(inner_orientation, 5..=8) {
        (orig_h, orig_w)
    } else {
        (orig_w, orig_h)
    };
    let b64 = base64::engine::general_purpose::STANDARD.encode(jpeg);
    Some((format!("data:image/jpeg;base64,{b64}"), Some(w), Some(h)))
}

/// O(1) seek-first Canon CR3 preview extractor (`ftyp` -> `moov` -> `uuid`/`PRVW`/`THMB`).
fn extract_cr3_preview_jpeg(f: &mut File, file_len: u64) -> Option<Vec<u8>> {
    let mut offset = 0u64;
    let mut best: Option<Vec<u8>> = None;

    for _ in 0..64 {
        if offset + 8 > file_len {
            break;
        }
        f.seek(SeekFrom::Start(offset)).ok()?;
        let mut hdr = [0u8; 8];
        if f.read_exact(&mut hdr).is_err() {
            break;
        }
        let mut box_size = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as u64;
        let box_type = &hdr[4..8];
        let mut hdr_len = 8u64;
        if box_size == 1 {
            let mut ext = [0u8; 8];
            if f.read_exact(&mut ext).is_err() {
                break;
            }
            box_size = u64::from_be_bytes(ext);
            hdr_len = 16;
        } else if box_size == 0 {
            box_size = file_len.saturating_sub(offset);
        }
        if box_size < hdr_len {
            break;
        }

        // Canon CR3 stores full-res preview inside a top-level `uuid` box (PRVW) or inside `moov` (THMB)
        if box_type == b"uuid" || box_type == b"moov" {
            let payload_len = (box_size - hdr_len).min(file_len.saturating_sub(offset + hdr_len));
            if payload_len > 32 && payload_len <= 16 * 1024 * 1024 {
                let mut payload = vec![0u8; payload_len as usize];
                if f.read_exact(&mut payload).is_ok() {
                    // Check for PRVW / THMB markers or direct JPEG inside uuid/moov
                    let mut cands = Vec::new();
                    collect_jpeg_candidates(&payload, &mut cands);
                    for c in cands {
                        if best.as_ref().map(|b| c.len() > b.len()).unwrap_or(true) {
                            best = Some(c.to_vec());
                        }
                    }
                    // If we already found a large preview (>= 128 KB), return immediately!
                    if best.as_ref().map(|b| b.len() >= 128 * 1024).unwrap_or(false) {
                        return best;
                    }
                }
            }
        }

        offset = offset.saturating_add(box_size);
    }

    best
}

fn read_tiff_u16(bytes: &[u8], off: usize, le: bool) -> u16 {
    if le {
        u16::from_le_bytes([bytes[off], bytes[off + 1]])
    } else {
        u16::from_be_bytes([bytes[off], bytes[off + 1]])
    }
}

fn read_tiff_u32(bytes: &[u8], off: usize, le: bool) -> u32 {
    if le {
        u32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
    } else {
        u32::from_be_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
    }
}

fn read_tiff_scalar_u32(
    f: &mut File,
    file_len: u64,
    le: bool,
    typ: u16,
    count: u32,
    val_bytes: &[u8; 4],
) -> Option<u32> {
    if count == 0 {
        return None;
    }
    match typ {
        3 => {
            // SHORT
            if count <= 2 {
                Some(read_tiff_u16(val_bytes, 0, le) as u32)
            } else {
                let off = read_tiff_u32(val_bytes, 0, le) as u64;
                if off + 2 > file_len {
                    return None;
                }
                f.seek(SeekFrom::Start(off)).ok()?;
                let mut b = [0u8; 2];
                f.read_exact(&mut b).ok()?;
                Some(read_tiff_u16(&b, 0, le) as u32)
            }
        }
        4 | 13 => {
            // LONG / IFD
            if count == 1 {
                Some(read_tiff_u32(val_bytes, 0, le))
            } else {
                let off = read_tiff_u32(val_bytes, 0, le) as u64;
                if off + 4 > file_len {
                    return None;
                }
                f.seek(SeekFrom::Start(off)).ok()?;
                let mut b = [0u8; 4];
                f.read_exact(&mut b).ok()?;
                Some(read_tiff_u32(&b, 0, le))
            }
        }
        _ => None,
    }
}

/// O(1) seek-first TIFF IFD / SubIFD walker for CR2, NEF, ARW, DNG, ORF, PEF, SRW, RW2.
/// Returns candidate `(file_offset, byte_length)` extents sorted largest-first.
fn collect_tiff_raw_jpeg_extents(f: &mut File, file_len: u64) -> Vec<(u64, u64)> {
    let mut hdr = [0u8; 8];
    if f.seek(SeekFrom::Start(0)).is_err() || f.read_exact(&mut hdr).is_err() {
        return vec![];
    }
    let le = match &hdr[0..2] {
        b"II" => true,
        b"MM" => false,
        _ => return vec![],
    };
    let magic = read_tiff_u16(&hdr, 2, le);
    // 42 = standard TIFF (CR2/NEF/ARW/DNG/PEF/SRW), 0x4F52 = Olympus ORF, 0x0055 = Panasonic RW2
    if !matches!(magic, 42 | 0x4F52 | 0x5352 | 0x0055) {
        return vec![];
    }
    let first_ifd = read_tiff_u32(&hdr, 4, le) as u64;
    let mut queue = VecDeque::new();
    let mut visited = HashSet::new();
    if first_ifd >= 8 && first_ifd < file_len {
        queue.push_back(first_ifd);
    }

    let mut extents: Vec<(u64, u64)> = Vec::new();
    while let Some(ifd_off) = queue.pop_front() {
        if visited.len() >= 32 || !visited.insert(ifd_off) || ifd_off + 2 > file_len {
            continue;
        }
        if f.seek(SeekFrom::Start(ifd_off)).is_err() {
            continue;
        }
        let mut cnt_buf = [0u8; 2];
        if f.read_exact(&mut cnt_buf).is_err() {
            continue;
        }
        let entry_count = read_tiff_u16(&cnt_buf, 0, le) as usize;
        if entry_count == 0 || entry_count > 512 {
            continue;
        }
        let dir_bytes = entry_count * 12;
        if ifd_off + 2 + dir_bytes as u64 > file_len {
            continue;
        }
        let mut dir = vec![0u8; dir_bytes];
        if f.read_exact(&mut dir).is_err() {
            continue;
        }
        let mut next_ifd_buf = [0u8; 4];
        if f.read_exact(&mut next_ifd_buf).is_ok() {
            let next_ifd = read_tiff_u32(&next_ifd_buf, 0, le) as u64;
            if next_ifd >= 8 && next_ifd < file_len && !visited.contains(&next_ifd) {
                queue.push_back(next_ifd);
            }
        }

        let mut jpeg_off: Option<u64> = None;
        let mut jpeg_len: Option<u64> = None;
        let mut strip_off: Option<u64> = None;
        let mut strip_len: Option<u64> = None;
        let mut strip_count = 0u32;
        let mut compression: Option<u32> = None;

        for chunk in dir.chunks_exact(12) {
            let tag = read_tiff_u16(chunk, 0, le);
            let typ = read_tiff_u16(chunk, 2, le);
            let count = read_tiff_u32(chunk, 4, le);
            let val_bytes: [u8; 4] = [chunk[8], chunk[9], chunk[10], chunk[11]];

            match tag {
                0x0103 => {
                    compression = read_tiff_scalar_u32(f, file_len, le, typ, count, &val_bytes);
                }
                0x0201 => {
                    // JPEGInterchangeFormat
                    jpeg_off = read_tiff_scalar_u32(f, file_len, le, typ, count, &val_bytes)
                        .map(|v| v as u64);
                }
                0x0202 => {
                    // JPEGInterchangeFormatLength
                    jpeg_len = read_tiff_scalar_u32(f, file_len, le, typ, count, &val_bytes)
                        .map(|v| v as u64);
                }
                0x0111 => {
                    // StripOffsets
                    strip_count = count;
                    if count == 1 {
                        strip_off = read_tiff_scalar_u32(f, file_len, le, typ, count, &val_bytes)
                            .map(|v| v as u64);
                    }
                }
                0x0117 => {
                    // StripByteCounts
                    if count == 1 {
                        strip_len = read_tiff_scalar_u32(f, file_len, le, typ, count, &val_bytes)
                            .map(|v| v as u64);
                    }
                }
                0x014A => {
                    // SubIFDs (one or multiple u32 offsets)
                    if count == 1 {
                        let sub = read_tiff_u32(&val_bytes, 0, le) as u64;
                        if sub >= 8 && sub < file_len {
                            queue.push_back(sub);
                        }
                    } else if count > 1 && count <= 16 {
                        let arr_off = read_tiff_u32(&val_bytes, 0, le) as u64;
                        let arr_bytes = (count as usize) * 4;
                        if arr_off + arr_bytes as u64 <= file_len
                            && f.seek(SeekFrom::Start(arr_off)).is_ok()
                        {
                            let mut buf = vec![0u8; arr_bytes];
                            if f.read_exact(&mut buf).is_ok() {
                                for c in buf.chunks_exact(4) {
                                    let sub = read_tiff_u32(c, 0, le) as u64;
                                    if sub >= 8 && sub < file_len {
                                        queue.push_back(sub);
                                    }
                                }
                            }
                        }
                    }
                }
                0x8769 => {
                    // ExifIFD
                    if let Some(sub) = read_tiff_scalar_u32(f, file_len, le, typ, count, &val_bytes)
                    {
                        let s = sub as u64;
                        if s >= 8 && s < file_len {
                            queue.push_back(s);
                        }
                    }
                }
                _ => {}
            }
        }

        if let (Some(off), Some(len)) = (jpeg_off, jpeg_len) {
            if len >= 8_192 && len <= 24 * 1024 * 1024 && off.saturating_add(len) <= file_len {
                extents.push((off, len));
            }
        }
        if strip_count == 1 && matches!(compression, None | Some(6) | Some(7)) {
            if let (Some(off), Some(len)) = (strip_off, strip_len) {
                if len >= 16_384 && len <= 24 * 1024 * 1024 && off.saturating_add(len) <= file_len {
                    extents.push((off, len));
                }
            }
        }
    }

    extents.sort_by(|a, b| b.1.cmp(&a.1));
    extents.dedup();
    extents
}

/// Structure-aware O(1) seek-first RAW embedded JPEG extractor (CR3, CR2, NEF, ARW, DNG, ORF, RW2, RAF):
/// - Tier A: ISO-BMFF Canon CR3 `uuid`/`moov` preview box seek (< 15 ms on any file size)
/// - Tier B: TIFF IFD / SubIFD pointer walk (`0x0201`/`0x0202`, `0x0111`/`0x0117`, `0x014A`) (< 25 ms even on 500 MB RAW)
/// - Tier C: Bounded 8 MB head + 4 MB tail signature scan fallback (Fujifilm RAF & exotic RAWs)
/// - Filters out SOF3 Lossless-JPEG RAW sensor strips, applies outer RAW EXIF Orientation, and caps IPC payload size.
fn extract_raw_embedded_jpeg(
    path: &Path,
    outer_orientation: u32,
) -> Option<(String, Option<u32>, Option<u32>)> {
    let mut f = File::open(path).ok()?;
    let file_len = f.metadata().ok()?.len();
    if file_len < 64 {
        return None;
    }

    let mut magic = [0u8; 16];
    let _ = f.read(&mut magic);

    // Tier A: Canon CR3 (ISO-BMFF)
    if &magic[4..8] == b"ftyp" {
        if let Some(jpeg) = extract_cr3_preview_jpeg(&mut f, file_len) {
            if let Some(res) = finalize_raw_jpeg_candidate(&jpeg, outer_orientation) {
                return Some(res);
            }
        }
    }

    // Tier B: O(1) TIFF IFD/SubIFD seek (CR2, NEF, ARW, DNG, ORF, PEF, SRW, RW2)
    if matches!(&magic[0..2], b"II" | b"MM") {
        let extents = collect_tiff_raw_jpeg_extents(&mut f, file_len);
        for (off, len) in extents {
            if f.seek(SeekFrom::Start(off)).is_err() {
                continue;
            }
            let mut probe = [0u8; 3];
            if f.read_exact(&mut probe).is_err() || probe != [0xFF, 0xD8, 0xFF] {
                continue;
            }
            if f.seek(SeekFrom::Start(off)).is_err() {
                continue;
            }
            let mut buf = vec![0u8; len as usize];
            if f.read_exact(&mut buf).is_ok() {
                if let Some(res) = finalize_raw_jpeg_candidate(&buf, outer_orientation) {
                    return Some(res);
                }
            }
        }
    }

    // Tier C: Bounded head (8 MB) + tail (4 MB) scan fallback (e.g. Fujifilm RAF or non-standard RAW)
    let head = read_bounded(path, 8 * 1024 * 1024)?;
    let mut candidates: Vec<&[u8]> = Vec::new();
    collect_jpeg_candidates(&head, &mut candidates);

    let mut tail_buf: Vec<u8> = Vec::new();
    let best_head_len = candidates.iter().map(|s| s.len()).max().unwrap_or(0);
    if file_len > 8 * 1024 * 1024 && best_head_len < 128 * 1024 {
        let tail_size = 4 * 1024 * 1024u64;
        let seek_pos = file_len.saturating_sub(tail_size);
        if f.seek(SeekFrom::Start(seek_pos)).is_ok() {
            let mut tmp = Vec::new();
            if (&mut f).take(tail_size).read_to_end(&mut tmp).is_ok() {
                tail_buf = tmp;
            }
        }
    }
    if !tail_buf.is_empty() {
        collect_jpeg_candidates(&tail_buf, &mut candidates);
    }

    candidates.sort_by(|a, b| b.len().cmp(&a.len()));
    for jpeg in candidates {
        if let Some(res) = finalize_raw_jpeg_candidate(jpeg, outer_orientation) {
            return Some(res);
        }
    }

    None
}

fn find_jpeg_eoi(buf: &[u8], start: usize) -> Option<usize> {
    if start + 4 > buf.len() || buf[start] != 0xFF || buf[start + 1] != 0xD8 {
        return None;
    }
    let mut i = start + 2;
    while i + 1 < buf.len() {
        if buf[i] != 0xFF {
            return None;
        }
        while i < buf.len() && buf[i] == 0xFF {
            i += 1;
        }
        if i >= buf.len() {
            return None;
        }
        let marker = buf[i];
        i += 1;
        if marker == 0xD9 {
            return Some(i);
        }
        if marker == 0x00 || (0xD0..=0xD8).contains(&marker) || marker == 0x01 {
            continue;
        }
        if i + 2 > buf.len() {
            return None;
        }
        let seg_len = u16::from_be_bytes([buf[i], buf[i + 1]]) as usize;
        if seg_len < 2 || i + seg_len > buf.len() {
            return None;
        }
        i += seg_len;
        if marker == 0xDA {
            // Inside entropy-coded SOS scan data: scan for non-stuffed FF D9
            while i + 1 < buf.len() {
                if buf[i] == 0xFF {
                    let next = buf[i + 1];
                    if next == 0xD9 {
                        return Some(i + 2);
                    } else if next == 0x00 || (0xD0..=0xD7).contains(&next) {
                        i += 2;
                        continue;
                    }
                }
                i += 1;
            }
            return None;
        }
    }
    None
}

// MARK: - PDF Summary

fn inspect_pdf_summary(path: &Path) -> (Option<usize>, Option<String>) {
    // Keep Rust-side PDF probing sub-millisecond on > 4 MB files; PDF.js streams any size directly via range IPC!
    if path.metadata().map(|m| m.len() > 4 * 1024 * 1024).unwrap_or(false) {
        return (None, None);
    }
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let doc = match lopdf::Document::load(path) {
            Ok(d) => d,
            Err(_) => return (None, None),
        };
        let pages = doc.get_pages();
        let count = pages.len();
        let mut extracted_parts = Vec::new();
        for page_num in 1..=(count.min(2) as u32) {
            if let Ok(page_text) = doc.extract_text(&[page_num]) {
                let normalized = page_text.split_whitespace().collect::<Vec<_>>().join(" ");
                if !normalized.is_empty() {
                    extracted_parts.push(normalized);
                }
            }
        }
        let snippet = if extracted_parts.is_empty() {
            None
        } else {
            Some(extracted_parts.join(" ").chars().take(1200).collect())
        };
        (Some(count), snippet)
    }))
    .unwrap_or((None, None))
}

// MARK: - Video Container Metadata (Pure-Rust ISO-BMFF MP4/MOV/M4V + WebM/MKV EBML)

fn inspect_video_metadata(path: &Path) -> Option<(f64, Option<u32>, Option<u32>)> {
    let mut f = File::open(path).ok()?;
    let file_len = f.metadata().ok()?.len();
    if file_len < 16 {
        return None;
    }

    let mut magic = [0u8; 12];
    f.read_exact(&mut magic).ok()?;
    f.seek(SeekFrom::Start(0)).ok()?;

    // ISO-BMFF (MP4 / MOV / M4V / 3GP): box type at offset 4..8 is ftyp/moov/mdat/free/wide
    if matches!(
        &magic[4..8],
        b"ftyp" | b"moov" | b"mdat" | b"free" | b"wide" | b"skip"
    ) {
        return parse_isobmff_metadata(&mut f, file_len);
    }

    // EBML (WebM / MKV): starts with 0x1A 0x45 0xDF 0xA3
    if magic.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return parse_ebml_video_metadata(&mut f, file_len);
    }

    None
}

fn parse_isobmff_metadata(
    f: &mut File,
    file_len: u64,
) -> Option<(f64, Option<u32>, Option<u32>)> {
    // Walk top-level atoms to locate `moov` (can be at start or after `mdat`)
    let mut offset = 0u64;
    let mut moov_data: Option<Vec<u8>> = None;
    for _ in 0..128 {
        if offset + 8 > file_len {
            break;
        }
        f.seek(SeekFrom::Start(offset)).ok()?;
        let mut hdr = [0u8; 8];
        if f.read_exact(&mut hdr).is_err() {
            break;
        }
        let mut box_size = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as u64;
        let box_type = &hdr[4..8];
        let mut header_len = 8u64;
        if box_size == 1 {
            let mut ext = [0u8; 8];
            if f.read_exact(&mut ext).is_err() {
                break;
            }
            box_size = u64::from_be_bytes(ext);
            header_len = 16;
        } else if box_size == 0 {
            box_size = file_len.saturating_sub(offset);
        }
        if box_size < header_len {
            break;
        }

        if box_type == b"moov" {
            let remaining = file_len.saturating_sub(offset.saturating_add(header_len));
            let payload_len = (box_size - header_len).min(remaining).min(8 * 1024 * 1024) as usize;
            let mut buf = Vec::with_capacity(payload_len.min(256 * 1024));
            if (&mut *f).take(payload_len as u64).read_to_end(&mut buf).is_ok() && !buf.is_empty() {
                moov_data = Some(buf);
            }
            break;
        }

        offset = offset.saturating_add(box_size);
    }

    let moov = moov_data?;
    let mut duration_secs = 0.0f64;
    let mut best_w: Option<u32> = None;
    let mut best_h: Option<u32> = None;

    walk_isobmff_children(&moov, &mut |box_type, payload| {
        if box_type == b"mvhd" && payload.len() >= 20 {
            let version = payload[0];
            if version == 0 && payload.len() >= 20 {
                let timescale = u32::from_be_bytes(payload[12..16].try_into().unwrap_or([0; 4]));
                let dur = u32::from_be_bytes(payload[16..20].try_into().unwrap_or([0; 4]));
                if timescale > 0 {
                    duration_secs = dur as f64 / timescale as f64;
                }
            } else if version == 1 && payload.len() >= 32 {
                let timescale = u32::from_be_bytes(payload[20..24].try_into().unwrap_or([0; 4]));
                let dur = u64::from_be_bytes(payload[24..32].try_into().unwrap_or([0; 8]));
                if timescale > 0 {
                    duration_secs = dur as f64 / timescale as f64;
                }
            }
        } else if box_type == b"trak" {
            walk_isobmff_children(payload, &mut |sub_type, sub_payload| {
                if sub_type == b"tkhd" {
                    let version = sub_payload.first().copied().unwrap_or(0);
                    let dim_off = if version == 1 { 88 } else { 76 };
                    let mat_off = if version == 1 { 52 } else { 40 };
                    if sub_payload.len() >= dim_off + 8 {
                        let raw_w =
                            u32::from_be_bytes(sub_payload[dim_off..dim_off + 4].try_into().unwrap_or([0; 4]))
                                >> 16;
                        let raw_h = u32::from_be_bytes(
                            sub_payload[dim_off + 4..dim_off + 8]
                                .try_into()
                                .unwrap_or([0; 4]),
                        ) >> 16;
                        if raw_w > 0 && raw_h > 0 {
                            // Check 90/270-degree rotation in transformation matrix (a == 0 && d == 0)
                            let a = i32::from_be_bytes(
                                sub_payload[mat_off..mat_off + 4].try_into().unwrap_or([0; 4]),
                            );
                            let d = i32::from_be_bytes(
                                sub_payload[mat_off + 16..mat_off + 20]
                                    .try_into()
                                    .unwrap_or([0; 4]),
                            );
                            let (w, h) = if a == 0 && d == 0 {
                                (raw_h, raw_w)
                            } else {
                                (raw_w, raw_h)
                            };
                            if best_w.map(|bw| w > bw).unwrap_or(true) {
                                best_w = Some(w);
                                best_h = Some(h);
                            }
                        }
                    }
                }
            });
        }
    });

    if duration_secs > 0.0 || best_w.is_some() {
        Some((duration_secs, best_w, best_h))
    } else {
        None
    }
}

fn walk_isobmff_children(data: &[u8], f: &mut dyn FnMut(&[u8], &[u8])) {
    let mut pos = 0usize;
    while pos + 8 <= data.len() {
        let mut size =
            u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]) as usize;
        let box_type = &data[pos + 4..pos + 8];
        let mut hdr = 8usize;
        if size == 1 && pos + 16 <= data.len() {
            let ext_size =
                u64::from_be_bytes(data[pos + 8..pos + 16].try_into().unwrap_or([0; 8]));
            let Ok(sz) = usize::try_from(ext_size) else {
                break;
            };
            size = sz;
            hdr = 16;
        } else if size == 0 {
            size = data.len() - pos;
        }
        let Some(end) = pos.checked_add(size) else {
            break;
        };
        let Some(payload_start) = pos.checked_add(hdr) else {
            break;
        };
        if size < hdr || end > data.len() || payload_start > end {
            break;
        }
        f(box_type, &data[payload_start..end]);
        pos = end;
    }
}

fn parse_ebml_video_metadata(
    f: &mut File,
    file_len: u64,
) -> Option<(f64, Option<u32>, Option<u32>)> {
    let limit = file_len.min(256 * 1024);
    let mut buf = Vec::with_capacity(limit as usize);
    (&mut *f).take(limit).read_to_end(&mut buf).ok()?;

    // Lightweight scan of Segment Info (TimestampScale 0x2AD7B1, Duration 0x4489) and Video PixelWidth (0xB0) / PixelHeight (0xBA)
    let mut ts_scale: f64 = 1_000_000.0; // default 1ms in ns
    let mut raw_dur: Option<f64> = None;
    let mut width: Option<u32> = None;
    let mut height: Option<u32> = None;

    let mut i = 0usize;
    while i + 4 < buf.len() {
        // TimestampScale: 2A D7 B1 [vint size] [uint]
        if i + 5 < buf.len() && buf[i] == 0x2A && buf[i + 1] == 0xD7 && buf[i + 2] == 0xB1 {
            if let Some((val_len, hdr_len)) = read_ebml_vint(&buf[i + 3..]) {
                let s = i + 3 + hdr_len;
                if val_len <= 8 && s + val_len <= buf.len() {
                    let v = read_be_uint(&buf[s..s + val_len]);
                    if v > 0 {
                        ts_scale = v as f64;
                    }
                    i = s + val_len;
                    continue;
                }
            }
        }
        // Duration: 44 89 [vint size 4 or 8] [float]
        if raw_dur.is_none() && i + 4 < buf.len() && buf[i] == 0x44 && buf[i + 1] == 0x89 {
            if let Some((val_len, hdr_len)) = read_ebml_vint(&buf[i + 2..]) {
                let s = i + 2 + hdr_len;
                if val_len == 4 && s + 4 <= buf.len() {
                    let d = f32::from_be_bytes(buf[s..s + 4].try_into().unwrap_or([0; 4])) as f64;
                    if d.is_finite() && d > 0.0 {
                        raw_dur = Some(d);
                    }
                    i = s + 4;
                    continue;
                } else if val_len == 8 && s + 8 <= buf.len() {
                    let d = f64::from_be_bytes(buf[s..s + 8].try_into().unwrap_or([0; 8]));
                    if d.is_finite() && d > 0.0 {
                        raw_dur = Some(d);
                    }
                    i = s + 8;
                    continue;
                }
            }
        }
        // Video Element (0xE0) containing PixelWidth (0xB0) and PixelHeight (0xBA)
        if width.is_none() && buf[i] == 0xE0 {
            if let Some((vlen, hlen)) = read_ebml_vint(&buf[i + 1..]) {
                let start = i + 1 + hlen;
                let end = start.saturating_add(vlen).min(buf.len());
                if vlen >= 6 && vlen <= 512 && end <= buf.len() {
                    let mut p = start;
                    while p + 2 < end {
                        let id = buf[p];
                        if let Some((fl, hl)) = read_ebml_vint(&buf[p + 1..end]) {
                            let vs = p + 1 + hl;
                            if vs + fl <= end && fl <= 4 {
                                if id == 0xB0 {
                                    let w = read_be_uint(&buf[vs..vs + fl]) as u32;
                                    if (64..=16384).contains(&w) {
                                        width = Some(w);
                                    }
                                } else if id == 0xBA {
                                    let h = read_be_uint(&buf[vs..vs + fl]) as u32;
                                    if (64..=16384).contains(&h) {
                                        height = Some(h);
                                    }
                                }
                                p = vs + fl;
                                continue;
                            }
                        }
                        p += 1;
                    }
                }
            }
        }
        i += 1;
    }

    let duration = raw_dur.map(|d| (d * ts_scale) / 1_000_000_000.0).unwrap_or(0.0);
    if duration > 0.0 || width.is_some() {
        Some((duration, width, height))
    } else {
        None
    }
}

fn read_ebml_vint(bytes: &[u8]) -> Option<(usize, usize)> {
    let first = *bytes.first()?;
    if first == 0 {
        return None;
    }
    let len = first.leading_zeros() as usize + 1;
    if len > 8 || len > bytes.len() {
        return None;
    }
    let mask = (1u8 << (8 - len)).wrapping_sub(1);
    let mut val = (first & mask) as u64;
    for &b in &bytes[1..len] {
        val = (val << 8) | (b as u64);
    }
    Some((usize::try_from(val).ok()?, len))
}

fn read_be_uint(bytes: &[u8]) -> u64 {
    let mut v = 0u64;
    for &b in bytes {
        v = (v << 8) | (b as u64);
    }
    v
}

// MARK: - Audio Waveform Analysis (Full-Track Sampling + Global Max Normalization + Accurate Silence)

/// O(1) direct PCM stride sampler for uncompressed WAV (`fmt ` + `data` chunks).
/// Samples 84 buckets with ~384 KB total I/O regardless of file size (finishes in < 10 ms on 4 GB WAV!).
fn analyze_wav_pcm_waveform_fast(path: &Path) -> Option<(f64, Vec<f32>, f64)> {
    const BUCKETS: usize = 84;
    let mut f = File::open(path).ok()?;
    let file_len = f.metadata().ok()?.len();
    if file_len < 44 {
        return None;
    }
    let mut riff = [0u8; 12];
    f.read_exact(&mut riff).ok()?;
    if &riff[0..4] != b"RIFF" || &riff[8..12] != b"WAVE" {
        return None;
    }

    let mut audio_format = 0u16;
    let mut channels = 0u16;
    let mut sample_rate = 0u32;
    let mut bits_per_sample = 0u16;
    let mut block_align = 0u16;
    let mut data_offset = 0u64;
    let mut data_size = 0u64;

    let mut pos = 12u64;
    for _ in 0..64 {
        if pos + 8 > file_len {
            break;
        }
        f.seek(SeekFrom::Start(pos)).ok()?;
        let mut chdr = [0u8; 8];
        if f.read_exact(&mut chdr).is_err() {
            break;
        }
        let cid = &chdr[0..4];
        let csize = u32::from_le_bytes([chdr[4], chdr[5], chdr[6], chdr[7]]) as u64;
        let payload_pos = pos + 8;
        if cid == b"fmt " && csize >= 16 && payload_pos + 16 <= file_len {
            let mut fmt = [0u8; 16];
            f.read_exact(&mut fmt).ok()?;
            audio_format = u16::from_le_bytes([fmt[0], fmt[1]]);
            channels = u16::from_le_bytes([fmt[2], fmt[3]]);
            sample_rate = u32::from_le_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]);
            block_align = u16::from_le_bytes([fmt[12], fmt[13]]);
            bits_per_sample = u16::from_le_bytes([fmt[14], fmt[15]]);
        } else if cid == b"data" {
            data_offset = payload_pos;
            data_size = csize.min(file_len.saturating_sub(payload_pos));
            break;
        }
        let padded = csize.saturating_add(csize & 1);
        pos = payload_pos.saturating_add(padded);
    }

    // Only fast-path standard PCM (1) 8/16/24/32-bit or IEEE float (3) 32-bit
    let supported = (audio_format == 1 && matches!(bits_per_sample, 8 | 16 | 24 | 32))
        || (audio_format == 3 && bits_per_sample == 32);
    if !supported || channels == 0 || sample_rate == 0 || block_align == 0 || data_size == 0 {
        return None;
    }

    let bytes_per_sample = (bits_per_sample / 8) as usize;
    let total_frames = data_size / (block_align as u64);
    let duration = total_frames as f64 / (sample_rate as f64);
    if !duration.is_finite() || duration <= 0.0 {
        return None;
    }

    let peak_of_slice = |buf: &[u8]| -> f32 {
        let mut peak = 0.0f32;
        match (audio_format, bits_per_sample) {
            (1, 8) => {
                for &b in buf {
                    let s = ((b as i32 - 128) as f32 / 128.0).abs();
                    if s > peak {
                        peak = s;
                    }
                }
            }
            (1, 16) => {
                for c in buf.chunks_exact(2) {
                    let s = (i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).abs();
                    if s > peak {
                        peak = s;
                    }
                }
            }
            (1, 24) => {
                for c in buf.chunks_exact(3) {
                    let raw = ((c[0] as i32) | ((c[1] as i32) << 8) | ((c[2] as i32) << 16)) << 8;
                    let s = ((raw >> 8) as f32 / 8_388_608.0).abs();
                    if s > peak {
                        peak = s;
                    }
                }
            }
            (1, 32) => {
                for c in buf.chunks_exact(4) {
                    let s = (i32::from_le_bytes([c[0], c[1], c[2], c[3]]) as f32 / 2_147_483_648.0)
                        .abs();
                    if s > peak {
                        peak = s;
                    }
                }
            }
            (3, 32) => {
                for c in buf.chunks_exact(4) {
                    let v = f32::from_le_bytes([c[0], c[1], c[2], c[3]]).abs();
                    if v.is_finite() && v > peak {
                        peak = v;
                    }
                }
            }
            _ => {}
        }
        peak
    };

    let ba = block_align as u64;
    let bucket_span = (data_size / BUCKETS as u64).max(ba);
    let sample_win = (bucket_span.min(4096) / ba).max(1) * ba;
    let mut buf = vec![0u8; sample_win as usize];
    let mut peaks = vec![0.0f32; BUCKETS];

    for (i, slot) in peaks.iter_mut().enumerate() {
        let rel = ((i as u64).saturating_mul(data_size) / BUCKETS as u64) / ba * ba;
        let max_len = data_size.saturating_sub(rel).min(sample_win) as usize;
        let aligned_len = (max_len / bytes_per_sample.max(1)) * bytes_per_sample.max(1);
        if aligned_len == 0 {
            continue;
        }
        if f.seek(SeekFrom::Start(data_offset + rel)).is_ok()
            && f.read_exact(&mut buf[..aligned_len]).is_ok()
        {
            *slot = peak_of_slice(&buf[..aligned_len]);
        }
    }

    let global_max = peaks.iter().copied().fold(0.0f32, f32::max).max(0.001);
    let normalized: Vec<f32> = peaks
        .into_iter()
        .map(|p| (p / global_max).clamp(0.04, 1.0))
        .collect();

    // Quick leading-silence probe over first 2 seconds (capped to 192 KB)
    let lead_bytes = ((sample_rate as u64 * 2 * ba).min(192 * 1024).min(data_size) / ba) * ba;
    let silence_threshold = 0.08 * global_max;
    let mut leading_silence = 0.0f64;
    if lead_bytes > 0 && f.seek(SeekFrom::Start(data_offset)).is_ok() {
        let mut lead = vec![0u8; lead_bytes as usize];
        if f.read_exact(&mut lead).is_ok() {
            let chunk_bytes = ((sample_rate as usize / 20).max(1) * (block_align as usize)).max(block_align as usize);
            let mut found = false;
            for (idx, chunk) in lead.chunks(chunk_bytes).enumerate() {
                if peak_of_slice(chunk) >= silence_threshold {
                    leading_silence = (idx * chunk_bytes) as f64 / (sample_rate as f64 * block_align as f64);
                    found = true;
                    break;
                }
            }
            if !found {
                let silent_buckets = normalized.iter().take_while(|&&p| p < 0.08).count();
                leading_silence = (silent_buckets as f64 / BUCKETS as f64) * duration;
            }
        }
    }

    Some((duration, normalized, leading_silence.max(0.0)))
}

fn analyze_audio_waveform(path: &Path) -> Option<(f64, Vec<f32>, f64)> {
    // Tier 0: O(1) WAV PCM stride sampler (< 10 ms even on multi-GB WAV files!)
    if matches!(file_ext_lower(path).as_str(), "wav" | "wave") {
        if let Some(fast) = analyze_wav_pcm_waveform_fast(path) {
            return Some(fast);
        }
    }

    use symphonia::core::audio::SampleBuffer;
    use symphonia::core::codecs::DecoderOptions;
    use symphonia::core::formats::{FormatOptions, SeekMode, SeekTo};
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::MetadataOptions;
    use symphonia::core::probe::Hint;
    use symphonia::core::units::Time;

    let file = File::open(path).ok()?;
    let file_len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|s| s.to_str()) {
        hint.with_extension(ext);
    }

    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .ok()?;
    let mut format = probed.format;
    let track = format.default_track()?;
    let track_id = track.id;
    let sample_rate = track.codec_params.sample_rate.unwrap_or(44100) as f64;
    let est_frames = track.codec_params.n_frames.unwrap_or(0);
    let est_duration = if est_frames > 0 && sample_rate > 0.0 {
        est_frames as f64 / sample_rate
    } else {
        0.0
    };

    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .ok()?;

    // 84 bars matching macOS `PreviewEngine.swift:778`
    const BUCKETS: usize = 84;
    const MAX_PACKET_FRAMES: usize = 1_048_576;
    let started = std::time::Instant::now();
    let mut reusable_sbuf: Option<(symphonia::core::audio::SignalSpec, usize, SampleBuffer<f32>)> =
        None;

    let mut decode_packet_peak =
        |decoder: &mut Box<dyn symphonia::core::codecs::Decoder>,
         packet: &symphonia::core::formats::Packet|
         -> Option<(f32, u64)> {
            let decoded = decoder.decode(packet).ok()?;
            let cap = decoded.capacity();
            if cap == 0 || cap > MAX_PACKET_FRAMES {
                return None;
            }
            let spec = *decoded.spec();
            let channels = spec.channels.count().max(1);
            let needs_alloc = match reusable_sbuf.as_ref() {
                Some((prev_spec, prev_cap, _)) => *prev_spec != spec || *prev_cap < cap,
                None => true,
            };
            if needs_alloc {
                reusable_sbuf = Some((spec, cap, SampleBuffer::<f32>::new(cap as u64, spec)));
            }
            let (_, _, sbuf) = reusable_sbuf.as_mut()?;
            sbuf.copy_interleaved_ref(decoded);
            let samples = sbuf.samples();
            let mut local_max = 0.0f32;
            for &s in samples {
                let a = s.abs();
                if a.is_finite() && a > local_max {
                    local_max = a;
                }
            }
            Some((local_max, (samples.len() / channels) as u64))
        };

    // For longer or larger tracks (> 45s or > 6 MB) with known duration, decode opening ~4 seconds
    // for leading-silence measurement, then seek across all 84 buckets within a tight 320 ms budget.
    let mut bucket_peaks = vec![0.0f32; BUCKETS];
    let mut leading_chunks: Vec<(f64, f32)> = Vec::new();
    let mut used_seek_sampling = false;

    if (est_duration > 45.0 || file_len > 6 * 1024 * 1024) && est_duration > 0.0 && sample_rate > 0.0 {
        // Phase A: decode leading ~4 seconds sequentially for leading silence (capped at 80 ms)
        let lead_limit_frames = (4.0 * sample_rate).min(4_000_000.0) as u64;
        let mut lead_frames = 0u64;
        let mut lead_packets = 0usize;
        while lead_frames < lead_limit_frames
            && lead_packets < 200
            && started.elapsed() < std::time::Duration::from_millis(80)
        {
            let Ok(packet) = format.next_packet() else {
                break;
            };
            if packet.track_id() != track_id {
                continue;
            }
            lead_packets += 1;
            let chunk_start_secs = lead_frames as f64 / sample_rate;
            if let Some((peak, frames)) = decode_packet_peak(&mut decoder, &packet) {
                leading_chunks.push((chunk_start_secs, peak));
                let b = ((chunk_start_secs / est_duration) * BUCKETS as f64)
                    .floor()
                    .clamp(0.0, (BUCKETS - 1) as f64) as usize;
                if peak > bucket_peaks[b] {
                    bucket_peaks[b] = peak;
                }
                lead_frames = lead_frames.saturating_add(frames);
            }
        }

        // Phase B: seek across all 84 buckets with `decoder.reset()` on every jump (capped at 320 ms total)
        let mut seek_hits = 0usize;
        for (b_idx, slot) in bucket_peaks.iter_mut().enumerate() {
            if started.elapsed() >= std::time::Duration::from_millis(320) {
                break;
            }
            let target_secs = ((b_idx as f64 + 0.5) / BUCKETS as f64) * est_duration;
            let time = Time {
                seconds: target_secs.max(0.0).trunc() as u64,
                frac: target_secs.max(0.0).fract(),
            };
            if format
                .seek(
                    SeekMode::Coarse,
                    SeekTo::Time {
                        time,
                        track_id: Some(track_id),
                    },
                )
                .is_err()
            {
                if b_idx == 0 {
                    break;
                }
                continue;
            }
            decoder.reset();
            seek_hits += 1;

            // Decode 1 warm-up packet + up to 2 measurement packets per bucket (fast < 3 ms/bucket)
            let mut decoded_here = 0usize;
            for _ in 0..5 {
                let Ok(packet) = format.next_packet() else {
                    break;
                };
                if packet.track_id() != track_id {
                    continue;
                }
                if let Some((peak, _)) = decode_packet_peak(&mut decoder, &packet) {
                    decoded_here += 1;
                    if decoded_here > 1 && peak > *slot {
                        *slot = peak;
                    } else if decoded_here == 1 && *slot == 0.0 {
                        *slot = peak;
                    }
                    if decoded_here >= 3 {
                        break;
                    }
                }
            }
        }
        if seek_hits >= BUCKETS / 3 {
            used_seek_sampling = true;
        }
    }

    let actual_duration;
    let mut seq_chunks: Vec<(f64, f32)> = Vec::new();

    if used_seek_sampling {
        actual_duration = est_duration;
    } else {
        // Sequential full-track decode with strict 350 ms wall-clock budget so audio always loads in < 0.5s
        let _ = format.seek(
            SeekMode::Coarse,
            SeekTo::Time {
                time: Time {
                    seconds: 0,
                    frac: 0.0,
                },
                track_id: Some(track_id),
            },
        );
        decoder.reset();
        bucket_peaks.fill(0.0);
        leading_chunks.clear();

        let mut total_frames_decoded: u64 = 0;
        let mut packet_idx: usize = 0;
        let max_packets = 12_000usize;
        let time_budget = std::time::Duration::from_millis(350);

        while packet_idx < max_packets {
            if (packet_idx & 0x3F) == 0 && started.elapsed() >= time_budget {
                break;
            }
            let packet = match format.next_packet() {
                Ok(p) => p,
                Err(_) => break,
            };
            if packet.track_id() != track_id {
                continue;
            }
            packet_idx += 1;
            let start_secs = if sample_rate > 0.0 {
                total_frames_decoded as f64 / sample_rate
            } else {
                0.0
            };
            if let Some((peak, frames)) = decode_packet_peak(&mut decoder, &packet) {
                seq_chunks.push((start_secs, peak));
                total_frames_decoded = total_frames_decoded.saturating_add(frames);
            }
        }

        actual_duration = if est_duration.is_finite() && est_duration > 0.0 {
            est_duration
        } else if sample_rate > 0.0 {
            total_frames_decoded as f64 / sample_rate
        } else {
            0.0
        };

        if seq_chunks.is_empty() {
            return Some((
                if actual_duration.is_finite() && actual_duration >= 0.0 {
                    actual_duration
                } else {
                    0.0
                },
                vec![],
                0.0,
            ));
        }

        let span_secs = if actual_duration > 0.0 {
            actual_duration
        } else {
            seq_chunks.last().map(|(t, _)| *t).unwrap_or(1.0).max(0.001)
        };
        for &(t, peak) in &seq_chunks {
            let b = ((t / span_secs) * BUCKETS as f64)
                .floor()
                .clamp(0.0, (BUCKETS - 1) as f64) as usize;
            if peak > bucket_peaks[b] {
                bucket_peaks[b] = peak;
            }
        }
    }

    // Normalize by global peak (exact parity with macOS `PreviewEngine.swift:868-875`)
    let global_max = bucket_peaks
        .iter()
        .copied()
        .fold(0.0f32, f32::max)
        .max(0.001);
    let normalized: Vec<f32> = bucket_peaks
        .into_iter()
        .map(|p| (p / global_max).clamp(0.04, 1.0))
        .collect();

    // Compute exact leading silence from decoded frame timestamps when available
    let silence_threshold = 0.08 * global_max;
    let timing_source = if !seq_chunks.is_empty() {
        &seq_chunks
    } else {
        &leading_chunks
    };
    let leading_silence = if !timing_source.is_empty() {
        if let Some(&(first_sound_secs, _)) = timing_source
            .iter()
            .find(|&&(_, p)| p >= silence_threshold)
        {
            first_sound_secs.max(0.0)
        } else if used_seek_sampling {
            // Entire leading window was silent; refine with bucket scan
            let silent_buckets = normalized.iter().take_while(|&&p| p < 0.08).count();
            (silent_buckets as f64 / normalized.len().max(1) as f64) * actual_duration
        } else {
            actual_duration
        }
    } else if actual_duration > 0.0 {
        let silent_buckets = normalized.iter().take_while(|&&p| p < 0.08).count();
        (silent_buckets as f64 / normalized.len().max(1) as f64) * actual_duration
    } else {
        0.0
    };

    let safe_duration = if actual_duration.is_finite() && actual_duration >= 0.0 {
        actual_duration
    } else {
        0.0
    };
    let safe_silence = if leading_silence.is_finite() && leading_silence >= 0.0 {
        leading_silence
    } else {
        0.0
    };

    Some((safe_duration, normalized, safe_silence))
}

// MARK: - OpenType / TrueType Font Metadata Parser (name + maxp tables)

struct FontMeta {
    family_name: Option<String>,
    style_name: Option<String>,
    post_script_name: Option<String>,
    glyph_count: Option<usize>,
}

fn parse_sfnt_name_table(tbl: &[u8]) -> (Option<String>, Option<String>, Option<String>) {
    let mut family_name = None;
    let mut style_name = None;
    let mut post_script_name = None;
    if tbl.len() < 6 {
        return (None, None, None);
    }
    let count = u16::from_be_bytes([tbl[2], tbl[3]]) as usize;
    let str_off = u16::from_be_bytes([tbl[4], tbl[5]]) as usize;

    for i in 0..count.min(256) {
        let rec = 6 + i * 12;
        if rec + 12 > tbl.len() {
            break;
        }
        let platform_id = u16::from_be_bytes([tbl[rec], tbl[rec + 1]]);
        let name_id = u16::from_be_bytes([tbl[rec + 6], tbl[rec + 7]]);
        let s_len = u16::from_be_bytes([tbl[rec + 8], tbl[rec + 9]]) as usize;
        let s_rel = u16::from_be_bytes([tbl[rec + 10], tbl[rec + 11]]) as usize;
        if !matches!(name_id, 1 | 2 | 6 | 16 | 17) {
            continue;
        }
        let Some(start) = str_off.checked_add(s_rel) else {
            continue;
        };
        let Some(end) = start.checked_add(s_len) else {
            continue;
        };
        if end > tbl.len() {
            continue;
        }
        let slice = &tbl[start..end];
        let decoded = if platform_id == 3 || platform_id == 0 {
            let u16s: Vec<u16> = slice
                .chunks_exact(2)
                .map(|c| u16::from_be_bytes([c[0], c[1]]))
                .collect();
            String::from_utf16_lossy(&u16s).trim().to_string()
        } else if platform_id == 1 {
            String::from_utf8_lossy(slice).trim().to_string()
        } else {
            continue;
        };
        if decoded.is_empty() {
            continue;
        }
        match name_id {
            16 => family_name = Some(decoded),
            1 if family_name.is_none() => family_name = Some(decoded),
            17 => style_name = Some(decoded),
            2 if style_name.is_none() => style_name = Some(decoded),
            6 if post_script_name.is_none() => post_script_name = Some(decoded),
            _ => {}
        }
    }
    (family_name, style_name, post_script_name)
}

/// Seek-based OpenType / TrueType / TTC / WOFF 1.0 metadata parser (works on 50 MB+ CJK fonts in < 2 ms!).
fn inspect_font_metadata(path: &Path) -> FontMeta {
    let empty = FontMeta {
        family_name: None,
        style_name: None,
        post_script_name: None,
        glyph_count: None,
    };
    let Ok(mut f) = File::open(path) else {
        return empty;
    };
    let file_len = f.metadata().map(|m| m.len()).unwrap_or(0);
    if file_len < 16 {
        return empty;
    }

    let mut hdr = [0u8; 44];
    let n = f.read(&mut hdr).unwrap_or(0);
    if n < 16 {
        return empty;
    }

    // WOFF 1.0 (`wOFF`): 44-byte header + 20-byte table directory entries (zlib-compressed when comp < orig)
    if &hdr[0..4] == b"wOFF" && n >= 44 {
        let num_tables = u16::from_be_bytes([hdr[12], hdr[13]]) as usize;
        let dir_bytes = num_tables.min(128) * 20;
        if 44 + dir_bytes as u64 > file_len || f.seek(SeekFrom::Start(44)).is_err() {
            return empty;
        }
        let mut dir = vec![0u8; dir_bytes];
        if f.read_exact(&mut dir).is_err() {
            return empty;
        }
        let read_woff_table = |f: &mut File, off: u64, comp_len: u64, orig_len: u64| -> Option<Vec<u8>> {
            if comp_len == 0 || orig_len > 1024 * 1024 || off.saturating_add(comp_len) > file_len {
                return None;
            }
            f.seek(SeekFrom::Start(off)).ok()?;
            let mut raw = vec![0u8; comp_len as usize];
            f.read_exact(&mut raw).ok()?;
            if comp_len < orig_len {
                let mut dec = flate2::read::ZlibDecoder::new(std::io::Cursor::new(&raw));
                let mut out = Vec::with_capacity(orig_len as usize);
                (&mut dec).take(orig_len + 1).read_to_end(&mut out).ok()?;
                Some(out)
            } else {
                Some(raw)
            }
        };
        let mut glyph_count = None;
        let mut names = (None, None, None);
        for rec in dir.chunks_exact(20) {
            let tag = &rec[0..4];
            let off = u32::from_be_bytes([rec[4], rec[5], rec[6], rec[7]]) as u64;
            let comp = u32::from_be_bytes([rec[8], rec[9], rec[10], rec[11]]) as u64;
            let orig = u32::from_be_bytes([rec[12], rec[13], rec[14], rec[15]]) as u64;
            if tag == b"maxp" {
                if let Some(tbl) = read_woff_table(&mut f, off, comp, orig) {
                    if tbl.len() >= 6 {
                        glyph_count = Some(u16::from_be_bytes([tbl[4], tbl[5]]) as usize);
                    }
                }
            } else if tag == b"name" {
                if let Some(tbl) = read_woff_table(&mut f, off, comp, orig) {
                    names = parse_sfnt_name_table(&tbl);
                }
            }
        }
        return FontMeta {
            family_name: names.0,
            style_name: names.1,
            post_script_name: names.2,
            glyph_count,
        };
    }

    // Handle TrueType Collection (`ttcf`): jump to first sub-font offset
    let sfnt_offset = if &hdr[0..4] == b"ttcf" {
        u32::from_be_bytes([hdr[12], hdr[13], hdr[14], hdr[15]]) as u64
    } else {
        0u64
    };
    if sfnt_offset.saturating_add(12) > file_len || f.seek(SeekFrom::Start(sfnt_offset)).is_err() {
        return empty;
    }

    let mut sfnt_hdr = [0u8; 12];
    if f.read_exact(&mut sfnt_hdr).is_err() {
        return empty;
    }
    let tag = &sfnt_hdr[0..4];
    if tag != [0x00, 0x01, 0x00, 0x00] && tag != b"OTTO" && tag != b"true" {
        return empty;
    }

    let num_tables = u16::from_be_bytes([sfnt_hdr[4], sfnt_hdr[5]]) as usize;
    let dir_len = num_tables.min(128) * 16;
    if sfnt_offset + 12 + dir_len as u64 > file_len {
        return empty;
    }
    let mut dir = vec![0u8; dir_len];
    if f.read_exact(&mut dir).is_err() {
        return empty;
    }

    let mut name_table: Option<(u64, u64)> = None;
    let mut maxp_table: Option<(u64, u64)> = None;

    for rec in dir.chunks_exact(16) {
        let tbl_tag = &rec[0..4];
        let tbl_off = u32::from_be_bytes([rec[8], rec[9], rec[10], rec[11]]) as u64;
        let tbl_len = u32::from_be_bytes([rec[12], rec[13], rec[14], rec[15]]) as u64;
        if tbl_off.saturating_add(tbl_len) <= file_len {
            if tbl_tag == b"name" {
                name_table = Some((tbl_off, tbl_len));
            } else if tbl_tag == b"maxp" {
                maxp_table = Some((tbl_off, tbl_len));
            }
        }
    }

    let glyph_count = maxp_table.and_then(|(off, len)| {
        if len >= 6 && f.seek(SeekFrom::Start(off)).is_ok() {
            let mut b = [0u8; 6];
            if f.read_exact(&mut b).is_ok() {
                return Some(u16::from_be_bytes([b[4], b[5]]) as usize);
            }
        }
        None
    });

    let (family_name, style_name, post_script_name) = name_table
        .and_then(|(off, len)| {
            let capped = len.min(512 * 1024) as usize;
            if capped >= 6 && f.seek(SeekFrom::Start(off)).is_ok() {
                let mut tbl = vec![0u8; capped];
                if f.read_exact(&mut tbl).is_ok() {
                    return Some(parse_sfnt_name_table(&tbl));
                }
            }
            None
        })
        .unwrap_or((None, None, None));

    FontMeta {
        family_name,
        style_name,
        post_script_name,
        glyph_count,
    }
}

/// Extract the first standalone SFNT font (`.ttf`/`.otf`) from a TrueType Collection (`.ttc`/`.otc`)
/// so WebView2's `FontFace(name, arrayBuffer)` can render live font specimens!
pub fn extract_ttc_first_font_bytes(path: &Path) -> Option<Vec<u8>> {
    let mut f = File::open(path).ok()?;
    let file_len = f.metadata().ok()?.len();
    if file_len < 16 {
        return None;
    }
    let mut hdr = [0u8; 16];
    f.read_exact(&mut hdr).ok()?;
    if &hdr[0..4] != b"ttcf" {
        return None;
    }
    let num_fonts = u32::from_be_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]);
    if num_fonts == 0 {
        return None;
    }
    let sfnt_offset = u32::from_be_bytes([hdr[12], hdr[13], hdr[14], hdr[15]]) as u64;
    if sfnt_offset.saturating_add(12) > file_len {
        return None;
    }

    f.seek(SeekFrom::Start(sfnt_offset)).ok()?;
    let mut sfnt_hdr = [0u8; 12];
    f.read_exact(&mut sfnt_hdr).ok()?;
    let tag = &sfnt_hdr[0..4];
    if tag != [0x00, 0x01, 0x00, 0x00] && tag != b"OTTO" && tag != b"true" {
        return None;
    }
    let num_tables = u16::from_be_bytes([sfnt_hdr[4], sfnt_hdr[5]]) as usize;
    if num_tables == 0 || num_tables > 256 {
        return None;
    }
    let dir_bytes = num_tables * 16;
    if sfnt_offset + 12 + dir_bytes as u64 > file_len {
        return None;
    }
    let mut dir = vec![0u8; dir_bytes];
    f.read_exact(&mut dir).ok()?;

    struct TableRec {
        tag: [u8; 4],
        checksum: [u8; 4],
        orig_offset: u64,
        length: u64,
    }
    let mut tables = Vec::with_capacity(num_tables);
    let mut total_size = 12u64 + dir_bytes as u64;
    for rec in dir.chunks_exact(16) {
        let orig_offset = u32::from_be_bytes([rec[8], rec[9], rec[10], rec[11]]) as u64;
        let length = u32::from_be_bytes([rec[12], rec[13], rec[14], rec[15]]) as u64;
        if orig_offset.saturating_add(length) > file_len {
            return None;
        }
        let padded = (length + 3) & !3;
        total_size = total_size.saturating_add(padded);
        // Guard against absurdly corrupt collections (> 96 MB for a single sub-font)
        if total_size > 96 * 1024 * 1024 {
            return None;
        }
        tables.push(TableRec {
            tag: [rec[0], rec[1], rec[2], rec[3]],
            checksum: [rec[4], rec[5], rec[6], rec[7]],
            orig_offset,
            length,
        });
    }

    let mut out = Vec::with_capacity(total_size as usize);
    out.extend_from_slice(&sfnt_hdr);
    let mut next_offset = (12 + dir_bytes) as u32;
    for t in &tables {
        out.extend_from_slice(&t.tag);
        out.extend_from_slice(&t.checksum);
        out.extend_from_slice(&next_offset.to_be_bytes());
        out.extend_from_slice(&(t.length as u32).to_be_bytes());
        let padded = ((t.length + 3) & !3) as u32;
        next_offset = next_offset.saturating_add(padded);
    }

    for t in &tables {
        f.seek(SeekFrom::Start(t.orig_offset)).ok()?;
        let start = out.len();
        out.resize(start + t.length as usize, 0);
        f.read_exact(&mut out[start..]).ok()?;
        let pad = (4 - (t.length % 4)) % 4;
        for _ in 0..pad {
            out.push(0);
        }
    }

    Some(out)
}

// MARK: - 3D Stats (OBJ + Binary/ASCII STL)

fn inspect_obj_stats(path: &Path) -> (Option<usize>, Option<usize>) {
    let raw = match read_bounded(path, 2 * 1024 * 1024) {
        Some(r) => r,
        None => return (None, None),
    };
    let text = String::from_utf8_lossy(&raw);
    let mut v = 0usize;
    let mut f = 0usize;
    for line in text.lines() {
        if line.starts_with("v ") {
            v += 1;
        } else if line.starts_with("f ") {
            f += 1;
        }
    }
    (Some(v), Some(f))
}

fn inspect_stl_stats(path: &Path) -> (Option<usize>, Option<usize>) {
    let file_len = path.metadata().map(|m| m.len()).unwrap_or(0);
    let raw = match read_bounded(path, 256 * 1024) {
        Some(r) => r,
        None => return (None, None),
    };
    if raw.len() >= 84 && !raw.starts_with(b"solid ") {
        let tris = u32::from_le_bytes([raw[80], raw[81], raw[82], raw[83]]) as u64;
        let expected_len = 84u64.saturating_add(tris.saturating_mul(50));
        // Validate binary STL triangle count against file size so random/corrupt files don't report garbage
        if tris > 0 && expected_len == file_len {
            let tris_usize = tris as usize;
            return (Some(tris_usize.saturating_mul(3)), Some(tris_usize));
        }
    }
    let text = String::from_utf8_lossy(&raw);
    let faces = text.lines().filter(|l| l.trim_start().starts_with("facet normal")).count();
    if faces > 0 {
        (Some(faces.saturating_mul(3)), Some(faces))
    } else {
        (None, None)
    }
}

// MARK: - Faithful RTF Plain-Text Extractor (Matches macOS `RTFPlainTextExtractor.swift`)

fn rtf_codepage_encoding(cpg: u32) -> &'static encoding_rs::Encoding {
    match cpg {
        936 | 54936 => encoding_rs::GB18030,
        932 => encoding_rs::SHIFT_JIS,
        950 => encoding_rs::BIG5,
        949 => encoding_rs::EUC_KR,
        65001 => encoding_rs::UTF_8,
        1250 => encoding_rs::WINDOWS_1250,
        1251 => encoding_rs::WINDOWS_1251,
        1253 => encoding_rs::WINDOWS_1253,
        1254 => encoding_rs::WINDOWS_1254,
        1255 => encoding_rs::WINDOWS_1255,
        1256 => encoding_rs::WINDOWS_1256,
        1257 => encoding_rs::WINDOWS_1257,
        1258 => encoding_rs::WINDOWS_1258,
        874 => encoding_rs::WINDOWS_874,
        _ => encoding_rs::WINDOWS_1252,
    }
}

fn hex_nibble(ch: char) -> Option<u8> {
    match ch {
        '0'..='9' => Some((ch as u8) - b'0'),
        'a'..='f' => Some((ch as u8) - b'a' + 10),
        'A'..='F' => Some((ch as u8) - b'A' + 10),
        _ => None,
    }
}

fn strip_rtf(input: &str, max_chars: usize) -> String {
    let chars: Vec<char> = input.chars().collect();
    let n = chars.len();
    let mut out = String::new();
    let mut out_chars = 0usize;
    let mut i = 0usize;
    let mut group_depth = 0usize;
    let mut skip_depth: Option<usize> = None;
    let mut ansicpg: u32 = 1252;
    let mut uc_stack: Vec<usize> = vec![1];
    let mut hex_buf: Vec<u8> = Vec::new();
    let mut pending_surrogate: Option<u16> = None;

    let flush_hex = |hex_buf: &mut Vec<u8>, out: &mut String, out_chars: &mut usize, cpg: u32| {
        if hex_buf.is_empty() {
            return;
        }
        let enc = rtf_codepage_encoding(cpg);
        let (decoded, _, _) = enc.decode(hex_buf);
        *out_chars += decoded.chars().count();
        out.push_str(&decoded);
        hex_buf.clear();
    };

    let skip_destinations: HashSet<&'static str> = [
        "fonttbl",
        "colortbl",
        "stylesheet",
        "info",
        "pict",
        "object",
        "header",
        "footer",
        "listtable",
        "listoverridetable",
        "expandedcolortbl",
        "themedata",
        "datastore",
        "latentstyles",
        "colorschememapping",
        "generator",
        "xmlnstbl",
    ]
    .into_iter()
    .collect();

    while i < n && out_chars < max_chars {
        let ch = chars[i];
        if ch == '{' {
            flush_hex(&mut hex_buf, &mut out, &mut out_chars, ansicpg);
            pending_surrogate = None;
            group_depth = group_depth.saturating_add(1);
            if uc_stack.len() < 1024 {
                let cur_uc = *uc_stack.last().unwrap_or(&1);
                uc_stack.push(cur_uc);
            }
            i += 1;
            continue;
        }
        if ch == '}' {
            flush_hex(&mut hex_buf, &mut out, &mut out_chars, ansicpg);
            pending_surrogate = None;
            if let Some(sd) = skip_depth {
                if group_depth <= sd {
                    skip_depth = None;
                }
            }
            group_depth = group_depth.saturating_sub(1);
            if uc_stack.len() > 1 && group_depth < uc_stack.len() {
                uc_stack.pop();
            }
            i += 1;
            continue;
        }
        if ch == '\\' {
            if i + 1 >= n {
                break;
            }
            let next = chars[i + 1];
            if next == '\'' && i + 3 < n {
                if let (Some(hi), Some(lo)) = (hex_nibble(chars[i + 2]), hex_nibble(chars[i + 3])) {
                    pending_surrogate = None;
                    if skip_depth.is_none() {
                        hex_buf.push((hi << 4) | lo);
                    }
                    i += 4;
                    continue;
                }
            }

            flush_hex(&mut hex_buf, &mut out, &mut out_chars, ansicpg);

            if matches!(next, '\\' | '{' | '}') {
                pending_surrogate = None;
                if skip_depth.is_none() {
                    out.push(next);
                    out_chars += 1;
                }
                i += 2;
                continue;
            }
            if next == '*' {
                pending_surrogate = None;
                if skip_depth.is_none() {
                    skip_depth = Some(group_depth);
                }
                i += 2;
                continue;
            }
            if next == '\n' || next == '\r' {
                pending_surrogate = None;
                if skip_depth.is_none() {
                    out.push('\n');
                    out_chars += 1;
                }
                i += 2;
                continue;
            }
            if next == '~' {
                pending_surrogate = None;
                if skip_depth.is_none() {
                    out.push(' ');
                    out_chars += 1;
                }
                i += 2;
                continue;
            }
            if next == '_' {
                pending_surrogate = None;
                if skip_depth.is_none() {
                    out.push('-');
                    out_chars += 1;
                }
                i += 2;
                continue;
            }
            if next == '-' {
                pending_surrogate = None;
                i += 2;
                continue;
            }

            let mut j = i + 1;
            let mut word = String::new();
            while j < n && chars[j].is_ascii_alphabetic() {
                word.push(chars[j]);
                j += 1;
            }
            let mut sign = 1i32;
            if j < n && chars[j] == '-' {
                sign = -1;
                j += 1;
            }
            let mut digits = String::new();
            while j < n && chars[j].is_ascii_digit() {
                digits.push(chars[j]);
                j += 1;
            }
            if j < n && chars[j] == ' ' {
                j += 1;
            }

            if word != "u" {
                pending_surrogate = None;
            }

            if word == "ansicpg" {
                if let Ok(cp) = digits.parse::<u32>() {
                    ansicpg = cp;
                }
            } else if word == "uc" {
                if let Ok(uc) = digits.parse::<usize>() {
                    if let Some(top) = uc_stack.last_mut() {
                        *top = uc.min(16);
                    }
                }
            } else if skip_destinations.contains(word.as_str()) {
                if skip_depth.is_none() {
                    skip_depth = Some(group_depth);
                }
            } else if skip_depth.is_none() {
                match word.as_str() {
                    "par" | "line" => {
                        if !out.ends_with('\n') {
                            out.push('\n');
                            out_chars += 1;
                        }
                    }
                    "tab" => {
                        out.push('\t');
                        out_chars += 1;
                    }
                    "emdash" => {
                        out.push('—');
                        out_chars += 1;
                    }
                    "endash" => {
                        out.push('–');
                        out_chars += 1;
                    }
                    "lquote" => {
                        out.push('‘');
                        out_chars += 1;
                    }
                    "rquote" => {
                        out.push('’');
                        out_chars += 1;
                    }
                    "ldblquote" => {
                        out.push('“');
                        out_chars += 1;
                    }
                    "rdblquote" => {
                        out.push('”');
                        out_chars += 1;
                    }
                    "bullet" => {
                        out.push('•');
                        out_chars += 1;
                    }
                    "u" => {
                        if let Ok(val) = digits.parse::<i32>() {
                            let signed = val.saturating_mul(sign);
                            let code_u16 = signed.rem_euclid(65536) as u16;
                            if (0xD800..=0xDBFF).contains(&code_u16) {
                                pending_surrogate = Some(code_u16);
                            } else if (0xDC00..=0xDFFF).contains(&code_u16) {
                                if let Some(hi) = pending_surrogate.take() {
                                    if let Some(Ok(c)) =
                                        char::decode_utf16([hi, code_u16]).next()
                                    {
                                        out.push(c);
                                        out_chars += 1;
                                    }
                                }
                            } else {
                                pending_surrogate = None;
                                if let Some(c) = char::from_u32(code_u16 as u32) {
                                    out.push(c);
                                    out_chars += 1;
                                }
                            }
                            // Honor active `\ucN` substitute skip count (each `\'xx` or single char = 1 unit)
                            let mut to_skip = *uc_stack.last().unwrap_or(&1);
                            while to_skip > 0 && j < n {
                                if chars[j] == '\\' && j + 3 < n && chars[j + 1] == '\'' {
                                    j += 4;
                                    to_skip -= 1;
                                } else if matches!(chars[j], '{' | '}') {
                                    break;
                                } else if chars[j] == '\\' {
                                    break;
                                } else {
                                    j += 1;
                                    to_skip -= 1;
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            i = j;
            continue;
        }
        if ch == '\r' || ch == '\n' {
            i += 1;
            continue;
        }
        flush_hex(&mut hex_buf, &mut out, &mut out_chars, ansicpg);
        pending_surrogate = None;
        if skip_depth.is_none() {
            out.push(ch);
            out_chars += 1;
        }
        i += 1;
    }

    flush_hex(&mut hex_buf, &mut out, &mut out_chars, ansicpg);

    out.lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_rtf_skips_fonttbl_and_decodes_cjk_unicode() {
        let rtf = r#"{\rtf1\ansi{\fonttbl\f0 Arial;}{\colortbl;\red0\green0\blue0;}Hello \u20013?\u25991?\par Second line}"#;
        assert_eq!(strip_rtf(rtf, 500), "Hello 中文\nSecond line");
    }

    #[test]
    fn strip_rtf_decodes_ansicpg_hex_uc2_and_surrogate_pairs() {
        // GBK (\ansicpg936) hex escapes for "中文" (D6 D0 CE C4) + \uc2 double-? skip + surrogate pair 😀 (U+1F600 = D83D DE00 = -10179, -8704)
        let rtf_gbk = r#"{\rtf1\ansi\ansicpg936\uc2 \'d6\'d0\'ce\'c4 \u27979??\u35797?? \u-10179??\u-8704??\~OK\_1}"#;
        assert_eq!(strip_rtf(rtf_gbk, 500), "中文 测试 😀 OK-1");

        // Windows-1252 European accents (\'e9 = é)
        let rtf_fr = r#"{\rtf1\ansi\ansicpg1252 caf\'e9}"#;
        assert_eq!(strip_rtf(rtf_fr, 500), "café");
    }

    #[test]
    fn raw_jpeg_sof_filter_rejects_sof3_lossless_and_accepts_sof0() {
        // Canon CR2 / DNG lossless Bayer JPEG starts with SOI + DHT/SOF3 (FF C3)
        let sof3_stream = [
            0xFF, 0xD8, 0xFF, 0xC3, 0x00, 0x0B, 0x0E, 0x00, 0x10, 0x00, 0x10, 0x01, 0x01, 0x11,
            0x00, 0xFF, 0xD9,
        ];
        assert!(!is_decodable_baseline_or_progressive_jpeg(&sof3_stream));

        // Standard baseline preview JPEG (SOF0 = FF C0)
        let sof0_stream = [
            0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00, 0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x00,
            0x10, 0x00, 0x10, 0x03, 0x01, 0x11, 0x00, 0xFF, 0xD9,
        ];
        assert!(is_decodable_baseline_or_progressive_jpeg(&sof0_stream));
    }

    #[test]
    fn utf16_text_detector_recognizes_bom_and_unbommed_utf16() {
        assert!(looks_like_utf16_text(&[0xFF, 0xFE, b'H', 0x00, b'i', 0x00]));
        assert!(looks_like_utf16_text(&[0xFE, 0xFF, 0x00, b'H', 0x00, b'i']));
        assert!(looks_like_utf16_text(&[b'H', 0x00, b'e', 0x00, b'l', 0x00, b'l', 0x00, b'o', 0x00]));
        // Pure binary blob with random bytes & NULs should NOT match
        assert!(!looks_like_utf16_text(&[0x00, 0x00, 0x01, 0x02, 0xFF, 0x00, 0x89, 0x50]));
    }

    #[test]
    fn truncate_html_safely_closes_style_and_avoids_mid_tag_cut() {
        let html = "<html><head><style>body{color:#111;} .card{background:url(data:image/png;base64,AAAA)}</style></head><body>Hello</body></html>";
        let cut = truncate_html_safely(html, 55);
        assert!(cut.ends_with("</style>"), "expected closed </style>, got: {cut}");
        assert!(cut.contains("body{color:#111;}"));

        let mid_tag = "<div><img src=\"data:image/png;base64,ABCDEFGH\"></div>";
        let cut2 = truncate_html_safely(mid_tag, 25);
        assert_eq!(cut2, "<div>");
    }

    #[test]
    fn psd_1033_bgr_swap_corrects_red_and_blue_channels() {
        // Create a tiny 4x4 JPEG where R=20, G=100, B=240 (BGR representation of R=240, G=100, B=20)
        let bgr_img = image::RgbImage::from_pixel(4, 4, image::Rgb([20, 100, 240]));
        let mut bgr_bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bgr_bytes, 95)
            .encode(bgr_img.as_raw(), 4, 4, image::ExtendedColorType::Rgb8)
            .unwrap();
        let (rgb_bytes, w, h) = swap_bgr_jpeg_to_rgb_jpeg(&bgr_bytes).expect("BGR swap succeeds");
        assert_eq!((w, h), (4, 4));
        let decoded = image::load_from_memory(&rgb_bytes).unwrap().to_rgb8();
        let px = decoded.get_pixel(2, 2).0;
        assert!(px[0] > 210 && px[2] < 50, "expected red>210 & blue<50, got {:?}", px);
    }

    #[test]
    fn jpeg_eoi_skips_embedded_exif_thumbnail_eoi() {
        // Main SOI + APP1 segment containing an embedded FF D9 + SOS + real FF D9
        let mut buf = vec![0xFF, 0xD8, 0xFF, 0xE1, 0x00, 0x08, 0xFF, 0xD8, 0xFF, 0xD9, 0x00, 0x00];
        // SOS (len=4) + scan data + real EOI
        buf.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x04, 0x01, 0x02, 0x11, 0x22, 0xFF, 0xD9]);
        let end = find_jpeg_eoi(&buf, 0);
        assert_eq!(end, Some(buf.len()));
    }

    #[test]
    fn malformed_psd_stl_and_deep_rtf_never_oom_or_panic() {
        let dir = tempfile::tempdir().unwrap();
        // Truncated PSD claiming 12 MB of Image Resources on a 38-byte file
        let psd_path = dir.path().join("bad.psd");
        let mut psd = vec![0u8; 34];
        psd[0..4].copy_from_slice(b"8BPS");
        psd[14..18].copy_from_slice(&100u32.to_be_bytes());
        psd[18..22].copy_from_slice(&200u32.to_be_bytes());
        psd[26..30].copy_from_slice(&0u32.to_be_bytes()); // color mode len = 0
        psd[30..34].copy_from_slice(&(10 * 1024 * 1024u32).to_be_bytes()); // resources len = 10 MB
        std::fs::write(&psd_path, &psd).unwrap();
        let (w, h, thumb) = parse_psd_preview(&psd_path);
        assert_eq!((w, h), (Some(200), Some(100)));
        assert!(thumb.is_none());

        // Malformed binary STL with bogus triangle count
        let stl_path = dir.path().join("bad.stl");
        let mut stl = vec![0u8; 84];
        stl[80..84].copy_from_slice(&u32::MAX.to_le_bytes());
        std::fs::write(&stl_path, &stl).unwrap();
        assert_eq!(inspect_stl_stats(&stl_path), (None, None));

        // Deeply nested RTF braces + CJK content
        let mut rtf = "{\\rtf1".to_string();
        rtf.push_str(&"{".repeat(3000));
        rtf.push_str("中文内容");
        rtf.push_str(&"}".repeat(3000));
        rtf.push('}');
        assert_eq!(strip_rtf(&rtf, 200), "中文内容");
    }

    #[test]
    fn archive_entry_preview_has_no_32mb_cap_and_handles_cjk() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let zip_path = dir.path().join("unbounded_test.zip");
        {
            let file = File::create(&zip_path).unwrap();
            let mut zw = zip::ZipWriter::new(file);
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            zw.start_file("中文/说明.txt", opts).unwrap();
            zw.write_all("你好 PeekSort 无体积限制预览".as_bytes()).unwrap();
            zw.finish().unwrap();
        }
        // Pass a declared size > 32 MB to confirm there is no 32 MB size gate anymore
        let res = preview_archive_entry(
            &zip_path,
            "中文/说明.txt",
            512 * 1024 * 1024,
            false,
            "test-session",
        );
        match res {
            ArchiveEntryPreviewContent::PlainText { lines, .. } => {
                assert!(lines.join("\n").contains("无体积限制预览"));
            }
            other => panic!("expected PlainText for CJK entry with no 32MB limit, got {:?}", other),
        }
    }

    fn make_test_jpeg(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbImage::from_fn(w, h, |x, y| {
            image::Rgb([(x % 255) as u8, (y % 255) as u8, 128])
        });
        let mut out = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 85)
            .encode(img.as_raw(), w, h, image::ExtendedColorType::Rgb8)
            .unwrap();
        out
    }

    #[test]
    fn large_json_prefix_streaming_exceeds_2mb_and_finishes_fast() {
        let dir = tempfile::tempdir().unwrap();
        let json_path = dir.path().join("huge.json");
        let mut content = String::with_capacity(4 * 1024 * 1024);
        content.push_str("{\"title\":\"PeekSort\",\"items\":[");
        for i in 0..80_000 {
            if i > 0 {
                content.push(',');
            }
            content.push_str(&format!("{{\"id\":{i},\"name\":\"row_{i:06}\",\"ok\":true}}"));
        }
        content.push_str("]}");
        assert!(content.len() > 3 * 1024 * 1024);
        std::fs::write(&json_path, content.as_bytes()).unwrap();

        let t0 = std::time::Instant::now();
        let payload = build_preview(&json_path, &[]);
        let elapsed = t0.elapsed();
        assert!(
            elapsed < std::time::Duration::from_millis(500),
            "large JSON preview took {:?}",
            elapsed
        );
        match payload {
            PreviewPayload::StructuredData { result, .. } => {
                assert!(result.truncated);
                assert!(!result.root_nodes.is_empty());
                assert!(!result.pretty_lines.is_empty());
            }
            other => panic!("expected StructuredData for 3MB+ JSON, got {:?}", other),
        }
    }

    #[test]
    fn pure_rust_tar_tgz_xz_zst_rar_and_standalone_streams_work_fast() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();

        // Build a tar buffer in memory
        let mut tar_bytes = Vec::new();
        {
            let mut builder = tar::Builder::new(&mut tar_bytes);
            let body = b"Hello from PeekSort Pure-Rust Archive Engine!\nLine 2\n";
            let mut header = tar::Header::new_gnu();
            header.set_size(body.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder.append_data(&mut header, "docs/readme.txt", &body[..]).unwrap();
            builder.finish().unwrap();
        }

        // 1. .tar
        let tar_path = dir.path().join("sample.tar");
        std::fs::write(&tar_path, &tar_bytes).unwrap();
        let tar_list = list_archive_entries(&tar_path, 100).unwrap();
        assert_eq!(tar_list.entries.len(), 1);
        assert_eq!(tar_list.entries[0].path, "docs/readme.txt");
        match preview_archive_entry(&tar_path, "docs/readme.txt", 50, false, "s-tar") {
            ArchiveEntryPreviewContent::PlainText { lines, .. } => {
                assert!(lines[0].contains("Pure-Rust Archive Engine"));
            }
            other => panic!("expected PlainText from .tar, got {:?}", other),
        }

        // 2. .tgz (.tar.gz)
        let tgz_path = dir.path().join("sample.tgz");
        {
            let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            enc.write_all(&tar_bytes).unwrap();
            std::fs::write(&tgz_path, enc.finish().unwrap()).unwrap();
        }
        let tgz_list = list_archive_entries(&tgz_path, 100).unwrap();
        assert_eq!(tgz_list.entries.len(), 1);
        match preview_archive_entry(&tgz_path, "docs/readme.txt", 50, false, "s-tgz") {
            ArchiveEntryPreviewContent::PlainText { lines, .. } => {
                assert!(lines[0].contains("Pure-Rust Archive Engine"));
            }
            other => panic!("expected PlainText from .tgz, got {:?}", other),
        }

        // 3. .tar.xz (pure-Rust lzma-rust2)
        let txz_path = dir.path().join("sample.tar.xz");
        {
            let mut xz_out = Vec::new();
            let mut enc = lzma_rust2::XzWriter::new(
                &mut xz_out,
                lzma_rust2::XzOptions::with_preset(1),
            )
            .unwrap();
            enc.write_all(&tar_bytes).unwrap();
            enc.finish().unwrap();
            std::fs::write(&txz_path, &xz_out).unwrap();
        }
        let txz_list = list_archive_entries(&txz_path, 100).unwrap();
        assert_eq!(txz_list.entries.len(), 1);
        match preview_archive_entry(&txz_path, "docs/readme.txt", 50, false, "s-txz") {
            ArchiveEntryPreviewContent::PlainText { lines, .. } => {
                assert!(lines[0].contains("Pure-Rust Archive Engine"));
            }
            other => panic!("expected PlainText from .tar.xz, got {:?}", other),
        }

        // 4. Standalone .json.gz (non-tar single compressed stream)
        let gz_json_path = dir.path().join("events.json.gz");
        {
            let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            enc.write_all(b"{\"ok\":true,\"source\":\"gzip\"}").unwrap();
            std::fs::write(&gz_json_path, enc.finish().unwrap()).unwrap();
        }
        match build_preview(&gz_json_path, &[]) {
            PreviewPayload::StructuredData { result, .. } => {
                assert!(result.format_label.contains("GZ"));
                assert!(!result.root_nodes.is_empty());
            }
            other => panic!("expected StructuredData for standalone .json.gz, got {:?}", other),
        }

        // 5. Standalone .txt.xz
        let xz_txt_path = dir.path().join("notes.txt.xz");
        {
            let mut xz_out = Vec::new();
            let mut enc = lzma_rust2::XzWriter::new(
                &mut xz_out,
                lzma_rust2::XzOptions::with_preset(1),
            )
            .unwrap();
            enc.write_all(b"XZ standalone text preview works!").unwrap();
            enc.finish().unwrap();
            std::fs::write(&xz_txt_path, &xz_out).unwrap();
        }
        match build_preview(&xz_txt_path, &[]) {
            PreviewPayload::PlainText { lines, .. } => {
                assert!(lines[0].contains("XZ standalone text preview works!"));
            }
            other => panic!("expected PlainText for standalone .txt.xz, got {:?}", other),
        }

        // 6. Synthetic RAR5 header listing (pure-Rust RAR5 walker)
        let rar_path = dir.path().join("sample.rar");
        let mut rar = Vec::new();
        rar.extend_from_slice(&[0x52, 0x61, 0x72, 0x21, 0x1A, 0x07, 0x01, 0x00]); // RAR5 magic
        let fname = b"photos/sunset.jpg";
        let mut hdr_body = Vec::new();
        hdr_body.push(0x02); // header type = FILE (2)
        hdr_body.push(0x00); // header flags = 0 (no extra, no data)
        hdr_body.push(0x00); // file flags = 0 (not directory)
        hdr_body.push(0x7F); // unpacked size = 127
        hdr_body.push(0x00); // attributes
        hdr_body.push(0x00); // compression info
        hdr_body.push(0x00); // host OS
        hdr_body.push(fname.len() as u8); // name len
        hdr_body.extend_from_slice(fname);
        rar.extend_from_slice(&[0x00, 0x00, 0x00, 0x00]); // CRC32 placeholder
        rar.push(hdr_body.len() as u8); // header size vint
        rar.extend_from_slice(&hdr_body);
        std::fs::write(&rar_path, &rar).unwrap();
        let rar_list = list_archive_entries(&rar_path, 100).unwrap();
        assert_eq!(rar_list.entries.len(), 1);
        assert_eq!(rar_list.entries[0].path, "photos/sunset.jpg");
        assert_eq!(rar_list.entries[0].uncompressed_size, 127);
    }

    #[test]
    fn psd_section5_composite_raw_and_packbits_rle_decode_without_8bim() {
        let dir = tempfile::tempdir().unwrap();

        // 1. PSD v1 Raw RGB 16x16 with ZERO Image Resources (no 8BIM thumbnail)
        let psd_raw = dir.path().join("composite_raw.psd");
        let mut data = Vec::new();
        data.extend_from_slice(b"8BPS");
        data.extend_from_slice(&1u16.to_be_bytes()); // version 1 (PSD)
        data.extend_from_slice(&[0u8; 6]); // reserved
        data.extend_from_slice(&3u16.to_be_bytes()); // channels = 3 (RGB)
        data.extend_from_slice(&16u32.to_be_bytes()); // height = 16
        data.extend_from_slice(&16u32.to_be_bytes()); // width = 16
        data.extend_from_slice(&8u16.to_be_bytes()); // depth = 8
        data.extend_from_slice(&3u16.to_be_bytes()); // color mode = RGB
        data.extend_from_slice(&0u32.to_be_bytes()); // Color Mode len = 0
        data.extend_from_slice(&0u32.to_be_bytes()); // Image Resources len = 0
        data.extend_from_slice(&0u32.to_be_bytes()); // Layer & Mask len = 0
        data.extend_from_slice(&0u16.to_be_bytes()); // Compression = Raw (0)
        data.extend_from_slice(&vec![220u8; 16 * 16]); // R plane
        data.extend_from_slice(&vec![80u8; 16 * 16]);  // G plane
        data.extend_from_slice(&vec![40u8; 16 * 16]);  // B plane
        std::fs::write(&psd_raw, &data).unwrap();

        let (w, h, thumb) = parse_psd_preview(&psd_raw);
        assert_eq!((w, h), (Some(16), Some(16)));
        let (url, tw, th) = thumb.expect("Section 5 raw PSD composite should decode");
        assert!(url.starts_with("data:image/jpeg;base64,"));
        assert_eq!((tw, th), (16, 16));

        // 2. PSB v2 PackBits RLE CMYK 16x16 with ZERO Image Resources
        let psb_rle = dir.path().join("composite_rle.psb");
        let mut pdata = Vec::new();
        pdata.extend_from_slice(b"8BPS");
        pdata.extend_from_slice(&2u16.to_be_bytes()); // version 2 (PSB)
        pdata.extend_from_slice(&[0u8; 6]);
        pdata.extend_from_slice(&4u16.to_be_bytes()); // channels = 4 (CMYK)
        pdata.extend_from_slice(&16u32.to_be_bytes());
        pdata.extend_from_slice(&16u32.to_be_bytes());
        pdata.extend_from_slice(&8u16.to_be_bytes());
        pdata.extend_from_slice(&4u16.to_be_bytes()); // color mode = CMYK
        pdata.extend_from_slice(&0u32.to_be_bytes()); // Color Mode len = 0
        pdata.extend_from_slice(&0u32.to_be_bytes()); // Image Resources len = 0
        pdata.extend_from_slice(&0u64.to_be_bytes()); // Layer & Mask len = 0 (8-byte PSB!)
        pdata.extend_from_slice(&1u16.to_be_bytes()); // Compression = PackBits RLE (1)
        // Row lengths table: 4 channels * 16 rows = 64 entries, each 4 bytes (PSB), each row encoded in 2 bytes: [(-15 as i8 as u8), val]
        for _ in 0..(4 * 16) {
            pdata.extend_from_slice(&2u32.to_be_bytes());
        }
        for ch_val in [255u8, 200u8, 150u8, 240u8] {
            for _ in 0..16 {
                pdata.push((-15i8) as u8); // repeat 16 times
                pdata.push(ch_val);
            }
        }
        std::fs::write(&psb_rle, &pdata).unwrap();

        let (pw, ph, pthumb) = parse_psd_preview(&psb_rle);
        assert_eq!((pw, ph), (Some(16), Some(16)));
        assert!(pthumb.is_some(), "Section 5 PSB RLE CMYK composite should decode");
    }

    #[test]
    fn raw_tiff_ifd_and_cr3_and_heic_ispe_extract_in_o1_time() {
        let dir = tempfile::tempdir().unwrap();
        let jpeg = make_test_jpeg(160, 120);
        // Ensure jpeg > 16 KB for strict RAW thresholds by using a larger noisy image
        let big_img = image::RgbImage::from_fn(480, 360, |x, y| {
            image::Rgb([
                ((x.wrapping_mul(37) ^ y.wrapping_mul(17)) & 0xFF) as u8,
                ((x.wrapping_mul(13) + y.wrapping_mul(29)) & 0xFF) as u8,
                ((x ^ y) & 0xFF) as u8,
            ])
        });
        let mut big_jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut big_jpeg, 92)
            .encode(big_img.as_raw(), 480, 360, image::ExtendedColorType::Rgb8)
            .unwrap();
        assert!(big_jpeg.len() > 20_000);

        // 1. Synthetic TIFF-based RAW (.dng) with JPEG offset after 2 MB gap (proves O(1) IFD seek)
        let dng_path = dir.path().join("photo.dng");
        let jpeg_off = 2 * 1024 * 1024u32;
        let mut dng = vec![0u8; jpeg_off as usize + big_jpeg.len()];
        dng[0..2].copy_from_slice(b"II");
        dng[2..4].copy_from_slice(&42u16.to_le_bytes());
        dng[4..8].copy_from_slice(&8u32.to_le_bytes()); // IFD0 at offset 8
        dng[8..10].copy_from_slice(&2u16.to_le_bytes()); // 2 entries
        // Entry 0: tag 0x0201 (JPEGInterchangeFormat), LONG (4), count 1, value = jpeg_off
        dng[10..12].copy_from_slice(&0x0201u16.to_le_bytes());
        dng[12..14].copy_from_slice(&4u16.to_le_bytes());
        dng[14..18].copy_from_slice(&1u32.to_le_bytes());
        dng[18..22].copy_from_slice(&jpeg_off.to_le_bytes());
        // Entry 1: tag 0x0202 (JPEGInterchangeFormatLength), LONG (4), count 1, value = big_jpeg.len()
        dng[22..24].copy_from_slice(&0x0202u16.to_le_bytes());
        dng[24..26].copy_from_slice(&4u16.to_le_bytes());
        dng[26..30].copy_from_slice(&1u32.to_le_bytes());
        dng[30..34].copy_from_slice(&(big_jpeg.len() as u32).to_le_bytes());
        dng[jpeg_off as usize..].copy_from_slice(&big_jpeg);
        std::fs::write(&dng_path, &dng).unwrap();

        let t0 = std::time::Instant::now();
        let (url, rw, rh) = extract_raw_embedded_jpeg(&dng_path, 1).expect("DNG IFD seek succeeds");
        assert!(url.starts_with("data:image/jpeg;base64,"));
        assert_eq!((rw, rh), (Some(480), Some(360)));
        assert!(t0.elapsed() < std::time::Duration::from_millis(200));

        // 2. Synthetic Canon CR3 (ISO-BMFF ftyp + uuid box containing preview JPEG)
        let cr3_path = dir.path().join("canon.cr3");
        let mut cr3 = Vec::new();
        cr3.extend_from_slice(&20u32.to_be_bytes());
        cr3.extend_from_slice(b"ftypcrx \x00\x00\x00\x01crx ");
        let uuid_size = (8 + 16 + big_jpeg.len()) as u32;
        cr3.extend_from_slice(&uuid_size.to_be_bytes());
        cr3.extend_from_slice(b"uuid");
        cr3.extend_from_slice(&[0x85u8; 16]);
        cr3.extend_from_slice(&big_jpeg);
        std::fs::write(&cr3_path, &cr3).unwrap();
        let (_, cw, ch) = extract_raw_embedded_jpeg(&cr3_path, 1).expect("CR3 uuid preview succeeds");
        assert_eq!((cw, ch), (Some(480), Some(360)));

        // 3. Synthetic HEIC with `ispe` box (4032x3024) + embedded JPEG thumbnail
        let heic_path = dir.path().join("iphone.heic");
        let mut heic = Vec::new();
        heic.extend_from_slice(&20u32.to_be_bytes());
        heic.extend_from_slice(b"ftypheic\x00\x00\x00\x00mif1");
        heic.extend_from_slice(&20u32.to_be_bytes());
        heic.extend_from_slice(b"ispe");
        heic.extend_from_slice(&0u32.to_be_bytes()); // version + flags
        heic.extend_from_slice(&4032u32.to_be_bytes());
        heic.extend_from_slice(&3024u32.to_be_bytes());
        heic.extend_from_slice(&jpeg);
        std::fs::write(&heic_path, &heic).unwrap();
        assert_eq!(probe_heic_ispe_dimensions(&heic_path), Some((4032, 3024)));
        let (hurl, hw, hh) = extract_heic_embedded_jpeg_fallback(&heic_path, 1).expect("HEIC fallback thumb");
        assert!(hurl.starts_with("data:image/jpeg;base64,"));
        assert_eq!((hw, hh), (Some(160), Some(120)));
    }

    #[test]
    fn wav_o1_waveform_font_ttc_and_stl_decimation_and_office_zip_optimizer() {
        let dir = tempfile::tempdir().unwrap();

        // 1. WAV PCM O(1) waveform (< 20 ms)
        let wav_path = dir.path().join("audio.wav");
        let sample_rate = 44_100u32;
        let frames = sample_rate * 2; // 2.0 seconds
        let data_bytes = frames * 2; // mono 16-bit
        let mut wav = Vec::with_capacity(44 + data_bytes as usize);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
        wav.extend_from_slice(&1u16.to_le_bytes()); // mono
        wav.extend_from_slice(&sample_rate.to_le_bytes());
        wav.extend_from_slice(&(sample_rate * 2).to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes()); // block align
        wav.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_bytes.to_le_bytes());
        for i in 0..frames {
            // First 0.5s silent, then loud tone
            let sample: i16 = if i < sample_rate / 2 {
                0
            } else {
                (((i as f64 * 0.05).sin()) * 20_000.0) as i16
            };
            wav.extend_from_slice(&sample.to_le_bytes());
        }
        std::fs::write(&wav_path, &wav).unwrap();
        let t0 = std::time::Instant::now();
        let (dur, peaks, silence) = analyze_audio_waveform(&wav_path).expect("WAV waveform");
        assert!((dur - 2.0).abs() < 0.05);
        assert_eq!(peaks.len(), 84);
        assert!(silence >= 0.4 && silence <= 0.65, "silence={silence}");
        assert!(t0.elapsed() < std::time::Duration::from_millis(100));

        // 2. Synthetic TTC font with tables placed past 128 KB (tests File::seek + extract_ttc_first_font_bytes)
        let ttc_path = dir.path().join("cjk_collection.ttc");
        let sfnt_off = 32u32;
        let maxp_off = 131_072u32;
        let name_off = 131_104u32;
        let maxp_data = [0x00, 0x01, 0x00, 0x00, 0x10, 0x00]; // 4096 glyphs
        let family_utf16: Vec<u8> = "PeekSortSans"
            .encode_utf16()
            .flat_map(|u| u.to_be_bytes())
            .collect();
        let mut name_data = Vec::new();
        name_data.extend_from_slice(&0u16.to_be_bytes()); // format
        name_data.extend_from_slice(&1u16.to_be_bytes()); // count = 1
        name_data.extend_from_slice(&18u16.to_be_bytes()); // stringOffset = 6 + 12
        name_data.extend_from_slice(&3u16.to_be_bytes()); // platformID = Windows (3)
        name_data.extend_from_slice(&1u16.to_be_bytes()); // encodingID = Unicode BMP
        name_data.extend_from_slice(&0x0409u16.to_be_bytes()); // lang
        name_data.extend_from_slice(&1u16.to_be_bytes()); // nameID = Family (1)
        name_data.extend_from_slice(&(family_utf16.len() as u16).to_be_bytes());
        name_data.extend_from_slice(&0u16.to_be_bytes()); // rel offset
        name_data.extend_from_slice(&family_utf16);

        let mut ttc = vec![0u8; name_off as usize + name_data.len()];
        ttc[0..4].copy_from_slice(b"ttcf");
        ttc[4..8].copy_from_slice(&0x00010000u32.to_be_bytes());
        ttc[8..12].copy_from_slice(&1u32.to_be_bytes()); // numFonts = 1
        ttc[12..16].copy_from_slice(&sfnt_off.to_be_bytes());
        // SFNT header at sfnt_off
        let s = sfnt_off as usize;
        ttc[s..s + 4].copy_from_slice(&[0x00, 0x01, 0x00, 0x00]);
        ttc[s + 4..s + 6].copy_from_slice(&2u16.to_be_bytes()); // numTables = 2
        // Record 0: maxp
        let r0 = s + 12;
        ttc[r0..r0 + 4].copy_from_slice(b"maxp");
        ttc[r0 + 8..r0 + 12].copy_from_slice(&maxp_off.to_be_bytes());
        ttc[r0 + 12..r0 + 16].copy_from_slice(&(maxp_data.len() as u32).to_be_bytes());
        // Record 1: name
        let r1 = s + 28;
        ttc[r1..r1 + 4].copy_from_slice(b"name");
        ttc[r1 + 8..r1 + 12].copy_from_slice(&name_off.to_be_bytes());
        ttc[r1 + 12..r1 + 16].copy_from_slice(&(name_data.len() as u32).to_be_bytes());
        ttc[maxp_off as usize..maxp_off as usize + maxp_data.len()].copy_from_slice(&maxp_data);
        ttc[name_off as usize..name_off as usize + name_data.len()].copy_from_slice(&name_data);
        std::fs::write(&ttc_path, &ttc).unwrap();

        let meta = inspect_font_metadata(&ttc_path);
        assert_eq!(meta.family_name.as_deref(), Some("PeekSortSans"));
        assert_eq!(meta.glyph_count, Some(4096));
        let extracted_ttf = extract_ttc_first_font_bytes(&ttc_path).expect("TTC unpack succeeds");
        assert_eq!(&extracted_ttf[0..4], &[0x00, 0x01, 0x00, 0x00]);

        // 3. Binary STL strided decimation (200k tris -> <= 50k tris in < 100 ms)
        let stl_path = dir.path().join("huge_mesh.stl");
        let tris = 200_000u32;
        let mut stl = vec![0u8; 84 + (tris as usize) * 50];
        stl[80..84].copy_from_slice(&tris.to_le_bytes());
        std::fs::write(&stl_path, &stl).unwrap();
        let t1 = std::time::Instant::now();
        let decimated =
            crate::decimate_stl_for_preview(&stl_path, stl.len() as u64, 50_000).expect("STL decimate");
        assert!(t1.elapsed() < std::time::Duration::from_millis(250));
        let dec_tris = u32::from_le_bytes([decimated[80], decimated[81], decimated[82], decimated[83]]);
        assert!(dec_tris > 0 && dec_tris <= 50_000);
        assert_eq!(decimated.len(), 84 + (dec_tris as usize) * 50);

        // 4. Office ZIP media optimizer strips embedded .mp4 video while keeping XML intact
        let pptx_path = dir.path().join("bloated.pptx");
        {
            use std::io::Write;
            let file = File::create(&pptx_path).unwrap();
            let mut zw = zip::ZipWriter::new(file);
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            zw.start_file("ppt/presentation.xml", opts).unwrap();
            zw.write_all(b"<p:presentation/>").unwrap();
            zw.start_file("ppt/media/video1.mp4", opts).unwrap();
            zw.write_all(&vec![0u8; 512 * 1024]).unwrap();
            zw.finish().unwrap();
        }
        let optimized = crate::optimize_office_zip_for_preview(&pptx_path).expect("Office optimize");
        assert!(optimized.len() < 10_000, "video blob should be stripped");
        let mut out_zip = zip::ZipArchive::new(std::io::Cursor::new(optimized)).unwrap();
        assert!(out_zip.by_name("ppt/presentation.xml").is_ok());
        assert!(out_zip.by_name("ppt/media/video1.mp4").is_err());
    }

    #[test]
    fn shared_core_phase1_providers_and_multi_gb_virtual_text_work_in_o1_time() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();

        // 1. GGUF v3 header (tiny synthetic model)
        let gguf_path = d.join("qwen2.5-7b-q4_k_m.gguf");
        {
            let mut buf = Vec::new();
            buf.extend_from_slice(b"GGUF");
            buf.extend_from_slice(&3u32.to_le_bytes()); // version 3
            buf.extend_from_slice(&291u64.to_le_bytes()); // tensor count
            buf.extend_from_slice(&2u64.to_le_bytes()); // kv count
            // KV 1: general.architecture = "qwen2"
            let k1 = b"general.architecture";
            buf.extend_from_slice(&(k1.len() as u64).to_le_bytes());
            buf.extend_from_slice(k1);
            buf.extend_from_slice(&8u32.to_le_bytes()); // GGUF_TYPE_STRING
            let v1 = b"qwen2";
            buf.extend_from_slice(&(v1.len() as u64).to_le_bytes());
            buf.extend_from_slice(v1);
            // KV 2: general.name = "Qwen2.5-7B-Instruct"
            let k2 = b"general.name";
            buf.extend_from_slice(&(k2.len() as u64).to_le_bytes());
            buf.extend_from_slice(k2);
            buf.extend_from_slice(&8u32.to_le_bytes());
            let v2 = b"Qwen2.5-7B-Instruct";
            buf.extend_from_slice(&(v2.len() as u64).to_le_bytes());
            buf.extend_from_slice(v2);
            std::fs::write(&gguf_path, &buf).unwrap();
        }
        match build_preview(&gguf_path, &[]) {
            PreviewPayload::InfoCard { card, .. } => {
                assert_eq!(card.badge, "GGUF");
                assert_eq!(card.title, "Qwen2.5-7B-Instruct");
                assert!(card
                    .fields
                    .iter()
                    .any(|f| f.label == "Architecture" && f.value == "qwen2"));
            }
            other => panic!("expected GGUF InfoCard, got {:?}", other),
        }

        // 2. Safetensors header
        let st_path = d.join("model.safetensors");
        {
            let hdr = r#"{"__metadata__":{"format":"pt"},"model.embed_tokens.weight":{"dtype":"BF16","shape":[32000,4096],"data_offsets":[0,262144000]}}"#;
            let mut buf = Vec::new();
            buf.extend_from_slice(&(hdr.len() as u64).to_le_bytes());
            buf.extend_from_slice(hdr.as_bytes());
            std::fs::write(&st_path, &buf).unwrap();
        }
        match build_preview(&st_path, &[]) {
            PreviewPayload::InfoCard { card, source_lines, .. } => {
                assert_eq!(card.badge, "SAFETENSORS");
                assert!(card.fields.iter().any(|f| f.label == "DTypes" && f.value.contains("BF16")));
                assert!(source_lines.iter().any(|l| l.contains("model.embed_tokens.weight")));
            }
            other => panic!("expected Safetensors InfoCard, got {:?}", other),
        }

        // 3. BitTorrent Bencode manifest
        let torrent_path = d.join("ubuntu-24.04.torrent");
        {
            let bencode = b"d8:announce27:https://tracker.example/ann7:comment12:PeekSort QA!4:infod6:lengthi1048576e4:name16:ubuntu-24.04.iso12:piece lengthi262144e6:pieces20:01234567890123456789ee";
            std::fs::write(&torrent_path, bencode).unwrap();
        }
        match build_preview(&torrent_path, &[]) {
            PreviewPayload::InfoCard { card, source_lines, .. } => {
                assert_eq!(card.badge, "TORRENT");
                assert_eq!(card.title, "ubuntu-24.04.iso");
                assert!(card
                    .fields
                    .iter()
                    .any(|f| f.label == "Tracker" && f.value.contains("tracker.example")));
                assert!(source_lines.iter().any(|l| l.contains("ubuntu-24.04.iso")));
            }
            other => panic!("expected Torrent InfoCard, got {:?}", other),
        }

        // 4. Apache Parquet header + footer magic
        let pq_path = d.join("events.parquet");
        {
            let mut buf = Vec::new();
            buf.extend_from_slice(b"PAR1");
            let footer = b"\x00"; // minimal valid Thrift stop byte
            buf.extend_from_slice(footer);
            buf.extend_from_slice(&(footer.len() as u32).to_le_bytes());
            buf.extend_from_slice(b"PAR1");
            std::fs::write(&pq_path, &buf).unwrap();
        }
        match build_preview(&pq_path, &[]) {
            PreviewPayload::InfoCard { card, .. } => {
                assert_eq!(card.badge, "PARQUET");
                assert!(card
                    .fields
                    .iter()
                    .any(|f| f.label == "Magic Check" && f.value.contains("Verified")));
            }
            other => panic!("expected Parquet InfoCard, got {:?}", other),
        }

        // 5. Binary Inspector L2/L4 fallback on PCAPNG (`FileCategory::Other`)
        let pcap_path = d.join("capture.pcapng");
        {
            let mut buf = vec![0u8; 32];
            buf[0..4].copy_from_slice(&[0x0A, 0x0D, 0x0D, 0x0A]);
            buf[4..8].copy_from_slice(&28u32.to_le_bytes());
            buf[8..12].copy_from_slice(&0x1A2B_3C4Du32.to_le_bytes()); // byte-order magic
            buf[12..14].copy_from_slice(&1u16.to_le_bytes()); // major 1
            buf[14..16].copy_from_slice(&0u16.to_le_bytes()); // minor 0
            std::fs::write(&pcap_path, &buf).unwrap();
        }
        match build_preview(&pcap_path, &[]) {
            PreviewPayload::InfoCard { card, .. } => {
                assert_eq!(card.badge, "PCAPNG");
                assert!(card
                    .subtitle
                    .as_deref()
                    .unwrap_or_default()
                    .contains("PCAPNG"));
            }
            other => panic!("expected PCAPNG BinaryInspector InfoCard, got {:?}", other),
        }

        // 6. 4.5 GiB sparse log file: O(1) virtual-text jump at 3.5 GiB + initial build_preview < 100 ms
        let huge_log = d.join("server_4_5gb.log");
        let jump_offset: u64 = 3 * 1024 * 1024 * 1024 + 512 * 1024 * 1024;
        {
            let mut f = File::create(&huge_log).unwrap();
            mark_test_file_sparse(&f);
            // Fill head with realistic log lines (> 8 KiB) so binary-NUL detection sees real UTF-8 text
            let mut head_block = String::from("2026-12-30T00:00:00Z INFO head line 1\n");
            for i in 2..=300 {
                head_block.push_str(&format!("2026-12-30T00:00:{:02}Z INFO head log line {i}\n", i % 60));
            }
            f.write_all(head_block.as_bytes()).unwrap();
            f.seek(SeekFrom::Start(jump_offset)).unwrap();
            let mut deep_block = String::from("partial-prefix\n2026-12-30T12:00:00Z WARN deep 3.5GB log entry OK\n");
            for i in 1..=250 {
                deep_block.push_str(&format!("2026-12-30T12:00:{:02}Z INFO deep line {i}\n", i % 60));
            }
            f.write_all(deep_block.as_bytes()).unwrap();
            f.set_len(4 * 1024 * 1024 * 1024 + 512 * 1024 * 1024).unwrap();
        }

        let t0 = std::time::Instant::now();
        let win = read_virtual_text_window(&huge_log, jump_offset + 3, 64 * 1024, 20, true)
            .expect("virtual text window at 3.5 GiB");
        let sparse_limit_ms: u64 = if cfg!(windows) { 500 } else { 100 };
        assert!(
            t0.elapsed() < std::time::Duration::from_millis(sparse_limit_ms),
            "4.5GB virtual text jump took {:?}",
            t0.elapsed()
        );
        assert!(win.lines.iter().any(|l| l.contains("deep 3.5GB log entry OK")));
        assert!(!win.eof);

        let t1 = std::time::Instant::now();
        match build_preview(&huge_log, &[]) {
            PreviewPayload::PlainText {
                lines, truncated, ..
            } => {
                assert!(truncated);
                assert_eq!(lines[0], "2026-12-30T00:00:00Z INFO head line 1");
            }
            other => panic!("expected PlainText for 4.5GB log, got {:?}", other),
        }
        assert!(
            t1.elapsed() < std::time::Duration::from_millis(sparse_limit_ms),
            "4.5GB initial preview took {:?}",
            t1.elapsed()
        );

        // 7. Ratio scrubber (`0.0`, `0.5`, `0.99`, `1.0`) on the 4.5 GiB sparse file (< 100 ms total)
        let tail_offset: u64 = 4 * 1024 * 1024 * 1024 + 512 * 1024 * 1024 - 128;
        {
            let mut f = std::fs::OpenOptions::new().write(true).open(&huge_log).unwrap();
            f.seek(SeekFrom::Start(tail_offset)).unwrap();
            f.write_all(b"\n2026-12-30T23:59:59Z INFO tail sentinel line OK\n")
                .unwrap();
        }

        let t2 = std::time::Instant::now();
        let w0 = read_virtual_text_window_at_ratio(&huge_log, 0.0, 64 * 1024, 100).unwrap();
        assert!(!w0.has_more_before);
        assert!(w0.has_more_after);
        assert!(w0.line_count > 0);
        assert!((w0.progress_ratio - 0.0).abs() < 0.01);

        let w50 = read_virtual_text_window_at_ratio(&huge_log, 0.5, 64 * 1024, 100).unwrap();
        assert!(w50.has_more_before);
        assert!(w50.has_more_after);
        assert!(w50.prev_offset < w50.actual_start_offset);
        assert!(w50.progress_ratio > 0.45 && w50.progress_ratio < 0.55);

        let w99 = read_virtual_text_window_at_ratio(&huge_log, 0.99, 64 * 1024, 100).unwrap();
        assert!(w99.has_more_before);
        assert!(w99.progress_ratio > 0.95);

        let w100 = read_virtual_text_window_at_ratio(&huge_log, 1.0, 64 * 1024, 100).unwrap();
        assert!(w100.has_more_before);
        assert!(!w100.has_more_after);
        assert!(w100.eof);
        assert!(w100.lines.iter().any(|l| l.contains("tail sentinel line OK")));
        assert!(
            t2.elapsed() < std::time::Duration::from_millis(100),
            "4.5GB ratio scrubber sweep took {:?}",
            t2.elapsed()
        );
    }

    #[test]
    fn parquet_thrift_compact_maps_to_spreadsheet_with_data_and_schema_sheets() {
        fn write_varint_u64(out: &mut Vec<u8>, mut v: u64) {
            while v >= 0x80 {
                out.push(((v as u8) & 0x7F) | 0x80);
                v >>= 7;
            }
            out.push(v as u8);
        }
        fn write_zigzag_i64(out: &mut Vec<u8>, n: i64) {
            let zz = ((n << 1) ^ (n >> 63)) as u64;
            write_varint_u64(out, zz);
        }
        fn write_str(out: &mut Vec<u8>, s: &str) {
            write_varint_u64(out, s.len() as u64);
            out.extend_from_slice(s.as_bytes());
        }
        fn encode_data_page_v1(num_values: i32, body: &[u8]) -> Vec<u8> {
            let mut page = Vec::new();
            page.push((1 << 4) | 5);
            write_zigzag_i64(&mut page, 0); // PageType::DATA_PAGE
            page.push((1 << 4) | 5);
            write_zigzag_i64(&mut page, body.len() as i64);
            page.push((1 << 4) | 5);
            write_zigzag_i64(&mut page, body.len() as i64);
            page.push((2 << 4) | 12); // DataPageHeader
            page.push((1 << 4) | 5);
            write_zigzag_i64(&mut page, num_values as i64);
            page.push((1 << 4) | 5);
            write_zigzag_i64(&mut page, 0); // PLAIN
            page.push((1 << 4) | 5);
            write_zigzag_i64(&mut page, 3); // RLE
            page.push((1 << 4) | 5);
            write_zigzag_i64(&mut page, 3); // RLE
            page.push(0);
            page.push(0);
            page.extend_from_slice(body);
            page
        }

        let dir = tempfile::tempdir().unwrap();
        let pq_path = dir.path().join("metrics.parquet");

        let mut file = Vec::new();
        file.extend_from_slice(b"PAR1");

        let col0_off = file.len() as i64;
        let mut col0_body = Vec::new();
        for v in [101i32, 102, 103] {
            col0_body.extend_from_slice(&v.to_le_bytes());
        }
        let col0_page = encode_data_page_v1(3, &col0_body);
        file.extend_from_slice(&col0_page);

        let col1_off = file.len() as i64;
        let mut col1_body = Vec::new();
        for v in [98.5f64, 87.25, 100.0] {
            col1_body.extend_from_slice(&v.to_le_bytes());
        }
        let col1_page = encode_data_page_v1(3, &col1_body);
        file.extend_from_slice(&col1_page);

        let col2_off = file.len() as i64;
        let mut col2_body = Vec::new();
        let def_bytes = [0x03u8, 0b0000_0101u8]; // [present, null, present]
        col2_body.extend_from_slice(&(def_bytes.len() as u32).to_le_bytes());
        col2_body.extend_from_slice(&def_bytes);
        for s in ["Alice", "Charlie"] {
            col2_body.extend_from_slice(&(s.len() as u32).to_le_bytes());
            col2_body.extend_from_slice(s.as_bytes());
        }
        let col2_page = encode_data_page_v1(3, &col2_body);
        file.extend_from_slice(&col2_page);

        let mut footer = Vec::new();
        footer.push((1 << 4) | 5);
        write_zigzag_i64(&mut footer, 2); // version = 2
        footer.push((1 << 4) | 9);
        footer.push((4 << 4) | 12);
        // root
        footer.push((4 << 4) | 8);
        write_str(&mut footer, "schema");
        footer.push((1 << 4) | 5);
        write_zigzag_i64(&mut footer, 3);
        footer.push(0);
        // id
        footer.push((1 << 4) | 5);
        write_zigzag_i64(&mut footer, 1);
        footer.push((2 << 4) | 5);
        write_zigzag_i64(&mut footer, 0);
        footer.push((1 << 4) | 8);
        write_str(&mut footer, "id");
        footer.push(0);
        // score
        footer.push((1 << 4) | 5);
        write_zigzag_i64(&mut footer, 5);
        footer.push((2 << 4) | 5);
        write_zigzag_i64(&mut footer, 0);
        footer.push((1 << 4) | 8);
        write_str(&mut footer, "score");
        footer.push(0);
        // name
        footer.push((1 << 4) | 5);
        write_zigzag_i64(&mut footer, 6);
        footer.push((2 << 4) | 5);
        write_zigzag_i64(&mut footer, 1);
        footer.push((1 << 4) | 8);
        write_str(&mut footer, "name");
        footer.push((2 << 4) | 5);
        write_zigzag_i64(&mut footer, 0);
        footer.push(0);

        footer.push((1 << 4) | 6);
        write_zigzag_i64(&mut footer, 3); // num_rows = 3

        footer.push((1 << 4) | 9);
        footer.push((1 << 4) | 12);
        footer.push((1 << 4) | 9);
        footer.push((3 << 4) | 12);
        for (phys, name, off, len) in [
            (1i64, "id", col0_off, col0_page.len() as i64),
            (5i64, "score", col1_off, col1_page.len() as i64),
            (6i64, "name", col2_off, col2_page.len() as i64),
        ] {
            footer.push((3 << 4) | 12);
            footer.push((1 << 4) | 5);
            write_zigzag_i64(&mut footer, phys);
            footer.push((2 << 4) | 9);
            footer.push((1 << 4) | 8);
            write_str(&mut footer, name);
            footer.push((1 << 4) | 5);
            write_zigzag_i64(&mut footer, 0); // UNCOMPRESSED
            footer.push((2 << 4) | 6);
            write_zigzag_i64(&mut footer, len);
            footer.push((1 << 4) | 6);
            write_zigzag_i64(&mut footer, len);
            footer.push((2 << 4) | 6);
            write_zigzag_i64(&mut footer, off);
            footer.push(0);
            footer.push(0);
        }
        footer.push(0);

        footer.push((2 << 4) | 8); // field 6: created_by
        write_str(&mut footer, "peeksort-win-test");
        footer.push(0);

        file.extend_from_slice(&footer);
        file.extend_from_slice(&(footer.len() as u32).to_le_bytes());
        file.extend_from_slice(b"PAR1");
        std::fs::write(&pq_path, &file).unwrap();

        let t0 = std::time::Instant::now();
        match build_preview(&pq_path, &[]) {
            PreviewPayload::Spreadsheet { sheets, .. } => {
                assert_eq!(sheets.len(), 2);
                assert_eq!(sheets[0].name, "Data Preview");
                assert_eq!(sheets[0].headers, vec!["id", "score", "name"]);
                assert_eq!(
                    sheets[0].rows,
                    vec![
                        vec!["101", "98.5", "Alice"],
                        vec!["102", "87.25", ""],
                        vec!["103", "100.0", "Charlie"],
                    ]
                );
                assert_eq!(sheets[0].total_estimated_rows, 3);

                assert_eq!(sheets[1].name, "Schema & Codecs");
                assert_eq!(sheets[1].total_estimated_rows, 3);
                assert_eq!(sheets[1].rows[0][0], "id");
                assert_eq!(sheets[1].rows[0][1], "INT32");
                assert_eq!(sheets[1].rows[0][4], "UNCOMPRESSED");
                assert_eq!(sheets[1].rows[2][2], "UTF8");
                assert!(sheets[1]
                    .rows
                    .last()
                    .unwrap()
                    .iter()
                    .any(|cell| cell.contains("peeksort-win-test")));
            }
            other => panic!("expected Spreadsheet payload for real Parquet, got {:?}", other),
        }
        assert!(t0.elapsed() < std::time::Duration::from_millis(100));
    }

    #[test]
    fn huge_image_viewport_guard_protects_memory_and_video_budgets_stay_bounded() {
        assert!(!should_use_subsampled_image_viewport(10 * 1024 * 1024, Some((1920, 1080))));
        assert!(should_use_subsampled_image_viewport(25 * 1024 * 1024, Some((1920, 1080))));
        assert!(should_use_subsampled_image_viewport(2 * 1024 * 1024, Some((6000, 4000))));

        // Sparse 200 MB file disguised as .tiff must refuse in-process full raster allocation rapidly
        let dir = tempfile::tempdir().unwrap();
        let huge_tiff = dir.path().join("massive_200mb.tiff");
        {
            let f = File::create(&huge_tiff).unwrap();
            mark_test_file_sparse(&f);
            f.set_len(200 * 1024 * 1024).unwrap();
        }
        let t0 = std::time::Instant::now();
        assert!(decode_image_file_bounded(&huge_tiff).is_none());
        let payload = build_preview(&huge_tiff, &[]);
        assert!(matches!(payload, PreviewPayload::Image { .. }));
        let tiff_limit_ms: u64 = if cfg!(windows) { 500 } else { 100 };
        assert!(
            t0.elapsed() < std::time::Duration::from_millis(tiff_limit_ms),
            "200MB TIFF guard took {:?}",
            t0.elapsed()
        );

        // Verify Phase 3 video probe & proxy clip budgets
        assert!(video_decoder::VIDEO_PROBE_TIMEOUT <= std::time::Duration::from_millis(800));
        assert!(video_decoder::VIDEO_FIRST_FRAME_TIMEOUT <= std::time::Duration::from_millis(800));
        assert_eq!(video_decoder::bounded_proxy_clip_seconds(100 * 1024 * 1024), "60");
        assert_eq!(video_decoder::bounded_proxy_clip_seconds(1024 * 1024 * 1024), "30");
        assert_eq!(video_decoder::bounded_proxy_clip_seconds(10 * 1024 * 1024 * 1024), "15");
    }

    #[test]
    fn phase4_compressed_parquet_snappy_gzip_zstd_to_spreadsheet() {
        use std::io::Write;
        fn write_varint_u64(out: &mut Vec<u8>, mut v: u64) {
            while v >= 0x80 {
                out.push(((v as u8) & 0x7F) | 0x80);
                v >>= 7;
            }
            out.push(v as u8);
        }
        fn write_zigzag_i64(out: &mut Vec<u8>, n: i64) {
            let zz = ((n << 1) ^ (n >> 63)) as u64;
            write_varint_u64(out, zz);
        }
        fn write_str(out: &mut Vec<u8>, s: &str) {
            write_varint_u64(out, s.len() as u64);
            out.extend_from_slice(s.as_bytes());
        }
        fn snappy_raw_literal(raw: &[u8]) -> Vec<u8> {
            assert!(raw.len() <= 60);
            let mut out = Vec::new();
            write_varint_u64(&mut out, raw.len() as u64);
            out.push(((raw.len() - 1) as u8) << 2);
            out.extend_from_slice(raw);
            out
        }
        fn zstd_raw_frame(raw: &[u8]) -> Vec<u8> {
            assert!(raw.len() <= 255);
            let mut out = vec![0x28, 0xB5, 0x2F, 0xFD, 0x20, raw.len() as u8];
            let bh = 1u32 | ((raw.len() as u32) << 3);
            out.push((bh & 0xFF) as u8);
            out.push(((bh >> 8) & 0xFF) as u8);
            out.push(((bh >> 16) & 0xFF) as u8);
            out.extend_from_slice(raw);
            out
        }
        fn encode_v1_page(num_values: i32, uncompressed_len: usize, compressed: &[u8]) -> Vec<u8> {
            let mut page = Vec::new();
            page.push((1 << 4) | 5);
            write_zigzag_i64(&mut page, 0); // DATA_PAGE
            page.push((1 << 4) | 5);
            write_zigzag_i64(&mut page, uncompressed_len as i64);
            page.push((1 << 4) | 5);
            write_zigzag_i64(&mut page, compressed.len() as i64);
            page.push((2 << 4) | 12);
            page.push((1 << 4) | 5);
            write_zigzag_i64(&mut page, num_values as i64);
            page.push((1 << 4) | 5);
            write_zigzag_i64(&mut page, 0); // PLAIN
            page.push((1 << 4) | 5);
            write_zigzag_i64(&mut page, 3);
            page.push((1 << 4) | 5);
            write_zigzag_i64(&mut page, 3);
            page.push(0);
            page.push(0);
            page.extend_from_slice(compressed);
            page
        }
        fn encode_v2_page(num_values: i32, uncompressed_len: usize, compressed: &[u8]) -> Vec<u8> {
            let mut page = Vec::new();
            page.push((1 << 4) | 5);
            write_zigzag_i64(&mut page, 3); // DATA_PAGE_V2
            page.push((1 << 4) | 5);
            write_zigzag_i64(&mut page, uncompressed_len as i64);
            page.push((1 << 4) | 5);
            write_zigzag_i64(&mut page, compressed.len() as i64);
            page.push((5 << 4) | 12); // field 8: data_page_header_v2
            page.push((1 << 4) | 5);
            write_zigzag_i64(&mut page, num_values as i64);
            page.push((1 << 4) | 5);
            write_zigzag_i64(&mut page, 0); // num_nulls
            page.push((1 << 4) | 5);
            write_zigzag_i64(&mut page, num_values as i64); // num_rows
            page.push((1 << 4) | 5);
            write_zigzag_i64(&mut page, 0); // PLAIN
            page.push((1 << 4) | 5);
            write_zigzag_i64(&mut page, 0); // definition_levels_byte_length
            page.push((1 << 4) | 5);
            write_zigzag_i64(&mut page, 0); // repetition_levels_byte_length
            page.push((1 << 4) | 1); // is_compressed = true
            page.push(0);
            page.push(0);
            page.extend_from_slice(compressed);
            page
        }
        fn build_compressed_parquet(
            codec_id: i64,
            v2: bool,
            compress: impl Fn(&[u8]) -> Vec<u8>,
        ) -> Vec<u8> {
            let mut file = b"PAR1".to_vec();
            let mut raw_ids = Vec::new();
            for v in [10i32, 20, 30] {
                raw_ids.extend_from_slice(&v.to_le_bytes());
            }
            let comp_ids = compress(&raw_ids);
            let col0_off = file.len() as i64;
            let page0 = if v2 {
                encode_v2_page(3, raw_ids.len(), &comp_ids)
            } else {
                encode_v1_page(3, raw_ids.len(), &comp_ids)
            };
            file.extend_from_slice(&page0);

            let mut raw_names = Vec::new();
            for s in ["Alpha", "Beta", "Gamma"] {
                raw_names.extend_from_slice(&(s.len() as u32).to_le_bytes());
                raw_names.extend_from_slice(s.as_bytes());
            }
            let comp_names = compress(&raw_names);
            let col1_off = file.len() as i64;
            let page1 = if v2 {
                encode_v2_page(3, raw_names.len(), &comp_names)
            } else {
                encode_v1_page(3, raw_names.len(), &comp_names)
            };
            file.extend_from_slice(&page1);

            let mut footer = Vec::new();
            footer.push((1 << 4) | 5);
            write_zigzag_i64(&mut footer, 2);
            footer.push((1 << 4) | 9);
            footer.push((3 << 4) | 12);
            footer.push((4 << 4) | 8);
            write_str(&mut footer, "schema");
            footer.push((1 << 4) | 5);
            write_zigzag_i64(&mut footer, 2);
            footer.push(0);
            // id: INT32 REQUIRED
            footer.push((1 << 4) | 5);
            write_zigzag_i64(&mut footer, 1);
            footer.push((2 << 4) | 5);
            write_zigzag_i64(&mut footer, 0);
            footer.push((1 << 4) | 8);
            write_str(&mut footer, "id");
            footer.push(0);
            // label: BYTE_ARRAY REQUIRED UTF8
            footer.push((1 << 4) | 5);
            write_zigzag_i64(&mut footer, 6);
            footer.push((2 << 4) | 5);
            write_zigzag_i64(&mut footer, 0);
            footer.push((1 << 4) | 8);
            write_str(&mut footer, "label");
            footer.push((2 << 4) | 5);
            write_zigzag_i64(&mut footer, 0);
            footer.push(0);

            footer.push((1 << 4) | 6);
            write_zigzag_i64(&mut footer, 3);
            footer.push((1 << 4) | 9);
            footer.push((1 << 4) | 12);
            footer.push((1 << 4) | 9);
            footer.push((2 << 4) | 12);
            for (phys, name, off, uncomp, comp) in [
                (1i64, "id", col0_off, raw_ids.len() as i64, page0.len() as i64),
                (6i64, "label", col1_off, raw_names.len() as i64, page1.len() as i64),
            ] {
                footer.push((3 << 4) | 12);
                footer.push((1 << 4) | 5);
                write_zigzag_i64(&mut footer, phys);
                footer.push((2 << 4) | 9);
                footer.push((1 << 4) | 8);
                write_str(&mut footer, name);
                footer.push((1 << 4) | 5);
                write_zigzag_i64(&mut footer, codec_id);
                footer.push((2 << 4) | 6);
                write_zigzag_i64(&mut footer, uncomp);
                footer.push((1 << 4) | 6);
                write_zigzag_i64(&mut footer, comp);
                footer.push((2 << 4) | 6);
                write_zigzag_i64(&mut footer, off);
                footer.push(0);
                footer.push(0);
            }
            footer.push(0);
            footer.push(0);
            file.extend_from_slice(&footer);
            file.extend_from_slice(&(footer.len() as u32).to_le_bytes());
            file.extend_from_slice(b"PAR1");
            file
        }

        let dir = tempfile::tempdir().unwrap();
        let cases: [(&str, i64, bool, Vec<u8>, &str); 3] = [
            ("snappy.parquet", 1, false, build_compressed_parquet(1, false, snappy_raw_literal), "SNAPPY"),
            (
                "gzip.parquet",
                2,
                false,
                build_compressed_parquet(2, false, |b| {
                    let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
                    enc.write_all(b).unwrap();
                    enc.finish().unwrap()
                }),
                "GZIP",
            ),
            ("zstd_v2.parquet", 6, true, build_compressed_parquet(6, true, zstd_raw_frame), "ZSTD"),
        ];

        for (fname, _cid, _v2, bytes, codec_name) in cases {
            let p = dir.path().join(fname);
            std::fs::write(&p, &bytes).unwrap();
            match build_preview(&p, &[]) {
                PreviewPayload::Spreadsheet { sheets, .. } => {
                    assert_eq!(sheets.len(), 2, "{fname} must produce Data + Schema sheets");
                    assert_eq!(sheets[0].name, "Data Preview");
                    assert_eq!(sheets[0].headers, vec!["id", "label"]);
                    assert_eq!(
                        sheets[0].rows,
                        vec![
                            vec!["10", "Alpha"],
                            vec!["20", "Beta"],
                            vec!["30", "Gamma"],
                        ]
                    );
                    assert_eq!(sheets[1].name, "Schema & Codecs");
                    assert_eq!(sheets[1].rows[0][4], codec_name);
                }
                other => panic!("expected Spreadsheet for {fname}, got {:?}", other),
            }
        }
    }

    #[cfg(windows)]
    fn mark_test_file_sparse(file: &File) {
        use std::os::windows::io::AsRawHandle;
        const FSCTL_SET_SPARSE: u32 = 0x0009_00C4;
        #[link(name = "kernel32")]
        extern "system" {
            fn DeviceIoControl(
                h_device: *mut core::ffi::c_void,
                dw_io_control_code: u32,
                lp_in_buffer: *const core::ffi::c_void,
                n_in_buffer_size: u32,
                lp_out_buffer: *mut core::ffi::c_void,
                n_out_buffer_size: u32,
                lp_bytes_returned: *mut u32,
                lp_overlapped: *mut core::ffi::c_void,
            ) -> i32;
        }
        let mut returned: u32 = 0;
        unsafe {
            let _ = DeviceIoControl(
                file.as_raw_handle(),
                FSCTL_SET_SPARSE,
                core::ptr::null(),
                0,
                core::ptr::null_mut(),
                0,
                &mut returned,
                core::ptr::null_mut(),
            );
        }
    }

    #[cfg(not(windows))]
    fn mark_test_file_sparse(_file: &File) {}

    #[test]
    fn phase4_4_5gb_sparse_virtual_hex_window_and_geometry_wireframes() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();

        // 1. 4.5 GiB sparse binary file -> O(1) virtual hex window @ 3.5 GiB
        let huge_bin = d.join("dump_4_5gb.bin");
        let jump_off: u64 = 3 * 1024 * 1024 * 1024 + 512 * 1024 * 1024;
        {
            let mut f = File::create(&huge_bin).unwrap();
            mark_test_file_sparse(&f);
            f.seek(SeekFrom::Start(jump_off)).unwrap();
            f.write_all(b"\x7FELF\x00\x00PeekSortVirtualHexSentinel_2026\x00\xDE\xAD\xBE\xEF")
                .unwrap();
            f.set_len(4 * 1024 * 1024 * 1024 + 512 * 1024 * 1024).unwrap();
        }
        let t0 = std::time::Instant::now();
        let hex_win = read_virtual_hex_window(&huge_bin, jump_off, 4096, 16)
            .expect("4.5 GiB hex window read");
        let sparse_limit_ms: u64 = if cfg!(windows) { 500 } else { 50 };
        assert!(
            t0.elapsed() < std::time::Duration::from_millis(sparse_limit_ms),
            "4.5 GiB hex read took {:?}",
            t0.elapsed()
        );
        assert!(hex_win.has_more_before);
        assert!(hex_win.has_more_after);
        assert_eq!(hex_win.bytes_per_row, 16);
        assert!(!hex_win.rows.is_empty());
        assert!(hex_win.shannon_entropy > 0.0 && hex_win.shannon_entropy <= 8.0);
        assert!(hex_win
            .extracted_strings
            .iter()
            .any(|s| s.contains("PeekSortVirtualHexSentinel_2026")));

        // 2. ASCII DXF -> build_preview returns GeometryWireframe with 2D segments
        let dxf_path = d.join("floorplan.dxf");
        let dxf = "0\nSECTION\n2\nENTITIES\n\
                   0\nLINE\n8\nWALLS\n10\n0.0\n20\n0.0\n11\n100.0\n21\n0.0\n\
                   0\nLINE\n8\nWALLS\n10\n100.0\n20\n0.0\n11\n100.0\n21\n80.0\n\
                   0\nCIRCLE\n8\nDOORS\n10\n50.0\n20\n40.0\n40\n15.0\n\
                   0\nENDSEC\n0\nEOF\n";
        std::fs::write(&dxf_path, dxf).unwrap();
        match build_preview(&dxf_path, &[]) {
            PreviewPayload::GeometryWireframe {
                format,
                entity_count,
                layer_count,
                bounding_box,
                preview_segments_2d,
                ..
            } => {
                assert!(format.contains("DXF"));
                assert!(entity_count.unwrap_or(0) >= 3);
                assert!(layer_count.unwrap_or(0) >= 2);
                assert!(bounding_box.is_some());
                assert!(!preview_segments_2d.is_empty());
            }
            other => panic!("expected GeometryWireframe for DXF, got {:?}", other),
        }

        // 3. G-Code -> build_preview returns GeometryWireframe with 2D segments & Z-layers
        let gcode_path = d.join("bracket.gcode");
        let gcode = "; PeekSort G-Code QA\nG21\nG90\n\
                     G0 X0 Y0 Z0.2\nG1 X50 Y0 E1.0\nG1 X50 Y30 E2.0\nG1 X0 Y30 E3.0\nG1 X0 Y0 E4.0\n\
                     G0 Z0.4\nG1 X50 Y0 E5.0\nG1 X50 Y30 E6.0\n";
        std::fs::write(&gcode_path, gcode).unwrap();
        match build_preview(&gcode_path, &[]) {
            PreviewPayload::GeometryWireframe {
                format,
                layer_count,
                preview_segments_2d,
                ..
            } => {
                assert!(format.contains("G-Code") || format.contains("GCODE"));
                assert!(layer_count.unwrap_or(0) >= 2);
                assert!(!preview_segments_2d.is_empty());
            }
            other => panic!("expected GeometryWireframe for GCODE, got {:?}", other),
        }

        // 4. Binary STL -> build_geometry_wireframe_preview returns GeometryWireframe with 2D segments
        let stl_path = d.join("prism.stl");
        {
            let mut stl = vec![0u8; 84 + 50];
            stl[80..84].copy_from_slice(&1u32.to_le_bytes());
            // Triangle vertices: (0,0,0), (10,0,0), (0,10,5)
            let v1 = [0.0f32, 0.0, 0.0];
            let v2 = [10.0f32, 0.0, 0.0];
            let v3 = [0.0f32, 10.0, 5.0];
            let mut off = 84 + 12;
            for v in [v1, v2, v3] {
                for c in v {
                    stl[off..off + 4].copy_from_slice(&c.to_le_bytes());
                    off += 4;
                }
            }
            std::fs::write(&stl_path, &stl).unwrap();
        }
        match build_geometry_wireframe_preview(&stl_path) {
            Some(PreviewPayload::GeometryWireframe {
                format,
                face_count,
                bounding_box,
                preview_segments_2d,
                ..
            }) => {
                assert!(format.contains("STL"));
                assert_eq!(face_count, Some(1));
                assert!(bounding_box.is_some());
                assert!(!preview_segments_2d.is_empty());
            }
            other => panic!("expected GeometryWireframe for STL, got {:?}", other),
        }
    }

    #[test]
    fn default_sandboxed_worker_routing_and_in_process_fallback_produce_identical_previews() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();

        // 1. GGUF v3 fixture
        let gguf_path = d.join("routed_model.gguf");
        {
            let mut buf = Vec::new();
            buf.extend_from_slice(b"GGUF");
            buf.extend_from_slice(&3u32.to_le_bytes());
            buf.extend_from_slice(&128u64.to_le_bytes());
            buf.extend_from_slice(&1u64.to_le_bytes());
            let k = b"general.architecture";
            buf.extend_from_slice(&(k.len() as u64).to_le_bytes());
            buf.extend_from_slice(k);
            buf.extend_from_slice(&8u32.to_le_bytes());
            let v = b"qwen2";
            buf.extend_from_slice(&(v.len() as u64).to_le_bytes());
            buf.extend_from_slice(v);
            std::fs::write(&gguf_path, &buf).unwrap();
        }

        // 2. ASCII DXF fixture
        let dxf_path = d.join("routed_part.dxf");
        std::fs::write(
            &dxf_path,
            "0\nSECTION\n2\nENTITIES\n0\nLINE\n8\nOUTLINE\n10\n0\n20\n0\n11\n50\n21\n25\n0\nENDSEC\n0\nEOF\n",
        )
        .unwrap();

        // When worker binary exists (in monorepo), `build_preview` routes through the out-of-process worker by default
        assert!(platform::worker_sandbox::SandboxedPreviewWorker::is_worker_binary_available());

        let routed_gguf = build_preview(&gguf_path, &[]);
        let inproc_gguf = build_core_preview_in_process(&gguf_path, "gguf", true)
            .expect("in-process GGUF fallback must succeed");
        assert!(
            platform::worker_sandbox::shared_worker_spawn_count() >= 1,
            "default build_preview must route through shared sandboxed worker when available"
        );
        match (&routed_gguf, &inproc_gguf) {
            (
                PreviewPayload::InfoCard { card: c1, .. },
                PreviewPayload::InfoCard { card: c2, .. },
            ) => {
                assert_eq!(c1.badge, "GGUF");
                assert_eq!(c1.badge, c2.badge);
                assert_eq!(c1.fields.len(), c2.fields.len());
            }
            other => panic!("GGUF routed vs in-process mismatch: {:?}", other),
        }

        let routed_dxf = build_preview(&dxf_path, &[]);
        let inproc_dxf = build_core_preview_in_process(&dxf_path, "dxf", true)
            .expect("in-process DXF fallback must succeed");
        match (&routed_dxf, &inproc_dxf) {
            (
                PreviewPayload::GeometryWireframe {
                    preview_segments_2d: s1,
                    entity_count: e1,
                    ..
                },
                PreviewPayload::GeometryWireframe {
                    preview_segments_2d: s2,
                    entity_count: e2,
                    ..
                },
            ) => {
                assert!(!s1.is_empty());
                assert_eq!(s1.len(), s2.len());
                assert_eq!(e1, e2);
            }
            other => panic!("DXF routed vs in-process mismatch: {:?}", other),
        }

        // Verify crash recovery honors safe L4 InfoCard fallback (does NOT drop to None)
        let bin = platform::worker_sandbox::SandboxedPreviewWorker::resolve_worker_binary().unwrap();
        let mut isolated = platform::worker_sandbox::SandboxedPreviewWorker::new(
            &bin,
            peeksort_preview_core::DEFAULT_WORKER_TIMEOUT,
            platform::worker_sandbox::DEFAULT_SANDBOX_MEMORY_LIMIT_MB,
        );
        let crash = isolated.trigger_crash_with_fallback(Some(&dxf_path));
        assert!(crash.recovered_from.is_some());
        let l4_payload =
            convert_core_preview_result(&dxf_path, "dxf", crash.result, false, true);
        assert!(
            matches!(l4_payload, Some(PreviewPayload::InfoCard { .. })),
            "worker crash must map to guaranteed L4 InfoCard fallback"
        );
        isolated.shutdown();
    }
}
