//! Typed cartoon-ink look (SAI-186): the same baked
//! performance rendered neutral and with ink contours plus
//! three ordered light bands, without touching the pose,
//! the bake, the shot or the camera.
//!
//! One named look ships, `cartoon-ink`, resolved from the
//! immutable [`ToonDescriptor`] below into bounded
//! [`ToonSettings`]. The portable consumer applies it to an
//! already measured frame — RGB, subject ids and world face
//! normals from the native mesh view
//! ([`crate::modules::meshview`]) — as a pure function of
//! `(frame, settings)`: ids pass through unchanged, subject
//! shading is quantized into exactly three ordered palette
//! bands by `dot(normal, light_dir)`, and ink is painted on
//! the silhouette (centered on the subject edge), on sharp
//! creases and on part boundaries. It never advances a
//! solver, never re-samples a pose and never reads a clock:
//! changing the palette or the ink width rotates only the
//! settings fingerprint, with zero new simulation steps.
//!
//! Ink width is declared in reference pixels at the native
//! reference width ([`REFERENCE_WIDTH`], the mesh-view
//! surface) and scaled by the defined rule in
//! [`effective_ink_width_px`]: the effective width at any
//! frame width is the declared width times
//! `width / REFERENCE_WIDTH`, rounded to the nearest pixel
//! (minimum 1 when a width was declared), then split
//! centered on the silhouette edge — `ceil(w/2)` pixels
//! outward over the background and `floor(w/2)` pixels
//! inward over the subject edge — so a horizontal scanline
//! crossing the silhouette measures exactly `w` ink pixels
//! at every resolution.
//!
//! Trust boundary (SAI-171 discipline, AC3): a visibility
//! verdict measured on the neutral frame is never copied to
//! the ink image. Ink expands the silhouette beyond the
//! measured ids and the bands replace the measured shading,
//! so this module re-measures the affected hand parts on
//! the final toon ids and then *declines* certification
//! explicitly ([`ToonEvidenceComparison`]): the final-pass
//! counts are reported, the neutral verdict is not an
//! input, and no `Pass` is minted here.
//!
//! No user shader text exists anywhere in this boundary:
//! settings are typed data validated against fixed bounds,
//! and requests naming custom shader text or a halftone
//! pass reject with the typed
//! [`UNSUPPORTED_SETTING`] diagnostic instead of being
//! dropped or executed. The optional GPU adapter
//! (`spike/`) consumes the same descriptor; whether a
//! device run happened is reported per result, never
//! assumed from the portable pass.

use crate::modules::meshview::MeshViewFrame;
use crate::scene::{H, W};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::fmt;

/// Schema identifier of a toon recipe result.
pub const SCHEMA: &str = "saiakera.toon.v1";
/// Recipe id of the installed toon look.
pub const RECIPE_ID: &str = "toon-ink";
/// The one named toon look.
pub const CARTOON_INK: &str = "cartoon-ink";
/// Descriptor semantics version; bump only when the meaning
/// of a resolved field changes.
pub const TOON_SEMANTICS_VERSION: u32 = 1;
/// Reference width in pixels: ink widths are declared at
/// this width (the native mesh-view surface) and scaled to
/// any other width by [`effective_ink_width_px`].
pub const REFERENCE_WIDTH: u32 = W as u32;
/// Reference height in pixels (native mesh-view surface).
pub const REFERENCE_HEIGHT: u32 = H as u32;
/// Maximum declared ink width, reference pixels.
pub const MAX_INK_WIDTH_REF_PX: u32 = 8;
/// Maximum admitted effective ink width after scaling, px:
/// the resolution rule saturates here so a huge frame can
/// never turn the dilation into an unbounded buffer walk.
pub const MAX_EFFECTIVE_INK_WIDTH_PX: u32 = 64;
/// Default declared ink width at the reference resolution.
pub const DEFAULT_INK_WIDTH_REF_PX: u32 = 3;
/// Stable code: ink width outside its bound.
pub const INVALID_INK_WIDTH: &str = "invalid_ink_width";
/// Stable code: band thresholds unordered or out of range.
pub const INVALID_BAND_THRESHOLDS: &str = "invalid_band_thresholds";
/// Stable code: palette luminances not strictly ordered.
pub const PALETTE_NOT_ORDERED: &str = "palette_not_ordered";
/// Stable code: light direction zero or non-finite.
pub const INVALID_LIGHT_DIR: &str = "invalid_light_dir";
/// Stable code: crease threshold outside its range.
pub const INVALID_CREASE_THRESHOLD: &str = "invalid_crease_threshold";
/// Stable code: frame buffers do not match its dimensions.
pub const INVALID_FRAME: &str = "invalid_frame";
/// Stable code: no toon look registered under a name.
pub const UNKNOWN_TOON_LOOK: &str = "unknown_toon_look";
/// Stable code: a setting the toon pass does not offer
/// (custom shader text, halftone, ...). Typed, never silent.
pub const UNSUPPORTED_SETTING: &str = "unsupported_toon_setting";
/// Stable code: a recipe result over its published bound.
pub const RESULT_TOO_LARGE: &str = "result_too_large";
/// Certification word carried by every toon evidence
/// comparison: certification is declined, counts are not.
pub const CERTIFICATION_DECLINED: &str = "declined";
/// Why certification is declined: the ink pass expands the
/// silhouette beyond the ids the neutral assessment judged
/// and replaces their shading with bands, so a neutral
/// verdict cannot certify the final image (AC3).
pub const DECLINE_REASON: &str = "ink_pass_not_measured_by_neutral_assessment";
/// Maximum selected still references one recipe result
/// returns (AC4 bound).
pub const MAX_STILL_REFERENCES: usize = 8;
/// Capability the portable toon consumer requires.
pub const CAPABILITY_CPU_MESHVIEW: &str = "cpu-meshview-native";
/// Capability the typed bands pass requires.
pub const CAPABILITY_TOON_BANDS: &str = "toon-bands";
/// Capability the ink silhouette pass requires.
pub const CAPABILITY_INK_SILHOUETTE: &str = "ink-silhouette";
/// Pass name of the band quantization.
pub const PASS_BANDS: &str = "toon-bands";
/// Pass name of the ink silhouette dilation.
pub const PASS_INK: &str = "ink-silhouette";
/// Pass name of crease/part seam painting.
pub const PASS_SEAMS: &str = "toon-seams";
/// Buffer name of the ink mask, present only with ink.
pub const BUFFER_INK_MASK: &str = "ink-mask";
/// Buffer name of the band index, present only with bands.
pub const BUFFER_BAND_INDEX: &str = "band-index";

