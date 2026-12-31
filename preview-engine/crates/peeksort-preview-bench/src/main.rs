use flate2::write::GzEncoder;
use flate2::Compression;
use peeksort_preview_core::{
    BudgetedByteSource, FileByteSource, PreviewPayload, PreviewProviderRegistry,
    VirtualHexInspector, VirtualTextOptions, VirtualTextViewportProvider,
};
use std::io::{Seek, SeekFrom, Write};
use std::time::{Duration, Instant};
use tempfile::Builder;

struct BenchRow {
    workload: &'static str,
    fixture_size: String,
    latency: Duration,
    detail: String,
}

fn main() {
    let reg = PreviewProviderRegistry::with_defaults();
    let mut rows = Vec::new();

    // 1. 4.5 GiB sparse .log jump to 3.5 GiB offset
    {
        let mut f = Builder::new().suffix(".log").tempfile().unwrap();
        let total = 4_500_000_000u64;
        let target = 3_758_096_384u64; // 3.5 GiB
        f.as_file().set_len(total).unwrap();
        f.as_file_mut().seek(SeekFrom::Start(target)).unwrap();
        for i in 0..120 {
            writeln!(
                f,
                "2026-12-30T05:50:{:02}Z INFO [bench] PeekSort 4.5GiB virtual viewport line #{i}",
                i % 60
            )
            .unwrap();
        }
        f.flush().unwrap();

        let src = FileByteSource::open(f.path()).unwrap();
        let budgeted = BudgetedByteSource::new(src, 128 * 1024);
        let t0 = Instant::now();
        let win = VirtualTextViewportProvider::read_window(
            &budgeted,
            VirtualTextOptions {
                offset: target,
                max_bytes: 32 * 1024,
                max_lines: 60,
                align_to_line_boundary: true,
            },
        )
        .unwrap();
        let dt = t0.elapsed();
        rows.push(BenchRow {
            workload: "4.5 GiB Sparse Text @ 3.5 GiB",
            fixture_size: "4.19 GiB".into(),
            latency: dt,
            detail: format!("{} lines, {} B read", win.line_count, budgeted.bytes_read()),
        });
    }

    // 2. 4.5 GiB sparse .bin hex + entropy + strings @ 3.5 GiB
    {
        let mut f = Builder::new().suffix(".bin").tempfile().unwrap();
        let total = 4_500_000_000u64;
        let target = 3_758_096_384u64;
        f.as_file().set_len(total).unwrap();
        f.as_file_mut().seek(SeekFrom::Start(target)).unwrap();
        let mut block = Vec::with_capacity(4096);
        for i in 0..64 {
            block.extend_from_slice(format!("PEEK_SEGMENT_{i:02}").as_bytes());
            block.extend_from_slice(&[0x00, 0xDE, 0xAD, 0xBE, 0xEF]);
        }
        f.write_all(&block).unwrap();
        f.flush().unwrap();

        let src = FileByteSource::open(f.path()).unwrap();
        let budgeted = BudgetedByteSource::new(src, 16 * 1024);
        let t0 = Instant::now();
        let win = VirtualHexInspector::read_window(&budgeted, target, 4096, 16).unwrap();
        let dt = t0.elapsed();
        rows.push(BenchRow {
            workload: "4.5 GiB Sparse Hex/Strings @ 3.5 GiB",
            fixture_size: "4.19 GiB".into(),
            latency: dt,
            detail: format!(
                "{} rows, H={:.2}, {} strings",
                win.rows.len(),
                win.shannon_entropy,
                win.extracted_strings.len()
            ),
        });
    }

    // 3-5. Compressed Parquet (SNAPPY, GZIP, ZSTD)
    for (codec_id, label, v2) in [
        (1i32, "Parquet (SNAPPY, DataPage v1)", false),
        (2i32, "Parquet (GZIP, DataPage v1)", false),
        (6i32, "Parquet (ZSTD, DataPage v2)", true),
    ] {
        let bytes = build_compressed_parquet(codec_id, v2);
        let size = bytes.len();
        let mut f = Builder::new().suffix(".parquet").tempfile().unwrap();
        f.write_all(&bytes).unwrap();
        f.flush().unwrap();

        let t0 = Instant::now();
        let res = reg.inspect_path(f.path()).unwrap();
        let dt = t0.elapsed();
        let detail = match res.payload {
            PreviewPayload::Parquet {
                headers,
                sample_rows,
                columns,
                ..
            } => format!(
                "{} cols, {} decoded rows ({})",
                columns.len(),
                sample_rows.len(),
                headers.join("/")
            ),
            _ => "unexpected".into(),
        };
        rows.push(BenchRow {
            workload: label,
            fixture_size: format!("{size} B"),
            latency: dt,
            detail,
        });
    }

    // 6. Binary STL (2,000 triangles)
    {
        let tri_count = 2000u32;
        let mut stl = vec![0u8; 84 + (tri_count as usize) * 50];
        stl[80..84].copy_from_slice(&tri_count.to_le_bytes());
        for i in 0..tri_count {
            let base = 84 + (i as usize) * 50;
            let a = (i as f32) * 0.1;
            let v0 = [a.cos() * 10.0, a.sin() * 10.0, (i as f32) * 0.02];
            let v1 = [(a + 0.2).cos() * 10.0, (a + 0.2).sin() * 10.0, (i as f32) * 0.02];
            let v2 = [a.cos() * 10.0, a.sin() * 10.0, (i as f32) * 0.02 + 1.0];
            for (vi, v) in [v0, v1, v2].iter().enumerate() {
                let off = base + 12 + vi * 12;
                stl[off..off + 4].copy_from_slice(&v[0].to_le_bytes());
                stl[off + 4..off + 8].copy_from_slice(&v[1].to_le_bytes());
                stl[off + 8..off + 12].copy_from_slice(&v[2].to_le_bytes());
            }
        }
        let mut f = Builder::new().suffix(".stl").tempfile().unwrap();
        f.write_all(&stl).unwrap();
        f.flush().unwrap();

        let t0 = Instant::now();
        let res = reg.inspect_path(f.path()).unwrap();
        let dt = t0.elapsed();
        let detail = match res.payload {
            PreviewPayload::GeometrySummary {
                face_count,
                preview_segments_2d,
                ..
            } => format!("{face_count} tris -> {} 2D segments", preview_segments_2d.len()),
            _ => "unexpected".into(),
        };
        rows.push(BenchRow {
            workload: "Binary STL Wireframe (2K tris)",
            fixture_size: format!("{} KB", stl.len() / 1024),
            latency: dt,
            detail,
        });
    }

    // 7. ASCII DXF
    {
        let mut dxf = String::from("0\nSECTION\n2\nENTITIES\n");
        for i in 0..100 {
            let x = (i as f64) * 5.0;
            dxf.push_str(&format!(
                "0\nLINE\n8\nLAYER_{}\n10\n{x}\n20\n0.0\n11\n{x}\n21\n100.0\n",
                i % 4
            ));
        }
        dxf.push_str("0\nCIRCLE\n8\nHOLES\n10\n250.0\n20\n50.0\n40\n30.0\n0\nENDSEC\n0\nEOF\n");
        let mut f = Builder::new().suffix(".dxf").tempfile().unwrap();
        f.write_all(dxf.as_bytes()).unwrap();
        f.flush().unwrap();

        let t0 = Instant::now();
        let res = reg.inspect_path(f.path()).unwrap();
        let dt = t0.elapsed();
        let detail = match res.payload {
            PreviewPayload::GeometrySummary {
                entity_count,
                layer_count,
                preview_segments_2d,
                ..
            } => format!(
                "{entity_count} entities, {} layers, {} 2D segments",
                layer_count.unwrap_or(0),
                preview_segments_2d.len()
            ),
            _ => "unexpected".into(),
        };
        rows.push(BenchRow {
            workload: "ASCII DXF CAD Wireframe",
            fixture_size: format!("{} B", dxf.len()),
            latency: dt,
            detail,
        });
    }

    // 8. GCODE toolpath
    {
        let mut gc = String::from("G21\n");
        for layer in 0..25 {
            let z = (layer as f64) * 0.2;
            gc.push_str(&format!("G0 X0 Y0 Z{z:.2}\n"));
            gc.push_str("G1 X40 Y0 E1.0\nG1 X40 Y40 E2.0\nG1 X0 Y40 E3.0\nG1 X0 Y0 E4.0\n");
        }
        let mut f = Builder::new().suffix(".gcode").tempfile().unwrap();
        f.write_all(gc.as_bytes()).unwrap();
        f.flush().unwrap();

        let t0 = Instant::now();
        let res = reg.inspect_path(f.path()).unwrap();
        let dt = t0.elapsed();
        let detail = match res.payload {
            PreviewPayload::GeometrySummary {
                layer_count,
                preview_segments_2d,
                ..
            } => format!(
                "{} Z-layers, {} 2D segments",
                layer_count.unwrap_or(0),
                preview_segments_2d.len()
            ),
            _ => "unexpected".into(),
        };
        rows.push(BenchRow {
            workload: "G-Code 3D Print Toolpath",
            fixture_size: format!("{} B", gc.len()),
            latency: dt,
            detail,
        });
    }

    // 9. GGUF header
    {
        let mut gguf = Vec::new();
        gguf.extend_from_slice(b"GGUF");
        gguf.extend_from_slice(&3u32.to_le_bytes());
        gguf.extend_from_slice(&291u64.to_le_bytes());
        gguf.extend_from_slice(&2u64.to_le_bytes());
        for (k, v) in [("general.architecture", "qwen2"), ("general.name", "Qwen2.5-7B")] {
            gguf.extend_from_slice(&(k.len() as u64).to_le_bytes());
            gguf.extend_from_slice(k.as_bytes());
            gguf.extend_from_slice(&8u32.to_le_bytes());
            gguf.extend_from_slice(&(v.len() as u64).to_le_bytes());
            gguf.extend_from_slice(v.as_bytes());
        }
        let mut f = Builder::new().suffix(".gguf").tempfile().unwrap();
        f.write_all(&gguf).unwrap();
        f.flush().unwrap();

        let t0 = Instant::now();
        let res = reg.inspect_path(f.path()).unwrap();
        let dt = t0.elapsed();
        rows.push(BenchRow {
            workload: "GGUF v3 Header Inspection",
            fixture_size: format!("{} B", gguf.len()),
            latency: dt,
            detail: format!("provider={}", res.provider_id),
        });
    }

    // 10. Torrent Bencode
    {
        let mut tor = Vec::new();
        tor.extend_from_slice(b"d8:announce29:https://tracker.test/announce4:infod6:lengthi1073741824e4:name10:distro.iso12:piece lengthi262144e6:pieces20:");
        tor.extend_from_slice(&[0x55u8; 20]);
        tor.extend_from_slice(b"ee");
        let mut f = Builder::new().suffix(".torrent").tempfile().unwrap();
        f.write_all(&tor).unwrap();
        f.flush().unwrap();

        let t0 = Instant::now();
        let res = reg.inspect_path(f.path()).unwrap();
        let dt = t0.elapsed();
        rows.push(BenchRow {
            workload: "BitTorrent Bencode Metainfo",
            fixture_size: format!("{} B", tor.len()),
            latency: dt,
            detail: format!("provider={}", res.provider_id),
        });
    }

    println!("| Workload | Fixture Size | Latency | SLA (< 20 ms) | Output Summary |");
    println!("| :--- | ---: | ---: | :-: | :--- |");
    let mut all_pass = true;
    for r in &rows {
        let ms = r.latency.as_secs_f64() * 1000.0;
        let pass = ms < 20.0;
        if !pass {
            all_pass = false;
        }
        println!(
            "| {} | {} | {:.3} ms | {} | {} |",
            r.workload,
            r.fixture_size,
            ms,
            if pass { "PASS" } else { "SLOW" },
            r.detail
        );
    }
    if !all_pass {
        std::process::exit(1);
    }
}

