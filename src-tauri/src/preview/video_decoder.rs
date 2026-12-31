use crate::models::{VideoFallbackResult, VideoKeyframe};
use base64::Engine;
#[cfg(any(windows, test))]
use image::codecs::jpeg::JpegEncoder;
#[cfg(any(windows, test))]
use image::imageops::FilterType;
#[cfg(any(windows, test))]
use image::{ExtendedColorType, RgbImage};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, VecDeque};
use std::ffi::OsStr;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, UNIX_EPOCH};

/// Maximum pixel width for extracted storyboard keyframes (keeps base64 payloads crisp and lightweight).
#[cfg(any(windows, test))]
const MAX_KEYFRAME_WIDTH: u32 = 640;
/// Maximum raw JPEG bytes accepted from FFmpeg `pipe:1` per keyframe.
const MAX_KEYFRAME_BYTES: usize = 4 * 1024 * 1024;
/// Maximum number of transcoded proxy files retained per session.
const MAX_PROXY_SLOTS_PER_SESSION: usize = 2;
/// Temp root folder name under `std::env::temp_dir()`.
const VIDEO_PREVIEW_TEMP_ROOT: &str = "PeekSortVideoPreview";
/// Strict O(1) probe budget for huge MKV/AVI/MXF/FLV/WMV containers (Phase 3 <= 800 ms SLA).
pub const VIDEO_PROBE_TIMEOUT: Duration = Duration::from_millis(800);
/// Strict first-frame extraction budget so initial playback fallback never stalls the worker pool.
pub const VIDEO_FIRST_FRAME_TIMEOUT: Duration = Duration::from_millis(800);
/// Per-keyframe extraction timeout for storyboard thumbnails.
const VIDEO_KEYFRAME_TIMEOUT: Duration = Duration::from_millis(1200);
/// Total storyboard extraction budget across all sampled timestamps.
const VIDEO_BATCH_BUDGET: Duration = Duration::from_millis(2500);
/// Maximum transcode wall-clock budget for on-demand playable proxy clips.
const VIDEO_PROXY_TRANSCODE_TIMEOUT: Duration = Duration::from_secs(30);

/// Returns a bounded proxy preview duration (in seconds) scaled to file size so 10GB+ containers
/// generate a fast playable preview clip without attempting a full-file transcode.
pub fn bounded_proxy_clip_seconds(file_size_bytes: u64) -> &'static str {
    const MB_512: u64 = 512 * 1024 * 1024;
    const GB_2: u64 = 2 * 1024 * 1024 * 1024;
    if file_size_bytes > GB_2 {
        "15"
    } else if file_size_bytes > MB_512 {
        "30"
    } else {
        "60"
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
struct ProbedVideoMeta {
    duration_seconds: f64,
    width: Option<u32>,
    height: Option<u32>,
    codec_name: Option<String>,
}

// MARK: - Public Entry Points

/// Tiered keyframe & metadata extraction for videos unsupported by WebView2 `<video>`:
/// 1. Windows Media Foundation (`IMFSourceReader`, zero external deps) on Windows
/// 2. Local `ffmpeg` / `ffprobe` (in-memory MJPEG pipe, zero temp files for keyframes)
/// 3. Graceful `"shell"` fallback so UI displays the Windows Shell thumbnail without errors
pub fn extract_video_keyframes(path: &Path, count: usize) -> VideoFallbackResult {
    let target_count = count.clamp(1, 12);
    let ffmpeg_path = find_ffmpeg_binary();
    let ffmpeg_available = ffmpeg_path.is_some();

    if !path.is_file() {
        return VideoFallbackResult {
            duration_seconds: 0.0,
            width: None,
            height: None,
            codec_name: None,
            decoder_backend: "shell".into(),
            keyframes: vec![],
            playable_proxy_path: None,
            ffmpeg_available,
        };
    }

    // Backend 1: Windows Media Foundation (zero external binary dependency)
    #[cfg(windows)]
    {
        if let Some(mut mf_result) = extract_with_media_foundation(path, target_count) {
            mf_result.ffmpeg_available = ffmpeg_available;
            if !mf_result.keyframes.is_empty() {
                return mf_result;
            }
        }
    }

    // Backend 2: Local FFmpeg / FFprobe (supports MKV, FLV, RMVB, MTS/M2TS, AVI, WMV, MPG, 3GP, HEVC, VP9, AV1)
    let mut best_meta = ProbedVideoMeta::default();
    if let Some(ffmpeg_bin) = ffmpeg_path {
        let ffprobe_bin = find_ffprobe_binary();
        // Fast single-frame path (`count == 1`) skips heavy ffprobe + multi-seek so 1st frame shows in < 400 ms!
        if target_count == 1 {
            if let Some(data_url) = extract_ffmpeg_keyframe(ffmpeg_bin, path, 0.5)
                .or_else(|| extract_ffmpeg_keyframe_first_frame(ffmpeg_bin, path))
            {
                return VideoFallbackResult {
                    duration_seconds: 0.0,
                    width: None,
                    height: None,
                    codec_name: None,
                    decoder_backend: "ffmpeg".into(),
                    keyframes: vec![VideoKeyframe {
                        id: 0,
                        timestamp_seconds: 0.5,
                        data_url,
                    }],
                    playable_proxy_path: None,
                    ffmpeg_available: true,
                };
            }
        }
        let meta = probe_video_with_ffmpeg(path, ffmpeg_bin, ffprobe_bin);
        let timestamps = sample_timestamps(meta.duration_seconds, target_count);
        let mut keyframes = Vec::with_capacity(timestamps.len());
        let batch_started = Instant::now();
        let mut consecutive_failures = 0usize;

        for (idx, ts) in timestamps.iter().copied().enumerate() {
            // Hard wall-clock budget + fast fail on broken/unseekable containers so 10GB videos never stall
            if batch_started.elapsed() >= VIDEO_BATCH_BUDGET {
                break;
            }
            if let Some(data_url) = extract_ffmpeg_keyframe(ffmpeg_bin, path, ts) {
                consecutive_failures = 0;
                keyframes.push(VideoKeyframe {
                    id: idx,
                    timestamp_seconds: ts,
                    data_url,
                });
            } else {
                consecutive_failures += 1;
                if consecutive_failures >= 2 && keyframes.is_empty() {
                    break;
                }
            }
        }

        // If fast input-seek failed on every timestamp (e.g., broken index in RMVB/MPG), try decoding frame 0
        if keyframes.is_empty() {
            if let Some(data_url) = extract_ffmpeg_keyframe_first_frame(ffmpeg_bin, path) {
                keyframes.push(VideoKeyframe {
                    id: 0,
                    timestamp_seconds: 0.0,
                    data_url,
                });
            }
        }

        if !keyframes.is_empty() {
            return VideoFallbackResult {
                duration_seconds: meta.duration_seconds,
                width: meta.width,
                height: meta.height,
                codec_name: meta.codec_name,
                decoder_backend: "ffmpeg".into(),
                keyframes,
                playable_proxy_path: None,
                ffmpeg_available: true,
            };
        }
        best_meta = meta;
    }

    // Backend 3: Graceful Shell Fallback
    VideoFallbackResult {
        duration_seconds: best_meta.duration_seconds,
        width: best_meta.width,
        height: best_meta.height,
        codec_name: best_meta.codec_name,
        decoder_backend: "shell".into(),
        keyframes: vec![],
        playable_proxy_path: None,
        ffmpeg_available,
    }
}

/// On-demand fast playable MP4 proxy (up to first 60s, H.264/AAC `yuv420p` `+faststart`)
/// written into a session-isolated 2-slot temporary directory under `%TEMP%/PeekSortVideoPreview/`.
pub fn transcode_video_preview(path: &Path, session_id: &str) -> Result<String, String> {
    if !path.is_file() {
        return Err("ERR:FILE_NOT_FOUND".into());
    }
    let ffmpeg_bin = find_ffmpeg_binary()
        .ok_or_else(|| "FFmpeg is not installed on this device".to_string())?;

    let dir = video_preview_temp_dir(session_id);
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("Failed creating video preview temp directory: {e}"))?;

    let cache_key = compute_proxy_cache_key(path);
    let final_path = dir.join(format!("proxy-{cache_key}.mp4"));

    // Reuse existing cached proxy for the same file within this session
    if final_path.is_file() && final_path.metadata().map(|m| m.len() > 1024).unwrap_or(false) {
        register_video_temp_slot(session_id, &final_path);
        return Ok(final_path.to_string_lossy().to_string());
    }

    let part_path = dir.join(format!(
        "proxy-{cache_key}-{}.part.mp4",
        uuid::Uuid::new_v4().simple()
    ));
    let _ = std::fs::remove_file(&part_path);

    let file_size_bytes = path.metadata().map(|m| m.len()).unwrap_or(0);
    let clip_secs = bounded_proxy_clip_seconds(file_size_bytes);
    let args: [&OsStr; 29] = [
        OsStr::new("-hide_banner"),
        OsStr::new("-loglevel"),
        OsStr::new("error"),
        OsStr::new("-probesize"),
        OsStr::new("2097152"),
        OsStr::new("-analyzeduration"),
        OsStr::new("2000000"),
        OsStr::new("-y"),
        OsStr::new("-i"),
        path.as_os_str(),
        OsStr::new("-t"),
        OsStr::new(clip_secs),
        OsStr::new("-map"),
        OsStr::new("0:V:0"),
        OsStr::new("-map"),
        OsStr::new("0:a:0?"),
        OsStr::new("-c:v"),
        OsStr::new("libx264"),
        OsStr::new("-preset"),
        OsStr::new("ultrafast"),
        OsStr::new("-crf"),
        OsStr::new("26"),
        OsStr::new("-pix_fmt"),
        OsStr::new("yuv420p"),
        OsStr::new("-vf"),
        OsStr::new("scale='trunc(min(960,iw)/2)*2':-2"),
        OsStr::new("-c:a"),
        OsStr::new("aac"),
        OsStr::new("-b:a"),
    ];
    let mut full_args: Vec<&OsStr> = Vec::with_capacity(36);
    full_args.extend_from_slice(&args);
    full_args.extend_from_slice(&[
        OsStr::new("128k"),
        OsStr::new("-movflags"),
        OsStr::new("+faststart"),
        OsStr::new("-f"),
        OsStr::new("mp4"),
        part_path.as_os_str(),
    ]);

    let output = run_hidden_command_with_timeout(ffmpeg_bin, &full_args, VIDEO_PROXY_TRANSCODE_TIMEOUT)
        .map_err(|e| {
            let _ = std::fs::remove_file(&part_path);
            format!("FFmpeg launch failed: {e}")
        })?;

    if !output.status.success() || !part_path.is_file() {
        let _ = std::fs::remove_file(&part_path);
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            "Quick playback transcode failed".into()
        } else {
            format!("Quick playback transcode failed: {stderr}")
        });
    }

    if final_path.exists() {
        let _ = std::fs::remove_file(&final_path);
    }
    std::fs::rename(&part_path, &final_path).map_err(|e| {
        let _ = std::fs::remove_file(&part_path);
        format!("Failed finalizing video proxy: {e}")
    })?;

    register_video_temp_slot(session_id, &final_path);
    Ok(final_path.to_string_lossy().to_string())
}