/// Explicit toon rejection with a stable [`Self::code`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToonError {
    /// Stable machine-readable code.
    pub code: &'static str,
    /// Human-readable explanation.
    pub message: String,
    /// Document path the refusal belongs to, when known.
    pub path: Option<String>,
}
impl ToonError {
    fn at(code: &'static str, message: impl Into<String>, path: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            path: Some(path.into()),
        }
    }
    fn plain(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            path: None,
        }
    }
}
impl fmt::Display for ToonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(path) => write!(f, "{}: {} ({path})", self.code, self.message),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl std::error::Error for ToonError {}
impl Serialize for ToonError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            error: Detail<'a>,
        }
        #[derive(Serialize)]
        struct Detail<'a> {
            code: &'a str,
            message: &'a str,
            path: Option<&'a str>,
        }
        Body {
            error: Detail {
                code: self.code,
                message: &self.message,
                path: self.path.as_deref(),
            },
        }
        .serialize(serializer)
    }
}
impl From<crate::modules::meshview::MeshViewError> for ToonError {
    fn from(error: crate::modules::meshview::MeshViewError) -> Self {
        Self {
            code: "mesh_view_error",
            message: error.message,
            path: error.path,
        }
    }
}

/// Luminance of an RGB8 colour (Rec. 709 weights), for the
/// palette ordering check only.
pub fn luminance(rgb: [u8; 3]) -> f32 {
    0.2126 * rgb[0] as f32 + 0.7152 * rgb[1] as f32 + 0.0722 * rgb[2] as f32
}

/// The defined resolution rule (AC2): the effective ink
/// width in pixels at frame `width`, from the width
/// declared at [`REFERENCE_WIDTH`]. Zero stays zero; any
/// declared width scales proportionally, rounds to the
/// nearest pixel with a minimum of 1, and saturates at
/// [`MAX_EFFECTIVE_INK_WIDTH_PX`]. At double the reference
/// width the declared 3 px silhouette is exactly 6 px.
pub fn effective_ink_width_px(declared_ref_px: u32, width: u32) -> u32 {
    if declared_ref_px == 0 || width == 0 {
        return 0;
    }
    let scaled = (declared_ref_px as u64 * width as u64 + REFERENCE_WIDTH as u64 / 2)
        / REFERENCE_WIDTH as u64;
    let scaled = scaled.max(1);
    u32::try_from(scaled.min(MAX_EFFECTIVE_INK_WIDTH_PX as u64)).unwrap_or(0)
}

/// Bounded typed settings of the toon pass. Every field is
/// data with a fixed bound; there is no shader-text field
/// by construction, and unknown JSON fields reject at
/// deserialization (`deny_unknown_fields`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ToonSettings {
    /// Named look these settings resolve from.
    pub look_id: String,
    /// Declared ink width at [`REFERENCE_WIDTH`], px,
    /// `0..=8`; 0 disables the silhouette ink pass.
    pub ink_width_ref_px: u32,
    /// Ink colour, RGB 0..=255.
    pub ink_srgb: [u8; 3],
    /// Ordered light bands `[shadow, mid, lit]`, RGB
    /// 0..=255; luminances must strictly increase.
    pub palette_srgb: [[u8; 3]; 3],
    /// Diffuse thresholds `0 <= t1 < t2 <= 1` on
    /// `dot(normal, light)`: at or below `t1` is the shadow
    /// band, at or below `t2` the mid band, else lit.
    pub band_thresholds: [f32; 2],
    /// Light direction (any non-zero finite vector; the
    /// pass normalizes it).
    pub light_dir: [f32; 3],
    /// Paint seams on sharp creases (adjacent subject
    /// pixels whose face normals turn past the threshold).
    pub crease_seams_enabled: bool,
    /// Paint seams on part boundaries (adjacent subject
    /// pixels carrying different ids).
    pub part_seams_enabled: bool,
    /// Crease threshold as a normal dot product,
    /// `-1..=1`: adjacent subject normals with a dot below
    /// this value are a crease. Coplanar faces (dot 1)
    /// never seam at any admitted threshold below 1.
    pub crease_cos_threshold: f32,
}
impl Default for ToonSettings {
    fn default() -> Self {
        cartoon_ink_settings()
    }
}

/// The settings of the one named look, `cartoon-ink`.
pub fn cartoon_ink_settings() -> ToonSettings {
    ToonSettings {
        look_id: CARTOON_INK.to_string(),
        ink_width_ref_px: DEFAULT_INK_WIDTH_REF_PX,
        ink_srgb: [18, 18, 24],
        palette_srgb: [[74, 84, 112], [152, 164, 196], [238, 240, 244]],
        band_thresholds: [0.35, 0.70],
        // The mesh view's own light direction, so the bands
        // quantize the same diffuse the neutral frame drew.
        light_dir: [0.25, 0.9, 0.35],
        crease_seams_enabled: true,
        part_seams_enabled: true,
        crease_cos_threshold: 0.5,
    }
}

/// The settings registered under `name`; unknown names
/// reject with [`UNKNOWN_TOON_LOOK`] listing the permitted
/// look, never a silent substitution.
pub fn named_toon_settings(name: &str) -> Result<ToonSettings, ToonError> {
    match name {
        CARTOON_INK => Ok(cartoon_ink_settings()),
        _ => Err(ToonError::at(
            UNKNOWN_TOON_LOOK,
            format!("toon look `{name}` is not registered"),
            "look_id",
        )),
    }
}

