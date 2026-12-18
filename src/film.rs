//! Montaje de planos sobre un mundo compartido.
//!
//! Una película declara sus planos en orden de salida. Cada plano lleva su
//! intervalo [inicio, fin), su origen en el reloj del mundo y su cámara. La
//! cámara puede cambiar al cortar; el mundo no se reinicia: el sujeto sigue
//! el reloj del mundo y solo la cámara cambia de plano.
use crate::planner::{
    CUT_DISPLACEMENT_THRESHOLD_PX, CutContinuity, CutSample, CutVerdict, Diagnostic, Displacement,
    Measurement, Occlusion, assess_cut, failure_at, measure_view,
};
use crate::scene::{Centimeter, Layout, View};
use glam::Vec3;
use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::error::Error;
use std::fmt;
use std::fs;
use std::ops::Deref;

/// Identificador del esquema de la película.
pub const SCHEMA: &str = "saiakera.film.v1";

/// La película no se puede leer o no cumple el contrato.
pub const INVALID_SCENE: &str = "invalid_scene";
/// Los argumentos del comando no son utilizables.
pub const INVALID_ARGUMENT: &str = "invalid_argument";
/// El fotograma pedido está fuera del montaje.
pub const FRAME_OUT_OF_RANGE: &str = "frame_out_of_range";
/// Hay un hueco entre planos del montaje.
pub const GAP_IN_TIMELINE: &str = "gap_in_timeline";
/// Dos planos del montaje se solapan.
pub const OVERLAPPING_SHOTS: &str = "overlapping_shots";
/// Un identificador de plano está repetido.
pub const DUPLICATE_SHOT_ID: &str = "duplicate_shot_id";
/// Una referencia (sujeto o plano) no existe en la película.
pub const UNKNOWN_REFERENCE: &str = "unknown_reference";
/// Un intervalo de regla no tiene fotogramas en la toma.
pub const EMPTY_INTERVAL: &str = "empty_interval";
/// Un evento cae fuera de la toma: el montaje, el mundo o el plano declarado.
pub const EVENT_OUT_OF_RANGE: &str = "event_out_of_range";
/// Un identificador de evento está repetido.
pub const DUPLICATE_EVENT_ID: &str = "duplicate_event_id";
/// Sujeto estable de Puerto: la sonda.
pub const PROBE_SUBJECT: &str = "probe";
/// El parche de reparación pertenece a otra revisión de la película.
pub const STALE_REVISION: &str = "stale_revision";
/// El parche apunta a un plano distinto del autorizado para reparar.
pub const UNAUTHORIZED_SHOT: &str = "unauthorized_shot";
/// El final de cámara del parche no está en la lista autorizada.
pub const END_NOT_ALLOWED: &str = "end_not_allowed";
/// El parche no es un parche de reparación legible o toca campos ajenos.
pub const INVALID_PATCH: &str = "invalid_patch";
/// Única propiedad reparable de un plano: su cámara. Ni el plano anterior,
/// ni el reloj (intervalo u origen en el mundo), ni las reglas, los
/// acontecimientos o la regla de continuidad se pueden tocar por un parche.
pub const AUTHORIZED_PROPERTY: &str = "camera_end_cm";
/// La tasa de fotogramas declarada es nula o está fuera de presupuesto.
pub const INVALID_FRAME_RATE: &str = "invalid_frame_rate";
/// Un rango supera el presupuesto de fotogramas antes de reservar recursos.
pub const FRAME_BUDGET_EXCEEDED: &str = "frame_budget_exceeded";
/// Presupuesto de fotogramas del montaje completo.
pub const MAX_FRAMES: u32 = 1_000_000;
/// Presupuesto de planos del montaje.
pub const MAX_SHOTS: usize = 64;
/// Presupuesto de cada componente de la tasa racional.
pub const MAX_RATE_COMPONENT: u32 = 1_000_000;

fn default_subject() -> ActorId {
    ActorId::from(PROBE_SUBJECT)
}

fn default_min_displacement_px() -> f32 {
    CUT_DISPLACEMENT_THRESHOLD_PX
}

fn is_zero(value: &u16) -> bool {
    *value == 0
}

/// Máximo común divisor por Euclides, para reducir fracciones exactas.
fn gcd(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a
}

/// Nuevos tipos de identificador por concepto (SAI-043).
///
/// En v1 todos eran `String` pelado: el tipo no impedía entregar el
/// identificador de una película donde iba el de un plano, ni el de
/// una toma donde iba el de un actor. Cada envoltura es transparente
/// en serde (`#[serde(transparent)]` sobre `String`) y en el esquema
/// JSON (delega en el esquema de `String` en línea), así que los
/// documentos v1 se leen y se escriben byte a byte igual. La
/// validación de forma sigue en [`Film::validate`] /
/// `takes::valid_take_id`: envolver no valida, distingue.
macro_rules! id_newtype {
    ($name:ident, $doc:literal) => {
        #[doc = $doc]
        #[derive(
            Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(pub String);
        impl JsonSchema for $name {
            fn inline_schema() -> bool {
                true
            }
            fn schema_name() -> Cow<'static, str> {
                Cow::Borrowed(stringify!($name))
            }
            fn json_schema(generator: &mut SchemaGenerator) -> Schema {
                String::json_schema(generator)
            }
        }
        impl $name {
            /// Construye el identificador desde cualquier texto.
            pub fn new(value: impl Into<String>) -> Self {
                Self(value.into())
            }
            /// El texto del identificador.
            pub fn as_str(&self) -> &str {
                &self.0
            }
            /// El texto del identificador, consumiendo el envoltorio.
            pub fn into_string(self) -> String {
                self.0
            }
        }
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
        impl Deref for $name {
            type Target = String;
            fn deref(&self) -> &String {
                &self.0
            }
        }
        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }
        impl AsRef<String> for $name {
            fn as_ref(&self) -> &String {
                &self.0
            }
        }
        impl From<String> for $name {
            fn from(value: String) -> Self {
                Self(value)
            }
        }
        impl From<&str> for $name {
            fn from(value: &str) -> Self {
                Self(value.to_string())
            }
        }
        impl From<&String> for $name {
            fn from(value: &String) -> Self {
                Self(value.clone())
            }
        }
        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.0
            }
        }
        impl PartialEq<str> for $name {
            fn eq(&self, other: &str) -> bool {
                self.0 == other
            }
        }
        impl PartialEq<&str> for $name {
            fn eq(&self, other: &&str) -> bool {
                self.0 == *other
            }
        }
        impl PartialEq<String> for $name {
            fn eq(&self, other: &String) -> bool {
                &self.0 == other
            }
        }
        impl PartialEq<&String> for $name {
            fn eq(&self, other: &&String) -> bool {
                &self.0 == *other
            }
        }
        impl PartialEq<$name> for String {
            fn eq(&self, other: &$name) -> bool {
                self == &other.0
            }
        }
        impl PartialEq<$name> for &str {
            fn eq(&self, other: &$name) -> bool {
                *self == other.0.as_str()
            }
        }
        impl PartialEq<$name> for &String {
            fn eq(&self, other: &$name) -> bool {
                *self == &other.0
            }
        }
    };
}

id_newtype!(
    FilmId,
    "Identificador de la película (campo `film` v1): nombra el montaje completo, no un plano ni una toma."
);
id_newtype!(
    ActorId,
    "Identificador de actor: el sujeto estable al que miran reglas y eventos. En Puerto es `probe`; en `modulos`, la instancia objetivo."
);
id_newtype!(
    ShotId,
    "Identificador de plano del montaje (campo `id` de cada `Shot`): único entre los planos de una película."
);
id_newtype!(
    EventId,
    "Identificador de acontecimiento de la película (campo `id` de `FilmEvent`): único entre los eventos declarados."
);
id_newtype!(
    TakeId,
    "Identificador de toma del almacén (SAI-008): Blake3 del contenido, 64 hex minúsculas; nombra un fichero inmutable de `tomas`, no un plano."
);

/// Posición de fotograma en un reloj concreto (SAI-043).
///
/// En v1 los tres relojes eran `u32` pelado e intercambiables por
/// error: el fotograma de montaje (salida), el del mundo (acción
/// compartida) y el local (dentro del plano) se distinguen ahora por
/// tipo. Transparentes en serde sobre `u32` y en el esquema JSON en
/// línea, como los identificadores.
macro_rules! frame_newtype {
    ($name:ident, $doc:literal) => {
        #[doc = $doc]
        #[derive(
            Clone,
            Copy,
            Debug,
            Default,
            PartialEq,
            Eq,
            PartialOrd,
            Ord,
            Hash,
            Serialize,
            Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(pub u32);
        impl JsonSchema for $name {
            fn inline_schema() -> bool {
                true
            }
            fn schema_name() -> Cow<'static, str> {
                Cow::Borrowed(stringify!($name))
            }
            fn json_schema(generator: &mut SchemaGenerator) -> Schema {
                u32::json_schema(generator)
            }
        }
        impl $name {
            /// El índice entero del fotograma en su reloj.
            pub fn get(self) -> u32 {
                self.0
            }
        }
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}", self.0)
            }
        }
        impl From<u32> for $name {
            fn from(frame: u32) -> Self {
                Self(frame)
            }
        }
        impl From<u16> for $name {
            fn from(frame: u16) -> Self {
                Self(u32::from(frame))
            }
        }
        impl From<$name> for u32 {
            fn from(frame: $name) -> Self {
                frame.0
            }
        }
    };
}

frame_newtype!(
    MontageFrame,
    "Fotograma del montaje de salida (reloj global de pantalla): el índice que cuentan `frame`, `start` y `end` de un plano."
);
frame_newtype!(
    WorldFrame,
    "Fotograma del reloj del mundo (reloj global de la acción): el índice del que cuelga `world_origin` y lo que la acción muestra sin reiniciarse al cortar."
);
frame_newtype!(
    LocalFrame,
    "Fotograma dentro del plano (reloj local): 0 en el primer fotograma del plano y `len - 1` en el último; es el que mueve la cámara de ese plano."
);

/// Intervalo semiabierto `[start, end)` de fotogramas en un reloj:
/// `end` es el primer fotograma fuera del intervalo, como en
/// `Shot.start`/`Shot.end` y en las ventanas de `FilmRules`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FrameInterval {
    /// Primer fotograma dentro del intervalo (incluido).
    pub start: u32,
    /// Primer fotograma fuera del intervalo (excluido).
    pub end: u32,
}
impl FrameInterval {
    /// Fotogramas del intervalo: `end - start` (0 si está vacío).
    pub fn len(self) -> u32 {
        self.end.saturating_sub(self.start)
    }
    /// Si el intervalo no contiene ningún fotograma.
    pub fn is_empty(self) -> bool {
        self.len() == 0
    }
    /// Si `frame` cae dentro: `start <= frame < end`.
    pub fn contains(self, frame: u32) -> bool {
        frame >= self.start && frame < self.end
    }
}

/// Tasa de fotogramas racional exacta, en fotogramas por segundo.
///
/// Es la superficie nueva de reloj: `24000/1001` se guarda y se lee sin
/// pasar por un entero ni por un flotante. El `fps` entero de v1 sigue
/// declarando la aproximación entera para las superficies que aún lo
/// consumen (`guide`, la vista de escena); cuando `frame_rate` está
/// presente, manda en todos los tiempos del montaje.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FrameRate {
    pub numerator: u32,
    pub denominator: u32,
}
impl FrameRate {
    /// Segundos exactos que ocupa `frame` fotogramas a esta tasa,
    /// reducidos a fracción. Sin flotantes: el producto cabe en `u128`
    /// para todo fotograma `u64` y componentes dentro de presupuesto.
    pub fn time_at(self, frame: u64) -> TimeFraction {
        let num = u128::from(self.denominator) * u128::from(frame);
        let den = u64::from(self.numerator.max(1));
        let g = gcd(num, u128::from(den));
        let g = if g == 0 { 1 } else { g };
        TimeFraction {
            numerator: num / g,
            denominator: (u128::from(den) / g) as u64,
        }
    }
}

/// Instante exacto en segundos, como fracción reducida `numerador /
/// denominador`. El inicio del fotograma `n` es `n` veces el periodo:
/// a `24000/1001`, el fotograma 24000 empieza en `1001/1` segundos.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct TimeFraction {
    pub numerator: u128,
    pub denominator: u64,
}
impl TimeFraction {
    /// Valor en segundos como flotante, para el campo heredado de v1
    /// y para alimentar la vista; nunca para comprobar tiempos.
    pub fn to_f64(self) -> f64 {
        self.numerator as f64 / self.denominator.max(1) as f64
    }
}

/// Error de la película con código estable para el cliente.
#[derive(Debug, Clone)]
pub struct FilmError {
    /// Código estable, legible sin interpretar texto humano.
    pub code: &'static str,
    /// Explicación para la persona que lee el error.
    pub message: String,
}
impl FilmError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}
impl fmt::Display for FilmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl Error for FilmError {}
impl Serialize for FilmError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            error: Detail<'a>,
        }
        #[derive(Serialize)]
        struct Detail<'a> {
            code: &'a str,
            message: &'a str,
        }
        Body {
            error: Detail {
                code: self.code,
                message: &self.message,
            },
        }
        .serialize(serializer)
    }
}

/// Una película: planos en orden sobre un mundo compartido.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Film {
    pub version: u8,
    /// Identificador de la película.
    pub film: FilmId,
    /// Fotogramas por segundo del montaje, superficie v1.
    ///
    /// Las entradas actuales lo declaran entero y siguen siendo
    /// válidas tal cual. Una entrada con `frame_rate` puede omitirlo
    /// (vale 0 y no se serializa) o declarar la aproximación entera
    /// que las superficies v1 (`guide`, vista) siguen consumiendo; en
    /// ese caso la tasa racional manda en los tiempos del montaje.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub fps: u16,
    /// Tasa de fotogramas racional exacta, si se declara.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_rate: Option<FrameRate>,
    /// Planos del montaje, en orden de salida.
    pub shots: Vec<Shot>,
    /// Sujeto estable de las reglas y los eventos. En Puerto, la sonda.
    #[serde(default = "default_subject")]
    pub subject: ActorId,
    /// Reglas de visibilidad de Puerto sobre el montaje, si se declaran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules: Option<FilmRules>,
    /// Acontecimientos anclados a un reloj identificado, si se declaran.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<FilmEvent>,
    /// Conservación del sentido del movimiento en los cortes, si se pide.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuity: Option<ContinuityRule>,
}

/// Reloj al que pertenece una regla o un acontecimiento.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Clock {
    /// Tiempo de la acción en el mundo. Mover un corte no desplaza el instante.
    World,
    /// Fotograma del montaje de salida. Mover un corte sí lo desplaza en el mundo.
    Montage,
}

/// Reglas de visibilidad de Puerto sobre el montaje completo.
///
/// La ventana oculta es `[0, keep_hidden_until)` y la de revelación,
/// `[show_from, ...)`, ambas en el reloj declarado. La nota estética, si
/// existe, se conserva en el informe y no altera el veredicto geométrico.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FilmRules {
    /// Reloj en el que se expresan las ventanas.
    pub clock: Clock,
    /// Fin exclusivo de la ventana oculta, en el reloj declarado.
    pub keep_hidden_until: u32,
    /// Visibilidad máxima tolerada en la ventana oculta, en porcentaje.
    pub max_visible_before_pct: u8,
    /// Primer fotograma de la revelación, en el reloj declarado.
    pub show_from: u32,
    /// Visibilidad mínima exigida en la revelación, en porcentaje.
    pub min_visible_pct: u8,
    /// Ocupación mínima de pantalla en la revelación, en porcentaje.
    pub min_screen_pct: u8,
    /// Nota estética libre: no cambia el veredicto geométrico.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Conservación de la dirección del movimiento a través de los cortes.
