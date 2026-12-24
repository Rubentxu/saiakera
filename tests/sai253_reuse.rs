//! SAI-253 (B02): reuse of candidates from unaffected
//! shots after a selective creative (camera) edit.
//!
//! SAI-250 sealed each shot's declared camera into the
//! conditioning pack, so a camera-only edit moves the
//! global `pack_digest` and used to stale *every*
//! candidate of the previous pack — including shots
//! the edit could not reach. This suite pins the
//! per-shot rule that replaced the global equality at
//! promotion:
//!
//! - a candidate binds its shot through
//!   `shot_dependency_digest` (its pack row, the pack
//!   facts applicable to the shot, its sealed frame
//!   facts, and the rows of world-overlapping
//!   dependent shots), recomputed over the current
//!   pack at promotion;
//! - editing shot A's camera leaves world-disjoint
//!   shots' candidates promotable against the new
//!   pack with **0 executor calls** in the promotion
//!   leg (no re-production, no re-conditioning);
//! - the edited shot's old candidate stays stale in
//!   both directions, and a re-conditioned candidate
//!   promotes;
//! - shots whose world intervals overlap share world
//!   frames and poses, so they invalidate together
//!   (transitively); merely adjacent intervals do not;
//! - a montage change moves `source_revision` and
//!   stales everything through the pre-existing
//!   expected-revision gate, unchanged;
//! - pre-SAI-253 candidates (no per-shot digest) keep
//!   the exact-pack rule only: promotable against
//!   their own pack digest, stale against any other.
//!
//! Every cell records real counters (counting fake
//! executor calls split into production vs promotion
//! legs), pack/pose/camera/per-shot digests and the
//! approval-pointer digest. The executor is the
//! shipped deterministic fake, labelled MOCK
//! (`deterministic-fake-mock` in every receipt); no
//! ComfyUI, Python, model or GPU ran, and no pixel
//! determinism is claimed — the seal binds
//! conditioning facts, not rendered bytes.

use saiakera::modules::rehearsal::Rehearsal;
use saiakera::rehearsal_exchange::{
    CandidateExecutor, ConditionedMediaRequest, ConditioningPack, DeterministicFakeExecutor,
    ExchangeResult, MediaCandidate, ProducedArtifact, STALE_REVISION, approved_candidate,
    approved_digest, condition_sample, conditioned_request, export_conditioning_pack,
    produce_candidate, promote_candidate, shot_dependency_digest, store_candidate,
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

struct CountingExecutor {
    calls: Arc<AtomicUsize>,
}

impl CandidateExecutor for CountingExecutor {
    fn produce(&self, request: &ConditionedMediaRequest) -> ExchangeResult<ProducedArtifact> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        DeterministicFakeExecutor.produce(request)
    }
}

static SEQ: AtomicUsize = AtomicUsize::new(0);

