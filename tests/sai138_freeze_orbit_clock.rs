//! SAI-138: the bundled freeze-orbit manifests declare the sampled
//! clock on every attributed frame, not only at the keyframes.
//!
//! The declared mapping of shot B reads worlds 48..=83 (exclusive
//! end 84) while its montage interval ends at 120. A second clock
//! that holds world 48 over the first segment agrees with the
//! declared one at the keys (worlds 48/60/83) yet differs at every
//! frame in between, so equivalence must be compared frame by
//! frame — never by keys alone.

use saiakera::film::{Film, LocalFrame};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

fn fixture(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(relative)
}

fn read_json(relative: &str) -> Value {
    let bytes = fs::read(fixture(relative)).expect("fixture reads");
    serde_json::from_slice(&bytes).expect("fixture parses")
}

/// Pins one bundled manifest to the film clock: every shot declares
/// the sampled world end, and every attributed frame matches the
/// source mapping where both exist.
fn check_manifest(film: &Film, manifest: &Value, name: &str) {
    assert_eq!(manifest["frames"], film.frames(), "{name} frames");
    let shots = manifest["shots"].as_array().expect("shots array");
    assert_eq!(shots.len(), film.shots.len(), "{name} shot count");
    for (info, shot) in shots.iter().zip(&film.shots) {
        assert_eq!(
            info["id"].as_str(),
            Some(shot.id.as_str()),
            "{name} shot id"
        );
        assert_eq!(
            info["world_origin"],
            shot.world_origin,
            "{name} {} world_origin",
            shot.id.as_str()
        );
        assert_eq!(
            info["world_end"],
            shot.world_interval().end,
            "{name} {} world_end is the sampled end, not the identity shift",
            shot.id.as_str()
        );
    }
    let attribution = manifest["frame_attribution"]
        .as_array()
        .expect("frame_attribution array");
    assert_eq!(
        attribution.len() as u32,
        film.frames(),
        "{name} attribution covers every frame"
    );
    for entry in attribution {
        let frame = entry["frame"].as_u64().expect("frame index") as u32;
        let p = film
            .locate(frame)
            .unwrap_or_else(|e| panic!("{name} frame {frame}: {e}"));
        assert_eq!(
            entry["shot"].as_str(),
            Some(p.shot.id.as_str()),
            "{name} frame {frame} shot"
        );
        assert_eq!(
            entry["local_frame"], p.local_frame,
            "{name} frame {frame} local"
        );
        assert_eq!(
            entry["world_frame"], p.world_frame,
            "{name} frame {frame} world follows the source mapping"
        );
    }
}

#[test]
fn freeze_orbit_manifests_match_the_sampled_clock_on_every_frame() {
    let dir = "docs/examples/action-cinema/articulated-motion/05-freeze-orbit";
    // The rehearsal document embeds the film that generated the
    // bundled manifests; its shot B declares the freeze mapping.
    let rehearsal = read_json(&format!("{dir}/bullet.json"));
    let declared: Film = serde_json::from_value(rehearsal["film"].clone()).unwrap();
    declared.validate().unwrap();
    assert_eq!(declared.shots[1].world_interval().end, 84);

    // Alternate clock with the same keys: holding world 48 over
    // locals 0..12 agrees at worlds 48/60/83 yet reads 48 where the
    // declared clock advances 49..59 (montage 49..59).
    let mut alternate_doc = read_json(&format!("{dir}/bullet-film.json"));
    alternate_doc["shots"][1]["time_mapping"]["segments"][0]["rate"]["numerator"] = Value::from(0);
    let alternate: Film = serde_json::from_value(alternate_doc).unwrap();
    let (declared_b, alternate_b) = (&declared.shots[1], &alternate.shots[1]);
    for local in [0u32, 12, 71] {
        assert_eq!(
            declared_b.world_of_local(LocalFrame(local)),
            alternate_b.world_of_local(LocalFrame(local)),
            "clocks share the key at local {local}"
        );
    }
    for local in 1..12u32 {
        assert_ne!(
            declared_b.world_of_local(LocalFrame(local)),
            alternate_b.world_of_local(LocalFrame(local)),
            "clocks must not certify equivalence: they differ at \
             local {local} (montage {})",
            48 + local
        );
    }

    for name in ["bullet", "bullet-wide"] {
        let manifest = read_json(&format!("{dir}/{name}.manifest.json"));
        check_manifest(&declared, &manifest, name);
    }
    let guide = read_json(&format!("{dir}/package-a/guide.manifest.json"));
    check_manifest(&declared, &guide, "package-a guide");
}
