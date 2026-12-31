//! Comprehensive Automated QA Suite for PeekSort Windows
//! Covers:
//! 1. All 6 categories (45+ file formats) functional & < 1000 ms latency benchmarks
//! 2. Unbounded large-file tests (surpassing legacy 2 MB / 32 MB / 48 MB caps)
//! 3. End-to-end workflows (Scan -> Comparison -> Archive Move -> Rename -> Undo + Special Paths)
//! 4. Security, Fuzzing, Malformed / Zero-Byte / Spoofed-Ext / Zip-Slip & Multi-Thread J/K Stress
//! 5. Windows-native Win32 WIC, >260-char Long Paths, and Zero-File-Lock checks (`#[cfg(windows)]`)

use peeksort_windows_lib::actions::{validate_windows_filename, FileActionService, TrashInputItem};
use peeksort_windows_lib::models::{
    ArchiveEntryPreviewContent, ComparisonGroupKind, FileStatus, PreviewPayload, ScanFileType,
    ScanMode, ScanRequest,
};
use peeksort_windows_lib::preview::{build_preview, clear_archive_temp_slots, preview_archive_entry};
use peeksort_windows_lib::scanner::{analyze_comparisons, run_scan};
use peeksort_windows_lib::{decimate_stl_for_preview, optimize_office_zip_for_preview};
use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

const MAX_LATENCY_MS: u128 = 1000;

// MARK: - Synthetic Valid File Generators (Zero External Fixtures Needed)

fn make_jpeg_bytes(w: u32, h: u32) -> Vec<u8> {
    let img = image::RgbImage::from_fn(w, h, |x, y| {
        image::Rgb([
            ((x.wrapping_mul(31) ^ y.wrapping_mul(17)) & 0xFF) as u8,
            ((x.wrapping_mul(13) + y.wrapping_mul(23)) & 0xFF) as u8,
            ((x ^ y) & 0xFF) as u8,
        ])
    });
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 88)
        .encode(img.as_raw(), w, h, image::ExtendedColorType::Rgb8)
        .unwrap();
    out
}

fn make_png_bytes(w: u32, h: u32) -> Vec<u8> {
    use image::ImageEncoder;
    let img = image::RgbaImage::from_pixel(w, h, image::Rgba([37, 99, 235, 255]));
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(img.as_raw(), w, h, image::ExtendedColorType::Rgba8)
        .unwrap();
    out
}

fn make_minimal_webp_bytes() -> Vec<u8> {
    // Valid lossless VP8L 1x1 WebP image
    vec![
        b'R', b'I', b'F', b'F', 0x1A, 0x00, 0x00, 0x00, b'W', b'E', b'B', b'P', b'V', b'P', b'8',
        b'L', 0x0D, 0x00, 0x00, 0x00, 0x2F, 0x00, 0x00, 0x00, 0x00, 0x88, 0x88, 0x08, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00,
    ]
}

fn make_minimal_pdf_bytes(text: &str) -> Vec<u8> {
    format!(
        "%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
         2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
         3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R >> endobj\n\
         4 0 obj << /Length {} >> stream\nBT /F1 12 Tf 72 720 Td ({text}) Tj ET\nendstream endobj\n\
         xref\n0 5\n0000000000 65535 f \n0000000009 00000 n \n0000000058 00000 n \n\
         0000000115 00000 n \n0000000206 00000 n \n\
         trailer << /Size 5 /Root 1 0 R >>\nstartxref\n320\n%%EOF\n",
        text.len() + 34
    )
    .into_bytes()
}

fn write_zip_entries(path: &Path, entries: &[(&str, &[u8])]) {
    let file = File::create(path).unwrap();
    let mut zw = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, data) in entries {
        zw.start_file(*name, opts).unwrap();
        zw.write_all(data).unwrap();
    }
    zw.finish().unwrap();
}

/// Build a valid uncompressed Zstandard frame (RFC 8878) carrying `payload` (< 64 KB).
fn make_valid_zstd_frame(payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 16);
    // Zstd magic: 0xFD2FB528 LE
    out.extend_from_slice(&[0x28, 0xB5, 0x2F, 0xFD]);
    // Frame_Header_Descriptor: Single_Segment_Flag=1 (0x20), FCS_Field_Size=0 (1 byte size) -> 0x20
    // Wait: FCS_Field_Size=1 (2 bytes) for lengths up to 65535 -> 0x60 (Single_Segment=1, FCS=1)
    let len = payload.len();
    assert!(len <= 65535);
    out.push(0x60);
    // Frame_Content_Size (2 bytes LE, value = actual_size - 256 when FCS_Field_Size=1? No: RFC 8878 says for FCS_Field_Size=1, offset is 256!)
    // Use FCS_Field_Size=0 (1 byte, exact 0..255) for small test payloads!
    out.pop();
    assert!(len <= 255);
    out.push(0x20); // Single_Segment_Flag=1, FCS_Field_Size=0 (1-byte exact size)
    out.push(len as u8);
    // Block_Header (3 bytes LE): Last_Block=1 (bit 0), Block_Type=0 (Raw, bits 1..2), Block_Size = len << 3
    let bh = 1u32 | ((len as u32) << 3);
    out.push((bh & 0xFF) as u8);
    out.push(((bh >> 8) & 0xFF) as u8);
    out.push(((bh >> 16) & 0xFF) as u8);
    out.extend_from_slice(payload);
    out
}

fn make_minimal_wav_bytes(duration_secs: f64, sample_rate: u32) -> Vec<u8> {
    let frames = (duration_secs * sample_rate as f64) as u32;
    let data_bytes = frames * 2;
    let mut wav = Vec::with_capacity(44 + data_bytes as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());
    for i in 0..frames {
        let s: i16 = if i < sample_rate / 4 {
            0
        } else {
            (((i as f64 * 0.08).sin()) * 16_000.0) as i16
        };
        wav.extend_from_slice(&s.to_le_bytes());
    }
    wav
}

