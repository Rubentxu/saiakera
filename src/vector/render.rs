//! Optional headless vector rasterizer (SAI-179, feature
//! `vector-render`): draws one [`FramePlan`] offscreen through
//! the portable planning boundary of [`super`].
//!
//! The task prefers the `bevy_vello` bridge after a build and
//! render check. In the SAI-179 environment that bridge could
//! not be checked: `bevy_vello` (and the GPU `vello` crate) are
//! absent from the local registry cache, the delegation forbade
//! forcing network resolution for uncached build dependencies,
//! and the published `bevy_vello` line targets older Bevy
//! releases than the spike's pinned Bevy 0.19 — an unverified
//! pairing. Per the acceptance clause for a preferred bridge
//! that fails headless, the single justified fallback shipped
//! here is `vello_cpu` 0.2: the CPU sibling of Vello from the
//! same project, drawing kurbo paths with peniko paints
//! (gradients, clips, strokes) exactly as the GPU renderer
//! would, plus `skrifa` for font metrics and glyph outlines.
//! The recipe boundary never requires both APIs — without this
//! feature the planner and its diagnostics still work and
//! [`super::probe_device`] reports the device as unavailable.
//!
//! Determinism is a receipt property, not a hope: contexts are
//! created with the baseline SIMD level (no platform intrinsics)
//! and the f32 pipeline at reference quality, single-threaded,
//! so identical plans rasterize byte-identically on this host
//! in any seek order. The declared device is honest about what
//! it is — a CPU rasterizer surface, not a GPU adapter; a GPU
//! receipt remains NOT_RUN until a bridge resolves locally.

use super::{
    Affine2, DeviceInfo, FontMetrics, FrameLayerKind, FramePlan, GlyphMetric,
    INVALID_VECTOR_RECIPE, Paint, TextMeasurer, VectorError, VectorPlan, VectorRecipe,
};
use kurbo::{Affine, BezPath, Ellipse, Point, Shape, Stroke};
use peniko::{
    Color, ColorStop, ColorStops, Extend, Gradient, LinearGradientPosition, RadialGradientPosition,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use vello_cpu::{
    Level, Pixmap, RasterizerSettings, RenderContext, RenderMode, RenderSettings, Resources,
};

/// Device identifier reported by [`probe`] and receipts.
pub const DEVICE_ID: &str = "vello-cpu";
/// Backend kind reported by [`probe`] and receipts.
pub const BACKEND: &str = "cpu-rasterizer";

/// Probes the declared device without allocating a surface:
/// with this feature compiled in, the CPU rasterizer is always
/// available headless. (The feature-off diagnostic lives in
/// [`super::probe_device`].)
pub fn probe() -> DeviceInfo {
    DeviceInfo {
        device_id: DEVICE_ID.to_string(),
        backend: BACKEND.to_string(),
        available: true,
    }
}

/// One resolved rendering dependency: name, declared version
/// requirement in `Cargo.toml`, and its licence as published
/// in the crate manifest. The lockfile-resolved versions at
/// delivery time are recorded with the task evidence.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DependencyRecord {
    pub name: String,
    pub version_requirement: String,
    pub license: String,
}

/// The actual dependency resolution behind this feature.
pub fn dependency_record() -> Vec<DependencyRecord> {
    [
        ("vello_cpu", "0.2.0", "Apache-2.0 OR MIT"),
        ("kurbo", "0.13", "Apache-2.0 OR MIT"),
        ("peniko", "0.6", "Apache-2.0 OR MIT"),
        ("skrifa", "0.44", "MIT OR Apache-2.0"),
    ]
    .into_iter()
    .map(|(name, version_requirement, license)| DependencyRecord {
        name: name.to_string(),
        version_requirement: version_requirement.to_string(),
        license: license.to_string(),
    })
    .collect()
}