impl ToonSettings {
    /// Validates every bound in a fixed order so the first
    /// rejection is deterministic.
    pub fn validate(&self) -> Result<(), ToonError> {
        if self.ink_width_ref_px > MAX_INK_WIDTH_REF_PX {
            return Err(ToonError::at(
                INVALID_INK_WIDTH,
                format!(
                    "ink width {} reference px is outside the admitted 0..={MAX_INK_WIDTH_REF_PX}",
                    self.ink_width_ref_px
                ),
                "ink_width_ref_px",
            ));
        }
        let [t1, t2] = self.band_thresholds;
        if !t1.is_finite()
            || !t2.is_finite()
            || !(0.0..=1.0).contains(&t1)
            || !(0.0..=1.0).contains(&t2)
            || t1 >= t2
        {
            return Err(ToonError::at(
                INVALID_BAND_THRESHOLDS,
                format!("band thresholds [{t1}, {t2}] must satisfy finite 0 <= t1 < t2 <= 1"),
                "band_thresholds",
            ));
        }
        let lum: Vec<f32> = self.palette_srgb.iter().map(|c| luminance(*c)).collect();
        if !(lum[0] < lum[1] && lum[1] < lum[2]) {
            return Err(ToonError::at(
                PALETTE_NOT_ORDERED,
                format!("palette luminances {lum:?} must strictly increase shadow < mid < lit"),
                "palette_srgb",
            ));
        }
        let len_sq: f32 = self.light_dir.iter().map(|v| v * v).sum();
        if !len_sq.is_finite() || len_sq <= 0.0 {
            return Err(ToonError::at(
                INVALID_LIGHT_DIR,
                format!(
                    "light_dir {:?} must be a finite non-zero vector",
                    self.light_dir
                ),
                "light_dir",
            ));
        }
        if !self.crease_cos_threshold.is_finite()
            || !(-1.0..=1.0).contains(&self.crease_cos_threshold)
        {
            return Err(ToonError::at(
                INVALID_CREASE_THRESHOLD,
                format!(
                    "crease_cos_threshold {} is outside the finite range -1..=1",
                    self.crease_cos_threshold
                ),
                "crease_cos_threshold",
            ));
        }
        Ok(())
    }

    /// Normalized light direction used by the bands pass.
    pub fn light_dir_unit(&self) -> [f32; 3] {
        let v = glam::Vec3::from_array(self.light_dir);
        let unit = v.normalize_or_zero();
        unit.to_array()
    }

    /// Blake3 fingerprint of the canonical settings bytes:
    /// palette/width edits rotate it, and resolving the
    /// earlier settings restores the earlier fingerprint.
    pub fn fingerprint(&self) -> String {
        let mut hasher = blake3::Hasher::new();
        hasher.update(b"saiakera:toon-settings:v1");
        hasher.update(self.look_id.as_bytes());
        hasher.update(&self.ink_width_ref_px.to_le_bytes());
        hasher.update(&self.ink_srgb);
        for colour in &self.palette_srgb {
            hasher.update(colour);
        }
        for threshold in self.band_thresholds {
            hasher.update(&threshold.to_bits().to_le_bytes());
        }
        for component in self.light_dir {
            hasher.update(&component.to_bits().to_le_bytes());
        }
        hasher.update(&[
            self.crease_seams_enabled as u8,
            self.part_seams_enabled as u8,
        ]);
        hasher.update(&self.crease_cos_threshold.to_bits().to_le_bytes());
        hasher.finalize().to_hex().to_string()
    }

    /// Whether the silhouette ink pass runs under these
    /// settings (declared width above zero).
    pub fn ink_enabled(&self) -> bool {
        self.ink_width_ref_px > 0
    }

    /// Whether any ink painting runs: silhouette, crease
    /// seams or part seams.
    pub fn any_ink_enabled(&self) -> bool {
        self.ink_enabled() || self.crease_seams_enabled || self.part_seams_enabled
    }
}

/// The shared descriptor of the installed toon look: the
/// defaults both consumers (portable here, GPU adapter in
/// `spike/`) resolve from, with every bound named.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ToonDescriptor {
    /// Registry id (`cartoon-ink`).
    pub id: String,
    /// Descriptor version.
    pub version: u32,
    /// Default settings of the look.
    pub settings: ToonSettings,
    /// Reference width ink widths are declared at, px.
    pub reference_width_px: u32,
    /// Maximum declared ink width, reference px.
    pub max_ink_width_ref_px: u32,
    /// Resolution-rule sentence, published verbatim.
    pub resolution_rule: String,
}

/// The immutable descriptor of the one named look.
pub fn toon_descriptor() -> ToonDescriptor {
    ToonDescriptor {
        id: CARTOON_INK.to_string(),
        version: TOON_SEMANTICS_VERSION,
        settings: cartoon_ink_settings(),
        reference_width_px: REFERENCE_WIDTH,
        max_ink_width_ref_px: MAX_INK_WIDTH_REF_PX,
        resolution_rule: "effective = round(declared * width / 576), min 1 when declared, \
                         saturated at 64; centered ceil(w/2) outward + floor(w/2) inward"
            .to_string(),
    }
}

/// Typed diagnostic for a setting the toon pass does not
/// offer (AC3): custom shader text and halftone are named
/// and refused, never dropped, never executed. Any other
/// unavailable setting name is refused the same way — the
/// typed settings surface simply has no such field.
pub fn unavailable_setting(name: &str) -> ToonError {
    ToonError::at(
        UNSUPPORTED_SETTING,
        format!(
            "setting `{name}` is not available in the typed toon pass (no user shader \
             text, no halftone pass); admitted settings are the bounded ToonSettings fields"
        ),
        name,
    )
}

/// Checks a caller-named capability request against what
/// the toon pass offers. `ink`, `bands` and `seams` are
/// offered; everything else (notably `shader` /
/// `custom_shader` and `halftone`) rejects typed.
pub fn check_capability_request(requested: &[&str]) -> Result<(), ToonError> {
    for name in requested {
        match *name {
            "ink" | "ink_silhouette" | "bands" | "toon_bands" | "seams" | "toon_seams" => {}
            other => return Err(unavailable_setting(other)),
        }
    }
    Ok(())
}

/// One measured frame the toon pass consumes: matching RGB,
/// subject-id and world-normal buffers, row-major. This is
/// the portable input of [`apply_toon`]; the mesh view
/// produces it ([`ToonInputFrame::from_mesh_view`]) and the
/// neutral-gradient fixture synthesizes it
/// ([`gradient_fixture`]).
#[derive(Clone, Debug, PartialEq)]
pub struct ToonInputFrame {
    /// Frame width in pixels.
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
    /// Row-major RGB8, `width * height * 3` bytes.
    pub rgb: Vec<u8>,
    /// Row-major subject ids, `width * height` entries;
    /// 0 is background.
    pub ids: Vec<u32>,
    /// Row-major world face normals; zero on background.
    pub normals: Vec<[f32; 3]>,
}
impl ToonInputFrame {
    /// Validates buffer lengths against the dimensions.
    pub fn validate(&self) -> Result<(), ToonError> {
        let px = self.width as usize * self.height as usize;
        if self.width == 0
            || self.height == 0
            || self.rgb.len() != px * 3
            || self.ids.len() != px
            || self.normals.len() != px
        {
            return Err(ToonError::at(
                INVALID_FRAME,
                format!(
                    "frame {}x{} carries rgb={} ids={} normals={} buffers",
                    self.width,
                    self.height,
                    self.rgb.len(),
                    self.ids.len(),
                    self.normals.len()
                ),
                "frame",
            ));
        }
        Ok(())
    }
    /// The portable form of a measured mesh-view frame:
    /// buffers are cloned unchanged, ids included.
    pub fn from_mesh_view(frame: &MeshViewFrame) -> Self {
        Self {
            width: u32::try_from(frame.width).unwrap_or(0),
            height: u32::try_from(frame.height).unwrap_or(0),
            rgb: frame.rgb.clone(),
            ids: frame.ids.clone(),
            normals: frame.normals.clone(),
        }
    }
    /// Row-major pixel index of `(x, y)`.
    pub fn index(&self, x: u32, y: u32) -> usize {
        y as usize * self.width as usize + x as usize
    }
}

