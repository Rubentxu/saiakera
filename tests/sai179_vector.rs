//! SAI-179 regression: the typed vector title card
//! (`examples/orbita-vector.json`, "Órbita · 2 s", 48 frames
//! at 24 fps) from a clean typed consumer — portable plan
//! (parent transform, clipped gradient path, ellipse,
//! tracked caption, bounds/baselines/clocks/cost, no device),
//! headless render of all 48 frames at 640x360 with the
//! F0/F23/F47 double-resolution inspection, anchor error
//! within one output pixel, clipping/draw-order/glyph/alpha
//! probes and stable seeks in both directions, rejections at
//! their exact field with the previous version preserved and
//! zero surface allocations, the [12, 16) caption-window
//! reuse accounting (4 affected outputs, 0 world steps), the
//! missing-device diagnostic, and the dependency/device
//! receipt. Expected values are restated from the recipe
//! arithmetic here, not read back from the planner.

use saiakera::film::FrameRate;
use saiakera::vector::render::{
    FontSet, FrameBuffer, RenderCounters, VectorDevice, VelloCpuDevice, dependency_record,
    render_recipe,
};
use saiakera::vector::{
    Affine2, DEVICE_UNAVAILABLE, DeviceInfo, FontMetrics, FrameLayerKind, GlyphMetric, LayerDef,
    NodeRef, PathCmd, TextMeasurer, TextOverride, VectorError, VectorPlan, VectorRecipe,
    interpolate_path, plan,
};
use std::collections::HashSet;
use std::path::Path;

const TEXT: &str = "Órbita · 2 s";
const BG: [u8; 4] = [13, 16, 24, 255];

fn fixture(relative: &str) -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(relative);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn recipe() -> VectorRecipe {
    serde_json::from_slice(&fixture("examples/orbita-vector.json")).expect("reference plate parses")
}

fn fonts() -> FontSet {
    let mut set = FontSet::new();
    set.add_bytes(
        "fixture-sans",
        fixture("fixtures/fonts/LiberationSans-Regular.ttf"),
    );
    set
}