///
/// El sentido se comprueba comparando los desplazamientos internos de
/// los planos vecinos: el salto de encuadre del corte no cuenta. Solo
/// se exige si `preserve_direction` es verdadero; en caso contrario el
/// informe mide el sentido pero permite el mismo corte, sin juzgar si
/// un salto intencional es artístico.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ContinuityRule {
    /// Si se pide conservar el sentido del movimiento en los cortes.
    pub preserve_direction: bool,
    /// Desplazamiento mínimo comprobable, en píxeles del fotograma.
    #[serde(default = "default_min_displacement_px")]
    pub min_displacement_px: f32,
}

/// Acontecimiento vinculado a un reloj identificado y a un sujeto estable.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FilmEvent {
    /// Identificador único del acontecimiento.
    pub id: EventId,
    /// Reloj al que pertenece el instante.
    pub clock: Clock,
    /// Instante en el reloj declarado: fotograma de mundo o de montaje.
    pub at: u32,
    /// Sujeto estable al que se refiere; debe ser el de la película.
    pub subject: ActorId,
    /// Plano al que se acota el acontecimiento, si se declara.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shot: Option<ShotId>,
    /// Nota estética libre: no cambia el veredicto geométrico.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Un plano del montaje.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Shot {
    /// Identificador único del plano.
    pub id: ShotId,
    /// Primer fotograma del plano en el montaje.
    pub start: u32,
    /// Último fotograma del plano en el montaje, exclusivo.
    pub end: u32,
    /// Fotograma del mundo en el que arranca el plano.
    pub world_origin: u32,
    /// Recorrido final de la cámara del plano, en centímetros.
    pub camera_end_cm: u16,
}

impl Shot {
    /// Fotogramas del plano: `end - start` en el montaje.
    pub fn frame_count(&self) -> u32 {
        self.end.saturating_sub(self.start)
    }

    /// Intervalo del plano en el reloj del montaje, `[start, end)`.
    pub fn montage_interval(&self) -> FrameInterval {
        FrameInterval {
            start: self.start,
            end: self.end,
        }
    }

    /// Intervalo del plano en el reloj del mundo,
    /// `[world_origin, world_origin + frame_count)`.
    pub fn world_interval(&self) -> FrameInterval {
        FrameInterval {
            start: self.world_origin,
            end: self.world_origin.saturating_add(self.frame_count()),
        }
    }

    /// Si un fotograma de montaje pertenece a este plano.
    pub fn contains_montage(&self, frame: MontageFrame) -> bool {
        self.montage_interval().contains(frame.get())
    }

    /// Fotograma local de un fotograma de montaje del plano, si cae
    /// dentro de `[start, end)`: la inversa desplaza por `start`.
    pub fn local_of_montage(&self, frame: MontageFrame) -> Option<LocalFrame> {
        self.contains_montage(frame)
            .then(|| LocalFrame(frame.get() - self.start))
    }

    /// Fotograma de montaje de un fotograma local del plano, si es
    /// `< frame_count`: la inversa de [`Shot::local_of_montage`].
    pub fn montage_of_local(&self, local: LocalFrame) -> Option<MontageFrame> {
        (local.get() < self.frame_count()).then(|| MontageFrame(self.start + local.get()))
    }

    /// Fotograma del mundo de un fotograma local del plano, si es
    /// `< frame_count`: desplaza por `world_origin`.
    pub fn world_of_local(&self, local: LocalFrame) -> Option<WorldFrame> {
        (local.get() < self.frame_count()).then(|| WorldFrame(self.world_origin + local.get()))
    }

    /// Fotograma local de un fotograma del mundo que cae en el
    /// intervalo del plano en el mundo, si cae.
    pub fn local_of_world(&self, world: WorldFrame) -> Option<LocalFrame> {
        self.world_interval()
            .contains(world.get())
            .then(|| LocalFrame(world.get() - self.world_origin))
    }

    /// Fotograma de montaje de un fotograma del mundo del plano, si
    /// cae en su intervalo del mundo: compone las dos anteriores.
    pub fn montage_of_world(&self, world: WorldFrame) -> Option<MontageFrame> {
        self.local_of_world(world)
            .and_then(|local| self.montage_of_local(local))
    }

    /// Recorrido final de la cámara en metros del mundo: la
    /// conversión cm→m de [`Centimeter::to_meters`] sobre el campo
    /// declarado en centímetros. Superficie de la librería: el
    /// binario sigue declarando y comparando el entero en cm de v1.
    #[allow(dead_code)]
    pub fn camera_end_m(&self) -> f32 {
        Centimeter::from(self.camera_end_cm).to_meters()
    }
}

/// Posición en el espacio.
#[derive(Clone, Copy, Debug, Serialize, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}
impl From<Vec3> for Point {
    fn from(v: Vec3) -> Self {
        Self {
            x: v.x,
            y: v.y,
            z: v.z,
        }
    }
}

/// Medida geométrica del sujeto en un fotograma del montaje.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct ShotMeasurement {
    /// Píxeles del sujeto dentro del fotograma.
    pub isolated_px: u32,
    /// Píxeles del sujeto que se ven.
    pub visible_px: u32,
    /// Si el sujeto toca el borde del encuadre.
    pub clipped: bool,
    /// Estado geométrico del sujeto en el fotograma.
    pub diagnostic: Diagnostic,
    /// Qué tapa al sujeto en el fotograma, si algo lo tapa.
    pub occlusion: Option<Occlusion>,
}
impl From<Measurement> for ShotMeasurement {
    fn from(m: Measurement) -> Self {
        Self {
            isolated_px: m.isolated_px,
            visible_px: m.visible_px,
            clipped: m.clipped,
            diagnostic: m.diagnostic,
            occlusion: m.occlusion,
        }
    }
}

/// Consulta de un fotograma del montage.
#[derive(Clone, Debug, Serialize)]
pub struct FrameQuery {
    /// Identificador del esquema de la consulta.
    pub schema: &'static str,
    /// Identificador de la película.
    pub film: FilmId,
    /// Fotogramas por segundo del montaje, superficie v1.
    pub fps: u16,
    /// Tasa racional efectiva del montaje.
    pub frame_rate: FrameRate,
    /// Plano al que pertenece el fotograma.
    pub shot: ShotId,
    /// Fotograma dentro del plano.
    pub local_frame: u32,
    /// Fotograma del mundo.
    pub world_frame: u32,
    /// Instante exacto de inicio del fotograma en el montaje.
    pub montage_time: TimeFraction,
    /// Instante exacto del mundo correspondiente a este fotograma.
    pub world_time_fraction: TimeFraction,
    /// Tiempo del mundo, en segundos.
    pub world_time: f64,
    /// Recorrido final de la cámara del plano, en centímetros.
    pub camera_end_cm: u16,
    /// Posición de la cámara.
    pub eye: Point,
    /// Posición del sujeto en el mundo.
    pub probe: Point,
    /// Medida del sujeto en este fotograma.
    pub measurement: ShotMeasurement,
    /// Motivo de fallo bajo las reglas declaradas, si el fotograma incumple.
    /// Sin reglas declaradas el campo se omite, como en la lectura de SAI-001.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<&'static str>,
}

/// Plano del montaje, con su intervalo y su origen en el mundo.
#[derive(Clone, Debug, Serialize)]
pub struct ShotInfo {
    pub id: ShotId,
    /// Primer fotograma del plano en el montaje.
    pub start: u32,
    /// Último fotograma del plano en el montaje, exclusivo.
    pub end: u32,
    /// Fotogramas del plano.
    pub frames: u32,
    /// Instante exacto de inicio del plano en el montaje.
    pub start_time: TimeFraction,
    /// Instante exacto de fin del plano en el montaje, exclusivo.
    pub end_time: TimeFraction,
    /// Fotograma del mundo en el que arranca el plano.
    pub world_origin: u32,
    /// Fotograma del mundo en el que termina el plano, exclusivo.
    pub world_end: u32,
    /// Recorrido final de la cámara del plano, en centímetros.
    pub camera_end_cm: u16,
}
impl ShotInfo {
    fn from_shot(s: &Shot, rate: FrameRate) -> Self {
        Self {
            id: s.id.clone(),
            start: s.start,
            end: s.end,
            frames: s.end - s.start,
            start_time: rate.time_at(u64::from(s.start)),
            end_time: rate.time_at(u64::from(s.end)),
            world_origin: s.world_origin,
            world_end: s.world_origin + (s.end - s.start),
            camera_end_cm: s.camera_end_cm,
        }
    }
}

/// Corte entre dos planos: el último fotograma del anterior y el primero del
/// siguiente, con el mismo reloj.
#[derive(Clone, Debug, Serialize)]
pub struct Cut {
    /// Identificador del plano anterior.
    pub from: ShotId,
    /// Identificador del plano siguiente.
    pub to: ShotId,
    /// Último fotograma del plano anterior.
    pub before: FrameQuery,
    /// Primer fotograma del plano siguiente.
    pub after: FrameQuery,
}

/// Primer incumplimiento de las reglas, con sus tres coordenadas.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct FailurePoint {
    /// Fotograma del montaje.
    pub montage_frame: u32,
    /// Plano del fotograma.
    pub shot: ShotId,
    /// Fotograma dentro del plano.
    pub local_frame: u32,
    /// Fotograma del mundo.
    pub world_frame: u32,
    /// Motivo del incumplimiento.
    pub reason: &'static str,
}

/// Primer fotograma de cada plano que entra en la ventana de revelación.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct RevealStart {
    /// Fotograma del montaje.
    pub montage_frame: u32,
    /// Plano que entra en la revelación.
    pub shot: ShotId,
    /// Fotograma dentro del plano.
    pub local_frame: u32,
    /// Fotograma del mundo.
    pub world_frame: u32,
}

/// Veredicto geométrico del montaje bajo las reglas declaradas.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct FilmVerdict {
    /// Reloj en el que se evaluaron las ventanas.
    pub clock: Clock,
    /// Sujeto estable evaluado.
    pub subject: ActorId,
    /// Si el montaje cumple todas las reglas.
    pub passed: bool,
    /// Fotogramas del montaje que incumplen alguna regla.
    pub failed_frames: u32,
    /// Primer fotograma que incumple, si existe.
    pub first_failure: Option<FailurePoint>,
    /// Visibilidad máxima en la ventana oculta, en porcentaje.
    pub hidden_max_pct: f64,
    /// Visibilidad mínima en la ventana de revelación, en porcentaje.
    pub reveal_min_pct: f64,
    /// Dónde empieza la revelación en cada plano que la alcanza.
    pub reveal_starts: Vec<RevealStart>,
}

/// Acontecimiento resuelto a sus coordenadas de montaje, plano y mundo.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct ResolvedEvent {
    /// Identificador del acontecimiento.
    pub id: EventId,
    /// Reloj declarado.
    pub clock: Clock,
    /// Sujeto declarado.
    pub subject: ActorId,
    /// Instante declarado, en su reloj.
    pub declared_at: u32,
    /// Fotograma del montaje (instante global de salida).
    pub montage_frame: u32,
    /// Plano al que pertenece el instante.
    pub shot: ShotId,
    /// Fotograma dentro del plano (instante local).
    pub local_frame: u32,
    /// Fotograma del mundo.
    pub world_frame: u32,
    /// Plano declarado como acotación, si existe.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub declared_shot: Option<ShotId>,
    /// Nota estética declarada, si existe. No altera el veredicto.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Informe del montaje.
#[derive(Clone, Debug, Serialize)]
pub struct FilmReport {
    /// Identificador del esquema de la película.
    pub schema: &'static str,
    /// Identificador de la película.
    pub film: FilmId,
    /// Fotogramas por segundo del montaje, superficie v1.
    pub fps: u16,
    /// Tasa racional efectiva del montaje.
    pub frame_rate: FrameRate,
    /// Fotogramas del montaje.
    pub frames: u32,
    /// Duración exacta del montaje, en segundos fraccionarios.
    pub duration: TimeFraction,
    /// Planos del montaje, en orden de salida.
    pub shots: Vec<ShotInfo>,
    /// Cortes entre planos, con la consulta de sus dos lados.
    pub cuts: Vec<Cut>,
    /// Continuidad del movimiento en cada corte, si se declaró la regla.
    /// Va en el mismo orden que `cuts`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub continuity: Vec<CutContinuity>,
    /// Reglas declaradas, si existen.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rules: Option<FilmRules>,
    /// Veredicto geométrico, si hay reglas declaradas.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verdict: Option<FilmVerdict>,
    /// Acontecimientos resueltos, si se declararon.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<ResolvedEvent>,
}

/// Ubicación de un fotograma del montaje.
#[derive(Clone, Debug)]
pub struct Placement {
    /// Plano al que pertenece el fotograma.
    pub shot: Shot,
    /// Fotograma dentro del plano.
    pub local_frame: u32,
    /// Fotograma del mundo.
    pub world_frame: u32,
}
/// Los accesores tipados son superficie de la librería para
/// consumidores externos (SAI-023); el binario sigue leyendo los
/// campos enteros de v1.
#[allow(dead_code)]
impl Placement {
    /// El mismo fotograma en el reloj del montaje (salida), tipado:
    /// `start` del plano más el local.
    pub fn montage(&self) -> MontageFrame {
        MontageFrame(self.shot.start + self.local_frame)
    }
    /// El mismo fotograma en el reloj local del plano, tipado.
    pub fn local(&self) -> LocalFrame {
        LocalFrame(self.local_frame)
    }
    /// El mismo fotograma en el reloj del mundo, tipado.
    pub fn world(&self) -> WorldFrame {
        WorldFrame(self.world_frame)
    }
}

/// Instante localizado en las tres coordenadas.
#[derive(Clone, Debug)]
struct Instant {
    montage_frame: u32,
    shot: ShotId,
    local_frame: u32,
    world_frame: u32,
}

/// Identificadores de plano y de película: los mismos límites que en v1.
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 48
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

impl Film {
    /// Tasa efectiva del montaje: la racional declarada o, en su
    /// defecto, el `fps` entero de v1 como fracción sobre 1.
    pub fn rate(&self) -> FrameRate {
        self.frame_rate.unwrap_or(FrameRate {
            numerator: u32::from(self.fps.max(1)),
            denominator: 1,
        })
    }

    /// Instante exacto de inicio del fotograma de montaje `frame`, en
    /// segundos fraccionarios reducidos. Acepta índices grandes sin
    /// pasar por la superficie `u16` de la vista: el fotograma 24000
    /// a `24000/1001` empieza exactamente en `1001` segundos.
    pub fn time_at_frame(&self, frame: u64) -> TimeFraction {
        self.rate().time_at(frame)
    }

    /// Instante exacto de inicio del fotograma de mundo `frame`.
    pub fn time_at_world_frame(&self, frame: u64) -> TimeFraction {
        self.rate().time_at(frame)
    }

    /// Duración exacta del montaje completo.
    pub fn duration(&self) -> TimeFraction {
        self.time_at_frame(u64::from(self.frames()))
    }

