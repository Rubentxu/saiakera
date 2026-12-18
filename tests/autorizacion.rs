//! SAI-033: simulador local persistente de autorización, reserva,
//! conciliación y cancelación, ejercitado con dos clientes (dos
//! instancias del almacén sobre el mismo directorio) y un
//! proveedor falso en proceso. Sin red ni cargos reales. Las
//! fechas se inyectan siempre (2026-12-18 dentro de la vigencia
//! declarada); ningún test lee el reloj. Los estados viven en
//! subdirectorios del worktree (`target/test-state-sai033/…`).
use saiakera::autorizacion::{
    AlmacenAutorizacion, Denegacion, EstadoOperacion, FONDOS_INSUFICIENTES, IdentidadIntencion,
    MaterialAutorizado, OPERACION_YA_CONFIRMADA, PERMISO_DENEGADO, RESPUESTA_INVALIDA,
    RespuestaProgramada, RespuestaProveedor, ResultadoEnvio, ResultadoProveedor, TipoAsiento,
    VIGENCIA_EXPIRADA, Vigencia, operacion_id_para,
};
use saiakera::presupuesto::{IdentidadCotizada, Importe, ResolucionCotizada};
use std::path::PathBuf;

const FECHA: &str = "2026-12-18";

fn importe(cantidad: u64) -> Importe {
    Importe {
        cantidad,
        unidad: "creditos".to_string(),
    }
}

fn hash_de(semilla: &str) -> String {
    blake3::hash(semilla.as_bytes()).to_hex().to_string()
}

fn intencion(trabajo_id: &str, cantidad: u64) -> IdentidadIntencion {
    IdentidadIntencion {
        trabajo_id: trabajo_id.to_string(),
        base_revision: "rev-0001".to_string(),
        identidad_cotizada: IdentidadCotizada {
            resolucion: ResolucionCotizada {
                ancho: 1920,
                alto: 1080,
            },
            prompt_id: format!("prompt-{trabajo_id}"),
            referencias: vec!["ref-a".to_string(), "ref-b".to_string()],
            calidad_final: "1080p".to_string(),
        },
        materiales: vec![MaterialAutorizado {
            identificador: "material-1".to_string(),
            blake3_hex: hash_de(&format!("material-{trabajo_id}")),
            tamano_bytes: 128,
        }],
        importe: importe(cantidad),
        cuenta_destino_id: "cuenta-destino-a".to_string(),
        vigencia: Vigencia {
            desde: "2026-12-01".to_string(),
            hasta: "2026-12-31".to_string(),
        },
        permiso_envio: true,
    }
}

