//! GLB container: parse into chunks, write back byte for byte, read accessors.
use serde_json::Value;

pub const CHUNK_JSON: u32 = 0x4E4F_534A;
pub const CHUNK_BIN: u32 = 0x004E_4942;

pub struct Chunk {
    pub kind: u32,
    pub data: Vec<u8>,
}

pub struct Glb {
    pub version: u32,
    pub chunks: Vec<Chunk>,
    pub json: Value,
}

fn u32le(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

fn json_chunk(data: &[u8]) -> Result<Value, String> {
    let end = data
        .iter()
        .rposition(|b| *b != b' ' && *b != 0)
        .map_or(0, |i| i + 1);
    serde_json::from_slice(&data[..end]).map_err(|e| format!("JSON chunk: {e}"))
}

/// Read GLB 2 container metadata without copying the BIN chunk or opening external resources.
pub fn read_metadata(file: &mut std::fs::File) -> Result<(Value, u64), String> {
    read_metadata_with_bin(file).map(|(doc, len, _)| (doc, len))
}

/// Also return the BIN payload's file offset for callers that read individual buffer views.
pub fn read_metadata_with_bin(
    file: &mut std::fs::File,
) -> Result<(Value, u64, Option<u64>), String> {
    use std::io::{Read, Seek, SeekFrom};
    file.rewind().map_err(|e| e.to_string())?;
    let len = file.metadata().map_err(|e| e.to_string())?.len();
    let mut header = [0; 12];
    file.read_exact(&mut header)
        .map_err(|_| "incomplete GLB header")?;
    if &header[..4] != b"glTF" {
        return Err("missing glTF magic".into());
    }
    let version = u32le(&header, 4);
    if version != 2 {
        return Err(format!("unsupported GLB version {version}"));
    }
    let declared = u64::from(u32le(&header, 8));
    if declared != len {
        return Err(format!("header declares {declared} bytes, file has {len}"));
    }
    let mut pos = 12;
    let mut document = None;
    let mut bin_size = None;
    let mut bin_offset = None;
    let mut chunk_index = 0;
    while pos < len {
        let mut chunk = [0; 8];
        file.read_exact(&mut chunk)
            .map_err(|_| format!("incomplete chunk header at byte {pos}"))?;
        let size = u32le(&chunk, 0);
        let kind = u32le(&chunk, 4);
        let end = pos + 8 + u64::from(size);
        if size % 4 != 0 || end > len {
            return Err(format!("invalid chunk length {size} at byte {pos}"));
        }
        match (chunk_index, kind) {
            (0, CHUNK_JSON) => {
                let mut data = Vec::new();
                (&mut *file)
                    .take(u64::from(size))
                    .read_to_end(&mut data)
                    .map_err(|e| e.to_string())?;
                if data.len() != size as usize {
                    return Err("incomplete JSON chunk".into());
                }
                document = Some(json_chunk(&data)?);
            }
            (0, _) => return Err("first chunk is not JSON".into()),
            (_, CHUNK_JSON) => return Err("duplicate JSON chunk".into()),
            (1, CHUNK_BIN) => {
                bin_size = Some(u64::from(size));
                bin_offset = Some(pos + 8);
            }
            (_, CHUNK_BIN) => return Err("BIN must be the second chunk".into()),
            _ => (),
        }
        if kind != CHUNK_JSON {
            file.seek(SeekFrom::Start(end)).map_err(|e| e.to_string())?;
        }
        pos = end;
        chunk_index += 1;
    }
    let doc = document.ok_or("missing JSON chunk")?;
    if let Some(buffer) = doc["buffers"].get(0).filter(|b| b.get("uri").is_none()) {
        let bytes = buffer["byteLength"]
            .as_u64()
            .ok_or("buffer 0 requires byteLength")?;
        let actual = bin_size.ok_or("buffer 0 requires a BIN chunk")?;
        if actual < bytes || actual - bytes > 3 {
            return Err(format!(
                "buffer 0 declares {bytes} bytes, BIN chunk has {actual}"
            ));
        }
    }
    if file.metadata().map_err(|e| e.to_string())?.len() != len {
        return Err("file length changed during inventory".into());
    }
    Ok((doc, len, bin_offset))
}

/// One accessor read into f64 values, `ncomp` per element.
pub struct Accessor {
    pub count: usize,
    pub ncomp: usize,
    pub data: Vec<f64>,
}

impl Accessor {
    pub fn get(&self, i: usize, c: usize) -> f64 {
        self.data[i * self.ncomp + c]
    }
}

impl Glb {
    pub fn parse(bytes: &[u8]) -> Result<Glb, String> {
        if bytes.len() < 12 || &bytes[0..4] != b"glTF" {
            return Err("not a GLB file (missing glTF magic)".into());
        }
        let version = u32le(bytes, 4);
        let total = u32le(bytes, 8) as usize;
        if total != bytes.len() {
            return Err(format!(
                "header says {total} bytes, file has {}",
                bytes.len()
            ));
        }
        let mut chunks = Vec::new();
        let mut off = 12;
        while off < total {
            if off + 8 > total {
                return Err(format!("truncated chunk header at byte {off}"));
            }
            let len = u32le(bytes, off) as usize;
            let kind = u32le(bytes, off + 4);
            let end = off + 8 + len;
            if end > total {
                return Err(format!("chunk at byte {off} runs past the end"));
            }
            chunks.push(Chunk {
                kind,
                data: bytes[off + 8..end].to_vec(),
            });
            off = end;
        }
        let jc = chunks
            .first()
            .filter(|c| c.kind == CHUNK_JSON)
            .ok_or("first chunk is not JSON")?;
        let json = json_chunk(&jc.data)?;
        Ok(Glb {
            version,
            chunks,
            json,
        })
    }

    /// Writes the container from its parsed chunks. With no edits this equals the input file.
    pub fn to_bytes(&self) -> Vec<u8> {
        let total: usize = 12 + self.chunks.iter().map(|c| 8 + c.data.len()).sum::<usize>();
        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(b"glTF");
        out.extend_from_slice(&self.version.to_le_bytes());
        out.extend_from_slice(&(total as u32).to_le_bytes());
        for c in &self.chunks {
            out.extend_from_slice(&(c.data.len() as u32).to_le_bytes());
            out.extend_from_slice(&c.kind.to_le_bytes());
            out.extend_from_slice(&c.data);
        }
        out
    }

    pub fn bin(&self) -> &[u8] {
        self.chunks
            .iter()
            .find(|c| c.kind == CHUNK_BIN)
            .map(|c| c.data.as_slice())
            .unwrap_or(&[])
    }

    pub fn list(&self, key: &str) -> &[Value] {
        self.json
            .get(key)
            .and_then(Value::as_array)
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }

    /// Bytes of a buffer view (buffer 0 = the BIN chunk).
    pub fn view_bytes(&self, view: usize) -> Result<&[u8], String> {
        let v = self
            .list("bufferViews")
            .get(view)
            .ok_or(format!("bufferView {view} missing"))?;
        if v.get("buffer").and_then(Value::as_u64).unwrap_or(0) != 0 {
            return Err("only buffer 0 (the BIN chunk) is supported".into());
        }
        if self
            .list("buffers")
            .first()
            .is_some_and(|b| b.get("uri").is_some())
        {
            return Err("buffer 0 has a URI rather than an embedded BIN payload".into());
        }
        let off = v.get("byteOffset").and_then(Value::as_u64).unwrap_or(0) as usize;
        let len = v
            .get("byteLength")
            .and_then(Value::as_u64)
            .ok_or("bufferView without byteLength")? as usize;
        let end = off
            .checked_add(len)
            .ok_or_else(|| format!("bufferView {view} range exceeds address space"))?;
        self.bin()
            .get(off..end)
            .ok_or(format!("bufferView {view} outside the BIN chunk"))
    }

    fn accessor_source(
        &self,
        record: &Value,
        count: usize,
        component_bytes: usize,
        element_bytes: usize,
        sparse: bool,
    ) -> Result<ElementSource<'_>, String> {
        let view = field_usize(record, "bufferView")?.ok_or("missing bufferView")?;
        let buffer_view = self
            .list("bufferViews")
            .get(view)
            .ok_or(format!("bufferView {view} missing"))?;
        if sparse
            && (buffer_view.get("byteStride").is_some() || buffer_view.get("target").is_some())
        {
            return Err(format!(
                "bufferView {view} for sparse data must omit byteStride and target"
            ));
        }
        let stride = field_usize(buffer_view, "byteStride")?.unwrap_or(element_bytes);
        let offset = field_usize(record, "byteOffset")?.unwrap_or(0);
        if stride < element_bytes {
            return Err("byte stride is smaller than its element".into());
        }
        if sparse
            && (offset % component_bytes != 0
                || field_usize(buffer_view, "byteOffset")?.unwrap_or(0) % component_bytes != 0)
        {
            return Err("sparse byte offset is not aligned to the component size".into());
        }
        let end = if count == 0 {
            Some(offset)
        } else {
            (count - 1)
                .checked_mul(stride)
                .and_then(|size| size.checked_add(offset))
                .and_then(|size| size.checked_add(element_bytes))
        };
        let bytes = self.view_bytes(view)?;
        let bytes = end
            .and_then(|end| bytes.get(offset..end))
            .ok_or("reads past its bufferView")?;
        Ok(ElementSource {
            bytes,
            stride,
            element_bytes,
        })
    }

    fn sparse_source<'a>(
        &'a self,
        record: &Value,
        count: usize,
        component_bytes: usize,
        element_bytes: usize,
    ) -> Result<SparseSource<'a>, String> {
        let rows = field_usize(record, "count")?
            .filter(|n| *n > 0 && *n <= count)
            .ok_or("sparse count must be between 1 and the accessor count")?;
        let component = record["indices"]["componentType"]
            .as_u64()
            .filter(|ct| matches!(*ct, 5121 | 5123 | 5125))
            .ok_or("sparse indices need unsigned BYTE, SHORT or INT components")?;
        let index_bytes = component_size(component).expect("supported sparse index component");
        let indices =
            self.accessor_source(&record["indices"], rows, index_bytes, index_bytes, true)?;
        let values = self.accessor_source(
            &record["values"],
            rows,
            component_bytes,
            element_bytes,
            true,
        )?;
        let source = SparseSource {
            indices,
            values,
            rows,
            component,
        };
        let mut previous = None;
        for index in source.indices() {
            if index >= count {
                return Err(format!(
                    "sparse index {index} is outside the accessor's {count} elements"
                ));
            }
            if previous.is_some_and(|p| index <= p) {
                return Err(format!(
                    "sparse indices must be strictly increasing at index {index}"
                ));
            }
            previous = Some(index);
        }
        Ok(source)
    }

    pub fn accessor(&self, i: usize) -> Result<Accessor, String> {
        self.read_accessor(i)
            .map_err(|error| format!("accessor {i}: {error}"))
    }

    fn read_accessor(&self, i: usize) -> Result<Accessor, String> {
        let a = self.list("accessors").get(i).ok_or("missing")?;
        let count = field_usize(a, "count")?.ok_or("missing count")?;
        let ncomp = match a["type"].as_str().unwrap_or("") {
            "SCALAR" => 1,
            "VEC2" => 2,
            "VEC3" => 3,
            "VEC4" => 4,
            "MAT4" => 16,
            t => return Err(format!("type {t} not supported")),
        };
        let component = a["componentType"].as_u64().ok_or("missing componentType")?;
        let size = component_size(component)
            .ok_or_else(|| format!("unsupported componentType {component}"))?;
        let normalized = a["normalized"].as_bool().unwrap_or(false);
        let element_bytes = size * ncomp;
        let elements = count
            .checked_mul(ncomp)
            .ok_or("accessor size exceeds address space")?;
        let base = a
            .get("bufferView")
            .map(|_| self.accessor_source(a, count, size, element_bytes, false))
            .transpose()?;
        let sparse = a
            .get("sparse")
            .map(|record| {
                self.sparse_source(record, count, size, element_bytes)
                    .map_err(|error| format!("sparse data: {error}"))
            })
            .transpose()?;
        // An implicit zero base can declare gigabytes of output without comparable input bytes.
        if base.is_none() {
            if a.get("byteOffset").is_some() {
                return Err("byteOffset requires a bufferView".into());
            }
            if elements > MAX_IMPLICIT_BYTES / std::mem::size_of::<f64>() {
                return Err("zero-based accessor exceeds the 256 MiB decoded limit".into());
            }
        }
        let mut data = Vec::new();
        data.try_reserve_exact(elements)
            .map_err(|_| "could not allocate decoded accessor")?;
        if let Some(base) = base {
            for row in 0..count {
                data.extend(decode_components(
                    base.row(row),
                    size,
                    component,
                    normalized,
                ));
            }
        } else {
            data.resize(elements, 0.0);
        }
        if let Some(sparse) = sparse {
            for (row, index) in sparse.indices().enumerate() {
                let values = decode_components(sparse.values.row(row), size, component, normalized);
                for (out, value) in data[index * ncomp..(index + 1) * ncomp]
                    .iter_mut()
                    .zip(values)
                {
                    *out = value;
                }
            }
        }
        Ok(Accessor { count, ncomp, data })
    }
}