    /// Valida el montaje: orden de salida, huecos, solapes e identificadores.
    pub fn validate(&self) -> Result<(), FilmError> {
        if self.version != 1 {
            return Err(FilmError::new(
                INVALID_SCENE,
                "Solo se admite la versión 1 de la película",
            ));
        }
        if !valid_id(&self.film) {
            return Err(FilmError::new(
                INVALID_SCENE,
                "Identificador de película incorrecto",
            ));
        }
        if self.fps == 0 && self.frame_rate.is_none() {
            return Err(FilmError::new(
                INVALID_SCENE,
                "$.fps: falta la frecuencia entera o la tasa racional frame_rate",
            ));
        }
        if self.fps != 0 && !(1..=60).contains(&self.fps) {
            return Err(FilmError::new(
                INVALID_SCENE,
                format!("$.fps: frecuencia no válida: {} (1..=60)", self.fps),
            ));
        }
        if let Some(rate) = &self.frame_rate {
            if rate.numerator == 0 {
                return Err(FilmError::new(
                    INVALID_FRAME_RATE,
                    "$.frame_rate.numerator: la tasa no puede ser nula",
                ));
            }
            if rate.denominator == 0 {
                return Err(FilmError::new(
                    INVALID_FRAME_RATE,
                    "$.frame_rate.denominator: la tasa no puede ser nula",
                ));
            }
            if rate.numerator > MAX_RATE_COMPONENT {
                return Err(FilmError::new(
                    INVALID_FRAME_RATE,
                    format!(
                        "$.frame_rate.numerator: {} supera el presupuesto de {MAX_RATE_COMPONENT}",
                        rate.numerator
                    ),
                ));
            }
            if rate.denominator > MAX_RATE_COMPONENT {
                return Err(FilmError::new(
                    INVALID_FRAME_RATE,
                    format!(
                        "$.frame_rate.denominator: {} supera el presupuesto de {MAX_RATE_COMPONENT}",
                        rate.denominator
                    ),
                ));
            }
            let num = u128::from(rate.numerator);
            let den = u128::from(rate.denominator);
            if num > 1000 * den {
                return Err(FilmError::new(
                    INVALID_FRAME_RATE,
                    "$.frame_rate: la tasa supera los 1000 fotogramas por segundo",
                ));
            }
            if den > 1000 * num {
                return Err(FilmError::new(
                    INVALID_FRAME_RATE,
                    "$.frame_rate: la tasa es inferior a 1/1000 fotogramas por segundo",
                ));
            }
        }
        if self.shots.is_empty() || self.shots.len() > MAX_SHOTS {
            return Err(FilmError::new(
                INVALID_SCENE,
                format!("$.shots: una película lleva entre 1 y {MAX_SHOTS} planos"),
            ));
        }
        let mut ids: BTreeSet<&str> = BTreeSet::new();
        let mut expected = 0u32;
        for (index, shot) in self.shots.iter().enumerate() {
            if !valid_id(&shot.id) {
                return Err(FilmError::new(
                    INVALID_SCENE,
                    format!("$.shots[{index}].id: identificador incorrecto: {}", shot.id),
                ));
            }
            if !ids.insert(shot.id.as_str()) {
                return Err(FilmError::new(
                    DUPLICATE_SHOT_ID,
                    format!("$.shots[{index}].id: el plano {} está repetido", shot.id),
                ));
            }
            if shot.montage_interval().is_empty() {
                return Err(FilmError::new(
                    EMPTY_INTERVAL,
                    format!(
                        "$.shots[{index}].end: el plano {} no tiene fotogramas ([{}, {}) vacío)",
                        shot.id, shot.start, shot.end
                    ),
                ));
            }
            if shot.end > MAX_FRAMES {
                return Err(FilmError::new(
                    FRAME_BUDGET_EXCEEDED,
                    format!(
                        "$.shots[{index}].end: {} fotogramas superan el presupuesto de {MAX_FRAMES}",
                        shot.end
                    ),
                ));
            }
            if shot.camera_end_cm > 900 {
                return Err(FilmError::new(
                    INVALID_SCENE,
                    format!(
                        "$.shots[{index}].camera_end_cm: la cámara del plano {} supera el carril de 900 cm",
                        shot.id
                    ),
                ));
            }
            if shot
                .world_origin
                .checked_add(shot.end - shot.start)
                .is_none()
            {
                return Err(FilmError::new(
                    FRAME_BUDGET_EXCEEDED,
                    format!(
                        "$.shots[{index}].world_origin: el reloj del mundo del plano {} desborda el presupuesto",
                        shot.id
                    ),
                ));
            }
            if shot.start < expected {
                return Err(FilmError::new(
                    OVERLAPPING_SHOTS,
                    format!(
                        "$.shots[{index}].start: el plano {} se solapa con el anterior",
                        shot.id
                    ),
                ));
            }
            if shot.start > expected {
                return Err(FilmError::new(
                    GAP_IN_TIMELINE,
                    format!(
                        "$.shots[{index}].start: faltan fotogramas entre {expected} y {}",
                        shot.start
                    ),
                ));
            }
            expected = shot.end;
        }
        if !valid_id(&self.subject) {
            return Err(FilmError::new(
                INVALID_SCENE,
                format!("$.subject: identificador incorrecto: {}", self.subject),
            ));
        }
        if self.subject != PROBE_SUBJECT {
            return Err(FilmError::new(
                UNKNOWN_REFERENCE,
                format!(
                    "$.subject: el sujeto {} no existe en Puerto; el único sujeto estable es {}",
                    self.subject, PROBE_SUBJECT
                ),
            ));
        }
        if let Some(rules) = &self.rules {
            self.validate_rules(rules)?;
        }
        if let Some(rule) = &self.continuity
            && (!rule.min_displacement_px.is_finite() || rule.min_displacement_px < 0.0)
        {
            return Err(FilmError::new(
                INVALID_SCENE,
                "$.continuity.min_displacement_px: el umbral debe ser un número no negativo",
            ));
        }
        let mut event_ids: BTreeSet<&str> = BTreeSet::new();
        for (index, event) in self.events.iter().enumerate() {
            if !valid_id(&event.id) {
                return Err(FilmError::new(
                    INVALID_SCENE,
                    format!(
                        "$.events[{index}].id: identificador incorrecto: {}",
                        event.id
                    ),
                ));
            }
            if !event_ids.insert(event.id.as_str()) {
                return Err(FilmError::new(
                    DUPLICATE_EVENT_ID,
                    format!(
                        "$.events[{index}].id: el acontecimiento {} está repetido",
                        event.id
                    ),
                ));
            }
            self.resolve_event(index, event)?;
        }
        Ok(())
    }

    /// Valida las ventanas de las reglas y que tengan fotogramas en la toma.
    fn validate_rules(&self, rules: &FilmRules) -> Result<(), FilmError> {
        if rules.max_visible_before_pct >= rules.min_visible_pct || rules.min_visible_pct > 100 {
            return Err(FilmError::new(
                INVALID_SCENE,
                format!(
                    "$.rules.min_visible_pct: porcentajes incompatibles (máximo antes {}%, mínimo en revelación {}%)",
                    rules.max_visible_before_pct, rules.min_visible_pct
                ),
            ));
        }
        if !(1..=100).contains(&rules.min_screen_pct) {
            return Err(FilmError::new(
                INVALID_SCENE,
                format!(
                    "$.rules.min_screen_pct: ocupación mínima no válida: {}%",
                    rules.min_screen_pct
                ),
            ));
        }
        if rules.keep_hidden_until == 0 {
            return Err(FilmError::new(
                EMPTY_INTERVAL,
                "$.rules.keep_hidden_until: el intervalo oculto [0, 0) está vacío",
            ));
        }
        if rules.show_from <= rules.keep_hidden_until {
            return Err(FilmError::new(
                EMPTY_INTERVAL,
                format!(
                    "$.rules.show_from: la revelación empieza en {} y solapa el intervalo oculto [0, {})",
                    rules.show_from, rules.keep_hidden_until
                ),
            ));
        }
        if !self.window_has_frames(rules.clock, 0, Some(rules.keep_hidden_until)) {
            return Err(FilmError::new(
                EMPTY_INTERVAL,
                format!(
                    "$.rules.keep_hidden_until: la ventana oculta [0, {}) no tiene fotogramas en la toma",
                    rules.keep_hidden_until
                ),
            ));
        }
        if !self.window_has_frames(rules.clock, rules.show_from, None) {
            return Err(FilmError::new(
                EMPTY_INTERVAL,
                format!(
                    "$.rules.show_from: la ventana de revelación desde {} no tiene fotogramas en la toma",
                    rules.show_from
                ),
            ));
        }
        Ok(())
    }

    /// Si algún plano aporta fotogramas a la ventana `[lo, hi)` del reloj dado.
    fn window_has_frames(&self, clock: Clock, lo: u32, hi: Option<u32>) -> bool {
        self.shots.iter().any(|shot| {
            let seg = match clock {
                Clock::Montage => shot.montage_interval(),
                Clock::World => shot.world_interval(),
            };
            lo < seg.end && hi.is_none_or(|h| h > seg.start)
        })
    }

    /// Instante del reloj dado en coordenadas de montaje, plano y mundo.
    ///
    /// En el reloj del mundo, si dos planos cubren el mismo instante manda
    /// el primero en orden de montaje.
    fn instant_of(&self, clock: Clock, at: u32) -> Option<Instant> {
        match clock {
            Clock::Montage => self.shots.iter().find_map(|shot| {
                shot.local_of_montage(MontageFrame(at)).and_then(|local| {
                    shot.world_of_local(local).map(|world| Instant {
                        montage_frame: at,
                        shot: shot.id.clone(),
                        local_frame: local.get(),
                        world_frame: world.get(),
                    })
                })
            }),
            Clock::World => self.shots.iter().find_map(|shot| {
                shot.local_of_world(WorldFrame(at)).and_then(|local| {
                    shot.montage_of_world(WorldFrame(at))
                        .map(|montage| Instant {
                            montage_frame: montage.get(),
                            shot: shot.id.clone(),
                            local_frame: local.get(),
                            world_frame: at,
                        })
                })
            }),
        }
    }

    /// Resuelve un acontecimiento y comprueba sus referencias y su toma.
    fn resolve_event(&self, index: usize, event: &FilmEvent) -> Result<ResolvedEvent, FilmError> {
        if event.subject != self.subject {
            return Err(FilmError::new(
                UNKNOWN_REFERENCE,
                format!(
                    "$.events[{index}].subject: el sujeto {} no es el sujeto estable {} de la película",
                    event.subject, self.subject
                ),
            ));
        }
        if let Some(shot) = &event.shot
            && !self.shots.iter().any(|s| &s.id == shot)
        {
            return Err(FilmError::new(
                UNKNOWN_REFERENCE,
                format!("$.events[{index}].shot: el plano {shot} no existe en la película"),
            ));
        }
        let instant = self.instant_of(event.clock, event.at).ok_or_else(|| {
            FilmError::new(
                EVENT_OUT_OF_RANGE,
                format!(
                    "$.events[{index}].at: el instante {} del reloj {:?} está fuera de la toma",
                    event.at, event.clock
                ),
            )
        })?;
        if let Some(shot) = &event.shot
            && instant.shot != *shot
        {
            return Err(FilmError::new(
                EVENT_OUT_OF_RANGE,
                format!(
                    "$.events[{index}].at: el instante {} cae en el plano {}, fuera de la toma declarada {}",
                    event.at, instant.shot, shot
                ),
            ));
        }
        Ok(ResolvedEvent {
            id: event.id.clone(),
            clock: event.clock,
            subject: event.subject.clone(),
            declared_at: event.at,
            montage_frame: instant.montage_frame,
            shot: instant.shot,
            local_frame: instant.local_frame,
            world_frame: instant.world_frame,
            declared_shot: event.shot.clone(),
            note: event.note.clone(),
        })
    }

    /// Valor del reloj de las reglas en un fotograma del montaje.
    fn rule_clock(&self, clock: Clock, montage_frame: u32, world_frame: u32) -> u32 {
        match clock {
            Clock::World => world_frame,
            Clock::Montage => montage_frame,
        }
    }

