//! Consumidor externo de Saiakera (SAI-023): construye una escena
//! procedural desde Rust y la abre en la CLI sin recompilar el motor.
//!
//! Este ejemplo vive fuera del módulo interno del motor y consume solo
//! el contrato público declarado en `src/lib.rs`:
//!
//! - `saiakera::modulos`: `Ensamblaje`/`Instance`/`Camera` para la
//!   escena editable, `Ensamblaje::validate` (códigos estables
//!   `invalid_dimension`, `unknown_instance`, …) y `resolver` para las
//!   poses en el mundo.
//! - `saiakera::film`: `Film`/`Shot`/`FrameRate`/`Clock` para la
//!   película (los dos relojes explícitos de decision-001 ya son el
//!   formato que la CLI abre), `Film::validate`, `Film::revision` y
//!   `Film::query`.
//!
//! El módulo del ejemplo es un puente: una plataforma opaca con su
//! baliza (esfera hija que conserva posición relativa e identidad al
//! seguir a la plataforma). Se instancia en tres posiciones con un
//! tamaño explícito en cada una. De la misma construcción salen dos
//! documentos que la CLI ya compilada abre sin tocar el motor:
//!
//! 1. La escena (`saiakera.modulos.v1`), abierta con
//!    `saiakera modulos <escena>`: lleva las tres plataformas y las
//!    tres balizas con su tamaño, su posición y su unión padre e hijo.
//! 2. La película (`saiakera.film.v1`), abierta con
//!    `saiakera film <pelicula>` y `saiakera frame <pelicula> <F>`:
//!    un plano por instancia del puente, en el mismo orden, con la
//!    identidad de cámara persistente `camara-<plataforma>` y su
//!    `camera_end_cm` explícito por plano.
//!
//! El formato de película v1 no declara instancias ni tamaños (su
//! geometría medida es la sonda estable de Puerto): la correspondencia
//! puente→película es por identidad de plano, no por geometría
//! transferida. La escena es la que conserva los tamaños.
//!
//! Uso:
//!
//! ```text
//! cargo run --release --locked --example sai023_puente [-- ESCENA.json PELICULA.json]
//! cargo run --release --locked --example sai023_puente -- error-escala SALIDA.json
//! cargo run --release --locked --example sai023_puente -- error-actor SALIDA.json
//! cargo run --release --locked --example sai023_puente -- error-film SALIDA.json
//! ```
//!
//! Los modos `error-*` escriben el documento corrupto y publican por
//! stdout el error de validación de Rust (mismo código estable que
//! devolverá la CLI al abrir ese fichero); salen con código 1. Sin
//! feature `mcp`, sin `spike/` ni Bevy, sin GPU y sin red: solo la
//! biblioteca y `serde_json` de `dev-dependencies` implícitas del crate.
use saiakera::film::{Clock, Film, FilmError, FilmEvent, FilmRules, FrameRate, Shot};
use saiakera::modulos::{
    Camera, Ensamblaje, Form, Instance, ModoCamara, MontajeError, Road, resolver,
};
use std::fs;
use std::process::ExitCode;

/// Parámetros de una instancia del módulo puente.
struct Puente {
    /// Sufijo de identidad: plataforma `puente-<sufijo>`, baliza
    /// `baliza-<sufijo>` y cámara `camara-puente-<sufijo>`.
    sufijo: &'static str,
    /// Lados de la plataforma en metros, explícitos por instancia.
    size: [f32; 3],
    /// Radio de la baliza en metros.
    radio: f32,
    /// Posición de la plataforma en el mundo, en metros.
    position: [f32; 3],
    /// Final de cámara del plano asociado, en centímetros.
    camera_end_cm: u16,
}