/// One rasterized frame: premultiplied RGBA8, row-major,
/// exactly the bytes the rasterizer produced (no encoder,
/// no colour-management reinterpretation in between).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameBuffer {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl FrameBuffer {
    /// A transparent-black buffer of `width`×`height`.
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            rgba: vec![0; (width as usize) * (height as usize) * 4],
        }
    }
    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    /// Raw premultiplied RGBA8 bytes, row-major.
    pub fn data(&self) -> &[u8] {
        &self.rgba
    }
    /// One premultiplied RGBA pixel at `(x, y)`.
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let i = ((y as usize) * (self.width as usize) + x as usize) * 4;
        [
            self.rgba[i],
            self.rgba[i + 1],
            self.rgba[i + 2],
            self.rgba[i + 3],
        ]
    }
    /// Blake3 hex digest of the raw bytes: seek-stability and
    /// cross-resolution evidence compares digests, not eyes.
    pub fn digest(&self) -> String {
        blake3::hash(&self.rgba).to_hex().to_string()
    }
}

/// Work counters of one device draw: what was actually
/// rasterized and how much of the glyph cache was reused.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct RenderCounters {
    pub layers_drawn: u32,
    pub glyphs_drawn: u32,
    pub glyph_cache_hits: u64,
    pub glyph_cache_misses: u64,
}

/// The device receipt of one rendered frame.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RenderReceipt {
    pub device: DeviceInfo,
    pub frame: u32,
    pub width: u32,
    pub height: u32,
    /// Blake3 hex digest of the premultiplied RGBA bytes.
    pub digest: String,
    #[serde(flatten)]
    pub counters: RenderCounters,
}

/// A headless rendering device: draws one planned frame into
/// a caller-owned buffer at `scale` (1.0 = plan pixels;
/// 2.0 renders the double-resolution inspection). The trait
/// is the seam where a missing device is diagnosed: an
/// implementation that cannot start returns
/// `device_unavailable` at field `device` and the caller
/// learns it from the receipt path, never from a panic.
pub trait VectorDevice {
    /// Declared capability of this device.
    fn info(&self) -> DeviceInfo;
    /// Output surfaces allocated so far (context constructions
    /// plus per-frame pixmaps on the CPU device). Rejection
    /// paths assert this stays put: invalid recipes allocate
    /// nothing.
    fn allocations(&self) -> u64;
    /// Rasterizes `frame` into `out` (whose size must equal
    /// the device surface size) using `fonts` for outlines.
    fn draw(
        &mut self,
        frame: &FramePlan,
        out: &mut FrameBuffer,
        fonts: &FontSet,
        scale: f64,
    ) -> Result<RenderCounters, VectorError>;
}

/// One font face held in memory. Bytes are caller-supplied
/// (a licensed fixture in tests); the set never reads the
/// filesystem itself.
#[derive(Clone)]
pub struct FontFace {
    id: String,
    data: Arc<[u8]>,
}

impl FontFace {
    /// Wraps raw TrueType/OpenType bytes under `id`.
    pub fn from_bytes(id: impl Into<String>, data: Vec<u8>) -> Self {
        Self {
            id: id.into(),
            data: Arc::from(data),
        }
    }
    pub fn id(&self) -> &str {
        &self.id
    }
}

/// The fonts a recipe may name, by id. Implements the
/// portable [`TextMeasurer`] through `skrifa` metrics and
/// supplies glyph outlines to the rasterizer — one font
/// stack behind both halves, so bounds planned without a
/// device and pixels drawn with one agree by construction.
#[derive(Clone, Default)]
pub struct FontSet {
    faces: HashMap<String, FontFace>,
}

