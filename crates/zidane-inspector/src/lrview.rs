//! `gaw lrview`: a GLB made of one draw call per node, textured from switchable texture sets.
//!
//! Self-contained: its own GLB reader, DDS decoder, CPU rasterizer and window. A material names its
//! texture by hash (`extras.lr_tex_hash`, plus `lr_tex_hash_1..3` for other samplers); the image
//! comes from a folder of `<hash>.dds` (or `.png`) files. A hash missing from the chosen set falls
//! back to the stock folder. Nothing is written except the `--screenshot` PNG.
use crate::Args;
use eframe::egui;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

pub const LRVIEW_USAGE: &str = "  gaw lrview MODEL.glb [--set NAME=DIR ...] [--sets-file FILE] [--stock DIR] [--set NAME]
      Draws a GLB with one node per draw call and a texture hash per material (extras.lr_tex_hash,
      lr_tex_hash_1..3) from folders of <hash>.dds / .png files. --set NAME=DIR defines a set (repeat it;
      the first is shown first); --sets-file reads the same as JSON {\"name\": \"dir\"} or lines of
      name=dir. A hash missing from a set falls back to --stock DIR (or the set named stock, or
      env GAW_LR_STOCK). The window shows the set and its coverage \"n/m textures\".
      Keys: Tab / Shift+Tab or 1-9 switch set; [ and ] (or , .) pick the previous / next draw, click
      picks one; I isolates the picked draw; Esc shows all; F frames what is shown; T alpha test;
      V flips V; W places draws with vs_named worldMatrix (rows c0..c3, translation in c3), B applies the bbox scale/offset (c169, c170), S skins with jointMatrices (c21+), X reads c0-c3 as columns; all on by default, --raw starts with stored positions; the panel picks the texture sampler. Drag turns, right or middle drag pans, scroll zooms.
      Options: --draw N / --hash H pick a draw, --isolate, --sampler 0..3, --yaw DEG, --pitch DEG,
      --focus X,Y,Z,R (only draws placed within R of the point), --hide N,N,... (leave out draws by capture draw number), --only-skinned (characters only), --require-hash H (only draws sampling H), --alpha-test, --no-flip-v (V is flipped by default: LR UVs are D3D V, the decoded image is top-down), --raw, --place, --bbox, --skin, --no-place, --no-bbox, --no-skin, --transpose, --cache-mb N (decoded-texture budget, default 3000).
      Offscreen (no window, CPU only): --screenshot OUT.png --set NAME [--size W[xH]] saves that view;
      an OUT with {set} in its name saves one file per set. --list prints draws, hashes and per-set
      coverage and exits. --decode-dds IN.dds --out OUT.png checks the decoder on one file.";

// ---------------------------------------------------------------- textures

pub struct Img {
    pub w: usize,
    pub h: usize,
    pub rgba: Vec<u8>,
}

/// A decoded texture with a mip chain, so small views do not shimmer.
pub struct Tex {
    pub levels: Vec<Img>,
    pub fmt: String,
    pub has_alpha: bool,
}

impl Tex {
    fn bytes(&self) -> usize {
        self.levels.iter().map(|l| l.rgba.len()).sum()
    }
}

fn u32_at(b: &[u8], o: usize) -> u32 {
    b.get(o..o + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]])).unwrap_or(0)
}

fn bc_to_rgba(px: &[u32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(px.len() * 4);
    for p in px {
        let [b, g, r, a] = p.to_le_bytes();
        out.extend_from_slice(&[r, g, b, a]);
    }
    out
}

/// Decode the first mip of a DDS file to RGBA8. Returns the image and a format label.
pub fn decode_dds(bytes: &[u8]) -> Result<(Img, String), String> {
    use texture2ddecoder as t2d;
    if bytes.len() < 128 || &bytes[0..4] != b"DDS " {
        return Err("not a DDS file".into());
    }
    let h = u32_at(bytes, 12) as usize;
    let w = u32_at(bytes, 16) as usize;
    if w == 0 || h == 0 || w > 16384 || h > 16384 {
        return Err(format!("bad size {w}x{h}"));
    }
    let pf_flags = u32_at(bytes, 80);
    let fourcc = &bytes[84..88];
    let bpp = u32_at(bytes, 88) as usize;
    let masks = [u32_at(bytes, 92), u32_at(bytes, 96), u32_at(bytes, 100), u32_at(bytes, 104)];
    #[derive(Clone, Copy, PartialEq)]
    enum K {
        Bc1,
        Bc2,
        Bc3,
        Bc4,
        Bc5,
        Bc7,
        Rgba,
        Bgra,
        R8,
    }
    let mut data_at = 128;
    let (kind, label): (Option<K>, String) = if pf_flags & 4 != 0 {
        match fourcc {
            b"DXT1" => (Some(K::Bc1), "BC1 (DXT1)".into()),
            b"DXT2" | b"DXT3" => (Some(K::Bc2), "BC2 (DXT3)".into()),
            b"DXT4" | b"DXT5" => (Some(K::Bc3), "BC3 (DXT5)".into()),
            b"ATI1" | b"BC4U" => (Some(K::Bc4), "BC4".into()),
            b"ATI2" | b"BC5U" => (Some(K::Bc5), "BC5".into()),
            b"DX10" => {
                data_at = 148;
                let f = u32_at(bytes, 128);
                match f {
                    70..=72 => (Some(K::Bc1), format!("BC1 (DXGI {f})")),
                    73..=75 => (Some(K::Bc2), format!("BC2 (DXGI {f})")),
                    76..=78 => (Some(K::Bc3), format!("BC3 (DXGI {f})")),
                    79..=81 => (Some(K::Bc4), format!("BC4 (DXGI {f})")),
                    82..=84 => (Some(K::Bc5), format!("BC5 (DXGI {f})")),
                    97..=99 => (Some(K::Bc7), format!("BC7 (DXGI {f})")),
                    27..=32 => (Some(K::Rgba), format!("RGBA8 (DXGI {f})")),
                    86..=88 | 90..=93 => (Some(K::Bgra), format!("BGRA8 (DXGI {f})")),
                    61 => (Some(K::R8), "R8 (DXGI 61)".into()),
                    _ => (None, format!("DXGI format {f}")),
                }
            }
            other => (None, format!("fourcc {}", String::from_utf8_lossy(other))),
        }
    } else if pf_flags & 0x40 != 0 || pf_flags & 0x20000 != 0 || pf_flags & 0x2 != 0 {
        (Some(K::Rgba), format!("raw {bpp}-bit masks"))
    } else {
        (None, "unknown pixel format".into())
    };
    let kind = kind.ok_or_else(|| format!("unsupported DDS: {label}"))?;
    let data = bytes.get(data_at..).ok_or("truncated DDS")?;
    let pixels = w * h;
    let need = |n: usize| if data.len() >= n { Ok(()) } else { Err(format!("truncated DDS ({} of {n} bytes)", data.len())) };
    let blocks = w.div_ceil(4) * h.div_ceil(4);
    let mut buf = vec![0u32; pixels];
    let rgba = match kind {
        K::Bc1 => {
            need(blocks * 8)?;
            t2d::decode_bc1a(data, w, h, &mut buf)?;
            bc_to_rgba(&buf)
        }
        K::Bc2 => {
            need(blocks * 16)?;
            t2d::decode_bc2(data, w, h, &mut buf)?;
            bc_to_rgba(&buf)
        }
        K::Bc3 => {
            need(blocks * 16)?;
            t2d::decode_bc3(data, w, h, &mut buf)?;
            bc_to_rgba(&buf)
        }
        K::Bc7 => {
            need(blocks * 16)?;
            t2d::decode_bc7(data, w, h, &mut buf)?;
            bc_to_rgba(&buf)
        }
        K::Bc4 => {
            need(blocks * 8)?;
            t2d::decode_bc4(data, w, h, &mut buf)?;
            let mut o = Vec::with_capacity(pixels * 4);
            for p in &buf {
                let r = p.to_le_bytes()[2];
                o.extend_from_slice(&[r, r, r, 255]);
            }
            o
        }
        K::Bc5 => {
            need(blocks * 16)?;
            t2d::decode_bc5(data, w, h, &mut buf)?;
            let mut o = Vec::with_capacity(pixels * 4);
            for p in &buf {
                let [_, g, r, _] = p.to_le_bytes();
                let (x, y) = (r as f32 / 127.5 - 1.0, g as f32 / 127.5 - 1.0);
                let z = (1.0 - x * x - y * y).max(0.0).sqrt();
                o.extend_from_slice(&[r, g, ((z * 0.5 + 0.5) * 255.0) as u8, 255]);
            }
            o
        }
        K::R8 => {
            need(pixels)?;
            data[..pixels].iter().flat_map(|&r| [r, r, r, 255]).collect()
        }
        K::Rgba | K::Bgra => {
            // Uncompressed: use the bit masks when the header has them, else the DXGI layout.
            let dx10 = data_at == 148;
            let bytes_pp = if dx10 { 4 } else { (bpp / 8).max(1) };
            need(pixels * bytes_pp)?;
            let (mut sh, mut bits) = ([0u32; 4], [0u32; 4]);
            let m = if dx10 {
                if kind == K::Bgra { [0xff0000, 0xff00, 0xff, 0xff000000] } else { [0xff, 0xff00, 0xff0000, 0xff000000] }
            } else {
                masks
            };
            for c in 0..4 {
                if m[c] != 0 {
                    sh[c] = m[c].trailing_zeros();
                    bits[c] = (m[c] >> sh[c]).count_ones();
                }
            }
            let lum = !dx10 && pf_flags & 0x20000 != 0;
            let alpha_only = !dx10 && pf_flags & 0x2 != 0 && pf_flags & 0x40 == 0;
            let mut o = Vec::with_capacity(pixels * 4);
            for i in 0..pixels {
                let mut v = 0u32;
                for k in 0..bytes_pp.min(4) {
                    v |= (data[i * bytes_pp + k] as u32) << (8 * k);
                }
                let ch = |c: usize, def: u8| -> u8 {
                    if bits[c] == 0 {
                        def
                    } else {
                        let x = (v >> sh[c]) & ((1u64 << bits[c]) - 1) as u32;
                        (x as u64 * 255 / ((1u64 << bits[c]) - 1)) as u8
                    }
                };
                if lum {
                    let l = ch(0, 0);
                    o.extend_from_slice(&[l, l, l, ch(3, 255)]);
                } else if alpha_only {
                    o.extend_from_slice(&[255, 255, 255, ch(3, 255)]);
                } else {
                    o.extend_from_slice(&[ch(0, 0), ch(1, 0), ch(2, 0), ch(3, 255)]);
                }
            }
            o
        }
    };
    Ok((Img { w, h, rgba }, label))
}

fn load_png(path: &Path) -> Result<(Img, String), String> {
    let im = image::open(path).map_err(|e| e.to_string())?.to_rgba8();
    Ok((Img { w: im.width() as usize, h: im.height() as usize, rgba: im.into_raw() }, "PNG".into()))
}

fn mip_chain(base: Img) -> Vec<Img> {
    let mut out = vec![base];
    loop {
        let p = out.last().unwrap();
        if p.w <= 1 && p.h <= 1 || out.len() >= 14 {
            break;
        }
        let (nw, nh) = ((p.w / 2).max(1), (p.h / 2).max(1));
        let mut rgba = vec![0u8; nw * nh * 4];
        for y in 0..nh {
            for x in 0..nw {
                let (x0, y0) = ((x * 2).min(p.w - 1), (y * 2).min(p.h - 1));
                let (x1, y1) = ((x * 2 + 1).min(p.w - 1), (y * 2 + 1).min(p.h - 1));
                for c in 0..4 {
                    let s = p.rgba[(y0 * p.w + x0) * 4 + c] as u32 + p.rgba[(y0 * p.w + x1) * 4 + c] as u32 + p.rgba[(y1 * p.w + x0) * 4 + c] as u32 + p.rgba[(y1 * p.w + x1) * 4 + c] as u32;
                    rgba[(y * nw + x) * 4 + c] = ((s + 2) / 4) as u8;
                }
            }
        }
        out.push(Img { w: nw, h: nh, rgba });
    }
    out
}

fn load_tex(path: &Path) -> Result<Tex, String> {
    let (img, fmt) = if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")) {
        load_png(path)?
    } else {
        decode_dds(&std::fs::read(path).map_err(|e| e.to_string())?)?
    };
    let has_alpha = img.rgba.chunks_exact(4).any(|p| p[3] < 250);
    Ok(Tex { levels: mip_chain(img), fmt, has_alpha })
}

