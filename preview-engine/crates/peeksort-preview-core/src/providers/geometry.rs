use crate::byte_source::{ByteSource, ByteSourceError};
use crate::provider::{format_bytes, InfoField};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::f64::consts::PI;

/// Hard O(1) read budget for 3D / CAD geometry inspection (2 MiB).
pub const GEOMETRY_MAX_READ_BYTES: usize = 2 * 1024 * 1024;
/// Maximum normalized 2D wireframe segments returned for vector rendering.
pub const MAX_PREVIEW_SEGMENTS_2D: usize = 400;
/// Maximum raw 3D/2D segments collected before deterministic stride downsampling.
const MAX_COLLECTED_RAW_SEGMENTS: usize = 24_000;

/// Axis-aligned 3D bounding box.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoundingBox3D {
    pub min: [f64; 3],
    pub max: [f64; 3],
}

/// O(1) geometry metadata & normalized 2D wireframe projection summary.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeometryInspection {
    pub format: String,
    pub file_size_bytes: u64,
    pub vertex_count: u64,
    pub face_count: u64,
    pub entity_count: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layer_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bounding_box: Option<BoundingBox3D>,
    pub is_estimated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub units: Option<String>,
    pub fields: Vec<InfoField>,
    #[serde(rename = "previewSegments2D")]
    pub preview_segments_2d: Vec<[f64; 4]>,
}

#[derive(Debug, Clone, Copy)]
struct Segment3D {
    a: [f64; 3],
    b: [f64; 3],
}

struct BBoxBuilder {
    min: [f64; 3],
    max: [f64; 3],
    has_any: bool,
}

impl BBoxBuilder {
    fn new() -> Self {
        Self {
            min: [f64::INFINITY; 3],
            max: [f64::NEG_INFINITY; 3],
            has_any: false,
        }
    }

    fn include(&mut self, p: [f64; 3]) {
        if !p[0].is_finite() || !p[1].is_finite() || !p[2].is_finite() {
            return;
        }
        self.has_any = true;
        for i in 0..3 {
            if p[i] < self.min[i] {
                self.min[i] = p[i];
            }
            if p[i] > self.max[i] {
                self.max[i] = p[i];
            }
        }
    }

    fn finish(self) -> Option<BoundingBox3D> {
        if self.has_any {
            Some(BoundingBox3D {
                min: [
                    round4(self.min[0]),
                    round4(self.min[1]),
                    round4(self.min[2]),
                ],
                max: [
                    round4(self.max[0]),
                    round4(self.max[1]),
                    round4(self.max[2]),
                ],
            })
        } else {
            None
        }
    }
}

/// Inspects STL (binary/ASCII), OBJ, PLY, ASCII DXF, or GCODE strictly within O(1) read budget.
pub fn inspect_geometry(
    source: &dyn ByteSource,
    extension: &str,
) -> Result<Option<GeometryInspection>, ByteSourceError> {
    if source.is_empty() {
        return Ok(None);
    }
    match extension {
        "stl" => inspect_stl(source),
        "obj" => inspect_obj(source),
        "ply" => inspect_ply(source),
        "dxf" => inspect_dxf(source),
        "gcode" => inspect_gcode(source),
        _ => Ok(None),
    }
}

// ============================================================================
// STL (Binary + ASCII)
// ============================================================================

fn inspect_stl(source: &dyn ByteSource) -> Result<Option<GeometryInspection>, ByteSourceError> {
    let total_len = source.len();
    if total_len >= 84 {
        let mut header = [0u8; 84];
        source.read_exact_at(0, &mut header)?;
        let tri_count =
            u32::from_le_bytes([header[80], header[81], header[82], header[83]]) as u64;
        let expected_bin_len = 84u64.saturating_add(tri_count.saturating_mul(50));
        // Binary STL matches exact 84 + 50 * N layout (even if 80-byte header starts with "solid").
        if tri_count > 0 && expected_bin_len == total_len {
            return inspect_binary_stl(source, tri_count);
        }
    }
    inspect_ascii_stl(source)
}

