//! Importación local de un único GLB autocontenido (SAI-026) con
//! extensión de pose articulada (SAI-027).
//!
//! Alcance cerrado del encargo: un solo `.glb` binario, con sus buffers
//! embebidos en el chunk BIN, varias primitivas opacas en triángulos y
//! anclaje en la base. SAI-027 añade pieles (skins) con articulaciones
//! y UN clip muestreado a la vez ([`GlbGeometry::pose_at`]): subconjunto
//! explícito de interpolación `LINEAR` y `STEP` sobre rutas
//! `translation`/`rotation`/`scale`; `CUBICSPLINE`, la ruta `weights`
//! (morph targets) y las rotaciones no `F32` se guardan como canales no
//! admitidos y solo fallan al muestrear ESE clip, nunca certifican la
//! pose de reposo como pose del instante. Quedan fuera, con error
//! localizado: cualquier recurso externo (buffer o imagen con `uri`,
//! incluido otro `.gltf`), las primitivas no opacas o no triangulares,
//! el morphing sobre primitivas con piel y cualquier presupuesto
//! (geometría o de clip) excedido. Nunca se descarga nada: la única
//! entrada es un fichero local leído por quien llama o los bytes ya en
//! memoria.
//!
//! El presupuesto se aplica en dos tiempos, antes de medir: primero una
//! pasada sobre la cabecera GLB y el JSON declarado (conteos de
//! primitivas, vértices y triángulos, referencias externas) y después,
//! ya con el documento parseado, una comprobación de lo realmente leído.
//! Un recurso rechazado no produce geometría parcial: la función
//! devuelve `Err` y ningún resultado.
//!
//! Unidades: glTF declara metros y eje Y hacia arriba, igual que el
//! mundo de Saiakera ([`crate::scene`]); no hay conversión de ejes ni de
//! unidades entre el recurso y el sujeto.

use glam::{Mat4, Quat, Vec3};
use serde_json::Value;
use std::fmt;

/// Presupuesto de geometría de un recurso importado. Se comprueba sobre
/// lo declarado en el JSON antes de leer posiciones (ver el módulo).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GlbBudget {
    /// Primitivas (mesh/primitive) como máximo en todo el recurso.
    pub max_primitives: usize,
    /// Vértices POSITION sumados de todas las primitivas.
    pub max_vertices: usize,
    /// Triángulos (índices/3, o vértices/3 si no hay índices).
    pub max_triangles: usize,
    /// Tamaño del fichero GLB en bytes.
    pub max_bytes: usize,
    /// Canales de animación sumados de todos los clips (SAI-027).
    pub max_animation_channels: usize,
    /// Keyframes sumados: por cada canal, el `count` del accesor de
    /// entrada (tiempos) de su sampler (SAI-027). Un clip enorme se
    /// rechaza sobre lo declarado, antes de leer ningún valor.
    pub max_animation_keys: usize,
}

impl Default for GlbBudget {
    fn default() -> Self {
        Self {
            max_primitives: 64,
            max_vertices: 200_000,
            max_triangles: 200_000,
            max_bytes: 64 * 1024 * 1024,
            max_animation_channels: 512,
            max_animation_keys: 100_000,
        }
    }
}

/// Código estable de un rechazo de importación.
pub const GLB_CORRUPT: &str = "glb_corrupt";
/// El recurso referencia algo externo (buffer/imagen con `uri`).
pub const GLB_EXTERNAL: &str = "glb_external_resource";
/// El presupuesto de geometría declarado o leído se excedió.
pub const GLB_OVER_BUDGET: &str = "glb_over_budget";
/// Geometría válida como GLB pero fuera del alcance rígido/opaco.
pub const GLB_UNSUPPORTED: &str = "glb_unsupported";
/// No se pudo leer el fichero local.
pub const GLB_IO: &str = "glb_io";
/// La declaración del sujeto no es válida.
pub const SUBJECT_INVALID: &str = "subject_invalid";

/// Error localizado de importación: nombra al sujeto y la causa.
///
/// Nunca acompaña a una salida parcial: quien lo recibe no tiene
/// ninguna medida aprobada del sujeto.
#[derive(Clone, Debug)]
pub struct GlbError {
    /// Identificador del sujeto cuyo recurso se rechazó.
    pub subject: String,
    /// Código estable del rechazo.
    pub code: &'static str,
    /// Causa legible, sin interpretar el mensaje.
    pub message: String,
}

impl GlbError {
    /// Construye el rechazo para `subject` con `code` y `message`.
    pub fn new(subject: impl Into<String>, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            subject: subject.into(),
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for GlbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.subject.is_empty() {
            write!(f, "{}: {}", self.code, self.message)
        } else {
            write!(
                f,
                "{}: sujeto {}: {}",
                self.code, self.subject, self.message
            )
        }
    }
}
impl std::error::Error for GlbError {}

/// Identificación del recurso usado: ruta declarada y huella del
/// contenido. Dos ficheros con el mismo nombre y bytes distintos tienen
/// huellas distintas (AC2), así que la medida depende del contenido,
/// no del nombre.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct ResourceRef {
    /// Ruta local declarada en el guion (solo identificación).
    pub path: String,
    /// blake3 hex de los bytes exactos del fichero.
    pub hash: String,
    /// Tamaño del fichero en bytes.
    pub bytes: usize,
}

/// Huella blake3 hex de unos bytes: la misma que usa el resto del
/// producto para revisiones y cachés.
pub fn content_hash(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

/// Una primitiva opaca del recurso, ya en el espacio del recurso
/// (transformación de nodo y padres aplicada).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PrimitiveInfo {
    /// Esquina mínima de la caja envolvente de la primitiva, en metros.
    pub min: Vec3,
    /// Esquina máxima de la misma caja, en metros.
    pub max: Vec3,
    /// Vértices POSITION leídos.
    pub vertices: usize,
    /// Triángulos de la primitiva.
    pub triangles: usize,
}

/// Transformación local en reposo de un nodo: TRS descompuesto o
/// matriz tal cual. Un canal que apunta a un nodo `Matrix` no se puede
/// muestrear (no hay TRS que sobrescribir) y falla al muestrear.
#[derive(Clone, Copy, Debug, PartialEq)]
enum LocalRest {
    Trs {
        translation: Vec3,
        rotation: Quat,
        scale: Vec3,
    },
    Matrix(Mat4),
}

/// Nodo del recurso con su padre en la jerarquía y su transformación
/// local en reposo (SAI-027): lo que el muestreo de pose sobrescribe
/// por canal y compone hacia la raíz sin estado entre llamadas.
#[derive(Clone, Copy, Debug, PartialEq)]
struct NodeRest {
    parent: Option<usize>,
    local: LocalRest,
}

/// Piel leída y validada (SAI-027): articulaciones como índices de nodo
/// en el orden de la lista `joints` (el que indexan `JOINTS_0`) y las
/// inversas de ligadura por articulación; sin accesor de inversas,
/// identidad, como manda glTF.
#[derive(Clone, Debug, PartialEq)]
struct SkinData {
    joints: Vec<usize>,
    inverse_bind: Vec<Mat4>,
}

/// Ruta de destino de un canal de animación.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChannelPath {
    Translation,
    Rotation,
    Scale,
    /// Morph targets: ruta declarada pero fuera del subconjunto.
    Weights,
}

impl ChannelPath {
    fn nombre(self) -> &'static str {
        match self {
            ChannelPath::Translation => "translation",
            ChannelPath::Rotation => "rotation",
            ChannelPath::Scale => "scale",
            ChannelPath::Weights => "weights",
        }
    }
}

/// Interpolación de un sampler: solo `Linear` y `Step` se muestrean.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChannelInterp {
    Linear,
    Step,
    CubicSpline,
}

impl ChannelInterp {
    fn nombre(self) -> &'static str {
        match self {
            ChannelInterp::Linear => "LINEAR",
            ChannelInterp::Step => "STEP",
            ChannelInterp::CubicSpline => "CUBICSPLINE",
        }
    }
}

/// Valor de un keyframe ya leído: vector para traslación/escala,
/// cuaternión crudo `[x, y, z, w]` para rotación (se normaliza al
/// muestrear).
#[derive(Clone, Copy, Debug, PartialEq)]
enum ChannelValue {
    Vector(Vec3),
    Rotation([f32; 4]),
}

/// Canal leído de un clip (SAI-027). Lo estructuralmente ilegible se
/// rechaza al cargar; lo declaradamente no admitido (ruta `weights`,
/// `CUBICSPLINE`, rotación no `F32`) queda en `unsupported` y solo
/// falla al muestrear ese clip: la medida en reposo sigue siendo
/// honesta y ningún instante se certifica por error.
#[derive(Clone, Debug, PartialEq)]
struct ChannelData {
    node: usize,
    path: ChannelPath,
    interpolation: ChannelInterp,
    times: Vec<f32>,
    values: Vec<ChannelValue>,
    unsupported: Option<String>,
}

/// Clip de animación: canales en el orden declarado.
#[derive(Clone, Debug, PartialEq)]
struct ClipData {
    channels: Vec<ChannelData>,
}

/// Vértices ligados de una primitiva (SAI-027): posiciones en el
/// espacio de la malla, nodo de malla y piel si la hay. En rígidas las
/// listas de articulación/peso quedan vacías.
#[derive(Clone, Debug, PartialEq)]
struct PrimitiveData {
    mesh_node: usize,
    skin: Option<usize>,
    positions: Vec<Vec3>,
    joints: Vec<[usize; 4]>,
    weights: Vec<[f32; 4]>,
}

/// Muestra de pose pura en un instante (SAI-027): envolventes posadas,
/// posiciones de articulaciones en el mundo del recurso, posiciones
/// posadas de todos los vértices (en el orden de las primitivas) y
/// huella del contenido posado. Sin estado: dos llamadas con el mismo
/// clip e instante devuelven valores bit a bit idénticos en cualquier
/// orden de consulta.
#[derive(Clone, Debug, PartialEq)]
pub struct PoseSample {
    /// Clip muestreado; `None` es la pose de reposo (solo instante 0).
    pub clip: Option<usize>,
    /// Instante pedido en segundos (el de la llamada, sin recortar).
    pub time: f32,
    /// Envolvente conjunta posada, en metros del recurso.
    pub min: Vec3,
    /// Esquina máxima de la misma envolvente.
    pub max: Vec3,
    /// Envolventes posadas por primitiva, en el orden de lectura.
    pub primitives: Vec<PrimitiveInfo>,
    /// Vértices totales: los mismos que en reposo.
    pub vertices: usize,
    /// Triángulos totales: los mismos que en reposo.
    pub triangles: usize,
    /// Por piel, posición en el mundo de cada articulación (origen del
    /// nodo de la articulación) en el orden de la lista `joints`.
    pub joint_positions: Vec<Vec<Vec3>>,
    /// Posiciones posadas de todos los vértices, concatenadas en el
    /// orden de las primitivas: el marcador de una extremidad es la
    /// posición posada del vértice ligado que la designa.
    pub vertex_positions: Vec<Vec3>,
    /// Huella blake3 del contenido posado: recurso completo, clip,
    /// bits del instante, matrices de articulación y envolventes.
    /// Distinto clip o distinto instante, distinta huella.
    pub content_hash: String,
}

/// Geometría nativa de un GLB autocontenido aceptado: todas sus
/// primitivas medidas como un solo conjunto, en metros del recurso.
/// En reposo: con piel, las posiciones ligadas en la pose de ligadura
/// (las articulaciones en su transformación declarada).
#[derive(Clone, Debug, PartialEq)]
pub struct GlbGeometry {
    /// Recurso identificado (ruta + huella de contenido).
    pub resource: ResourceRef,
    /// Esquina mínima de la envolvente conjunta, en metros.
    pub min: Vec3,
    /// Esquina máxima de la envolvente conjunta, en metros.
    pub max: Vec3,
    /// Primitivas opacas del recurso, en el orden leído.
    pub primitives: Vec<PrimitiveInfo>,
    /// Vértices POSITION totales leídos.
    pub vertices: usize,
    /// Triángulos totales leídos.
    pub triangles: usize,
    /// Sujeto al que se atribuyen los errores de pose posteriores.
    subject: String,
    /// Jerarquía completa del documento (padre y reposo por nodo).
    nodes: Vec<NodeRest>,
    /// Pieles en el orden declarado.
    skins: Vec<SkinData>,
    /// Clips en el orden declarado.
    animations: Vec<ClipData>,
    /// Vértices ligados, paralelo a `primitives`.
    primitive_data: Vec<PrimitiveData>,
}