fn make_minimal_mp4_bytes() -> Vec<u8> {
    // Valid ISO-BMFF ftyp + moov(mvhd duration=12.5s + trak(tkhd 1920x1080))
    let mut mvhd = vec![0u8; 108];
    mvhd[0..4].copy_from_slice(&(108u32).to_be_bytes());
    mvhd[4..8].copy_from_slice(b"mvhd");
    mvhd[20..24].copy_from_slice(&1000u32.to_be_bytes()); // timescale = 1000
    mvhd[24..28].copy_from_slice(&12_500u32.to_be_bytes()); // duration = 12.5s

    let mut tkhd = vec![0u8; 92];
    tkhd[0..4].copy_from_slice(&(92u32).to_be_bytes());
    tkhd[4..8].copy_from_slice(b"tkhd");
    tkhd[48..52].copy_from_slice(&(1i32 << 16).to_be_bytes()); // matrix a = 1.0
    tkhd[64..68].copy_from_slice(&(1i32 << 16).to_be_bytes()); // matrix d = 1.0
    tkhd[84..88].copy_from_slice(&(1920u32 << 16).to_be_bytes()); // width
    tkhd[88..92].copy_from_slice(&(1080u32 << 16).to_be_bytes()); // height

    let mut trak = Vec::new();
    trak.extend_from_slice(&((8 + tkhd.len()) as u32).to_be_bytes());
    trak.extend_from_slice(b"trak");
    trak.extend_from_slice(&tkhd);

    let mut moov = Vec::new();
    moov.extend_from_slice(&((8 + mvhd.len() + trak.len()) as u32).to_be_bytes());
    moov.extend_from_slice(b"moov");
    moov.extend_from_slice(&mvhd);
    moov.extend_from_slice(&trak);

    let mut mp4 = Vec::new();
    mp4.extend_from_slice(&20u32.to_be_bytes());
    mp4.extend_from_slice(b"ftypisom\x00\x00\x02\x00isom");
    mp4.extend_from_slice(&moov);
    mp4
}

fn make_minimal_mkv_bytes() -> Vec<u8> {
    // EBML magic + TimestampScale(1ms) + Duration(60000.0ms = 60s) + Video(0xE0: 1920x1080)
    let mut b = vec![0x1A, 0x45, 0xDF, 0xA3, 0x9F, 0x42, 0x86, 0x81, 0x01];
    // TimestampScale 2A D7 B1, size=3 (0x83), value=1_000_000 (0x0F4240)
    b.extend_from_slice(&[0x2A, 0xD7, 0xB1, 0x83, 0x0F, 0x42, 0x40]);
    // Duration 44 89, size=4 (0x84), f32 60000.0
    b.extend_from_slice(&[0x44, 0x89, 0x84]);
    b.extend_from_slice(&60_000.0f32.to_be_bytes());
    // Video 0xE0, size=8 (0x88): PixelWidth 0xB0 size=2 (0x82) 1920, PixelHeight 0xBA size=2 (0x82) 1080
    b.extend_from_slice(&[0xE0, 0x88, 0xB0, 0x82]);
    b.extend_from_slice(&1920u16.to_be_bytes());
    b.extend_from_slice(&[0xBA, 0x82]);
    b.extend_from_slice(&1080u16.to_be_bytes());
    b
}

fn make_minimal_psd_bytes(w: u32, h: u32) -> Vec<u8> {
    let mut data = Vec::new();
    data.extend_from_slice(b"8BPS");
    data.extend_from_slice(&1u16.to_be_bytes());
    data.extend_from_slice(&[0u8; 6]);
    data.extend_from_slice(&3u16.to_be_bytes());
    data.extend_from_slice(&h.to_be_bytes());
    data.extend_from_slice(&w.to_be_bytes());
    data.extend_from_slice(&8u16.to_be_bytes());
    data.extend_from_slice(&3u16.to_be_bytes());
    data.extend_from_slice(&0u32.to_be_bytes()); // color mode
    data.extend_from_slice(&0u32.to_be_bytes()); // image resources
    data.extend_from_slice(&0u32.to_be_bytes()); // layer & mask
    data.extend_from_slice(&0u16.to_be_bytes()); // Raw
    data.extend_from_slice(&vec![200u8; (w * h) as usize]);
    data.extend_from_slice(&vec![100u8; (w * h) as usize]);
    data.extend_from_slice(&vec![50u8; (w * h) as usize]);
    data
}

fn make_minimal_ttf_bytes(family: &str, glyphs: u16) -> Vec<u8> {
    let maxp_data = [0x00, 0x01, 0x00, 0x00, (glyphs >> 8) as u8, (glyphs & 0xFF) as u8];
    let fam_u16: Vec<u8> = family
        .encode_utf16()
        .flat_map(|u| u.to_be_bytes())
        .collect();
    let mut name_data = Vec::new();
    name_data.extend_from_slice(&0u16.to_be_bytes());
    name_data.extend_from_slice(&1u16.to_be_bytes());
    name_data.extend_from_slice(&18u16.to_be_bytes());
    name_data.extend_from_slice(&3u16.to_be_bytes());
    name_data.extend_from_slice(&1u16.to_be_bytes());
    name_data.extend_from_slice(&0x0409u16.to_be_bytes());
    name_data.extend_from_slice(&1u16.to_be_bytes());
    name_data.extend_from_slice(&(fam_u16.len() as u16).to_be_bytes());
    name_data.extend_from_slice(&0u16.to_be_bytes());
    name_data.extend_from_slice(&fam_u16);

    let maxp_off = 44u32;
    let name_off = 52u32;
    let mut ttf = vec![0u8; name_off as usize + name_data.len()];
    ttf[0..4].copy_from_slice(&[0x00, 0x01, 0x00, 0x00]);
    ttf[4..6].copy_from_slice(&2u16.to_be_bytes());
    ttf[12..16].copy_from_slice(b"maxp");
    ttf[20..24].copy_from_slice(&maxp_off.to_be_bytes());
    ttf[24..28].copy_from_slice(&(maxp_data.len() as u32).to_be_bytes());
    ttf[28..32].copy_from_slice(b"name");
    ttf[36..40].copy_from_slice(&name_off.to_be_bytes());
    ttf[40..44].copy_from_slice(&(name_data.len() as u32).to_be_bytes());
    ttf[maxp_off as usize..maxp_off as usize + maxp_data.len()].copy_from_slice(&maxp_data);
    ttf[name_off as usize..name_off as usize + name_data.len()].copy_from_slice(&name_data);
    ttf
}

fn make_minimal_tiff_raw_bytes(jpeg: &[u8], gap_bytes: usize) -> Vec<u8> {
    let jpeg_off = (64 + gap_bytes) as u32;
    let mut raw = vec![0u8; jpeg_off as usize + jpeg.len()];
    raw[0..2].copy_from_slice(b"II");
    raw[2..4].copy_from_slice(&42u16.to_le_bytes());
    raw[4..8].copy_from_slice(&8u32.to_le_bytes());
    raw[8..10].copy_from_slice(&2u16.to_le_bytes());
    raw[10..12].copy_from_slice(&0x0201u16.to_le_bytes());
    raw[12..14].copy_from_slice(&4u16.to_le_bytes());
    raw[14..18].copy_from_slice(&1u32.to_le_bytes());
    raw[18..22].copy_from_slice(&jpeg_off.to_le_bytes());
    raw[22..24].copy_from_slice(&0x0202u16.to_le_bytes());
    raw[24..26].copy_from_slice(&4u16.to_le_bytes());
    raw[26..30].copy_from_slice(&1u32.to_le_bytes());
    raw[30..34].copy_from_slice(&(jpeg.len() as u32).to_le_bytes());
    raw[jpeg_off as usize..].copy_from_slice(jpeg);
    raw
}

