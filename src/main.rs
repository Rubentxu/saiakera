mod diagnose;
mod film;
// `guide` conserva las conversiones `u32::from(...)` de la superficie
// u16 anterior; con los índices del montaje en u32 son identidad, pero
// el módulo congelado no se toca en esta ola.
#[allow(clippy::useless_conversion)]
mod guide;
mod lab;
mod modulos;
mod planner;
mod render;
mod scene;
#[cfg(test)]
mod tests;
mod tomas;
use planner::{Brief, MeasureCache, Patch};
use serde_json::json;
use std::error::Error;
use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;

fn emit(value: impl serde::Serialize) -> Result<(), Box<dyn Error>> {
    serde_json::to_writer_pretty(io::stdout().lock(), &value)?;
    println!();
    Ok(())
}

/// Directorio de la caché de medidas cuando `--cache` va sin valor.
const DEFAULT_CACHE_DIR: &str = ".saiakera-cache";

/// Directorio del almacén de tomas cuando `--store` va sin valor.
const DEFAULT_STORE_DIR: &str = ".saiakera-takes";

/// Separa `--cache` / `--cache=DIR` de los posicionales de `inspect`,
/// `plan` y `check`. Sin la opción no hay caché (`None`) y la salida es
/// la habitual; con ella, la evaluación reutiliza las medidas ya
/// publicadas en ese directorio.
fn split_cache(args: &[String]) -> Result<(Option<PathBuf>, Vec<String>), Box<dyn Error>> {
    let mut cache: Option<PathBuf> = None;
    let mut positional: Vec<String> = Vec::new();
    for arg in args {
        let dir = if arg == "--cache" {
            Some(PathBuf::from(DEFAULT_CACHE_DIR))
        } else if let Some(value) = arg.strip_prefix("--cache=") {
            if value.is_empty() {
                return Err("Falta el directorio en --cache=DIR".into());
            }
            Some(PathBuf::from(value))
        } else {
            positional.push(arg.clone());
            continue;
        };
        if cache.is_some() {
            return Err("La opción --cache solo puede aparecer una vez".into());
        }
        cache = dir;
    }
    Ok((cache, positional))
}

/// Separa `--store` / `--store=DIR` de los posicionales de `accept`,
/// `takes`, `open-take` y `select`. Sin la opción el almacén es
/// `.saiakera-takes` en el directorio actual; el original nunca se
/// escribe, la aceptación vive solo en ese almacén local.
fn split_store(args: &[String]) -> Result<(PathBuf, Vec<String>), Box<dyn Error>> {
    let mut store: Option<PathBuf> = None;
    let mut positional: Vec<String> = Vec::new();
    for arg in args {
        let dir = if arg == "--store" {
            Some(PathBuf::from(DEFAULT_STORE_DIR))
        } else if let Some(value) = arg.strip_prefix("--store=") {
            if value.is_empty() {
                return Err("Falta el directorio en --store=DIR".into());
            }
            Some(PathBuf::from(value))
        } else {
            positional.push(arg.clone());
            continue;
        };
        if store.is_some() {
            return Err("La opción --store solo puede aparecer una vez".into());
        }
        store = dir;
    }
    Ok((
        store.unwrap_or_else(|| PathBuf::from(DEFAULT_STORE_DIR)),
        positional,
    ))
}

