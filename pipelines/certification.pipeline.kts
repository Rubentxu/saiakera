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
// Stage order is evidence-driven, not a ranking: academy first (the
// required certification, with its retained bundle), then the full
// regression, then g0 last. At the SAI-066 base, g0's `cargo fmt
// --check` step fails on pre-existing drift in src/cinematic_project.rs
// and src/main.rs (owner files untouched by this change). Placing g0
// last means that declared FAIL is recorded after the academy and
// full-regression evidence already exists, instead of aborting the run
// before any certification evidence is collected. Nothing is masked:
// no step swallows a failure, so while the fmt drift stands this
// pipeline's overall outcome is FAIL at g0-dev even when the academy
// stage passes; the bundle's CERT-RESULT line keeps the two verdicts
// distinct. Once the owner reformats, the same order certifies cleanly.
//
// Preflight requires a clean tracked tree, so the revision and binary
// digest in the evidence bundle name the exact committed code. The
// journal/control root and the certification evidence root live
// outside the worktree (scripts/release-pipeline.sh certification ...).
pipeline {
    stages {
        stage("preflight") {
            steps {
                sh("git rev-parse HEAD && git status --short && pipelinek version && command -v pipelinek")
                sh("git diff --quiet HEAD && echo TRACKED-TREE-CLEAN || { echo TRACKED-TREE-DIRTY: a certification must attest a committed revision; >&2; exit 1; }")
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
        stage("certified") {
            steps {
                echo("CERTIFIED (local): the academy gate passed for this revision and its evidence bundle is retained outside the repo; full-regression (g2) and g0 also passed as separate stages. Nothing has been published; use the release pipeline for any publication decision.")
            }
        }
    }
}