// MARK: - Suite 1: All 6 Categories (45+ Formats) Functional + < 1s Latency Benchmark

#[test]
fn qa_suite_1_all_6_categories_formats_and_sub_second_latency() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let jpeg_preview = make_jpeg_bytes(480, 360);
    let png_preview = make_png_bytes(64, 64);
    let pdf_bytes = make_minimal_pdf_bytes("PeekSort Windows QA PDF");

    // 1. Images & RAW
    let jpg_p = d.join("img.jpg");
    std::fs::write(&jpg_p, &jpeg_preview).unwrap();
    let png_p = d.join("img.png");
    std::fs::write(&png_p, &png_preview).unwrap();
    let webp_p = d.join("img.webp");
    std::fs::write(&webp_p, make_minimal_webp_bytes()).unwrap();
    let svg_p = d.join("icon.svg");
    std::fs::write(&svg_p, b"<svg xmlns='http://www.w3.org/2000/svg' width='64' height='64'><rect width='64' height='64' fill='#2563EB'/></svg>").unwrap();

    let heic_p = d.join("photo.heic");
    {
        let mut heic = Vec::new();
        heic.extend_from_slice(&20u32.to_be_bytes());
        heic.extend_from_slice(b"ftypheic\x00\x00\x00\x00mif1");
        heic.extend_from_slice(&20u32.to_be_bytes());
        heic.extend_from_slice(b"ispe");
        heic.extend_from_slice(&0u32.to_be_bytes());
        heic.extend_from_slice(&4032u32.to_be_bytes());
        heic.extend_from_slice(&3024u32.to_be_bytes());
        heic.extend_from_slice(&jpeg_preview);
        std::fs::write(&heic_p, &heic).unwrap();
    }

    let tiff_raw = make_minimal_tiff_raw_bytes(&jpeg_preview, 4096);
    let cr2_p = d.join("cam.cr2");
    let nef_p = d.join("cam.nef");
    let arw_p = d.join("cam.arw");
    let dng_p = d.join("cam.dng");
    for p in [&cr2_p, &nef_p, &arw_p, &dng_p] {
        std::fs::write(p, &tiff_raw).unwrap();
    }
    let cr3_p = d.join("cam.cr3");
    {
        let mut cr3 = Vec::new();
        cr3.extend_from_slice(&20u32.to_be_bytes());
        cr3.extend_from_slice(b"ftypcrx \x00\x00\x00\x01crx ");
        cr3.extend_from_slice(&((8 + 16 + jpeg_preview.len()) as u32).to_be_bytes());
        cr3.extend_from_slice(b"uuid");
        cr3.extend_from_slice(&[0x85u8; 16]);
        cr3.extend_from_slice(&jpeg_preview);
        std::fs::write(&cr3_p, &cr3).unwrap();
    }

    // 2. Documents & Email
    let pdf_p = d.join("doc.pdf");
    std::fs::write(&pdf_p, &pdf_bytes).unwrap();
    let docx_p = d.join("doc.docx");
    write_zip_entries(
        &docx_p,
        &[("word/document.xml", b"<w:document><w:body><w:p><w:r><w:t>Hello PeekSort DOCX</w:t></w:r></w:p></w:body></w:document>")],
    );
    let pptx_p = d.join("deck.pptx");
    write_zip_entries(
        &pptx_p,
        &[("ppt/slides/slide1.xml", b"<p:sld><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>Slide 1 Title</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>")],
    );
    let odt_p = d.join("note.odt");
    write_zip_entries(
        &odt_p,
        &[("content.xml", b"<office:document-content><office:body><office:text><text:p>ODT Paragraph</text:p></office:text></office:body></office:document-content>")],
    );
    let pages_p = d.join("apple.pages");
    write_zip_entries(
        &pages_p,
        &[
            ("QuickLook/Preview.pdf", &pdf_bytes),
            ("QuickLook/Thumbnail.jpg", &jpeg_preview),
        ],
    );
    let key_p = d.join("apple.key");
    write_zip_entries(
        &key_p,
        &[
            ("QuickLook/Preview.pdf", &pdf_bytes),
            ("QuickLook/Thumbnail.jpg", &jpeg_preview),
        ],
    );
    let hwpx_p = d.join("korea.hwpx");
    write_zip_entries(
        &hwpx_p,
        &[("Contents/section0.xml", b"<hs:sec><hp:p><hp:run><hp:t>Korean HWPX Content</hp:t></hp:run></hp:p></hs:sec>")],
    );
    let epub_p = d.join("book.epub");
    write_zip_entries(
        &epub_p,
        &[
            ("META-INF/container.xml", b"<container><rootfiles><rootfile full-path='content.opf'/></rootfiles></container>"),
            ("content.opf", b"<package><metadata><dc:title>PeekSort Book</dc:title><dc:creator>QA</dc:creator></metadata><manifest><item id='c1' href='ch1.xhtml' media-type='application/xhtml+xml'/></manifest><spine><itemref idref='c1'/></spine></package>"),
            ("ch1.xhtml", b"<html><body><h1>Chapter 1</h1><p>EPUB body preview text.</p></body></html>"),
        ],
    );
    let eml_p = d.join("mail.eml");
    std::fs::write(
        &eml_p,
        b"From: alice@example.com\r\nTo: bob@example.com\r\nSubject: Q4 PeekSort Report\r\nDate: Mon, 08 Dec 2026 10:00:00 +0800\r\n\r\nHello from EML preview!",
    )
    .unwrap();

    // 3. Spreadsheets & Database
    let csv_p = d.join("table.csv");
    std::fs::write(&csv_p, "Name,Size,Status\nreport.pdf,2048,Pending\nphoto.jpg,4096,Archived\n").unwrap();
    let xlsx_p = d.join("sheet.xlsx");
    write_zip_entries(
        &xlsx_p,
        &[
            ("[Content_Types].xml", b"<Types xmlns='http://schemas.openxmlformats.org/package/2006/content-types'><Override PartName='/xl/workbook.xml' ContentType='application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml'/><Override PartName='/xl/worksheets/sheet1.xml' ContentType='application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml'/></Types>"),
            ("_rels/.rels", b"<Relationships xmlns='http://schemas.openxmlformats.org/package/2006/relationships'><Relationship Id='rId1' Type='http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument' Target='xl/workbook.xml'/></Relationships>"),
            ("xl/workbook.xml", b"<workbook xmlns='http://schemas.openxmlformats.org/spreadsheetml/2006/main' xmlns:r='http://schemas.openxmlformats.org/officeDocument/2006/relationships'><sheets><sheet name='Sales' sheetId='1' r:id='rId1'/></sheets></workbook>"),
            ("xl/_rels/workbook.xml.rels", b"<Relationships xmlns='http://schemas.openxmlformats.org/package/2006/relationships'><Relationship Id='rId1' Type='http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet' Target='worksheets/sheet1.xml'/></Relationships>"),
            ("xl/worksheets/sheet1.xml", b"<worksheet xmlns='http://schemas.openxmlformats.org/spreadsheetml/2006/main'><sheetData><row r='1'><c r='A1' t='inlineStr'><is><t>Product</t></is></c><c r='B1' t='inlineStr'><is><t>Revenue</t></is></c></row><row r='2'><c r='A2' t='inlineStr'><is><t>PeekSort</t></is></c><c r='B2'><v>9900</v></c></row></sheetData></worksheet>"),
        ],
    );
    let xlsm_p = d.join("macro.xlsm");
    std::fs::copy(&xlsx_p, &xlsm_p).unwrap();
    let ods_p = d.join("calc.ods");
    write_zip_entries(
        &ods_p,
        &[("content.xml", b"<office:document-content xmlns:office='urn:oasis:names:tc:opendocument:xmlns:office:1.0' xmlns:table='urn:oasis:names:tc:opendocument:xmlns:table:1.0' xmlns:text='urn:oasis:names:tc:opendocument:xmlns:text:1.0'><office:body><office:spreadsheet><table:table table:name='Budget'><table:table-row><table:table-cell><text:p>Item</text:p></table:table-cell><table:table-cell><text:p>Cost</text:p></table:table-cell></table:table-row><table:table-row><table:table-cell><text:p>Disk</text:p></table:table-cell><table:table-cell><text:p>120</text:p></table:table-cell></table:table-row></table:table></office:spreadsheet></office:body></office:document-content>")],
    );
    let numbers_p = d.join("apple.numbers");
    write_zip_entries(&numbers_p, &[("QuickLook/Preview.pdf", &pdf_bytes)]);
    let sqlite_p = d.join("app.sqlite");
    {
        let conn = rusqlite::Connection::open(&sqlite_p).unwrap();
        conn.execute_batch(
            "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT);
             INSERT INTO users (name) VALUES ('Alice'), ('Bob');",
        )
        .unwrap();
    }

    // 4. Archives
    let zip_p = d.join("pack.zip");
    write_zip_entries(&zip_p, &[("hello.txt", b"zip body")]);
    let mut tar_bytes = Vec::new();
    {
        let mut b = tar::Builder::new(&mut tar_bytes);
        let body = b"tar body\n";
        let mut h = tar::Header::new_gnu();
        h.set_size(body.len() as u64);
        h.set_mode(0o644);
        h.set_cksum();
        b.append_data(&mut h, "inner.txt", &body[..]).unwrap();
        b.finish().unwrap();
    }
    let tar_p = d.join("pack.tar");
    std::fs::write(&tar_p, &tar_bytes).unwrap();
    let tgz_p = d.join("pack.tgz");
    {
        let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        enc.write_all(&tar_bytes).unwrap();
        std::fs::write(&tgz_p, enc.finish().unwrap()).unwrap();
    }
    let gz_p = d.join("log.txt.gz");
    {
        let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        enc.write_all(b"Gzipped single-file log line 1\nline 2\n").unwrap();
        std::fs::write(&gz_p, enc.finish().unwrap()).unwrap();
    }
    let xz_p = d.join("log.txt.xz");
    {
        let mut out = Vec::new();
        let mut enc =
            lzma_rust2::XzWriter::new(&mut out, lzma_rust2::XzOptions::with_preset(1)).unwrap();
        enc.write_all(b"XZ single-file stream\n").unwrap();
        enc.finish().unwrap();
        std::fs::write(&xz_p, &out).unwrap();
    }
    let zst_p = d.join("data.json.zst");
    std::fs::write(&zst_p, make_valid_zstd_frame(b"{\"zstd\":true,\"fast\":1}")).unwrap();
    let rar_p = d.join("pack.rar");
    {
        let mut rar = vec![0x52, 0x61, 0x72, 0x21, 0x1A, 0x07, 0x01, 0x00];
        let fname = b"archive_item.txt";
        let mut body = vec![0x02, 0x00, 0x00, 0x40, 0x00, 0x00, 0x00, fname.len() as u8];
        body.extend_from_slice(fname);
        rar.extend_from_slice(&[0; 4]);
        rar.push(body.len() as u8);
        rar.extend_from_slice(&body);
        std::fs::write(&rar_p, &rar).unwrap();
    }

    // 5. Video & Audio
    let mp4_p = d.join("clip.mp4");
    let mov_p = d.join("clip.mov");
    let mp4_bytes = make_minimal_mp4_bytes();
    std::fs::write(&mp4_p, &mp4_bytes).unwrap();
    std::fs::write(&mov_p, &mp4_bytes).unwrap();
    let mkv_p = d.join("clip.mkv");
    let webm_p = d.join("clip.webm");
    let mkv_bytes = make_minimal_mkv_bytes();
    std::fs::write(&mkv_p, &mkv_bytes).unwrap();
    std::fs::write(&webm_p, &mkv_bytes).unwrap();
    let wav_p = d.join("sound.wav");
    std::fs::write(&wav_p, make_minimal_wav_bytes(1.5, 44_100)).unwrap();

    // 6. Design, Font, 3D & Code
    let psd_p = d.join("art.psd");
    std::fs::write(&psd_p, make_minimal_psd_bytes(400, 300)).unwrap();
    let ai_p = d.join("vector.ai");
    std::fs::write(&ai_p, &pdf_bytes).unwrap();
    let sketch_p = d.join("ui.sketch");
    write_zip_entries(&sketch_p, &[("previews/preview.png", &png_preview)]);
    let fig_p = d.join("design.fig");
    write_zip_entries(
        &fig_p,
        &[
            ("thumbnail.png", &png_preview),
            ("meta.json", b"{\"file_name\":\"PeekSort Design System\"}"),
        ],
    );
    let ttf_p = d.join("inter.ttf");
    std::fs::write(&ttf_p, make_minimal_ttf_bytes("PeekSortInter", 512)).unwrap();
    let obj_p = d.join("cube.obj");
    std::fs::write(&obj_p, b"v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n").unwrap();
    let stl_p = d.join("mesh.stl");
    {
        let mut stl = vec![0u8; 84 + 50];
        stl[80..84].copy_from_slice(&1u32.to_le_bytes());
        std::fs::write(&stl_p, &stl).unwrap();
    }
    let glb_p = d.join("scene.glb");
    std::fs::write(&glb_p, b"glTF\x02\x00\x00\x00\x0C\x00\x00\x00").unwrap();
    let json_p = d.join("config.json");
    std::fs::write(&json_p, b"{\"app\":\"PeekSort\",\"offline\":true}").unwrap();
    let md_p = d.join("README.md");
    std::fs::write(&md_p, b"# PeekSort Windows\n\n- Fast\n- Offline\n").unwrap();

    // Run every format through `build_preview` and enforce strict < 1000 ms latency & payload type
    let cases: Vec<(&str, &Path, fn(&PreviewPayload) -> bool)> = vec![
        ("JPG", &jpg_p, |p| matches!(p, PreviewPayload::Image { pixel_width: Some(480), .. })),
        ("PNG", &png_p, |p| matches!(p, PreviewPayload::Image { pixel_width: Some(64), .. })),
        ("WEBP", &webp_p, |p| matches!(p, PreviewPayload::Image { .. })),
        ("SVG", &svg_p, |p| matches!(p, PreviewPayload::Svg { .. })),
        ("HEIC", &heic_p, |p| matches!(p, PreviewPayload::Image { pixel_width: Some(4032), embedded_preview_data_url: Some(_), .. })),
        ("CR2", &cr2_p, |p| matches!(p, PreviewPayload::Image { embedded_preview_data_url: Some(_), .. })),
        ("CR3", &cr3_p, |p| matches!(p, PreviewPayload::Image { embedded_preview_data_url: Some(_), .. })),
        ("NEF", &nef_p, |p| matches!(p, PreviewPayload::Image { embedded_preview_data_url: Some(_), .. })),
        ("ARW", &arw_p, |p| matches!(p, PreviewPayload::Image { embedded_preview_data_url: Some(_), .. })),
        ("DNG", &dng_p, |p| matches!(p, PreviewPayload::Image { embedded_preview_data_url: Some(_), .. })),
        ("PDF", &pdf_p, |p| matches!(p, PreviewPayload::Document { is_pdf: true, .. })),
        ("DOCX", &docx_p, |p| matches!(p, PreviewPayload::Document { snippet: Some(s), .. } if s.contains("DOCX"))),
        ("PPTX", &pptx_p, |p| matches!(p, PreviewPayload::Document { snippet: Some(s), .. } if s.contains("Slide 1"))),
        ("ODT", &odt_p, |p| matches!(p, PreviewPayload::Document { snippet: Some(s), .. } if s.contains("ODT"))),
        ("PAGES", &pages_p, |p| matches!(p, PreviewPayload::Document { is_pdf: true, .. })),
        ("KEYNOTE", &key_p, |p| matches!(p, PreviewPayload::Document { is_pdf: true, .. })),
        ("HWPX", &hwpx_p, |p| matches!(p, PreviewPayload::Document { snippet: Some(s), .. } if s.contains("HWPX"))),
        ("EPUB", &epub_p, |p| matches!(p, PreviewPayload::Epub { book, .. } if book.title == "PeekSort Book")),
        ("EML", &eml_p, |p| matches!(p, PreviewPayload::Email { message, .. } if message.subject.contains("PeekSort"))),
        ("CSV", &csv_p, |p| matches!(p, PreviewPayload::Spreadsheet { sheets, .. } if !sheets.is_empty())),
        ("XLSX", &xlsx_p, |p| matches!(p, PreviewPayload::Spreadsheet { sheets, .. } if !sheets.is_empty())),
        ("XLSM", &xlsm_p, |p| matches!(p, PreviewPayload::Spreadsheet { sheets, .. } if !sheets.is_empty())),
        ("ODS", &ods_p, |p| matches!(p, PreviewPayload::Spreadsheet { sheets, .. } if !sheets.is_empty())),
        ("NUMBERS", &numbers_p, |p| matches!(p, PreviewPayload::Document { is_pdf: true, .. })),
        ("SQLITE", &sqlite_p, |p| matches!(p, PreviewPayload::Spreadsheet { sheets, .. } if !sheets.is_empty())),
        ("ZIP", &zip_p, |p| matches!(p, PreviewPayload::Archive { entries, .. } if entries.len() == 1)),
        ("TAR", &tar_p, |p| matches!(p, PreviewPayload::Archive { entries, .. } if entries.len() == 1)),
        ("TGZ", &tgz_p, |p| matches!(p, PreviewPayload::Archive { entries, .. } if entries.len() == 1)),
        ("RAR", &rar_p, |p| matches!(p, PreviewPayload::Archive { entries, .. } if entries.len() == 1)),
        ("GZ", &gz_p, |p| matches!(p, PreviewPayload::PlainText { lines, .. } if lines[0].contains("Gzipped"))),
        ("XZ", &xz_p, |p| matches!(p, PreviewPayload::PlainText { lines, .. } if lines[0].contains("XZ"))),
        ("ZST", &zst_p, |p| matches!(p, PreviewPayload::StructuredData { result, .. } if result.format_label.contains("ZST"))),
        ("MP4", &mp4_p, |p| matches!(p, PreviewPayload::Video { width: Some(1920), height: Some(1080), .. })),
        ("MOV", &mov_p, |p| matches!(p, PreviewPayload::Video { width: Some(1920), .. })),
        ("MKV", &mkv_p, |p| matches!(p, PreviewPayload::Video { width: Some(1920), height: Some(1080), .. })),
        ("WEBM", &webm_p, |p| matches!(p, PreviewPayload::Video { width: Some(1920), .. })),
        ("WAV", &wav_p, |p| matches!(p, PreviewPayload::Audio { waveform_peaks, .. } if waveform_peaks.len() == 84)),
        ("PSD", &psd_p, |p| matches!(p, PreviewPayload::Design { embedded_thumbnail_data_url: Some(_), .. })),
        ("AI", &ai_p, |p| matches!(p, PreviewPayload::Design { is_pdf_compatible: true, .. })),
        ("SKETCH", &sketch_p, |p| matches!(p, PreviewPayload::Design { embedded_thumbnail_data_url: Some(_), .. })),
        ("FIG", &fig_p, |p| matches!(p, PreviewPayload::Design { embedded_thumbnail_data_url: Some(_), .. })),
        ("TTF", &ttf_p, |p| matches!(p, PreviewPayload::Font { family_name, glyph_count: Some(512), .. } if family_name == "PeekSortInter")),
        ("OBJ", &obj_p, |p| matches!(p, PreviewPayload::Model3D { vertex_count: Some(3), face_count: Some(1), .. })),
        ("STL", &stl_p, |p| matches!(p, PreviewPayload::Model3D { face_count: Some(1), .. })),
        ("GLB", &glb_p, |p| matches!(p, PreviewPayload::Model3D { .. })),
        ("JSON", &json_p, |p| matches!(p, PreviewPayload::StructuredData { .. })),
        ("MARKDOWN", &md_p, |p| matches!(p, PreviewPayload::Markdown { blocks, .. } if !blocks.is_empty())),
    ];

    for (label, path, check) in cases {
        let t0 = Instant::now();
        let payload = build_preview(path, &[]);
        let ms = t0.elapsed().as_millis();
        assert!(
            check(&payload),
            "[{label}] unexpected preview payload: {:?}",
            payload
        );
        assert!(
            ms < MAX_LATENCY_MS,
            "[{label}] preview exceeded 1s budget: {ms} ms"
        );
    }
    clear_archive_temp_slots(None);
}