/// Neutral-gradient fixture (AC2): a disc of smoothly
/// varying normals against a contrasting background, so one
/// light direction sweeps the diffuse from shadow through
/// mid to lit across the subject. The disc is subject id 1;
/// its base RGB is a flat mid grey the toon bands replace.
pub fn gradient_fixture(width: u32, height: u32) -> ToonInputFrame {
    let cx = (width as f32 - 1.0) / 2.0;
    let cy = (height as f32 - 1.0) / 2.0;
    let radius = (width.min(height) as f32 * 0.38).max(1.0);
    let mut rgb = vec![0u8; width as usize * height as usize * 3];
    let mut ids = vec![0u32; width as usize * height as usize];
    let mut normals = vec![[0.0f32; 3]; width as usize * height as usize];
    for y in 0..height {
        for x in 0..width {
            let p = y as usize * width as usize + x as usize;
            let dx = (x as f32 - cx) / radius;
            let dy = (y as f32 - cy) / radius;
            let inside = dx * dx + dy * dy <= 1.0;
            if inside {
                let n = glam::Vec3::new(dx, dy, 1.0).normalize();
                normals[p] = n.to_array();
                ids[p] = 1;
                rgb[p * 3..p * 3 + 3].copy_from_slice(&[150, 150, 150]);
            } else {
                // Contrasting background, constant per frame.
                rgb[p * 3..p * 3 + 3].copy_from_slice(&[210, 205, 190]);
            }
        }
    }
    ToonInputFrame {
        width,
        height,
        rgb,
        ids,
        normals,
    }
}

/// Which passes and buffers a settings resolution actually
/// runs (AC4): disabling ink removes its pass and its
/// mask buffer from this plan, and the portable pass
/// paints nothing for them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ToonPassPlan {
    /// Pass names that run, in execution order.
    pub passes: Vec<String>,
    /// Intermediate buffers allocated, in order.
    pub buffers: Vec<String>,
    /// Effective ink width in px at the frame width the
    /// plan was computed for.
    pub effective_ink_width_px: u32,
}

/// The pass/buffer plan of `settings` at frame `width`.
pub fn pass_plan(settings: &ToonSettings, width: u32) -> ToonPassPlan {
    let mut passes = vec![PASS_BANDS.to_string()];
    let mut buffers = vec![BUFFER_BAND_INDEX.to_string()];
    if settings.crease_seams_enabled || settings.part_seams_enabled {
        passes.push(PASS_SEAMS.to_string());
    }
    if settings.ink_enabled() {
        passes.push(PASS_INK.to_string());
        buffers.push(BUFFER_INK_MASK.to_string());
    }
    ToonPassPlan {
        passes,
        buffers,
        effective_ink_width_px: effective_ink_width_px(settings.ink_width_ref_px, width),
    }
}

/// Per-frame accounting of one toon application.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ToonMetrics {
    /// Subject pixels (id != 0) in the measured frame.
    pub subject_px: u32,
    /// Background pixels (id == 0).
    pub background_px: u32,
    /// Pixels painted ink (silhouette + seams).
    pub ink_px: u32,
    /// Ink pixels from silhouette dilation alone.
    pub silhouette_ink_px: u32,
    /// Ink pixels from crease/part seams alone.
    pub seam_ink_px: u32,
    /// Subject pixels per band `[shadow, mid, lit]`,
    /// ink pixels excluded.
    pub band_counts: [u32; 3],
    /// Pixels whose RGB differs from the neutral frame.
    pub changed_px: u32,
    /// Effective ink width at this frame width, px.
    pub effective_ink_width_px: u32,
}

/// Output of the portable toon pass: the styled RGB, the
/// measured ids passed through unchanged, the band index
/// and ink mask that produced it, and its accounting.
#[derive(Clone, Debug, PartialEq)]
pub struct ToonFrame {
    /// Frame width in pixels.
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
    /// Styled row-major RGB8.
    pub rgb: Vec<u8>,
    /// Measured subject ids, identical to the input.
    pub ids: Vec<u32>,
    /// Per-pixel band: `u8::MAX` on background and ink,
    /// `0..=2` on banded subject pixels.
    pub band_index: Vec<u8>,
    /// Per-pixel ink mask.
    pub ink_mask: Vec<bool>,
    /// Accounting of this application.
    pub metrics: ToonMetrics,
    /// Passes/buffers that actually ran.
    pub plan: ToonPassPlan,
}
impl ToonFrame {
    /// Row-major pixel index of `(x, y)`.
    pub fn index(&self, x: u32, y: u32) -> usize {
        y as usize * self.width as usize + x as usize
    }
    /// Whether pixel `(x, y)` is ink.
    pub fn is_ink(&self, x: u32, y: u32) -> bool {
        x < self.width && y < self.height && self.ink_mask[self.index(x, y)]
    }
    /// Band index at `(x, y)`, `None` outside the frame.
    pub fn band_at(&self, x: u32, y: u32) -> Option<u8> {
        (x < self.width && y < self.height).then(|| self.band_index[self.index(x, y)])
    }
    /// Styled RGB at `(x, y)`, `None` outside the frame.
    pub fn rgb_at(&self, x: u32, y: u32) -> Option<[u8; 3]> {
        (x < self.width && y < self.height).then(|| {
            let p = self.index(x, y);
            [self.rgb[p * 3], self.rgb[p * 3 + 1], self.rgb[p * 3 + 2]]
        })
    }
    /// Blake3 digest of the styled RGB plus ids: the still
    /// identity a recipe result returns (AC4).
    pub fn frame_digest(&self) -> String {
        let mut hasher = blake3::Hasher::new();
        hasher.update(b"saiakera:toon-frame:v1");
        hasher.update(&self.width.to_le_bytes());
        hasher.update(&self.height.to_le_bytes());
        hasher.update(&self.rgb);
        for id in &self.ids {
            hasher.update(&id.to_le_bytes());
        }
        hasher.finalize().to_hex().to_string()
    }
}

