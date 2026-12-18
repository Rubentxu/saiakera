//! Consumidor externo (SAI-023): la biblioteca pública construye la
//! escena y la película, la CLI ya compilada las abre sin recompilar el
//! motor, las poses y los IDs coinciden entre la vía Rust y la JSON
//! declarada a mano, y el mismo error (escala o actor ausente) se
//! detecta desde ambos puntos de entrada con el mismo código estable.
use saiakera::film::{Clock, Film, FilmEvent, FilmRules, FrameRate, Shot};
use saiakera::modulos::{Camera, Ensamblaje, Form, Instance, ModoCamara, Road, resolver};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const IDS_PLATAFORMA: [&str; 3] = ["puente-a", "puente-b", "puente-c"];
const IDS_BALIZA: [&str; 3] = ["baliza-a", "baliza-b", "baliza-c"];
const IDS_CAMARA: [&str; 3] = ["camara-puente-a", "camara-puente-b", "camara-puente-c"];

fn instancia(
    id: &str,
    form: Form,
    size: Option<[f32; 3]>,
    radius: Option<f32>,
    pos: [f32; 3],
    padre: Option<&str>,
) -> Instance {
    Instance {
        id: id.to_string(),
        form,
        size,
        radius,
        position: pos,
        parent: padre.map(str::to_string),
        trayectoria: None,
    }
}

/// El módulo puente del consumidor, en tres posiciones con tamaño explícito.
fn ensamblaje() -> Ensamblaje {
    let mut instances = Vec::new();
    for (size, radio, pos) in [
        ([6.0, 0.6, 3.0], 0.11, [-6.0, -0.3, 0.0]),
        ([4.0, 0.5, 2.0], 0.14, [0.0, -0.25, 0.5]),
        ([8.0, 0.8, 4.0], 0.09, [6.0, -0.4, -0.5]),
    ] {
        let i = instances.len() / 2;
        instances.push(instancia(
            IDS_PLATAFORMA[i],
            Form::Box,
            Some(size),
            None,
            pos,
            None,
        ));
        instances.push(instancia(
            IDS_BALIZA[i],
            Form::Sphere,
            None,
            Some(radio),
            [0.0, size[1] * 0.5 + 0.9, size[2] * 0.5 - 0.5],
            Some(IDS_PLATAFORMA[i]),
        ));
    }
    Ensamblaje {
        version: 1,
        name: "puente-sai023".to_string(),
        road: Road {
            x_limits: [-9.0, 9.0],
            z_limits: [-1.5, 1.5],
        },
        camera: Camera {
            eye: [0.0, 3.0, 9.0],
            eye_end: Some([5.0, 3.5, 9.0]),
            target: [0.0, 0.5, 0.0],
            target_actor: Some("baliza-b".to_string()),
            fov_deg: 38.0,
            up: None,
            modo: ModoCamara::Seguimiento,
        },
        subject: "baliza-a".to_string(),
        instances,
    }
}

/// La película gemela: un plano por instancia, relojes explícitos.
fn pelicula() -> Film {
    Film {
        version: 1,
        film: "puente-sai023".to_string(),
        fps: 24,
        frame_rate: Some(FrameRate {
            numerator: 24000,
            denominator: 1001,
        }),
        shots: vec![
            Shot {
                id: IDS_CAMARA[0].to_string(),
                start: 0,
                end: 60,
                world_origin: 0,
                camera_end_cm: 200,
            },
            Shot {
                id: IDS_CAMARA[1].to_string(),
                start: 60,
                end: 120,
                world_origin: 30,
                camera_end_cm: 400,
            },
            Shot {
                id: IDS_CAMARA[2].to_string(),
                start: 120,
                end: 180,
                world_origin: 90,
                camera_end_cm: 550,
            },
        ],
        subject: "probe".to_string(),
        rules: Some(FilmRules {
            clock: Clock::World,
            keep_hidden_until: 24,
            max_visible_before_pct: 5,
            show_from: 72,
            min_visible_pct: 90,
            min_screen_pct: 3,
            note: None,
        }),
        events: vec![
            FilmEvent {
                id: "mundo-72".to_string(),
                clock: Clock::World,
                at: 72,
                subject: "probe".to_string(),
                shot: None,
                note: None,
            },
            FilmEvent {
                id: "montaje-60".to_string(),
                clock: Clock::Montage,
                at: 60,
                subject: "probe".to_string(),
                shot: Some(IDS_CAMARA[1].to_string()),
                note: None,
            },
        ],
        continuity: None,
    }
}

fn dir_temporal(nombre: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("saiakera-sai023-{nombre}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("crear el directorio temporal");
    dir
}

fn cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_saiakera"))
        .args(args)
        .output()
        .expect("ejecutar la CLI ya compilada")
}