fn inspect_binary_stl(
    source: &dyn ByteSource,
    tri_count: u64,
) -> Result<Option<GeometryInspection>, ByteSourceError> {
    let total_len = source.len();
    let mut bbox = BBoxBuilder::new();
    let mut raw_segments = Vec::new();
    let mut is_estimated = false;

    if total_len <= GEOMETRY_MAX_READ_BYTES as u64 {
        // Read whole small/medium binary STL in one shot (<= 2 MiB) for exact bounding box.
        let bytes = source.read_vec_at(84, (total_len - 84) as usize)?;
        let tris_in_buf = bytes.len() / 50;
        let step = (tris_in_buf / 150).max(1);
        for i in 0..tris_in_buf {
            let off = i * 50;
            let v0 = read_f32_triplet(&bytes[off + 12..off + 24]);
            let v1 = read_f32_triplet(&bytes[off + 24..off + 36]);
            let v2 = read_f32_triplet(&bytes[off + 36..off + 48]);
            bbox.include(v0);
            bbox.include(v1);
            bbox.include(v2);
            if i % step == 0 && raw_segments.len() + 3 <= MAX_COLLECTED_RAW_SEGMENTS {
                raw_segments.push(Segment3D { a: v0, b: v1 });
                raw_segments.push(Segment3D { a: v1, b: v2 });
                raw_segments.push(Segment3D { a: v2, b: v0 });
            }
        }
    } else {
        // Multi-MB / Multi-GB binary STL: stride-sample 200 triangles evenly across the file (~10 KB I/O).
        is_estimated = true;
        let samples = 200u64.min(tri_count);
        let mut tri_buf = [0u8; 50];
        for s in 0..samples {
            let idx = (s * (tri_count - 1)) / samples.max(1);
            let off = 84 + idx * 50;
            if source.read_exact_at(off, &mut tri_buf).is_ok() {
                let v0 = read_f32_triplet(&tri_buf[12..24]);
                let v1 = read_f32_triplet(&tri_buf[24..36]);
                let v2 = read_f32_triplet(&tri_buf[36..48]);
                bbox.include(v0);
                bbox.include(v1);
                bbox.include(v2);
                raw_segments.push(Segment3D { a: v0, b: v1 });
                raw_segments.push(Segment3D { a: v1, b: v2 });
                raw_segments.push(Segment3D { a: v2, b: v0 });
            }
        }
    }

    let bounding_box = bbox.finish();
    let preview_segments_2d = project_segments(&raw_segments, bounding_box.as_ref(), false);
    let vertex_count = tri_count.saturating_mul(3);
    let fields = build_geometry_fields(
        "STL (Binary)",
        total_len,
        vertex_count,
        tri_count,
        tri_count,
        None,
        bounding_box.as_ref(),
        None,
        is_estimated,
    );

    Ok(Some(GeometryInspection {
        format: "STL (Binary)".into(),
        file_size_bytes: total_len,
        vertex_count,
        face_count: tri_count,
        entity_count: tri_count,
        layer_count: None,
        bounding_box,
        is_estimated,
        units: None,
        fields,
        preview_segments_2d,
    }))
}

fn inspect_ascii_stl(source: &dyn ByteSource) -> Result<Option<GeometryInspection>, ByteSourceError> {
    let total_len = source.len();
    let buf = source.read_head(GEOMETRY_MAX_READ_BYTES)?;
    let text = String::from_utf8_lossy(&buf);
    if !text.trim_start().starts_with("solid") {
        return Ok(None);
    }

    let is_estimated = total_len > buf.len() as u64;
    let mut bbox = BBoxBuilder::new();
    let mut raw_segments = Vec::new();
    let mut vertex_count = 0u64;
    let mut face_count = 0u64;
    let mut current_tri: Vec<[f64; 3]> = Vec::with_capacity(3);

    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("vertex ") {
            if let Some(p) = parse_xyz(rest) {
                bbox.include(p);
                vertex_count += 1;
                current_tri.push(p);
                if current_tri.len() == 3 {
                    face_count += 1;
                    if raw_segments.len() + 3 <= MAX_COLLECTED_RAW_SEGMENTS {
                        raw_segments.push(Segment3D {
                            a: current_tri[0],
                            b: current_tri[1],
                        });
                        raw_segments.push(Segment3D {
                            a: current_tri[1],
                            b: current_tri[2],
                        });
                        raw_segments.push(Segment3D {
                            a: current_tri[2],
                            b: current_tri[0],
                        });
                    }
                    current_tri.clear();
                }
            }
        }
    }

    if vertex_count == 0 {
        return Ok(None);
    }

    let bounding_box = bbox.finish();
    let preview_segments_2d = project_segments(&raw_segments, bounding_box.as_ref(), false);
    let fields = build_geometry_fields(
        "STL (ASCII)",
        total_len,
        vertex_count,
        face_count,
        face_count,
        None,
        bounding_box.as_ref(),
        None,
        is_estimated,
    );

    Ok(Some(GeometryInspection {
        format: "STL (ASCII)".into(),
        file_size_bytes: total_len,
        vertex_count,
        face_count,
        entity_count: face_count,
        layer_count: None,
        bounding_box,
        is_estimated,
        units: None,
        fields,
        preview_segments_2d,
    }))
}