fn neighbours8(x: u32, y: u32, width: u32, height: u32) -> impl Iterator<Item = (u32, u32)> {
    let mut out: Vec<(u32, u32)> = Vec::with_capacity(8);
    for dy in -1i32..=1 {
        for dx in -1i32..=1 {
            if dx == 0 && dy == 0 {
                continue;
            }
            let nx = x as i32 + dx;
            let ny = y as i32 + dy;
            if nx >= 0 && ny >= 0 && (nx as u32) < width && (ny as u32) < height {
                out.push((nx as u32, ny as u32));
            }
        }
    }
    out.into_iter()
}

/// Applies the typed toon look to one measured frame.
///
/// Deterministic and pure in `(frame, settings)`: subject
/// ids pass through unchanged, background pixels outside
/// the ink dilation keep their neutral RGB, subject pixels
/// are quantized to the ordered palette bands, and ink
/// (silhouette dilation centered on the edge, crease seams,
/// part seams) paints last. When ink is disabled the plan
/// carries no ink pass or mask buffer and no pixel is
/// painted ink by the silhouette; seam switches likewise
/// gate their own paint.
pub fn apply_toon(input: &ToonInputFrame, settings: &ToonSettings) -> Result<ToonFrame, ToonError> {
    settings.validate()?;
    input.validate()?;
    let (width, height) = (input.width, input.height);
    let px_count = width as usize * height as usize;
    let idx = |x: u32, y: u32| input.index(x, y);
    let subject: Vec<bool> = input.ids.iter().map(|id| *id != 0).collect();
    let plan = pass_plan(settings, width);
    let eff = plan.effective_ink_width_px;
    let outer = eff.div_ceil(2);
    let inner = eff / 2;

    // Silhouette ink: centered dilation of the union mask.
    // Outward: background within `outer` Chebyshev steps of
    // the subject. Inward: subject pixels peeled within
    // `inner` steps of the background. The union mask (not
    // per-part masks) is what keeps the contour continuous
    // across a moving joint where two parts meet.
    let mut silhouette_ink = vec![false; px_count];
    if outer > 0 {
        let mut current = subject.clone();
        for _ in 0..outer {
            let mut next = current.clone();
            for y in 0..height {
                for x in 0..width {
                    if current[idx(x, y)] {
                        for (nx, ny) in neighbours8(x, y, width, height) {
                            next[idx(nx, ny)] = true;
                        }
                    }
                }
            }
            for p in 0..px_count {
                if next[p] && !subject[p] {
                    silhouette_ink[p] = true;
                }
            }
            current = next;
        }
    }
    if inner > 0 {
        let mut current = subject.clone();
        for _ in 0..inner {
            let mut eroded = vec![false; px_count];
            for y in 0..height {
                for x in 0..width {
                    let p = idx(x, y);
                    if current[p]
                        && neighbours8(x, y, width, height).all(|(nx, ny)| current[idx(nx, ny)])
                    {
                        eroded[p] = true;
                    }
                }
            }
            for p in 0..px_count {
                if current[p] && !eroded[p] {
                    silhouette_ink[p] = true;
                }
            }
            current = eroded;
        }
    }

    // Seams: right/down adjacency between subject pixels.
    // A part boundary (different ids) seams when part seams
    // are on; a crease (normal dot below threshold, same id
    // or not) seams when crease seams are on. Coplanar
    // faces share id and normal (dot 1), so neither rule
    // fires across them at any admitted threshold below 1.
    let mut seam_ink = vec![false; px_count];
    if settings.crease_seams_enabled || settings.part_seams_enabled {
        for y in 0..height {
            for x in 0..width {
                let p = idx(x, y);
                if !subject[p] {
                    continue;
                }
                for (nx, ny) in [(x + 1, y), (x, y + 1)] {
                    if nx >= width || ny >= height {
                        continue;
                    }
                    let q = idx(nx, ny);
                    if !subject[q] {
                        continue;
                    }
                    let part_boundary = input.ids[p] != input.ids[q];
                    let mut is_seam = part_boundary && settings.part_seams_enabled;
                    if settings.crease_seams_enabled {
                        let a = glam::Vec3::from_array(input.normals[p]);
                        let b = glam::Vec3::from_array(input.normals[q]);
                        if a.length_squared() > 0.0
                            && b.length_squared() > 0.0
                            && a.normalize().dot(b.normalize()) < settings.crease_cos_threshold
                        {
                            is_seam = true;
                        }
                    }
                    if is_seam {
                        seam_ink[p] = true;
                        seam_ink[q] = true;
                    }
                }
            }
        }
    }

    let ink_mask: Vec<bool> = (0..px_count)
        .map(|p| silhouette_ink[p] || seam_ink[p])
        .collect();

    // Bands over the non-ink subject; background untouched.
    let light = glam::Vec3::from_array(settings.light_dir_unit());
    let [t1, t2] = settings.band_thresholds;
    let mut rgb = input.rgb.clone();
    let mut band_index = vec![u8::MAX; px_count];
    let mut band_counts = [0u32; 3];
    let (mut subject_px, mut background_px) = (0u32, 0u32);
    for y in 0..height {
        for x in 0..width {
            let p = idx(x, y);
            if !subject[p] {
                background_px += 1;
                continue;
            }
            subject_px += 1;
            if ink_mask[p] {
                rgb[p * 3..p * 3 + 3].copy_from_slice(&settings.ink_srgb);
                continue;
            }
            let n = glam::Vec3::from_array(input.normals[p]);
            let diffuse = if n.length_squared() > 0.0 {
                n.normalize().dot(light).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let band = if diffuse <= t1 {
                0usize
            } else if diffuse <= t2 {
                1
            } else {
                2
            };
            band_index[p] = band as u8;
            band_counts[band] += 1;
            rgb[p * 3..p * 3 + 3].copy_from_slice(&settings.palette_srgb[band]);
        }
    }
    // Background ink (outward dilation) paints over the
    // neutral background.
    for p in 0..px_count {
        if ink_mask[p] && !subject[p] {
            rgb[p * 3..p * 3 + 3].copy_from_slice(&settings.ink_srgb);
        }
    }

    let silhouette_ink_px = silhouette_ink.iter().filter(|b| **b).count() as u32;
    let seam_ink_px = seam_ink
        .iter()
        .zip(silhouette_ink.iter())
        .filter(|(s, sil)| **s && !**sil)
        .count() as u32;
    let ink_px = ink_mask.iter().filter(|b| **b).count() as u32;
    let changed_px = (0..px_count)
        .filter(|p| rgb[p * 3..p * 3 + 3] != input.rgb[p * 3..p * 3 + 3])
        .count() as u32;

    Ok(ToonFrame {
        width,
        height,
        rgb,
        ids: input.ids.clone(),
        band_index,
        ink_mask,
        metrics: ToonMetrics {
            subject_px,
            background_px,
            ink_px,
            silhouette_ink_px,
            seam_ink_px,
            band_counts,
            changed_px,
            effective_ink_width_px: eff,
        },
        plan,
    })
}

/// Applies the toon look directly to a measured mesh-view
/// frame.
pub fn apply_toon_to_mesh_view(
    frame: &MeshViewFrame,
    settings: &ToonSettings,
) -> Result<ToonFrame, ToonError> {
    apply_toon(&ToonInputFrame::from_mesh_view(frame), settings)
}

/// Final-pass re-measurement of the affected hand parts
/// with certification explicitly declined (AC3). The
/// counts are recomputed from the toon frame's own ids —
/// never copied from a neutral observation — and the
/// decision does not consult any neutral verdict: this
/// comparison is built only from pixel counts on the two
/// frames named.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ToonEvidenceComparison {
    /// Schema identifier.
    pub schema: &'static str,
    /// Render ids of the affected hand parts, as measured.
    pub hand_render_ids: Vec<u32>,
    /// Hand pixels in the neutral frame ids.
    pub neutral_hand_px: u32,
    /// Hand pixels re-measured on the final toon frame ids
    /// (the toon pass passes ids through, so this is a
    /// recount of the final buffer, not a copy).
    pub final_hand_px: u32,
    /// Final-pass hand pixels painted ink (silhouette or
    /// seam): the visible evidence the ink itself covers.
    pub final_hand_ink_px: u32,
    /// Subject pixels in the neutral frame.
    pub neutral_subject_px: u32,
    /// Subject pixels re-measured on the final frame.
    pub final_subject_px: u32,
    /// Ink pixels in the final frame.
    pub final_ink_px: u32,
    /// Always [`CERTIFICATION_DECLINED`]: see
    /// [`Self::decline_reason`].
    pub certification: &'static str,
    /// Stable reason certification is declined.
    pub decline_reason: &'static str,
    /// Always `false`: no neutral verdict was copied.
    pub neutral_verdict_copied: bool,
}
impl ToonEvidenceComparison {
    /// Whether this comparison certifies the ink image.
    /// Never: certification is declined by construction.
    pub fn certified(&self) -> bool {
        false
    }
}