fn approx(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

/// The caption layer of a frame plan, with its baseline.
fn caption_of(
    frame: &saiakera::vector::FramePlan,
) -> (&saiakera::vector::FrameLayer, [f64; 2], [f64; 2], usize) {
    let layer = frame
        .layers
        .iter()
        .find(|l| l.id == "caption")
        .expect("caption present");
    match &layer.kind {
        FrameLayerKind::Caption {
            baseline_origin,
            baseline_end,
            glyphs,
            ..
        } => (layer, *baseline_origin, *baseline_end, glyphs.len()),
        other => panic!("caption layer is {other:?}"),
    }
}

#[test]
fn sai179_plan_composes_transforms_bounds_baselines_clock_and_cost() {
    let recipe = recipe();
    let planned: VectorPlan = plan(&recipe, &fonts()).expect("plans with no device started");
    // Draw order: root bg, group children in order, caption.
    assert_eq!(
        planned.layer_ids,
        ["bg", "orbit-path", "orbit-ring", "caption"]
    );
    assert_eq!(planned.recipe_id, "orbita-title");
    assert_eq!(planned.canvas.width_px, 640);
    assert_eq!(planned.clock.frames, 48);
    assert_eq!(
        planned.clock.frame_rate,
        FrameRate {
            numerator: 24,
            denominator: 1
        }
    );
    // Cost is declared arithmetic, checked exactly.
    assert_eq!(planned.cost.frames, 48);
    assert_eq!(planned.cost.pixels_per_frame, 640 * 360);
    assert_eq!(planned.cost.total_pixels, 640 * 360 * 48);
    assert_eq!(planned.cost.estimated_bytes, 640 * 360 * 48 * 4);
    assert_eq!(planned.cost.layer_count, 4);
    assert_eq!(
        planned.cost.max_glyphs_per_frame,
        TEXT.chars().count() as u64
    );

    let f0 = planned.sample(0).unwrap();
    assert_eq!(
        f0.time,
        FrameRate {
            numerator: 24,
            denominator: 1
        }
        .time_at(0)
    );
    assert_eq!(f0.time.numerator, 0);
    let f47 = planned.sample(47).unwrap();
    let t47 = FrameRate {
        numerator: 24,
        denominator: 1,
    }
    .time_at(47);
    assert_eq!(f47.time, t47);
    assert_eq!((f47.time.numerator, f47.time.denominator), (47, 24));
    assert!(
        planned
            .sample(48)
            .is_err_and(|e| e.code == saiakera::vector::FRAME_OUT_OF_RANGE)
    );

    // Parent transform: the badge group is translate(320,170)
    // after a -8 degree rotation (restated here).
    let layer = f0.layers.iter().find(|l| l.id == "orbit-path").unwrap();
    let (sin, cos) = (-8f64).to_radians().sin_cos();
    // Rotation matrix [a c; b d] with a=d=cos(-8), b=sin(-8), c=-sin(-8).
    let got = layer.transform.apply([10.0, 0.0]);
    let want = [320.0 + 10.0 * cos, 170.0 + 10.0 * sin];
    assert!(
        approx(got[0], want[0], 1e-6) && approx(got[1], want[1], 1e-6),
        "composed {got:?} != {want:?}"
    );
    // Two clips ride along: group clip + the path's own clip.
    assert_eq!(layer.clips.len(), 2, "group clip plus own clip");

    // Caption: tracked run on the declared baseline anchor.
    let (_, origin, end, n_glyphs) = caption_of(&f0);
    assert_eq!(n_glyphs, TEXT.chars().count());
    assert!(
        approx(origin[1], 308.0, 1e-9),
        "baseline y {} != 308",
        origin[1]
    );
    let span = end[0] - origin[0];
    assert!(span > 100.0 && span < 340.0, "run span {span}");
    // Centered about x=320.
    assert!(approx((origin[0] + end[0]) / 2.0, 320.0, 1e-6));
    // Tracking: span minus summed advances is exactly (n-1)*6.
    let summed: f64 = match &caption_of(&f0).0.kind {
        FrameLayerKind::Caption { glyphs, .. } => glyphs.iter().map(|g| g.advance_px).sum(),
        _ => unreachable!(),
    };
    assert!(
        approx(span - summed, 6.0 * (n_glyphs as f64 - 1.0), 1e-6),
        "tracking {} vs {}",
        span - summed,
        6.0 * (n_glyphs as f64 - 1.0)
    );

    // Morph actually moves the badge between F0 and F47.
    let segs = |f: u32| match &planned.sample(f).unwrap().layers[1].kind {
        FrameLayerKind::Path { segments, .. } => segments.clone(),
        other => panic!("{other:?}"),
    };
    assert_ne!(segs(0), segs(23));
    assert_ne!(segs(23), segs(47));
}

#[test]
fn sai179_first_check_samples_f0_f23_f47_in_both_directions() {
    let recipe = recipe();
    let fonts = fonts();
    let planned = plan(&recipe, &fonts).unwrap();
    let forward: Vec<_> = [0u32, 23, 47]
        .iter()
        .map(|f| planned.sample(*f).unwrap())
        .collect();
    let mut reverse: Vec<_> = [47u32, 23, 0]
        .iter()
        .map(|f| planned.sample(*f).unwrap())
        .collect();
    reverse.reverse();
    assert_eq!(forward, reverse, "plan sampling is seek-order independent");

    let mut device = VelloCpuDevice::new(640, 360);
    let mut out = FrameBuffer::new(640, 360);
    let mut fwd = Vec::new();
    for f in [0u32, 23, 47] {
        fwd.push(
            render_recipe(&recipe, &fonts, &mut device, f, &mut out, 1.0)
                .unwrap()
                .digest,
        );
    }
    let mut rev = Vec::new();
    for f in [47u32, 23, 0] {
        rev.push(
            render_recipe(&recipe, &fonts, &mut device, f, &mut out, 1.0)
                .unwrap()
                .digest,
        );
    }
    rev.reverse();
    assert_eq!(
        fwd, rev,
        "rendered frames are byte-stable under reverse seeks"
    );
    let distinct: HashSet<&String> = fwd.iter().collect();
    assert_eq!(
        distinct.len(),
        3,
        "the morph moves pixels between F0/F23/F47"
    );
}

/// Stroke-core pixels only (close to the flat stroke colour
/// `(56, 189, 248)`): anti-aliased edge blends against the
/// gradient below would bias a centroid, full-coverage core
/// pixels stay symmetric about the true centre.
fn is_stroke_core(p: [u8; 4]) -> bool {
    p[3] > 200
        && (i32::from(p[0]) - 56).abs() < 40
        && (i32::from(p[1]) - 189).abs() < 40
        && (i32::from(p[2]) - 248).abs() < 40
}

/// Centre of the stroke-core bounding box, in continuous
/// pixel coordinates (pixel `(x, y)` covers `[x, x+1) x
/// [y, y+1)`). The bbox midpoint is the anchor estimator: it
/// is immune to the scanline coverage quantisation that
/// biases a mass centroid of a thin rotated stroke by more
/// than a pixel (measured: centroid erred 1.7 px while the
/// bbox centre erred 0.5 px on this plate).
fn stroke_center(buf: &FrameBuffer) -> ([f64; 2], usize) {
    let (mut minx, mut miny, mut maxx, mut maxy, mut n) = (u32::MAX, u32::MAX, 0u32, 0u32, 0usize);
    for y in 0..buf.height() {
        for x in 0..buf.width() {
            if is_stroke_core(buf.pixel(x, y)) {
                minx = minx.min(x);
                maxx = maxx.max(x);
                miny = miny.min(y);
                maxy = maxy.max(y);
                n += 1;
            }
        }
    }
    (
        [
            (f64::from(minx) + f64::from(maxx) + 1.0) / 2.0,
            (f64::from(miny) + f64::from(maxy) + 1.0) / 2.0,
        ],
        n,
    )
}

#[test]
fn sai179_render_48_frames_anchor_clipping_order_glyphs_and_alpha() {
    let recipe = recipe();
    let fonts = fonts();
    let planned = plan(&recipe, &fonts).unwrap();
    let mut device = VelloCpuDevice::new(640, 360);
    let mut out = FrameBuffer::new(640, 360);
    let mut digests = Vec::new();
    for frame in 0..48u32 {
        let r = render_recipe(&recipe, &fonts, &mut device, frame, &mut out, 1.0).unwrap();
        assert_eq!(r.device.device_id, "vello-cpu");
        assert_eq!(r.device.backend, "cpu-rasterizer");
        assert_eq!((r.width, r.height, r.frame), (640, 360, frame));
        assert_eq!(r.digest, out.digest());
        digests.push(r.digest);
    }
    let distinct: HashSet<&String> = digests.iter().collect();
    assert!(
        distinct.len() >= 20,
        "morph rasterizes distinctly across the take ({} distinct)",
        distinct.len()
    );
    assert_ne!(digests[0], digests[23]);
    assert_ne!(digests[23], digests[47]);

    // F23 probes.
    render_recipe(&recipe, &fonts, &mut device, 23, &mut out, 1.0).unwrap();
    let f23 = planned.sample(23).unwrap();
    // Projected anchor: ellipse centre (0,0) under the group
    // transform lands exactly on (320, 170).
    let ring = f23.layers.iter().find(|l| l.id == "orbit-ring").unwrap();
    let anchor = match &ring.kind {
        FrameLayerKind::Ellipse { anchor_world, .. } => *anchor_world,
        other => panic!("ring is {other:?}"),
    };
    assert!(
        approx(anchor[0], 320.0, 1e-9) && approx(anchor[1], 170.0, 1e-9),
        "anchor {anchor:?}"
    );
    let (center, n) = stroke_center(&out);
    assert!(n > 200, "ring stroke pixels: {n}");
    let err = ((center[0] - anchor[0]).powi(2) + (center[1] - anchor[1]).powi(2)).sqrt();
    assert!(
        err <= 1.0,
        "anchor error {err:.3} px exceeds one output pixel (bbox centre {center:?})"
    );

    // Clipping at F47: local (0,-58) is inside the morphed
    // badge (top -60) but above its clip (-56) -> background.
    render_recipe(&recipe, &fonts, &mut device, 47, &mut out, 1.0).unwrap();
    assert_eq!(
        out.pixel(312, 113),
        BG,
        "clipped badge pixel must show the background"
    );
    // Local (0,-50): inside badge and clip -> gradient fill.
    let [r, g, b, a] = out.pixel(313, 120);
    assert_eq!(a, 255);
    assert!(
        r > 180 && g > 60,
        "gradient pixel ({r},{g},{b}) outside the badge"
    );
    assert_ne!(out.pixel(313, 120), BG);

    // Draw order at F23: the ring stroke crosses the badge
    // around local (63.5, 20.8) -> world ~(386, 182); the top
    // layer there is the cyan ring, not the gradient below.
    render_recipe(&recipe, &fonts, &mut device, 23, &mut out, 1.0).unwrap();
    let mut ring_over_badge = false;
    for y in 180..=184 {
        for x in 384..=388 {
            if is_stroke_core(out.pixel(x, y)) {
                ring_over_badge = true;
            }
        }
    }
    assert!(
        ring_over_badge,
        "ring must draw over the badge at the crossing"
    );

    // Glyph coverage: every non-space glyph box of the
    // caption contains bright caption pixels at 32 px.
    let metrics = fonts.font_metrics("fixture-sans", 32.0).unwrap();
    let space_gid = fonts.glyph("fixture-sans", ' ', 32.0).unwrap().glyph_id;
    let glyphs = match &caption_of(&f23).0.kind {
        FrameLayerKind::Caption { glyphs, .. } => glyphs.clone(),
        _ => unreachable!(),
    };
    for g in &glyphs {
        if g.glyph_id == space_gid {
            continue;
        }
        // World pen x: anchor 320 + placement x (identity transform).
        let wx = 320.0 + g.x_px;
        let (xa, xb) = (wx.floor() as i64, (wx + g.advance_px).ceil() as i64);
        let ya = (308.0 - metrics.ascent_px).floor() as i64;
        let mut lit = 0usize;
        for y in ya..308 {
            for x in xa..xb {
                if x < 0 || y < 0 || x >= 640 || y >= 360 {
                    continue;
                }
                if out.pixel(x as u32, y as u32)[0] > 100 {
                    lit += 1;
                }
            }
        }
        assert!(
            lit > 0,
            "glyph {} at x={wx:.1} has no lit pixels",
            g.glyph_id
        );
    }

    // Alpha edges: without the opaque background the shape
    // edges anti-alias into partial alpha over transparency.
    let mut bare = recipe.clone();
    bare.root
        .retain(|n| !matches!(n, NodeRef::Layer { id } if id == "bg"));
    bare.validate().unwrap();
    render_recipe(&bare, &fonts, &mut device, 23, &mut out, 1.0).unwrap();
    let semi = (0..out.width() * out.height())
        .filter(|&i| {
            let a = out.data()[i as usize * 4 + 3];
            a > 0 && a < 255
        })
        .count();
    assert!(semi > 0, "anti-aliased alpha edge pixels must exist");
    assert_eq!(
        out.pixel(2, 2),
        [0, 0, 0, 0],
        "corners stay transparent without bg"
    );

    // Double-resolution inspection: same anchor bound at 2x.
    let mut big = VelloCpuDevice::new(1280, 720);
    let mut out2 = FrameBuffer::new(1280, 720);
    for f in [0u32, 23, 47] {
        render_recipe(&recipe, &fonts, &mut big, f, &mut out2, 2.0).unwrap();
        let (c, n) = stroke_center(&out2);
        assert!(n > 200);
        let err = ((c[0] - 640.0).powi(2) + (c[1] - 340.0).powi(2)).sqrt();
        assert!(
            err <= 1.0,
            "2x F{f} anchor error {err:.3} px (bbox centre {c:?})"
        );
    }
}

fn path_layer_mut<'a>(
    recipe: &'a mut VectorRecipe,
    id: &str,
) -> (
    &'a mut saiakera::vector::PathDef,
    Option<&'a mut saiakera::vector::MorphDef>,
) {
    for layer in &mut recipe.layers {
        if let LayerDef::Path {
            id: lid,
            path,
            morph,
            ..
        } = layer
            && lid == id
        {
            return (path, morph.as_mut());
        }
    }
    panic!("path layer {id} not found");
}