// ---------------------------------------------------------------- sets and the decoded-image cache

pub struct SetDef {
    pub name: String,
    pub dir: PathBuf,
    /// Lowercase hash -> file, from one directory listing.
    pub files: HashMap<String, PathBuf>,
}

impl SetDef {
    fn open(name: &str, dir: &Path) -> Result<SetDef, String> {
        let rd = std::fs::read_dir(dir).map_err(|e| format!("set {name}: {}: {e}", dir.display()))?;
        let mut files: HashMap<String, PathBuf> = HashMap::new();
        for e in rd.flatten() {
            let p = e.path();
            let ext = p.extension().and_then(|x| x.to_str()).unwrap_or("").to_ascii_lowercase();
            if ext != "dds" && ext != "png" {
                continue;
            }
            if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                // A .dds beats a .png of the same hash.
                let k = stem.to_ascii_lowercase();
                if ext == "dds" || !files.contains_key(&k) {
                    files.insert(k, p);
                }
            }
        }
        Ok(SetDef { name: name.to_owned(), dir: dir.to_owned(), files })
    }
}

enum Slot {
    Loading,
    Ready(Arc<Tex>, AtomicU64),
    Failed(String),
}

/// Decoded textures by file path, filled by worker threads, trimmed to a byte budget (oldest use first).
pub struct Store {
    map: Mutex<HashMap<PathBuf, Slot>>,
    pending: AtomicUsize,
    stamp: AtomicU64,
    version: AtomicU64,
    budget: usize,
}

pub enum Got {
    Ready(Arc<Tex>),
    Loading,
    Failed(String),
    Absent,
}

impl Store {
    fn new(budget_mb: usize) -> Arc<Store> {
        Arc::new(Store { map: Mutex::new(HashMap::new()), pending: AtomicUsize::new(0), stamp: AtomicU64::new(1), version: AtomicU64::new(0), budget: budget_mb.max(64) * 1_048_576 })
    }

    fn get(&self, path: &Path) -> Got {
        let m = self.map.lock().unwrap();
        match m.get(path) {
            Some(Slot::Ready(t, s)) => {
                s.store(self.stamp.fetch_add(1, Ordering::Relaxed), Ordering::Relaxed);
                Got::Ready(t.clone())
            }
            Some(Slot::Loading) => Got::Loading,
            Some(Slot::Failed(e)) => Got::Failed(e.clone()),
            None => Got::Absent,
        }
    }

    /// Start decoding every path not already cached or loading. Touches the cached ones so they stay.
    fn request(self: &Arc<Self>, paths: Vec<PathBuf>, ctx: Option<egui::Context>) {
        let mut todo = Vec::new();
        {
            let mut m = self.map.lock().unwrap();
            for p in paths {
                match m.get(&p) {
                    Some(Slot::Ready(_, s)) => s.store(self.stamp.fetch_add(1, Ordering::Relaxed), Ordering::Relaxed),
                    Some(_) => {}
                    None => {
                        m.insert(p.clone(), Slot::Loading);
                        todo.push(p);
                    }
                }
            }
        }
        if todo.is_empty() {
            return;
        }
        self.pending.fetch_add(todo.len(), Ordering::SeqCst);
        let queue = Arc::new(Mutex::new(todo));
        for _ in 0..4 {
            let (me, q, ctx) = (self.clone(), queue.clone(), ctx.clone());
            std::thread::spawn(move || loop {
                let Some(p) = q.lock().unwrap().pop() else { break };
                let r = load_tex(&p);
                {
                    let mut m = me.map.lock().unwrap();
                    m.insert(
                        p,
                        match r {
                            Ok(t) => Slot::Ready(Arc::new(t), AtomicU64::new(me.stamp.fetch_add(1, Ordering::Relaxed))),
                            Err(e) => Slot::Failed(e),
                        },
                    );
                    me.trim(&mut m);
                }
                me.version.fetch_add(1, Ordering::SeqCst);
                me.pending.fetch_sub(1, Ordering::SeqCst);
                if let Some(c) = &ctx {
                    c.request_repaint();
                }
            });
        }
    }

    fn trim(&self, m: &mut HashMap<PathBuf, Slot>) {
        let mut total: usize = m.values().map(|s| if let Slot::Ready(t, _) = s { t.bytes() } else { 0 }).sum();
        while total > self.budget {
            let oldest = m
                .iter()
                .filter_map(|(k, s)| if let Slot::Ready(t, st) = s { Some((st.load(Ordering::Relaxed), k.clone(), t.bytes())) } else { None })
                .min_by_key(|x| x.0);
            let Some((_, k, b)) = oldest else { break };
            m.remove(&k);
            total -= b;
        }
    }