impl FontSet {
    pub fn new() -> Self {
        Self::default()
    }
    /// Registers a face; a repeated id replaces the previous.
    pub fn add(&mut self, face: FontFace) {
        self.faces.insert(face.id.clone(), face);
    }
    /// Convenience: registers raw bytes under `id`.
    pub fn add_bytes(&mut self, id: impl Into<String>, data: Vec<u8>) {
        self.add(FontFace::from_bytes(id, data));
    }
    pub fn get(&self, id: &str) -> Option<&FontFace> {
        self.faces.get(id)
    }
    /// Blake3 hex digest of the effective font bytes, by face
    /// id in sorted order (insertion order never matters): any
    /// byte change in any registered face rotates it, so a
    /// caller can bind the exact glyphs a render used.
    pub fn digest(&self) -> String {
        let mut ids: Vec<&String> = self.faces.keys().collect();
        ids.sort();
        let mut hasher = blake3::Hasher::new();
        for id in ids {
            let face = &self.faces[id];
            hasher.update(id.as_bytes());
            hasher.update(&[0]);
            hasher.update(&(face.data.len() as u64).to_le_bytes());
            hasher.update(&face.data);
        }
        hasher.finalize().to_hex().to_string()
    }
    pub fn font_ref(&self, id: &str) -> Option<skrifa::FontRef<'_>> {
        let face = self.faces.get(id)?;
        skrifa::FontRef::new(&face.data).ok()
    }
    /// Glyph outline as a kurbo path in glyph-local pixels
    /// (origin at the pen/baseline, y down) at `size_px`, or
    /// `None` when the font or glyph does not exist. Space
    /// and other outline-less glyphs yield an empty path.
    pub fn glyph_path(&self, font_id: &str, glyph_id: u32, size_px: f64) -> Option<BezPath> {
        use skrifa::outline::{DrawSettings, OutlinePen};
        struct KurboPen {
            path: BezPath,
            scale: f64,
        }
        impl KurboPen {
            fn p(&self, x: f32, y: f32) -> Point {
                // Font space is y-up; plan space is y-down.
                Point::new(f64::from(x) * self.scale, -f64::from(y) * self.scale)
            }
        }
        impl OutlinePen for KurboPen {
            fn move_to(&mut self, x: f32, y: f32) {
                self.path.move_to(self.p(x, y));
            }
            fn line_to(&mut self, x: f32, y: f32) {
                self.path.line_to(self.p(x, y));
            }
            fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
                self.path.quad_to(self.p(cx0, cy0), self.p(x, y));
            }
            fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
                self.path
                    .curve_to(self.p(cx0, cy0), self.p(cx1, cy1), self.p(x, y));
            }
            fn close(&mut self) {
                self.path.close_path();
            }
        }
        use skrifa::MetadataProvider;
        let font = self.font_ref(font_id)?;
        let gid = gid_of(glyph_id);
        let glyph = font.outline_glyphs().get(gid)?;
        // Unhinted draw emits coordinates already scaled to
        // `size_px` (pixels per em), so the pen only flips y.
        let mut pen = KurboPen {
            path: BezPath::new(),
            scale: 1.0,
        };
        glyph
            .draw(
                DrawSettings::unhinted(
                    skrifa::instance::Size::new(size_px as f32),
                    skrifa::instance::LocationRef::default(),
                ),
                &mut pen,
            )
            .ok()?;
        Some(pen.path)
    }
}

fn gid_of(glyph_id: u32) -> skrifa::GlyphId {
    skrifa::GlyphId::new(glyph_id)
}

impl TextMeasurer for FontSet {
    fn font_metrics(&self, font_id: &str, size_px: f64) -> Option<FontMetrics> {
        use skrifa::MetadataProvider;
        use skrifa::instance::Size;
        let font = self.font_ref(font_id)?;
        let m = font.metrics(
            Size::new(size_px as f32),
            skrifa::instance::LocationRef::default(),
        );
        Some(FontMetrics {
            ascent_px: f64::from(m.ascent),
            // skrifa follows OpenType: descent is negative
            // below the baseline; the plan stores it positive.
            descent_px: -f64::from(m.descent),
        })
    }
    fn glyph(&self, font_id: &str, ch: char, size_px: f64) -> Option<GlyphMetric> {
        use skrifa::MetadataProvider;
        use skrifa::instance::Size;
        let font = self.font_ref(font_id)?;
        let gid = font.charmap().map(ch)?;
        // Glyph 0 is always .notdef: a character mapped there
        // has no glyph in this font (the planner reports it
        // as missing instead of drawing the fallback box).
        if gid.to_u32() == 0 {
            return None;
        }
        let advance = font
            .glyph_metrics(
                Size::new(size_px as f32),
                skrifa::instance::LocationRef::default(),
            )
            .advance_width(gid)?;
        Some(GlyphMetric {
            glyph_id: gid.to_u32(),
            advance_px: f64::from(advance),
        })
    }
}

