use crate::byte_source::{ByteSource, ByteSourceError};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Maximum bytes read from head or tail during O(1) binary inspection.
const INSPECT_HEAD_LIMIT: usize = 64 * 1024;
const INSPECT_TAIL_LIMIT: usize = 64 * 1024;

/// Recognized low-level binary or container format family.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BinaryFormatKind {
    MachO,
    MachOFat,
    Elf,
    Pe,
    Wasm,
    Sqlite,
    Pdf,
    ZipContainer,
    Pcap,
    PcapNg,
    Qcow2,
    Vmdk,
    Dmg,
    Unknown,
}

/// O(1) header/footer structural inspection result for binaries, captures, and disk images.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BinaryInspection {
    pub kind: BinaryFormatKind,
    pub format_name: String,
    pub sub_format: Option<String>,
    pub file_size_bytes: u64,
    pub magic_hex: String,
    pub details: BTreeMap<String, String>,
}

/// Performs O(1) magic-byte & trailer inspection across common binary, container, and VM formats.
pub fn inspect_binary(source: &dyn ByteSource) -> Result<BinaryInspection, ByteSourceError> {
    let total_len = source.len();
    let head = source.read_head(INSPECT_HEAD_LIMIT)?;
    let magic_hex = head
        .iter()
        .take(16)
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(" ");

    // 1. SQLite 3
    if head.len() >= 100 && &head[0..16] == b"SQLite format 3\0" {
        return Ok(parse_sqlite(&head, total_len, magic_hex));
    }

    // 2. PDF
    if head.len() >= 8 && &head[0..5] == b"%PDF-" {
        return Ok(parse_pdf(&head, total_len, magic_hex));
    }

    // 3. Mach-O single & universal fat
    if head.len() >= 16 {
        let m_be = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
        match m_be {
            0xFEED_FACE | 0xCEFA_EDFE | 0xFEED_FACF | 0xCFFA_EDFE => {
                return Ok(parse_macho_single(&head, total_len, magic_hex));
            }
            0xCAFE_BABE | 0xBEBA_FECA => {
                // Distinguish Mach-O Fat from Java class file (Java minor/major version vs nfat_arch <= 32).
                let nfat = if m_be == 0xCAFE_BABE {
                    u32::from_be_bytes([head[4], head[5], head[6], head[7]])
                } else {
                    u32::from_le_bytes([head[4], head[5], head[6], head[7]])
                };
                if (1..=32).contains(&nfat) {
                    return Ok(parse_macho_fat(&head, total_len, magic_hex, m_be == 0xCAFE_BABE));
                }
            }
            _ => {}
        }
    }

    // 4. ELF
    if head.len() >= 20 && &head[0..4] == b"\x7FELF" {
        return Ok(parse_elf(&head, total_len, magic_hex));
    }

    // 5. PE (MZ + PE\0\0)
    if head.len() >= 64 && &head[0..2] == b"MZ" {
        if let Some(pe) = parse_pe(&head, source, total_len, &magic_hex)? {
            return Ok(pe);
        }
    }

    // 6. WebAssembly
    if head.len() >= 8 && &head[0..4] == b"\0asm" {
        let version = u32::from_le_bytes([head[4], head[5], head[6], head[7]]);
        let mut details = BTreeMap::new();
        details.insert("version".into(), version.to_string());
        return Ok(BinaryInspection {
            kind: BinaryFormatKind::Wasm,
            format_name: "WebAssembly Module".into(),
            sub_format: None,
            file_size_bytes: total_len,
            magic_hex,
            details,
        });
    }

    // 7. PCAPNG
    if head.len() >= 28 && &head[0..4] == b"\x0A\x0D\x0D\x0A" {
        if let Some(pcapng) = parse_pcapng(&head, total_len, &magic_hex) {
            return Ok(pcapng);
        }
    }

    // 8. PCAP (classic + nanosecond, LE + BE)
    if head.len() >= 24 {
        if let Some(pcap) = parse_pcap(&head, total_len, &magic_hex) {
            return Ok(pcap);
        }
    }

    // 9. QCOW2 virtual disk image
    if head.len() >= 72 && &head[0..4] == b"QFI\xFB" {
        return Ok(parse_qcow2(&head, total_len, magic_hex));
    }

    // 10. VMDK (sparse extent KDMV or text descriptor)
    if head.len() >= 64 && &head[0..4] == b"KDMV" {
        return Ok(parse_vmdk_sparse(&head, total_len, magic_hex));
    }
    if head.starts_with(b"# Disk DescriptorFile") {
        return Ok(parse_vmdk_descriptor(&head, total_len, magic_hex));
    }

    // 11. ZIP / 3MF / OFD / OOXML / EPUB / APK / IPA / JAR / ODF
    if head.len() >= 4
        && (head[0..4] == [0x50, 0x4B, 0x03, 0x04] || head[0..4] == [0x50, 0x4B, 0x05, 0x06])
    {
        return parse_zip_container(&head, source, total_len, magic_hex);
    }

    // 12. Apple DMG (`koly` 512-byte UDIF trailer at EOF)
    if total_len >= 512 {
        let mut trailer = [0u8; 512];
        source.read_exact_at(total_len - 512, &mut trailer)?;
        if &trailer[0..4] == b"koly" {
            return Ok(parse_dmg_koly(&trailer, total_len, magic_hex));
        }
    }

    Ok(BinaryInspection {
        kind: BinaryFormatKind::Unknown,
        format_name: "Binary Data".into(),
        sub_format: None,
        file_size_bytes: total_len,
        magic_hex,
        details: BTreeMap::new(),
    })
}

