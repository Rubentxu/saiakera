//! SAI-180: revise one timed overlay through MCP and Code Mode
//! with one compute budget.
//!
//! The journey, end to end:
//!
//! 1. Bounded MCP discovery (real stdio) names the installed
//!    `orrery-animatic` recipe; one reviewed invocation builds
//!    the eight-panel board. The same board built through the
//!    typed Rust SDK must agree on revision, panel ids, still
//!    references and zero-encode counters (AC1).
//! 2. One panel's label crosses the protected subject marker
//!    on its timed frame. The fixed route applies the reviewed
//!    caption correction through the SAI-177 wire plan; the
//!    typed SDK route edits the same panel directly. Both
//!    deltas must match: only that panel invalidated, source
//!    revision unchanged, zero rasterizations (AC1).
//! 3. The isolated route runs a guest strategy inside a real
//!    disposable OpenSandbox session over the SAI-158 broker:
//!    two predeclared label positions first, the reserve third
//!    only on a complete miss, at most two internal overlay
//!    comparisons, one outer invocation, zero image bytes to
//!    the guest (AC2). The host-core twin of the same strategy
//!    runs without a sandbox in `sai180_ac2_...` below.
//! 4. Forced stops spend no second allowance: incomplete mask,
//!    expired (rotated) evidence handle, replayed broker
//!    envelope, read-only job grant, replayed/conflicting job
//!    idempotency keys, expired artifact handle (AC3).
//! 5. The trusted client explicitly chooses the measured clear
//!    position under a separate production job grant; the one
//!    regenerated subject frame feeds the measurement, the
//!    finish caption composite and the delivered movie, which
//!    the same single store job publishes and the test decodes
//!    back (plate present only in the affected interval,
//!    marker visible, boundary frames clean); world digest
//!    unchanged, zero new physics, zero unrelated full-shot
//!    renders (AC4, SAI-205).
//!
//! Counters are captured apart (AC5): MCP exchanges and bytes,
//! broker calls/variants, samples, pixel reads, encodes, cache
//! hits and startup are reported on separate
//! `SAI180_EVIDENCE` lines. Genuine model tokens are `NOT_RUN`
//! (no telemetry exists on this path) and this journey is kept
//! out of the SAI-174 denominators. The live test asserts
//! `NOT_RUN` without an endpoint; with one it runs against the
//! real server and asserts zero surviving sessions.

#![cfg(feature = "opensandbox")]