fn rgba(c: [u8; 4]) -> Color {
    Color::from_rgba8(c[0], c[1], c[2], c[3])
}

fn apply_paint(ctx: &mut RenderContext, paint: &Paint) {
    match paint {
        Paint::Solid { color } => ctx.set_paint(rgba(*color)),
        Paint::LinearGradient { from, to, stops } => {
            ctx.set_paint(Gradient {
                kind: LinearGradientPosition {
                    start: Point::new(from[0], from[1]),
                    end: Point::new(to[0], to[1]),
                }
                .into(),
                stops: stops_of(stops),
                extend: Extend::Pad,
                ..Default::default()
            });
        }
        Paint::RadialGradient {
            center,
            radius_px,
            stops,
        } => {
            ctx.set_paint(Gradient {
                kind: RadialGradientPosition {
                    start_center: Point::new(center[0], center[1]),
                    start_radius: 0.0,
                    end_center: Point::new(center[0], center[1]),
                    end_radius: *radius_px as f32,
                }
                .into(),
                stops: stops_of(stops),
                extend: Extend::Pad,
                ..Default::default()
            });
        }
    }
}

fn stops_of(stops: &[super::GradientStop]) -> ColorStops {
    let owned: Vec<ColorStop> = stops
        .iter()
        .map(|s| ColorStop {
            offset: s.offset as f32,
            color: rgba(s.color).into(),
        })
        .collect();
    ColorStops::from(owned.as_slice())
}

fn affine(m: Affine2) -> Affine {
    Affine::new([m.a, m.b, m.c, m.d, m.e, m.f])
}

fn segments_path(segments: &[super::Segment]) -> BezPath {
    let mut path = BezPath::new();
    let mut cur: Option<Point> = None;
    for seg in segments {
        let from = Point::new(seg.from[0], seg.from[1]);
        if cur != Some(from) {
            path.move_to(from);
        }
        path.line_to(Point::new(seg.to[0], seg.to[1]));
        cur = Some(Point::new(seg.to[0], seg.to[1]));
    }
    path
}

/// The shipped headless device: one reusable CPU raster
/// context at a fixed surface size, with the glyph-outline
/// cache the reuse accounting reads. Deterministic by
/// construction (fallback SIMD level, f32 reference pipeline,
/// single thread) — see the module docs.
pub struct VelloCpuDevice {
    width: u32,
    height: u32,
    ctx: RenderContext,
    resources: Resources,
    allocations: u64,
    glyph_cache: HashMap<(String, u32, u64), BezPath>,
}

impl VelloCpuDevice {
    /// Creates the device surface (counts as one allocation).
    pub fn new(width: u32, height: u32) -> Self {
        let settings = RenderSettings {
            level: Level::baseline(),
            num_threads: 0,
        };
        Self {
            width,
            height,
            ctx: RenderContext::new_with(
                width.min(u16::MAX as u32) as u16,
                height.min(u16::MAX as u32) as u16,
                settings,
            ),
            resources: Resources::new(),
            allocations: 1,
            glyph_cache: HashMap::new(),
        }
    }
    /// Distinct glyph outlines currently cached.
    pub fn glyph_cache_entries(&self) -> usize {
        self.glyph_cache.len()
    }
}

