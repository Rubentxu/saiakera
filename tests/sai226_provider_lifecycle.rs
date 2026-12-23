//! SAI-226: reuse of the existing provider lifecycle
//! (SAI-214/215/216, jobs binding SAI-159) for optional
//! media environments. The public consumer here drives a
//! fake Media provider through discover, read-only plan,
//! verify, activate and rollback over the shared engine,
//! and drives the existing FFmpeg provider through the
//! same engine against stub pairs. No ComfyUI, network or
//! download exists on any path: the fake adapter is
//! scripted in memory, exactly like the SAI-211/216 stub
//! fixtures.

use saiakera::jobs::{FAKE_BACKEND, MaintenanceGrant, PERMISSION_DENIED};
use saiakera::project::current_platform;
use saiakera::provider_lifecycle::{
    DesiredProfile, FfmpegProviderAdapter, LIFECYCLE_CAPABILITY_LOST, LIFECYCLE_INSTANCE_EXPIRED,
    LIFECYCLE_INSTANCE_NOT_FOUND, LIFECYCLE_INSTANCE_REVOKED, LIFECYCLE_INSUFFICIENT_SPACE,
    LIFECYCLE_PLAN_STALE, LIFECYCLE_VERIFY_FAILED, LifecycleError, ObservedInstance,
    ProviderAdapter, ProviderLifecycle,
};

const TODAY: &str = "2026-12-23";

fn hex64(pair: &str) -> String {
    pair.repeat(32)
}

fn instance(id: &str, version: &str, caps: &[&str], size: u64) -> ObservedInstance {
    ObservedInstance {
        provider_id: "fake-media".to_string(),
        instance_id: id.to_string(),
        version: version.to_string(),
        platform: current_platform(),
        capabilities: caps.iter().map(|c| c.to_string()).collect(),
        size_bytes: size,
        origin: "managed".to_string(),
        ownership: "user".to_string(),
        license: "MIT".to_string(),
        revoked: false,
        expires_on: None,
    }
}

/// Scripted fake Media provider: the adapter seam of
/// SAI-226 with canned observations, no process, no
/// network, no files.
struct FakeMediaAdapter {
    table: Vec<ObservedInstance>,
}

impl FakeMediaAdapter {
    fn v1() -> ObservedInstance {
        instance(
            &hex64("a1"),
            "fake-media 1.0",
            &["media.image.generate", "media.embedding"],
            2048,
        )
    }
    fn v2() -> ObservedInstance {
        instance(
            &hex64("b2"),
            "fake-media 2.0",
            &["media.image.generate", "media.upscale"],
            4096,
        )
    }
    fn revoked() -> ObservedInstance {
        let mut revoked = Self::v1();
        revoked.instance_id = hex64("c3");
        revoked.revoked = true;
        revoked
    }
    fn expired() -> ObservedInstance {
        let mut expired = Self::v1();
        expired.instance_id = hex64("d4");
        expired.expires_on = Some("2020-01-01".to_string());
        expired
    }
    fn mutating() -> ObservedInstance {
        let mut mutating = Self::v1();
        mutating.instance_id = hex64("e5");
        mutating
    }
}

impl ProviderAdapter for FakeMediaAdapter {
    fn provider_id(&self) -> &str {
        "fake-media"
    }

    fn discover(&self, _desired: &DesiredProfile) -> Vec<ObservedInstance> {
        self.table.clone()
    }

    fn verify_instance(
        &self,
        _desired: &DesiredProfile,
        instance: &ObservedInstance,
    ) -> Result<ObservedInstance, LifecycleError> {
        // The mutating fixture re-observes under a
        // different identity: the engine must refuse the
        // substitution instead of activating a stranger.
        if instance.instance_id == hex64("e5") {
            let mut other = instance.clone();
            other.instance_id = hex64("f6");
            return Ok(other);
        }
        self.table
            .iter()
            .find(|o| o.instance_id == instance.instance_id)
            .cloned()
            .ok_or_else(|| {
                LifecycleError::new(
                    LIFECYCLE_VERIFY_FAILED,
                    "fake-media no longer observes that instance",
                )
            })
    }
}

fn fake_lifecycle() -> ProviderLifecycle<FakeMediaAdapter> {
    ProviderLifecycle::new(FakeMediaAdapter {
        table: vec![
            FakeMediaAdapter::v1(),
            FakeMediaAdapter::v2(),
            FakeMediaAdapter::revoked(),
            FakeMediaAdapter::expired(),
            FakeMediaAdapter::mutating(),
        ],
    })
}

fn desired(required: &[&str]) -> DesiredProfile {
    DesiredProfile {
        provider_id: "fake-media".to_string(),
        target: "media.image".to_string(),
        required_capabilities: required.iter().map(|c| c.to_string()).collect(),
        platform: Some(current_platform()),
        space_budget_bytes: None,
    }
}

