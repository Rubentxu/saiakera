//! Ejercicio de SAI-032: comparador local de presupuestos
//! importados o simulados, sin red ni cuentas.
//!
//! Fixture simulada: 40 (borrador) + 12 (parcial de 3 s) = 52
//! frente a 40 + 160 (pasada completa) = 200, en `creditos`.
//! La fecha de evaluación se fija siempre aquí (2026-12-18 dentro
//! de la vigencia de la fixture); ningún test lee el reloj.
use saiakera::presupuesto::{
    Concepto, Escenario, IdentidadCotizada, Importe, OfertaPresupuesto, ResolucionCotizada,
    SolicitudComparacion, TipoAlternativa, cargar_oferta, comparar, oferta_desde_str,
    oferta_simulada,
};
use std::path::PathBuf;

const FECHA: &str = "2026-12-18";

fn importe(cantidad: u64) -> Importe {
    Importe {
        cantidad,
        unidad: "creditos".to_string(),
    }
}

fn identidad_actual() -> IdentidadCotizada {
    IdentidadCotizada {
        resolucion: ResolucionCotizada {
            ancho: 1920,
            alto: 1080,
        },
        prompt_id: "prompt-paso-v1".to_string(),
        referencias: vec![
            "guia-movimiento-paso".to_string(),
            "aspecto-puerto-escena".to_string(),
        ],
        calidad_final: "1080p".to_string(),
    }
}

fn solicitud_base() -> SolicitudComparacion {
    SolicitudComparacion {
        trabajo_id: "paso-sustituir-plano".to_string(),
        secuencia_id: "paso".to_string(),
        plano_id: "S08".to_string(),
        sustitucion_segundos: 3,
        identidad_actual: identidad_actual(),
        gasto_previo: importe(40),
        reservado: importe(0),
        limite_total: None,
        escenario_elegido: Escenario::PasadaCompleta,
    }
}

fn informe_base() -> saiakera::presupuesto::InformeComparacion {
    comparar(&oferta_simulada().unwrap(), &solicitud_base(), FECHA).unwrap()
}

fn linea_mut(
    oferta: &mut OfertaPresupuesto,
    concepto: Concepto,
) -> &mut saiakera::presupuesto::LineaOferta {
    oferta
        .lineas
        .iter_mut()
        .find(|l| l.concepto == concepto)
        .unwrap()
}

fn codigos(informe: &saiakera::presupuesto::InformeComparacion) -> Vec<String> {
    informe
        .motivos_invalidacion
        .iter()
        .map(|m| m.codigo.clone())
        .collect()
}

/// AC1 + AC2: 40 + 12 = 52 frente a 40 + 160 = 200, con el 40
/// compartido como gasto previo y el máximo adicional separado.
#[test]
fn simulada_52_frente_a_200_con_desglose() {
    let informe = informe_base();
    assert!(informe.oferta_valida);
    assert!(informe.motivos_invalidacion.is_empty());
    assert!(!informe.requiere_oferta_nueva);
    assert!(informe.es_simulado);
    assert_eq!(informe.oferta_id, "oferta-simulada-paso-2026-12");

    let parcial = &informe.escenario_borrador_parcial;
    assert!(parcial.comparable);
    assert_eq!(parcial.gasto_previo, importe(40));
    assert_eq!(parcial.reservado, importe(0));
    assert_eq!(parcial.maximo_adicional, Some(importe(12)));
    assert_eq!(parcial.total, Some(importe(52)));
    assert!(parcial.total_minimo_conocido.is_none());
    assert_eq!(parcial.calidad_final.as_deref(), Some("480p"));
    assert_eq!(
        parcial.descripcion,
        "40 creditos (gasto previo) + 0 creditos (reservado) + 12 creditos (sustitución parcial de 3 s; cotización) = 52 creditos"
    );

    let completa = &informe.escenario_pasada_completa;
    assert!(completa.comparable);
    assert_eq!(completa.gasto_previo, importe(40));
    assert_eq!(completa.reservado, importe(0));
    assert_eq!(completa.maximo_adicional, Some(importe(160)));
    assert_eq!(completa.total, Some(importe(200)));
    assert_eq!(completa.calidad_final.as_deref(), Some("1080p"));

    let diferencia = informe
        .diferencia_entre_maximos_adicionales
        .as_ref()
        .unwrap();
    assert_eq!(diferencia.borrador_parcial, importe(12));
    assert_eq!(diferencia.pasada_completa, importe(160));
    assert_eq!(diferencia.diferencia_completa_menos_parcial, 148);
    assert_eq!(diferencia.unidad, "creditos");
}