fn write_varint(buf: &mut Vec<u8>, mut n: u64) {
    while n >= 0x80 {
        buf.push(((n as u8) & 0x7F) | 0x80);
        n >>= 7;
    }
    buf.push(n as u8);
}

fn write_zz(buf: &mut Vec<u8>, v: i64) {
    write_varint(buf, ((v << 1) ^ (v >> 63)) as u64);
}

fn write_str(buf: &mut Vec<u8>, s: &str) {
    write_varint(buf, s.len() as u64);
    buf.extend_from_slice(s.as_bytes());
}

fn compress_snappy_literal(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    write_varint(&mut out, raw.len() as u64);
    if !raw.is_empty() {
        let n = raw.len() - 1;
        if n < 60 {
            out.push((n as u8) << 2);
        } else if n < 256 {
            out.push(60 << 2);
            out.push(n as u8);
        } else {
            out.push(61 << 2);
            out.extend_from_slice(&(n as u16).to_le_bytes());
        }
        out.extend_from_slice(raw);
    }
    out
}

fn compress_zstd_raw_frame(raw: &[u8]) -> Vec<u8> {
    // Valid RFC 8878 ZSTD frame containing a single uncompressed (Raw) block.
    let mut out = Vec::with_capacity(raw.len() + 16);
    out.extend_from_slice(&[0x28, 0xB5, 0x2F, 0xFD]); // ZSTD magic
    // Frame_Header_Descriptor: FCS_Field_Size=2 (4-byte FCS) | Single_Segment_Flag=1 -> 0xA0
    out.push(0xA0);
    out.extend_from_slice(&(raw.len() as u32).to_le_bytes());
    // Block_Header (3 bytes LE): Last_Block=1 | Block_Type=0 (Raw) | Block_Size << 3
    let bh: u32 = 1 | ((raw.len() as u32) << 3);
    out.push((bh & 0xFF) as u8);
    out.push(((bh >> 8) & 0xFF) as u8);
    out.push(((bh >> 16) & 0xFF) as u8);
    out.extend_from_slice(raw);
    out
}

