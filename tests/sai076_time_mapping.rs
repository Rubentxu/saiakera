//! SAI-076 public surface: the declared JSON time mapping over the
//! film clock, legacy equivalence, and the typed orbital camera.
//!
//! The montage clock still tiles the assembly and the world clock
//! still names the one action timeline; a shot's mapping only says
//! which world position each local frame reads.
use saiakera::film::{Film, INVALID_TIME_MAPPING, MontageFrame};
use saiakera::geometry::Radian;
use saiakera::modules::{Camera, CameraMode, OrbitSpec, axis_side, camera_at, camera_at_orbit};
use saiakera::scene::Meter;

const LEGACY: &str = r#"{
  "version": 1, "film": "puerto-corte", "fps": 24,
  "shots": [
    {"id": "A", "start": 0, "end": 12, "world_origin": 0, "camera_end_cm": 200},
    {"id": "B", "start": 12, "end": 24, "world_origin": 12, "camera_end_cm": 400}
  ]
}"#;

const IDENTITY_MAPPED: &str = r#"{
  "version": 1, "film": "puerto-corte", "fps": 24,
  "shots": [
    {"id": "A", "start": 0, "end": 12, "world_origin": 0, "camera_end_cm": 200,
     "time_mapping": {"interpolation": "hold", "segments": [
       {"local_start": 0, "local_end": 12, "rate": {"numerator": 1, "denominator": 1}, "world_at_start": 0}]}},
    {"id": "B", "start": 12, "end": 24, "world_origin": 12, "camera_end_cm": 400}
  ]
}"#;

#[test]
fn legacy_film_without_mapping_resolves_identically_to_identity_mapping() {
    let legacy: Film = serde_json::from_str(LEGACY).unwrap();
    let mapped: Film = serde_json::from_str(IDENTITY_MAPPED).unwrap();
    legacy.validate().unwrap();
    mapped.validate().unwrap();
    assert!(legacy.shots[0].time_mapping.is_none());
    assert!(mapped.shots[0].time_mapping.is_some());
    for frame in 0..24 {
        let a = legacy.query(frame).unwrap();
        let b = mapped.query(frame).unwrap();
        assert_eq!(a.world_frame, b.world_frame, "frame {frame}");
        assert_eq!(a.world_time, b.world_time, "frame {frame}");
        assert_eq!(a.montage_time, b.montage_time, "frame {frame}");
        assert_eq!(a.local_frame, b.local_frame, "frame {frame}");
    }
    // Legacy JSON writes no mapping surface back.
    assert!(
        !serde_json::to_string(&legacy)
            .unwrap()
            .contains("time_mapping")
    );
}

#[test]
fn declared_slow_and_freeze_segments_read_known_world_frames() {
    let doc = r#"{
      "version": 1, "film": "puerto-corte", "fps": 24,
      "shots": [
        {"id": "A", "start": 0, "end": 12, "world_origin": 0, "camera_end_cm": 200,
         "time_mapping": {"interpolation": "linear", "segments": [
           {"local_start": 0, "local_end": 8, "rate": {"numerator": 1, "denominator": 2}, "world_at_start": 0},
           {"local_start": 8, "local_end": 12, "rate": {"numerator": 0, "denominator": 1}, "world_at_start": 4}]}}
      ]
    }"#;
    let film: Film = serde_json::from_str(doc).unwrap();
    film.validate().unwrap();
    // Slow 1/2 over locals 0..8 (worlds 0,0,1,1,2,2,3,3), then frozen at 4.
    let worlds: Vec<u32> = (0..12)
        .map(|f| film.query_montage(MontageFrame(f)).unwrap().world_frame)
        .collect();
    assert_eq!(worlds, vec![0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 4, 4]);
    // The manifest keeps the three clocks distinct.
    let report = film.report().unwrap();
    let info = report.shots[0].time_mapping.as_ref().unwrap();
    assert_eq!(
        (info.montage_interval.start, info.montage_interval.end),
        (0, 12)
    );
    assert_eq!(
        (info.local_interval.start, info.local_interval.end),
        (0, 12)
    );
    assert_eq!(info.world_interval.map(|w| (w.start, w.end)), Some((0, 5)));
    assert!(info.discontinuities.is_empty());
}

#[test]
fn invalid_declared_mapping_is_rejected_with_stable_code() {
    let doc = r#"{
      "version": 1, "film": "puerto-corte", "fps": 24,
      "shots": [
        {"id": "A", "start": 0, "end": 12, "world_origin": 0, "camera_end_cm": 200,
         "time_mapping": {"segments": [
           {"local_start": 0, "local_end": 5, "rate": {"numerator": 1, "denominator": 1}, "world_at_start": 0}]}}
      ]
    }"#;
    let film: Film = serde_json::from_str(doc).unwrap();
    let err = film.validate().unwrap_err();
    assert_eq!(err.code, INVALID_TIME_MAPPING, "{err}");
}

#[test]
fn orbital_camera_known_answers_and_axis_seam() {
    let spec = OrbitSpec {
        radius: Meter(2.0),
        radius_end: None,
        azimuth: Radian::ZERO,
        azimuth_end: Some(Radian::from_degrees(180.0)),
        elevation: Radian::ZERO,
        elevation_end: None,
    };
    let camera: Camera = serde_json::from_str(
        r#"{"eye":[0,0,2],"eye_end":[0,0,-2],"target":[0,0,0],"mode":"orbital"}"#,
    )
    .unwrap();
    assert_eq!(camera.mode, CameraMode::Orbital);
    let at_end = camera_at_orbit(&spec, &camera, &[], 1.0).unwrap();
    assert!((at_end.eye - glam::vec3(0.0, 0.0, -2.0)).length() < 1.0e-5);
    // The endpoint form resolves the same end eye.
    let by_mode = camera_at(&camera, &[], 1.0).unwrap();
    assert!((by_mode.eye - at_end.eye).length() < 1.0e-5);
    // Crossing the X axis flips the declared side evidence.
    let side_start = axis_side(
        camera_at(&camera, &[], 0.0).unwrap().eye,
        glam::Vec3::ZERO,
        glam::Vec3::X,
        glam::Vec3::Y,
    );
    let side_end = axis_side(by_mode.eye, glam::Vec3::ZERO, glam::Vec3::X, glam::Vec3::Y);
    assert!(
        side_start < 0.0 && side_end > 0.0,
        "{side_start} -> {side_end}"
    );
}