/// AC1: las calidades finales difieren (480p frente a 1080p) y el
/// informe lo advierte nombrando ambas; si coinciden, no hay aviso.
#[test]
fn aviso_de_calidades_solo_cuando_difieren() {
    let informe = informe_base();
    let aviso = informe.aviso_calidades.as_ref().unwrap();
    assert_eq!(
        aviso.calidad_final_borrador_parcial.as_deref(),
        Some("480p")
    );
    assert_eq!(
        aviso.calidad_final_pasada_completa.as_deref(),
        Some("1080p")
    );
    assert!(aviso.mensaje.contains("480p") && aviso.mensaje.contains("1080p"));

    let mut oferta = oferta_simulada().unwrap();
    linea_mut(&mut oferta, Concepto::SustitucionParcial).calidad_final = Some("1080p".to_string());
    let informe = comparar(&oferta, &solicitud_base(), FECHA).unwrap();
    assert!(informe.aviso_calidades.is_none());
    let json = serde_json::to_string(&informe).unwrap();
    assert!(!json.contains("aviso_calidades"), "{json}");
}

/// AC2: lo reservado se desglosa en ambos totales, nunca se funde
/// con el gasto previo ni con el máximo adicional.
#[test]
fn reservado_se_desglosa_en_ambos_scenarios() {
    let mut solicitud = solicitud_base();
    solicitud.reservado = importe(5);
    let informe = comparar(&oferta_simulada().unwrap(), &solicitud, FECHA).unwrap();
    assert_eq!(informe.escenario_borrador_parcial.reservado, importe(5));
    assert_eq!(informe.escenario_borrador_parcial.total, Some(importe(57)));
    assert_eq!(informe.escenario_pasada_completa.total, Some(importe(205)));
    assert_eq!(
        informe.escenario_pasada_completa.maximo_adicional,
        Some(importe(160))
    );
}

/// AC2: una línea sin cotizar jamás vale cero: el total queda como
/// suelo «al menos» y el escenario, no comparable, con la línea
/// nombrada.
#[test]
fn sin_cotizar_nunca_es_cero() {
    let mut oferta = oferta_simulada().unwrap();
    linea_mut(&mut oferta, Concepto::SustitucionParcial).importe = None;
    let informe = comparar(&oferta, &solicitud_base(), FECHA).unwrap();
    let parcial = &informe.escenario_borrador_parcial;
    assert!(!parcial.comparable);
    assert!(parcial.maximo_adicional.is_none());
    assert!(parcial.total.is_none());
    assert_eq!(parcial.total_minimo_conocido, Some(importe(40)));
    assert_eq!(parcial.lineas_sin_cotizar.len(), 1);
    assert_eq!(
        parcial.lineas_sin_cotizar[0].concepto,
        "sustitucion_parcial"
    );
    assert!(parcial.descripcion.contains("al menos 40 creditos"));
    // El otro escenario sí se cierra y la diferencia ya no existe.
    assert_eq!(informe.escenario_pasada_completa.total, Some(importe(200)));
    assert!(informe.diferencia_entre_maximos_adicionales.is_none());

    // Línea ausente por completo: mismo trato, concepto nombrado.
    let mut oferta = oferta_simulada().unwrap();
    oferta
        .lineas
        .retain(|l| l.concepto != Concepto::PasadaCompleta);
    let informe = comparar(&oferta, &solicitud_base(), FECHA).unwrap();
    let completa = &informe.escenario_pasada_completa;
    assert!(!completa.comparable);
    assert_eq!(completa.lineas_sin_cotizar[0].concepto, "pasada_completa");
    assert_eq!(informe.escenario_borrador_parcial.total, Some(importe(52)));
}

