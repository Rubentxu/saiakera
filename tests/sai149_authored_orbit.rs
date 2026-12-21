//! SAI-149 public surface: an authored orbit on a rehearsal shot
//! preserves the declared direction and angular span — a full
//! revolution included — over its local window, endpoints held
//! outside the move, while the world clock may freeze beneath
//! it. Endpoint-only orbital shots keep the shortest arc.
//!
//! Reference move (AC4): local window [36, 84), target at rest,
//! horizontal radius 4 m, height 1.3 m, smooth easing. Relative
//! azimuths: 0° at F36, ±180° at F60, ±360° (the start position,
//! reached through the turn) at F84; the quarter-turn positions
//! are exact at the resolver level (modules unit tests).
use saiakera::modules::rehearsal::{PreparedRehearsal, Rehearsal, ResolvedSample};
use saiakera::modules::{INVALID_DIMENSION, UNKNOWN_INSTANCE};
use serde_json::{Value, json};

/// One-shot 96-frame rehearsal document in JSON form, authored
/// orbit included; tests mutate the value before parsing. The
/// subject `carro` crosses +X over the world clock (0..95).
fn authored_doc(yaw_deg: i32) -> Value {
    json!({
        "version": 1,
        "name": "sai149",
        "escena": {
            "version": 1,
            "name": "sai149-escena",
            "road": { "x_limits": [-9, 9], "z_limits": [-4.5, 4.5] },
            "camera": { "eye": [0, 24, 0], "target": [0, 0, 0], "fov_deg": 38, "up": [0, 0, -1] },
            "subject": "carro",
            "instances": [
                { "id": "bloque", "form": "box", "size": [6, 0.6, 3], "position": [0, -0.3, 3] },
                { "id": "carro", "form": "box", "size": [2.4, 1.4, 1.6], "position": [-3.5, 0, 0],
                  "trayectoria": { "claves": [
                    { "fotograma": 0, "posicion": [-3.5, 0, 0] },
                    { "fotograma": 95, "posicion": [3.5, 0, 0] }
                  ] } }
            ]
        },
        "pelicula": {
            "version": 1, "film": "sai149", "fps": 24, "subject": "probe",
            "shots": [
                { "id": "A", "start": 0, "end": 96, "world_origin": 0, "camera_end_cm": 0 }
            ]
        },
        "camaras": [
            { "id": "A",
              "camera": { "eye": [0, 1.3, 4], "target": [0, 0, 0], "fov_deg": 38, "mode": "orbital" },
              "orbit": { "from": 36, "until": 84, "target": [0, 0, 0],
                         "yaw_deg": yaw_deg, "radius": 4, "height": 1.3, "easing": "smooth" } }
        ]
    })
}

fn rehearsal(doc: &Value) -> Rehearsal {
    serde_json::from_value(doc.clone()).unwrap()
}

type Eye = (f32, f32, f32);

fn eye_of(sample: &ResolvedSample) -> Eye {
    (
        sample.camera.eye.x,
        sample.camera.eye.y,
        sample.camera.eye.z,
    )
}

fn bits(eye: Eye) -> (u32, u32, u32) {
    (eye.0.to_bits(), eye.1.to_bits(), eye.2.to_bits())
}

fn assert_eye_near(actual: Eye, expected: Eye, what: &str) {
    let d =
        glam::vec3(actual.0, actual.1, actual.2) - glam::vec3(expected.0, expected.1, expected.2);
    assert!(d.length() < 1.0e-4, "{what}: {actual:?} != {expected:?}");
}

/// Relative azimuth of `eye` around `anchor` in degrees, under
/// the default up (0° toward +Z, growing toward +X).
fn relative_azimuth_deg(eye: Eye, anchor: Eye) -> f32 {
    (eye.0 - anchor.0).atan2(eye.2 - anchor.2).to_degrees()
}