fn parse_sqlite(head: &[u8], total_len: u64, magic_hex: String) -> BinaryInspection {
    let raw_page_size = u16::from_be_bytes([head[16], head[17]]) as u32;
    let page_size = if raw_page_size == 1 { 65536 } else { raw_page_size };
    let page_count = u32::from_be_bytes([head[28], head[29], head[30], head[31]]);
    let text_encoding = match u32::from_be_bytes([head[56], head[57], head[58], head[59]]) {
        1 => "UTF-8",
        2 => "UTF-16LE",
        3 => "UTF-16BE",
        _ => "Unknown",
    };
    let mut details = BTreeMap::new();
    details.insert("pageSize".into(), page_size.to_string());
    if page_count > 0 {
        details.insert("pageCount".into(), page_count.to_string());
    }
    details.insert("encoding".into(), text_encoding.into());
    BinaryInspection {
        kind: BinaryFormatKind::Sqlite,
        format_name: "SQLite 3 Database".into(),
        sub_format: None,
        file_size_bytes: total_len,
        magic_hex,
        details,
    }
}

fn parse_pdf(head: &[u8], total_len: u64, magic_hex: String) -> BinaryInspection {
    let end = head
        .iter()
        .take(16)
        .position(|&b| b == b'\r' || b == b'\n')
        .unwrap_or(8.min(head.len()));
    let version = String::from_utf8_lossy(&head[5..end]).trim().to_owned();
    let linearized = head[..head.len().min(1024)]
        .windows(10)
        .any(|w| w == b"/Linearized" || w == b"Linearized");
    let mut details = BTreeMap::new();
    details.insert("pdfVersion".into(), version);
    details.insert("linearized".into(), linearized.to_string());
    BinaryInspection {
        kind: BinaryFormatKind::Pdf,
        format_name: "PDF Document".into(),
        sub_format: None,
        file_size_bytes: total_len,
        magic_hex,
        details,
    }
}

fn parse_macho_single(head: &[u8], total_len: u64, magic_hex: String) -> BinaryInspection {
    let magic = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
    let is_le = matches!(magic, 0xCEFA_EDFE | 0xCFFA_EDFE);
    let is_64 = matches!(magic, 0xFEED_FACF | 0xCFFA_EDFE);
    let read_u32 = |off: usize| -> u32 {
        let b = [head[off], head[off + 1], head[off + 2], head[off + 3]];
        if is_le { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) }
    };
    let cputype = read_u32(4);
    let filetype = read_u32(12);
    let arch = macho_cpu_name(cputype);
    let kind_name = match filetype {
        1 => "Object",
        2 => "Executable",
        6 => "Dynamic Library",
        8 => "Bundle",
        10 => "dSYM Companion",
        _ => "Binary",
    };

    let mut details = BTreeMap::new();
    details.insert("arch".into(), arch.into());
    details.insert("bits".into(), if is_64 { "64" } else { "32" }.into());
    details.insert("machFileType".into(), kind_name.into());

    BinaryInspection {
        kind: BinaryFormatKind::MachO,
        format_name: "Mach-O Binary".into(),
        sub_format: Some(format!("{arch} {kind_name}")),
        file_size_bytes: total_len,
        magic_hex,
        details,
    }
}