impl VectorDevice for VelloCpuDevice {
    fn info(&self) -> DeviceInfo {
        probe()
    }
    fn allocations(&self) -> u64 {
        self.allocations
    }
    fn draw(
        &mut self,
        frame: &FramePlan,
        out: &mut FrameBuffer,
        fonts: &FontSet,
        scale: f64,
    ) -> Result<RenderCounters, VectorError> {
        if out.width() != self.width || out.height() != self.height {
            return Err(VectorError::new(
                INVALID_VECTOR_RECIPE,
                format!(
                    "output surface {}x{} does not match the device surface {}x{}",
                    out.width(),
                    out.height(),
                    self.width,
                    self.height
                ),
                "surface",
            ));
        }
        if !scale.is_finite() || scale <= 0.0 {
            return Err(VectorError::new(
                INVALID_VECTOR_RECIPE,
                format!("render scale {scale} is not positive"),
                "surface.scale",
            ));
        }
        let root_scale = Affine::scale(scale);
        let raster_settings = RasterizerSettings {
            render_mode: RenderMode::OptimizeQuality,
            ..Default::default()
        };
        self.ctx.reset();
        let mut counters = RenderCounters::default();
        for layer in &frame.layers {
            counters.layers_drawn += 1;
            let world = root_scale * affine(layer.transform);
            self.ctx.set_transform(world);
            self.ctx.reset_paint_transform();
            for clip in &layer.clips {
                self.ctx.push_clip_path(&segments_path(clip));
            }
            match &layer.kind {
                FrameLayerKind::Path {
                    segments,
                    fill,
                    stroke,
                } => {
                    let path = segments_path(segments);
                    if let Some(fill) = fill {
                        apply_paint(&mut self.ctx, fill);
                        self.ctx.fill_path(&path);
                    }
                    if let Some(stroke) = stroke {
                        self.ctx.set_stroke(Stroke::new(stroke.width_px));
                        self.ctx.set_paint(rgba(stroke.color));
                        self.ctx.stroke_path(&path);
                    }
                }
                FrameLayerKind::Ellipse {
                    center,
                    radii,
                    rotation_deg,
                    fill,
                    stroke,
                    ..
                } => {
                    let ellipse = Ellipse::new(
                        Point::new(center[0], center[1]),
                        kurbo::Vec2::new(radii[0], radii[1]),
                        rotation_deg.to_radians(),
                    );
                    let path = ellipse.to_path(0.05);
                    if let Some(fill) = fill {
                        apply_paint(&mut self.ctx, fill);
                        self.ctx.fill_path(&path);
                    }
                    if let Some(stroke) = stroke {
                        self.ctx.set_stroke(Stroke::new(stroke.width_px));
                        self.ctx.set_paint(rgba(stroke.color));
                        self.ctx.stroke_path(&path);
                    }
                }
                FrameLayerKind::Caption {
                    anchor_local,
                    glyphs,
                    fill,
                    font_id,
                    size_px,
                    ..
                } => {
                    apply_paint(&mut self.ctx, fill);
                    for glyph in glyphs {
                        counters.glyphs_drawn += 1;
                        let key = (font_id.clone(), glyph.glyph_id, size_px.to_bits());
                        let outline = match self.glyph_cache.get(&key) {
                            Some(path) => {
                                counters.glyph_cache_hits += 1;
                                path.clone()
                            }
                            None => {
                                counters.glyph_cache_misses += 1;
                                let path = fonts
                                    .glyph_path(font_id, glyph.glyph_id, *size_px)
                                    .unwrap_or_default();
                                self.glyph_cache.insert(key, path.clone());
                                path
                            }
                        };
                        let local =
                            Affine::translate((anchor_local[0] + glyph.x_px, anchor_local[1]));
                        self.ctx.set_transform(world * local);
                        if !outline.is_empty() {
                            self.ctx.fill_path(&outline);
                        }
                        self.ctx.set_transform(world);
                    }
                }
            }
            for _ in 0..layer.clips.len() {
                self.ctx.pop_clip_path();
            }
        }
        self.ctx.flush();
        let mut pixmap = Pixmap::new(
            self.width.min(u32::from(u16::MAX)) as u16,
            self.height.min(u32::from(u16::MAX)) as u16,
        );
        self.allocations += 1;
        self.ctx
            .render_with(&mut pixmap, &mut self.resources, raster_settings);
        for (dst, px) in out
            .rgba
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(pixmap.data().iter())
        {
            dst[0] = px.r;
            dst[1] = px.g;
            dst[2] = px.b;
            dst[3] = px.a;
        }
        Ok(counters)
    }
}

