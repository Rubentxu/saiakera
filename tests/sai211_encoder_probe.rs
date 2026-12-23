//! SAI-211 encoder probe verification through the real
//! binary: `doctor` (plain, `--for`, `--verify`), the
//! `guide` encode path and the no-FFmpeg fallbacks, driven
//! by controlled PATHs holding shell providers that print
//! plausible versions and fail, descriptive-only encoder
//! listings, or the host's real ffmpeg/ffprobe.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn run_cli(args: &[&str], path: Option<&Path>, cwd: &Path, tmpdir: Option<&Path>) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_saiakera"));
    command.args(args).current_dir(cwd);
    if let Some(path) = path {
        command.env("PATH", path);
    }
    if let Some(tmpdir) = tmpdir {
        command.env("TMPDIR", tmpdir);
    }
    command.output().expect("run saiakera")
}

fn stdout_json(output: &Output) -> Value {
    let text = String::from_utf8(output.stdout.clone()).expect("stdout is utf8");
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("stdout is not JSON ({e}): {text}"))
}

fn scratch_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join(format!("sai211-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

fn entries(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .expect("read dir")
        .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
        .collect();
    names.sort();
    names
}

#[cfg(unix)]
fn write_stub(dir: &Path, program: &str, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(dir).expect("create stub dir");
    let path = dir.join(program);
    std::fs::write(&path, body).expect("write stub");
    let mut mode = std::fs::metadata(&path).unwrap().permissions();
    mode.set_mode(0o755);
    std::fs::set_permissions(&path, mode).expect("chmod stub");
    path
}

fn doctor_check<'a>(report: &'a Value, code: &str) -> &'a Value {
    report["checks"]
        .as_array()
        .unwrap_or_else(|| panic!("doctor report has no checks array: {report}"))
        .iter()
        .find(|c| c["code"] == code)
        .unwrap_or_else(|| panic!("no {code} check in {report}"))
}