// ============================================================================
// Wavefront OBJ
// ============================================================================

fn inspect_obj(source: &dyn ByteSource) -> Result<Option<GeometryInspection>, ByteSourceError> {
    let total_len = source.len();
    let buf = source.read_head(GEOMETRY_MAX_READ_BYTES)?;
    let text = String::from_utf8_lossy(&buf);
    let is_estimated = total_len > buf.len() as u64;

    let mut vertices: Vec<[f64; 3]> = Vec::new();
    let mut bbox = BBoxBuilder::new();
    let mut raw_segments = Vec::new();
    let mut face_count = 0u64;
    let mut groups = HashSet::new();

    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("v ") {
            if let Some(p) = parse_xyz(rest) {
                bbox.include(p);
                vertices.push(p);
            }
        } else if let Some(rest) = trimmed.strip_prefix("f ") {
            let mut face_verts = Vec::with_capacity(4);
            for tok in rest.split_whitespace() {
                let idx_str = tok.split('/').next().unwrap_or_default();
                if let Ok(raw_idx) = idx_str.parse::<isize>() {
                    let resolved = if raw_idx > 0 {
                        (raw_idx - 1) as usize
                    } else if raw_idx < 0 {
                        vertices.len().saturating_sub((-raw_idx) as usize)
                    } else {
                        continue;
                    };
                    if let Some(&v) = vertices.get(resolved) {
                        face_verts.push(v);
                    }
                }
            }
            if face_verts.len() >= 2 {
                face_count += 1;
                if raw_segments.len() + face_verts.len() <= MAX_COLLECTED_RAW_SEGMENTS {
                    for i in 0..face_verts.len() {
                        let a = face_verts[i];
                        let b = face_verts[(i + 1) % face_verts.len()];
                        raw_segments.push(Segment3D { a, b });
                    }
                }
            }
        } else if let Some(rest) = trimmed.strip_prefix("o ").or_else(|| trimmed.strip_prefix("g ")) {
            let name = rest.trim();
            if !name.is_empty() {
                groups.insert(name.to_owned());
            }
        }
    }

    if vertices.is_empty() {
        return Ok(None);
    }

    // Fallback wireframe for vertex-only point clouds
    if raw_segments.is_empty() && vertices.len() >= 2 {
        for pair in vertices.windows(2).take(MAX_PREVIEW_SEGMENTS_2D) {
            raw_segments.push(Segment3D {
                a: pair[0],
                b: pair[1],
            });
        }
    }

    let vertex_count = vertices.len() as u64;
    let entity_count = face_count.max(vertex_count);
    let layer_count = if groups.is_empty() {
        None
    } else {
        Some(groups.len() as u64)
    };
    let bounding_box = bbox.finish();
    let preview_segments_2d = project_segments(&raw_segments, bounding_box.as_ref(), false);
    let fields = build_geometry_fields(
        "Wavefront OBJ",
        total_len,
        vertex_count,
        face_count,
        entity_count,
        layer_count,
        bounding_box.as_ref(),
        None,
        is_estimated,
    );

    Ok(Some(GeometryInspection {
        format: "Wavefront OBJ".into(),
        file_size_bytes: total_len,
        vertex_count,
        face_count,
        entity_count,
        layer_count,
        bounding_box,
        is_estimated,
        units: None,
        fields,
        preview_segments_2d,
    }))
}

// ============================================================================
// Stanford PLY (ASCII + Binary LE header)
// ============================================================================

