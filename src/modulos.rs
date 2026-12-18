//! Ensamblaje editable de módulos y sus balizas.
//!
//! Una escena declara piezas opacas con su tamaño en metros, instancias que
//! pueden compartir forma y uniones padre e hijo. Al resolver la escena cada
//! baliza conserva la posición de su padre: mover la plataforma mueve también
//! su luz y deja intacto su identificador.
//!
//! Una instancia puede declarar además una trayectoria rígida explícita:
//! claves de posición local por fotograma del reloj del mundo ([`Clave`]).
//! [`resolver_en`] muestrea la pose de un fotograma concreto como función
//! pura de ese entero, sin estado acumulativo, así que el orden en que se
//! lean las tomas no cambia ninguna pose; [`resolver`] conserva la pose
//! estática v1 (`position`) para las escenas sin trayectorias. Aquí no hay
//! motor de cuerpos rígidos, animación esquelética ni orientación animada:
//! cada pieza solo se traslada, con su forma intacta.
use crate::planner::Diagnostic;
use crate::render::{Apariencia, Vista, agua_simplificada, graduar};
use crate::scene::{H, W};
use glam::{Vec3, vec3};
use jpeg_encoder::{ColorType, Encoder, EncodingError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::fs;

/// Rehearsal completo en 3D editable (SAI-014): escena con trayectorias,
/// montaje de intervalos y cámara por plano hasta MP4 con manifiesto.
pub mod rehearsal;

/// Paquete ciego y respuesta del espectador (SAI-017): primera
/// proyección acotada, captura previa a entregar el resto y
/// comparación posterior, sin veredictos geométricos. Se declara
/// aquí —no en `main.rs`, reservado a la ola paralela de SAI-026—;
/// el cableado CLI queda como paso siguiente tras esa integración.
#[allow(dead_code)]
pub mod ciego;

/// Montaje local con sustitución de un plano y recuperación del
/// anterior (SAI-035): manifiesto de segmentos con identidad y huella
/// por fuente, exportación FFmpeg honesta (reutilizado/recodificado) y
/// revisión de uniones con el comparador de `recibida`. Se declara
/// aquí —no en `main.rs`, reservado a la ola paralela de presupuesto
/// (SAI-032)—, mismo precedente que `ciego`; el cableado CLI queda
/// como paso siguiente tras esa integración.
#[allow(dead_code)]
pub mod montaje;

/// Reemplazo del entorno conservando el interior (SAI-030):
/// material registrado con procedencia y licencia, composición
/// local con máscara proporcionada y fondo nuevo (interior exacto
/// antes de compresión y tras decodificar una salida sin pérdida),
/// correspondencia temporal explícita ante tasas distintas y
/// exportación externa deshabilitada sin autorización del material.
/// Se declara aquí, mismo precedente que `montaje` y `ciego`; el
/// comando `entorno` de `main.rs` lo cablea (componer/exportar).
#[allow(dead_code)]
pub mod entorno;

/// Identificador del esquema de la escena editable.
pub const SCHEMA: &str = "saiakera.modulos.v1";

/// La escena no se puede leer o no cumple el contrato.
pub const INVALID_SCENE: &str = "invalid_scene";
/// Dos instancias declaran el mismo identificador.
pub const DUPLICATE_ID: &str = "duplicate_id";
/// Una dimensión falta, es negativa o no es un número finito.
pub const INVALID_DIMENSION: &str = "invalid_dimension";
/// La unión declara un padre que no existe.
pub const MISSING_PARENT: &str = "missing_parent";
/// Las uniones forman un ciclo.
pub const PARENT_CYCLE: &str = "parent_cycle";
/// La escena no declara la instancia pedida.
pub const UNKNOWN_INSTANCE: &str = "unknown_instance";
/// Los argumentos del comando no son utilizables.
pub const INVALID_ARGUMENT: &str = "invalid_argument";
/// La cámara está dentro de un volumen sólido de la escena (SAI-013).
pub const CAMERA_INSIDE_SOLID: &str = "camera_inside_solid";
/// Dos claves declaran posiciones contradictorias en el mismo fotograma (SAI-012).
pub const CONTRADICTORY_KEY: &str = "contradictory_key";

/// Margen con el que dos impactos se consideran el mismo punto, en metros.
const EMPATE: f32 = 1.0e-4;
/// Nivel del agua en el plano de la escena, en metros.
const AGUA_Y: f32 = -0.55;

/// Error de la escena con código estable, mensaje y ruta del dato.
#[derive(Debug, Clone)]
pub struct MontajeError {
    /// Código estable, legible sin interpretar texto humano.
    pub code: &'static str,
    /// Explicación para la persona que lee el error.
    pub message: String,
    /// Ruta del dato que falla, como `instances[2].parent`.
    pub path: Option<String>,
}
impl MontajeError {
    fn con_ruta(code: &'static str, message: impl Into<String>, path: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            path: Some(path.into()),
        }
    }
    fn sin_ruta(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            path: None,
        }
    }
}
impl fmt::Display for MontajeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(p) => write!(f, "{}: {} ({})", self.code, self.message, p),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl Error for MontajeError {}
impl Serialize for MontajeError {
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

/// Forma de una pieza opaca.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Form {
    /// Caja opaca con lados en metros.
    Box,
    /// Esfera opaca con radio en metros.
    Sphere,
}

/// Instancia de una pieza en la escena.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Instance {
    /// Identificador único de la instancia.
    pub id: String,
    /// Forma de la pieza.
    pub form: Form,
    /// Lados de la caja en metros, en [x, y, z].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<[f32; 3]>,
    /// Radio de la esfera en metros.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radius: Option<f32>,
    /// Posición local en metros: sobre el padre si lo declara, en el mundo si no.
    pub position: [f32; 3],
    /// Padre de la unión.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// Trayectoria rígida en el reloj del mundo (SAI-012). Sin ella la
    /// instancia conserva siempre `position`; con ella, [`resolver_en`]
    /// interpola la posición local de cada fotograma y `position` queda
    /// como la pose estática v1 que usa [`resolver`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trayectoria: Option<Trayectoria>,
}

/// Forma del segmento entre una clave y la siguiente (SAI-012).
///
/// La declara cada clave y gobierna el tramo que sale de ella hasta la
/// siguiente; la de la última clave no gobierna ningún tramo. Con
/// `u` entre 0 y 1 dentro del segmento, la posición avanza
/// `desde + (hasta - desde) * forma(u)`:
///
/// - `lineal`: `u`; velocidad constante en el tramo.
/// - `suave`: `u²(3-2u)`, el suavizado v1 de [`suave`]; arranca y frena en
///   reposo (la convergencia de los módulos, con arranque y frenada suaves).
/// - `acelera`: `u²`; aceleración uniforme desde el reposo (el carro al
///   partir: velocidad cero en la clave y constante al final del tramo).
/// - `frena`: `2u-u²`; frenada uniforme hasta el reposo (el carro al
///   detenerse: velocidad constante al entrar y cero al final).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Interp {
    /// Avance lineal en el fotograma.
    #[default]
    Lineal,
    /// Suavizado v1: arranca y frena en reposo.
    Suave,
    /// Aceleración uniforme desde el reposo: `u²`.
    Acelera,
    /// Frenada uniforme hasta el reposo: `2u-u²`.
    Frena,
}
impl Interp {
    /// Fracción del tramo recorrida en `u` (0..=1).
    fn forma(self, u: f32) -> f32 {
        match self {
            Interp::Lineal => u,
            Interp::Suave => suave(u),
            Interp::Acelera => u * u,
            Interp::Frena => 2.0 * u - u * u,
        }
    }
}
fn es_lineal(interp: &Interp) -> bool {
    *interp == Interp::Lineal
}

/// Una clave de la trayectoria: la posición local en un fotograma del
/// reloj del mundo (SAI-012).
///
/// El fotograma es el índice entero del montaje completo (el mismo reloj
/// que los `world_origin` de la película), no el de la toma ni el `u` de
/// la cámara: por eso muestrear una toma suelta conserva velocidad y fase.
/// Antes de la primera clave y tras la última, la pieza se mantiene en la
/// posición de esa clave.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Clave {
    /// Fotograma del reloj del mundo en que la pieza ocupa `posicion`.
    pub fotograma: u32,
    /// Posición local en metros, en [x, y, z]: sobre el padre si lo hay.
    pub posicion: [f32; 3],
    /// Forma del tramo hasta la clave siguiente; por defecto, lineal.
    #[serde(default, skip_serializing_if = "es_lineal")]
    pub interp: Interp,
}

/// Trayectoria rígida explícita de una instancia (SAI-012): solo traslada,
/// nunca rota ni deforma, así que una baliza hija sigue a su plataforma
/// conservando su desplazamiento relativo exacto.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Trayectoria {
    /// Claves en el orden declarado; el muestreo las ordena por fotograma.
    pub claves: Vec<Clave>,
}

/// Tope de claves por trayectoria: el guion completo usa ocho.
const MAX_CLAVES: usize = 256;

impl Trayectoria {
    /// Claves ordenadas por fotograma y sin duplicados idénticos.
    ///
    /// El orden entre claves del mismo fotograma conserva el declarado
    /// (ordenación estable) y el primer duplicado idéntico manda. Dos
    /// claves contradictorias en el mismo fotograma las rechaza
    /// [`Trayectoria::validar`] antes de certificar la escena; si aun así
    /// se muestrea una escena sin validar, manda determinísticamente la
    /// primera declarada.
    fn ordenadas(&self) -> Vec<&Clave> {
        let mut claves: Vec<&Clave> = self.claves.iter().collect();
        claves.sort_by_key(|c| c.fotograma);
        let mut salida: Vec<&Clave> = Vec::with_capacity(claves.len());
        for clave in claves {
            let repetida = salida.last().is_some_and(|previa: &&Clave| {
                previa.fotograma == clave.fotograma
                    && previa.posicion == clave.posicion
                    && previa.interp == clave.interp
            });
            if !repetida {
                salida.push(clave);
            }
        }
        salida
    }

    /// Posición local en un fotograma del reloj del mundo.
    ///
    /// Función pura del entero recibido: busca el segmento que lo contiene
    /// y lo interpola con la forma declarada en la clave de partida. Antes
    /// de la primera clave devuelve su posición y tras la última, la suya.
    /// Una trayectoria vacía no mueve nada: devuelve el origen, y quien
    /// llama cae a la posición estática (validarla es trabajo de
    /// [`Ensamblaje::validate`]).
    pub fn posicion_en(&self, fotograma: u32) -> Vec3 {
        let claves = self.ordenadas();
        let Some(primera) = claves.first() else {
            return Vec3::ZERO;
        };
        if fotograma <= primera.fotograma {
            return Vec3::from_array(primera.posicion);
        }
        for par in claves.windows(2) {
            let (desde, hasta) = (par[0], par[1]);
            if fotograma <= hasta.fotograma {
                let u = (fotograma - desde.fotograma) as f32
                    / (hasta.fotograma - desde.fotograma) as f32;
                return Vec3::from_array(desde.posicion)
                    .lerp(Vec3::from_array(hasta.posicion), desde.interp.forma(u));
            }
        }
        Vec3::from_array(claves.last().expect("hay claves").posicion)
    }

    /// Fotogramas declarados, en orden: los instantes que [`Ensamblaje::validate`]
    /// comprueba además de la pose estática.
    fn fotogramas(&self) -> impl Iterator<Item = u32> + '_ {
        self.claves.iter().map(|c| c.fotograma)
    }

    /// Valida la trayectoria de la instancia `i` (SAI-012).
    ///
    /// Dos claves en el mismo fotograma con distinta posición —o distinta
    /// interpolación, que cambia el tramo siguiente— se contradicen y se
    /// rechazan con [`CONTRADICTORY_KEY`] y la ruta de la segunda clave;
    /// un duplicado idéntico no contradice nada y el muestreo lo funde.
    fn validar(&self, i: usize, id: &str) -> Result<(), MontajeError> {
        let prefijo = format!("instances[{i}].trayectoria.claves");
        if self.claves.is_empty() {
            return Err(MontajeError::con_ruta(
                INVALID_SCENE,
                format!("La trayectoria de {id} no declara ninguna clave"),
                &prefijo,
            ));
        }
        if self.claves.len() > MAX_CLAVES {
            return Err(MontajeError::con_ruta(
                INVALID_SCENE,
                format!(
                    "La trayectoria de {id} declara {} claves; el máximo es {MAX_CLAVES}",
                    self.claves.len()
                ),
                &prefijo,
            ));
        }
        let mut vistas: BTreeMap<u32, (&[f32; 3], Interp)> = BTreeMap::new();
        for (j, clave) in self.claves.iter().enumerate() {
            for (k, v) in clave.posicion.iter().enumerate() {
                if !v.is_finite() {
                    return Err(MontajeError::con_ruta(
                        INVALID_DIMENSION,
                        "La posición de la clave no es un número finito",
                        format!("{prefijo}[{j}].posicion[{k}]"),
                    ));
                }
            }
            if let Some((previa, interp_previa)) = vistas.get(&clave.fotograma)
                && (*previa != &clave.posicion || *interp_previa != clave.interp)
            {
                return Err(MontajeError::con_ruta(
                    CONTRADICTORY_KEY,
                    format!(
                        "Dos claves contradictorias para {id} en el fotograma {}",
                        clave.fotograma
                    ),
                    format!("{prefijo}[{j}].fotograma"),
                ));
            }
            vistas.insert(clave.fotograma, (&clave.posicion, clave.interp));
        }
        Ok(())
    }
}

impl Instance {
    /// Posición local de la instancia en un fotograma del reloj del mundo
    /// (SAI-012): la interpolada por su trayectoria si la declara y tiene
    /// claves, su `position` estática en caso contrario.
    pub fn posicion_en(&self, fotograma: u32) -> Vec3 {
        match &self.trayectoria {
            Some(trayectoria) if !trayectoria.claves.is_empty() => {
                trayectoria.posicion_en(fotograma)
            }
            _ => Vec3::from_array(self.position),
        }
    }
}

/// Calzada unida entre las dos costas.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Road {
    /// Extremos de la calzada en metros sobre X.
    pub x_limits: [f32; 2],
    /// Extremos de la calzada en metros sobre Z.
    pub z_limits: [f32; 2],
}

/// Movimiento de la cámara en el ensayo (SAI-013). Solo estos tres, sobre
/// cuerpos rígidos: la declaración no anima el mundo, solo elige de dónde
/// se mira al muestrear el instante `u` con [`camara_en`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ModoCamara {
    /// La cámara no se mueve: `eye` y el objetivo constantes.
    #[default]
    Fija,
    /// El ojo viaja de `eye` a `eye_end` con objetivo constante (punto o actor).
    Travelling,
    /// El ojo viaja de `eye` a `eye_end` mirando siempre al actor objetivo.
    /// Exige `target_actor`.
    Seguimiento,
}
impl ModoCamara {
    /// Nombre estable del modo, para el informe.
    pub fn nombre(self) -> &'static str {
        match self {
            ModoCamara::Fija => "fija",
            ModoCamara::Travelling => "travelling",
            ModoCamara::Seguimiento => "seguimiento",
        }
    }
}

/// Cámara de la vista previa.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Camera {
    /// Posición de la cámara en metros. En travelling y seguimiento es el
    /// extremo inicial, en `u = 0`.
    pub eye: [f32; 3],
    /// Extremo final del ojo, en `u = 1`. Solo con `modo` travelling o
    /// seguimiento; en fija sobra y se rechaza.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eye_end: Option<[f32; 3]>,
    /// Punto que mira la cámara, en metros. Objetivo por punto: manda si
    /// no se declara `target_actor`.
    pub target: [f32; 3],
    /// Actor objetivo: instancia cuya posición en el mundo es el objetivo.
    /// Prevalece sobre `target` cuando se declara.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_actor: Option<String>,
    /// Campo de visión vertical en grados.
    #[serde(default = "campo_por_defecto")]
    pub fov_deg: f32,
    /// Eje vertical de la cámara; por defecto, el eje Y del mundo. Si es
    /// paralelo a la mirada se aplica la reserva documentada de
    /// [`Camara::nueva`] y el informe la señala.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub up: Option<[f32; 3]>,
    /// Movimiento de la cámara; por defecto, fija.
    #[serde(default)]
    pub modo: ModoCamara,
}
fn campo_por_defecto() -> f32 {
    38.0
}