fn find_on_path(program: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(program);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Real ffmpeg (and ffprobe when present) of this host, or
/// `None` when the test environment has none: the real
/// cases then report NOT_RUN instead of passing silently.
fn real_providers() -> Option<(PathBuf, Option<PathBuf>)> {
    let ffmpeg = find_on_path("ffmpeg")?;
    let ok = Command::new(&ffmpeg)
        .arg("-version")
        .output()
        .map(|out| out.status.success())
        .unwrap_or(false);
    if !ok {
        return None;
    }
    Some((ffmpeg, find_on_path("ffprobe")))
}

fn example(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("examples")
        .join(name)
}

#[cfg(unix)]
const EXIT7_FFMPEG: &str =
    "#!/bin/sh\necho \"ffmpeg version 9.9.9-stub Copyright (c) test\"; exit 7\n";
#[cfg(unix)]
const EXIT7_FFPROBE: &str =
    "#!/bin/sh\necho \"ffprobe version 9.9.9-stub Copyright (c) test\"; exit 7\n";
#[cfg(unix)]
const VERSION_FFPROBE: &str =
    "#!/bin/sh\necho \"ffprobe version 9.9.9-stub Copyright (c) test\"; exit 0\n";

/// First check: a provider that prints a plausible version
/// and exits 7 never passes doctor; the v1 report fields
/// and the exit-0 findings policy are preserved.
#[cfg(unix)]
#[test]
fn sai211_doctor_rejects_failed_provider_with_plausible_version() {
    let bin = scratch_dir("exit7-bin");
    write_stub(&bin, "ffmpeg", EXIT7_FFMPEG);
    write_stub(&bin, "ffprobe", EXIT7_FFPROBE);
    let work = scratch_dir("exit7-work");
    let output = run_cli(&["doctor", "--json"], Some(&bin), &work, None);
    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = stdout_json(&output);
    assert_eq!(report["schema"], "saiakera.doctor.v1");
    assert!(report["name"].as_str().is_some());
    assert!(report["version"].as_str().is_some());
    assert!(report["build_revision"].as_str().is_some());
    assert_eq!(report["overall"], "warn");
    for code in ["ffmpeg", "ffprobe"] {
        let check = doctor_check(&report, code);
        assert_eq!(check["status"], "warn", "{code}: {check}");
        assert_eq!(check["required"], false);
        assert!(
            check["version"].is_null(),
            "{code} trusts no version: {check}"
        );
        assert_eq!(check["reason"], "provider_exit_failed", "{code}: {check}");
    }
    assert_eq!(doctor_check(&report, "binary_version")["status"], "pass");
    assert!(report.get("guide").is_none(), "no --for, no guide object");
    assert!(
        entries(&work).is_empty(),
        "doctor writes nothing: {:?}",
        entries(&work)
    );
    let _ = std::fs::remove_dir_all(&bin);
    let _ = std::fs::remove_dir_all(&work);
}

/// A listing where libx264 appears only in descriptive text
/// (beside the longer libx264rgb name) does not list the
/// encoder; `--for` reports it without rendering anything.
#[cfg(unix)]
#[test]
fn sai211_doctor_for_guide_rejects_descriptive_only_listing() {
    let bin = scratch_dir("desc-bin");
    write_stub(
        &bin,
        "ffmpeg",
        "#!/bin/sh\n\
         for a in \"$@\"; do case \"$a\" in \
         -version) echo \"ffmpeg version 9.9.9-stub Copyright\"; exit 0;; \
         -encoders) printf \"Encoders:\\n V..... = Video (the libx264 encoder family)\\n V....D libx264rgb RGB variant of libx264\\n A..... description mentioning libx264 here\\n\"; exit 0;; \
         esac; done\n\
         exit 3\n",
    );
    write_stub(&bin, "ffprobe", VERSION_FFPROBE);
    let work = scratch_dir("desc-work");
    let output = run_cli(
        &["doctor", "--for", "guide.mp4", "--json"],
        Some(&bin),
        &work,
        None,
    );
    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = stdout_json(&output);
    assert_eq!(report["schema"], "saiakera.doctor.v1");
    // The plain ffmpeg version check passes on its own
    // successful, matching run...
    assert_eq!(doctor_check(&report, "ffmpeg")["status"], "pass");
    // ...but the exact encoder is not listed.
    let encoder = doctor_check(&report, "guide_encoder");
    assert_eq!(encoder["status"], "warn", "{encoder}");
    assert_eq!(encoder["encoder"], "libx264");
    assert_eq!(encoder["listed"], false);
    assert_eq!(encoder["reason"], "encoder_not_listed");
    let guide = &report["guide"];
    assert_eq!(guide["target"], "guide.mp4");
    assert_eq!(guide["encoding"]["status"], "warn");
    assert_eq!(guide["encoding"]["reason"], "encoder_not_listed");
    assert_eq!(guide["verification"]["requested"], false);
    assert!(guide["verification"]["status"].is_null());
    assert_eq!(guide["muxed_track"], false);
    assert_eq!(guide["sibling_wav"]["muxed"], false);
    assert_eq!(guide["sibling_wav"]["status"], "pass");
    assert!(
        report["checks"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["code"] != "guide_verification"),
        "no verification row without --verify: {report}"
    );
    assert!(entries(&work).is_empty(), "doctor --for writes nothing");
    // The plain form carries the same row.
    let plain = run_cli(&["doctor", "--for", "guide.mp4"], Some(&bin), &work, None);
    assert_eq!(plain.status.code(), Some(0));
    let text = String::from_utf8_lossy(&plain.stdout);
    assert!(text.contains("guide_encoder"), "{text}");
    let _ = std::fs::remove_dir_all(&bin);
    let _ = std::fs::remove_dir_all(&work);
}

/// With `--verify`, an exact listing alone cannot pass:
/// the provider answers version and listing correctly but
/// fails the synthetic encode, so verification warns and
/// the private temporary storage is empty afterwards.
#[cfg(unix)]
#[test]
fn sai211_doctor_verify_listing_alone_cannot_pass_and_cleans_up() {
    let bin = scratch_dir("listing-bin");
    write_stub(
        &bin,
        "ffmpeg",
        "#!/bin/sh\n\
         for a in \"$@\"; do case \"$a\" in \
         -version) echo \"ffmpeg version 9.9.9-stub Copyright\"; exit 0;; \
         -encoders) printf \"Encoders:\\n V....D libx264 libx264 H.264\\n\"; exit 0;; \
         esac; done\n\
         cat >/dev/null; exit 3\n",
    );
    write_stub(&bin, "ffprobe", VERSION_FFPROBE);
    let work = scratch_dir("listing-work");
    let tmp = work.join("tmp");
    std::fs::create_dir_all(&tmp).unwrap();
    let output = run_cli(
        &["doctor", "--for", "guide.mp4", "--json", "--verify"],
        Some(&bin),
        &work,
        Some(&tmp),
    );
    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = stdout_json(&output);
    assert_eq!(doctor_check(&report, "guide_encoder")["status"], "pass");
    let verification = doctor_check(&report, "guide_verification");
    assert_eq!(verification["status"], "warn", "{verification}");
    assert_eq!(verification["reason"], "encoder_failed");
    assert!(verification["frames_decoded"].is_null());
    assert_eq!(verification["expected_frames"], 12);
    assert_eq!(report["guide"]["verification"]["requested"], true);
    assert_eq!(report["guide"]["verification"]["status"], "warn");
    assert!(
        entries(&tmp).is_empty(),
        "synthetic guide removed: {:?}",
        entries(&tmp)
    );
    assert_eq!(
        entries(&work),
        vec!["tmp".to_string()],
        "nothing else written"
    );
    let _ = std::fs::remove_dir_all(&bin);
    let _ = std::fs::remove_dir_all(&work);
}

/// Real providers: `--verify` encodes the tiny synthetic
/// guide, inspects it with the selected verifier and
/// removes it; nothing is written to the working directory.
#[test]
fn sai211_doctor_verify_with_real_providers_passes_and_cleans_up() {
    let Some((_ffmpeg, ffprobe)) = real_providers() else {
        eprintln!("NOT_RUN sai211_doctor_verify_with_real_providers: no real ffmpeg on PATH");
        return;
    };
    if ffprobe.is_none() {
        eprintln!(
            "NOT_RUN sai211_doctor_verify_with_real_providers: real ffprobe absent (covered by the separation case)"
        );
        return;
    }
    let work = scratch_dir("real-work");
    let tmp = work.join("tmp");
    std::fs::create_dir_all(&tmp).unwrap();
    let output = run_cli(
        &["doctor", "--for", "guide.mp4", "--json", "--verify"],
        None,
        &work,
        Some(&tmp),
    );
    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = stdout_json(&output);
    assert_eq!(
        doctor_check(&report, "ffmpeg")["status"],
        "pass",
        "{report}"
    );
    assert_eq!(doctor_check(&report, "guide_encoder")["status"], "pass");
    let verification = doctor_check(&report, "guide_verification");
    assert_eq!(verification["status"], "pass", "{verification}");
    assert_eq!(verification["verifier"], "ffprobe");
    assert_eq!(verification["independent"], true);
    assert_eq!(verification["pixel_format"], "yuv420p");
    assert_eq!(verification["codec"], "h264");
    assert!(
        verification["format"]
            .as_str()
            .unwrap_or("")
            .contains("mp4"),
        "{verification}"
    );
    assert_eq!(verification["frames_decoded"], 12);
    assert_eq!(verification["expected_frames"], 12);
    let guide_verification = &report["guide"]["verification"];
    assert_eq!(guide_verification["status"], "pass");
    assert_eq!(
        guide_verification["independent_verification"]["status"],
        "pass"
    );
    assert_eq!(report["guide"]["muxed_track"], false);
    assert!(
        entries(&tmp).is_empty(),
        "synthetic guide removed: {:?}",
        entries(&tmp)
    );
    assert_eq!(entries(&work), vec!["tmp".to_string()]);
    let _ = std::fs::remove_dir_all(&work);
}

/// With only ffprobe absent, encoding is verified through
/// the ffmpeg decoder while the independent leg is
/// reported separately as unavailable.
#[cfg(unix)]
#[test]
fn sai211_doctor_for_without_ffprobe_separates_encoding_from_independent_verification() {
    let Some((ffmpeg_real, _)) = real_providers() else {
        eprintln!("NOT_RUN sai211 separation: no real ffmpeg on PATH");
        return;
    };
    let bin = scratch_dir("only-ffmpeg-bin");
    std::os::unix::fs::symlink(&ffmpeg_real, bin.join("ffmpeg")).expect("symlink ffmpeg");
    let work = scratch_dir("only-ffmpeg-work");
    let tmp = work.join("tmp");
    std::fs::create_dir_all(&tmp).unwrap();
    let output = run_cli(
        &["doctor", "--for", "guide.mp4", "--json", "--verify"],
        Some(&bin),
        &work,
        Some(&tmp),
    );
    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = stdout_json(&output);
    let ffprobe = doctor_check(&report, "ffprobe");
    assert_eq!(ffprobe["status"], "warn");
    assert_eq!(ffprobe["reason"], "provider_not_found");
    assert_eq!(
        doctor_check(&report, "guide_encoder")["status"],
        "pass",
        "{report}"
    );
    let verification = doctor_check(&report, "guide_verification");
    assert_eq!(verification["status"], "pass", "{verification}");
    assert_eq!(verification["verifier"], "ffmpeg");
    assert_eq!(verification["independent"], false);
    assert_eq!(verification["frames_decoded"], 12);
    let guide_verification = &report["guide"]["verification"];
    assert_eq!(report["guide"]["encoding"]["status"], "pass");
    assert_eq!(guide_verification["independent"], false);
    assert_eq!(
        guide_verification["independent_verification"]["status"],
        "warn"
    );
    assert_eq!(
        guide_verification["independent_verification"]["reason"],
        "verifier_unavailable"
    );
    assert!(
        entries(&tmp).is_empty(),
        "synthetic guide removed: {:?}",
        entries(&tmp)
    );
    let _ = std::fs::remove_dir_all(&bin);
    let _ = std::fs::remove_dir_all(&work);
}

/// With FFmpeg absent, plan/clock and the native PCM WAV
/// keep working, `doctor --for` still describes the
/// sibling WAV capability, and the WAV is never reported
/// as a track muxed into the guide MP4. A guide encode
/// fails closed and publishes nothing, sister track
/// included.
#[cfg(unix)]
#[test]
fn sai211_no_ffmpeg_keeps_plan_clock_and_native_wav_without_muxed_track() {
    let empty_bin = scratch_dir("empty-bin");
    let work = scratch_dir("empty-work");
    let film = example("two-views.json");
    let puerto = example("puerto.json");
    // doctor --for with no providers at all.
    let output = run_cli(
        &["doctor", "--for", "guide.mp4", "--json"],
        Some(&empty_bin),
        &work,
        None,
    );
    assert_eq!(output.status.code(), Some(0));
    let report = stdout_json(&output);
    assert_eq!(
        doctor_check(&report, "ffmpeg")["reason"],
        "provider_not_found"
    );
    assert_eq!(
        doctor_check(&report, "guide_encoder")["reason"],
        "provider_not_found"
    );
    assert_eq!(report["guide"]["muxed_track"], false);
    assert_eq!(report["guide"]["sibling_wav"]["status"], "pass");
    assert_eq!(report["guide"]["sibling_wav"]["muxed"], false);
    assert_eq!(
        report["guide"]["sibling_wav"]["available_without_ffmpeg"],
        true
    );
    assert_eq!(report["guide"]["sibling_wav"]["sample_rate"], 48000);
    // The film report (plan/clock surface) still evaluates.
    let film_out = run_cli(
        &["film", film.to_str().unwrap()],
        Some(&empty_bin),
        &work,
        None,
    );
    assert_eq!(
        film_out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&film_out.stderr)
    );
    assert!(stdout_json(&film_out).get("shots").is_some());
    // plan still produces its report (0 satisfied, 2 unsatisfied data).
    let plan_out = run_cli(
        &["plan", puerto.to_str().unwrap()],
        Some(&empty_bin),
        &work,
        None,
    );
    assert!(
        matches!(plan_out.status.code(), Some(0) | Some(2)),
        "plan emitted a verdict, not a provider failure: {:?} {}",
        plan_out.status,
        String::from_utf8_lossy(&plan_out.stderr)
    );
    assert!(stdout_json(&plan_out).get("status").is_some());
    // The clock still resolves exactly.
    let clock_out = run_cli(
        &["clock-range", film.to_str().unwrap(), "0", "10"],
        Some(&empty_bin),
        &work,
        None,
    );
    assert_eq!(
        clock_out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&clock_out.stderr)
    );
    assert_eq!(
        stdout_json(&clock_out)["schema"],
        "saiakera.film.clock-range.v1"
    );
    // The native PCM WAV publishes with no encoder involved.
    let wav = work.join("pista.wav");
    let sound_out = run_cli(
        &["sound", film.to_str().unwrap(), wav.to_str().unwrap()],
        Some(&empty_bin),
        &work,
        None,
    );
    assert_eq!(
        sound_out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&sound_out.stderr)
    );
    let bytes = std::fs::read(&wav).expect("wav written");
    assert_eq!(&bytes[0..4], b"RIFF");
    assert_eq!(
        u16::from_le_bytes([bytes[20], bytes[21]]),
        1,
        "PCM format tag"
    );
    assert_eq!(u16::from_le_bytes([bytes[22], bytes[23]]), 2, "stereo");
    assert_eq!(
        u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]),
        48000
    );
    assert_eq!(u16::from_le_bytes([bytes[34], bytes[35]]), 16, "s16le");
    assert!(bytes.len() > 44);
    // A guide encode fails closed: no MP4, no manifest,
    // and no half-published sister WAV either.
    let guide_out = run_cli(
        &["guide", film.to_str().unwrap(), "noguide.mp4", "--sound"],
        Some(&empty_bin),
        &work,
        None,
    );
    assert_eq!(guide_out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&guide_out.stderr);
    assert!(stderr.contains("encoder_unavailable"), "{stderr}");
    assert!(stderr.contains("provider_not_found"), "{stderr}");
    assert!(!work.join("noguide.mp4").exists());
    assert!(!work.join("noguide.manifest.json").exists());
    assert!(!work.join("noguide.sound.wav").exists());
    let _ = std::fs::remove_dir_all(&empty_bin);
    let _ = std::fs::remove_dir_all(&work);
}

