//! Reutilización local de medidas geométricas opacas (SAI-019).
//!
//! Una entrada por medida ya construida: el sujeto en un fotograma (píxeles
//! aislados y visibles, recorte, diagnóstico, obstáculo dominante) y los
//! píxeles tapados por primitiva con su profundidad, que necesita el
//! informe del plano. La clave de observación depende solo del mundo
//! muestreado: estado geométrico de la vista (ojo, sonda y disposición
//! opaca), resolución, convención de muestreo de `scene.rs` y versión del
//! evaluador. No entran los umbrales de la regla ni la luz decorativa de
//! `render.rs`: cambiarlos crea un juicio nuevo sobre las mismas medidas,
//! sin barrer los píxeles otra vez.
//!
//! Formato binario versionado, con suma de verificación de Blake3 y
//! publicación atómica (temporal en el mismo directorio y renombrado). Una
//! entrada truncada, de versión desconocida o ajena a la clave pedida no es
//! un acierto: se recalcula y se vuelve a publicar. La caché nunca es la
//! autoridad: cualquier fallo al leer o escribir degrada a cálculo en frío
//! y no interrumpe la evaluación.
//!
//! La CLI abre la caché solo si el operador pasa `--cache` o
//! `--cache=DIR` a `inspect`, `plan` o `check` (ver `main.rs`): sin la
//! opción no hay caché y la salida es la habitual. `plan` declara los
//! totales sumados en el campo `cache` del informe; `diagnose` y `film`
//! quedan en frío en este incremento.
use crate::planner::{Diagnostic, Measurement, Occlusion};
use crate::scene::{H, Layout, Surface, View, W};
use glam::Vec3;
use serde::Serialize;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

/// Versión del evaluador de medidas. Hay que subirla cuando cambia la
/// semántica de `measure_counts` (qué píxeles cuentan y cómo se agregan):
/// ninguna medida de una versión anterior se reutiliza.
pub const MEASURE_EVALUATOR_VERSION: u32 = 1;

/// Versión del formato de entrada en disco.
const FORMAT_VERSION: u32 = 1;
const MAGIC: &[u8; 8] = b"SAIMEAS1";
const CHECKSUM_LEN: usize = 32;

/// Recuentos de una evaluación con caché: fotogramas reutilizados,
/// recalculados y entradas rechazadas.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct MeasureStats {
    /// Fotogramas cuya medida vino de la caché.
    pub reused_frames: u16,
    /// Fotogramas medidos en esta evaluación (barrido de píxeles).
    pub computed_frames: u16,
    /// Entradas presentes pero no aprovechables: truncadas, de versión
    /// desconocida, ajenas a la clave pedida o con la suma no válida.
    pub rejected_entries: u32,
}

/// Medida de un fotograma con los totales por primitiva que necesita el
/// informe del plano para nombrar al obstáculo dominante.
#[derive(Clone, Copy, Debug)]
pub struct CachedMeasure {
    pub measurement: Measurement,
    pub blocked_px: [u32; 2],
    pub blocked_depth: [f32; 2],
}

/// Resultado de buscar una medida en la caché.
pub enum Lookup {
    /// Medida reutilizable.
    Hit(CachedMeasure),
    /// No hay entrada para esta clave.
    Miss,
    /// Hay algo en disco, pero no es una entrada aprovechable.
    Rejected,
}

/// Digest de la convención de muestreo vigente (`scene.rs` completo): si
/// cambia cómo se traza un rayo o quién gana un empate, ninguna medida
/// anterior sirve, aunque la geometría declarada sea la misma.
fn scene_hash() -> [u8; 32] {
    static HASH: OnceLock<[u8; 32]> = OnceLock::new();
    *HASH.get_or_init(|| {
        let mut h = blake3::Hasher::new();
        h.update(include_bytes!("../scene.rs"));
        *h.finalize().as_bytes()
    })
}