/// Escena editable de módulos y sus balizas.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Ensamblaje {
    /// Versión del esquema de la escena.
    pub version: u8,
    /// Identificador de la escena.
    pub name: String,
    /// Calzada unida de la escena.
    pub road: Road,
    /// Cámara de la vista previa.
    pub camera: Camera,
    /// Instancia que mide la vista previa.
    pub subject: String,
    /// Instancias de la escena, en el orden en que se declaran.
    pub instances: Vec<Instance>,
}

/// Identificadores admitidos en la escena.
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 48
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

impl Ensamblaje {
    /// Valida la escena: dimensiones, identificadores, uniones y sujeto.
    ///
    /// Cada rechazo señala la ruta del dato que lo provoca.
    pub fn validate(&self) -> Result<(), MontajeError> {
        if self.version != 1 {
            return Err(MontajeError::con_ruta(
                INVALID_SCENE,
                "Solo se admite la versión 1 de la escena",
                "version",
            ));
        }
        if !valid_id(&self.name) {
            return Err(MontajeError::con_ruta(
                INVALID_SCENE,
                "Identificador de escena incorrecto",
                "name",
            ));
        }
        let [x0, x1] = self.road.x_limits;
        if !(x0.is_finite() && x1.is_finite() && x0 < x1) {
            return Err(MontajeError::con_ruta(
                INVALID_DIMENSION,
                "Los extremos de la calzada no son válidos",
                "road.x_limits",
            ));
        }
        let [z0, z1] = self.road.z_limits;
        if !(z0.is_finite() && z1.is_finite() && z0 < z1) {
            return Err(MontajeError::con_ruta(
                INVALID_DIMENSION,
                "Los extremos del ancho de la calzada no son válidos",
                "road.z_limits",
            ));
        }
        if !self
            .camera
            .eye
            .iter()
            .chain(self.camera.target.iter())
            .all(|v| v.is_finite())
        {
            return Err(MontajeError::con_ruta(
                INVALID_DIMENSION,
                "La cámara no tiene una posición válida",
                "camera.eye",
            ));
        }
        if !(1.0..=120.0).contains(&self.camera.fov_deg) {
            return Err(MontajeError::con_ruta(
                INVALID_DIMENSION,
                "El campo de visión no es válido",
                "camera.fov_deg",
            ));
        }
        if let Some(up) = self.camera.up
            && !up.iter().all(|v| v.is_finite())
        {
            return Err(MontajeError::con_ruta(
                INVALID_DIMENSION,
                "El eje vertical de la cámara no es válido",
                "camera.up",
            ));
        }
        if let Some(fin) = self.camera.eye_end
            && !fin.iter().all(|v| v.is_finite())
        {
            return Err(MontajeError::con_ruta(
                INVALID_DIMENSION,
                "El extremo final de la cámara no es válido",
                "camera.eye_end",
            ));
        }
        // Coherencia del modo declarado (SAI-013): el travelling y el
        // seguimiento viajan hasta eye_end; el seguimiento mira a un actor.
        match self.camera.modo {
            ModoCamara::Fija => {
                if self.camera.eye_end.is_some() {
                    return Err(MontajeError::con_ruta(
                        INVALID_DIMENSION,
                        "Una cámara fija no declara extremo final",
                        "camera.eye_end",
                    ));
                }
            }
            ModoCamara::Travelling => {
                if self.camera.eye_end.is_none() {
                    return Err(MontajeError::con_ruta(
                        INVALID_DIMENSION,
                        "El travelling necesita un extremo final en eye_end",
                        "camera.eye_end",
                    ));
                }
            }
            ModoCamara::Seguimiento => {
                if self.camera.eye_end.is_none() {
                    return Err(MontajeError::con_ruta(
                        INVALID_DIMENSION,
                        "El seguimiento necesita un extremo final en eye_end",
                        "camera.eye_end",
                    ));
                }
                if self.camera.target_actor.is_none() {
                    return Err(MontajeError::con_ruta(
                        INVALID_DIMENSION,
                        "El seguimiento necesita un actor objetivo en target_actor",
                        "camera.target_actor",
                    ));
                }
            }
        }
        if self.instances.is_empty() || self.instances.len() > 64 {
            return Err(MontajeError::con_ruta(
                INVALID_SCENE,
                "Una escena lleva entre 1 y 64 instancias",
                "instances",
            ));
        }
        let mut ids: BTreeMap<&str, usize> = BTreeMap::new();
        for (i, inst) in self.instances.iter().enumerate() {
            if !valid_id(&inst.id) {
                return Err(MontajeError::con_ruta(
                    INVALID_SCENE,
                    "Identificador de instancia incorrecto",
                    format!("instances[{i}].id"),
                ));
            }
            if ids.insert(&inst.id, i).is_some() {
                return Err(MontajeError::con_ruta(
                    DUPLICATE_ID,
                    format!("El identificador {} está repetido", inst.id),
                    format!("instances[{i}].id"),
                ));
            }
            self.validar_dimensions(i, inst)?;
            if let Some(trayectoria) = &inst.trayectoria {
                trayectoria.validar(i, &inst.id)?;
            }
            for (k, v) in inst.position.iter().enumerate() {
                if !v.is_finite() {
                    return Err(MontajeError::con_ruta(
                        INVALID_DIMENSION,
                        "La posición no es un número finito",
                        format!("instances[{i}].position[{k}]"),
                    ));
                }
            }
        }
        for (i, inst) in self.instances.iter().enumerate() {
            if let Some(p) = &inst.parent
                && !ids.contains_key(p.as_str())
            {
                return Err(MontajeError::con_ruta(
                    MISSING_PARENT,
                    format!("El padre {p} no existe en la escena"),
                    format!("instances[{i}].parent"),
                ));
            }
        }
        if let Some((ciclo, cierre)) = self.ciclo() {
            return Err(MontajeError::con_ruta(
                PARENT_CYCLE,
                format!("Las uniones forman un ciclo: {}", ciclo.join(" -> ")),
                format!("instances[{cierre}].parent"),
            ));
        }
        if !ids.contains_key(self.subject.as_str()) {
            return Err(MontajeError::con_ruta(
                UNKNOWN_INSTANCE,
                format!("La escena no declara el sujeto {}", self.subject),
                "subject",
            ));
        }
        // Objetivo por actor (SAI-013): el actor nombrado debe existir.
        if let Some(actor) = &self.camera.target_actor {
            if !valid_id(actor) {
                return Err(MontajeError::con_ruta(
                    INVALID_DIMENSION,
                    "El actor objetivo no es un identificador válido",
                    "camera.target_actor",
                ));
            }
            if !ids.contains_key(actor.as_str()) {
                return Err(MontajeError::con_ruta(
                    UNKNOWN_INSTANCE,
                    format!("La escena no declara el actor objetivo {actor}"),
                    "camera.target_actor",
                ));
            }
        }
        // La cámara no puede estar dentro de un volumen sólido: se señala
        // antes de certificar ningún plano, en ambos extremos declarados.
        let resueltas = resolver(self);
        let mut extremos: Vec<(Vec3, &str)> =
            vec![(Vec3::from_array(self.camera.eye), "camera.eye")];
        if let Some(fin) = self.camera.eye_end {
            extremos.push((Vec3::from_array(fin), "camera.eye_end"));
        }
        for (ojo, ruta) in &extremos {
            if let Some(id) = camara_en_solido(*ojo, &resueltas) {
                return Err(MontajeError::con_ruta(
                    CAMERA_INSIDE_SOLID,
                    format!("La cámara está dentro de {id}"),
                    *ruta,
                ));
            }
        }
        // Con trayectorias (SAI-012) los instantes clave también son
        // poses certificables: una pieza en marcha no puede tragarse el
        // ojo entre la pose estática y su primer fotograma declarado.
        let mut fotogramas: Vec<u32> = self
            .instances
            .iter()
            .filter_map(|inst| inst.trayectoria.as_ref())
            .flat_map(|trayectoria| trayectoria.fotogramas())
            .collect();
        fotogramas.sort_unstable();
        fotogramas.dedup();
        for fotograma in fotogramas {
            let resueltas = resolver_en(self, fotograma);
            for (ojo, ruta) in &extremos {
                if let Some(id) = camara_en_solido(*ojo, &resueltas) {
                    return Err(MontajeError::con_ruta(
                        CAMERA_INSIDE_SOLID,
                        format!("La cámara está dentro de {id} en el fotograma {fotograma}"),
                        *ruta,
                    ));
                }
            }
        }
        Ok(())
    }

    /// Valida las medidas de una instancia según su forma.
    fn validar_dimensions(&self, i: usize, inst: &Instance) -> Result<(), MontajeError> {
        match inst.form {
            Form::Box => {
                let Some(size) = inst.size else {
                    return Err(MontajeError::con_ruta(
                        INVALID_DIMENSION,
                        "La caja no declara sus lados",
                        format!("instances[{i}].size"),
                    ));
                };
                for (k, v) in size.iter().enumerate() {
                    if !(v.is_finite() && *v > 0.0) {
                        return Err(MontajeError::con_ruta(
                            INVALID_DIMENSION,
                            "El lado de la caja no es una medida válida",
                            format!("instances[{i}].size[{k}]"),
                        ));
                    }
                }
                if inst.radius.is_some() {
                    return Err(MontajeError::con_ruta(
                        INVALID_DIMENSION,
                        "Una caja no declara radio",
                        format!("instances[{i}].radius"),
                    ));
                }
            }
            Form::Sphere => {
                let Some(radius) = inst.radius else {
                    return Err(MontajeError::con_ruta(
                        INVALID_DIMENSION,
                        "La esfera no declara su radio",
                        format!("instances[{i}].radius"),
                    ));
                };
                if !(radius.is_finite() && radius > 0.0) {
                    return Err(MontajeError::con_ruta(
                        INVALID_DIMENSION,
                        "El radio de la esfera no es una medida válida",
                        format!("instances[{i}].radius"),
                    ));
                }
                if inst.size.is_some() {
                    return Err(MontajeError::con_ruta(
                        INVALID_DIMENSION,
                        "Una esfera no declara lados",
                        format!("instances[{i}].size"),
                    ));
                }
            }
        }
        Ok(())
    }

    /// Ciclo de uniones más pequeño y posición de la unión que lo cierra.
    ///
    /// El ciclo se normaliza para que el mismo error salga siempre con la misma
    /// ruta, sin importar el orden en que se declaren las instancias.
    fn ciclo(&self) -> Option<(Vec<String>, usize)> {
        let index: BTreeMap<&str, usize> = self
            .instances
            .iter()
            .enumerate()
            .map(|(i, inst)| (inst.id.as_str(), i))
            .collect();
        let mut mejor: Option<(Vec<String>, usize)> = None;
        for inicio in 0..self.instances.len() {
            let mut camino: Vec<&str> = Vec::new();
            let mut vistos: BTreeMap<&str, usize> = BTreeMap::new();
            let mut actual = inicio;
            let encontrado = loop {
                let inst = &self.instances[actual];
                camino.push(inst.id.as_str());
                let Some(padre) = &inst.parent else {
                    break None;
                };
                if let Some(&pos) = vistos.get(padre.as_str()) {
                    break Some(camino[pos..].to_vec());
                }
                vistos.insert(inst.id.as_str(), camino.len() - 1);
                actual = index[padre.as_str()];
            };
            let Some(ciclo) = encontrado else {
                continue;
            };
            // La rotación empieza por el identificador menor: el mismo ciclo
            // produce siempre la misma ruta.
            let menor = ciclo
                .iter()
                .enumerate()
                .min_by_key(|(_, id)| **id)
                .map(|(k, _)| k)
                .unwrap_or(0);
            let rotada: Vec<String> = (0..ciclo.len())
                .map(|k| ciclo[(menor + k) % ciclo.len()].to_string())
                .collect();
            let cierre = index[ciclo[(menor + ciclo.len() - 1) % ciclo.len()]];
            let mejor_ciclo = mejor.as_ref().map(|(c, _)| c.clone());
            if mejor_ciclo.as_ref().is_none_or(|c| rotada < *c) {
                mejor = Some((rotada, cierre));
            }
        }
        mejor
    }
}

/// Instancia resuelta: su forma y su posición en el mundo.
#[derive(Clone, Debug)]
pub struct Resuelta {
    /// Identificador de la instancia.
    pub id: String,
    /// Forma de la pieza.
    pub form: Form,
    /// Lados de la caja en metros.
    pub size: Option<[f32; 3]>,
    /// Radio de la esfera en metros.
    pub radius: Option<f32>,
    /// Posición local de la instancia: la estática de [`resolver`] o la
    /// muestreada en el fotograma de [`resolver_en`] (SAI-012).
    pub local: Vec3,
    /// Posición de la instancia en el mundo.
    pub world: Vec3,
    /// Padre de la unión, si lo tiene.
    pub parent: Option<String>,
}
impl Resuelta {
    /// Caja envolvente de la pieza en el mundo.
    pub fn bounds(&self) -> Bounds {
        let half = match self.form {
            Form::Box => Vec3::from_array(self.size.expect("caja con lados")) * 0.5,
            Form::Sphere => Vec3::splat(self.radius.expect("esfera con radio")),
        };
        Bounds {
            min: (self.world - half).to_array(),
            max: (self.world + half).to_array(),
        }
    }
}

/// Caja envolvente de una pieza.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Bounds {
    /// Esquina mínima en metros.
    pub min: [f32; 3],
    /// Esquina máxima en metros.
    pub max: [f32; 3],
}

/// Resuelve la escena: cada instancia recibe su posición en el mundo.
///
/// La posición local se suma a la del padre, de modo que la unión se
/// conserva y las balizas siguen a su plataforma. Esta es la pose
/// estática v1: usa `position` tal cual, también en escenas con
/// trayectorias, y es el `resolver_en` de cualquier fotograma cuando
/// ninguna instancia declara una.
pub fn resolver(escena: &Ensamblaje) -> Vec<Resuelta> {
    resolver_con(escena, None)
}

/// Resuelve la escena en un fotograma del reloj del mundo (SAI-012).
///
/// Cada instancia con trayectoria ocupa su posición interpolada en ese
/// fotograma ([`Instance::posicion_en`]) y las demás, su `position`; la
/// suma padre e hijo se rehace en cada llamada. La función es pura: no
/// guarda ni acumula nada entre llamadas, así que muestrear tomas en
/// cualquier orden —aislado, secuencial o reordenado— produce las mismas
/// poses, y el resultado alimenta igual a [`camara_en`] que a
/// [`dibujar_con`]. El fotograma es el índice entero del montaje, no el
/// `u` de la cámara.
pub fn resolver_en(escena: &Ensamblaje, fotograma: u32) -> Vec<Resuelta> {
    resolver_con(escena, Some(fotograma))
}

/// Núcleo común de [`resolver`] y [`resolver_en`].
fn resolver_con(escena: &Ensamblaje, fotograma: Option<u32>) -> Vec<Resuelta> {
    let index: BTreeMap<&str, usize> = escena
        .instances
        .iter()
        .enumerate()
        .map(|(i, inst)| (inst.id.as_str(), i))
        .collect();
    let mut cache: Vec<Option<Vec3>> = vec![None; escena.instances.len()];
    let mut resueltas = Vec::with_capacity(escena.instances.len());
    for (i, inst) in escena.instances.iter().enumerate() {
        let local = local_en(inst, fotograma);
        let world = mundo(escena, i, &index, &mut cache, fotograma);
        resueltas.push(Resuelta {
            id: inst.id.clone(),
            form: inst.form,
            size: inst.size,
            radius: inst.radius,
            local,
            world,
            parent: inst.parent.clone(),
        });
    }
    resueltas
}