fn parse_macho_fat(
    head: &[u8],
    total_len: u64,
    magic_hex: String,
    big_endian: bool,
) -> BinaryInspection {
    let read_u32 = |off: usize| -> u32 {
        let b = [head[off], head[off + 1], head[off + 2], head[off + 3]];
        if big_endian { u32::from_be_bytes(b) } else { u32::from_le_bytes(b) }
    };
    let nfat = read_u32(4).min(16) as usize;
    let mut archs = Vec::new();
    for i in 0..nfat {
        let off = 8 + i * 20;
        if off + 4 <= head.len() {
            archs.push(macho_cpu_name(read_u32(off)));
        }
    }
    let mut details = BTreeMap::new();
    details.insert("sliceCount".into(), nfat.to_string());
    details.insert("architectures".into(), archs.join(", "));
    BinaryInspection {
        kind: BinaryFormatKind::MachOFat,
        format_name: "Mach-O Universal Binary".into(),
        sub_format: Some(archs.join(" + ")),
        file_size_bytes: total_len,
        magic_hex,
        details,
    }
}

fn macho_cpu_name(cputype: u32) -> &'static str {
    match cputype {
        0x0100_000C => "arm64",
        0x0100_0007 => "x86_64",
        0x0000_0007 => "i386",
        0x0000_000C => "arm",
        0x0100_0012 => "ppc64",
        0x0000_0012 => "ppc",
        _ => "unknown",
    }
}

fn parse_elf(head: &[u8], total_len: u64, magic_hex: String) -> BinaryInspection {
    let bits = match head[4] {
        1 => "32",
        2 => "64",
        _ => "unknown",
    };
    let is_le = head[5] != 2;
    let read_u16 = |off: usize| -> u16 {
        let b = [head[off], head[off + 1]];
        if is_le { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) }
    };
    let e_type = match read_u16(16) {
        1 => "Relocatable",
        2 => "Executable",
        3 => "Shared Object / PIE",
        4 => "Core Dump",
        _ => "Unknown",
    };
    let machine = match read_u16(18) {
        0x03 => "x86",
        0x28 => "ARM",
        0x3E => "x86_64",
        0xB7 => "AArch64",
        0xF3 => "RISC-V",
        _ => "Other",
    };

    let mut details = BTreeMap::new();
    details.insert("bits".into(), bits.into());
    details.insert("endian".into(), if is_le { "little" } else { "big" }.into());
    details.insert("elfType".into(), e_type.into());
    details.insert("arch".into(), machine.into());

    BinaryInspection {
        kind: BinaryFormatKind::Elf,
        format_name: "ELF Binary".into(),
        sub_format: Some(format!("{machine} {e_type}")),
        file_size_bytes: total_len,
        magic_hex,
        details,
    }
}

fn parse_pe(
    head: &[u8],
    source: &dyn ByteSource,
    total_len: u64,
    magic_hex: &str,
) -> Result<Option<BinaryInspection>, ByteSourceError> {
    let pe_offset = u32::from_le_bytes([head[60], head[61], head[62], head[63]]) as u64;
    if pe_offset + 24 > total_len {
        return Ok(None);
    }
    let mut pe_hdr = [0u8; 24];
    source.read_exact_at(pe_offset, &mut pe_hdr)?;
    if &pe_hdr[0..4] != b"PE\0\0" {
        return Ok(None);
    }
    let machine = u16::from_le_bytes([pe_hdr[4], pe_hdr[5]]);
    let sections = u16::from_le_bytes([pe_hdr[6], pe_hdr[7]]);
    let characteristics = u16::from_le_bytes([pe_hdr[22], pe_hdr[23]]);
    let is_dll = (characteristics & 0x2000) != 0;
    let arch = match machine {
        0x8664 => "x64",
        0x014C => "x86",
        0xAA64 => "ARM64",
        0x01C4 => "ARM",
        _ => "Unknown",
    };

    let mut details = BTreeMap::new();
    details.insert("arch".into(), arch.into());
    details.insert("sections".into(), sections.to_string());
    details.insert("isDll".into(), is_dll.to_string());

    Ok(Some(BinaryInspection {
        kind: BinaryFormatKind::Pe,
        format_name: if is_dll { "Windows DLL (PE)" } else { "Windows Executable (PE)" }.into(),
        sub_format: Some(arch.into()),
        file_size_bytes: total_len,
        magic_hex: magic_hex.to_owned(),
        details,
    }))
}