/// Remove temporary transcoded proxy files for one session or all PeekSort video preview sessions.
pub fn cleanup_video_preview_temp(session_id: Option<&str>) {
    let slots = video_temp_slots();
    {
        let mut guard = slots.lock().unwrap_or_else(|e| e.into_inner());
        match session_id {
            Some(id) => {
                guard.remove(&sanitize_session_id(id));
            }
            None => {
                guard.clear();
            }
        }
    }

    match session_id {
        Some(id) => {
            let dir = video_preview_temp_dir(id);
            let _ = std::fs::remove_dir_all(dir);
        }
        None => {
            let root = std::env::temp_dir().join(VIDEO_PREVIEW_TEMP_ROOT);
            let _ = std::fs::remove_dir_all(root);
        }
    }
}

/// Returns whether a usable local `ffmpeg` binary was detected.
pub fn is_ffmpeg_available() -> bool {
    find_ffmpeg_binary().is_some()
}

// MARK: - Timestamp Sampling

/// Compute `count` evenly-spaced keyframe timestamps in seconds inside `(0, duration)`.
/// Avoids pure-black 0.00s frames when duration is known, and deduplicates tightly packed points
/// on very short clips.
pub fn sample_timestamps(duration_seconds: f64, count: usize) -> Vec<f64> {
    if count == 0 {
        return vec![];
    }
    if !duration_seconds.is_finite() || duration_seconds <= 0.15 {
        return vec![0.0];
    }
    if duration_seconds < 0.6 {
        return vec![(duration_seconds * 0.25).max(0.0)];
    }

    let clamped_count = count.clamp(1, 12);
    let step = duration_seconds / clamped_count as f64;
    let max_ts = (duration_seconds - 0.05).max(0.0);
    let mut out: Vec<f64> = Vec::with_capacity(clamped_count);

    for i in 0..clamped_count {
        let ts = (i as f64 * step + step * 0.15).clamp(0.0, max_ts);
        if let Some(&prev) = out.last() {
            if (ts - prev).abs() < 0.05 {
                continue;
            }
        }
        out.push(ts);
    }

    if out.is_empty() {
        out.push(0.0);
    }
    out
}

// MARK: - Ephemeral 2-Slot Temp Tracker (Matches `ArchiveTempDirectoryManager`)