/// Clave de observación de una medida: digest del estado geométrico que
/// determina el barrido. Los umbrales de visibilidad y la apariencia de
/// render no son parámetros, por construcción quedan fuera.
///
/// El estado es el derivado de la vista (ojo y sonda ya colocados en el
/// fotograma), no los parámetros nominales (fotograma, frecuencia, final
/// de cámara): dos parámetros distintos que colocan la cámara y la sonda
/// en el mismo sitio miden lo mismo y comparten medida, y cualquier
/// desplazamiento real —aunque sea de un solo fotograma— cambia la clave.
pub fn measure_key(
    evaluator_version: u32,
    width: u32,
    height: u32,
    eye: Vec3,
    drone: Vec3,
    layout: Layout,
) -> [u8; 32] {
    let mut h = blake3::Hasher::new();
    h.update(b"saiakera:measure:v1");
    h.update(&evaluator_version.to_le_bytes());
    h.update(&width.to_le_bytes());
    h.update(&height.to_le_bytes());
    for v in [eye, drone, layout.pier_lo, layout.pier_hi] {
        for c in [v.x, v.y, v.z] {
            h.update(&c.to_bits().to_le_bytes());
        }
    }
    h.update(&layout.radius.to_bits().to_le_bytes());
    h.update(&scene_hash());
    *h.finalize().as_bytes()
}

/// Clave de observación de la vista de un fotograma, a la resolución del
/// plano v1.
pub fn key_for_view(view: &View, layout: Layout, evaluator_version: u32) -> [u8; 32] {
    measure_key(
        evaluator_version,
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

/// Entrada en disco, en orden fijo: magia, versión de formato, versión del
/// evaluador y clave; la medida; y al final el Blake3 de todo lo anterior.
/// `format_version` es un parámetro para poder forjar entradas de versión
/// desconocida en las pruebas; la publicación real usa [`FORMAT_VERSION`].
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

/// Decodifica una entrada solo si el formato y el evaluador son los
/// pedidos, la clave almacenada es la pedida y la suma cuadra. Cualquier
/// desviación devuelve `None`: sin reutilización silenciosa incorrecta.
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

/// Caché local en disco de medidas opacas, una entrada por fotograma.
///
/// Abrirla no crea el directorio: se crea al publicar la primera medida.
/// Guardar nunca devuelve error a la evaluación; si no se puede publicar,
/// la medida se recalcula en la próxima vez.
#[derive(Debug)]
pub struct MeasureCache {
    dir: PathBuf,
    evaluator_version: u32,
    seq: AtomicU64,
}

impl MeasureCache {
    /// Caché con la versión del evaluador vigente.
    pub fn open(dir: impl Into<PathBuf>) -> Self {
        Self::with_evaluator_version(dir, MEASURE_EVALUATOR_VERSION)
    }

    /// Caché que solo reutiliza entradas de la versión del evaluador
    /// indicada. Sirve para invalidar por completo las medidas guardadas
    /// al cambiar el evaluador y para comprobarlo en las pruebas.
    pub fn with_evaluator_version(dir: impl Into<PathBuf>, evaluator_version: u32) -> Self {
        Self {
            dir: dir.into(),
            evaluator_version,
            seq: AtomicU64::new(0),
        }
    }

    /// Versión del evaluador a la que pertenecen las entradas reutilizables.
    pub fn evaluator_version(&self) -> u32 {
        self.evaluator_version
    }

    fn entry_path(&self, key: &[u8; 32]) -> PathBuf {
        self.dir.join(format!("{}.bin", hex(key)))
    }

    /// Busca la medida de una clave. Un temporal huérfano de una
    /// publicación interrumpida no cuenta: la entrada solo existe tras el
    /// renombrado.
    pub fn lookup(&self, key: &[u8; 32]) -> Lookup {
        match fs::read(self.entry_path(key)) {
            Ok(bytes) => decode_entry(&bytes, key, self.evaluator_version)
                .map_or(Lookup::Rejected, Lookup::Hit),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Lookup::Miss,
            Err(_) => Lookup::Rejected,
        }
    }

    /// Publica una medida de forma atómica: escribe un temporal único en
    /// el mismo directorio, lo sincroniza y lo renombra sobre la entrada.
    /// Quien lee ve la entrada completa anterior o la nueva, nunca una a
    /// medias. Si algo falla, retira el temporal y no publica nada.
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
