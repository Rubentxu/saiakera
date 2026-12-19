//!
//!
//!   `Film::query`.
//!
//!
//!    `saiakera film <pelicula>` y `saiakera frame <pelicula> <F>`:
//!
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
use saiakera::film::{Clock, Film, FilmError, FilmEvent, FilmRules, FrameRate, Shot};
use saiakera::modules::{Assembly, Camera, CameraMode, Form, Instance, Road, SceneError, resolve};
use std::fs;
use std::process::ExitCode;

struct Bridge {
    sufijo: &'static str,
    size: [f32; 3],
    radio: f32,
    position: [f32; 3],
    camera_end_cm: u16,
}

fn bridge_module(p: &Bridge) -> (Instance, Instance) {
    let platform = Instance {
        id: format!("puente-{}", p.sufijo),
        form: Form::Box,
        size: Some(p.size),
        radius: None,
        position: p.position,
        parent: None,
        trajectory: None,
        transform: None,
        actor: None,
        part: None,
        representation: None,
    };
    let beacon = Instance {
        id: format!("baliza-{}", p.sufijo),
        form: Form::Sphere,
        size: None,
        radius: Some(p.radio),
        position: [0.0, p.size[1] * 0.5 + 0.9, p.size[2] * 0.5 - 0.5],
        parent: Some(platform.id.clone()),
        trajectory: None,
        transform: None,
        actor: None,
        part: None,
        representation: None,
    };
    (platform, beacon)
}

fn bridges() -> Vec<Bridge> {
    vec![
        Bridge {
            sufijo: "a",
            size: [6.0, 0.6, 3.0],
            radio: 0.11,
            position: [-6.0, -0.3, 0.0],
            camera_end_cm: 200,
        },
        Bridge {
            sufijo: "b",
            size: [4.0, 0.5, 2.0],
            radio: 0.14,
            position: [0.0, -0.25, 0.5],
            camera_end_cm: 400,
        },
        Bridge {
            sufijo: "c",
            size: [8.0, 0.8, 4.0],
            radio: 0.09,
            position: [6.0, -0.4, -0.5],
            camera_end_cm: 550,
        },
    ]
}

fn assembly_setup() -> Assembly {
    let mut instances = Vec::new();
    for puente in bridges() {
        let (platform, beacon) = bridge_module(&puente);
        instances.push(platform);
        instances.push(beacon);
    }
    Assembly {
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
            mode: CameraMode::Tracking,
        },
        subject: "baliza-a".to_string(),
        instances,
        rig: None,
        clip: None,
        motion_track: None,
    }
}

fn film_setup() -> Film {
    let intervalos: [(u32, u32, u32); 3] = [(0, 60, 0), (60, 120, 30), (120, 180, 90)];
    let shots: Vec<Shot> = bridges()
        .iter()
        .zip(intervalos)
        .map(|(puente, (start, end, world_origin))| Shot {
            id: format!("camara-puente-{}", puente.sufijo).into(),
            start,
            end,
            world_origin,
            camera_end_cm: puente.camera_end_cm,
            subjects: Vec::new(),
            time_mapping: None,
        })
        .collect();
    Film {
        version: 1,
        film: "puente-sai023".into(),
        fps: 24,
        frame_rate: Some(FrameRate {
            numerator: 24000,
            denominator: 1001,
        }),
        shots,
        subject: "probe".into(),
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
                id: "mundo-72".into(),
                clock: Clock::World,
                at: 72,
                subject: "probe".into(),
                shot: None,
                note: None,
            },
            FilmEvent {
                id: "montaje-60".into(),
                clock: Clock::Montage,
                at: 60,
                subject: "probe".into(),
                shot: Some("camara-puente-b".into()),
                note: None,
            },
        ],
        continuity: None,
    }
}

fn publish_scene_error(error: &SceneError, output: &str, scene: &Assembly) -> ExitCode {
    let text = serde_json::to_string_pretty(scene).expect("serializar la escena corrupta");
    fs::write(output, text).expect("escribir el documento corrupto");
    println!(
        "{}",
        serde_json::to_string(error).expect("serializar el error")
    );
    ExitCode::FAILURE
}