#[test]
fn sai149_authored_full_turn_both_signs_hold_and_seek() {
    for yaw_deg in [360, -360] {
        let doc = rehearsal(&authored_doc(yaw_deg));
        doc.validate().unwrap();
        let sampler = PreparedRehearsal::new(&doc);
        let at = |frame: u32| sampler.sample(frame).unwrap();
        // First and last samples hold the window endpoints.
        assert_eye_near(eye_of(&at(0)), (0.0, 1.3, 4.0), "F0 hold y={yaw_deg}");
        assert_eye_near(eye_of(&at(95)), (0.0, 1.3, 4.0), "F95 hold y={yaw_deg}");
        // AC4 samples: F36 start, F60 opposite, F84 back at start.
        assert_eye_near(eye_of(&at(36)), (0.0, 1.3, 4.0), "F36 y={yaw_deg}");
        assert_eye_near(eye_of(&at(60)), (0.0, 1.3, -4.0), "F60 y={yaw_deg}");
        assert_eye_near(eye_of(&at(84)), (0.0, 1.3, 4.0), "F84 y={yaw_deg}");
        assert_eq!(at(36).camera_u, 0.0, "y={yaw_deg}");
        assert_eq!(at(60).camera_u, 0.5, "y={yaw_deg}");
        assert_eq!(at(84).camera_u, 1.0, "y={yaw_deg}");
        // Approaching the end, the sign of the turn still shows:
        // +360 arrives from −X, −360 from +X.
        let near_end = eye_of(&at(83));
        if yaw_deg > 0 {
            assert!(near_end.0 < -0.01, "+360 F83 x={:?}", near_end.0);
            assert!((relative_azimuth_deg(near_end, (0.0, 0.0, 0.0)) + 0.5).abs() < 1.0);
        } else {
            assert!(near_end.0 > 0.01, "-360 F83 x={:?}", near_end.0);
        }
        // Out-of-order seeks reproduce the same camera bit-exact.
        let first60 = bits(eye_of(&at(60)));
        let _ = at(36);
        let _ = at(0);
        assert_eq!(
            bits(eye_of(&at(60))),
            first60,
            "seek 60,36,0,60 y={yaw_deg}"
        );
    }
}

#[test]
fn sai149_camera_continues_during_world_freeze() {
    let mut value = authored_doc(360);
    value["pelicula"]["shots"][0]["time_mapping"] = json!({
        "interpolation": "hold",
        "segments": [
            { "local_start": 0, "local_end": 48, "rate": { "numerator": 1, "denominator": 1 }, "world_at_start": 0 },
            { "local_start": 48, "local_end": 96, "rate": { "numerator": 0, "denominator": 1 }, "world_at_start": 48 }
        ]
    });
    let doc = rehearsal(&value);
    doc.validate().unwrap();
    let sampler = PreparedRehearsal::new(&doc);
    let at60 = sampler.sample(60).unwrap();
    let at72 = sampler.sample(72).unwrap();
    // The second segment holds world 48: one frozen pose...
    assert_eq!(at60.world_frame, 48);
    assert_eq!(at72.world_frame, 48);
    assert_eq!(at60.pose_digest, at72.pose_digest, "one frozen world pose");
    // ...while the authored camera keeps sweeping its window.
    assert!(
        (eye_of(&at60).0 - eye_of(&at72).0).abs() > 1.0
            || (eye_of(&at60).2 - eye_of(&at72).2).abs() > 1.0,
        "camera moved in the hold: {:?} -> {:?}",
        eye_of(&at60),
        eye_of(&at72)
    );
    assert_eq!(at60.camera_u, 0.5);
    assert!(at72.camera_u > at60.camera_u);
}

