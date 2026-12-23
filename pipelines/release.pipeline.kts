// Saiakera release pipeline (SAI-055; cinematic surface SAI-068;
// portable recertification SAI-084) — PipelineK is the local release
// authority. There is deliberately NO GitHub Actions workflow in
// this repository; this file is the only release automation.
//
// Flow: preflight (committed revision) -> impact -> gate-regressions
// (SAI-195, fast shell suites before heavy compilation) ->
// proportional gates (g2) ->
// package once -> bytes manifest -> verify candidate from its extracted
// bytes -> CERTIFIED -> (gated) publish. No second pipeline was created
// for the cinematic requalification: the verify-candidate stage runs
// the extended scripts/verify-clean-consumer.sh, whose guarantees now
// include capabilities_cinematic, cinematic_academy_export,
// cinematic_smoke, cinematic_catalog_folder and director_view_lab
// alongside the SAI-054 set, with the MCP handshake rooted at the
// packaged academy and calling the five cinematic MCP tools. The
// certification pipeline (SAI-066) is unchanged: its academy gate
// remains the build-machine certification, this stage is the
// clean-consumer distribution check over the exact same candidate.
//
// Two guarantees are kept distinct on purpose:
//   CERTIFIED  = stages up to verify-candidate passed for the exact
//                candidate bytes in dist/release (per-guarantee lines
//                come from scripts/verify-clean-consumer.sh).
//   PUBLISHED  = the publish stage additionally ran and
//                scripts/publish-release.sh reconciled the remote
//                GitHub Release assets against the manifest digests.
// archiveArtifacts only copies bytes into the PipelineK artefact store
// under the control root (outside the repo); it never publishes.
//
// Publish gate (both must hold, otherwise the stage is skipped):
//   1. SAIAKERA_PUBLISH is set in the operator's environment
//      (values: "dry-run" or "1"; see docs/RELEASE-PIPELINE.md), AND
//   2. a human answers the input step interactively.
// Credentials reach the publish script only through the
// withCredentials binding below (env GH_TOKEN inside that scope);
// no secret is ever written in this file, in argv, or in logs.
//
// Why the env forwarding below: in PipelineK 0.103.0 the
// whenEnvPresent/whenEnvIs directives evaluate against the pipeline
// `environment {}` map, not the process environment (discovered by
// experiment: `sh` steps inherit the process env, the gate does not).
// The Kotlin body runs at plan-build time, so reading
// env("SAIAKERA_PUBLISH") here and forwarding it into environment {}
// is what connects the operator's shell variable to the gate.
// Changing the variable therefore requires a new run (--rerun or a
// fresh state root); a resume adopts the original plan instead of
// silently flipping the gate.
//
// SAI-084 bridges (same plan-time mechanism, applied to the package
// and verify stages): SAIAKERA_TARGET, when set, is passed as
// --target to scripts/package-release.sh (the portable candidate
// is the static musl build, x86_64-unknown-linux-musl); unset keeps
// the host-target default. SAIAKERA_ROLLBACK_ARCHIVE, when set to
// an older candidate archive path, is passed as --rollback to the
// clean-consumer verifier so rollback_restores_bytes is exercised
// inside the certified run instead of declared NOT_RUN. Neither
// variable gates publication; SAIAKERA_PUBLISH remains the only
// publish bridge, unchanged.
//
// SAI-095 bridges (same mechanism): SAIAKERA_PROFILE selects what
// the package stage builds — baseline (default, the locked CPU
// archive into dist/release), physics (the optional
// --features mcp,rapier-backend archive into
// dist/release-physics), or both, one directory per profile
// because the bytes-manifest script asserts exactly one archive
// per directory. The verify stage then verifies EACH archive in
// its own
// clean-consumer simulation (fresh dist/consumer-sim per
// archive), pairing the baseline archive with
// SAIAKERA_ROLLBACK_ARCHIVE and the physics archive with
// SAIAKERA_PHYSICS_ROLLBACK_ARCHIVE when set; an unpaired archive
// declares rollback_restores_bytes NOT_RUN for that archive
// only. SAIAKERA_PROFILE/SAIAKERA_PHYSICS_ROLLBACK_ARCHIVE never
// gate publication either.
//
// SAI-099 lane bridges (same mechanism): SAIAKERA_LANE_PARRY /
// SAIAKERA_LANE_RAPIER / SAIAKERA_LANE_GPU_MEDIA opt into the matching
// feature-lane stage between `gates` and `package`
// (scripts/gates.sh lane <parry|rapier|media|gpu-capability|
// gpu-render-parity|gpu-media>). Unset keeps the
// stage skipped (declared NOT_RUN by omission, never PASS). Selecting
// the physics profile (SAIAKERA_PROFILE=physics|both) also requests
// the rapier lane, so a physics candidate is preceded by its feature
// tests in the same run; a requested lane whose capability is missing
// (feature deps unavailable, no GPU device) fails its stage via the
// lane's exit 3 before anything is packaged. No lane variable gates
// publication; SAIAKERA_PUBLISH remains the only publish bridge.
//
// SAI-105 bridges (same mechanism): SAIAKERA_LANE_MEDIA /
// SAIAKERA_LANE_GPU_CAPABILITY / SAIAKERA_LANE_GPU_RENDER_PARITY
// opt into the matching separate-guarantee lane stages (media
// encode+artifacts, Vulkan capability probe, real Bevy parity).
// lane-gpu-media remains the compatibility alias (media +
// gpu-capability only, with per-guarantee verdict lines); render
// parity is requested only via SAIAKERA_LANE_GPU_RENDER_PARITY=1
// and is never implied by the alias. No lane variable gates
// publication.
//
// SAI-106 impact bridges (same mechanism; class map corrected in
// SAI-111; union/direct routing in SAI-118): SAIAKERA_IMPACT_BASE (a
// git revision, e.g. origin/main) selects the change set the
// `impact` stage classifies via scripts/gates.sh impact-check;
// SAIAKERA_IMPACT_CLASS optionally declares the expected class
// (camera-only|physics-engine|motion-contract|render-resolution|
// certification|docs-only|packaging|academy-manual|mcp-contract|
// sdk-contract|native-schema-contract|recipe-contract|
// mixed|unknown) at plan time. Declared physics-engine also
// requests the parry, rapier and combined-backend lanes,
// motion-contract also parry+rapier+combined-backend+
// gpu-render-parity, render-resolution also
// media+gpu-render-parity, camera-only also requests lane media,
// mcp-contract also requests lane mcp, academy-manual also lane direct,
// sdk-contract also lane sdk, native-schema-contract also
// lane mcp+lane sdk (SAI-175; its g2 guarantee is the
// unconditional gates stage), recipe-contract no stage (its
// direct contracts run inside that same g2 stage),
// mcp-contract also lane sdk since SAI-175,
// and declared certification/unknown/mixed request every lane stage
// (conservative full coverage); docs-only/packaging request none.
// Inert docs/packaging companions never escalate a declared known
// class; the script composes the exact union for mixed change sets.
// The impact stage recomputes
// the class from git and FAILS the pipeline on a mismatch, so a
// plan-time declaration can never silently under-select. The
// `gates` stage (g2) below is untouched and unconditional in
// every class: impact routing selects task lanes, never the
// release authority. Neither impact variable gates publication.
//
// SAI-141: one executed plan per change, shared with Bash. Declared
// mixed/certification/unknown still plan every lane stage (the plan-
// time superset), but each impact-derived lane stage now consults
// scripts/gates.sh plan-has at execution time and runs only when its
// lane is in the Bash executed plan for the computed change set
// (PLAN-SKIP otherwise); explicit SAIAKERA_LANE_*=1 and the physics-
// profile rapier request still force their lane. The lane-direct
// stage is collapsed into the unconditional gates (g2) stage above
// for impact-derived requests — same features/profile/target,
// superset execution — and runs only when explicitly requested. The
// gate-regressions stage runs the three fast shell suites together
// (scripts/gates.sh regressions) right after impact, before gates
// (SAI-195): failure-loud, and a routing failure stops the pipeline
// before G2 starts.
// Every mandatory release step is kept: preflight, impact, gates
// (g2), packaging, manifest, verify-candidate and certified are
// untouched, and plan-has keeps the required device lanes
// (gpu-capability/gpu-render-parity) in unknown/certification plans.
// SAI-175: the lane-sdk stage joins on the same bridge pattern
// (SAIAKERA_LANE_SDK=1, plan-gated for impact-derived requests,
// never collapsed into g2), and a plan-has exit >= 2 FAILs any
// plan-gated lane stage loud instead of reading as PLAN-SKIP.
pipeline {
    val publishMode = env("SAIAKERA_PUBLISH") ?: ""
    val targetTriple = env("SAIAKERA_TARGET") ?: ""
    val rollbackArchive = env("SAIAKERA_ROLLBACK_ARCHIVE") ?: ""
    val profileSelection = env("SAIAKERA_PROFILE") ?: "baseline"
    val physicsRollbackArchive = env("SAIAKERA_PHYSICS_ROLLBACK_ARCHIVE") ?: ""
    val laneParry = env("SAIAKERA_LANE_PARRY") ?: ""
    val laneGpuMedia = env("SAIAKERA_LANE_GPU_MEDIA") ?: ""
    val laneMedia = env("SAIAKERA_LANE_MEDIA") ?: ""
    val laneGpuCapability = env("SAIAKERA_LANE_GPU_CAPABILITY") ?: ""
    val laneGpuParity = env("SAIAKERA_LANE_GPU_RENDER_PARITY") ?: ""
    // SAI-118 bridges: combined-backend (both physics features) and
    // mcp (stdio contract), same SAIAKERA_LANE_*=1 pattern.
    val laneCombined = env("SAIAKERA_LANE_COMBINED_BACKEND") ?: ""
    val laneMcp = env("SAIAKERA_LANE_MCP") ?: ""
    val laneDirect = env("SAIAKERA_LANE_DIRECT") ?: ""
    // SAI-147/175 bridge: typed SDK consumer contracts, same
    // SAIAKERA_LANE_*=1 pattern.
    val laneSdk = env("SAIAKERA_LANE_SDK") ?: ""
    val laneRapierRequested = (env("SAIAKERA_LANE_RAPIER") == "1") ||
        profileSelection == "physics" || profileSelection == "both"
    // SAI-106 declared impact class (plan-time pre-selection only;
    // the impact stage below cross-checks it against git).
    val impactClass = env("SAIAKERA_IMPACT_CLASS") ?: ""
    val impactBase = env("SAIAKERA_IMPACT_BASE") ?: ""
    val impactPhysics = impactClass == "physics-engine"
    val impactCamera = impactClass == "camera-only"
    val impactUnknown = impactClass == "unknown"
    // SAI-111 corrected classes: motion-contract pose/track contracts
    // also request the spike parity lane; render-resolution also
    // requests media + parity; certification requests every lane.
    val impactMotionContract = impactClass == "motion-contract"
    val impactRender = impactClass == "render-resolution"
    val impactCertification = impactClass == "certification"
    // SAI-118: mixed (union of known classes) requests every lane
    // stage at plan time (conservative superset of the computed
    // union); mcp-contract requests lane mcp; academy-manual
    // requests lane direct.
    val impactMixed = impactClass == "mixed"
    val impactMcp = impactClass == "mcp-contract"
    val impactManual = impactClass == "academy-manual"
    // SAI-175 classes: sdk-contract requests lane sdk;
    // native-schema-contract requests lane mcp + lane sdk (its g2
    // guarantee is the unconditional gates stage);
    // recipe-contract requests no stage (lane direct contracts run
    // inside that same g2 stage, the direct>g2 collapse).
    val impactSdk = impactClass == "sdk-contract"
    val impactNativeSchema = impactClass == "native-schema-contract"
    val impactRecipe = impactClass == "recipe-contract"
    // Normalized plan-time decisions ("1" or ""): the lane stage shells
    // OR this literal with the process env, because the rapier lane can
    // be auto-requested by the physics profile without the operator
    // setting SAIAKERA_LANE_RAPIER in the process env (sh inherits the
    // process env; whenEnvPresent reads the map below).
    val laneParryMode = if (laneParry == "1" || impactPhysics || impactMotionContract || impactUnknown || impactCertification || impactMixed) "1" else ""
    val laneRapierMode = if (laneRapierRequested || impactPhysics || impactMotionContract || impactUnknown || impactCertification || impactMixed) "1" else ""
    val laneGpuMediaMode = if (laneGpuMedia == "1") "1" else ""
    val laneMediaMode = if (laneMedia == "1" || impactCamera || impactRender || impactUnknown || impactCertification || impactMixed) "1" else ""
    val laneGpuCapabilityMode = if (laneGpuCapability == "1" || impactUnknown || impactCertification || impactMixed) "1" else ""
    val laneGpuParityMode = if (laneGpuParity == "1" || impactMotionContract || impactRender || impactUnknown || impactCertification || impactMixed) "1" else ""
    val laneCombinedMode = if (laneCombined == "1" || impactPhysics || impactMotionContract || impactUnknown || impactCertification || impactMixed) "1" else ""
    val laneMcpMode = if (laneMcp == "1" || impactMcp || impactNativeSchema || impactUnknown || impactCertification || impactMixed) "1" else ""
    // SAI-175: lane sdk is requested by its own class, by
    // native-schema-contract and mcp-contract (published-contract
    // surface), and by the full-set classes; plan-has gates it to
    // the Bash executed plan at stage execution.
    val laneSdkMode = if (laneSdk == "1" || impactSdk || impactNativeSchema || impactMcp || impactUnknown || impactCertification || impactMixed) "1" else ""
    // SAI-118 direct lane: requested by the classes whose direct
    // contracts it runs (render-resolution, camera-only,
    // academy-manual) and by mixed; certification/unknown already
    // run those tests inside g2, so they do not request this stage.
    val laneDirectMode = if (laneDirect == "1" || impactCamera || impactRender || impactManual || impactRecipe || impactMixed) "1" else ""
    // SAI-141 explicit-request literals: an operator SAIAKERA_LANE_*=1
    // at plan time forces its lane regardless of the executed plan;
    // for rapier the physics-profile selection forces it too
    // (laneRapierRequested, unchanged SAI-099 contract). Impact-derived
    // mode requests are instead plan-gated at stage execution via
    // scripts/gates.sh plan-has, so the executed lane set equals the
    // Bash executed plan for the computed change set (declared mixed
    // still plans the conservative superset above).
    val laneParryExplicit = if (laneParry == "1") "1" else ""
    val laneRapierForced = if (laneRapierRequested) "1" else ""
    val laneCombinedExplicit = if (laneCombined == "1") "1" else ""
    val laneMcpExplicit = if (laneMcp == "1") "1" else ""
    val laneSdkExplicit = if (laneSdk == "1") "1" else ""
    val laneDirectExplicit = if (laneDirect == "1") "1" else ""
    val laneMediaExplicit = if (laneMedia == "1") "1" else ""
    val laneGpuCapabilityExplicit = if (laneGpuCapability == "1") "1" else ""
    val laneGpuParityExplicit = if (laneGpuParity == "1") "1" else ""
    environment {
        env("SAIAKERA_PUBLISH", publishMode)
        env("SAIAKERA_TARGET", targetTriple)
        env("SAIAKERA_ROLLBACK_ARCHIVE", rollbackArchive)
        env("SAIAKERA_PROFILE", profileSelection)
        env("SAIAKERA_PHYSICS_ROLLBACK_ARCHIVE", physicsRollbackArchive)
        env("SAIAKERA_LANE_PARRY", laneParryMode)
        env("SAIAKERA_LANE_RAPIER", laneRapierMode)
        env("SAIAKERA_LANE_GPU_MEDIA", laneGpuMediaMode)
        env("SAIAKERA_LANE_MEDIA", laneMediaMode)
        env("SAIAKERA_LANE_GPU_CAPABILITY", laneGpuCapabilityMode)
        env("SAIAKERA_LANE_GPU_RENDER_PARITY", laneGpuParityMode)
        env("SAIAKERA_LANE_COMBINED_BACKEND", laneCombinedMode)
        env("SAIAKERA_LANE_MCP", laneMcpMode)
        env("SAIAKERA_LANE_SDK", laneSdkMode)
        env("SAIAKERA_LANE_DIRECT", laneDirectMode)
        env("SAIAKERA_IMPACT_CLASS", impactClass)
        env("SAIAKERA_IMPACT_BASE", impactBase)
    }
    stages {
        stage("preflight") {
            steps {
                sh("git rev-parse HEAD && git status --short && pipelinek version && command -v pipelinek")
                sh("git diff --quiet HEAD && echo TRACKED-TREE-CLEAN || { echo TRACKED-TREE-DIRTY: a release candidate must build from a committed revision; >&2; exit 1; }")
            }
        }
        stage("impact") {
            steps {
                // SAI-106: classify vs SAIAKERA_IMPACT_BASE (default
                // origin/main) and cross-check the plan-time declared
                // class; a mismatch fails here, before any lane or
                // packaging stage can under-select. Undeclared class
                // is diagnostic only. Never removes the g2 stage.
                val baseArg = if (impactBase.isNotBlank()) "--base $impactBase " else ""
                sh("./scripts/gates.sh impact-check \"$impactClass\" $baseArg")
            }
        }
        // SAI-195: fast shell suites before the heavy G2 build, so a
        // broken gate selection (e.g. a stale MCP stdio name in
        // lane_mcp) fails here instead of after the full build.
        // Runs exactly once, failure-loud.
        stage("gate-regressions") {
            steps {
                timeout(time = 5, unit = "MINUTES") {
                    sh("./scripts/gates.sh regressions")
                }
            }
        }
        stage("gates") {
            steps {
                timeout(time = 45, unit = "MINUTES") {
                    sh("./scripts/gates.sh g2")
                }
            }
        }
        stage("lane-parry") {
            whenEnvPresent("SAIAKERA_LANE_PARRY")
            steps {
                timeout(time = 20, unit = "MINUTES") {
                    sh("if [ \"\$SAIAKERA_LANE_PARRY\" = \"1\" ] || [ \"$laneParryExplicit\" = \"1\" ]; then ./scripts/gates.sh lane parry; elif [ \"$laneParryMode\" = \"1\" ]; then rc=0; ./scripts/gates.sh plan-has parry >/dev/null 2>&1 || rc=\$?; if [ \"\$rc\" -eq 0 ]; then ./scripts/gates.sh lane parry; elif [ \"\$rc\" -eq 1 ]; then echo \"PLAN-SKIP lane-parry: planned by the impact superset but not in the executed plan for the computed change set (SAI-141)\"; else echo \"FALLO plan-has parry exit \$rc: selector failure cannot skip a requested lane (SAI-175)\"; exit 1; fi; else echo \"NOT_RUN lane-parry: SAIAKERA_LANE_PARRY is not 1 (optional SAI-099 lane not requested)\"; fi")
                }
            }
        }
        stage("lane-rapier") {
            whenEnvPresent("SAIAKERA_LANE_RAPIER")
            steps {
                timeout(time = 30, unit = "MINUTES") {
                    sh("if [ \"\$SAIAKERA_LANE_RAPIER\" = \"1\" ] || [ \"$laneRapierForced\" = \"1\" ]; then ./scripts/gates.sh lane rapier; elif [ \"$laneRapierMode\" = \"1\" ]; then rc=0; ./scripts/gates.sh plan-has rapier >/dev/null 2>&1 || rc=\$?; if [ \"\$rc\" -eq 0 ]; then ./scripts/gates.sh lane rapier; elif [ \"\$rc\" -eq 1 ]; then echo \"PLAN-SKIP lane-rapier: planned by the impact superset but not in the executed plan for the computed change set (SAI-141)\"; else echo \"FALLO plan-has rapier exit \$rc: selector failure cannot skip a requested lane (SAI-175)\"; exit 1; fi; else echo \"NOT_RUN lane-rapier: SAIAKERA_LANE_RAPIER is not 1 and physics profile not selected (optional SAI-099 lane not requested)\"; fi")
                }
            }
        }
        stage("lane-combined-backend") {
            whenEnvPresent("SAIAKERA_LANE_COMBINED_BACKEND")
            steps {
                timeout(time = 30, unit = "MINUTES") {
                    sh("if [ \"\$SAIAKERA_LANE_COMBINED_BACKEND\" = \"1\" ] || [ \"$laneCombinedExplicit\" = \"1\" ]; then ./scripts/gates.sh lane combined-backend; elif [ \"$laneCombinedMode\" = \"1\" ]; then rc=0; ./scripts/gates.sh plan-has combined-backend >/dev/null 2>&1 || rc=\$?; if [ \"\$rc\" -eq 0 ]; then ./scripts/gates.sh lane combined-backend; elif [ \"\$rc\" -eq 1 ]; then echo \"PLAN-SKIP lane-combined-backend: planned by the impact superset but not in the executed plan for the computed change set (SAI-141)\"; else echo \"FALLO plan-has combined-backend exit \$rc: selector failure cannot skip a requested lane (SAI-175)\"; exit 1; fi; else echo \"NOT_RUN lane-combined-backend: SAIAKERA_LANE_COMBINED_BACKEND is not 1 (optional SAI-118 lane not requested)\"; fi")
                }
            }
        }
        stage("lane-mcp") {
            whenEnvPresent("SAIAKERA_LANE_MCP")
            steps {
                timeout(time = 20, unit = "MINUTES") {
                    sh("if [ \"\$SAIAKERA_LANE_MCP\" = \"1\" ] || [ \"$laneMcpExplicit\" = \"1\" ]; then ./scripts/gates.sh lane mcp; elif [ \"$laneMcpMode\" = \"1\" ]; then rc=0; ./scripts/gates.sh plan-has mcp >/dev/null 2>&1 || rc=\$?; if [ \"\$rc\" -eq 0 ]; then ./scripts/gates.sh lane mcp; elif [ \"\$rc\" -eq 1 ]; then echo \"PLAN-SKIP lane-mcp: planned by the impact superset but not in the executed plan for the computed change set (SAI-141)\"; else echo \"FALLO plan-has mcp exit \$rc: selector failure cannot skip a requested lane (SAI-175)\"; exit 1; fi; else echo \"NOT_RUN lane-mcp: SAIAKERA_LANE_MCP is not 1 (optional SAI-118 lane not requested)\"; fi")
                }
            }
        }
        stage("lane-sdk") {
            whenEnvPresent("SAIAKERA_LANE_SDK")
            steps {
                timeout(time = 20, unit = "MINUTES") {
                    sh("if [ \"\$SAIAKERA_LANE_SDK\" = \"1\" ] || [ \"$laneSdkExplicit\" = \"1\" ]; then ./scripts/gates.sh lane sdk; elif [ \"$laneSdkMode\" = \"1\" ]; then rc=0; ./scripts/gates.sh plan-has sdk >/dev/null 2>&1 || rc=\$?; if [ \"\$rc\" -eq 0 ]; then ./scripts/gates.sh lane sdk; elif [ \"\$rc\" -eq 1 ]; then echo \"PLAN-SKIP lane-sdk: planned by the impact superset but not in the executed plan for the computed change set (SAI-141)\"; else echo \"FALLO plan-has sdk exit \$rc: selector failure cannot skip a requested lane (SAI-175)\"; exit 1; fi; else echo \"NOT_RUN lane-sdk: SAIAKERA_LANE_SDK is not 1 (optional SAI-147 lane not requested)\"; fi")
                }
            }
        }
        stage("lane-direct") {
            whenEnvPresent("SAIAKERA_LANE_DIRECT")
            steps {
                timeout(time = 30, unit = "MINUTES") {
                    sh("if [ \"\$SAIAKERA_LANE_DIRECT\" = \"1\" ] || [ \"$laneDirectExplicit\" = \"1\" ]; then ./scripts/gates.sh lane direct; elif [ \"$laneDirectMode\" = \"1\" ]; then echo \"PLAN-SKIP lane-direct: impact-derived direct contracts already execute inside the unconditional gates (g2) stage above (SAI-141 equivalence collapse direct>g2); set SAIAKERA_LANE_DIRECT=1 to force the separate lane\"; else echo \"NOT_RUN lane-direct: SAIAKERA_LANE_DIRECT is not 1 (optional SAI-118 lane not requested)\"; fi")
                }
            }
        }
        stage("lane-gpu-media") {
            whenEnvPresent("SAIAKERA_LANE_GPU_MEDIA")
            steps {
                timeout(time = 30, unit = "MINUTES") {
                    sh("if [ \"\$SAIAKERA_LANE_GPU_MEDIA\" = \"1\" ] || [ \"$laneGpuMediaMode\" = \"1\" ]; then ./scripts/gates.sh lane gpu-media; else echo \"NOT_RUN lane-gpu-media: SAIAKERA_LANE_GPU_MEDIA is not 1 (optional SAI-099 lane not requested)\"; fi")
                }
            }
        }
        stage("lane-media") {
            whenEnvPresent("SAIAKERA_LANE_MEDIA")
            steps {
                timeout(time = 30, unit = "MINUTES") {
                    sh("if [ \"\$SAIAKERA_LANE_MEDIA\" = \"1\" ] || [ \"$laneMediaExplicit\" = \"1\" ]; then ./scripts/gates.sh lane media; elif [ \"$laneMediaMode\" = \"1\" ]; then rc=0; ./scripts/gates.sh plan-has media >/dev/null 2>&1 || rc=\$?; if [ \"\$rc\" -eq 0 ]; then ./scripts/gates.sh lane media; elif [ \"\$rc\" -eq 1 ]; then echo \"PLAN-SKIP lane-media: planned by the impact superset but not in the executed plan for the computed change set (SAI-141)\"; else echo \"FALLO plan-has media exit \$rc: selector failure cannot skip a requested lane (SAI-175)\"; exit 1; fi; else echo \"NOT_RUN lane-media: SAIAKERA_LANE_MEDIA is not 1 (optional SAI-105 lane not requested)\"; fi")
                }
            }
        }
        stage("lane-gpu-capability") {
            whenEnvPresent("SAIAKERA_LANE_GPU_CAPABILITY")
            steps {
                timeout(time = 10, unit = "MINUTES") {
                    sh("if [ \"\$SAIAKERA_LANE_GPU_CAPABILITY\" = \"1\" ] || [ \"$laneGpuCapabilityExplicit\" = \"1\" ]; then ./scripts/gates.sh lane gpu-capability; elif [ \"$laneGpuCapabilityMode\" = \"1\" ]; then rc=0; ./scripts/gates.sh plan-has gpu-capability >/dev/null 2>&1 || rc=\$?; if [ \"\$rc\" -eq 0 ]; then ./scripts/gates.sh lane gpu-capability; elif [ \"\$rc\" -eq 1 ]; then echo \"PLAN-SKIP lane-gpu-capability: planned by the impact superset but not in the executed plan for the computed change set (SAI-141)\"; else echo \"FALLO plan-has gpu-capability exit \$rc: selector failure cannot skip a requested lane (SAI-175)\"; exit 1; fi; else echo \"NOT_RUN lane-gpu-capability: SAIAKERA_LANE_GPU_CAPABILITY is not 1 (optional SAI-105 lane not requested)\"; fi")
                }
            }
        }
        stage("lane-gpu-render-parity") {
            whenEnvPresent("SAIAKERA_LANE_GPU_RENDER_PARITY")
            steps {
                timeout(time = 45, unit = "MINUTES") {
                    sh("if [ \"\$SAIAKERA_LANE_GPU_RENDER_PARITY\" = \"1\" ] || [ \"$laneGpuParityExplicit\" = \"1\" ]; then ./scripts/gates.sh lane gpu-render-parity; elif [ \"$laneGpuParityMode\" = \"1\" ]; then rc=0; ./scripts/gates.sh plan-has gpu-render-parity >/dev/null 2>&1 || rc=\$?; if [ \"\$rc\" -eq 0 ]; then ./scripts/gates.sh lane gpu-render-parity; elif [ \"\$rc\" -eq 1 ]; then echo \"PLAN-SKIP lane-gpu-render-parity: planned by the impact superset but not in the executed plan for the computed change set (SAI-141)\"; else echo \"FALLO plan-has gpu-render-parity exit \$rc: selector failure cannot skip a requested lane (SAI-175)\"; exit 1; fi; else echo \"NOT_RUN lane-gpu-render-parity: SAIAKERA_LANE_GPU_RENDER_PARITY is not 1 (optional SAI-105 lane not requested)\"; fi")
                }
            }
        }
        stage("package") {
            steps {
                timeout(time = 45, unit = "MINUTES") {
                    val targetArg = if (targetTriple.isNotBlank()) "--target $targetTriple " else ""
                    // One output directory per profile (SAI-095):
                    // baseline keeps dist/release (the publish
                    // stage's SAIAKERA_RELEASE_DIR default), the
                    // physics archive goes to dist/release-physics.
                    // The bytes-manifest script legitimately asserts
                    // exactly one archive per directory, so both
                    // archives in one directory would fail that
                    // candidate's manifest — found by the first
                    // both-profile run and fixed here at the
                    // orchestration level (the script is unchanged).
                    // Stale archives from earlier runs are removed
                    // first so directory contents are exactly this
                    // run's candidates.
                    sh("rm -rf dist/release dist/release-physics")
                    if (profileSelection == "both") {
                        sh("./scripts/package-release.sh ${targetArg}--out dist/release")
                        sh("./scripts/package-release.sh --profile physics ${targetArg}--out dist/release-physics")
                    } else if (profileSelection == "physics") {
                        sh("./scripts/package-release.sh --profile physics ${targetArg}--out dist/release-physics")
                    } else {
                        sh("./scripts/package-release.sh ${targetArg}--out dist/release")
                    }
                }
            }
        }
        stage("manifest") {
            steps {
                timeout(time = 10, unit = "MINUTES") {
                    if (profileSelection == "both") {
                        sh("python3 scripts/release-bytes-manifest.py --dir dist/release")
                        sh("python3 scripts/release-bytes-manifest.py --dir dist/release-physics")
                    } else if (profileSelection == "physics") {
                        sh("python3 scripts/release-bytes-manifest.py --dir dist/release-physics")
                    } else {
                        sh("python3 scripts/release-bytes-manifest.py --dir dist/release")
                    }
                }
                archiveArtifacts(artifacts = "dist/release/*.tar.gz", fingerprint = true)
                archiveArtifacts(artifacts = "dist/release/SHA256SUMS", fingerprint = true)
                archiveArtifacts(artifacts = "dist/release/bytes-manifest.json", fingerprint = true)
                if (profileSelection == "both" || profileSelection == "physics") {
                    archiveArtifacts(artifacts = "dist/release-physics/*.tar.gz", fingerprint = true)
                    archiveArtifacts(artifacts = "dist/release-physics/SHA256SUMS", fingerprint = true)
                    archiveArtifacts(artifacts = "dist/release-physics/bytes-manifest.json", fingerprint = true)
                }
            }
        }
        stage("verify-candidate") {
            steps {
                timeout(time = 60, unit = "MINUTES") {
                    // Each archive (dist/release baseline and/or
                    // dist/release-physics physics) gets its own
                    // clean simulation: remove the previous
                    // archive's sim first, or guarantees that write
                    // fixed-name outputs (guide.mp4) fail on stale
                    // files instead of the candidate bytes. The
                    // loop pairs archives by name — baseline with
                    // SAIAKERA_ROLLBACK_ARCHIVE, physics with
                    // SAIAKERA_PHYSICS_ROLLBACK_ARCHIVE — so
                    // rollback_restores_bytes (and the older
                    // binary executing) runs per profile when its
                    // fixture is supplied, and is declared NOT_RUN
                    // for an unpaired archive only. Unmatched globs
                    // (profile not selected) are skipped by the
                    // [ -f ] guard; the package stage guarantees at
                    // least one real archive reaches this loop.
                    val verifyLoop = "for a in dist/release/saiakera-*.tar.gz dist/release-physics/saiakera-*.tar.gz; do " +
                        "[ -f \"\$a\" ] || continue; " +
                        "rb=\"\"; case \"\$a\" in *physics*) rb='$physicsRollbackArchive';; *) rb='$rollbackArchive';; esac; " +
                        "echo \"verify \$a rollback=\${rb:-unset}\"; rm -rf dist/consumer-sim; " +
                        "if [ -n \"\$rb\" ]; then ./scripts/verify-clean-consumer.sh \"\$a\" --rollback \"\$rb\"; else ./scripts/verify-clean-consumer.sh \"\$a\"; fi; " +
                        "done"
                    sh(verifyLoop)
                }
            }
        }
        stage("certified") {
            steps {
                echo("CERTIFIED (local): the candidate(s) in dist/release and/or dist/release-physics (profile selection: $profileSelection) passed gates, packaging, bytes manifest and clean-consumer verification per archive (including the cinematic academy, catalog-folder, procedural recipe-pack, static-linkage, GPU-companion declaration, physics-profile declaration, capability-discovery honesty, articulated-fixture smoke, determinism rerun, Director View lab and MCP cinematic guarantees, plus rollback_restores_bytes per archive when its rollback bridge was supplied) for this revision. Nothing has been published; PUBLISHED requires the publish stage below (baseline dist/release only; physics publication is NOT_RUN).")
            }
        }
        stage("publish") {
            whenEnvPresent("SAIAKERA_PUBLISH")
            steps {
                echo("Publish gate reached: SAIAKERA_PUBLISH is set. Awaiting an interactive human answer; answering runs scripts/publish-release.sh with mode from SAIAKERA_PUBLISH (dry-run prints the exact gh command and touches nothing remote; 1 publishes the CERTIFIED candidate only).")
                input(
                    message = "Publish the CERTIFIED candidate in dist/release to GitHub Releases?",
                    ok = "Publish",
                    timeoutSeconds = 14400
                ) {
                    withCredentials(StepSpec.CredentialsBinding.string("github-token", "GH_TOKEN")) {
                        sh("./scripts/publish-release.sh")
                    }
                }
            }
        }
    }
}