fn compress_codec(codec: i32, raw: &[u8]) -> Vec<u8> {
    match codec {
        1 => compress_snappy_literal(raw),
        2 => {
            let mut enc = GzEncoder::new(Vec::new(), Compression::fast());
            enc.write_all(raw).unwrap();
            enc.finish().unwrap()
        }
        6 => compress_zstd_raw_frame(raw),
        _ => raw.to_vec(),
    }
}

fn build_compressed_parquet(codec: i32, use_v2: bool) -> Vec<u8> {
    let mut b0 = Vec::new();
    for v in 1i32..=25 {
        b0.extend_from_slice(&v.to_le_bytes());
    }
    let mut b1 = Vec::new();
    for i in 1..=25 {
        let s = format!("row-{i:02}");
        b1.extend_from_slice(&(s.len() as u32).to_le_bytes());
        b1.extend_from_slice(s.as_bytes());
    }

    let encode_page = |raw: &[u8]| -> Vec<u8> {
        let comp = compress_codec(codec, raw);
        let mut p = Vec::new();
        p.push((1 << 4) | 5);
        write_zz(&mut p, if use_v2 { 3 } else { 0 });
        p.push((1 << 4) | 5);
        write_zz(&mut p, raw.len() as i64);
        p.push((1 << 4) | 5);
        write_zz(&mut p, comp.len() as i64);
        if use_v2 {
            // field 8 (delta=5, struct=12): DataPageHeaderV2
            p.push((5 << 4) | 12);
            p.push((1 << 4) | 5); // num_values=25
            write_zz(&mut p, 25);
            p.push((1 << 4) | 5); // num_nulls=0
            write_zz(&mut p, 0);
            p.push((1 << 4) | 5); // num_rows=25
            write_zz(&mut p, 25);
            p.push((1 << 4) | 5); // encoding=PLAIN(0)
            write_zz(&mut p, 0);
            p.push((1 << 4) | 5); // def_levels_len=0
            write_zz(&mut p, 0);
            p.push((1 << 4) | 5); // rep_levels_len=0
            write_zz(&mut p, 0);
            p.push((1 << 4) | 1); // is_compressed=true
            p.push(0);
        } else {
            p.push((2 << 4) | 12); // field 5: DataPageHeader
            p.push((1 << 4) | 5);
            write_zz(&mut p, 25);
            p.push((1 << 4) | 5);
            write_zz(&mut p, 0);
            p.push((1 << 4) | 5);
            write_zz(&mut p, 3);
            p.push((1 << 4) | 5);
            write_zz(&mut p, 3);
            p.push(0);
        }
        p.push(0);
        p.extend_from_slice(&comp);
        p
    };

    let mut file = Vec::new();
    file.extend_from_slice(b"PAR1");
    let off0 = file.len() as i64;
    let p0 = encode_page(&b0);
    file.extend_from_slice(&p0);
    let off1 = file.len() as i64;
    let p1 = encode_page(&b1);
    file.extend_from_slice(&p1);

    let mut footer = Vec::new();
    footer.push((1 << 4) | 5);
    write_zz(&mut footer, 2);
    footer.push((1 << 4) | 9);
    footer.push((3 << 4) | 12);
    // root
    footer.push((4 << 4) | 8);
    write_str(&mut footer, "schema");
    footer.push((1 << 4) | 5);
    write_zz(&mut footer, 2);
    footer.push(0);
    // id
    footer.push((1 << 4) | 5);
    write_zz(&mut footer, 1);
    footer.push((2 << 4) | 5);
    write_zz(&mut footer, 0);
    footer.push((1 << 4) | 8);
    write_str(&mut footer, "id");
    footer.push(0);
    // label
    footer.push((1 << 4) | 5);
    write_zz(&mut footer, 6);
    footer.push((2 << 4) | 5);
    write_zz(&mut footer, 0);
    footer.push((1 << 4) | 8);
    write_str(&mut footer, "label");
    footer.push((2 << 4) | 5);
    write_zz(&mut footer, 0);
    footer.push(0);

    footer.push((1 << 4) | 6);
    write_zz(&mut footer, 25);

    footer.push((1 << 4) | 9);
    footer.push((1 << 4) | 12);
    footer.push((1 << 4) | 9);
    footer.push((2 << 4) | 12);
    for (phys, name, off, len) in [
        (1i64, "id", off0, p0.len() as i64),
        (6i64, "label", off1, p1.len() as i64),
    ] {
        footer.push((3 << 4) | 12);
        footer.push((1 << 4) | 5);
        write_zz(&mut footer, phys);
        footer.push((2 << 4) | 9);
        footer.push((1 << 4) | 8);
        write_str(&mut footer, name);
        footer.push((1 << 4) | 5);
        write_zz(&mut footer, codec as i64);
        footer.push((2 << 4) | 6);
        write_zz(&mut footer, len);
        footer.push((1 << 4) | 6);
        write_zz(&mut footer, len);
        footer.push((2 << 4) | 6);
        write_zz(&mut footer, off);
        footer.push(0);
        footer.push(0);
    }
    footer.push(0);
    footer.push((2 << 4) | 8);
    write_str(&mut footer, "peeksort-bench");
    footer.push(0);

    file.extend_from_slice(&footer);
    file.extend_from_slice(&(footer.len() as u32).to_le_bytes());
    file.extend_from_slice(b"PAR1");
    file
}