fn owner() -> MaintenanceGrant {
    MaintenanceGrant::owner("local-owner")
}

/// SAI-226 AC2/AC3: the fake Media provider through the
/// whole lifecycle, with the desired profile kept
/// separate from every observed instance and planning
/// provably read-only.
#[test]
fn sai226_fake_media_discover_plan_verify_activate_rollback() {
    let want = desired(&["media.image.generate"]);
    let v1 = FakeMediaAdapter::v1();
    let v2 = FakeMediaAdapter::v2();
    let mut lifecycle = fake_lifecycle();

    // Discover observes; it activates nothing.
    let found = lifecycle.discover(&want);
    assert_eq!(found.len(), 5);
    assert!(lifecycle.active_instance().is_none());
    assert_eq!(lifecycle.generation_count(), 5);

    // Plan is read-only: snapshot identical afterwards.
    let before = (
        lifecycle.active_instance().map(|i| i.instance_id.clone()),
        lifecycle.history().to_vec(),
        lifecycle.generation_count(),
    );
    let plan = lifecycle.plan(&want, &v1.instance_id).unwrap();
    assert!(plan.read_only && !plan.network);
    assert_eq!(plan.counters.writes, 0);
    assert_eq!(plan.counters.requests_made, 0);
    assert_eq!(plan.counters.new_world_samples, 0);
    assert_eq!(plan.counters.discovered, 5);
    assert_eq!(
        plan.actions.iter().map(|a| a.kind).collect::<Vec<_>>(),
        ["stage_candidate", "verify_candidate", "switch_active"]
    );
    assert_eq!(plan.space_estimate_bytes, 2048);
    assert!(plan.unknowns.is_empty(), "{plan:?}");
    assert_eq!(plan.lost_required_capabilities, Vec::<String>::new());
    let after = (
        lifecycle.active_instance().map(|i| i.instance_id.clone()),
        lifecycle.history().to_vec(),
        lifecycle.generation_count(),
    );
    assert_eq!(before, after);

    // Negative controls: no grant, then a stale digest.
    let denied = lifecycle
        .activate(
            &want,
            &v1.instance_id,
            &plan.plan_digest,
            &MaintenanceGrant::read_only("guest"),
        )
        .unwrap_err();
    assert_eq!(denied.code, PERMISSION_DENIED);
    assert!(lifecycle.active_instance().is_none());
    let stale = lifecycle
        .activate(&want, &v1.instance_id, &"0".repeat(64), &owner())
        .unwrap_err();
    assert_eq!(stale.code, LIFECYCLE_PLAN_STALE);
    assert!(lifecycle.active_instance().is_none());

    // Activate v1: desired stays desired, active is the
    // verified observation.
    let receipt = lifecycle
        .activate(&want, &v1.instance_id, &plan.plan_digest, &owner())
        .unwrap();
    assert_eq!(receipt.previous_instance_id, None);
    assert_eq!(receipt.active_instance_id, v1.instance_id);
    assert_eq!(receipt.counters.requests_made, 0);
    let active = lifecycle.active_instance().unwrap();
    assert_eq!(active.version, "fake-media 1.0");
    assert!(active.has_capability("media.embedding"));

    // Jobs binding (SAI-159 seam): the bound backend
    // names the active instance, through the one helper.
    let bound = lifecycle.jobs_backend_name(FAKE_BACKEND, &want).unwrap();
    assert!(bound.starts_with("fake-render-v1+provider-a1a1"), "{bound}");
    assert_eq!(saiakera::jobs::backend_base_name(&bound), FAKE_BACKEND);

    // Plan v2 over v1: capability loss is reported, the
    // engine still has not written anything.
    let plan2 = lifecycle.plan(&want, &v2.instance_id).unwrap();
    assert_eq!(plan2.lost_capabilities, ["media.embedding"]);
    assert_eq!(plan2.gained_capabilities, ["media.upscale"]);
    assert!(plan2.lost_required_capabilities.is_empty());
    assert_eq!(plan2.space_estimate_bytes, 4096);
    assert_eq!(
        plan2.actions.iter().map(|a| a.kind).collect::<Vec<_>>(),
        [
            "stage_candidate",
            "verify_candidate",
            "switch_active",
            "retain_previous"
        ]
    );
    assert_eq!(
        lifecycle.active_instance().unwrap().instance_id,
        v1.instance_id
    );

    // Verify returns a fresh observation and activates
    // nothing by itself.
    let verified = lifecycle.verify(&want, &v2.instance_id).unwrap();
    assert_eq!(verified.instance_id, v2.instance_id);
    assert_eq!(
        lifecycle.active_instance().unwrap().instance_id,
        v1.instance_id
    );

    // Activate v2: v1 is retained, generation count
    // never shrinks, new jobs bind the new pair.
    let receipt2 = lifecycle
        .activate(&want, &v2.instance_id, &plan2.plan_digest, &owner())
        .unwrap();
    assert_eq!(
        receipt2.previous_instance_id.as_deref(),
        Some(v1.instance_id.as_str())
    );
    assert_eq!(lifecycle.generation_count(), 5);
    assert!(lifecycle.instance(&v1.instance_id).is_some());
    let bound2 = lifecycle.jobs_backend_name(FAKE_BACKEND, &want).unwrap();
    assert!(
        bound2.starts_with("fake-render-v1+provider-b2b2"),
        "{bound2}"
    );
    assert_ne!(bound, bound2);

    // Rollback is offline and restores the retained v1.
    let rolled = lifecycle.rollback(None, &owner(), TODAY).unwrap();
    assert_eq!(rolled.to_instance_id, v1.instance_id);
    assert_eq!(
        rolled.from_instance_id.as_deref(),
        Some(v2.instance_id.as_str())
    );
    assert_eq!(rolled.requests_made, 0);
    assert_eq!(rolled.new_world_samples, 0);
    assert_eq!(
        lifecycle.active_instance().unwrap().instance_id,
        v1.instance_id
    );
    // The rolled-away generation stays retained.
    assert!(lifecycle.instance(&v2.instance_id).is_some());

    // Revoked and expired rollback targets are refused
    // with distinct codes; active stays put.
    let revoked_err = lifecycle
        .rollback(Some(&hex64("c3")), &owner(), TODAY)
        .unwrap_err();
    assert_eq!(revoked_err.code, LIFECYCLE_INSTANCE_REVOKED);
    let expired_err = lifecycle
        .rollback(Some(&hex64("d4")), &owner(), TODAY)
        .unwrap_err();
    assert_eq!(expired_err.code, LIFECYCLE_INSTANCE_EXPIRED);
    assert_eq!(
        lifecycle.active_instance().unwrap().instance_id,
        v1.instance_id
    );

    // Rollback also requires the maintenance grant.
    let denied = lifecycle
        .rollback(None, &MaintenanceGrant::read_only("guest"), TODAY)
        .unwrap_err();
    assert_eq!(denied.code, PERMISSION_DENIED);
}