/// Posición local efectiva: la muestreada si hay fotograma, la estática si no.
fn local_en(inst: &Instance, fotograma: Option<u32>) -> Vec3 {
    match fotograma {
        Some(f) => inst.posicion_en(f),
        None => Vec3::from_array(inst.position),
    }
}

/// Posición en el mundo de una instancia, siguiendo su cadena de uniones.
fn mundo(
    escena: &Ensamblaje,
    i: usize,
    index: &BTreeMap<&str, usize>,
    cache: &mut Vec<Option<Vec3>>,
    fotograma: Option<u32>,
) -> Vec3 {
    if let Some(v) = cache[i] {
        return v;
    }
    let inst = &escena.instances[i];
    let local = local_en(inst, fotograma);
    let valor = match &inst.parent {
        Some(p) => mundo(escena, index[p.as_str()], index, cache, fotograma) + local,
        None => local,
    };
    cache[i] = Some(valor);
    valor
}

/// Vertical efectivamente usada al construir la base (SAI-013).
///
/// La declarada manda; si es paralela a la mirada (la orientación singular
/// de un cenital que coincide con la vertical elegida) se aplica la reserva
/// documentada, en este orden: `−Z` y después `+X`. Un eje unitario no puede
/// ser paralelo a dos ejes del mundo, así que la reserva siempre resuelve;
/// usarla no es un error, pero el informe la señala con [`Self::nombre`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerticalReserva {
    /// La vertical declarada (o el eje Y por defecto) sirve.
    Declarada,
    /// Primera reserva: el eje `−Z` del mundo. Mirando a `−Y` (cenital)
    /// deja `+X` a la derecha y `−Z` arriba, como pide el guion S09.
    ReservaNegZ,
    /// Segunda reserva: el eje `+X` del mundo, cuando la mirada es `Z`.
    ReservaMasX,
}
impl VerticalReserva {
    /// Nombre estable de la vertical usada, para el informe.
    pub fn nombre(self) -> &'static str {
        match self {
            VerticalReserva::Declarada => "declarada",
            VerticalReserva::ReservaNegZ => "reserva:-Z",
            VerticalReserva::ReservaMasX => "reserva:+X",
        }
    }
}

/// Base de la cámara con su campo de visión resuelto.
#[derive(Clone, Copy, Debug)]
pub struct Camara {
    /// Posición de la cámara.
    pub eye: Vec3,
    /// Dirección hacia la que mira.
    pub forward: Vec3,
    /// Eje horizontal de la cámara.
    pub right: Vec3,
    /// Eje vertical de la cámara.
    pub up: Vec3,
    /// Tangente de la mitad del campo de visión vertical.
    pub k: f32,
    /// Vertical usada: la declarada o la reserva aplicada (SAI-013).
    pub vertical: VerticalReserva,
}
impl Camara {
    /// Construye la base de la cámara y comprueba que no sea degenerada.
    ///
    /// Objetivo por punto: usa `eye` y `target` declarados. Para objetivo
    /// por actor y movimiento interpolado, la superficie es [`camara_en`].
    /// La orientación singular (vertical paralela a la mirada) no se
    /// rechaza: se aplica la reserva de [`VerticalReserva`] y queda señalada
    /// en `vertical` y en el informe.
    pub fn nueva(c: &Camera) -> Result<Camara, MontajeError> {
        if !(1.0..=120.0).contains(&c.fov_deg) {
            return Err(MontajeError::con_ruta(
                INVALID_DIMENSION,
                "El campo de visión no es válido",
                "camera.fov_deg",
            ));
        }
        let eye = Vec3::from_array(c.eye);
        let target = Vec3::from_array(c.target);
        let hacia = target - eye;
        if !hacia.is_finite() || hacia.length_squared() < 1.0e-12 {
            return Err(MontajeError::con_ruta(
                INVALID_DIMENSION,
                "La cámara mira a su propio punto de vista",
                "camera.target",
            ));
        }
        let forward = hacia.normalize();
        let declarada = c.up.map(Vec3::from_array).filter(|u| {
            u.x.is_finite() && u.y.is_finite() && u.z.is_finite() && u.length_squared() >= 1.0e-12
        });
        let Some((right, vertical)) = bases(forward, declarada) else {
            return Err(MontajeError::con_ruta(
                INVALID_DIMENSION,
                "El eje vertical de la cámara no sirve para esta vista",
                "camera.up",
            ));
        };
        let right = right.normalize();
        let up = right.cross(forward);
        Ok(Camara {
            eye,
            forward,
            right,
            up,
            k: (c.fov_deg.to_radians() * 0.5).tan(),
            vertical,
        })
    }
    /// Dirección del rayo que sale por un píxel.
    pub fn rayo(&self, x: usize, y: usize) -> Vec3 {
        let sx = (2 * x + 1) as f32 / W as f32 - 1.0;
        let sy = 1.0 - (2 * y + 1) as f32 / H as f32;
        let right = self.right * self.k * W as f32 / H as f32;
        let up = self.up * self.k;
        (self.forward + sx * right + sy * up).normalize()
    }
    /// Proyecta un punto del mundo al plano de la imagen, en píxeles.
    fn proyectar(&self, punto: Vec3) -> Option<(f32, f32)> {
        let v = punto - self.eye;
        let z = v.dot(self.forward);
        if z <= 0.0 {
            return None;
        }
        let sx = v.dot(self.right) / (z * self.k * W as f32 / H as f32);
        let sy = v.dot(self.up) / (z * self.k);
        Some(((sx + 1.0) * 0.5 * W as f32, (1.0 - sy) * 0.5 * H as f32))
    }
}

/// Eje horizontal de la base y vertical usada, o `None` si ningún eje sirve.
///
/// Orden documentado: la vertical declarada (el eje Y del mundo si no hay
/// declarada), la reserva `−Z` y la reserva `+X` ([`VerticalReserva`]).
fn bases(forward: Vec3, declarada: Option<Vec3>) -> Option<(Vec3, VerticalReserva)> {
    for (eje, vertical) in [
        (declarada.unwrap_or(Vec3::Y), VerticalReserva::Declarada),
        (Vec3::NEG_Z, VerticalReserva::ReservaNegZ),
        (Vec3::X, VerticalReserva::ReservaMasX),
    ] {
        let right = forward.cross(eje);
        if right.length_squared() >= 1.0e-9 {
            return Some((right, vertical));
        }
    }
    None
}

/// Suavizado del recorrido, el mismo del plano v1: `u²(3−2u)`.
fn suave(u: f32) -> f32 {
    u * u * (3.0 - 2.0 * u)
}

/// Objetivo resuelto de la cámara: el actor declarado o el punto (SAI-013).
///
/// Un actor ausente se señala antes de certificar, con su ruta.
pub fn resolver_objetivo(camera: &Camera, resueltas: &[Resuelta]) -> Result<Vec3, MontajeError> {
    match &camera.target_actor {
        Some(actor) => resueltas
            .iter()
            .find(|r| &r.id == actor)
            .map(|r| r.world)
            .ok_or_else(|| {
                MontajeError::con_ruta(
                    UNKNOWN_INSTANCE,
                    format!("La escena no declara el actor objetivo {actor}"),
                    "camera.target_actor",
                )
            }),
        None => Ok(Vec3::from_array(camera.target)),
    }
}

/// Instancia sólida que contiene estrictamente el punto, si alguna (SAI-013).
///
/// En una caja manda el interior estricto de sus cotas; en una esfera, la
/// distancia al centro menor que el radio. Sobre la superficie no se señala:
/// el ojo apoyado en una cara no está dentro del volumen.
pub fn camara_en_solido(ojo: Vec3, resueltas: &[Resuelta]) -> Option<String> {
    resueltas
        .iter()
        .find(|r| match r.form {
            Form::Box => {
                let b = r.bounds();
                b.min[0] < ojo.x
                    && ojo.x < b.max[0]
                    && b.min[1] < ojo.y
                    && ojo.y < b.max[1]
                    && b.min[2] < ojo.z
                    && ojo.z < b.max[2]
            }
            Form::Sphere => (ojo - r.world).length() < r.radius.expect("esfera con radio"),
        })
        .map(|r| r.id.clone())
}

/// Cámara del ensayo en el instante `u` de su recorrido (SAI-013).
///
/// Superficie del director: posición (`eye` y, si el modo viaja,
/// `eye_end`), objetivo por actor (`target_actor`) o por punto (`target`),
/// referencia de vertical (`up`, con la reserva de [`Camara::nueva`]),
/// campo de visión (`fov_deg`) y modo (`modo`: fija, travelling o
/// seguimiento). `u` va de 0 a 1: en fija el ojo no se mueve; en travelling
/// el ojo interpola con el suavizado v1 y el objetivo no cambia; en
/// seguimiento el ojo interpola igual y el objetivo es el actor en cada
/// instante. La función es pura: no toca las instancias resueltas ni la escena,
/// así que cambiar de cámara nunca cambia el mundo ni otra toma.
pub fn camara_en(camera: &Camera, resueltas: &[Resuelta], u: f32) -> Result<Camara, MontajeError> {
    if !u.is_finite() || !(0.0..=1.0).contains(&u) {
        return Err(MontajeError::sin_ruta(
            INVALID_ARGUMENT,
            "El instante de la cámara va de 0 a 1",
        ));
    }
    if camera.modo == ModoCamara::Seguimiento && camera.target_actor.is_none() {
        return Err(MontajeError::con_ruta(
            INVALID_DIMENSION,
            "El seguimiento necesita un actor objetivo en target_actor",
            "camera.target_actor",
        ));
    }
    let objetivo = resolver_objetivo(camera, resueltas)?;
    let inicio = Vec3::from_array(camera.eye);
    let ojo = match camera.modo {
        ModoCamara::Fija => {
            if camera.eye_end.is_some() {
                return Err(MontajeError::con_ruta(
                    INVALID_DIMENSION,
                    "Una cámara fija no declara extremo final",
                    "camera.eye_end",
                ));
            }
            inicio
        }
        ModoCamara::Travelling | ModoCamara::Seguimiento => {
            let Some(fin) = camera.eye_end else {
                return Err(MontajeError::con_ruta(
                    INVALID_DIMENSION,
                    "Este modo necesita un extremo final en eye_end",
                    "camera.eye_end",
                ));
            };
            inicio.lerp(Vec3::from_array(fin), suave(u))
        }
    };
    if let Some(id) = camara_en_solido(ojo, resueltas) {
        return Err(MontajeError::con_ruta(
            CAMERA_INSIDE_SOLID,
            format!("La cámara está dentro de {id}"),
            "camera.eye",
        ));
    }
    if (objetivo - ojo).length_squared() < 1.0e-12 {
        let ruta = if camera.target_actor.is_some() {
            "camera.target_actor"
        } else {
            "camera.target"
        };
        return Err(MontajeError::con_ruta(
            INVALID_DIMENSION,
            "La cámara mira a su propio punto de vista",
            ruta,
        ));
    }
    Camara::nueva(&Camera {
        eye: ojo.to_array(),
        eye_end: None,
        target: objetivo.to_array(),
        target_actor: None,
        fov_deg: camera.fov_deg,
        up: camera.up,
        modo: ModoCamara::Fija,
    })
}

/// Impacto de un rayo con una pieza opaca: distancia y normal de la cara.
fn impacto(r: &Resuelta, o: Vec3, d: Vec3) -> Option<(f32, Vec3)> {
    match r.form {
        Form::Box => {
            let half = Vec3::from_array(r.size.expect("caja con lados")) * 0.5;
            hit_caja(o, d, r.world - half, r.world + half)
        }
        Form::Sphere => {
            let radio = r.radius.expect("esfera con radio");
            let oc = r.world - o;
            let b = d.dot(oc);
            let disc = b * b - (oc.length_squared() - radio * radio);
            (disc >= 0.0 && b > 0.0).then(|| {
                let t = b - disc.sqrt();
                (t, (o + d * t - r.world).normalize())
            })
        }
    }
}

/// Impacto de un rayo con una caja: distancia y normal de la cara entrada.
///
/// El eje de entrada es el último que atraviesa el rayo: de ahí sale la
/// normal, que decide el color de la cara.
fn hit_caja(o: Vec3, d: Vec3, lo: Vec3, hi: Vec3) -> Option<(f32, Vec3)> {
    let inv = d.signum() / d.abs().max(Vec3::splat(1e-12));
    let a = (lo - o) * inv;
    let b = (hi - o) * inv;
    let entrada = a.min(b);
    let salida = a.max(b);
    let near = entrada.max_element();
    let far = salida.min_element();
    if !(far >= near && near > 0.) {
        return None;
    }
    let normal = if entrada.x >= entrada.y && entrada.x >= entrada.z {
        Vec3::X * if d.x > 0. { -1. } else { 1. }
    } else if entrada.y >= entrada.z {
        Vec3::Y * if d.y > 0. { -1. } else { 1. }
    } else {
        Vec3::Z * if d.z > 0. { -1. } else { 1. }
    };
    Some((near, normal))
}

/// Elige el impacto más cercano; en empate, el identificador menor.
///
/// La comparación no depende del orden de las instancias: dos piezas a la
/// misma distancia siempre se resuelven igual.
fn mejor(actual: Option<(f32, usize)>, t: f32, i: usize, ids: &[String]) -> Option<(f32, usize)> {
    match actual {
        None => Some((t, i)),
        Some((mejor_t, mejor_i)) => {
            if t < mejor_t - EMPATE || ((t - mejor_t).abs() <= EMPATE && ids[i] < ids[mejor_i]) {
                Some((t, i))
            } else {
                actual
            }
        }
    }
}

/// Medida del sujeto en la vista previa.
#[derive(Clone, Debug, Serialize)]
pub struct Measurement {
    /// Instancia medida.
    pub subject: String,
    /// Estado geométrico del sujeto en la vista.
    pub diagnostic: Diagnostic,
    /// Píxeles del sujeto dentro de la vista.
    pub isolated_px: u32,
    /// Píxeles del sujeto que se ven.
    pub visible_px: u32,
    /// Píxeles del sujeto que quedan tapados.
    pub occluded_px: u32,
    /// Si el sujeto toca el borde de la vista.
    pub clipped: bool,
    /// Instancia que tapa al sujeto, si alguna lo tapa.
    pub occluded_by: Option<String>,
    /// Profundidad del punto tapado más cercano, en centímetros.
    pub depth_cm: Option<u32>,
    /// Si el sujeto se ve entero y sin recorte.
    pub passed: bool,
}

/// Legibilidad de las lentes en la vista previa (SAI-016 AC2): cuánto se
/// distingue la imagen de las balizas de su entorno. Es un juicio artístico
/// sobre píxeles ya medidos; no entra en la regla de oclusión.
#[derive(Clone, Debug, Serialize)]
pub struct Legibilidad {
    /// Píxeles cuya superficie más cercana es una esfera (baliza).
    pub lente_px: u32,
    /// Color medio de las lentes, RGB 0..255.
    pub lente_rgb: [f32; 3],
    /// Color medio del resto de la imagen, RGB 0..255.
    pub entorno_rgb: [f32; 3],
    /// Distancia entre ambos colores medios: al crecer la niebla, baja.
    pub contraste: f32,
    /// Si la toma quedó marcada para revisión de legibilidad.
    pub marcada: bool,
}

