//! Diagnóstico compacto de una toma: el primer fallo y el fotograma puntual.
//!
//! La respuesta no incrusta imágenes ni la lista completa de muestras. Un
//! agente recibe el veredicto, la medida observada y una referencia para
//! recuperar la imagen con `still`. El módulo no modifica la regla del
//! planificador: la copia local de `classify` se contrasta en las pruebas
//! contra la evaluación oficial.
use crate::planner::{Brief, Evaluation, Measurement, Patch};
use crate::scene::{H, W};
use schemars::JsonSchema;
use serde::Serialize;
use std::error::Error;
use std::fmt;
use std::fs;

/// Identificador del esquema de la respuesta de diagnóstico.
pub const SCHEMA_ID: &str = "saiakera.diagnose.v1";

/// La escena no se puede leer o no cumple el contrato v1.
pub const INVALID_SCENE: &str = "invalid_scene";
/// El parche no se puede leer o no es un parche v1.
pub const INVALID_PATCH: &str = "invalid_patch";
/// El parche pertenece a otra revisión del plano.
pub const STALE_REVISION: &str = "stale_revision";
/// El final de cámara del parche no está autorizado.
pub const END_NOT_ALLOWED: &str = "end_not_allowed";
/// El fotograma pedido está fuera del plano.
pub const FRAME_OUT_OF_RANGE: &str = "frame_out_of_range";
/// Los argumentos del comando no son utilizables.
pub const INVALID_ARGUMENT: &str = "invalid_argument";
/// El planificador rechazó la petición por un motivo no catalogado.
pub const INVALID_REQUEST: &str = "invalid_request";

/// Error de diagnóstico con código estable para el cliente.
#[derive(Debug, Clone)]
pub struct DiagnoseError {
    /// Código estable, legible sin interpretar texto humano.
    pub code: &'static str,
    /// Explicación para la persona que lee el error.
    pub message: String,
}
impl DiagnoseError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
    /// Cuerpo JSON del error, el mismo que se escribe en stderr.
    pub fn response(&self) -> ErrorResponse {
        ErrorResponse {
            error: ErrorDetail {
                code: self.code.to_string(),
                message: self.message.clone(),
            },
        }
    }
}
impl Serialize for DiagnoseError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.response().serialize(serializer)
    }
}
impl fmt::Display for DiagnoseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl Error for DiagnoseError {}

/// Cuerpo del error de diagnóstico.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ErrorResponse {
    /// Código estable y detalle legible.
    pub error: ErrorDetail,
}

/// Código estable y detalle legible del error.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ErrorDetail {
    /// Código estable, legible sin interpretar texto humano.
    pub code: String,
    /// Explicación para la persona que lee el error.
    pub message: String,
}

/// Referencia recuperable a la imagen de un fotograma.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ImageRef {
    /// Comando de la CLI que devuelve la imagen.
    pub command: &'static str,
    /// Argumentos del comando, en orden.
    pub args: Vec<String>,
    /// Comando completo, para quien prefiera leerlo.
    pub hint: String,
}

/// Veredicto de un fotograma.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct FrameReport {
    /// Número de fotograma, contando desde cero.
    pub frame: u16,
    /// Motivo del fallo, o null si el fotograma cumple las reglas.
    pub reason: Option<&'static str>,
    /// Píxeles de la sonda dentro del plano.
    pub isolated_px: u32,
    /// Píxeles de la sonda que se ven.
    pub visible_px: u32,
    /// Porcentaje visible sobre el área aislada.
    pub visible_pct: Option<f64>,
    /// Si la sonda toca el borde del encuadre.
    pub clipped: bool,
    /// Mínimo de visibilidad exigido para la revelación.
    pub min_visible_pct: u8,
    /// Umbral incumplido, si el fotograma falla.
    pub threshold_pct: Option<f64>,
    /// Referencia recuperable a la imagen del fotograma.
    pub image_ref: ImageRef,
}

/// Respuesta compacta del diagnóstico.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct Report {
    /// Identificador del esquema de la respuesta.
    pub schema: String,
    /// Revisión de la escena y del planificador.
    pub base_revision: String,
    /// Sujeto del diagnóstico: el plano, o el nombre recibido.
    pub subject: String,
    /// Identificador de plano declarado en la escena.
    pub shot: String,
    /// Final de cámara evaluado, en centímetros.
    pub end_cm: u16,
    /// Origen del final evaluado: `scene` o `patch`.
    pub source: &'static str,
    /// Si la toma cumple todas las reglas.
    pub passed: bool,
    /// Fotogramas que incumplen alguna regla.
    pub failed_frames: u16,
    /// Primer fotograma que incumple, si existe.
    pub first_failure: Option<FrameReport>,
    /// Fotograma consultado, si el cliente lo pidió.
    pub frame: Option<FrameReport>,
}