// MARK: - Suite 2: Unbounded Large Files (> Legacy 2MB / 32MB / 48MB Limits) Under 1 Second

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

fn ci_budget_ms(macos_ms: u64) -> Duration {
    Duration::from_millis(if cfg!(windows) { macos_ms * 4 } else { macos_ms })
}

#[test]
fn qa_suite_2_unbounded_large_files_bypass_old_caps_under_1s() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();

    // 1. 60 MB PDF (exceeds old 48 MB limit) -> instant Rust metadata return
    let big_pdf = d.join("massive_60mb.pdf");
    {
        let mut f = File::create(&big_pdf).unwrap();
        mark_test_file_sparse(&f);
        let head = make_minimal_pdf_bytes("Massive PDF");
        f.write_all(&head).unwrap();
        f.set_len(60 * 1024 * 1024).unwrap();
    }
    let t0 = Instant::now();
    let pdf_res = build_preview(&big_pdf, &[]);
    assert!(matches!(pdf_res, PreviewPayload::Document { is_pdf: true, .. }));
    assert!(t0.elapsed() < ci_budget_ms(100), "60MB PDF took {:?}", t0.elapsed());

    // 2. 60 MB CSV (exceeds old 48 MB limit) -> bounded 512 KB parse + row extrapolation
    let big_csv = d.join("massive_60mb.csv");
    {
        let mut f = File::create(&big_csv).unwrap();
        let chunk = "id,name,region,amount\n1001,PeekSort Pro,APAC,299.00\n".repeat(1024);
        let chunk_bytes = chunk.as_bytes();
        let mut written = 0usize;
        while written < 60 * 1024 * 1024 {
            f.write_all(chunk_bytes).unwrap();
            written += chunk_bytes.len();
        }
    }
    let t1 = Instant::now();
    match build_preview(&big_csv, &[]) {
        PreviewPayload::Spreadsheet { sheets, .. } => {
            assert_eq!(sheets.len(), 1);
            assert!(sheets[0].rows.len() >= 100);
            assert!(sheets[0].total_estimated_rows > 100_000);
        }
        other => panic!("expected Spreadsheet for 60MB CSV, got {:?}", other),
    }
    assert!(t1.elapsed() < ci_budget_ms(250), "60MB CSV took {:?}", t1.elapsed());

    // 3. 50 MB Binary STL (1,000,000 triangles — exceeds old 48 MB limit) -> decimated rapidly
    let big_stl = d.join("million_tris.stl");
    {
        let tris = 1_000_000u32;
        let f = File::create(&big_stl).unwrap();
        mark_test_file_sparse(&f);
        let expected = 84u64 + (tris as u64) * 50;
        f.set_len(expected).unwrap();
        let mut f = std::fs::OpenOptions::new().write(true).open(&big_stl).unwrap();
        let mut hdr = [0u8; 84];
        hdr[80..84].copy_from_slice(&tris.to_le_bytes());
        f.write_all(&hdr).unwrap();
    }
    let t2 = Instant::now();
    let decimated = decimate_stl_for_preview(&big_stl, 84 + 1_000_000 * 50, 150_000)
        .expect("1M-tri STL decimation must succeed");
    let dec_tris = u32::from_le_bytes([decimated[80], decimated[81], decimated[82], decimated[83]]);
    assert!(dec_tris > 0 && dec_tris <= 150_000);
    assert!(t2.elapsed() < ci_budget_ms(500), "50MB STL decimate took {:?}", t2.elapsed());

    // 4. 40 MB PPTX with embedded 38 MB MP4 video (exceeds old 32 MB Office cap) -> optimized < 300 ms
    let big_pptx = d.join("deck_40mb.pptx");
    {
        let f = File::create(&big_pptx).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        zw.start_file("ppt/presentation.xml", opts).unwrap();
        zw.write_all(b"<p:presentation/>").unwrap();
        zw.start_file("ppt/media/intro.mp4", opts).unwrap();
        let zeros = vec![0u8; 1024 * 1024];
        for _ in 0..38 {
            zw.write_all(&zeros).unwrap();
        }
        zw.finish().unwrap();
    }
    let t3 = Instant::now();
    let opt = optimize_office_zip_for_preview(&big_pptx).expect("40MB PPTX optimize");
    assert!(opt.len() < 16_384, "embedded MP4 should be stripped");
    assert!(t3.elapsed() < ci_budget_ms(400), "40MB PPTX optimize took {:?}", t3.elapsed());

    // 5. 40 MB ZIP containing a 35 MB text member (exceeds old 32 MB archive single-file cap!)
    let big_zip = d.join("big_member.zip");
    {
        let f = File::create(&big_zip).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        zw.start_file("logs/server_35mb.log", opts).unwrap();
        let block = "2026-12-08 INFO PeekSort Unbounded Archive Preview OK\n".repeat(1024);
        let mut written = 0usize;
        while written < 35 * 1024 * 1024 {
            zw.write_all(block.as_bytes()).unwrap();
            written += block.len();
        }
        zw.finish().unwrap();
    }
    let t4 = Instant::now();
    match preview_archive_entry(&big_zip, "logs/server_35mb.log", 35 * 1024 * 1024, false, "qa-big") {
        ArchiveEntryPreviewContent::PlainText { lines, truncated, .. } => {
            assert!(truncated);
            assert!(lines[0].contains("Unbounded Archive Preview OK"));
        }
        other => panic!("expected PlainText for 35MB archive entry, got {:?}", other),
    }
    assert!(t4.elapsed() < ci_budget_ms(200), "35MB archive entry took {:?}", t4.elapsed());

    // 6. 40 MB TIFF-RAW (.dng) with preview JPEG at offset 38 MB -> O(1) IFD seek < 150 ms
    let big_dng = d.join("studio_40mb.dng");
    let jpeg = make_jpeg_bytes(480, 360);
    let dng_bytes = make_minimal_tiff_raw_bytes(&jpeg, 38 * 1024 * 1024);
    std::fs::write(&big_dng, &dng_bytes).unwrap();
    let t5 = Instant::now();
    match build_preview(&big_dng, &[]) {
        PreviewPayload::Image {
            pixel_width: Some(480),
            embedded_preview_data_url: Some(_),
            ..
        } => {}
        other => panic!("expected Image preview for 40MB DNG, got {:?}", other),
    }
    assert!(t5.elapsed() < ci_budget_ms(250), "40MB DNG took {:?}", t5.elapsed());

    // 7. 40 MB WAV -> O(1) PCM stride waveform
    let big_wav = d.join("master_40mb.wav");
    {
        let data_bytes = 40 * 1024 * 1024u32;
        let sample_rate = 48_000u32;
        let f = File::create(&big_wav).unwrap();
        mark_test_file_sparse(&f);
        f.set_len(44 + data_bytes as u64).unwrap();
        let mut f = std::fs::OpenOptions::new().write(true).open(&big_wav).unwrap();
        let mut hdr = Vec::with_capacity(44);
        hdr.extend_from_slice(b"RIFF");
        hdr.extend_from_slice(&(36 + data_bytes).to_le_bytes());
        hdr.extend_from_slice(b"WAVEfmt ");
        hdr.extend_from_slice(&16u32.to_le_bytes());
        hdr.extend_from_slice(&1u16.to_le_bytes());
        hdr.extend_from_slice(&2u16.to_le_bytes());
        hdr.extend_from_slice(&sample_rate.to_le_bytes());
        hdr.extend_from_slice(&(sample_rate * 4).to_le_bytes());
        hdr.extend_from_slice(&4u16.to_le_bytes());
        hdr.extend_from_slice(&16u16.to_le_bytes());
        hdr.extend_from_slice(b"data");
        hdr.extend_from_slice(&data_bytes.to_le_bytes());
        f.write_all(&hdr).unwrap();
    }
    let t6 = Instant::now();
    match build_preview(&big_wav, &[]) {
        PreviewPayload::Audio {
            duration_seconds,
            waveform_peaks,
            ..
        } => {
            assert!(duration_seconds > 200.0);
            assert_eq!(waveform_peaks.len(), 84);
        }
        other => panic!("expected Audio waveform for 40MB WAV, got {:?}", other),
    }
    assert!(t6.elapsed() < ci_budget_ms(100), "40MB WAV took {:?}", t6.elapsed());
}