/// Dibuja la vista previa y mide el sujeto, sin efectos de apariencia.
///
/// Un solo recorrido sirve para las dos cosas: la imagen y la medida salen
/// del mismo impacto, como en el plano Puerto.
// Envoltura sin efectos conservada para llamantes y pruebas existentes.
#[allow(dead_code)]
pub fn dibujar(
    resueltas: &[Resuelta],
    camara: &Camara,
    road: &Road,
    subject: &str,
) -> (Vec<u8>, Measurement) {
    let (imagen, medida, _) = dibujar_con(
        resueltas,
        camara,
        road,
        subject,
        &Apariencia::sin_efectos(),
        false,
    );
    (imagen, medida)
}

/// Dibuja la vista previa con una apariencia y mide el sujeto.
///
/// La geometría se recorre una sola vez y la apariencia solo recolorea el
/// resultado (render::graduar, agua simplificada y ámbar de las esferas),
/// así que cobertura, diagnóstico y trayectoria son idénticos en neutro y en
/// noche azul sobre el mismo fotograma. La marca de legibilidad pinta un
/// marco tras medir el contraste y no toca la medida geométrica.
pub fn dibujar_con(
    resueltas: &[Resuelta],
    camara: &Camara,
    road: &Road,
    subject: &str,
    ap: &Apariencia,
    marca_legibilidad: bool,
) -> (Vec<u8>, Measurement, Legibilidad) {
    let sujeto = resueltas.iter().position(|r| r.id == subject);
    let halos: Vec<(f32, f32, f32)> = resueltas
        .iter()
        .filter(|r| r.form == Form::Sphere)
        .filter_map(|r| {
            let (x, y) = camara.proyectar(r.world)?;
            let radio = r.radius?;
            let z = (r.world - camara.eye).dot(camara.forward);
            Some((x, y, (radio / z) / camara.k * 0.5 * H as f32))
        })
        .collect();
    let mut imagen = Vec::with_capacity(W * H * 3);
    let mut mascara_lente: Vec<bool> = Vec::with_capacity(W * H);
    let mut isolated = 0u32;
    let mut visible = 0u32;
    let mut clipped = false;
    let mut tapados: BTreeMap<&str, (u32, f32)> = BTreeMap::new();
    let ids: Vec<String> = resueltas.iter().map(|r| r.id.clone()).collect();
    for y in 0..H {
        for x in 0..W {
            let d = camara.rayo(x, y);
            let mut primero: Option<(f32, usize)> = None;
            let mut otro: Option<(f32, usize)> = None;
            let mut sujeto_t: Option<f32> = None;
            for (i, r) in resueltas.iter().enumerate() {
                let Some((t, _)) = impacto(r, camara.eye, d) else {
                    continue;
                };
                if sujeto == Some(i) {
                    sujeto_t = Some(t);
                } else {
                    otro = mejor(otro, t, i, &ids);
                }
                primero = mejor(primero, t, i, &ids);
            }
            if sujeto_t.is_some() {
                isolated += 1;
                if x == 0 || y == 0 || x == W - 1 || y == H - 1 {
                    clipped = true;
                }
                if primero.map(|(_, i)| i) == sujeto {
                    visible += 1;
                } else if let Some((t, i)) = otro {
                    let entrada = tapados
                        .entry(resueltas[i].id.as_str())
                        .or_insert((0, f32::INFINITY));
                    entrada.0 += 1;
                    entrada.1 = entrada.1.min(t);
                }
            }
            mascara_lente.push(
                primero
                    .map(|(_, i)| resueltas[i].form == Form::Sphere)
                    .unwrap_or(false),
            );
            let suelo = suelo(camara.eye, d, road);
            let (mut c, profundidad, punto_agua) = match (primero, suelo) {
                (Some((t, i)), Some((ts, _, _, _))) if t <= ts + EMPATE => (
                    sombrear(&resueltas[i], d, normal(&resueltas[i], camara.eye, d), ap),
                    t,
                    None,
                ),
                (Some((t, i)), None) => (
                    sombrear(&resueltas[i], d, normal(&resueltas[i], camara.eye, d), ap),
                    t,
                    None,
                ),
                (_, Some((ts, color, es_agua, punto))) => {
                    (color, ts, if es_agua { punto } else { None })
                }
                (None, None) => (fondo(), 120.0, None),
            };
            if let Some(p) = punto_agua.filter(|_| ap.agua_simple) {
                c = agua_simplificada(p, ap);
            }
            for (hx, hy, hr) in &halos {
                let dist = ((x as f32 + 0.5 - hx).powi(2) + (y as f32 + 0.5 - hy).powi(2)).sqrt();
                let alcance = (hr * 2.0).max(3.0);
                if dist < alcance {
                    let brillo = (1.0 - dist / alcance).powi(2);
                    c += ap.ambar_vec() * brillo * 0.5;
                }
            }
            let c = graduar(c, profundidad, ap);
            imagen.extend_from_slice(
                &c.clamp(Vec3::ZERO, Vec3::splat(255.))
                    .to_array()
                    .map(|s| s.round() as u8),
            );
        }
    }
    let diagnostic = if isolated == 0 {
        Diagnostic::NoSubject
    } else if visible == 0 {
        Diagnostic::Covered
    } else if clipped {
        Diagnostic::Clipped
    } else if visible < isolated {
        Diagnostic::Partial
    } else {
        Diagnostic::Clear
    };
    let mut dominante: Option<(&str, u32, f32)> = None;
    for (id, (px, depth)) in &tapados {
        let mejor_px = match dominante {
            None => true,
            Some((_, mejor_px, mejor_depth)) => {
                *px > mejor_px || (*px == mejor_px && *depth < mejor_depth)
            }
        };
        if mejor_px {
            dominante = Some((id, *px, *depth));
        }
    }
    let (occluded_by, depth_cm) = match dominante {
        Some((id, _, depth)) => (Some(id.to_string()), Some((100.0 * depth).round() as u32)),
        None => (None, None),
    };
    let passed = isolated > 0 && visible == isolated && !clipped;
    let medida = Measurement {
        subject: subject.to_string(),
        diagnostic,
        isolated_px: isolated,
        visible_px: visible,
        occluded_px: isolated - visible,
        clipped,
        occluded_by,
        depth_cm,
        passed,
    };
    let legibilidad = medir_legibilidad(&imagen, &mascara_lente, marca_legibilidad);
    if marca_legibilidad {
        pintar_marco_legibilidad(&mut imagen);
    }
    (imagen, medida, legibilidad)
}

/// Contraste entre las lentes y su entorno sobre la imagen ya graduada.
fn medir_legibilidad(imagen: &[u8], mascara_lente: &[bool], marcada: bool) -> Legibilidad {
    let (mut lente_n, mut lente_suma) = (0u32, [0f32; 3]);
    let (mut entorno_n, mut entorno_suma) = (0u32, [0f32; 3]);
    for (k, es_lente) in mascara_lente.iter().enumerate() {
        let i = k * 3;
        if i + 2 >= imagen.len() {
            continue;
        }
        let px = [imagen[i] as f32, imagen[i + 1] as f32, imagen[i + 2] as f32];
        if *es_lente {
            lente_n += 1;
            for c in 0..3 {
                lente_suma[c] += px[c];
            }
        } else {
            entorno_n += 1;
            for c in 0..3 {
                entorno_suma[c] += px[c];
            }
        }
    }
    let media = |suma: [f32; 3], n: u32| {
        if n > 0 {
            [suma[0] / n as f32, suma[1] / n as f32, suma[2] / n as f32]
        } else {
            [0.0; 3]
        }
    };
    let lente_rgb = media(lente_suma, lente_n);
    let entorno_rgb = media(entorno_suma, entorno_n);
    let contraste = if lente_n > 0 && entorno_n > 0 {
        (0..3)
            .map(|c| (lente_rgb[c] - entorno_rgb[c]).powi(2))
            .sum::<f32>()
            .sqrt()
    } else {
        0.0
    };
    Legibilidad {
        lente_px: lente_n,
        lente_rgb,
        entorno_rgb,
        contraste,
        marcada,
    }
}

/// Marco magenta de dos píxeles: marca visible de la toma, puesta después de
/// medir; no participa en cobertura ni en oclusión.
fn pintar_marco_legibilidad(imagen: &mut [u8]) {
    for y in 0..H {
        for x in 0..W {
            if x < 2 || y < 2 || x >= W - 2 || y >= H - 2 {
                let i = (y * W + x) * 3;
                if i + 2 < imagen.len() {
                    imagen[i] = 255;
                    imagen[i + 1] = 0;
                    imagen[i + 2] = 255;
                }
            }
        }
    }
}

/// Impacto con el suelo: la calzada unida a nivel 0 y el agua por debajo.
/// Devuelve profundidad, color, si es agua y el punto de impacto.
fn suelo(o: Vec3, d: Vec3, road: &Road) -> Option<(f32, Vec3, bool, Option<Vec3>)> {
    if d.y >= -1.0e-6 {
        return None;
    }
    let mut mejor: Option<(f32, Vec3, bool, Option<Vec3>)> = None;
    let t_agua = (o.y - AGUA_Y) / -d.y;
    if t_agua > 0.0 {
        mejor = Some((t_agua, vec3(11., 26., 46.), true, Some(o + d * t_agua)));
    }
    let t_calzada = o.y / -d.y;
    if t_calzada > 0.0 {
        let p = o + d * t_calzada;
        let [x0, x1] = road.x_limits;
        let [z0, z1] = road.z_limits;
        if (x0..=x1).contains(&p.x) && (z0..=z1).contains(&p.z) {
            mejor = Some((t_calzada, vec3(78., 84., 92.), false, Some(p)));
        }
    }
    mejor
}

/// Normal de la cara que recibe el impacto.
fn normal(r: &Resuelta, o: Vec3, d: Vec3) -> Vec3 {
    impacto(r, o, d).map(|(_, n)| n).unwrap_or(Vec3::Y)
}

/// Color de una pieza impactada, con la luz de la escena.
fn sombrear(r: &Resuelta, d: Vec3, normal: Vec3, ap: &Apariencia) -> Vec3 {
    let luz = vec3(0.25, 0.9, 0.35).normalize();
    let base = match r.form {
        Form::Box => vec3(96., 104., 112.),
        Form::Sphere => ap.ambar_vec(),
    };
    let difuso = 0.30 + 0.70 * normal.dot(luz).max(0.0);
    let mut color = base * difuso;
    if r.form == Form::Sphere {
        let mitad = (luz - d).normalize();
        color += Vec3::splat(120.) * normal.dot(mitad).max(0.0).powi(24);
    }
    color
}

/// Color de fondo del cielo, cuando el rayo no toca nada.
fn fondo() -> Vec3 {
    vec3(6., 10., 20.)
}

/// Recuento de la escena.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Counts {
    /// Instancias declaradas en la escena.
    pub instances: usize,
    /// Instancias con forma de caja.
    pub boxes: usize,
    /// Instancias con forma de esfera.
    pub spheres: usize,
    /// Formas distintas de la escena.
    pub shapes: usize,
    /// Uniones padre e hijo.
    pub unions: usize,
}

/// Agrupa las instancias por forma: el conteo distingue instancias aunque
/// compartan forma.
pub fn formas(resueltas: &[Resuelta]) -> Vec<ShapeReport> {
    let mut shapes: Vec<ShapeReport> = Vec::new();
    for r in resueltas {
        match shapes
            .iter_mut()
            .find(|s| s.form == r.form && s.size == r.size && s.radius == r.radius)
        {
            Some(s) => {
                s.instances += 1;
                s.ids.push(r.id.clone());
            }
            None => shapes.push(ShapeReport {
                form: r.form,
                size: r.size,
                radius: r.radius,
                instances: 1,
                ids: vec![r.id.clone()],
            }),
        }
    }
    shapes
}

/// Recuento de las instancias que comparten forma.
#[derive(Clone, Debug, Serialize)]
pub struct ShapeReport {
    /// Forma compartida.
    pub form: Form,
    /// Lados de la caja, si la forma es una caja.
    pub size: Option<[f32; 3]>,
    /// Radio de la esfera, si la forma es una esfera.
    pub radius: Option<f32>,
    /// Instancias que comparten esa forma.
    pub instances: usize,
    /// Identificadores de esas instancias.
    pub ids: Vec<String>,
}

/// Informe de una instancia resuelta.
#[derive(Clone, Debug, Serialize)]
pub struct InstanceReport {
    /// Identificador de la instancia.
    pub id: String,
    /// Forma de la pieza.
    pub form: Form,
    /// Lados de la caja en metros.
    pub size: Option<[f32; 3]>,
    /// Radio de la esfera en metros.
    pub radius: Option<f32>,
    /// Posición local de la instancia.
    pub local: [f32; 3],
    /// Posición de la instancia en el mundo.
    pub world: [f32; 3],
    /// Padre de la unión, si lo tiene.
    pub parent: Option<String>,
    /// Caja envolvente de la pieza en el mundo.
    pub bounds: Bounds,
}

/// Informe de la calzada unida.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct RoadReport {
    /// Extremos de la calzada en metros sobre X.
    pub x_limits: [f32; 2],
    /// Extremos de la calzada en metros sobre Z.
    pub z_limits: [f32; 2],
    /// Longitud de la calzada unida, en metros.
    pub span_m: f32,
}

/// Informe de la cámara de la vista previa.
#[derive(Clone, Debug, Serialize)]
pub struct CameraReport {
    /// Posición de la cámara en u = 0.
    pub eye: [f32; 3],
    /// Extremo final del ojo, si el modo viaja.
    pub eye_end: Option<[f32; 3]>,
    /// Punto que mira la cámara cuando el objetivo es por punto.
    pub target: [f32; 3],
    /// Actor objetivo, si el objetivo es por actor.
    pub target_actor: Option<String>,
    /// Movimiento declarado: fija, travelling o seguimiento.
    pub modo: String,
    /// Campo de visión vertical en grados.
    pub fov_deg: f32,
    /// Vertical declarada de la cámara, si la hay.
    pub up_declarada: Option<[f32; 3]>,
    /// Vertical resuelta de la base en u = 0.
    pub up_resuelta: [f32; 3],
    /// Vertical usada: declarada o la reserva aplicada (SAI-013).
    pub vertical_reserva: String,
}

/// Desplazamiento aplicado a una pieza.
#[derive(Clone, Debug, Serialize)]
pub struct MoveReport {
    /// Identificador de la pieza desplazada.
    pub id: String,
    /// Desplazamiento en metros, sobre [x, y, z].
    pub delta: [f32; 3],
}

/// Apariencia aplicada a la vista previa (SAI-016).
#[derive(Clone, Debug, Serialize)]
pub struct AppearanceReport {
    /// Vista elegida: `neutra` o `noche-azul`.
    pub vista: String,
    /// Semilla del efecto.
    pub semilla: u64,
    /// Instante del efecto, en segundos.
    pub instante: f32,
    /// Densidad de niebla aplicada, 0..=1.
    pub niebla: f32,
    /// Color ámbar aplicado, RGB 0..=255.
    pub ambar: [f32; 3],
    /// Si el agua se dibujó simplificada.
    pub agua_simple: bool,
    /// Si la toma quedó marcada para revisión de legibilidad.
    pub legibilidad_marcada: bool,
}

/// Informe de la vista previa de una escena editable.
#[derive(Clone, Debug, Serialize)]
pub struct Report {
    /// Identificador del esquema del informe.
    pub schema: &'static str,
    /// Identificador de la escena.
    pub name: String,
    /// Versión del esquema de la escena.
    pub version: u8,
    /// Calzada unida de la escena.
    pub road: RoadReport,
    /// Cámara de la vista previa.
    pub camera: CameraReport,
    /// Recuento de la escena.
    pub counts: Counts,
    /// Formas de la escena con sus instancias.
    pub shapes: Vec<ShapeReport>,
    /// Instancias resueltas.
    pub instances: Vec<InstanceReport>,
    /// Medida del sujeto en la vista previa.
    pub measurement: Measurement,
    /// Desplazamiento aplicado, si lo hubo.
    pub move_applied: Option<MoveReport>,
    /// Fotograma del reloj del mundo muestreado (SAI-012); `None` es la
    /// pose estática v1, y sin trayectorias ambas coinciden.
    pub fotograma: Option<u32>,
    /// Ruta de la vista previa escrita.
    pub preview: Option<String>,
    /// Apariencia aplicada a esta vista previa.
    pub appearance: AppearanceReport,
    /// Legibilidad de las lentes en esta vista previa.
    pub legibility: Legibilidad,
    /// Rehearsal generado cuando se pidió `--ensayo` (SAI-014); ausente en la
    /// vista previa de siempre. En ese modo `measurement` sigue siendo la
    /// medida geométrica de la vista previa, pero su `passed` integra el
    /// veredicto de continuidad del ensayo: es la única señal de salida que
    /// consume `main`, que no se toca en esta ola; el detalle va en
    /// `ensayo.cortes` y `ensayo.avisos`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ensayo: Option<rehearsal::RehearsalReport>,
}

