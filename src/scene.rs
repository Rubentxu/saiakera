//! Geometría de puerto v1. El mismo rayo determina el color y la evidencia.
//!
//! SAI-026: además de la escena v1, este módulo declara el sujeto
//! medible (`Subject`) que puede sustituir su caja por un GLB local sin
//! cambiar de identidad (ver [`Subject`]).
use glam::{Quat, Vec3, vec3};

// `src/glb.rs` cuelga de aquí para no tocar el cableado de `main.rs` en
// esta ola; la integración lo moverá al `mod` raíz cuando corresponda.
#[path = "glb.rs"]
#[allow(dead_code)]
pub mod glb;
pub const W: usize = 576;
pub const H: usize = 324;
const R: f32 = 1.21;
const LO: Vec3 = vec3(-0.99, -0.1, 2.50);
const HI: Vec3 = vec3(0.99, 6.4, 3.35);

/// Primitivas opacas del plano. Ninguna lleva cableado su lugar en el
/// espacio: lo decide la distancia de cada impacto a lo largo del rayo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    Pier,
    Drone,
}

impl Surface {
    /// Identificador estable en el informe.
    pub fn id(self) -> &'static str {
        match self {
            Surface::Pier => "pier",
            Surface::Drone => "drone",
        }
    }
    /// Posición estable para acumular recuentos por primitiva.
    pub fn index(self) -> usize {
        match self {
            Surface::Pier => 0,
            Surface::Drone => 1,
        }
    }
}

/// Disposición de las dos primitivas opacas del plano, en metros.
#[derive(Clone, Copy, Debug)]
pub struct Layout {
    /// Esquina inferior del pilar.
    pub pier_lo: Vec3,
    /// Esquina superior del pilar.
    pub pier_hi: Vec3,
    /// Centro de la esfera en reposo.
    pub drone: Vec3,
    /// Radio de la esfera.
    pub radius: f32,
}

impl Layout {
    /// Disposición del plano Puerto: el pilar corta la línea de visión.
    pub fn puerto() -> Self {
        Self {
            pier_lo: LO,
            pier_hi: HI,
            drone: vec3(0., 2.34, -2.),
            radius: R,
        }
    }
}

pub struct View {
    pub eye: Vec3,
    pub drone: Vec3,
    pub seconds: f32,
    layout: Layout,
    forward: Vec3,
    right: Vec3,
    up: Vec3,
}
pub struct Sample {
    pub dir: Vec3,
    pub drone_t: Option<f32>,
    pub pier_t: Option<f32>,
}
impl Sample {
    /// Primitiva opaca más cercana a lo largo del rayo.
    /// Empate: el pilar gana siempre, de forma explícita y sin excepción.
    pub fn nearest(&self) -> Option<(Surface, f32)> {
        match (self.drone_t, self.pier_t) {
            (None, None) => None,
            (Some(d), None) => Some((Surface::Drone, d)),
            (None, Some(p)) => Some((Surface::Pier, p)),
            (Some(d), Some(p)) => Some(if p <= d {
                (Surface::Pier, p)
            } else {
                (Surface::Drone, d)
            }),
        }
    }
    /// Primitiva que tapa al sujeto en este rayo, si alguna lo tapa.
    pub fn occluder(&self) -> Option<(Surface, f32)> {
        match (self.nearest(), self.drone_t) {
            (Some((Surface::Drone, _)), _) => None,
            (Some((surface, t)), Some(_)) => Some((surface, t)),
            _ => None,
        }
    }
    /// El sujeto es el objeto más cercano del rayo.
    pub fn visible(&self) -> bool {
        matches!(self.nearest(), Some((Surface::Drone, _)))
    }
}
/// Índice de fotograma aceptado por la vista. La superficie v1 de la
/// escena (`Brief`) sigue en `u16`; el montaje y el reloj trabajan en
/// `u32` y comparten este constructor sin cambiar sus llamadas.
pub trait FrameIndex {
    fn frame_index(self) -> u32;
}
impl FrameIndex for u16 {
    fn frame_index(self) -> u32 {
        u32::from(self)
    }
}
impl FrameIndex for u32 {
    fn frame_index(self) -> u32 {
        self
    }
}
impl FrameIndex for usize {
    fn frame_index(self) -> u32 {
        u32::try_from(self).unwrap_or(u32::MAX)
    }
}

/// Longitud en centímetros: la unidad declarada de la cámara v1
/// (`camera_end_cm`, `end_cm`) y de la profundidad medida en el plano.
/// En JSON v1 sigue siendo un entero de centímetros; este envoltorio
/// es la costura con los metros del mundo (ver [`Meter`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Centimeter(pub u32);
impl Centimeter {
    /// Metros correspondientes: `cm × 0,01`, la conversión que la
    /// vista v1 ya aplicaba al recorrido de la cámara.
    pub fn to_meters(self) -> f32 {
        self.0 as f32 * 0.01
    }
    /// Centímetros de unos metros: redondea al centímetro entero más
    /// cercano y satura en cero por debajo (una longitud declarada no
    /// es negativa; el molde de `f32` a `u32` ya satura en el techo).
    pub fn from_meters(meters: f32) -> Self {
        Self((meters * 100.0).round().max(0.0) as u32)
    }
}
impl From<u16> for Centimeter {
    fn from(cm: u16) -> Self {
        Self(u32::from(cm))
    }
}
impl From<Centimeter> for u32 {
    fn from(cm: Centimeter) -> Self {
        cm.0
    }
}

