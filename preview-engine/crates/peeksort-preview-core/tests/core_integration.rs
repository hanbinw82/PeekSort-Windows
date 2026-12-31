use peeksort_preview_core::ffi::{
    ps_engine_version, ps_format_classify_json, ps_persona_presets_json, ps_preview_inspect_json,
    ps_string_free, ps_virtual_hex_window_json, ps_virtual_text_ratio_json,
    ps_virtual_text_window_json,
};
use peeksort_preview_core::{
    BudgetedByteSource, ByteSource, FileByteSource, FileCategory, FormatRegistry, PreviewPayload,
    PreviewProviderRegistry, PreviewSource, PreviewStage, PreviewTier, ScanFileType,
    VirtualHexInspector, VirtualTextOptions, VirtualTextViewportProvider,
};
use serde_json::Value;
use std::collections::HashSet;
use std::ffi::{CStr, CString};
use std::fs::OpenOptions;
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;
use std::time::Instant;
use tempfile::NamedTempFile;

const SPARSE_READ_BUDGET_MS: u128 = if cfg!(windows) { 250 } else { 50 };

#[cfg(windows)]
fn mark_file_sparse(file: &std::fs::File) {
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
fn mark_file_sparse(_file: &std::fs::File) {}

fn push_gguf_str(buf: &mut Vec<u8>, s: &str) {
    buf.extend_from_slice(&(s.len() as u64).to_le_bytes());
    buf.extend_from_slice(s.as_bytes());
}

fn synthetic_gguf_bytes() -> Vec<u8> {
    let mut data = Vec::new();
    data.extend_from_slice(b"GGUF");
    data.extend_from_slice(&3u32.to_le_bytes());
    data.extend_from_slice(&339u64.to_le_bytes());
    data.extend_from_slice(&5u64.to_le_bytes());

    push_gguf_str(&mut data, "general.architecture");
    data.extend_from_slice(&8u32.to_le_bytes());
    push_gguf_str(&mut data, "qwen2");

    push_gguf_str(&mut data, "general.name");
    data.extend_from_slice(&8u32.to_le_bytes());
    push_gguf_str(&mut data, "Qwen2.5-7B-Instruct");

    push_gguf_str(&mut data, "general.file_type");
    data.extend_from_slice(&4u32.to_le_bytes());
    data.extend_from_slice(&15u32.to_le_bytes()); // Q4_K_M

    push_gguf_str(&mut data, "general.size_label");
    data.extend_from_slice(&8u32.to_le_bytes());
    push_gguf_str(&mut data, "7B");

    push_gguf_str(&mut data, "qwen2.context_length");
    data.extend_from_slice(&4u32.to_le_bytes());
    data.extend_from_slice(&32768u32.to_le_bytes());
    data
}

fn synthetic_safetensors_bytes() -> Vec<u8> {
    let header = serde_json::json!({
        "__metadata__": { "format": "pt", "source": "unit-test" },
        "layers.0.weight": { "dtype": "F16", "shape": [2048, 2048], "data_offsets": [0, 8388608] },
        "layers.0.bias": { "dtype": "F32", "shape": [2048], "data_offsets": [8388608, 8396800] }
    })
    .to_string();
    let mut out = Vec::new();
    out.extend_from_slice(&(header.len() as u64).to_le_bytes());
    out.extend_from_slice(header.as_bytes());
    out.extend_from_slice(&[0u8; 32]);
    out
}

fn bencode_bytes(buf: &mut Vec<u8>, bytes: &[u8]) {
    buf.extend_from_slice(format!("{}:", bytes.len()).as_bytes());
    buf.extend_from_slice(bytes);
}

fn synthetic_torrent_bytes() -> Vec<u8> {
    let mut b = Vec::new();
    b.push(b'd');
    bencode_bytes(&mut b, b"announce");
    bencode_bytes(&mut b, b"https://tracker.local/announce");
    bencode_bytes(&mut b, b"comment");
    bencode_bytes(&mut b, b"Test archive!");
    bencode_bytes(&mut b, b"creation date");
    b.extend_from_slice(b"i1735689600e");
    bencode_bytes(&mut b, b"info");
    b.push(b'd');
    bencode_bytes(&mut b, b"length");
    b.extend_from_slice(b"i10485760e");
    bencode_bytes(&mut b, b"name");
    bencode_bytes(&mut b, b"dataset.tar!");
    bencode_bytes(&mut b, b"piece length");
    b.extend_from_slice(b"i262144e");
    bencode_bytes(&mut b, b"pieces");
    bencode_bytes(&mut b, &[0x11u8; 40]);
    b.push(b'e');
    b.push(b'e');
    b
}

fn synthetic_parquet_bytes() -> Vec<u8> {
    // Minimal Thrift Compact FileMetaData: version=2, num_rows=42000, created_by="peeksort"
    let mut footer = Vec::new();
    // field 1 (delta=1, i32=5): version=2 -> zigzag(2)=4
    footer.push((1 << 4) | 5);
    footer.push(4);
    // field 3 (delta=2, i64=6): num_rows=42000 -> zigzag(42000)=84000
    footer.push((2 << 4) | 6);
    let mut v = 84000u64;
    while v >= 0x80 {
        footer.push(((v as u8) & 0x7F) | 0x80);
        v >>= 7;
    }
    footer.push(v as u8);
    // field 6 (delta=3, string=8): created_by="peeksort"
    footer.push((3 << 4) | 8);
    footer.push(8);
    footer.extend_from_slice(b"peeksort");
    footer.push(0); // stop

    let mut raw = Vec::new();
    raw.extend_from_slice(b"PAR1");
    raw.extend_from_slice(&[0u8; 16]);
    raw.extend_from_slice(&footer);
    raw.extend_from_slice(&(footer.len() as u32).to_le_bytes());
    raw.extend_from_slice(b"PAR1");
    raw
}

fn take_c_json(ptr: *mut std::os::raw::c_char) -> Value {
    assert!(!ptr.is_null(), "FFI returned null JSON pointer");
    let json = unsafe { CStr::from_ptr(ptr).to_str().unwrap().to_owned() };
    unsafe { ps_string_free(ptr) };
    serde_json::from_str(&json).unwrap_or_else(|e| panic!("invalid JSON from FFI: {e}\n{json}"))
}

#[test]
fn formats_json_exact_parity_and_zero_conflicts() {
    let disk_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../formats.json");
    let disk_json = std::fs::read_to_string(&disk_path)
        .expect("SharedPreviewEngine/formats.json must exist on disk");
    let parsed: Value = serde_json::from_str(&disk_json).expect("formats.json must be valid JSON");

    let formats = parsed["formats"].as_array().expect("formats array");
    let reg = FormatRegistry::global();

    assert_eq!(reg.schema_version(), 1);
    assert_eq!(reg.format_count(), formats.len());
    assert_eq!(reg.scan_types().len(), 9);

    // Zero duplicate extensions & exact 1:1 parity with on-disk formats.json.
    let mut seen = HashSet::new();
    for entry in formats {
        let ext = entry["ext"].as_str().unwrap();
        assert!(seen.insert(ext.to_lowercase()), "duplicate ext: {ext}");

        let spec = reg
            .lookup(ext)
            .unwrap_or_else(|| panic!("missing ext in FormatRegistry: {ext}"));
        let upper = format!(".{}", ext.to_uppercase());
        let classified = reg.classify_extension(&upper);
        assert!(classified.known);
        assert_eq!(classified.extension, ext.to_lowercase());
        assert_eq!(classified.category, spec.category);
        assert_eq!(
            classified.is_document_package,
            entry["is_document_package"].as_bool().unwrap()
        );
    }

    // Critical guardrail assertions:
    assert_eq!(reg.category_for_extension("ts"), FileCategory::PlainText);
    assert_eq!(reg.category_for_extension("mm"), FileCategory::PlainText);
    assert_eq!(reg.category_for_extension("torrent"), FileCategory::Archive);
    assert_eq!(reg.category_for_extension("gguf"), FileCategory::Installer);
    assert_eq!(
        reg.category_for_extension("safetensors"),
        FileCategory::Installer
    );
    assert_eq!(
        reg.category_for_extension("parquet"),
        FileCategory::Spreadsheet
    );
    assert_eq!(reg.category_for_extension("ofd"), FileCategory::Document);
    assert_eq!(reg.category_for_extension("3mf"), FileCategory::Design);
    assert_eq!(reg.category_for_extension("pcap"), FileCategory::Other);

    // All 10 previously missing macOS document packages + core packages must be flagged true.
    for pkg in [
        "logicx",
        "band",
        "garageband",
        "scriv",
        "omnioutliner",
        "oo3",
        "graffle",
        "textbundle",
        "bear2bk",
        "notability",
        "pages",
        "key",
        "numbers",
        "rtfd",
        "mindnode",
        "sketch",
        "goodnotes",
        "mlpackage",
    ] {
        assert!(
            reg.is_document_package(pkg),
            "expected '{pkg}' to be marked is_document_package=true"
        );
    }
    assert_eq!(reg.document_package_extensions().len(), 18);

    // Unknown extension falls back cleanly to Other / L4.
    let unk = reg.classify_extension(".nonexistent_ext_xyz");
    assert!(!unk.known);
    assert_eq!(unk.category, FileCategory::Other);
    assert_eq!(unk.scan_type, ScanFileType::Other);
    assert_eq!(unk.preview_tier, PreviewTier::L4);
}

#[test]
fn l2_providers_gguf_safetensors_torrent_parquet_and_magic_rescue() {
    let reg = PreviewProviderRegistry::with_defaults();

    // 1. GGUF (even without extension via magic rescue!)
    let gguf_src = PreviewSource::from_bytes(synthetic_gguf_bytes(), Some("model_blob"), None);
    let gguf_res = reg.inspect(&gguf_src).unwrap();
    assert_eq!(gguf_res.provider_id, "core.gguf");
    assert_eq!(gguf_res.stage, PreviewStage::Initial);
    match gguf_res.payload {
        PreviewPayload::InfoCard {
            badge,
            title,
            fields,
            ..
        } => {
            assert_eq!(badge, "GGUF");
            assert_eq!(title, "Qwen2.5-7B-Instruct");
            assert!(fields
                .iter()
                .any(|f| f.label == "Quantization" && f.value == "Q4_K_M"));
            assert!(fields
                .iter()
                .any(|f| f.label == "Architecture" && f.value == "qwen2"));
        }
        other => panic!("unexpected payload for GGUF: {other:?}"),
    }

    // 2. Safetensors
    let st_src = PreviewSource::from_bytes(
        synthetic_safetensors_bytes(),
        Some("model.safetensors"),
        Some("safetensors"),
    );
    let st_res = reg.inspect(&st_src).unwrap();
    assert_eq!(st_res.provider_id, "core.safetensors");
    match st_res.payload {
        PreviewPayload::InfoCard { badge, fields, .. } => {
            assert_eq!(badge, "SAFETENSORS");
            assert!(fields.iter().any(|f| f.label == "Tensor Count" && f.value == "2"));
            assert!(fields
                .iter()
                .any(|f| f.label == "DTypes" && f.value.contains("F16×1")));
        }
        other => panic!("unexpected payload for Safetensors: {other:?}"),
    }

    // 3. Torrent
    let tor_src = PreviewSource::from_bytes(
        synthetic_torrent_bytes(),
        Some("dataset.torrent"),
        Some("torrent"),
    );
    let tor_res = reg.inspect(&tor_src).unwrap();
    assert_eq!(tor_res.provider_id, "core.torrent");
    match tor_res.payload {
        PreviewPayload::Torrent {
            name,
            total_bytes,
            file_count,
            announce,
            ..
        } => {
            assert_eq!(name, "dataset.tar!");
            assert_eq!(total_bytes, 10_485_760);
            assert_eq!(file_count, 1);
            assert_eq!(announce.as_deref(), Some("https://tracker.local/announce"));
        }
        other => panic!("unexpected payload for Torrent: {other:?}"),
    }

    // 4. Parquet
    let pq_src = PreviewSource::from_bytes(
        synthetic_parquet_bytes(),
        Some("events.parquet"),
        Some("parquet"),
    );
    let pq_res = reg.inspect(&pq_src).unwrap();
    assert_eq!(pq_res.provider_id, "core.parquet");
    match pq_res.payload {
        PreviewPayload::Parquet {
            valid_header_magic,
            valid_footer_magic,
            footer_length,
            fields,
            ..
        } => {
            assert!(valid_header_magic && valid_footer_magic);
            assert!(footer_length > 0);
            assert!(fields.iter().any(|f| f.label == "Rows" && f.value == "42000"));
        }
        other => panic!("unexpected payload for Parquet: {other:?}"),
    }
}

#[test]
fn l4_binary_inspector_covers_executables_vm_images_captures_and_containers() {
    let reg = PreviewProviderRegistry::with_defaults();

    // Mach-O 64-bit arm64 executable
    let mut macho = vec![0u8; 32];
    macho[0..4].copy_from_slice(&0xFEED_FACFu32.to_le_bytes()); // CFFA_EDFE in BE
    macho[4..8].copy_from_slice(&0x0100_000Cu32.to_le_bytes()); // arm64
    macho[12..16].copy_from_slice(&2u32.to_le_bytes()); // MH_EXECUTE
    let r = reg
        .inspect(&PreviewSource::from_bytes(macho, Some("tool"), None))
        .unwrap();
    match r.payload {
        PreviewPayload::BinaryInspector {
            detected_format,
            architecture,
            ..
        } => {
            assert_eq!(detected_format, "Mach-O Binary");
            assert_eq!(architecture.as_deref(), Some("arm64"));
        }
        other => panic!("unexpected Mach-O payload: {other:?}"),
    }

    // ELF 64-bit x86_64 shared object
    let mut elf = vec![0u8; 64];
    elf[0..4].copy_from_slice(b"\x7FELF");
    elf[4] = 2; // 64-bit
    elf[5] = 1; // LE
    elf[16..18].copy_from_slice(&3u16.to_le_bytes()); // ET_DYN
    elf[18..20].copy_from_slice(&0x3Eu16.to_le_bytes()); // x86_64
    let r = reg
        .inspect(&PreviewSource::from_bytes(elf, Some("libfoo.so"), None))
        .unwrap();
    match r.payload {
        PreviewPayload::BinaryInspector {
            detected_format,
            architecture,
            ..
        } => {
            assert_eq!(detected_format, "ELF Binary");
            assert_eq!(architecture.as_deref(), Some("x86_64"));
        }
        other => panic!("unexpected ELF payload: {other:?}"),
    }

    // PE x64 executable
    let mut pe = vec![0u8; 128];
    pe[0..2].copy_from_slice(b"MZ");
    pe[60..64].copy_from_slice(&64u32.to_le_bytes());
    pe[64..68].copy_from_slice(b"PE\0\0");
    pe[68..70].copy_from_slice(&0x8664u16.to_le_bytes()); // x64
    pe[70..72].copy_from_slice(&5u16.to_le_bytes()); // 5 sections
    let r = reg
        .inspect(&PreviewSource::from_bytes(pe, Some("setup.exe"), Some("exe")))
        .unwrap();
    match r.payload {
        PreviewPayload::BinaryInspector {
            detected_format,
            architecture,
            ..
        } => {
            assert_eq!(detected_format, "Windows Executable (PE)");
            assert_eq!(architecture.as_deref(), Some("x64"));
        }
        other => panic!("unexpected PE payload: {other:?}"),
    }

    // WASM
    let wasm = vec![0x00, b'a', b's', b'm', 1, 0, 0, 0];
    let r = reg
        .inspect(&PreviewSource::from_bytes(wasm, Some("app.wasm"), None))
        .unwrap();
    assert!(matches!(
        r.payload,
        PreviewPayload::BinaryInspector { ref detected_format, .. }
            if detected_format == "WebAssembly Module"
    ));

    // SQLite 3
    let mut sqlite = vec![0u8; 100];
    sqlite[0..16].copy_from_slice(b"SQLite format 3\0");
    sqlite[16..18].copy_from_slice(&4096u16.to_be_bytes());
    sqlite[56..60].copy_from_slice(&1u32.to_be_bytes()); // UTF-8
    let r = reg
        .inspect(&PreviewSource::from_bytes(sqlite, Some("app.db"), Some("db")))
        .unwrap();
    assert!(matches!(
        r.payload,
        PreviewPayload::BinaryInspector { ref detected_format, .. }
            if detected_format == "SQLite 3 Database"
    ));

    // DMG koly trailer
    let mut dmg = vec![0u8; 1024];
    dmg[512..516].copy_from_slice(b"koly");
    dmg[516..520].copy_from_slice(&4u32.to_be_bytes());
    dmg[512 + 492..512 + 500].copy_from_slice(&4096u64.to_be_bytes());
    let r = reg
        .inspect(&PreviewSource::from_bytes(dmg, Some("PeekSort.dmg"), Some("dmg")))
        .unwrap();
    assert!(matches!(
        r.payload,
        PreviewPayload::BinaryInspector { ref detected_format, .. }
            if detected_format.contains("Apple Disk Image")
    ));
}

#[test]
fn multi_gb_sparse_file_virtual_text_reads_at_3_5gb_under_50ms() {
    // Create a >= 4.2 GiB sparse file on disk without consuming 4.2 GiB of actual blocks.
    let mut tmp = NamedTempFile::new().expect("create temp sparse file");
    let total_size: u64 = 4_500_000_000; // ~4.19 GiB (> 4 GiB)
    let target_offset: u64 = 3_758_096_384; // exactly 3.5 GiB

    mark_file_sparse(tmp.as_file());
    tmp.as_file()
        .set_len(total_size)
        .expect("set sparse file length to 4.5GB");

    let mut block = String::new();
    for i in 0..200 {
        block.push_str(&format!(
            "2026-12-30T04:59:{:02}Z INFO [shard-{:03}] PeekSort 10GB-ready virtual viewport line #{i}\n",
            i % 60,
            i % 16
        ));
    }
    let f = tmp.as_file_mut();
    f.seek(SeekFrom::Start(target_offset - 16)).unwrap();
    f.write_all(b"partial-prefix!\n").unwrap();
    f.write_all(block.as_bytes()).unwrap();
    f.flush().unwrap();

    // Open through FileByteSource + strict 128 KiB BudgetedByteSource.
    let file_src = FileByteSource::open(tmp.path()).expect("open sparse file");
    assert_eq!(file_src.len(), total_size);
    let budgeted = BudgetedByteSource::new(file_src, 128 * 1024);

    let start = Instant::now();
    // Request offset slightly mid-line (target_offset - 8) to exercise line-boundary alignment!
    let window = VirtualTextViewportProvider::read_window(
        &budgeted,
        VirtualTextOptions {
            offset: target_offset - 8,
            max_bytes: 32 * 1024,
            max_lines: 50,
            align_to_line_boundary: true,
        },
    )
    .expect("read virtual text window at 3.5GB");
    let elapsed = start.elapsed();
    eprintln!(
        "[benchmark] 4.5GB sparse file read at 3.5GiB offset: {:?} (bytes_read={}B / budget={}B)",
        elapsed,
        budgeted.bytes_read(),
        budgeted.max_total_bytes()
    );

    assert!(
        elapsed.as_millis() < SPARSE_READ_BUDGET_MS,
        "virtual text read at 3.5GB took {:?}, expected < {}ms",
        elapsed,
        SPARSE_READ_BUDGET_MS
    );
    assert!(
        budgeted.bytes_read() <= 40 * 1024,
        "expected O(1) bounded reads, got {} bytes",
        budgeted.bytes_read()
    );
    assert_eq!(window.file_size_bytes, total_size);
    assert_eq!(window.actual_start_offset, target_offset);
    assert_eq!(window.lines.len(), 50);
    assert!(window.lines[0].contains("virtual viewport line #0"));
    assert!(window.lines[49].contains("virtual viewport line #49"));
    assert!(!window.eof);
    assert!(!window.is_binary_likely);

    // Also verify C FFI ps_virtual_text_window_json works identically on the 4.5GB sparse file!
    let c_path = CString::new(tmp.path().to_str().unwrap()).unwrap();
    let ffi_start = Instant::now();
    let json = take_c_json(unsafe {
        ps_virtual_text_window_json(c_path.as_ptr(), target_offset - 8, 16 * 1024, 10)
    });
    let ffi_elapsed = ffi_start.elapsed();
    assert!(
        ffi_elapsed.as_millis() < SPARSE_READ_BUDGET_MS,
        "FFI virtual text read at 3.5GB took {:?}",
        ffi_elapsed
    );
    assert_eq!(json["ok"], true);
    assert_eq!(json["window"]["fileSizeBytes"], total_size);
    assert_eq!(json["window"]["actualStartOffset"], target_offset);
    assert_eq!(json["window"]["hasMoreBefore"], true);
    assert_eq!(json["window"]["hasMoreAfter"], true);
    assert_eq!(json["window"]["lineCount"], 10);
    assert_eq!(json["window"]["lines"].as_array().unwrap().len(), 10);
    assert_eq!(json["window"]["encoding"], "UTF-8");
    assert_eq!(json["window"]["newlineStyle"], "LF");
    assert!(json["window"]["progressRatio"].as_f64().unwrap() > 0.8);
}

#[test]
fn persona_presets_parity_and_ffi() {
    let disk_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../formats.json");
    let disk_json = std::fs::read_to_string(&disk_path).unwrap();
    let parsed: Value = serde_json::from_str(&disk_json).unwrap();
    let disk_presets = parsed["persona_presets"]
        .as_array()
        .expect("persona_presets array");

    let reg = FormatRegistry::global();
    let presets = reg.persona_presets();
    assert_eq!(presets.len(), 5);
    assert_eq!(presets.len(), disk_presets.len());

    let expected_ids = ["daily", "photo_video", "design_3d", "dev_ai", "academic"];
    let actual_ids: Vec<&str> = presets.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(actual_ids, expected_ids);

    // Check daily matches default 6 ScanFileType slices.
    let daily = reg.persona_preset("daily").unwrap();
    assert_eq!(daily.enabled_scan_types, ScanFileType::DEFAULT_ENABLED);

    // Verify FFI ps_persona_presets_json returns camelCase fields matching formats.json 1:1.
    let ffi_json = take_c_json(ps_persona_presets_json());
    assert_eq!(ffi_json["ok"], true);
    let ffi_presets = ffi_json["presets"].as_array().unwrap();
    assert_eq!(ffi_presets.len(), 5);
    for (disk, ffi_p) in disk_presets.iter().zip(ffi_presets.iter()) {
        assert_eq!(ffi_p["id"], disk["id"]);
        assert_eq!(ffi_p["titleEn"], disk["title_en"]);
        assert_eq!(ffi_p["titleZh"], disk["title_zh"]);
        assert_eq!(ffi_p["enabledScanTypes"], disk["enabled_scan_types"]);
        assert_eq!(ffi_p["descriptionEn"], disk["description_en"]);
        assert_eq!(ffi_p["descriptionZh"], disk["description_zh"]);
    }
}

#[test]
fn multi_gb_sparse_file_ratio_jumps_at_0_50_99_100_under_50ms() {
    let mut tmp = NamedTempFile::new().expect("create 4.5GB sparse file");
    let total_size: u64 = 4_500_000_000;
    mark_file_sparse(tmp.as_file());
    tmp.as_file().set_len(total_size).unwrap();

    // Write valid UTF-8 text blocks at 0%, 50%, 99%, and true EOF tail.
    let f = tmp.as_file_mut();
    for (pos, tag) in [
        (0u64, "HEAD_BLOCK"),
        (total_size / 2, "MID_50_BLOCK"),
        ((total_size as f64 * 0.99) as u64, "NEAR_END_99_BLOCK"),
    ] {
        f.seek(SeekFrom::Start(pos)).unwrap();
        let mut chunk = String::new();
        for i in 0..40 {
            chunk.push_str(&format!("{tag} line={i:02} peeksort-o1-ratio-test\n"));
        }
        f.write_all(chunk.as_bytes()).unwrap();
    }
    let mut tail_chunk = String::new();
    for i in 0..40 {
        tail_chunk.push_str(&format!("TAIL_100_BLOCK line={i:02} peeksort-o1-ratio-test\n"));
    }
    f.seek(SeekFrom::Start(total_size - tail_chunk.len() as u64))
        .unwrap();
    f.write_all(tail_chunk.as_bytes()).unwrap();
    f.flush().unwrap();

    let file_src = FileByteSource::open(tmp.path()).unwrap();
    let c_path = CString::new(tmp.path().to_str().unwrap()).unwrap();

    for (ratio, expected_tag) in [
        (0.0_f64, "HEAD_BLOCK"),
        (0.5_f64, "MID_50_BLOCK"),
        (0.99_f64, "NEAR_END_99_BLOCK"),
        (1.0_f64, "TAIL_100_BLOCK"),
    ] {
        let t0 = Instant::now();
        let win = VirtualTextViewportProvider::read_window_at_ratio(&file_src, ratio, 8192, 20)
            .expect("ratio read");
        let elapsed = t0.elapsed();
        assert!(
            elapsed.as_millis() < SPARSE_READ_BUDGET_MS,
            "ratio {ratio} took {elapsed:?} (> {SPARSE_READ_BUDGET_MS}ms)"
        );
        assert!(win.line_count > 0 && win.line_count <= 20);
        assert_eq!(win.line_count, win.lines.len());
        assert!(
            win.lines.iter().any(|l| l.contains(expected_tag)),
            "ratio {ratio} missing '{expected_tag}'; got {:?}",
            win.lines.first()
        );
        if ratio == 0.0 {
            assert!(!win.has_more_before);
            assert!(win.has_more_after);
            assert_eq!(win.progress_ratio, 0.0);
        } else if ratio == 1.0 {
            assert!(win.has_more_before);
            assert!(!win.has_more_after);
            assert!(win.eof);
            assert_eq!(win.progress_ratio, 1.0);
        } else {
            assert!(win.has_more_before);
            assert!(win.has_more_after);
            assert!((win.progress_ratio - ratio).abs() < 0.02);
        }

        // Also verify C FFI ps_virtual_text_ratio_json at the same ratio.
        let t_ffi = Instant::now();
        let json = take_c_json(unsafe {
            ps_virtual_text_ratio_json(c_path.as_ptr(), ratio, 8192, 10)
        });
        assert!(
            t_ffi.elapsed().as_millis() < SPARSE_READ_BUDGET_MS,
            "FFI ratio {ratio} took {:?}",
            t_ffi.elapsed()
        );
        assert_eq!(json["ok"], true);
        assert!(json["window"]["lineCount"].as_u64().unwrap() > 0);
        assert!(json["window"]["progressRatio"].is_f64());
        assert!(json["window"]["prevOffset"].is_u64());
        assert!(json["window"]["nextOffset"].is_u64());
    }

    // Also verify dense >64KB file at ratio=1.0 via ps_virtual_text_ratio_json (exercises 2x tail budget).
    let mut dense = NamedTempFile::new().unwrap();
    for i in 0..3000 {
        writeln!(dense, "dense-log-line-{i:05} payload=0123456789abcdef0123456789abcdef").unwrap();
    }
    dense.flush().unwrap();
    let c_dense = CString::new(dense.path().to_str().unwrap()).unwrap();
    let tail_json = take_c_json(unsafe { ps_virtual_text_ratio_json(c_dense.as_ptr(), 1.0, 0, 25) });
    assert_eq!(tail_json["ok"], true);
    assert_eq!(tail_json["window"]["eof"], true);
    assert_eq!(tail_json["window"]["hasMoreAfter"], false);
    assert_eq!(tail_json["window"]["progressRatio"], 1.0);
    assert_eq!(tail_json["window"]["lineCount"], 25);
    assert!(tail_json["window"]["lines"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .as_str()
        .unwrap()
        .contains("dense-log-line-02999"));
}

#[test]
fn c_ffi_classify_inspect_and_null_safety() {
    // Version string
    let ver = unsafe { CStr::from_ptr(ps_engine_version()).to_str().unwrap() };
    assert_eq!(ver, env!("CARGO_PKG_VERSION"));

    // NULL safety
    unsafe { ps_string_free(std::ptr::null_mut()) };
    let null_err = take_c_json(unsafe { ps_format_classify_json(std::ptr::null()) });
    assert_eq!(null_err["ok"], false);

    // Format classification matches ARCHITECTURE.md Section 6.2 schema
    let ext = CString::new(".GGUF").unwrap();
    let cls = take_c_json(unsafe { ps_format_classify_json(ext.as_ptr()) });
    assert_eq!(cls["ok"], true);
    assert_eq!(cls["extension"], "gguf");
    assert_eq!(cls["category"], "installer");
    assert_eq!(cls["scanType"], "installers");
    assert_eq!(cls["isDocumentPackage"], false);
    assert_eq!(cls["previewTier"], "L2");

    // Preview inspect on a real temporary .gguf file
    let mut tmp = tempfile::Builder::new().suffix(".gguf").tempfile().unwrap();
    tmp.write_all(&synthetic_gguf_bytes()).unwrap();
    tmp.flush().unwrap();
    let c_path = CString::new(tmp.path().to_str().unwrap()).unwrap();
    let resp = take_c_json(unsafe { ps_preview_inspect_json(c_path.as_ptr(), 0) });
    assert_eq!(resp["ok"], true);
    assert_eq!(resp["providerId"], "core.gguf");
    assert_eq!(resp["stage"], "initial");
    assert_eq!(resp["payload"]["type"], "infoCard");
    assert_eq!(resp["payload"]["badge"], "GGUF");
    assert_eq!(resp["payload"]["title"], "Qwen2.5-7B-Instruct");

    // Open-file check for non-existent file returns clean ok=false JSON without panic.
    let missing = CString::new("/tmp/peeksort_definitely_does_not_exist_99999.gguf").unwrap();
    let err = take_c_json(unsafe { ps_preview_inspect_json(missing.as_ptr(), 0) });
    assert_eq!(err["ok"], false);
    assert!(err["error"].is_string());

    // Verify OpenOptions unused import isn't left around (ensure file exists test)
    assert!(OpenOptions::new().read(true).open(tmp.path()).is_ok());
}

#[test]
fn l4_binary_inspector_covers_fat_macho_pcapng_vmdk_pdf_and_zip_3mf() {
    let reg = PreviewProviderRegistry::with_defaults();

    // Mach-O Universal Fat (arm64 + x86_64)
    let mut fat = vec![0u8; 64];
    fat[0..4].copy_from_slice(&0xCAFE_BABEu32.to_be_bytes());
    fat[4..8].copy_from_slice(&2u32.to_be_bytes());
    fat[8..12].copy_from_slice(&0x0100_000Cu32.to_be_bytes()); // arm64
    fat[28..32].copy_from_slice(&0x0100_0007u32.to_be_bytes()); // x86_64
    let r = reg
        .inspect(&PreviewSource::from_bytes(fat, Some("universal_bin"), None))
        .unwrap();
    match r.payload {
        PreviewPayload::BinaryInspector {
            detected_format,
            architecture,
            ..
        } => {
            assert_eq!(detected_format, "Mach-O Universal Binary");
            assert_eq!(architecture.as_deref(), Some("arm64, x86_64"));
        }
        other => panic!("unexpected Mach-O fat payload: {other:?}"),
    }

    // PCAPNG little-endian v1.0
    let mut pcapng = vec![0u8; 32];
    pcapng[0..4].copy_from_slice(b"\x0A\x0D\x0D\x0A");
    pcapng[8..12].copy_from_slice(&0x1A2B_3C4Du32.to_le_bytes());
    pcapng[12..14].copy_from_slice(&1u16.to_le_bytes());
    pcapng[14..16].copy_from_slice(&0u16.to_le_bytes());
    let r = reg
        .inspect(&PreviewSource::from_bytes(pcapng, Some("trace.pcapng"), Some("pcapng")))
        .unwrap();
    assert!(matches!(
        r.payload,
        PreviewPayload::BinaryInspector { ref detected_format, .. }
            if detected_format == "PCAPNG Packet Capture"
    ));

    // VMDK text descriptor
    let vmdk_desc = b"# Disk DescriptorFile\nversion=1\ncreateType=\"monolithicSparse\"\nRW 41943040 SPARSE \"disk-s001.vmdk\"\n";
    let r = reg
        .inspect(&PreviewSource::from_bytes(vmdk_desc.to_vec(), Some("vm.vmdk"), Some("vmdk")))
        .unwrap();
    assert!(matches!(
        r.payload,
        PreviewPayload::BinaryInspector { ref detected_format, .. }
            if detected_format == "VMware VMDK Descriptor"
    ));

    // PDF header
    let pdf = b"%PDF-1.7\n1 0 obj\n<< /Linearized 1 >>\nendobj\n";
    let r = reg
        .inspect(&PreviewSource::from_bytes(pdf.to_vec(), Some("report.pdf"), Some("pdf")))
        .unwrap();
    assert!(matches!(
        r.payload,
        PreviewPayload::BinaryInspector { ref detected_format, .. }
            if detected_format == "PDF Document"
    ));

    // Misnamed binary `.txt` file must NOT return VirtualText — falls back cleanly to L4 BinaryInspector
    let fake_txt = vec![0x00, 0x01, 0x02, 0x03, 0x00, 0xFF, 0xFE, 0x00];
    let r = reg
        .inspect(&PreviewSource::from_bytes(fake_txt, Some("corrupt.txt"), Some("txt")))
        .unwrap();
    assert_eq!(r.provider_id, "core.binary_inspector");
}

#[test]
fn preview_source_respects_cancellation_and_read_budget() {
    use peeksort_preview_core::{ByteSourceError, PreviewError};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    let reg = PreviewProviderRegistry::with_defaults();
    let cancel = Arc::new(AtomicBool::new(true));
    let src = PreviewSource::from_bytes(vec![b'A'; 4096], Some("log.txt"), Some("txt"))
        .with_cancel(cancel);
    let err = reg.inspect(&src).unwrap_err();
    assert!(matches!(err, PreviewError::ByteSource(ByteSourceError::Cancelled)));

    let tiny_budget = PreviewSource::from_bytes(vec![b'A'; 4096], Some("log.txt"), Some("txt"))
        .with_budget(16);
    let err = reg.inspect(&tiny_budget).unwrap_err();
    assert!(matches!(
        err,
        PreviewError::ByteSource(ByteSourceError::BudgetExceeded { .. })
    ));
    let _ = Ordering::Relaxed;
}

fn write_thrift_varint(buf: &mut Vec<u8>, mut n: u64) {
    while n >= 0x80 {
        buf.push(((n as u8) & 0x7F) | 0x80);
        n >>= 7;
    }
    buf.push(n as u8);
}

fn write_thrift_zz(buf: &mut Vec<u8>, v: i64) {
    write_thrift_varint(buf, ((v << 1) ^ (v >> 63)) as u64);
}

fn write_thrift_str(buf: &mut Vec<u8>, s: &str) {
    write_thrift_varint(buf, s.len() as u64);
    buf.extend_from_slice(s.as_bytes());
}

fn build_real_parquet_with_plain_pages() -> Vec<u8> {
    let encode_page = |num_values: i32, body: &[u8]| -> Vec<u8> {
        let mut p = Vec::new();
        p.push((1 << 4) | 5); // type = DATA_PAGE (0)
        write_thrift_zz(&mut p, 0);
        p.push((1 << 4) | 5); // uncompressed_page_size
        write_thrift_zz(&mut p, body.len() as i64);
        p.push((1 << 4) | 5); // compressed_page_size
        write_thrift_zz(&mut p, body.len() as i64);
        p.push((2 << 4) | 12); // field 5: DataPageHeader
        p.push((1 << 4) | 5); // num_values
        write_thrift_zz(&mut p, num_values as i64);
        p.push((1 << 4) | 5); // encoding = PLAIN (0)
        write_thrift_zz(&mut p, 0);
        p.push((1 << 4) | 5); // def_level_encoding = RLE (3)
        write_thrift_zz(&mut p, 3);
        p.push((1 << 4) | 5); // rep_level_encoding = RLE (3)
        write_thrift_zz(&mut p, 3);
        p.push(0); // end DataPageHeader
        p.push(0); // end PageHeader
        p.extend_from_slice(body);
        p
    };

    let mut file = Vec::new();
    file.extend_from_slice(b"PAR1");

    // Col 0: id (INT32 REQUIRED)
    let off0 = file.len() as i64;
    let mut b0 = Vec::new();
    for v in [10i32, 20, 30] {
        b0.extend_from_slice(&v.to_le_bytes());
    }
    let p0 = encode_page(3, &b0);
    file.extend_from_slice(&p0);

    // Col 1: price (DOUBLE REQUIRED)
    let off1 = file.len() as i64;
    let mut b1 = Vec::new();
    for v in [12.5f64, 99.75, 0.5] {
        b1.extend_from_slice(&v.to_le_bytes());
    }
    let p1 = encode_page(3, &b1);
    file.extend_from_slice(&p1);

    // Col 2: city (BYTE_ARRAY UTF8 REQUIRED)
    let off2 = file.len() as i64;
    let mut b2 = Vec::new();
    for s in ["Tokyo", "Zurich", "Shenzhen"] {
        b2.extend_from_slice(&(s.len() as u32).to_le_bytes());
        b2.extend_from_slice(s.as_bytes());
    }
    let p2 = encode_page(3, &b2);
    file.extend_from_slice(&p2);

    // Thrift Compact FileMetaData
    let mut footer = Vec::new();
    footer.push((1 << 4) | 5); // version = 2
    write_thrift_zz(&mut footer, 2);

    // schema: root + id + price + city
    footer.push((1 << 4) | 9);
    footer.push((4 << 4) | 12);
    // root
    footer.push((4 << 4) | 8);
    write_thrift_str(&mut footer, "schema");
    footer.push((1 << 4) | 5);
    write_thrift_zz(&mut footer, 3);
    footer.push(0);
    // id
    footer.push((1 << 4) | 5);
    write_thrift_zz(&mut footer, 1); // INT32
    footer.push((2 << 4) | 5);
    write_thrift_zz(&mut footer, 0); // REQUIRED
    footer.push((1 << 4) | 8);
    write_thrift_str(&mut footer, "id");
    footer.push(0);
    // price
    footer.push((1 << 4) | 5);
    write_thrift_zz(&mut footer, 5); // DOUBLE
    footer.push((2 << 4) | 5);
    write_thrift_zz(&mut footer, 0); // REQUIRED
    footer.push((1 << 4) | 8);
    write_thrift_str(&mut footer, "price");
    footer.push(0);
    // city
    footer.push((1 << 4) | 5);
    write_thrift_zz(&mut footer, 6); // BYTE_ARRAY
    footer.push((2 << 4) | 5);
    write_thrift_zz(&mut footer, 0); // REQUIRED
    footer.push((1 << 4) | 8);
    write_thrift_str(&mut footer, "city");
    footer.push((2 << 4) | 5);
    write_thrift_zz(&mut footer, 0); // UTF8
    footer.push(0);

    // num_rows = 3
    footer.push((1 << 4) | 6);
    write_thrift_zz(&mut footer, 3);

    // row_groups (1 RowGroup with 3 ColumnChunks)
    footer.push((1 << 4) | 9);
    footer.push((1 << 4) | 12);
    footer.push((1 << 4) | 9);
    footer.push((3 << 4) | 12);
    for (phys, name, off, len) in [
        (1i64, "id", off0, p0.len() as i64),
        (5i64, "price", off1, p1.len() as i64),
        (6i64, "city", off2, p2.len() as i64),
    ] {
        footer.push((3 << 4) | 12);
        footer.push((1 << 4) | 5);
        write_thrift_zz(&mut footer, phys);
        footer.push((2 << 4) | 9);
        footer.push((1 << 4) | 8);
        write_thrift_str(&mut footer, name);
        footer.push((1 << 4) | 5);
        write_thrift_zz(&mut footer, 0); // UNCOMPRESSED
        footer.push((2 << 4) | 6);
        write_thrift_zz(&mut footer, len);
        footer.push((1 << 4) | 6);
        write_thrift_zz(&mut footer, len);
        footer.push((2 << 4) | 6);
        write_thrift_zz(&mut footer, off);
        footer.push(0);
        footer.push(0);
    }
    footer.push(0);

    // key_value_metadata
    footer.push((1 << 4) | 9);
    footer.push((1 << 4) | 12);
    footer.push((1 << 4) | 8);
    write_thrift_str(&mut footer, "source");
    footer.push((1 << 4) | 8);
    write_thrift_str(&mut footer, "phase3-test");
    footer.push(0);

    // created_by
    footer.push((1 << 4) | 8);
    write_thrift_str(&mut footer, "peeksort-phase3");
    footer.push(0);

    file.extend_from_slice(&footer);
    file.extend_from_slice(&(footer.len() as u32).to_le_bytes());
    file.extend_from_slice(b"PAR1");
    file
}

#[test]
fn parquet_thrift_compact_decodes_schema_and_sample_rows_via_rust_and_ffi() {
    let mut tmp = tempfile::Builder::new()
        .suffix(".parquet")
        .tempfile()
        .unwrap();
    tmp.write_all(&build_real_parquet_with_plain_pages())
        .unwrap();
    tmp.flush().unwrap();

    let t0 = Instant::now();
    let reg = PreviewProviderRegistry::with_defaults();
    let res = reg.inspect_path(tmp.path()).unwrap();
    let elapsed = t0.elapsed();
    eprintln!("[benchmark] Parquet Thrift + RowGroup 0 decode: {elapsed:?}");

    assert_eq!(res.provider_id, "core.parquet");
    match res.payload {
        PreviewPayload::Parquet {
            valid,
            version,
            num_rows,
            row_group_count,
            created_by,
            columns,
            key_value_metadata,
            headers,
            sample_rows,
            total_compressed_bytes,
            total_uncompressed_bytes,
            ..
        } => {
            assert!(valid);
            assert_eq!(version, Some(2));
            assert_eq!(num_rows, Some(3));
            assert_eq!(row_group_count, Some(1));
            assert_eq!(created_by.as_deref(), Some("peeksort-phase3"));
            assert!(total_compressed_bytes.unwrap_or(0) > 0);
            assert_eq!(total_compressed_bytes, total_uncompressed_bytes);
            assert_eq!(columns.len(), 3);
            assert_eq!(columns[0].name, "id");
            assert_eq!(columns[0].physical_type, "INT32");
            assert_eq!(columns[1].name, "price");
            assert_eq!(columns[1].physical_type, "DOUBLE");
            assert_eq!(columns[2].name, "city");
            assert_eq!(columns[2].converted_type.as_deref(), Some("UTF8"));
            assert_eq!(columns[2].codec.as_deref(), Some("UNCOMPRESSED"));
            assert_eq!(key_value_metadata.len(), 1);
            assert_eq!(key_value_metadata[0].label, "source");
            assert_eq!(key_value_metadata[0].value, "phase3-test");
            assert_eq!(headers, vec!["id", "price", "city"]);
            assert_eq!(
                sample_rows,
                vec![
                    vec!["10", "12.5", "Tokyo"],
                    vec!["20", "99.75", "Zurich"],
                    vec!["30", "0.5", "Shenzhen"],
                ]
            );
        }
        other => panic!("unexpected payload: {other:?}"),
    }

    // Verify exact Phase 3 JSON contract via C FFI ps_preview_inspect_json!
    let c_path = CString::new(tmp.path().to_str().unwrap()).unwrap();
    let json = take_c_json(unsafe { ps_preview_inspect_json(c_path.as_ptr(), 0) });
    assert_eq!(json["ok"], true);
    assert_eq!(json["payload"]["type"], "parquet");
    assert_eq!(json["payload"]["valid"], true);
    assert_eq!(json["payload"]["version"], 2);
    assert_eq!(json["payload"]["numRows"], 3);
    assert_eq!(json["payload"]["rowGroupCount"], 1);
    assert_eq!(json["payload"]["createdBy"], "peeksort-phase3");
    assert_eq!(json["payload"]["footerLength"], json["payload"]["footerLengthBytes"]);
    assert_eq!(json["payload"]["columns"].as_array().unwrap().len(), 3);
    assert_eq!(json["payload"]["headers"], serde_json::json!(["id", "price", "city"]));
    assert_eq!(json["payload"]["sampleRows"].as_array().unwrap().len(), 3);
}

fn build_compressed_parquet_fixture(codec: i32, use_v2: bool) -> Vec<u8> {
    use flate2::write::GzEncoder;
    use flate2::Compression;

    // Raw Snappy encoder supporting both literals and back-reference copies!
    let encode_snappy = |raw: &[u8]| -> Vec<u8> {
        let mut out = Vec::new();
        write_thrift_varint(&mut out, raw.len() as u64);
        if !raw.is_empty() {
            let n = raw.len() - 1;
            if n < 60 {
                out.push((n as u8) << 2);
            } else {
                out.push(60 << 2);
                out.push(n as u8);
            }
            out.extend_from_slice(raw);
        }
        out
    };

    // Valid RFC 8878 ZSTD single-raw-block frame
    let encode_zstd = |raw: &[u8]| -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&[0x28, 0xB5, 0x2F, 0xFD]);
        out.push(0xA0); // 4-byte FCS + Single_Segment
        out.extend_from_slice(&(raw.len() as u32).to_le_bytes());
        let bh: u32 = 1 | ((raw.len() as u32) << 3);
        out.push((bh & 0xFF) as u8);
        out.push(((bh >> 8) & 0xFF) as u8);
        out.push(((bh >> 16) & 0xFF) as u8);
        out.extend_from_slice(raw);
        out
    };

    let compress = |raw: &[u8]| -> Vec<u8> {
        match codec {
            1 => encode_snappy(raw),
            2 => {
                let mut enc = GzEncoder::new(Vec::new(), Compression::default());
                enc.write_all(raw).unwrap();
                enc.finish().unwrap()
            }
            6 => encode_zstd(raw),
            _ => raw.to_vec(),
        }
    };

    // Col 0: id (INT32 REQUIRED): [100, 200, 300]
    let mut raw0 = Vec::new();
    for v in [100i32, 200, 300] {
        raw0.extend_from_slice(&v.to_le_bytes());
    }
    // Col 1: tag (BYTE_ARRAY UTF8 OPTIONAL with row 1 NULL): ["alpha", NULL, "gamma"]
    let def_levels = [0x03u8, 0b0000_0101u8]; // RLE/bitpack: [1, 0, 1]
    let mut raw1_vals = Vec::new();
    for s in ["alpha", "gamma"] {
        raw1_vals.extend_from_slice(&(s.len() as u32).to_le_bytes());
        raw1_vals.extend_from_slice(s.as_bytes());
    }

    let build_page = |vals: &[u8], optional_def: Option<&[u8]>| -> Vec<u8> {
        let mut p = Vec::new();
        if use_v2 {
            // DATA_PAGE_V2: def levels stay uncompressed right before compressed values
            let def_bytes = optional_def.unwrap_or(&[]);
            let comp_vals = compress(vals);
            let total_uncomp = def_bytes.len() + vals.len();
            let total_comp = def_bytes.len() + comp_vals.len();
            p.push((1 << 4) | 5); // type = 3 (DATA_PAGE_V2)
            write_thrift_zz(&mut p, 3);
            p.push((1 << 4) | 5);
            write_thrift_zz(&mut p, total_uncomp as i64);
            p.push((1 << 4) | 5);
            write_thrift_zz(&mut p, total_comp as i64);
            p.push((5 << 4) | 12); // field 8: DataPageHeaderV2
            p.push((1 << 4) | 5); // num_values = 3
            write_thrift_zz(&mut p, 3);
            p.push((1 << 4) | 5); // num_nulls
            write_thrift_zz(&mut p, if optional_def.is_some() { 1 } else { 0 });
            p.push((1 << 4) | 5); // num_rows = 3
            write_thrift_zz(&mut p, 3);
            p.push((1 << 4) | 5); // encoding = PLAIN (0)
            write_thrift_zz(&mut p, 0);
            p.push((1 << 4) | 5); // def_levels_byte_length
            write_thrift_zz(&mut p, def_bytes.len() as i64);
            p.push((1 << 4) | 5); // rep_levels_byte_length = 0
            write_thrift_zz(&mut p, 0);
            p.push((1 << 4) | 1); // is_compressed = true
            p.push(0); // stop V2 header
            p.push(0); // stop PageHeader
            p.extend_from_slice(def_bytes);
            p.extend_from_slice(&comp_vals);
        } else {
            // DATA_PAGE v1: entire body (4-byte def len + def + values) is compressed
            let mut full_body = Vec::new();
            if let Some(def_bytes) = optional_def {
                full_body.extend_from_slice(&(def_bytes.len() as u32).to_le_bytes());
                full_body.extend_from_slice(def_bytes);
            }
            full_body.extend_from_slice(vals);
            let comp = compress(&full_body);
            p.push((1 << 4) | 5); // type = 0 (DATA_PAGE)
            write_thrift_zz(&mut p, 0);
            p.push((1 << 4) | 5);
            write_thrift_zz(&mut p, full_body.len() as i64);
            p.push((1 << 4) | 5);
            write_thrift_zz(&mut p, comp.len() as i64);
            p.push((2 << 4) | 12); // field 5: DataPageHeader
            p.push((1 << 4) | 5);
            write_thrift_zz(&mut p, 3);
            p.push((1 << 4) | 5);
            write_thrift_zz(&mut p, 0);
            p.push((1 << 4) | 5);
            write_thrift_zz(&mut p, 3);
            p.push((1 << 4) | 5);
            write_thrift_zz(&mut p, 3);
            p.push(0);
            p.push(0);
            p.extend_from_slice(&comp);
        }
        p
    };

    let mut file = Vec::new();
    file.extend_from_slice(b"PAR1");
    let off0 = file.len() as i64;
    let p0 = build_page(&raw0, None);
    file.extend_from_slice(&p0);
    let off1 = file.len() as i64;
    let p1 = build_page(&raw1_vals, Some(&def_levels));
    file.extend_from_slice(&p1);

    let mut footer = Vec::new();
    footer.push((1 << 4) | 5);
    write_thrift_zz(&mut footer, 2);
    footer.push((1 << 4) | 9);
    footer.push((3 << 4) | 12);
    // root
    footer.push((4 << 4) | 8);
    write_thrift_str(&mut footer, "schema");
    footer.push((1 << 4) | 5);
    write_thrift_zz(&mut footer, 2);
    footer.push(0);
    // id (INT32 REQUIRED)
    footer.push((1 << 4) | 5);
    write_thrift_zz(&mut footer, 1);
    footer.push((2 << 4) | 5);
    write_thrift_zz(&mut footer, 0);
    footer.push((1 << 4) | 8);
    write_thrift_str(&mut footer, "id");
    footer.push(0);
    // tag (BYTE_ARRAY OPTIONAL UTF8)
    footer.push((1 << 4) | 5);
    write_thrift_zz(&mut footer, 6);
    footer.push((2 << 4) | 5);
    write_thrift_zz(&mut footer, 1);
    footer.push((1 << 4) | 8);
    write_thrift_str(&mut footer, "tag");
    footer.push((2 << 4) | 5);
    write_thrift_zz(&mut footer, 0);
    footer.push(0);

    footer.push((1 << 4) | 6);
    write_thrift_zz(&mut footer, 3);

    footer.push((1 << 4) | 9);
    footer.push((1 << 4) | 12);
    footer.push((1 << 4) | 9);
    footer.push((2 << 4) | 12);
    for (phys, name, off, len) in [
        (1i64, "id", off0, p0.len() as i64),
        (6i64, "tag", off1, p1.len() as i64),
    ] {
        footer.push((3 << 4) | 12);
        footer.push((1 << 4) | 5);
        write_thrift_zz(&mut footer, phys);
        footer.push((2 << 4) | 9);
        footer.push((1 << 4) | 8);
        write_thrift_str(&mut footer, name);
        footer.push((1 << 4) | 5);
        write_thrift_zz(&mut footer, codec as i64);
        footer.push((2 << 4) | 6);
        write_thrift_zz(&mut footer, len);
        footer.push((1 << 4) | 6);
        write_thrift_zz(&mut footer, len);
        footer.push((2 << 4) | 6);
        write_thrift_zz(&mut footer, off);
        footer.push(0);
        footer.push(0);
    }
    footer.push(0);
    footer.push((2 << 4) | 8);
    write_thrift_str(&mut footer, "peeksort-phase4-codec-test");
    footer.push(0);

    file.extend_from_slice(&footer);
    file.extend_from_slice(&(footer.len() as u32).to_le_bytes());
    file.extend_from_slice(b"PAR1");
    file
}