#[test]
fn sai149_authored_orbit_tracks_moving_subject() {
    let mut value = authored_doc(360);
    value["camaras"][0]["orbit"]["target_actor"] = json!("carro");
    let doc = rehearsal(&value);
    doc.validate().unwrap();
    let sampler = PreparedRehearsal::new(&doc);
    let at = |frame: u32| sampler.sample(frame).unwrap();
    let (s36, s60, s84) = (at(36), at(60), at(84));
    // The anchor itself moves with the subject across the window.
    assert!(
        s36.camera.target.x < s84.camera.target.x - 1.0,
        "anchor carried: {} -> {}",
        s36.camera.target.x,
        s84.camera.target.x
    );
    // Relative to the moving anchor the AC4 positions hold.
    let relative = |s: &ResolvedSample| {
        (
            s.camera.eye.x - s.camera.target.x,
            s.camera.eye.y - s.camera.target.y,
            s.camera.eye.z - s.camera.target.z,
        )
    };
    assert_eye_near(relative(&s36), (0.0, 1.3, 4.0), "F36 relative");
    assert_eye_near(relative(&s60), (0.0, 1.3, -4.0), "F60 relative");
    assert_eye_near(relative(&s84), (0.0, 1.3, 4.0), "F84 relative");
    // No axis flip while tracking: the declared vertical rules
    // at every sample (the used up is its projection normal to
    // the tilted gaze, still pointing world +Y, never a reserve).
    for sample in [&s36, &s60, &s84] {
        assert_eq!(sample.camera.vertical.name(), "declarada");
        assert!(
            sample.camera.up.y > 0.9,
            "up flipped: {:?}",
            sample.camera.up
        );
    }
}

#[test]
fn sai149_single_frame_shot_and_fixed_camera() {
    let mut value = authored_doc(360);
    value["pelicula"]["shots"] = json!([
        { "id": "A", "start": 0, "end": 1, "world_origin": 0, "camera_end_cm": 0 },
        { "id": "B", "start": 1, "end": 96, "world_origin": 1, "camera_end_cm": 0 }
    ]);
    value["camaras"][0]["orbit"]["from"] = json!(0);
    value["camaras"][0]["orbit"]["until"] = json!(1);
    value["camaras"] = json!([
        { "id": "A",
          "camera": { "eye": [0, 1.3, 4], "target": [0, 0, 0], "fov_deg": 38, "mode": "orbital" },
          "orbit": { "from": 0, "until": 1, "target": [0, 0, 0],
                     "yaw_deg": 360, "radius": 4, "height": 1.3, "easing": "smooth" } },
        { "id": "B",
          "camera": { "eye": [0, 1.3, 4], "target": [0, 0, 0], "fov_deg": 38, "mode": "fija" } }
    ]);
    let doc = rehearsal(&value);
    doc.validate().unwrap();
    let sampler = PreparedRehearsal::new(&doc);
    // A one-frame shot samples its authored start, never NaN.
    let only = sampler.sample(0).unwrap();
    assert_eye_near(eye_of(&only), (0.0, 1.3, 4.0), "single-frame start");
    assert_eq!(only.camera_u, 0.0);
    // The fixed camera of shot B stays fixed on every sample.
    let first = bits(eye_of(&sampler.sample(1).unwrap()));
    for frame in [36, 60, 84, 95] {
        assert_eq!(
            bits(eye_of(&sampler.sample(frame).unwrap())),
            first,
            "fixed F{frame}"
        );
    }
}