fn inspect_ply(source: &dyn ByteSource) -> Result<Option<GeometryInspection>, ByteSourceError> {
    let total_len = source.len();
    let buf = source.read_head(GEOMETRY_MAX_READ_BYTES)?;
    if !buf.starts_with(b"ply") {
        return Ok(None);
    }

    let header_end_marker = b"end_header";
    let Some(marker_pos) = buf
        .windows(header_end_marker.len())
        .position(|w| w == header_end_marker)
    else {
        return Ok(None);
    };
    let header_text = String::from_utf8_lossy(&buf[..marker_pos]);
    let mut data_start = marker_pos + header_end_marker.len();
    while data_start < buf.len() && (buf[data_start] == b'\r' || buf[data_start] == b'\n') {
        data_start += 1;
    }

    let mut is_ascii = false;
    let mut vertex_count = 0u64;
    let mut face_count = 0u64;

    for line in header_text.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() >= 2 && parts[0] == "format" && parts[1] == "ascii" {
            is_ascii = true;
        } else if parts.len() >= 3 && parts[0] == "element" {
            if parts[1] == "vertex" {
                vertex_count = parts[2].parse().unwrap_or(0);
            } else if parts[1] == "face" {
                face_count = parts[2].parse().unwrap_or(0);
            }
        }
    }

    let mut bbox = BBoxBuilder::new();
    let mut raw_segments = Vec::new();
    let is_estimated = total_len > buf.len() as u64;

    if is_ascii && data_start < buf.len() {
        let body = String::from_utf8_lossy(&buf[data_start..]);
        let mut lines = body.lines();
        let mut vertices = Vec::new();
        for _ in 0..vertex_count.min(20_000) {
            let Some(line) = lines.next() else { break };
            if let Some(p) = parse_xyz(line) {
                bbox.include(p);
                vertices.push(p);
            }
        }
        for _ in 0..face_count.min(20_000) {
            let Some(line) = lines.next() else { break };
            let nums: Vec<usize> = line
                .split_whitespace()
                .filter_map(|s| s.parse::<usize>().ok())
                .collect();
            if nums.len() >= 4 {
                let n = nums[0].min(nums.len() - 1);
                if raw_segments.len() + n <= MAX_COLLECTED_RAW_SEGMENTS {
                    for i in 0..n {
                        if let (Some(&a), Some(&b)) =
                            (vertices.get(nums[1 + i]), vertices.get(nums[1 + (i + 1) % n]))
                        {
                            raw_segments.push(Segment3D { a, b });
                        }
                    }
                }
            }
        }
        if raw_segments.is_empty() && vertices.len() >= 2 {
            for w in vertices.windows(2).take(MAX_PREVIEW_SEGMENTS_2D) {
                raw_segments.push(Segment3D { a: w[0], b: w[1] });
            }
        }
    }

    let format_name = if is_ascii {
        "Stanford PLY (ASCII)"
    } else {
        "Stanford PLY (Binary)"
    };
    let bounding_box = bbox.finish();
    let preview_segments_2d = project_segments(&raw_segments, bounding_box.as_ref(), false);
    let entity_count = face_count.max(vertex_count);
    let fields = build_geometry_fields(
        format_name,
        total_len,
        vertex_count,
        face_count,
        entity_count,
        None,
        bounding_box.as_ref(),
        None,
        is_estimated,
    );

    Ok(Some(GeometryInspection {
        format: format_name.into(),
        file_size_bytes: total_len,
        vertex_count,
        face_count,
        entity_count,
        layer_count: None,
        bounding_box,
        is_estimated,
        units: None,
        fields,
        preview_segments_2d,
    }))
}

// ============================================================================
// ASCII DXF (LINE / LWPOLYLINE / CIRCLE / ARC + Layer count)
// ============================================================================

