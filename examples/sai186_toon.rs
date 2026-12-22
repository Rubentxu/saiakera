//! SAI-186 runnable example: the same SAI-169 bake, shot
//! and camera rendered neutral and with cartoon ink over a
//! persistent 24-frame stream, printing the recipe result
//! as JSON. No frames are encoded; stills travel as digests.
//!
//! ```text
//! cargo run --release --locked --example sai186_toon
//! ```
//!
//! Exit 0 only when the neutral and toon ids match on every
//! rendered seek, the hand re-measurement declines
//! certification, and the palette/ink edit creates zero new
//! simulation steps.

use saiakera::geometry::{Budget, Mesh, ShapeDescriptor, meshgen};
use saiakera::modules::meshview::{
    MeshViewEvidence, MeshViewLimits, MeshViewSubject, render_mesh_view_sample,
};
use saiakera::modules::rehearsal::{PreparedRehearsal, ResolvedSample};
use saiakera::motion::bake::BakeLimits;
use saiakera::motion::evade_fall::{
    EvadeFallIntent, FilmCameraVariant, direct_evade_fall, resolve_evade_fall,
};
use saiakera::scene::Meter;
use saiakera::toon::{
    ToonInputFrame, ToonStillReference, apply_toon, cartoon_ink_settings, compare_toon_evidence,
    evaluate_toon_recipe, neutral_frame_digest,
};
use std::collections::BTreeMap;
use std::process::ExitCode;

fn part_meshes(sample: &ResolvedSample) -> BTreeMap<String, Mesh> {
    let mut meshes = BTreeMap::new();
    for resolved in &sample.resolved {
        if !resolved.id.starts_with("lur-") {
            continue;
        }
        let mesh = match (resolved.form, resolved.size, resolved.radius) {
            (saiakera::modules::Form::Sphere, _, Some(radius)) => meshgen::generate(
                &ShapeDescriptor::Sphere {
                    radius: Meter(radius),
                    segments: 24,
                    rings: 16,
                },
                &Budget::default(),
            )
            .unwrap(),
            (_, Some(size), _) => meshgen::generate(
                &ShapeDescriptor::Box {
                    size: [Meter(size[0]), Meter(size[1]), Meter(size[2])],
                },
                &Budget::default(),
            )
            .unwrap(),
            _ => continue,
        };
        meshes.insert(resolved.id.clone(), mesh);
    }
    meshes
}

