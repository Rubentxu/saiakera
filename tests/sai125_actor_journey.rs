//! SAI-125 consumer journey, driven through the built binary
//! only: one small distributed actor (the SAI-107 walker, rig +
//! clip authored as JSON) sampled out of order, staged in a
//! two-shot rehearsal with a freeze and a visible cut, rendered
//! to MP4 with its own manifest, and contrasted with the Film
//! package — whose success is Film evidence only and must never
//! read as rehearsal evidence (scope by artifact).
//!
//! Pre-encoding checks (numerical identity, sample time,
//! projection, recorded cut continuity) run unconditionally. The
//! two encoding stages need ffmpeg and report NOT_RUN rather
//! than passing silently when it is absent; the missing-encoder
//! exit itself is asserted unconditionally with an empty PATH.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Instant;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_saiakera")
}

fn run(args: &[&str]) -> Output {
    Command::new(bin())
        .args(args)
        .output()
        .expect("run saiakera")
}

fn run_with_path(args: &[&str], path: &Path) -> Output {
    Command::new(bin())
        .args(args)
        .env("PATH", path)
        .output()
        .expect("run saiakera with a controlled PATH")
}

fn stdout_json(output: &Output) -> Value {
    let text = String::from_utf8(output.stdout.clone()).expect("stdout is utf8");
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("stdout is not JSON ({e}): {text}"))
}

fn stderr_code(output: &Output) -> String {
    let text = String::from_utf8_lossy(&output.stderr);
    let value: Value =
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("stderr is not JSON ({e}): {text}"));
    value["error"]["code"]
        .as_str()
        .unwrap_or_else(|| panic!("stderr JSON carries no error.code: {value}"))
        .to_string()
}

fn stage(name: &str, started: Instant, output: &Output) {
    eprintln!(
        "sai125 stage {name}: exit={:?} elapsed_ms={}",
        output.status.code(),
        started.elapsed().as_millis()
    );
}