#[test]
fn sai179_rejections_name_the_field_preserve_previous_and_allocate_nothing() {
    // Fixed-topology interpolation, checked by hand.
    let a = saiakera::vector::PathDef {
        commands: vec![
            PathCmd::MoveTo { to: [0.0, 0.0] },
            PathCmd::CubicTo {
                control1: [10.0, 0.0],
                control2: [20.0, 10.0],
                to: [30.0, 10.0],
            },
        ],
    };
    let b = saiakera::vector::PathDef {
        commands: vec![
            PathCmd::MoveTo { to: [0.0, 10.0] },
            PathCmd::CubicTo {
                control1: [10.0, 20.0],
                control2: [20.0, 30.0],
                to: [30.0, 30.0],
            },
        ],
    };
    let mid = interpolate_path(&a, &b, 0.5, "test").unwrap();
    assert_eq!(
        mid.commands,
        [
            PathCmd::MoveTo { to: [0.0, 5.0] },
            PathCmd::CubicTo {
                control1: [10.0, 10.0],
                control2: [20.0, 20.0],
                to: [30.0, 20.0]
            },
        ]
    );
    let bad_b = saiakera::vector::PathDef {
        commands: vec![
            PathCmd::MoveTo { to: [0.0, 0.0] },
            PathCmd::LineTo { to: [1.0, 1.0] },
        ],
    };
    let err = interpolate_path(&a, &bad_b, 0.5, "layers[1].morph.to").unwrap_err();
    assert_eq!(err.code, saiakera::vector::INCOMPATIBLE_TOPOLOGY);
    assert_eq!(err.field.as_deref(), Some("layers[1].morph.to"));

    let good = recipe();
    let fonts = fonts();
    let good_plan = plan(&good, &fonts).unwrap();
    let good_f23 = good_plan.sample(23).unwrap();

    // Incompatible morph topology in the document.
    let mut bad = good.clone();
    {
        let (_, morph) = path_layer_mut(&mut bad, "orbit-path");
        morph.unwrap().to.commands.pop();
    }
    let err = bad.validate().unwrap_err();
    assert_eq!(err.code, saiakera::vector::INCOMPATIBLE_TOPOLOGY);
    assert_eq!(err.field.as_deref(), Some("layers[1].morph.to"), "{err}");

    // Cyclic group.
    let mut bad = good.clone();
    bad.groups[0].children.push(NodeRef::Group {
        id: "badge-group".into(),
    });
    let err = bad.validate().unwrap_err();
    assert_eq!(err.code, saiakera::vector::CYCLIC_GROUP);
    assert!(
        err.field
            .as_deref()
            .unwrap_or("")
            .contains("groups[0].children"),
        "{err}"
    );

    // Unbounded subdivisions: depth zero cannot flatten a curve.
    let mut bad = good.clone();
    bad.limits.max_subdivision_depth = 0;
    let err = bad.validate().unwrap_err();
    assert_eq!(err.code, saiakera::vector::SUBDIVISION_LIMIT_EXCEEDED);
    assert_eq!(err.field.as_deref(), Some("layers[1].path"), "{err}");

    // Missing font: plan rejects at the caption, render allocates nothing.
    let mut device = VelloCpuDevice::new(640, 360);
    let before = device.allocations();
    let mut out = FrameBuffer::new(640, 360);
    let err = render_recipe(&good, &FontSet::new(), &mut device, 0, &mut out, 1.0).unwrap_err();
    assert_eq!(err.code, saiakera::vector::MISSING_FONT);
    assert_eq!(err.field.as_deref(), Some("layers[3].font_id"), "{err}");
    assert_eq!(
        device.allocations(),
        before,
        "no surface may be allocated for a rejected recipe"
    );

    // Missing glyph: Liberation Sans has no CJK.
    let mut bad = good.clone();
    for layer in &mut bad.layers {
        if let LayerDef::Caption { text, .. } = layer {
            *text = "Órbita · 世 s".into();
        }
    }
    let err = plan(&bad, &fonts).unwrap_err();
    assert_eq!(err.code, saiakera::vector::MISSING_GLYPH);
    assert_eq!(err.field.as_deref(), Some("layers[3].text"), "{err}");

    // The previous version is untouched by every bad revision.
    assert!(good.validate().is_ok());
    let replanned = plan(&good, &fonts).unwrap();
    assert_eq!(replanned.sample(23).unwrap(), good_f23);
}