fn parse_pcap(head: &[u8], total_len: u64, magic_hex: &str) -> Option<BinaryInspection> {
    let raw_magic = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
    let (is_le, precision) = match raw_magic {
        0xA1B2_C3D4 => (false, "microsecond"),
        0xD4C3_B2A1 => (true, "microsecond"),
        0xA1B2_3C4D => (false, "nanosecond"),
        0x4D3C_B2A1 => (true, "nanosecond"),
        _ => return None,
    };
    let read_u16 = |off: usize| -> u16 {
        let b = [head[off], head[off + 1]];
        if is_le { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) }
    };
    let read_u32 = |off: usize| -> u32 {
        let b = [head[off], head[off + 1], head[off + 2], head[off + 3]];
        if is_le { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) }
    };
    let major = read_u16(4);
    let minor = read_u16(6);
    let snaplen = read_u32(16);
    let network = read_u32(20);
    let link_type = match network {
        1 => "Ethernet",
        101 => "Raw IP",
        105 => "IEEE 802.11 Wi-Fi",
        113 => "Linux SLL",
        127 => "Radiotap 802.11",
        _ => "Other",
    };

    let mut details = BTreeMap::new();
    details.insert("version".into(), format!("{major}.{minor}"));
    details.insert("precision".into(), precision.into());
    details.insert("snaplen".into(), snaplen.to_string());
    details.insert("linkType".into(), link_type.into());
    details.insert("endian".into(), if is_le { "little" } else { "big" }.into());

    Some(BinaryInspection {
        kind: BinaryFormatKind::Pcap,
        format_name: "PCAP Packet Capture".into(),
        sub_format: Some(link_type.into()),
        file_size_bytes: total_len,
        magic_hex: magic_hex.to_owned(),
        details,
    })
}

fn parse_pcapng(head: &[u8], total_len: u64, magic_hex: &str) -> Option<BinaryInspection> {
    let bom = u32::from_be_bytes([head[8], head[9], head[10], head[11]]);
    let is_le = match bom {
        0x4D3C_2B1A => true,
        0x1A2B_3C4D => false,
        _ => return None,
    };
    let read_u16 = |off: usize| -> u16 {
        let b = [head[off], head[off + 1]];
        if is_le { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) }
    };
    let major = read_u16(12);
    let minor = read_u16(14);
    let mut details = BTreeMap::new();
    details.insert("version".into(), format!("{major}.{minor}"));
    details.insert("endian".into(), if is_le { "little" } else { "big" }.into());

    Some(BinaryInspection {
        kind: BinaryFormatKind::PcapNg,
        format_name: "PCAPNG Packet Capture".into(),
        sub_format: Some(format!("v{major}.{minor}")),
        file_size_bytes: total_len,
        magic_hex: magic_hex.to_owned(),
        details,
    })
}

fn parse_qcow2(head: &[u8], total_len: u64, magic_hex: String) -> BinaryInspection {
    let version = u32::from_be_bytes([head[4], head[5], head[6], head[7]]);
    let backing_file_offset = u64::from_be_bytes([
        head[8], head[9], head[10], head[11], head[12], head[13], head[14], head[15],
    ]);
    let cluster_bits = u32::from_be_bytes([head[20], head[21], head[22], head[23]]);
    let virtual_size = u64::from_be_bytes([
        head[24], head[25], head[26], head[27], head[28], head[29], head[30], head[31],
    ]);
    let cluster_size = 1u64.checked_shl(cluster_bits.min(30)).unwrap_or(0);

    let mut details = BTreeMap::new();
    details.insert("version".into(), version.to_string());
    details.insert("virtualSizeBytes".into(), virtual_size.to_string());
    details.insert("clusterSizeBytes".into(), cluster_size.to_string());
    details.insert(
        "hasBackingFile".into(),
        (backing_file_offset != 0).to_string(),
    );

    BinaryInspection {
        kind: BinaryFormatKind::Qcow2,
        format_name: "QEMU QCOW2 Disk Image".into(),
        sub_format: Some(format!("v{version}")),
        file_size_bytes: total_len,
        magic_hex,
        details,
    }
}