fn run() -> Result<bool, Box<dyn Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let command = args.first().map_or("help", String::as_str);
    if command == "schema" {
        emit(json!({
            "brief": schemars::schema_for!(Brief),
            "patch": schemars::schema_for!(Patch),
            "diagnose": schemars::schema_for!(diagnose::Report),
            "diagnose_error": schemars::schema_for!(diagnose::ErrorResponse),
            "film": schemars::schema_for!(film::Film),
            "film_patch": schemars::schema_for!(film::FilmPatch),
            "repair_report": schemars::schema_for!(film::RepairReport),
            "check_report": schemars::schema_for!(film::CheckReport),
            "take": schemars::schema_for!(tomas::TakeRecord),
            "selection": schemars::schema_for!(tomas::Selection),
            "accept_report": schemars::schema_for!(tomas::AcceptReport),
            "takes_report": schemars::schema_for!(tomas::TakesReport),
            "selection_report": schemars::schema_for!(tomas::SelectionReport),
            "modulos": schemars::schema_for!(modulos::Ensamblaje),
        }))?;
        return Ok(true);
    }
    if matches!(command, "help" | "--help" | "-h") {
        println!(
            "saiakera schema | inspect ESCENA [--cache[=DIR]] | plan ESCENA [--cache[=DIR]] | check ESCENA PARCHE [--cache[=DIR]] | diagnose ESCENA [PARCHE] [F] | still ESCENA F [PARCHE] | rgb ESCENA [PARCHE] | lab ESCENA INFORME.html | film ESCENA | frame ESCENA F | repair PELICULA PLANO FINES | check-film PELICULA PARCHE PLANO FINES | accept PELICULA PARCHE PLANO FINES [--store[=DIR]] | takes PELICULA [--store[=DIR]] | open-take PELICULA TOMA [--store[=DIR]] | select PELICULA TOMA|--original [--store[=DIR]] | guide ESCENA DESTINO.mp4 [PARCHE] | modulos ESCENA [--preview RUTA] [--move ID=DX,DY,DZ] [--vista=neutra|noche-azul] [--niebla=0..1] [--ambar=R,G,B] [--semilla=N] [--instante=S] [--agua-simple] [--legibilidad] [--fotograma=N]\n--cache activa la caché local de medidas en inspect, plan y check; sin valor usa .saiakera-cache en el directorio actual y sin la opción no hay caché. diagnose y film no la admiten en este incremento.\n--store fija el almacén local de tomas de accept, takes, open-take y select; sin valor usa .saiakera-takes en el directorio actual. accept vuelve durable una propuesta ya comprobada con check-film (0 si se guarda o si ya estaba guardada, 1 si se rechaza sin tocar el almacén); el documento original nunca se escribe. open-take devuelve 0 solo si la comprobación guardada se reproduce, y 2 si ya no."
        );
        return Ok(true);
    }
    if command == "film" {
        if args.len() != 2 {
            return Err("Comando o número de argumentos incorrecto. Prueba saiakera help".into());
        }
        let f = film::load(&args[1])?;
        emit(&f.report()?)?;
        return Ok(true);
    }
    if command == "guide" {
        if !(3..=4).contains(&args.len()) {
            return Err("Comando o número de argumentos incorrecto. Prueba saiakera help".into());
        }
        let report = guide::run(&args[1], &args[2], args.get(3).map(String::as_str))?;
        emit(&report)?;
        return Ok(true);
    }
    if command == "modulos" {
        let opts = modulos::parse(&args[1..])?;
        let report = modulos::run(&opts)?;
        emit(&report)?;
        return Ok(report.measurement.passed);
    }
    if command == "frame" {
        if args.len() != 3 {
            return Err("Comando o número de argumentos incorrecto. Prueba saiakera help".into());
        }
        let frame = film::parse_frame(&args[2])?;
        let f = film::load(&args[1])?;
        emit(&f.query(frame)?)?;
        return Ok(true);
    }
    if command == "repair" {
        if args.len() != 4 {
            return Err("Comando o número de argumentos incorrecto. Prueba saiakera help".into());
        }
        let f = film::load(&args[1])?;
        let ends = film::parse_candidate_ends(&args[3])?;
        let report = f.repair(&args[2], &ends)?;
        emit(&report)?;
        return Ok(report.status != "conflict");
    }
    if command == "check-film" {
        if args.len() != 5 {
            return Err("Comando o número de argumentos incorrecto. Prueba saiakera help".into());
        }
        let f = film::load(&args[1])?;
        let patch = film::load_patch(&args[2])?;
        let ends = film::parse_candidate_ends(&args[4])?;
        let report = f.check_film_patch(&patch, &args[3], &ends)?;
        emit(&report)?;
        return Ok(report.passed);
    }
    if matches!(command, "accept" | "takes" | "open-take" | "select") {
        let (store, pos) = split_store(&args[1..])?;
        let (pelicula, resto) = pos
            .split_first()
            .ok_or("Comando o número de argumentos incorrecto. Prueba saiakera help")?;
        let f = film::load(pelicula)?;
        match (command, resto.len()) {
            ("accept", 3) => {
                let patch = film::load_patch(&resto[0])?;
                let ends = film::parse_candidate_ends(&resto[2])?;
                let report = tomas::accept(&f, &patch, &resto[1], &ends, &store)?;
                emit(&report)?;
                return Ok(report.selected);
            }
            ("takes", 0) => {
                emit(&tomas::list(&f, &store)?)?;
                return Ok(true);
            }
            ("open-take", 1) => {
                let report = tomas::open_take(&f, &resto[0], &store)?;
                let reproduced = report.check_matches
                    && report
                        .check_recomputed
                        .as_ref()
                        .is_some_and(|c| c.get("passed").and_then(|p| p.as_bool()) == Some(true));
                emit(&report)?;
                return Ok(reproduced);
            }
            ("select", 1) => {
                let target = if resto[0] == "--original" {
                    None
                } else {
                    Some(resto[0].as_str())
                };
                emit(&tomas::select(&f, target, &store)?)?;
                return Ok(true);
            }
            _ => {
                return Err(
                    "Comando o número de argumentos incorrecto. Prueba saiakera help".into(),
                );
            }
        }
    }
    if command == "diagnose" {
        // `diagnose` queda en frío en este incremento (su informe no
        // declara contadores); pedírselo sería mentir en silencio.
        if args[1..]
            .iter()
            .any(|a| a == "--cache" || a.starts_with("--cache="))
        {
            return Err(
                "diagnose no admite --cache en este incremento; la caché está en inspect, plan y check"
                    .into(),
            );
        }
        let opts = diagnose::parse(&args[1..])?;
        let report = diagnose::run(&opts)?;
        println!("{}", serde_json::to_string(&report)?);
        return Ok(report.passed);
    }
    if matches!(command, "inspect" | "plan" | "check") {
        let (cache_dir, pos) = split_cache(&args[1..])?;
        let b: Brief = serde_json::from_slice(&fs::read(pos.first().ok_or("Falta la escena")?)?)?;
        b.validate()?;
        let cache = cache_dir.map(MeasureCache::open);
        match (command, pos.len()) {
            ("inspect", 1) => {
                let result = match &cache {
                    Some(c) => b.evaluate_cached(b.camera_end_cm, c),
                    None => b.evaluate(b.camera_end_cm),
                };
                emit(json!({"base_revision":b.revision(),"evaluation":result}))?;
                return Ok(result.passed);
            }
            ("plan", 1) => {
                let plan = match &cache {
                    Some(c) => b.plan_cached(c),
                    None => b.plan(),
                };
                emit(&plan)?;
                return Ok(plan.status != "unsatisfied");
            }
            ("check", 2) => {
                let p: Patch = serde_json::from_slice(&fs::read(&pos[1])?)?;
                let result = match &cache {
                    Some(c) => b.check_cached(&p, c)?,
                    None => b.check(&p)?,
                };
                emit(&result)?;
                return Ok(result.passed);
            }
            _ => {
                return Err(
                    "Comando o número de argumentos incorrecto. Prueba saiakera help".into(),
                );
            }
        }
    }
    let b: Brief = serde_json::from_slice(&fs::read(args.get(1).ok_or("Falta la escena")?)?)?;
    b.validate()?;
    match (command, args.len()) {
        ("still", 3 | 4) => {
            let frame = args[2].parse::<u16>()?;
            if frame >= b.frames {
                return Err("Fotograma fuera del plano".into());
            }
            // Permite ver el fallo incluso si la alternativa no cumple los umbrales.
            let end = if let Some(path) = args.get(3) {
                let p: Patch = serde_json::from_slice(&fs::read(path)?)?;
                b.check(&p)?.end_cm
            } else {
                b.camera_end_cm
            };
            io::stdout()
                .lock()
                .write_all(&render::jpeg(&b.view(frame, end))?)?;
        }
        ("rgb", 2 | 3) => {
            let end = if let Some(path) = args.get(2) {
                let p: Patch = serde_json::from_slice(&fs::read(path)?)?;
                let e = b.check(&p)?;
                if !e.passed {
                    return Err("El parche incumple las reglas".into());
                }
                e.end_cm
            } else {
                b.camera_end_cm
            };
            let mut out = io::stdout().lock();
            for f in 0..b.frames {
                out.write_all(&render::rgb(&b.view(f, end)))?;
            }
        }
        ("lab", 3) => lab::write(&b, &args[2])?,
        _ => return Err("Comando o número de argumentos incorrecto. Prueba saiakera help".into()),
    }
    Ok(true)
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(true) => std::process::ExitCode::SUCCESS,
        Ok(false) => std::process::ExitCode::from(2),
        Err(e) => {
            let value = match e.downcast_ref::<diagnose::DiagnoseError>() {
                Some(d) => json!(d),
                None => match e.downcast_ref::<film::FilmError>() {
                    Some(f) => json!(f),
                    None => match e.downcast_ref::<modulos::MontajeError>() {
                        Some(m) => json!(m),
                        None => match e.downcast_ref::<guide::GuideError>() {
                            Some(g) => json!(g),
                            None => match e.downcast_ref::<tomas::TomasError>() {
                                Some(t) => json!(t),
                                None => json!({"error": e.to_string()}),
                            },
                        },
                    },
                },
            };
            eprintln!("{}", value);
            std::process::ExitCode::FAILURE
        }
    }
}