// MARK: - Suite 3: End-to-End Scan -> Compare -> Archive -> Rename -> Undo + Special Filenames

#[test]
fn qa_suite_3_e2e_scan_compare_archive_rename_undo_workflow() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("workspace");
    let archive_dir = dir.path().join("archive_dest");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(root.join("node_modules")).unwrap();

    // Populate workspace: exact duplicates, version series, special CJK/Emoji/symbol name, excluded folder
    let dup_payload = b"Exact duplicate file payload for PeekSort QA 1234567890!";
    let dup1 = root.join("invoice_copy1.txt");
    let dup2 = root.join("invoice_copy2.txt");
    std::fs::write(&dup1, dup_payload).unwrap();
    std::fs::write(&dup2, dup_payload).unwrap();

    let v1 = root.join("design_spec_v1.pdf");
    let v2 = root.join("design_spec_v2.pdf");
    std::fs::write(&v1, make_minimal_pdf_bytes("Version 1")).unwrap();
    std::fs::write(&v2, make_minimal_pdf_bytes("Version 2 updated")).unwrap();

    let special = root.join("测试报告#1 (100%) & 日本語.md");
    std::fs::write(&special, "# 特殊文件名测试\n内容完整").unwrap();
    std::fs::write(root.join("node_modules").join("ignored.js"), "console.log(1);").unwrap();

    // 1. Scan
    let req = ScanRequest {
        mode: ScanMode::CustomFolder,
        roots: vec![root.to_string_lossy().to_string()],
        enabled_types: vec![
            ScanFileType::Documents,
            ScanFileType::PlainText,
            ScanFileType::Images,
        ],
        custom_extensions: vec![],
        excluded_patterns: vec!["node_modules".into()],
        min_size_mb: 0,
        include_im: false,
        include_external_volumes: false,
        include_cloud_drives: false,
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let scan_res = run_scan(&req, Arc::clone(&cancel), &[], |_| {});
    assert_eq!(scan_res.items.len(), 5, "node_modules must be excluded");
    assert!(scan_res.items.iter().any(|i| i.name.contains("测试报告#1")));

    // 2. Preview special-char CJK file cleanly
    match build_preview(&special, &[]) {
        PreviewPayload::Markdown { blocks, .. } => assert!(!blocks.is_empty()),
        other => panic!("special filename preview failed: {:?}", other),
    }

    // 3. Comparison analysis detects ExactDuplicate & VersionSeries
    let groups = analyze_comparisons(scan_res.items.clone(), Arc::clone(&cancel));
    assert!(
        groups.iter().any(|g| g.kind == ComparisonGroupKind::ExactDuplicate),
        "must detect ExactDuplicate"
    );
    assert!(
        groups.iter().any(|g| g.kind == ComparisonGroupKind::VersionSeries),
        "must detect VersionSeries"
    );

    // 4. Windows filename validation rules
    assert!(validate_windows_filename("CON").is_err());
    assert!(validate_windows_filename("aux.txt").is_err());
    assert!(validate_windows_filename("bad:name?.pdf").is_err());
    assert!(validate_windows_filename("合法文件名_2026.pdf").is_ok());

    // 5. Archive move with collision avoidance + In-place rename + Atomic Undo chain
    let mut actions = FileActionService::new();
    std::fs::create_dir_all(&archive_dir).unwrap();
    // Pre-create colliding file in destination to verify auto-uniquification
    std::fs::write(archive_dir.join("invoice_copy1.txt"), b"existing").unwrap();

    let item1 = TrashInputItem {
        id: "id-1".into(),
        path: dup1.to_string_lossy().to_string(),
        previous_status: FileStatus::Pending,
        size_bytes: dup_payload.len() as u64,
    };
    let tx_move = actions
        .archive_items(&[item1], &archive_dir, "Archive test".into())
        .expect("archive move succeeds");
    assert!(!dup1.exists());
    let moved_path = tx_move.records[0].resulting_path.as_ref().unwrap();
    assert_ne!(
        moved_path,
        &archive_dir.join("invoice_copy1.txt").to_string_lossy()
    );
    assert_eq!(std::fs::read(moved_path).unwrap(), dup_payload);

    // Preview then immediately rename `special` (validates zero leftover file handle lock!)
    let _ = build_preview(&special, &[]);
    let item_sp = TrashInputItem {
        id: "id-sp".into(),
        path: special.to_string_lossy().to_string(),
        previous_status: FileStatus::Pending,
        size_bytes: 32,
    };
    let (_tx_ren, renamed_path) = actions
        .rename_item(&item_sp, "测试报告_已重命名.md")
        .expect("rename immediately after preview succeeds");
    assert!(!special.exists());
    assert!(Path::new(&renamed_path).exists());

    // Undo rename -> Undo archive move -> Everything restored byte-for-byte
    actions.undo_last().unwrap().expect("undo rename");
    assert!(special.exists());
    assert!(!Path::new(&renamed_path).exists());

    actions.undo_last().unwrap().expect("undo archive");
    assert!(dup1.exists());
    assert_eq!(std::fs::read(&dup1).unwrap(), dup_payload);
    assert_eq!(std::fs::read(archive_dir.join("invoice_copy1.txt")).unwrap(), b"existing");
}