/// Longitud en metros: la unidad del mundo (posiciones, tamaños y
/// el recorrido de la cámara ya resuelto a la vista).
#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd)]
pub struct Meter(pub f32);
impl Meter {
    /// Centímetros correspondientes, redondeados (ver
    /// [`Centimeter::from_meters`]).
    pub fn to_centimeters(self) -> Centimeter {
        Centimeter::from_meters(self.0)
    }
    /// Metros de unos centímetros declarados.
    pub fn from_centimeters(cm: Centimeter) -> Self {
        Self(cm.to_meters())
    }
}
impl From<Centimeter> for Meter {
    fn from(cm: Centimeter) -> Self {
        Self::from_centimeters(cm)
    }
}
impl From<Meter> for Centimeter {
    fn from(m: Meter) -> Self {
        m.to_centimeters()
    }
}
impl View {
    pub fn new(frame: u16, count: u16, fps: u16, end_cm: u16) -> Self {
        Self::with_layout(frame, count, fps, end_cm, Layout::puerto())
    }
    pub fn with_layout(
        frame: impl FrameIndex,
        count: impl FrameIndex,
        fps: u16,
        end_cm: u16,
        layout: Layout,
    ) -> Self {
        let frame = frame.frame_index();
        Self::build(
            frame,
            count.frame_index(),
            frame as f32 / fps as f32,
            end_cm,
            layout,
        )
    }
    /// Vista con el instante ya resuelto al reloj exacto declarado por
    /// el montaje: los segundos llegan reducidos de la fracción de
    /// fotograma, sin pasar por la tasa entera de la superficie v1.
    pub fn with_layout_clock(
        frame: u32,
        count: u32,
        seconds: f32,
        end_cm: u16,
        layout: Layout,
    ) -> Self {
        Self::build(frame, count, seconds, end_cm, layout)
    }
    fn build(frame: u32, count: u32, seconds: f32, end_cm: u16, layout: Layout) -> Self {
        let u = frame as f32 / count.saturating_sub(1) as f32;
        let x = Centimeter::from(end_cm).to_meters() * u * u * (3.0 - 2.0 * u);
        let eye = vec3(x, 2.0 + 0.55 * u, 8.0);
        let drone = layout.drone + vec3(0., 0.12 * (seconds * 2.7).sin(), 0.);
        let forward = (vec3(0., 2.32, -2.) - eye).normalize();
        let k = (19.0_f32.to_radians()).tan();
        let right = forward.cross(Vec3::Y).normalize();
        let up = right.cross(forward) * k;
        Self {
            eye,
            drone,
            seconds,
            layout,
            forward,
            right: right * k * W as f32 / H as f32,
            up,
        }
    }
    /// Proyección de un punto del mundo a píxeles del fotograma, con el
    /// mismo origen que [`View::sample`]: (0, 0) es la esquina superior
    /// izquierda y el centro cae en (W/2, H/2). Devuelve `None` si el punto
    /// está tras la cámara; fuera del encuadre devuelve coordenadas fuera
    /// de [0, W) × [0, H), para que quien llama decida si hay muestra.
    pub fn project(&self, point: Vec3) -> Option<(f32, f32)> {
        let v = point - self.eye;
        let depth = v.dot(self.forward);
        if depth <= 0.0 {
            return None;
        }
        let k = (19.0_f32.to_radians()).tan();
        let sx = v.dot(self.right.normalize()) / depth / (k * W as f32 / H as f32);
        let sy = v.dot(self.up.normalize()) / depth / k;
        Some(((sx + 1.0) * 0.5 * W as f32, (1.0 - sy) * 0.5 * H as f32))
    }
    /// Disposición opaca con la que se construyó la vista: la misma
    /// que [`View::sample`] usa para medir. Quien colorea un impacto
    /// de esta vista deriva de aquí las cotas del pilar, sin repetir
    /// las de [`Layout::puerto`] ni las de una disposición a medida.
    pub fn layout(&self) -> Layout {
        self.layout
    }
    #[inline]
    pub fn sample(&self, x: usize, y: usize) -> Sample {
        let sx = (2 * x + 1) as f32 / W as f32 - 1.0;
        let sy = 1.0 - (2 * y + 1) as f32 / H as f32;
        let dir = (self.forward + sx * self.right + sy * self.up).normalize();
        let oc = self.drone - self.eye;
        let b = dir.dot(oc);
        let r = self.layout.radius;
        let disc = b * b - (oc.length_squared() - r * r);
        let drone_t = (disc >= 0.0 && b > 0.0).then(|| b - disc.sqrt());
        let pier_t = hit_box(self.eye, dir, self.layout.pier_lo, self.layout.pier_hi);
        Sample {
            dir,
            drone_t,
            pier_t,
        }
    }
}
#[inline]
pub fn hit_box(o: Vec3, d: Vec3, lo: Vec3, hi: Vec3) -> Option<f32> {
    // Los rayos paralelos a un eje se desplazan una cantidad subpíxel
    // para evitar 0/0 si el origen cae justo en una cara.
    let inv = d.signum() / d.abs().max(Vec3::splat(1e-12));
    let a = (lo - o) * inv;
    let b = (hi - o) * inv;
    let near = a.min(b).max_element();
    let far = a.max(b).min_element();
    (far >= near && near > 0.).then_some(near)
}