/// AC3: invalidación por resolución, prompt, referencias, calidad,
/// trabajo y caducidad, cada una con su motivo exacto y sin
/// reutilizar importes.
#[test]
fn invalidacion_por_cada_causa_con_motivo_exacto() {
    type Caso = (
        &'static str,
        Box<dyn Fn(&mut SolicitudComparacion) -> String>,
    );
    let casos: Vec<Caso> = vec![
        (
            "resolucion_distinta",
            Box::new(|s| {
                s.identidad_actual.resolucion = ResolucionCotizada {
                    ancho: 1280,
                    alto: 720,
                };
                FECHA.to_string()
            }),
        ),
        (
            "prompt_distinto",
            Box::new(|s| {
                s.identidad_actual.prompt_id = "prompt-paso-v2".to_string();
                FECHA.to_string()
            }),
        ),
        (
            "referencias_distintas",
            Box::new(|s| {
                s.identidad_actual.referencias = vec!["guia-movimiento-paso".to_string()];
                FECHA.to_string()
            }),
        ),
        (
            "calidad_distinta",
            Box::new(|s| {
                s.identidad_actual.calidad_final = "720p".to_string();
                FECHA.to_string()
            }),
        ),
        (
            "trabajo_distinto",
            Box::new(|s| {
                s.trabajo_id = "otro-trabajo".to_string();
                FECHA.to_string()
            }),
        ),
        ("oferta_caducada", Box::new(|_s| "2027-01-15".to_string())),
        (
            "oferta_aun_no_vigente",
            Box::new(|_s| "2026-11-01".to_string()),
        ),
    ];
    for (codigo, aplicar) in casos {
        let mut solicitud = solicitud_base();
        let oferta = oferta_simulada().unwrap();
        let fecha = aplicar(&mut solicitud);
        let informe = comparar(&oferta, &solicitud, &fecha).unwrap();
        assert!(!informe.oferta_valida, "{codigo}");
        assert!(informe.requiere_oferta_nueva, "{codigo}");
        assert!(
            codigos(&informe).contains(&codigo.to_string()),
            "{codigo}: {:?}",
            codigos(&informe)
        );
        // Ningún importe cotizado se reutiliza tras invalidar.
        assert!(
            informe.escenario_borrador_parcial.total.is_none(),
            "{codigo}"
        );
        assert!(
            informe.escenario_pasada_completa.total.is_none(),
            "{codigo}"
        );
        assert!(!informe.escenario_borrador_parcial.comparable, "{codigo}");
        assert!(informe.aviso_limite.is_none(), "{codigo}");
        assert!(informe.alternativa_local.is_none(), "{codigo}");
    }
    // El motivo de resolución nombra ambos lados.
    let mut solicitud = solicitud_base();
    solicitud.identidad_actual.resolucion = ResolucionCotizada {
        ancho: 1280,
        alto: 720,
    };
    let informe = comparar(&oferta_simulada().unwrap(), &solicitud, FECHA).unwrap();
    let mensaje = &informe.motivos_invalidacion[0].mensaje;
    assert!(
        mensaje.contains("1920x1080") && mensaje.contains("1280x720"),
        "{mensaje}"
    );
}

/// AC3: límite justo (el total lo iguala) no genera exceso ni
/// alternativa.
#[test]
fn limite_justo_no_genera_exceso() {
    let mut solicitud = solicitud_base();
    solicitud.limite_total = Some(importe(200));
    let informe = comparar(&oferta_simulada().unwrap(), &solicitud, FECHA).unwrap();
    assert!(informe.aviso_limite.is_none());
    assert!(informe.alternativa_local.is_none());
}

/// AC3: límite insuficiente muestra el exceso exacto y ofrece la
/// alternativa local ya cotizada (parcial, total 52 desglosado).
#[test]
fn limite_insuficiente_exceso_y_alternativa_parcial() {
    let mut solicitud = solicitud_base();
    solicitud.limite_total = Some(importe(150));
    let informe = comparar(&oferta_simulada().unwrap(), &solicitud, FECHA).unwrap();
    let aviso = informe.aviso_limite.as_ref().unwrap();
    assert_eq!(aviso.escenario_elegido, Escenario::PasadaCompleta);
    assert_eq!(aviso.total_escenario_elegido, importe(200));
    assert_eq!(aviso.limite, importe(150));
    assert_eq!(aviso.exceso, importe(50));
    assert!(aviso.mensaje.contains("50 creditos"));

    let alternativa = informe.alternativa_local.as_ref().unwrap();
    assert_eq!(alternativa.tipo, TipoAlternativa::SustitucionParcial);
    assert_eq!(alternativa.tipo.nombre(), "sustitucion_parcial");
    assert_eq!(alternativa.gasto_previo, importe(40));
    assert_eq!(alternativa.reservado, importe(0));
    assert_eq!(alternativa.maximo_adicional, importe(12));
    assert_eq!(alternativa.total, importe(52));
    assert!(alternativa.dentro_del_limite);
    assert_eq!(alternativa.calidad_final.as_deref(), Some("480p"));
}

/// AC3: si ni la parcial cabe en el límite, la alternativa local es
/// quedarse en el borrador, sin gasto nuevo.
#[test]
fn limite_bajo_alternativa_quedarse_en_el_borrador() {
    let mut solicitud = solicitud_base();
    solicitud.limite_total = Some(importe(40));
    let informe = comparar(&oferta_simulada().unwrap(), &solicitud, FECHA).unwrap();
    assert_eq!(informe.aviso_limite.as_ref().unwrap().exceso, importe(160));
    let alternativa = informe.alternativa_local.as_ref().unwrap();
    assert_eq!(alternativa.tipo, TipoAlternativa::QuedarseEnElBorrador);
    assert_eq!(alternativa.maximo_adicional, importe(0));
    assert_eq!(alternativa.total, importe(40));
    assert!(alternativa.dentro_del_limite);
    assert_eq!(alternativa.calidad_final.as_deref(), Some("480p"));

    // Elegida la parcial con límite 50: exceso 2 y misma salida.
    let mut solicitud = solicitud_base();
    solicitud.escenario_elegido = Escenario::BorradorParcial;
    solicitud.limite_total = Some(importe(50));
    let informe = comparar(&oferta_simulada().unwrap(), &solicitud, FECHA).unwrap();
    assert_eq!(informe.aviso_limite.as_ref().unwrap().exceso, importe(2));
    assert_eq!(
        informe.alternativa_local.as_ref().unwrap().tipo,
        TipoAlternativa::QuedarseEnElBorrador
    );
}