fn parse_vmdk_sparse(head: &[u8], total_len: u64, magic_hex: String) -> BinaryInspection {
    let version = u32::from_le_bytes([head[4], head[5], head[6], head[7]]);
    let capacity_sectors = u64::from_le_bytes([
        head[12], head[13], head[14], head[15], head[16], head[17], head[18], head[19],
    ]);
    let grain_sectors = u64::from_le_bytes([
        head[20], head[21], head[22], head[23], head[24], head[25], head[26], head[27],
    ]);
    let virtual_bytes = capacity_sectors.saturating_mul(512);

    let mut details = BTreeMap::new();
    details.insert("version".into(), version.to_string());
    details.insert("virtualSizeBytes".into(), virtual_bytes.to_string());
    details.insert("grainSizeBytes".into(), grain_sectors.saturating_mul(512).to_string());

    BinaryInspection {
        kind: BinaryFormatKind::Vmdk,
        format_name: "VMware VMDK Sparse Disk".into(),
        sub_format: Some(format!("v{version}")),
        file_size_bytes: total_len,
        magic_hex,
        details,
    }
}

fn parse_vmdk_descriptor(head: &[u8], total_len: u64, magic_hex: String) -> BinaryInspection {
    let text = String::from_utf8_lossy(&head[..head.len().min(4096)]);
    let mut details = BTreeMap::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("createType=") {
            details.insert("createType".into(), rest.trim_matches('"').to_owned());
        } else if let Some(rest) = trimmed.strip_prefix("RW ") {
            if let Some(sectors_str) = rest.split_whitespace().next() {
                if let Ok(sectors) = sectors_str.parse::<u64>() {
                    details.insert(
                        "virtualSizeBytes".into(),
                        sectors.saturating_mul(512).to_string(),
                    );
                }
            }
        }
    }
    BinaryInspection {
        kind: BinaryFormatKind::Vmdk,
        format_name: "VMware VMDK Descriptor".into(),
        sub_format: details.get("createType").cloned(),
        file_size_bytes: total_len,
        magic_hex,
        details,
    }
}

fn parse_dmg_koly(trailer: &[u8; 512], total_len: u64, magic_hex: String) -> BinaryInspection {
    let version = u32::from_be_bytes([trailer[4], trailer[5], trailer[6], trailer[7]]);
    let data_fork_len = u64::from_be_bytes([
        trailer[32], trailer[33], trailer[34], trailer[35], trailer[36], trailer[37], trailer[38],
        trailer[39],
    ]);
    let xml_len = u64::from_be_bytes([
        trailer[224], trailer[225], trailer[226], trailer[227], trailer[228], trailer[229],
        trailer[230], trailer[231],
    ]);
    let sector_count = u64::from_be_bytes([
        trailer[492], trailer[493], trailer[494], trailer[495], trailer[496], trailer[497],
        trailer[498], trailer[499],
    ]);
    let virtual_size = sector_count.saturating_mul(512);

    let mut details = BTreeMap::new();
    details.insert("udifVersion".into(), version.to_string());
    details.insert("sectorCount".into(), sector_count.to_string());
    details.insert("virtualSizeBytes".into(), virtual_size.to_string());
    details.insert("dataForkBytes".into(), data_fork_len.to_string());
    details.insert("plistXmlBytes".into(), xml_len.to_string());

    BinaryInspection {
        kind: BinaryFormatKind::Dmg,
        format_name: "Apple Disk Image (UDIF DMG)".into(),
        sub_format: Some(format!("UDIF v{version}")),
        file_size_bytes: total_len,
        magic_hex,
        details,
    }
}

