//! SAI-031: preparación local de peticiones contra el catálogo de
//! referencia sintético fechado. Datos sintéticos, sin red: el
//! módulo en pruebas no tiene camino de red, proceso ni escritura.
//!
//! El módulo se incluye por ruta porque en este incremento
//! `src/main.rs` no se toca (ola paralela SAI-027); el cableado CLI
//! queda pendiente tras integrar SAI-027 (criterio SAI-019).
#[path = "../src/peticion.rs"]
mod peticion;

use peticion::{
    Control, DuracionDeclarada, Modo, PoliticaFraccionario, RefAspecto, RefMovimiento, Resolucion,
    Ritmo, RolAspecto, Solicitud, Veredicto, catalogo_referencia, preparar,
};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn ritmo25() -> Ritmo {
    Ritmo {
        numerador: 25,
        denominador: 1,
    }
}

fn duracion(fotogramas: u64, ritmo: Ritmo) -> DuracionDeclarada {
    DuracionDeclarada { fotogramas, ritmo }
}

fn ref_mov(id: &str, fotogramas: u64) -> RefMovimiento {
    RefMovimiento {
        id: id.to_string(),
        duracion: duracion(fotogramas, ritmo25()),
    }
}

fn base(modo: Modo, fotogramas: u64) -> Solicitud {
    Solicitud {
        modo,
        fuente: duracion(fotogramas, ritmo25()),
        resolucion_objetivo: Resolucion {
            ancho: 1280,
            alto: 720,
        },
        referencias_movimiento: Vec::new(),
        referencias_aspecto: Vec::new(),
        fotograma_inicial: None,
        fotograma_final: None,
        controles_exigidos: Vec::new(),
        politica_fraccionario: PoliticaFraccionario::Conservar,
    }
}

fn nombres_perdidas(plan: &peticion::PlanPeticion) -> Vec<&str> {
    plan.perdidas_control
        .iter()
        .map(|p| p.nombre.as_str())
        .collect()
}

/// (a) Plan feliz multi-referencia: roles separados y pérdidas declaradas.
#[test]
fn plan_feliz_roles_separados_y_perdidas_declaradas() {
    let catalogo = catalogo_referencia().expect("catálogo de referencia válido");
    let mut solicitud = base(Modo::Referencia, 200);
    solicitud.referencias_movimiento = vec![ref_mov("guia-plano-1", 200)];
    solicitud.referencias_aspecto = vec![
        RefAspecto {
            id: "atmósfera".to_string(),
            rol: RolAspecto::Estilo,
        },
        RefAspecto {
            id: "sujeto-1".to_string(),
            rol: RolAspecto::Sujeto,
        },
    ];
    solicitud.fotograma_inicial = Some("F0000".to_string());
    solicitud.controles_exigidos = vec![Control::Camara];

    let plan = preparar(&catalogo, &solicitud, "2026-12-18").expect("preparación local");
    assert_eq!(plan.veredicto, Veredicto::Compatible);
    assert_eq!(plan.veredicto.nombre(), "compatible");
    assert_eq!(plan.schema, peticion::SCHEMA);
    assert_eq!(plan.catalogo_id, "happywan-ref-2026-12");
    assert_eq!(plan.catalogo_fecha, "2026-12-18");
    assert_eq!(plan.modo, Modo::Referencia);
    assert_eq!(plan.fotogramas_resultantes, 200);
    assert_eq!(plan.segundos_resultantes.numerador, 8);
    assert_eq!(plan.segundos_resultantes.denominador, 1);
    assert_eq!(plan.resolucion_objetivo.ancho, 1280);

    // Roles en campos separados: movimiento ≠ aspecto ≠ fotogramas.
    assert_eq!(plan.referencias_movimiento.len(), 1);
    assert_eq!(plan.referencias_movimiento[0].id, "guia-plano-1");
    assert_eq!(plan.referencias_aspecto.len(), 2);
    assert_eq!(plan.referencias_aspecto[0].rol, RolAspecto::Estilo);
    assert_eq!(plan.referencias_aspecto[1].rol, RolAspecto::Sujeto);
    assert_eq!(plan.fotograma_inicial.as_deref(), Some("F0000"));
    assert_eq!(plan.fotograma_final, None);

    // Pérdidas explícitas: en referencia no se garantizan aspecto ni
    // duración de fuente; cámara exigida sí está soportada.
    let perdidas = nombres_perdidas(&plan);
    assert!(perdidas.contains(&"aspecto"), "{perdidas:?}");
    assert!(perdidas.contains(&"duracion_fuente"), "{perdidas:?}");
    assert!(!perdidas.contains(&"camara"), "{perdidas:?}");

    // Presupuesto en unidades declaradas, sin proveedor concreto.
    assert_eq!(plan.presupuesto.referencias_movimiento, 1);
    assert_eq!(plan.presupuesto.referencias_aspecto, 2);
    assert_eq!(plan.presupuesto.peticiones_en_la_division, 1);
    assert_eq!(plan.efectos.cargas, 0);
    assert_eq!(plan.efectos.generaciones, 0);

    // El plan es un documento JSON local serializable.
    let json = serde_json::to_string(&plan).expect("serializar el plan");
    assert!(json.contains("\"compatible\""), "{json}");
    assert!(json.contains("\"estilo\""), "{json}");
    let relectura: peticion::PlanPeticion = serde_json::from_str(&json).expect("releer el plan");
    assert_eq!(relectura.veredicto, Veredicto::Compatible);
}