/// Una instancia del puente y su baliza: misma declaración, parámetros
/// distintos por posición.
fn modulo_puente(p: &Puente) -> (Instance, Instance) {
    let plataforma = Instance {
        id: format!("puente-{}", p.sufijo),
        form: Form::Box,
        size: Some(p.size),
        radius: None,
        position: p.position,
        parent: None,
        trayectoria: None,
    };
    // La baliza cuelga de la plataforma: su posición local se suma a la
    // del padre al resolver, y su identificador no cambia con ellla.
    let baliza = Instance {
        id: format!("baliza-{}", p.sufijo),
        form: Form::Sphere,
        size: None,
        radius: Some(p.radio),
        position: [0.0, p.size[1] * 0.5 + 0.9, p.size[2] * 0.5 - 0.5],
        parent: Some(plataforma.id.clone()),
        trayectoria: None,
    };
    (plataforma, baliza)
}

/// Las tres posiciones del módulo puente, con tamaño explícito.
fn puentes() -> Vec<Puente> {
    vec![
        Puente {
            sufijo: "a",
            size: [6.0, 0.6, 3.0],
            radio: 0.11,
            position: [-6.0, -0.3, 0.0],
            camera_end_cm: 200,
        },
        Puente {
            sufijo: "b",
            size: [4.0, 0.5, 2.0],
            radio: 0.14,
            position: [0.0, -0.25, 0.5],
            camera_end_cm: 400,
        },
        Puente {
            sufijo: "c",
            size: [8.0, 0.8, 4.0],
            radio: 0.09,
            position: [6.0, -0.4, -0.5],
            camera_end_cm: 550,
        },
    ]
}

/// La escena editable con las tres instancias y sus balizas.
fn ensamblaje() -> Ensamblaje {
    let mut instances = Vec::new();
    for puente in puentes() {
        let (plataforma, baliza) = modulo_puente(&puente);
        instances.push(plataforma);
        instances.push(baliza);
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
            // Referencia persistente a la baliza central: el mismo ID
            // en Rust, en el JSON emitido y tras abrir en la CLI.
            target_actor: Some("baliza-b".to_string()),
            fov_deg: 38.0,
            up: None,
            modo: ModoCamara::Seguimiento,
        },
        subject: "baliza-a".to_string(),
        instances,
    }
}

/// La película: un plano por instancia del puente, con los dos relojes
/// explícitos (tasa racional del montaje y reglas/eventos declarando
/// su reloj) que ya abre la CLI.
fn pelicula() -> Film {
    // Un plano por instancia del puente, en el mismo orden: la cámara
    // hereda la identidad de la plataforma y su recorrido explícito.
    let intervalos: [(u32, u32, u32); 3] = [(0, 60, 0), (60, 120, 30), (120, 180, 90)];
    let shots: Vec<Shot> = puentes()
        .iter()
        .zip(intervalos)
        .map(|(puente, (start, end, world_origin))| Shot {
            id: format!("camara-puente-{}", puente.sufijo),
            start,
            end,
            world_origin,
            camera_end_cm: puente.camera_end_cm,
        })
        .collect();
    Film {
        version: 1,
        film: "puente-sai023".to_string(),
        fps: 24,
        frame_rate: Some(FrameRate {
            numerator: 24000,
            denominator: 1001,
        }),
        shots,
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
                shot: Some("camara-puente-b".to_string()),
                note: None,
            },
        ],
        continuity: None,
    }
}

/// Publica el error de Rust como JSON (el mismo cuerpo que la CLI
/// imprime por stderr) y deja el documento corrupto en `salida`.
fn publicar_error_escena(error: &MontajeError, salida: &str, escena: &Ensamblaje) -> ExitCode {
    let texto = serde_json::to_string_pretty(escena).expect("serializar la escena corrupta");
    fs::write(salida, texto).expect("escribir el documento corrupto");
    println!(
        "{}",
        serde_json::to_string(error).expect("serializar el error")
    );
    ExitCode::FAILURE
}

/// Publica el error de película como JSON y deja el fichero corrupto.
fn publicar_error_pelicula(error: &FilmError, salida: &str, pelicula: &Film) -> ExitCode {
    let texto = serde_json::to_string_pretty(pelicula).expect("serializar la película corrupta");
    fs::write(salida, texto).expect("escribir el documento corrupto");
    println!(
        "{}",
        serde_json::to_string(error).expect("serializar el error")
    );
    ExitCode::FAILURE
}