/// Argumentos del comando `diagnose`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    /// Ruta de la escena.
    pub scene: String,
    /// Ruta del parche opcional.
    pub patch: Option<String>,
    /// Fotograma consultado.
    pub frame: Option<u16>,
    /// Sujeto del diagnóstico, por defecto el identificador del plano.
    pub subject: Option<String>,
}

/// Lee los argumentos del comando: `ESCENA [PARCHE] [F] [--subject NOMBRE]`.
///
/// El fotograma y el parche se distinguen por su forma, así que el orden entre
/// ellos no importa.
pub fn parse(args: &[String]) -> Result<Options, DiagnoseError> {
    let mut scene: Option<String> = None;
    let mut patch: Option<String> = None;
    let mut frame: Option<u16> = None;
    let mut subject: Option<String> = None;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        if arg == "--subject" {
            let value = rest.next().ok_or_else(|| {
                DiagnoseError::new(INVALID_ARGUMENT, "Falta el valor de --subject")
            })?;
            subject = Some(value.clone());
        } else if let Some(value) = arg.strip_prefix("--subject=") {
            subject = Some(value.to_string());
        } else if scene.is_none() {
            scene = Some(arg.clone());
        } else if !arg.is_empty() && arg.bytes().all(|c| c.is_ascii_digit()) {
            let number: u32 = arg.parse().map_err(|_| {
                DiagnoseError::new(
                    INVALID_ARGUMENT,
                    format!("El fotograma {arg} no es un número"),
                )
            })?;
            if number > u32::from(u16::MAX) {
                return Err(DiagnoseError::new(
                    INVALID_ARGUMENT,
                    format!("El fotograma {number} no cabe en un plano"),
                ));
            }
            if frame.is_some() {
                return Err(DiagnoseError::new(
                    INVALID_ARGUMENT,
                    "Solo se admite un fotograma por consulta",
                ));
            }
            frame = Some(number as u16);
        } else if patch.is_none() {
            patch = Some(arg.clone());
        } else {
            return Err(DiagnoseError::new(
                INVALID_ARGUMENT,
                "Argumentos sobrantes. Prueba saiakera help",
            ));
        }
    }
    let scene = scene.ok_or_else(|| DiagnoseError::new(INVALID_ARGUMENT, "Falta la escena"))?;
    Ok(Options {
        scene,
        patch,
        frame,
        subject,
    })
}

/// Lee la escena, la valida y devuelve el diagnóstico.
pub fn run(opts: &Options) -> Result<Report, DiagnoseError> {
    let raw = fs::read(&opts.scene).map_err(|e| {
        DiagnoseError::new(
            INVALID_SCENE,
            format!("No se puede leer la escena {}: {e}", opts.scene),
        )
    })?;
    let brief: Brief = serde_json::from_slice(&raw).map_err(|e| {
        DiagnoseError::new(
            INVALID_SCENE,
            format!("La escena no es un Brief legible: {e}"),
        )
    })?;
    brief
        .validate()
        .map_err(|e| DiagnoseError::new(INVALID_SCENE, e))?;
    report(&brief, opts)
}

/// Diagnostica la toma descrita por la escena y el parche opcional.
pub fn report(brief: &Brief, opts: &Options) -> Result<Report, DiagnoseError> {
    match &opts.patch {
        Some(path) => {
            let raw = fs::read(path).map_err(|e| {
                DiagnoseError::new(
                    INVALID_PATCH,
                    format!("No se puede leer el parche {path}: {e}"),
                )
            })?;
            let patch: Patch = serde_json::from_slice(&raw).map_err(|e| {
                DiagnoseError::new(
                    INVALID_PATCH,
                    format!("El parche no es un parche legible: {e}"),
                )
            })?;
            report_with(brief, opts, Some(&patch))
        }
        None => report_with(brief, opts, None),
    }
}