    fn wait(&self) {
        while self.pending.load(Ordering::SeqCst) > 0 {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
}

// ---------------------------------------------------------------- the model

pub struct Draw {
    pub idx: usize,
    pub name: String,
    pub node: usize,
    pub hashes: [Option<String>; 4],
    pub draw_n: Option<i64>,
    pub vs_c: usize,
    /// vs_named worldMatrix (c0-c3, 16 floats), ModelBBoxScale (c169) and ModelBBoxOffSet (c170), when the capture has them.
    pub world: Option<[f32; 16]>,
    pub bbox: Option<([f32; 3], [f32; 3])>,
    /// Joint skinning (the vertex shader's isSkining branch): jointMatrices at c21+ (3 rows of float4 per joint), per-vertex joint
    /// indices and weights (_LR_JOINTS / _LR_WEIGHTS). None when the draw is not skinned or the capture has no joints.
    pub skin: Option<Skin>,
    pub pos: Vec<[f32; 3]>,
    pub nrm: Vec<[f32; 3]>,
    pub uv: Vec<[f32; 2]>,
    pub tris: Vec<[u32; 3]>,
}

pub struct Skin {
    pub jm: Vec<f32>,
    pub joints: Vec<[u32; 4]>,
    pub weights: Vec<[f32; 4]>,
}

pub struct Scene {
    pub draws: Vec<Draw>,
}

type M4 = [f32; 16];

fn m_mul(a: &M4, b: &M4) -> M4 {
    let mut o = [0f32; 16];
    for c in 0..4 {
        for r in 0..4 {
            o[c * 4 + r] = (0..4).map(|k| a[k * 4 + r] * b[c * 4 + k]).sum();
        }
    }
    o
}

const IDENT: M4 = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];

fn node_matrix(n: &Value) -> M4 {
    let f = |v: &Value, k: usize, d: f32| v.get(k).and_then(Value::as_f64).map(|x| x as f32).unwrap_or(d);
    if let Some(m) = n.get("matrix") {
        let mut o = IDENT;
        for (i, x) in o.iter_mut().enumerate() {
            *x = f(m, i, *x);
        }
        return o;
    }
    let (t, r, s) = (n.get("translation").cloned().unwrap_or(Value::Null), n.get("rotation").cloned().unwrap_or(Value::Null), n.get("scale").cloned().unwrap_or(Value::Null));
    let (x, y, z, w) = (f(&r, 0, 0.0), f(&r, 1, 0.0), f(&r, 2, 0.0), f(&r, 3, 1.0));
    let (sx, sy, sz) = (f(&s, 0, 1.0), f(&s, 1, 1.0), f(&s, 2, 1.0));
    [
        (1.0 - 2.0 * (y * y + z * z)) * sx, 2.0 * (x * y + z * w) * sx, 2.0 * (x * z - y * w) * sx, 0.0,
        2.0 * (x * y - z * w) * sy, (1.0 - 2.0 * (x * x + z * z)) * sy, 2.0 * (y * z + x * w) * sy, 0.0,
        2.0 * (x * z + y * w) * sz, 2.0 * (y * z - x * w) * sz, (1.0 - 2.0 * (x * x + y * y)) * sz, 0.0,
        f(&t, 0, 0.0), f(&t, 1, 0.0), f(&t, 2, 0.0), 1.0,
    ]
}

struct Glb {
    json: Value,
    bin: Vec<u8>,
}

fn read_glb(path: &Path) -> Result<Glb, String> {
    let b = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if b.len() < 20 || &b[0..4] != b"glTF" {
        return Err("not a GLB file".into());
    }
    let (mut o, mut json, mut bin) = (12usize, None, Vec::new());
    while o + 8 <= b.len() {
        let len = u32_at(&b, o) as usize;
        let ty = &b[o + 4..o + 8];
        let body = b.get(o + 8..o + 8 + len).ok_or("truncated GLB chunk")?;
        if ty == b"JSON" {
            json = Some(serde_json::from_slice::<Value>(body).map_err(|e| e.to_string())?);
        } else if ty == b"BIN\0" && bin.is_empty() {
            bin = body.to_vec();
        }
        o += 8 + len.div_ceil(4) * 4;
    }
    Ok(Glb { json: json.ok_or("GLB has no JSON chunk")?, bin })
}

impl Glb {
    /// Read an accessor as rows of `n` floats (normalized integers become 0..1 or -1..1).
    fn floats(&self, acc: usize, n: usize) -> Result<Vec<f32>, String> {
        let a = &self.json["accessors"][acc];
        let count = a["count"].as_u64().ok_or("accessor without count")? as usize;
        let ct = a["componentType"].as_u64().unwrap_or(5126);
        let comps = match a["type"].as_str().unwrap_or("SCALAR") {
            "SCALAR" => 1,
            "VEC2" => 2,
            "VEC3" => 3,
            "VEC4" => 4,
            t => return Err(format!("accessor type {t}")),
        };
        let norm = a["normalized"].as_bool().unwrap_or(false);
        let csize = match ct {
            5120 | 5121 => 1,
            5122 | 5123 => 2,
            _ => 4,
        };
        let bv = &self.json["bufferViews"][a["bufferView"].as_u64().ok_or("accessor without bufferView")? as usize];
        let base = bv["byteOffset"].as_u64().unwrap_or(0) as usize + a["byteOffset"].as_u64().unwrap_or(0) as usize;
        let stride = bv["byteStride"].as_u64().map(|s| s as usize).filter(|&s| s > 0).unwrap_or(comps * csize);
        let mut out = Vec::with_capacity(count * n);
        for i in 0..count {
            for c in 0..n {
                let o = base + i * stride + c * csize;
                let s = self.bin.get(o..o + csize).ok_or("accessor runs past the buffer")?;
                let v = if c >= comps {
                    0.0
                } else {
                    match ct {
                        5126 => f32::from_le_bytes([s[0], s[1], s[2], s[3]]),
                        5125 => u32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f32,
                        5123 => {
                            let x = u16::from_le_bytes([s[0], s[1]]) as f32;
                            if norm { x / 65535.0 } else { x }
                        }
                        5122 => {
                            let x = i16::from_le_bytes([s[0], s[1]]) as f32;
                            if norm { (x / 32767.0).max(-1.0) } else { x }
                        }
                        5121 => {
                            let x = s[0] as f32;
                            if norm { x / 255.0 } else { x }
                        }
                        _ => {
                            let x = s[0] as i8 as f32;
                            if norm { (x / 127.0).max(-1.0) } else { x }
                        }
                    }
                };
                out.push(v);
            }
        }
        Ok(out)
    }