fn inspect_dxf(source: &dyn ByteSource) -> Result<Option<GeometryInspection>, ByteSourceError> {
    let total_len = source.len();
    let buf = source.read_head(GEOMETRY_MAX_READ_BYTES)?;
    // Binary DXF starts with "AutoCAD Binary DXF"
    if buf.starts_with(b"AutoCAD Binary DXF") {
        let fields = build_geometry_fields(
            "AutoCAD DXF (Binary)",
            total_len,
            0,
            0,
            0,
            None,
            None,
            None,
            true,
        );
        return Ok(Some(GeometryInspection {
            format: "AutoCAD DXF (Binary)".into(),
            file_size_bytes: total_len,
            vertex_count: 0,
            face_count: 0,
            entity_count: 0,
            layer_count: None,
            bounding_box: None,
            is_estimated: true,
            units: None,
            fields,
            preview_segments_2d: Vec::new(),
        }));
    }

    let text = String::from_utf8_lossy(&buf);
    let is_estimated = total_len > buf.len() as u64;
    let mut lines = text.lines();

    let mut pairs: Vec<(i32, &str)> = Vec::new();
    while let (Some(code_line), Some(val_line)) = (lines.next(), lines.next()) {
        if let Ok(code) = code_line.trim().parse::<i32>() {
            pairs.push((code, val_line.trim()));
        }
    }
    if pairs.is_empty() {
        return Ok(None);
    }

    let mut bbox = BBoxBuilder::new();
    let mut raw_segments = Vec::new();
    let mut layers = HashSet::new();
    let mut entity_count = 0u64;
    let mut vertex_count = 0u64;
    let mut in_entities = false;
    let mut idx = 0usize;

    while idx < pairs.len() {
        let (code, val) = pairs[idx];
        if code == 2 && val.eq_ignore_ascii_case("ENTITIES") {
            in_entities = true;
            idx += 1;
            continue;
        }
        if in_entities && code == 0 && val.eq_ignore_ascii_case("ENDSEC") {
            in_entities = false;
            idx += 1;
            continue;
        }

        if in_entities && code == 0 {
            let entity_kind = val.to_ascii_uppercase();
            idx += 1;
            let start_idx = idx;
            while idx < pairs.len() && pairs[idx].0 != 0 {
                idx += 1;
            }
            let props = &pairs[start_idx..idx];
            for &(pc, pv) in props {
                if pc == 8 && !pv.is_empty() {
                    layers.insert(pv.to_owned());
                }
            }

            match entity_kind.as_str() {
                "LINE" => {
                    entity_count += 1;
                    let mut x1 = 0.0;
                    let mut y1 = 0.0;
                    let mut z1 = 0.0;
                    let mut x2 = 0.0;
                    let mut y2 = 0.0;
                    let mut z2 = 0.0;
                    for &(pc, pv) in props {
                        match pc {
                            10 => x1 = pv.parse().unwrap_or(0.0),
                            20 => y1 = pv.parse().unwrap_or(0.0),
                            30 => z1 = pv.parse().unwrap_or(0.0),
                            11 => x2 = pv.parse().unwrap_or(0.0),
                            21 => y2 = pv.parse().unwrap_or(0.0),
                            31 => z2 = pv.parse().unwrap_or(0.0),
                            _ => {}
                        }
                    }
                    let a = [x1, y1, z1];
                    let b = [x2, y2, z2];
                    bbox.include(a);
                    bbox.include(b);
                    vertex_count += 2;
                    if raw_segments.len() < MAX_COLLECTED_RAW_SEGMENTS {
                        raw_segments.push(Segment3D { a, b });
                    }
                }
                "LWPOLYLINE" => {
                    entity_count += 1;
                    let mut pts: Vec<[f64; 3]> = Vec::new();
                    let mut closed = false;
                    let mut cur_x: Option<f64> = None;
                    for &(pc, pv) in props {
                        match pc {
                            70 => {
                                if let Ok(flags) = pv.parse::<i32>() {
                                    closed = (flags & 1) != 0;
                                }
                            }
                            10 => {
                                cur_x = pv.parse().ok();
                            }
                            20 => {
                                if let (Some(x), Ok(y)) = (cur_x.take(), pv.parse::<f64>()) {
                                    let p = [x, y, 0.0];
                                    bbox.include(p);
                                    pts.push(p);
                                }
                            }
                            _ => {}
                        }
                    }
                    vertex_count += pts.len() as u64;
                    if pts.len() >= 2 {
                        for w in pts.windows(2) {
                            if raw_segments.len() < MAX_COLLECTED_RAW_SEGMENTS {
                                raw_segments.push(Segment3D { a: w[0], b: w[1] });
                            }
                        }
                        if closed && raw_segments.len() < MAX_COLLECTED_RAW_SEGMENTS {
                            raw_segments.push(Segment3D {
                                a: *pts.last().unwrap(),
                                b: pts[0],
                            });
                        }
                    }
                }
                "CIRCLE" => {
                    entity_count += 1;
                    let mut cx = 0.0;
                    let mut cy = 0.0;
                    let mut cz = 0.0;
                    let mut r = 0.0;
                    for &(pc, pv) in props {
                        match pc {
                            10 => cx = pv.parse().unwrap_or(0.0),
                            20 => cy = pv.parse().unwrap_or(0.0),
                            30 => cz = pv.parse().unwrap_or(0.0),
                            40 => r = pv.parse().unwrap_or(0.0),
                            _ => {}
                        }
                    }
                    if r > 0.0 {
                        let steps = 16usize;
                        vertex_count += steps as u64;
                        let mut prev = [cx + r, cy, cz];
                        bbox.include(prev);
                        for s in 1..=steps {
                            let ang = (s as f64 / steps as f64) * 2.0 * PI;
                            let next = [cx + r * ang.cos(), cy + r * ang.sin(), cz];
                            bbox.include(next);
                            if raw_segments.len() < MAX_COLLECTED_RAW_SEGMENTS {
                                raw_segments.push(Segment3D { a: prev, b: next });
                            }
                            prev = next;
                        }
                    }
                }
                "ARC" => {
                    entity_count += 1;
                    let mut cx = 0.0;
                    let mut cy = 0.0;
                    let mut cz = 0.0;
                    let mut r: f64 = 0.0;
                    let mut a0: f64 = 0.0;
                    let mut a1: f64 = 90.0;
                    for &(pc, pv) in props {
                        match pc {
                            10 => cx = pv.parse().unwrap_or(0.0),
                            20 => cy = pv.parse().unwrap_or(0.0),
                            30 => cz = pv.parse().unwrap_or(0.0),
                            40 => r = pv.parse().unwrap_or(0.0),
                            50 => a0 = pv.parse().unwrap_or(0.0),
                            51 => a1 = pv.parse().unwrap_or(90.0),
                            _ => {}
                        }
                    }
                    if r > 0.0 {
                        let mut sweep = a1 - a0;
                        if sweep <= 0.0 {
                            sweep += 360.0;
                        }
                        let steps = 12usize;
                        vertex_count += (steps + 1) as u64;
                        let rad0 = a0.to_radians();
                        let mut prev = [cx + r * rad0.cos(), cy + r * rad0.sin(), cz];
                        bbox.include(prev);
                        for s in 1..=steps {
                            let rad = (a0 + sweep * (s as f64 / steps as f64)).to_radians();
                            let next = [cx + r * rad.cos(), cy + r * rad.sin(), cz];
                            bbox.include(next);
                            if raw_segments.len() < MAX_COLLECTED_RAW_SEGMENTS {
                                raw_segments.push(Segment3D { a: prev, b: next });
                            }
                            prev = next;
                        }
                    }
                }
                _ => {
                    if !entity_kind.is_empty() && entity_kind != "EOF" {
                        entity_count += 1;
                    }
                }
            }
            continue;
        }
        idx += 1;
    }

    if entity_count == 0 && layers.is_empty() {
        return Ok(None);
    }

    let bounding_box = bbox.finish();
    let is_flat_2d = bounding_box
        .as_ref()
        .map(|b| (b.max[2] - b.min[2]).abs() < 1e-6)
        .unwrap_or(true);
    let preview_segments_2d = project_segments(&raw_segments, bounding_box.as_ref(), is_flat_2d);
    let layer_count = Some(layers.len().max(1) as u64);
    let fields = build_geometry_fields(
        "AutoCAD DXF (ASCII)",
        total_len,
        vertex_count,
        0,
        entity_count,
        layer_count,
        bounding_box.as_ref(),
        None,
        is_estimated,
    );

    Ok(Some(GeometryInspection {
        format: "AutoCAD DXF (ASCII)".into(),
        file_size_bytes: total_len,
        vertex_count,
        face_count: 0,
        entity_count,
        layer_count,
        bounding_box,
        is_estimated,
        units: None,
        fields,
        preview_segments_2d,
    }))
}