/// Diagnostica la toma con un parche ya leído.
pub fn report_with(
    brief: &Brief,
    opts: &Options,
    patch: Option<&Patch>,
) -> Result<Report, DiagnoseError> {
    let base_revision = brief.revision();
    let (evaluation, source) = match patch {
        Some(patch) => {
            // La revisión se contrasta aquí, no con el texto del planificador,
            // para que el código del error no dependa de ese texto.
            let Patch::SetCameraEnd {
                shot,
                base_revision: revision,
                ..
            } = patch;
            if revision != &base_revision || shot != &brief.shot {
                return Err(DiagnoseError::new(
                    STALE_REVISION,
                    "El parche pertenece a otra revisión del plano",
                ));
            }
            let evaluation = brief.check(patch).map_err(|m| {
                let (code, message) = translate(&m);
                DiagnoseError::new(code, message)
            })?;
            (evaluation, "patch")
        }
        None => (brief.evaluate(brief.camera_end_cm), "scene"),
    };
    let first_failure = evaluation.first_failure.map(|(frame, reason)| {
        frame_report(
            brief,
            &evaluation,
            frame,
            Some(reason),
            &opts.scene,
            opts.patch.as_deref(),
        )
    });
    let frame = match opts.frame {
        Some(f) => {
            if f >= brief.frames {
                return Err(DiagnoseError::new(
                    FRAME_OUT_OF_RANGE,
                    format!(
                        "El fotograma {f} está fuera del plano de {} fotogramas",
                        brief.frames
                    ),
                ));
            }
            // El primer fallo lo dicta el planificador; el resto se deduce de
            // la misma regla con la copia local de classify.
            let reason = match evaluation.first_failure {
                Some((first, reason)) if first == f => Some(reason),
                _ => classify(brief, &evaluation.samples[f as usize]),
            };
            Some(frame_report(
                brief,
                &evaluation,
                f,
                reason,
                &opts.scene,
                opts.patch.as_deref(),
            ))
        }
        None => None,
    };
    Ok(Report {
        schema: SCHEMA_ID.to_string(),
        base_revision,
        subject: opts.subject.clone().unwrap_or_else(|| brief.shot.clone()),
        shot: brief.shot.clone(),
        end_cm: evaluation.end_cm,
        source,
        passed: evaluation.passed,
        failed_frames: evaluation.failed_frames,
        first_failure,
        frame,
    })
}

/// Traduce el texto del planificador a un código estable y un mensaje.
fn translate(message: &str) -> (&'static str, String) {
    match message {
        STALE_REVISION => (
            STALE_REVISION,
            "El parche pertenece a otra revisión del plano".to_string(),
        ),
        END_NOT_ALLOWED => (
            END_NOT_ALLOWED,
            "El final de cámara no está autorizado para este plano".to_string(),
        ),
        _ => (INVALID_REQUEST, message.to_string()),
    }
}

/// Describe un fotograma con su veredicto y su referencia de imagen.
fn frame_report(
    brief: &Brief,
    evaluation: &Evaluation,
    frame: u16,
    reason: Option<&'static str>,
    scene: &str,
    patch: Option<&str>,
) -> FrameReport {
    let m = &evaluation.samples[frame as usize];
    let mut args = vec![scene.to_string(), frame.to_string()];
    if let Some(path) = patch {
        args.push(path.to_string());
    }
    FrameReport {
        frame,
        reason,
        isolated_px: m.isolated_px,
        visible_px: m.visible_px,
        visible_pct: m.pct(),
        clipped: m.clipped,
        min_visible_pct: brief.min_visible_pct,
        threshold_pct: threshold(brief, reason),
        image_ref: ImageRef {
            command: "still",
            hint: format!("saiakera still {}", args.join(" ")),
            args,
        },
    }
}

/// Umbral que el fotograma incumple, si incumple alguno.
fn threshold(brief: &Brief, reason: Option<&'static str>) -> Option<f64> {
    match reason {
        Some("occluded") => Some(f64::from(brief.min_visible_pct)),
        Some("too_small") => Some(f64::from(brief.min_screen_pct)),
        Some("early_reveal") => Some(f64::from(brief.max_visible_before_pct)),
        _ => None,
    }
}