fn emitir(args: &[String]) -> ExitCode {
    let salida_escena = args
        .first()
        .map(String::as_str)
        .unwrap_or("sai023-puente-escena.json");
    let salida_pelicula = args
        .get(1)
        .map(String::as_str)
        .unwrap_or("sai023-puente-film.json");
    let escena = ensamblaje();
    if let Err(error) = escena.validate() {
        eprintln!("la escena construida no valida: {error}");
        return ExitCode::FAILURE;
    }
    let pelicula = pelicula();
    if let Err(error) = pelicula.validate() {
        eprintln!("la película construida no valida: {error}");
        return ExitCode::FAILURE;
    }
    for resuelta in resolver(&escena) {
        let tamano = match (resuelta.size, resuelta.radius) {
            (Some(size), _) => format!("size={size:?}"),
            (_, Some(radius)) => format!("radius={radius}"),
            _ => "sin tamaño".to_string(),
        };
        println!(
            "instancia {} {tamano} mundo=({:.2},{:.2},{:.2}) padre={:?}",
            resuelta.id, resuelta.world.x, resuelta.world.y, resuelta.world.z, resuelta.parent
        );
    }
    for shot in &pelicula.shots {
        println!(
            "plano {} [{} , {}) mundo_desde={} camera_end_cm={}",
            shot.id, shot.start, shot.end, shot.world_origin, shot.camera_end_cm
        );
    }
    // Round-trip Rust→JSON→Rust: la revisión de la película reparseada
    // es la misma, así que las identidades de cámara persisten.
    let texto_pelicula = serde_json::to_string_pretty(&pelicula).expect("serializar la película");
    let releida: Film =
        serde_json::from_str(&texto_pelicula).expect("reparsear la película emitida");
    let revision = pelicula.revision();
    println!(
        "revision={} round_trip={}",
        revision,
        if releida.revision() == revision {
            "misma"
        } else {
            "DISTINTA"
        }
    );
    let texto_escena = serde_json::to_string_pretty(&escena).expect("serializar la escena");
    fs::write(salida_escena, texto_escena).expect("escribir la escena");
    fs::write(salida_pelicula, texto_pelicula).expect("escribir la película");
    println!("escena={salida_escena}");
    println!("pelicula={salida_pelicula}");
    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("error-escala") => {
            let salida = args
                .get(1)
                .map(String::as_str)
                .unwrap_or("sai023-error-escala.json");
            let mut escena = ensamblaje();
            // Mismo error de escala que ejercerá la CLI: un lado a cero.
            escena.instances[2].size = Some([4.0, 0.0, 2.0]);
            match escena.validate() {
                Err(error) => publicar_error_escena(&error, salida, &escena),
                Ok(()) => {
                    eprintln!("error-escala: la escena corrupta validó en Rust");
                    ExitCode::FAILURE
                }
            }
        }
        Some("error-actor") => {
            let salida = args
                .get(1)
                .map(String::as_str)
                .unwrap_or("sai023-error-actor.json");
            let mut escena = ensamblaje();
            // Mismo actor ausente: la cámara sigue a una baliza que no existe.
            escena.camera.target_actor = Some("baliza-inexistente".to_string());
            match escena.validate() {
                Err(error) => publicar_error_escena(&error, salida, &escena),
                Ok(()) => {
                    eprintln!("error-actor: la escena corrupta validó en Rust");
                    ExitCode::FAILURE
                }
            }
        }
        Some("error-film") => {
            let salida = args
                .get(1)
                .map(String::as_str)
                .unwrap_or("sai023-error-film.json");
            let mut pelicula = pelicula();
            // Mismo actor ausente en la película: el acontecimiento acota
            // un plano que no existe en el montaje.
            pelicula.events[1].shot = Some("camara-inexistente".to_string());
            match pelicula.validate() {
                Err(error) => publicar_error_pelicula(&error, salida, &pelicula),
                Ok(()) => {
                    eprintln!("error-film: la película corrupta validó en Rust");
                    ExitCode::FAILURE
                }
            }
        }
        _ => emitir(&args),
    }
}