/// SAI-226 AC3 negative side: a candidate losing a
/// required capability is planned honestly (loss +
/// unknown) and refused at activation; an over-budget
/// stage is refused too. Neither refusal moves active.
#[test]
fn sai226_plan_reports_required_loss_and_activation_refuses() {
    let strict = desired(&["media.image.generate", "media.embedding"]);
    let v1 = FakeMediaAdapter::v1();
    let v2 = FakeMediaAdapter::v2();
    let mut lifecycle = fake_lifecycle();
    lifecycle.discover(&strict);
    let plan1 = lifecycle.plan(&strict, &v1.instance_id).unwrap();
    lifecycle
        .activate(&strict, &v1.instance_id, &plan1.plan_digest, &owner())
        .unwrap();

    let plan2 = lifecycle.plan(&strict, &v2.instance_id).unwrap();
    assert_eq!(plan2.lost_required_capabilities, ["media.embedding"]);
    assert!(
        plan2.unknowns.iter().any(|u| u.contains("media.embedding")),
        "{plan2:?}"
    );
    assert_eq!(plan2.counters.writes, 0);
    let refused = lifecycle
        .activate(&strict, &v2.instance_id, &plan2.plan_digest, &owner())
        .unwrap_err();
    assert_eq!(refused.code, LIFECYCLE_CAPABILITY_LOST);
    assert_eq!(
        lifecycle.active_instance().unwrap().instance_id,
        v1.instance_id
    );

    // Space budget: same candidate, tiny budget, no
    // required loss under the looser profile.
    let budgeted = DesiredProfile {
        space_budget_bytes: Some(1024),
        ..desired(&["media.image.generate"])
    };
    let mut fresh = fake_lifecycle();
    fresh.discover(&budgeted);
    let plan_b = fresh.plan(&budgeted, &v2.instance_id).unwrap();
    assert_eq!(plan_b.space_estimate_bytes, 4096);
    let refused = fresh
        .activate(&budgeted, &v2.instance_id, &plan_b.plan_digest, &owner())
        .unwrap_err();
    assert_eq!(refused.code, LIFECYCLE_INSUFFICIENT_SPACE);
    assert!(fresh.active_instance().is_none());
}