// ---------------------------------------------------------------------
// SAI-026: sujeto medible con sustitución GLB.
//
// Un `Subject` es la unidad que se mide como un solo sujeto: identidad,
// pose (posición y rotación Euler XYZ en radianes), anclaje y forma.
// La forma puede ser la caja histórica o un GLB local autocontenido
// cuya envolvente se ajusta a la caja de reserva `fallback_size`.
// ---------------------------------------------------------------------

/// Forma declarada de un [`Subject`].
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
#[allow(dead_code)]
pub enum SubjectShape {
    /// Caja opaca de lados en metros, como la maqueta histórica.
    Box {
        /// Lados de la caja en [x, y, z], en metros.
        size: [f32; 3],
    },
    /// Recurso GLB local autocontenido que sustituye a la caja.
    Glb {
        /// Ruta local del `.glb` (nunca una URI ni una descarga).
        path: String,
        /// Caja de reserva en metros: es la vista simplificada y el
        /// tamaño físico que la envolvente del GLB conserva al
        /// sustituirla (regla de ajuste en [`Subject::measure_with_glb`]).
        fallback_size: [f32; 3],
    },
}

/// Punto del sujeto al que se ancla la pose declarada.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Anchor {
    /// El centro de la envolvente está en `position`.
    Center,
    /// La base de la envolvente (XZ centrado, Y mínima) está en
    /// `position`: el anclaje en la base del encargo para el carro.
    #[default]
    Bottom,
}

/// Vista con la que se mide un sujeto. Es un parámetro de medida, no
/// de declaración: la misma declaración —recurso más caja de reserva—
/// se recupera en detalle o simplificada sin editar el guion, y ambas
/// comparten pose (posición, rotación y anclaje son los del sujeto).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[allow(dead_code)]
pub enum SubjectView {
    /// El recurso GLB tal cual, medido como sujeto único.
    #[default]
    Detailed,
    /// La caja de reserva: la maqueta anterior, recuperable tal cual.
    Simplified,
}

impl SubjectView {
    /// Nombre estable de la vista en informes y huellas.
    #[allow(dead_code)]
    pub fn nombre(self) -> &'static str {
        match self {
            SubjectView::Detailed => "detailed",
            SubjectView::Simplified => "simplified",
        }
    }
}

/// Sujeto medible de la escena: identidad, pose, anclaje y forma.
///
/// Declaración de guion (JSON):
/// `{ "id": "carro", "shape": { "glb": { "path": "carro.glb",
/// "fallback_size": [2.4, 1.4, 1.6] } }, "position": [-11, 0, 0],
/// "rotation": [0, 0, 0], "anchor": "bottom" }`.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
pub struct Subject {
    /// Identificador estable del sujeto (no cambia al sustituir la caja).
    pub id: String,
    /// Forma declarada: caja o GLB con su caja de reserva.
    pub shape: SubjectShape,
    /// Pose: posición en metros del punto de anclaje.
    pub position: [f32; 3],
    /// Pose: rotación Euler XYZ en radianes sobre el punto de anclaje.
    #[serde(default)]
    pub rotation: [f32; 3],
    /// Anclaje de la pose sobre la envolvente.
    #[serde(default)]
    pub anchor: Anchor,
}

/// Una primitiva medida dentro del sujeto, ya en el mundo: evidencia
/// de que la silueta detallada difiere de la caja única aunque la pose
/// y la envolvente exterior coincidan.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
#[allow(dead_code)]
pub struct PrimitiveMeasure {
    /// Esquina mínima de la caja envolvente de la primitiva, en el mundo.
    pub min: [f32; 3],
    /// Esquina máxima, en el mundo.
    pub max: [f32; 3],
    /// Vértices de la primitiva (8 en la caja simplificada).
    pub vertices: usize,
    /// Triángulos de la primitiva (12 en la caja simplificada).
    pub triangles: usize,
}