/// (b) 13 referencias de movimiento independientes: la combinación
/// única se rechaza y el plan ofrece la división por separado.
#[test]
fn trece_referencias_se_rechazan_y_se_ofrece_division() {
    let catalogo = catalogo_referencia().expect("catálogo de referencia válido");
    let mut solicitud = base(Modo::Referencia, 100);
    solicitud.referencias_movimiento = (1..=13)
        .map(|i| ref_mov(&format!("guia-{i:02}"), 100))
        .collect();

    let plan = preparar(&catalogo, &solicitud, "2026-12-18").expect("preparación local");
    assert_eq!(plan.veredicto, Veredicto::Incompatible);
    assert!(
        plan.motivos
            .iter()
            .any(|m| m.contains("13 referencias de movimiento")
                && m.contains("máximo del modo referencia es 3")),
        "{:?}",
        plan.motivos
    );
    let division = plan.division.as_ref().expect("división ofrecida");
    let tamanos: Vec<usize> = division
        .peticiones
        .iter()
        .map(|g| g.referencias_movimiento.len())
        .collect();
    assert_eq!(tamanos, vec![3, 3, 3, 3, 1]);
    assert_eq!(plan.presupuesto.peticiones_en_la_division, 5);
    // La división conserva el orden declarado, sin perder ninguna.
    let todas: Vec<&str> = division
        .peticiones
        .iter()
        .flat_map(|g| g.referencias_movimiento.iter().map(String::as_str))
        .collect();
    assert_eq!(todas.len(), 13);
    assert_eq!(todas[0], "guia-01");
    assert_eq!(todas[12], "guia-13");
}

/// (c) Una única guía de 40 s como referencia de movimiento cabe si
/// el resto de restricciones se cumplen; una de 61 s no.
#[test]
fn guia_unica_de_40s_cabe_y_la_de_61s_no() {
    let catalogo = catalogo_referencia().expect("catálogo de referencia válido");
    let mut solicitud = base(Modo::Referencia, 1000);
    solicitud.referencias_movimiento = vec![ref_mov("guia-40s", 1000)];
    solicitud.controles_exigidos = vec![Control::Camara, Control::Movimiento];

    let plan = preparar(&catalogo, &solicitud, "2026-12-18").expect("preparación local");
    assert_eq!(plan.veredicto, Veredicto::Compatible, "{:?}", plan.motivos);
    assert_eq!(plan.segundos_resultantes.numerador, 40);
    assert_eq!(plan.referencias_movimiento.len(), 1);

    let mut larga = solicitud.clone();
    larga.referencias_movimiento = vec![ref_mov("guia-61s", 1525)];
    let plan_larga = preparar(&catalogo, &larga, "2026-12-18").expect("preparación local");
    assert_eq!(plan_larga.veredicto, Veredicto::Incompatible);
    assert!(
        plan_larga
            .motivos
            .iter()
            .any(|m| m.contains("guia-61s") && m.contains("supera el máximo por referencia")),
        "{:?}",
        plan_larga.motivos
    );
}