    /// Motivo de fallo de un fotograma bajo las reglas, si incumple.
    fn failure_of(
        &self,
        rules: &FilmRules,
        montage_frame: u32,
        placement: &Placement,
        m: &Measurement,
    ) -> Option<&'static str> {
        failure_at(
            m,
            self.rule_clock(rules.clock, montage_frame, placement.world_frame),
            rules.keep_hidden_until,
            rules.max_visible_before_pct,
            rules.show_from,
            rules.min_visible_pct,
            rules.min_screen_pct,
        )
    }

    /// Fotogramas del montaje.
    pub fn frames(&self) -> u32 {
        self.shots.last().map_or(0, |s| s.end)
    }

    /// Localiza el fotograma del montaje: plano, fotograma local y mundo.
    pub fn locate(&self, frame: u32) -> Result<Placement, FilmError> {
        for shot in &self.shots {
            if let Some(local) = shot.local_of_montage(MontageFrame(frame))
                && let Some(world) = shot.world_of_local(local)
            {
                return Ok(Placement {
                    shot: shot.clone(),
                    local_frame: local.get(),
                    world_frame: world.get(),
                });
            }
        }
        Err(FilmError::new(
            FRAME_OUT_OF_RANGE,
            format!(
                "El fotograma {frame} está fuera del montaje de {} fotogramas",
                self.frames()
            ),
        ))
    }

    /// Vista del mundo en un fotograma del montaje. La cámara avanza con el
    /// fotograma local del plano; el sujeto y el fondo siguen el reloj del
    /// mundo, para que el corte no reinicie el mundo.
    fn view_of(&self, p: &Placement) -> View {
        let frames = p.shot.end - p.shot.start;
        let layout = Layout::puerto();
        let montage_seconds = self
            .time_at_frame(u64::from(p.shot.start + p.local_frame))
            .to_f64() as f32;
        let mut view = View::with_layout_clock(
            p.local_frame,
            frames,
            montage_seconds,
            p.shot.camera_end_cm,
            layout,
        );
        // El reloj del mundo es de la escena: se le pide la sonda y el fondo
        // de ese instante y el plano se los queda. El instante llega de la
        // fracción exacta; sin tasa racional coincide con el cálculo v1.
        let world_seconds = self.time_at_world_frame(u64::from(p.world_frame)).to_f64() as f32;
        let world = View::with_layout_clock(
            p.world_frame,
            frames,
            world_seconds,
            p.shot.camera_end_cm,
            layout,
        );
        view.drone = world.drone;
        view.seconds = world.seconds;
        view
    }

    /// Consulta un fotograma del montaje.
    pub fn query(&self, frame: u32) -> Result<FrameQuery, FilmError> {
        let p = self.locate(frame)?;
        let view = self.view_of(&p);
        let m = measure_view(&view, p.world_frame as u16);
        let failure = match &self.rules {
            Some(rules) => self.failure_of(rules, frame, &p, &m),
            None => None,
        };
        let world_time_fraction = self.time_at_world_frame(u64::from(p.world_frame));
        Ok(FrameQuery {
            schema: "saiakera.film.frame.v1",
            film: self.film.clone(),
            fps: self.fps,
            frame_rate: self.rate(),
            shot: p.shot.id.clone(),
            local_frame: p.local_frame,
            world_frame: p.world_frame,
            montage_time: self.time_at_frame(u64::from(frame)),
            world_time_fraction,
            world_time: world_time_fraction.to_f64(),
            camera_end_cm: p.shot.camera_end_cm,
            eye: view.eye.into(),
            probe: view.drone.into(),
            measurement: ShotMeasurement::from(m),
            failure,
        })
    }

    /// Veredicto geométrico del montaje bajo las reglas declaradas.
    ///
    /// Cada fotograma de salida se clasifica con el valor del reloj
    /// declarado en las reglas: mover un corte no desplaza una ventana de
    /// mundo, pero sí una de montaje. Las notas estéticas no se consultan.
    fn evaluate_rules(&self, rules: &FilmRules) -> Result<FilmVerdict, FilmError> {
        let mut verdict = FilmVerdict {
            clock: rules.clock,
            subject: self.subject.clone(),
            passed: true,
            failed_frames: 0,
            first_failure: None,
            hidden_max_pct: 0.,
            reveal_min_pct: 100.,
            reveal_starts: Vec::new(),
        };
        for montage_frame in 0..self.frames() {
            let p = self.locate(montage_frame)?;
            let view = self.view_of(&p);
            let m = measure_view(&view, p.world_frame as u16);
            let at = self.rule_clock(rules.clock, montage_frame, p.world_frame);
            if at >= rules.show_from && !verdict.reveal_starts.iter().any(|r| r.shot == p.shot.id) {
                verdict.reveal_starts.push(RevealStart {
                    montage_frame,
                    shot: p.shot.id.clone(),
                    local_frame: p.local_frame,
                    world_frame: p.world_frame,
                });
            }
            let pct = m.pct().unwrap_or(0.);
            if at < rules.keep_hidden_until {
                verdict.hidden_max_pct = verdict.hidden_max_pct.max(pct);
            }
            if at >= rules.show_from {
                verdict.reveal_min_pct = verdict.reveal_min_pct.min(pct);
            }
            if let Some(reason) = self.failure_of(rules, montage_frame, &p, &m) {
                verdict.passed = false;
                verdict.failed_frames += 1;
                if verdict.first_failure.is_none() {
                    verdict.first_failure = Some(FailurePoint {
                        montage_frame,
                        shot: p.shot.id.clone(),
                        local_frame: p.local_frame,
                        world_frame: p.world_frame,
                        reason,
                    });
                }
            }
        }
        Ok(verdict)
    }

    /// Muestra del sujeto en un fotograma del montaje, para la continuidad.
    fn cut_sample(&self, montage_frame: u32) -> Result<CutSample, FilmError> {
        let p = self.locate(montage_frame)?;
        let view = self.view_of(&p);
        let m = measure_view(&view, p.world_frame as u16);
        Ok(CutSample::from_view(
            montage_frame,
            &p.shot.id,
            p.local_frame as u16,
            p.world_frame,
            p.shot.camera_end_cm,
            &view,
            &m,
        ))
    }

    /// Continuidad del corte entre dos planos vecinos bajo la regla declarada.
    fn continuity_of(
        &self,
        rule: &ContinuityRule,
        from: &Shot,
        to: &Shot,
    ) -> Result<CutContinuity, FilmError> {
        let before_prev = (from.end - from.start >= 2)
            .then(|| self.cut_sample(from.end - 2))
            .transpose()?;
        let before_last = self.cut_sample(from.end - 1)?;
        let after_first = self.cut_sample(to.start)?;
        let after_next = (to.end - to.start >= 2)
            .then(|| self.cut_sample(to.start + 1))
            .transpose()?;
        Ok(assess_cut(
            before_prev,
            Some(before_last),
            Some(after_first),
            after_next,
            rule.min_displacement_px,
            rule.preserve_direction,
        ))
    }

    /// Informe del montaje con la consulta de los dos lados de cada corte.
    ///
    /// Valida antes de consultar fotograma alguno: una entrada fuera de
    /// presupuesto o con la tasa nula se rechaza sin reservar recursos
    /// de render ni de medida, también si la película se construyó en
    /// código y no llegó por `load`.
    pub fn report(&self) -> Result<FilmReport, FilmError> {
        self.validate()?;
        let mut cuts = Vec::new();
        let mut continuity = Vec::new();
        for pair in self.shots.windows(2) {
            cuts.push(Cut {
                from: pair[0].id.clone(),
                to: pair[1].id.clone(),
                before: self.query(pair[0].end - 1)?,
                after: self.query(pair[1].start)?,
            });
            if let Some(rule) = &self.continuity {
                continuity.push(self.continuity_of(rule, &pair[0], &pair[1])?);
            }
        }
        let verdict = match &self.rules {
            Some(rules) => Some(self.evaluate_rules(rules)?),
            None => None,
        };
        let events = self
            .events
            .iter()
            .enumerate()
            .map(|(index, event)| self.resolve_event(index, event))
            .collect::<Result<Vec<_>, FilmError>>()?;
        let rate = self.rate();
        Ok(FilmReport {
            schema: SCHEMA,
            film: self.film.clone(),
            fps: self.fps,
            frame_rate: rate,
            frames: self.frames(),
            duration: self.duration(),
            shots: self
                .shots
                .iter()
                .map(|s| ShotInfo::from_shot(s, rate))
                .collect(),
            cuts,
            continuity,
            rules: self.rules.clone(),
            verdict,
            events,
        })
    }
}

/// Medidas que una candidata reparada debe reproducir al comprobarla.
///
/// Las fija la búsqueda y la comprobación independiente las contrasta con
/// las que salen de aplicar el parche sobre la base: si difieren, el
/// parche no vale aunque el documento sea legible.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ExpectedMeasures {
    /// Si el montaje reparado cumple las reglas declaradas.
    pub visibility_passed: bool,
    /// Fotogramas del montaje que incumplen las reglas.
    pub failed_frames: u32,
    /// Visibilidad mínima en la ventana de revelación, en porcentaje.
    pub reveal_min_pct: f64,
    /// Visibilidad máxima en la ventana oculta, en porcentaje.
    pub hidden_max_pct: f64,
    /// Veredicto de continuidad del corte de entrada: `preserved`,
    /// `inverted` o `indeterminate`.
    pub continuity_verdict: String,
    /// Si el corte se certifica bajo la regla aplicada.
    pub continuity_certified: bool,
}

/// Parche de reparación de un plano: solo su cámara.
///
/// No hay variantes para tocar otro plano, el reloj, las reglas o la
/// continuidad, y los campos desconocidos se rechazan. El documento JSON
/// puede ser válido como texto y aun así no ser un parche autorizado.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum FilmPatch {
    /// Fija el recorrido final de la cámara del plano autorizado.
    SetCameraEnd {
        /// Plano autorizado que se repara.
        shot: ShotId,
        /// Revisión de la película sobre la que se propone el cambio.
        base_revision: String,
        /// Nuevo recorrido final de la cámara, en centímetros.
        end_cm: u16,
        /// Medidas que la comprobación independiente debe reproducir.
        expected: ExpectedMeasures,
    },
}

/// Medidas recomputadas al aplicar un parche, para contrastarlas con las
/// esperadas. Sin reglas declaradas no hay evidencia de visibilidad y los
/// campos quedan a `None`: eso nunca cuenta como válido.
#[derive(Clone, Debug, Serialize, JsonSchema, PartialEq)]
pub struct ActualMeasures {
    /// Si el montaje cumple las reglas, si las hay.
    pub visibility_passed: Option<bool>,
    /// Fotogramas que incumplen las reglas, si las hay.
    pub failed_frames: Option<u32>,
    /// Visibilidad mínima en la revelación, si hay reglas.
    pub reveal_min_pct: Option<f64>,
    /// Visibilidad máxima en la ventana oculta, si hay reglas.
    pub hidden_max_pct: Option<f64>,
    /// Veredicto de continuidad del corte de entrada.
    pub continuity_verdict: String,
    /// Si el corte se certifica bajo la regla aplicada.
    pub continuity_certified: bool,
}

/// Desplazamiento interno de un plano junto al corte, reproducido en el
/// informe de búsqueda sin las muestras completas.
#[derive(Clone, Copy, Debug, Serialize, JsonSchema)]
pub struct RepairDisplacement {
    pub from_frame: u32,
    pub to_frame: u32,
    pub dx_px: f32,
    pub dy_px: f32,
    pub magnitude_px: f32,
}
impl From<Displacement> for RepairDisplacement {
    fn from(d: Displacement) -> Self {
        Self {
            from_frame: d.from_frame,
            to_frame: d.to_frame,
            dx_px: d.dx_px,
            dy_px: d.dy_px,
            magnitude_px: d.magnitude_px,
        }
    }
}

/// Una candidata de cámara del plano reparado, con su descarte si lo hay.
///
/// `eligible` solo es verdadero con evidencia suficiente: reglas
/// declaradas y cumplidas y corte certificado. Un veredicto indeterminado
/// de continuidad no es válido, aunque los desplazamientos brutos
/// conserven el sentido.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct RepairCandidate {
    /// Recorrido final de la cámara probado, en centímetros.
    pub end_cm: u16,
    /// Si es el final ya declarado por el plano en la base.
    pub is_current: bool,
    /// Si el montaje con esta cámara cumple las reglas (`None` sin reglas).
    pub visibility_passed: Option<bool>,
    /// Fotogramas que incumplen las reglas con esta cámara, si las hay.
    pub failed_frames: Option<u32>,
    /// Primer incumplimiento, con instante global y local.
    pub first_failure: Option<FailurePoint>,
    /// Visibilidad mínima en la revelación, si hay reglas.
    pub reveal_min_pct: Option<f64>,
    /// Visibilidad máxima en la ventana oculta, si hay reglas.
    pub hidden_max_pct: Option<f64>,
    /// Veredicto de continuidad del corte de entrada.
    pub continuity_verdict: String,
    /// Motivo del veredicto indeterminado, si lo hay.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub continuity_reason: Option<&'static str>,
    /// Si el corte se certifica bajo la regla aplicada.
    pub continuity_certified: bool,
    /// Desplazamiento interno del plano anterior.
    pub displacement_before: Option<RepairDisplacement>,
    /// Desplazamiento interno del plano reparado junto al corte.
    pub displacement_after: Option<RepairDisplacement>,
    /// Producto escalar bruto de ambos desplazamientos: su signo dice si
    /// los sentidos internos se oponen, aunque sin evidencia suficiente
    /// el veredicto siga indeterminado.
    pub raw_dot_px2: Option<f64>,
    /// Si la candidata satisface visibilidad y unión con evidencia.
    pub eligible: bool,
    /// `selected`, `eligible` (válida pero no elegida) o `discarded`.
    pub disposition: &'static str,
    /// Código estable del descarte, si la candidata no es válida.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub discard_code: Option<&'static str>,
    /// Detalle legible del descarte, si lo hay.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub discard_detail: Option<String>,
}

/// Coordinadas de un fotograma: montaje, plano, local y mundo.
#[derive(Clone, Debug, Serialize, JsonSchema, PartialEq)]
pub struct FrameCoords {
    pub montage_frame: u32,
    pub shot: ShotId,
    pub local_frame: u32,
    pub world_frame: u32,
}

/// Diagnóstico compacto de la base para el plano reparado: distingue
/// plano, revisión e instante global y local del primer fallo, sin
/// muestras ni imágenes. Los dos lados del corte se recuperan con `frame`.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct RepairDiagnosis {
    /// Plano al que pertenece el primer fallo (o el reparado, si no hay).
    pub shot: ShotId,
    /// Revisión de la película diagnosticada.
    pub base_revision: String,
    /// Final de cámara declarado por el plano reparado en la base.
    pub end_cm: u16,
    /// Fotograma del montaje del primer fallo, si existe.
    pub montage_frame: Option<u32>,
    /// Fotograma dentro del plano del primer fallo, si existe.
    pub local_frame: Option<u32>,
    /// Fotograma del mundo del primer fallo, si existe.
    pub world_frame: Option<u32>,
    /// Motivo del primer fallo, si existe.
    pub reason: Option<&'static str>,
    /// Último fotograma del plano anterior al corte.
    pub cut_before: FrameCoords,
    /// Primer fotograma del plano reparado tras el corte.
    pub cut_after: FrameCoords,
}

/// Conflicto localizado cuando ninguna candidata es válida: ambos planos
/// se conservan intactos y no se propone parche.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct RepairConflict {
    /// Plano que se buscó reparar.
    pub target_shot: ShotId,
    /// Planos bloqueados, conservados tal cual.
    pub locked_shots: Vec<ShotId>,
    /// Todos los planos de la película, sin tocar.
    pub preserved_shots: Vec<ShotId>,
    /// Candidatas consideradas y descartadas con su causa.
    pub candidates_considered: usize,
}

/// Informe de la búsqueda de reparación del segundo plano.
///
/// La búsqueda no escribe la película: trabaja sobre copias y devuelve un
/// parche tipado o un conflicto localizado. La única propiedad autorizada
/// del plano destino es `camera_end_cm`.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct RepairReport {
    /// Identificador del esquema de la búsqueda.
    pub schema: &'static str,
    /// Identificador de la película.
    pub film: FilmId,
    /// Revisión de la película buscada, sobre la que vale el parche.
    pub base_revision: String,
    /// Plano autorizado para reparar.
    pub target_shot: ShotId,
    /// Planos bloqueados: no se proponen cambios en ellos.
    pub locked_shots: Vec<ShotId>,
    /// Propiedades autorizadas del plano destino.
    pub authorized_properties: Vec<&'static str>,
    /// Candidatas probadas, con la causa del descarte de cada una.
    pub candidates: Vec<RepairCandidate>,
    /// `proposed`, `already_valid` o `conflict`.
    pub status: &'static str,
    /// Parche propuesto, si la búsqueda encontró candidata válida.
    pub patch: Option<FilmPatch>,
    /// Diagnóstico compacto de la base en el plano reparado.
    pub diagnosis: RepairDiagnosis,
    /// Conflicto localizado, si ninguna candidata es válida.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conflict: Option<RepairConflict>,
}

/// Resultado de comprobar un parche sobre la base por la vía del informe.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct CheckReport {
    /// Identificador del esquema de la comprobación.
    pub schema: &'static str,
    /// Identificador de la película.
    pub film: FilmId,
    /// Revisión de la base comprobada.
    pub base_revision: String,
    /// Plano reparado por el parche.
    pub shot: ShotId,
    /// Final de cámara aplicado, en centímetros.
    pub end_cm: u16,
    /// Si las medidas recomputadas reproducen las esperadas del parche.
    pub measures_match: bool,
    /// Si la candidata satisface visibilidad y unión con evidencia.
    pub selectable: bool,
    /// Si la comprobación pasa: mismas medidas y candidata válida.
    pub passed: bool,
    /// Medidas fijadas por el parche.
    pub expected: ExpectedMeasures,
    /// Medidas recomputadas sobre la película parcheada.
    pub actual: ActualMeasures,
    /// Primer incumplimiento de la película parcheada, si existe.
    pub first_failure: Option<FailurePoint>,
}

/// Nombre estable del veredicto de continuidad.
fn verdict_name(verdict: CutVerdict) -> &'static str {
    match verdict {
        CutVerdict::Preserved => "preserved",
        CutVerdict::Inverted => "inverted",
        CutVerdict::Indeterminate => "indeterminate",
    }
}

impl Film {
    /// Revisión de la película completa: código de medición y documento
    /// serializado, reglas incluidas. Tocar un plano bloqueado, un reloj o
    /// una regla produce otra revisión y invalida los parches.
    pub fn revision(&self) -> String {
        let mut h = blake3::Hasher::new();
        h.update(b"saiakera:film:v1");
        h.update(include_bytes!("scene.rs"));
        h.update(include_bytes!("planner.rs"));
        h.update(include_bytes!("film.rs"));
        h.update(&serde_json::to_vec(self).expect("Serialización de película"));
        h.finalize().to_hex().to_string()
    }

    /// Regla de continuidad aplicada al buscar: la declarada o, en su
    /// defecto, conservar la dirección con el umbral por defecto. El
    /// informe de la película sigue mostrando solo la regla declarada.
    fn effective_continuity_rule(&self) -> ContinuityRule {
        self.continuity.unwrap_or(ContinuityRule {
            preserve_direction: true,
            min_displacement_px: CUT_DISPLACEMENT_THRESHOLD_PX,
        })
    }

    /// Continuidad del corte de entrada al plano `target_idx`.
    fn continuity_assessment(&self, target_idx: usize) -> Result<CutContinuity, FilmError> {
        let rule = self.effective_continuity_rule();
        self.continuity_of(&rule, &self.shots[target_idx - 1], &self.shots[target_idx])
    }

