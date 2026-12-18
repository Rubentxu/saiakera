use crate::planner::{Diagnostic, Measurement, Occlusion};
use crate::scene::{H, Layout, Surface, View, W};
use glam::Vec3;
use serde::Serialize;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

/// Semantic version of the geometric measurer (SAI-047): bump it ONLY
/// when what a measurement means changes — sampling, projection,
/// occlusion or clipping rules, resolution handling. A comment-only or
/// rename-only refactor must not bump it: the geometry fingerprint
/// hashes semantic inputs plus this constant, never source bytes, so an
/// equivalent refactor preserves every cache key. Thresholds and
/// appearance are not measurement semantics and never enter the key.
pub const MEASURER_SEMANTIC_VERSION: u32 = 1;

/// Back-compatible alias of [`MEASURER_SEMANTIC_VERSION`] (the name the
/// cache carried before SAI-047 split the identities). New code should
/// use the measurer name; both constants are the same value.
pub const MEASURE_EVALUATOR_VERSION: u32 = MEASURER_SEMANTIC_VERSION;

const FORMAT_VERSION: u32 = 1;
const MAGIC: &[u8; 8] = b"SAIMEAS1";
const CHECKSUM_LEN: usize = 32;

/// recalculados y entradas rechazadas.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct MeasureStats {
    pub reused_frames: u16,
    pub computed_frames: u16,
    pub rejected_entries: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct CachedMeasure {
    pub measurement: Measurement,
    pub blocked_px: [u32; 2],
    pub blocked_depth: [f32; 2],
}

pub enum Lookup {
    /// Medida reutilizable.
    Hit(CachedMeasure),
    Miss,
    Rejected,
}

/// Geometry fingerprint of one frame (SAI-047): the measure cache key.
///
/// Hashes only semantic geometry — measurer semantic version,
/// resolution, camera eye, subject position and the opaque layout —
/// so a threshold-only change (a new judgment over the same measures),
/// a visual-only change (appearance recolors after measuring) and any
/// source-text edit (comments, renames, refactors) all keep the key.
/// The camera orientation is a fixed function of the eye in
/// `View::build` (look-at target and field of view are measurer
/// semantics covered by the version constant, not extra inputs).
/// Before SAI-047 the key also mixed the `scene.rs` source bytes;
/// entries published under those keys are simply never looked up
/// again (a miss recomputes and republishes), never served stale.
pub fn measure_key(
    measurer_version: u32,
    width: u32,
    height: u32,
    eye: Vec3,
    drone: Vec3,
    layout: Layout,
) -> [u8; 32] {
    let mut h = blake3::Hasher::new();
    h.update(b"saiakera:geometry:v1");
    h.update(&measurer_version.to_le_bytes());
    h.update(&width.to_le_bytes());
    h.update(&height.to_le_bytes());
    for v in [eye, drone, layout.pier_lo, layout.pier_hi] {
        for c in [v.x, v.y, v.z] {
            h.update(&c.to_bits().to_le_bytes());
        }
    }
    h.update(&layout.radius.to_bits().to_le_bytes());
    *h.finalize().as_bytes()
}

/// Geometry fingerprint of an already built view, in the shot's
/// 576×324 raster (see [`measure_key`]).
pub fn key_for_view(view: &View, layout: Layout, measurer_version: u32) -> [u8; 32] {
    measure_key(
        measurer_version,
        W as u32,
        H as u32,
        view.eye,
        view.drone,
        layout,
    )
}

fn diagnostic_code(d: Diagnostic) -> u8 {
    match d {
        Diagnostic::NoSubject => 0,
        Diagnostic::Covered => 1,
        Diagnostic::Clipped => 2,
        Diagnostic::Partial => 3,
        Diagnostic::Clear => 4,
    }
}

fn diagnostic_of(code: u8) -> Option<Diagnostic> {
    Some(match code {
        0 => Diagnostic::NoSubject,
        1 => Diagnostic::Covered,
        2 => Diagnostic::Clipped,
        3 => Diagnostic::Partial,
        4 => Diagnostic::Clear,
        _ => return None,
    })
}

fn occluder_index(by: &str) -> u8 {
    if by == Surface::Pier.id() { 0 } else { 1 }
}

fn occluder_of(index: u8, depth_cm: u32, px: u32) -> Option<Occlusion> {
    let by = match index {
        0 => Surface::Pier.id(),
        1 => Surface::Drone.id(),
        _ => return None,
    };
    Some(Occlusion { by, depth_cm, px })
}