/// Directorio de estado propio de cada test, bajo el worktree.
fn directorio(nombre: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target/test-state-sai033")
        .join(format!("{nombre}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn abrir(dir: &std::path::Path, tope: u64) -> AlmacenAutorizacion {
    AlmacenAutorizacion::abrir(dir.to_path_buf(), importe(tope)).expect("abrir el almacén")
}

fn assert_invariante(almacen: &AlmacenAutorizacion, tope: u64) {
    let libro = almacen.estado_actual().expect("leer el libro");
    assert!(
        libro.comprometido_cantidad() <= tope,
        "comprometido {} supera el tope {tope}",
        libro.comprometido_cantidad()
    );
    assert_eq!(
        almacen.comprometido().expect("comprometido").cantidad,
        libro.comprometido_cantidad()
    );
}

#[test]
fn ac1_saldo_20_dos_trabajos_de_12_solo_uno_reserva() {
    let dir = directorio("ac1");
    let cliente_a = abrir(&dir, 20);
    let cliente_b = abrir(&dir, 20);
    let trabajo_x = intencion("trabajo-x", 12);
    let trabajo_y = intencion("trabajo-y", 12);

    let reserva = cliente_a
        .autorizar("cliente-a", &trabajo_x, FECHA)
        .expect("A reserva X de 12 con saldo 20");
    assert!(reserva.creada);
    assert_eq!(reserva.comprometido, importe(12));
    assert_eq!(reserva.operacion.estado, EstadoOperacion::Reservada);
    assert_invariante(&cliente_b, 20);

    // B compite por otro trabajo distinto de 12: rechazado por tope,
    // sin tocar lo reservado por A.
    let rechazo = cliente_b
        .autorizar("cliente-b", &trabajo_y, FECHA)
        .expect_err("Y no cabe");
    assert_eq!(rechazo.code, FONDOS_INSUFICIENTES);
    assert_invariante(&cliente_a, 20);
    let libro = cliente_a.estado_actual().expect("libro");
    assert_eq!(libro.operaciones.len(), 1);
    assert_eq!(libro.comprometido_cantidad(), 12);
    assert!(
        libro
            .denegaciones
            .iter()
            .any(|d: &Denegacion| d.motivo == "fondos_insuficientes")
    );

    // Repetir la misma intención (mismo cliente u otro) devuelve la
    // operación existente: ni id nuevo ni segunda reserva.
    for (cliente, quien) in [(&cliente_a, "cliente-a"), (&cliente_b, "cliente-b")] {
        let repetida = cliente
            .autorizar(quien, &trabajo_x, FECHA)
            .expect("replay de X");
        assert!(!repetida.creada);
        assert_eq!(
            repetida.operacion.operacion_id,
            reserva.operacion.operacion_id
        );
        assert_eq!(repetida.comprometido, importe(12));
        assert_invariante(cliente, 20);
    }
    assert_eq!(
        cliente_b.estado_actual().expect("libro").operaciones.len(),
        1
    );
}

#[test]
fn ac2_timeout_persiste_tras_reinicio_y_concilia_una_sola_vez() {
    let dir = directorio("ac2");
    let mut proveedor = saiakera::autorizacion::ProveedorFalso::nuevo();
    proveedor.programar(RespuestaProgramada::TimeoutTrasEnvio);
    let operacion_id;
    {
        let almacen = abrir(&dir, 20);
        let reserva = almacen
            .autorizar("cliente-a", &intencion("trabajo-x", 12), FECHA)
            .expect("reservar X");
        operacion_id = reserva.operacion.operacion_id.clone();
        let envio = almacen
            .enviar("cliente-a", &operacion_id, FECHA, &mut proveedor)
            .expect("enviar con timeout");
        assert!(
            matches!(envio, ResultadoEnvio::Incierta(ref op) if op.estado == EstadoOperacion::EnviadaIncierta)
        );
        assert_eq!(proveedor.llamadas(), 1);
        assert_eq!(proveedor.envios().len(), 1);
        assert_invariante(&almacen, 20);
    }
    let bytes_antes = std::fs::read(abrir(&dir, 20).ruta_libro()).expect("leer estado");

    // Reinicio: nueva instancia sobre el mismo directorio. El
    // fichero no cambia al abrir y la operación incierta y su
    // reserva siguen idénticas.
    let almacen = abrir(&dir, 20);
    let bytes_despues = std::fs::read(almacen.ruta_libro()).expect("leer estado");
    assert_eq!(bytes_antes, bytes_despues);
    let libro = almacen.estado_actual().expect("libro tras reinicio");
    assert_eq!(libro.operaciones.len(), 1);
    let incierta = &libro.operaciones[0];
    assert_eq!(incierta.estado, EstadoOperacion::EnviadaIncierta);
    assert_eq!(incierta.importe_reservado, importe(12));
    assert_eq!(libro.comprometido_cantidad(), 12);

    // Incierta: ni reenvío (el doble no recibe otra llamada) ni
    // liberación por cancelar en silencio.
    proveedor.programar(RespuestaProgramada::Exito);
    let reenvio = almacen
        .enviar("cliente-b", &operacion_id, FECHA, &mut proveedor)
        .expect("reintento");
    assert!(matches!(reenvio, ResultadoEnvio::Incierta(_)));
    assert_eq!(proveedor.llamadas(), 1);
    assert_eq!(proveedor.envios().len(), 1);
    let cancel_incierta = almacen
        .cancelar("cliente-b", &operacion_id, FECHA, "me_arrepiento")
        .expect_err("cancelar lo incierto se deniega");
    assert_eq!(
        cancel_incierta.code,
        saiakera::autorizacion::ESTADO_INCIERTO
    );
    assert_eq!(
        almacen
            .estado_actual()
            .expect("libro")
            .comprometido_cantidad(),
        12
    );
    assert_invariante(&almacen, 20);

    // Respuesta tardía: concilia una sola vez. Repetirla es no-op:
    // el libro no cambia y el doble sigue en 1 llamada.
    let tardia = proveedor
        .respuesta_tardia(&operacion_id)
        .expect("respuesta tardía");
    let primera = almacen
        .conciliar("cliente-b", &operacion_id, &tardia, FECHA)
        .expect("conciliar");
    assert!(primera.aplicada);
    assert_eq!(primera.operacion.estado, EstadoOperacion::Confirmada);
    let tras_primera = almacen.estado_actual().expect("libro");
    let confirmaciones = tras_primera
        .asientos
        .iter()
        .filter(|a| a.tipo == TipoAsiento::Confirmacion && a.operacion_id == operacion_id)
        .count();
    assert_eq!(confirmaciones, 1);

    let duplicada = almacen
        .conciliar("cliente-a", &operacion_id, &tardia, FECHA)
        .expect("conciliar duplicada");
    assert!(!duplicada.aplicada);
    assert_eq!(duplicada.motivo, "respuesta_duplicada");
    assert_eq!(almacen.estado_actual().expect("libro"), tras_primera);
    assert_eq!(proveedor.llamadas(), 1);
    assert_eq!(proveedor.envios().len(), 1);
    assert_invariante(&almacen, 20);

    // Reenviar lo confirmado tampoco llama al doble, y cancelarlo se deniega.
    let ya = almacen
        .enviar("cliente-a", &operacion_id, FECHA, &mut proveedor)
        .expect("envío replay");
    assert!(matches!(ya, ResultadoEnvio::YaConfirmada(_)));
    assert_eq!(proveedor.llamadas(), 1);
    let cancel_confirmada = almacen
        .cancelar("cliente-a", &operacion_id, FECHA, "tarde")
        .expect_err("no cancelable");
    assert_eq!(
        cancel_confirmada.code,
        saiakera::autorizacion::ESTADO_NO_ENVIABLE
    );
    assert_eq!(almacen.comprometido().expect("comprometido"), importe(12));
}

#[test]
fn ac3_cinco_invalidaciones_exigen_nueva_autorizacion() {
    // Una causa por escenario: revisión, bytes, coste, cuenta, vigencia.
    type Mutacion = Box<dyn Fn(&mut IdentidadIntencion)>;
    let causas: Vec<(&str, Mutacion)> = vec![
        (
            "revision",
            Box::new(|i| i.base_revision = "rev-0002".to_string()),
        ),
        (
            "bytes",
            Box::new(|i| i.materiales[0].blake3_hex = hash_de("material-distinto")),
        ),
        ("coste", Box::new(|i| i.importe = importe(13))),
        (
            "cuenta",
            Box::new(|i| i.cuenta_destino_id = "cuenta-destino-b".to_string()),
        ),
        (
            "vigencia",
            Box::new(|i| i.vigencia.hasta = "2026-12-30".to_string()),
        ),
    ];
    for (nombre, mutar) in causas {
        let dir = directorio(&format!("ac3-{nombre}"));
        let almacen = abrir(&dir, 20);
        let base = intencion("trabajo-x", 12);
        let primera = almacen
            .autorizar("cliente-a", &base, FECHA)
            .expect("autorizar base");
        assert!(primera.creada, "{nombre}");
        let mut variante = base.clone();
        mutar(&mut variante);
        assert_ne!(
            operacion_id_para(&variante),
            operacion_id_para(&base),
            "{nombre}"
        );

        let segunda = almacen
            .autorizar("cliente-b", &variante, FECHA)
            .expect("nueva autorización");
        assert!(segunda.creada, "{nombre}");
        assert_ne!(
            segunda.operacion.operacion_id, primera.operacion.operacion_id,
            "{nombre}"
        );
        // La vieja no se reutiliza ni se actualiza: queda invalidada
        // y solo cuenta la nueva reserva.
        let libro = almacen.estado_actual().expect("libro");
        let vieja = libro
            .operaciones
            .iter()
            .find(|op| op.operacion_id == primera.operacion.operacion_id)
            .expect("la vieja sigue registrada");
        assert_eq!(vieja.estado, EstadoOperacion::Invalidada, "{nombre}");
        assert_eq!(
            libro.comprometido_cantidad(),
            variante.importe.cantidad,
            "{nombre}"
        );
        // Repetir la variante devuelve la nueva operación existente.
        let repetida = almacen
            .autorizar("cliente-a", &variante, FECHA)
            .expect("replay variante");
        assert!(!repetida.creada, "{nombre}");
        assert_eq!(
            repetida.operacion.operacion_id, segunda.operacion.operacion_id,
            "{nombre}"
        );
        assert_invariante(&almacen, 20);
    }
}

#[test]
fn ac3_vigencia_expirada_por_fecha_inyectada_no_reserva() {
    let dir = directorio("ac3-vigencia-fecha");
    let almacen = abrir(&dir, 20);
    let error = almacen
        .autorizar("cliente-a", &intencion("trabajo-x", 12), "2027-01-15")
        .expect_err("fecha tras el fin de vigencia");
    assert_eq!(error.code, VIGENCIA_EXPIRADA);
    let libro = almacen.estado_actual().expect("libro");
    assert!(libro.operaciones.is_empty());
    assert_eq!(libro.comprometido_cantidad(), 0);
    assert!(
        libro
            .denegaciones
            .iter()
            .any(|d| d.motivo == "vigencia_expirada")
    );
}

#[test]
fn ac3_sin_permiso_de_envio_no_transmite_nada() {
    let dir = directorio("ac3-sin-permiso");
    let almacen = abrir(&dir, 20);
    let mut sin_permiso = intencion("trabajo-x", 12);
    sin_permiso.permiso_envio = false;
    let reserva = almacen
        .autorizar("cliente-a", &sin_permiso, FECHA)
        .expect("reservar sin permiso");
    assert_eq!(reserva.operacion.estado, EstadoOperacion::Reservada);

    let mut proveedor = saiakera::autorizacion::ProveedorFalso::nuevo();
    proveedor.programar(RespuestaProgramada::Exito);
    let error = almacen
        .enviar(
            "cliente-a",
            &reserva.operacion.operacion_id,
            FECHA,
            &mut proveedor,
        )
        .expect_err("sin permiso no se envía");
    assert_eq!(error.code, PERMISO_DENEGADO);
    assert_eq!(proveedor.llamadas(), 0);
    assert!(proveedor.envios().is_empty());
    let libro = almacen.estado_actual().expect("libro");
    assert_eq!(libro.operaciones[0].estado, EstadoOperacion::Reservada);
    assert_eq!(libro.comprometido_cantidad(), 12);
    assert!(
        libro
            .denegaciones
            .iter()
            .any(|d| d.motivo == "sin_permiso_envio")
    );
    let informe = almacen.informe_publico().expect("informe");
    assert!(
        informe
            .denegaciones
            .iter()
            .any(|d| d.motivo == "sin_permiso_envio")
    );
    assert!(!informe.operaciones[0].permiso_envio);
}

#[test]
fn ac3_informe_omite_secretos_y_enmascara_la_cuenta() {
    let dir = directorio("ac3-secretos");
    let almacen = abrir(&dir, 20);
    let mut con_secreto = intencion("trabajo-x", 12);
    con_secreto.cuenta_destino_id = "cuenta-secreta-XYZ987".to_string();
    let reserva = almacen
        .autorizar("cliente-a", &con_secreto, FECHA)
        .expect("reservar");
    // Un motivo libre con aspecto de secreto tampoco puede salir.
    let otra = almacen
        .autorizar("cliente-a", &intencion("trabajo-y", 5), FECHA)
        .expect("reservar Y");
    almacen
        .cancelar(
            "cliente-a",
            &otra.operacion.operacion_id,
            FECHA,
            "motivo-secreto-ABC123",
        )
        .expect("cancelar Y");

    let informe = almacen.informe_publico().expect("informe");
    let texto = serde_json::to_string(&informe).expect("serializar informe");
    assert!(
        !texto.contains("cuenta-secreta-XYZ987"),
        "la cuenta no viaja en claro"
    );
    assert!(
        !texto.contains("motivo-secreto-ABC123"),
        "el motivo libre no viaja"
    );
    let publica = informe
        .operaciones
        .iter()
        .find(|op| op.operacion_id == reserva.operacion.operacion_id)
        .expect("operación en el informe");
    assert!(publica.cuenta_destino_ref.starts_with("opaca:"));
    assert_eq!(publica.cuenta_destino_ref.len(), "opaca:".len() + 8);
    // El libro local sí conserva la identidad (es el registro de la
    // autorización); el informe es la superficie que enmascara.
    let libro = almacen.estado_actual().expect("libro");
    assert_eq!(
        libro.operaciones[0].identidad.cuenta_destino_id,
        "cuenta-secreta-XYZ987"
    );
    assert!(
        serde_json::to_string(&libro)
            .expect("libro")
            .contains("motivo-secreto-ABC123")
    );
}

#[test]
fn cancelacion_explicita_libera_y_repetir_es_noop() {
    let dir = directorio("cancelar");
    let almacen = abrir(&dir, 20);
    let intento = intencion("trabajo-x", 12);
    let reserva = almacen
        .autorizar("cliente-a", &intento, FECHA)
        .expect("reservar");
    let cancelada = almacen
        .cancelar(
            "cliente-b",
            &reserva.operacion.operacion_id,
            FECHA,
            "ya_no_hace_falta",
        )
        .expect("cancelar");
    assert!(cancelada.aplicada);
    assert_eq!(cancelada.operacion.estado, EstadoOperacion::Cancelada);
    assert_eq!(almacen.comprometido().expect("comprometido"), importe(0));
    let tras_cancelar = almacen.estado_actual().expect("libro");

    // Cancelar dos veces: no-op declarado, libro intacto.
    let repetida = almacen
        .cancelar(
            "cliente-b",
            &reserva.operacion.operacion_id,
            FECHA,
            "ya_no_hace_falta",
        )
        .expect("re-cancelar");
    assert!(!repetida.aplicada);
    assert_eq!(almacen.estado_actual().expect("libro"), tras_cancelar);

    // Reautorizar la misma intención tras cancelar crea la generación 2.
    let nueva = almacen
        .autorizar("cliente-a", &intento, FECHA)
        .expect("reautorizar");
    assert!(nueva.creada);
    assert_eq!(
        nueva.operacion.operacion_id,
        format!("{}-g2", reserva.operacion.base_id)
    );
    assert_eq!(nueva.operacion.base_id, reserva.operacion.base_id);
    assert_eq!(almacen.comprometido().expect("comprometido"), importe(12));
    assert_invariante(&almacen, 20);
}

#[test]
fn entrelazado_dos_clientes_nunca_supera_el_tope() {
    let dir = directorio("entrelazado");
    let cliente_a = abrir(&dir, 20);
    let cliente_b = abrir(&dir, 20);
    let x = intencion("trabajo-x", 8);
    let y = intencion("trabajo-y", 8);
    let z = intencion("trabajo-z", 8);
    let w = intencion("trabajo-w", 5);

    cliente_a
        .autorizar("cliente-a", &x, FECHA)
        .expect("A reserva X");
    assert_invariante(&cliente_b, 20);
    let reserva_y = cliente_b
        .autorizar("cliente-b", &y, FECHA)
        .expect("B reserva Y");
    assert_invariante(&cliente_a, 20);
    assert!(cliente_a.autorizar("cliente-a", &z, FECHA).is_err());
    assert_invariante(&cliente_b, 20);
    cliente_b
        .cancelar(
            "cliente-b",
            &reserva_y.operacion.operacion_id,
            FECHA,
            "libero",
        )
        .expect("B cancela Y");
    assert_invariante(&cliente_a, 20);
    cliente_a
        .autorizar("cliente-a", &z, FECHA)
        .expect("A reserva Z tras liberar");
    assert_invariante(&cliente_b, 20);
    // 8 + 8 + 5 = 21 > 20: W se rechaza siempre.
    let error_w = cliente_b
        .autorizar("cliente-b", &w, FECHA)
        .expect_err("W no cabe");
    assert_eq!(error_w.code, FONDOS_INSUFICIENTES);
    assert_invariante(&cliente_a, 20);
    let libro = cliente_a.estado_actual().expect("libro");
    assert_eq!(libro.comprometido_cantidad(), 16);
    assert_eq!(libro.operaciones.len(), 3);
}

#[test]
fn rechazo_previo_del_doble_deja_la_reserva_reintentable() {
    let dir = directorio("rechazo-previo");
    let almacen = abrir(&dir, 20);
    let reserva = almacen
        .autorizar("cliente-a", &intencion("trabajo-x", 12), FECHA)
        .expect("reservar");
    let mut proveedor = saiakera::autorizacion::ProveedorFalso::nuevo();
    proveedor.programar(RespuestaProgramada::RechazoAntesDeAceptar);
    proveedor.programar(RespuestaProgramada::Exito);
    let primero = almacen
        .enviar(
            "cliente-a",
            &reserva.operacion.operacion_id,
            FECHA,
            &mut proveedor,
        )
        .expect("primer envío");
    assert!(matches!(
        primero,
        ResultadoEnvio::RechazadaAntesDeAceptar(_)
    ));
    assert_eq!(
        almacen.estado_actual().expect("libro").operaciones[0].estado,
        EstadoOperacion::Reservada
    );
    assert_eq!(proveedor.llamadas(), 1);
    assert!(proveedor.envios().is_empty());

    let segundo = almacen
        .enviar(
            "cliente-a",
            &reserva.operacion.operacion_id,
            FECHA,
            &mut proveedor,
        )
        .expect("reintento");
    assert!(matches!(segundo, ResultadoEnvio::Confirmada(_)));
    assert_eq!(proveedor.llamadas(), 2);
    assert_eq!(proveedor.envios().len(), 1);
    assert_invariante(&almacen, 20);
}

#[test]
fn conciliar_sin_envio_o_respuesta_ajena_se_rechaza() {
    let dir = directorio("conciliar-rechazos");
    let almacen = abrir(&dir, 20);
    let reserva = almacen
        .autorizar("cliente-a", &intencion("trabajo-x", 12), FECHA)
        .expect("reservar");
    let op = reserva.operacion.operacion_id.clone();
    let ajena = RespuestaProveedor {
        respuesta_id: "fake-otra-1".to_string(),
        operacion_id: "op-otra".to_string(),
        resultado: ResultadoProveedor::Confirmada,
    };
    let error_ajena = almacen
        .conciliar("cliente-a", &op, &ajena, FECHA)
        .expect_err("respuesta ajena");
    assert_eq!(error_ajena.code, RESPUESTA_INVALIDA);
    let propia = RespuestaProveedor {
        respuesta_id: "fake-x-1".to_string(),
        operacion_id: op.clone(),
        resultado: ResultadoProveedor::Confirmada,
    };
    let error_sin_envio = almacen
        .conciliar("cliente-a", &op, &propia, FECHA)
        .expect_err("sin envío");
    assert_eq!(
        error_sin_envio.code,
        saiakera::autorizacion::ESTADO_NO_ENVIABLE
    );
    assert_eq!(
        almacen.estado_actual().expect("libro").operaciones[0].estado,
        EstadoOperacion::Reservada
    );
}

#[test]
fn operacion_id_es_determinista_y_el_cambio_de_trabajo_confirmado_no_duplica() {
    let base = intencion("trabajo-x", 12);
    assert_eq!(operacion_id_para(&base), operacion_id_para(&base.clone()));
    let mut sin_permiso = base.clone();
    sin_permiso.permiso_envio = false;
    assert_eq!(operacion_id_para(&sin_permiso), operacion_id_para(&base));

    let dir = directorio("confirmado-no-duplica");
    let almacen = abrir(&dir, 20);
    let mut proveedor = saiakera::autorizacion::ProveedorFalso::nuevo();
    proveedor.programar(RespuestaProgramada::Exito);
    let reserva = almacen
        .autorizar("cliente-a", &base, FECHA)
        .expect("reservar");
    almacen
        .enviar(
            "cliente-a",
            &reserva.operacion.operacion_id,
            FECHA,
            &mut proveedor,
        )
        .expect("confirmar");
    let variante = intencion("trabajo-x", 5);
    let error = almacen
        .autorizar("cliente-b", &variante, FECHA)
        .expect_err("no duplica lo confirmado");
    assert_eq!(error.code, OPERACION_YA_CONFIRMADA);
    assert_eq!(almacen.comprometido().expect("comprometido"), importe(12));
}