/// Copia local de la regla de fallo del planificador.
///
/// El planificador no expone su regla para un fotograma suelto. La copia se
/// contrasta en las pruebas contra `Evaluation::first_failure` y contra el
/// recuento de fotogramas fallidos.
fn classify(brief: &Brief, m: &Measurement) -> Option<&'static str> {
    let v = 100 * m.visible_px;
    let area = m.isolated_px;
    if area == 0 {
        Some("out_of_view")
    } else if m.clipped {
        Some("clipped")
    } else if m.frame < brief.keep_hidden_until
        && v > u32::from(brief.max_visible_before_pct) * area
    {
        Some("early_reveal")
    } else if m.frame >= brief.show_from && v < u32::from(brief.min_visible_pct) * area {
        Some("occluded")
    } else if m.frame >= brief.show_from && v < u32::from(brief.min_screen_pct) * (W * H) as u32 {
        Some("too_small")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn puerto() -> Brief {
        serde_json::from_str(include_str!("../examples/puerto.json")).unwrap()
    }
    fn patch(b: &Brief, end_cm: u16) -> Patch {
        Patch::SetCameraEnd {
            shot: b.shot.clone(),
            base_revision: b.revision(),
            end_cm,
        }
    }
    fn options(scene: &str, patch: Option<&str>, frame: Option<u16>) -> Options {
        Options {
            scene: scene.to_string(),
            patch: patch.map(str::to_string),
            frame,
            subject: None,
        }
    }
    /// La copia local debe coincidir con la evaluación del planificador.
    fn coincide(b: &Brief, e: &Evaluation) {
        let local: Vec<_> = e
            .samples
            .iter()
            .filter(|m| classify(b, m).is_some())
            .collect();
        assert_eq!(
            local.len(),
            usize::from(e.failed_frames),
            "recuento de fallos"
        );
        match e.first_failure {
            Some((frame, reason)) => {
                let first = local.first().expect("primer fallo local");
                assert_eq!(first.frame, frame, "primer fotograma");
                assert_eq!(classify(b, first), Some(reason), "motivo");
            }
            None => assert!(local.is_empty(), "sin fallos, sin veredictos"),
        }
    }

    #[test]
    fn el_diagnostico_no_trae_la_pelicula() {
        let b = puerto();
        let e = b.check(&patch(&b, 500)).unwrap();
        let r = report(
            &b,
            &options("examples/puerto.json", Some("examples/near.json"), None),
        )
        .unwrap();
        let f = r.first_failure.as_ref().expect("primer fallo");
        assert_eq!(f.frame, 72);
        assert_eq!(f.reason, Some("occluded"));
        assert_eq!(f.visible_px, 8268);
        assert_eq!(f.isolated_px, 9312);
        assert_eq!(f.min_visible_pct, 90);
        assert_eq!(f.threshold_pct, Some(90.0));
        assert_eq!(f.image_ref.command, "still");
        assert_eq!(
            f.image_ref.args,
            vec![
                "examples/puerto.json".to_string(),
                "72".to_string(),
                "examples/near.json".to_string()
            ]
        );
        assert_eq!(r.base_revision, b.revision());
        assert_eq!(r.subject, "puerto-01");
        assert_eq!(r.end_cm, 500);
        assert_eq!(r.source, "patch");
        assert!(!r.passed);
        assert_eq!(r.failed_frames, 1);
        assert_eq!(
            r.first_failure.as_ref().unwrap().visible_pct,
            e.samples[72].pct()
        );
        let bytes = serde_json::to_string(&r).unwrap();
        assert!(bytes.len() < 2048, "respuesta de {} bytes", bytes.len());
        assert!(!bytes.contains("samples"), "no debe traer las muestras");
        assert!(!bytes.contains("data:image"), "no debe incrustar imágenes");
    }

    #[test]
    fn cada_fotograma_se_pide_solo() {
        let b = puerto();
        for (f, reason) in [(71, None), (72, Some("occluded")), (73, None)] {
            let r = report(
                &b,
                &options("examples/puerto.json", Some("examples/near.json"), Some(f)),
            )
            .unwrap();
            let frame = r.frame.as_ref().expect("fotograma consultado");
            assert_eq!(frame.frame, f);
            assert_eq!(frame.reason, reason);
            assert_eq!(frame.image_ref.args[1], f.to_string());
            let bytes = serde_json::to_string(&r).unwrap();
            assert!(bytes.len() < 2048, "respuesta de {} bytes", bytes.len());
        }
    }

    #[test]
    fn una_toma_valida_no_inventa_fallos() {
        let b = puerto();
        let e = b.check(&patch(&b, 550)).unwrap();
        assert!(e.passed);
        let r = report(
            &b,
            &options(
                "examples/puerto.json",
                Some("examples/camera.json"),
                Some(72),
            ),
        )
        .unwrap();
        assert!(r.passed);
        assert_eq!(r.failed_frames, 0);
        assert!(r.first_failure.is_none());
        let frame = r.frame.as_ref().expect("fotograma consultado");
        assert_eq!(frame.reason, None);
        assert_eq!(frame.min_visible_pct, 90);
    }

    #[test]
    fn la_clasificacion_local_coincide_con_el_planificador() {
        let b = puerto();
        for end in [200, 300, 500, 550, 700, 900] {
            let e = b.evaluate(end);
            coincide(&b, &e);
        }
        // El mismo plano con la revelación adelantada y sin margen oculto.
        let temprano = Brief {
            camera_end_cm: 900,
            candidate_ends_cm: vec![900],
            max_visible_before_pct: 0,
            ..puerto()
        };
        let e = temprano.evaluate(900);
        coincide(&temprano, &e);
        assert_eq!(e.first_failure, Some((23, "early_reveal")));
    }

    #[test]
    fn un_parche_de_otra_revision_se_rechaza() {
        let b = puerto();
        let err = report(
            &b,
            &options(
                "examples/puerto.json",
                Some("examples/diagnose-stale.json"),
                None,
            ),
        )
        .unwrap_err();
        assert_eq!(err.code, STALE_REVISION);
        assert_eq!(err.response().error.code, STALE_REVISION);
        // La revisión ajena también se rechaza en memoria.
        let ajeno = Patch::SetCameraEnd {
            shot: b.shot.clone(),
            base_revision: "0".repeat(64),
            end_cm: 500,
        };
        let err = report_with(
            &b,
            &options("examples/puerto.json", None, None),
            Some(&ajeno),
        )
        .unwrap_err();
        assert_eq!(err.code, STALE_REVISION);
        // Un parche de otro plano tampoco se acepta.
        let otro = Patch::SetCameraEnd {
            shot: "otro-plano".into(),
            base_revision: b.revision(),
            end_cm: 500,
        };
        let err = report_with(
            &b,
            &options("examples/puerto.json", None, None),
            Some(&otro),
        )
        .unwrap_err();
        assert_eq!(err.code, STALE_REVISION);
    }

    #[test]
    fn un_final_no_autorizado_se_rechaza() {
        let b = puerto();
        let no_autorizado = Patch::SetCameraEnd {
            shot: b.shot.clone(),
            base_revision: b.revision(),
            end_cm: 640,
        };
        let err = report_with(
            &b,
            &options("examples/puerto.json", None, None),
            Some(&no_autorizado),
        )
        .unwrap_err();
        assert_eq!(err.code, END_NOT_ALLOWED);
    }

    #[test]
    fn un_fotograma_fuera_del_plano_se_rechaza() {
        let b = puerto();
        let err = report(
            &b,
            &options(
                "examples/puerto.json",
                Some("examples/near.json"),
                Some(120),
            ),
        )
        .unwrap_err();
        assert_eq!(err.code, FRAME_OUT_OF_RANGE);
    }

    #[test]
    fn los_argumentos_se_interpretan() {
        let p = parse(&["examples/puerto.json".into()]).unwrap();
        assert_eq!(p.scene, "examples/puerto.json");
        assert_eq!(p.patch, None);
        assert_eq!(p.frame, None);
        let p = parse(&[
            "examples/puerto.json".into(),
            "examples/near.json".into(),
            "72".into(),
        ])
        .unwrap();
        assert_eq!(p.patch.as_deref(), Some("examples/near.json"));
        assert_eq!(p.frame, Some(72));
        let p = parse(&["examples/puerto.json".into(), "72".into()]).unwrap();
        assert_eq!(p.patch, None);
        assert_eq!(p.frame, Some(72));
        let p = parse(&[
            "examples/puerto.json".into(),
            "--subject".into(),
            "puerto-01/dron".into(),
        ])
        .unwrap();
        assert_eq!(p.subject.as_deref(), Some("puerto-01/dron"));
        let p = parse(&[
            "examples/puerto.json".into(),
            "--subject=puerto-01/dron".into(),
        ])
        .unwrap();
        assert_eq!(p.subject.as_deref(), Some("puerto-01/dron"));
        assert!(parse(&["examples/puerto.json".into(), "72".into(), "73".into()]).is_err());
        assert!(parse(&[]).is_err());
        // Un fotograma imposible es un error de argumento, no un parche.
        let err = parse(&["examples/puerto.json".into(), "99999".into()]).unwrap_err();
        assert_eq!(err.code, INVALID_ARGUMENT);
    }

    #[test]
    fn el_sujeto_por_defecto_es_el_plano() {
        let b = puerto();
        let r = report(&b, &options("examples/puerto.json", None, None)).unwrap();
        assert_eq!(r.subject, "puerto-01");
        assert_eq!(r.shot, "puerto-01");
        assert_eq!(r.source, "scene");
        let con = Options {
            subject: Some("puerto-01/dron".into()),
            ..options("examples/puerto.json", None, None)
        };
        assert_eq!(report(&b, &con).unwrap().subject, "puerto-01/dron");
    }

    #[test]
    fn el_plano_original_tambien_se_explica() {
        let b = puerto();
        let r = report(&b, &options("examples/puerto.json", None, None)).unwrap();
        assert_eq!(r.end_cm, 200);
        assert!(!r.passed);
        let f = r.first_failure.as_ref().expect("primer fallo");
        assert_eq!(f.frame, 72);
        assert_eq!(f.reason, Some("occluded"));
    }
}