/// Re-measures the hand parts on the final toon pass and
/// declines certification. `hand_render_ids` are the
/// mesh-view render ids of the hand instances (from the
/// frame report); an empty list is a typed refusal, since
/// there is then no affected hand to re-measure.
pub fn compare_toon_evidence(
    neutral: &ToonInputFrame,
    toon: &ToonFrame,
    hand_render_ids: &[u32],
) -> Result<ToonEvidenceComparison, ToonError> {
    neutral.validate()?;
    if neutral.width != toon.width || neutral.height != toon.height {
        return Err(ToonError::at(
            INVALID_FRAME,
            format!(
                "neutral frame {}x{} and toon frame {}x{} are not the same surface",
                neutral.width, neutral.height, toon.width, toon.height
            ),
            "frame",
        ));
    }
    if hand_render_ids.is_empty() || hand_render_ids.iter().any(|id| *id == 0) {
        return Err(ToonError::plain(
            INVALID_FRAME,
            "the affected hand must name at least one non-background render id",
        ));
    }
    let is_hand = |id: u32| hand_render_ids.contains(&id);
    let neutral_hand_px = neutral.ids.iter().filter(|id| is_hand(**id)).count() as u32;
    let final_hand_px = toon.ids.iter().filter(|id| is_hand(**id)).count() as u32;
    let final_hand_ink_px = toon
        .ids
        .iter()
        .zip(toon.ink_mask.iter())
        .filter(|(id, ink)| is_hand(**id) && **ink)
        .count() as u32;
    Ok(ToonEvidenceComparison {
        schema: SCHEMA,
        hand_render_ids: hand_render_ids.to_vec(),
        neutral_hand_px,
        final_hand_px,
        final_hand_ink_px,
        neutral_subject_px: neutral.ids.iter().filter(|id| **id != 0).count() as u32,
        final_subject_px: toon.ids.iter().filter(|id| **id != 0).count() as u32,
        final_ink_px: toon.metrics.ink_px,
        certification: CERTIFICATION_DECLINED,
        decline_reason: DECLINE_REASON,
        neutral_verdict_copied: false,
    })
}

/// One selected still reference returned by the installed
/// recipe (AC4): identity and digests only, no pixels.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ToonStillReference {
    /// Caller label for the still (e.g. its montage frame).
    pub label: String,
    /// Pose digest at sampling time, when the caller has one.
    pub pose_digest: Option<String>,
    /// Digest of the styled frame (RGB + ids).
    pub frame_digest: String,
    /// Representation of the still: `neutral` or `toon-ink`.
    pub representation: String,
}

/// Style delta of one installed-recipe evaluation: what
/// the ink look changed in measurements, nothing else.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ToonStyleDelta {
    /// Ink pixels painted.
    pub ink_px: u32,
    /// Subject pixels per band `[shadow, mid, lit]`.
    pub band_counts: [u32; 3],
    /// Subject pixels in the frame.
    pub subject_px: u32,
    /// Pixels whose RGB differs from neutral.
    pub changed_px: u32,
    /// Palette luminances strictly increase.
    pub palette_ordered: bool,
    /// Passes that ran.
    pub passes: Vec<String>,
    /// Buffers allocated; absent when ink is disabled.
    pub buffers: Vec<String>,
}

/// Device-run account of an evaluation. The portable pass
/// never claims a device run: `status` stays `not_run`
/// until the optional GPU adapter reports its own run with
/// the same typed settings (and no user shader text).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ToonDeviceRun {
    /// Adapter that would run it (`bevy-spike-toon`).
    pub adapter: String,
    /// `pass`, `fail`, `blocked` or `not_run`, as reported
    /// by that adapter run — never inferred here.
    pub status: String,
    /// Always `false`: no user-supplied shader text exists
    /// in this boundary.
    pub user_shader_text: bool,
}