use saiakera::budget::Amount;
use saiakera::codemode::{
    BrokerCore, CODEMODE_OVERLAY_SCHEMA, CodeModeGrant, JOURNEY_SUMMARY_MAX_BYTES,
    OVERLAY_DETAIL_PREFIX, OverlayPosition, OverlayProfile, SECOND_BATCH_NOT_ALLOWED,
    STALE_REVISION_CODEMODE, measure_overlay_position,
};
use saiakera::compare::STALE_DETAIL_REFERENCE;
use saiakera::film::{ActorId, Film, FilmId, Shot, ShotId};
use saiakera::finish::{
    COMPOSITE_COVERAGE_UNAVAILABLE, CaptionRect, DecorationPlacement, caption_composite_frame,
    certify_composite, fixture_scene, measure_fixture_frame,
};
use saiakera::geometry::{Budget, MeshData, ShapeDescriptor, meshgen};
use saiakera::headless_encode::{
    EncodeProfile, FfmpegEncoder, decode_all_frames, discover_encoder, encode_intention,
};
use saiakera::jobs::{
    CinematicInput, DIGEST_MISMATCH, ExecPoint, FAKE_BACKEND, FakeRenderer, HANDLE_EXPIRED,
    IDEMPOTENCY_CONFLICT, JobError, JobGrant, JobInput, JobIntention, PERMISSION_DENIED,
    RenderBackend, job_input_digest,
};
use saiakera::modules::ResolvedCamera;
use saiakera::modules::meshview::{
    MeshViewEvidence, MeshViewLimits, MeshViewSubject, render_mesh_view,
};
use saiakera::modules::rehearsal::{Rehearsal, ShotCamera};
use saiakera::modules::{Assembly, Camera, CameraMode, Form, Instance, Road, resolve};
use saiakera::operation::{OperationContext, WorkUnits};
use saiakera::procedural::{OrreryParams, ParameterValues};
use saiakera::scene::Meter;
use saiakera::storyboard::{
    BoardPlan, CaptionEdit, StoryboardRequest, StoryboardSession, StoryboardWireRequest,
    UNKNOWN_PANEL, apply_plan,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

const TOKEN: &str = "test-token-0123456789abcdef";
const CORRECTED_CAPTION: &str = "Label clear of the protected marker";
const PANEL_INDEX: usize = 2;
const DATE: &str = "2026-12-22";
const EXPIRES: &str = "2026-12-31";
const PRODUCER: &str = "trusted-producer";

fn evidence(phase: &str, value: Value) {
    let mut obj = serde_json::Map::new();
    obj.insert("phase".into(), Value::String(phase.into()));
    if let Value::Object(map) = value {
        for (k, v) in map {
            obj.insert(k, v);
        }
    }
    eprintln!("SAI180_EVIDENCE {}", Value::Object(obj));
}

fn quad_mesh(half_width: f32, half_height: f32) -> saiakera::geometry::Mesh {
    let vertices = vec![
        [Meter(-half_width), Meter(-half_height), Meter(0.0)],
        [Meter(half_width), Meter(-half_height), Meter(0.0)],
        [Meter(half_width), Meter(half_height), Meter(0.0)],
        [Meter(-half_width), Meter(half_height), Meter(0.0)],
    ];
    meshgen::generate(
        &ShapeDescriptor::IndexedMesh(MeshData {
            vertices,
            indices: vec![0, 1, 2, 0, 2, 3],
        }),
        &Budget::default(),
    )
    .unwrap()
}

/// The orrery reference plan (seed 7): the same document the
/// MCP `orrery-animatic` intent form expands.
fn orrery_plan() -> saiakera::procedural::OrreryPlan {
    let resolved = OrreryParams::resolve(&ParameterValues::new()).unwrap();
    resolved.expand(7).unwrap()
}

fn board_request(document: Rehearsal, subject: &str, seed: u64) -> StoryboardRequest {
    StoryboardRequest {
        document,
        subject: subject.to_string(),
        seed,
        limit: saiakera::storyboard::MAX_BOARD_PANELS,
        look: "neutral".to_string(),
        cursor: None,
        dialogue: BTreeMap::new(),
        expected_revision: None,
    }
}

/// Builds the eight-panel board through the typed SDK and
/// returns the session plus its manifest.
fn typed_board() -> (
    StoryboardSession,
    saiakera::storyboard::BoardManifest,
    Rehearsal,
) {
    let plan = orrery_plan();
    let document = plan.document.clone();
    let request = board_request(document.clone(), &plan.subject, plan.seed);
    let mut session = StoryboardSession::new();
    let manifest = session
        .build_manifest(&request, &OperationContext::unlimited())
        .expect("typed board builds");
    (session, manifest, document)
}

/// The one regenerated subject frame (SAI-205): a single
/// native mesh-view render whose ids *and* rgb feed both the
/// broker measurement and the final composite, so no
/// separately drawn laboratory mask can drift from the
/// delivered pixels.
fn subject_frame() -> (saiakera::modules::meshview::MeshViewFrame, u32) {
    let scene = fixture_scene(DecorationPlacement::Absent);
    let resolved = resolve(&scene);
    let camera = ResolvedCamera::new(&scene.camera).unwrap();
    let mesh = quad_mesh(0.6, 0.6);
    let subjects = [MeshViewSubject {
        instance_id: saiakera::finish::FIXTURE_SUBJECT_INSTANCE,
        mesh: &mesh,
        color_rgb: [210, 120, 60],
        evidence: MeshViewEvidence::Measured,
    }];
    let control = render_mesh_view(&resolved, &camera, &subjects, &MeshViewLimits::default())
        .expect("subject control view");
    let render_id = control
        .report
        .subject(saiakera::finish::FIXTURE_SUBJECT_INSTANCE)
        .unwrap()
        .render_id;
    (control, render_id)
}

/// Real control ids of the finish fixture subject alone (the
/// SAI-171 AC5 pattern): the reused base frame, drawn once.
fn subject_control_ids() -> (Vec<u32>, u32) {
    let (frame, render_id) = subject_frame();
    (frame.ids, render_id)
}

fn rect(x: u32, y: u32, width: u32, height: u32) -> CaptionRect {
    CaptionRect {
        x,
        y,
        width,
        height,
        render_id: 99,
    }
}

/// Predeclared positions over the 576x324 fixture frame: the
/// subject quad projects to the centre, so centred rectangles
/// cross it and the corner rectangle clears it.
fn pos_a() -> OverlayPosition {
    OverlayPosition {
        id: "pos-a",
        rect: rect(288, 162, 120, 60),
    }
}
fn pos_b_cross() -> OverlayPosition {
    OverlayPosition {
        id: "pos-b",
        rect: rect(240, 110, 140, 90),
    }
}
fn pos_b_clear() -> OverlayPosition {
    OverlayPosition {
        id: "pos-b",
        rect: rect(8, 8, 120, 60),
    }
}
fn pos_c() -> OverlayPosition {
    OverlayPosition {
        id: "pos-c",
        rect: rect(8, 256, 120, 60),
    }
}

/// SAI-200 synthetic two-pixel mask profile: frame 2x1, subject
/// render id 7. `pos-a` covers pixel 0, `pos-b` pixel 1 and
/// `pos-c` (the reserve) pixel 0 again; callers vary the base ids
/// and rectangles to mint crosses/clear/outside candidates.
fn sai200_profile(base_ids: Vec<u32>, positions: Vec<OverlayPosition>) -> OverlayProfile {
    OverlayProfile {
        panel_ref: "sai200-panel".to_string(),
        sample: 0,
        width: 2,
        height: 1,
        subject_render_id: 7,
        base_ids: Arc::from(base_ids.into_boxed_slice()),
        positions,
    }
}

fn sai200_pos(id: &'static str, x: u32) -> OverlayPosition {
    OverlayPosition {
        id,
        rect: rect(x, 0, 1, 1),
    }
}

fn sai200_client(profile: OverlayProfile, parent: &str) -> (Arc<BrokerCore>, Client) {
    let mut grant = CodeModeGrant::new(rotated_document("sai200-doc"), "sol", 7);
    grant.operations.push("overlay".to_string());
    grant.overlay = Some(profile);
    grant.max_variants = 16;
    let core = core_with(grant, parent);
    let mut client = Client::new(core.clone());
    client.discover();
    (core, client)
}

fn overlay_profile(
    panel_ref: &str,
    sample: u32,
    positions: Vec<OverlayPosition>,
) -> OverlayProfile {
    let (ids, render_id) = subject_control_ids();
    OverlayProfile {
        panel_ref: panel_ref.to_string(),
        sample,
        width: saiakera::scene::W as u32,
        height: saiakera::scene::H as u32,
        subject_render_id: render_id,
        base_ids: Arc::from(ids.into_boxed_slice()),
        positions,
    }
}

fn overlay_grant(
    document: Rehearsal,
    subject: &str,
    seed: u64,
    profile: OverlayProfile,
) -> CodeModeGrant {
    let mut grant = CodeModeGrant::new(document, subject, seed);
    grant.operations.push("overlay".to_string());
    grant.overlay = Some(profile);
    grant.max_variants = 3;
    grant
}

/// Minimal document used only to rotate a broker core past a
/// minted reference (revision moves, facts expire).
fn rotated_document(name: &str) -> Rehearsal {
    let camera = Camera {
        eye: [0.0, 1.6, 5.0],
        eye_end: None,
        target: [0.0, 1.6, 0.0],
        target_actor: None,
        fov_deg: 35.0,
        up: None,
        mode: CameraMode::Fixed,
    };
    let sphere = |id: &str, radius: f32, position: [f32; 3]| Instance {
        id: id.to_string(),
        form: Form::Sphere,
        size: None,
        radius: Some(radius),
        position,
        parent: None,
        trajectory: None,
        transform: None,
        actor: None,
        part: None,
        representation: None,
    };
    Rehearsal {
        version: 1,
        name: name.to_string(),
        scene: Assembly {
            version: 1,
            name: name.to_string(),
            road: Road {
                x_limits: [-8.0, 8.0],
                z_limits: [-8.0, 8.0],
            },
            camera: camera.clone(),
            subject: "sol".to_string(),
            instances: vec![sphere("sol", 0.4, [0.0, 1.6, 0.0])],
            rig: None,
            clip: None,
            motion_track: None,
        },
        film: Film {
            version: 1,
            film: FilmId(name.to_string()),
            fps: 24,
            frame_rate: None,
            shots: vec![Shot {
                id: ShotId("uno".to_string()),
                start: 0,
                end: 6,
                world_origin: 0,
                camera_end_cm: 0,
                subjects: Vec::new(),
                time_mapping: None,
            }],
            subject: ActorId("probe".to_string()),
            rules: None,
            events: Vec::new(),
            continuity: None,
        },
        cameras: vec![ShotCamera {
            id: "uno".to_string(),
            note: None,
            camera,
            path: None,
            orbit: None,
        }],
        samples: vec![0, 5],
    }
}

/// Transport-independent broker client (the SAI-158 offline
/// pattern): envelopes straight into `BrokerCore::handle`.
struct Client {
    core: Arc<BrokerCore>,
    seq: u64,
    revision: String,
}

impl Client {
    fn new(core: Arc<BrokerCore>) -> Self {
        Client {
            core,
            seq: 0,
            revision: String::new(),
        }
    }
    fn raw(&mut self, func: &str, args: Value, revision: &str) -> Value {
        self.seq += 1;
        let envelope = json!({
            "v": 1, "seq": self.seq, "nonce": format!("nonce-{}", self.seq),
            "fn": func, "revision": revision, "args": args,
        });
        let body = serde_json::to_vec(&envelope).unwrap();
        let (_, value) = self.core.handle(Some(TOKEN), &body);
        value
    }
    fn call(&mut self, func: &str, args: Value) -> Value {
        let revision = self.revision.clone();
        self.raw(func, args, &revision)
    }
    fn discover(&mut self) -> Value {
        let value = self.call("discover", json!({}));
        assert_eq!(value["ok"], true, "discover: {value}");
        self.revision = value["result"]["revision"].as_str().unwrap().to_string();
        value
    }
    fn overlay(&mut self, positions: &[&str]) -> Value {
        self.call("overlay", json!({"positions": positions, "images": 0}))
    }
}

fn core_with(grant: CodeModeGrant, parent: &str) -> Arc<BrokerCore> {
    let registry = saiakera::operation::OperationRegistry::new();
    BrokerCore::new(grant, TOKEN.to_string(), parent.to_string(), &registry).expect("core")
}

/// AC1 (fixed route): one reviewed wire-plan invocation and
/// the typed SDK session apply the same caption correction to
/// the same panel of the same eight-panel board. Effective
/// plan, ids, scope, affected interval, errors and counters
/// must agree; the compact journey summary stays within the
/// 2,048-byte cap and carries only opaque references.
#[test]
fn sai180_ac1_fixed_wire_plan_matches_typed_sdk() {
    let (mut typed, manifest_t, document) = typed_board();
    assert_eq!(manifest_t.panels.len(), 8, "eight-panel board");
    assert_eq!(manifest_t.counters.encodings, 0);
    assert_eq!(manifest_t.counters.encoded_bytes, 0);
    let panel = manifest_t.panels[PANEL_INDEX].clone();

    // Typed SDK route: build, then edit the one panel.
    let view_typed = typed
        .edit_caption(PANEL_INDEX, CORRECTED_CAPTION, &manifest_t.board_revision)
        .expect("typed edit");

    // Fixed reviewed route: one wire request (the `storyboard -`
    // shape) decoded to a plan and applied in one invocation.
    let wire = StoryboardWireRequest {
        document: Some(document.clone()),
        orrery_plan: None,
        subject: Some("sol".to_string()),
        seed: Some(7),
        limit: Some(8),
        cursor: None,
        look: Some("neutral".to_string()),
        expected_revision: None,
        dialogue: None,
        operation: Some("manifest".to_string()),
        materialize: None,
        edits: vec![CaptionEdit {
            panel: PANEL_INDEX,
            caption: CORRECTED_CAPTION.to_string(),
        }],
        undo_last: None,
    };
    let (request_f, plan_f) = wire.into_native().expect("wire resolves");
    assert_eq!(plan_f.operation, "manifest");
    assert_eq!(plan_f.edits.len(), 1);
    let mut fixed = StoryboardSession::new();
    let manifest_fixed = fixed
        .build_manifest(&request_f, &OperationContext::unlimited())
        .expect("fixed board builds");
    apply_plan(&mut fixed, &plan_f, &OperationContext::unlimited()).expect("fixed plan applies");
    let view_fixed = fixed.view().expect("fixed view");

    // Effective plan and ids agree byte for byte where the
    // routes share vocabulary.
    assert_eq!(manifest_fixed.source_revision, manifest_t.source_revision);
    assert_eq!(view_typed.source_revision, view_fixed.source_revision);
    assert_eq!(view_typed.board_revision, view_fixed.board_revision);
    assert_eq!(view_typed.edit_count, 1);
    assert_eq!(view_fixed.edit_count, 1);
    assert_eq!(view_typed.invalidated_panels, vec![PANEL_INDEX]);
    assert_eq!(view_fixed.invalidated_panels, view_typed.invalidated_panels);
    assert_eq!(view_typed.rasterizations, 0);
    assert_eq!(view_fixed.rasterizations, 0);
    for (a, b) in view_typed.panels.iter().zip(&view_fixed.panels) {
        assert_eq!(a.event_id, b.event_id);
        assert_eq!(a.montage, b.montage);
        assert_eq!(a.shot, b.shot);
        assert_eq!(a.still_ref, b.still_ref);
        assert_eq!(a.pose_digest, b.pose_digest);
        assert_eq!(a.camera_digest, b.camera_digest);
        assert_eq!(a.caption, b.caption);
    }
    let edited = &view_typed.panels[PANEL_INDEX];
    assert_eq!(edited.caption, CORRECTED_CAPTION);
    assert!(edited.caption_edited);
    assert_eq!(
        edited.still_ref, panel.still_ref,
        "still key survives the edit"
    );
    assert_eq!(edited.camera_digest, panel.camera_digest);
    assert_eq!(edited.pose_digest, panel.pose_digest);
    assert_eq!(
        manifest_t.counters.preparations,
        manifest_fixed.counters.preparations
    );
    assert_eq!(
        manifest_t.counters.projections,
        manifest_fixed.counters.projections
    );
    assert_eq!(manifest_fixed.counters.encodings, 0);

    // Errors agree too: an unknown panel refuses identically
    // on both surfaces.
    let typed_err = typed
        .edit_caption(99, "x", &view_typed.board_revision)
        .unwrap_err();
    assert_eq!(typed_err.code, UNKNOWN_PANEL);
    let mut fixed_err_session = StoryboardSession::new();
    let (request_e, _) = StoryboardWireRequest {
        document: Some(document.clone()),
        orrery_plan: None,
        subject: Some("sol".to_string()),
        seed: Some(7),
        limit: Some(8),
        cursor: None,
        look: None,
        expected_revision: None,
        dialogue: None,
        operation: None,
        materialize: None,
        edits: vec![],
        undo_last: None,
    }
    .into_native()
    .expect("wire resolves");
    fixed_err_session
        .build_manifest(&request_e, &OperationContext::unlimited())
        .expect("board builds");
    let plan_err = BoardPlan {
        operation: "manifest".to_string(),
        materialize: None,
        edits: vec![CaptionEdit {
            panel: 99,
            caption: "x".to_string(),
        }],
        undo_last: false,
    };
    let fixed_err = apply_plan(
        &mut fixed_err_session,
        &plan_err,
        &OperationContext::unlimited(),
    )
    .unwrap_err();
    assert_eq!(fixed_err.code, UNKNOWN_PANEL);
    assert_eq!(fixed_err.code, typed_err.code);

    // Cache behaviour is separate from encodes: a warm repeat
    // materialization draws nothing (AC5 counters).
    let first = typed
        .materialize(PANEL_INDEX, &OperationContext::unlimited())
        .expect("draw");
    assert!(first.drawn_this_call);
    let warm = typed
        .materialize(PANEL_INDEX, &OperationContext::unlimited())
        .expect("warm");
    assert!(!warm.drawn_this_call, "warm repeat is a cache hit");
    assert_eq!(typed.rasterizations(), 1);

    // Compact domain summary: opaque references only, within
    // the 2,048-byte cap.
    let summary = json!({
        "schema": "saiakera.sai180-summary.v1",
        "source_revision": view_typed.source_revision,
        "board_revision": view_typed.board_revision,
        "panel_ref": panel.event_id,
        "affected": {"panel": PANEL_INDEX, "sample": panel.montage, "shot": panel.shot},
        "invalidated": view_typed.invalidated_panels,
        "counters": {
            "rasterizations": view_typed.rasterizations,
            "encodings": manifest_t.counters.encodings,
            "cache_hits": 1,
        },
    });
    let summary_text = serde_json::to_string(&summary).unwrap();
    assert!(
        summary_text.len() <= JOURNEY_SUMMARY_MAX_BYTES,
        "summary {} bytes over cap",
        summary_text.len()
    );
    assert!(
        !summary_text.contains("/var/"),
        "no host paths in the summary"
    );
    assert!(
        !summary_text.contains("data:image"),
        "no image bytes in the summary"
    );
    evidence(
        "ac1_fixed_route",
        json!({
            "verdict": "PASS",
            "source_revision": manifest_t.source_revision,
            "board_revision": view_typed.board_revision,
            "panel_ref": panel.event_id,
            "sample": panel.montage,
            "invalidated": view_typed.invalidated_panels,
            "summary_bytes": summary_text.len(),
            "encodings": manifest_t.counters.encodings,
            "cache_hits": 1,
            "rasterizations": typed.rasterizations(),
            "model_tokens": "NOT_RUN",
        }),
    );
}

/// AC2 host core + AC3 broker stops: the strategy tries two
/// predeclared positions, reaches the reserve third only on a
/// complete miss, and every dispatch charges the same parent
/// grant. Incomplete masks never unlock the reserve; a
/// rotated (expired) handle resolves stale; a replayed
/// envelope charges nothing twice; an ungranted overlay
/// binding refuses `missing_grant` (explicit capability
/// absence, the disabled-isolation posture).
#[test]
fn sai180_ac2_core_strategy_reserve_gates_and_expiry() {
    let (_, manifest, document) = typed_board();
    let panel = manifest.panels[PANEL_INDEX].clone();

    // --- Complete-miss path: a and b cross, reserve c clears.
    let profile = overlay_profile(
        &panel.event_id,
        panel.montage,
        vec![pos_a(), pos_b_cross(), pos_c()],
    );
    let direct_c = measure_overlay_position(
        &profile,
        profile.positions.iter().find(|p| p.id == "pos-c").unwrap(),
    );
    assert_eq!(direct_c.status, "clear");
    assert_eq!(direct_c.covered_subject_px, 0);
    let direct_a = measure_overlay_position(&profile, &pos_a());
    assert_eq!(direct_a.status, "crosses");
    assert!(direct_a.covered_subject_px > 0);

    let grant = overlay_grant(document.clone(), "sol", 7, profile);
    let core = core_with(grant, "op-sai180-core");
    let mut client = Client::new(core.clone());
    let found = client.discover();
    let result = &found["result"];
    assert_eq!(result["overlay_profile"]["panel_ref"], panel.event_id);
    assert_eq!(result["overlay_profile"]["sample"], panel.montage);
    assert_eq!(
        result["overlay_profile"]["positions"],
        json!(["pos-a", "pos-b", "pos-c"])
    );
    assert!(
        result["typescript"].as_str().unwrap().contains("overlay("),
        "granted overlay projects: {}",
        result["typescript"]
    );
    // SAI-205: the strategy names positions from the
    // discovered profile (primaries first, reserve third),
    // never from literals baked into the consumer.
    let declared: Vec<String> = result["overlay_profile"]["positions"]
        .as_array()
        .expect("declared positions")
        .iter()
        .map(|p| p.as_str().expect("position id").to_string())
        .collect();
    let primaries: Vec<&str> = declared[..2].iter().map(String::as_str).collect();
    let reserve_id: &str = &declared[2];

    let first = client.overlay(&primaries);
    assert_eq!(first["ok"], true, "{first}");
    assert_eq!(first["result"]["schema"], CODEMODE_OVERLAY_SCHEMA);
    assert_eq!(first["result"]["status"], "miss");
    assert_eq!(first["result"]["picks"].as_array().unwrap().len(), 0);
    assert_eq!(first["result"]["images"], 0);
    for view in first["result"]["positions"].as_array().unwrap() {
        assert_eq!(view["status"], "crosses", "{view}");
        assert!(view["covered_subject_px"].as_u64().unwrap() > 0);
        assert!(
            view["ref"]
                .as_str()
                .unwrap()
                .starts_with(OVERLAY_DETAIL_PREFIX),
            "{view}"
        );
    }
    let ref_b = first["result"]["positions"][1]["ref"]
        .as_str()
        .unwrap()
        .to_string();
    let parent = first["result"]["budget"]["parent_operation_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(parent, "op-sai180-core");

    let inspected = client.call("inspect", json!({"ref": ref_b}));
    assert_eq!(inspected["ok"], true, "{inspected}");
    assert_eq!(inspected["result"]["candidate"]["id"], "pos-b");
    assert_eq!(inspected["result"]["candidate"]["status"], "crosses");

    let second = client.overlay(&[reserve_id]);
    assert_eq!(second["ok"], true, "{second}");
    assert_eq!(second["result"]["status"], "clear");
    assert_eq!(second["result"]["picks"][0]["id"], "pos-c");
    assert_eq!(second["result"]["budget"]["parent_operation_id"], parent);
    let ref_c = second["result"]["positions"][0]["ref"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        ref_c, direct_c.reference,
        "both routes mint the same reference"
    );
    assert_eq!(
        second["result"]["positions"][0]["covered_subject_px"],
        direct_c.covered_subject_px
    );

    // Reserve already spent: a second reserve dispatch refuses
    // and charges nothing.
    let again = client.overlay(&["pos-c"]);
    assert_eq!(again["code"], SECOND_BATCH_NOT_ALLOWED, "{again}");

    let submit = client.call(
        "submit",
        json!({
            "summary": "complete miss then reserve clear at pos-c",
            "evidence_refs": [ref_c],
            "chosen": "pos-c",
        }),
    );
    assert_eq!(submit["ok"], true, "{submit}");
    assert_eq!(submit["result"]["provenance"], "guest_authored_unmeasured");
    let snapshot = core.snapshot();
    assert_eq!(snapshot.parent_operation_id, "op-sai180-core");
    assert_eq!(snapshot.variants_used, 3, "same grant charged every child");
    assert_eq!(snapshot.calls_by_fn.get("overlay").copied(), Some(2));
    assert_eq!(snapshot.overlay_positions_evaluated, 3);
    assert!(snapshot.overlay_reserve_dispatched);
    assert_eq!(snapshot.overlay_first_batch_status.as_deref(), Some("miss"));
    assert_eq!(snapshot.images_returned, 0);
    assert_eq!(snapshot.proposals.len(), 1);
    assert_eq!(snapshot.proposals[0].chosen.as_deref(), Some("pos-c"));
    assert_eq!(
        snapshot
            .rejections_by_code
            .get(SECOND_BATCH_NOT_ALLOWED)
            .copied(),
        Some(1)
    );

    // Expired handle: rotation moves minted refs to stale; the
    // old revision envelope and a submit citing the old ref
    // both stop without widening.
    core.rotate_document(rotated_document("sai180-rotated"));
    let stale_revision = client.overlay(&["pos-a"]);
    assert_eq!(
        stale_revision["code"], STALE_REVISION_CODEMODE,
        "{stale_revision}"
    );
    let discovered = client.discover();
    assert_eq!(discovered["ok"], true, "{discovered}");
    let expired = client.call("inspect", json!({"ref": ref_c}));
    assert_eq!(expired["code"], STALE_DETAIL_REFERENCE, "{expired}");
    let resurrect = client.call(
        "submit",
        json!({"summary": "cite expired ref", "evidence_refs": [ref_c], "chosen": "pos-c"}),
    );
    assert_eq!(resurrect["code"], "foreign_evidence", "{resurrect}");
    assert_eq!(
        core.snapshot().proposals.len(),
        1,
        "no second proposal minted"
    );

    // --- Clear on the first batch: the reserve stays locked.
    let profile2 = overlay_profile(
        &panel.event_id,
        panel.montage,
        vec![pos_a(), pos_b_clear(), pos_c()],
    );
    let core2 = core_with(
        overlay_grant(document.clone(), "sol", 7, profile2),
        "op-sai180-clear",
    );
    let mut client2 = Client::new(core2.clone());
    let found2 = client2.discover();
    let declared2: Vec<String> = found2["result"]["overlay_profile"]["positions"]
        .as_array()
        .expect("declared positions")
        .iter()
        .map(|p| p.as_str().expect("position id").to_string())
        .collect();
    let primaries2: Vec<&str> = declared2[..2].iter().map(String::as_str).collect();
    let first2 = client2.overlay(&primaries2);
    assert_eq!(first2["result"]["status"], "clear", "{first2}");
    assert_eq!(first2["result"]["picks"][0]["id"], "pos-b");
    let reserve2 = client2.overlay(&["pos-c"]);
    assert_eq!(reserve2["code"], SECOND_BATCH_NOT_ALLOWED, "{reserve2}");
    assert_eq!(core2.snapshot().variants_used, 2);
    assert!(!core2.snapshot().overlay_reserve_dispatched);

    // --- Incomplete mask: measurements refuse to certify and
    // the reserve never unlocks; the stop spends nothing more.
    let mut incomplete = overlay_profile(
        &panel.event_id,
        panel.montage,
        vec![pos_a(), pos_b_cross(), pos_c()],
    );
    incomplete.base_ids = Arc::from(vec![0u32; 1000].into_boxed_slice());
    let core3 = core_with(
        overlay_grant(document.clone(), "sol", 7, incomplete),
        "op-sai180-incomplete",
    );
    let mut client3 = Client::new(core3.clone());
    client3.discover();
    let first3 = client3.overlay(&["pos-a", "pos-b"]);
    assert_eq!(first3["ok"], true, "{first3}");
    assert_eq!(first3["result"]["status"], "incomplete");
    assert_eq!(first3["result"]["picks"].as_array().unwrap().len(), 0);
    for view in first3["result"]["positions"].as_array().unwrap() {
        assert_eq!(view["status"], "incomplete", "{view}");
    }
    let reserve3 = client3.overlay(&["pos-c"]);
    assert_eq!(reserve3["code"], SECOND_BATCH_NOT_ALLOWED, "{reserve3}");
    assert_eq!(
        core3.snapshot().variants_used,
        2,
        "reserve attempt charged nothing"
    );
    assert!(!core3.snapshot().overlay_reserve_dispatched);

    // --- Replay: identical envelope bytes charge once.
    let profile4 = overlay_profile(
        &panel.event_id,
        panel.montage,
        vec![pos_a(), pos_b_cross(), pos_c()],
    );
    let core4 = core_with(
        overlay_grant(document.clone(), "sol", 7, profile4),
        "op-sai180-replay",
    );
    let mut client4 = Client::new(core4);
    client4.discover();
    client4.seq += 1;
    let envelope = json!({
        "v": 1, "seq": client4.seq, "nonce": "replay-overlay-1", "fn": "overlay",
        "revision": client4.revision,
        "args": {"positions": ["pos-a"], "images": 0},
    });
    let body = serde_json::to_vec(&envelope).unwrap();
    let (_, first4) = client4.core.handle(Some(TOKEN), &body);
    assert_eq!(first4["ok"], true, "{first4}");
    let (_, replay4) = client4.core.handle(Some(TOKEN), &body);
    assert_eq!(replay4["code"], "replay_detected", "{replay4}");
    assert_eq!(client4.core.snapshot().variants_used, 1);

    // --- Capability absence: a grant without the overlay
    // binding refuses explicitly and charges nothing. This is
    // the disabled-isolation posture: installed recipes and
    // the fixed route above keep working with no sandbox.
    let plain = CodeModeGrant::new(document.clone(), "sol", 7);
    let core5 = core_with(plain, "op-sai180-plain");
    let mut client5 = Client::new(core5.clone());
    client5.discover();
    let refused = client5.overlay(&["pos-a"]);
    assert_eq!(refused["code"], "missing_grant", "{refused}");
    assert_eq!(core5.snapshot().variants_used, 0);

    evidence(
        "ac2_core_strategy",
        json!({
            "verdict": "PASS",
            "parent_operation_id": "op-sai180-core",
            "variants_used": 3,
            "overlay_calls": 2,
            "first_batch": "miss",
            "reserve_pick": direct_c.position_id,
            "covered_subject_px": direct_c.covered_subject_px,
            "subject_px": direct_c.subject_px,
            "expired_handle": STALE_DETAIL_REFERENCE,
            "model_tokens": "NOT_RUN",
        }),
    );
}

/// SAI-200: overlay decisions must not depend on candidate order
/// and the reserve may open only after a complete miss over BOTH
/// primaries. Two-pixel mask (frame 2x1, subject id 7): pixel 0
/// is subject in the default base, pixel 1 is clear background;
/// an outside rectangle (x=5) measures `incomplete`.
#[test]
fn sai200_overlay_order_independence_and_reserve_gate() {
    // --- Permuting a clear and an outside candidate must not
    // flip the batch outcome (precedence clear > incomplete).
    let mk_flip = || {
        sai200_profile(
            vec![7, 0],
            vec![
                sai200_pos("pos-a", 1), // clear: covers background pixel
                sai200_pos("pos-b", 5), // incomplete: outside the frame
                sai200_pos("pos-c", 1), // reserve
            ],
        )
    };
    let (_, mut c1) = sai200_client(mk_flip(), "op-sai200-flip-ab");
    let ab = c1.overlay(&["pos-a", "pos-b"]);
    let (_, mut c2) = sai200_client(mk_flip(), "op-sai200-flip-ba");
    let ba = c2.overlay(&["pos-b", "pos-a"]);
    assert_eq!(ab["ok"], true, "{ab}");
    assert_eq!(ba["ok"], true, "{ba}");
    assert_eq!(ab["result"]["status"], "clear", "ab: {ab}");
    assert_eq!(
        ab["result"]["status"], ba["result"]["status"],
        "permutation flipped the outcome: ab={ab} ba={ba}"
    );
    assert_eq!(
        ab["result"]["positions"], ba["result"]["positions"],
        "permutation changed the reported positions"
    );
    assert_eq!(ab["result"]["picks"], ba["result"]["picks"]);
    assert_eq!(ab["result"]["picks"][0]["id"], "pos-a");

    // --- A lone miss must not grant the reserve: both primaries
    // cross here, but only pos-a has been measured.
    let mk_miss = || {
        sai200_profile(
            vec![7, 7],
            vec![
                sai200_pos("pos-a", 0),
                sai200_pos("pos-b", 1),
                sai200_pos("pos-c", 0),
            ],
        )
    };
    let (core_lone, mut lone) = sai200_client(mk_miss(), "op-sai200-lone");
    let one = lone.overlay(&["pos-a"]);
    assert_eq!(one["result"]["status"], "miss", "{one}");
    assert_eq!(
        core_lone.snapshot().overlay_first_batch_status,
        None,
        "a lone primary cannot complete the first batch"
    );
    let early = lone.overlay(&["pos-c"]);
    assert_eq!(early["code"], SECOND_BATCH_NOT_ALLOWED, "{early}");
    assert_eq!(core_lone.snapshot().variants_used, 1);
    assert!(!core_lone.snapshot().overlay_reserve_dispatched);

    // Duplicate retries of the same primary still cannot unlock:
    // pos-b is still missing.
    let dup = lone.overlay(&["pos-a"]);
    assert_eq!(dup["ok"], true, "{dup}");
    let early2 = lone.overlay(&["pos-c"]);
    assert_eq!(early2["code"], SECOND_BATCH_NOT_ALLOWED, "{early2}");

    // --- Completing the primary set across dispatches (in either
    // order) opens the reserve exactly once.
    let (core_split, mut split) = sai200_client(mk_miss(), "op-sai200-split");
    assert_eq!(split.overlay(&["pos-a"])["result"]["status"], "miss");
    assert_eq!(core_split.snapshot().overlay_first_batch_status, None);
    assert_eq!(split.overlay(&["pos-b"])["result"]["status"], "miss");
    assert_eq!(
        core_split.snapshot().overlay_first_batch_status.as_deref(),
        Some("miss")
    );
    let reserve = split.overlay(&["pos-c"]);
    assert_eq!(reserve["ok"], true, "{reserve}");
    assert!(core_split.snapshot().overlay_reserve_dispatched);

    let (_, mut rev) = sai200_client(mk_miss(), "op-sai200-split-rev");
    rev.overlay(&["pos-b"]);
    rev.overlay(&["pos-a"]);
    assert_eq!(
        rev.overlay(&["pos-c"])["ok"],
        true,
        "reversed split completes"
    );

    // One dispatch naming both primaries permuted agrees, and
    // reports positions in declared order.
    let (_, mut both) = sai200_client(mk_miss(), "op-sai200-both-rev");
    let both_rev = both.overlay(&["pos-b", "pos-a"]);
    assert_eq!(both_rev["result"]["status"], "miss", "{both_rev}");
    assert_eq!(both_rev["result"]["positions"][0]["id"], "pos-a");
    assert_eq!(both_rev["result"]["positions"][1]["id"], "pos-b");
    assert_eq!(both.overlay(&["pos-c"])["ok"], true);

    // --- One valid clear ends the search in either dispatch
    // order: the reserve stays locked once pos-b has cleared.
    let mk_clear = || {
        sai200_profile(
            vec![7, 0],
            vec![
                sai200_pos("pos-a", 0), // crosses
                sai200_pos("pos-b", 1), // clear
                sai200_pos("pos-c", 1), // reserve
            ],
        )
    };
    for (parent, order) in [
        ("op-sai200-clear-ab", ["pos-a", "pos-b"]),
        ("op-sai200-clear-ba", ["pos-b", "pos-a"]),
    ] {
        let (core_cl, mut cl) = sai200_client(mk_clear(), parent);
        let first = cl.overlay(&order);
        assert_eq!(first["result"]["status"], "clear", "{first}");
        assert_eq!(cl.overlay(&["pos-c"])["code"], SECOND_BATCH_NOT_ALLOWED);
        assert!(!core_cl.snapshot().overlay_reserve_dispatched);
    }
    // Split-order clear: cross first, clear second must not leave
    // a stale `miss` first-batch alive to open the reserve.
    let (core_sc, mut sc) = sai200_client(mk_clear(), "op-sai200-split-clear");
    sc.overlay(&["pos-a"]);
    let second = sc.overlay(&["pos-b"]);
    assert_eq!(second["result"]["status"], "clear", "{second}");
    assert_eq!(
        core_sc.snapshot().overlay_first_batch_status.as_deref(),
        Some("clear")
    );
    assert_eq!(sc.overlay(&["pos-c"])["code"], SECOND_BATCH_NOT_ALLOWED);
    assert!(!core_sc.snapshot().overlay_reserve_dispatched);

    // --- Incomplete coverage (cross + outside, no clear) agrees
    // under permutation and never opens the reserve.
    let mk_inc = || {
        sai200_profile(
            vec![7, 0],
            vec![
                sai200_pos("pos-a", 0), // crosses
                sai200_pos("pos-b", 5), // incomplete: outside
                sai200_pos("pos-c", 1), // reserve
            ],
        )
    };
    for (parent, order) in [
        ("op-sai200-inc-ab", ["pos-a", "pos-b"]),
        ("op-sai200-inc-ba", ["pos-b", "pos-a"]),
    ] {
        let (core_inc, mut inc) = sai200_client(mk_inc(), parent);
        let first = inc.overlay(&order);
        assert_eq!(first["result"]["status"], "incomplete", "{first}");
        assert_eq!(first["result"]["picks"].as_array().unwrap().len(), 0);
        assert_eq!(inc.overlay(&["pos-c"])["code"], SECOND_BATCH_NOT_ALLOWED);
        assert!(!core_inc.snapshot().overlay_reserve_dispatched);
    }

    // --- Work counters charge real executions only (AC2): the
    // full mask is prepared once per subject+revision, sampled
    // pixels count complete rectangles actually scanned, and
    // a retry charges the parent variant allowance again.
    let (core_ct, mut ct) = sai200_client(mk_miss(), "op-sai200-counters");
    ct.overlay(&["pos-a", "pos-b"]);
    let snap = core_ct.snapshot();
    assert_eq!(snap.overlay_mask_preparations, 1, "one full-mask scan");
    assert_eq!(snap.overlay_sampled_px, 2, "two 1px rectangles sampled");
    assert_eq!(snap.overlay_primaries_measured, 2);
    assert_eq!(snap.overlay_positions_evaluated, 2);
    assert_eq!(snap.variants_used, 2);
    ct.overlay(&["pos-a"]); // retry: charged, sampled again
    let snap = core_ct.snapshot();
    assert_eq!(snap.overlay_mask_preparations, 1, "mask not rescanned");
    assert_eq!(snap.overlay_sampled_px, 3);
    assert_eq!(snap.overlay_positions_evaluated, 3);
    assert_eq!(snap.variants_used, 3, "retry charges the parent budget");
    assert_eq!(snap.overlay_primaries_measured, 2);
    ct.overlay(&["pos-c"]); // reserve: sampled, no new preparation
    let snap = core_ct.snapshot();
    assert_eq!(snap.overlay_mask_preparations, 1);
    assert_eq!(snap.overlay_sampled_px, 4);
    assert_eq!(snap.variants_used, 4);

    // An outside (incomplete) rectangle samples nothing.
    let (core_ci, mut ci) = sai200_client(mk_inc(), "op-sai200-counters-inc");
    ci.overlay(&["pos-a", "pos-b"]);
    let snap = core_ci.snapshot();
    assert_eq!(snap.overlay_mask_preparations, 1);
    assert_eq!(snap.overlay_sampled_px, 1, "only the inside rectangle");
    assert_eq!(snap.overlay_primaries_measured, 2);
    assert_eq!(
        snap.overlay_first_batch_status.as_deref(),
        Some("incomplete")
    );

    evidence(
        "sai200_order_and_reserve_gate",
        json!({
            "verdict": "PASS",
            "mask": "2x1 subject=7",
            "precedence": "clear>incomplete>miss",
            "lone_miss_opens_reserve": false,
            "permutation_agrees": true,
            "model_tokens": "NOT_RUN",
        }),
    );
}

static SEQ: AtomicUsize = AtomicUsize::new(0);

fn tmpdir(name: &str) -> PathBuf {
    let n = SEQ.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("sai180-{name}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn frames(value: u64) -> Amount {
    Amount {
        amount_value: value,
        unit: "frames".to_string(),
    }
}

/// Counting backend over the published fake renderer: records
/// every render and its input, so unrelated full-shot renders
/// are measured, not assumed.
#[derive(Clone, Default)]
struct CountingBackend {
    calls: Arc<AtomicUsize>,
    inputs: Arc<Mutex<Vec<JobInput>>>,
}

impl CountingBackend {
    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl RenderBackend for CountingBackend {
    fn name(&self) -> &str {
        FAKE_BACKEND
    }
    fn render(&mut self, input: &JobInput, ctx: &OperationContext) -> Result<Vec<u8>, JobError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.inputs.lock().unwrap().push(*input);
        FakeRenderer.render(input, ctx).map_err(|e| JobError {
            code: e.code,
            message: e.message,
            path: None,
        })
    }
}

fn no_hook() -> impl FnMut(ExecPoint) -> Result<(), JobError> {
    |_| Ok(())
}

fn job_intention(key: &str, base_revision: &str, frame: u32) -> JobIntention {
    let input = JobInput::Cinematic(CinematicInput {
        frame,
        count: 960,
        fps: 24,
        end_cm: 550,
    });
    JobIntention {
        project_id: "sai180-journey".to_string(),
        owner: PRODUCER.to_string(),
        idempotency_key: key.to_string(),
        base_revision: base_revision.to_string(),
        backend: FAKE_BACKEND.to_string(),
        input,
        input_digest: job_input_digest(&input),
        quota: frames(120),
        expires_on: EXPIRES.to_string(),
    }
}

fn committed(store: &saiakera::jobs::JobStore) -> u64 {
    store
        .current_state()
        .expect("ledger")
        .checked_committed()
        .expect("committed")
}

/// AC3 job stops: a read-only grant cannot submit, a replayed
/// key with the same intention coalesces without a second
/// allowance, a replayed key with a changed bound field
/// conflicts, and an expired artifact handle stops without
/// resubmission spending new quota.
#[test]
fn sai180_ac3_job_grant_replay_and_expiry_stops() {
    let (_, manifest, _) = typed_board();
    let dir = tmpdir("ac3");
    let store = saiakera::jobs::JobStore::open(dir.join("jobs"), "sai180-journey", frames(1000))
        .expect("open store");
    let sample = manifest.panels[PANEL_INDEX].montage;
    let intention = job_intention("sai180-key-1", &manifest.source_revision, sample);

    // Read-only client: status only, submit refuses.
    let readonly = JobGrant::status_only(PRODUCER);
    let refused = store.submit(&intention, &readonly, DATE).unwrap_err();
    assert_eq!(refused.code, PERMISSION_DENIED, "{refused:?}");
    assert_eq!(committed(&store), 0, "read-only attempt reserved nothing");

    // Production grant (separate from any guest grant): submit
    // once, then replay the identical intention.
    let producer = JobGrant::owner(PRODUCER);
    let first = store.submit(&intention, &producer, DATE).expect("submit");
    assert!(first.created);
    assert_eq!(committed(&store), 120);
    let replay = store.submit(&intention, &producer, DATE).expect("replay");
    assert!(!replay.created, "same intention replays as the same job");
    assert_eq!(replay.view.job_id, first.view.job_id);
    assert_eq!(committed(&store), 120, "replay spends no second allowance");

    // Replayed key, changed bound field (frame): conflict.
    let changed = job_intention("sai180-key-1", &manifest.source_revision, sample + 1);
    let conflict = store.submit(&changed, &producer, DATE).unwrap_err();
    assert_eq!(conflict.code, IDEMPOTENCY_CONFLICT, "{conflict:?}");
    assert_eq!(committed(&store), 120);

    // Execute once; the artifact opens inside its expiry.
    let mut backend = CountingBackend::default();
    let outcome = store
        .execute(
            &first.view.job_id,
            &producer,
            &mut backend,
            &OperationContext::unlimited(),
            DATE,
            &mut no_hook(),
        )
        .expect("execute");
    assert!(outcome.rendered);
    assert_eq!(backend.calls(), 1);
    let opened = store
        .open_artifact(&outcome.handle, &producer, EXPIRES)
        .expect("open inside expiry");
    let bytes = std::fs::read(&opened).expect("artifact bytes");
    assert!(!bytes.is_empty());

    // Expired handle: opening after `expires_on` stops, and a
    // resubmission still coalesces onto the completed job.
    let expired = store
        .open_artifact(&outcome.handle, &producer, "2027-01-15")
        .unwrap_err();
    assert_eq!(expired.code, HANDLE_EXPIRED, "{expired:?}");
    let after = store.submit(&intention, &producer, DATE).expect("resubmit");
    assert!(!after.created);
    assert_eq!(after.view.job_id, first.view.job_id);
    assert_eq!(
        committed(&store),
        120,
        "expiry stop spends no new allowance"
    );

    evidence(
        "ac3_job_stops",
        json!({
            "verdict": "PASS",
            "job_id": first.view.job_id,
            "committed_quota": committed(&store),
            "renders": backend.calls(),
            "read_only_code": PERMISSION_DENIED,
            "conflict_code": IDEMPOTENCY_CONFLICT,
            "expired_code": HANDLE_EXPIRED,
        }),
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Label plate rendered into the delivered movie (SAI-205):
/// a near-white plate with a dark border — the pixels the
/// opaque caption composite stands for. The subject colour
/// and the background stay untouched outside the plate.
const LABEL_PLATE_RGB: [u8; 3] = [248, 248, 244];
const LABEL_BORDER_RGB: [u8; 3] = [24, 24, 24];

/// Production publication backend for the AC4 acceptance
/// job (SAI-205): named by its encode-profile digest like
/// the SAI-178 jobs, it rasterizes the *same* regenerated
/// subject frame the broker measured, paints the trusted
/// label plate into the affected movie interval only, and
/// encodes the delivered movie through the production
/// ffmpeg encoder. The job store, not this glue, owns
/// claim, publication and artifact identity.
struct OverlayCompositeBackend {
    backend_name: String,
    profile: EncodeProfile,
    base_rgb: Arc<Vec<u8>>,
    rect: CaptionRect,
    calls: Arc<AtomicUsize>,
}

impl OverlayCompositeBackend {
    fn paint_plate(rgba: &mut [u8], width: usize, rect: CaptionRect) {
        for row in rect.y..rect.y + rect.height {
            for col in rect.x..rect.x + rect.width {
                let border = col < rect.x + 3
                    || col + 3 >= rect.x + rect.width
                    || row < rect.y + 3
                    || row + 3 >= rect.y + rect.height;
                let colour = if border {
                    LABEL_BORDER_RGB
                } else {
                    LABEL_PLATE_RGB
                };
                let at = (row as usize * width + col as usize) * 4;
                rgba[at] = colour[0];
                rgba[at + 1] = colour[1];
                rgba[at + 2] = colour[2];
                rgba[at + 3] = 255;
            }
        }
    }
}

impl RenderBackend for OverlayCompositeBackend {
    fn name(&self) -> &str {
        &self.backend_name
    }
    fn render(&mut self, input: &JobInput, ctx: &OperationContext) -> Result<Vec<u8>, JobError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let clock = input.cinematic_fields().expect("cinematic input");
        let total = clock.count as usize;
        assert_eq!(
            total, self.profile.frames as usize,
            "movie frame count must match the encode profile"
        );
        assert_eq!(clock.fps, self.profile.fps);
        ctx.charge_work(WorkUnits {
            pixels: (self.profile.width as u64) * (self.profile.height as u64) * total as u64,
            ..WorkUnits::default()
        })?;
        let width = self.profile.width as usize;
        let mut encoder = FfmpegEncoder::start(&self.profile).map_err(|e| JobError {
            code: e.code,
            message: e.message,
            path: e.path,
        })?;
        for index in 0..total {
            let mut rgba = vec![0u8; self.profile.frame_bytes()];
            for (src, dst) in self.base_rgb.chunks_exact(3).zip(rgba.chunks_exact_mut(4)) {
                px_copy(dst, src);
            }
            // Boundary frames (first and last) carry no plate;
            // the affected interval between them does.
            if index >= 1 && index + 1 < total {
                Self::paint_plate(&mut rgba, width, self.rect);
            }
            encoder.write_frame(&rgba).map_err(|e| JobError {
                code: e.code,
                message: e.message,
                path: e.path,
            })?;
        }
        encoder.finish().map_err(|e| JobError {
            code: e.code,
            message: e.message,
            path: e.path,
        })
    }
}

fn px_copy(dst: &mut [u8], src: &[u8]) {
    dst[0] = src[0];
    dst[1] = src[1];
    dst[2] = src[2];
    dst[3] = 255;
}

fn decoded_px(frame: &[u8], width: usize, x: usize, y: usize) -> [i32; 3] {
    let at = (y * width + x) * 4;
    [
        i32::from(frame[at]),
        i32::from(frame[at + 1]),
        i32::from(frame[at + 2]),
    ]
}

fn colour_close(a: [i32; 3], b: [i32; 3], tolerance: i32) -> bool {
    a.iter().zip(&b).all(|(x, y)| (x - y).abs() <= tolerance)
}

/// AC4: the trusted client explicitly chooses the measured
/// clear position under its separate production grant. Only
/// the affected sample is recomposited over the reused base
/// ids and published as one job artifact; the world digest is
/// unchanged, no physics runs, and no unrelated full-shot
/// render happens. Measured, skipped and unsupported evidence
/// are reported independently.
#[test]
fn sai180_ac4_trusted_choice_recomposites_one_sample() {
    let (mut session, manifest, document) = typed_board();
    let panel = manifest.panels[PANEL_INDEX].clone();
    let sample = panel.montage;
    let world_before = blake3::hash(serde_json::to_string(&document).unwrap().as_bytes())
        .to_hex()
        .to_string();
    let source_before = manifest.source_revision.clone();

    // One regenerated subject frame feeds everything
    // (SAI-205): its ids are the measured mask, its ids are
    // the composite source, and its rgb is the delivered
    // movie's base. No second laboratory render stands in.
    let (frame, subject_render_id) = subject_frame();
    let profile = OverlayProfile {
        panel_ref: panel.event_id.clone(),
        sample,
        width: saiakera::scene::W as u32,
        height: saiakera::scene::H as u32,
        subject_render_id,
        base_ids: Arc::from(frame.ids.clone().into_boxed_slice()),
        positions: vec![pos_a(), pos_b_cross(), pos_c()],
    };
    assert_eq!(
        profile.base_ids.as_ref(),
        frame.ids.as_slice(),
        "measured mask is the delivered frame's ids"
    );
    let fact_a = measure_overlay_position(&profile, &pos_a());
    let fact_c = measure_overlay_position(&profile, &pos_c());
    assert_eq!(fact_a.status, "crosses");
    assert_eq!(fact_c.status, "clear");
    let subject_px = frame
        .ids
        .iter()
        .filter(|&&id| id == subject_render_id)
        .count() as u32;
    assert_eq!(fact_c.subject_px, subject_px);

    // Changed-marker negative (AC2): if the protected marker
    // moves under the chosen rectangle, the same position no
    // longer measures clear and mints a different reference.
    let mut changed_ids = frame.ids.clone();
    for row in pos_c().rect.y..pos_c().rect.y + pos_c().rect.height {
        let start = row as usize * profile.width as usize + pos_c().rect.x as usize;
        changed_ids[start..start + pos_c().rect.width as usize].fill(subject_render_id);
    }
    let changed_profile = OverlayProfile {
        base_ids: Arc::from(changed_ids.into_boxed_slice()),
        ..profile.clone()
    };
    let changed_fact = measure_overlay_position(&changed_profile, &pos_c());
    assert_eq!(changed_fact.status, "crosses", "changed marker must fail");
    assert_eq!(
        changed_fact.covered_subject_px,
        pos_c().rect.width * pos_c().rect.height
    );
    assert_ne!(changed_fact.reference, fact_c.reference);

    // Explicit trusted choice: the position the measurement
    // actually cleared, looked up by its measured fact.
    let chosen = profile
        .positions
        .iter()
        .find(|p| p.id == fact_c.position_id)
        .expect("chosen position declared")
        .clone();
    let view_before = session.view().expect("board stands");
    let board_view = session
        .edit_caption(PANEL_INDEX, CORRECTED_CAPTION, &view_before.board_revision)
        .expect("trusted caption edit");
    assert_eq!(board_view.invalidated_panels, vec![PANEL_INDEX]);
    assert_eq!(board_view.source_revision, source_before);

    // Recomposite only the affected sample over the base ids.
    let baseline = measure_fixture_frame(
        DecorationPlacement::Absent,
        sample,
        &source_before,
        "concrete",
        "baseline",
        "geometry",
    )
    .expect("baseline frame");
    // The baseline measurement binds to the same frame: its
    // subject counts are this frame's subject pixels.
    assert_eq!(baseline.observation.visible_px, subject_px);
    assert_eq!(baseline.observation.isolated_px, subject_px);
    let composite = caption_composite_frame(
        &frame.ids,
        &baseline,
        subject_render_id,
        &chosen.rect,
        "caption",
    )
    .expect("clear composite");
    assert_eq!(composite.key.sample, sample);
    assert_eq!(composite.key.representation, "finish");
    assert_eq!(composite.key.pass, "overlay-composite");
    assert_eq!(composite.key.camera, baseline.key.camera);
    assert_eq!(
        composite.observation.visible_px,
        baseline.observation.visible_px
    );
    assert!(
        composite
            .observation
            .occluders
            .iter()
            .all(|o| o.by != "caption"),
        "clear label covers no subject pixels: {:?}",
        composite.observation.occluders
    );

    // The crossing position, composited for contrast, covers
    // exactly the measured pixels and no more.
    let crossing = caption_composite_frame(
        &frame.ids,
        &baseline,
        subject_render_id,
        &pos_a().rect,
        "caption",
    )
    .expect("crossing composite");
    let caption_px = crossing
        .observation
        .occluders
        .iter()
        .find(|o| o.by == "caption")
        .map(|o| o.px)
        .unwrap_or(0);
    assert_eq!(caption_px, fact_a.covered_subject_px);
    assert_eq!(
        crossing.observation.visible_px,
        baseline.observation.visible_px - fact_a.covered_subject_px
    );

    // Certification: composite coverage certifies; missing
    // coverage reports the affected interval unmeasured and
    // keeps the original byte-identical.
    let certified = certify_composite(&baseline, Some(&composite), (sample, sample));
    assert!(certified.composite_available());
    let baseline_kept = baseline.clone();
    let uncertified = certify_composite(&baseline, None, (sample, sample));
    assert!(!uncertified.composite_available());
    assert_eq!(uncertified.original, baseline_kept);
    let interval = uncertified.affected_interval.expect("unmeasured interval");
    assert_eq!(
        (interval.start_sample, interval.end_sample),
        (sample, sample)
    );
    assert_eq!(interval.reason, COMPOSITE_COVERAGE_UNAVAILABLE);

    // One production job (SAI-205): the delivered movie for
    // the panel's shot interval plus one boundary frame on
    // each side. The reservation clock (`DATE`) and the
    // 24 fps film clock are the ones the measurement used;
    // the fake backend stays a component test in AC3 only.
    let dir = tmpdir("ac4");
    let affected_len = (panel.shot_range[1] - panel.shot_range[0]) as usize;
    let total_frames = affected_len + 2;
    let mut profile = EncodeProfile::h264_broadcast_24();
    profile.frames = total_frames as u32;
    if discover_encoder(&profile.encoder).is_none() {
        evidence(
            "ac4_delivered_movie",
            json!({
                "verdict": "NOT_RUN",
                "code": saiakera::headless_encode::ENCODER_UNAVAILABLE,
                "encoder": profile.encoder,
                "model_tokens": "NOT_RUN",
            }),
        );
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }
    let store = saiakera::jobs::JobStore::open(dir.join("jobs"), "sai180-journey", frames(1000))
        .expect("open store");
    let producer = JobGrant::owner(PRODUCER);
    let intention = encode_intention(
        "sai180-journey",
        PRODUCER,
        "sai180-ac4-key",
        &source_before,
        &profile,
        JobInput::Cinematic(CinematicInput {
            frame: panel.shot_range[0],
            count: total_frames as u32,
            fps: 24,
            end_cm: 550,
        }),
        frames(120),
        EXPIRES,
    );
    let submitted = store.submit(&intention, &producer, DATE).expect("submit");
    let render_calls = Arc::new(AtomicUsize::new(0));
    let mut backend = OverlayCompositeBackend {
        backend_name: profile.backend_name(),
        profile: profile.clone(),
        base_rgb: Arc::new(frame.rgb.clone()),
        rect: chosen.rect,
        calls: Arc::clone(&render_calls),
    };
    let outcome = store
        .execute(
            &submitted.view.job_id,
            &producer,
            &mut backend,
            &OperationContext::unlimited(),
            DATE,
            &mut no_hook(),
        )
        .expect("execute");
    assert!(outcome.rendered);
    assert_eq!(render_calls.load(Ordering::SeqCst), 1, "one movie render");
    let replayed = store
        .execute(
            &submitted.view.job_id,
            &producer,
            &mut backend,
            &OperationContext::unlimited(),
            DATE,
            &mut no_hook(),
        )
        .expect("execute replay");
    assert!(
        !replayed.rendered,
        "completed job replays without rendering"
    );
    assert_eq!(render_calls.load(Ordering::SeqCst), 1);
    let path = store
        .open_artifact(&outcome.handle, &producer, DATE)
        .expect("verify artifact");
    let artifact = std::fs::read(&path).expect("artifact bytes");
    assert_eq!(
        blake3::hash(&artifact).to_hex().to_string(),
        outcome.handle.blake3_hex
    );
    assert_eq!(artifact.len() as u64, outcome.handle.size_bytes);

    // Decoded delivered pixels (AC3): the plate is present
    // and uniform inside the affected interval, absent on
    // both boundary frames, the marker stays visible at
    // every measured subject pixel, and nothing outside the
    // plate band changes.
    let decoded = decode_all_frames(&artifact, profile.width, profile.height)
        .expect("decode delivered movie");
    assert_eq!(decoded.len(), total_frames, "every movie frame decodes");
    let width = frame.width;
    let plate = [
        i32::from(LABEL_PLATE_RGB[0]),
        i32::from(LABEL_PLATE_RGB[1]),
        i32::from(LABEL_PLATE_RGB[2]),
    ];
    let mut plate_checked = 0usize;
    for index in [1usize, total_frames / 2, total_frames - 2] {
        for y in (chosen.rect.y + 8)..(chosen.rect.y + chosen.rect.height - 8) {
            for x in (chosen.rect.x + 8)..(chosen.rect.x + chosen.rect.width - 8) {
                let px = decoded_px(&decoded[index], width, x as usize, y as usize);
                assert!(
                    colour_close(px, plate, 24),
                    "plate interior frame {index} at ({x},{y}): {px:?}"
                );
                plate_checked += 1;
            }
        }
    }
    assert!(
        plate_checked > 100,
        "plate interior sampled: {plate_checked}"
    );
    for index in [0usize, total_frames - 1] {
        for y in (chosen.rect.y + 8)..(chosen.rect.y + chosen.rect.height - 8) {
            for x in (chosen.rect.x + 8)..(chosen.rect.x + chosen.rect.width - 8) {
                let px = decoded_px(&decoded[index], width, x as usize, y as usize);
                assert!(
                    !colour_close(px, plate, 24),
                    "boundary frame {index} must carry no plate at ({x},{y}): {px:?}"
                );
            }
        }
    }
    let mid = total_frames / 2;
    let (mut outside_total, mut outside_changed) = (0usize, 0usize);
    for y in 0..frame.height {
        for x in 0..width {
            let inside_band = x + 4 >= chosen.rect.x as usize
                && x < (chosen.rect.x + chosen.rect.width + 4) as usize
                && y + 4 >= chosen.rect.y as usize
                && y < (chosen.rect.y + chosen.rect.height + 4) as usize;
            if inside_band {
                continue;
            }
            outside_total += 1;
            let here = decoded_px(&decoded[mid], width, x, y);
            let there = decoded_px(&decoded[0], width, x, y);
            let drift = here
                .iter()
                .zip(&there)
                .map(|(a, b)| (a - b).abs())
                .max()
                .unwrap_or(0);
            if drift > 32 {
                outside_changed += 1;
            }
        }
    }
    assert!(
        outside_changed * 200 <= outside_total,
        "outside plate band changed: {outside_changed}/{outside_total}"
    );
    let (mut marker_visible, mut marker_vs_base) = (0usize, 0usize);
    for (index, &id) in frame.ids.iter().enumerate() {
        if id != subject_render_id {
            continue;
        }
        let (x, y) = (index % width, index / width);
        let here = decoded_px(&decoded[mid], width, x, y);
        let boundary = decoded_px(&decoded[0], width, x, y);
        if colour_close(here, boundary, 32) {
            marker_visible += 1;
        }
        let base = frame.rgb_at(x, y).expect("subject rgb");
        let base = [i32::from(base[0]), i32::from(base[1]), i32::from(base[2])];
        if colour_close(here, base, 40) {
            marker_vs_base += 1;
        }
    }
    assert_eq!(
        marker_visible as u32, subject_px,
        "protected marker stays visible in the delivered affected frame"
    );
    assert!(
        (marker_vs_base as u32) * 100 >= subject_px * 99,
        "marker pixels match the measured frame: {marker_vs_base}/{subject_px}"
    );

    // Tampered delivered bytes fail the store's own digest
    // check on open; nothing is silently accepted.
    let mut tampered = artifact.clone();
    tampered[100] ^= 0xFF;
    std::fs::write(&path, &tampered).expect("tamper artifact");
    let tamper_err = store
        .open_artifact(&outcome.handle, &producer, DATE)
        .unwrap_err();
    assert_eq!(tamper_err.code, DIGEST_MISMATCH, "{tamper_err:?}");

    // World unchanged: same source revision, same document
    // digest, and the recomposition touched no other panel.
    let world_after = blake3::hash(serde_json::to_string(&document).unwrap().as_bytes())
        .to_hex()
        .to_string();
    assert_eq!(world_after, world_before, "world digest unchanged");
    assert_eq!(session.view().unwrap().source_revision, source_before);
    assert_eq!(session.rasterizations(), 0, "composite drew no new stills");

    let pixel_reads: u32 = [pos_a(), pos_b_cross(), pos_c()]
        .iter()
        .map(|p| p.rect.width * p.rect.height)
        .sum();
    evidence(
        "ac4_trusted_recomposite",
        json!({
            "verdict": "PASS",
            "chosen_position": fact_c.position_id,
            "covered_subject_px_chosen": fact_c.covered_subject_px,
            "covered_subject_px_crossing": fact_a.covered_subject_px,
            "covered_subject_px_changed_marker": changed_fact.covered_subject_px,
            "subject_px": fact_c.subject_px,
            "sample": sample,
            "shot_range": panel.shot_range,
            "movie_frames": total_frames,
            "affected_movie_frames": [1, total_frames - 2],
            "boundary_movie_frames": [0, total_frames - 1],
            "label_dwell_s_at_24fps": (total_frames - 2) as f64 / 24.0,
            "label_plate_rgb": LABEL_PLATE_RGB,
            "label_plate_interior_checked_px": plate_checked,
            "marker_visible_px_delivered": marker_visible,
            "marker_vs_measured_frame_px": marker_vs_base,
            "outside_plate_changed_px": outside_changed,
            "outside_plate_total_px": outside_total,
            "job_id": submitted.view.job_id,
            "backend": backend.backend_name,
            "encode_profile_digest": profile.digest(),
            "artifact_digest": outcome.handle.blake3_hex,
            "artifact_bytes": artifact.len(),
            "renders": render_calls.load(Ordering::SeqCst),
            "tampered_artifact_code": DIGEST_MISMATCH,
            "measured": ["caption_px", "decoded_plate_px", "marker_visible_px", "artifact_digest", "world_digest"],
            "skipped": ["new_physics", "unrelated_renders", "other_panels"],
            "unsupported": {
                "model_tokens": "NOT_RUN",
                "graphics_device": "NOT_RUN",
                "label_glyph_text": "NOT_RUN plate is the caption composite representation on this path",
            },
            "counters": {
                "pixel_reads": pixel_reads,
                "encodes_on_measurement_path": 0,
                "movie_encodes": 1,
                "physics_new": 0,
                "unrelated_full_shot_renders": 0,
            },
        }),
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// AC1 board leg over real MCP stdio: bounded discovery names
/// the animatic recipe, one invocation returns the eight-panel
/// board, and every panel identity matches the typed SDK
/// board. No overlay tool exists (no new tool per style);
/// exchanges, bytes and startup are counted apart (AC5).
#[cfg(feature = "mcp")]
#[test]
fn sai180_ac1_mcp_stdio_board_matches_typed_board() {
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Command, Stdio};
    use std::time::Instant;

    let (_, manifest, _) = typed_board();
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/examples");
    let store = std::env::temp_dir().join(format!("saiakera-sai180-mcp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&store);
    let started = Instant::now();
    let mut child = Command::new(env!("CARGO_BIN_EXE_saiakera"))
        .args([
            "mcp",
            "--root",
            root,
            "--scene",
            "puerto.json",
            "--film",
            "film-repara-libre.json",
            "--store",
        ])
        .arg(&store)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start MCP server");
    struct Client {
        stdin: std::process::ChildStdin,
        stdout: BufReader<std::process::ChildStdout>,
        next_id: i64,
        exchanges: u64,
        request_bytes: u64,
        response_bytes: u64,
    }
    impl Client {
        fn request(&mut self, method: &str, params: Value) -> Value {
            self.next_id += 1;
            let message =
                json!({"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params});
            let line = format!("{message}\n");
            self.request_bytes += line.len() as u64;
            self.exchanges += 1;
            writeln!(self.stdin, "{message}").expect("write request");
            self.stdin.flush().expect("flush request");
            let mut reply = String::new();
            self.stdout.read_line(&mut reply).expect("read response");
            self.response_bytes += reply.len() as u64;
            serde_json::from_str(&reply)
                .unwrap_or_else(|_| panic!("stdout is not JSON-RPC: {reply}"))
        }
        fn call(&mut self, name: &str, arguments: Value) -> Value {
            self.request("tools/call", json!({"name": name, "arguments": arguments}))
        }
        fn notify(&mut self, method: &str) {
            writeln!(
                self.stdin,
                "{}",
                json!({"jsonrpc": "2.0", "method": method})
            )
            .unwrap();
            self.stdin.flush().unwrap();
        }
    }
    let mut client = Client {
        stdin: child.stdin.take().expect("stdin"),
        stdout: BufReader::new(child.stdout.take().expect("stdout")),
        next_id: 0,
        exchanges: 0,
        request_bytes: 0,
        response_bytes: 0,
    };
    let hello = client.request(
        "initialize",
        json!({"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "sai180-it", "version": "0"}}),
    );
    let startup_ms = started.elapsed().as_millis();
    assert_eq!(hello["result"]["protocolVersion"], "2024-11-05");
    client.notify("notifications/initialized");

    let listed = client.request("tools/list", json!({}));
    let tools = listed["result"]["tools"].as_array().expect("tools");
    let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    assert_eq!(names.len(), 15, "no new tool per style: {names:?}");
    assert!(names.iter().all(|n| !n.contains("overlay")), "{names:?}");

    let topic = client.call(
        "saiakera_discover",
        json!({"topic": "orrery animatic storyboard board panels"}),
    );
    let topic = &topic["result"]["structuredContent"];
    assert!(
        serde_json::to_string(topic).unwrap().len() <= JOURNEY_SUMMARY_MAX_BYTES,
        "bounded discovery stays compact"
    );
    assert!(
        topic["results"]
            .as_array()
            .expect("results")
            .iter()
            .any(|r| r["name"] == "orrery-animatic" && r["kind"] == "recipe"),
        "topic names the board recipe: {topic}"
    );

    let response = client.call(
        "saiakera_run_recipe",
        json!({
            "recipe_id": "orrery-animatic",
            "arguments": {"intent": {"scene": "orrery", "seed": "7"}, "limit": 8},
        }),
    );
    let envelope = &response["result"]["structuredContent"];
    assert_eq!(envelope["ok"], true, "{envelope}");
    assert_eq!(envelope["recipe_id"], "orrery-animatic");
    let result = &envelope["result"];
    // The AC1 cap binds the compact domain summary this
    // journey reports (opaque references only), not the
    // recipe's own already-bounded result: distil the board
    // identity into that summary and cap-check the summary.
    let summary = json!({
        "schema": "saiakera.sai180-board-summary.v1",
        "source_revision": result["source_revision"],
        "board_revision": result["board_revision"],
        "panels": result["ranges"].as_array().map(|r| r.len()),
        "panel_refs": result["ranges"].as_array().map(|ranges| {
            ranges.iter().map(|r| r["event_id"].clone()).collect::<Vec<_>>()
        }),
        "still_refs": result["ranges"].as_array().map(|ranges| {
            ranges.iter().map(|r| r["still_ref"].clone()).collect::<Vec<_>>()
        }),
    });
    let compact_bytes = serde_json::to_string(&summary).unwrap().len();
    assert!(
        compact_bytes <= JOURNEY_SUMMARY_MAX_BYTES,
        "distilled summary {compact_bytes} bytes over cap"
    );
    assert_eq!(result["source_revision"], manifest.source_revision);
    let ranges = result["ranges"].as_array().expect("ranges");
    assert_eq!(ranges.len(), 8, "eight-panel board over MCP");
    for (range, panel) in ranges.iter().zip(&manifest.panels) {
        assert_eq!(range["panel"], panel.index);
        assert_eq!(range["event_id"], panel.event_id);
        assert_eq!(range["shot"], panel.shot);
        assert_eq!(range["still_ref"], panel.still_ref);
        assert_eq!(range["source_montage"], panel.montage);
    }
    assert_eq!(envelope["internal"]["encodings"], 0);
    assert_eq!(envelope["internal"]["images_encoded"], 0);
    assert!(
        envelope["exchange"]["request_bytes"].as_u64().unwrap_or(0) > 0,
        "server counted request bytes: {envelope}"
    );

    evidence(
        "ac1_mcp_stdio_board",
        json!({
            "verdict": "PASS",
            "source_revision": manifest.source_revision,
            "panels": ranges.len(),
            "compact_bytes": compact_bytes,
            "exchanges": client.exchanges,
            "request_bytes": client.request_bytes,
            "response_bytes": client.response_bytes,
            "startup_ms": startup_ms,
            "model_tokens": "NOT_RUN",
        }),
    );
    drop(client);
    let output = child.wait_with_output().expect("server exits at EOF");
    assert!(output.status.success(), "clean MCP exit");
    let _ = std::fs::remove_dir_all(&store);
}

const STRATEGY_SNIPPET: &str = r#"
import { sai } from "./sdk.ts";
const disc = await sai.discover();
const ops: string = disc.operations.map((o) => o.name).join(",");
// SAI-205: positions come from the discovered grant profile
// (primaries first, reserve third), never from literals.
const declared: readonly string[] = disc.overlay_profile?.positions ?? [];
const primaries: readonly string[] = declared.slice(0, 2);
const reserve: string | undefined = declared[2];
let firstStatus = "not_tried";
let panelRef = "";
let sample = -1;
let secondStatus = "not_tried";
let pick = "";
let ref = "";
let covered = -1;
if (primaries.length > 0) {
  const first = await sai.overlay({ positions: [...primaries], images: 0 });
  firstStatus = first.status;
  panelRef = first.panel_ref;
  sample = first.sample;
  if (first.status === "miss" && reserve) {
    const second = await sai.overlay({ positions: [reserve], images: 0 });
    secondStatus = second.status;
    pick = second.picks[0]?.id ?? "";
    ref = second.picks[0]?.ref ?? "";
    covered = second.positions[0]?.covered_subject_px ?? -1;
  }
}
let inspectStatus = "not_tried";
let inspectCovered = -1;
if (ref) {
  const insp = await sai.inspect(ref);
  const cand = insp.candidate;
  inspectStatus = cand.status ?? "";
  inspectCovered = "covered_subject_px" in cand ? cand.covered_subject_px : -1;
}
let accepted = false;
if (pick) {
  const receipt = await sai.submit({
    summary: "overlay first=" + firstStatus + " second=" + secondStatus + " pick=" + pick,
    evidence_refs: [ref],
    chosen: pick,
  });
  accepted = receipt.accepted;
}
console.log("SAI158_RESULT:" + JSON.stringify({
  first: firstStatus, second: secondStatus, pick, covered,
  inspectStatus, inspectCovered, accepted, ops,
  panel_ref: panelRef, sample,
  declared: declared.join(","),
}));
"#;

/// AC2 live: one authorized strategy in a REAL disposable
/// OpenSandbox session over the SAI-158 broker. Two
/// predeclared positions miss completely, the reserve third
/// clears, one outer invocation and two internal overlay
/// comparisons, zero image bytes to the guest, confirmed
/// cleanup and zero surviving sessions. Without an endpoint
/// this asserts the precise `NOT_RUN` diagnosis. Run
/// escalated (host network namespace) with:
///
/// `SAI157_OPENSANDBOX_ENDPOINT=http://127.0.0.1:18099 \
///   cargo test --features opensandbox --test sai180_overlay_journey -- --nocapture`
#[test]
fn sai180_ac2_live_guest_strategy_real_sandbox() {
    use saiakera::codemode::{
        CodeModeSpec, NODE_IMAGE_BY_DIGEST, cleanup_confirmed, run_code_mode,
    };
    use saiakera::sandbox::{
        CleanupState, OpenSandboxConfig, SANDBOX_NOT_RUN, confirm_gone, count_sessions,
    };
    use std::sync::Mutex as StdMutex;
    use std::time::Instant;

    static LIVE_LOCK: StdMutex<()> = StdMutex::new(());
    let _live = LIVE_LOCK.lock().unwrap_or_else(|p| p.into_inner());

    let config = match std::env::var("SAI180_OPENSANDBOX_ENDPOINT")
        .ok()
        .or_else(|| std::env::var("SAI157_OPENSANDBOX_ENDPOINT").ok())
        .filter(|e| !e.trim().is_empty())
    {
        Some(endpoint) => OpenSandboxConfig::new(endpoint.trim().trim_end_matches('/')),
        None => match OpenSandboxConfig::from_env() {
            Ok(c) => c,
            Err(e) => {
                assert_eq!(e.code, SANDBOX_NOT_RUN);
                evidence(
                    "ac2_live_not_run",
                    json!({"verdict": "NOT_RUN", "code": e.code, "message": e.message}),
                );
                return;
            }
        },
    };

    let (_, manifest, document) = typed_board();
    let panel = manifest.panels[PANEL_INDEX].clone();
    let profile = overlay_profile(
        &panel.event_id,
        panel.montage,
        vec![pos_a(), pos_b_cross(), pos_c()],
    );
    let direct_c = measure_overlay_position(
        &profile,
        profile.positions.iter().find(|p| p.id == "pos-c").unwrap(),
    );
    let grant = overlay_grant(document, "sol", 7, profile);
    // The guest needs no camera compare on this journey.
    let mut spec = CodeModeSpec::new(grant, STRATEGY_SNIPPET);
    spec.command_timeout_ms = 300_000;

    let before = count_sessions(&config).expect("sessions before");
    let started = Instant::now();
    let outcome = run_code_mode(&config, &spec).expect("live composition");
    let elapsed_ms = started.elapsed().as_millis();
    assert_eq!(outcome.record.cleanup, CleanupState::Confirmed);
    assert!(cleanup_confirmed(&outcome));
    assert_eq!(
        outcome.guest_exit_code,
        Some(0),
        "stderr: {}",
        outcome.guest_stderr
    );
    // SAI-205: the guest strategy carries no hard-coded
    // position ids and no unsafe casts; it reads the
    // declared positions from `discover` at runtime.
    for literal in ["\"pos-a\"", "\"pos-b\"", "\"pos-c\""] {
        assert!(
            !STRATEGY_SNIPPET.contains(literal),
            "guest snippet hard-codes {literal}"
        );
    }
    assert!(
        !STRATEGY_SNIPPET.contains("as any"),
        "guest snippet casts unsafely"
    );
    let result = outcome.guest_result.clone().expect("guest result line");
    assert_eq!(result["first"], "miss", "{result}");
    assert_eq!(result["second"], "clear", "{result}");
    assert_eq!(result["declared"], "pos-a,pos-b,pos-c", "{result}");
    assert_eq!(result["pick"], "pos-c", "{result}");
    assert_eq!(result["covered"], 0, "{result}");
    assert_eq!(result["inspectStatus"], "clear", "{result}");
    assert_eq!(result["inspectCovered"], 0, "{result}");
    assert_eq!(result["accepted"], true, "{result}");
    assert_eq!(result["panel_ref"], panel.event_id, "{result}");
    assert_eq!(result["sample"], panel.montage, "{result}");
    assert!(
        result["ops"].as_str().unwrap().contains("overlay"),
        "discovery projects overlay: {result}"
    );
    let broker = &outcome.broker;
    assert_eq!(
        broker.variants_used, 3,
        "two first-batch + one reserve, one grant"
    );
    assert_eq!(broker.calls_by_fn.get("overlay").copied(), Some(2));
    assert_eq!(broker.overlay_positions_evaluated, 3);
    assert!(broker.overlay_reserve_dispatched);
    assert_eq!(broker.overlay_first_batch_status.as_deref(), Some("miss"));
    assert_eq!(broker.images_returned, 0);
    assert_eq!(broker.proposals.len(), 1);
    assert_eq!(broker.proposals[0].chosen.as_deref(), Some("pos-c"));
    assert_eq!(broker.overlay_refs.len(), 3);
    assert!(
        broker.overlay_refs.iter().any(|r| r == &direct_c.reference),
        "guest-minted reference equals the direct host fact"
    );
    assert!(
        !outcome.guest_stdout.contains("data:image"),
        "zero image bytes to guest"
    );
    assert!(
        !outcome.guest_stdout.contains("/var/mnt"),
        "no host paths to guest"
    );
    assert!(
        !outcome.guest_stdout.contains("covered_subject_px\":["),
        "no pixel arrays"
    );
    assert!(confirm_gone(&config, &outcome.record.session_id).unwrap());
    let after = count_sessions(&config).expect("sessions after");
    assert_eq!(before, after, "no sandbox session may survive");
    evidence(
        "ac2_live_strategy",
        json!({
            "verdict": "PASS",
            "session_id": outcome.record.session_id,
            "recipe_digest": outcome.record.recipe_digest,
            "image": NODE_IMAGE_BY_DIGEST,
            "parent_operation_id": broker.parent_operation_id,
            "generation": broker.generation,
            "variants_used": broker.variants_used,
            "calls_by_fn": broker.calls_by_fn,
            "overlay_positions_evaluated": broker.overlay_positions_evaluated,
            "images_returned": broker.images_returned,
            "guest_stdout_bytes": outcome.guest_stdout.len(),
            "startup_elapsed_ms": elapsed_ms,
            "guest_result": result,
            "cleanup": outcome.record.cleanup.name(),
            "sessions_before": before,
            "sessions_after": after,
            "model_tokens": "NOT_RUN",
        }),
    );
}