/// Medida de un sujeto en una vista: un solo sujeto, una huella.
///
/// La huella incluye el contenido del recurso en la vista detallada,
/// así que reemplazar los bytes manteniendo el nombre la invalida
/// (AC2). La vista simplificada no depende de esos bytes: su huella
/// es la de la caja de reserva.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[allow(dead_code)]
pub struct SubjectMeasure {
    /// Identificador del sujeto medido.
    pub id: String,
    /// Vista medida.
    pub view: &'static str,
    /// Anclaje aplicado.
    pub anchor: Anchor,
    /// Pose aplicada: posición del punto de anclaje, en metros.
    pub position: [f32; 3],
    /// Pose aplicada: rotación Euler XYZ en radianes.
    pub rotation: [f32; 3],
    /// Envolvente local (antes de rotar) mínima, en metros.
    pub local_min: [f32; 3],
    /// Envolvente local máxima.
    pub local_max: [f32; 3],
    /// AABB del mundo que envuelve la envolvente rotada.
    pub world_min: [f32; 3],
    /// AABB del mundo máxima.
    pub world_max: [f32; 3],
    /// Huella sobre el suelo: [min_x, min_z] del AABB del mundo.
    pub footprint_min: [f32; 2],
    /// Huella sobre el suelo: [max_x, max_z] del AABB del mundo.
    pub footprint_max: [f32; 2],
    /// Ocho esquinas de la caja envolvente orientada (OBB) en el mundo.
    pub obb_corners: [[f32; 3]; 8],
    /// Escala aplicada al recurso por eje en la vista detallada
    /// (`[1, 1, 1]` en la simplificada y en sujetos caja).
    pub scale: [f32; 3],
    /// Primitivas medidas dentro del sujeto.
    pub primitives: Vec<PrimitiveMeasure>,
    /// Vértices totales.
    pub vertices: usize,
    /// Triángulos totales.
    pub triangles: usize,
    /// Recurso usado, solo en la vista detallada de un GLB: ruta
    /// declarada más huella blake3 del contenido exacto.
    pub resource: Option<glb::ResourceRef>,
    /// Huella de la medida (ver el tipo): cambia con el contenido.
    pub fingerprint: String,
}

/// Esquinas de una caja local `[min, max]` en un orden estable.
#[allow(dead_code)]
fn box_corners(min: Vec3, max: Vec3) -> [Vec3; 8] {
    [
        vec3(min.x, min.y, min.z),
        vec3(max.x, min.y, min.z),
        vec3(max.x, max.y, min.z),
        vec3(min.x, max.y, min.z),
        vec3(min.x, min.y, max.z),
        vec3(max.x, min.y, max.z),
        vec3(max.x, max.y, max.z),
        vec3(min.x, max.y, max.z),
    ]
}

/// Desplazamiento que lleva una caja `[0, size]` al espacio local del
/// anclaje: centrado en XZ siempre; en Y, base en el origen si el
/// anclaje es `Bottom` y centro en el origen si es `Center`.
#[allow(dead_code)]
fn anchor_offset(size: Vec3, anchor: Anchor) -> Vec3 {
    match anchor {
        Anchor::Center => -size * 0.5,
        Anchor::Bottom => vec3(-size.x * 0.5, 0.0, -size.z * 0.5),
    }
}

#[allow(dead_code)]
fn bits3(v: [f32; 3]) -> String {
    v.iter()
        .map(|x| x.to_bits().to_string())
        .collect::<Vec<_>>()
        .join(",")
}