fn sanitize_session_id(session_id: &str) -> String {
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

pub fn video_preview_temp_dir(session_id: &str) -> PathBuf {
    std::env::temp_dir()
        .join(VIDEO_PREVIEW_TEMP_ROOT)
        .join(sanitize_session_id(session_id))
}

fn video_temp_slots() -> &'static Mutex<HashMap<String, VecDeque<PathBuf>>> {
    static SLOTS: OnceLock<Mutex<HashMap<String, VecDeque<PathBuf>>>> = OnceLock::new();
    SLOTS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn register_video_temp_slot(session_id: &str, temp_path: &Path) {
    let key = sanitize_session_id(session_id);
    let mut guard = video_temp_slots().lock().unwrap_or_else(|e| e.into_inner());
    // Prevent unbounded session map growth if callers forget to clean up old sessions
    if guard.len() > 64 && !guard.contains_key(&key) {
        if let Some(oldest_key) = guard.keys().next().cloned() {
            if let Some(old_queue) = guard.remove(&oldest_key) {
                for p in old_queue {
                    let _ = std::fs::remove_file(p);
                }
            }
        }
    }
    let queue = guard.entry(key).or_default();
    if let Some(pos) = queue.iter().position(|p| p == temp_path) {
        if let Some(existing) = queue.remove(pos) {
            queue.push_back(existing);
        }
        return;
    }
    queue.push_back(temp_path.to_path_buf());
    while queue.len() > MAX_PROXY_SLOTS_PER_SESSION {
        if let Some(old) = queue.pop_front() {
            let _ = std::fs::remove_file(old);
        }
    }
}

fn compute_proxy_cache_key(path: &Path) -> String {
    let mut hasher = Sha256::new();
    hasher.update(path.to_string_lossy().as_bytes());
    if let Ok(meta) = path.metadata() {
        hasher.update(meta.len().to_le_bytes());
        if let Ok(mtime) = meta.modified() {
            if let Ok(dur) = mtime.duration_since(UNIX_EPOCH) {
                hasher.update(dur.as_secs().to_le_bytes());
            }
        }
    }
    let digest = hasher.finalize();
    hex::encode(&digest[..8])
}

// MARK: - RGB32 / BGRX Frame Encoding (Shared Helper, Unit-Tested Cross-Platform)

/// Convert an uncompressed Windows RGB32 (BGRX, 4 bytes/pixel) frame buffer into a downscaled
/// JPEG `data:image/jpeg;base64,...` data URL. Supports both top-down (`stride > 0`) and
/// bottom-up (`stride < 0`) scanline layouts.
#[cfg(any(windows, test))]
fn encode_bgrx_frame_to_jpeg_data_url(
    raw: &[u8],
    width: u32,
    height: u32,
    stride: i32,
    scanline0_is_top: bool,
) -> Option<String> {
    encode_bgrx_frame_to_jpeg_data_url_with_transform(
        raw,
        width,
        height,
        stride,
        scanline0_is_top,
        None,
        0,
    )
}

#[cfg(any(windows, test))]
fn encode_bgrx_frame_to_jpeg_data_url_with_transform(
    raw: &[u8],
    width: u32,
    height: u32,
    stride: i32,
    scanline0_is_top: bool,
    crop: Option<(u32, u32, u32, u32)>,
    rotation_deg: u32,
) -> Option<String> {
    if width == 0 || height == 0 || width > 16_384 || height > 16_384 {
        return None;
    }
    let abs_stride = stride.unsigned_abs() as usize;
    let row_bytes = (width as usize).checked_mul(4)?;
    if abs_stride < row_bytes {
        return None;
    }
    let min_required = abs_stride
        .checked_mul((height as usize).saturating_sub(1))?
        .checked_add(row_bytes)?;
    if raw.len() < min_required {
        return None;
    }

    let mut rgb = Vec::with_capacity((width as usize).checked_mul(height as usize)?.checked_mul(3)?);
    let bottom_up = stride < 0 && !scanline0_is_top;

    for y in 0..height as usize {
        let src_y = if bottom_up {
            (height as usize - 1) - y
        } else {
            y
        };
        let row_start = src_y * abs_stride;
        let row = &raw[row_start..row_start + row_bytes];
        for px in row.chunks_exact(4) {
            // MFVideoFormat_RGB32 is B, G, R, X in little-endian memory order
            rgb.push(px[2]);
            rgb.push(px[1]);
            rgb.push(px[0]);
        }
    }

    encode_rgb_image_to_jpeg_data_url(RgbImage::from_raw(width, height, rgb)?, crop, rotation_deg)
}

/// Crop (Display Aperture), rotate (`MF_MT_VIDEO_ROTATION`), downscale, and JPEG-encode an RGB frame.
#[cfg(any(windows, test))]
fn encode_rgb_image_to_jpeg_data_url(
    mut img: RgbImage,
    crop: Option<(u32, u32, u32, u32)>,
    rotation_deg: u32,
) -> Option<String> {
    if let Some((ox, oy, cw, ch)) = crop {
        if cw >= 16 && ch >= 16 && ox < img.width() && oy < img.height() {
            let safe_w = cw.min(img.width() - ox);
            let safe_h = ch.min(img.height() - oy);
            if safe_w > 0 && safe_h > 0 && (ox > 0 || oy > 0 || safe_w < img.width() || safe_h < img.height()) {
                img = image::imageops::crop_imm(&img, ox, oy, safe_w, safe_h).to_image();
            }
        }
    }

    img = match rotation_deg % 360 {
        90 => image::imageops::rotate90(&img),
        180 => image::imageops::rotate180(&img),
        270 => image::imageops::rotate270(&img),
        _ => img,
    };

    let final_img = if img.width() > MAX_KEYFRAME_WIDTH {
        let target_w = MAX_KEYFRAME_WIDTH;
        let target_h = ((img.height() as f64 * (target_w as f64 / img.width() as f64)).round() as u32).max(2);
        image::imageops::resize(&img, target_w, target_h, FilterType::Triangle)
    } else {
        img
    };

    let mut jpeg_buf = Vec::with_capacity(32 * 1024);
    JpegEncoder::new_with_quality(&mut jpeg_buf, 78)
        .encode(
            final_img.as_raw(),
            final_img.width(),
            final_img.height(),
            ExtendedColorType::Rgb8,
        )
        .ok()?;

    Some(format!(
        "data:image/jpeg;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(&jpeg_buf)
    ))
}

/// Safe bounds-checked extractor for 2D surfaces locked via `IMF2DBuffer::Lock2D` / `Lock2DSize`,
/// where `scanline0` points to the TOP scanline and `pitch` is signed (`< 0` for bottom-up RGB32).
#[cfg(any(windows, test))]
fn extract_rgb_from_2d_scanline0(
    buf_base: &[u8],
    scanline0_offset: usize,
    pitch: i32,
    width: u32,
    height: u32,
) -> Option<RgbImage> {
    if width == 0 || height == 0 || width > 8192 || height > 8192 {
        return None;
    }
    let row_bytes = (width as usize).checked_mul(4)?;
    let abs_pitch = pitch.unsigned_abs() as usize;
    if abs_pitch < row_bytes {
        return None;
    }
    let mut rgb = Vec::with_capacity((width as usize).checked_mul(height as usize)?.checked_mul(3)?);
    let pitch_isize = pitch as isize;
    let scanline0_isize = isize::try_from(scanline0_offset).ok()?;
    let base_len = buf_base.len();

    for y in 0..height as usize {
        let y_isize = isize::try_from(y).ok()?;
        let row_off_signed = scanline0_isize.checked_add(y_isize.checked_mul(pitch_isize)?)?;
        if row_off_signed < 0 {
            return None;
        }
        let row_start = row_off_signed as usize;
        let row_end = row_start.checked_add(row_bytes)?;
        if row_end > base_len {
            return None;
        }
        let row = &buf_base[row_start..row_end];
        for px in row.chunks_exact(4) {
            rgb.push(px[2]);
            rgb.push(px[1]);
            rgb.push(px[0]);
        }
    }
    RgbImage::from_raw(width, height, rgb)
}

// MARK: - Backend 1: Windows Media Foundation `IMFSourceReader`

#[cfg(windows)]
fn extract_with_media_foundation(path: &Path, count: usize) -> Option<VideoFallbackResult> {
    use windows::core::{Interface, GUID, PCWSTR, PROPVARIANT};
    use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
    use windows::Win32::Media::MediaFoundation::{
        IMF2DBuffer, IMF2DBuffer2, IMFAttributes, IMFMediaBuffer, IMFMediaType, IMFSample,
        IMFSourceReader, MF2DBuffer_LockFlags_Read, MFCreateAttributes, MFCreateMediaType,
        MFCreateSourceReaderFromURL, MFGetStrideForBitmapInfoHeader, MFMediaType_Video,
        MFShutdown, MFStartup, MFVideoArea, MFVideoFormat_AV1, MFVideoFormat_H264,
        MFVideoFormat_H265, MFVideoFormat_HEVC, MFVideoFormat_MJPG, MFVideoFormat_MP4V,
        MFVideoFormat_MPEG2, MFVideoFormat_RGB32, MFVideoFormat_VP80, MFVideoFormat_VP90,
        MFVideoFormat_WMV3, MFVideoFormat_WVC1, MFSTARTUP_LITE, MF_MT_DEFAULT_STRIDE,
        MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE, MF_MT_MINIMUM_DISPLAY_APERTURE, MF_MT_SUBTYPE,
        MF_MT_VIDEO_ROTATION, MF_PD_DURATION, MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED,
        MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READERF_STREAMTICK,
        MF_SOURCE_READER_ALL_STREAMS, MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING,
        MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_SOURCE_READER_MEDIASOURCE, MF_VERSION,
    };
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe {
                    CoUninitialize();
                }
            }
        }
    }

    struct MfGuard;
    impl Drop for MfGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = MFShutdown();
            }
        }
    }

    fn unpack_frame_size(mt: &IMFMediaType) -> Option<(u32, u32)> {
        let packed = unsafe { mt.GetUINT64(&MF_MT_FRAME_SIZE).ok()? };
        let w = (packed >> 32) as u32;
        let h = (packed & 0xFFFF_FFFF) as u32;
        if w > 0 && h > 0 {
            Some((w, h))
        } else {
            None
        }
    }

    fn mf_subtype_to_codec_name(subtype: GUID) -> Option<String> {
        if subtype == MFVideoFormat_H264 {
            return Some("H.264".into());
        }
        if subtype == MFVideoFormat_HEVC || subtype == MFVideoFormat_H265 {
            return Some("HEVC".into());
        }
        if subtype == MFVideoFormat_VP90 {
            return Some("VP9".into());
        }
        if subtype == MFVideoFormat_VP80 {
            return Some("VP8".into());
        }
        if subtype == MFVideoFormat_AV1 {
            return Some("AV1".into());
        }
        if subtype == MFVideoFormat_WMV3 {
            return Some("WMV3".into());
        }
        if subtype == MFVideoFormat_WVC1 {
            return Some("VC-1".into());
        }
        if subtype == MFVideoFormat_MPEG2 {
            return Some("MPEG-2".into());
        }
        if subtype == MFVideoFormat_MP4V {
            return Some("MPEG-4".into());
        }
        if subtype == MFVideoFormat_MJPG {
            return Some("MJPEG".into());
        }
        // Fallback: decode FourCC stored in `data1` (little-endian ASCII)
        let bytes = subtype.data1.to_le_bytes();
        if bytes.iter().all(|b| b.is_ascii_alphanumeric() || *b == b' ') {
            let fourcc = String::from_utf8_lossy(&bytes).trim().to_string();
            if !fourcc.is_empty() {
                return Some(normalize_codec_name(&fourcc));
            }
        }
        None
    }

    fn unpack_display_aperture(mt: &IMFMediaType) -> Option<(u32, u32, u32, u32)> {
        let mut raw = [0u8; std::mem::size_of::<MFVideoArea>()];
        unsafe { mt.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, &mut raw, None).ok()? };
        let area: MFVideoArea = unsafe { std::ptr::read_unaligned(raw.as_ptr() as *const MFVideoArea) };
        if area.Area.cx > 0 && area.Area.cy > 0 && area.OffsetX.value >= 0 && area.OffsetY.value >= 0 {
            Some((
                area.OffsetX.value as u32,
                area.OffsetY.value as u32,
                area.Area.cx as u32,
                area.Area.cy as u32,
            ))
        } else {
            None
        }
    }

    fn resolve_rgb32_stride(mt: &IMFMediaType, width: u32) -> i32 {
        unsafe {
            if let Ok(v) = mt.GetUINT32(&MF_MT_DEFAULT_STRIDE) {
                let s = v as i32;
                if s != 0 {
                    return s;
                }
            }
            if let Ok(s) = MFGetStrideForBitmapInfoHeader(MFVideoFormat_RGB32.data1, width) {
                if s != 0 {
                    return s;
                }
            }
        }
        // Standard RGB32 DIB default is bottom-up (-width * 4)
        -((width.min(16_384) as i32).saturating_mul(4))
    }

    fn decode_mf_sample_to_jpeg(
        sample: &IMFSample,
        width: u32,
        height: u32,
        default_stride: i32,
        crop: Option<(u32, u32, u32, u32)>,
        rotation_deg: u32,
    ) -> Option<String> {
        if width == 0 || height == 0 || width > 8192 || height > 8192 {
            return None;
        }
        let row_bytes = (width as usize).checked_mul(4)?;
        let buffer: IMFMediaBuffer = unsafe { sample.ConvertToContiguousBuffer().ok()? };

        // 1. Prefer IMF2DBuffer2::Lock2DSize (returns true signed pitch + explicit memory bounds)
        if let Ok(buf2d2) = buffer.cast::<IMF2DBuffer2>() {
            struct Unlock2D2Guard<'a>(&'a IMF2DBuffer2);
            impl Drop for Unlock2D2Guard<'_> {
                fn drop(&mut self) {
                    unsafe {
                        let _ = self.0.Unlock2D();
                    }
                }
            }

            let mut scanline0: *mut u8 = std::ptr::null_mut();
            let mut pitch: i32 = 0;
            let mut buf_start: *mut u8 = std::ptr::null_mut();
            let mut buf_len: u32 = 0;
            if unsafe {
                buf2d2.Lock2DSize(
                    MF2DBuffer_LockFlags_Read,
                    &mut scanline0,
                    &mut pitch,
                    &mut buf_start,
                    &mut buf_len,
                )
            }
            .is_ok()
            {
                let _guard = Unlock2D2Guard(&buf2d2);
                if !scanline0.is_null() && !buf_start.is_null() && buf_len > 0 && pitch != 0 {
                    let base_addr = buf_start as usize;
                    let s0_addr = scanline0 as usize;
                    let total_len = buf_len as usize;
                    if s0_addr >= base_addr && s0_addr < base_addr.saturating_add(total_len) {
                        let raw_slice = unsafe { std::slice::from_raw_parts(buf_start, total_len) };
                        if let Some(rgb_img) = extract_rgb_from_2d_scanline0(
                            raw_slice,
                            s0_addr - base_addr,
                            pitch,
                            width,
                            height,
                        ) {
                            return encode_rgb_image_to_jpeg_data_url(rgb_img, crop, rotation_deg);
                        }
                    }
                }
            }
        }

        // 2. Fallback: IMF2DBuffer::Lock2D (gives true scanline0 + signed lPitch directly)
        if let Ok(buf2d) = buffer.cast::<IMF2DBuffer>() {
            struct Unlock2DGuard<'a>(&'a IMF2DBuffer);
            impl Drop for Unlock2DGuard<'_> {
                fn drop(&mut self) {
                    unsafe {
                        let _ = self.0.Unlock2D();
                    }
                }
            }

            let mut scanline0: *mut u8 = std::ptr::null_mut();
            let mut pitch: i32 = 0;
            if unsafe { buf2d.Lock2D(&mut scanline0, &mut pitch) }.is_ok() {
                let _guard = Unlock2DGuard(&buf2d);
                let abs_pitch = pitch.unsigned_abs() as usize;
                let min_contig = row_bytes.checked_mul(height as usize)?;
                let contig_ok = unsafe { buf2d.GetContiguousLength() }
                    .map(|len| (len as usize) >= min_contig)
                    .unwrap_or(false);
                let max_neg_span = (height as usize)
                    .saturating_sub(1)
                    .saturating_mul(abs_pitch);
                let ptr_range_ok = if pitch < 0 {
                    (scanline0 as usize) >= max_neg_span
                } else {
                    (scanline0 as usize)
                        .checked_add(max_neg_span)
                        .and_then(|e| e.checked_add(row_bytes))
                        .is_some()
                };
                if !scanline0.is_null()
                    && pitch != 0
                    && contig_ok
                    && abs_pitch >= row_bytes
                    && abs_pitch <= 128 * 1024
                    && ptr_range_ok
                {
                    let mut rgb = Vec::with_capacity(
                        (width as usize).checked_mul(height as usize)?.checked_mul(3)?,
                    );
                    let pitch_isize = pitch as isize;
                    for y in 0..height as usize {
                        let byte_off = (y as isize).checked_mul(pitch_isize)?;
                        let row_ptr = unsafe { scanline0.offset(byte_off) };
                        let row = unsafe { std::slice::from_raw_parts(row_ptr, row_bytes) };
                        for px in row.chunks_exact(4) {
                            rgb.push(px[2]);
                            rgb.push(px[1]);
                            rgb.push(px[0]);
                        }
                    }
                    if let Some(rgb_img) = RgbImage::from_raw(width, height, rgb) {
                        return encode_rgb_image_to_jpeg_data_url(rgb_img, crop, rotation_deg);
                    }
                }
            }
        }

        // 3. Fallback: 1D IMFMediaBuffer::Lock (explicit `current_len` bounds checked in encoder)
        struct Unlock1DGuard<'a>(&'a IMFMediaBuffer);
        impl Drop for Unlock1DGuard<'_> {
            fn drop(&mut self) {
                unsafe {
                    let _ = self.0.Unlock();
                }
            }
        }

        let mut ptr: *mut u8 = std::ptr::null_mut();
        let mut current_len: u32 = 0;
        unsafe { buffer.Lock(&mut ptr, None, Some(&mut current_len)).ok()? };
        if ptr.is_null() || current_len == 0 {
            unsafe {
                let _ = buffer.Unlock();
            }
            return None;
        }
        let _unlock = Unlock1DGuard(&buffer);
        let raw = unsafe { std::slice::from_raw_parts(ptr, current_len as usize) };
        let stride = if default_stride != 0 {
            default_stride
        } else {
            -((width.min(16_384) as i32).saturating_mul(4))
        };
        encode_bgrx_frame_to_jpeg_data_url_with_transform(
            raw,
            width,
            height,
            stride,
            false,
            crop,
            rotation_deg,
        )
    }

    // Lossless UTF-16 encoding via OsStrExt (handles arbitrary non-ASCII / CJK / emoji Windows paths)
    let wide: Vec<u16> = {
        use std::os::windows::ffi::OsStrExt;
        path.as_os_str()
            .encode_wide()
            .map(|u| if u == b'/' as u16 { b'\\' as u16 } else { u })
            .chain(std::iter::once(0))
            .collect()
    };

    unsafe {
        let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
        let should_uninit = hr.is_ok();
        if hr.is_err() && hr != RPC_E_CHANGED_MODE {
            return None;
        }
        let _com_guard = ComGuard(should_uninit);

        MFStartup(MF_VERSION, MFSTARTUP_LITE).ok()?;
        let _mf_guard = MfGuard;

        // Inner block guarantees `reader` and all MF COM objects drop BEFORE `_mf_guard` (`MFShutdown`)
        let extracted = (|| -> Option<VideoFallbackResult> {
            let mut attrs: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut attrs, 1).ok()?;
            if let Some(ref a) = attrs {
                let _ = a.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1);
            }

            let reader: IMFSourceReader =
                MFCreateSourceReaderFromURL(PCWSTR(wide.as_ptr()), attrs.as_ref()).ok()?;

            let all_streams = MF_SOURCE_READER_ALL_STREAMS.0 as u32;
            let video_stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
            let _ = reader.SetStreamSelection(all_streams, false);
            reader.SetStreamSelection(video_stream, true).ok()?;

            // Inspect native stream codec, original dimensions, rotation, and display aperture
            let mut codec_name: Option<String> = None;
            let mut dims: Option<(u32, u32)> = None;
            let mut native_rotation: u32 = 0;
            let mut native_aperture: Option<(u32, u32, u32, u32)> = None;
            if let Ok(native_mt) = reader.GetNativeMediaType(video_stream, 0) {
                if let Ok(subtype) = native_mt.GetGUID(&MF_MT_SUBTYPE) {
                    codec_name = mf_subtype_to_codec_name(subtype);
                }
                dims = unpack_frame_size(&native_mt);
                native_rotation = native_mt.GetUINT32(&MF_MT_VIDEO_ROTATION).unwrap_or(0);
                native_aperture = unpack_display_aperture(&native_mt);
            }

            // Read duration in 100-nanosecond ticks
            let duration_seconds = reader
                .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
                .ok()
                .and_then(|pv| {
                    u64::try_from(&pv)
                        .ok()
                        .or_else(|| i64::try_from(&pv).ok().and_then(|v| u64::try_from(v).ok()))
                })
                .map(|ticks| ticks as f64 / 10_000_000.0)
                .unwrap_or(0.0);

            // Configure uncompressed RGB32 output
            let out_type = MFCreateMediaType().ok()?;
            out_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).ok()?;
            out_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32).ok()?;
            reader
                .SetCurrentMediaType(video_stream, None, &out_type)
                .ok()?;

            let mut cur_type = reader.GetCurrentMediaType(video_stream).ok()?;
            let (mut width, mut height) = unpack_frame_size(&cur_type).or(dims)?;
            let mut default_stride = resolve_rgb32_stride(&cur_type, width);
            let mut display_aperture = unpack_display_aperture(&cur_type).or(native_aperture);
            let mut video_rotation = cur_type
                .GetUINT32(&MF_MT_VIDEO_ROTATION)
                .unwrap_or(native_rotation);

            let timestamps = sample_timestamps(duration_seconds, count);
            let mut keyframes = Vec::with_capacity(timestamps.len());

            for (idx, ts) in timestamps.iter().copied().enumerate() {
                let safe_ts = if ts.is_finite() {
                    ts.clamp(0.0, 365.0 * 86_400.0)
                } else {
                    0.0
                };
                let pos_100ns = (safe_ts * 10_000_000.0).round() as i64;
                let pv = PROPVARIANT::from(pos_100ns);
                let _ = reader.SetCurrentPosition(&GUID::zeroed(), &pv);

                // Read up to 12 packets per seek: absorb format-change / stream-tick notifications
                // and skip a few leading IDR frames if SetCurrentPosition landed far before `ts`.
                let mut best_sample: Option<(IMFSample, i64)> = None;
                let mut skipped_early: u32 = 0;

                for _attempt in 0..12 {
                    let mut flags: u32 = 0;
                    let mut sample_ts: i64 = 0;
                    let mut sample_opt: Option<IMFSample> = None;

                    if reader
                        .ReadSample(
                            video_stream,
                            0,
                            None,
                            Some(&mut flags),
                            Some(&mut sample_ts),
                            Some(&mut sample_opt),
                        )
                        .is_err()
                    {
                        break;
                    }

                    if (flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32) != 0 {
                        if let Ok(updated) = reader.GetCurrentMediaType(video_stream) {
                            if let Some((nw, nh)) = unpack_frame_size(&updated) {
                                width = nw;
                                height = nh;
                            }
                            default_stride = resolve_rgb32_stride(&updated, width);
                            if let Some(ap) = unpack_display_aperture(&updated) {
                                display_aperture = Some(ap);
                            }
                            if let Ok(rot) = updated.GetUINT32(&MF_MT_VIDEO_ROTATION) {
                                video_rotation = rot;
                            }
                            cur_type = updated;
                        }
                    }

                    if let Some(sample) = sample_opt {
                        best_sample = Some((sample, sample_ts));
                        // If we reached near target timestamp (or already skipped enough), stop advancing
                        if pos_100ns <= 2_000_000
                            || sample_ts >= pos_100ns.saturating_sub(2_000_000)
                            || skipped_early >= 5
                        {
                            break;
                        }
                        skipped_early += 1;
                    }

                    if (flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32) != 0 {
                        break;
                    }
                    if (flags & MF_SOURCE_READERF_STREAMTICK.0 as u32) != 0 {
                        continue;
                    }
                }

                if let Some((sample, sample_ts)) = best_sample {
                    if let Some(data_url) = decode_mf_sample_to_jpeg(
                        &sample,
                        width,
                        height,
                        default_stride,
                        display_aperture,
                        video_rotation,
                    ) {
                        let actual_ts = if sample_ts >= 0 {
                            (sample_ts as f64 / 10_000_000.0).max(0.0)
                        } else {
                            ts
                        };
                        keyframes.push(VideoKeyframe {
                            id: idx,
                            timestamp_seconds: actual_ts,
                            data_url,
                        });
                    }
                }
            }

            let _ = cur_type;
            let (eff_w, eff_h) = match display_aperture {
                Some((_, _, cw, ch)) if cw >= 16 && ch >= 16 => (cw.min(width), ch.min(height)),
                _ => (width, height),
            };
            let (reported_w, reported_h) = if matches!(video_rotation % 180, 90) {
                (eff_h, eff_w)
            } else {
                (eff_w, eff_h)
            };
            Some(VideoFallbackResult {
                duration_seconds,
                width: Some(reported_w),
                height: Some(reported_h),
                codec_name,
                decoder_backend: "mediaFoundation".into(),
                keyframes,
                playable_proxy_path: None,
                ffmpeg_available: false,
            })
        })();

        extracted
    }
}