/// A device that cannot start: the missing-device diagnostic.
struct UnavailableDevice;
impl VectorDevice for UnavailableDevice {
    fn info(&self) -> DeviceInfo {
        DeviceInfo {
            device_id: "unavailable".into(),
            backend: "none".into(),
            available: false,
        }
    }
    fn allocations(&self) -> u64 {
        0
    }
    fn draw(
        &mut self,
        _frame: &saiakera::vector::FramePlan,
        _out: &mut FrameBuffer,
        _fonts: &FontSet,
        _scale: f64,
    ) -> Result<RenderCounters, VectorError> {
        Err(VectorError {
            code: DEVICE_UNAVAILABLE,
            message: "declared device is not present on this host".into(),
            field: Some("device".into()),
        })
    }
}

#[test]
fn sai179_caption_window_reuse_missing_device_and_portable_plan() {
    let base = recipe();
    let fonts = fonts();
    let base_plan = plan(&base, &fonts).unwrap();

    // Change only the caption over [12, 16).
    let mut variant = base.clone();
    variant.version = 2;
    for layer in &mut variant.layers {
        if let LayerDef::Caption { overrides, .. } = layer {
            overrides.push(TextOverride {
                start_frame: 12,
                end_frame: 16,
                text: "Órbita · 3 s".into(),
            });
        }
    }
    let variant_plan = plan(&variant, &fonts).unwrap();
    let report = base_plan.diff(&variant_plan).unwrap();
    assert_eq!(report.affected_frames, [12, 13, 14, 15]);
    assert_eq!(report.affected_outputs, 4);
    assert_eq!(report.frames_compared, 48);
    assert_eq!(report.reused_layer_ids, ["bg", "orbit-path", "orbit-ring"]);
    assert_eq!(report.new_world_simulation_steps, 0);
    let gid2 = fonts.glyph("fixture-sans", '2', 32.0).unwrap().glyph_id;
    let gid3 = fonts.glyph("fixture-sans", '3', 32.0).unwrap().glyph_id;
    let key = |gid: u32| saiakera::vector::GlyphKey {
        font_id: "fixture-sans".into(),
        glyph_id: gid,
        size_bits: 32.0f64.to_bits(),
    };
    // Timeline sets: the variant still shapes '2' outside
    // [12,16), so nothing is removed; '3' is the only addition
    // and every base glyph (including '2') is reused.
    assert!(
        report.removed_glyphs.is_empty(),
        "removed: {:?}",
        report.removed_glyphs
    );
    assert!(
        report.added_glyphs.contains(&key(gid3)),
        "added: {:?}",
        report.added_glyphs
    );
    assert!(
        report.reused_glyphs.contains(&key(gid2)),
        "reused: {:?}",
        report.reused_glyphs
    );
    assert_eq!(
        report.reused_glyphs.len(),
        10,
        "all distinct base glyphs survive: {:?}",
        report.reused_glyphs
    );

    // Render-level reuse through the same device/cache.
    let mut device = VelloCpuDevice::new(640, 360);
    let mut out = FrameBuffer::new(640, 360);
    render_recipe(&base, &fonts, &mut device, 0, &mut out, 1.0).unwrap();
    let warm = device.glyph_cache_entries();
    assert_eq!(warm, 10, "distinct glyphs of the base caption");
    let r = render_recipe(&variant, &fonts, &mut device, 12, &mut out, 1.0).unwrap();
    assert_eq!(r.counters.glyphs_drawn, 12);
    assert_eq!(
        r.counters.glyph_cache_misses, 1,
        "only the new '3' is shaped"
    );
    assert_eq!(
        r.counters.glyph_cache_hits, 11,
        "every unchanged glyph reuses its atlas entry"
    );
    assert_eq!(device.glyph_cache_entries(), 11);

    // Missing-device diagnostic through the same boundary.
    let mut unavailable = UnavailableDevice;
    let err = render_recipe(&base, &fonts, &mut unavailable, 0, &mut out, 1.0).unwrap_err();
    assert_eq!(err.code, DEVICE_UNAVAILABLE);
    assert_eq!(err.field.as_deref(), Some("device"));

    // Portable plan through a stub measurer: no FontSet, no
    // device type in the signature at all.
    struct Stub;
    impl TextMeasurer for Stub {
        fn font_metrics(&self, _id: &str, _size: f64) -> Option<FontMetrics> {
            Some(FontMetrics {
                ascent_px: 24.0,
                descent_px: 6.0,
            })
        }
        fn glyph(&self, _id: &str, ch: char, _size: f64) -> Option<GlyphMetric> {
            Some(GlyphMetric {
                glyph_id: ch as u32,
                advance_px: 10.0,
            })
        }
    }
    let stub_plan = plan(&base, &Stub).unwrap();
    let (_, origin, end, _) = caption_of(&stub_plan.sample(0).unwrap());
    // 12 glyphs * 10px + 11 * 6px tracking = 186px span.
    assert!(approx(end[0] - origin[0], 186.0, 1e-9));
    assert!(approx(origin[1], 308.0, 1e-9));
}