pub(crate) const MAX_IMPLICIT_BYTES: usize = 256 * 1024 * 1024;

struct ElementSource<'a> {
    bytes: &'a [u8],
    stride: usize,
    element_bytes: usize,
}

impl<'a> ElementSource<'a> {
    fn row(&self, row: usize) -> &'a [u8] {
        let start = row * self.stride;
        &self.bytes[start..start + self.element_bytes]
    }
}

struct SparseSource<'a> {
    indices: ElementSource<'a>,
    values: ElementSource<'a>,
    rows: usize,
    component: u64,
}

impl SparseSource<'_> {
    fn indices(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.rows)
            .map(|row| component_value(self.component, false, self.indices.row(row)) as usize)
    }
}

fn field_usize(record: &Value, key: &str) -> Result<Option<usize>, String> {
    record
        .get(key)
        .map(|v| {
            v.as_u64()
                .and_then(|x| usize::try_from(x).ok())
                .ok_or_else(|| format!("invalid {key}"))
        })
        .transpose()
}

fn component_size(component: u64) -> Option<usize> {
    match component {
        5120 | 5121 => Some(1),
        5122 | 5123 => Some(2),
        5125 | 5126 => Some(4),
        _ => None,
    }
}

fn decode_components(
    row: &[u8],
    size: usize,
    component: u64,
    normalized: bool,
) -> impl Iterator<Item = f64> + '_ {
    row.chunks_exact(size)
        .map(move |bytes| component_value(component, normalized, bytes))
}

fn component_value(component: u64, normalized: bool, bytes: &[u8]) -> f64 {
    let (number, divisor, signed) = match component {
        5126 => {
            return f32::from_le_bytes(bytes.try_into().expect("validated component width")) as f64
        }
        5125 => {
            return u32::from_le_bytes(bytes.try_into().expect("validated component width")) as f64
        }
        5123 => (
            u16::from_le_bytes(bytes.try_into().expect("validated component width")) as f64,
            65535.0,
            false,
        ),
        5122 => (
            i16::from_le_bytes(bytes.try_into().expect("validated component width")) as f64,
            32767.0,
            true,
        ),
        5121 => (f64::from(bytes[0]), 255.0, false),
        5120 => (f64::from(bytes[0] as i8), 127.0, true),
        _ => unreachable!("unsupported component"),
    };
    if !normalized {
        number
    } else if signed {
        (number / divisor).max(-1.0)
    } else {
        number / divisor
    }
}