    fn indices(&self, acc: usize) -> Result<Vec<u32>, String> {
        Ok(self.floats(acc, 1)?.into_iter().map(|f| f as u32).collect())
    }
}

fn strip_to_tris(idx: &[u32], mode: u64) -> Vec<[u32; 3]> {
    let mut t = Vec::new();
    match mode {
        4 => idx.chunks_exact(3).for_each(|c| t.push([c[0], c[1], c[2]])),
        5 => {
            for i in 2..idx.len() {
                let (a, b, c) = (idx[i - 2], idx[i - 1], idx[i]);
                if a == b || b == c || a == c {
                    continue; // degenerate restart triangles
                }
                t.push(if i % 2 == 0 { [a, b, c] } else { [b, a, c] });
            }
        }
        6 => {
            for i in 2..idx.len() {
                t.push([idx[0], idx[i - 1], idx[i]]);
            }
        }
        _ => {}
    }
    t
}

fn hash_of(v: &Value) -> Option<String> {
    let s = v.as_str()?.trim().to_ascii_lowercase();
    if s.is_empty() { None } else { Some(s) }
}

pub fn load_scene(path: &Path) -> Result<Scene, String> {
    let g = read_glb(path)?;
    let j = &g.json;
    let nodes = j["nodes"].as_array().cloned().unwrap_or_default();
    // World matrices by walking the scene from its roots.
    let mut parent = vec![None; nodes.len()];
    for (i, n) in nodes.iter().enumerate() {
        for c in n["children"].as_array().into_iter().flatten().filter_map(Value::as_u64) {
            if (c as usize) < nodes.len() {
                parent[c as usize] = Some(i);
            }
        }
    }
    let mut world: Vec<Option<M4>> = vec![None; nodes.len()];
    fn resolve(i: usize, nodes: &[Value], parent: &[Option<usize>], world: &mut Vec<Option<M4>>, depth: usize) -> M4 {
        if let Some(m) = world[i] {
            return m;
        }
        let local = node_matrix(&nodes[i]);
        let m = match parent[i] {
            Some(p) if depth < 64 => m_mul(&resolve(p, nodes, parent, world, depth + 1), &local),
            _ => local,
        };
        world[i] = Some(m);
        m
    }
    let mut draws = Vec::new();
    for (ni, n) in nodes.iter().enumerate() {
        let Some(mi) = n["mesh"].as_u64() else { continue };
        let m = resolve(ni, &nodes, &parent, &mut world, 0);
        let mesh = &j["meshes"][mi as usize];
        let name = n["name"].as_str().or(mesh["name"].as_str()).map(str::to_owned).unwrap_or_else(|| format!("node{ni}"));
        let ex = &n["extras"];
        let draw_n = ex["draw"].as_i64();
        let vs_c = ex["vs_c"].as_array().map(Vec::len).unwrap_or(0);
        let named = |k: &str, n: usize| -> Option<Vec<f32>> {
            let v: Vec<f32> = ex["vs_named"][k]["v"].as_array()?.iter().filter_map(|x| x.as_f64().map(|f| f as f32)).collect();
            if v.len() >= n { Some(v) } else { None }
        };
        let bbox = match (named("ModelBBoxScale", 3), named("ModelBBoxOffSet", 3)) {
            (Some(a), Some(b)) => Some(([a[0], a[1], a[2]], [b[0], b[1], b[2]])),
            _ => None,
        };
        // Some shaders (the character vertex shaders) name no worldMatrix in their constant table, but still read c0-c3 as the world
        // rows: fall back to the raw c0-c3 of vs_c for any draw that has a bbox (a model-space draw).
        let world = named("worldMatrix", 16).map(|v| std::array::from_fn(|i| v[i])).or_else(|| {
            if bbox.is_none() {
                return None;
            }
            let c: Vec<f32> = ex["vs_c"].as_array()?.iter().take(16).filter_map(|x| x.as_f64().map(|f| f as f32)).collect();
            if c.len() == 16 { Some(std::array::from_fn(|i| c[i])) } else { None }
        });
        let skinned = ["isSkining", "$isSkining"].iter().any(|k| ex["vs_named"][*k]["v"][0].as_f64().map(|x| x != 0.0).unwrap_or(false));
        let jm = named("jointMatrices", 12);
        for prim in mesh["primitives"].as_array().into_iter().flatten() {
            let attr = &prim["attributes"];
            let Some(pa) = attr["POSITION"].as_u64() else { continue };
            let p = g.floats(pa as usize, 3)?;
            let nv = p.len() / 3;
            let pos: Vec<[f32; 3]> = p
                .chunks_exact(3)
                .map(|c| [m[0] * c[0] + m[4] * c[1] + m[8] * c[2] + m[12], m[1] * c[0] + m[5] * c[1] + m[9] * c[2] + m[13], m[2] * c[0] + m[6] * c[1] + m[10] * c[2] + m[14]])
                .collect();
            let nrm: Vec<[f32; 3]> = match attr["NORMAL"].as_u64() {
                Some(a) => g.floats(a as usize, 3)?.chunks_exact(3).map(|c| [m[0] * c[0] + m[4] * c[1] + m[8] * c[2], m[1] * c[0] + m[5] * c[1] + m[9] * c[2], m[2] * c[0] + m[6] * c[1] + m[10] * c[2]]).collect(),
                None => Vec::new(),
            };
            let uvk = if std::env::var("LRVIEW_UV").as_deref() == Ok("1") && attr["TEXCOORD_1"].is_u64() { "TEXCOORD_1" } else { "TEXCOORD_0" };
            let uv: Vec<[f32; 2]> = match attr[uvk].as_u64() {
                Some(a) => g.floats(a as usize, 2)?.chunks_exact(2).map(|c| [c[0], c[1]]).collect(),
                None => vec![[0.0, 0.0]; nv],
            };
            let idx: Vec<u32> = match prim["indices"].as_u64() {
                Some(a) => g.indices(a as usize)?,
                None => (0..nv as u32).collect(),
            };
            let tris: Vec<[u32; 3]> = strip_to_tris(&idx, prim["mode"].as_u64().unwrap_or(4)).into_iter().filter(|t| t.iter().all(|&i| (i as usize) < nv)).collect();
            let mut hashes: [Option<String>; 4] = [None, None, None, None];
            if let Some(mat) = prim["material"].as_u64() {
                let me = &j["materials"][mat as usize]["extras"];
                hashes[0] = hash_of(&me["lr_tex_hash"]);
                for (k, h) in hashes.iter_mut().enumerate().skip(1) {
                    *h = hash_of(&me[format!("lr_tex_hash_{k}")]);
                }
            }
            let skin = match (skinned, &jm, attr["_LR_JOINTS"].as_u64(), attr["_LR_WEIGHTS"].as_u64()) {
                (true, Some(jm), Some(ja), Some(wa)) => {
                    let j = g.floats(ja as usize, 4)?;
                    let w = g.floats(wa as usize, 4)?;
                    if j.len() == nv * 4 && w.len() == nv * 4 {
                        Some(Skin {
                            jm: jm.clone(),
                            joints: j.chunks_exact(4).map(|c| [c[0] as u32, c[1] as u32, c[2] as u32, c[3] as u32]).collect(),
                            weights: w.chunks_exact(4).map(|c| [c[0], c[1], c[2], c[3]]).collect(),
                        })
                    } else {
                        None
                    }
                }
                _ => None,
            };
            let idx = draws.len();
            draws.push(Draw { idx, name: name.clone(), node: ni, hashes, draw_n, vs_c, world, bbox, skin, pos, nrm, uv: if uv.len() == nv { uv } else { vec![[0.0, 0.0]; nv] }, tris });
        }
    }
    if draws.is_empty() {
        return Err("no mesh nodes with POSITION in this GLB".into());
    }
    Ok(Scene { draws })
}

impl Draw {
    /// Vertex positions as drawn. Raw as stored, or the vertex shader's own chain (verified against vs_12_11 and a real capture):
    ///   p = raw * ModelBBoxScale (c169) + ModelBBoxOffSet (c170)        (`bbox`)
    ///   p = sum_k w_k * J[idx_k] * (p, 1)   J = 3 rows of float4 at c21 + 3 * idx (translation in w)   (`skin`, isSkining draws)
    ///   world = (p, 1) * [c0; c1; c2; c3]   rows, row vector times matrix, translation in c3         (`place`)
    /// `transpose` reads c0..c3 as columns instead (does not match the shader; kept to compare).
    fn place_vertex(&self, vi: usize, o: &Opts) -> [f32; 3] {
        let skin = if o.skin { self.skin.as_ref() } else { None };
        let mut p = self.pos[vi];
        if o.bbox {
            if let Some((s, t)) = &self.bbox {
                p = [p[0] * s[0] + t[0], p[1] * s[1] + t[1], p[2] * s[2] + t[2]];
            }
        }
        if let Some(sk) = skin {
            let mut q = [0.0f32; 3];
            for k in 0..4 {
                let (w, j) = (sk.weights[vi][k], sk.joints[vi][k] as usize);
                if w == 0.0 || (3 * j + 3) * 4 > sk.jm.len() {
                    continue;
                }
                for r in 0..3 {
                    let m = &sk.jm[(3 * j + r) * 4..(3 * j + r) * 4 + 4];
                    q[r] += w * (m[0] * p[0] + m[1] * p[1] + m[2] * p[2] + m[3]);
                }
            }
            p = q;
        }
        if o.place {
            if let Some(m) = &self.world {
                let g = |r: usize, c: usize| if o.transpose { m[r * 4 + c] } else { m[c * 4 + r] };
                p = std::array::from_fn(|r| g(r, 0) * p[0] + g(r, 1) * p[1] + g(r, 2) * p[2] + g(r, 3));
            }
        }
        p
    }

    fn positions(&self, o: &Opts) -> std::borrow::Cow<'_, [[f32; 3]]> {
        let skin = if o.skin { self.skin.as_ref() } else { None };
        if !o.place && !o.bbox && skin.is_none() {
            return std::borrow::Cow::Borrowed(&self.pos);
        }
        std::borrow::Cow::Owned((0..self.pos.len()).map(|vi| self.place_vertex(vi, o)).collect())
    }

    /// Where the draw sits as placed: the mean of up to 16 spread-out vertices.
    fn anchor(&self, o: &Opts) -> [f32; 3] {
        let n = self.pos.len().max(1);
        let step = (n / 16).max(1);
        let (mut a, mut c) = ([0.0f32; 3], 0.0f32);
        for vi in (0..self.pos.len()).step_by(step) {
            let p = self.place_vertex(vi, o);
            for k in 0..3 {
                a[k] += p[k];
            }
            c += 1.0;
        }
        if c > 0.0 { [a[0] / c, a[1] / c, a[2] / c] } else { a }
    }
}

impl Scene {
    fn bounds(&self, vis: &dyn Fn(usize) -> bool, o: &Opts) -> ([f32; 3], [f32; 3]) {
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for d in self.draws.iter().filter(|d| vis(d.idx)) {
            for p in d.positions(o).iter() {
                for k in 0..3 {
                    lo[k] = lo[k].min(p[k]);
                    hi[k] = hi[k].max(p[k]);
                }
            }
        }
        if lo[0] > hi[0] {
            return ([-1.0; 3], [1.0; 3]);
        }
        (lo, hi)
    }

    /// Every distinct hash (all samplers) in file order.
    fn all_hashes(&self) -> Vec<String> {
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for d in &self.draws {
            for h in d.hashes.iter().flatten() {
                if seen.insert(h.clone()) {
                    out.push(h.clone());
                }
            }
        }
        out
    }
}

// ---------------------------------------------------------------- the world: sets + stock

pub struct World {
    pub sets: Vec<SetDef>,
    pub stock: Option<SetDef>,
    pub store: Arc<Store>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Src {
    Set,
    Stock,
    Missing,
}

pub struct Coverage {
    pub total: usize,
    pub in_set: usize,
    pub stock: usize,
    pub missing: usize,
}

impl World {
    /// Where a hash's image comes from under set `si`.
    fn resolve(&self, si: usize, hash: &str) -> (Src, Option<&PathBuf>) {
        if let Some(p) = self.sets[si].files.get(hash) {
            return (Src::Set, Some(p));
        }
        if let Some(p) = self.stock.as_ref().and_then(|s| s.files.get(hash)) {
            return (Src::Stock, Some(p));
        }
        (Src::Missing, None)
    }

    fn coverage(&self, scene: &Scene, si: usize) -> Coverage {
        let hs = scene.all_hashes();
        let mut c = Coverage { total: hs.len(), in_set: 0, stock: 0, missing: 0 };
        for h in &hs {
            match self.resolve(si, h).0 {
                Src::Set => c.in_set += 1,
                Src::Stock => c.stock += 1,
                Src::Missing => c.missing += 1,
            }
        }
        c
    }