fn json_de(salida: &Output) -> Value {
    let texto = String::from_utf8_lossy(&salida.stdout);
    serde_json::from_str(&texto).unwrap_or_else(|e| panic!("stdout no es JSON ({e}): {texto}"))
}

fn error_de(salida: &Output) -> Value {
    let texto = String::from_utf8_lossy(&salida.stderr);
    serde_json::from_str(&texto).unwrap_or_else(|e| panic!("stderr no es JSON ({e}): {texto}"))
}

fn cercano(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

#[test]
fn rust_construye_tres_instancias_y_la_pelicula_con_identidades_persistentes() {
    let escena = ensamblaje();
    escena.validate().expect("la escena del consumidor valida");
    assert_eq!(escena.instances.len(), 6);
    let resueltas = resolver(&escena);
    for (i, plataforma) in IDS_PLATAFORMA.iter().enumerate() {
        let p = resueltas
            .iter()
            .find(|r| r.id == *plataforma)
            .expect("plataforma");
        assert_eq!(p.size, escena.instances[2 * i].size);
        assert_eq!(p.world.to_array(), escena.instances[2 * i].position);
        let b = resueltas
            .iter()
            .find(|r| r.id == IDS_BALIZA[i])
            .expect("baliza");
        assert_eq!(b.parent.as_deref(), Some(*plataforma));
        // La baliza conserva su desplazamiento relativo sobre la plataforma.
        let local = escena.instances[2 * i + 1].position;
        let esperado = [
            p.world.x + local[0],
            p.world.y + local[1],
            p.world.z + local[2],
        ];
        assert_eq!(b.world.to_array(), esperado);
    }
    let pelicula = pelicula();
    pelicula
        .validate()
        .expect("la película del consumidor valida");
    let ids: Vec<&str> = pelicula.shots.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, IDS_CAMARA);
    // Round-trip serializar→parsear: misma revisión e IDs de cámara.
    let texto = serde_json::to_string(&pelicula).expect("serializar");
    let releida: Film = serde_json::from_str(&texto).expect("reparsear");
    assert_eq!(releida.revision(), pelicula.revision());
    // Consultas en Rust en dos instantes del plano central.
    let inicio = pelicula.query(60).expect("inicio del plano B");
    assert_eq!(
        (inicio.shot.as_str(), inicio.local_frame, inicio.world_frame),
        ("camara-puente-b", 0, 30)
    );
    let mitad = pelicula.query(90).expect("mitad del plano B");
    assert_eq!(
        (mitad.shot.as_str(), mitad.local_frame, mitad.world_frame),
        ("camara-puente-b", 30, 60)
    );
}