// MARK: - Backend 2: FFmpeg / FFprobe Auto-Detection, Probing & Keyframe Extraction

fn find_ffmpeg_binary() -> Option<&'static Path> {
    static FFMPEG_BIN: OnceLock<Option<PathBuf>> = OnceLock::new();
    FFMPEG_BIN
        .get_or_init(|| detect_binary("ffmpeg"))
        .as_deref()
}

fn find_ffprobe_binary() -> Option<&'static Path> {
    static FFPROBE_BIN: OnceLock<Option<PathBuf>> = OnceLock::new();
    FFPROBE_BIN
        .get_or_init(|| {
            // Check sibling next to resolved `ffmpeg` first
            if let Some(ffmpeg) = find_ffmpeg_binary() {
                if let Some(parent) = ffmpeg.parent() {
                    let probe_name = if cfg!(windows) {
                        "ffprobe.exe"
                    } else {
                        "ffprobe"
                    };
                    let sibling = parent.join(probe_name);
                    if sibling.is_file() && verify_binary_runs(&sibling) {
                        return Some(sibling);
                    }
                }
            }
            detect_binary("ffprobe")
        })
        .as_deref()
}

fn detect_binary(base_name: &str) -> Option<PathBuf> {
    let exe_name = if cfg!(windows) {
        format!("{base_name}.exe")
    } else {
        base_name.to_string()
    };

    // 1. Try PATH directly
    let direct = PathBuf::from(&exe_name);
    if verify_binary_runs(&direct) {
        return Some(direct);
    }

    // 2. Common install locations (handles Windows GUI launches / WinGet / Scoop / Chocolatey and macOS Homebrew)
    let mut candidates: Vec<PathBuf> = Vec::new();
    #[cfg(windows)]
    {
        candidates.push(PathBuf::from(format!(r"C:\ffmpeg\bin\{exe_name}")));
        if let Ok(pf) = std::env::var("ProgramFiles") {
            candidates.push(PathBuf::from(&pf).join("ffmpeg").join("bin").join(&exe_name));
            candidates.push(PathBuf::from(&pf).join("FFmpeg").join("bin").join(&exe_name));
        }
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            candidates.push(
                PathBuf::from(&local)
                    .join("Microsoft")
                    .join("WinGet")
                    .join("Links")
                    .join(&exe_name),
            );
        }
        if let Ok(profile) = std::env::var("USERPROFILE") {
            candidates.push(
                PathBuf::from(&profile)
                    .join("scoop")
                    .join("shims")
                    .join(&exe_name),
            );
        }
        candidates.push(PathBuf::from(format!(
            r"C:\ProgramData\chocolatey\bin\{exe_name}"
        )));
    }
    #[cfg(not(windows))]
    {
        candidates.push(PathBuf::from(format!("/opt/homebrew/bin/{exe_name}")));
        candidates.push(PathBuf::from(format!("/usr/local/bin/{exe_name}")));
        candidates.push(PathBuf::from(format!("/usr/bin/{exe_name}")));
    }

    for cand in candidates {
        if cand.is_file() && verify_binary_runs(&cand) {
            return Some(cand);
        }
    }
    None
}

