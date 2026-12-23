// Saiakera cinematic certification pipeline (SAI-066) — PipelineK is
// the local certification authority. This pipeline reuses the existing
// gates; it implements none of their logic itself and adds no second
// tracker, no GitHub Actions workflow and no publish stage. Publishing
// stays with pipelines/release.pipeline.kts behind its own gate.
//
// SAI-095 note: this pipeline is unchanged. Its g2 stage runs the
// default-feature test suite, so the optional rapier-backend
// library tests (physics reproducibility, bake replay,
// stylized_fall) are NOT certification-pipeline stages; their
// builder evidence for the physics profile is recorded in
// docs/DISTRIBUTION.md with exact commands, and the packaged
// physics archive is certified by the release pipeline's
// clean-consumer stage. No physics claim is laundered through
// this pipeline's default-feature PASS.
//
// Reuse map (existing mechanisms, called as-is):
//   academy          -> scripts/verify-cinematic-academy.sh: targeted
//                       --lib filters, native CLI, clean export, every
//                       lesson guarantee, stale/reverse and no-overwrite
//                       negative probes, optional ffmpeg video. Its
//                       evidence bundle (outside the repo, see the
//                       script header) is the certification record.
//   full-regression  -> scripts/gates.sh g2 (full locked release suite
//                       + Puerto/F72 regression). Recorded as its own
//                       stage, never conflated with the academy gate:
//                       the academy script deliberately does not run
//                       it and reports full_regression=NOT_RUN.
//   g0-dev           -> scripts/gates.sh g0 (fmt --check, clippy,
//                       pure debug subset).
//   lane-parry / lane-rapier / lane-gpu-media
//                    -> scripts/gates.sh lane <parry|rapier|gpu-media>
//                       (SAI-099 feature lanes). OPTIONAL stages, skipped
//                       unless the operator sets the matching
//                       SAIAKERA_LANE_*=1 bridge below: an unrequested lane
//                       is skipped (declared NOT_RUN by omission, as the
//                       release pipeline's publish stage is skipped), never
//                       counted PASS. A requested lane that reports NOT_RUN
//                       (feature deps unavailable, no GPU device) fails its
//                       stage via the lane's exit 3 — requesting a lane is
//                       asking for its evidence. Their verdicts stay
//                       separate from the default-feature stages above: no
//                       physics claim is laundered through a default PASS
//                       (cf. the SAI-095 note), and no lane verdict upgrades
//                       the certified echo below, which still names only
//                       academy + full-regression + g0.
//   lane-media / lane-gpu-capability / lane-gpu-render-parity
//                    -> scripts/gates.sh lane <media|gpu-capability|
//                       gpu-render-parity> (SAI-105 separate GPU
//                       guarantees). OPTIONAL stages on the same
//                       SAIAKERA_LANE_*=1 bridge pattern; their
//                       GUARANTEE-RESULT verdicts stay separate and
//                       none upgrades the certified echo either.
//                       lane-gpu-media is kept as the compatibility
//                       alias (media + gpu-capability only, SAI-099
//                       semantics plus SAI-105 per-guarantee lines);
//                       render parity is certified only by the
//                       gpu-render-parity lane, never by gpu-media.
//   lane-sdk             -> scripts/gates.sh lane sdk (SAI-147 typed
//                       consumer contracts; SAI-175 routing joins the
//                       sdk-contract, native-schema-contract and
//                       mcp-contract classes plus the
//                       certification/unknown/mixed full sets).
//                       OPTIONAL stage on the same SAIAKERA_LANE_*=1
//                       bridge pattern; it always executes when
//                       requested (never reused, never collapsed
//                       into g2, which runs no node/tsc check).
//   impact           -> scripts/gates.sh impact-check (SAI-106; map
//                       corrected in SAI-111; union/direct routing in
//                       SAI-118): an always-run
//                       diagnostic/cross-check stage after preflight.
//                       SAIAKERA_IMPACT_BASE selects the change set;
//                       SAIAKERA_IMPACT_CLASS optionally declares the
//                       expected class at plan time (physics-engine
//                       also requests parry+rapier+combined-backend,
//                       motion-contract also
//                       parry+rapier+combined-backend+gpu-render-parity,
//                       render-resolution also media+gpu-render-parity,
//                       camera-only also lane media, mcp-contract also
//                       lane mcp, academy-manual also lane direct,
//                       sdk-contract also lane sdk,
//                       native-schema-contract also lane mcp+lane sdk
//                       (SAI-175; its g2 guarantee is the unconditional
//                       full-regression stage), recipe-contract no
//                       stage (its direct contracts likewise run
//                       inside g2), mcp-contract also lane sdk since
//                       SAI-175,
//                       certification/unknown/mixed every lane;
//                       docs-only/packaging none). Inert docs/packaging
//                       companions never escalate a declared known
//                       class. A mismatch fails this stage before
//                       academy. It never removes
//                       academy/full-regression/g0-dev.
// SAI-141: one executed plan per change, shared with Bash. Declared
// mixed/certification/unknown still plan every lane stage (the plan-
// time superset), but each impact-derived lane stage now consults
// scripts/gates.sh plan-has at execution time and runs only when its
// lane is in the Bash executed plan for the computed change set
// (PLAN-SKIP otherwise); explicit SAIAKERA_LANE_*=1 still forces its
// lane. The lane-direct stage is collapsed into the unconditional
// full-regression (g2) stage above for impact-derived requests —
// same features/profile/target, superset execution — and runs only
// when explicitly requested. The gate-regressions stage runs the
// three fast shell suites together (scripts/gates.sh regressions)
// right after impact, before academy and full-regression (SAI-195):
// its verdict stays separate and failure-loud, and a routing
// failure stops the pipeline before G2 (or any heavy stage) runs.
// Mandatory stages (academy, full-regression g2, g0-dev) and the
// required device lanes under unknown/certification are untouched:
// plan-has keeps gpu-capability/gpu-render-parity in those plans.
// SAI-175: a plan-has exit >= 2 is a selector failure, not "not in
// plan": every plan-gated stage then FAILs loud instead of reading
// as PLAN-SKIP, and the new lane-sdk stage follows the same
// pattern. Lane sdk is in the Bash executed plan exactly for the
// classes above and never collapses.
//
// Deliberate non-stages, to avoid duplicate suites:
//   g1 unfiltered would repeat the g2 test step exactly (docs/gates.md
//   says prefer g2); the academy script's filtered --lib runs are the
//   task-level selection. g3 (guide/sound multimedia) is not a
//   certification stage: the academy's optional-video guarantee is the
//   rehearsal render + ffprobe inside verify-cinematic-academy.sh,
//   whose missing-ffmpeg result is NOT_RUN (never PASS, never a
//   required-certification failure), mirroring the g3 contract.
//   Operators may still run g3 separately when multimedia changes.
//
// Stage order is evidence-driven, not a ranking: gate-regressions
// first (SAI-195 — a broken gate selection fails before any heavy
// compilation is spent), then academy (the required certification,
// with its retained bundle), then the full regression, then g0
// last. At the SAI-066 base, g0's `cargo fmt
// --check` step fails on pre-existing drift in src/cinematic_project.rs
// and src/main.rs (owner files untouched by this change). Placing g0
// last means that declared FAIL is recorded after the academy and
// full-regression evidence already exists, instead of aborting the run
// before any certification evidence is collected. Nothing is masked:
// no step swallows a failure, so while the fmt drift stands this
// pipeline's overall outcome is FAIL at g0-dev even when the academy
// stage passes; the bundle's CERT-RESULT line keeps the two verdicts
// distinct. Once the owner reformats, the same order certifies cleanly.
// SAI-099: g0's prongs are now independent (a fmt FAIL no longer hides
// the clippy/test verdicts behind it), but the gate still FAILs overall
// while the drift stands, so this order and its rationale are unchanged.
// The optional lane stages sit between g0-dev and certified.
//
// Preflight requires a clean tracked tree, so the revision and binary
// digest in the evidence bundle name the exact committed code. The
// journal/control root and the certification evidence root live
// outside the worktree (scripts/release-pipeline.sh certification ...).
pipeline {
    // SAI-099 lane bridges (same plan-time mechanism as the release
    // pipeline's publish bridge): SAIAKERA_LANE_PARRY / _RAPIER /
    // _GPU_MEDIA, when set to "1" in the operator's environment, enable
    // the matching optional lane stage below. Unset/empty keeps the
    // stage skipped — the default certification run is unchanged.
    // SAI-105 bridges (same mechanism): SAIAKERA_LANE_MEDIA /
    // _GPU_CAPABILITY / _GPU_RENDER_PARITY enable the matching
    // separate-guarantee stages. _GPU_MEDIA stays the alias bridge.
    val laneParry = env("SAIAKERA_LANE_PARRY") ?: ""
    val laneRapier = env("SAIAKERA_LANE_RAPIER") ?: ""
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
    // guarantee is the unconditional full-regression stage);
    // recipe-contract requests no stage (lane direct contracts run
    // inside that same g2 stage, the direct>g2 collapse).
    val impactSdk = impactClass == "sdk-contract"
    val impactNativeSchema = impactClass == "native-schema-contract"
    val impactRecipe = impactClass == "recipe-contract"
    // Normalized plan-time decisions ("1" or ""), OR-ed with the process
    // env in the lane shells (same pattern as the release pipeline).
    val laneParryMode = if (laneParry == "1" || impactPhysics || impactMotionContract || impactUnknown || impactCertification || impactMixed) "1" else ""
    val laneRapierMode = if (laneRapier == "1" || impactPhysics || impactMotionContract || impactUnknown || impactCertification || impactMixed) "1" else ""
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
    // at plan time forces its lane regardless of the executed plan.
    // Impact-derived mode requests are instead plan-gated at stage
    // execution via scripts/gates.sh plan-has, so the executed lane
    // set equals the Bash executed plan for the computed change set
    // (declared mixed still plans the conservative superset above).
    val laneParryExplicit = if (laneParry == "1") "1" else ""
    val laneRapierExplicit = if (laneRapier == "1") "1" else ""
    val laneCombinedExplicit = if (laneCombined == "1") "1" else ""
    val laneMcpExplicit = if (laneMcp == "1") "1" else ""
    val laneSdkExplicit = if (laneSdk == "1") "1" else ""
    val laneDirectExplicit = if (laneDirect == "1") "1" else ""
    val laneMediaExplicit = if (laneMedia == "1") "1" else ""
    val laneGpuCapabilityExplicit = if (laneGpuCapability == "1") "1" else ""
    val laneGpuParityExplicit = if (laneGpuParity == "1") "1" else ""
    environment {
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
                sh("git diff --quiet HEAD && echo TRACKED-TREE-CLEAN || { echo TRACKED-TREE-DIRTY: a certification must attest a committed revision; >&2; exit 1; }")
            }
        }
        stage("impact") {
            steps {
                // SAI-106: classify vs SAIAKERA_IMPACT_BASE (default
                // origin/main) and cross-check the plan-time declared
                // class; a mismatch fails here, before academy. An
                // undeclared class is diagnostic only and never
                // removes any certification stage.
                val baseArg = if (impactBase.isNotBlank()) "--base $impactBase " else ""
                sh("./scripts/gates.sh impact-check \"$impactClass\" $baseArg")
            }
        }
        // SAI-195: fast shell suites before any heavy compilation, so
        // a broken gate selection (e.g. a stale MCP stdio name in
        // lane_mcp) fails here instead of after the full build.
        // Runs exactly once, failure-loud.
        stage("gate-regressions") {
            steps {
                timeout(time = 5, unit = "MINUTES") {
                    sh("./scripts/gates.sh regressions")
                }
            }
        }
        stage("academy") {
            steps {
                timeout(time = 30, unit = "MINUTES") {
                    sh("./scripts/verify-cinematic-academy.sh")
                }
            }
        }
        stage("full-regression") {
            steps {
                timeout(time = 45, unit = "MINUTES") {
                    sh("./scripts/gates.sh g2")
                }
            }
        }
        stage("g0-dev") {
            steps {
                timeout(time = 15, unit = "MINUTES") {
                    sh("./scripts/gates.sh g0")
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
                    sh("if [ \"\$SAIAKERA_LANE_RAPIER\" = \"1\" ] || [ \"$laneRapierExplicit\" = \"1\" ]; then ./scripts/gates.sh lane rapier; elif [ \"$laneRapierMode\" = \"1\" ]; then rc=0; ./scripts/gates.sh plan-has rapier >/dev/null 2>&1 || rc=\$?; if [ \"\$rc\" -eq 0 ]; then ./scripts/gates.sh lane rapier; elif [ \"\$rc\" -eq 1 ]; then echo \"PLAN-SKIP lane-rapier: planned by the impact superset but not in the executed plan for the computed change set (SAI-141)\"; else echo \"FALLO plan-has rapier exit \$rc: selector failure cannot skip a requested lane (SAI-175)\"; exit 1; fi; else echo \"NOT_RUN lane-rapier: SAIAKERA_LANE_RAPIER is not 1 (optional SAI-099 lane not requested)\"; fi")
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
                    sh("if [ \"\$SAIAKERA_LANE_DIRECT\" = \"1\" ] || [ \"$laneDirectExplicit\" = \"1\" ]; then ./scripts/gates.sh lane direct; elif [ \"$laneDirectMode\" = \"1\" ]; then echo \"PLAN-SKIP lane-direct: impact-derived direct contracts already execute inside the unconditional full-regression (g2) stage above (SAI-141 equivalence collapse direct>g2); set SAIAKERA_LANE_DIRECT=1 to force the separate lane\"; else echo \"NOT_RUN lane-direct: SAIAKERA_LANE_DIRECT is not 1 (optional SAI-118 lane not requested)\"; fi")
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
        stage("certified") {
            steps {
                echo("CERTIFIED (local): the academy gate passed for this revision and its evidence bundle is retained outside the repo; full-regression (g2) and g0 also passed as separate stages. Nothing has been published; use the release pipeline for any publication decision.")
            }
        }
    }
}