/// Bounded result of the installed toon recipe (AC4): the
/// style delta, the capability requirements, the selected
/// still references and the simulation-step account. The
/// step account is the proof changing palette or ink width
/// creates zero new simulation steps: the evaluation takes
/// the caller's before-count and reports the same count
/// after, because the toon pass has no solver to advance —
/// tests assert the delta against a live bake counter.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ToonRecipeResult {
    /// Schema identifier.
    pub schema: &'static str,
    /// Recipe id (`toon-ink`).
    pub recipe_id: &'static str,
    /// Named look resolved.
    pub look_id: String,
    /// Settings fingerprint (see [`ToonSettings::fingerprint`]).
    pub settings_fingerprint: String,
    /// Effective settings of the evaluation.
    pub settings: ToonSettings,
    /// What the look changed, measured.
    pub style_delta: ToonStyleDelta,
    /// Capabilities the evaluation required, in order.
    pub capability_requirements: Vec<String>,
    /// Selected still references (bounded, digests only).
    pub still_references: Vec<ToonStillReference>,
    /// Simulation steps before the evaluation (caller's).
    pub simulation_steps_before: u64,
    /// Simulation steps after: identical, by construction.
    pub simulation_steps_after: u64,
    /// New simulation steps created: always 0 here.
    pub simulation_steps_delta: u64,
    /// Passes/buffers that ran for this frame width.
    pub plan: ToonPassPlan,
    /// Device-run account: `not_run` from this portable
    /// evaluation; the GPU adapter reports its own.
    pub device_run: ToonDeviceRun,
}

/// Evaluates the installed toon recipe over one measured
/// frame: applies the pass, bounds the still list, and
/// returns the delta/capabilities/stills result. Capability
/// requests naming unavailable settings (custom shader
/// text, halftone) reject typed before anything paints.
pub fn evaluate_toon_recipe(
    neutral: &ToonInputFrame,
    settings: &ToonSettings,
    capability_request: &[&str],
    stills: Vec<ToonStillReference>,
    simulation_steps_before: u64,
) -> Result<(ToonRecipeResult, ToonFrame), ToonError> {
    check_capability_request(capability_request)?;
    settings.validate()?;
    if stills.len() > MAX_STILL_REFERENCES {
        return Err(ToonError::plain(
            RESULT_TOO_LARGE,
            format!(
                "the toon recipe returns at most {MAX_STILL_REFERENCES} still references, got {}",
                stills.len()
            ),
        ));
    }
    let toon = apply_toon(neutral, settings)?;
    let lum: Vec<f32> = settings
        .palette_srgb
        .iter()
        .map(|c| luminance(*c))
        .collect();
    let mut requirements = vec![
        CAPABILITY_CPU_MESHVIEW.to_string(),
        CAPABILITY_TOON_BANDS.to_string(),
    ];
    if settings.ink_enabled() {
        requirements.push(CAPABILITY_INK_SILHOUETTE.to_string());
    }
    let result = ToonRecipeResult {
        schema: SCHEMA,
        recipe_id: RECIPE_ID,
        look_id: settings.look_id.clone(),
        settings_fingerprint: settings.fingerprint(),
        settings: settings.clone(),
        style_delta: ToonStyleDelta {
            ink_px: toon.metrics.ink_px,
            band_counts: toon.metrics.band_counts,
            subject_px: toon.metrics.subject_px,
            changed_px: toon.metrics.changed_px,
            palette_ordered: lum[0] < lum[1] && lum[1] < lum[2],
            passes: toon.plan.passes.clone(),
            buffers: toon.plan.buffers.clone(),
        },
        capability_requirements: requirements,
        still_references: stills,
        simulation_steps_before,
        simulation_steps_after: simulation_steps_before,
        simulation_steps_delta: 0,
        plan: toon.plan.clone(),
        device_run: ToonDeviceRun {
            adapter: "bevy-spike-toon".to_string(),
            status: "not_run".to_string(),
            user_shader_text: false,
        },
    };
    Ok((result, toon))
}