fn verify_binary_runs(bin: &Path) -> bool {
    run_hidden_command_with_timeout(bin, &[OsStr::new("-version")], Duration::from_secs(3))
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn probe_video_with_ffmpeg(
    path: &Path,
    ffmpeg_bin: &Path,
    ffprobe_bin: Option<&Path>,
) -> ProbedVideoMeta {
    if let Some(ffprobe) = ffprobe_bin {
        if let Ok(output) = run_hidden_command_with_timeout(
            ffprobe,
            &[
                OsStr::new("-v"),
                OsStr::new("quiet"),
                OsStr::new("-probesize"),
                OsStr::new("1048576"),
                OsStr::new("-analyzeduration"),
                OsStr::new("1000000"),
                OsStr::new("-print_format"),
                OsStr::new("json"),
                OsStr::new("-show_format"),
                OsStr::new("-show_streams"),
                path.as_os_str(),
            ],
            VIDEO_PROBE_TIMEOUT,
        ) {
            if output.status.success() {
                let stdout = String::from_utf8_lossy(&output.stdout);
                if let Some(meta) = parse_ffprobe_json(&stdout) {
                    return meta;
                }
            }
        }
    }

    // Fallback: parse `ffmpeg -hide_banner -i <path>` stderr output under strict <= 800 ms cap
    if let Ok(output) = run_hidden_command_with_timeout(
        ffmpeg_bin,
        &[
            OsStr::new("-hide_banner"),
            OsStr::new("-probesize"),
            OsStr::new("1048576"),
            OsStr::new("-analyzeduration"),
            OsStr::new("1000000"),
            OsStr::new("-i"),
            path.as_os_str(),
        ],
        VIDEO_PROBE_TIMEOUT,
    ) {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if let Some(meta) = parse_ffmpeg_stderr(&stderr) {
            return meta;
        }
    }

    ProbedVideoMeta::default()
}

/// Fast single-image decode via local FFmpeg (used as last-resort fallback for HEIC/HEIF/AVIF/JXL
/// on Windows systems without Microsoft HEIF/HEVC Extensions installed).
pub(crate) fn extract_ffmpeg_still_image_data_url(path: &Path, max_edge: u32) -> Option<String> {
    let ffmpeg_bin = find_ffmpeg_binary()?;
    let edge = max_edge.clamp(320, 2048);
    let scale_expr = format!("scale='min({edge},iw)':'min({edge},ih)':force_original_aspect_ratio=decrease");
    let args = [
        OsStr::new("-hide_banner"),
        OsStr::new("-loglevel"),
        OsStr::new("error"),
        OsStr::new("-i"),
        path.as_os_str(),
        OsStr::new("-frames:v"),
        OsStr::new("1"),
        OsStr::new("-vf"),
        OsStr::new(&scale_expr),
        OsStr::new("-q:v"),
        OsStr::new("3"),
        OsStr::new("-f"),
        OsStr::new("image2pipe"),
        OsStr::new("-vcodec"),
        OsStr::new("mjpeg"),
        OsStr::new("pipe:1"),
    ];
    let bytes = run_hidden_stdout_bounded_with_timeout(
        ffmpeg_bin,
        &args,
        MAX_KEYFRAME_BYTES,
        Duration::from_millis(1800),
    )?;
    encode_valid_jpeg_bytes(&bytes)
}

fn extract_ffmpeg_keyframe(ffmpeg_bin: &Path, path: &Path, ts: f64) -> Option<String> {
    let ts_arg = format!("{:.3}", ts.max(0.0));
    let args = [
        OsStr::new("-hide_banner"),
        OsStr::new("-loglevel"),
        OsStr::new("error"),
        OsStr::new("-probesize"),
        OsStr::new("1048576"),
        OsStr::new("-analyzeduration"),
        OsStr::new("1000000"),
        OsStr::new("-noaccurate_seek"),
        OsStr::new("-ss"),
        OsStr::new(&ts_arg),
        OsStr::new("-i"),
        path.as_os_str(),
        OsStr::new("-frames:v"),
        OsStr::new("1"),
        OsStr::new("-vf"),
        OsStr::new("scale=iw*sar:ih,scale='trunc(min(640,iw)/2)*2':-2,setsar=1"),
        OsStr::new("-q:v"),
        OsStr::new("4"),
        OsStr::new("-f"),
        OsStr::new("image2pipe"),
        OsStr::new("-vcodec"),
        OsStr::new("mjpeg"),
        OsStr::new("pipe:1"),
    ];
    let bytes = run_hidden_stdout_bounded_with_timeout(
        ffmpeg_bin,
        &args,
        MAX_KEYFRAME_BYTES,
        VIDEO_KEYFRAME_TIMEOUT,
    )?;
    encode_valid_jpeg_bytes(&bytes)
}

fn extract_ffmpeg_keyframe_first_frame(ffmpeg_bin: &Path, path: &Path) -> Option<String> {
    let args = [
        OsStr::new("-hide_banner"),
        OsStr::new("-loglevel"),
        OsStr::new("error"),
        OsStr::new("-probesize"),
        OsStr::new("1048576"),
        OsStr::new("-analyzeduration"),
        OsStr::new("1000000"),
        OsStr::new("-i"),
        path.as_os_str(),
        OsStr::new("-frames:v"),
        OsStr::new("1"),
        OsStr::new("-vf"),
        OsStr::new("scale=iw*sar:ih,scale='trunc(min(640,iw)/2)*2':-2,setsar=1"),
        OsStr::new("-q:v"),
        OsStr::new("4"),
        OsStr::new("-f"),
        OsStr::new("image2pipe"),
        OsStr::new("-vcodec"),
        OsStr::new("mjpeg"),
        OsStr::new("pipe:1"),
    ];
    let bytes = run_hidden_stdout_bounded_with_timeout(
        ffmpeg_bin,
        &args,
        MAX_KEYFRAME_BYTES,
        VIDEO_FIRST_FRAME_TIMEOUT,
    )?;
    encode_valid_jpeg_bytes(&bytes)
}

fn encode_valid_jpeg_bytes(bytes: &[u8]) -> Option<String> {
    // Verify JPEG Start-Of-Image (FF D8) marker before encoding
    if bytes.len() < 128 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return None;
    }
    Some(format!(
        "data:image/jpeg;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    ))
}

// MARK: - FFprobe JSON & FFmpeg Stderr Parsers (Pure, Unit-Tested)

fn parse_ffprobe_json(json_str: &str) -> Option<ProbedVideoMeta> {
    let root: serde_json::Value = serde_json::from_str(json_str).ok()?;
    let mut duration_seconds = root
        .get("format")
        .and_then(|f| f.get("duration"))
        .and_then(parse_json_f64)
        .unwrap_or(0.0);

    let mut width: Option<u32> = None;
    let mut height: Option<u32> = None;
    let mut codec_name: Option<String> = None;

    if let Some(streams) = root.get("streams").and_then(|s| s.as_array()) {
        if let Some(video) = streams
            .iter()
            .find(|s| s.get("codec_type").and_then(|v| v.as_str()) == Some("video"))
        {
            let raw_w = video
                .get("width")
                .and_then(|v| v.as_u64())
                .map(|v| v as u32)
                .filter(|&v| v > 0);
            let raw_h = video
                .get("height")
                .and_then(|v| v.as_u64())
                .map(|v| v as u32)
                .filter(|&v| v > 0);

            let rotated_90 = detect_ffprobe_90_rotation(video);
            if rotated_90 {
                width = raw_h;
                height = raw_w;
            } else {
                width = raw_w;
                height = raw_h;
            }

            codec_name = video
                .get("codec_name")
                .and_then(|v| v.as_str())
                .map(normalize_codec_name);

            if duration_seconds <= 0.0 {
                if let Some(sd) = video.get("duration").and_then(parse_json_f64) {
                    duration_seconds = sd;
                }
            }
        }
    }

    if duration_seconds > 0.0 || width.is_some() || codec_name.is_some() {
        Some(ProbedVideoMeta {
            duration_seconds: duration_seconds.max(0.0),
            width,
            height,
            codec_name,
        })
    } else {
        None
    }
}

fn parse_json_f64(val: &serde_json::Value) -> Option<f64> {
    val.as_f64()
        .or_else(|| val.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
        .filter(|d| d.is_finite() && *d >= 0.0)
}

fn detect_ffprobe_90_rotation(stream: &serde_json::Value) -> bool {
    if let Some(rot) = stream
        .get("tags")
        .and_then(|t| t.get("rotate"))
        .and_then(|v| v.as_str())
        .and_then(|s| s.trim().parse::<i32>().ok())
    {
        if rot.rem_euclid(180) == 90 {
            return true;
        }
    }
    if let Some(side_list) = stream.get("side_data_list").and_then(|v| v.as_array()) {
        for item in side_list {
            if let Some(rot) = item.get("rotation").and_then(|v| v.as_i64()) {
                if rot.rem_euclid(180) == 90 {
                    return true;
                }
            }
        }
    }
    false
}

/// Parse `ffmpeg -hide_banner -i <file>` stderr text when `ffprobe` is absent.
fn parse_ffmpeg_stderr(stderr: &str) -> Option<ProbedVideoMeta> {
    let mut duration_seconds = 0.0f64;
    let mut width: Option<u32> = None;
    let mut height: Option<u32> = None;
    let mut codec_name: Option<String> = None;

    for line in stderr.lines() {
        let trimmed = line.trim();

        // Example: "Duration: 00:02:15.42, start: 0.000000, bitrate: 2450 kb/s"
        if duration_seconds <= 0.0 {
            if let Some(rest) = trimmed.strip_prefix("Duration:") {
                let token = rest.split(',').next().unwrap_or("").trim();
                if let Some(secs) = parse_hms_duration(token) {
                    duration_seconds = secs;
                }
            }
        }

        // Example: "Stream #0:0(und): Video: hevc (Main), yuv420p(tv), 1920x1080 [SAR 1:1 DAR 16:9], 29.97 fps"
        if width.is_none() && trimmed.contains("Video:") {
            if let Some(video_part) = trimmed.split("Video:").nth(1) {
                let parts: Vec<&str> = video_part.split(',').map(|s| s.trim()).collect();
                if let Some(first) = parts.first() {
                    if let Some(raw_codec) = first.split_whitespace().next() {
                        if !raw_codec.is_empty() {
                            codec_name = Some(normalize_codec_name(raw_codec));
                        }
                    }
                }
                for part in parts.iter().skip(1) {
                    if let Some((w, h)) = parse_dimension_token(part) {
                        width = Some(w);
                        height = Some(h);
                        break;
                    }
                }
            }
        }
    }

    if duration_seconds > 0.0 || width.is_some() || codec_name.is_some() {
        Some(ProbedVideoMeta {
            duration_seconds,
            width,
            height,
            codec_name,
        })
    } else {
        None
    }
}

fn parse_hms_duration(token: &str) -> Option<f64> {
    if token.eq_ignore_ascii_case("N/A") {
        return None;
    }
    let parts: Vec<&str> = token.split(':').collect();
    if parts.len() != 3 {
        return None;
    }
    let h = parts[0].trim().parse::<f64>().ok()?;
    let m = parts[1].trim().parse::<f64>().ok()?;
    let s = parts[2].trim().parse::<f64>().ok()?;
    let total = h * 3600.0 + m * 60.0 + s;
    if total.is_finite() && total > 0.0 {
        Some(total)
    } else {
        None
    }
}

fn parse_dimension_token(segment: &str) -> Option<(u32, u32)> {
    // Handles "1920x1080", "1920x1080 [SAR 1:1 DAR 16:9]", etc.
    for word in segment.split_whitespace() {
        let cleaned = word.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != 'x' && c != 'X');
        if let Some((w_str, h_str)) = cleaned.split_once('x').or_else(|| cleaned.split_once('X')) {
            if let (Ok(w), Ok(h)) = (w_str.parse::<u32>(), h_str.parse::<u32>()) {
                if (16..=16_384).contains(&w) && (16..=16_384).contains(&h) {
                    return Some((w, h));
                }
            }
        }
    }
    None
}

fn normalize_codec_name(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "h264" | "avc1" | "avc" => "H.264".into(),
        "hevc" | "h265" | "hvc1" | "hev1" => "HEVC".into(),
        "vp9" | "vp90" => "VP9".into(),
        "vp8" | "vp80" => "VP8".into(),
        "av1" | "av01" => "AV1".into(),
        "mpeg4" | "mp4v" | "xvid" | "divx" => "MPEG-4".into(),
        "mpeg2video" | "mpeg2" => "MPEG-2".into(),
        "mpeg1video" | "mpeg1" => "MPEG-1".into(),
        "wmv3" | "wmv2" | "wmv1" => "WMV".into(),
        "vc1" | "wvc1" => "VC-1".into(),
        "rv40" | "rv30" | "rv20" | "rv10" => "RealVideo".into(),
        "flv1" => "FLV1".into(),
        "prores" => "ProRes".into(),
        "mjpeg" | "mjpg" => "MJPEG".into(),
        "msmpeg4v3" | "msmpeg4v2" => "MS-MPEG4".into(),
        other => other.to_ascii_uppercase(),
    }
}

// MARK: - Hidden Child Process Helpers (CREATE_NO_WINDOW on Windows + Timeout Guard)

fn build_hidden_command(program: &Path, args: &[&OsStr]) -> Command {
    let mut cmd = Command::new(program);
    cmd.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

fn run_hidden_command_with_timeout(
    program: &Path,
    args: &[&OsStr],
    timeout: Duration,
) -> std::io::Result<std::process::Output> {
    let mut cmd = build_hidden_command(program, args);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd.spawn()?;
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    let stdout_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(s) = stdout_pipe {
            let _ = s.take(2 * 1024 * 1024).read_to_end(&mut buf);
        }
        buf
    });
    let stderr_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(s) = stderr_pipe {
            let _ = s.take(256 * 1024).read_to_end(&mut buf);
        }
        buf
    });

    let start = Instant::now();
    let status = loop {
        match child.try_wait()? {
            Some(status) => break status,
            None => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "Process timed out",
                    ));
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        }
    };

    let stdout = stdout_handle.join().unwrap_or_default();
    let stderr = stderr_handle.join().unwrap_or_default();
    Ok(std::process::Output {
        status,
        stdout,
        stderr,
    })
}