    fn request_set(&self, scene: &Scene, si: usize, sampler: Option<usize>, ctx: Option<egui::Context>) {
        let mut paths = Vec::new();
        for d in &scene.draws {
            for (k, h) in d.hashes.iter().enumerate() {
                if sampler.is_some_and(|s| s != k) {
                    continue;
                }
                if let Some(h) = h {
                    if let Some(p) = self.resolve(si, h).1 {
                        if !paths.contains(p) {
                            paths.push(p.clone());
                        }
                    }
                }
            }
        }
        self.store.request(paths, ctx);
    }
}

fn parse_sets_file(path: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut out = Vec::new();
    let t = text.trim_start_matches('\u{feff}').trim_start();
    if t.starts_with('{') || t.starts_with('[') {
        let v: Value = serde_json::from_str(t).map_err(|e| format!("{}: {e}", path.display()))?;
        match &v {
            Value::Object(o) => {
                for (k, d) in o {
                    out.push((k.clone(), PathBuf::from(d.as_str().ok_or_else(|| format!("{k}: value must be a folder path"))?)));
                }
            }
            Value::Array(a) => {
                for e in a {
                    let (n, d) = (e["name"].as_str(), e["dir"].as_str().or(e["path"].as_str()));
                    out.push((n.ok_or("each entry needs a name")?.to_owned(), PathBuf::from(d.ok_or("each entry needs a dir")?)));
                }
            }
            _ => return Err("sets file must be a JSON object or array".into()),
        }
    } else {
        for line in t.lines() {
            let l = line.trim();
            if l.is_empty() || l.starts_with('#') || l.starts_with('[') {
                continue;
            }
            let (k, v) = l.split_once('=').ok_or_else(|| format!("sets file line without =: {l}"))?;
            out.push((k.trim().trim_matches('"').to_owned(), PathBuf::from(v.trim().trim_matches('"').trim_matches('\''))));
        }
    }
    Ok(out)
}

fn build_world(args: &Args) -> Result<(World, Option<String>), String> {
    let mut defs: Vec<(String, PathBuf)> = Vec::new();
    let mut pick: Option<String> = None;
    if let Some(f) = args.opt("--sets-file") {
        defs.extend(parse_sets_file(Path::new(f))?);
    }
    for s in args.opts("--set") {
        match s.split_once('=') {
            Some((n, d)) => defs.push((n.to_owned(), PathBuf::from(d))),
            None => pick = Some(s.to_owned()),
        }
    }
    let stock_dir = args.opt("--stock").map(PathBuf::from).or_else(|| defs.iter().find(|(n, _)| n == "stock").map(|(_, d)| d.clone())).or_else(|| std::env::var("GAW_LR_STOCK").ok().map(PathBuf::from));
    if defs.is_empty() {
        let d = stock_dir.clone().ok_or("no texture sets: give --set NAME=DIR (or --sets-file, --stock DIR, env GAW_LR_STOCK)")?;
        defs.push(("stock".into(), d));
    }
    let mut sets = Vec::new();
    for (n, d) in &defs {
        sets.push(SetDef::open(n, d)?);
    }
    let stock = match stock_dir {
        Some(d) => Some(match sets.iter().find(|s| s.dir == d) {
            Some(s) => SetDef { name: s.name.clone(), dir: s.dir.clone(), files: s.files.clone() },
            None => SetDef::open("stock", &d)?,
        }),
        None => None,
    };
    let budget = args.opt("--cache-mb").and_then(|s| s.parse().ok()).unwrap_or(3000);
    Ok((World { sets, stock, store: Store::new(budget) }, pick))
}

// ---------------------------------------------------------------- the renderer

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Cam {
    pub yaw: f32,
    pub pitch: f32,
    pub dist: f32,
    pub target: [f32; 3],
}

const FOV_Y: f32 = 30.0 * std::f32::consts::PI / 180.0;

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn norm(a: [f32; 3]) -> [f32; 3] {
    let l = dot(a, a).sqrt().max(1e-9);
    [a[0] / l, a[1] / l, a[2] / l]
}

impl Cam {
    fn basis(&self) -> ([f32; 3], [f32; 3], [f32; 3], [f32; 3]) {
        let (cp, sp, cy, sy) = (self.pitch.cos(), self.pitch.sin(), self.yaw.cos(), self.yaw.sin());
        let eye = [self.target[0] + self.dist * cp * sy, self.target[1] + self.dist * sp, self.target[2] + self.dist * cp * cy];
        let f = norm(sub(self.target, eye));
        let r = norm(cross(f, [0.0, 1.0, 0.0]));
        let u = cross(r, f);
        (eye, f, r, u)
    }