/// The guide command itself rejects the exit-7 provider
/// before publishing anything.
#[cfg(unix)]
#[test]
fn sai211_guide_rejects_failed_provider_before_publishing() {
    let bin = scratch_dir("guide7-bin");
    write_stub(&bin, "ffmpeg", EXIT7_FFMPEG);
    write_stub(&bin, "ffprobe", VERSION_FFPROBE);
    let work = scratch_dir("guide7-work");
    let film = example("two-views.json");
    let output = run_cli(
        &["guide", film.to_str().unwrap(), "guia.mp4"],
        Some(&bin),
        &work,
        None,
    );
    assert_eq!(
        output.status.code(),
        Some(1),
        "stdout: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("encoder_unavailable"), "{stderr}");
    assert!(stderr.contains("provider_exit_failed"), "{stderr}");
    assert!(
        entries(&work).is_empty(),
        "nothing published: {:?}",
        entries(&work)
    );
    let _ = std::fs::remove_dir_all(&bin);
    let _ = std::fs::remove_dir_all(&work);
}

#[test]
fn sai211_doctor_usage_errors_stay_structured() {
    let work = scratch_dir("usage-work");
    for args in [
        vec!["doctor", "--verify"],
        vec!["doctor", "--for", "guide.mp4", "--bogus"],
        vec!["doctor", "--for", "movie.mov", "--json"],
        vec!["doctor", "--for"],
    ] {
        let output = run_cli(&args, None, &work, None);
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert!(
            output.stdout.is_empty(),
            "no report on usage error: {args:?}"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        let error: Value = serde_json::from_str(&stderr)
            .unwrap_or_else(|e| panic!("structured error for {args:?} ({e}): {stderr}"));
        assert_eq!(error["error"]["code"], "usage_error", "{args:?}");
        assert_eq!(error["error"]["path"], "doctor", "{args:?}");
    }
    assert!(entries(&work).is_empty());
    let _ = std::fs::remove_dir_all(&work);
}