#[test]
fn sai149_authored_orbit_rejections_name_their_datum() {
    let check = |mutate: &dyn Fn(&mut Value), code: &str, datum: &str, what: &str| {
        let mut value = authored_doc(360);
        mutate(&mut value);
        let err = rehearsal(&value).validate().unwrap_err();
        assert_eq!(err.code, code, "{what}: {err:?}");
        assert_eq!(err.path.as_deref(), Some(datum), "{what}: {err:?}");
    };
    check(
        &|v| v["camaras"][0]["orbit"]["yaw_deg"] = json!(361),
        INVALID_DIMENSION,
        "camaras[0].orbit.yaw_deg",
        "span over one turn",
    );
    check(
        &|v| v["camaras"][0]["orbit"]["radius"] = json!(0),
        INVALID_DIMENSION,
        "camaras[0].orbit.radius",
        "zero radius",
    );
    check(
        &|v| v["camaras"][0]["orbit"]["height"] = json!(100),
        INVALID_DIMENSION,
        "camaras[0].orbit.height",
        "elevation past the stable-up bound",
    );
    check(
        &|v| v["camaras"][0]["orbit"]["until"] = json!(36),
        INVALID_DIMENSION,
        "camaras[0].orbit.until",
        "empty window",
    );
    check(
        &|v| v["camaras"][0]["orbit"]["until"] = json!(97),
        INVALID_DIMENSION,
        "camaras[0].orbit.until",
        "window past the shot",
    );
    check(
        &|v| v["camaras"][0]["camera"]["eye_end"] = json!([0, 1.3, -4]),
        INVALID_DIMENSION,
        "camaras[0].camera.eye_end",
        "endpoint extreme with authored orbit",
    );
    check(
        &|v| v["camaras"][0]["camera"]["mode"] = json!("fija"),
        INVALID_DIMENSION,
        "camaras[0].orbit",
        "authored orbit under fixed mode",
    );
    check(
        &|v| {
            v["camaras"][0]["camera"]["mode"] = json!("path");
            v["camaras"][0]["path"] = json!({
                "sampling": "lineal",
                "keys": [
                    { "u": 0, "eye": [0, 1.3, 4], "target": [0, 0, 0] },
                    { "u": 1, "eye": [0, 1.3, 4], "target": [0, 0, 0] }
                ]
            });
        },
        INVALID_DIMENSION,
        "camaras[0].orbit",
        "authored orbit together with a path",
    );
    check(
        &|v| v["camaras"][0]["orbit"]["target_actor"] = json!("fantasma"),
        UNKNOWN_INSTANCE,
        "camaras[0].orbit.target_actor",
        "unknown anchor actor",
    );
}

#[test]
fn sai149_authored_orbit_round_trips_and_endpoints_stay_shortest() {
    let doc = rehearsal(&authored_doc(360));
    let text = serde_json::to_string(&doc).unwrap();
    assert!(text.contains("\"orbit\""), "{text}");
    assert!(text.contains("\"yaw_deg\":360.0"), "{text}");
    assert!(text.contains("\"suave\""), "published easing: {text}");
    let again: Rehearsal = serde_json::from_str(&text).unwrap();
    again.validate().unwrap();
    assert_eq!(serde_json::to_string(&again).unwrap(), text);
    let (before, after) = (PreparedRehearsal::new(&doc), PreparedRehearsal::new(&again));
    for frame in [36, 60, 84] {
        assert_eq!(
            bits(eye_of(&before.sample(frame).unwrap())),
            bits(eye_of(&after.sample(frame).unwrap())),
            "round-trip F{frame}"
        );
    }
    // Endpoint-only orbital shots gain no orbit key and keep the
    // shortest arc: the midpoint of eye [0,1.3,4] -> [0,1.3,-4]
    // is a ±90° position (the exact-180° tie resolves to −90°,
    // through −X, per `OrbitSpec::from_endpoints`), never a
    // hidden full turn.
    let mut endpoint = authored_doc(360);
    endpoint["camaras"][0]
        .as_object_mut()
        .unwrap()
        .remove("orbit");
    endpoint["camaras"][0]["camera"]["eye_end"] = json!([0, 1.3, -4]);
    let doc = rehearsal(&endpoint);
    doc.validate().unwrap();
    let text = serde_json::to_string(&doc).unwrap();
    assert!(
        !text.contains("\"orbit\""),
        "endpoint doc invents no orbit: {text}"
    );
    let sampler = PreparedRehearsal::new(&doc);
    // Shot progress at F48 is just past the midpoint (u = 48/95),
    // so the eye sits just past the −90° position (−4, 1.3, 0).
    let mid = eye_of(&sampler.sample(48).unwrap());
    assert!(
        mid.0 < -3.9 && mid.2 < 0.0 && (mid.1 - 1.3).abs() < 1.0e-4,
        "endpoint midpoint just past −90°: {mid:?}"
    );
}