/// (d) Plano fraccionario (24000/1001): política explícita de margen
/// y recorte con números de fotogramas antes y después.
#[test]
fn fraccionario_declara_recorte_ampliacion_y_rechazo() {
    let catalogo = catalogo_referencia().expect("catálogo de referencia válido");
    let ritmo = Ritmo {
        numerador: 24000,
        denominador: 1001,
    };
    // 240 fotogramas a 24000/1001 fps = 1001/100 s = 10,01 s.
    let mut solicitud = base(Modo::Referencia, 240);
    solicitud.fuente = duracion(240, ritmo);
    solicitud.referencias_movimiento = vec![RefMovimiento {
        id: "guia-fraccionaria".to_string(),
        duracion: duracion(240, ritmo),
    }];

    // Recortar al entero: 10 s -> floor(10 * 24000/1001) = 239 fotogramas.
    solicitud.politica_fraccionario = PoliticaFraccionario::RecortarAlEntero;
    let recorte = preparar(&catalogo, &solicitud, "2026-12-18").expect("preparación local");
    assert_eq!(
        recorte.veredicto,
        Veredicto::Compatible,
        "{:?}",
        recorte.motivos
    );
    let ajuste = &recorte.ajuste_fraccionario;
    assert!(!ajuste.ya_era_entera);
    assert_eq!(ajuste.fotogramas_antes, 240);
    assert_eq!(ajuste.fotogramas_despues, 239);
    assert_eq!(ajuste.diferencia_fotogramas, -1);
    assert_eq!(ajuste.segundos_antes.numerador, 1001);
    assert_eq!(ajuste.segundos_antes.denominador, 100);
    assert_eq!(ajuste.segundos_despues.numerador, 239239);
    assert_eq!(ajuste.segundos_despues.denominador, 24000);
    assert!(ajuste.descripcion.contains("239"), "{}", ajuste.descripcion);

    // Ampliar con margen de 5: techo 11 s -> ceil(11*24000/1001)=264, +5 = 269.
    solicitud.politica_fraccionario = PoliticaFraccionario::AmpliarConMargen {
        margen_fotogramas: 5,
    };
    let ampliado = preparar(&catalogo, &solicitud, "2026-12-18").expect("preparación local");
    assert_eq!(
        ampliado.veredicto,
        Veredicto::Compatible,
        "{:?}",
        ampliado.motivos
    );
    assert_eq!(ampliado.ajuste_fraccionario.fotogramas_despues, 269);
    assert_eq!(ampliado.ajuste_fraccionario.diferencia_fotogramas, 29);

    // Rechazar si fraccionario: incompatible con el motivo nombrado.
    solicitud.politica_fraccionario = PoliticaFraccionario::RechazarSiFraccionario;
    let rechazado = preparar(&catalogo, &solicitud, "2026-12-18").expect("preparación local");
    assert_eq!(rechazado.veredicto, Veredicto::Incompatible);
    assert!(
        rechazado
            .motivos
            .iter()
            .any(|m| m.contains("rechazar_si_fraccionario")),
        "{:?}",
        rechazado.motivos
    );

    // Conservar sin política ante segundos enteros exigidos: también
    // se rechaza, nunca se ajusta en silencio.
    solicitud.politica_fraccionario = PoliticaFraccionario::Conservar;
    let conservado = preparar(&catalogo, &solicitud, "2026-12-18").expect("preparación local");
    assert_eq!(conservado.veredicto, Veredicto::Incompatible);
    assert!(
        conservado
            .motivos
            .iter()
            .any(|m| m.contains("sin ajuste silencioso")),
        "{:?}",
        conservado.motivos
    );
}

/// (e) El modo edición conserva la duración exacta de la fuente,
/// mismo intervalo del reloj, aunque la fuente sea fraccionaria y
/// se declare una política de recorte.
#[test]
fn edicion_conserva_la_duracion_exacta() {
    let catalogo = catalogo_referencia().expect("catálogo de referencia válido");
    let ritmo = Ritmo {
        numerador: 24000,
        denominador: 1001,
    };
    let mut solicitud = base(Modo::Edicion, 240);
    solicitud.fuente = duracion(240, ritmo);
    solicitud.politica_fraccionario = PoliticaFraccionario::RecortarAlEntero;
    solicitud.controles_exigidos = vec![Control::DuracionFuente];

    let plan = preparar(&catalogo, &solicitud, "2026-12-18").expect("preparación local");
    assert_eq!(plan.veredicto, Veredicto::Compatible, "{:?}", plan.motivos);
    assert_eq!(plan.ajuste_fraccionario.fotogramas_antes, 240);
    assert_eq!(plan.ajuste_fraccionario.fotogramas_despues, 240);
    assert_eq!(plan.ajuste_fraccionario.diferencia_fotogramas, 0);
    assert_eq!(plan.segundos_resultantes, plan.segundos_fuente);
    assert_eq!(plan.segundos_resultantes.numerador, 1001);
    assert_eq!(plan.segundos_resultantes.denominador, 100);
    assert_eq!(
        plan.ajuste_fraccionario.politica,
        PoliticaFraccionario::Conservar
    );
    assert!(
        nombres_perdidas(&plan).contains(&"politica_fraccionario"),
        "{:?}",
        nombres_perdidas(&plan)
    );
}