/// Renders one frame of an existing plan and returns its
/// receipt. Planning errors (missing font, subdivision
/// overflow) have already been raised by
/// [`plan`](super::plan) before this point — the device is
/// touched only for a valid frame.
pub fn render_plan(
    plan: &VectorPlan,
    device: &mut dyn VectorDevice,
    fonts: &FontSet,
    frame: u32,
    out: &mut FrameBuffer,
    scale: f64,
) -> Result<RenderReceipt, VectorError> {
    let sampled = plan.sample(frame)?;
    let counters = device.draw(&sampled, out, fonts, scale)?;
    Ok(receipt(device, frame, out, counters))
}

/// Plans `recipe` through `fonts` and renders one frame —
/// the typed-consumer entry point. The plan is built (and can
/// fail: missing font, incompatible topology, subdivision
/// overflow, cyclic group) before the device is touched, so a
/// rejected recipe allocates no output surface; the device's
/// `allocations` counter proves it.
pub fn render_recipe(
    recipe: &VectorRecipe,
    fonts: &FontSet,
    device: &mut dyn VectorDevice,
    frame: u32,
    out: &mut FrameBuffer,
    scale: f64,
) -> Result<RenderReceipt, VectorError> {
    let plan = super::plan(recipe, fonts)?;
    render_plan(&plan, device, fonts, frame, out, scale)
}

fn receipt(
    device: &dyn VectorDevice,
    frame: u32,
    out: &FrameBuffer,
    counters: RenderCounters,
) -> RenderReceipt {
    RenderReceipt {
        device: device.info(),
        frame,
        width: out.width(),
        height: out.height(),
        digest: out.digest(),
        counters,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vector_probe_declares_cpu_device() {
        let info = probe();
        assert_eq!(info.device_id, DEVICE_ID);
        assert_eq!(info.backend, BACKEND);
        assert!(info.available);
        assert_eq!(super::super::probe_device().unwrap(), info);
    }

    #[test]
    fn vector_dependency_record_names_resolution_and_licences() {
        let record = dependency_record();
        let names: Vec<&str> = record.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["vello_cpu", "kurbo", "peniko", "skrifa"]);
        for entry in &record {
            assert!(!entry.version_requirement.is_empty());
            assert!(
                entry.license.contains("MIT") && entry.license.contains("Apache-2.0"),
                "{}: {}",
                entry.name,
                entry.license
            );
        }
    }

    #[test]
    fn vector_framebuffer_digest_is_content_addressed() {
        let mut a = FrameBuffer::new(4, 2);
        let b = FrameBuffer::new(4, 2);
        assert_eq!(a.digest(), b.digest());
        a.rgba[0] = 255;
        assert_ne!(a.digest(), b.digest());
        assert_eq!(a.pixel(0, 0), [255, 0, 0, 0]);
    }

    #[test]
    fn vector_device_rejects_mismatched_surface_without_allocating() {
        let mut device = VelloCpuDevice::new(8, 8);
        let before = device.allocations();
        let fonts = FontSet::new();
        let mut out = FrameBuffer::new(16, 16);
        let err = device
            .draw(
                &FramePlan {
                    frame: 0,
                    time: crate::film::FrameRate {
                        numerator: 24,
                        denominator: 1,
                    }
                    .time_at(0),
                    layers: vec![],
                },
                &mut out,
                &fonts,
                1.0,
            )
            .unwrap_err();
        assert_eq!(err.code, INVALID_VECTOR_RECIPE);
        assert_eq!(err.field.as_deref(), Some("surface"));
        assert_eq!(device.allocations(), before);
    }
}
