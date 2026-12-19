// Saiakera release pipeline (SAI-055; cinematic surface SAI-068;
// portable recertification SAI-084) — PipelineK is the local release
// authority. There is deliberately NO GitHub Actions workflow in
// this repository; this file is the only release automation.
//
// Flow: preflight (committed revision) -> proportional gates (g2) ->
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
pipeline {
    val publishMode = env("SAIAKERA_PUBLISH") ?: ""
    val targetTriple = env("SAIAKERA_TARGET") ?: ""
    val rollbackArchive = env("SAIAKERA_ROLLBACK_ARCHIVE") ?: ""
    environment {
        env("SAIAKERA_PUBLISH", publishMode)
        env("SAIAKERA_TARGET", targetTriple)
        env("SAIAKERA_ROLLBACK_ARCHIVE", rollbackArchive)
    }
    stages {
        stage("preflight") {
            steps {
                sh("git rev-parse HEAD && git status --short && pipelinek version && command -v pipelinek")
                sh("git diff --quiet HEAD && echo TRACKED-TREE-CLEAN || { echo TRACKED-TREE-DIRTY: a release candidate must build from a committed revision; >&2; exit 1; }")
            }
        }
        stage("gates") {
            steps {
                timeout(time = 45, unit = "MINUTES") {
                    sh("./scripts/gates.sh g2")
                }
            }
        }
        stage("package") {
            steps {
                timeout(time = 30, unit = "MINUTES") {
                    if (targetTriple.isNotBlank()) {
                        sh("./scripts/package-release.sh --target $targetTriple --out dist/release")
                    } else {
                        sh("./scripts/package-release.sh --out dist/release")
                    }
                }
            }
        }
        stage("manifest") {
            steps {
                timeout(time = 10, unit = "MINUTES") {
                    sh("python3 scripts/release-bytes-manifest.py --dir dist/release")
                }
                archiveArtifacts(artifacts = "dist/release/*.tar.gz", fingerprint = true)
                archiveArtifacts(artifacts = "dist/release/SHA256SUMS", fingerprint = true)
                archiveArtifacts(artifacts = "dist/release/bytes-manifest.json", fingerprint = true)
            }
        }
        stage("verify-candidate") {
            steps {
                timeout(time = 45, unit = "MINUTES") {
                    // The consumer simulation is per-run scratch under the
                    // gitignored dist/: remove the previous run's sim first,
                    // or guarantees that write fixed-name outputs (guide.mp4)
                    // fail on the stale files instead of the candidate bytes.
                    // With SAIAKERA_ROLLBACK_ARCHIVE set, the older archive
                    // is supplied so rollback_restores_bytes runs (and the
                    // older binary must execute) inside this certified run.
                    val verifyCmd = if (rollbackArchive.isNotBlank())
                        "./scripts/verify-clean-consumer.sh dist/release/saiakera-*.tar.gz --rollback '$rollbackArchive'"
                    else
                        "./scripts/verify-clean-consumer.sh dist/release/saiakera-*.tar.gz"
                    sh("rm -rf dist/consumer-sim && $verifyCmd")
                }
            }
        }
        stage("certified") {
            steps {
                echo("CERTIFIED (local): the candidate in dist/release passed gates, packaging, bytes manifest and clean-consumer verification (including the cinematic academy, catalog-folder, procedural recipe-pack, static-linkage, GPU-companion declaration, Director View lab and MCP cinematic guarantees, plus rollback_restores_bytes when SAIAKERA_ROLLBACK_ARCHIVE was supplied) for this revision. Nothing has been published; PUBLISHED requires the publish stage below.")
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
