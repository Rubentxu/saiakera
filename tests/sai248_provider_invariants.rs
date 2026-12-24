//! SAI-248: one shared provider-lifecycle invariant
//! exercised for both providers through the single
//! capability-diff seam.
//!
//! The gate each provider's update applies is the same
//! classification: activating a candidate that loses a
//! capability its desired profile requires refuses
//! (`lost_required_capabilities` non-empty), while a
//! purely optional loss only reports. The stable error
//! codes stay per-surface by design (SAI-216
//! `managed_capability_lost`, SAI-226
//! `provider_capability_lost`, SAI-234
//! `comfy_update_capability_lost`); the refusal
//! classification is the shared invariant, and the
//! end-to-end refusals with the active selection
//! preserved are exercised by `sai216` (guide), the
//! SAI-226 lifecycle tests and `sai234` (ComfyUI).
//!
//! The FFmpeg managed gate's required set is the union
//! of `Required` capability edges (SAI-212 registry),
//! derived here exactly as `guide` derives it — wider
//! than the single-profile `ffmpeg_guide()` desired
//! profile, which is why the same `libx264rgb` loss
//! classifies as optional there and required at the
//! managed gate (asserted below as the documented
//! divergence the consolidation had to preserve).

use saiakera::discovery::{
    CAPABILITY_AAC, CAPABILITY_EDGES, CAPABILITY_FFPROBE, CAPABILITY_LIBX264,
    CAPABILITY_LIBX264RGB, CapabilityEdgeKind,
};
use saiakera::provider_lifecycle::{DesiredProfile, ObservedInstance, capability_diff};

fn observed(provider_id: &str, instance_id: &str, capabilities: &[&str]) -> ObservedInstance {
    ObservedInstance {
        provider_id: provider_id.to_string(),
        instance_id: instance_id.to_string(),
        version: "test".to_string(),
        platform: "test-platform".to_string(),
        capabilities: capabilities.iter().map(|c| c.to_string()).collect(),
        size_bytes: 1024,
        origin: "managed".to_string(),
        ownership: "user".to_string(),
        license: "test".to_string(),
        revoked: false,
        expires_on: None,
    }
}

/// The FFmpeg managed gate's required set (SAI-216):
/// every capability any `Required` edge needs.
fn ffmpeg_managed_desired() -> DesiredProfile {
    let mut required: Vec<String> = Vec::new();
    for edge in CAPABILITY_EDGES {
        if edge.kind == CapabilityEdgeKind::Required
            && !required.iter().any(|seen| seen == edge.capability)
        {
            required.push(edge.capability.to_string());
        }
    }
    assert!(
        required.iter().any(|c| c == CAPABILITY_LIBX264RGB),
        "the managed union must include the rgb-master requirement: {required:?}"
    );
    DesiredProfile {
        provider_id: "ffmpeg".to_string(),
        target: "guide.mp4".to_string(),
        required_capabilities: required,
        platform: None,
        space_budget_bytes: None,
    }
}

struct DiffCase {
    label: &'static str,
    desired: DesiredProfile,
    current: Option<ObservedInstance>,
    candidate: ObservedInstance,
    expected_lost_required: Vec<String>,
    expected_lost_optional: Vec<String>,
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|v| v.to_string()).collect()
}