impl GlbGeometry {
    /// Tamaño de la envolvente conjunta por eje, en metros.
    pub fn size(&self) -> Vec3 {
        self.max - self.min
    }

    /// Identificación corta del recurso para mensajes de pose.
    fn recurso(&self) -> String {
        format!(
            "recurso {} (hash {})",
            self.resource.path,
            &self.resource.hash[..12]
        )
    }

    /// Muestrea la pose del recurso en un instante (SAI-027).
    ///
    /// Pura y sin memoria entre llamadas: saltar, rebobinar o
    /// reproducir hasta el mismo instante devuelve la misma muestra
    /// bit a bit. `clip: None` es el reposo y solo certifica `t == 0`:
    /// pedir `t > 0` sin clip es error, jamás la pose de reposo
    /// disfrazada de pose del instante. Con clip, los instantes fuera
    /// del rango de cada canal se recortan al primer/último keyframe
    /// (comportamiento glTF) y cada canal no admitido de ESE clip
    /// (ruta `weights`, `CUBICSPLINE`, rotación no `F32`, canal
    /// duplicado, nodo `Matrix` animado) es un error que nombra al
    /// recurso y al canal exacto.
    pub fn pose_at(&self, clip: Option<usize>, time: f32) -> Result<PoseSample, GlbError> {
        let unsupported = |m: String| GlbError::new(&self.subject, GLB_UNSUPPORTED, m);
        let corrupt = |m: String| GlbError::new(&self.subject, GLB_CORRUPT, m);
        if !time.is_finite() {
            return Err(corrupt(format!(
                "{}: instante de pose no finito ({time})",
                self.recurso()
            )));
        }
        let mut overrides: std::collections::HashMap<usize, TrsOverride> =
            std::collections::HashMap::new();
        match clip {
            None => {
                if time != 0.0 {
                    return Err(unsupported(format!(
                        "{}: sin clip solo se certifica la pose de reposo en t=0; el instante {time} exige un clip",
                        self.recurso()
                    )));
                }
            }
            Some(ci) => {
                let Some(clip_data) = self.animations.get(ci) else {
                    return Err(unsupported(format!(
                        "{}: no declara el clip {ci} (tiene {} clips)",
                        self.recurso(),
                        self.animations.len()
                    )));
                };
                let mut seen: std::collections::HashSet<(usize, &'static str)> =
                    std::collections::HashSet::new();
                for (hi, channel) in clip_data.channels.iter().enumerate() {
                    let donde = format!("animations[{ci}].channels[{hi}]");
                    if channel.path == ChannelPath::Weights {
                        return Err(unsupported(format!(
                            "{}: {donde} (nodo {}) declara la ruta weights (morph targets); fuera del subconjunto admitido (translation/rotation/scale)",
                            self.recurso(),
                            channel.node
                        )));
                    }
                    if let Some(reason) = &channel.unsupported {
                        return Err(unsupported(format!(
                            "{}: {donde} (nodo {}, ruta {}): {reason}",
                            self.recurso(),
                            channel.node,
                            channel.path.nombre()
                        )));
                    }
                    if channel.interpolation == ChannelInterp::CubicSpline {
                        return Err(unsupported(format!(
                            "{}: {donde} (nodo {}, ruta {}) declara interpolación CUBICSPLINE; solo se admiten LINEAR y STEP",
                            self.recurso(),
                            channel.node,
                            channel.path.nombre()
                        )));
                    }
                    if matches!(self.nodes[channel.node].local, LocalRest::Matrix(_)) {
                        return Err(unsupported(format!(
                            "{}: {donde} anima el nodo {} (ruta {}), declarado con matriz en vez de TRS; fuera del subconjunto admitido",
                            self.recurso(),
                            channel.node,
                            channel.path.nombre()
                        )));
                    }
                    if !seen.insert((channel.node, channel.path.nombre())) {
                        return Err(unsupported(format!(
                            "{}: {donde} repite el destino nodo {} ruta {}; dos canales en el mismo clip no pueden escribir la misma propiedad",
                            self.recurso(),
                            channel.node,
                            channel.path.nombre()
                        )));
                    }
                    let value = self.sample_channel(ci, hi, channel, time)?;
                    let slot = overrides.entry(channel.node).or_default();
                    match (channel.path, value) {
                        (ChannelPath::Translation, ChannelValue::Vector(v)) => {
                            slot.translation = Some(v);
                        }
                        (ChannelPath::Scale, ChannelValue::Vector(v)) => {
                            slot.scale = Some(v);
                        }
                        (ChannelPath::Rotation, ChannelValue::Rotation(q)) => {
                            slot.rotation =
                                Some(Quat::from_xyzw(q[0], q[1], q[2], q[3]).normalize());
                        }
                        _ => {
                            return Err(corrupt(format!(
                                "{}: {donde} produjo un valor de tipo inesperado",
                                self.recurso()
                            )));
                        }
                    }
                }
            }
        }
        let worlds = compute_worlds(&self.subject, &self.nodes, &overrides)?;
        let skins_mats = skin_matrices(&self.skins, &worlds);
        let joint_positions: Vec<Vec<Vec3>> = self
            .skins
            .iter()
            .map(|skin| {
                skin.joints
                    .iter()
                    .map(|&joint| worlds[joint].transform_point3(Vec3::ZERO))
                    .collect()
            })
            .collect();
        let mut vertex_positions: Vec<Vec3> =
            Vec::with_capacity(self.primitive_data.iter().map(|p| p.positions.len()).sum());
        let mut primitives = Vec::with_capacity(self.primitive_data.len());
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for (data, rest) in self.primitive_data.iter().zip(&self.primitives) {
            let posed = posed_positions(data, &worlds, &skins_mats);
            let (mut lo, mut hi) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
            for p in &posed {
                if !p.is_finite() {
                    return Err(corrupt(format!(
                        "{}: posición posada no finita al muestrear la pose",
                        self.recurso()
                    )));
                }
                lo = lo.min(*p);
                hi = hi.max(*p);
            }
            min = min.min(lo);
            max = max.max(hi);
            vertex_positions.extend(posed);
            primitives.push(PrimitiveInfo {
                min: lo,
                max: hi,
                vertices: rest.vertices,
                triangles: rest.triangles,
            });
        }
        // Huella del contenido posado: recurso completo (el hash ya
        // cubre el clip byte a byte), clip, bits del instante,
        // matrices de articulación y envolventes posadas.
        let mut hasher = blake3::Hasher::new();
        let mut push = |bytes: &[u8]| {
            hasher.update(bytes);
            hasher.update(b"\n");
        };
        push(b"sai027:posed-pose:v1");
        push(self.resource.hash.as_bytes());
        push(format!("clip:{clip:?}").as_bytes());
        push(&time.to_bits().to_le_bytes());
        for mats in &skins_mats {
            for mat in mats {
                for v in mat.to_cols_array() {
                    push(&v.to_bits().to_le_bytes());
                }
            }
        }
        for p in &primitives {
            for v in p.min.to_array().into_iter().chain(p.max.to_array()) {
                push(&v.to_bits().to_le_bytes());
            }
        }
        Ok(PoseSample {
            clip,
            time,
            min,
            max,
            primitives,
            vertices: self.vertices,
            triangles: self.triangles,
            joint_positions,
            vertex_positions,
            content_hash: hasher.finalize().to_hex().to_string(),
        })
    }

    /// Valor de un canal en un instante: recorte a los extremos,
    /// `STEP` retiene el keyframe anterior y `LINEAR` interpola
    /// (lerp en TRS, slerp corto en rotación).
    fn sample_channel(
        &self,
        clip_index: usize,
        channel_index: usize,
        channel: &ChannelData,
        time: f32,
    ) -> Result<ChannelValue, GlbError> {
        let corrupt = |m: String| GlbError::new(&self.subject, GLB_CORRUPT, m);
        let donde = format!("animations[{clip_index}].channels[{channel_index}]");
        let times = &channel.times;
        let values = &channel.values;
        let at = |i: usize| -> Result<ChannelValue, GlbError> {
            match values[i] {
                ChannelValue::Vector(v) => Ok(ChannelValue::Vector(v)),
                ChannelValue::Rotation(q) => {
                    let quat = Quat::from_xyzw(q[0], q[1], q[2], q[3]);
                    if quat.length() < 1e-6 || !quat.is_finite() {
                        return Err(corrupt(format!(
                            "{}: {donde} keyframe {i} con rotación degenerada",
                            self.recurso()
                        )));
                    }
                    Ok(ChannelValue::Rotation(quat.normalize().to_array()))
                }
            }
        };
        if time <= times[0] {
            return at(0);
        }
        if time >= *times.last().unwrap() {
            return at(values.len() - 1);
        }
        let next = times.partition_point(|t| *t <= time);
        let i = next - 1;
        if channel.interpolation == ChannelInterp::Step {
            return at(i);
        }
        let span = times[i + 1] - times[i];
        let u = if span > 0.0 {
            (time - times[i]) / span
        } else {
            0.0
        };
        match (values[i], values[i + 1]) {
            (ChannelValue::Vector(a), ChannelValue::Vector(b)) => {
                Ok(ChannelValue::Vector(a.lerp(b, u)))
            }
            (ChannelValue::Rotation(a), ChannelValue::Rotation(b)) => {
                let qa = Quat::from_xyzw(a[0], a[1], a[2], a[3]).normalize();
                let qb = Quat::from_xyzw(b[0], b[1], b[2], b[3]).normalize();
                Ok(ChannelValue::Rotation(slerp(qa, qb, u).to_array()))
            }
            _ => Err(corrupt(format!(
                "{}: {donde} mezcla tipos de valor entre keyframes",
                self.recurso()
            ))),
        }
    }
}

/// Conteos declarados en el JSON, antes de leer ninguna posición.
struct Declared {
    primitives: usize,
    vertices: usize,
    triangles: usize,
    animation_channels: usize,
    animation_keys: usize,
}

fn over(subject: &str, what: &str, have: usize, max: usize) -> GlbError {
    GlbError::new(
        subject,
        GLB_OVER_BUDGET,
        format!("{what} declarados {have} superan el presupuesto de {max}"),
    )
}

/// Extrae y valida el JSON que declara el recurso, sin tocar el BIN.
///
/// Rechaza lo externo y lo que excede el presupuesto usando solo lo
/// declarado: es la primera barrera, anterior a cualquier medición.
fn preflight(subject: &str, bytes: &[u8], budget: &GlbBudget) -> Result<Value, GlbError> {
    let corrupt = |m: String| GlbError::new(subject, GLB_CORRUPT, m);
    if bytes.len() > budget.max_bytes {
        return Err(over(
            subject,
            "bytes del GLB",
            bytes.len(),
            budget.max_bytes,
        ));
    }
    if bytes.len() < 12 || &bytes[0..4] != b"glTF" {
        return Err(corrupt(
            "no es un GLB binario (falta la cabecera glTF); los .gltf de texto no se importan"
                .into(),
        ));
    }
    let version = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
    let total = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
    if version != 2 {
        return Err(corrupt(format!(
            "versión GLB {version} no soportada; se exige la 2"
        )));
    }
    if total != bytes.len() {
        return Err(corrupt(format!(
            "cabecera truncada o con bytes de más: declara {total} y el fichero tiene {}",
            bytes.len()
        )));
    }
    // Primer chunk: debe ser el JSON.
    if bytes.len() < 20 {
        return Err(corrupt("GLB truncado antes del chunk JSON".into()));
    }
    let json_len = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    if &bytes[16..20] != b"JSON" || 20 + json_len > bytes.len() {
        return Err(corrupt(
            "primer chunk ausente o truncado: no es el JSON".into(),
        ));
    }
    let json: Value = serde_json::from_slice(&bytes[20..20 + json_len])
        .map_err(|e| corrupt(format!("JSON del GLB ilegible: {e}")))?;

    // Nada de referencias externas: buffers e imágenes solo embebidos.
    if let Some(buffers) = json.get("buffers").and_then(Value::as_array) {
        for (i, buffer) in buffers.iter().enumerate() {
            if let Some(uri) = buffer.get("uri").and_then(Value::as_str) {
                return Err(GlbError::new(
                    subject,
                    GLB_EXTERNAL,
                    format!(
                        "buffers[{i}] referencia un recurso externo ({uri}); solo se admite el buffer embebido en el BIN"
                    ),
                ));
            }
        }
    }
    if let Some(images) = json.get("images").and_then(Value::as_array) {
        for (i, image) in images.iter().enumerate() {
            if let Some(uri) = image.get("uri").and_then(Value::as_str) {
                return Err(GlbError::new(
                    subject,
                    GLB_EXTERNAL,
                    format!("images[{i}] referencia un recurso externo ({uri})"),
                ));
            }
        }
    }
    // Materiales: solo opacos (sin alphaMode o alphaMode OPAQUE).
    if let Some(materials) = json.get("materials").and_then(Value::as_array) {
        for (i, material) in materials.iter().enumerate() {
            if let Some(mode) = material.get("alphaMode").and_then(Value::as_str)
                && mode != "OPAQUE"
            {
                return Err(GlbError::new(
                    subject,
                    GLB_UNSUPPORTED,
                    format!(
                        "materials[{i}] declara alphaMode {mode}; solo se admiten primitivas opacas"
                    ),
                ));
            }
        }
    }
    Ok(json)
}

/// Cuenta lo declarado: primitivas, vértices POSITION y triángulos.
///
/// Los triángulos salen del accesor de índices (`count / 3`) o, sin
/// índices, del de posiciones. Un conteo ausente o no entero es un GLB
/// corrupto, no un cero silencioso.
fn declared_counts(subject: &str, json: &Value) -> Result<Declared, GlbError> {
    let corrupt = |m: String| GlbError::new(subject, GLB_CORRUPT, m);
    let accessors = json
        .get("accessors")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let count_of = |index: u64| -> Result<usize, GlbError> {
        accessors
            .get(index as usize)
            .and_then(|a| a.get("count"))
            .and_then(Value::as_u64)
            .map(|c| c as usize)
            .ok_or_else(|| corrupt(format!("accessors[{index}].count ausente o no entero")))
    };
    let mut declared = Declared {
        primitives: 0,
        vertices: 0,
        triangles: 0,
        animation_channels: 0,
        animation_keys: 0,
    };
    if let Some(meshes) = json.get("meshes").and_then(Value::as_array) {
        for mesh in meshes {
            let Some(primitives) = mesh.get("primitives").and_then(Value::as_array) else {
                continue;
            };
            for primitive in primitives {
                declared.primitives += 1;
                if let Some(mode) = primitive.get("mode").and_then(Value::as_u64)
                    && mode != 4
                {
                    return Err(GlbError::new(
                        subject,
                        GLB_UNSUPPORTED,
                        format!("primitiva con mode {mode}; solo se admiten triángulos (mode 4)"),
                    ));
                }
                let Some(positions) = primitive
                    .get("attributes")
                    .and_then(|a| a.get("POSITION"))
                    .and_then(Value::as_u64)
                else {
                    return Err(corrupt("primitiva sin atributo POSITION declarado".into()));
                };
                let vertices = count_of(positions)?;
                declared.vertices += vertices;
                let triangles = match primitive.get("indices").and_then(Value::as_u64) {
                    Some(indices) => count_of(indices)? / 3,
                    None => vertices / 3,
                };
                declared.triangles += triangles;
            }
        }
    }
    // SAI-027: canales y keyframes declarados, solo con el JSON. Los
    // keyframes se cuentan por canal (el `count` del accesor de
    // tiempos de su sampler); un canal sin sampler o sampler sin
    // entrada es corrupto, no cero silencioso.
    if let Some(animations) = json.get("animations").and_then(Value::as_array) {
        for animation in animations {
            let samplers = animation
                .get("samplers")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if let Some(channels) = animation.get("channels").and_then(Value::as_array) {
                for channel in channels {
                    declared.animation_channels += 1;
                    let Some(sampler_index) = channel.get("sampler").and_then(Value::as_u64) else {
                        return Err(corrupt("canal de animación sin sampler declarado".into()));
                    };
                    let Some(input) = samplers
                        .get(sampler_index as usize)
                        .and_then(|s| s.get("input"))
                        .and_then(Value::as_u64)
                    else {
                        return Err(corrupt(format!(
                            "sampler {sampler_index} de animación sin entrada (input) declarada"
                        )));
                    };
                    declared.animation_keys += count_of(input)?;
                }
            }
        }
    }
    Ok(declared)
}

/// Aplica el presupuesto a lo declarado, antes de cargar el documento.
fn check_budget(subject: &str, declared: &Declared, budget: &GlbBudget) -> Result<(), GlbError> {
    if declared.primitives > budget.max_primitives {
        return Err(over(
            subject,
            "primitivas",
            declared.primitives,
            budget.max_primitives,
        ));
    }
    if declared.vertices > budget.max_vertices {
        return Err(over(
            subject,
            "vértices",
            declared.vertices,
            budget.max_vertices,
        ));
    }
    if declared.triangles > budget.max_triangles {
        return Err(over(
            subject,
            "triángulos",
            declared.triangles,
            budget.max_triangles,
        ));
    }
    if declared.animation_channels > budget.max_animation_channels {
        return Err(over(
            subject,
            "canales de animación",
            declared.animation_channels,
            budget.max_animation_channels,
        ));
    }
    if declared.animation_keys > budget.max_animation_keys {
        return Err(over(
            subject,
            "keyframes de animación",
            declared.animation_keys,
            budget.max_animation_keys,
        ));
    }
    Ok(())
}

/// Matriz del crate `gltf` como [`Mat4`] de glam (misma conversión que
/// usaba la medición rígida de SAI-026 para las matrices de nodo).
fn mat4_from_crate(m: [[f32; 4]; 4]) -> Mat4 {
    let flat: [f32; 16] = std::array::from_fn(|i| m[i / 4][i % 4]);
    Mat4::from_cols_array(&flat)
}

/// Transformación local en reposo de un nodo del documento.
fn local_rest_of(node: &gltf::scene::Node<'_>) -> LocalRest {
    match node.transform() {
        gltf::scene::Transform::Matrix { matrix } => LocalRest::Matrix(mat4_from_crate(matrix)),
        gltf::scene::Transform::Decomposed {
            translation,
            rotation,
            scale,
        } => LocalRest::Trs {
            translation: Vec3::from_array(translation),
            rotation: Quat::from_xyzw(rotation[0], rotation[1], rotation[2], rotation[3]),
            scale: Vec3::from_array(scale),
        },
    }
}

/// Lee y valida las pieles del documento (conteos, inversas finitas).
fn parse_skins<'s, F>(
    subject: &str,
    document: &gltf::Document,
    get_buffer: &F,
) -> Result<Vec<SkinData>, GlbError>
where
    F: Clone + Fn(gltf::Buffer<'_>) -> Option<&'s [u8]>,
{
    let corrupt = |m: String| GlbError::new(subject, GLB_CORRUPT, m);
    let mut skins = Vec::new();
    for (i, skin) in document.skins().enumerate() {
        let joints: Vec<usize> = skin.joints().map(|n| n.index()).collect();
        if joints.is_empty() {
            return Err(corrupt(format!("skins[{i}] no declara articulaciones")));
        }
        let inverse_bind = match skin.inverse_bind_matrices() {
            None => vec![Mat4::IDENTITY; joints.len()],
            Some(accessor) => {
                let Some(iter) =
                    gltf::accessor::Iter::<[[f32; 4]; 4]>::new(accessor, get_buffer.clone())
                else {
                    return Err(corrupt(format!(
                        "skins[{i}]: inversas de ligadura ilegibles en el buffer embebido"
                    )));
                };
                let mats: Vec<Mat4> = iter
                    .map(|m| {
                        let mat = mat4_from_crate(m);
                        if mat.to_cols_array().iter().all(|v| v.is_finite()) {
                            Ok(mat)
                        } else {
                            Err(corrupt(format!(
                                "skins[{i}]: inversa de ligadura no finita"
                            )))
                        }
                    })
                    .collect::<Result<_, _>>()?;
                if mats.len() != joints.len() {
                    return Err(corrupt(format!(
                        "skins[{i}] declara {} articulaciones pero {} inversas de ligadura",
                        joints.len(),
                        mats.len()
                    )));
                }
                mats
            }
        };
        skins.push(SkinData {
            joints,
            inverse_bind,
        });
    }
    Ok(skins)
}

/// Lee los clips del documento: lo ilegible o incoherente se rechaza
/// aquí; lo no admitido (ruta, interpolación, codificación) se guarda
/// marcado en el canal para fallar solo al muestrear ese clip.
fn parse_animations<'s, F>(
    subject: &str,
    document: &gltf::Document,
    get_buffer: &F,
) -> Result<Vec<ClipData>, GlbError>
where
    F: Clone + Fn(gltf::Buffer<'_>) -> Option<&'s [u8]>,
{
    let corrupt = |m: String| GlbError::new(subject, GLB_CORRUPT, m);
    let mut animations = Vec::new();
    for (ci, animation) in document.animations().enumerate() {
        let mut channels = Vec::new();
        for (hi, channel) in animation.channels().enumerate() {
            let donde = format!("animations[{ci}].channels[{hi}]");
            let target = channel.target();
            let path = match target.property() {
                gltf::animation::Property::Translation => ChannelPath::Translation,
                gltf::animation::Property::Rotation => ChannelPath::Rotation,
                gltf::animation::Property::Scale => ChannelPath::Scale,
                gltf::animation::Property::MorphTargetWeights => ChannelPath::Weights,
            };
            let sampler = channel.sampler();
            let interpolation = match sampler.interpolation() {
                gltf::animation::Interpolation::Linear => ChannelInterp::Linear,
                gltf::animation::Interpolation::Step => ChannelInterp::Step,
                gltf::animation::Interpolation::CubicSpline => ChannelInterp::CubicSpline,
            };
            let reader = channel.reader(get_buffer.clone());
            let Some(inputs) = reader.read_inputs() else {
                return Err(corrupt(format!(
                    "{donde}: tiempos de animación ilegibles en el buffer embebido"
                )));
            };
            let times: Vec<f32> = inputs.collect();
            if times.is_empty() || times.iter().any(|t| !t.is_finite()) {
                return Err(corrupt(format!(
                    "{donde}: tiempos de animación vacíos o no finitos"
                )));
            }
            if times.windows(2).any(|w| w[1] <= w[0]) {
                return Err(corrupt(format!(
                    "{donde}: los tiempos no crecen de forma estricta"
                )));
            }
            let expected = if interpolation == ChannelInterp::CubicSpline {
                times.len() * 3
            } else {
                times.len()
            };
            if sampler.output().count() != expected {
                return Err(corrupt(format!(
                    "{donde}: declara {} salidas para {} tiempos con interpolación {}",
                    sampler.output().count(),
                    times.len(),
                    interpolation.nombre()
                )));
            }
            let mut values = Vec::new();
            let mut unsupported = None;
            match path {
                ChannelPath::Weights => {
                    unsupported = Some(
                        "la ruta weights (morph targets) está fuera del subconjunto admitido"
                            .to_string(),
                    );
                }
                ChannelPath::Translation | ChannelPath::Scale => {
                    let Some(outputs) = reader.read_outputs() else {
                        return Err(corrupt(format!(
                            "{donde}: salidas de animación ilegibles en el buffer embebido"
                        )));
                    };
                    let iter = match outputs {
                        gltf::animation::util::ReadOutputs::Translations(it) => Some(it),
                        gltf::animation::util::ReadOutputs::Scales(it) => Some(it),
                        _ => None,
                    };
                    let Some(iter) = iter else {
                        return Err(corrupt(format!(
                            "{donde}: salidas de animación de tipo inesperado"
                        )));
                    };
                    for v in iter {
                        let vec = Vec3::from_array(v);
                        if !vec.is_finite() {
                            return Err(corrupt(format!("{donde}: salida de animación no finita")));
                        }
                        values.push(ChannelValue::Vector(vec));
                    }
                }
                ChannelPath::Rotation => {
                    let Some(outputs) = reader.read_outputs() else {
                        return Err(corrupt(format!(
                            "{donde}: rotaciones ilegibles en el buffer embebido"
                        )));
                    };
                    match outputs {
                        gltf::animation::util::ReadOutputs::Rotations(
                            gltf::animation::util::Rotations::F32(it),
                        ) => {
                            for q in it {
                                if !q.iter().all(|v| v.is_finite()) {
                                    return Err(corrupt(format!(
                                        "{donde}: rotación no finita en el recurso"
                                    )));
                                }
                                let norm = Quat::from_xyzw(q[0], q[1], q[2], q[3]).length();
                                if norm < 1e-6 {
                                    return Err(corrupt(format!(
                                        "{donde}: rotación de norma cero en el recurso"
                                    )));
                                }
                                values.push(ChannelValue::Rotation(q));
                            }
                        }
                        _ => {
                            unsupported = Some(
                                "las rotaciones con codificación distinta de F32 están fuera del subconjunto admitido"
                                    .to_string(),
                            );
                        }
                    }
                }
            }
            if unsupported.is_none() && values.len() != expected {
                return Err(corrupt(format!(
                    "{donde}: {} valores leídos para {} tiempos",
                    values.len(),
                    times.len()
                )));
            }
            channels.push(ChannelData {
                node: target.node().index(),
                path,
                interpolation,
                times,
                values,
                unsupported,
            });
        }
        animations.push(ClipData { channels });
    }
    Ok(animations)
}

/// Sobrescritura TRS muestreada de un nodo en un instante.
#[derive(Clone, Copy, Debug, Default)]
struct TrsOverride {
    translation: Option<Vec3>,
    rotation: Option<Quat>,
    scale: Option<Vec3>,
}

/// Slerp corto entre dos rotaciones unitarias (hemisferio: el signo se
/// voltea si el producto escalar es negativo). Determinista y puro.
fn slerp(a: Quat, b: Quat, t: f32) -> Quat {
    let mut b = b;
    let mut dot = a.dot(b);
    if dot < 0.0 {
        b = -b;
        dot = -dot;
    }
    if dot > 0.9995 {
        return (a + (b - a) * t).normalize();
    }
    let theta = dot.clamp(-1.0, 1.0).acos();
    let sin_theta = theta.sin();
    let wa = (theta * (1.0 - t)).sin() / sin_theta;
    let wb = (theta * t).sin() / sin_theta;
    (a * wa + b * wb).normalize()
}

/// Matrices de mundo de todos los nodos con las sobrescrituras del
/// instante aplicadas sobre el reposo. Pura: mismo mapa de
/// sobrescrituras, mismas matrices, en cualquier orden de llamada.
fn compute_worlds(
    subject: &str,
    nodes: &[NodeRest],
    overrides: &std::collections::HashMap<usize, TrsOverride>,
) -> Result<Vec<Mat4>, GlbError> {
    let corrupt = |m: String| GlbError::new(subject, GLB_CORRUPT, m);
    let local_of = |index: usize| -> Mat4 {
        let over = overrides.get(&index);
        match nodes[index].local {
            LocalRest::Matrix(m) => m,
            LocalRest::Trs {
                translation,
                rotation,
                scale,
            } => {
                let t = over.and_then(|o| o.translation).unwrap_or(translation);
                let r = over.and_then(|o| o.rotation).unwrap_or(rotation);
                let s = over.and_then(|o| o.scale).unwrap_or(scale);
                Mat4::from_translation(t) * Mat4::from_quat(r) * Mat4::from_scale(s)
            }
        }
    };
    let mut worlds: Vec<Option<Mat4>> = vec![None; nodes.len()];
    for start in 0..nodes.len() {
        if worlds[start].is_some() {
            continue;
        }
        // Cadena del nodo a la raíz, hasta uno ya resuelto.
        let mut chain: Vec<usize> = Vec::new();
        let mut cursor = Some(start);
        while let Some(index) = cursor {
            if worlds[index].is_some() {
                break;
            }
            chain.push(index);
            if chain.len() > 128 {
                return Err(corrupt(
                    "jerarquía de nodos demasiado profunda o con ciclo".into(),
                ));
            }
            cursor = nodes[index].parent;
        }
        let mut parent_world = cursor
            .and_then(|index| worlds[index])
            .unwrap_or(Mat4::IDENTITY);
        for &index in chain.iter().rev() {
            parent_world *= local_of(index);
            worlds[index] = Some(parent_world);
        }
    }
    Ok(worlds.into_iter().map(Option::unwrap).collect())
}

/// Matrices de piel: por cada piel, `mundo(articulación) * inversa`.
fn skin_matrices(skins: &[SkinData], worlds: &[Mat4]) -> Vec<Vec<Mat4>> {
    skins
        .iter()
        .map(|skin| {
            skin.joints
                .iter()
                .zip(&skin.inverse_bind)
                .map(|(&joint, ibm)| worlds[joint] * *ibm)
                .collect()
        })
        .collect()
}

/// Posiciones posadas de los vértices de una primitiva dados los
/// mundos y las matrices de piel del instante. Rígida: mundo del nodo
/// de malla. Con piel: mezcla lineal por pesos y, después, el mundo
/// del nodo de malla (identidad en los recursos habituales).
fn posed_positions(data: &PrimitiveData, worlds: &[Mat4], skins_mats: &[Vec<Mat4>]) -> Vec<Vec3> {
    let mesh_world = worlds[data.mesh_node];
    match data.skin {
        None => data
            .positions
            .iter()
            .map(|p| mesh_world.transform_point3(*p))
            .collect(),
        Some(skin_index) => {
            let mats = &skins_mats[skin_index];
            data.positions
                .iter()
                .zip(&data.joints)
                .zip(&data.weights)
                .map(|((p, joints), weights)| {
                    let mut acc = Vec3::ZERO;
                    for k in 0..4 {
                        if weights[k] != 0.0 {
                            acc += mats[joints[k]].transform_point3(*p) * weights[k];
                        }
                    }
                    mesh_world.transform_point3(acc)
                })
                .collect()
        }
    }
}

/// Carga y mide un GLB autocontenido ya en memoria.
///
/// `path_label` es la ruta declarada en el guion: solo se guarda como
/// identificación junto a la huella del contenido; nunca se abre.
/// Orden de rechazo (todo antes de devolver geometría): cabecera y
/// referencias externas sobre lo declarado, presupuesto sobre los
/// conteos declarados, parseo con el crate `gltf` (también sin la
/// feature `import`, así que jamás resuelve URIs), aceptabilidad
/// rígida/opaca por primitiva y, al final, presupuesto sobre lo leído.
pub fn load_glb_bytes(
    subject: &str,
    path_label: &str,
    bytes: &[u8],
    budget: &GlbBudget,
) -> Result<GlbGeometry, GlbError> {
    let corrupt = |m: String| GlbError::new(subject, GLB_CORRUPT, m);
    let json = preflight(subject, bytes, budget)?;
    let declared = declared_counts(subject, &json)?;
    check_budget(subject, &declared, budget)?;
    if declared.primitives == 0 {
        return Err(corrupt("el GLB no declara ninguna primitiva".into()));
    }

    let gltf = gltf::Gltf::from_slice(bytes)
        .map_err(|e| corrupt(format!("el crate gltf rechaza el recurso: {e}")))?;
    let blob: &[u8] = gltf.blob.as_deref().unwrap_or(&[]);
    if blob.is_empty() {
        return Err(corrupt(
            "el GLB no trae chunk BIN; sin buffer embebido no hay geometría que medir".into(),
        ));
    }
    let get_buffer = move |buffer: gltf::Buffer<'_>| match buffer.source() {
        gltf::buffer::Source::Bin => Some(blob),
        gltf::buffer::Source::Uri(_) => None,
    };

    let document = &gltf.document;
    let Some(scene) = document
        .default_scene()
        .or_else(|| document.scenes().next())
    else {
        return Err(corrupt("el GLB no declara ninguna escena".into()));
    };

    // Jerarquía completa y lecturas estructurales (SAI-027): nodos con
    // padre, pieles y clips se validan antes de medir primitivas. Los
    // mundos en reposo salen de la misma composición que usa el
    // muestreo de pose sin sobrescrituras.
    let node_count = document.nodes().count();
    let mut parents: Vec<Option<usize>> = vec![None; node_count];
    let mut locals: Vec<LocalRest> = vec![LocalRest::Matrix(Mat4::IDENTITY); node_count];
    for node in document.nodes() {
        locals[node.index()] = local_rest_of(&node);
        for child in node.children() {
            parents[child.index()] = Some(node.index());
        }
    }
    let nodes: Vec<NodeRest> = parents
        .into_iter()
        .zip(locals)
        .map(|(parent, local)| NodeRest { parent, local })
        .collect();
    let skins = parse_skins(subject, document, &get_buffer)?;
    let animations = parse_animations(subject, document, &get_buffer)?;
    let rest_worlds = compute_worlds(subject, &nodes, &std::collections::HashMap::new())?;
    let rest_skins = skin_matrices(&skins, &rest_worlds);

    let mut primitives: Vec<PrimitiveInfo> = Vec::new();
    let mut primitive_data: Vec<PrimitiveData> = Vec::new();
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    // (nodo, profundidad): pila explícita, sin recursión.
    let mut stack: Vec<(gltf::scene::Node<'_>, usize)> = scene.nodes().map(|n| (n, 0)).collect();
    while let Some((node, depth)) = stack.pop() {
        if depth > 128 {
            return Err(corrupt("jerarquía de nodos demasiado profunda".into()));
        }
        if let Some(mesh) = node.mesh() {
            for primitive in mesh.primitives() {
                let ordinal = primitives.len();
                let skin_index = node.skin().map(|s| s.index());
                let (data, triangles) = read_primitive_data(
                    subject,
                    &primitive,
                    &get_buffer,
                    node.index(),
                    skin_index,
                    &skins,
                    ordinal,
                )?;
                let posed = posed_positions(&data, &rest_worlds, &rest_skins);
                let (mut lo, mut hi) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
                for p in &posed {
                    if !p.is_finite() {
                        return Err(corrupt("posición no finita en el recurso".into()));
                    }
                    lo = lo.min(*p);
                    hi = hi.max(*p);
                }
                min = min.min(lo);
                max = max.max(hi);
                primitives.push(PrimitiveInfo {
                    min: lo,
                    max: hi,
                    vertices: posed.len(),
                    triangles,
                });
                primitive_data.push(data);
            }
        }
        for child in node.children() {
            stack.push((child, depth + 1));
        }
    }
    if primitives.is_empty() {
        return Err(corrupt(
            "ningún nodo de la escena alcanza una primitiva con POSITION".into(),
        ));
    }
    let geometry = GlbGeometry {
        resource: ResourceRef {
            path: path_label.to_string(),
            hash: content_hash(bytes),
            bytes: bytes.len(),
        },
        min,
        max,
        vertices: primitives.iter().map(|p| p.vertices).sum(),
        triangles: primitives.iter().map(|p| p.triangles).sum(),
        primitives,
        subject: subject.to_string(),
        nodes,
        skins,
        animations,
        primitive_data,
    };
    // Segunda barrera de presupuesto, sobre lo realmente leído.
    let read = Declared {
        primitives: geometry.primitives.len(),
        vertices: geometry.vertices,
        triangles: geometry.triangles,
        animation_channels: geometry.animations.iter().map(|a| a.channels.len()).sum(),
        animation_keys: geometry
            .animations
            .iter()
            .flat_map(|a| &a.channels)
            .map(|c| c.times.len())
            .sum(),
    };
    check_budget(subject, &read, budget)?;
    Ok(geometry)
}

/// Lee el fichero local declarado y lo importa con [`load_glb_bytes`].
///
/// La ruta es siempre un fichero local: un esquema (`https://…`) o una
/// ruta sin extensión `.glb` se rechaza antes de tocar el disco. El
/// error de lectura nombra al sujeto; jamás se escribe nada.
pub fn load_glb_path(
    subject: &str,
    path_label: &str,
    budget: &GlbBudget,
) -> Result<GlbGeometry, GlbError> {
    if path_label.contains("://") {
        return Err(GlbError::new(
            subject,
            GLB_EXTERNAL,
            format!("la ruta del recurso es una URI ({path_label}); solo se lee un fichero local"),
        ));
    }
    if !path_label.to_ascii_lowercase().ends_with(".glb") {
        return Err(GlbError::new(
            subject,
            GLB_CORRUPT,
            format!("el recurso declarado no es un .glb binario: {path_label}"),
        ));
    }
    let bytes = std::fs::read(path_label).map_err(|e| {
        GlbError::new(
            subject,
            GLB_IO,
            format!("no se puede leer el recurso local {path_label}: {e}"),
        )
    })?;
    load_glb_bytes(subject, path_label, &bytes, budget)
}

/// Medida posada de un sujeto (SAI-027): la medida del sujeto con las
/// envolventes del instante, más el marcador de la extremidad y las
/// posiciones de las articulaciones en el mundo. Vive en este módulo
/// (y no como campos nuevos de `SubjectMeasure` en `scene`) porque
/// `Brief::revision` hashea `scene.rs` byte a byte: tocar ese fichero
/// rotaría la revisión base y los parches vigentes. La integración
/// podrá elevar estos campos a la medida cuando regenere evidencias.
#[derive(Clone, Debug, PartialEq)]
pub struct PosedSubjectMeasure {
    /// Medida del sujeto con envolventes posadas y huella posada.
    pub measure: crate::scene::SubjectMeasure,
    /// Clip muestreado; `None` es el reposo en t=0.
    pub clip: Option<usize>,
    /// Instante muestreado en segundos.
    pub time: f32,
    /// Marcador posado: última articulación de la primera piel, en el
    /// mundo; `None` si el recurso no tiene piel.
    pub marker: Option<Vec3>,
    /// Posiciones posadas de todas las articulaciones (pieles en
    /// orden, articulaciones en su orden), en el mundo.
    pub joint_positions: Vec<Vec3>,
}

impl crate::scene::Subject {
    /// Mide la vista detallada posada de un sujeto GLB (SAI-027): el
    /// mismo ajuste afín que `measure_with_glb` —escala y anclaje
    /// derivados de la envolvente EN REPOSO, para que la pose mueva
    /// al actor sin reescalarlo— aplicado a las envolventes muestreadas
    /// con [`GlbGeometry::pose_at`]. La huella incluye el recurso
    /// completo, el clip, los bits del instante y la huella del
    /// contenido posado: cambiar solo el clip la invalida y pedir el
    /// mismo instante en otro orden la reproduce. Un canal no admitido
    /// o un instante sin clip es un [`GlbError`] localizado y ninguna
    /// medida: jamás el reposo certificado como pose.
    pub fn measure_with_glb_at_time(
        &self,
        bytes: &[u8],
        budget: &GlbBudget,
        clip: Option<usize>,
        time: f32,
    ) -> Result<PosedSubjectMeasure, GlbError> {
        self.validate()?;
        let (path, fallback_size) = match &self.shape {
            crate::scene::SubjectShape::Glb {
                path,
                fallback_size,
            } => (path.clone(), *fallback_size),
            crate::scene::SubjectShape::Box { .. } => {
                return Err(GlbError::new(
                    self.id.clone(),
                    SUBJECT_INVALID,
                    "measure_with_glb_at_time sobre un sujeto caja: sobran los bytes del recurso",
                ));
            }
        };
        let geometry = load_glb_bytes(&self.id, &path, bytes, budget)?;
        let native_size = geometry.size();
        if !(native_size.x > 0.0 && native_size.y > 0.0 && native_size.z > 0.0) {
            return Err(GlbError::new(
                self.id.clone(),
                GLB_UNSUPPORTED,
                "envolvente nativa degenerada (tamaño cero en algún eje)",
            ));
        }
        let pose = geometry.pose_at(clip, time)?;
        let fallback = Vec3::from_array(fallback_size);
        let scale = fallback / native_size;
        let offset = super::anchor_offset(fallback, self.anchor);
        let fit = |p: Vec3| (p - geometry.min) * scale + offset;
        let primitives: Vec<(Vec3, Vec3, usize, usize)> = pose
            .primitives
            .iter()
            .map(|p| (fit(p.min), fit(p.max), p.vertices, p.triangles))
            .collect();
        let joints_local: Vec<Vec3> = pose
            .joint_positions
            .iter()
            .flat_map(|skin| skin.iter().map(|p| fit(*p)))
            .collect();
        let marker_local = pose
            .joint_positions
            .first()
            .and_then(|skin| skin.last())
            .map(|p| fit(*p));
        let shape_fp = format!(
            "glb-posed:{}:{}:{}:bytes={}:clip={:?}:t_bits={}:pose={}",
            path,
            super::bits3(fallback_size),
            geometry.resource.hash,
            geometry.resource.bytes,
            clip,
            time.to_bits(),
            pose.content_hash
        );
        let measure = self.build(
            crate::scene::SubjectView::Detailed,
            fit(pose.min),
            fit(pose.max),
            primitives,
            scale,
            Some(geometry.resource),
            shape_fp,
        );
        let rotation = Quat::from_euler(
            glam::EulerRot::XYZ,
            self.rotation[0],
            self.rotation[1],
            self.rotation[2],
        );
        let origin = Vec3::from_array(self.position);
        let to_world = |p: Vec3| rotation * p + origin;
        Ok(PosedSubjectMeasure {
            measure,
            clip,
            time,
            marker: marker_local.map(to_world),
            joint_positions: joints_local.iter().map(|p| to_world(*p)).collect(),
        })
    }
}

/// Lee una primitiva: aceptabilidad, posiciones ligadas y, con piel,
/// articulaciones y pesos validados por vértice. Devuelve los datos
/// ligados y el recuento de triángulos; la envolvente la calcula el
/// llamante con los mundos adecuados (reposo o un instante).
#[allow(clippy::too_many_arguments)]
fn read_primitive_data<'s, F>(
    subject: &str,
    primitive: &gltf::mesh::Primitive<'_>,
    get_buffer: &F,
    mesh_node: usize,
    skin_index: Option<usize>,
    skins: &[SkinData],
    ordinal: usize,
) -> Result<(PrimitiveData, usize), GlbError>
where
    F: Clone + Fn(gltf::Buffer<'_>) -> Option<&'s [u8]>,
{
    let corrupt = |m: String| GlbError::new(subject, GLB_CORRUPT, m);
    if primitive.mode() != gltf::mesh::Mode::Triangles {
        return Err(GlbError::new(
            subject,
            GLB_UNSUPPORTED,
            "primitiva que no es de triángulos; la silueta medida exige mode TRIANGLES",
        ));
    }
    if primitive.material().alpha_mode() != gltf::material::AlphaMode::Opaque {
        return Err(GlbError::new(
            subject,
            GLB_UNSUPPORTED,
            "primitiva no opaca; solo se admiten materiales opacos",
        ));
    }
    let reader = primitive.reader(get_buffer.clone());
    let Some(positions) = reader.read_positions() else {
        return Err(corrupt(
            "primitiva sin POSITION legible en el buffer embebido".into(),
        ));
    };
    let mut bound: Vec<Vec3> = Vec::new();
    for p in positions {
        let v = Vec3::from_array(p);
        if !v.is_finite() {
            return Err(corrupt("posición no finita en el recurso".into()));
        }
        bound.push(v);
    }
    if bound.is_empty() {
        return Err(corrupt("primitiva sin vértices".into()));
    }
    let triangles = match primitive.indices() {
        Some(indices) => indices.count() / 3,
        None => bound.len() / 3,
    };
    let (mut joints, mut weights) = (Vec::new(), Vec::new());
    if let Some(skin) = skin_index {
        if primitive.morph_targets().count() > 0 {
            return Err(GlbError::new(
                subject,
                GLB_UNSUPPORTED,
                format!(
                    "primitiva {ordinal} con morph targets y piel {skin}; el morphing sobre pieles está fuera del subconjunto admitido"
                ),
            ));
        }
        let Some(skin_data) = skins.get(skin) else {
            return Err(corrupt(format!(
                "primitiva {ordinal} referencia la piel {skin}, que el recurso no declara"
            )));
        };
        let Some(raw_joints) = reader.read_joints(0) else {
            return Err(corrupt(format!(
                "primitiva {ordinal} con piel {skin} sin JOINTS_0 legible en el buffer embebido"
            )));
        };
        let joints_u16: Vec<[u16; 4]> = raw_joints.into_u16().collect();
        let Some(raw_weights) = reader.read_weights(0) else {
            return Err(corrupt(format!(
                "primitiva {ordinal} con piel {skin} sin WEIGHTS_0 legible en el buffer embebido"
            )));
        };
        let weights_f32: Vec<[f32; 4]> = raw_weights.into_f32().collect();
        if joints_u16.len() != bound.len() || weights_f32.len() != bound.len() {
            return Err(corrupt(format!(
                "primitiva {ordinal} con piel {skin}: {} posiciones, {} JOINTS_0 y {} WEIGHTS_0",
                bound.len(),
                joints_u16.len(),
                weights_f32.len()
            )));
        }
        // Pesos válidos: finitos, en [0, 1] y suma 1 (±0.01, que cubre
        // la cuantización de los formatos enteros normalizados). Una
        // articulación fuera de la lista de la piel también rechaza.
        let joint_count = skin_data.joints.len();
        for (vertex, (js, ws)) in joints_u16.iter().zip(&weights_f32).enumerate() {
            for (slot, joint) in js.iter().enumerate() {
                if *joint as usize >= joint_count {
                    return Err(corrupt(format!(
                        "primitiva {ordinal} con piel {skin}: el vértice {vertex} referencia en JOINTS_0 la articulación {} (componente {slot}), fuera de la lista de {joint_count} articulaciones",
                        *joint as usize
                    )));
                }
            }
            let sum: f32 = ws.iter().sum();
            if ws
                .iter()
                .any(|w| !w.is_finite() || *w < -1e-6 || *w > 1.0 + 1e-6)
            {
                return Err(corrupt(format!(
                    "primitiva {ordinal} con piel {skin}: el vértice {vertex} tiene un peso fuera de rango en WEIGHTS_0 ({ws:?})"
                )));
            }
            if (sum - 1.0).abs() > 0.01 {
                return Err(corrupt(format!(
                    "primitiva {ordinal} con piel {skin}: el vértice {vertex} tiene pesos sin normalizar en WEIGHTS_0 (suman {sum})"
                )));
            }
            joints.push([
                js[0] as usize,
                js[1] as usize,
                js[2] as usize,
                js[3] as usize,
            ]);
            weights.push([
                ws[0].clamp(0.0, 1.0),
                ws[1].clamp(0.0, 1.0),
                ws[2].clamp(0.0, 1.0),
                ws[3].clamp(0.0, 1.0),
            ]);
        }
    }
    Ok((
        PrimitiveData {
            mesh_node,
            skin: skin_index,
            positions: bound,
            joints,
            weights,
        },
        triangles,
    ))
}

/// Escritor GLB mínimo para pruebas (SAI-026): una caja por malla, un
/// material opaco compartido y `mutate` sobre el JSON declarado para
/// fabricar recursos corruptos, externos o sobre presupuesto sin tocar
/// los bytes del BIN. Sin descargas ni assets externos.
#[cfg(any(test, feature = "test-support"))]
pub fn write_test_glb(
    boxes: &[([f32; 3], [f32; 3])],
    node_translations: &[[f32; 3]],
    mutate: &dyn Fn(&mut Value),
) -> Vec<u8> {
    const INDICES: [u16; 36] = [
        0, 1, 2, 0, 2, 3, 4, 6, 5, 4, 7, 6, 0, 4, 5, 0, 5, 1, 3, 2, 6, 3, 6, 7, 0, 3, 7, 0, 7, 4,
        1, 5, 6, 1, 6, 2,
    ];
    let mut bin: Vec<u8> = Vec::new();
    let mut buffer_views = Vec::new();
    let mut accessors = Vec::new();
    let mut meshes = Vec::new();
    for &(min, max) in boxes {
        let corners = [
            [min[0], min[1], min[2]],
            [max[0], min[1], min[2]],
            [max[0], max[1], min[2]],
            [min[0], max[1], min[2]],
            [min[0], min[1], max[2]],
            [max[0], min[1], max[2]],
            [max[0], max[1], max[2]],
            [min[0], max[1], max[2]],
        ];
        let pos_offset = bin.len();
        for corner in corners {
            for v in corner {
                bin.extend_from_slice(&v.to_le_bytes());
            }
        }
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        let idx_offset = bin.len();
        for i in INDICES {
            bin.extend_from_slice(&i.to_le_bytes());
        }
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        let pos_view = buffer_views.len();
        buffer_views.push(serde_json::json!({
            "buffer": 0, "byteOffset": pos_offset, "byteLength": 8 * 12
        }));
        let idx_view = buffer_views.len();
        buffer_views.push(serde_json::json!({
            "buffer": 0, "byteOffset": idx_offset, "byteLength": 36 * 2
        }));
        let pos_acc = accessors.len();
        accessors.push(serde_json::json!({
            "bufferView": pos_view, "componentType": 5126, "count": 8,
            "type": "VEC3", "min": min, "max": max
        }));
        let idx_acc = accessors.len();
        accessors.push(serde_json::json!({
            "bufferView": idx_view, "componentType": 5123, "count": 36,
            "type": "SCALAR"
        }));
        meshes.push(serde_json::json!({
            "primitives": [{
                "attributes": { "POSITION": pos_acc },
                "indices": idx_acc,
                "material": 0
            }]
        }));
    }
    let nodes: Vec<Value> = boxes
        .iter()
        .enumerate()
        .map(|(i, _)| {
            serde_json::json!({
                "mesh": i,
                "translation": node_translations.get(i).copied().unwrap_or([0.0; 3])
            })
        })
        .collect();
    let scene_nodes: Vec<usize> = (0..boxes.len()).collect();
    let mut json = serde_json::json!({
        "asset": { "version": "2.0" },
        "scene": 0,
        "scenes": [{ "nodes": scene_nodes }],
        "nodes": nodes,
        "meshes": meshes,
        "materials": [{ "pbrMetallicRoughness": { "baseColorFactor": [0.5, 0.2, 0.1, 1.0] } }],
        "buffers": [{ "byteLength": bin.len() }],
        "bufferViews": buffer_views,
        "accessors": accessors
    });
    mutate(&mut json);
    let mut json_bytes = serde_json::to_vec(&json).unwrap();
    while !json_bytes.len().is_multiple_of(4) {
        json_bytes.push(b' ');
    }
    let bin_len = bin.len();
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let total = 12 + 8 + json_bytes.len() + 8 + bin.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&json_bytes);
    out.extend_from_slice(&(bin_len as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\x00");
    out.extend_from_slice(&bin);
    out
}

/// Vértice marcador del brazo de prueba: el extremo (2, 0, 0) ligado a
/// la segunda articulación (índice 18 de 19; 24 triángulos).
#[cfg(any(test, feature = "test-support"))]
pub const ARM_TIP_VERTEX: usize = 18;

/// Escritor GLB del brazo articulado de prueba (SAI-027): dos
/// segmentos de caja a lo largo de +X con piel de dos articulaciones
/// (hombro en el origen, codo a x=1), cada segmento ponderado a su
/// articulación, y un clip con rotaciones sobre Z del hombro y el codo.
/// `keys` son (instante, grados sobre Z) con los mismos instantes en
/// ambos canales. Los parámetros extra fabrican los recursos de error:
/// interpolación no admitida, canal `weights`, pesos sin normalizar o
/// articulación fuera de la lista.
#[cfg(any(test, feature = "test-support"))]
#[allow(clippy::too_many_arguments)]
pub fn write_test_glb_arm(
    shoulder: &[(f32, f32)],
    elbow: &[(f32, f32)],
    interpolation: &str,
    extra_weights_channel: bool,
    weight_scale: f32,
    joint_override: Option<u8>,
) -> Vec<u8> {
    const INDICES: [u16; 36] = [
        0, 1, 2, 0, 2, 3, 4, 6, 5, 4, 7, 6, 0, 4, 5, 0, 5, 1, 3, 2, 6, 3, 6, 7, 0, 3, 7, 0, 7, 4,
        1, 5, 6, 1, 6, 2,
    ];
    fn corners(min: [f32; 3], max: [f32; 3]) -> [[f32; 3]; 8] {
        [
            [min[0], min[1], min[2]],
            [max[0], min[1], min[2]],
            [max[0], max[1], min[2]],
            [min[0], max[1], min[2]],
            [min[0], min[1], max[2]],
            [max[0], min[1], max[2]],
            [max[0], max[1], max[2]],
            [min[0], max[1], max[2]],
        ]
    }
    fn quat_z(degrees: f32) -> [f32; 4] {
        let half = (degrees * std::f32::consts::PI / 180.0) * 0.5;
        [0.0, 0.0, half.sin(), half.cos()]
    }
    let mut bin: Vec<u8> = Vec::new();
    let mut buffer_views = Vec::new();
    let mut accessors = Vec::new();
    // Bloque alineado a 4 con su bufferView y accesor ya escritos.
    fn block(
        bin: &mut Vec<u8>,
        views: &mut Vec<Value>,
        accs: &mut Vec<Value>,
        bytes: &[u8],
        component: u64,
        count: usize,
        ty: &str,
        minmax: Option<([f32; 4], [f32; 4])>,
    ) -> usize {
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        let offset = bin.len();
        bin.extend_from_slice(bytes);
        let view = views.len();
        views.push(serde_json::json!({
            "buffer": 0, "byteOffset": offset, "byteLength": bytes.len()
        }));
        let acc = accs.len();
        let mut accessor = serde_json::json!({
            "bufferView": view, "componentType": component, "count": count, "type": ty
        });
        if let Some((lo, hi)) = minmax {
            let n = match ty {
                "VEC3" => 3,
                "VEC4" => 4,
                _ => 1,
            };
            accessor["min"] = serde_json::json!(lo[..n].to_vec());
            accessor["max"] = serde_json::json!(hi[..n].to_vec());
        }
        accs.push(accessor);
        acc
    }
    fn f32_bytes(values: &[f32]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_le_bytes()).collect()
    }
    // Posiciones: dos cajas + la línea central (origen, codo, extremo).
    let mut verts: Vec<[f32; 3]> = Vec::new();
    verts.extend(corners([0.0, -0.05, -0.05], [1.0, 0.05, 0.05]));
    verts.extend(corners([1.0, -0.05, -0.05], [2.0, 0.05, 0.05]));
    verts.extend([[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0]]);
    let lo = [0.0f32, -0.05, -0.05, 0.0];
    let hi = [2.0f32, 0.05, 0.05, 0.0];
    let pos_acc = block(
        &mut bin,
        &mut buffer_views,
        &mut accessors,
        &f32_bytes(&verts.concat()),
        5126,
        verts.len(),
        "VEC3",
        Some((lo, hi)),
    );
    // JOINTS_0 / WEIGHTS_0: segmento 1 al hombro, segmento 2 al codo.
    let mut joint_bytes: Vec<u8> = Vec::new();
    let mut weight_values: Vec<f32> = Vec::new();
    for i in 0..verts.len() {
        // Segmento superior y la línea central hasta el codo van al
        // hombro; el resto (antebrazo y extremo) va al codo.
        let upper = i < 8 || i == 16 || i == 17;
        let joint = joint_override.unwrap_or(if upper { 0 } else { 1 });
        joint_bytes.extend_from_slice(&[joint, 0, 0, 0]);
        // El peso activo va en el primer componente, junto a su
        // articulación en JOINTS_0 (0 en el hombro, 1 en el codo).
        let w = [weight_scale, 0.0, 0.0, 0.0];
        weight_values.extend_from_slice(&w);
    }
    let joint_acc = block(
        &mut bin,
        &mut buffer_views,
        &mut accessors,
        &joint_bytes,
        5121,
        verts.len(),
        "VEC4",
        None,
    );
    let w_acc = block(
        &mut bin,
        &mut buffer_views,
        &mut accessors,
        &f32_bytes(&weight_values),
        5126,
        verts.len(),
        "VEC4",
        None,
    );
    // Índices de las dos cajas (la línea central no se dibuja).
    let mut indices: Vec<u16> = INDICES.to_vec();
    indices.extend(INDICES.iter().map(|i| i + 8));
    let idx_acc = block(
        &mut bin,
        &mut buffer_views,
        &mut accessors,
        &indices
            .iter()
            .flat_map(|i| i.to_le_bytes())
            .collect::<Vec<_>>(),
        5123,
        indices.len(),
        "SCALAR",
        None,
    );
    // Inversas de ligadura: identidad y traslación (-1, 0, 0), en
    // column-major como manda el formato MAT4.
    let ibm: [f32; 32] = [
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 0.0,
        0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, -1.0, 0.0, 0.0, 1.0,
    ];
    let ibm_acc = block(
        &mut bin,
        &mut buffer_views,
        &mut accessors,
        &f32_bytes(&ibm),
        5126,
        2,
        "MAT4",
        None,
    );
    // Clip: tiempos compartidos y dos salidas de rotación.
    let times: Vec<f32> = elbow.iter().map(|k| k.0).collect();
    let time_acc = block(
        &mut bin,
        &mut buffer_views,
        &mut accessors,
        &f32_bytes(&times),
        5126,
        times.len(),
        "SCALAR",
        Some((
            [times[0], 0.0, 0.0, 0.0],
            [*times.last().unwrap(), 0.0, 0.0, 0.0],
        )),
    );
    let rot_block = |bin: &mut Vec<u8>,
                     views: &mut Vec<Value>,
                     accs: &mut Vec<Value>,
                     keys: &[(f32, f32)]|
     -> usize {
        let mut quats: Vec<[f32; 4]> = keys.iter().map(|k| quat_z(k.1)).collect();
        if interpolation == "CUBICSPLINE" {
            quats = quats.iter().flat_map(|q| [*q, *q, *q]).collect::<Vec<_>>();
        }
        let flat: Vec<f32> = quats.concat();
        let mn = [
            flat.iter().step_by(4).fold(f32::INFINITY, |a, v| a.min(*v)),
            flat.iter()
                .skip(1)
                .step_by(4)
                .fold(f32::INFINITY, |a, v| a.min(*v)),
            flat.iter()
                .skip(2)
                .step_by(4)
                .fold(f32::INFINITY, |a, v| a.min(*v)),
            flat.iter()
                .skip(3)
                .step_by(4)
                .fold(f32::INFINITY, |a, v| a.min(*v)),
        ];
        let mx = [
            flat.iter()
                .step_by(4)
                .fold(f32::NEG_INFINITY, |a, v| a.max(*v)),
            flat.iter()
                .skip(1)
                .step_by(4)
                .fold(f32::NEG_INFINITY, |a, v| a.max(*v)),
            flat.iter()
                .skip(2)
                .step_by(4)
                .fold(f32::NEG_INFINITY, |a, v| a.max(*v)),
            flat.iter()
                .skip(3)
                .step_by(4)
                .fold(f32::NEG_INFINITY, |a, v| a.max(*v)),
        ];
        block(
            bin,
            views,
            accs,
            &f32_bytes(&flat),
            5126,
            quats.len(),
            "VEC4",
            Some((mn, mx)),
        )
    };
    let shoulder_acc = rot_block(&mut bin, &mut buffer_views, &mut accessors, shoulder);
    let elbow_acc = rot_block(&mut bin, &mut buffer_views, &mut accessors, elbow);
    let mut channels = serde_json::json!([
        { "sampler": 0, "target": { "node": 0, "path": "rotation" } },
        { "sampler": 1, "target": { "node": 1, "path": "rotation" } }
    ]);
    let mut samplers = serde_json::json!([
        { "input": time_acc, "output": shoulder_acc, "interpolation": interpolation },
        { "input": time_acc, "output": elbow_acc, "interpolation": interpolation }
    ]);
    if extra_weights_channel {
        let wout = block(
            &mut bin,
            &mut buffer_views,
            &mut accessors,
            &f32_bytes(&vec![0.0; times.len()]),
            5126,
            times.len(),
            "SCALAR",
            Some(([0.0; 4], [0.0; 4])),
        );
        channels
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({ "sampler": 2, "target": { "node": 2, "path": "weights" } }));
        samplers.as_array_mut().unwrap().push(
            serde_json::json!({ "input": time_acc, "output": wout, "interpolation": "LINEAR" }),
        );
    }
    let json = serde_json::json!({
        "asset": { "version": "2.0" },
        "scene": 0,
        "scenes": [{ "nodes": [0, 2] }],
        "nodes": [
            { "translation": [0.0, 0.0, 0.0], "children": [1] },
            { "translation": [1.0, 0.0, 0.0] },
            { "mesh": 0, "skin": 0 }
        ],
        "meshes": [{ "primitives": [{
            "attributes": { "POSITION": pos_acc, "JOINTS_0": joint_acc, "WEIGHTS_0": w_acc },
            "indices": idx_acc,
            "material": 0
        }] }],
        "skins": [{ "joints": [0, 1], "inverseBindMatrices": ibm_acc, "skeleton": 0 }],
        "animations": [{ "channels": channels, "samplers": samplers }],
        "materials": [{ "pbrMetallicRoughness": { "baseColorFactor": [0.5, 0.2, 0.1, 1.0] } }],
        "buffers": [{ "byteLength": bin.len() }],
        "bufferViews": buffer_views,
        "accessors": accessors
    });
    let mut json_bytes = serde_json::to_vec(&json).unwrap();
    while !json_bytes.len().is_multiple_of(4) {
        json_bytes.push(b' ');
    }
    let bin_len = bin.len();
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let total = 12 + 8 + json_bytes.len() + 8 + bin.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&json_bytes);
    out.extend_from_slice(&(bin_len as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\x00");
    out.extend_from_slice(&bin);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dos_cajas() -> Vec<u8> {
        write_test_glb(
            &[
                ([-1.0, 0.0, -1.0], [1.0, 1.0, 1.0]),
                ([0.0, 0.0, 0.0], [1.0, 1.0, 1.0]),
            ],
            &[[0.0, 0.0, 0.0], [10.0, 0.0, 0.0]],
            &|_| {},
        )
    }

    #[test]
    fn dos_primitivas_se_miden_como_un_conjunto_con_traslacion_de_nodo() {
        let bytes = dos_cajas();
        let g = load_glb_bytes("carro", "carro.glb", &bytes, &GlbBudget::default()).unwrap();
        assert_eq!(g.primitives.len(), 2);
        assert_eq!(g.vertices, 16);
        assert_eq!(g.triangles, 24);
        assert_eq!(g.min, Vec3::new(-1.0, 0.0, -1.0));
        assert_eq!(
            g.max,
            Vec3::new(11.0, 1.0, 1.0),
            "la segunda caja va traslada +10 en X"
        );
        assert_eq!(g.resource.path, "carro.glb");
        assert_eq!(g.resource.hash, content_hash(&bytes));
        assert_eq!(g.resource.bytes, bytes.len());
    }

    #[test]
    fn corrupto_no_glb_y_truncado() {
        let budget = GlbBudget::default();
        let texto = load_glb_bytes(
            "carro",
            "carro.glb",
            b"{ \"asset\": {\"version\": \"2.0\"} }",
            &budget,
        )
        .unwrap_err();
        assert_eq!(texto.code, GLB_CORRUPT);
        assert_eq!(texto.subject, "carro");
        let mut truncado = dos_cajas();
        truncado.truncate(truncado.len() - 10);
        let corte = load_glb_bytes("carro", "carro.glb", &truncado, &budget).unwrap_err();
        assert_eq!(corte.code, GLB_CORRUPT);
        assert!(corte.to_string().contains("carro"));
    }

    #[test]
    fn externo_buffer_e_imagen_sin_descargas() {
        let budget = GlbBudget::default();
        let buffer = write_test_glb(&[([-1.0, 0.0, -1.0], [1.0, 1.0, 1.0])], &[[0.0; 3]], &|j| {
            j["buffers"][0]["uri"] = Value::String("externo.bin".into())
        });
        let e = load_glb_bytes("carro", "carro.glb", &buffer, &budget).unwrap_err();
        assert_eq!(e.code, GLB_EXTERNAL);
        assert!(e.message.contains("externo.bin"));
        let imagen = write_test_glb(&[([-1.0, 0.0, -1.0], [1.0, 1.0, 1.0])], &[[0.0; 3]], &|j| {
            j["images"] = serde_json::json!([{ "uri": "foto.png" }])
        });
        let e = load_glb_bytes("carro", "carro.glb", &imagen, &budget).unwrap_err();
        assert_eq!(e.code, GLB_EXTERNAL);
        assert!(e.message.contains("foto.png"));
    }

    #[test]
    fn presupuesto_sobre_lo_declarado_y_sobre_lo_leido() {
        // Conteo POSITION declarado imposible: se rechaza antes de parsear.
        let forjado = write_test_glb(&[([-1.0, 0.0, -1.0], [1.0, 1.0, 1.0])], &[[0.0; 3]], &|j| {
            j["accessors"][0]["count"] = Value::from(999_999)
        });
        let e = load_glb_bytes("carro", "carro.glb", &forjado, &GlbBudget::default()).unwrap_err();
        assert_eq!(e.code, GLB_OVER_BUDGET);
        assert!(e.message.contains("999999") || e.message.contains("vértices"));
        // Presupuesto diminuto sobre un GLB válido.
        let mini = GlbBudget {
            max_vertices: 2,
            ..GlbBudget::default()
        };
        let e = load_glb_bytes("carro", "carro.glb", &dos_cajas(), &mini).unwrap_err();
        assert_eq!(e.code, GLB_OVER_BUDGET);
        assert_eq!(e.subject, "carro");
    }

    #[test]
    fn no_opaco_es_unsupported() {
        let bytes = write_test_glb(&[([-1.0, 0.0, -1.0], [1.0, 1.0, 1.0])], &[[0.0; 3]], &|j| {
            j["materials"][0]["alphaMode"] = Value::String("BLEND".into())
        });
        let e = load_glb_bytes("carro", "carro.glb", &bytes, &GlbBudget::default()).unwrap_err();
        assert_eq!(e.code, GLB_UNSUPPORTED);
        assert!(e.message.contains("BLEND"));
    }

    #[test]
    fn ruta_loader_rechaza_uri_gltf_y_ausente() {
        let budget = GlbBudget::default();
        let uri = load_glb_path("carro", "https://ejemplo.test/carro.glb", &budget).unwrap_err();
        assert_eq!(uri.code, GLB_EXTERNAL);
        let gltf = load_glb_path("carro", "carro.gltf", &budget).unwrap_err();
        assert_eq!(gltf.code, GLB_CORRUPT);
        let ausente = load_glb_path("carro", "/no/existe/carro.glb", &budget).unwrap_err();
        assert_eq!(ausente.code, GLB_IO);
        assert_eq!(ausente.subject, "carro");
    }

    // --- SAI-027: pose articulada sobre el brazo de prueba ---

    /// Tolerancia declarada del marcador frente a la cinemática directa
    /// analítica de las pruebas, en metros.
    const POSE_TOL: f32 = 1e-4;
    const HOMBRO: [(f32, f32); 3] = [(0.0, 0.0), (1.0, 0.0), (2.0, 90.0)];
    const CODO: [(f32, f32); 3] = [(0.0, 0.0), (1.0, 90.0), (2.0, 90.0)];

    fn brazo(interpolation: &str) -> GlbGeometry {
        let bytes = write_test_glb_arm(&HOMBRO, &CODO, interpolation, false, 1.0, None);
        load_glb_bytes("brazo", "brazo.glb", &bytes, &GlbBudget::default()).unwrap()
    }

    /// Ángulo (grados) por interpolación lineal a mano de los keyframes.
    fn fk_angulo(keys: &[(f32, f32)], t: f32) -> f32 {
        if t <= keys[0].0 {
            return keys[0].1;
        }
        for w in keys.windows(2) {
            if t <= w[1].0 {
                let u = (t - w[0].0) / (w[1].0 - w[0].0);
                return w[0].1 + (w[1].1 - w[0].1) * u;
            }
        }
        keys.last().unwrap().1
    }

    /// Extremo (2, 0, 0) por cinemática directa a mano: hombro sobre
    /// +X, codo sumando su giro sobre Z.
    fn fk_extremo(grados_hombro: f32, grados_codo: f32) -> Vec3 {
        let s = grados_hombro.to_radians();
        let e = grados_codo.to_radians();
        Vec3::new(s.cos() + (s + e).cos(), s.sin() + (s + e).sin(), 0.0)
    }

    fn fk_codo(grados_hombro: f32) -> Vec3 {
        let s = grados_hombro.to_radians();
        Vec3::new(s.cos(), s.sin(), 0.0)
    }

    fn cerca_pose(actual: Vec3, esperado: Vec3, que: &str) {
        let d = actual.distance(esperado);
        assert!(
            d < POSE_TOL,
            "{que}: {actual:?} lejos de la referencia {esperado:?} (d={d}, tol={POSE_TOL})"
        );
    }

    #[test]
    fn ac1_inicio_mitad_y_final_el_marcador_sigue_al_clip() {
        let g = brazo("LINEAR");
        // Reposo = ligadura: caja de 0..2 en X y ±0.05 en Y/Z.
        assert_eq!(g.vertices, 19);
        assert_eq!(g.triangles, 24);
        assert_eq!(g.primitives.len(), 1);
        cerca_pose(g.min, Vec3::new(0.0, -0.05, -0.05), "reposo min");
        cerca_pose(g.max, Vec3::new(2.0, 0.05, 0.05), "reposo max");
        let mut poses = Vec::new();
        for t in [0.0f32, 1.0, 2.0] {
            let pose = g.pose_at(Some(0), t).unwrap();
            cerca_pose(
                pose.vertex_positions[ARM_TIP_VERTEX],
                fk_extremo(fk_angulo(&HOMBRO, t), fk_angulo(&CODO, t)),
                "extremidad",
            );
            cerca_pose(
                pose.joint_positions[0][1],
                fk_codo(fk_angulo(&HOMBRO, t)),
                "codo",
            );
            cerca_pose(pose.joint_positions[0][0], Vec3::ZERO, "hombro");
            assert_eq!(pose.vertices, 19);
            assert_eq!(pose.triangles, 24);
            assert_eq!(pose.primitives.len(), 1);
            poses.push(pose);
        }
        // Valores conocidos a mano: (2,0) → (1,1) → (-1,1).
        cerca_pose(
            poses[0].vertex_positions[ARM_TIP_VERTEX],
            Vec3::new(2.0, 0.0, 0.0),
            "t=0",
        );
        cerca_pose(
            poses[1].vertex_positions[ARM_TIP_VERTEX],
            Vec3::new(1.0, 1.0, 0.0),
            "t=T/2",
        );
        cerca_pose(
            poses[2].vertex_positions[ARM_TIP_VERTEX],
            Vec3::new(-1.0, 1.0, 0.0),
            "t=T",
        );
        // La máscara sigue la pose: el antebrazo se repliega y la
        // envolvente pierde alcance en X y gana altura en Y.
        assert!(poses[0].max.x > 1.9, "reposo max.x {}", poses[0].max.x);
        assert!(
            poses[2].max.x < poses[0].max.x - 1.0,
            "final max.x {} no se replegó desde {}",
            poses[2].max.x,
            poses[0].max.x
        );
        assert!(
            poses[2].max.y > poses[0].max.y + 0.5,
            "final max.y {} no subió desde {}",
            poses[2].max.y,
            poses[0].max.y
        );
    }

    #[test]
    fn ac1_segmentos_intermedios_linear_step_y_recorte() {
        let g = brazo("LINEAR");
        for t in [0.5f32, 1.5] {
            let pose = g.pose_at(Some(0), t).unwrap();
            cerca_pose(
                pose.vertex_positions[ARM_TIP_VERTEX],
                fk_extremo(fk_angulo(&HOMBRO, t), fk_angulo(&CODO, t)),
                "segmento",
            );
        }
        // Más allá del final se recorta al último keyframe, sin error.
        let largo = g.pose_at(Some(0), 99.0).unwrap();
        let fin = g.pose_at(Some(0), 2.0).unwrap();
        assert_eq!(
            largo.vertex_positions[ARM_TIP_VERTEX],
            fin.vertex_positions[ARM_TIP_VERTEX]
        );
        // STEP retiene el keyframe anterior hasta el siguiente.
        let step = brazo("STEP");
        let antes = step.pose_at(Some(0), 0.5).unwrap();
        let inicio = step.pose_at(Some(0), 0.0).unwrap();
        assert_eq!(
            antes.vertex_positions[ARM_TIP_VERTEX],
            inicio.vertex_positions[ARM_TIP_VERTEX]
        );
        let casi = step.pose_at(Some(0), 1.999).unwrap();
        cerca_pose(
            casi.vertex_positions[ARM_TIP_VERTEX],
            fk_extremo(0.0, 90.0),
            "step antes del salto",
        );
    }

    #[test]
    fn ac2_saltar_rebobinar_y_reproducir_da_la_misma_pose_bit_a_bit() {
        let g = brazo("LINEAR");
        let mut vistas: Vec<(f32, PoseSample)> = Vec::new();
        for t in [0.0f32, 2.0, 1.0, 0.0, 1.5, 0.5, 2.0, 1.0, 0.25, 2.0, 0.0] {
            vistas.push((t, g.pose_at(Some(0), t).unwrap()));
        }
        for t in [0.0f32, 0.5, 1.0, 1.5, 2.0] {
            vistas.push((t, g.pose_at(Some(0), t).unwrap()));
        }
        for (t, pose) in &vistas {
            let de_nuevo = g.pose_at(Some(0), *t).unwrap();
            assert_eq!(pose.vertex_positions, de_nuevo.vertex_positions, "t={t}");
            assert_eq!(pose.joint_positions, de_nuevo.joint_positions, "t={t}");
            assert_eq!(pose.content_hash, de_nuevo.content_hash, "t={t}");
            assert_eq!(pose.vertices, g.vertices);
            assert_eq!(pose.triangles, g.triangles);
            assert_eq!(pose.primitives.len(), g.primitives.len());
        }
        // Reposo y clip en t=0 coinciden (los keyframes iniciales son
        // la ligadura), pero el sin-clip no certifica otros instantes.
        let reposo = g.pose_at(None, 0.0).unwrap();
        let clip0 = g.pose_at(Some(0), 0.0).unwrap();
        cerca_pose(
            reposo.vertex_positions[ARM_TIP_VERTEX],
            clip0.vertex_positions[ARM_TIP_VERTEX],
            "reposo t=0",
        );
    }

    #[test]
    fn ac2_cambiar_solo_el_clip_invalida_la_vista_posada() {
        let original = brazo("LINEAR");
        let variante_bytes = write_test_glb_arm(
            &HOMBRO,
            &[(0.0, 0.0), (1.0, 90.0), (2.0, 45.0)],
            "LINEAR",
            false,
            1.0,
            None,
        );
        let variante =
            load_glb_bytes("brazo", "brazo.glb", &variante_bytes, &GlbBudget::default()).unwrap();
        assert_ne!(original.resource.hash, variante.resource.hash);
        let a = original.pose_at(Some(0), 2.0).unwrap();
        let b = variante.pose_at(Some(0), 2.0).unwrap();
        assert_ne!(
            a.content_hash, b.content_hash,
            "mismo instante, otro clip: otra huella"
        );
        // La variante sigue su propia referencia analítica en t=T.
        cerca_pose(
            b.vertex_positions[ARM_TIP_VERTEX],
            fk_extremo(90.0, 45.0),
            "variante t=T",
        );
        // Sin t=0 no hay pose sin clip; clip inexistente, error nombrado.
        let sin_clip = original.pose_at(None, 0.5).unwrap_err();
        assert_eq!(sin_clip.code, GLB_UNSUPPORTED);
        assert_eq!(sin_clip.subject, "brazo");
        assert!(sin_clip.message.contains("brazo.glb"));
        assert!(sin_clip.message.contains("hash"));
        let sin_existente = original.pose_at(Some(3), 0.0).unwrap_err();
        assert_eq!(sin_existente.code, GLB_UNSUPPORTED);
        assert!(sin_existente.message.contains("clip 3"));
    }

    #[test]
    fn ac3_canal_e_interpolacion_no_admitidos_nombran_el_recurso() {
        // CUBICSPLINE carga en reposo pero no se certifica ningún instante.
        let cubic_bytes = write_test_glb_arm(&HOMBRO, &CODO, "CUBICSPLINE", false, 1.0, None);
        let cubic =
            load_glb_bytes("brazo", "brazo.glb", &cubic_bytes, &GlbBudget::default()).unwrap();
        cerca_pose(cubic.max, Vec3::new(2.0, 0.05, 0.05), "reposo cubic");
        let e = cubic.pose_at(Some(0), 1.0).unwrap_err();
        assert_eq!(e.subject, "brazo");
        assert_eq!(e.code, GLB_UNSUPPORTED);
        assert!(e.message.contains("CUBICSPLINE"), "{}", e.message);
        assert!(
            e.message.contains("animations[0].channels[0]"),
            "{}",
            e.message
        );
        assert!(e.message.contains("brazo.glb"), "{}", e.message);
        assert!(e.to_string().contains("brazo"));
        // Canal weights: el reposo no lo ejerce; muestrear el clip sí falla.
        let pesos_bytes = write_test_glb_arm(&HOMBRO, &CODO, "LINEAR", true, 1.0, None);
        let pesos =
            load_glb_bytes("brazo", "brazo.glb", &pesos_bytes, &GlbBudget::default()).unwrap();
        let e = pesos.pose_at(Some(0), 1.0).unwrap_err();
        assert_eq!(e.code, GLB_UNSUPPORTED);
        assert!(e.message.contains("weights"), "{}", e.message);
        assert!(e.message.contains("channels[2]"), "{}", e.message);
        assert!(e.message.contains("brazo.glb"), "{}", e.message);
    }

    #[test]
    fn ac3_pesos_y_articulaciones_invalidas_se_rechazan_al_cargar() {
        let sin_normalizar = write_test_glb_arm(&HOMBRO, &CODO, "LINEAR", false, 0.5, None);
        let e = load_glb_bytes("brazo", "brazo.glb", &sin_normalizar, &GlbBudget::default())
            .unwrap_err();
        assert_eq!(e.code, GLB_CORRUPT);
        assert_eq!(e.subject, "brazo");
        assert!(e.message.contains("WEIGHTS_0"), "{}", e.message);
        assert!(e.message.contains("sin normalizar"), "{}", e.message);
        let fuera = write_test_glb_arm(&HOMBRO, &CODO, "LINEAR", false, 1.0, Some(7));
        let e = load_glb_bytes("brazo", "brazo.glb", &fuera, &GlbBudget::default()).unwrap_err();
        assert_eq!(e.code, GLB_CORRUPT);
        assert!(e.message.contains("JOINTS_0"), "{}", e.message);
        assert!(e.message.contains("articulación 7"), "{}", e.message);
    }

    #[test]
    fn presupuesto_de_clip_sobre_lo_declarado_antes_de_medir() {
        let bytes = write_test_glb_arm(&HOMBRO, &CODO, "LINEAR", false, 1.0, None);
        // 2 canales × 3 tiempos = 6 keyframes declarados.
        let pocos_keys = GlbBudget {
            max_animation_keys: 5,
            ..GlbBudget::default()
        };
        let e = load_glb_bytes("brazo", "brazo.glb", &bytes, &pocos_keys).unwrap_err();
        assert_eq!(e.code, GLB_OVER_BUDGET);
        assert_eq!(e.subject, "brazo");
        assert!(e.message.contains("keyframes"), "{}", e.message);
        let pocos_canales = GlbBudget {
            max_animation_channels: 1,
            ..GlbBudget::default()
        };
        let e = load_glb_bytes("brazo", "brazo.glb", &bytes, &pocos_canales).unwrap_err();
        assert_eq!(e.code, GLB_OVER_BUDGET);
        assert!(e.message.contains("canales"), "{}", e.message);
        // Y el presupuesto de geometría de SAI-026 sigue antes de medir.
        let pocos_vertices = GlbBudget {
            max_vertices: 2,
            ..GlbBudget::default()
        };
        let e = load_glb_bytes("brazo", "brazo.glb", &bytes, &pocos_vertices).unwrap_err();
        assert_eq!(e.code, GLB_OVER_BUDGET);
    }

    // --- SAI-027 a nivel de sujeto: medida posada ---

    fn sujeto_brazo() -> crate::scene::Subject {
        serde_json::from_str(
            r#"{
              "id": "brazo",
              "shape": { "glb": { "path": "brazo.glb", "fallback_size": [2.0, 0.1, 0.1] } },
              "position": [0, 0, 0],
              "anchor": "bottom"
            }"#,
        )
        .unwrap()
    }

    #[test]
    fn ac1_ac2_la_pose_del_sujeto_sigue_al_clip_y_se_reproduce() {
        let sujeto = sujeto_brazo();
        let budget = GlbBudget::default();
        // Ajuste identidad (la caja de reserva es la envolvente
        // nativa): fit(p) = (p.x-1, p.y+0.05, p.z); el marcador es
        // el codo, última articulación de la piel.
        let m0 = sujeto
            .measure_with_glb_at_time(
                &write_test_glb_arm(&HOMBRO, &CODO, "LINEAR", false, 1.0, None),
                &budget,
                Some(0),
                0.0,
            )
            .unwrap();
        assert_eq!(m0.time, 0.0);
        assert_eq!(m0.clip, Some(0));
        cerca_pose(
            m0.marker.unwrap(),
            Vec3::new(0.0, 0.05, 0.0),
            "marcador t=0",
        );
        assert_eq!(m0.joint_positions.len(), 2);
        cerca_pose(
            m0.joint_positions[0],
            Vec3::new(-1.0, 0.05, 0.0),
            "hombro mundo",
        );
        cerca_pose(
            Vec3::from_array(m0.measure.world_max),
            Vec3::new(1.0, 0.1, 0.05),
            "envolvente t=0",
        );
        assert_eq!(m0.measure.vertices, 19);
        assert_eq!(m0.measure.triangles, 24);

        let bytes = write_test_glb_arm(&HOMBRO, &CODO, "LINEAR", false, 1.0, None);
        let m2 = sujeto
            .measure_with_glb_at_time(&bytes, &budget, Some(0), 2.0)
            .unwrap();
        cerca_pose(
            m2.marker.unwrap(),
            Vec3::new(-1.0, 1.05, 0.0),
            "marcador t=T",
        );
        assert!(
            m2.measure.world_max[0] < m0.measure.world_max[0] - 1.0,
            "la envolvente no se replegó"
        );
        let m1 = sujeto
            .measure_with_glb_at_time(&bytes, &budget, Some(0), 1.0)
            .unwrap();
        cerca_pose(
            m1.marker.unwrap(),
            Vec3::new(0.0, 0.05, 0.0),
            "marcador t=T/2",
        );
        assert!(
            m1.measure.world_max[1] > m0.measure.world_max[1] + 0.5,
            "la envolvente no subió a mitad de clip"
        );
        assert_eq!(m1.measure.vertices, 19);
        assert_eq!(m1.measure.triangles, 24);

        let otra_vez = sujeto
            .measure_with_glb_at_time(&bytes, &budget, Some(0), 1.0)
            .unwrap();
        assert_eq!(otra_vez.measure.fingerprint, m1.measure.fingerprint);
        assert_eq!(otra_vez.marker, m1.marker);
        assert_eq!(otra_vez.joint_positions, m1.joint_positions);
        assert_ne!(m0.measure.fingerprint, m1.measure.fingerprint);
        assert_ne!(m1.measure.fingerprint, m2.measure.fingerprint);

        // Reposo y simplificada no son la vista posada en t=0.
        let reposo = sujeto.measure_with_glb(&bytes, &budget).unwrap();
        assert_ne!(reposo.fingerprint, m0.measure.fingerprint);
        let simple = sujeto
            .measure(crate::scene::SubjectView::Simplified)
            .unwrap();
        assert_ne!(simple.fingerprint, m0.measure.fingerprint);
    }

    #[test]
    fn ac2_cambiar_solo_el_clip_invalida_la_medida_del_sujeto() {
        let sujeto = sujeto_brazo();
        let budget = GlbBudget::default();
        let a = sujeto
            .measure_with_glb_at_time(
                &write_test_glb_arm(&HOMBRO, &CODO, "LINEAR", false, 1.0, None),
                &budget,
                Some(0),
                2.0,
            )
            .unwrap();
        let variante = write_test_glb_arm(
            &HOMBRO,
            &[(0.0, 0.0), (1.0, 90.0), (2.0, 45.0)],
            "LINEAR",
            false,
            1.0,
            None,
        );
        let b = sujeto
            .measure_with_glb_at_time(&variante, &budget, Some(0), 2.0)
            .unwrap();
        assert_ne!(
            a.measure.resource.clone().unwrap().hash,
            b.measure.resource.clone().unwrap().hash
        );
        assert_ne!(a.measure.fingerprint, b.measure.fingerprint);
        // El marcador (codo, gobernado por el hombro) coincide; lo que
        // invalida la vista es el contenido del clip, no el marcador.
        cerca_pose(a.marker.unwrap(), b.marker.unwrap(), "marcador común");
    }

    #[test]
    fn ac3_errores_de_pose_del_sujeto_sin_medida_aprobada() {
        let sujeto = sujeto_brazo();
        let budget = GlbBudget::default();
        let cubic = write_test_glb_arm(&HOMBRO, &CODO, "CUBICSPLINE", false, 1.0, None);
        let e = sujeto
            .measure_with_glb_at_time(&cubic, &budget, Some(0), 1.0)
            .unwrap_err();
        assert_eq!(e.subject, "brazo");
        assert_eq!(e.code, GLB_UNSUPPORTED);
        assert!(e.message.contains("CUBICSPLINE"), "{}", e.message);
        assert!(e.message.contains("brazo.glb"), "{}", e.message);
        // En reposo el mismo recurso sí se mide, sin pose certificada.
        assert!(sujeto.measure_with_glb(&cubic, &budget).is_ok());
        // Sin clip no hay instante que certificar.
        let bytes = write_test_glb_arm(&HOMBRO, &CODO, "LINEAR", false, 1.0, None);
        let e = sujeto
            .measure_with_glb_at_time(&bytes, &budget, None, 0.5)
            .unwrap_err();
        assert_eq!(e.code, GLB_UNSUPPORTED);
        assert!(e.message.contains("t=0"), "{}", e.message);
        // Un sujeto caja no tiene pose de recurso.
        let caja: crate::scene::Subject = serde_json::from_str(
            r#"{ "id": "caja", "shape": { "box": { "size": [1.0, 1.0, 1.0] } },
                 "position": [0, 0, 0] }"#,
        )
        .unwrap();
        let e = caja
            .measure_with_glb_at_time(&bytes, &budget, Some(0), 0.0)
            .unwrap_err();
        assert_eq!(e.code, SUBJECT_INVALID);
        assert_eq!(e.subject, "caja");
    }
}