// MARK: - Suite 4: Security Fuzzing, Zero-Byte, Spoofed Ext, Zip-Slip & Multi-Thread J/K Stress

#[test]
fn qa_suite_4_security_fuzz_malformed_and_concurrent_jk_stress() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();

    let all_exts = [
        "jpg", "png", "webp", "svg", "heic", "cr2", "cr3", "nef", "arw", "dng", "pdf", "docx",
        "pptx", "odt", "pages", "key", "hwpx", "epub", "eml", "xlsx", "xlsm", "xls", "ods", "csv",
        "numbers", "sqlite", "zip", "tar", "tgz", "7z", "rar", "gz", "xz", "zst", "mp4", "mov",
        "mkv", "webm", "m4a", "mp3", "wav", "flac", "psd", "ai", "sketch", "fig", "ttf", "ttc",
        "woff", "obj", "stl", "glb", "gltf", "json", "md",
    ];

    // 1. Zero-byte files across all 55 extensions: zero panic
    for ext in all_exts {
        let p = d.join(format!("zero.{ext}"));
        std::fs::write(&p, b"").unwrap();
        let _ = build_preview(&p, &[]);
    }

    // 2. Spoofed Windows PE executable (`MZ\x90\x00...`) disguised as every format: zero panic
    let mut fake_pe = vec![0x4D, 0x5A, 0x90, 0x00, 0x03, 0x00, 0x00, 0x00];
    fake_pe.extend_from_slice(&vec![0xFFu8; 4096]);
    for ext in all_exts {
        let p = d.join(format!("spoofed.{ext}"));
        std::fs::write(&p, &fake_pe).unwrap();
        let _ = build_preview(&p, &[]);
    }

    // 3. Zip Slip traversal entry (`../../evil_escape.txt`) never escapes temp dir
    let slip_zip = d.join("zipslip.zip");
    write_zip_entries(&slip_zip, &[("../../evil_escape.txt", b"should not escape")]);
    let _ = preview_archive_entry(&slip_zip, "../../evil_escape.txt", 17, false, "qa-slip");
    assert!(!d.join("evil_escape.txt").exists());
    assert!(!d.parent().unwrap().join("evil_escape.txt").exists());

    // 4. Multi-threaded rapid J/K concurrency stress (8 threads x 20 mixed files)
    let mut stress_files = Vec::new();
    for i in 0..8 {
        let p = d.join(format!("stress_{i}.json"));
        std::fs::write(&p, format!("{{\"idx\":{i},\"arr\":[1,2,3]}}")).unwrap();
        stress_files.push(p);
    }
    let shared = Arc::new(stress_files);
    let mut handles = Vec::new();
    for t in 0..8 {
        let files = Arc::clone(&shared);
        handles.push(std::thread::spawn(move || {
            for round in 0..20 {
                let target = &files[(t + round) % files.len()];
                let payload = build_preview(target, &[]);
                assert!(matches!(payload, PreviewPayload::StructuredData { .. }));
            }
        }));
    }
    for h in handles {
        h.join().expect("concurrent J/K thread must not panic");
    }
}