#[test]
fn sai248_shared_diff_refusal_classification_matches_for_both_providers() {
    let ffmpeg_full = observed(
        "ffmpeg",
        "ffmpeg-current",
        &[
            CAPABILITY_LIBX264,
            CAPABILITY_LIBX264RGB,
            CAPABILITY_AAC,
            CAPABILITY_FFPROBE,
        ],
    );
    let ffmpeg_no_rgb = observed(
        "ffmpeg",
        "ffmpeg-candidate",
        &[CAPABILITY_LIBX264, CAPABILITY_AAC, CAPABILITY_FFPROBE],
    );
    let comfy_full = observed(
        "comfy-ui",
        "comfy-current",
        &[
            "comfy.catalog_verified",
            "comfy.checkpoint_present",
            "comfy.python_observed",
        ],
    );
    let comfy_no_catalog = observed(
        "comfy-ui",
        "comfy-candidate",
        &["comfy.checkpoint_present", "comfy.python_observed"],
    );
    let comfy_no_checkpoint = observed(
        "comfy-ui",
        "comfy-candidate-optional",
        &["comfy.catalog_verified", "comfy.python_observed"],
    );

    let cases = [
        // FFmpeg managed gate: losing libx264rgb breaks
        // the promised rgb-master profile -> refuse.
        DiffCase {
            label: "ffmpeg-managed required loss refuses",
            desired: ffmpeg_managed_desired(),
            current: Some(ffmpeg_full.clone()),
            candidate: ffmpeg_no_rgb.clone(),
            expected_lost_required: strings(&[CAPABILITY_LIBX264RGB]),
            expected_lost_optional: Vec::new(),
        },
        // ComfyUI managed gate: losing the verified
        // catalog breaks the runtime profile -> refuse.
        DiffCase {
            label: "comfy-runtime required loss refuses",
            desired: DesiredProfile::comfy_runtime(),
            current: Some(comfy_full.clone()),
            candidate: comfy_no_catalog,
            expected_lost_required: strings(&["comfy.catalog_verified"]),
            expected_lost_optional: Vec::new(),
        },
        // Optional loss only reports, never refuses.
        DiffCase {
            label: "comfy-runtime optional loss reports",
            desired: DesiredProfile::comfy_runtime(),
            current: Some(comfy_full),
            candidate: comfy_no_checkpoint,
            expected_lost_required: Vec::new(),
            expected_lost_optional: strings(&["comfy.checkpoint_present"]),
        },
        // The documented divergence: the same libx264rgb
        // loss against the single-profile ffmpeg guide
        // desired profile is optional. The managed gate
        // must therefore feed the edge union above, not
        // `ffmpeg_guide()`, or its refusal would weaken.
        DiffCase {
            label: "ffmpeg single-profile divergence preserved",
            desired: DesiredProfile::ffmpeg_guide(),
            current: Some(ffmpeg_full),
            candidate: ffmpeg_no_rgb.clone(),
            expected_lost_required: Vec::new(),
            expected_lost_optional: strings(&[CAPABILITY_LIBX264RGB]),
        },
        // First activation loses nothing for either
        // provider: everything present is gained.
        DiffCase {
            label: "ffmpeg first activation loses nothing",
            desired: ffmpeg_managed_desired(),
            current: None,
            candidate: ffmpeg_no_rgb,
            expected_lost_required: Vec::new(),
            expected_lost_optional: Vec::new(),
        },
        DiffCase {
            label: "comfy first activation loses nothing",
            desired: DesiredProfile::comfy_runtime(),
            current: None,
            candidate: observed("comfy-ui", "comfy-first", &["comfy.catalog_verified"]),
            expected_lost_required: Vec::new(),
            expected_lost_optional: Vec::new(),
        },
    ];

    for case in &cases {
        let diff = capability_diff(case.current.as_ref(), &case.candidate, &case.desired);
        assert_eq!(
            diff.lost_required_capabilities, case.expected_lost_required,
            "{}: lost_required",
            case.label
        );
        assert_eq!(
            diff.lost_optional_capabilities, case.expected_lost_optional,
            "{}: lost_optional",
            case.label
        );
        // The shared refusal predicate every gate applies:
        // refuse activation exactly when lost_required is
        // non-empty; on first activation nothing is lost.
        let must_refuse = !case.expected_lost_required.is_empty();
        assert_eq!(
            !diff.lost_required_capabilities.is_empty(),
            must_refuse,
            "{}: refusal classification",
            case.label
        );
        if case.current.is_none() {
            assert!(
                diff.lost_capabilities.is_empty(),
                "{}: first activation cannot lose a capability",
                case.label
            );
            assert_eq!(
                diff.gained_capabilities.len(),
                case.candidate.capabilities.len(),
                "{}: first activation gains every observed capability",
                case.label
            );
        }
    }
}