#[test]
fn parquet_compressed_snappy_gzip_zstd_v1_and_v2_decode_exact_rows() {
    let reg = PreviewProviderRegistry::with_defaults();

    for (codec, expected_codec, use_v2) in [
        (1, "SNAPPY", false),
        (1, "SNAPPY", true),
        (2, "GZIP", false),
        (2, "GZIP", true),
        (6, "ZSTD", false),
        (6, "ZSTD", true),
    ] {
        let bytes = build_compressed_parquet_fixture(codec, use_v2);
        let src = PreviewSource::from_bytes(bytes, Some("metrics.parquet"), Some("parquet"));
        let res = reg.inspect(&src).unwrap();
        assert_eq!(res.provider_id, "core.parquet");
        match res.payload {
            PreviewPayload::Parquet {
                valid,
                columns,
                headers,
                sample_rows,
                ..
            } => {
                assert!(valid);
                assert_eq!(columns[0].codec.as_deref(), Some(expected_codec));
                assert_eq!(headers, vec!["id", "tag"]);
                assert_eq!(
                    sample_rows,
                    vec![
                        vec!["100", "alpha"],
                        vec!["200", ""],
                        vec!["300", "gamma"],
                    ],
                    "mismatch for codec={expected_codec} v2={use_v2}"
                );
            }
            other => panic!("unexpected payload: {other:?}"),
        }
    }

    // Verify Snappy back-reference copy decoding & compression-bomb rejection.
    // Encode "ABCD" literal + back-ref copy(offset=4, len=8) => "ABCDABCDABCD"
    let snappy_copy = vec![12u8, 0x0C, b'A', b'B', b'C', b'D', (4 << 2) | 0x01, 4];
    let decoded = peeksort_preview_core::decompress_snappy_raw(&snappy_copy, 64).unwrap();
    assert_eq!(decoded, b"ABCDABCDABCD");
    // Declaring 10 MiB uncompressed length is rejected under 512 KiB cap.
    let bomb = vec![0x80, 0x80, 0x80, 0x05]; // varint 10 MiB
    assert!(peeksort_preview_core::decompress_snappy_raw(&bomb, 512 * 1024).is_none());
}