    /// Frame a box so it fits a view of the given aspect.
    fn fit(lo: [f32; 3], hi: [f32; 3], aspect: f32, yaw: f32, pitch: f32) -> Cam {
        let target = std::array::from_fn(|k| 0.5 * (lo[k] + hi[k]));
        let r = 0.5 * dot(sub(hi, lo), sub(hi, lo)).sqrt().max(1e-4);
        let t = (FOV_Y * 0.5).tan();
        let dist = r / t.min(t * aspect.min(1.0)) * 1.05;
        Cam { yaw, pitch, dist, target }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Opts {
    pub place: bool,
    pub bbox: bool,
    pub skin: bool,
    pub transpose: bool,
    pub sampler: usize,
    pub alpha_test: bool,
    pub flip_v: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Vis {
    Hidden,
    Normal,
    Dim,
}

enum DrawTex {
    Image(Arc<Tex>),
    Loading,
    NoHash,
    Missing,
}

pub struct Frame {
    pub rgba: Vec<u8>,
    pub pick: Vec<i32>,
}

const BG_TOP: [f32; 3] = [0x2a as f32, 0x2f as f32, 0x3a as f32];
const BG_BOT: [f32; 3] = [0x12 as f32, 0x14 as f32, 0x18 as f32];

fn sample(t: &Tex, level: usize, u: f32, v: f32) -> [f32; 4] {
    let l = &t.levels[level.min(t.levels.len() - 1)];
    let (x, y) = (u * l.w as f32 - 0.5, v * l.h as f32 - 0.5);
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let wrap = |i: i64, n: usize| i.rem_euclid(n as i64) as usize;
    let (xa, xb, ya, yb) = (wrap(x0 as i64, l.w), wrap(x0 as i64 + 1, l.w), wrap(y0 as i64, l.h), wrap(y0 as i64 + 1, l.h));
    let px = |xx: usize, yy: usize, c: usize| l.rgba[(yy * l.w + xx) * 4 + c] as f32;
    let mut o = [0f32; 4];
    for (c, out) in o.iter_mut().enumerate() {
        let top = px(xa, ya, c) * (1.0 - fx) + px(xb, ya, c) * fx;
        let bot = px(xa, yb, c) * (1.0 - fx) + px(xb, yb, c) * fx;
        *out = top * (1.0 - fy) + bot * fy;
    }
    o
}

/// Draw the scene. `vis` says which draws show, `tex` gives each draw's image.
fn render(scene: &Scene, cam: &Cam, w: usize, h: usize, vis: &[Vis], texs: &[DrawTex], o: &Opts) -> Frame {
    let mut rgba = vec![0u8; w * h * 4];
    for y in 0..h {
        let t = y as f32 / h.max(1) as f32;
        for x in 0..w {
            for c in 0..3 {
                rgba[(y * w + x) * 4 + c] = (BG_TOP[c] + (BG_BOT[c] - BG_TOP[c]) * t) as u8;
            }
            rgba[(y * w + x) * 4 + 3] = 255;
        }
    }
    let mut pick = vec![-1i32; w * h];
    let mut depth = vec![f32::INFINITY; w * h];
    let (eye, f, r, u) = cam.basis();
    let focal = 0.5 * h as f32 / (FOV_Y * 0.5).tan();
    let (cx, cy) = (0.5 * w as f32, 0.5 * h as f32);
    let near = (cam.dist * 0.01).max(1e-4);
    for d in &scene.draws {
        if vis[d.idx] == Vis::Hidden {
            continue;
        }
        let dim = vis[d.idx] == Vis::Dim;
        let dpos = d.positions(o);
        let proj: Vec<[f32; 3]> = dpos
            .iter()
            .map(|&p| {
                let q = sub(p, eye);
                let z = dot(q, f);
                [cx + focal * dot(q, r) / z, cy - focal * dot(q, u) / z, z]
            })
            .collect();
        let tex = match &texs[d.idx] {
            DrawTex::Image(t) => Some(t),
            _ => None,
        };
        let flat: [f32; 3] = match &texs[d.idx] {
            DrawTex::Image(_) => [0.0; 3],
            DrawTex::Loading => [70.0, 74.0, 82.0],
            DrawTex::NoHash => [165.0, 165.0, 170.0],
            DrawTex::Missing => [200.0, 70.0, 200.0],
        };
        for t in &d.tris {
            let (i0, i1, i2) = (t[0] as usize, t[1] as usize, t[2] as usize);
            let (a, b, c) = (proj[i0], proj[i1], proj[i2]);
            if a[2] < near || b[2] < near || c[2] < near {
                continue;
            }
            let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
            if area.abs() < 1e-6 {
                continue;
            }
            let (minx, maxx) = (a[0].min(b[0]).min(c[0]).floor().max(0.0) as i64, a[0].max(b[0]).max(c[0]).ceil().min(w as f32 - 1.0) as i64);
            let (miny, maxy) = (a[1].min(b[1]).min(c[1]).floor().max(0.0) as i64, a[1].max(b[1]).max(c[1]).ceil().min(h as f32 - 1.0) as i64);
            if minx > maxx || miny > maxy {
                continue;
            }
            let (uv0, uv1, uv2) = (d.uv[i0], d.uv[i1], d.uv[i2]);
            let vv = |v: f32| if o.flip_v { 1.0 - v } else { v };
            let (uv0, uv1, uv2) = ([uv0[0], vv(uv0[1])], [uv1[0], vv(uv1[1])], [uv2[0], vv(uv2[1])]);
            let level = match tex {
                Some(tx) => {
                    let ua = ((uv1[0] - uv0[0]) * (uv2[1] - uv0[1]) - (uv1[1] - uv0[1]) * (uv2[0] - uv0[0])).abs();
                    let base = &tx.levels[0];
                    let texel_area = ua * (base.w * base.h) as f32;
                    ((texel_area / (area.abs() * 0.5)).max(1.0).log2() * 0.5).round() as usize
                }
                None => 0,
            };
            // Face shade for textureless draws: a flat triangle normal against the view direction.
            let shade = if tex.is_none() {
                let n = norm(cross(sub(dpos[i1], dpos[i0]), sub(dpos[i2], dpos[i0])));
                0.55 + 0.45 * dot(n, f).abs()
            } else {
                1.0
            };
            let inv = [1.0 / a[2], 1.0 / b[2], 1.0 / c[2]];
            for y in miny..=maxy {
                for x in minx..=maxx {
                    let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                    let w0 = ((b[0] - px) * (c[1] - py) - (b[1] - py) * (c[0] - px)) / area;
                    let w1 = ((c[0] - px) * (a[1] - py) - (c[1] - py) * (a[0] - px)) / area;
                    let w2 = 1.0 - w0 - w1;
                    if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                        continue;
                    }
                    let iz = w0 * inv[0] + w1 * inv[1] + w2 * inv[2];
                    let z = 1.0 / iz;
                    let pi = y as usize * w + x as usize;
                    if z >= depth[pi] {
                        continue;
                    }
                    let col: [f32; 3] = match tex {
                        Some(tx) => {
                            let uu = (w0 * inv[0] * uv0[0] + w1 * inv[1] * uv1[0] + w2 * inv[2] * uv2[0]) * z;
                            let vq = (w0 * inv[0] * uv0[1] + w1 * inv[1] * uv1[1] + w2 * inv[2] * uv2[1]) * z;
                            let s = sample(tx, level, uu - uu.floor(), vq - vq.floor());
                            if o.alpha_test && s[3] < 128.0 {
                                continue;
                            }
                            [s[0], s[1], s[2]]
                        }
                        None => [flat[0] * shade, flat[1] * shade, flat[2] * shade],
                    };
                    depth[pi] = z;
                    pick[pi] = d.idx as i32;
                    for k in 0..3 {
                        let bg = rgba[pi * 4 + k] as f32;
                        let _ = bg;
                        rgba[pi * 4 + k] = if dim { (col[k] * 0.28 + BG_TOP[k] * 0.72) as u8 } else { col[k].clamp(0.0, 255.0) as u8 };
                    }
                }
            }
        }
    }
    Frame { rgba, pick }
}

// ---------------------------------------------------------------- shared view state

struct View {
    cam: Cam,
    set: usize,
    sel: Option<usize>,
    isolate: bool,
    opts: Opts,
    /// --focus X,Y,Z,R: only draws whose placed anchor is within R of the point (a character out of a whole-frame capture).
    focus: Option<([f32; 3], f32)>,
    /// --hide N,N,...: draws (by capture draw number) left out, e.g. a large effect volume inside the focus sphere.
    hide: Vec<i64>,
    /// --only-skinned: only draws that carry joint skinning (characters), not the scene around them.
    only_skinned: bool,
    /// --require-hash H: only draws that sample texture H on any sampler.
    require_hash: Option<String>,
}

impl View {
    fn vis(&self, scene: &Scene) -> Vec<Vis> {
        scene
            .draws
            .iter()
            .map(|d| match self.sel {
                _ if d.draw_n.is_some_and(|n| self.hide.contains(&n)) => Vis::Hidden,
                _ if self.only_skinned && d.skin.is_none() => Vis::Hidden,
                _ if self.require_hash.as_ref().is_some_and(|h| !d.hashes.iter().flatten().any(|x| x == h)) => Vis::Hidden,
                _ if self.focus.is_some_and(|(c, r)| {
                    let a = d.anchor(&self.opts);
                    (a[0] - c[0]).powi(2) + (a[1] - c[1]).powi(2) + (a[2] - c[2]).powi(2) > r * r
                }) => Vis::Hidden,
                _ if self.opts.place && d.world.is_none() && d.bbox.is_none() => Vis::Hidden, // screen-space draws (pixel coordinates, no worldMatrix)
                Some(s) if s != d.idx => {
                    if self.isolate {
                        Vis::Hidden
                    } else {
                        Vis::Dim
                    }
                }
                _ => Vis::Normal,
            })
            .collect()
    }

    fn shown_bounds(&self, scene: &Scene) -> ([f32; 3], [f32; 3]) {
        let v = self.vis(scene);
        scene.bounds(&|i| v[i] == Vis::Normal, &self.opts)
    }

    fn textures(&self, world: &World, scene: &Scene) -> Vec<DrawTex> {
        scene
            .draws
            .iter()
            .map(|d| {
                let Some(h) = &d.hashes[self.opts.sampler] else { return DrawTex::NoHash };
                match world.resolve(self.set, h).1 {
                    None => DrawTex::Missing,
                    Some(p) => match world.store.get(p) {
                        Got::Ready(t) => DrawTex::Image(t),
                        Got::Loading | Got::Absent => DrawTex::Loading,
                        Got::Failed(_) => DrawTex::Missing,
                    },
                }
            })
            .collect()
    }

    fn render(&self, world: &World, scene: &Scene, w: usize, h: usize) -> Frame {
        render(scene, &self.cam, w, h, &self.vis(scene), &self.textures(world, scene), &self.opts)
    }

    fn set_name<'a>(&self, world: &'a World) -> &'a str {
        &world.sets[self.set].name
    }
}

fn coverage_text(world: &World, scene: &Scene, si: usize) -> String {
    let c = world.coverage(scene, si);
    format!("{}/{} textures", c.in_set, c.total)
}

fn find_draw(scene: &Scene, args: &Args) -> Result<Option<usize>, String> {
    if let Some(n) = args.opt("--draw") {
        let n: usize = n.parse().map_err(|e| format!("--draw: {e}"))?;
        // The draw number from the node extras first, then the list position.
        let at = scene.draws.iter().position(|d| d.draw_n == Some(n as i64)).or(if n < scene.draws.len() { Some(n) } else { None });
        return at.map(Some).ok_or(format!("--draw {n}: no such draw"));
    }
    if let Some(h) = args.opt("--hash") {
        let h = h.to_ascii_lowercase();
        return scene.draws.iter().position(|d| d.hashes.iter().flatten().any(|x| *x == h)).map(Some).ok_or(format!("--hash {h}: no draw uses it"));
    }
    Ok(None)
}

fn start_view(args: &Args, world: &World, scene: &Scene, pick: Option<String>, aspect: f32) -> Result<View, String> {
    let set = match &pick {
        Some(n) => world.sets.iter().position(|s| &s.name == n).ok_or_else(|| format!("no set named {n} (sets: {})", world.sets.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", ")))?,
        None => 0,
    };
    let num = |k: &str, d: f32| args.opt(k).map(|s| s.parse::<f32>().map_err(|e| format!("{k}: {e}"))).transpose().map(|v| v.unwrap_or(d));
    let yaw = num("--yaw", 0.0)?.to_radians();
    let pitch = num("--pitch", 0.0)?.to_radians();
    let sampler = args.opt("--sampler").map(|s| s.parse::<usize>().map_err(|e| format!("--sampler: {e}"))).transpose()?.unwrap_or(0);
    if sampler > 3 {
        return Err("--sampler must be 0 to 3".into());
    }
    // Defaults follow the shader (bbox, skin, world); --raw shows the stored positions. --place/--bbox/--skin are accepted as no-ops.
    let raw = args.flag("--raw");
    let mut v = View {
        cam: Cam { yaw, pitch, dist: 1.0, target: [0.0; 3] },
        set,
        sel: find_draw(scene, args)?,
        isolate: args.flag("--isolate"),
        only_skinned: args.flag("--only-skinned"),
        require_hash: args.opt("--require-hash").map(|s| s.to_string()),
        hide: args.opt("--hide").map(|h| h.split(',').filter_map(|x| x.trim().parse().ok()).collect()).unwrap_or_default(),
        focus: match args.opt("--focus") {
            Some(f) => {
                let v: Vec<f32> = f.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                if v.len() != 4 {
                    return Err("--focus X,Y,Z,R".into());
                }
                Some(([v[0], v[1], v[2]], v[3]))
            }
            None => None,
        },
        opts: Opts { place: args.flag("--place") || (!raw && !args.flag("--no-place")), bbox: args.flag("--bbox") || (!raw && !args.flag("--no-bbox")), skin: args.flag("--skin") || (!raw && !args.flag("--no-skin")), transpose: args.flag("--transpose"), sampler, alpha_test: args.flag("--alpha-test"), flip_v: !args.flag("--no-flip-v") },
    };
    let (lo, hi) = v.shown_bounds(scene);
    v.cam = Cam::fit(lo, hi, aspect, yaw, pitch);
    Ok(v)
}

// ---------------------------------------------------------------- command