/// (f) Catálogo desconocido o fuera de vigencia y control exigido
/// sin soporte: nunca compatible, siempre con el motivo nombrado.
#[test]
fn catalogo_desconocido_y_control_sin_soporte_no_anuncian_compatibilidad() {
    let catalogo = catalogo_referencia().expect("catálogo de referencia válido");
    let mut solicitud = base(Modo::Referencia, 200);
    solicitud.referencias_movimiento = vec![ref_mov("guia-1", 200)];

    // Identificador desconocido: los límites del dato se aplican para
    // diagnosticar, pero el veredicto nunca es compatible.
    let mut desconocido = catalogo.clone();
    desconocido.id = "catalogo-inventado-2099".to_string();
    let plan = preparar(&desconocido, &solicitud, "2026-12-18").expect("preparación local");
    assert_eq!(plan.veredicto, Veredicto::SinVerificar);
    assert_eq!(plan.estado_catalogo, peticion::EstadoCatalogo::Desconocido);
    assert!(
        plan.motivos.iter().any(|m| m.contains("desconocido")),
        "{:?}",
        plan.motivos
    );

    // Fecha de referencia fuera de la ventana de vigencia declarada.
    let plan_fuera = preparar(&catalogo, &solicitud, "2027-01-15").expect("preparación local");
    assert_eq!(plan_fuera.veredicto, Veredicto::SinVerificar);
    assert_eq!(
        plan_fuera.estado_catalogo,
        peticion::EstadoCatalogo::FueraDeVigencia
    );
    assert!(
        plan_fuera
            .motivos
            .iter()
            .any(|m| m.contains("fuera de vigencia")),
        "{:?}",
        plan_fuera.motivos
    );

    // Control exigido sin soporte en el modo: incompatible y la
    // pérdida queda nombrada entre las pérdidas de control.
    let mut texto = base(Modo::TextoAVideo, 125);
    texto.controles_exigidos = vec![Control::Camara];
    let plan_texto = preparar(&catalogo, &texto, "2026-12-18").expect("preparación local");
    assert_eq!(plan_texto.veredicto, Veredicto::Incompatible);
    assert!(
        plan_texto
            .motivos
            .iter()
            .any(|m| m.contains("«camara»") && m.contains("no tiene soporte")),
        "{:?}",
        plan_texto.motivos
    );
    assert!(nombres_perdidas(&plan_texto).contains(&"camara"));

    // Fotograma final pedido en un modo que no lo admite: incompatible.
    let mut imagen = base(Modo::ImagenAVideo, 125);
    imagen.fotograma_inicial = Some("F0000".to_string());
    imagen.fotograma_final = Some("F0124".to_string());
    let plan_imagen = preparar(&catalogo, &imagen, "2026-12-18").expect("preparación local");
    assert_eq!(plan_imagen.veredicto, Veredicto::Incompatible);
    assert!(
        plan_imagen
            .motivos
            .iter()
            .any(|m| m.contains("fotograma final")),
        "{:?}",
        plan_imagen.motivos
    );
    assert!(nombres_perdidas(&plan_imagen).contains(&"fotograma_final"));
}

/// El catálogo es un dato sustituible: con el mismo identificador
/// reconocido pero un límite mayor declarado en los datos, las 13
/// referencias dejan de rechazarse sin tocar código.
#[test]
fn el_catalogo_es_un_dato_sustituible_sin_tocar_codigo() {
    let mut catalogo = catalogo_referencia().expect("catálogo de referencia válido");
    for limite in catalogo.modos.iter_mut() {
        if limite.modo == Modo::Referencia {
            limite.max_referencias_movimiento = 13;
        }
    }
    let mut solicitud = base(Modo::Referencia, 100);
    solicitud.referencias_movimiento = (1..=13)
        .map(|i| ref_mov(&format!("guia-{i:02}"), 100))
        .collect();
    let plan = preparar(&catalogo, &solicitud, "2026-12-18").expect("preparación local");
    assert_eq!(plan.veredicto, Veredicto::Compatible, "{:?}", plan.motivos);
    assert!(plan.division.is_none());
}