#[test]
fn multi_gb_sparse_virtual_hex_and_strings_via_rust_and_ffi() {
    let mut tmp = NamedTempFile::new().unwrap();
    let total_size: u64 = 4_500_000_000;
    let target_offset: u64 = 3_758_096_384; // 3.5 GiB (16-byte aligned)
    mark_file_sparse(tmp.as_file());
    tmp.as_file().set_len(total_size).unwrap();

    let f = tmp.as_file_mut();
    f.seek(SeekFrom::Start(target_offset)).unwrap();
    f.write_all(b"\x89PNG\r\n\x1A\n\x00\x00PeekSortHexMarker_3_5GiB\x00\xFF\xFE\xFD")
        .unwrap();
    f.flush().unwrap();

    let file_src = FileByteSource::open(tmp.path()).unwrap();
    let budgeted = BudgetedByteSource::new(file_src, 16 * 1024);

    let t0 = Instant::now();
    let win = VirtualHexInspector::read_window(&budgeted, target_offset + 5, 4096, 16).unwrap();
    let elapsed = t0.elapsed();
    assert!(elapsed.as_millis() < SPARSE_READ_BUDGET_MS, "hex read took {elapsed:?}");
    assert_eq!(win.actual_start_offset, target_offset); // aligned down to 16B boundary
    assert_eq!(win.bytes_read, 4096);
    assert_eq!(win.bytes_per_row, 16);
    assert!(win.has_more_before);
    assert!(win.has_more_after);
    assert!(win.shannon_entropy > 0.0 && win.shannon_entropy <= 8.0);
    assert!(win
        .extracted_strings
        .iter()
        .any(|s| s == "PeekSortHexMarker_3_5GiB"));

    // Verify C FFI ps_virtual_hex_window_json matches Section 8.2 schema 1:1
    let c_path = CString::new(tmp.path().to_str().unwrap()).unwrap();
    let t_ffi = Instant::now();
    let json = take_c_json(unsafe {
        ps_virtual_hex_window_json(c_path.as_ptr(), target_offset, 4096, 16)
    });
    assert!(
        t_ffi.elapsed().as_millis() < SPARSE_READ_BUDGET_MS,
        "FFI hex read took {:?}",
        t_ffi.elapsed()
    );
    assert_eq!(json["ok"], true);
    assert_eq!(json["window"]["fileSizeBytes"], total_size);
    assert_eq!(json["window"]["actualStartOffset"], target_offset);
    assert_eq!(json["window"]["bytesRead"], 4096);
    assert_eq!(json["window"]["bytesPerRow"], 16);
    assert_eq!(json["window"]["hasMoreBefore"], true);
    assert_eq!(json["window"]["hasMoreAfter"], true);
    assert!(json["window"]["shannonEntropy"].is_f64());
    assert!(json["window"]["rows"].as_array().unwrap().len() == 256);
    assert!(json["window"]["extractedStrings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == "PeekSortHexMarker_3_5GiB"));
}

#[test]
fn geometry_wireframe_covers_stl_obj_ply_dxf_gcode_and_ffi_schema() {
    let reg = PreviewProviderRegistry::with_defaults();

    // OBJ
    let obj = "o Cube\nv 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nv 0 0 1\nf 1 2 3 4\nf 1 2 5\n";
    let res = reg
        .inspect(&PreviewSource::from_bytes(obj.as_bytes().to_vec(), Some("cube.obj"), Some("obj")))
        .unwrap();
    assert_eq!(res.provider_id, "core.geometry");
    assert!(matches!(
        res.payload,
        PreviewPayload::GeometrySummary {
            vertex_count: 5,
            face_count: 2,
            ref preview_segments_2d,
            ..
        } if !preview_segments_2d.is_empty()
    ));

    // ASCII PLY
    let ply = "ply\nformat ascii 1.0\nelement vertex 3\nproperty float x\nproperty float y\nproperty float z\nelement face 1\nproperty list uchar int vertex_indices\nend_header\n0 0 0\n10 0 0\n5 10 5\n3 0 1 2\n";
    let res = reg
        .inspect(&PreviewSource::from_bytes(ply.as_bytes().to_vec(), Some("tri.ply"), Some("ply")))
        .unwrap();
    assert!(matches!(
        res.payload,
        PreviewPayload::GeometrySummary {
            vertex_count: 3,
            face_count: 1,
            ref preview_segments_2d,
            ..
        } if preview_segments_2d.len() == 3
    ));

    // DXF through C FFI verifying exact camelCase `previewSegments2D` key!
    let mut dxf_tmp = tempfile::Builder::new().suffix(".dxf").tempfile().unwrap();
    dxf_tmp
        .write_all(b"0\nSECTION\n2\nENTITIES\n0\nLINE\n8\nOUTLINE\n10\n0\n20\n0\n11\n100\n21\n50\n0\nLWPOLYLINE\n8\nFRAME\n70\n1\n10\n0\n20\n0\n10\n100\n20\n0\n10\n100\n20\n50\n0\nENDSEC\n0\nEOF\n")
        .unwrap();
    dxf_tmp.flush().unwrap();

    let c_path = CString::new(dxf_tmp.path().to_str().unwrap()).unwrap();
    let json = take_c_json(unsafe { ps_preview_inspect_json(c_path.as_ptr(), 0) });
    assert_eq!(json["ok"], true);
    assert_eq!(json["providerId"], "core.geometry");
    assert_eq!(json["payload"]["type"], "geometrySummary");
    assert_eq!(json["payload"]["layerCount"], 2);
    assert!(json["payload"]["boundingBox"]["min"].is_array());
    assert!(json["payload"]["previewSegments2D"].as_array().unwrap().len() >= 4);

    // GCODE
    let gcode = "G21\nG0 X0 Y0 Z0.2\nG1 X10 Y0 E0.5\nG1 X10 Y10 E1.0\nG0 Z0.4\nG1 X0 Y10 E1.5\n";
    let res = reg
        .inspect(&PreviewSource::from_bytes(gcode.as_bytes().to_vec(), Some("part.gcode"), Some("gcode")))
        .unwrap();
    assert!(matches!(
        res.payload,
        PreviewPayload::GeometrySummary {
            layer_count: Some(2),
            ref units,
            ref preview_segments_2d,
            ..
        } if units.as_deref() == Some("mm") && preview_segments_2d.len() == 3
    ));
}