pub fn lrview_cmd(args: &Args) -> Result<(), String> {
    // Decoder check: gaw lrview --decode-dds IN.dds --out OUT.png (full-size mip 0, no model).
    if let Some(f) = args.opt("--decode-dds") {
        let out = args.opt("--out").ok_or("--decode-dds needs --out OUT.png")?;
        let (img, fmt) = decode_dds(&std::fs::read(f).map_err(|e| format!("{f}: {e}"))?)?;
        image::RgbaImage::from_raw(img.w as u32, img.h as u32, img.rgba).ok_or("bad image")?.save(out).map_err(|e| e.to_string())?;
        println!("{f}: {fmt} -> {out}");
        return Ok(());
    }
    let model = args.positionals().into_iter().next().ok_or("lrview needs MODEL.glb")?;
    let scene = Arc::new(load_scene(&model)?);
    let (world, pick) = build_world(args)?;
    let world = Arc::new(world);

    if args.flag("--list") {
        list(&world, &scene, &model);
        return Ok(());
    }
    if let Some(out) = args.opt("--screenshot") {
        let (w, h) = match args.opt("--size") {
            Some(s) => match s.split_once(['x', 'X', ',']) {
                Some((a, b)) => (a.parse().map_err(|_| "--size W[xH]")?, b.parse().map_err(|_| "--size W[xH]")?),
                None => {
                    let n: usize = s.parse().map_err(|_| "--size W[xH]")?;
                    (n, n)
                }
            },
            None => (1024, 1024),
        };
        let mut view = start_view(args, &world, &scene, pick.clone(), w as f32 / h as f32)?;
        let sets: Vec<usize> = if out.contains("{set}") && pick.is_none() { (0..world.sets.len()).collect() } else { vec![view.set] };
        for si in sets {
            view.set = si;
            world.request_set(&scene, si, Some(view.opts.sampler), None);
            world.store.wait();
            let path = out.replace("{set}", &world.sets[si].name);
            let fr = view.render(&world, &scene, w, h);
            let im = image::RgbaImage::from_raw(w as u32, h as u32, fr.rgba).ok_or("bad frame")?;
            if let Some(p) = Path::new(&path).parent().filter(|p| !p.as_os_str().is_empty()) {
                std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
            }
            im.save(&path).map_err(|e| format!("{path}: {e}"))?;
            let c = world.coverage(&scene, si);
            println!("screenshot {path} ({w}x{h}) set {} {}/{} textures ({} stock fallback, {} missing)", world.sets[si].name, c.in_set, c.total, c.stock, c.missing);
            // A texture that failed to decode shows up here instead of silently drawing magenta.
            for d in &scene.draws {
                if let Some(h) = &d.hashes[view.opts.sampler] {
                    if let Some(p) = world.resolve(si, h).1 {
                        if let Got::Failed(e) = world.store.get(p) {
                            eprintln!("warning: {}: {e}", p.display());
                        }
                    }
                }
            }
        }
        return Ok(());
    }

    let init = start_view(args, &world, &scene, pick, 1.6)?;
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1500.0, 900.0]).with_min_inner_size([900.0, 560.0]).with_title("gaw lrview"),
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    let title = model.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    eframe::run_native(
        "gaw lrview",
        options,
        Box::new(move |cc| {
            crate::theme::install(&cc.egui_ctx);
            world.request_set(&scene, init.set, Some(init.opts.sampler), Some(cc.egui_ctx.clone()));
            Ok(Box::new(LrApp { world, scene, view: init, tex: None, frame: None, key: None, title, fit_pending: false, last_buf: [1, 1], ctx_for_loader: cc.egui_ctx.clone() }))
        }),
    )
    .map_err(|e| e.to_string())
}

fn list(world: &World, scene: &Scene, model: &Path) {
    println!("{}: {} draws, {} distinct texture hashes", model.display(), scene.draws.len(), scene.all_hashes().len());
    for d in &scene.draws {
        let hs: Vec<String> = d.hashes.iter().enumerate().filter_map(|(k, h)| h.as_ref().map(|h| format!("s{k}={h}"))).collect();
        println!("  [{:>3}] {:<28} draw {:<5} {:>6} verts {:>6} tris vs_c {:>3}  {}", d.idx, d.name, d.draw_n.map(|n| n.to_string()).unwrap_or_else(|| "-".into()), d.pos.len(), d.tris.len(), d.vs_c, hs.join(" "));
    }
    for (si, s) in world.sets.iter().enumerate() {
        let c = world.coverage(scene, si);
        println!("set {:<24} {}/{} textures ({} stock fallback, {} missing)  {}", s.name, c.in_set, c.total, c.stock, c.missing, s.dir.display());
    }
}

// ---------------------------------------------------------------- window

#[derive(PartialEq)]
struct RKey {
    cam: [u32; 7],
    buf: [usize; 2],
    set: usize,
    sel: Option<usize>,
    isolate: bool,
    opts: Opts,
    version: u64,
}

struct LrApp {
    world: Arc<World>,
    scene: Arc<Scene>,
    view: View,
    tex: Option<egui::TextureHandle>,
    frame: Option<Frame>,
    key: Option<RKey>,
    title: String,
    fit_pending: bool,
    last_buf: [usize; 2],
    ctx_for_loader: egui::Context,
}

impl LrApp {
    fn switch_set(&mut self, si: usize) {
        self.view.set = si;
        self.world.request_set(&self.scene, si, Some(self.view.opts.sampler), Some(self.ctx_for_loader.clone()));
    }

    fn step_draw(&mut self, dir: i64) {
        let n = self.scene.draws.len() as i64;
        let next = match self.view.sel {
            None => {
                if dir > 0 { 0 } else { n - 1 }
            }
            Some(s) => (s as i64 + dir).rem_euclid(n),
        };
        self.select(Some(next as usize));
    }

    fn select(&mut self, s: Option<usize>) {
        self.view.sel = s;
        if self.view.isolate || s.is_none() {
            self.fit_pending = true;
        }
    }