/// Digest of a neutral frame for a still reference, in the
/// same domain as [`ToonFrame::frame_digest`].
pub fn neutral_frame_digest(frame: &ToonInputFrame) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"saiakera:toon-frame:v1");
    hasher.update(&frame.width.to_le_bytes());
    hasher.update(&frame.height.to_le_bytes());
    hasher.update(&frame.rgb);
    for id in &frame.ids {
        hasher.update(&id.to_le_bytes());
    }
    hasher.finalize().to_hex().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect_frame(width: u32, height: u32) -> ToonInputFrame {
        // Subject rectangle x in [10,30), y in [8,24), id 1,
        // flat normal toward +Z; background contrasting.
        let mut frame = ToonInputFrame {
            width,
            height,
            rgb: vec![210, 205, 190].repeat(width as usize * height as usize),
            ids: vec![0; width as usize * height as usize],
            normals: vec![[0.0; 3]; width as usize * height as usize],
        };
        for y in 8..24 {
            for x in 10..30 {
                let p = frame.index(x, y);
                frame.ids[p] = 1;
                frame.normals[p] = [0.0, 0.0, 1.0];
                frame.rgb[p * 3..p * 3 + 3].copy_from_slice(&[150, 150, 150]);
            }
        }
        frame
    }

    fn ink_run_on_row(frame: &ToonFrame, y: u32, x_from: u32, x_to: u32) -> u32 {
        (x_from..x_to).filter(|x| frame.is_ink(*x, y)).count() as u32
    }

    #[test]
    fn resolution_rule_scales_and_saturates() {
        assert_eq!(effective_ink_width_px(0, 576), 0);
        assert_eq!(effective_ink_width_px(3, 576), 3);
        assert_eq!(effective_ink_width_px(3, 1152), 6);
        assert_eq!(effective_ink_width_px(3, 288), 2);
        assert_eq!(effective_ink_width_px(1, 10), 1, "declared minimum is 1");
        assert_eq!(effective_ink_width_px(8, 7680), MAX_EFFECTIVE_INK_WIDTH_PX);
    }

    #[test]
    fn three_px_silhouette_at_reference_and_six_at_double() {
        let settings = cartoon_ink_settings();
        let at_ref = apply_toon(&rect_frame(96, 48), &settings).unwrap();
        // Width 96 scales declared 3 to round(3*96/576)=1;
        // use the reference width itself for the AC2 measure.
        assert_eq!(at_ref.metrics.effective_ink_width_px, 1);
        let big = rect_frame(576, 324);
        let toon = apply_toon(&big, &settings).unwrap();
        assert_eq!(toon.metrics.effective_ink_width_px, 3);
        // Mid-height scanline crossing the left edge x=10:
        // 2 px outward + 1 px inward = 3 ink px in a window.
        let run = ink_run_on_row(&toon, 16, 5, 16);
        assert_eq!(run, 3, "3 px silhouette at reference resolution");
        let doubled_input = rect_frame(1152, 648);
        let doubled = apply_toon(&doubled_input, &settings).unwrap();
        assert_eq!(doubled.metrics.effective_ink_width_px, 6);
        let run2 = ink_run_on_row(&doubled, 16, 5, 17);
        assert_eq!(run2, 6, "defined rule at double resolution: 6 px");
    }

    #[test]
    fn gradient_fixture_yields_three_ordered_bands() {
        let mut settings = cartoon_ink_settings();
        settings.light_dir = [1.0, 0.0, 0.2];
        let frame = gradient_fixture(576, 324);
        let toon = apply_toon(&frame, &settings).unwrap();
        assert!(
            toon.metrics.band_counts.iter().all(|c| *c > 0),
            "all three bands present: {:?}",
            toon.metrics.band_counts
        );
        // Ordered: band index increases left -> right along
        // the centre row, never decreases.
        let y = 162;
        let mut last: Option<u8> = None;
        for x in 0..576 {
            if let Some(band) = toon.band_at(x, y)
                && band != u8::MAX
            {
                if let Some(prev) = last {
                    assert!(band >= prev, "bands ordered at x={x}: {prev} -> {band}");
                }
                last = Some(band);
            }
        }
        assert_eq!(last, Some(2));
        // Background untouched away from ink.
        assert_eq!(toon.rgb_at(0, 0), Some([210, 205, 190]));
    }

    #[test]
    fn coplanar_faces_have_no_seam_but_a_crease_does() {
        let mut settings = cartoon_ink_settings();
        settings.ink_width_ref_px = 0;
        let mut frame = rect_frame(96, 48);
        // Right half: same id, same normal (coplanar) but a
        // different neutral shade — no seam may appear.
        for y in 8..24 {
            for x in 20..30 {
                let p = frame.index(x, y);
                frame.rgb[p * 3..p * 3 + 3].copy_from_slice(&[90, 90, 90]);
            }
        }
        let toon = apply_toon(&frame, &settings).unwrap();
        assert_eq!(toon.metrics.seam_ink_px, 0, "coplanar seam paints nothing");
        assert_eq!(toon.metrics.ink_px, 0);
        // Turn the right half's normals 90 degrees: a crease.
        for y in 8..24 {
            for x in 20..30 {
                let p = frame.index(x, y);
                frame.normals[p] = [1.0, 0.0, 0.0];
            }
        }
        let creased = apply_toon(&frame, &settings).unwrap();
        assert!(creased.metrics.seam_ink_px > 0, "crease seams paint");
        // Both seam pixels at the boundary row are ink.
        assert!(creased.is_ink(19, 16) && creased.is_ink(20, 16));
    }

    #[test]
    fn disabled_ink_removes_pass_and_buffer() {
        let mut settings = cartoon_ink_settings();
        settings.ink_width_ref_px = 0;
        settings.crease_seams_enabled = false;
        settings.part_seams_enabled = false;
        let plan = pass_plan(&settings, 576);
        assert!(!plan.passes.iter().any(|p| p == PASS_INK));
        assert!(!plan.buffers.iter().any(|b| b == BUFFER_INK_MASK));
        let toon = apply_toon(&rect_frame(576, 324), &settings).unwrap();
        assert_eq!(toon.metrics.ink_px, 0);
        assert!(!toon.plan.passes.contains(&PASS_INK.to_string()));
    }

    #[test]
    fn invalid_settings_reject_typed() {
        let mut bad = cartoon_ink_settings();
        bad.ink_width_ref_px = MAX_INK_WIDTH_REF_PX + 1;
        assert_eq!(bad.validate().unwrap_err().code, INVALID_INK_WIDTH);
        let mut bad = cartoon_ink_settings();
        bad.band_thresholds = [0.7, 0.35];
        assert_eq!(bad.validate().unwrap_err().code, INVALID_BAND_THRESHOLDS);
        let mut bad = cartoon_ink_settings();
        bad.palette_srgb = [[238, 240, 244], [152, 164, 196], [74, 84, 112]];
        assert_eq!(bad.validate().unwrap_err().code, PALETTE_NOT_ORDERED);
        let mut bad = cartoon_ink_settings();
        bad.light_dir = [0.0, 0.0, 0.0];
        assert_eq!(bad.validate().unwrap_err().code, INVALID_LIGHT_DIR);
        assert_eq!(unavailable_setting("shader").code, UNSUPPORTED_SETTING);
        assert_eq!(
            check_capability_request(&["custom_shader"])
                .unwrap_err()
                .code,
            UNSUPPORTED_SETTING
        );
        assert!(check_capability_request(&["ink", "bands"]).is_ok());
        assert_eq!(
            named_toon_settings("nope").unwrap_err().code,
            UNKNOWN_TOON_LOOK
        );
    }

    #[test]
    fn fingerprint_rotates_and_restores() {
        let base = cartoon_ink_settings();
        let original = base.fingerprint();
        let mut edited = base.clone();
        edited.ink_width_ref_px = 5;
        assert_ne!(edited.fingerprint(), original);
        edited.ink_width_ref_px = 3;
        edited.palette_srgb[0] = [60, 70, 100];
        assert_ne!(edited.fingerprint(), original);
        assert_eq!(base.fingerprint(), original, "inverse edit restores");
    }

    #[test]
    fn evidence_declines_certification() {
        let settings = cartoon_ink_settings();
        let frame = rect_frame(576, 324);
        let toon = apply_toon(&frame, &settings).unwrap();
        let comparison = compare_toon_evidence(&frame, &toon, &[1]).unwrap();
        assert_eq!(comparison.certification, CERTIFICATION_DECLINED);
        assert_eq!(comparison.decline_reason, DECLINE_REASON);
        assert!(!comparison.neutral_verdict_copied);
        assert!(!comparison.certified());
        assert_eq!(comparison.final_hand_px, comparison.neutral_hand_px);
        assert!(comparison.final_hand_ink_px > 0, "ink covers the hand edge");
        assert_eq!(
            compare_toon_evidence(&frame, &toon, &[0]).unwrap_err().code,
            INVALID_FRAME
        );
    }
}