fn parse_zip_container(
    head: &[u8],
    source: &dyn ByteSource,
    total_len: u64,
    magic_hex: String,
) -> Result<BinaryInspection, ByteSourceError> {
    let (_, tail) = source.read_tail(INSPECT_TAIL_LIMIT)?;

    // Collect entry names from EOCD + central directory (tail) or local headers (head).
    let mut entry_count: Option<u16> = None;
    let mut sniff_names = Vec::new();

    if let Some(eocd_pos) = find_zip_eocd(&tail) {
        if eocd_pos + 22 <= tail.len() {
            entry_count = Some(u16::from_le_bytes([
                tail[eocd_pos + 10],
                tail[eocd_pos + 11],
            ]));
        }
        // Scan central directory headers (`PK\x01\x02`) inside `tail`.
        let mut pos = 0usize;
        while pos + 46 <= eocd_pos && sniff_names.len() < 128 {
            if tail[pos..pos + 4] == [0x50, 0x4B, 0x01, 0x02] {
                let name_len = u16::from_le_bytes([tail[pos + 28], tail[pos + 29]]) as usize;
                let extra_len = u16::from_le_bytes([tail[pos + 30], tail[pos + 31]]) as usize;
                let comment_len = u16::from_le_bytes([tail[pos + 32], tail[pos + 33]]) as usize;
                if pos + 46 + name_len <= eocd_pos {
                    let name = String::from_utf8_lossy(&tail[pos + 46..pos + 46 + name_len])
                        .into_owned();
                    sniff_names.push(name);
                    pos += 46 + name_len + extra_len + comment_len;
                    continue;
                }
            }
            pos += 1;
        }
    }

    // Fallback: inspect first local file header name in `head`.
    if sniff_names.is_empty() && head.len() >= 30 && head[0..4] == [0x50, 0x4B, 0x03, 0x04] {
        let name_len = u16::from_le_bytes([head[26], head[27]]) as usize;
        if 30 + name_len <= head.len() {
            sniff_names.push(String::from_utf8_lossy(&head[30..30 + name_len]).into_owned());
        }
    }

    let sub_format = classify_zip_subformat(&sniff_names);
    let mut details = BTreeMap::new();
    if let Some(count) = entry_count {
        details.insert("entryCount".into(), count.to_string());
    }
    if let Some(ref sub) = sub_format {
        details.insert("containerType".into(), sub.clone());
    }

    let format_name = match sub_format.as_deref() {
        Some("3MF") => "3D Manufacturing Format (3MF)",
        Some("OFD") => "Open Fixed-layout Document (OFD)",
        Some("DOCX") => "Microsoft Word OOXML (DOCX)",
        Some("XLSX") => "Microsoft Excel OOXML (XLSX)",
        Some("PPTX") => "Microsoft PowerPoint OOXML (PPTX)",
        Some("EPUB") => "EPUB E-Book Container",
        Some("APK") => "Android Package (APK)",
        Some("IPA") => "iOS App Archive (IPA)",
        Some("JAR") => "Java Archive (JAR)",
        Some("ODF") => "OpenDocument Container (ODF)",
        _ => "ZIP Archive Container",
    };

    Ok(BinaryInspection {
        kind: BinaryFormatKind::ZipContainer,
        format_name: format_name.into(),
        sub_format,
        file_size_bytes: total_len,
        magic_hex,
        details,
    })
}

fn find_zip_eocd(tail: &[u8]) -> Option<usize> {
    if tail.len() < 22 {
        return None;
    }
    for i in (0..=tail.len() - 22).rev() {
        if tail[i..i + 4] == [0x50, 0x4B, 0x05, 0x06] {
            return Some(i);
        }
    }
    None
}