#[allow(dead_code)]
impl Subject {
    /// Valida la declaración: identidad, pose finita y tamaños sanos.
    /// Todo rechazo nombra al sujeto ([`glb::GlbError`]).
    pub fn validate(&self) -> Result<(), glb::GlbError> {
        let bad = |m: String| glb::GlbError::new(self.id.clone(), glb::SUBJECT_INVALID, m);
        let id_ok = !self.id.is_empty()
            && self.id.len() <= 48
            && self
                .id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_');
        if !id_ok {
            return Err(bad(format!(
                "identificador de sujeto incorrecto: {:?}",
                self.id
            )));
        }
        if !self
            .position
            .iter()
            .chain(self.rotation.iter())
            .all(|v| v.is_finite())
        {
            return Err(bad("la pose declara un número no finito".into()));
        }
        let size_ok = |s: &[f32; 3]| s.iter().all(|v| v.is_finite() && *v > 0.0);
        match &self.shape {
            SubjectShape::Box { size } if !size_ok(size) => {
                return Err(bad(
                    "los lados de la caja deben ser finitos y positivos".into()
                ));
            }
            SubjectShape::Glb {
                path,
                fallback_size,
            } => {
                if !size_ok(fallback_size) {
                    return Err(bad(
                        "fallback_size debe ser finito y positivo: es la escala física que se conserva".into(),
                    ));
                }
                if path.is_empty() || path.contains("://") || path.starts_with("data:") {
                    return Err(bad(format!(
                        "la ruta del GLB no es un fichero local: {path:?}"
                    )));
                }
                if !path.to_ascii_lowercase().ends_with(".glb") {
                    return Err(bad(format!("el recurso declarado no es un .glb: {path:?}")));
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Punto del mundo al que se ancla la pose (el origen local).
    #[allow(dead_code)]
    pub fn anchor_point(&self) -> Vec3 {
        Vec3::from_array(self.position)
    }

    /// Mide la caja (sujeto `Box`, en cualquier vista) o la vista
    /// simplificada de un sujeto GLB (su caja de reserva).
    ///
    /// La vista detallada de un GLB necesita el recurso:
    /// [`Self::measure_with_glb`] o [`Self::measure_from_path`].
    pub fn measure(&self, view: SubjectView) -> Result<SubjectMeasure, glb::GlbError> {
        self.validate()?;
        match &self.shape {
            SubjectShape::Box { size } => {
                let size_v = Vec3::from_array(*size);
                Ok(self.build(
                    view,
                    anchor_offset(size_v, self.anchor),
                    size_v + anchor_offset(size_v, self.anchor),
                    vec![(
                        anchor_offset(size_v, self.anchor),
                        anchor_offset(size_v, self.anchor) + size_v,
                        8,
                        12,
                    )],
                    Vec3::ONE,
                    None,
                    format!("box:{}", bits3(*size)),
                ))
            }
            SubjectShape::Glb { fallback_size, .. } if view == SubjectView::Simplified => {
                let size = Vec3::from_array(*fallback_size);
                let lo = anchor_offset(size, self.anchor);
                Ok(self.build(
                    view,
                    lo,
                    lo + size,
                    vec![(lo, lo + size, 8, 12)],
                    Vec3::ONE,
                    None,
                    format!("glb-simplified:{}", bits3(*fallback_size)),
                ))
            }
            SubjectShape::Glb { .. } => Err(glb::GlbError::new(
                self.id.clone(),
                glb::SUBJECT_INVALID,
                "la vista detallada de un GLB exige los bytes o la ruta: measure_with_glb / measure_from_path",
            )),
        }
    }

    /// Mide la vista detallada de un sujeto GLB desde sus bytes.
    ///
    /// Regla de ajuste a la caja que sustituye (determinista): escala
    /// anisotrópica por eje `fallback_size / tamaño nativo`, aplicada a
    /// cada punto como `(p − min_nativo) · escala + desplazamiento del
    /// anclaje`. La envolvente ajustada ocupa exactamente la caja de
    /// reserva, así que ID, pose, anclaje y tamaño físico se conservan;
    /// la escala por eje queda registrada en la medida. El GLB viene
    /// en metros (estándar glTF) y no se convierte ninguna unidad.
    /// Todas las primitivas comparten el mismo ajuste afín, así que
    /// sus proporciones relativas y su envolvente conjunta como un
    /// solo sujeto se conservan.
    ///
    /// Un recurso corrupto, externo o sobre presupuesto produce un
    /// [`glb::GlbError`] localizado y ninguna medida: esta función no
    /// escribe nada ni devuelve resultados parciales.
    pub fn measure_with_glb(
        &self,
        bytes: &[u8],
        budget: &glb::GlbBudget,
    ) -> Result<SubjectMeasure, glb::GlbError> {
        self.validate()?;
        let (path, fallback_size) = match &self.shape {
            SubjectShape::Glb {
                path,
                fallback_size,
            } => (path.clone(), *fallback_size),
            SubjectShape::Box { .. } => {
                return Err(glb::GlbError::new(
                    self.id.clone(),
                    glb::SUBJECT_INVALID,
                    "measure_with_glb sobre un sujeto caja: sobran los bytes del recurso",
                ));
            }
        };
        let geometry = glb::load_glb_bytes(&self.id, &path, bytes, budget)?;
        let native_size = geometry.size();
        if !(native_size.x > 0.0 && native_size.y > 0.0 && native_size.z > 0.0) {
            return Err(glb::GlbError::new(
                self.id.clone(),
                glb::GLB_UNSUPPORTED,
                "envolvente nativa degenerada (tamaño cero en algún eje)",
            ));
        }
        let fallback = Vec3::from_array(fallback_size);
        let scale = fallback / native_size;
        let offset = anchor_offset(fallback, self.anchor);
        let fit = |p: Vec3| (p - geometry.min) * scale + offset;
        let primitives: Vec<(Vec3, Vec3, usize, usize)> = geometry
            .primitives
            .iter()
            .map(|p| (fit(p.min), fit(p.max), p.vertices, p.triangles))
            .collect();
        let shape_fp = format!(
            "glb:{}:{}:{}:{}:{}:{}:{}",
            path,
            bits3(fallback_size),
            geometry.resource.hash,
            geometry.resource.bytes,
            bits3(geometry.min.to_array()),
            bits3(geometry.max.to_array()),
            geometry.vertices
        );
        Ok(self.build(
            SubjectView::Detailed,
            fit(geometry.min),
            fit(geometry.max),
            primitives,
            scale,
            Some(geometry.resource),
            shape_fp,
        ))
    }

    /// Mide un sujeto GLB leyendo su fichero local declarado.
    ///
    /// En la vista simplificada no se toca el disco (la caja de reserva
    /// basta); en la detallada cualquier fallo de lectura o de
    /// importación es un error localizado sin salida parcial.
    pub fn measure_from_path(
        &self,
        view: SubjectView,
        budget: &glb::GlbBudget,
    ) -> Result<SubjectMeasure, glb::GlbError> {
        if view == SubjectView::Simplified {
            return self.measure(view);
        }
        self.validate()?;
        let path = match &self.shape {
            SubjectShape::Glb { path, .. } => path.clone(),
            SubjectShape::Box { .. } => return self.measure(view),
        };
        let bytes = std::fs::read(&path).map_err(|e| {
            glb::GlbError::new(
                self.id.clone(),
                glb::GLB_IO,
                format!("no se puede leer el recurso local {path}: {e}"),
            )
        })?;
        self.measure_with_glb(&bytes, budget)
    }

    /// Aplica pose y anclaje a una envolvente local y sus primitivas.
    #[allow(clippy::too_many_arguments)]
    fn build(
        &self,
        view: SubjectView,
        local_min: Vec3,
        local_max: Vec3,
        primitives_local: Vec<(Vec3, Vec3, usize, usize)>,
        scale: Vec3,
        resource: Option<glb::ResourceRef>,
        shape_fp: String,
    ) -> SubjectMeasure {
        let rotation = Quat::from_euler(
            glam::EulerRot::XYZ,
            self.rotation[0],
            self.rotation[1],
            self.rotation[2],
        );
        let origin = Vec3::from_array(self.position);
        let to_world = |p: Vec3| rotation * p + origin;
        let corners = box_corners(local_min, local_max);
        let obb_corners: [[f32; 3]; 8] = std::array::from_fn(|i| to_world(corners[i]).to_array());
        let mut world_min = Vec3::splat(f32::INFINITY);
        let mut world_max = Vec3::splat(f32::NEG_INFINITY);
        for c in &obb_corners {
            let v = Vec3::from_array(*c);
            world_min = world_min.min(v);
            world_max = world_max.max(v);
        }
        let mut primitives = Vec::with_capacity(primitives_local.len());
        let mut vertices = 0usize;
        let mut triangles = 0usize;
        for (lo, hi, verts, tris) in &primitives_local {
            let mut pmin = Vec3::splat(f32::INFINITY);
            let mut pmax = Vec3::splat(f32::NEG_INFINITY);
            for c in box_corners(*lo, *hi) {
                let v = to_world(c);
                pmin = pmin.min(v);
                pmax = pmax.max(v);
            }
            primitives.push(PrimitiveMeasure {
                min: pmin.to_array(),
                max: pmax.to_array(),
                vertices: *verts,
                triangles: *tris,
            });
            vertices += verts;
            triangles += tris;
        }
        let mut hasher = blake3::Hasher::new();
        for line in [
            "sai026:subject-measure:v1".to_string(),
            format!("id:{}", self.id),
            format!("view:{}", view.nombre()),
            format!("anchor:{:?}", self.anchor),
            format!("position:{}", bits3(self.position)),
            format!("rotation:{}", bits3(self.rotation)),
            format!("shape:{shape_fp}"),
        ] {
            hasher.update(line.as_bytes());
            hasher.update(b"\n");
        }
        SubjectMeasure {
            id: self.id.clone(),
            view: view.nombre(),
            anchor: self.anchor,
            position: self.position,
            rotation: self.rotation,
            local_min: local_min.to_array(),
            local_max: local_max.to_array(),
            world_min: world_min.to_array(),
            world_max: world_max.to_array(),
            footprint_min: [world_min.x, world_min.z],
            footprint_max: [world_max.x, world_max.z],
            obb_corners,
            scale: scale.to_array(),
            primitives,
            vertices,
            triangles,
            resource,
            fingerprint: hasher.finalize().to_hex().to_string(),
        }
    }
}

#[cfg(test)]
mod subject_tests {
    use super::glb::{self, GlbBudget};
    use super::*;
    use std::f32::consts::FRAC_PI_2;

    /// Carro GLB mínimo: carrocería y cabina como dos primitivas en un
    /// nativo de 4.0 × 1.0 × 2.0 m (distinto aspecto que la caja).
    /// Unidades v1 (SAI-043): cm declarados ↔ metros del mundo, en
    /// los límites del carril de cámara de Puerto (0..=900 cm).
    #[test]
    fn centimetros_y_metros_en_los_limites() {
        assert_eq!(Centimeter(0).to_meters(), 0.0);
        assert!((Centimeter(1).to_meters() - 0.01).abs() < 1e-6);
        assert_eq!(Centimeter(200).to_meters(), 2.0);
        assert_eq!(Centimeter(550).to_meters(), 5.5);
        assert_eq!(Centimeter(900).to_meters(), 9.0);
        assert_eq!(Meter::from_centimeters(Centimeter(550)), Meter(5.5));
        assert_eq!(Meter(5.5).to_centimeters(), Centimeter(550));
        assert_eq!(Centimeter::from_meters(0.0), Centimeter(0));
        assert_eq!(Centimeter::from_meters(-3.25), Centimeter(0));
        for cm in 0..=900u32 {
            assert_eq!(
                Centimeter::from_meters(Centimeter(cm).to_meters()),
                Centimeter(cm),
                "ida y vuelta de {cm} cm"
            );
        }
    }

    fn carro_glb() -> Vec<u8> {
        glb::write_test_glb(
            &[
                ([-2.0, 0.0, -1.0], [2.0, 0.6, 1.0]),
                ([-1.0, 0.6, -0.8], [1.0, 1.0, 0.8]),
            ],
            &[[0.0; 3], [0.0; 3]],
            &|_| {},
        )
    }

    fn carro_declarado() -> Subject {
        serde_json::from_str(
            r#"{
              "id": "carro",
              "shape": { "glb": { "path": "carro.glb", "fallback_size": [2.4, 1.4, 1.6] } },
              "position": [-11, 0, 0],
              "anchor": "bottom"
            }"#,
        )
        .unwrap()
    }

    fn cerca(a: [f32; 3], b: [f32; 3]) {
        let d = Vec3::from_array(a).distance(Vec3::from_array(b));
        assert!(d < 1e-4, "{a:?} lejos de {b:?} (d={d})");
    }

    #[test]
    fn ac1_sustituir_la_caja_conserva_id_anclaje_escala_y_recurso() {
        let sujeto = carro_declarado();
        let bytes = carro_glb();
        let m = sujeto
            .measure_with_glb(&bytes, &GlbBudget::default())
            .unwrap();
        assert_eq!(m.id, "carro");
        assert_eq!(m.anchor, Anchor::Bottom);
        // Base en la posición declarada y tamaño físico exacto de la caja.
        cerca(m.world_min, [-12.2, 0.0, -0.8]);
        cerca(m.world_max, [-9.8, 1.4, 0.8]);
        assert_eq!(m.footprint_min, [-12.2, -0.8]);
        assert_eq!(m.footprint_max, [-9.8, 0.8]);
        // Un solo sujeto, dos primitivas, recurso identificado por contenido.
        assert_eq!(m.primitives.len(), 2);
        assert_eq!(m.vertices, 16);
        assert_eq!(m.triangles, 24);
        let recurso = m.resource.as_ref().unwrap();
        assert_eq!(recurso.path, "carro.glb");
        assert_eq!(recurso.hash, glb::content_hash(&bytes));
        // Ajuste anisotrópico registrado: 2.4/4, 1.4/1, 1.6/2.
        cerca(m.scale, [0.6, 1.4, 0.8]);
        // La cabina está sobre la carrocería: silueta interna distinta
        // de la caja única, con la misma envolvente exterior. La cabina
        // es la primitiva alta (el orden de recorrido no es el declarado).
        let cabina = m
            .primitives
            .iter()
            .max_by(|a, b| a.min[1].partial_cmp(&b.min[1]).unwrap())
            .unwrap();
        cerca(cabina.min, [-11.6, 0.84, -0.64]);
        cerca(cabina.max, [-10.4, 1.4, 0.64]);
        assert_eq!(m.obb_corners.len(), 8);
    }

    #[test]
    fn ac2_vista_simplificada_recupera_la_caja_con_la_misma_pose() {
        let sujeto = carro_declarado();
        let bytes = carro_glb();
        let detallada = sujeto
            .measure_with_glb(&bytes, &GlbBudget::default())
            .unwrap();
        let simple = sujeto.measure(SubjectView::Simplified).unwrap();
        // Misma pose en ambas vistas: cambiar de vista no mueve al carro.
        assert_eq!(simple.position, detallada.position);
        assert_eq!(simple.rotation, detallada.rotation);
        assert_eq!(sujeto.anchor_point(), Vec3::from_array(detallada.position));
        // Misma envolvente exterior (la escala física conservada) pero
        // una sola primitiva y sin recurso: la caja histórica.
        cerca(simple.world_min, detallada.world_min);
        cerca(simple.world_max, detallada.world_max);
        assert_eq!(simple.primitives.len(), 1);
        assert!(simple.resource.is_none());
        assert!(detallada.resource.is_some());
        assert_ne!(simple.fingerprint, detallada.fingerprint);
    }

    #[test]
    fn ac2_rotado_ambas_vistas_giran_juntas() {
        let mut sujeto = carro_declarado();
        sujeto.rotation = [0.0, FRAC_PI_2, 0.0];
        let bytes = carro_glb();
        let detallada = sujeto
            .measure_with_glb(&bytes, &GlbBudget::default())
            .unwrap();
        let simple = sujeto.measure(SubjectView::Simplified).unwrap();
        // Con yaw de 90° la huella intercambia los ejes en ambas vistas.
        for m in [&detallada, &simple] {
            let ancho_x = m.footprint_max[0] - m.footprint_min[0];
            let ancho_z = m.footprint_max[1] - m.footprint_min[1];
            assert!((ancho_x - 1.6).abs() < 1e-4, "ancho X {ancho_x}");
            assert!((ancho_z - 2.4).abs() < 1e-4, "ancho Z {ancho_z}");
        }
        assert_eq!(detallada.position, simple.position);
    }

    #[test]
    fn ac2_bytes_distinos_con_el_mismo_nombre_huella_distinta() {
        let sujeto = carro_declarado();
        let budget = GlbBudget::default();
        let a = sujeto.measure_with_glb(&carro_glb(), &budget).unwrap();
        let b = sujeto.measure_with_glb(&carro_glb(), &budget).unwrap();
        assert_eq!(a.fingerprint, b.fingerprint, "mismos bytes, misma huella");
        // Variante: cabina más alta, mismo nombre declarado.
        let variante = glb::write_test_glb(
            &[
                ([-2.0, 0.0, -1.0], [2.0, 0.6, 1.0]),
                ([-1.0, 0.6, -0.8], [1.0, 1.6, 0.8]),
            ],
            &[[0.0; 3], [0.0; 3]],
            &|_| {},
        );
        let c = sujeto.measure_with_glb(&variante, &budget).unwrap();
        assert_ne!(c.resource.unwrap().hash, a.resource.clone().unwrap().hash);
        assert_ne!(
            c.fingerprint, a.fingerprint,
            "bytes nuevos invalidan la huella"
        );
        // La vista simplificada no depende del contenido: misma huella
        // aunque cambie la ruta declarada del recurso.
        let mut otro = carro_declarado();
        otro.shape = SubjectShape::Glb {
            path: "otro.glb".into(),
            fallback_size: [2.4, 1.4, 1.6],
        };
        assert_eq!(
            otro.measure(SubjectView::Simplified).unwrap().fingerprint,
            sujeto.measure(SubjectView::Simplified).unwrap().fingerprint
        );
    }

    #[test]
    fn ac3_errores_localizados_sin_salida_aprobada() {
        let sujeto = carro_declarado();
        let budget = GlbBudget::default();
        let corrupto = sujeto
            .measure_with_glb(b"esto no es un glb", &budget)
            .unwrap_err();
        assert_eq!(corrupto.subject, "carro");
        assert_eq!(corrupto.code, glb::GLB_CORRUPT);
        assert!(corrupto.to_string().contains("carro"));

        let externo =
            glb::write_test_glb(&[([-1.0, 0.0, -1.0], [1.0, 1.0, 1.0])], &[[0.0; 3]], &|j| {
                j["buffers"][0]["uri"] = serde_json::Value::String("externo.bin".into())
            });
        let e = sujeto.measure_with_glb(&externo, &budget).unwrap_err();
        assert_eq!(e.code, glb::GLB_EXTERNAL);
        assert_eq!(e.subject, "carro");

        let mini = GlbBudget {
            max_triangles: 1,
            ..GlbBudget::default()
        };
        let e = sujeto.measure_with_glb(&carro_glb(), &mini).unwrap_err();
        assert_eq!(e.code, glb::GLB_OVER_BUDGET);
        assert_eq!(e.subject, "carro");
    }

    #[test]
    fn ac3_desde_ruta_corrupta_no_crea_ninguna_salida() {
        let dir = std::env::temp_dir().join(format!("sai026-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ruta = dir.join("carro.glb");
        std::fs::write(&ruta, b"basura no glb").unwrap();
        let mut sujeto = carro_declarado();
        sujeto.shape = SubjectShape::Glb {
            path: ruta.to_str().unwrap().into(),
            fallback_size: [2.4, 1.4, 1.6],
        };
        let antes: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        let e = sujeto
            .measure_from_path(SubjectView::Detailed, &GlbBudget::default())
            .unwrap_err();
        assert_eq!(e.code, glb::GLB_CORRUPT);
        assert_eq!(e.subject, "carro");
        let despues: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(antes, despues, "ninguna salida parcial aprobada");
        // La simplificada ni siquiera toca el disco con el recurso corrupto.
        assert!(
            sujeto
                .measure_from_path(SubjectView::Simplified, &GlbBudget::default())
                .is_ok()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sujeto_caja_sigue_midiendo_como_antes() {
        let caja: Subject = serde_json::from_str(
            r#"{ "id": "carro", "shape": { "box": { "size": [2.4, 1.4, 1.6] } },
                 "position": [-11, 0, 0], "anchor": "center" }"#,
        )
        .unwrap();
        let m = caja.measure(SubjectView::Detailed).unwrap();
        cerca(m.world_min, [-12.2, -0.7, -0.8]);
        cerca(m.world_max, [-9.8, 0.7, 0.8]);
        assert_eq!(m.primitives.len(), 1);
        assert!(m.resource.is_none());
    }
}

/// SAI-041: la disposición viaja con la vista construida, para que el
/// color derive sus cotas de la misma fuente que la medición.
#[cfg(test)]
mod layout_tests {
    use super::*;

    #[test]
    fn la_vista_expone_la_disposicion_con_la_que_se_mide() {
        // La disposición de Puerto es la declarada en este módulo.
        let puerto = View::new(72, 120, 24, 500);
        assert_eq!(puerto.layout().pier_lo, LO);
        assert_eq!(puerto.layout().pier_hi, HI);
        assert_eq!(puerto.layout().radius, R);
        // Una disposición a medida llega intacta a la vista: mutar el
        // pilar por la API pública cambia lo que `layout()` devuelve.
        let custom = Layout {
            pier_lo: vec3(-0.45, -0.1, 1.9),
            pier_hi: vec3(0.45, 6.4, 2.8),
            ..Layout::puerto()
        };
        let vista = View::with_layout(72u16, 120u16, 24, 500, custom);
        assert_eq!(vista.layout().pier_lo, custom.pier_lo);
        assert_eq!(vista.layout().pier_hi, custom.pier_hi);
        assert_eq!(vista.layout().radius, custom.radius);
        assert_eq!(vista.layout().drone, custom.drone);
    }
}