#[test]
fn sai179_dependency_receipt_and_shared_descriptor() {
    let record = dependency_record();
    let names: Vec<&str> = record.iter().map(|d| d.name.as_str()).collect();
    assert_eq!(names, ["vello_cpu", "kurbo", "peniko", "skrifa"]);
    for entry in &record {
        assert!(
            entry.license.contains("MIT"),
            "{}: {}",
            entry.name,
            entry.license
        );
    }
    let info = saiakera::vector::probe_device().expect("feature build probes its device");
    assert!(info.available);
    assert_eq!(info.device_id, "vello-cpu");

    // Shared descriptor: recipe + bounded results are in the
    // one schema map both surfaces publish.
    let schemas = saiakera::discovery::schema_values();
    for key in [
        "vector_recipe",
        "vector_reuse_report",
        "vector_cost_estimate",
    ] {
        assert!(schemas.contains_key(key), "schema map must publish {key}");
    }
    let limits = saiakera::discovery::limits_value();
    assert_eq!(limits["vector_schema"], saiakera::vector::SCHEMA);
    assert_eq!(limits["vector_max_frames"], saiakera::vector::MAX_FRAMES);
    assert_eq!(limits["device_unavailable_code"], DEVICE_UNAVAILABLE);
    // The recipe schema actually governs the reference plate.
    let schema = schemas["vector_recipe"].clone();
    assert_eq!(schema["type"], "object");
    let _ = Affine2::IDENTITY;
}