// ============================================================================
// G-Code Toolpath (G0/G1 moves, Z layer count, mm/in units)
// ============================================================================

fn inspect_gcode(source: &dyn ByteSource) -> Result<Option<GeometryInspection>, ByteSourceError> {
    let total_len = source.len();
    let buf = source.read_head(GEOMETRY_MAX_READ_BYTES)?;
    let text = String::from_utf8_lossy(&buf);
    let is_estimated = total_len > buf.len() as u64;

    let mut x = 0.0f64;
    let mut y = 0.0f64;
    let mut z = 0.0f64;
    let mut has_pos = false;
    let mut units = Some("mm".to_owned());
    let mut bbox = BBoxBuilder::new();
    let mut raw_segments = Vec::new();
    let mut move_count = 0u64;
    let mut z_layers: HashSet<i64> = HashSet::new();

    for line in text.lines() {
        let code_part = line.split(';').next().unwrap_or_default().trim();
        if code_part.is_empty() {
            continue;
        }
        let mut tokens = code_part.split_whitespace();
        let Some(cmd) = tokens.next() else { continue };
        let cmd_upper = cmd.to_ascii_uppercase();

        match cmd_upper.as_str() {
            "G20" => {
                units = Some("in".to_owned());
                continue;
            }
            "G21" => {
                units = Some("mm".to_owned());
                continue;
            }
            "G0" | "G00" | "G1" | "G01" => {}
            _ => continue,
        }

        let is_extrude_or_cut = cmd_upper == "G1" || cmd_upper == "G01";
        let prev = [x, y, z];
        let mut moved_xy = false;
        let mut changed_z = false;

        for tok in tokens {
            if tok.len() < 2 {
                continue;
            }
            let axis = tok.as_bytes()[0].to_ascii_uppercase();
            if let Ok(val) = tok[1..].parse::<f64>() {
                match axis {
                    b'X' => {
                        x = val;
                        moved_xy = true;
                    }
                    b'Y' => {
                        y = val;
                        moved_xy = true;
                    }
                    b'Z' => {
                        z = val;
                        changed_z = true;
                    }
                    _ => {}
                }
            }
        }

        let next = [x, y, z];
        if moved_xy || changed_z {
            move_count += 1;
            bbox.include(next);
            if is_extrude_or_cut {
                z_layers.insert((z * 100.0).round() as i64);
                if has_pos && moved_xy && raw_segments.len() < MAX_COLLECTED_RAW_SEGMENTS {
                    raw_segments.push(Segment3D { a: prev, b: next });
                }
            }
            has_pos = true;
        }
    }

    if move_count == 0 {
        return Ok(None);
    }

    let bounding_box = bbox.finish();
    let is_flat_2d = bounding_box
        .as_ref()
        .map(|b| (b.max[2] - b.min[2]).abs() < 1e-6)
        .unwrap_or(true);
    let preview_segments_2d = project_segments(&raw_segments, bounding_box.as_ref(), is_flat_2d);
    let layer_count = Some(z_layers.len().max(1) as u64);
    let fields = build_geometry_fields(
        "G-Code Toolpath",
        total_len,
        move_count,
        0,
        move_count,
        layer_count,
        bounding_box.as_ref(),
        units.as_deref(),
        is_estimated,
    );

    Ok(Some(GeometryInspection {
        format: "G-Code Toolpath".into(),
        file_size_bytes: total_len,
        vertex_count: move_count,
        face_count: 0,
        entity_count: move_count,
        layer_count,
        bounding_box,
        is_estimated,
        units,
        fields,
        preview_segments_2d,
    }))
}