pub(crate) fn encode_entry(
    key: &[u8; 32],
    evaluator_version: u32,
    format_version: u32,
    m: &CachedMeasure,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(128);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&format_version.to_le_bytes());
    out.extend_from_slice(&evaluator_version.to_le_bytes());
    out.extend_from_slice(key);
    let f = &m.measurement;
    out.extend_from_slice(&f.frame.to_le_bytes());
    out.extend_from_slice(&f.isolated_px.to_le_bytes());
    out.extend_from_slice(&f.visible_px.to_le_bytes());
    out.push(u8::from(f.clipped));
    out.push(diagnostic_code(f.diagnostic));
    match f.occlusion {
        Some(o) => {
            out.push(1);
            out.push(occluder_index(o.by));
            out.extend_from_slice(&o.depth_cm.to_le_bytes());
            out.extend_from_slice(&o.px.to_le_bytes());
        }
        None => out.push(0),
    }
    for px in m.blocked_px {
        out.extend_from_slice(&px.to_le_bytes());
    }
    for depth in m.blocked_depth {
        out.extend_from_slice(&depth.to_bits().to_le_bytes());
    }
    let mut h = blake3::Hasher::new();
    h.update(&out);
    out.extend_from_slice(h.finalize().as_bytes());
    out
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        let end = self.pos.checked_add(n)?;
        let slice = self.bytes.get(self.pos..end)?;
        self.pos = end;
        Some(slice)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
}

pub(crate) fn decode_entry(
    bytes: &[u8],
    key: &[u8; 32],
    evaluator_version: u32,
) -> Option<CachedMeasure> {
    let (body, checksum) = bytes.split_at(bytes.len().checked_sub(CHECKSUM_LEN)?);
    let mut h = blake3::Hasher::new();
    h.update(body);
    if h.finalize().as_bytes().as_slice() != checksum {
        return None;
    }
    let mut r = Reader {
        bytes: body,
        pos: 0,
    };
    if r.take(8)? != MAGIC {
        return None;
    }
    if r.u32()? != FORMAT_VERSION || r.u32()? != evaluator_version {
        return None;
    }
    if r.take(32)? != key.as_slice() {
        return None;
    }
    let frame = r.u16()?;
    let isolated_px = r.u32()?;
    let visible_px = r.u32()?;
    if visible_px > isolated_px {
        return None;
    }
    let clipped = r.u8()? != 0;
    let diagnostic = diagnostic_of(r.u8()?)?;
    let occlusion = if r.u8()? != 0 {
        let index = r.u8()?;
        let depth_cm = r.u32()?;
        let px = r.u32()?;
        Some(occluder_of(index, depth_cm, px)?)
    } else {
        None
    };
    let mut blocked_px = [0u32; 2];
    for slot in &mut blocked_px {
        *slot = r.u32()?;
    }
    let mut blocked_depth = [0f32; 2];
    for slot in &mut blocked_depth {
        *slot = f32::from_bits(r.u32()?);
    }
    if r.pos != body.len() {
        return None;
    }
    Some(CachedMeasure {
        measurement: Measurement {
            frame,
            isolated_px,
            visible_px,
            clipped,
            diagnostic,
            occlusion,
        },
        blocked_px,
        blocked_depth,
    })
}

fn hex(key: &[u8; 32]) -> String {
    let mut s = String::with_capacity(64);
    for b in key {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

#[derive(Debug)]
pub struct MeasureCache {
    dir: PathBuf,
    evaluator_version: u32,
    seq: AtomicU64,
}

impl MeasureCache {
    /// Cache keyed by [`MEASURER_SEMANTIC_VERSION`] geometry fingerprints.
    pub fn open(dir: impl Into<PathBuf>) -> Self {
        Self::with_evaluator_version(dir, MEASURER_SEMANTIC_VERSION)
    }

    /// Opens the cache under an explicit measurer semantic version —
    /// the seam tests use to simulate a measurer bump: entries stored
    /// under another version are never hit (the lookup rejects a
    /// version mismatch instead of serving the old measure).
    pub fn with_evaluator_version(dir: impl Into<PathBuf>, evaluator_version: u32) -> Self {
        Self {
            dir: dir.into(),
            evaluator_version,
            seq: AtomicU64::new(0),
        }
    }

    /// Measurer semantic version this cache publishes and accepts
    /// (named `evaluator_version` for back compatibility).
    pub fn evaluator_version(&self) -> u32 {
        self.evaluator_version
    }

    fn entry_path(&self, key: &[u8; 32]) -> PathBuf {
        self.dir.join(format!("{}.bin", hex(key)))
    }

    /// renombrado.
    pub fn lookup(&self, key: &[u8; 32]) -> Lookup {
        match fs::read(self.entry_path(key)) {
            Ok(bytes) => decode_entry(&bytes, key, self.evaluator_version)
                .map_or(Lookup::Rejected, Lookup::Hit),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Lookup::Miss,
            Err(_) => Lookup::Rejected,
        }
    }

    pub fn store(&self, key: &[u8; 32], m: &CachedMeasure) {
        if fs::create_dir_all(&self.dir).is_err() {
            return;
        }
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let tmp = self
            .dir
            .join(format!("{}.tmp-{}-{}", hex(key), std::process::id(), seq));
        let bytes = encode_entry(key, self.evaluator_version, FORMAT_VERSION, m);
        let published = (|| -> std::io::Result<()> {
            let mut f = fs::File::create(&tmp)?;
            f.write_all(&bytes)?;
            f.sync_all()?;
            drop(f);
            fs::rename(&tmp, self.entry_path(key))
        })();
        if published.is_err() {
            let _ = fs::remove_file(&tmp);
        }
    }
}