/// Argumentos del comando `modulos`.
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    /// Ruta de la escena editable.
    pub scene: String,
    /// Ruta de la vista previa que se escribe.
    pub preview: Option<String>,
    /// Identificador de la pieza que se desplaza.
    pub move_id: Option<String>,
    /// Desplazamiento en metros, sobre [x, y, z].
    pub move_delta: [f32; 3],
    /// Apariencia de la vista previa; por defecto, sin efectos.
    pub appearance: Apariencia,
    /// Marcar la toma para revisión de legibilidad.
    pub legibilidad: bool,
    /// Fotograma del reloj del mundo a muestrear (SAI-012); sin él se
    /// usa la pose estática v1.
    pub fotograma: Option<u32>,
    /// Destino del MP4 del ensayo completo (SAI-014); con él la escena es
    /// un documento de ensayo y no se combina con `--preview`, `--move` ni
    /// `--fotograma`.
    pub ensayo: Option<String>,
}

/// Lee los argumentos del comando `modulos`.
///
/// `ESCENA [--preview RUTA] [--move ID=DX,DY,DZ] [--vista neutra|noche-azul]
/// [--niebla 0..1] [--ambar R,G,B] [--semilla N] [--instante S]
/// [--agua-simple] [--legibilidad] [--fotograma N] [--ensayo DESTINO.mp4]`. Sin opciones de apariencia la vista es
/// la neutra sin efectos de siempre. La vista de noche prepone niebla 0.35 y
/// agua simplificada salvo que se pidan otras explícitamente. `--fotograma`
/// (SAI-012) muestrea las trayectorias en ese fotograma del reloj del mundo
/// y no se combina con `--move`, que desplaza la pose estática. `--ensayo`
/// (SAI-014) lee un documento de ensayo en lugar de una escena, codifica el
/// MP4 completo con su manifiesto y no se combina con `--preview`, `--move`
/// ni `--fotograma`.
pub fn parse(args: &[String]) -> Result<Options, MontajeError> {
    let mut scene: Option<String> = None;
    let mut preview: Option<String> = None;
    let mut move_id: Option<String> = None;
    let mut move_delta = [0.0; 3];
    let mut appearance = Apariencia::sin_efectos();
    let mut niebla_explicita = false;
    let mut agua_explicita = false;
    let mut legibilidad = false;
    let mut fotograma: Option<u32> = None;
    let mut ensayo: Option<String> = None;
    let mut rest = args.iter();
    // Valor de una opción `--nombre VALOR` o `--nombre=VALOR`.
    macro_rules! valor_de {
        ($nombre:literal, $inline:expr) => {
            match $inline {
                Some(v) => v.to_string(),
                None => rest
                    .next()
                    .ok_or_else(|| {
                        MontajeError::sin_ruta(
                            INVALID_ARGUMENT,
                            concat!("Falta el valor de ", $nombre),
                        )
                    })?
                    .clone(),
            }
        };
    }
    while let Some(arg) = rest.next() {
        if arg == "--preview" || arg.starts_with("--preview=") {
            let inline = arg.strip_prefix("--preview=");
            preview = Some(valor_de!("--preview", inline));
        } else if arg == "--move" || arg.starts_with("--move=") {
            let inline = arg.strip_prefix("--move=");
            let valor = valor_de!("--move", inline);
            let (id, delta) = parse_desplazamiento(&valor)?;
            move_id = Some(id);
            move_delta = delta;
        } else if arg == "--vista" || arg.starts_with("--vista=") {
            let inline = arg.strip_prefix("--vista=");
            let valor = valor_de!("--vista", inline);
            appearance.vista = match valor.as_str() {
                "neutra" => Vista::Neutra,
                "noche-azul" | "noche_azul" | "noche" => Vista::NocheAzul,
                otra => {
                    return Err(MontajeError::sin_ruta(
                        INVALID_ARGUMENT,
                        format!("La vista {otra} no existe: usa neutra o noche-azul"),
                    ));
                }
            };
        } else if arg == "--niebla" || arg.starts_with("--niebla=") {
            let inline = arg.strip_prefix("--niebla=");
            let valor = valor_de!("--niebla", inline);
            appearance.niebla = valor.trim().parse::<f32>().map_err(|_| {
                MontajeError::sin_ruta(
                    INVALID_ARGUMENT,
                    format!("La densidad de niebla {valor} no es un número entre 0 y 1"),
                )
            })?;
            niebla_explicita = true;
        } else if arg == "--ambar" || arg.starts_with("--ambar=") {
            let inline = arg.strip_prefix("--ambar=");
            let valor = valor_de!("--ambar", inline);
            appearance.ambar = parse_ambar(&valor)?;
        } else if arg == "--semilla" || arg.starts_with("--semilla=") {
            let inline = arg.strip_prefix("--semilla=");
            let valor = valor_de!("--semilla", inline);
            appearance.semilla = valor.trim().parse::<u64>().map_err(|_| {
                MontajeError::sin_ruta(
                    INVALID_ARGUMENT,
                    format!("La semilla {valor} no es un entero mayor o igual que 0"),
                )
            })?;
        } else if arg == "--instante" || arg.starts_with("--instante=") {
            let inline = arg.strip_prefix("--instante=");
            let valor = valor_de!("--instante", inline);
            appearance.instante = valor.trim().parse::<f32>().map_err(|_| {
                MontajeError::sin_ruta(
                    INVALID_ARGUMENT,
                    format!("El instante {valor} no es un número de segundos válido"),
                )
            })?;
        } else if arg == "--agua-simple" {
            appearance.agua_simple = true;
            agua_explicita = true;
        } else if arg == "--legibilidad" {
            legibilidad = true;
        } else if arg == "--fotograma" || arg.starts_with("--fotograma=") {
            let inline = arg.strip_prefix("--fotograma=");
            let valor = valor_de!("--fotograma", inline);
            fotograma = Some(valor.trim().parse::<u32>().map_err(|_| {
                MontajeError::sin_ruta(
                    INVALID_ARGUMENT,
                    format!("El fotograma {valor} no es un entero mayor o igual que 0"),
                )
            })?);
        } else if arg == "--ensayo" || arg.starts_with("--ensayo=") {
            let inline = arg.strip_prefix("--ensayo=");
            ensayo = Some(valor_de!("--ensayo", inline));
        } else if scene.is_none() {
            scene = Some(arg.clone());
        } else {
            return Err(MontajeError::sin_ruta(
                INVALID_ARGUMENT,
                "Argumentos sobrantes. Prueba saiakera help",
            ));
        }
    }
    if appearance.vista == Vista::NocheAzul {
        if !niebla_explicita {
            appearance.niebla = 0.35;
        }
        if !agua_explicita {
            appearance.agua_simple = true;
        }
    }
    appearance
        .validar()
        .map_err(|causa| MontajeError::sin_ruta(INVALID_ARGUMENT, causa))?;
    if fotograma.is_some() && move_id.is_some() {
        return Err(MontajeError::sin_ruta(
            INVALID_ARGUMENT,
            "--fotograma y --move no se combinan: el fotograma ya fija la pose",
        ));
    }
    if ensayo.is_some() && (preview.is_some() || move_id.is_some() || fotograma.is_some()) {
        return Err(MontajeError::sin_ruta(
            INVALID_ARGUMENT,
            "--ensayo no se combina con --preview, --move ni --fotograma: \
             el ensayo ya fija destino, poses y recorrido completo",
        ));
    }
    let scene = scene.ok_or_else(|| MontajeError::sin_ruta(INVALID_ARGUMENT, "Falta la escena"))?;
    Ok(Options {
        scene,
        preview,
        move_id,
        move_delta,
        appearance,
        legibilidad,
        fotograma,
        ensayo,
    })
}

/// Lee el color ámbar como `R,G,B`, cada canal en 0..=255.
fn parse_ambar(texto: &str) -> Result<[f32; 3], MontajeError> {
    let partes: Vec<&str> = texto.split(',').collect();
    if partes.len() != 3 {
        return Err(MontajeError::sin_ruta(
            INVALID_ARGUMENT,
            "El color ámbar se escribe R,G,B, cada canal entre 0 y 255",
        ));
    }
    let mut ambar = [0.0; 3];
    for (k, parte) in partes.iter().enumerate() {
        let valor = parte.trim().parse::<f32>().map_err(|_| {
            MontajeError::sin_ruta(
                INVALID_ARGUMENT,
                format!("El canal ámbar {parte} no es un número entre 0 y 255"),
            )
        })?;
        if !valor.is_finite() || !(0.0..=255.0).contains(&valor) {
            return Err(MontajeError::sin_ruta(
                INVALID_ARGUMENT,
                format!("El canal ámbar {parte} sale del dominio RGB 0..=255"),
            ));
        }
        ambar[k] = valor;
    }
    Ok(ambar)
}

/// Lee un desplazamiento escrito como `ID=DX,DY,DZ`, en metros.
fn parse_desplazamiento(texto: &str) -> Result<(String, [f32; 3]), MontajeError> {
    let (id, medidas) = texto.split_once('=').ok_or_else(|| {
        MontajeError::sin_ruta(
            INVALID_ARGUMENT,
            "El desplazamiento se escribe ID=DX,DY,DZ, en metros",
        )
    })?;
    if !valid_id(id) {
        return Err(MontajeError::sin_ruta(
            INVALID_ARGUMENT,
            "El desplazamiento no nombra una instancia",
        ));
    }
    let partes: Vec<&str> = medidas.split(',').collect();
    if partes.len() != 3 {
        return Err(MontajeError::sin_ruta(
            INVALID_ARGUMENT,
            "El desplazamiento lleva tres medidas: DX,DY,DZ",
        ));
    }
    let mut delta = [0.0; 3];
    for (k, parte) in partes.iter().enumerate() {
        let valor = parte.trim().parse::<f32>().map_err(|_| {
            MontajeError::sin_ruta(
                INVALID_ARGUMENT,
                format!("El desplazamiento {parte} no es un número en metros"),
            )
        })?;
        if !valor.is_finite() {
            return Err(MontajeError::sin_ruta(
                INVALID_ARGUMENT,
                "El desplazamiento no es un número finito",
            ));
        }
        delta[k] = valor;
    }
    Ok((id.to_string(), delta))
}