fn run_hidden_stdout_bounded_with_timeout(
    program: &Path,
    args: &[&OsStr],
    max_bytes: usize,
    timeout: Duration,
) -> Option<Vec<u8>> {
    let mut cmd = build_hidden_command(program, args);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    let mut child = cmd.spawn().ok()?;
    let stdout_pipe = child.stdout.take()?;

    let reader_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout_pipe.take(max_bytes as u64).read_to_end(&mut buf);
        buf
    });

    let start = Instant::now();
    let status = loop {
        match child.try_wait().ok()? {
            Some(status) => break status,
            None => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    };

    let bytes = reader_handle.join().ok()?;
    if status.success() && !bytes.is_empty() {
        Some(bytes)
    } else {
        None
    }
}

// MARK: - Unit Tests

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_timestamps_handles_normal_short_and_unknown_durations() {
        let normal = sample_timestamps(120.0, 6);
        assert_eq!(normal.len(), 6);
        assert!(normal[0] > 0.0 && normal[0] < 10.0);
        assert!(normal[5] > 100.0 && normal[5] < 120.0);
        for w in normal.windows(2) {
            assert!(w[1] > w[0]);
        }

        // Unknown / zero duration still yields frame at 0.0s
        assert_eq!(sample_timestamps(0.0, 6), vec![0.0]);
        assert_eq!(sample_timestamps(f64::NAN, 6), vec![0.0]);

        // Very short clip avoids duplicate timestamps
        let short = sample_timestamps(0.4, 6);
        assert_eq!(short.len(), 1);
        assert!(short[0] >= 0.0 && short[0] < 0.4);

        // Zero requested frames returns empty
        assert!(sample_timestamps(60.0, 0).is_empty());
    }

    #[test]
    fn parse_ffprobe_json_extracts_metadata_and_rotation() {
        let sample_json = r#"{
            "streams": [
                {
                    "index": 0,
                    "codec_name": "hevc",
                    "codec_type": "video",
                    "width": 1920,
                    "height": 1080,
                    "tags": { "rotate": "90" }
                },
                {
                    "index": 1,
                    "codec_name": "aac",
                    "codec_type": "audio"
                }
            ],
            "format": {
                "duration": "142.750000"
            }
        }"#;

        let meta = parse_ffprobe_json(sample_json).expect("should parse valid ffprobe JSON");
        assert!((meta.duration_seconds - 142.75).abs() < 1e-4);
        // 90-degree rotation swaps width and height
        assert_eq!(meta.width, Some(1080));
        assert_eq!(meta.height, Some(1920));
        assert_eq!(meta.codec_name.as_deref(), Some("HEVC"));
    }

    #[test]
    fn parse_ffmpeg_stderr_extracts_duration_dimensions_and_codec() {
        let stderr = r#"
Input #0, matroska,webm, from 'sample.mkv':
  Metadata:
    encoder         : libebml v1.4.2
  Duration: 01:02:03.50, start: 0.000000, bitrate: 4820 kb/s
  Stream #0:0(eng): Video: rv40, yuv420p, 1280x720 [SAR 1:1 DAR 16:9], 23.98 fps, 23.98 tbr
  Stream #0:1(eng): Audio: cook, 44100 Hz, stereo, fltp, 64 kb/s
"#;

        let meta = parse_ffmpeg_stderr(stderr).expect("should parse ffmpeg stderr");
        assert!((meta.duration_seconds - 3723.5).abs() < 1e-3);
        assert_eq!(meta.width, Some(1280));
        assert_eq!(meta.height, Some(720));
        assert_eq!(meta.codec_name.as_deref(), Some("RealVideo"));
    }

    #[test]
    fn rgb32_frame_converts_top_down_and_bottom_up_and_downscales() {
        // 800x400 BGRX image -> should downscale to 640x320 and encode valid base64 JPEG
        let w = 800u32;
        let h = 400u32;
        let stride = (w * 4) as i32;
        let mut raw = vec![0u8; (w * h * 4) as usize];
        for px in raw.chunks_exact_mut(4) {
            px[0] = 235; // B
            px[1] = 99;  // G
            px[2] = 37;  // R
            px[3] = 255; // X
        }

        let top_down = encode_bgrx_frame_to_jpeg_data_url(&raw, w, h, stride, true)
            .expect("top-down RGB32 frame should encode");
        assert!(top_down.starts_with("data:image/jpeg;base64,"));

        let decoded_bytes = base64::engine::general_purpose::STANDARD
            .decode(top_down.trim_start_matches("data:image/jpeg;base64,"))
            .expect("valid base64");
        let decoded = image::load_from_memory(&decoded_bytes).expect("valid JPEG");
        assert_eq!(decoded.width(), 640);
        assert_eq!(decoded.height(), 320);

        // Negative stride (bottom-up 1D buffer) should also succeed cleanly
        let bottom_up = encode_bgrx_frame_to_jpeg_data_url(&raw, w, h, -stride, false)
            .expect("bottom-up RGB32 frame should encode");
        assert!(bottom_up.starts_with("data:image/jpeg;base64,"));
    }

    #[test]
    fn mf_2d_negative_pitch_display_aperture_crop_and_rotation_preserve_orientation() {
        // Construct a 64x36 bottom-up 2D surface with padded stride (272 bytes/row vs 256 active bytes)
        // where row 0 (top visually, stored at the END of the buffer) is RED and bottom 4 rows (y=32..36)
        // are GREEN macroblock padding to be cropped away by Display Aperture (0, 0, 64, 32).
        let w = 64u32;
        let h = 36u32;
        let abs_pitch = 272usize; // 16-byte padded stride
        let mut mem = vec![0u8; abs_pitch * h as usize];
        let scanline0_off = abs_pitch * (h as usize - 1);
        let pitch = -(abs_pitch as i32);

        for y in 0..h as usize {
            let row_off = (scanline0_off as isize + (y as isize) * (pitch as isize)) as usize;
            for x in 0..w as usize {
                let p = row_off + x * 4;
                if y < 16 {
                    // Top half: pure RED in BGRX
                    mem[p] = 0;
                    mem[p + 1] = 0;
                    mem[p + 2] = 255;
                    mem[p + 3] = 255;
                } else if y < 32 {
                    // Lower visible half: pure BLUE in BGRX
                    mem[p] = 255;
                    mem[p + 1] = 0;
                    mem[p + 2] = 0;
                    mem[p + 3] = 255;
                } else {
                    // Macroblock garbage padding: pure GREEN
                    mem[p] = 0;
                    mem[p + 1] = 255;
                    mem[p + 2] = 0;
                    mem[p + 3] = 255;
                }
            }
        }

        let img = extract_rgb_from_2d_scanline0(&mem, scanline0_off, pitch, w, h)
            .expect("2D negative-pitch extraction should succeed");
        assert_eq!(img.get_pixel(0, 0).0, [255, 0, 0]);
        assert_eq!(img.get_pixel(0, 20).0, [0, 0, 255]);

        // Crop away the bottom 4 green padding rows and rotate 90 degrees CW -> 32x64 portrait!
        let data_url = encode_rgb_image_to_jpeg_data_url(img, Some((0, 0, 64, 32)), 90)
            .expect("cropped & rotated JPEG should encode");
        let jpeg_bytes = base64::engine::general_purpose::STANDARD
            .decode(data_url.trim_start_matches("data:image/jpeg;base64,"))
            .expect("valid base64");
        let decoded = image::load_from_memory(&jpeg_bytes).expect("valid JPEG").to_rgb8();
        assert_eq!(decoded.width(), 32);
        assert_eq!(decoded.height(), 64);
        // After 90° CW rotation, top red half moves to the RIGHT side (x >= 16)
        let right_px = decoded.get_pixel(28, 32).0;
        assert!(right_px[0] > 200 && right_px[2] < 50, "expected red on right, got {:?}", right_px);
    }

    #[test]
    fn two_slot_temp_tracker_evicts_oldest_and_cleans_up() {
        let session = format!("unit_test_slots_{}", uuid::Uuid::new_v4());
        let dir = video_preview_temp_dir(&session);
        std::fs::create_dir_all(&dir).expect("create temp test dir");

        let f1 = dir.join("proxy-1.mp4");
        let f2 = dir.join("proxy-2.mp4");
        let f3 = dir.join("proxy-3.mp4");
        std::fs::write(&f1, b"slot1").unwrap();
        std::fs::write(&f2, b"slot2").unwrap();
        std::fs::write(&f3, b"slot3").unwrap();

        register_video_temp_slot(&session, &f1);
        register_video_temp_slot(&session, &f2);
        assert!(f1.exists());
        assert!(f2.exists());

        // Adding 3rd slot must evict and delete f1 while keeping f2 and f3
        register_video_temp_slot(&session, &f3);
        assert!(!f1.exists(), "slot 1 should be evicted when slot 3 is added");
        assert!(f2.exists(), "slot 2 should remain");
        assert!(f3.exists(), "slot 3 should remain");

        // Session cleanup removes the entire session temp directory
        cleanup_video_preview_temp(Some(&session));
        assert!(!dir.exists(), "session temp dir should be deleted");
    }

    #[test]
    fn ffprobe_extreme_rotation_and_bad_2d_buffer_never_panic() {
        let extreme_json = serde_json::json!({
            "tags": { "rotate": "-2147483648" },
            "side_data_list": [{ "rotation": i64::MIN }]
        });
        assert!(!detect_ffprobe_90_rotation(&extreme_json));

        let rot_neg90 = serde_json::json!({
            "tags": { "rotate": "-90" }
        });
        assert!(detect_ffprobe_90_rotation(&rot_neg90));

        // Out-of-bounds negative pitch and huge offset must return None cleanly
        let tiny = vec![0u8; 64];
        assert!(extract_rgb_from_2d_scanline0(&tiny, 0, -16, 4, 4).is_none());
        assert!(extract_rgb_from_2d_scanline0(&tiny, usize::MAX, 16, 4, 4).is_none());
    }
}