fn arbol(base_dir: &Path, actual: &Path, salida: &mut BTreeSet<PathBuf>) {
    if let Ok(entradas) = std::fs::read_dir(actual) {
        for entrada in entradas.flatten() {
            let ruta = entrada.path();
            salida.insert(ruta.strip_prefix(base_dir).unwrap_or(&ruta).to_path_buf());
            if ruta.is_dir() {
                arbol(base_dir, &ruta, salida);
            }
        }
    }
}

/// (g) Cero cargas y cero generaciones, verificado por construcción:
/// el módulo no referencia red ni proceso ni escritura, el manifiesto
/// de dependencias no declara crate de red, y preparar un plan no
/// crea ningún fichero.
#[test]
fn cero_cargas_cero_generaciones_por_construccion() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let fuente = std::fs::read_to_string(manifest_dir.join("src/peticion.rs"))
        .expect("leer el módulo bajo prueba");
    for prohibido in [
        "std::net",
        "TcpStream",
        "UdpSocket",
        "reqwest",
        "ureq",
        "std::process",
        "process::Command",
        "fs::write",
        "File::create",
        "OpenOptions",
    ] {
        assert!(
            !fuente.contains(prohibido),
            "el módulo no debe referenciar {prohibido}"
        );
    }
    let manifiesto = std::fs::read_to_string(manifest_dir.join("Cargo.toml"))
        .expect("leer el manifiesto del paquete");
    for prohibido in ["reqwest", "ureq", "hyper", "tokio"] {
        assert!(
            !manifiesto.contains(prohibido),
            "sin dependencia de red: {prohibido}"
        );
    }

    let intercambio =
        std::env::temp_dir().join(format!("sai031-sin-efectos-{}", std::process::id()));
    std::fs::create_dir_all(&intercambio).expect("crear el directorio de observación");
    let antes: BTreeSet<PathBuf> = {
        let mut conjunto = BTreeSet::new();
        arbol(&intercambio, &intercambio, &mut conjunto);
        conjunto
    };

    let catalogo = catalogo_referencia().expect("catálogo de referencia válido");
    let mut solicitud = base(Modo::Referencia, 200);
    solicitud.referencias_movimiento = vec![ref_mov("guia-1", 200)];
    let plan = preparar(&catalogo, &solicitud, "2026-12-18").expect("preparación local");
    let _json = serde_json::to_string(&plan).expect("serializar sin escribir");
    assert_eq!(plan.efectos.cargas, 0);
    assert_eq!(plan.efectos.generaciones, 0);

    let despues: BTreeSet<PathBuf> = {
        let mut conjunto = BTreeSet::new();
        arbol(&intercambio, &intercambio, &mut conjunto);
        conjunto
    };
    assert_eq!(antes, despues, "preparar no debe crear ningún fichero");
    let _ = std::fs::remove_dir(&intercambio);
}

/// Los errores estructurales son `Err` con código estable; los
/// conflictos de compatibilidad son planes con veredicto.
#[test]
fn errores_estructurales_distintos_de_incompatibilidades() {
    let catalogo = catalogo_referencia().expect("catálogo de referencia válido");
    let mut solicitud = base(Modo::Referencia, 200);
    solicitud.referencias_movimiento = vec![ref_mov("repetida", 100), ref_mov("repetida", 100)];
    let error = preparar(&catalogo, &solicitud, "2026-12-18").expect_err("duplicada");
    assert_eq!(error.code, peticion::DUPLICATE_ID);

    let error_fecha = preparar(&catalogo, &base(Modo::Referencia, 200), "18/12/2026")
        .expect_err("fecha mal formada");
    assert_eq!(error_fecha.code, peticion::INVALID_ARGUMENT);

    // RolAspecto habla el vocabulario de SAI-029 sin traducirlo.
    assert_eq!(RolAspecto::desde_nombre("estilo"), Some(RolAspecto::Estilo));
    assert_eq!(RolAspecto::desde_nombre("escena"), Some(RolAspecto::Escena));
    assert_eq!(RolAspecto::desde_nombre("sujeto"), Some(RolAspecto::Sujeto));
    assert_eq!(RolAspecto::Estilo.nombre(), "estilo");
    assert_eq!(RolAspecto::desde_nombre("movimiento"), None);
}