#[test]
fn la_cli_ya_compilada_abre_lo_emitido_y_la_version_declarada_a_mano() {
    let dir = dir_temporal("apertura");
    let escena_txt = dir.join("escena.json");
    let pelicula_txt = dir.join("pelicula.json");
    fs::write(
        &escena_txt,
        serde_json::to_string_pretty(&ensamblaje()).unwrap(),
    )
    .unwrap();
    fs::write(
        &pelicula_txt,
        serde_json::to_string_pretty(&pelicula()).unwrap(),
    )
    .unwrap();
    let pelicula = pelicula();
    // `film` sobre lo emitido desde Rust: mismos IDs de cámara.
    let salida = cli(&["film", pelicula_txt.to_str().unwrap()]);
    assert!(salida.status.success(), "film debe abrir lo emitido");
    let informe = json_de(&salida);
    let ids: Vec<&str> = informe["shots"]
        .as_array()
        .expect("shots")
        .iter()
        .filter_map(|s| s["id"].as_str())
        .collect();
    assert_eq!(ids, IDS_CAMARA);
    // `frame` en inicio y mitad del plano instanciado B: misma pose,
    // mismo fotograma local/mundo y misma medida que la vía Rust y que
    // la versión JSON equivalente declarada a mano.
    let mano = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/sai023-puente-film.json");
    for (fotograma, local, mundo) in [(60_u32, 0_u32, 30_u32), (90, 30, 60)] {
        let texto_f = fotograma.to_string();
        let rust = pelicula.query(fotograma).unwrap();
        for ruta in [&pelicula_txt, &mano] {
            let salida = cli(&["frame", ruta.to_str().unwrap(), &texto_f]);
            assert!(salida.status.success(), "frame debe abrir {ruta:?}");
            let marco = json_de(&salida);
            assert_eq!(marco["shot"], "camara-puente-b");
            assert_eq!(marco["local_frame"], local);
            assert_eq!(marco["world_frame"], mundo);
            assert_eq!(marco["camera_end_cm"], 400);
            assert!(cercano(
                marco["eye"]["x"].as_f64().unwrap(),
                f64::from(rust.eye.x)
            ));
            assert!(cercano(
                marco["eye"]["y"].as_f64().unwrap(),
                f64::from(rust.eye.y)
            ));
            assert!(cercano(
                marco["eye"]["z"].as_f64().unwrap(),
                f64::from(rust.eye.z)
            ));
            assert!(cercano(
                marco["probe"]["x"].as_f64().unwrap(),
                f64::from(rust.probe.x)
            ));
            assert!(cercano(
                marco["probe"]["y"].as_f64().unwrap(),
                f64::from(rust.probe.y)
            ));
            assert!(cercano(
                marco["probe"]["z"].as_f64().unwrap(),
                f64::from(rust.probe.z)
            ));
            assert_eq!(
                marco["measurement"]["isolated_px"],
                rust.measurement.isolated_px
            );
            assert_eq!(
                marco["measurement"]["visible_px"],
                rust.measurement.visible_px
            );
        }
    }
    // `modulos` sobre la escena emitida: mismos IDs y poses en el mundo.
    let salida = cli(&["modulos", escena_txt.to_str().unwrap()]);
    let informe = json_de(&salida);
    assert_eq!(informe["camera"]["target_actor"], "baliza-b");
    let resueltas = resolver(&ensamblaje());
    let en_informe = informe["instances"].as_array().expect("instances");
    assert_eq!(en_informe.len(), resueltas.len());
    for r in &resueltas {
        let m = en_informe
            .iter()
            .find(|v| v["id"] == r.id)
            .unwrap_or_else(|| panic!("sin instancia {} en el informe", r.id));
        assert!(cercano(
            m["world"][0].as_f64().unwrap(),
            f64::from(r.world.x)
        ));
        assert!(cercano(
            m["world"][1].as_f64().unwrap(),
            f64::from(r.world.y)
        ));
        assert!(cercano(
            m["world"][2].as_f64().unwrap(),
            f64::from(r.world.z)
        ));
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn errores_gemelos_de_escala_y_actor_ausente_en_rust_y_en_cli() {
    let dir = dir_temporal("errores");
    // Escala inválida: el puente central declara un lado a cero.
    let mut escena_escala = ensamblaje();
    escena_escala.instances[2].size = Some([4.0, 0.0, 2.0]);
    let error_rust = escena_escala.validate().expect_err("escala a cero en Rust");
    assert_eq!(error_rust.code, saiakera::modulos::INVALID_DIMENSION);
    let ruta = dir.join("error-escala.json");
    fs::write(&ruta, serde_json::to_string(&escena_escala).unwrap()).unwrap();
    let salida = cli(&["modulos", ruta.to_str().unwrap()]);
    assert_eq!(salida.status.code(), Some(1));
    assert_eq!(error_de(&salida)["error"]["code"], error_rust.code);
    assert_eq!(
        error_de(&salida)["error"]["path"],
        error_rust.path.as_deref().unwrap_or_default()
    );
    // Actor ausente: la cámara sigue a una baliza inexistente.
    let mut escena_actor = ensamblaje();
    escena_actor.camera.target_actor = Some("baliza-inexistente".to_string());
    let error_rust = escena_actor.validate().expect_err("actor ausente en Rust");
    assert_eq!(error_rust.code, saiakera::modulos::UNKNOWN_INSTANCE);
    let ruta = dir.join("error-actor.json");
    fs::write(&ruta, serde_json::to_string(&escena_actor).unwrap()).unwrap();
    let salida = cli(&["modulos", ruta.to_str().unwrap()]);
    assert_eq!(salida.status.code(), Some(1));
    assert_eq!(error_de(&salida)["error"]["code"], error_rust.code);
    // Actor ausente en la película: el acontecimiento acota un plano
    // inexistente; el código estable es el de referencia desconocida.
    let mut pelicula_error = pelicula();
    pelicula_error.events[1].shot = Some("camara-inexistente".to_string());
    let error_rust = pelicula_error
        .validate()
        .expect_err("plano ausente en Rust");
    assert_eq!(error_rust.code, saiakera::film::UNKNOWN_REFERENCE);
    let ruta = dir.join("error-film.json");
    fs::write(&ruta, serde_json::to_string(&pelicula_error).unwrap()).unwrap();
    let salida = cli(&["film", ruta.to_str().unwrap()]);
    assert_eq!(salida.status.code(), Some(1));
    assert_eq!(error_de(&salida)["error"]["code"], error_rust.code);
    let _ = fs::remove_dir_all(&dir);
}