    /// Evalúa una candidata de cámara del plano destino sobre una copia:
    /// la película completa no se escribe nunca en la búsqueda.
    fn repair_candidate(
        &self,
        target_idx: usize,
        end_cm: u16,
    ) -> Result<RepairCandidate, FilmError> {
        let mut candidate_film = self.clone();
        candidate_film.shots[target_idx].camera_end_cm = end_cm;
        let verdict = match &candidate_film.rules {
            Some(rules) => Some(candidate_film.evaluate_rules(rules)?),
            None => None,
        };
        let continuity = candidate_film.continuity_assessment(target_idx)?;
        let raw_dot_px2 = match (
            &continuity.displacement_before,
            &continuity.displacement_after,
        ) {
            (Some(a), Some(b)) => Some(
                f64::from(a.dx_px) * f64::from(b.dx_px) + f64::from(a.dy_px) * f64::from(b.dy_px),
            ),
            _ => None,
        };
        let visibility_passed = verdict.as_ref().map(|v| v.passed);
        let eligible = visibility_passed == Some(true) && continuity.certified;
        let (discard_code, discard_detail) = if eligible {
            (None, None)
        } else if self.rules.is_none() {
            (
                Some("missing_rules"),
                Some("sin reglas declaradas: no hay evidencia de visibilidad".to_string()),
            )
        } else if visibility_passed != Some(true) {
            let detail = match verdict.as_ref().and_then(|v| v.first_failure.as_ref()) {
                Some(f) => format!(
                    "F{} en {} (local {}, mundo {}): {}",
                    f.montage_frame, f.shot, f.local_frame, f.world_frame, f.reason
                ),
                None => "las reglas no se cumplen".to_string(),
            };
            (Some("visibility_failed"), Some(detail))
        } else if continuity.verdict == CutVerdict::Inverted {
            (
                Some("direction_inverted"),
                Some("el desplazamiento interno posterior invierte al anterior".to_string()),
            )
        } else {
            let reason = continuity.reason.unwrap_or("no_certified");
            let raw = match raw_dot_px2 {
                Some(dot) if dot < 0.0 => " con desplazamientos internos opuestos (dot<0)",
                Some(_) => " con desplazamientos internos del mismo signo",
                None => "",
            };
            (
                Some("direction_not_certified"),
                Some(format!(
                    "continuidad {}: el corte no se certifica{raw}",
                    reason
                )),
            )
        };
        let failed_frames = verdict.as_ref().map(|v| v.failed_frames);
        let reveal_min_pct = verdict.as_ref().map(|v| v.reveal_min_pct);
        let hidden_max_pct = verdict.as_ref().map(|v| v.hidden_max_pct);
        let first_failure = verdict.and_then(|v| v.first_failure);
        Ok(RepairCandidate {
            end_cm,
            is_current: end_cm == self.shots[target_idx].camera_end_cm,
            visibility_passed,
            failed_frames,
            first_failure,
            reveal_min_pct,
            hidden_max_pct,
            continuity_verdict: verdict_name(continuity.verdict).to_string(),
            continuity_reason: continuity.reason,
            continuity_certified: continuity.certified,
            displacement_before: continuity.displacement_before.map(RepairDisplacement::from),
            displacement_after: continuity.displacement_after.map(RepairDisplacement::from),
            raw_dot_px2,
            eligible,
            disposition: if eligible { "eligible" } else { "discarded" },
            discard_code,
            discard_detail,
        })
    }

    /// Busca una cámara para el plano destino sin tocar ningún otro
    /// campo: ni el plano anterior, ni el reloj del destino (su intervalo
    /// y su origen en el mundo), ni las reglas. Las candidatas autorizadas
    /// son los finales declarados más el actual, como en el planificador.
    pub fn repair(
        &self,
        target_shot: &str,
        candidate_ends_cm: &[u16],
    ) -> Result<RepairReport, FilmError> {
        self.validate()?;
        if candidate_ends_cm.is_empty() || candidate_ends_cm.len() > 24 {
            return Err(FilmError::new(
                INVALID_ARGUMENT,
                "Entre 1 y 24 finales de cámara autorizados",
            ));
        }
        if candidate_ends_cm.iter().any(|&v| v > 900) {
            return Err(FilmError::new(
                INVALID_ARGUMENT,
                "Los finales autorizados están en un carril de 0 a 900 cm",
            ));
        }
        let target_idx = self
            .shots
            .iter()
            .position(|s| s.id == target_shot)
            .ok_or_else(|| {
                FilmError::new(
                    UNKNOWN_REFERENCE,
                    format!("$.target_shot: el plano {target_shot} no existe en la película"),
                )
            })?;
        if target_idx == 0 {
            return Err(FilmError::new(
                INVALID_ARGUMENT,
                format!("El plano {target_shot} no tiene un corte anterior que reparar"),
            ));
        }
        let current = self.shots[target_idx].camera_end_cm;
        let ends: BTreeSet<u16> = candidate_ends_cm.iter().copied().chain([current]).collect();
        let mut candidates = ends
            .into_iter()
            .map(|end| self.repair_candidate(target_idx, end))
            .collect::<Result<Vec<_>, _>>()?;
        let chosen = candidates
            .iter()
            .filter(|c| c.eligible)
            .min_by_key(|c| (c.end_cm.abs_diff(current), c.end_cm))
            .map(|c| c.end_cm);
        let base_revision = self.revision();
        let (status, patch) = match chosen {
            None => ("conflict", None),
            Some(end) if end == current => ("already_valid", None),
            Some(end) => {
                let c = candidates
                    .iter()
                    .find(|c| c.end_cm == end)
                    .expect("elegida");
                let patch = FilmPatch::SetCameraEnd {
                    shot: ShotId::from(target_shot),
                    base_revision: base_revision.clone(),
                    end_cm: end,
                    expected: ExpectedMeasures {
                        visibility_passed: true,
                        failed_frames: c.failed_frames.expect("elegida con reglas"),
                        reveal_min_pct: c.reveal_min_pct.expect("elegida con reglas"),
                        hidden_max_pct: c.hidden_max_pct.expect("elegida con reglas"),
                        continuity_verdict: c.continuity_verdict.clone(),
                        continuity_certified: c.continuity_certified,
                    },
                };
                ("proposed", Some(patch))
            }
        };
        if let Some(end) = chosen {
            for c in &mut candidates {
                if c.end_cm == end {
                    c.disposition = "selected";
                }
            }
        }
        let current_candidate = candidates
            .iter()
            .find(|c| c.is_current)
            .expect("la candidata actual siempre se evalúa");
        let failure = current_candidate.first_failure.clone();
        let (shot, montage_frame, local_frame, world_frame, reason) = match &failure {
            Some(f) => (
                f.shot.clone(),
                Some(f.montage_frame),
                Some(f.local_frame),
                Some(f.world_frame),
                Some(f.reason),
            ),
            None => (ShotId::from(target_shot), None, None, None, None),
        };
        let before = self.locate(self.shots[target_idx - 1].end - 1)?;
        let after = self.locate(self.shots[target_idx].start)?;
        let coords = |p: &Placement| FrameCoords {
            montage_frame: p.shot.start + p.local_frame,
            shot: p.shot.id.clone(),
            local_frame: p.local_frame,
            world_frame: p.world_frame,
        };
        let locked_shots: Vec<ShotId> = self
            .shots
            .iter()
            .filter(|s| s.id != target_shot)
            .map(|s| s.id.clone())
            .collect();
        let preserved_shots: Vec<ShotId> = self.shots.iter().map(|s| s.id.clone()).collect();
        let considered = candidates.len();
        let conflict = (status == "conflict").then(|| RepairConflict {
            target_shot: ShotId::from(target_shot),
            locked_shots: locked_shots.clone(),
            preserved_shots,
            candidates_considered: considered,
        });
        Ok(RepairReport {
            schema: "saiakera.repair.v1",
            film: self.film.clone(),
            base_revision: base_revision.clone(),
            target_shot: ShotId::from(target_shot),
            locked_shots,
            authorized_properties: vec![AUTHORIZED_PROPERTY],
            candidates,
            status,
            patch,
            diagnosis: RepairDiagnosis {
                shot,
                base_revision,
                end_cm: current,
                montage_frame,
                local_frame,
                world_frame,
                reason,
                cut_before: coords(&before),
                cut_after: coords(&after),
            },
            conflict,
        })
    }

    /// Aplica un parche de reparación tras comprobar que apunta al plano
    /// autorizado, sobre la revisión vigente y con un final autorizado.
    /// Cualquier otra cosa se rechaza aunque el documento sea válido.
    pub fn apply_film_patch(
        &self,
        patch: &FilmPatch,
        authorized_shot: &str,
        authorized_ends_cm: &[u16],
    ) -> Result<Film, FilmError> {
        let FilmPatch::SetCameraEnd {
            shot,
            base_revision,
            end_cm,
            ..
        } = patch;
        if shot != authorized_shot {
            return Err(FilmError::new(
                UNAUTHORIZED_SHOT,
                format!(
                    "El parche apunta al plano {shot}; solo se puede reparar {authorized_shot}"
                ),
            ));
        }
        if *base_revision != self.revision() {
            return Err(FilmError::new(
                STALE_REVISION,
                "El parche pertenece a otra revisión de la película",
            ));
        }
        if !authorized_ends_cm.contains(end_cm) {
            return Err(FilmError::new(
                END_NOT_ALLOWED,
                format!("El final {end_cm} cm no está autorizado para {authorized_shot}"),
            ));
        }
        let mut patched = self.clone();
        let target = patched
            .shots
            .iter_mut()
            .find(|s| &s.id == shot)
            .ok_or_else(|| {
                FilmError::new(
                    UNKNOWN_REFERENCE,
                    format!("El plano {shot} no existe en la película"),
                )
            })?;
        // Única escritura posible del parche: la cámara del destino.
        target.camera_end_cm = *end_cm;
        patched.validate()?;
        Ok(patched)
    }

    /// Comprueba un parche por la vía independiente del informe completo:
    /// aplica sobre la base, revalida y recalcula el veredicto y el corte.
    pub fn check_film_patch(
        &self,
        patch: &FilmPatch,
        authorized_shot: &str,
        authorized_ends_cm: &[u16],
    ) -> Result<CheckReport, FilmError> {
        let FilmPatch::SetCameraEnd {
            shot,
            end_cm,
            expected,
            ..
        } = patch;
        let patched = self.apply_film_patch(patch, authorized_shot, authorized_ends_cm)?;
        let target_idx = patched
            .shots
            .iter()
            .position(|s| &s.id == shot)
            .expect("el parche aplicado nombra un plano existente");
        if target_idx == 0 {
            return Err(FilmError::new(
                INVALID_ARGUMENT,
                format!("El plano {shot} no tiene un corte anterior que comprobar"),
            ));
        }
        let report = patched.report()?;
        let continuity = patched.continuity_assessment(target_idx)?;
        let actual = ActualMeasures {
            visibility_passed: report.verdict.as_ref().map(|v| v.passed),
            failed_frames: report.verdict.as_ref().map(|v| v.failed_frames),
            reveal_min_pct: report.verdict.as_ref().map(|v| v.reveal_min_pct),
            hidden_max_pct: report.verdict.as_ref().map(|v| v.hidden_max_pct),
            continuity_verdict: verdict_name(continuity.verdict).to_string(),
            continuity_certified: continuity.certified,
        };
        let recomputed = report.verdict.as_ref().map(|v| ExpectedMeasures {
            visibility_passed: v.passed,
            failed_frames: v.failed_frames,
            reveal_min_pct: v.reveal_min_pct,
            hidden_max_pct: v.hidden_max_pct,
            continuity_verdict: actual.continuity_verdict.clone(),
            continuity_certified: actual.continuity_certified,
        });
        let measures_match = recomputed.as_ref() == Some(expected);
        let selectable = actual.visibility_passed == Some(true) && actual.continuity_certified;
        Ok(CheckReport {
            schema: "saiakera.check-film.v1",
            film: self.film.clone(),
            base_revision: self.revision(),
            shot: shot.clone(),
            end_cm: *end_cm,
            measures_match,
            selectable,
            passed: measures_match && selectable,
            expected: expected.clone(),
            actual,
            first_failure: report.verdict.and_then(|v| v.first_failure),
        })
    }
}

/// Lee los finales autorizados de un argumento `550,506,900`.
pub fn parse_candidate_ends(text: &str) -> Result<Vec<u16>, FilmError> {
    if text.trim().is_empty() {
        return Err(FilmError::new(
            INVALID_ARGUMENT,
            "Faltan los finales autorizados",
        ));
    }
    let ends: Result<Vec<u16>, _> = text
        .split(',')
        .map(|part| part.trim().parse::<u16>())
        .collect();
    let ends = ends.map_err(|_| {
        FilmError::new(
            INVALID_ARGUMENT,
            format!("Los finales {text} no son una lista de centímetros"),
        )
    })?;
    if ends.len() > 24 {
        return Err(FilmError::new(
            INVALID_ARGUMENT,
            "Se permiten hasta 24 finales autorizados",
        ));
    }
    if ends.iter().any(|&v| v > 900) {
        return Err(FilmError::new(
            INVALID_ARGUMENT,
            "Los finales autorizados están en un carril de 0 a 900 cm",
        ));
    }
    Ok(ends)
}

/// Lee un parche de reparación de un fichero. Un JSON válido que toca un
/// plano bloqueado, el reloj o una regla no es un parche y se rechaza.
pub fn load_patch(path: &str) -> Result<FilmPatch, FilmError> {
    let raw = fs::read(path)
        .map_err(|e| FilmError::new(INVALID_PATCH, format!("No se puede leer {path}: {e}")))?;
    serde_json::from_slice(&raw).map_err(|e| {
        FilmError::new(
            INVALID_PATCH,
            format!("El parche no es un parche de reparación: {e}"),
        )
    })
}

/// Lee el número de fotograma de un argumento.
pub fn parse_frame(text: &str) -> Result<u32, FilmError> {
    text.parse::<u32>().map_err(|_| {
        FilmError::new(
            INVALID_ARGUMENT,
            format!("El fotograma {text} no es un número"),
        )
    })
}

