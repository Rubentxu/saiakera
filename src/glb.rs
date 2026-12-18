//! Importación local de un único GLB rígido autocontenido (SAI-026).
//!
//! Alcance cerrado del encargo: un solo `.glb` binario, con sus buffers
//! embebidos en el chunk BIN, varias primitivas opacas en triángulos y
//! anclaje en la base. Quedan fuera, con error localizado: cualquier
//! recurso externo (buffer o imagen con `uri`, incluido otro `.gltf`),
//! las primitivas no opacas o no triangulares, las pieles (skins) y
//! cualquier presupuesto de geometría excedido. Nunca se descarga nada:
//! la única entrada es un fichero local leído por quien llama o los bytes
//! ya en memoria.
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

use glam::{Mat4, Vec3};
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
}

impl Default for GlbBudget {
    fn default() -> Self {
        Self {
            max_primitives: 64,
            max_vertices: 200_000,
            max_triangles: 200_000,
            max_bytes: 64 * 1024 * 1024,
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

/// Geometría nativa de un GLB autocontenido aceptado: todas sus
/// primitivas medidas como un solo conjunto, en metros del recurso.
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
}

impl GlbGeometry {
    /// Tamaño de la envolvente conjunta por eje, en metros.
    pub fn size(&self) -> Vec3 {
        self.max - self.min
    }
}

/// Conteos declarados en el JSON, antes de leer ninguna posición.
struct Declared {
    primitives: usize,
    vertices: usize,
    triangles: usize,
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
    Ok(())
}

/// Matriz de un nodo del crate `gltf` como [`Mat4`] de glam (column-major
/// en ambos casos).
fn node_matrix(node: &gltf::scene::Node<'_>) -> Mat4 {
    let m = node.transform().matrix();
    let flat: [f32; 16] = std::array::from_fn(|i| m[i / 4][i % 4]);
    Mat4::from_cols_array(&flat)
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

    let mut primitives: Vec<PrimitiveInfo> = Vec::new();
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    // (nodo, matriz del padre, profundidad): pila explícita, sin recursión.
    let mut stack: Vec<(gltf::scene::Node<'_>, Mat4, usize)> =
        scene.nodes().map(|n| (n, Mat4::IDENTITY, 0)).collect();
    while let Some((node, parent, depth)) = stack.pop() {
        if depth > 128 {
            return Err(corrupt("jerarquía de nodos demasiado profunda".into()));
        }
        if node.skin().is_some() {
            return Err(GlbError::new(
                subject,
                GLB_UNSUPPORTED,
                "nodo con skin; la importación es rígida, sin esqueleto",
            ));
        }
        let world = parent * node_matrix(&node);
        if let Some(mesh) = node.mesh() {
            for primitive in mesh.primitives() {
                let info = measure_primitive(subject, &primitive, &get_buffer, world)?;
                min = min.min(info.min);
                max = max.max(info.max);
                primitives.push(info);
            }
        }
        for child in node.children() {
            stack.push((child, world, depth + 1));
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
    };
    // Segunda barrera de presupuesto, sobre lo realmente leído.
    let read = Declared {
        primitives: geometry.primitives.len(),
        vertices: geometry.vertices,
        triangles: geometry.triangles,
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

/// Mide una primitiva: aceptabilidad y caja envolvente con la matriz
/// del nodo ya aplicada a cada posición leída.
fn measure_primitive<'s, F>(
    subject: &str,
    primitive: &gltf::mesh::Primitive<'_>,
    get_buffer: &F,
    world: Mat4,
) -> Result<PrimitiveInfo, GlbError>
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
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    let mut vertices = 0usize;
    for p in positions {
        let v = world.transform_point3(Vec3::from_array(p));
        if !v.is_finite() {
            return Err(corrupt("posición no finita en el recurso".into()));
        }
        min = min.min(v);
        max = max.max(v);
        vertices += 1;
    }
    if vertices == 0 {
        return Err(corrupt("primitiva sin vértices".into()));
    }
    let triangles = match primitive.indices() {
        Some(indices) => indices.count() / 3,
        None => vertices / 3,
    };
    Ok(PrimitiveInfo {
        min,
        max,
        vertices,
        triangles,
    })
}

/// Escritor GLB mínimo para pruebas (SAI-026): una caja por malla, un
/// material opaco compartido y `mutate` sobre el JSON declarado para
/// fabricar recursos corruptos, externos o sobre presupuesto sin tocar
/// los bytes del BIN. Sin descargas ni assets externos.
#[cfg(test)]
pub(crate) fn write_test_glb(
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
}