    fn handle_keys(&mut self, ctx: &egui::Context) {
        use egui::Key;
        let n = self.world.sets.len();
        let (tab, shift) = ctx.input(|i| (i.key_pressed(Key::Tab), i.modifiers.shift));
        if tab {
            let next = if shift { (self.view.set + n - 1) % n } else { (self.view.set + 1) % n };
            self.switch_set(next);
        }
        let nums = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9];
        for (i, k) in nums.iter().enumerate() {
            if i < n && ctx.input(|inp| inp.key_pressed(*k) && !inp.modifiers.any()) {
                self.switch_set(i);
            }
        }
        let (prev, next, iso, esc, frame, alpha, flip) = ctx.input(|i| {
            (
                i.key_pressed(Key::OpenBracket) || i.key_pressed(Key::Comma),
                i.key_pressed(Key::CloseBracket) || i.key_pressed(Key::Period),
                i.key_pressed(Key::I),
                i.key_pressed(Key::Escape),
                i.key_pressed(Key::F),
                i.key_pressed(Key::T),
                i.key_pressed(Key::V),
            )
        });
        if prev {
            self.step_draw(-1);
        }
        if next {
            self.step_draw(1);
        }
        if iso && self.view.sel.is_some() {
            self.view.isolate = !self.view.isolate;
            self.fit_pending = true;
        }
        if esc {
            self.view.isolate = false;
            self.select(None);
        }
        if frame {
            self.fit_pending = true;
        }
        if alpha {
            self.view.opts.alpha_test = !self.view.opts.alpha_test;
        }
        if flip {
            self.view.opts.flip_v = !self.view.opts.flip_v;
        }
        let (w, b, x, sk) = ctx.input(|i| (i.key_pressed(Key::W), i.key_pressed(Key::B), i.key_pressed(Key::X), i.key_pressed(Key::S)));
        if w || b || x || sk {
            if sk {
                self.view.opts.skin = !self.view.opts.skin;
            }
            if w {
                self.view.opts.place = !self.view.opts.place;
            }
            if b {
                self.view.opts.bbox = !self.view.opts.bbox;
            }
            if x {
                self.view.opts.transpose = !self.view.opts.transpose;
            }
            self.fit_pending = true;
        }
    }

    fn side_panel(&mut self, ui: &mut egui::Ui) {
        use crate::theme;
        ui.heading("Texture set");
        let mut want = None;
        for (i, s) in self.world.sets.iter().enumerate() {
            let c = self.world.coverage(&self.scene, i);
            let label = format!("{}  {}/{} textures", s.name, c.in_set, c.total);
            if ui.selectable_label(self.view.set == i, label).on_hover_text(format!("{}\n{} stock fallback, {} missing", s.dir.display(), c.stock, c.missing)).clicked() {
                want = Some(i);
            }
        }
        if let Some(i) = want {
            self.switch_set(i);
        }
        let c = self.world.coverage(&self.scene, self.view.set);
        ui.label(egui::RichText::new(format!("{} from this set, {} from stock, {} missing", c.in_set, c.stock, c.missing)).color(theme::WEAK));
        let pend = self.world.store.pending.load(Ordering::SeqCst);
        if pend > 0 {
            ui.label(egui::RichText::new(format!("decoding {pend} texture(s)...")).color(theme::GOLD));
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.label("Sampler");
            for k in 0..4 {
                if ui.selectable_label(self.view.opts.sampler == k, k.to_string()).clicked() {
                    self.view.opts.sampler = k;
                    self.switch_set(self.view.set);
                }
            }
        });
        ui.checkbox(&mut self.view.opts.alpha_test, "Alpha test (T)");
        ui.checkbox(&mut self.view.opts.flip_v, "Flip V (V)");
        let have_world = self.scene.draws.iter().any(|d| d.world.is_some());
        let have_bbox = self.scene.draws.iter().any(|d| d.bbox.is_some());
        let mut moved = false;
        moved |= ui.add_enabled(have_world, egui::Checkbox::new(&mut self.view.opts.place, "Place in world: worldMatrix (W)")).changed();
        moved |= ui.add_enabled(have_bbox, egui::Checkbox::new(&mut self.view.opts.bbox, "Apply bbox scale and offset (B)")).changed();
        moved |= ui.add_enabled(self.scene.draws.iter().any(|d| d.skin.is_some()), egui::Checkbox::new(&mut self.view.opts.skin, "Skin with jointMatrices (S)")).changed();
        moved |= ui.add_enabled(have_world, egui::Checkbox::new(&mut self.view.opts.transpose, "Read c0-c3 as columns (X)")).on_hover_text("Off matches the shader: world = (p, 1) * rows c0..c3. On is the old column reading, kept to compare.").changed();
        if moved {
            self.fit_pending = true;
        }
        if ui.checkbox(&mut self.view.isolate, "Isolate picked draw (I)").changed() {
            self.fit_pending = true;
        }
        if ui.button("Show all (Esc)").clicked() {
            self.view.isolate = false;
            self.select(None);
        }
        ui.separator();
        if let Some(si) = self.view.sel {
            let d = &self.scene.draws[si];
            ui.heading(format!("Draw {} of {}", si + 1, self.scene.draws.len()));
            ui.label(format!("{}  (node {}, draw {})", d.name, d.node, d.draw_n.map(|n| n.to_string()).unwrap_or_else(|| "-".into())));
            ui.label(format!("{} verts, {} triangles, vs_c {}", d.pos.len(), d.tris.len(), d.vs_c));
            for (k, h) in d.hashes.iter().enumerate() {
                let Some(h) = h else { continue };
                let (src, p) = self.world.resolve(self.view.set, h);
                let mut line = format!("sampler {k}: {h}");
                ui.label(egui::RichText::new(&line).monospace());
                line.clear();
                match (src, p) {
                    (Src::Missing, _) | (_, None) => ui.colored_label(theme::RED, "not in this set or stock"),
                    (s, Some(p)) => {
                        let from = if s == Src::Set { self.world.sets[self.view.set].name.clone() } else { "stock (fallback)".into() };
                        match self.world.store.get(p) {
                            Got::Ready(t) => ui.colored_label(if s == Src::Set { theme::GREEN } else { theme::GOLD }, format!("{from}: {}x{} {}", t.levels[0].w, t.levels[0].h, t.fmt)),
                            Got::Failed(e) => ui.colored_label(theme::RED, format!("{from}: {e}")),
                            _ => ui.colored_label(theme::WEAK, format!("{from}: loading")),
                        }
                    }
                };
            }
            if ui.button("Copy hash").clicked() {
                if let Some(h) = &d.hashes[self.view.opts.sampler].clone().or_else(|| d.hashes.iter().flatten().next().cloned()) {
                    ui.ctx().copy_text(h.clone());
                }
            }
        } else {
            ui.label(egui::RichText::new("Click the model, or press [ and ] to step through draws.").color(theme::WEAK));
        }
        ui.separator();
        ui.heading("Draws");
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let mut clicked = None;
            for d in &self.scene.draws {
                let h = d.hashes[self.view.opts.sampler].as_deref();
                let mark = match h {
                    None => "-",
                    Some(h) => match self.world.resolve(self.view.set, h).0 {
                        Src::Set => "set",
                        Src::Stock => "stk",
                        Src::Missing => "!!",
                    },
                };
                let text = format!("{:>3} {:<3} {}  {}", d.idx, mark, h.unwrap_or("(no hash)"), d.name);
                if ui.selectable_label(self.view.sel == Some(d.idx), egui::RichText::new(text).monospace()).clicked() {
                    clicked = Some(d.idx);
                }
            }
            if let Some(i) = clicked {
                self.select(Some(i));
            }
        });
    }

    fn viewport(&mut self, ui: &mut egui::Ui) {
        let rect = ui.available_rect_before_wrap();
        let resp = ui.interact(rect, egui::Id::new("lr-view"), egui::Sense::click_and_drag());
        let ppp = ui.ctx().pixels_per_point();
        let aspect = (rect.width() / rect.height().max(1.0)).max(0.05);
        if self.fit_pending {
            let (lo, hi) = self.view.shown_bounds(&self.scene);
            self.view.cam = Cam::fit(lo, hi, aspect, self.view.cam.yaw, self.view.cam.pitch);
            self.fit_pending = false;
        }
        let cam = &mut self.view.cam;
        if resp.dragged_by(egui::PointerButton::Primary) {
            let d = resp.drag_delta();
            cam.yaw -= d.x * 0.01;
            cam.pitch = (cam.pitch + d.y * 0.01).clamp(-1.5, 1.5);
        }
        if resp.dragged_by(egui::PointerButton::Secondary) || resp.dragged_by(egui::PointerButton::Middle) {
            let d = resp.drag_delta();
            let (_, _, r, u) = cam.basis();
            let per_px = 2.0 * cam.dist * (FOV_Y * 0.5).tan() / rect.height().max(1.0);
            for k in 0..3 {
                cam.target[k] += (-r[k] * d.x + u[k] * d.y) * per_px;
            }
        }
        if resp.hovered() {
            let s = ui.input(|i| i.smooth_scroll_delta.y);
            if s != 0.0 {
                cam.dist = (cam.dist * (1.0 - s * 0.002).clamp(0.5, 2.0)).max(1e-4);
            }
        }
        let (mut bw, mut bh) = ((rect.width() * ppp) as usize, (rect.height() * ppp) as usize);
        let scale = (1_600_000f32 / (bw * bh).max(1) as f32).sqrt().min(1.0);
        bw = ((bw as f32 * scale) as usize).max(32);
        bh = ((bh as f32 * scale) as usize).max(32);
        let c = self.view.cam;
        let key = RKey {
            cam: [c.yaw.to_bits(), c.pitch.to_bits(), c.dist.to_bits(), c.target[0].to_bits(), c.target[1].to_bits(), c.target[2].to_bits(), 0],
            buf: [bw, bh],
            set: self.view.set,
            sel: self.view.sel,
            isolate: self.view.isolate,
            opts: self.view.opts,
            version: self.world.store.version.load(Ordering::SeqCst),
        };
        if self.key.as_ref() != Some(&key) || self.tex.is_none() {
            let fr = self.view.render(&self.world, &self.scene, bw, bh);
            let img = egui::ColorImage::from_rgba_unmultiplied([bw, bh], &fr.rgba);
            match &mut self.tex {
                Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                None => self.tex = Some(ui.ctx().load_texture("lr-view", img, egui::TextureOptions::LINEAR)),
            }
            self.frame = Some(fr);
            self.last_buf = [bw, bh];
            self.key = Some(key);
        }
        let painter = ui.painter_at(rect);
        if let Some(t) = &self.tex {
            painter.image(t.id(), rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
        }
        if resp.clicked() {
            if let (Some(p), Some(fr)) = (resp.interact_pointer_pos(), &self.frame) {
                let x = (((p.x - rect.min.x) / rect.width()) * self.last_buf[0] as f32) as usize;
                let y = (((p.y - rect.min.y) / rect.height()) * self.last_buf[1] as f32) as usize;
                let id = fr.pick.get(y.min(self.last_buf[1] - 1) * self.last_buf[0] + x.min(self.last_buf[0] - 1)).copied().unwrap_or(-1);
                self.select(if id >= 0 { Some(id as usize) } else { None });
            }
        }
        let c = self.world.coverage(&self.scene, self.view.set);
        let mut text = format!("{}   {}/{} textures", self.view.set_name(&self.world), c.in_set, c.total);
        if c.stock + c.missing > 0 {
            text += &format!("   ({} stock fallback, {} missing)", c.stock, c.missing);
        }
        if let Some(s) = self.view.sel {
            let d = &self.scene.draws[s];
            text += &format!("\ndraw {} {}  {}", d.idx, d.name, d.hashes[self.view.opts.sampler].as_deref().unwrap_or("(no hash)"));
        }
        let g = painter.layout(text, egui::FontId::proportional(15.0), crate::theme::TEXT, rect.width() - 24.0);
        let r = egui::Rect::from_min_size(rect.left_top() + egui::vec2(10.0, 10.0), g.size() + egui::vec2(16.0, 10.0));
        painter.rect_filled(r, egui::CornerRadius::same(6), egui::Color32::from_black_alpha(170));
        painter.galley(r.min + egui::vec2(8.0, 5.0), g, crate::theme::TEXT);
    }
}

impl eframe::App for LrApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.handle_keys(ctx);
        let c = self.world.coverage(&self.scene, self.view.set);
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!("gaw lrview - {} - set {} {}/{} textures", self.title, self.view.set_name(&self.world), c.in_set, c.total)));
        egui::SidePanel::right("lr-side").resizable(true).default_width(380.0).show(ctx, |ui| self.side_panel(ui));
        egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| self.viewport(ui));
    }
}