/// Lee la película de un fichero y la valida.
pub fn load(path: &str) -> Result<Film, FilmError> {
    let raw = fs::read(path)
        .map_err(|e| FilmError::new(INVALID_SCENE, format!("No se puede leer {path}: {e}")))?;
    let film: Film = serde_json::from_slice(&raw).map_err(|e| {
        FilmError::new(
            INVALID_SCENE,
            format!("La película no cumple el contrato: {e}"),
        )
    })?;
    film.validate()?;
    Ok(film)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::planner::Brief;

    /// El ejemplo editable del montaje de dos vistas.
    fn film() -> Film {
        serde_json::from_str(include_str!("../examples/two-views.json")).unwrap()
    }

    /// Dos consultas describen el mismo fotograma si coinciden sus datos.
    fn same(a: &FrameQuery, b: &FrameQuery) -> bool {
        a.shot == b.shot
            && a.local_frame == b.local_frame
            && a.world_frame == b.world_frame
            && a.world_time == b.world_time
            && a.eye == b.eye
            && a.probe == b.probe
            && a.measurement.isolated_px == b.measurement.isolated_px
            && a.measurement.visible_px == b.measurement.visible_px
            && a.measurement.clipped == b.measurement.clipped
            && a.measurement.diagnostic == b.measurement.diagnostic
    }

    #[test]
    fn el_ejemplo_declara_a_y_b_a_24_fps() {
        let f = film();
        f.validate().unwrap();
        assert_eq!(f.fps, 24);
        assert_eq!(f.shots.len(), 2);
        assert_eq!((f.shots[0].start, f.shots[0].end), (0, 60));
        assert_eq!((f.shots[1].start, f.shots[1].end), (60, 120));
        assert_eq!(f.frames(), 120);
        // El informe consulta los dos lados del corte.
        let report = f.report().unwrap();
        assert_eq!(report.cuts.len(), 1);
        assert_eq!(report.cuts[0].from, "A");
        assert_eq!(report.cuts[0].to, "B");
        assert_eq!(report.cuts[0].before.local_frame, 59);
        assert_eq!(report.cuts[0].after.local_frame, 0);
    }

    #[test]
    fn f59_es_a59_y_f60_es_b0_con_mundo_60() {
        let f = film();
        let a59 = f.query(59).unwrap();
        assert_eq!(a59.shot, "A");
        assert_eq!(a59.local_frame, 59);
        assert_eq!(a59.world_frame, 59);
        assert_eq!(a59.world_time, 59.0 / 24.0);
        let b0 = f.query(60).unwrap();
        assert_eq!(b0.shot, "B");
        assert_eq!(b0.local_frame, 0);
        assert_eq!(b0.world_frame, 60);
        assert_eq!(b0.world_time, 60.0 / 24.0);
    }

    #[test]
    fn el_orden_de_consulta_no_altera_las_posiciones() {
        let f = film();
        let primero = f.query(60).unwrap();
        let medio = f.query(59).unwrap();
        let segundo = f.query(60).unwrap();
        assert!(same(&primero, &segundo));
        // El recorrido secuencial da las mismas posiciones.
        let mut seq = Vec::new();
        for frame in 0..f.frames() {
            seq.push(f.query(frame).unwrap());
        }
        assert!(same(&seq[60], &primero));
        assert!(same(&seq[59], &medio));
        assert!(same(&seq[60], &segundo));
    }

    #[test]
    fn f120_un_hueco_un_solape_y_un_id_repetido_dan_errores_identificables() {
        let f = film();
        assert_eq!(f.query(120).unwrap_err().code, FRAME_OUT_OF_RANGE);
        let hueco = Film {
            shots: vec![
                f.shots[0].clone(),
                Shot {
                    start: 62,
                    ..f.shots[1].clone()
                },
            ],
            ..f.clone()
        };
        assert_eq!(hueco.validate().unwrap_err().code, GAP_IN_TIMELINE);
        let solape = Film {
            shots: vec![
                f.shots[0].clone(),
                Shot {
                    start: 58,
                    ..f.shots[1].clone()
                },
            ],
            ..f.clone()
        };
        assert_eq!(solape.validate().unwrap_err().code, OVERLAPPING_SHOTS);
        let repetido = Film {
            shots: vec![
                f.shots[0].clone(),
                Shot {
                    id: "A".into(),
                    ..f.shots[1].clone()
                },
            ],
            ..f.clone()
        };
        assert_eq!(repetido.validate().unwrap_err().code, DUPLICATE_SHOT_ID);
    }

    #[test]
    fn el_mundo_no_se_reinicia_al_cortar() {
        let f = film();
        let b0 = f.query(60).unwrap();
        // El mismo instante del mundo, con una sola cámara de 120 fotogramas.
        let mut continuo = f.clone();
        continuo.shots = vec![Shot {
            id: "X".into(),
            start: 0,
            end: 120,
            world_origin: 0,
            camera_end_cm: 200,
        }];
        continuo.validate().unwrap();
        let x60 = continuo.query(60).unwrap();
        // La sonda está en el mismo punto del mundo: cambia la cámara, no el mundo.
        assert_eq!(b0.probe, x60.probe);
        assert_eq!(b0.world_frame, x60.world_frame);
        // La cámara sí cambia: B0 recorre su propio carril desde el origen.
        assert_ne!(b0.eye, x60.eye);
        // Y el mundo no vuelve a empezar: B0 no está donde estaba A0.
        let a0 = f.query(0).unwrap();
        assert_ne!(b0.probe, a0.probe);
    }

    #[test]
    fn la_medida_del_monte_coincide_con_la_lectura_v1() {
        let f = film();
        // El plano A es una escena v1 de 60 fotogramas con la misma cámara.
        let b = Brief {
            preference: None,
            version: 1,
            shot: "puerto-01".into(),
            fps: 24,
            frames: 60,
            camera_end_cm: 200,
            candidate_ends_cm: vec![],
            keep_hidden_until: 1,
            max_visible_before_pct: 0,
            show_from: 3,
            min_visible_pct: 90,
            min_screen_pct: 3,
        };
        b.validate().unwrap();
        let e = b.evaluate_with_layout(200, Layout::puerto());
        for (local, m) in e.samples.iter().enumerate() {
            let q = f.query(local as u32).unwrap();
            assert_eq!(q.shot, "A");
            assert_eq!(q.local_frame, local as u32);
            assert_eq!(q.measurement.isolated_px, m.isolated_px);
            assert_eq!(q.measurement.visible_px, m.visible_px);
            assert_eq!(q.measurement.clipped, m.clipped);
            assert_eq!(q.measurement.diagnostic, m.diagnostic);
            assert_eq!(
                q.measurement.occlusion.map(|o| (o.by, o.depth_cm, o.px)),
                m.occlusion.map(|o| (o.by, o.depth_cm, o.px))
            );
        }
    }

    #[test]
    fn la_entrada_de_pelicula_se_distingue_de_v1() {
        // El esquema de la película no acepta una escena v1 ni al revés.
        assert!(serde_json::from_str::<Film>(include_str!("../examples/puerto.json")).is_err());
        assert!(serde_json::from_str::<Brief>(include_str!("../examples/two-views.json")).is_err());
    }

    /// SAI-005 AC1: las reglas de mundo se evalúan en [0, 24) y [72, ...).
    /// Con corte en F60 la revelación empieza en B12 y con corte en F64 en B8.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "evalúa el montaje completo en release")]
    fn la_revelacion_de_mundo_empieza_en_b12_o_b8_segun_el_corte() {
        let c60: Film =
            serde_json::from_str(include_str!("../examples/film-corte-60.json")).unwrap();
        let c64: Film =
            serde_json::from_str(include_str!("../examples/film-corte-64.json")).unwrap();
        c60.validate().unwrap();
        c64.validate().unwrap();
        let v60 = c60
            .report()
            .unwrap()
            .verdict
            .expect("hay reglas declaradas");
        let v64 = c64
            .report()
            .unwrap()
            .verdict
            .expect("hay reglas declaradas");
        assert_eq!(v60.clock, Clock::World);
        assert_eq!(
            v60.reveal_starts,
            vec![RevealStart {
                montage_frame: 72,
                shot: "B".into(),
                local_frame: 12,
                world_frame: 72,
            }]
        );
        assert_eq!(
            v64.reveal_starts,
            vec![RevealStart {
                montage_frame: 72,
                shot: "B".into(),
                local_frame: 8,
                world_frame: 72,
            }]
        );
        // El primer incumplimiento está en ese mismo instante de mundo.
        let f60 = v60.first_failure.as_ref().expect("falla en la revelación");
        assert_eq!(
            (
                f60.montage_frame,
                f60.shot.as_str(),
                f60.local_frame,
                f60.world_frame
            ),
            (72, "B", 12, 72)
        );
        let f64 = v64.first_failure.as_ref().expect("falla en la revelación");
        assert_eq!(
            (
                f64.montage_frame,
                f64.shot.as_str(),
                f64.local_frame,
                f64.world_frame
            ),
            (72, "B", 8, 72)
        );
        // La ventana oculta de mundo [0, 24) se cumple en ambos montajes.
        assert_eq!(v60.hidden_max_pct, 0.0);
        assert_eq!(v64.hidden_max_pct, 0.0);
        // Mismo instante de mundo, misma sonda: cambia el local, no la acción.
        let q60 = c60.query(72).unwrap();
        let q64 = c64.query(72).unwrap();
        assert_eq!(q60.probe, q64.probe);
        assert_eq!((q60.local_frame, q64.local_frame), (12, 8));
        assert_eq!(q60.failure, Some(f60.reason));
        assert_eq!(q64.failure, Some(f64.reason));
    }

    /// SAI-005 AC2: con orígenes de mundo distintos (0 y 30), el evento de
    /// acción en mundo 72 y el de montaje en 72 se resuelven distinto y el
    /// informe muestra el instante global y el local correctos.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "evalúa el montaje completo en release")]
    fn un_evento_de_accion_y_uno_de_montaje_se_resuelven_distinto() {
        let f: Film = serde_json::from_str(include_str!("../examples/film-relojes.json")).unwrap();
        f.validate().unwrap();
        let report = f.report().unwrap();
        assert_eq!(report.events.len(), 2);
        let accion = &report.events[0];
        assert_eq!(
            (accion.id.as_str(), accion.clock, accion.declared_at),
            ("accion-72", Clock::World, 72)
        );
        assert_eq!(
            (
                accion.montage_frame,
                accion.shot.as_str(),
                accion.local_frame,
                accion.world_frame
            ),
            (102, "B", 42, 72)
        );
        let montaje = &report.events[1];
        assert_eq!(
            (montaje.id.as_str(), montaje.clock, montaje.declared_at),
            ("montaje-72", Clock::Montage, 72)
        );
        assert_eq!(
            (
                montaje.montage_frame,
                montaje.shot.as_str(),
                montaje.local_frame,
                montaje.world_frame
            ),
            (72, "B", 12, 42)
        );
        // Las coordenadas resueltas coinciden con la consulta directa.
        let q = f.query(accion.montage_frame).unwrap();
        assert_eq!(
            (q.shot.as_str(), q.local_frame, q.world_frame),
            ("B", 42, 72)
        );
        let q = f.query(montaje.montage_frame).unwrap();
        assert_eq!(
            (q.shot.as_str(), q.local_frame, q.world_frame),
            ("B", 12, 42)
        );
    }

    /// SAI-005 AC3: referencia inexistente, intervalo vacío y evento fuera
    /// de la toma se rechazan con ruta y causa.
    #[test]
    fn referencia_intervalo_y_fuera_de_toma_dan_ruta_y_causa() {
        let base: Film =
            serde_json::from_str(include_str!("../examples/film-relojes.json")).unwrap();
        base.validate().unwrap();
        // Sujeto inexistente.
        let mut f = base.clone();
        f.events[0].subject = "otra".into();
        let e = f.validate().unwrap_err();
        assert_eq!(e.code, UNKNOWN_REFERENCE);
        assert!(e.message.contains("$.events[0].subject"), "{}", e.message);
        assert!(e.message.contains("otra"), "{}", e.message);
        // Plano inexistente.
        let mut f = base.clone();
        f.events[1].shot = Some("Z".into());
        let e = f.validate().unwrap_err();
        assert_eq!(e.code, UNKNOWN_REFERENCE);
        assert!(e.message.contains("$.events[1].shot"), "{}", e.message);
        assert!(e.message.contains('Z'), "{}", e.message);
        // Intervalo oculto vacío: [0, 0).
        let mut f = base.clone();
        f.rules.as_mut().unwrap().keep_hidden_until = 0;
        let e = f.validate().unwrap_err();
        assert_eq!(e.code, EMPTY_INTERVAL);
        assert!(
            e.message.contains("$.rules.keep_hidden_until"),
            "{}",
            e.message
        );
        // La revelación solapa el intervalo oculto.
        let mut f = base.clone();
        f.rules.as_mut().unwrap().show_from = 24;
        let e = f.validate().unwrap_err();
        assert_eq!(e.code, EMPTY_INTERVAL);
        assert!(e.message.contains("$.rules.show_from"), "{}", e.message);
        // Revelación sin fotogramas: el mundo cubierto termina antes de 90.
        let mut f = base.clone();
        f.rules.as_mut().unwrap().show_from = 90;
        let e = f.validate().unwrap_err();
        assert_eq!(e.code, EMPTY_INTERVAL);
        assert!(e.message.contains("$.rules.show_from"), "{}", e.message);
        // Evento de montaje fuera de la toma.
        let mut f = base.clone();
        f.events[1].at = 120;
        let e = f.validate().unwrap_err();
        assert_eq!(e.code, EVENT_OUT_OF_RANGE);
        assert!(e.message.contains("$.events[1].at"), "{}", e.message);
        // Evento de mundo en un hueco del reloj del mundo.
        let mut f = base.clone();
        f.events[0].at = 95;
        let e = f.validate().unwrap_err();
        assert_eq!(e.code, EVENT_OUT_OF_RANGE);
        assert!(e.message.contains("$.events[0].at"), "{}", e.message);
        // Evento acotado a un plano que no contiene el instante.
        let mut f = base.clone();
        f.events[1].shot = Some("A".into());
        let e = f.validate().unwrap_err();
        assert_eq!(e.code, EVENT_OUT_OF_RANGE);
        assert!(e.message.contains("$.events[1].at"), "{}", e.message);
        assert!(e.message.contains('A'), "{}", e.message);
    }

    /// SAI-005 AC3: la nota estética se conserva en el informe, pero no
    /// cambia el veredicto geométrico.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "evalúa el montaje completo en release")]
    fn la_nota_estetica_no_cambia_el_veredicto() {
        let con_notas: Film =
            serde_json::from_str(include_str!("../examples/film-relojes.json")).unwrap();
        let mut sin_notas = con_notas.clone();
        sin_notas.rules.as_mut().unwrap().note = None;
        for event in &mut sin_notas.events {
            event.note = None;
        }
        let v_con = con_notas.report().unwrap().verdict.expect("hay reglas");
        let v_sin = sin_notas.report().unwrap().verdict.expect("hay reglas");
        assert_eq!(v_con, v_sin);
        let report = con_notas.report().unwrap();
        assert_eq!(
            report.events[1].note.as_deref(),
            Some("El gesto debe leerse claro justo tras el corte")
        );
        assert_eq!(
            report.rules.expect("hay reglas").note.as_deref(),
            Some("Paleta cálida en la revelación")
        );
    }

    /// Sin reglas declaradas no hay veredicto: se conserva la lectura SAI-001.
    #[test]
    fn sin_reglas_no_hay_veredicto_como_en_sai_001() {
        let f = film();
        let report = f.report().unwrap();
        assert!(report.rules.is_none());
        assert!(report.verdict.is_none());
        assert!(report.events.is_empty());
        assert_eq!(f.query(60).unwrap().failure, None);
    }

    /// SAI-006 en el montaje: con la regla declarada, el informe trae la
    /// continuidad del corte con ambos planos y las cuatro muestras. En
    /// Puerto el primer fotograma de B tapa entero al sujeto, así que el
    /// veredicto es indeterminado y no certifica si se exigió dirección;
    /// con dirección libre se permite el mismo corte.
    #[test]
    #[cfg_attr(
        debug_assertions,
        ignore = "mide fotogramas completos; se ejecuta en release"
    )]
    fn la_continuidad_de_puerto_es_indeterminada_por_ocultacion() {
        let mut exigir = film();
        exigir.continuity = Some(ContinuityRule {
            preserve_direction: true,
            min_displacement_px: 0.25,
        });
        let informe = exigir.report().unwrap().continuity;
        assert_eq!(informe.len(), 1);
        let corte = &informe[0];
        assert_eq!(corte.from_shot, "A");
        assert_eq!(corte.to_shot, "B");
        assert_eq!(corte.frame_before_cut, Some(59));
        assert_eq!(corte.frame_after_cut, Some(60));
        assert!(corte.position_before_cut.is_some());
        assert!(corte.position_after_cut.is_some());
        assert_eq!(corte.threshold_px, 0.25);
        assert_eq!(corte.verdict, crate::planner::CutVerdict::Indeterminate);
        assert_eq!(corte.reason, Some("subject_covered"));
        assert!(!corte.certified);
        assert_eq!(corte.samples.len(), 4);
        let mut libre = exigir.clone();
        libre.continuity.as_mut().unwrap().preserve_direction = false;
        let corte = &libre.report().unwrap().continuity[0];
        assert_eq!(corte.verdict, crate::planner::CutVerdict::Indeterminate);
        assert!(corte.certified);
    }

    /// Sin regla declarada el informe no trae continuidad: se conserva la
    /// lectura anterior del montaje.
    #[test]
    fn sin_regla_de_continuidad_no_hay_continuidad_en_el_informe() {
        let report = film().report().unwrap();
        assert!(report.continuity.is_empty());
        let v = serde_json::to_value(&report).unwrap();
        assert!(v.get("continuity").is_none());
    }

    #[test]
    fn un_umbral_de_continuidad_negativo_no_valida() {
        let mut f = film();
        f.continuity = Some(ContinuityRule {
            preserve_direction: true,
            min_displacement_px: -1.0,
        });
        assert_eq!(f.validate().unwrap_err().code, INVALID_SCENE);
    }

    /// Ejemplo de reparación: dos planos con reglas y continuidad exigida.
    fn repara() -> Film {
        serde_json::from_str(include_str!("../examples/film-repara.json")).unwrap()
    }

    fn candidata(report: &RepairReport, end_cm: u16) -> &RepairCandidate {
        report
            .candidates
            .iter()
            .find(|c| c.end_cm == end_cm)
            .unwrap_or_else(|| panic!("no hay candidata para {end_cm}"))
    }

    /// SAI-007 AC1: en `film-repara.json` la candidata de 550 cm cumple la
    /// visibilidad de toda la película (F72 de mundo en B42) pero sus
    /// desplazamientos internos se oponen a los de A y el corte no se
    /// certifica: se descarta con esa causa. La de 400 cm ni siquiera
    /// cumple la visibilidad y falla en F102 (mundo 72, local 42). El
    /// informe identifica ambas. En la geometría de Puerto ningún final
    /// de cámara cambia el signo (lo fija el reloj de B, bloqueado) ni
    /// certifica el corte (la entrada de B queda tapada), así que sin una
    /// candidata seleccionable la búsqueda devuelve conflicto.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "evalúa candidatas completas en release")]
    fn ac1_la_visible_que_invierte_se_descarta_con_causa_y_se_identifica() {
        let f = repara();
        f.validate().unwrap();
        let report = f.repair("B", &[400, 550, 900]).unwrap();
        assert_eq!(report.target_shot, "B");
        assert_eq!(report.locked_shots, vec!["A".to_string()]);
        assert_eq!(report.authorized_properties, vec![AUTHORIZED_PROPERTY]);
        assert_eq!(report.base_revision, f.revision());
        let visible = candidata(&report, 550);
        assert_eq!(visible.visibility_passed, Some(true));
        assert_eq!(visible.continuity_verdict, "indeterminate");
        assert_eq!(visible.continuity_reason, Some("subject_covered"));
        assert!(!visible.continuity_certified);
        assert!(!visible.eligible);
        assert_eq!(visible.disposition, "discarded");
        assert_eq!(visible.discard_code, Some("direction_not_certified"));
        assert!(visible.raw_dot_px2.is_some_and(|d| d < 0.0));
        assert!(
            visible
                .discard_detail
                .as_deref()
                .is_some_and(|d| d.contains("opuestos")),
            "{:?}",
            visible.discard_detail
        );
        let corta = candidata(&report, 400);
        assert_eq!(corta.visibility_passed, Some(false));
        assert_eq!(corta.discard_code, Some("visibility_failed"));
        let fallo = corta.first_failure.as_ref().expect("fallo localizado");
        assert_eq!(
            (
                fallo.montage_frame,
                fallo.shot.as_str(),
                fallo.local_frame,
                fallo.world_frame,
                fallo.reason
            ),
            (102, "B", 42, 72, "occluded")
        );
        // Sin candidata con evidencia suficiente no hay parche: conflicto.
        assert_eq!(report.status, "conflict");
        assert!(report.patch.is_none());
        assert!(report.candidates.iter().all(|c| !c.eligible));
        let conflicto = report.conflict.as_ref().expect("conflicto localizado");
        assert_eq!(
            conflicto.preserved_shots,
            vec!["A".to_string(), "B".to_string()]
        );
        assert_eq!(conflicto.locked_shots, vec!["A".to_string()]);
        assert_eq!(conflicto.candidates_considered, 3);
        // La base no se ha escrito ni tocado en memoria.
        assert_eq!(f.shots[0].camera_end_cm, 200);
        assert_eq!(f.shots[1].camera_end_cm, 400);
        assert_eq!(f.shots[1].world_origin, 30);
    }

    /// SAI-007 AC2: con la dirección libre declarada por la dirección, la
    /// búsqueda propone 550 cm y la comprobación independiente sobre la
    /// base reproduce las mismas medidas por el informe completo.
    /// Tocar A, el reloj o la regla se rechaza aunque el documento sea
    /// válido como JSON.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "evalúa candidatas completas en release")]
    fn ac2_la_comprobacion_reproduce_las_medidas_y_rechaza_intrusiones() {
        let mut f = repara();
        f.continuity.as_mut().unwrap().preserve_direction = false;
        let antes = serde_json::to_vec(&f).unwrap();
        let report = f.repair("B", &[400, 550, 900]).unwrap();
        assert_eq!(
            serde_json::to_vec(&f).unwrap(),
            antes,
            "la búsqueda no escribe"
        );
        assert_eq!(report.status, "proposed");
        let patch = report.patch.clone().expect("parche propuesto");
        let FilmPatch::SetCameraEnd {
            shot,
            base_revision,
            end_cm,
            expected,
        } = &patch;
        assert_eq!(shot, "B");
        assert_eq!(base_revision, &f.revision());
        assert_eq!(*end_cm, 550);
        assert!(expected.visibility_passed);
        assert_eq!(expected.failed_frames, 0);
        assert_eq!(expected.continuity_verdict, "indeterminate");
        assert!(expected.continuity_certified);
        let elegida = candidata(&report, 550);
        assert_eq!(elegida.disposition, "selected");
        assert_eq!(
            candidata(&report, 900).disposition,
            "eligible",
            "válida pero no elegida"
        );
        // Vía independiente: aplicar sobre la base y recalcular con report().
        let check = f.check_film_patch(&patch, "B", &[400, 550, 900]).unwrap();
        assert!(check.measures_match, "{check:?}");
        assert!(check.selectable);
        assert!(check.passed);
        assert_eq!(check.actual.visibility_passed, Some(true));
        assert_eq!(check.actual.reveal_min_pct, Some(expected.reveal_min_pct));
        let aplicada = f.apply_film_patch(&patch, "B", &[400, 550, 900]).unwrap();
        assert_eq!(
            serde_json::to_value(&aplicada.shots[0]).unwrap(),
            serde_json::to_value(&f.shots[0]).unwrap(),
            "A intacto"
        );
        assert_eq!(aplicada.shots[1].world_origin, f.shots[1].world_origin);
        assert_eq!(
            serde_json::to_value(&aplicada.rules).unwrap(),
            serde_json::to_value(&f.rules).unwrap()
        );
        assert_eq!(
            serde_json::to_value(aplicada.continuity).unwrap(),
            serde_json::to_value(f.continuity).unwrap()
        );
        assert_eq!(aplicada.shots[1].camera_end_cm, 550);
        let veredicto = aplicada.report().unwrap().verdict.expect("hay reglas");
        assert!(veredicto.passed);
        assert_eq!(veredicto.reveal_min_pct, expected.reveal_min_pct);
        // Tocar A: el parche apunta a otro plano y se rechaza.
        let mut sobre_a = patch.clone();
        let FilmPatch::SetCameraEnd { shot, .. } = &mut sobre_a;
        *shot = "A".into();
        assert_eq!(
            f.apply_film_patch(&sobre_a, "B", &[400, 550, 900])
                .unwrap_err()
                .code,
            UNAUTHORIZED_SHOT
        );
        // Tocar el reloj o la regla en el documento: otra revisión, parche viejo fuera.
        let mut reloj = f.clone();
        reloj.shots[1].world_origin = 31;
        assert_eq!(
            reloj
                .check_film_patch(&patch, "B", &[400, 550, 900])
                .unwrap_err()
                .code,
            STALE_REVISION
        );
        let mut regla = f.clone();
        regla.rules.as_mut().unwrap().min_visible_pct = 91;
        assert_eq!(
            regla
                .check_film_patch(&patch, "B", &[400, 550, 900])
                .unwrap_err()
                .code,
            STALE_REVISION
        );
        let mut plano_a = f.clone();
        plano_a.shots[0].camera_end_cm = 300;
        assert_eq!(
            plano_a
                .check_film_patch(&patch, "B", &[400, 550, 900])
                .unwrap_err()
                .code,
            STALE_REVISION
        );
        // Un JSON válido con campos ajenos no es un parche de reparación.
        let mut json = serde_json::to_value(&patch).unwrap();
        json["world_origin"] = serde_json::json!(60);
        assert!(serde_json::from_value::<FilmPatch>(json).is_err());
        let mut json = serde_json::to_value(&patch).unwrap();
        json["expected"]["min_visible_pct"] = serde_json::json!(1);
        assert!(serde_json::from_value::<FilmPatch>(json).is_err());
        // Final no autorizado, aunque la revisión sea la vigente.
        let no_autorizado = FilmPatch::SetCameraEnd {
            shot: "B".into(),
            base_revision: f.revision(),
            end_cm: 500,
            expected: expected.clone(),
        };
        assert_eq!(
            f.apply_film_patch(&no_autorizado, "B", &[400, 550, 900])
                .unwrap_err()
                .code,
            END_NOT_ALLOWED
        );
    }

    /// SAI-007 AC2: la candidata actual ya válida se conserva sin parche.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "evalúa candidatas completas en release")]
    fn ac2_una_base_ya_valida_no_recibe_parche() {
        let mut f = repara();
        f.continuity.as_mut().unwrap().preserve_direction = false;
        f.shots[1].camera_end_cm = 550;
        let report = f.repair("B", &[550, 900]).unwrap();
        assert_eq!(report.status, "already_valid");
        assert!(report.patch.is_none());
        assert!(report.conflict.is_none());
        assert_eq!(candidata(&report, 550).disposition, "selected");
    }

    /// SAI-007 AC3: si todas las opciones están bloqueadas (en el corte
    /// F60 de Puerto ninguna cumple F72) se conservan ambos planos y se
    /// devuelve un conflicto localizado sin parche. Sin reglas ni
    /// evidencia tampoco se etiqueta nada como válido.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "evalúa candidatas completas en release")]
    fn ac3_conflicto_sin_parche_y_sin_evidencia_no_es_valido() {
        let mut f: Film =
            serde_json::from_str(include_str!("../examples/film-corte-60.json")).unwrap();
        f.continuity = Some(ContinuityRule {
            preserve_direction: true,
            min_displacement_px: 0.25,
        });
        let antes = serde_json::to_vec(&f).unwrap();
        let report = f.repair("B", &[400, 550, 900]).unwrap();
        assert_eq!(report.status, "conflict");
        assert!(report.patch.is_none());
        assert_eq!(serde_json::to_vec(&f).unwrap(), antes);
        for c in &report.candidates {
            assert_eq!(c.discard_code, Some("visibility_failed"), "{c:?}");
            let fallo = c.first_failure.as_ref().expect("fallo en F72");
            assert_eq!(
                (
                    fallo.montage_frame,
                    fallo.shot.as_str(),
                    fallo.local_frame,
                    fallo.world_frame
                ),
                (72, "B", 12, 72)
            );
        }
        let conflicto = report.conflict.as_ref().expect("conflicto localizado");
        assert_eq!(
            conflicto.preserved_shots,
            vec!["A".to_string(), "B".to_string()]
        );
        assert_eq!(conflicto.candidates_considered, 3);
        // Sin reglas declaradas no hay evidencia de visibilidad: conflicto.
        let sin_reglas = film();
        let report = sin_reglas.repair("B", &[400, 550]).unwrap();
        assert_eq!(report.status, "conflict");
        assert!(report.patch.is_none());
        for c in &report.candidates {
            assert_eq!(c.visibility_passed, None);
            assert!(!c.eligible);
            assert_eq!(c.discard_code, Some("missing_rules"));
        }
    }

    /// SAI-007 AC4: el diagnóstico distingue plano, revisión e instante
    /// global y local, y el cliente recupera los dos lados del corte con
    /// consultas `frame` sobre la película parcheada, sin vídeo.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "evalúa candidatas completas en release")]
    fn ac4_el_diagnostico_localiza_y_el_corte_se_recupera_por_frames() {
        let mut f = repara();
        f.continuity.as_mut().unwrap().preserve_direction = false;
        let report = f.repair("B", &[400, 550, 900]).unwrap();
        let d = &report.diagnosis;
        assert_eq!(d.shot, "B");
        assert_eq!(d.base_revision, f.revision());
        assert_eq!(d.end_cm, 400);
        assert_eq!(
            (d.montage_frame, d.local_frame, d.world_frame, d.reason),
            (Some(102), Some(42), Some(72), Some("occluded"))
        );
        assert_eq!(
            (
                d.cut_before.montage_frame,
                d.cut_before.shot.as_str(),
                d.cut_before.local_frame,
                d.cut_before.world_frame
            ),
            (59, "A", 59, 59)
        );
        assert_eq!(
            (
                d.cut_after.montage_frame,
                d.cut_after.shot.as_str(),
                d.cut_after.local_frame,
                d.cut_after.world_frame
            ),
            (60, "B", 0, 30)
        );
        let bytes = serde_json::to_string(d).unwrap();
        assert!(bytes.len() < 768, "diagnóstico de {} bytes", bytes.len());
        assert!(!bytes.contains("samples"), "sin muestras completas");
        // Los dos lados de la unión, recuperados por frame tras el parche.
        let patch = report.patch.clone().expect("parche propuesto");
        let aplicada = f.apply_film_patch(&patch, "B", &[400, 550, 900]).unwrap();
        let antes = aplicada.query(59).unwrap();
        let despues = aplicada.query(60).unwrap();
        assert_eq!((antes.shot.as_str(), antes.local_frame), ("A", 59));
        assert_eq!((despues.shot.as_str(), despues.local_frame), ("B", 0));
        assert_eq!(despues.world_frame, 30);
        let continuity = aplicada
            .continuity_of(
                &ContinuityRule {
                    preserve_direction: false,
                    min_displacement_px: 0.25,
                },
                &aplicada.shots[0],
                &aplicada.shots[1],
            )
            .unwrap();
        assert_eq!(continuity.samples.len(), 4);
        // Cada muestra coincide con la consulta frame de su instante.
        for (sample, montage) in continuity.samples.iter().zip([58u32, 59, 60, 61]) {
            let frame = aplicada.query(montage).unwrap();
            assert_eq!(sample.montage_frame, montage);
            assert_eq!(sample.shot, frame.shot);
            assert_eq!(sample.local_frame, frame.local_frame as u16);
            assert_eq!(sample.world_frame, frame.world_frame);
            assert_eq!(sample.isolated_px, frame.measurement.isolated_px);
            assert_eq!(sample.visible_px, frame.measurement.visible_px);
        }
        assert_eq!(continuity.samples[2].shot, "B");
        assert_eq!(continuity.samples[2].camera_end_cm, 550);
        assert_eq!(continuity.samples[1].camera_end_cm, 200);
    }

    /// Destino desconocido, sin corte anterior o lista imposible: error
    /// identificable, nunca un conflicto disfrazado de válido.
    #[test]
    fn un_destino_o_una_lista_no_autorizados_se_rechazan() {
        let f = repara();
        assert_eq!(f.repair("Z", &[550]).unwrap_err().code, UNKNOWN_REFERENCE);
        assert_eq!(f.repair("A", &[550]).unwrap_err().code, INVALID_ARGUMENT);
        assert_eq!(f.repair("B", &[]).unwrap_err().code, INVALID_ARGUMENT);
        assert_eq!(f.repair("B", &[901]).unwrap_err().code, INVALID_ARGUMENT);
        assert_eq!(
            f.repair("B", &[400; 25]).unwrap_err().code,
            INVALID_ARGUMENT
        );
        assert_eq!(parse_candidate_ends("550,900").unwrap(), vec![550, 900]);
        assert_eq!(parse_candidate_ends("").unwrap_err().code, INVALID_ARGUMENT);
        assert_eq!(
            parse_candidate_ends("550,").unwrap_err().code,
            INVALID_ARGUMENT
        );
    }

    /// SAI-010 AC1: la entrada apoyada en el guion de El paso reproduce
    /// sus 13 planos contiguos, 960 fotogramas y 40 s exactos; F575 es
    /// de S08, F576 abre S09 y F959 cierra S13.
    #[test]
    fn paso_desde_el_guion_son_13_planos_y_40_segundos_exactos() {
        let guion: serde_json::Value =
            serde_json::from_str(include_str!("../fixtures/paso/guion.json")).unwrap();
        let esperado: Vec<(String, u32, u32)> = guion["shots"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| {
                (
                    s["id"].as_str().unwrap().to_string(),
                    s["start"].as_u64().unwrap() as u32,
                    s["end"].as_u64().unwrap() as u32,
                )
            })
            .collect();
        let f: Film = serde_json::from_str(include_str!("../examples/paso.json")).unwrap();
        f.validate().unwrap();
        let actual: Vec<(String, u32, u32)> = f
            .shots
            .iter()
            .map(|s| (s.id.to_string(), s.start, s.end))
            .collect();
        assert_eq!(actual, esperado);
        assert_eq!(f.shots.len(), 13);
        assert_eq!(f.frames(), 960);
        assert_eq!(
            f.rate(),
            FrameRate {
                numerator: 24,
                denominator: 1
            }
        );
        assert_eq!(
            f.duration(),
            TimeFraction {
                numerator: 40,
                denominator: 1
            }
        );
        let f575 = f.locate(575).unwrap();
        assert_eq!(f575.shot.id, "S08");
        assert_eq!(f575.local_frame, 95);
        let f576 = f.locate(576).unwrap();
        assert_eq!(f576.shot.id, "S09");
        assert_eq!(f576.local_frame, 0);
        let f959 = f.locate(959).unwrap();
        assert_eq!(f959.shot.id, "S13");
        assert_eq!(f959.local_frame, 71);
        let report = f.report().unwrap();
        assert_eq!(report.frames, 960);
        assert_eq!(report.shots.len(), 13);
        assert_eq!(
            report.duration,
            TimeFraction {
                numerator: 40,
                denominator: 1
            }
        );
        assert_eq!(
            report.shots[7].end_time,
            TimeFraction {
                numerator: 24,
                denominator: 1
            }
        );
        assert_eq!(
            report.shots[12].end_time,
            TimeFraction {
                numerator: 40,
                denominator: 1
            }
        );
    }

    /// SAI-010 AC2: la tasa 24000/1001 se guarda y se reabre exacta y
    /// el inicio de F24000 es 1001 s por aritmética entera, sin flotante.
    #[test]
    fn ritmo_24000_1001_se_conserva_y_f24000_empieza_en_1001s() {
        let f: Film = serde_json::from_str(include_str!("../examples/ritmo-23976.json")).unwrap();
        f.validate().unwrap();
        assert_eq!(
            f.rate(),
            FrameRate {
                numerator: 24000,
                denominator: 1001
            }
        );
        let texto = serde_json::to_string(&f).unwrap();
        assert!(texto.contains("\"numerator\":24000"), "{texto}");
        assert!(texto.contains("\"denominator\":1001"), "{texto}");
        let reabierta: Film = serde_json::from_str(&texto).unwrap();
        assert_eq!(reabierta.frame_rate, f.frame_rate);
        assert_eq!(reabierta.rate(), f.rate());
        assert_eq!(
            f.time_at_frame(24000),
            TimeFraction {
                numerator: 1001,
                denominator: 1
            }
        );
        assert_eq!(
            f.time_at_frame(0),
            TimeFraction {
                numerator: 0,
                denominator: 1
            }
        );
        for frame in [1u64, 1001, 23999, 24000, 24001, 999_983] {
            let t = f.time_at_frame(frame);
            // Identidad entera exacta: t == frame * 1001 / 24000.
            assert_eq!(
                t.numerator * 24000,
                u128::from(frame) * 1001 * u128::from(t.denominator),
                "fotograma {frame}"
            );
        }
        let q = f.query(24000).unwrap();
        assert_eq!(q.shot, "L1");
        assert_eq!(q.frame_rate, f.rate());
        assert_eq!(
            q.montage_time,
            TimeFraction {
                numerator: 1001,
                denominator: 1
            }
        );
        assert_eq!(
            q.world_time_fraction,
            TimeFraction {
                numerator: 1001,
                denominator: 1
            }
        );
        assert_eq!(q.world_time, 1001.0);
    }

    /// SAI-010 AC3: tasa nula, rango fuera de presupuesto, solape y
    /// corte vacío producen errores localizados por ruta y código.
    #[test]
    fn tasa_nula_presupuesto_solape_y_corte_vacio_se_localizan() {
        let base = film();
        let mut nula = base.clone();
        nula.fps = 0;
        nula.frame_rate = None;
        let e = nula.validate().unwrap_err();
        assert_eq!(e.code, INVALID_SCENE);
        assert!(e.message.contains("$.fps"), "{}", e.message);

        let mut num_cero = base.clone();
        num_cero.frame_rate = Some(FrameRate {
            numerator: 0,
            denominator: 1001,
        });
        let e = num_cero.validate().unwrap_err();
        assert_eq!(e.code, INVALID_FRAME_RATE);
        assert!(
            e.message.contains("$.frame_rate.numerator"),
            "{}",
            e.message
        );

        let mut den_cero = base.clone();
        den_cero.frame_rate = Some(FrameRate {
            numerator: 24000,
            denominator: 0,
        });
        let e = den_cero.validate().unwrap_err();
        assert_eq!(e.code, INVALID_FRAME_RATE);
        assert!(
            e.message.contains("$.frame_rate.denominator"),
            "{}",
            e.message
        );

        let mut enorme = base.clone();
        enorme.shots[1].end = MAX_FRAMES + 1;
        let e = enorme.validate().unwrap_err();
        assert_eq!(e.code, FRAME_BUDGET_EXCEEDED);
        assert!(e.message.contains("$.shots[1].end"), "{}", e.message);

        let mut mundo = base.clone();
        mundo.shots[0].world_origin = u32::MAX;
        let e = mundo.validate().unwrap_err();
        assert_eq!(e.code, FRAME_BUDGET_EXCEEDED);
        assert!(
            e.message.contains("$.shots[0].world_origin"),
            "{}",
            e.message
        );

        let mut solape = base.clone();
        solape.shots[1].start = 58;
        let e = solape.validate().unwrap_err();
        assert_eq!(e.code, OVERLAPPING_SHOTS);
        assert!(e.message.contains("$.shots[1].start"), "{}", e.message);

        let mut vacio = base.clone();
        vacio.shots[1].end = vacio.shots[1].start;
        let e = vacio.validate().unwrap_err();
        assert_eq!(e.code, EMPTY_INTERVAL);
        assert!(e.message.contains("$.shots[1].end"), "{}", e.message);
    }

    /// La entrada v1 con `fps` entero sigue siendo válida tal cual, su
    /// tasa efectiva es la fracción sobre 1 y su forma serializada no
    /// gana el campo racional.
    #[test]
    fn la_entrada_v1_conserva_su_tasa_y_su_forma() {
        let f = film();
        assert_eq!(f.frame_rate, None);
        assert_eq!(
            f.rate(),
            FrameRate {
                numerator: 24,
                denominator: 1
            }
        );
        let texto = serde_json::to_string(&f).unwrap();
        assert!(texto.contains("\"fps\":24"), "{texto}");
        assert!(!texto.contains("frame_rate"), "{texto}");
        let reabierta: Film = serde_json::from_str(&texto).unwrap();
        assert_eq!(reabierta.rate(), f.rate());
        assert_eq!(
            reabierta.duration(),
            TimeFraction {
                numerator: 5,
                denominator: 1
            }
        );
    }

    /// SAI-043 (AC1/AC3): los identificadores por concepto leen los
    /// fixtures v1 reales y serializan transparentes, sin cambiar ni
    /// un byte de la forma declarada.
    #[test]
    fn ids_tipados_leen_v1_y_serializan_transparentes() {
        let f = load("examples/two-views.json").unwrap();
        assert_eq!(f.film, "puerto-corte");
        assert_eq!(f.subject, "probe");
        assert_eq!(f.shots[0].id, "A");
        assert_eq!(f.shots[1].id, "B");
        let texto = serde_json::to_string(&f).unwrap();
        assert!(texto.contains("\"film\":\"puerto-corte\""), "{texto}");
        assert!(texto.contains("\"id\":\"A\""), "{texto}");
        assert!(texto.contains("\"id\":\"B\""), "{texto}");
        assert!(
            !texto.contains("\"0\":"),
            "sin envoltura de objeto: {texto}"
        );
        let reabierta: Film = serde_json::from_str(&texto).unwrap();
        assert_eq!(serde_json::to_string(&reabierta).unwrap(), texto);

        let relojes = load("examples/film-relojes.json").unwrap();
        assert_eq!(relojes.film, "puerto-relojes");
        assert_eq!(relojes.events[0].id, "accion-72");
        assert_eq!(relojes.events[0].subject, "probe");
        assert_eq!(relojes.events[1].shot, Some(ShotId::from("B")));
        let texto = serde_json::to_string(&relojes).unwrap();
        assert!(texto.contains("\"shot\":\"B\""), "{texto}");

        // El esquema JSON sigue declarando cadenas e enteros pelados:
        // la evidencia generada no cambia por los envoltorios.
        let esquema = serde_json::to_value(schemars::schema_for!(Film)).unwrap();
        assert_eq!(esquema["properties"]["film"]["type"], "string");
        let plano = &esquema["$defs"]["Shot"]["properties"];
        assert_eq!(plano["id"]["type"], "string");
        assert_eq!(plano["start"]["type"], "integer");
    }

    /// SAI-043 (AC1/AC2): intervalos `[inicio, fin)` y conversiones
    /// entre los tres relojes, en F0, en la frontera del corte y en
    /// el mundo desplazado del ejemplo de relojes (plano B:
    /// montaje [60, 120), mundo [30, 90)).
    #[test]
    fn intervalos_y_relojes_en_los_bordes() {
        let f = load("examples/film-relojes.json").unwrap();
        let (a, b) = (&f.shots[0], &f.shots[1]);
        assert_eq!(a.montage_interval().len(), 60);
        assert!(!a.montage_interval().is_empty());
        assert!(FrameInterval { start: 5, end: 5 }.is_empty());
        assert!(a.montage_interval().contains(0)); // F0 incluido
        assert!(a.montage_interval().contains(59));
        assert!(!a.montage_interval().contains(60)); // fin exclusivo: ya es B
        assert_eq!(b.world_interval().len(), 60);

        assert_eq!(a.local_of_montage(MontageFrame(0)), Some(LocalFrame(0)));
        assert_eq!(b.local_of_montage(MontageFrame(59)), None);
        assert_eq!(b.local_of_montage(MontageFrame(60)), Some(LocalFrame(0)));
        assert_eq!(b.local_of_montage(MontageFrame(119)), Some(LocalFrame(59)));
        assert_eq!(b.local_of_montage(MontageFrame(120)), None);
        assert_eq!(b.montage_of_local(LocalFrame(0)), Some(MontageFrame(60)));
        assert_eq!(b.montage_of_local(LocalFrame(59)), Some(MontageFrame(119)));
        assert_eq!(b.montage_of_local(LocalFrame(60)), None);

        assert_eq!(b.world_of_local(LocalFrame(0)), Some(WorldFrame(30)));
        assert_eq!(b.world_of_local(LocalFrame(59)), Some(WorldFrame(89)));
        assert_eq!(b.world_of_local(LocalFrame(60)), None);
        assert_eq!(b.local_of_world(WorldFrame(29)), None);
        assert_eq!(b.local_of_world(WorldFrame(30)), Some(LocalFrame(0)));
        assert_eq!(b.local_of_world(WorldFrame(89)), Some(LocalFrame(59)));
        assert_eq!(b.local_of_world(WorldFrame(90)), None);
        // La inversa compone: mundo 72 es el montaje 102 (local 42).
        assert_eq!(b.montage_of_world(WorldFrame(72)), Some(MontageFrame(102)));
        assert_eq!(b.montage_of_world(WorldFrame(90)), None);

        // Placement expone el mismo fotograma en los tres relojes.
        let primero = f.locate(0).unwrap();
        assert_eq!(primero.montage(), MontageFrame(0));
        assert_eq!(primero.local(), LocalFrame(0));
        assert_eq!(primero.world(), WorldFrame(0));
        let tras_corte = f.locate(60).unwrap();
        assert_eq!(tras_corte.montage(), MontageFrame(60));
        assert_eq!(tras_corte.local(), LocalFrame(0));
        assert_eq!(tras_corte.world(), WorldFrame(30));
        assert_eq!(tras_corte.shot.id, "B");
    }

    /// SAI-043 (AC2): instantes exactos en los límites de tasa —
    /// 24/1 entero, 25/1 entero sin 24, y 24000/1001 racional.
    #[test]
    fn tiempos_exactos_en_los_limites_de_tasa() {
        let f = film(); // two-views a 24 fps enteros
        assert_eq!(
            f.time_at_frame(0),
            TimeFraction {
                numerator: 0,
                denominator: 1
            }
        );
        assert_eq!(
            f.time_at_frame(24),
            TimeFraction {
                numerator: 1,
                denominator: 1
            }
        );
        assert_eq!(
            f.time_at_frame(60),
            TimeFraction {
                numerator: 5,
                denominator: 2
            }
        );
        assert_eq!(
            f.duration(),
            TimeFraction {
                numerator: 5,
                denominator: 1
            }
        );

        let mut a25 = film();
        a25.fps = 25;
        assert_eq!(
            a25.time_at_frame(25),
            TimeFraction {
                numerator: 1,
                denominator: 1
            }
        );
        assert_eq!(
            a25.time_at_frame(50),
            TimeFraction {
                numerator: 2,
                denominator: 1
            }
        );

        let ritmo = load("examples/ritmo-23976.json").unwrap();
        assert_eq!(ritmo.film, "ritmo-23976");
        assert_eq!(
            ritmo.time_at_frame(24000),
            TimeFraction {
                numerator: 1001,
                denominator: 1
            }
        );
        assert_eq!(
            FrameRate {
                numerator: 30000,
                denominator: 1001
            }
            .time_at(30000),
            TimeFraction {
                numerator: 1001,
                denominator: 1
            }
        );
    }

    /// SAI-043 (AC2): el recorrido declarado en centímetros llega a
    /// metros por la conversión tipada, sin salir del entero v1.
    #[test]
    fn centimetros_del_plano_en_metros() {
        let f = film();
        assert_eq!(f.shots[0].camera_end_cm, 200);
        assert_eq!(f.shots[0].camera_end_m(), 2.0);
        assert_eq!(f.shots[1].camera_end_cm, 400);
        assert_eq!(f.shots[1].camera_end_m(), 4.0);
    }
}