/// SAI-226 AC2 verify seam: revoked, substituted and
/// unknown identities each fail with their own code.
#[test]
fn sai226_verify_refuses_revoked_substituted_and_unknown() {
    let want = desired(&["media.image.generate"]);
    let mut lifecycle = fake_lifecycle();
    lifecycle.discover(&want);

    let revoked = lifecycle.verify(&want, &hex64("c3")).unwrap_err();
    assert_eq!(revoked.code, LIFECYCLE_INSTANCE_REVOKED);

    let substituted = lifecycle.verify(&want, &hex64("e5")).unwrap_err();
    assert_eq!(substituted.code, LIFECYCLE_VERIFY_FAILED);

    let unknown = lifecycle.verify(&want, &hex64("99")).unwrap_err();
    assert_eq!(unknown.code, LIFECYCLE_INSTANCE_NOT_FOUND);

    // A desired profile for another provider is never
    // silently retargeted by planning.
    let alien = DesiredProfile {
        provider_id: "someone-else".to_string(),
        ..want.clone()
    };
    let err = lifecycle.plan(&alien, &hex64("a1")).unwrap_err();
    assert_eq!(err.code, "provider_invalid_argument");
}

/// SAI-226 AC2 (FFmpeg side): the existing provider,
/// unchanged, behind the same engine. Discovery still
/// goes through the SAI-214 scan (stub pair on an
/// explicit PATH, style SAI-211/214 fixtures), the pair
/// digest is the observed identity, and verification
/// refuses a foreign identity instead of substituting.
#[cfg(unix)]
#[test]
fn sai226_ffmpeg_adapter_discovers_and_verifies_stub_pair() {
    use std::os::unix::fs::PermissionsExt;

    let root = std::env::temp_dir().join(format!(
        "sai226-ffmpeg-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default()
    ));
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let ffmpeg = bin.join("ffmpeg");
    std::fs::write(
        &ffmpeg,
        "#!/bin/sh\n\
         for a in \"$@\"; do case \"$a\" in \\\n\
         -version) echo \"ffmpeg version 9.9.9-sai226 Copyright test\"; exit 0;; \\\n\
         -encoders) printf \"Encoders:\\n V....D libx264 stub listing\\n\"; exit 0;; \\\n\
         esac; done\n\
         cat >/dev/null; exit 0\n",
    )
    .unwrap();
    std::fs::set_permissions(&ffmpeg, std::fs::Permissions::from_mode(0o755)).unwrap();
    let ffprobe = bin.join("ffprobe");
    std::fs::write(
        &ffprobe,
        "#!/bin/sh\n\
         for a in \"$@\"; do case \"$a\" in \\\n\
         -version) echo \"ffprobe version 9.9.9-sai226 Copyright test\"; exit 0;; \\\n\
         esac; done\n\
         exit 0\n",
    )
    .unwrap();
    std::fs::set_permissions(&ffprobe, std::fs::Permissions::from_mode(0o755)).unwrap();
    // Let the written inodes settle before first exec.
    std::thread::sleep(std::time::Duration::from_millis(25));

    let path_var = std::env::join_paths([&bin]).unwrap();
    let want = DesiredProfile::ffmpeg_guide();
    let mut lifecycle = ProviderLifecycle::new(FfmpegProviderAdapter::on_path(path_var.clone()));

    let found = lifecycle.discover(&want);
    assert_eq!(found.len(), 1, "{found:?}");
    let observed = &found[0];
    assert_eq!(observed.provider_id, "ffmpeg");
    assert_eq!(observed.instance_id.len(), 64);
    assert!(observed.has_capability("ffmpeg.libx264"));
    assert!(observed.has_capability("verifier.ffprobe"));
    assert!(observed.size_bytes > 0);
    assert!(lifecycle.active_instance().is_none());

    // The pair digest observed here is the same identity
    // the SAI-214 scan reports for this PATH.
    let candidates = saiakera::project::enumerate_provider_candidates_on(&path_var);
    assert_eq!(candidates.len(), 1);
    assert_eq!(
        candidates[0].pair_digest.as_deref(),
        Some(observed.instance_id.as_str())
    );

    // Plan + activate through the shared engine; the
    // engine verify re-scans and confirms the same pair.
    let plan = lifecycle.plan(&want, &observed.instance_id).unwrap();
    assert!(plan.read_only && plan.counters.writes == 0 && plan.counters.requests_made == 0);
    assert!(plan.lost_required_capabilities.is_empty());
    let receipt = lifecycle
        .activate(&want, &observed.instance_id, &plan.plan_digest, &owner())
        .unwrap();
    assert_eq!(receipt.active_instance_id, observed.instance_id);
    let bound = lifecycle.jobs_backend_name(FAKE_BACKEND, &want).unwrap();
    assert!(bound.contains("+provider-"), "{bound}");

    // A foreign identity is refused, never substituted.
    let mut foreign = observed.clone();
    foreign.instance_id = "0".repeat(64);
    let err = lifecycle
        .adapter()
        .verify_instance(&want, &foreign)
        .unwrap_err();
    assert_eq!(err.code, LIFECYCLE_VERIFY_FAILED);

    let _ = std::fs::remove_dir_all(&root);
}