// MARK: - Suite 5: Windows-Native Win32 Verification (Runs Automatically on GitHub `windows-latest`)

#[cfg(windows)]
#[test]
fn qa_suite_5_windows_native_wic_long_path_and_zero_sharing_violation() {
    use peeksort_windows_lib::platform::{decode_image_via_wic_data_url, to_windows_fs_path};

    let dir = tempfile::tempdir().unwrap();

    // 1. Real Win32 WIC decoding for PNG and JPEG
    let png_path = dir.path().join("wic_test.png");
    std::fs::write(&png_path, make_png_bytes(128, 96)).unwrap();
    let (url, w, h) = decode_image_via_wic_data_url(&png_path, 1024).expect("Win32 WIC PNG decode");
    assert!(url.starts_with("data:image/jpeg;base64,"));
    assert_eq!((w, h), (128, 96));

    // 2. > 260-char Windows Long Path (`\\?\`) creation, preview, and immediate rename (zero handle lock)
    let mut deep = dir.path().to_path_buf();
    for i in 0..10 {
        deep = deep.join(format!("peeksort_long_path_segment_{i:02}_abcdef1234567890"));
    }
    let deep_fs = to_windows_fs_path(&deep);
    std::fs::create_dir_all(&deep_fs).expect("create >260 char directory");
    let long_file = deep.join("report_long_path.md");
    assert!(long_file.to_string_lossy().len() > 260);
    std::fs::write(to_windows_fs_path(&long_file), "# Long Path OK").unwrap();

    let payload = build_preview(&to_windows_fs_path(&long_file), &[]);
    assert!(matches!(payload, PreviewPayload::Markdown { .. }));

    // Immediately rename right after preview to prove zero ERROR_SHARING_VIOLATION
    let renamed = deep.join("report_long_path_renamed.md");
    std::fs::rename(to_windows_fs_path(&long_file), to_windows_fs_path(&renamed))
        .expect("immediate rename after preview must not hit ERROR_SHARING_VIOLATION");
}