/// AC2 (f): ninguna salida presenta la cotización como cargo; los
/// nombres de campo lo impiden y el JSON serializado tampoco
/// contiene esas palabras.
#[test]
fn ninguna_salida_presenta_la_cotizacion_como_cargo() {
    let mut solicitud = solicitud_base();
    solicitud.limite_total = Some(importe(150));
    let informe = comparar(&oferta_simulada().unwrap(), &solicitud, FECHA).unwrap();
    let json = serde_json::to_string_pretty(&informe).unwrap();
    for palabra in ["cobrado", "pagado", "\"cargo\""] {
        assert!(
            !json.contains(palabra),
            "el informe contiene «{palabra}»:\n{json}"
        );
    }
    assert_eq!(informe.naturaleza.nombre(), "cotizacion");
    assert!(json.contains("\"naturaleza\": \"cotizacion\""));
    assert!(json.contains("\"es_simulado\": true"));
    assert!(json.contains("\"unidad\": \"creditos\""));
}

/// AC2: mezclar unidades al sumar es un error explícito con código
/// estable, tanto en el reservado como en el límite.
#[test]
fn unidades_mezcladas_es_error_explicito() {
    let mut solicitud = solicitud_base();
    solicitud.reservado = Importe {
        cantidad: 5,
        unidad: "euros".to_string(),
    };
    let error = comparar(&oferta_simulada().unwrap(), &solicitud, FECHA).unwrap_err();
    assert_eq!(error.code, "unidades_mezcladas");

    let mut solicitud = solicitud_base();
    solicitud.limite_total = Some(Importe {
        cantidad: 150,
        unidad: "euros".to_string(),
    });
    let error = comparar(&oferta_simulada().unwrap(), &solicitud, FECHA).unwrap_err();
    assert_eq!(error.code, "unidades_mezcladas");
}

/// Un importe sin unidad exacta no es utilizable, y la fecha de
/// evaluación debe tener forma de fecha.
#[test]
fn importe_sin_unidad_y_fecha_invalida_son_error() {
    let mut solicitud = solicitud_base();
    solicitud.gasto_previo = Importe {
        cantidad: 40,
        unidad: String::new(),
    };
    let error = comparar(&oferta_simulada().unwrap(), &solicitud, FECHA).unwrap_err();
    assert_eq!(error.code, "invalid_argument");
    assert_eq!(error.path.as_deref(), Some("gasto_previo.unidad"));

    let error = comparar(&oferta_simulada().unwrap(), &solicitud_base(), "18/12/2026").unwrap_err();
    assert_eq!(error.code, "invalid_argument");
    assert_eq!(error.path.as_deref(), Some("fecha_evaluacion"));
}

/// Vías de entrada: texto JSON y fichero local; un esquema ajeno o
/// un fichero ausente son errores de oferta, nunca un informe.
#[test]
fn oferta_desde_texto_y_desde_fichero() {
    let desde_texto = oferta_desde_str(saiakera::presupuesto::OFERTA_SIMULADA_JSON).unwrap();
    assert_eq!(desde_texto.oferta_id, "oferta-simulada-paso-2026-12");
    assert_eq!(desde_texto.origen.nombre(), "simulado");

    let ruta: PathBuf = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/presupuesto-simulado-40-160-12.json");
    let desde_fichero = cargar_oferta(&ruta).unwrap();
    assert_eq!(desde_fichero, desde_texto);

    let ausente = ruta.with_file_name("no-existe-sai032.json");
    let error = cargar_oferta(&ausente).unwrap_err();
    assert_eq!(error.code, "invalid_oferta");

    let error = oferta_desde_str("{\"schema\": \"otra.cosa.v9\"}").unwrap_err();
    assert_eq!(error.code, "invalid_oferta");
    let error = oferta_desde_str("no es json").unwrap_err();
    assert_eq!(error.code, "invalid_oferta");
}

/// Imprime el informe simulado completo para lectura humana en la
/// evidencia de la ejecución (salida de test con --nocapture).
#[test]
fn mostrar_informe_simulado() {
    let json = serde_json::to_string_pretty(&informe_base()).unwrap();
    println!("{json}");
}