fn tmpdir(name: &str) -> PathBuf {
    let n = SEQ.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("sai253-{name}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn rehearsal(name: &str, shots: Value, cameras: Value, muestras: Value) -> Rehearsal {
    serde_json::from_value(json!({
        "version": 1,
        "name": name,
        "escena": {
            "version": 1,
            "name": format!("{name}-escena"),
            "road": { "x_limits": [-9, 9], "z_limits": [-1.5, 1.5] },
            "camera": { "eye": [0, 24, 0], "target": [0, 0, 0], "fov_deg": 38, "up": [0, 0, -1] },
            "subject": "carro",
            "instances": [
                { "id": "bloque", "form": "box", "size": [6, 0.6, 3], "position": [0, -0.3, 3] },
                { "id": "carro", "form": "box", "size": [2.4, 1.4, 1.6], "position": [-3.5, 0, 0],
                  "trayectoria": { "claves": [
                    { "fotograma": 0, "posicion": [-3.5, 0, 0] },
                    { "fotograma": 7, "posicion": [3.5, 0, 0] }
                  ] } }
            ]
        },
        "pelicula": {
            "version": 1, "film": name, "fps": 24, "subject": "probe",
            "continuity": { "preserve_direction": true, "min_displacement_px": 0.5 },
            "shots": shots
        },
        "camaras": cameras,
        "muestras": muestras
    }))
    .expect("fixture rehearsal parses")
}

fn cam(id: &str) -> Value {
    json!({ "id": id, "camera": { "eye": [0, 1, 8], "target": [0, 0, 0], "fov_deg": 38 } })
}

/// A/B/C on disjoint world intervals [0,4) [4,8) [8,12).
fn mini3() -> Rehearsal {
    rehearsal(
        "mini3",
        json!([
            { "id": "A", "start": 0, "end": 4, "world_origin": 0, "camera_end_cm": 0 },
            { "id": "B", "start": 4, "end": 8, "world_origin": 4, "camera_end_cm": 0 },
            { "id": "C", "start": 8, "end": 12, "world_origin": 8, "camera_end_cm": 0 }
        ]),
        json!([cam("A"), cam("B"), cam("C")]),
        json!([2, 6, 10]),
    )
}

/// X [0,4) and Y [2,6) overlap; W [5,9) overlaps Y
/// only (chained dependence on X); Z [12,16) disjoint.
fn mini_dep() -> Rehearsal {
    rehearsal(
        "mini-dep",
        json!([
            { "id": "X", "start": 0, "end": 4, "world_origin": 0, "camera_end_cm": 0 },
            { "id": "Y", "start": 4, "end": 8, "world_origin": 2, "camera_end_cm": 0 },
            { "id": "W", "start": 8, "end": 12, "world_origin": 5, "camera_end_cm": 0 },
            { "id": "Z", "start": 12, "end": 16, "world_origin": 12, "camera_end_cm": 0 }
        ]),
        json!([cam("X"), cam("Y"), cam("W"), cam("Z")]),
        json!([2, 4, 9, 14]),
    )
}

fn make_candidate(
    doc: &Rehearsal,
    pack: &ConditioningPack,
    frame: u32,
    executor: &CountingExecutor,
) -> MediaCandidate {
    let sample = condition_sample(doc, frame).expect("frame conditions");
    let request = conditioned_request(pack, &sample).expect("request binds");
    produce_candidate(pack, &request, executor).expect("candidate produces (MOCK executor)")
}

/// The per-shot digest the current pack derives for a
/// candidate's sealed frame facts (None when the shot
/// is absent — not expected in this suite).
fn recomputed(pack: &ConditioningPack, cand: &MediaCandidate) -> Option<String> {
    shot_dependency_digest(
        pack,
        &cand.shot,
        cand.montage_frame,
        cand.local_frame,
        cand.world_frame,
        &cand.pose_digest,
    )
    .ok()
}

struct Promotion {
    promoted: bool,
    code: Option<String>,
    pack_digest: Option<String>,
    shot_dependency_digest: Option<String>,
    executor_delta: usize,
}

fn try_promote(
    store: &Path,
    pack: &ConditioningPack,
    candidate_id: &str,
    calls: &AtomicUsize,
) -> Promotion {
    let before = calls.load(Ordering::SeqCst);
    let (promoted, code, pack_digest, shot_dep) =
        match promote_candidate(store, pack, candidate_id, &pack.source_revision) {
            Ok(receipt) => (
                true,
                None,
                Some(receipt.pack_digest),
                Some(receipt.shot_dependency_digest),
            ),
            Err(e) => (false, Some(e.code.to_string()), None, None),
        };
    Promotion {
        promoted,
        code,
        pack_digest,
        shot_dependency_digest: shot_dep,
        executor_delta: calls.load(Ordering::SeqCst) - before,
    }
}

fn cam_digest(pack: &ConditioningPack, shot: &str) -> String {
    pack.shot(shot).expect("shot row").camera_digest.clone()
}

fn approved_of(store: &Path) -> Option<String> {
    approved_digest(store).expect("approved digest reads")
}

#[test]
fn shot_level_reuse_matrix_after_selective_camera_edit() {
    let calls = Arc::new(AtomicUsize::new(0));
    let executor = CountingExecutor {
        calls: calls.clone(),
    };
    let mut cells: Vec<Value> = Vec::new();

    // ---------- Independent fixture: base ----------
    let doc = mini3();
    let pack0 = export_conditioning_pack(&doc).expect("pack0 exports");
    let store = tmpdir("indep-store");
    let cand_a = make_candidate(&doc, &pack0, 2, &executor);
    let cand_b = make_candidate(&doc, &pack0, 6, &executor);
    let cand_c = make_candidate(&doc, &pack0, 10, &executor);
    for cand in [&cand_a, &cand_b, &cand_c] {
        store_candidate(&store, cand).expect("candidate stores");
        assert_eq!(cand.backend, "deterministic-fake-mock");
        assert!(cand.shot_dependency_digest.len() == 64);
    }
    let base = try_promote(&store, &pack0, &cand_a.candidate_id, &calls);
    assert!(base.promoted, "base promotion: {:?}", base.code);
    assert_eq!(calls.load(Ordering::SeqCst), 3, "3 base productions");
    let base_approved = approved_of(&store).expect("approval exists");

    // Camera-only edit of shot A.
    let mut moved = mini3();
    moved.cameras[0].camera.eye = [0.0, 2.0, 8.0];
    let pack1 = export_conditioning_pack(&moved).expect("pack1 exports");
    assert_eq!(pack1.source_revision, pack0.source_revision);
    assert_ne!(pack1.pack_digest, pack0.pack_digest);
    assert_ne!(cam_digest(&pack1, "A"), cam_digest(&pack0, "A"));
    assert_eq!(cam_digest(&pack1, "B"), cam_digest(&pack0, "B"));
    assert_eq!(cam_digest(&pack1, "C"), cam_digest(&pack0, "C"));
    let sample_b2 = condition_sample(&moved, 6).expect("B resamples");
    assert_eq!(sample_b2.pose_digest, cand_b.pose_digest);
    assert_eq!(
        recomputed(&pack1, &cand_b).as_deref(),
        Some(cand_b.shot_dependency_digest.as_str())
    );
    assert_ne!(
        recomputed(&pack1, &cand_a).as_deref(),
        Some(cand_a.shot_dependency_digest.as_str())
    );

    // Cell 1: independent B promotes under the new pack, 0 executor calls.
    let p = try_promote(&store, &pack1, &cand_b.candidate_id, &calls);
    assert!(p.promoted, "independent B promotes: {:?}", p.code);
    assert_eq!(p.executor_delta, 0);
    assert_eq!(p.pack_digest.as_deref(), Some(pack1.pack_digest.as_str()));
    assert_ne!(cand_b.pack_digest, pack1.pack_digest);
    let approved_b = approved_of(&store).expect("approval exists");
    cells.push(json!({
        "id": 1, "fixture": "mini3 (A/B/C world-disjoint)",
        "change": "camera eye of shot A only ([0,1,8]->[0,2,8])",
        "expected": "independent shot B candidate promotable against the new pack with 0 executor calls (revalidate before regenerating)",
        "promoted": p.promoted, "code": p.code,
        "executor_calls_delta_promotion_leg": p.executor_delta,
        "executor_calls_delta_production_leg": 0,
        "pack_digest_changed": pack1.pack_digest != pack0.pack_digest,
        "source_revision_changed": pack1.source_revision != pack0.source_revision,
        "shot_a_camera_digest_changed": true, "shot_b_camera_digest_changed": false, "shot_c_camera_digest_changed": false,
        "candidate_shot": "B", "candidate_pack_digest": cand_b.pack_digest,
        "pack_digest_at_promotion": p.pack_digest,
        "candidate_shot_dependency_digest": cand_b.shot_dependency_digest,
        "recomputed_shot_dependency_digest": recomputed(&pack1, &cand_b),
        "recomputed_equal": recomputed(&pack1, &cand_b) == Some(cand_b.shot_dependency_digest.clone()),
        "pose_digest": cand_b.pose_digest, "pose_digest_changed_on_resample": sample_b2.pose_digest != cand_b.pose_digest,
        "approved_digest_after": approved_b,
        "approved_digest_changed_by_cell": approved_b != base_approved,
    }));

    // Cell 2: independent C likewise promotes, 0 executor calls.
    let p = try_promote(&store, &pack1, &cand_c.candidate_id, &calls);
    assert!(p.promoted, "independent C promotes: {:?}", p.code);
    assert_eq!(p.executor_delta, 0);
    let approved_c = approved_of(&store).expect("approval exists");
    cells.push(json!({
        "id": 2, "fixture": "mini3 (A/B/C world-disjoint)",
        "change": "camera eye of shot A only",
        "expected": "independent shot C candidate promotable against the new pack with 0 executor calls",
        "promoted": p.promoted, "code": p.code,
        "executor_calls_delta_promotion_leg": p.executor_delta,
        "executor_calls_delta_production_leg": 0,
        "candidate_shot": "C",
        "candidate_shot_dependency_digest": cand_c.shot_dependency_digest,
        "recomputed_equal": recomputed(&pack1, &cand_c) == Some(cand_c.shot_dependency_digest.clone()),
        "pose_digest": cand_c.pose_digest,
        "approved_digest_after": approved_c,
        "approved_digest_changed_by_cell": approved_c != approved_b,
    }));

    // Cell 3: edited shot A's old candidate vs new pack: stale, approval intact.
    let approved_before = approved_of(&store);
    let p = try_promote(&store, &pack1, &cand_a.candidate_id, &calls);
    assert!(!p.promoted);
    assert_eq!(p.code.as_deref(), Some(STALE_REVISION));
    assert_eq!(p.executor_delta, 0);
    assert_eq!(approved_of(&store), approved_before);
    cells.push(json!({
        "id": 3, "fixture": "mini3",
        "change": "camera eye of shot A only",
        "expected": "edited shot A old candidate stale_revision against the new pack, 0 executor calls, approval byte-identical",
        "promoted": p.promoted, "code": p.code,
        "executor_calls_delta_promotion_leg": p.executor_delta,
        "executor_calls_delta_production_leg": 0,
        "candidate_shot": "A",
        "candidate_shot_dependency_digest": cand_a.shot_dependency_digest,
        "recomputed_shot_dependency_digest": recomputed(&pack1, &cand_a),
        "recomputed_equal": false,
        "pose_digest": cand_a.pose_digest, "pose_digest_changed_on_resample": false,
        "approved_digest_changed": false,
    }));

    // Cell 4: re-conditioned A promotes under the new pack (1 production call).
    let prod_before = calls.load(Ordering::SeqCst);
    let cand_a2 = make_candidate(&moved, &pack1, 2, &executor);
    let prod_delta = calls.load(Ordering::SeqCst) - prod_before;
    assert_eq!(prod_delta, 1);
    assert_ne!(cand_a2.candidate_id, cand_a.candidate_id);
    assert_eq!(cand_a2.pose_digest, cand_a.pose_digest);
    store_candidate(&store, &cand_a2).expect("reconditioned A stores");
    let p = try_promote(&store, &pack1, &cand_a2.candidate_id, &calls);
    assert!(p.promoted, "reconditioned A promotes: {:?}", p.code);
    assert_eq!(p.executor_delta, 0);
    cells.push(json!({
        "id": 4, "fixture": "mini3",
        "change": "camera eye of shot A, then re-condition shot A under the new pack",
        "expected": "re-conditioned shot A candidate promotes against the new pack; production leg costs exactly 1 executor call, promotion leg 0",
        "promoted": p.promoted, "code": p.code,
        "executor_calls_delta_promotion_leg": p.executor_delta,
        "executor_calls_delta_production_leg": prod_delta,
        "candidate_shot": "A", "candidate_id_changed": cand_a2.candidate_id != cand_a.candidate_id,
        "candidate_shot_dependency_digest": cand_a2.shot_dependency_digest,
        "recomputed_equal": recomputed(&pack1, &cand_a2) == Some(cand_a2.shot_dependency_digest.clone()),
        "pose_digest": cand_a2.pose_digest, "pose_digest_changed_vs_old_candidate": false,
        "approved_digest_after": approved_of(&store),
    }));

    // Cell 5: reverse direction — new A candidate vs old pack: stale.
    let approved_before = approved_of(&store);
    let p = try_promote(&store, &pack0, &cand_a2.candidate_id, &calls);
    assert!(!p.promoted);
    assert_eq!(p.code.as_deref(), Some(STALE_REVISION));
    assert_eq!(p.executor_delta, 0);
    assert_eq!(approved_of(&store), approved_before);
    cells.push(json!({
        "id": 5, "fixture": "mini3",
        "change": "camera eye of shot A (reverse)",
        "expected": "candidate conditioned under the new camera stale_revision against the old pack (both directions), 0 executor calls, approval intact",
        "promoted": p.promoted, "code": p.code,
        "executor_calls_delta_promotion_leg": p.executor_delta,
        "executor_calls_delta_production_leg": 0,
        "candidate_shot": "A",
        "candidate_shot_dependency_digest": cand_a2.shot_dependency_digest,
        "recomputed_equal_vs_old_pack": recomputed(&pack0, &cand_a2) == Some(cand_a2.shot_dependency_digest.clone()),
        "approved_digest_changed": false,
    }));

    // Cell 6: montage change moves source_revision; the
    // unchanged expected-revision gate stales even untouched shots.
    let mut remounted = mini3();
    remounted.film.shots[2].end = 13;
    let pack_m = export_conditioning_pack(&remounted).expect("remounted pack exports");
    assert_ne!(pack_m.source_revision, pack0.source_revision);
    let approved_before = approved_of(&store);
    let p = try_promote(&store, &pack_m, &cand_b.candidate_id, &calls);
    assert!(!p.promoted);
    assert_eq!(p.code.as_deref(), Some(STALE_REVISION));
    assert_eq!(p.executor_delta, 0);
    assert_eq!(approved_of(&store), approved_before);
    cells.push(json!({
        "id": 6, "fixture": "mini3",
        "change": "montage only (shot C end 12->13); cameras untouched",
        "expected": "source_revision moves, so even an untouched shot candidate is stale_revision via the unchanged expected-revision gate; 0 executor calls",
        "promoted": p.promoted, "code": p.code,
        "executor_calls_delta_promotion_leg": p.executor_delta,
        "executor_calls_delta_production_leg": 0,
        "source_revision_changed": true, "pack_digest_changed": pack_m.pack_digest != pack0.pack_digest,
        "shot_b_camera_digest_changed": cam_digest(&pack_m, "B") != cam_digest(&pack0, "B"),
        "candidate_shot": "B",
        "approved_digest_changed": false,
    }));

    // ---------- Dependent fixture: X-Y overlap, W chained, Z disjoint ----------
    let ddoc = mini_dep();
    let dpack0 = export_conditioning_pack(&ddoc).expect("dep pack0 exports");
    let dstore = tmpdir("dep-store");
    let cand_x = make_candidate(&ddoc, &dpack0, 2, &executor);
    let cand_y = make_candidate(&ddoc, &dpack0, 4, &executor);
    let cand_w = make_candidate(&ddoc, &dpack0, 9, &executor);
    let cand_z = make_candidate(&ddoc, &dpack0, 14, &executor);
    for cand in [&cand_x, &cand_y, &cand_w, &cand_z] {
        store_candidate(&dstore, cand).expect("dep candidate stores");
    }
    // Shared world frame 2 through X and Y: one pose.
    assert_eq!(cand_x.world_frame, 2);
    assert_eq!(cand_y.world_frame, 2);
    assert_eq!(cand_x.pose_digest, cand_y.pose_digest);
    let y_row = dpack0.shot("Y").expect("Y row").clone();
    let w_row = dpack0.shot("W").expect("W row").clone();
    let z_row = dpack0.shot("Z").expect("Z row").clone();
    let dbase = try_promote(&dstore, &dpack0, &cand_z.candidate_id, &calls);
    assert!(dbase.promoted, "dep base promotion: {:?}", dbase.code);
    let dbase_approved = approved_of(&dstore).expect("dep approval exists");

    let mut dmoved = mini_dep();
    dmoved.cameras[0].camera.eye = [0.0, 2.0, 8.0];
    let dpack1 = export_conditioning_pack(&dmoved).expect("dep pack1 exports");
    assert_eq!(dpack1.source_revision, dpack0.source_revision);
    assert_eq!(cam_digest(&dpack1, "Y"), cam_digest(&dpack0, "Y"));
    assert_eq!(cam_digest(&dpack1, "W"), cam_digest(&dpack0, "W"));

    // Cell 7: dependent Y (shares world 2..4 with X) stales with X.
    let p = try_promote(&dstore, &dpack1, &cand_y.candidate_id, &calls);
    assert!(!p.promoted);
    assert_eq!(p.code.as_deref(), Some(STALE_REVISION));
    assert_eq!(p.executor_delta, 0);
    assert_eq!(approved_of(&dstore).expect("dep approval"), dbase_approved);
    // Edited X itself stales (same cell 7).
    let px = try_promote(&dstore, &dpack1, &cand_x.candidate_id, &calls);
    assert!(!px.promoted);
    assert_eq!(px.code.as_deref(), Some(STALE_REVISION));
    assert_eq!(px.executor_delta, 0);
    cells.push(json!({
        "id": 7, "fixture": "mini-dep (X[0,4) Y[2,6) overlap; W[5,9) chained via Y; Z[12,16) disjoint)",
        "change": "camera eye of shot X only",
        "expected": "shots sharing world frames invalidate together: Y (direct overlap) and X (edited) stale_revision with 0 executor calls; shared world frame 2 pose_digest coincides across X/Y",
        "promoted": p.promoted, "code": p.code,
        "x_promoted": px.promoted, "x_code": px.code,
        "executor_calls_delta_promotion_leg": p.executor_delta + px.executor_delta,
        "executor_calls_delta_production_leg": 0,
        "shared_world_frame": 2,
        "x_pose_digest": cand_x.pose_digest, "y_pose_digest": cand_y.pose_digest,
        "shared_pose_equal": cand_x.pose_digest == cand_y.pose_digest,
        "y_world_interval": [y_row.world_origin, y_row.world_end],
        "y_candidate_shot_dependency_digest": cand_y.shot_dependency_digest,
        "y_recomputed_equal": recomputed(&dpack1, &cand_y) == Some(cand_y.shot_dependency_digest.clone()),
        "y_camera_digest_changed": false,
        "approved_digest_changed": false,
    }));

    // Cell 8: W depends transitively (W-Y-X) although W and X are disjoint.
    let p = try_promote(&dstore, &dpack1, &cand_w.candidate_id, &calls);
    assert!(!p.promoted);
    assert_eq!(p.code.as_deref(), Some(STALE_REVISION));
    assert_eq!(p.executor_delta, 0);
    assert_eq!(approved_of(&dstore).expect("dep approval"), dbase_approved);
    cells.push(json!({
        "id": 8, "fixture": "mini-dep",
        "change": "camera eye of shot X only",
        "expected": "transitive dependence (W overlaps Y, Y overlaps X; W and X disjoint) stales W too: fail-closed closure",
        "promoted": p.promoted, "code": p.code,
        "executor_calls_delta_promotion_leg": p.executor_delta,
        "executor_calls_delta_production_leg": 0,
        "w_world_interval": [w_row.world_origin, w_row.world_end],
        "x_world_interval": [0, 4],
        "w_candidate_shot_dependency_digest": cand_w.shot_dependency_digest,
        "w_recomputed_equal": recomputed(&dpack1, &cand_w) == Some(cand_w.shot_dependency_digest.clone()),
        "approved_digest_changed": false,
    }));

    // Cell 9: disjoint Z promotes under the dep new pack, 0 calls.
    let p = try_promote(&dstore, &dpack1, &cand_z.candidate_id, &calls);
    assert!(p.promoted, "disjoint Z promotes: {:?}", p.code);
    assert_eq!(p.executor_delta, 0);
    cells.push(json!({
        "id": 9, "fixture": "mini-dep",
        "change": "camera eye of shot X only",
        "expected": "world-disjoint Z candidate promotable against the dep new pack with 0 executor calls",
        "promoted": p.promoted, "code": p.code,
        "executor_calls_delta_promotion_leg": p.executor_delta,
        "executor_calls_delta_production_leg": 0,
        "z_world_interval": [z_row.world_origin, z_row.world_end],
        "z_candidate_shot_dependency_digest": cand_z.shot_dependency_digest,
        "z_recomputed_equal": recomputed(&dpack1, &cand_z) == Some(cand_z.shot_dependency_digest.clone()),
        "approved_digest_after": approved_of(&dstore),
    }));

    // Cell 10: re-conditioned W promotes under the dep new pack.
    let prod_before = calls.load(Ordering::SeqCst);
    let cand_w2 = make_candidate(&dmoved, &dpack1, 9, &executor);
    let prod_delta = calls.load(Ordering::SeqCst) - prod_before;
    assert_eq!(prod_delta, 1);
    store_candidate(&dstore, &cand_w2).expect("reconditioned W stores");
    let p = try_promote(&dstore, &dpack1, &cand_w2.candidate_id, &calls);
    assert!(p.promoted, "reconditioned W promotes: {:?}", p.code);
    assert_eq!(p.executor_delta, 0);
    let approved_before = approved_of(&dstore);
    let prev = try_promote(&dstore, &dpack0, &cand_w2.candidate_id, &calls);
    assert!(!prev.promoted);
    assert_eq!(prev.code.as_deref(), Some(STALE_REVISION));
    assert_eq!(approved_of(&dstore), approved_before);
    cells.push(json!({
        "id": 10, "fixture": "mini-dep",
        "change": "camera eye of shot X, then re-condition W under the new pack",
        "expected": "re-conditioned W promotes against the new pack and is stale against the old (1 production call, 0 promotion calls)",
        "promoted": p.promoted, "code": p.code,
        "reverse_promoted": prev.promoted, "reverse_code": prev.code,
        "executor_calls_delta_promotion_leg": p.executor_delta + prev.executor_delta,
        "executor_calls_delta_production_leg": prod_delta,
        "candidate_shot": "W",
        "candidate_shot_dependency_digest": cand_w2.shot_dependency_digest,
        "recomputed_equal": recomputed(&dpack1, &cand_w2) == Some(cand_w2.shot_dependency_digest.clone()),
        "approved_digest_after_reverse_refusal": approved_of(&dstore),
    }));

    // ---------- Legacy (pre-SAI-253) candidates ----------
    // Strip the per-shot fields and reseal exactly as a
    // pre-SAI-253 producer would have; the record still
    // verifies (historical digests recompute) and obeys
    // the exact-pack rule only.
    let mut legacy_b = cand_b.clone();
    legacy_b.shot_dependency_digest = String::new();
    legacy_b.receipt.requested.shot_dependency_digest = String::new();
    legacy_b.candidate_id = legacy_b.compute_id();
    legacy_b.candidate_digest = legacy_b.compute_digest();
    legacy_b.validate_sealed().expect("legacy seal verifies");
    assert_eq!(legacy_b.candidate_id, cand_b.candidate_id);
    let legacy_store = tmpdir("legacy-store");
    store_candidate(&legacy_store, &legacy_b).expect("legacy candidate stores");

    // Cell 11: legacy vs new pack: stale (fail-closed reuse never granted).
    let p_new = try_promote(&legacy_store, &pack1, &legacy_b.candidate_id, &calls);
    assert!(!p_new.promoted);
    assert_eq!(p_new.code.as_deref(), Some(STALE_REVISION));
    assert_eq!(p_new.executor_delta, 0);
    assert_eq!(approved_of(&legacy_store), None);
    // Cell 11: legacy vs its own pack: grandfathered promotion.
    let p_old = try_promote(&legacy_store, &pack0, &legacy_b.candidate_id, &calls);
    assert!(
        p_old.promoted,
        "legacy grandfather promotes: {:?}",
        p_old.code
    );
    assert_eq!(p_old.executor_delta, 0);
    assert_eq!(
        p_old.pack_digest.as_deref(),
        Some(pack0.pack_digest.as_str())
    );
    assert_eq!(p_old.shot_dependency_digest.as_deref(), Some(""));
    cells.push(json!({
        "id": 11, "fixture": "mini3 legacy seal (synthetic pre-SAI-253 record of shot B)",
        "change": "camera eye of shot A; candidate predates the per-shot digest",
        "expected": "legacy candidate stale_revision against any different pack (fail-closed); promotable only against its exact conditioning pack under the pre-existing rule",
        "promoted_vs_new_pack": p_new.promoted, "code_vs_new_pack": p_new.code,
        "promoted_vs_own_pack": p_old.promoted, "code_vs_own_pack": p_old.code,
        "executor_calls_delta_promotion_leg": p_new.executor_delta + p_old.executor_delta,
        "executor_calls_delta_production_leg": 0,
        "candidate_id": legacy_b.candidate_id,
        "legacy_candidate_digest": legacy_b.candidate_digest,
        "candidate_shot_dependency_digest": "",
        "pack_digest_at_grandfathered_promotion": p_old.pack_digest,
        "approved_digest_after": approved_of(&legacy_store),
    }));

    // ---------- Real rehearsal leg: el-paso ----------
    let elpaso_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/el-paso-ensayo.json");
    let elpaso_bytes = std::fs::read(&elpaso_path).expect("el-paso reads");
    let edoc: Rehearsal = serde_json::from_slice(&elpaso_bytes).expect("el-paso parses");
    let epack0 = export_conditioning_pack(&edoc).expect("el-paso pack exports");
    assert_eq!(epack0.shots.len(), 13);
    let estore = tmpdir("elpaso-store");
    let ecand_s01 = make_candidate(&edoc, &epack0, 10, &executor);
    let ecand_s02 = make_candidate(&edoc, &epack0, 80, &executor);
    assert_eq!(ecand_s01.shot, "S01");
    assert_eq!(ecand_s02.shot, "S02");
    store_candidate(&estore, &ecand_s01).expect("S01 candidate stores");
    store_candidate(&estore, &ecand_s02).expect("S02 candidate stores");
    let ebase = try_promote(&estore, &epack0, &ecand_s01.candidate_id, &calls);
    assert!(ebase.promoted, "el-paso base promotion: {:?}", ebase.code);

    let mut emoved = edoc.clone();
    let s01_eye = condition_sample(&edoc, 10).expect("S01 sample").eye;
    emoved.cameras[0].camera.eye = [s01_eye[0], s01_eye[1] + 1.0, s01_eye[2]];
    let epack1 = export_conditioning_pack(&emoved).expect("el-paso moved pack exports");
    assert_eq!(epack1.source_revision, epack0.source_revision);
    assert_ne!(cam_digest(&epack1, "S01"), cam_digest(&epack0, "S01"));
    assert_eq!(cam_digest(&epack1, "S02"), cam_digest(&epack0, "S02"));

    // Cell 12: S02 (adjacent world interval, disjoint) reuses after S01 edit;
    // the S01 refusal below is the same cell's other direction.
    let p = try_promote(&estore, &epack1, &ecand_s02.candidate_id, &calls);
    assert!(p.promoted, "el-paso S02 reuse promotes: {:?}", p.code);
    assert_eq!(p.executor_delta, 0);
    let eapproved = approved_of(&estore).expect("el-paso approval exists");
    // S01 old candidate vs moved pack: stale (same cell).
    let ps01 = try_promote(&estore, &epack1, &ecand_s01.candidate_id, &calls);
    assert!(!ps01.promoted);
    assert_eq!(ps01.code.as_deref(), Some(STALE_REVISION));
    assert_eq!(approved_of(&estore), Some(eapproved.clone()));
    cells.push(json!({
        "id": 12, "fixture": "examples/el-paso-ensayo.json (13 shots, real rehearsal)",
        "change": "camera eye of shot S01 only (+1.0 in y)",
        "expected": "shot S02 candidate (adjacent but world-disjoint) promotable against the moved pack with 0 executor calls; shot S01 old candidate stale_revision, approval intact",
        "promoted": p.promoted, "code": p.code,
        "s01_promoted": ps01.promoted, "s01_code": ps01.code,
        "executor_calls_delta_promotion_leg": p.executor_delta + ps01.executor_delta,
        "executor_calls_delta_production_leg": 0,
        "source_revision_changed": epack1.source_revision != epack0.source_revision,
        "pack_digest_changed": epack1.pack_digest != epack0.pack_digest,
        "s01_camera_digest_changed": true, "s02_camera_digest_changed": false,
        "s02_candidate_shot_dependency_digest": ecand_s02.shot_dependency_digest,
        "s02_recomputed_equal": recomputed(&epack1, &ecand_s02) == Some(ecand_s02.shot_dependency_digest.clone()),
        "s02_pose_digest": ecand_s02.pose_digest,
        "s01_candidate_shot_dependency_digest": ecand_s01.shot_dependency_digest,
        "s01_recomputed_equal": recomputed(&epack1, &ecand_s01) == Some(ecand_s01.shot_dependency_digest.clone()),
        "approved_digest_after": eapproved,
        "approved_digest_changed_after_refusal": false,
    }));

    // ---------- Totals + matrix ----------
    let total_calls = calls.load(Ordering::SeqCst);
    assert_eq!(
        total_calls, 11,
        "3 indep + 1 recond A + 4 dep + 1 recond W + 2 el-paso productions"
    );
    let indep_approved = approved_candidate(&store)
        .expect("indep approval reads")
        .expect("indep approval");
    let matrix = json!({
        "schema": "saiakera.sai253-matrix.v1",
        "mode": "CPU deterministic; CountingExecutor over DeterministicFakeExecutor (deterministic-fake-mock, MOCK); no ComfyUI/Python/GPU/model ran; no pixel-determinism claim",
        "dependency_rule": "dependent = transitive closure of world-interval overlap ([world_origin, world_end) with positive-length intersection); adjacency (touching endpoints) and equal poses at disjoint world frames are not dependencies",
        "source_revision_scope": "film revision hashes the montage alone and does not move on a camera-only edit (asserted per fixture); the expected_revision gate is therefore unchanged for camera edits, while montage edits move it and stale all shots through the pre-existing gate",
        "indep_base": {
            "pack_digest": pack0.pack_digest,
            "pack_digest_after_camera_edit": pack1.pack_digest,
            "source_revision": pack0.source_revision,
            "shot_a_camera_digest": cam_digest(&pack0, "A"),
            "shot_a_camera_digest_after": cam_digest(&pack1, "A"),
            "shot_b_camera_digest": cam_digest(&pack0, "B"),
            "shot_c_camera_digest": cam_digest(&pack0, "C"),
            "approved_digest_after_base": base_approved,
            "approved_candidate_at_end": indep_approved.candidate_id,
            "approved_pack_digest_at_end": indep_approved.pack_digest,
            "approved_shot_dependency_digest_at_end": indep_approved.shot_dependency_digest,
        },
        "dep_base": {
            "pack_digest": dpack0.pack_digest,
            "pack_digest_after_camera_edit": dpack1.pack_digest,
            "source_revision": dpack0.source_revision,
            "approved_digest_after_base": dbase_approved,
        },
        "elpaso_base": {
            "pack_digest": epack0.pack_digest,
            "pack_digest_after_camera_edit": epack1.pack_digest,
            "source_revision": epack0.source_revision,
            "shot_s01_camera_digest": cam_digest(&epack0, "S01"),
            "shot_s01_camera_digest_after": cam_digest(&epack1, "S01"),
            "shot_s02_camera_digest": cam_digest(&epack0, "S02"),
            "shots": epack0.shots.len(),
        },
        "cells": cells,
        "final_counters": { "executor_calls": total_calls },
    });
    eprintln!("SAI253_MATRIX_JSON={matrix}");
    if let Ok(out) = std::env::var("SAI253_OUT") {
        std::fs::write(&out, format!("{matrix}\n")).expect("matrix out writes");
    }
}