/// Lee la escena, la resuelve, escribe la vista previa y devuelve el informe.
///
/// Con `--ensayo` (SAI-014) la ruta es un documento de ensayo: se codifica
/// el MP4 completo con su manifiesto y el resto del informe describe la
/// escena embebida en su pose estática, como siempre.
pub fn run(opts: &Options) -> Result<Report, MontajeError> {
    let (mut escena, ensayo_report) = match &opts.ensayo {
        Some(destino) => {
            let raw = fs::read(&opts.scene).map_err(|e| {
                MontajeError::sin_ruta(
                    INVALID_SCENE,
                    format!("No se puede leer {}: {e}", opts.scene),
                )
            })?;
            let doc: rehearsal::Rehearsal = serde_json::from_slice(&raw).map_err(|e| {
                MontajeError::sin_ruta(
                    INVALID_SCENE,
                    format!("El documento de ensayo no cumple el contrato: {e}"),
                )
            })?;
            let informe = rehearsal::generate(&doc, destino, &opts.appearance)?;
            (doc.scene, Some(informe))
        }
        None => {
            let raw = fs::read(&opts.scene).map_err(|e| {
                MontajeError::sin_ruta(
                    INVALID_SCENE,
                    format!("No se puede leer {}: {e}", opts.scene),
                )
            })?;
            let escena: Ensamblaje = serde_json::from_slice(&raw).map_err(|e| {
                MontajeError::sin_ruta(
                    INVALID_SCENE,
                    format!("La escena no cumple el contrato: {e}"),
                )
            })?;
            (escena, None)
        }
    };
    escena.validate()?;
    let move_applied = match &opts.move_id {
        None => None,
        Some(id) => {
            let indice = escena
                .instances
                .iter()
                .position(|inst| &inst.id == id)
                .ok_or_else(|| {
                    MontajeError::con_ruta(
                        UNKNOWN_INSTANCE,
                        format!("La escena no declara {id}"),
                        "instances",
                    )
                })?;
            for (k, d) in opts.move_delta.iter().enumerate() {
                escena.instances[indice].position[k] += d;
            }
            Some(MoveReport {
                id: id.clone(),
                delta: opts.move_delta,
            })
        }
    };
    // Con --fotograma la pose sale del reloj del mundo (SAI-012); sin él,
    // la pose estática v1 de siempre.
    let resueltas = match opts.fotograma {
        Some(fotograma) => resolver_en(&escena, fotograma),
        None => resolver(&escena),
    };
    // La vista previa se muestrea en u = 0, como siempre: para una cámara
    // fija es su única posición y viajando es el extremo inicial declarado.
    let camara = camara_en(&escena.camera, &resueltas, 0.0)?;
    let (imagen, mut measurement, legibility) = dibujar_con(
        &resueltas,
        &camara,
        &escena.road,
        &escena.subject,
        &opts.appearance,
        opts.legibilidad,
    );
    // En modo ensayo, `passed` integra el veredicto de continuidad: es la
    // única señal de salida que consume `main` (solo lectura en esta ola).
    // El detalle reproducible va en `ensayo.cortes` y `ensayo.avisos`.
    if let Some(informe) = &ensayo_report {
        measurement.passed = measurement.passed && informe.passed;
    }
    let preview = match &opts.preview {
        None => None,
        Some(path) => {
            let mut buffer = Vec::new();
            Encoder::new(&mut buffer, 88)
                .encode(&imagen, W as u16, H as u16, ColorType::Rgb)
                .map_err(|e: EncodingError| {
                    MontajeError::sin_ruta(
                        INVALID_SCENE,
                        format!("No se puede codificar la vista previa: {e}"),
                    )
                })?;
            // Sin parciales ni sobrescritura (SAI-040): la vista
            // previa se publica vía `crate::publish` —antes un
            // `fs::write` directo truncaba un destino existente—.
            crate::publish::publish_bytes(std::path::Path::new(path), &buffer).map_err(|e| {
                if e.kind() == std::io::ErrorKind::AlreadyExists {
                    MontajeError::sin_ruta(
                        montaje::DESTINATION_EXISTS,
                        format!("El destino ya existe y no se toca: {path}"),
                    )
                } else {
                    MontajeError::sin_ruta(
                        INVALID_SCENE,
                        format!("No se puede escribir {path}: {e}"),
                    )
                }
            })?;
            Some(path.clone())
        }
    };
    let shapes = formas(&resueltas);
    let counts = Counts {
        instances: resueltas.len(),
        boxes: resueltas.iter().filter(|r| r.form == Form::Box).count(),
        spheres: resueltas.iter().filter(|r| r.form == Form::Sphere).count(),
        shapes: shapes.len(),
        unions: resueltas.iter().filter(|r| r.parent.is_some()).count(),
    };
    let instances: Vec<InstanceReport> = resueltas
        .iter()
        .map(|r| InstanceReport {
            id: r.id.clone(),
            form: r.form,
            size: r.size,
            radius: r.radius,
            local: r.local.to_array(),
            world: r.world.to_array(),
            parent: r.parent.clone(),
            bounds: r.bounds(),
        })
        .collect();
    Ok(Report {
        schema: SCHEMA,
        name: escena.name.clone(),
        version: escena.version,
        road: RoadReport {
            x_limits: escena.road.x_limits,
            z_limits: escena.road.z_limits,
            span_m: escena.road.x_limits[1] - escena.road.x_limits[0],
        },
        camera: CameraReport {
            eye: escena.camera.eye,
            eye_end: escena.camera.eye_end,
            target: escena.camera.target,
            target_actor: escena.camera.target_actor.clone(),
            modo: escena.camera.modo.nombre().to_string(),
            fov_deg: escena.camera.fov_deg,
            up_declarada: escena.camera.up,
            up_resuelta: camara.up.to_array(),
            vertical_reserva: camara.vertical.nombre().to_string(),
        },
        counts,
        shapes,
        instances,
        measurement,
        move_applied,
        fotograma: opts.fotograma,
        preview,
        appearance: AppearanceReport {
            vista: opts.appearance.vista.nombre().to_string(),
            semilla: opts.appearance.semilla,
            instante: opts.appearance.instante,
            niebla: opts.appearance.niebla,
            ambar: opts.appearance.ambar,
            agua_simple: opts.appearance.agua_simple,
            legibilidad_marcada: opts.legibilidad,
        },
        legibility,
        ensayo: ensayo_report,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// La escena editable de ejemplo: tres módulos y sus tres lentes.
    fn escena() -> Ensamblaje {
        serde_json::from_str(include_str!("../examples/modulos.json")).unwrap()
    }

    /// Instancia resuelta por su identificador.
    fn resuelta<'a>(resueltas: &'a [Resuelta], id: &str) -> &'a Resuelta {
        resueltas
            .iter()
            .find(|r| r.id == id)
            .expect("la instancia está resuelta")
    }

    /// SAI-011 AC1: la vista previa sitúa los tres módulos y sus lentes según
    /// el guion, y la calzada unida va de -9 a 9 metros.
    #[test]
    fn la_escena_coloca_los_tres_modulos_y_sus_lentes() {
        let e = escena();
        e.validate().unwrap();
        assert_eq!(e.road.x_limits, [-9.0, 9.0]);
        assert_eq!(e.road.z_limits, [-1.5, 1.5]);
        let resueltas = resolver(&e);
        // Los tres tramos miden 6 x 0,6 x 3 metros y están unidos.
        for (id, x) in [("M1", -6.0), ("M2", 0.0), ("M3", 6.0)] {
            let m = resuelta(&resueltas, id);
            assert_eq!(m.form, Form::Box);
            assert_eq!(m.size, Some([6.0, 0.6, 3.0]));
            assert!((m.world.x - x).abs() < 1e-6);
            assert!((m.world.y + 0.3).abs() < 1e-6);
            assert!(m.world.z.abs() < 1e-6);
            assert!((m.bounds().min[0] - (x - 3.0)).abs() < 1e-6);
            assert!((m.bounds().max[0] - (x + 3.0)).abs() < 1e-6);
        }
        // La calzada unida empieza y acaba en los bordes de los tramos.
        assert!((resuelta(&resueltas, "M1").bounds().min[0] + 9.0).abs() < 1e-6);
        assert!((resuelta(&resueltas, "M3").bounds().max[0] - 9.0).abs() < 1e-6);
        // Cada lente vive sobre su plataforma, en y = 1 y z = 1,25.
        for (lente, modulo, x) in [("L1", "M1", -6.0), ("L2", "M2", 0.0), ("L3", "M3", 6.0)] {
            let l = resuelta(&resueltas, lente);
            assert_eq!(l.form, Form::Sphere);
            assert_eq!(l.radius, Some(0.11));
            assert_eq!(l.parent.as_deref(), Some(modulo));
            assert!((l.world.x - x).abs() < 1e-6);
            assert!((l.world.y - 1.0).abs() < 1e-5);
            assert!((l.world.z - 1.25).abs() < 1e-6);
        }
    }

    /// SAI-011 AC2: mover M1 mueve L1 lo mismo, L2 y L3 no se mueven y
    /// ningún identificador cambia.
    #[test]
    fn mover_una_plataforma_mueve_su_lente_y_solo_esa() {
        let e = escena();
        let antes = resolver(&e);
        let mut movida = e.clone();
        let indice = movida
            .instances
            .iter()
            .position(|i| i.id == "M1")
            .expect("M1 existe");
        movida.instances[indice].position[2] -= 2.0;
        let despues = resolver(&movida);
        // L1 sigue a su plataforma con el mismo desplazamiento.
        let delta = despues
            .iter()
            .zip(antes.iter())
            .map(|(d, a)| d.world - a.world)
            .collect::<Vec<_>>();
        assert!((delta[0].z + 2.0).abs() < 1e-6);
        assert!((delta[3].z + 2.0).abs() < 1e-6);
        assert!(delta[3].x.abs() < 1e-6 && delta[3].y.abs() < 1e-6);
        // L2 y L3 no se mueven.
        assert!(delta[4].length() < 1e-6);
        assert!(delta[5].length() < 1e-6);
        // Los identificadores no cambian.
        let antes_ids: Vec<&str> = antes.iter().map(|r| r.id.as_str()).collect();
        let despues_ids: Vec<&str> = despues.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(antes_ids, despues_ids);
    }

    /// SAI-011 AC2: el conteo distingue instancias aunque compartan forma.
    #[test]
    fn el_conteo_distingue_instancias_que_comparten_forma() {
        let e = escena();
        let resueltas = resolver(&e);
        let grupos = formas(&resueltas);
        // Dos formas, seis instancias.
        assert_eq!(grupos.len(), 2);
        assert_eq!(resueltas.len(), 6);
        let caja = grupos
            .iter()
            .find(|s| s.form == Form::Box)
            .expect("los tres tramos comparten forma");
        assert_eq!(caja.size, Some([6.0, 0.6, 3.0]));
        assert_eq!(caja.instances, 3);
        assert_eq!(caja.ids, vec!["M1", "M2", "M3"]);
        let lentes = grupos
            .iter()
            .find(|s| s.form == Form::Sphere)
            .expect("las tres lentes comparten forma");
        assert_eq!(lentes.radius, Some(0.11));
        assert_eq!(lentes.instances, 3);
    }

    /// SAI-011 AC3: un ciclo, dos identificadores iguales, una dimensión
    /// inválida y un padre inexistente se rechazan con la ruta del dato.
    #[test]
    fn los_datos_invalidos_se_rechazan_con_su_ruta() {
        let e = escena();
        e.validate().unwrap();

        // Un ciclo de uniones: M1 se declara hijo de L1, que ya lo tiene.
        let mut ciclo = e.clone();
        let i = ciclo
            .instances
            .iter()
            .position(|i| i.id == "M1")
            .expect("M1 existe");
        ciclo.instances[i].parent = Some("L1".into());
        let err = ciclo.validate().unwrap_err();
        assert_eq!(err.code, PARENT_CYCLE);
        assert_eq!(err.path.as_deref(), Some("instances[0].parent"));
        assert!(err.message.contains("L1"), "{}", err.message);

        // Dos identificadores iguales.
        let mut repetido = e.clone();
        let j = repetido
            .instances
            .iter()
            .position(|i| i.id == "L2")
            .expect("L2 existe");
        repetido.instances[j].id = "L1".into();
        let err = repetido.validate().unwrap_err();
        assert_eq!(err.code, DUPLICATE_ID);
        assert_eq!(err.path.as_deref(), Some("instances[4].id"));

        // Una dimensión inválida.
        let mut medida = e.clone();
        let k = medida
            .instances
            .iter()
            .position(|i| i.id == "M1")
            .expect("M1 existe");
        medida.instances[k].size = Some([6.0, 0.0, 3.0]);
        let err = medida.validate().unwrap_err();
        assert_eq!(err.code, INVALID_DIMENSION);
        assert_eq!(err.path.as_deref(), Some("instances[0].size[1]"));

        // Un padre inexistente.
        let mut huerfano = e.clone();
        let l = huerfano
            .instances
            .iter()
            .position(|i| i.id == "L3")
            .expect("L3 existe");
        huerfano.instances[l].parent = Some("M9".into());
        let err = huerfano.validate().unwrap_err();
        assert_eq!(err.code, MISSING_PARENT);
        assert_eq!(err.path.as_deref(), Some("instances[5].parent"));
    }

    /// SAI-011 AC3: un sujeto tapado conserva su identidad aunque cambie el
    /// orden de entrada de las instancias.
    #[test]
    fn un_sujeto_tapado_conserva_su_identidad_independientemente_del_orden() {
        let mut e = escena();
        // Vista a ras del agua: el módulo occidental tapa al central.
        e.camera = Camera {
            eye: [-20.0, -0.2, 0.0],
            eye_end: None,
            target: [0.0, 0.0, 0.0],
            target_actor: None,
            fov_deg: 30.0,
            up: None,
            modo: ModoCamara::Fija,
        };
        e.subject = "M2".into();
        e.validate().unwrap();
        let camara = Camara::nueva(&e.camera).unwrap();
        let (_, medida) = dibujar(&resolver(&e), &camara, &e.road, &e.subject);
        assert_eq!(medida.diagnostic, Diagnostic::Covered);
        assert!(medida.isolated_px > 0);
        assert_eq!(medida.visible_px, 0);
        assert_eq!(medida.occluded_by.as_deref(), Some("M1"));
        assert!(!medida.passed);
        // El mismo mundo escrito al revés da el mismo sujeto y el mismo tapón.
        let mut al_reves = e.clone();
        al_reves.instances.reverse();
        let (_, otra) = dibujar(
            &resolver(&al_reves),
            &camara,
            &al_reves.road,
            &al_reves.subject,
        );
        assert_eq!(otra.diagnostic, medida.diagnostic);
        assert_eq!(otra.isolated_px, medida.isolated_px);
        assert_eq!(otra.visible_px, medida.visible_px);
        assert_eq!(otra.occluded_by, medida.occluded_by);
        assert_eq!(otra.depth_cm, medida.depth_cm);
    }

    /// La vista previa produce una imagen que se puede codificar.
    #[test]
    fn la_vista_previa_se_codifica_como_imagen() {
        let e = escena();
        let camara = Camara::nueva(&e.camera).unwrap();
        let (imagen, medida) = dibujar(&resolver(&e), &camara, &e.road, &e.subject);
        assert_eq!(imagen.len(), W * H * 3);
        let mut buffer = Vec::new();
        Encoder::new(&mut buffer, 88)
            .encode(&imagen, W as u16, H as u16, ColorType::Rgb)
            .unwrap();
        assert_eq!(&buffer[..2], &[0xff, 0xd8]);
        // La lente del cenital se ve entera.
        assert!(medida.isolated_px > 0);
        assert_eq!(medida.visible_px, medida.isolated_px);
        assert_eq!(medida.diagnostic, Diagnostic::Clear);
        assert!(medida.passed);
    }

    /// El ejemplo del repositorio cumple el contrato y el comando lo lee.
    #[test]
    fn el_comando_lee_la_escena_de_ejemplo() {
        let opts = parse(&["examples/modulos.json".into()]).unwrap();
        assert_eq!(opts.scene, "examples/modulos.json");
        let informe = run(&opts).unwrap();
        assert_eq!(informe.schema, SCHEMA);
        assert_eq!(informe.counts.instances, 6);
        assert_eq!(informe.counts.boxes, 3);
        assert_eq!(informe.counts.spheres, 3);
        assert_eq!(informe.counts.shapes, 2);
        assert_eq!(informe.counts.unions, 3);
        assert_eq!(informe.road.x_limits, [-9.0, 9.0]);
        assert_eq!(informe.road.span_m, 18.0);
        assert!(informe.measurement.passed);
    }

    /// Los argumentos del comando se interpretan y los errores son legibles.
    #[test]
    fn los_argumentos_se_interpretan() {
        let o = parse(&[
            "examples/modulos.json".into(),
            "--preview".into(),
            "/tmp/preview.jpg".into(),
        ])
        .unwrap();
        assert_eq!(o.preview.as_deref(), Some("/tmp/preview.jpg"));
        assert_eq!(o.move_id, None);
        let o = parse(&["examples/modulos.json".into(), "--move=M1=0,0,-2".into()]).unwrap();
        assert_eq!(o.move_id.as_deref(), Some("M1"));
        assert_eq!(o.move_delta, [0.0, 0.0, -2.0]);
        assert!(parse(&[]).is_err());
        assert!(parse(&["a".into(), "--move".into(), "M1".into()]).is_err());
        assert!(parse(&["a".into(), "--move=M1=0".into()]).is_err());
        assert!(parse(&["a".into(), "--move=M1=0,0,x".into()]).is_err());
    }

    /// Medida geométrica comparable campo a campo entre apariencias.
    fn misma_medida(a: &Measurement, b: &Measurement) {
        assert_eq!(a.subject, b.subject);
        assert_eq!(a.diagnostic, b.diagnostic);
        assert_eq!(a.isolated_px, b.isolated_px);
        assert_eq!(a.visible_px, b.visible_px);
        assert_eq!(a.occluded_px, b.occluded_px);
        assert_eq!(a.clipped, b.clipped);
        assert_eq!(a.occluded_by, b.occluded_by);
        assert_eq!(a.depth_cm, b.depth_cm);
        assert_eq!(a.passed, b.passed);
    }

    /// SAI-016 AC1: neutro y noche azul sobre el mismo fotograma conservan
    /// cobertura, diagnóstico e IDs; solo cambia la luz.
    #[test]
    fn la_noche_conserva_cobertura_y_medida() {
        let e = escena();
        let camara = Camara::nueva(&e.camera).unwrap();
        let resueltas = resolver(&e);
        let (img_neutra, med_neutra) = dibujar(&resueltas, &camara, &e.road, &e.subject);
        let noche = Apariencia::noche(9, 4.0, 0.35);
        let (img_noche, med_noche, _) =
            dibujar_con(&resueltas, &camara, &e.road, &e.subject, &noche, false);
        misma_medida(&med_neutra, &med_noche);
        assert_ne!(img_neutra, img_noche);
        // La trayectoria tampoco depende de la luz: mover con noche mide
        // igual que mover en neutro a través del comando completo.
        let base = parse(&["examples/modulos.json".into(), "--move=M1=0,0,-2".into()]).unwrap();
        let nocturna = parse(&[
            "examples/modulos.json".into(),
            "--move=M1=0,0,-2".into(),
            "--vista=noche-azul".into(),
            "--semilla=9".into(),
            "--instante=4".into(),
        ])
        .unwrap();
        let inf_base = run(&base).unwrap();
        let inf_noche = run(&nocturna).unwrap();
        misma_medida(&inf_base.measurement, &inf_noche.measurement);
        let ids_base: Vec<&str> = inf_base.instances.iter().map(|i| i.id.as_str()).collect();
        let ids_noche: Vec<&str> = inf_noche.instances.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids_base, ids_noche);
        assert_eq!(inf_noche.appearance.vista, "noche-azul");
        assert_eq!(inf_base.appearance.vista, "neutra");
    }

    /// SAI-016 AC2: la niebla baja el contraste de la lente y la marca de
    /// revisión no altera la regla de oclusión.
    #[test]
    fn la_niebla_baja_el_contraste_y_la_marca_no_toca_la_medida() {
        let e = escena();
        let camara = Camara::nueva(&e.camera).unwrap();
        let resueltas = resolver(&e);
        let clara = dibujar_con(
            &resueltas,
            &camara,
            &e.road,
            &e.subject,
            &Apariencia::noche(5, 2.0, 0.0),
            false,
        );
        let espesa = dibujar_con(
            &resueltas,
            &camara,
            &e.road,
            &e.subject,
            &Apariencia::noche(5, 2.0, 0.85),
            false,
        );
        assert!(clara.2.lente_px > 0);
        assert_eq!(espesa.2.lente_px, clara.2.lente_px);
        assert!(
            espesa.2.contraste < clara.2.contraste,
            "niebla 0.85: {} debe contrastar menos que sin niebla: {}",
            espesa.2.contraste,
            clara.2.contraste
        );
        misma_medida(&clara.1, &espesa.1);
        // Marcar para revisión: mismo veredicto y mismo contraste medido.
        let marcada = dibujar_con(
            &resueltas,
            &camara,
            &e.road,
            &e.subject,
            &Apariencia::noche(5, 2.0, 0.85),
            true,
        );
        misma_medida(&espesa.1, &marcada.1);
        assert_eq!(marcada.2.contraste, espesa.2.contraste);
        assert!(marcada.2.marcada);
        assert_ne!(marcada.0, espesa.0);
    }

    /// SAI-016 AC3: misma semilla e instante reproducen la imagen; sin
    /// efectos se recupera la vista previa actual; fuera de dominio se
    /// rechaza en los argumentos.
    #[test]
    fn la_apariencia_es_determinista_y_el_dominio_se_valida() {
        let e = escena();
        let camara = Camara::nueva(&e.camera).unwrap();
        let resueltas = resolver(&e);
        let ap = Apariencia::noche(11, 8.25, 0.5);
        let (a, _, _) = dibujar_con(&resueltas, &camara, &e.road, &e.subject, &ap, false);
        let (b, _, _) = dibujar_con(&resueltas, &camara, &e.road, &e.subject, &ap, false);
        assert_eq!(a, b);
        let otra = Apariencia::noche(12, 8.25, 0.5);
        let (c, _, _) = dibujar_con(&resueltas, &camara, &e.road, &e.subject, &otra, false);
        assert_ne!(a, c);
        let (sin, _) = dibujar(&resueltas, &camara, &e.road, &e.subject);
        let (con, _, _) = dibujar_con(
            &resueltas,
            &camara,
            &e.road,
            &e.subject,
            &Apariencia::sin_efectos(),
            false,
        );
        assert_eq!(sin, con);
        for mala in [
            "--niebla=1.5",
            "--niebla=-0.1",
            "--niebla=abc",
            "--ambar=300,0,0",
            "--ambar=1,2",
            "--instante=-1",
            "--semilla=-1",
            "--vista=rococo",
        ] {
            assert!(
                parse(&["examples/modulos.json".into(), mala.into()]).is_err(),
                "debía rechazarse {mala}"
            );
        }
        let o = parse(&[
            "examples/modulos.json".into(),
            "--vista".into(),
            "noche-azul".into(),
            "--niebla=0.2".into(),
            "--ambar=10,20,30".into(),
            "--semilla=3".into(),
            "--instante=1.5".into(),
            "--legibilidad".into(),
        ])
        .unwrap();
        assert_eq!(o.appearance.vista, Vista::NocheAzul);
        assert_eq!(o.appearance.niebla, 0.2);
        assert_eq!(o.appearance.ambar, [10.0, 20.0, 30.0]);
        assert_eq!(o.appearance.semilla, 3);
        assert_eq!(o.appearance.instante, 1.5);
        assert!(o.appearance.agua_simple);
        assert!(o.legibilidad);
    }

    /// SAI-013 AC1: en el cenital de referencia (guion S09) −Z está arriba
    /// y +X a la derecha; el tramo de 18 m con ambas costas cabe dentro de
    /// un ancho de 30 m, medido sobre la proyección del ejemplo.
    #[test]
    fn el_cenital_deja_menos_z_arriba_y_x_a_la_derecha() {
        let e = escena();
        let camara = Camara::nueva(&e.camera).unwrap();
        assert_eq!(camara.vertical, VerticalReserva::Declarada);
        assert!((camara.forward - Vec3::NEG_Y).length() < 1e-6);
        assert!((camara.right - Vec3::X).length() < 1e-6);
        assert!((camara.up - Vec3::NEG_Z).length() < 1e-6);
        // Las cuatro esquinas de la calzada caen dentro del encuadre.
        for (x, z) in [(-9.0, -1.5), (9.0, -1.5), (-9.0, 1.5), (9.0, 1.5)] {
            let (px, py) = camara.proyectar(vec3(x, 0.0, z)).expect("delante");
            assert!((0.0..W as f32).contains(&px), "x={x}: {px}");
            assert!((0.0..H as f32).contains(&py), "z={z}: {py}");
        }
        let (px_este, _) = camara.proyectar(vec3(9.0, 0.0, 0.0)).unwrap();
        let (px_oeste, _) = camara.proyectar(vec3(-9.0, 0.0, 0.0)).unwrap();
        assert!((px_este - 464.4).abs() < 1.0, "{px_este}");
        assert!((px_oeste - 111.6).abs() < 1.0, "{px_oeste}");
        let (_, py_norte) = camara.proyectar(vec3(0.0, 0.0, -1.5)).unwrap();
        let (_, py_sur) = camara.proyectar(vec3(0.0, 0.0, 1.5)).unwrap();
        assert!((py_norte - 132.6).abs() < 1.0, "{py_norte}");
        assert!(py_norte < H as f32 * 0.5 && py_sur > H as f32 * 0.5);
        // Ancho visible a ras de calzada: más que el tramo, menos que 30 m.
        let ancho = 2.0 * 24.0 * camara.k * W as f32 / H as f32;
        assert!(ancho > 18.0 && ancho < 30.0, "{ancho}");
    }

    /// SAI-013 AC2: travelling y seguimiento del mismo actor muestrean los
    /// extremos y el centro sin cambiar la pose del sujeto.
    #[test]
    fn travelling_y_seguimiento_muestran_extremos_y_centro_sin_tocar_la_pose() {
        // La declaración JSON llega con defaults compatibles con v1.
        let declarada: Camera = serde_json::from_str(
            r#"{"eye":[-10,4,12],"eye_end":[10,4,12],"target":[0,1,0],"target_actor":"L2","modo":"seguimiento"}"#,
        )
        .unwrap();
        assert_eq!(declarada.modo, ModoCamara::Seguimiento);
        assert_eq!(declarada.fov_deg, 38.0);

        let e = escena();
        let resueltas = resolver(&e);
        let pose = |rs: &[Resuelta]| {
            rs.iter()
                .map(|r| {
                    let b = r.bounds();
                    (r.id.clone(), r.world.to_array(), b.min, b.max)
                })
                .collect::<Vec<_>>()
        };
        let antes = pose(&resueltas);
        let actor = resueltas.iter().find(|r| r.id == "L2").unwrap().world;
        let base = Camera {
            eye: [-10.0, 4.0, 12.0],
            eye_end: Some([10.0, 4.0, 12.0]),
            target: [0.0, 1.0, 0.0],
            target_actor: None,
            fov_deg: 38.0,
            up: None,
            modo: ModoCamara::Travelling,
        };
        // Travelling: el ojo va de extremo a extremo por el centro; el
        // objetivo por punto no cambia.
        let mut ojos = Vec::new();
        for u in [0.0f32, 0.5, 1.0] {
            let c = camara_en(&base, &resueltas, u).unwrap();
            let objetivo = vec3(0.0, 1.0, 0.0);
            assert!(
                ((objetivo - c.eye).normalize() - c.forward).length() < 1e-5,
                "u={u}"
            );
            ojos.push(c.eye);
        }
        assert_eq!(ojos[0], vec3(-10.0, 4.0, 12.0));
        assert_eq!(ojos[1], vec3(0.0, 4.0, 12.0));
        assert_eq!(ojos[2], vec3(10.0, 4.0, 12.0));
        // Seguimiento: los mismos extremos, mirando siempre al actor.
        let seguimiento = Camera {
            target_actor: Some("L2".into()),
            modo: ModoCamara::Seguimiento,
            ..base.clone()
        };
        let mut escena_seg = e.clone();
        escena_seg.camera = seguimiento.clone();
        escena_seg.validate().unwrap();
        let mut ojos_seg = Vec::new();
        for u in [0.0f32, 0.5, 1.0] {
            let c = camara_en(&seguimiento, &resueltas, u).unwrap();
            assert_eq!(resolver_objetivo(&seguimiento, &resueltas).unwrap(), actor);
            assert!(((actor - c.eye).normalize() - c.forward).length() < 1e-5);
            ojos_seg.push(c.eye);
        }
        assert_eq!(ojos_seg[0], ojos[0]);
        assert_eq!(ojos_seg[1], ojos[1]);
        assert_eq!(ojos_seg[2], ojos[2]);
        // Fuera de 0..=1 no se muestrea.
        assert_eq!(
            camara_en(&base, &resueltas, 1.5).unwrap_err().code,
            INVALID_ARGUMENT
        );
        // La pose del mundo es la misma antes y después de ensayar cámaras.
        assert_eq!(pose(&resolver(&e)), antes);
        assert_eq!(pose(&resueltas), antes);
    }

    /// SAI-013 AC2: la orientación singular aplica la reserva documentada
    /// y la señala, en vez de degenerar en silencio.
    #[test]
    fn la_orientacion_singular_aplica_y_sena_la_reserva() {
        let cenital = |up: Option<[f32; 3]>| Camera {
            eye: [0.0, 24.0, 0.0],
            eye_end: None,
            target: [0.0, 0.0, 0.0],
            target_actor: None,
            fov_deg: 38.0,
            up,
            modo: ModoCamara::Fija,
        };
        // Vertical declarada paralela a la mirada cenital: reserva −Z,
        // la misma base que con la vertical del guion.
        let c = Camara::nueva(&cenital(Some([0.0, 1.0, 0.0]))).unwrap();
        assert_eq!(c.vertical, VerticalReserva::ReservaNegZ);
        assert_eq!(c.vertical.nombre(), "reserva:-Z");
        assert!((c.right - Vec3::X).length() < 1e-6);
        assert!((c.up - Vec3::NEG_Z).length() < 1e-6);
        // Sin declarar manda el eje Y, también paralelo: la misma reserva.
        let c = Camara::nueva(&cenital(None)).unwrap();
        assert_eq!(c.vertical, VerticalReserva::ReservaNegZ);
        // Mirando a −Z con vertical −Z se pasa a la segunda reserva, +X.
        let frontal = Camera {
            eye: [0.0, 0.0, 10.0],
            up: Some([0.0, 0.0, -1.0]),
            ..cenital(None)
        };
        let c = Camara::nueva(&frontal).unwrap();
        assert_eq!(c.vertical, VerticalReserva::ReservaMasX);
        assert!((c.right - Vec3::NEG_Y).length() < 1e-6);
        assert!((c.up - Vec3::X).length() < 1e-6);
        assert!(c.right.dot(c.forward).abs() < 1e-6 && c.up.dot(c.forward).abs() < 1e-6);
    }

    /// SAI-013 AC3: campo de visión inválido, objetivo ausente y cámara
    /// dentro de un sólido se señalan antes de certificar el plano.
    #[test]
    fn fov_objetivo_y_solido_se_senan_antes_de_certificar() {
        let e = escena();
        for fov in [0.0, 121.0, f32::NAN] {
            let mut mala = e.clone();
            mala.camera.fov_deg = fov;
            let err = mala.validate().unwrap_err();
            assert_eq!(err.code, INVALID_DIMENSION, "fov {fov}");
            assert_eq!(err.path.as_deref(), Some("camera.fov_deg"));
            assert_eq!(
                Camara::nueva(&mala.camera).unwrap_err().code,
                INVALID_DIMENSION
            );
        }
        // Objetivo por actor que no existe.
        let mut sin_actor = e.clone();
        sin_actor.camera.target_actor = Some("NOPE".into());
        let err = sin_actor.validate().unwrap_err();
        assert_eq!(err.code, UNKNOWN_INSTANCE);
        assert_eq!(err.path.as_deref(), Some("camera.target_actor"));
        let resueltas = resolver(&e);
        let err = camara_en(&sin_actor.camera, &resueltas, 0.0).unwrap_err();
        assert_eq!(err.code, UNKNOWN_INSTANCE);
        assert_eq!(err.path.as_deref(), Some("camera.target_actor"));
        // Ojo sobre el objetivo por punto.
        let mut al_objetivo = e.clone();
        al_objetivo.camera.target = al_objetivo.camera.eye;
        let err = Camara::nueva(&al_objetivo.camera).unwrap_err();
        assert_eq!(err.path.as_deref(), Some("camera.target"));
        // Seguimiento sin actor.
        let mut sin_seguimiento = e.clone();
        sin_seguimiento.camera.modo = ModoCamara::Seguimiento;
        sin_seguimiento.camera.eye_end = Some([4.0, 24.0, 0.0]);
        assert_eq!(
            sin_seguimiento.validate().unwrap_err().path.as_deref(),
            Some("camera.target_actor")
        );
        // Cámara dentro de una caja y dentro de una esfera.
        let mut dentro = e.clone();
        dentro.camera.eye = [0.0, -0.3, 0.0];
        dentro.camera.target = [0.0, 0.0, 10.0];
        let err = dentro.validate().unwrap_err();
        assert_eq!(err.code, CAMERA_INSIDE_SOLID);
        assert_eq!(err.path.as_deref(), Some("camera.eye"));
        assert!(err.message.contains("M2"), "{}", err.message);
        assert_eq!(
            camara_en(&dentro.camera, &resueltas, 0.0).unwrap_err().code,
            CAMERA_INSIDE_SOLID
        );
        let mut en_esfera = e.clone();
        en_esfera.camera.eye = [-6.0, 1.0, 1.25];
        let err = en_esfera.validate().unwrap_err();
        assert_eq!(err.code, CAMERA_INSIDE_SOLID);
        assert!(err.message.contains("L1"), "{}", err.message);
        // El extremo final también se comprueba.
        let mut fin_dentro = e.clone();
        fin_dentro.camera.modo = ModoCamara::Travelling;
        fin_dentro.camera.eye_end = Some([0.0, -0.3, 0.0]);
        let err = fin_dentro.validate().unwrap_err();
        assert_eq!(err.code, CAMERA_INSIDE_SOLID);
        assert_eq!(err.path.as_deref(), Some("camera.eye_end"));
        // Sobre la superficie no está dentro: no se señala.
        let mut en_la_cara = e.clone();
        en_la_cara.camera.eye = [3.0, -0.3, 0.0];
        en_la_cara.camera.target = [0.0, 0.0, 10.0];
        en_la_cara.validate().unwrap();
    }

    /// SAI-013 AC3: cambiar de cámara no altera otra toma ni el mundo.
    #[test]
    fn cambiar_de_camara_no_altera_otra_toma() {
        let e = escena();
        let resueltas = resolver(&e);
        let camara_a = Camara::nueva(&e.camera).unwrap();
        let (_, antes) = dibujar(&resueltas, &camara_a, &e.road, &e.subject);
        let poses_antes: Vec<[f32; 3]> = resueltas.iter().map(|r| r.world.to_array()).collect();
        // Ensayar otra cámara en sus tres instantes y resolver de nuevo.
        let otra = Camera {
            eye: [-10.0, 4.0, 12.0],
            eye_end: Some([10.0, 4.0, 12.0]),
            target: [0.0, 1.0, 0.0],
            target_actor: Some("L2".into()),
            fov_deg: 38.0,
            up: None,
            modo: ModoCamara::Seguimiento,
        };
        for u in [0.0f32, 0.5, 1.0] {
            let _ = camara_en(&otra, &resueltas, u).unwrap();
        }
        let resueltas2 = resolver(&e);
        assert_eq!(
            resueltas2
                .iter()
                .map(|r| r.world.to_array())
                .collect::<Vec<_>>(),
            poses_antes
        );
        let (_, despues) = dibujar(&resueltas2, &camara_a, &e.road, &e.subject);
        misma_medida(&antes, &despues);
        assert_eq!(camara_a.eye, Vec3::new(0.0, 24.0, 0.0));
    }

    /// Escena del paso con trayectorias: el fixture derivado de los
    /// beats y actores del guion (convergencia F144→F576, seguro F648→F720
    /// y marcha del carro F720→F920).
    fn escena_paso() -> Ensamblaje {
        serde_json::from_str(include_str!("../examples/paso-trayectorias.json")).unwrap()
    }

    /// Posición en el mundo de una instancia en un fotograma del mundo.
    fn en(escena: &Ensamblaje, fotograma: u32, id: &str) -> Vec3 {
        let resueltas = resolver_en(escena, fotograma);
        resuelta(&resueltas, id).world
    }

    /// SAI-012 AC1: desde F144 los módulos convergen, en F576 sus tres
    /// centros llegan a z = 0 con cada luz conservando el desplazamiento
    /// de su módulo, y el seguro cierra por primera vez en F720
    /// (tolerancia de cierre declarada: 1 mm sobre el centro cerrado).
    #[test]
    fn los_modulos_convergen_y_el_seguro_cierra_en_f720() {
        let e = escena_paso();
        e.validate().unwrap();
        // Quietos en las posiciones iniciales hasta que arranca en F144.
        for f in [0, 143, 144] {
            assert!((en(&e, f, "M1").z - 9.0).abs() < 1e-6, "M1 F{f}");
            assert!((en(&e, f, "M2").z + 9.0).abs() < 1e-6, "M2 F{f}");
            assert!((en(&e, f, "M3").z - 12.0).abs() < 1e-6, "M3 F{f}");
        }
        // Aún convergiendo en F575 y juntos en F576, sobre la calzada.
        assert!(en(&e, 575, "M1").z > 0.0 && en(&e, 575, "M1").z < 0.01);
        for (id, x) in [("M1", -6.0), ("M2", 0.0), ("M3", 6.0)] {
            let centro = en(&e, 576, id);
            assert!(centro.z.abs() < 1e-6, "{id} F576 z={}", centro.z);
            assert!((centro.x - x).abs() < 1e-6 && (centro.y + 0.3).abs() < 1e-6);
            assert!(en(&e, 959, id).z.abs() < 1e-6, "{id} permanece");
        }
        // Cada luz conserva exactamente el desplazamiento de su módulo.
        for f in [0, 144, 360, 575, 576, 720, 959] {
            for (lente, modulo) in [("L1", "M1"), ("L2", "M2"), ("L3", "M3")] {
                let desplazamiento_luz = en(&e, f, lente) - en(&e, 0, lente);
                let desplazamiento_modulo = en(&e, f, modulo) - en(&e, 0, modulo);
                assert!(
                    (desplazamiento_luz - desplazamiento_modulo).length() < 1e-6,
                    "{lente} no sigue a {modulo} en F{f}"
                );
            }
        }
        // El seguro (centro cerrado x = -9,05) cierra por primera vez en F720.
        let cerrado = -9.05f32;
        let primero = (0..=959).find(|&f| (en(&e, f, "seguro").x - cerrado).abs() <= 1e-3);
        assert_eq!(primero, Some(720));
        assert!((en(&e, 720, "seguro").x - cerrado).abs() < 1e-6);
        assert!(
            (en(&e, 719, "seguro").x - cerrado).abs() > 1e-3,
            "F719 aún abierto: x={}",
            en(&e, 719, "seguro").x
        );
    }

    /// SAI-012 AC2: el centro del carro vale −0,625/−0,5/−0,375 m en
    /// F815/F816/F817 (±1 mm) y permanece en x = 11 de F920 a F959. Los
    /// puntos medios de aceleración y frenada confirman la aceleración
    /// uniforme de los beats, no una cuerda lineal entre claves.
    #[test]
    fn el_carro_cruza_a_tres_metros_por_segundo_y_se_detiene_en_x_11() {
        let e = escena_paso();
        e.validate().unwrap();
        let x = |f: u32| en(&e, f, "carro").x;
        // Beats del guion, exactos en sus claves.
        for (f, esperado) in [
            (720, -11.0),
            (744, -9.5),
            (816, -0.5),
            (888, 8.5),
            (896, 9.5),
            (920, 11.0),
        ] {
            assert!(
                (x(f) - esperado).abs() < 1e-6,
                "F{f}: {} != {esperado}",
                x(f)
            );
        }
        // El corte S11/S12 a velocidad constante: 3 m/s = 0,125 m/fotograma.
        for (f, esperado) in [(815, -0.625), (816, -0.5), (817, -0.375)] {
            assert!(
                (x(f) - esperado).abs() < 1e-3,
                "F{f}: {} fuera de ±1 mm de {esperado}",
                x(f)
            );
        }
        // Aceleración uniforme F720→F744 (u²) y frenada uniforme
        // F896→F920 (2u−u²): en el punto medio ya va al 25 % / 75 %.
        assert!((x(732) + 10.625).abs() < 1e-4, "F732: {}", x(732));
        assert!((x(908) - 10.625).abs() < 1e-4, "F908: {}", x(908));
        // Detenido en la costa este hasta el último fotograma.
        for f in 920..=959 {
            let centro = en(&e, f, "carro");
            assert!((centro.x - 11.0).abs() < 1e-6, "F{f}: {}", centro.x);
            assert!(centro.y.abs() < 1e-6 && centro.z.abs() < 1e-6, "F{f}");
        }
        // La pose muestreada alimenta la cámara de seguimiento (SAI-013)
        // sin cambiar de reloj: en F816 mira al carro en x = −0,5.
        let seguimiento = Camera {
            eye: [-10.0, 4.0, 12.0],
            eye_end: Some([10.0, 4.0, 12.0]),
            target: [0.0, 0.0, 0.0],
            target_actor: Some("carro".into()),
            fov_deg: 38.0,
            up: None,
            modo: ModoCamara::Seguimiento,
        };
        let resueltas = resolver_en(&e, 816);
        let camara = camara_en(&seguimiento, &resueltas, 0.0).unwrap();
        let objetivo = en(&e, 816, "carro");
        assert!(((objetivo - camara.eye).normalize() - camara.forward).length() < 1e-5);
    }

    /// SAI-012 AC3: el muestreo aislado (escena recién leída por llamada),
    /// el secuencial y el reordenado conservan poses y orientación
    /// (aquí: forma y cotas, pues el modelo solo traslada) dentro de la
    /// tolerancia declarada de 1e-6 m; sin trayectorias, `resolver_en`
    /// coincide con el `resolver` v1 en cualquier fotograma.
    #[test]
    fn el_muestreo_es_puro_en_aislado_secuencial_y_reordenado() {
        let e = escena_paso();
        e.validate().unwrap();
        let fotogramas = [
            0u32, 144, 360, 576, 648, 720, 732, 815, 816, 817, 888, 908, 920, 959,
        ];
        let poses = |rs: &[Resuelta]| {
            rs.iter()
                .map(|r| r.world.to_array())
                .collect::<Vec<[f32; 3]>>()
        };
        // Aislado: cada fotograma se lee de una escena recién cargada.
        let aislado: Vec<Vec<[f32; 3]>> = fotogramas
            .iter()
            .map(|&f| poses(&resolver_en(&escena_paso(), f)))
            .collect();
        // Secuencial: la misma escena, fotograma a fotograma.
        let secuencial: Vec<Vec<[f32; 3]>> = fotogramas
            .iter()
            .map(|&f| poses(&resolver_en(&e, f)))
            .collect();
        assert_eq!(aislado, secuencial);
        // Reordenado: descendente y con repeticiones entrelazadas; cada
        // lectura debe repetir la pose aislada de su fotograma.
        let por_fotograma: BTreeMap<u32, &Vec<[f32; 3]>> =
            fotogramas.iter().copied().zip(aislado.iter()).collect();
        let mut reorden: Vec<u32> = fotogramas.to_vec();
        reorden.reverse();
        reorden.extend([816, 0, 816, 576]);
        for f in reorden {
            let leida = poses(&resolver_en(&e, f));
            assert_eq!(&leida, por_fotograma[&f], "F{f} reordenado");
            // Y dentro de la tolerancia declarada, componente a componente.
            for (a, b) in leida
                .iter()
                .flatten()
                .zip(por_fotograma[&f].iter().flatten())
            {
                assert!((a - b).abs() <= 1e-6, "F{f}: {a} vs {b}");
            }
        }
        // Rigidez: forma y tamaño de cotas no cambian al trasladar.
        let base = resolver(&e);
        for &f in &fotogramas {
            for (r, b) in resolver_en(&e, f).iter().zip(base.iter()) {
                assert_eq!(r.id, b.id);
                assert_eq!((r.form, r.size, r.radius), (b.form, b.size, b.radius));
                let lado = r.bounds();
                let lado_base = b.bounds();
                for k in 0..3 {
                    assert!(
                        ((lado.max[k] - lado.min[k]) - (lado_base.max[k] - lado_base.min[k])).abs()
                            < 1e-6,
                        "F{f} {} cota {k}",
                        r.id
                    );
                }
            }
        }
        // Sin trayectorias (ejemplo v1), muestrear nunca mueve nada.
        let plana = escena();
        let estatica = poses(&resolver(&plana));
        for f in [0, 576, 816, 959] {
            assert_eq!(
                poses(&resolver_en(&plana, f)),
                estatica,
                "F{f} sin trayectorias"
            );
        }
    }

    /// SAI-012 AC3: dos claves contradictorias para una posición en el
    /// mismo instante se rechazan con causa y ruta; un duplicado idéntico
    /// se funde sin mover nada. El comando muestrea con `--fotograma`.
    #[test]
    fn dos_claves_contradictorias_se_rechazan_y_el_comando_muestrea() {
        // Posición contradictoria en F576 para M1.
        let mut mala = escena_paso();
        let claves = &mut mala.instances[0]
            .trayectoria
            .as_mut()
            .expect("M1 lleva trayectoria")
            .claves;
        let ruta = format!(
            "instances[0].trayectoria.claves[{}].fotograma",
            claves.len()
        );
        claves.push(Clave {
            fotograma: 576,
            posicion: [-6.0, -0.3, 5.0],
            interp: Interp::Lineal,
        });
        let err = mala.validate().unwrap_err();
        assert_eq!(err.code, CONTRADICTORY_KEY);
        assert_eq!(err.path.as_deref(), Some(ruta.as_str()));
        assert!(
            err.message.contains("M1") && err.message.contains("576"),
            "{}",
            err.message
        );
        // Misma posición con otra interpolación también se contradice:
        // la interpolación decide el tramo siguiente.
        let mut otra = escena_paso();
        let claves = &mut otra.instances[0]
            .trayectoria
            .as_mut()
            .expect("M1 lleva trayectoria")
            .claves;
        let duplicada = claves[2].clone();
        claves.push(Clave {
            interp: Interp::Acelera,
            ..duplicada
        });
        assert_eq!(otra.validate().unwrap_err().code, CONTRADICTORY_KEY);
        // Duplicado idéntico: válido, y el muestreo no cambia.
        let mut repetida = escena_paso();
        let antes = en(&repetida, 576, "M1");
        repetida.instances[0]
            .trayectoria
            .as_mut()
            .expect("M1 lleva trayectoria")
            .claves
            .push(Clave {
                fotograma: 576,
                posicion: [-6.0, -0.3, 0.0],
                interp: Interp::Lineal,
            });
        repetida.validate().unwrap();
        assert_eq!(en(&repetida, 576, "M1"), antes);
        // Trayectoria vacía y clave no finita, con su ruta.
        let mut vacia = escena_paso();
        vacia.instances[0]
            .trayectoria
            .as_mut()
            .unwrap()
            .claves
            .clear();
        let err = vacia.validate().unwrap_err();
        assert_eq!(err.code, INVALID_SCENE);
        assert_eq!(err.path.as_deref(), Some("instances[0].trayectoria.claves"));
        let mut no_finita = escena_paso();
        no_finita.instances[0].trayectoria.as_mut().unwrap().claves[1].posicion[1] = f32::NAN;
        let err = no_finita.validate().unwrap_err();
        assert_eq!(err.code, INVALID_DIMENSION);
        assert_eq!(
            err.path.as_deref(),
            Some("instances[0].trayectoria.claves[1].posicion[1]")
        );

        // El comando: --fotograma fija la pose del informe en el reloj
        // del mundo; sin él manda la pose estática (el carro en origen).
        let opts = parse(&[
            "examples/paso-trayectorias.json".into(),
            "--fotograma=816".into(),
        ])
        .unwrap();
        assert_eq!(opts.fotograma, Some(816));
        let informe = run(&opts).unwrap();
        assert_eq!(informe.fotograma, Some(816));
        assert_eq!(informe.counts.instances, 8);
        assert_eq!(informe.counts.boxes, 5);
        assert_eq!(informe.counts.spheres, 3);
        assert_eq!(informe.counts.shapes, 4);
        assert_eq!(informe.counts.unions, 3);
        let carro = informe
            .instances
            .iter()
            .find(|i| i.id == "carro")
            .expect("el carro está en el informe");
        assert!((carro.world[0] + 0.5).abs() < 1e-6, "{}", carro.world[0]);
        assert!(carro.world[1].abs() < 1e-6 && carro.world[2].abs() < 1e-6);
        let estatica = parse(&["examples/paso-trayectorias.json".into()]).unwrap();
        let informe = run(&estatica).unwrap();
        assert_eq!(informe.fotograma, None);
        let carro = informe
            .instances
            .iter()
            .find(|i| i.id == "carro")
            .expect("el carro está en el informe");
        assert!((carro.world[0] + 11.0).abs() < 1e-6, "{}", carro.world[0]);
        // Dominio de la opción y no combinación con --move.
        for mala_opcion in ["--fotograma=-1", "--fotograma=816.5", "--fotograma=x"] {
            assert!(
                parse(&["examples/paso-trayectorias.json".into(), mala_opcion.into()]).is_err(),
                "debía rechazarse {mala_opcion}"
            );
        }
        assert!(
            parse(&[
                "examples/paso-trayectorias.json".into(),
                "--fotograma=816".into(),
                "--move=M1=0,0,1".into(),
            ])
            .is_err()
        );
    }

    /// SAI-012: el orden en que se declaran las claves tampoco cambia el
    /// muestreo, y fuera del intervalo declarado la pieza se mantiene en
    /// la primera o la última clave.
    #[test]
    fn las_claves_desordenadas_muestrean_igual_y_los_extremos_se_mantienen() {
        let mut desordenada = escena_paso();
        for inst in &mut desordenada.instances {
            if let Some(trayectoria) = &mut inst.trayectoria {
                trayectoria.claves.reverse();
            }
        }
        desordenada.validate().unwrap();
        let ordenada = escena_paso();
        for f in [0, 144, 360, 576, 720, 816, 920, 959] {
            for id in ["M1", "M2", "M3", "seguro", "carro"] {
                assert_eq!(en(&desordenada, f, id), en(&ordenada, f, id), "F{f} {id}");
            }
        }
        // Clamp en los extremos de una trayectoria mínima.
        let trayectoria = Trayectoria {
            claves: vec![
                Clave {
                    fotograma: 100,
                    posicion: [0.0, 0.0, 0.0],
                    interp: Interp::Suave,
                },
                Clave {
                    fotograma: 200,
                    posicion: [10.0, 0.0, -4.0],
                    interp: Interp::Lineal,
                },
            ],
        };
        assert_eq!(trayectoria.posicion_en(0), Vec3::ZERO);
        assert_eq!(trayectoria.posicion_en(100), Vec3::ZERO);
        // Punto medio suave: forma(0,5) = 0,5 en ambos ejes.
        assert!((trayectoria.posicion_en(150) - vec3(5.0, 0.0, -2.0)).length() < 1e-6);
        assert_eq!(trayectoria.posicion_en(200), vec3(10.0, 0.0, -4.0));
        assert_eq!(trayectoria.posicion_en(u32::MAX), vec3(10.0, 0.0, -4.0));
    }
}