fn publish_film_error(error: &FilmError, output: &str, film_setup: &Film) -> ExitCode {
    let text = serde_json::to_string_pretty(film_setup).expect("serializar la película corrupta");
    fs::write(output, text).expect("escribir el documento corrupto");
    println!(
        "{}",
        serde_json::to_string(error).expect("serializar el error")
    );
    ExitCode::FAILURE
}

fn emit_example(args: &[String]) -> ExitCode {
    let scene_output = args
        .first()
        .map(String::as_str)
        .unwrap_or("sai023-puente-escena.json");
    let film_output = args
        .get(1)
        .map(String::as_str)
        .unwrap_or("sai023-puente-film.json");
    let scene = assembly_setup();
    if let Err(error) = scene.validate() {
        eprintln!("la escena construida no valida: {error}");
        return ExitCode::FAILURE;
    }
    let film_setup = film_setup();
    if let Err(error) = film_setup.validate() {
        eprintln!("la película construida no valida: {error}");
        return ExitCode::FAILURE;
    }
    for resolved in resolve(&scene) {
        let size = match (resolved.size, resolved.radius) {
            (Some(size), _) => format!("size={size:?}"),
            (_, Some(radius)) => format!("radius={radius}"),
            _ => "sin tamaño".to_string(),
        };
        println!(
            "instance {} {size} world=({:.2},{:.2},{:.2}) parent={:?}",
            resolved.id, resolved.world.x, resolved.world.y, resolved.world.z, resolved.parent
        );
    }
    for shot in &film_setup.shots {
        println!(
            "plano {} [{} , {}) mundo_desde={} camera_end_cm={}",
            shot.id, shot.start, shot.end, shot.world_origin, shot.camera_end_cm
        );
    }
    let film_text = serde_json::to_string_pretty(&film_setup).expect("serializar la película");
    let releida: Film = serde_json::from_str(&film_text).expect("reparsear la película emitida");
    let revision = film_setup.revision();
    println!(
        "revision={} round_trip={}",
        revision,
        if releida.revision() == revision {
            "misma"
        } else {
            "DISTINTA"
        }
    );
    let scene_text = serde_json::to_string_pretty(&scene).expect("serializar la escena");
    fs::write(scene_output, scene_text).expect("escribir la escena");
    fs::write(film_output, film_text).expect("escribir la película");
    println!("escena={scene_output}");
    println!("pelicula={film_output}");
    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("error-escala") => {
            let output = args
                .get(1)
                .map(String::as_str)
                .unwrap_or("sai023-error-escala.json");
            let mut scene = assembly_setup();
            scene.instances[2].size = Some([4.0, 0.0, 2.0]);
            match scene.validate() {
                Err(error) => publish_scene_error(&error, output, &scene),
                Ok(()) => {
                    eprintln!("error-escala: la escena corrupta validó en Rust");
                    ExitCode::FAILURE
                }
            }
        }
        Some("error-actor") => {
            let output = args
                .get(1)
                .map(String::as_str)
                .unwrap_or("sai023-error-actor.json");
            let mut scene = assembly_setup();
            scene.camera.target_actor = Some("baliza-inexistente".to_string());
            match scene.validate() {
                Err(error) => publish_scene_error(&error, output, &scene),
                Ok(()) => {
                    eprintln!("error-actor: la escena corrupta validó en Rust");
                    ExitCode::FAILURE
                }
            }
        }
        Some("error-film") => {
            let output = args
                .get(1)
                .map(String::as_str)
                .unwrap_or("sai023-error-film.json");
            let mut film_setup = film_setup();
            film_setup.events[1].shot = Some("camara-inexistente".into());
            match film_setup.validate() {
                Err(error) => publish_film_error(&error, output, &film_setup),
                Ok(()) => {
                    eprintln!("error-film: la película corrupta validó en Rust");
                    ExitCode::FAILURE
                }
            }
        }
        _ => emit_example(&args),
    }
}