/// Scratch inside the build target (never /tmp), removed at the
/// end. Named per test: cargo runs the tests in parallel threads
/// of one process, so the pid alone would collide.
fn scratch_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join(format!("sai125-journey-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

fn fixture(rel: &str) -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(rel)
        .display()
        .to_string()
}

fn ffmpeg_present() -> bool {
    Command::new("ffmpeg")
        .arg("-version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn ffprobe_present() -> bool {
    Command::new("ffprobe")
        .arg("-version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn world_of(report: &Value, id: &str) -> Value {
    report["instances"]
        .as_array()
        .unwrap_or_else(|| panic!("instances array in {report}"))
        .iter()
        .find(|inst| inst["id"] == id)
        .unwrap_or_else(|| panic!("{id} resolved in {report}"))["world"]
        .clone()
}

fn dist(a: &Value, b: &Value) -> f64 {
    (0..3)
        .map(|k| {
            let d =
                a[k].as_f64().expect("world coordinate") - b[k].as_f64().expect("world coordinate");
            d * d
        })
        .sum::<f64>()
        .sqrt()
}

/// AC2/AC3 discovery: the freshly built binary declares its
/// revision, its surfaces and — per artifact — what each verdict
/// checks, does not check and is evidence of.
#[test]
fn journey_declares_revision_surfaces_and_scope_by_artifact() {
    let started = Instant::now();
    let version_out = run(&["version", "--json"]);
    stage("version", started, &version_out);
    assert_eq!(version_out.status.code(), Some(0));
    let version = stdout_json(&version_out);
    assert_eq!(version["schema"], "saiakera.version.v1");
    let revision = version["build_revision"]
        .as_str()
        .expect("build_revision is a string");
    assert!(
        revision == "unknown"
            || (revision.len() >= 7
                && revision.len() <= 40
                && revision.chars().all(|c| c.is_ascii_hexdigit())),
        "revision is a git hash or honestly unknown: {revision}"
    );

    let started = Instant::now();
    let caps_out = run(&["capabilities", "--json"]);
    stage("capabilities", started, &caps_out);
    assert_eq!(caps_out.status.code(), Some(0));
    let caps = stdout_json(&caps_out);
    assert_eq!(caps["build_revision"], version["build_revision"]);
    // SDK/CLI/render implemented, MCP partial — as declared, and
    // the MCP surface exists iff this build carries the feature.
    let surfaces = &caps["articulation"]["surfaces"];
    assert_eq!(surfaces["cli"], "implemented");
    assert_eq!(surfaces["sdk"], "implemented");
    assert_eq!(surfaces["render"], "implemented");
    assert_eq!(surfaces["mcp"], "partial");
    assert_eq!(caps["mcp"]["available"], cfg!(feature = "mcp"));
    // Scope by artifact: package success is Film evidence and
    // does not check the rehearsal; rehearsal continuity is
    // technical evidence, not director approval.
    let scope = &caps["scope_by_artifact"];
    assert_eq!(scope["package"]["evidence"], "Film evidence");
    assert!(
        scope["package"]["does_not_check"]
            .as_str()
            .expect("package does_not_check")
            .contains("rehearsal"),
        "package scope names what it does not check: {scope}"
    );
    assert_eq!(
        scope["rehearsal"]["evidence"],
        "technical continuity, not director approval"
    );
    assert!(
        scope["modules"]["does_not_check"]
            .as_str()
            .expect("modules does_not_check")
            .contains("Film packages"),
        "modules scope names what it does not check: {scope}"
    );
    let summary = |name: &str| -> String {
        caps["commands"]
            .as_array()
            .expect("commands array")
            .iter()
            .find(|c| c["name"] == name)
            .unwrap_or_else(|| panic!("command {name} in capabilities"))["summary"]
            .as_str()
            .expect("summary string")
            .to_string()
    };
    assert!(
        summary("package").contains("does not check a modules rehearsal"),
        "package summary states its scope: {}",
        summary("package")
    );
    assert!(
        summary("modules").contains("does not check Film packages"),
        "modules summary states its scope: {}",
        summary("modules")
    );

    let started = Instant::now();
    let help_out = run(&["help"]);
    stage("help", started, &help_out);
    assert_eq!(help_out.status.code(), Some(0));
    let help = String::from_utf8(help_out.stdout).expect("help is utf8");
    for fragment in [
        "Film evidence only",
        "does not resolve or certify a modules Assembly",
        "Assembly versus Rehearsal",
        "modules SCENE",
        "never director approval",
    ] {
        assert!(help.contains(fragment), "help is missing {fragment:?}");
    }
}

/// AC1 pre-encoding: the authored rig+clip resolves to the same
/// numbers in any sampling order, segment lengths survive, and
/// the declared subject measures as the whole actor union. The
/// same scene is rejected, with exact exits, by the brief and
/// film surfaces that own other artifacts.
#[test]
fn actor_sampling_is_order_independent_and_measures_the_union() {
    let scene = fixture("tests/fixtures/sai107/walk-scene.json");
    let frame = |n: u32| -> (Output, Value) {
        let arg = format!("--frame={n}");
        let out = run(&["modules", &scene, &arg]);
        let report = stdout_json(&out);
        (out, report)
    };

    let started = Instant::now();
    let (first_out, first) = frame(18);
    stage("modules-frame-18-first", started, &first_out);
    assert_eq!(first_out.status.code(), Some(0));
    assert_eq!(first["fotograma"], 18);
    let measurement = &first["measurement"];
    assert_eq!(measurement["subject"], "walker");
    assert_eq!(measurement["passed"], true, "measurement: {measurement}");
    assert_eq!(measurement["occluded_px"], 0);
    assert!(
        measurement["isolated_px"].as_u64().expect("isolated_px") > 1000,
        "actor union is seen: {measurement}"
    );

    // Out of order: 36, then 0, then 18 again — identical worlds.
    let mut segments = vec![dist(
        &world_of(&first, "i-pelvis"),
        &world_of(&first, "i-torso"),
    )];
    for n in [36_u32, 0, 18] {
        let started = Instant::now();
        let (out, report) = frame(n);
        stage("modules-frame-out-of-order", started, &out);
        assert_eq!(out.status.code(), Some(0), "frame {n}");
        segments.push(dist(
            &world_of(&report, "i-pelvis"),
            &world_of(&report, "i-torso"),
        ));
        if n == 18 {
            for id in ["i-shin-l", "i-fore-r", "i-foot-l", "i-head"] {
                assert_eq!(
                    world_of(&report, id),
                    world_of(&first, id),
                    "frame 18 repeated out of order keeps {id} identical"
                );
            }
        }
        if n == 0 {
            // The clip poses the body: frame 0 differs from 18.
            assert_ne!(
                world_of(&report, "i-shin-l"),
                world_of(&first, "i-shin-l"),
                "the gait moves the shin between frames 0 and 18"
            );
        }
    }
    let rest = segments[0];
    for (i, len) in segments.iter().enumerate() {
        assert!(
            (len - rest).abs() < 1e-4,
            "pelvis-torso segment survives posing (sample {i}): {len} vs {rest}"
        );
    }

    let dir = scratch_dir("sampling");
    let preview_path = dir.join("preview.jpg");
    let started = Instant::now();
    let out = run(&[
        "modules",
        &scene,
        "--preview",
        preview_path.to_str().expect("preview path is utf8"),
    ]);
    stage("modules-preview", started, &out);
    assert_eq!(out.status.code(), Some(0));
    let report = stdout_json(&out);
    assert_eq!(report["measurement"]["subject"], "walker");
    assert_eq!(report["preview"], preview_path.display().to_string());
    assert!(
        std::fs::metadata(&preview_path)
            .expect("preview written")
            .len()
            > 0,
        "preview file is not empty"
    );
    let _ = world_of(&report, "i-pelvis");

    // Wrong artifact for this document: exact nonzero exits.
    let inspect_out = run(&["inspect", &scene]);
    assert_eq!(inspect_out.status.code(), Some(1));
    assert_eq!(stderr_code(&inspect_out), "invalid_input");
    let film_out = run(&["film", &scene]);
    assert_eq!(film_out.status.code(), Some(1));
    assert_eq!(stderr_code(&film_out), "invalid_scene");

    let _ = std::fs::remove_dir_all(&dir);
}

/// AC2 preservation, through the same binary: the Puerto brief
/// still fails at F72 occluded (exit 2) and plan still selects
/// 550 cm (exit 0). Legacy trajectories and shot-B package
/// validation are exercised by their own suites; the package
/// half of this journey is in the rehearsal test below.
#[test]
fn puerto_brief_surfaces_stay_preserved() {
    let started = Instant::now();
    let inspect_out = run(&["inspect", &fixture("examples/puerto.json")]);
    stage("puerto-inspect", started, &inspect_out);
    assert_eq!(inspect_out.status.code(), Some(2));
    let inspect = stdout_json(&inspect_out);
    assert_eq!(inspect["evaluation"]["passed"], false);
    assert_eq!(
        inspect["evaluation"]["first_failure"],
        serde_json::json!([72, "occluded"])
    );

    let started = Instant::now();
    let plan_out = run(&["plan", &fixture("examples/puerto.json")]);
    stage("puerto-plan", started, &plan_out);
    assert_eq!(plan_out.status.code(), Some(0));
    let plan = stdout_json(&plan_out);
    assert_eq!(plan["status"], "proposed");
    assert_eq!(plan["patch"]["end_cm"], 550);
}

/// AC1 staged: two shots, a freeze and a visible cut. Sample
/// time is proven through `frame` before encoding; continuity is
/// recorded pre-codec in the rehearsal report/manifest; the
/// frozen plateau and the key-sample projection are read back
/// from the manifest. AC3: the rehearsal verdict carries its
/// scope (technical continuity, not approval), and the Film
/// package built beside it carries its own — package validation
/// of a rehearsal manifest is rejected, never certified.
#[test]
fn two_shot_rehearsal_freeze_cut_and_scope() {
    let dir = scratch_dir("rehearsal");
    let rehearsal = fixture("examples/one-actor/walk-two-shot-rehearsal.json");
    let doc: Value = serde_json::from_slice(
        &std::fs::read(&rehearsal).expect("committed rehearsal example reads"),
    )
    .expect("committed rehearsal example is JSON");
    let film_path = dir.join("walk-two-shot-film.json");
    std::fs::write(
        &film_path,
        serde_json::to_string(&doc["film"]).expect("film part serializes"),
    )
    .expect("write film part");

    // Sample time, out of order: montage 54 reads the frozen
    // world 42 with the same world_time as montage 42.
    let mut freeze_times = Vec::new();
    for (montage, shot, world) in [
        (54_u32, "B", 42_u32),
        (42, "B", 42),
        (36, "B", 36),
        (35, "A", 35),
    ] {
        let started = Instant::now();
        let out = run(&[
            "frame",
            film_path.to_str().expect("film path"),
            &montage.to_string(),
        ]);
        stage("frame-clock", started, &out);
        assert_eq!(out.status.code(), Some(0), "frame {montage}");
        let report = stdout_json(&out);
        assert_eq!(report["shot"], shot, "montage {montage}");
        assert_eq!(report["world_frame"], world, "montage {montage}");
        if world == 42 {
            freeze_times.push(
                report["world_time"]
                    .as_f64()
                    .expect("world_time is a number"),
            );
        }
    }
    assert_eq!(freeze_times.len(), 2);
    assert!(
        (freeze_times[0] - freeze_times[1]).abs() < 1e-9,
        "frozen samples share one world time: {freeze_times:?}"
    );

    // A bare scene is not a rehearsal document: exit 1, no file.
    let bare_dest = dir.join("bare.mp4");
    let out = run(&[
        "modules",
        &fixture("tests/fixtures/sai107/walk-scene.json"),
        "--rehearsal",
        bare_dest.to_str().expect("dest is utf8"),
    ]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(stderr_code(&out), "invalid_scene");
    assert!(!bare_dest.exists(), "no partial MP4 from a bare scene");

    // No encoder on PATH: exit 1 encoder_unavailable, and neither
    // the MP4 nor its manifest is published.
    let empty_bin = dir.join("empty-bin");
    std::fs::create_dir_all(&empty_bin).expect("empty bin dir");
    let noenc_dest = dir.join("noenc.mp4");
    let started = Instant::now();
    let out = run_with_path(
        &[
            "modules",
            &rehearsal,
            "--rehearsal",
            noenc_dest.to_str().expect("dest is utf8"),
        ],
        &empty_bin,
    );
    stage("rehearsal-no-encoder", started, &out);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(stderr_code(&out), "encoder_unavailable");
    assert!(!noenc_dest.exists(), "no partial MP4 without an encoder");
    assert!(
        !dir.join("noenc.manifest.json").exists(),
        "no partial manifest without an encoder"
    );

    if !ffmpeg_present() {
        eprintln!(
            "sai125 NOT_RUN: ffmpeg absent on PATH; rehearsal/package encoding stages skipped \
             (pre-encoding identity, sample-time, projection and scope checks above still ran)"
        );
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }

    let dest = dir.join("walk-two-shot.mp4");
    let started = Instant::now();
    let out = run(&[
        "modules",
        &rehearsal,
        "--rehearsal",
        dest.to_str().expect("dest is utf8"),
    ]);
    stage("rehearsal-encode", started, &out);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report = stdout_json(&out);
    let ensayo = &report["ensayo"];
    assert_eq!(ensayo["sujeto"], "walker");
    assert_eq!(ensayo["passed"], true, "avisos: {}", ensayo["avisos"]);
    assert!(
        ensayo["scope"]
            .as_str()
            .expect("rehearsal scope")
            .contains("Rehearsal technical evidence only"),
        "rehearsal report carries its scope: {ensayo}"
    );
    assert!(
        ensayo["scope"]
            .as_str()
            .expect("rehearsal scope")
            .contains("not director approval"),
        "technical continuity is separated from approval: {ensayo}"
    );
    assert!(ensayo["avisos"].as_array().expect("avisos").is_empty());
    let cuts = ensayo["cortes"].as_array().expect("cortes array");
    assert_eq!(cuts.len(), 1, "one cut A->B: {cuts:?}");
    assert_eq!(cuts[0]["from_shot"], "A");
    assert_eq!(cuts[0]["to_shot"], "B");
    assert_eq!(cuts[0]["frame_before_cut"], 35);
    assert_eq!(cuts[0]["frame_after_cut"], 36);
    // The rooted walker does not translate, so continuity is
    // honestly indeterminate below threshold — recorded, never
    // upgraded to a certified direction.
    assert_eq!(cuts[0]["verdict"], "indeterminate");
    assert_eq!(cuts[0]["certified"], false);
    assert_eq!(ensayo["shots"][1]["world_end"], 48);
    assert_eq!(report["measurement"]["subject"], "walker");
    assert!(dest.exists(), "rehearsal MP4 published");

    let manifest_path = PathBuf::from(ensayo["manifest"].as_str().expect("manifest path"));
    let manifest: Value =
        serde_json::from_slice(&std::fs::read(&manifest_path).expect("manifest reads"))
            .expect("manifest is JSON");
    assert_eq!(manifest["schema"], "saiakera.ensayo-manifest.v1");
    assert_eq!(manifest["frames"], 60);
    let attribution = manifest["frame_attribution"]
        .as_array()
        .expect("attribution");
    assert_eq!(attribution[35]["shot"], "A");
    assert_eq!(attribution[35]["world_frame"], 35);
    assert_eq!(attribution[36]["shot"], "B");
    assert_eq!(attribution[36]["world_frame"], 36);
    for (i, entry) in attribution.iter().enumerate().take(55).skip(42) {
        assert_eq!(entry["world_frame"], 42, "freeze plateau at montage {i}");
    }
    assert_eq!(attribution[59]["world_frame"], 47);
    let notes = manifest["notas"].as_array().expect("notas");
    assert!(
        notes.iter().any(|n| n
            .as_str()
            .is_some_and(|s| s.contains("not director approval"))),
        "manifest notes separate continuity from approval: {notes:?}"
    );
    let samples = manifest["muestras_clave"].as_array().expect("key samples");
    let frames: Vec<u64> = samples
        .iter()
        .map(|s| s["frame"].as_u64().expect("sample frame"))
        .collect();
    assert_eq!(frames, vec![0, 18, 35, 36, 42, 54, 59]);
    let frozen = samples
        .iter()
        .find(|s| s["frame"] == 42)
        .expect("frozen sample declared");
    let screen = frozen["sujeto_pantalla_px"]
        .as_array()
        .expect("subject projection recorded pre-codec");
    assert_eq!(screen.len(), 2, "projection is a screen point: {screen:?}");
    // Pre-codec identity: the manifest sample at world 42 equals
    // the modules --frame=42 surface for the same bone.
    let scene = fixture("tests/fixtures/sai107/walk-scene.json");
    let out = run(&["modules", &scene, "--frame=42"]);
    assert_eq!(out.status.code(), Some(0));
    let framed = stdout_json(&out);
    let sample_shin = frozen["posiciones"]
        .as_array()
        .expect("positions")
        .iter()
        .find(|p| p["id"] == "i-shin-l")
        .expect("shin-l in sample")["mundo"]
        .clone();
    assert_eq!(sample_shin, world_of(&framed, "i-shin-l"));

    if ffprobe_present() {
        let started = Instant::now();
        let probe = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-select_streams",
                "v:0",
                "-count_frames",
                "-show_entries",
                "stream=nb_read_frames",
                "-of",
                "default=noprint_wrappers=1",
            ])
            .arg(&dest)
            .output()
            .expect("run ffprobe");
        stage("rehearsal-ffprobe", started, &probe);
        assert_eq!(probe.status.code(), Some(0));
        let text = String::from_utf8_lossy(&probe.stdout);
        assert!(
            text.contains("nb_read_frames=60"),
            "60 frames probed: {text}"
        );
    } else {
        eprintln!("sai125 NOT_RUN: ffprobe absent; frame count taken from the manifest only");
    }

    // The Film package beside the rehearsal: Film evidence only.
    let pkg = dir.join("pkg-b");
    let started = Instant::now();
    let out = run(&[
        "package",
        &fixture("examples/film-repara-libre.json"),
        "B",
        pkg.to_str().expect("pkg path is utf8"),
    ]);
    stage("package-create", started, &out);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let created = stdout_json(&out);
    assert_eq!(created["schema"], "saiakera.package-report.v1");
    assert!(
        created["scope"]
            .as_str()
            .expect("package scope")
            .contains("Film evidence only"),
        "package report carries its scope: {created}"
    );
    let pkg_manifest: Value = serde_json::from_slice(
        &std::fs::read(pkg.join("package.json")).expect("package manifest reads"),
    )
    .expect("package manifest is JSON");
    assert!(
        pkg_manifest["permissions"]["note"]
            .as_str()
            .expect("permissions note")
            .contains("does not check a modules Assembly"),
        "moved package still declares its scope: {}",
        pkg_manifest["permissions"]["note"]
    );

    let started = Instant::now();
    let out = run(&[
        "package",
        "--validate",
        pkg.to_str().expect("pkg path is utf8"),
    ]);
    stage("package-validate", started, &out);
    assert_eq!(out.status.code(), Some(0));
    let validated = stdout_json(&out);
    assert_eq!(validated["schema"], "saiakera.package-validate.v1");
    assert_eq!(validated["valid"], true);
    assert_eq!(validated["freshness"], "unverified");
    assert!(
        validated["scope"]
            .as_str()
            .expect("validate scope")
            .contains("Film evidence only"),
        "validate report carries its scope: {validated}"
    );

    // A rehearsal manifest is not a Film package: rejected with
    // exit 1, never certified by the package surface.
    let fake = dir.join("fake-pkg");
    std::fs::create_dir_all(&fake).expect("fake package dir");
    std::fs::copy(&manifest_path, fake.join("package.json")).expect("copy manifest");
    let out = run(&[
        "package",
        "--validate",
        fake.to_str().expect("fake path is utf8"),
    ]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(stderr_code(&out), "unsupported_version");

    let _ = std::fs::remove_dir_all(&dir);
}