fn classify_zip_subformat(names: &[String]) -> Option<String> {
    let has = |pred: &dyn Fn(&str) -> bool| names.iter().any(|n| pred(n));
    if has(&|n| n.eq_ignore_ascii_case("OFD.xml")) {
        return Some("OFD".into());
    }
    if has(&|n| n.eq_ignore_ascii_case("3D/3dmodel.model") || n.ends_with(".model")) {
        return Some("3MF".into());
    }
    if has(&|n| n == "word/document.xml") {
        return Some("DOCX".into());
    }
    if has(&|n| n == "xl/workbook.xml") {
        return Some("XLSX".into());
    }
    if has(&|n| n == "ppt/presentation.xml") {
        return Some("PPTX".into());
    }
    if has(&|n| n == "META-INF/container.xml") {
        return Some("EPUB".into());
    }
    if has(&|n| n == "AndroidManifest.xml") {
        return Some("APK".into());
    }
    if has(&|n| n.starts_with("Payload/") && n.contains(".app/")) {
        return Some("IPA".into());
    }
    if has(&|n| n == "META-INF/MANIFEST.MF") {
        return Some("JAR".into());
    }
    if has(&|n| n == "mimetype") && has(&|n| n == "content.xml") {
        return Some("ODF".into());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::byte_source::MemoryByteSource;

    #[test]
    fn detects_pcap_qcow2_and_dmg_koly() {
        // PCAP little-endian microsecond Ethernet
        let mut pcap = vec![0u8; 24];
        pcap[0..4].copy_from_slice(&0xD4C3_B2A1u32.to_be_bytes());
        pcap[4..6].copy_from_slice(&2u16.to_le_bytes());
        pcap[6..8].copy_from_slice(&4u16.to_le_bytes());
        pcap[16..20].copy_from_slice(&65535u32.to_le_bytes());
        pcap[20..24].copy_from_slice(&1u32.to_le_bytes());
        let res = inspect_binary(&MemoryByteSource::from_vec(pcap)).unwrap();
        assert_eq!(res.kind, BinaryFormatKind::Pcap);
        assert_eq!(res.sub_format.as_deref(), Some("Ethernet"));

        // QCOW2 v3 10GiB virtual size
        let mut qcow2 = vec![0u8; 72];
        qcow2[0..4].copy_from_slice(b"QFI\xFB");
        qcow2[4..8].copy_from_slice(&3u32.to_be_bytes());
        qcow2[20..24].copy_from_slice(&16u32.to_be_bytes()); // 64KB clusters
        qcow2[24..32].copy_from_slice(&(10u64 * 1024 * 1024 * 1024).to_be_bytes());
        let res = inspect_binary(&MemoryByteSource::from_vec(qcow2)).unwrap();
        assert_eq!(res.kind, BinaryFormatKind::Qcow2);
        assert_eq!(
            res.details.get("virtualSizeBytes").map(String::as_str),
            Some("10737418240")
        );

        // DMG koly 512-byte trailer
        let mut dmg = vec![0u8; 1024];
        let trailer = &mut dmg[512..1024];
        trailer[0..4].copy_from_slice(b"koly");
        trailer[4..8].copy_from_slice(&4u32.to_be_bytes());
        trailer[492..500].copy_from_slice(&2048u64.to_be_bytes()); // 1MiB
        let res = inspect_binary(&MemoryByteSource::from_vec(dmg)).unwrap();
        assert_eq!(res.kind, BinaryFormatKind::Dmg);
        assert_eq!(
            res.details.get("virtualSizeBytes").map(String::as_str),
            Some("1048576")
        );
    }

    #[test]
    fn sniffs_zip_ofd_container() {
        // Minimal ZIP with local header + central directory + EOCD naming "OFD.xml"
        let name = b"OFD.xml";
        let mut z = Vec::new();
        // Local file header
        z.extend_from_slice(&[0x50, 0x4B, 0x03, 0x04]);
        z.extend_from_slice(&[0u8; 22]);
        z.extend_from_slice(&(name.len() as u16).to_le_bytes());
        z.extend_from_slice(&0u16.to_le_bytes());
        z.extend_from_slice(name);
        let cd_offset = z.len() as u32;
        // Central directory header
        z.extend_from_slice(&[0x50, 0x4B, 0x01, 0x02]);
        z.extend_from_slice(&[0u8; 24]);
        z.extend_from_slice(&(name.len() as u16).to_le_bytes());
        z.extend_from_slice(&[0u8; 16]);
        z.extend_from_slice(name);
        let cd_size = (z.len() as u32) - cd_offset;
        // EOCD
        z.extend_from_slice(&[0x50, 0x4B, 0x05, 0x06]);
        z.extend_from_slice(&[0u8; 4]);
        z.extend_from_slice(&1u16.to_le_bytes());
        z.extend_from_slice(&1u16.to_le_bytes());
        z.extend_from_slice(&cd_size.to_le_bytes());
        z.extend_from_slice(&cd_offset.to_le_bytes());
        z.extend_from_slice(&0u16.to_le_bytes());

        let res = inspect_binary(&MemoryByteSource::from_vec(z)).unwrap();
        assert_eq!(res.kind, BinaryFormatKind::ZipContainer);
        assert_eq!(res.sub_format.as_deref(), Some("OFD"));
    }
}