// ============================================================================
// Projection & Helpers
// ============================================================================

fn project_segments(
    raw: &[Segment3D],
    _bbox: Option<&BoundingBox3D>,
    ortho_2d: bool,
) -> Vec<[f64; 4]> {
    if raw.is_empty() {
        return Vec::new();
    }

    // Deterministically stride-downsample to <= MAX_PREVIEW_SEGMENTS_2D segments.
    let sampled: Vec<Segment3D> = if raw.len() <= MAX_PREVIEW_SEGMENTS_2D {
        raw.to_vec()
    } else {
        (0..MAX_PREVIEW_SEGMENTS_2D)
            .map(|i| raw[(i * raw.len()) / MAX_PREVIEW_SEGMENTS_2D])
            .collect()
    };

    let project_pt = |p: [f64; 3]| -> [f64; 2] {
        if ortho_2d {
            // Top-down orthographic XY (flip Y so +Y points upward in screen coordinates).
            [p[0], -p[1]]
        } else {
            // Classic isometric projection (+Z points upward in screen coordinates).
            let iso_x = (p[0] - p[1]) * 0.866_025_403_784_438_6;
            let iso_y = (p[0] + p[1]) * 0.5 - p[2];
            [iso_x, iso_y]
        }
    };

    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;

    let mut projected = Vec::with_capacity(sampled.len());
    for seg in &sampled {
        let a = project_pt(seg.a);
        let b = project_pt(seg.b);
        for pt in [a, b] {
            if pt[0] < min_x {
                min_x = pt[0];
            }
            if pt[0] > max_x {
                max_x = pt[0];
            }
            if pt[1] < min_y {
                min_y = pt[1];
            }
            if pt[1] > max_y {
                max_y = pt[1];
            }
        }
        projected.push((a, b));
    }

    let span_x = (max_x - min_x).abs();
    let span_y = (max_y - min_y).abs();
    let max_span = span_x.max(span_y);
    if !max_span.is_finite() || max_span < 1e-12 {
        return Vec::new();
    }

    let margin = 0.06;
    let usable = 1.0 - 2.0 * margin;
    let scale = usable / max_span;
    let pad_x = margin + (usable - span_x * scale) * 0.5;
    let pad_y = margin + (usable - span_y * scale) * 0.5;

    projected
        .into_iter()
        .map(|(a, b)| {
            [
                round4(((a[0] - min_x) * scale + pad_x).clamp(0.0, 1.0)),
                round4(((a[1] - min_y) * scale + pad_y).clamp(0.0, 1.0)),
                round4(((b[0] - min_x) * scale + pad_x).clamp(0.0, 1.0)),
                round4(((b[1] - min_y) * scale + pad_y).clamp(0.0, 1.0)),
            ]
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn build_geometry_fields(
    format: &str,
    file_size_bytes: u64,
    vertex_count: u64,
    face_count: u64,
    entity_count: u64,
    layer_count: Option<u64>,
    bbox: Option<&BoundingBox3D>,
    units: Option<&str>,
    is_estimated: bool,
) -> Vec<InfoField> {
    let mut fields = vec![
        InfoField::new("Format", format),
        InfoField::new("File Size", format_bytes(file_size_bytes)),
    ];
    if vertex_count > 0 {
        fields.push(InfoField::new(
            "Vertices",
            if is_estimated {
                format!("~{vertex_count}")
            } else {
                vertex_count.to_string()
            },
        ));
    }
    if face_count > 0 {
        fields.push(InfoField::new(
            "Faces",
            if is_estimated {
                format!("~{face_count}")
            } else {
                face_count.to_string()
            },
        ));
    } else if entity_count > 0 {
        fields.push(InfoField::new("Entities", entity_count.to_string()));
    }
    if let Some(layers) = layer_count {
        fields.push(InfoField::new("Layers", layers.to_string()));
    }
    if let Some(bb) = bbox {
        let dx = bb.max[0] - bb.min[0];
        let dy = bb.max[1] - bb.min[1];
        let dz = bb.max[2] - bb.min[2];
        let unit_suffix = units.map(|u| format!(" {u}")).unwrap_or_default();
        fields.push(InfoField::new(
            "Dimensions",
            format!("{dx:.2} × {dy:.2} × {dz:.2}{unit_suffix}"),
        ));
    }
    fields
}

fn read_f32_triplet(bytes: &[u8]) -> [f64; 3] {
    let x = f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as f64;
    let y = f32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as f64;
    let z = f32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as f64;
    [x, y, z]
}

fn parse_xyz(rest: &str) -> Option<[f64; 3]> {
    let mut it = rest.split_whitespace();
    let x = it.next()?.parse::<f64>().ok()?;
    let y = it.next()?.parse::<f64>().ok()?;
    let z = it.next()?.parse::<f64>().ok()?;
    Some([x, y, z])
}

fn round4(v: f64) -> f64 {
    (v * 10_000.0).round() / 10_000.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::byte_source::MemoryByteSource;

    #[test]
    fn parses_binary_stl_dxf_and_gcode_with_normalized_wireframes() {
        // 1. Binary STL: 2 triangles forming a square
        let mut stl = vec![0u8; 84 + 2 * 50];
        stl[80..84].copy_from_slice(&2u32.to_le_bytes());
        let write_tri = |buf: &mut [u8], v0: [f32; 3], v1: [f32; 3], v2: [f32; 3]| {
            for (i, v) in [v0, v1, v2].iter().enumerate() {
                let off = 12 + i * 12;
                buf[off..off + 4].copy_from_slice(&v[0].to_le_bytes());
                buf[off + 4..off + 8].copy_from_slice(&v[1].to_le_bytes());
                buf[off + 8..off + 12].copy_from_slice(&v[2].to_le_bytes());
            }
        };
        write_tri(&mut stl[84..134], [0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [10.0, 10.0, 5.0]);
        write_tri(&mut stl[134..184], [0.0, 0.0, 0.0], [10.0, 10.0, 5.0], [0.0, 10.0, 5.0]);

        let parsed_stl = inspect_geometry(&MemoryByteSource::from_vec(stl), "stl")
            .unwrap()
            .unwrap();
        assert_eq!(parsed_stl.face_count, 2);
        assert_eq!(parsed_stl.vertex_count, 6);
        assert!(!parsed_stl.preview_segments_2d.is_empty());
        for seg in &parsed_stl.preview_segments_2d {
            assert!(seg.iter().all(|&c| (0.0..=1.0).contains(&c)));
        }

        // 2. ASCII DXF with LINE + CIRCLE on 2 layers
        let dxf = "0\nSECTION\n2\nENTITIES\n0\nLINE\n8\nWALLS\n10\n0.0\n20\n0.0\n11\n100.0\n21\n0.0\n0\nCIRCLE\n8\nHOLES\n10\n50.0\n20\n50.0\n40\n20.0\n0\nENDSEC\n0\nEOF\n";
        let parsed_dxf = inspect_geometry(&MemoryByteSource::from_slice(dxf.as_bytes()), "dxf")
            .unwrap()
            .unwrap();
        assert_eq!(parsed_dxf.entity_count, 2);
        assert_eq!(parsed_dxf.layer_count, Some(2));
        assert!(parsed_dxf.preview_segments_2d.len() >= 17);

        // 3. G-Code toolpath across 2 Z layers
        let gcode = "G21\nG0 X0 Y0 Z0.2\nG1 X50 Y0 E1.0\nG1 X50 Y50 E2.0\nG0 Z0.4\nG1 X0 Y50 E3.0\nG1 X0 Y0 E4.0\n";
        let parsed_gc = inspect_geometry(&MemoryByteSource::from_slice(gcode.as_bytes()), "gcode")
            .unwrap()
            .unwrap();
        assert_eq!(parsed_gc.layer_count, Some(2));
        assert_eq!(parsed_gc.units.as_deref(), Some("mm"));
        assert_eq!(parsed_gc.preview_segments_2d.len(), 4);
    }
}