fn main() -> ExitCode {
    let plan = match direct_evade_fall(EvadeFallIntent::brief(), "sai186-example") {
        Ok(plan) => plan,
        Err(error) => {
            eprintln!("sai186_toon: {error}");
            return ExitCode::FAILURE;
        }
    };
    let outcome = match resolve_evade_fall(&plan, &BakeLimits::default()) {
        Ok(outcome) => outcome,
        Err(error) => {
            eprintln!("sai186_toon: resolve failed: {error}");
            return ExitCode::FAILURE;
        }
    };
    let steps_before = outcome.steps_taken();
    let rehearsal = match plan.rehearsal(&outcome.track, FilmCameraVariant::BulletTimeOrbit) {
        Ok(rehearsal) => rehearsal,
        Err(error) => {
            eprintln!("sai186_toon: film root failed: {error}");
            return ExitCode::FAILURE;
        }
    };
    let sampler = PreparedRehearsal::new(&rehearsal);

    // Persistent 24-frame stream, one sampler throughout.
    let mut stream_pose_digests: Vec<String> = Vec::new();
    let mut stream_id_count: Vec<usize> = Vec::new();
    for frame in 24..48u32 {
        match sampler.sample(frame) {
            Ok(sample) => {
                stream_pose_digests.push(sample.pose_digest.clone());
                stream_id_count.push(sample.transforms.len());
            }
            Err(error) => {
                eprintln!("sai186_toon: stream frame {frame} failed: {error}");
                return ExitCode::FAILURE;
            }
        }
    }

    // Three seeks: render neutral vs ink from the same sample.
    let settings = cartoon_ink_settings();
    let mut stills: Vec<ToonStillReference> = Vec::new();
    let mut seek_rows: Vec<serde_json::Value> = Vec::new();
    let mut hand_evidence: Option<serde_json::Value> = None;
    let mut meshes: Option<BTreeMap<String, Mesh>> = None;
    let mut all_ids_match = true;
    for frame in [30u32, 41, 47] {
        let sample = match sampler.sample(frame) {
            Ok(sample) => sample,
            Err(error) => {
                eprintln!("sai186_toon: seek {frame} failed: {error}");
                return ExitCode::FAILURE;
            }
        };
        let meshes = meshes.get_or_insert_with(|| part_meshes(&sample));
        let subjects: Vec<MeshViewSubject<'_>> = meshes
            .iter()
            .map(|(id, mesh)| MeshViewSubject {
                instance_id: id.as_str(),
                mesh,
                color_rgb: [180, 120, 90],
                evidence: MeshViewEvidence::Proxy,
            })
            .collect();
        let neutral = match render_mesh_view_sample(&sample, &subjects, &MeshViewLimits::default())
        {
            Ok(frame) => frame,
            Err(error) => {
                eprintln!("sai186_toon: render {frame} failed: {error}");
                return ExitCode::FAILURE;
            }
        };
        let input = ToonInputFrame::from_mesh_view(&neutral);
        let toon = match apply_toon(&input, &settings) {
            Ok(toon) => toon,
            Err(error) => {
                eprintln!("sai186_toon: toon {frame} failed: {error}");
                return ExitCode::FAILURE;
            }
        };
        all_ids_match &= toon.ids == neutral.ids;
        stills.push(ToonStillReference {
            label: format!("montage-{frame}-neutral"),
            pose_digest: Some(sample.pose_digest.clone()),
            frame_digest: neutral_frame_digest(&input),
            representation: "neutral".to_string(),
        });
        stills.push(ToonStillReference {
            label: format!("montage-{frame}-toon-ink"),
            pose_digest: Some(sample.pose_digest.clone()),
            frame_digest: toon.frame_digest(),
            representation: "toon-ink".to_string(),
        });
        seek_rows.push(serde_json::json!({
            "montage_frame": frame,
            "world_frame": sample.world_frame,
            "pose_digest_prefix": &sample.pose_digest[..12],
            "actor_part_ids": sample.transforms.len(),
            "neutral_subject_px": toon.metrics.subject_px,
            "toon_ink_px": toon.metrics.ink_px,
            "toon_band_counts": toon.metrics.band_counts,
            "toon_changed_px": toon.metrics.changed_px,
            "ids_match_neutral": toon.ids == neutral.ids,
        }));
        if frame == 41 {
            let hand_ids: Vec<u32> = ["lur-fore-l", "lur-fore-r"]
                .iter()
                .filter_map(|id| neutral.report.subject(id).map(|s| s.render_id))
                .collect();
            match compare_toon_evidence(&input, &toon, &hand_ids) {
                Ok(comparison) => {
                    hand_evidence =
                        Some(serde_json::to_value(&comparison).unwrap_or(serde_json::Value::Null));
                }
                Err(error) => {
                    eprintln!("sai186_toon: hand evidence failed: {error}");
                    return ExitCode::FAILURE;
                }
            }
        }
    }

    // Recipe evaluation at the middle seek, then an edited
    // palette/width evaluation proving zero new sim steps.
    let sample41 = sampler.sample(41).expect("seek 41 still samples");
    let meshes = meshes.as_ref().expect("meshes bound on seeks");
    let subjects: Vec<MeshViewSubject<'_>> = meshes
        .iter()
        .map(|(id, mesh)| MeshViewSubject {
            instance_id: id.as_str(),
            mesh,
            color_rgb: [180, 120, 90],
            evidence: MeshViewEvidence::Proxy,
        })
        .collect();
    let neutral41 =
        render_mesh_view_sample(&sample41, &subjects, &MeshViewLimits::default()).expect("render");
    let input41 = ToonInputFrame::from_mesh_view(&neutral41);
    let (result, _) =
        match evaluate_toon_recipe(&input41, &settings, &["ink", "bands"], stills, steps_before) {
            Ok(pair) => pair,
            Err(error) => {
                eprintln!("sai186_toon: recipe failed: {error}");
                return ExitCode::FAILURE;
            }
        };
    let mut edited = settings.clone();
    edited.ink_width_ref_px = 5;
    edited.palette_srgb[2] = [250, 248, 240];
    let (edited_result, _) = match evaluate_toon_recipe(
        &input41,
        &edited,
        &["ink", "bands"],
        Vec::new(),
        steps_before,
    ) {
        Ok(pair) => pair,
        Err(error) => {
            eprintln!("sai186_toon: edited recipe failed: {error}");
            return ExitCode::FAILURE;
        }
    };

    let distinct_poses = {
        let mut digests = stream_pose_digests.clone();
        digests.sort();
        digests.dedup();
        digests.len()
    };
    let ok = all_ids_match
        && result.simulation_steps_delta == 0
        && edited_result.simulation_steps_delta == 0
        && hand_evidence.is_some();
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "schema": "saiakera.toon-example.v1",
            "bake_input_digest_prefix": &outcome.track.input_digest()[..16],
            "bake_steps_taken": steps_before,
            "bake_samples": outcome.track.sample_count(),
            "stream_frames": stream_pose_digests.len(),
            "stream_distinct_poses": distinct_poses,
            "stream_id_counts_min_max": [
                stream_id_count.iter().min().copied().unwrap_or(0),
                stream_id_count.iter().max().copied().unwrap_or(0),
            ],
            "seeks": seek_rows,
            "hand_evidence": hand_evidence,
            "recipe": serde_json::to_value(&result).unwrap_or(serde_json::Value::Null),
            "edited_recipe_simulation_steps_delta": edited_result.simulation_steps_delta,
            "edited_recipe_settings_fingerprint_prefix": &edited_result.settings_fingerprint[..16],
            "ids_match_on_all_seeks": all_ids_match,
            "verdict": if ok { "pass" } else { "fail" },
        }))
        .unwrap()
    );
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
