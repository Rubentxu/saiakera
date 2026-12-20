//! SAI-128: an uncertain (or already confirmed) reservation replayed
//! from a second execution directory over the common store must never
//! reach the adapter a second time. A recording adapter shared by
//! both fresh clients counts every `send` call; a timeout after
//! acceptance in the interrupted first client leaves the ledger
//! operation `enviada_incierta`, and the retry with success
//! configured must adopt that uncertain state, reconcile exactly
//! once by query (never by a second send), and agree with the
//! ledger at every step. A known receipt replays without a send, an
//! independent intent still proceeds, and the CLI spellings
//! `--provider=pending:N` / `--proveedor=pendiente:N` (plus the
//! documented `pending:1` default) behave identically. Zero network
//! or billable provider calls: the adapter is a local double.

use saiakera::authorization::{
    AuthorizationStore, OperationState, ProviderOutcome, ProviderResponse, Validity,
};
use saiakera::budget::{Amount, ComparisonRequest, Concept, Scenario, simulated_offer};
use saiakera::processing::{
    DeclaredMaterial, Processing, ProcessingInputs, RESEND_DENIED, TransportAdapter,
    TransportEnvelope, TransportOutcome, TransportQuery, TransportQueryState, TransportSendOutcome,
};
use saiakera::received::{DeclaredProvenance, GuideRef};
use saiakera::request::{
    AspectReference, Control, DeclaredDuration, FractionPolicy, Mode, MotionReference, Rate,
    Request, Resolution, reference_catalog,
};
use saiakera::style::{Classification, Role};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

const DATE: &str = "2026-12-18";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum NextSend {
    Confirm,
    TimeoutAfterAcceptance,
}

#[derive(Clone, Debug)]
struct Job {
    provider_id: String,
    response: ProviderResponse,
    source: Option<PathBuf>,
}

/// Local recording adapter: counts and stores every envelope handed
/// to `send` (accepted or not), derives the same
/// `fake-<operation>-<n>` response formula as the in-tree simulator
/// so ledger translation coincides, and answers queries by
/// operation or provider id like a provider-side record would.
#[derive(Default)]
struct RecordingAdapter {
    sends: Vec<TransportEnvelope>,
    jobs: Vec<Job>,
    programmed: VecDeque<NextSend>,
    next_source: Option<PathBuf>,
}

impl RecordingAdapter {
    fn program(&mut self, next: NextSend, source: PathBuf) {
        self.programmed.push_back(next);
        self.next_source = Some(source);
    }
    fn send_calls(&self) -> usize {
        self.sends.len()
    }
}

impl TransportAdapter for RecordingAdapter {
    fn send(&mut self, envelope: &TransportEnvelope) -> TransportSendOutcome {
        self.sends.push(envelope.clone());
        let n = self
            .sends
            .iter()
            .filter(|e| e.operation_id == envelope.operation_id)
            .count();
        let provider_id = format!("sim-{}-{n}", envelope.operation_id);
        let response = ProviderResponse {
            response_id: format!("fake-{}-{n}", envelope.operation_id),
            operation_id: envelope.operation_id.clone(),
            outcome: ProviderOutcome::Confirmed,
        };
        let source = self.next_source.take();
        match self.programmed.pop_front().unwrap_or(NextSend::Confirm) {
            NextSend::Confirm => {
                self.jobs.push(Job {
                    provider_id,
                    response: response.clone(),
                    source,
                });
                TransportSendOutcome::Confirmed(response)
            }
            NextSend::TimeoutAfterAcceptance => {
                self.jobs.push(Job {
                    provider_id: provider_id.clone(),
                    response: response.clone(),
                    source,
                });
                TransportSendOutcome::TimeoutAfterAcceptance {
                    provider_id,
                    late_response: response,
                }
            }
        }
    }
    fn query(&mut self, consulta: &TransportQuery) -> TransportQueryState {
        let job = self.jobs.iter().find(|t| {
            consulta.provider_id.as_deref() == Some(t.provider_id.as_str())
                || (consulta.provider_id.is_none()
                    && t.response.operation_id == consulta.operation_id)
        });
        match job {
            Some(job) => TransportQueryState::Ready(TransportOutcome {
                provider_id: job.provider_id.clone(),
                response: job.response.clone(),
                source: job.source.clone(),
            }),
            None => TransportQueryState::NotFound,
        }
    }
    fn declared_idempotency(&self) -> bool {
        false
    }
}

static SEQ: AtomicU64 = AtomicU64::new(0);

fn tmpdir(name: &str) -> PathBuf {
    let n = SEQ.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("sai128-{name}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn ffmpeg_present() -> bool {
    Command::new("ffmpeg")
        .arg("-version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn make_guide(dir: &Path) -> PathBuf {
    let guide = dir.join("guia.mp4");
    let status = Command::new("ffmpeg")
        .args([
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc=duration=2:size=576x324:rate=24",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            guide.to_str().expect("utf8 guide path"),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("run ffmpeg");
    assert!(status.success(), "ffmpeg made the guide clip");
    guide
}

fn hash_of(label: &str) -> String {
    blake3::hash(label.as_bytes()).to_hex().to_string()
}

fn credits(value: u64) -> Amount {
    Amount {
        amount_value: value,
        unit: "creditos".to_string(),
    }
}

fn reference_request() -> Request {
    Request {
        mode: Mode::Reference,
        source: DeclaredDuration {
            frames: 72,
            rate: Rate {
                numerator: 24,
                denominator: 1,
            },
        },
        target_resolution: Resolution {
            width: 1920,
            height: 1080,
        },
        motion_references: vec![MotionReference {
            id: "guia-movimiento-paso".to_string(),
            duration: DeclaredDuration {
                frames: 72,
                rate: Rate {
                    numerator: 24,
                    denominator: 1,
                },
            },
        }],
        aspect_references: vec![AspectReference {
            id: "aspecto-puerto-escena".to_string(),
            role: Role::Scene,
        }],
        initial_frame: None,
        final_frame: None,
        required_controls: vec![Control::Camera, Control::Motion],
        fraction_policy: FractionPolicy::Keep,
    }
}

/// One client's inputs: same intention for every client of a test
/// (that is the point), own received destination per directory,
/// optionally an independent job id.
fn inputs(dir: &Path, guide: &Path, received: &str, job_id: Option<&str>) -> ProcessingInputs {
    let mut offer = simulated_offer().expect("simulated offer");
    if let Some(job_id) = job_id {
        offer.job_id = job_id.to_string();
    }
    let amount = offer
        .lines
        .iter()
        .find(|l| l.concept == Concept::FullPass)
        .and_then(|l| l.amount.clone())
        .expect("the simulated offer quotes the full pass");
    ProcessingInputs {
        client_id: "cliente-sai128".to_string(),
        date: DATE.to_string(),
        catalog: reference_catalog().expect("reference catalog"),
        request: reference_request(),
        reference_date: DATE.to_string(),
        comparison: ComparisonRequest {
            job_id: offer.job_id.clone(),
            sequence_id: "secuencia-paso".to_string(),
            shot_id: "plano-puerto".to_string(),
            substitution_seconds: 3,
            current_identity: offer.identity.clone(),
            prior_spend: credits(40),
            reserved: credits(0),
            total_limit: None,
            chosen_scenario: Scenario::FullPass,
        },
        offer,
        evaluation_date: DATE.to_string(),
        base_revision: "revision-puerto-v1".to_string(),
        materials: vec![
            DeclaredMaterial {
                identifier: "guia-movimiento-paso".to_string(),
                blake3_hex: hash_of("material-guia-movimiento-paso"),
                size_bytes: 2048,
                classification: Classification::NonRevealing,
            },
            DeclaredMaterial {
                identifier: "aspecto-puerto-escena".to_string(),
                blake3_hex: hash_of("material-aspecto-puerto-escena"),
                size_bytes: 1024,
                classification: Classification::Unclassified,
            },
        ],
        amount,
        destination_account_id: "cuenta-tesoro-42".to_string(),
        validity: Validity {
            from: "2026-12-01".to_string(),
            to: "2026-12-31".to_string(),
        },
        send_permission: true,
        declared_credentials: true,
        guide: GuideRef {
            clip: guide.to_path_buf(),
            manifest: None,
        },
        received_destination: dir.join(received),
        provenance: DeclaredProvenance {
            origin: "simulador-transporte-sai128".to_string(),
            declared_by: "prueba-sai128".to_string(),
        },
    }
}

fn open_store(dir: &Path) -> AuthorizationStore {
    AuthorizationStore::open(dir.join("libro"), credits(1000)).expect("open the common store")
}

fn ledger_state(store: &AuthorizationStore) -> Vec<(String, OperationState)> {
    store
        .current_state()
        .expect("read the ledger")
        .operations
        .iter()
        .map(|op| (op.operation_id.clone(), op.state))
        .collect()
}

/// Runs prepare/budget/authorize and returns the authorize report
/// without assuming its phase: a replayed uncertain or confirmed
/// operation may legitimately stop there.
fn prepare_through_authorize(
    tramite: &mut Processing,
    store: &AuthorizationStore,
) -> saiakera::processing::ProcessingReport {
    tramite.prepare().expect("prepare");
    tramite.evaluate_budget().expect("evaluate budget");
    tramite.authorize(store).expect("authorize")
}

/// AC1/AC2: first client times out after acceptance and is
/// interrupted; a fresh client in another directory over the same
/// store and intent, with success configured, never sends twice.
/// Its run adopts the uncertain phase, explicit reconciliation
/// resumes it exactly once by query, and run and ledger agree at
/// every step.
#[test]
fn interrupted_first_client_second_directory_never_resends() {
    if !ffmpeg_present() {
        return;
    }
    let dir = tmpdir("interrumpido");
    let guide = make_guide(&dir);
    let outcome = dir.join("resultado.mp4");
    std::fs::copy(&guide, &outcome).expect("copy outcome material");
    let store = open_store(&dir);
    let mut adapter = RecordingAdapter::default();

    // First client: timeout after acceptance, then interruption
    // (dropped without reconciling).
    adapter.program(NextSend::TimeoutAfterAcceptance, outcome.clone());
    let operation_id = {
        let mut first = Processing::new(
            dir.join("tramite-a"),
            inputs(&dir, &guide, "recibida-a", None),
        )
        .expect("first processing");
        let report = prepare_through_authorize(&mut first, &store);
        assert_eq!(report.phase, saiakera::processing::PHASE_AUTHORIZED);
        let report = first.send(&store, &mut adapter).expect("first send");
        assert_eq!(report.phase, saiakera::processing::PHASE_SENT_UNCERTAIN);
        assert!(report.requires_reconciliation);
        eprintln!(
            "SAI128 first: phase={} sends={} ledger={:?}",
            report.phase,
            adapter.send_calls(),
            ledger_state(&store)
        );
        assert_eq!(adapter.send_calls(), 1);
        assert_eq!(
            ledger_state(&store),
            vec![(
                report.authorization.operation_id.clone().unwrap(),
                OperationState::SentUncertain
            )]
        );
        report.authorization.operation_id.clone().unwrap()
    };

    // Second fresh client, other directory, same store and
    // intent, success configured for the retry.
    adapter.program(NextSend::Confirm, outcome.clone());
    let mut second = Processing::new(
        dir.join("tramite-b"),
        inputs(&dir, &guide, "recibida-b", None),
    )
    .expect("second processing");
    let report = prepare_through_authorize(&mut second, &store);
    eprintln!(
        "SAI128 second after authorize: phase={} sends={} ledger={:?}",
        report.phase,
        adapter.send_calls(),
        ledger_state(&store)
    );
    let send_error = second
        .send(&store, &mut adapter)
        .expect_err("a second send over an uncertain reservation is denied");
    eprintln!(
        "SAI128 second send denied: code={} sends={} ledger={:?}",
        send_error.code,
        adapter.send_calls(),
        ledger_state(&store)
    );
    assert_eq!(send_error.code, RESEND_DENIED);
    assert_eq!(adapter.send_calls(), 1, "the adapter observed one send");
    let report = second.report();
    assert_eq!(report.phase, saiakera::processing::PHASE_SENT_UNCERTAIN);
    assert!(report.requires_reconciliation);
    assert_eq!(report.transport_uploads, 0, "this client sent nothing");
    assert_eq!(
        ledger_state(&store),
        vec![(operation_id.clone(), OperationState::SentUncertain)],
        "run and ledger agree: still uncertain"
    );

    // Explicit reconciliation resumes exactly once, by query only.
    let report = second
        .reconcile_explicitly(&store, &mut adapter)
        .expect("explicit reconciliation");
    assert_eq!(report.phase, saiakera::processing::PHASE_RECONCILED);
    assert_eq!(adapter.send_calls(), 1);
    assert_eq!(
        ledger_state(&store),
        vec![(operation_id, OperationState::Confirmed)],
        "run and ledger agree: reconciled/confirmed"
    );

    let report = second
        .receive_and_compare()
        .expect("receive and compare after reconciliation");
    assert_eq!(report.phase, saiakera::processing::PHASE_COMPARED);
    assert_eq!(adapter.send_calls(), 1, "still exactly one send in total");
    let _ = std::fs::remove_dir_all(&dir);
}

/// AC2: a known receipt replays without a send. The first client
/// completes (confirmed in the ledger); a fresh second client
/// over the same intent replays the confirmed receipt, queries,
/// receives and compares — the recording adapter still observes
/// exactly one send and the ledger gains no new entry.
#[test]
fn known_receipt_replays_without_a_send() {
    if !ffmpeg_present() {
        return;
    }
    let dir = tmpdir("comprobante");
    let guide = make_guide(&dir);
    let outcome = dir.join("resultado.mp4");
    std::fs::copy(&guide, &outcome).expect("copy outcome material");
    let store = open_store(&dir);
    let mut adapter = RecordingAdapter::default();

    adapter.program(NextSend::Confirm, outcome.clone());
    let (operation_id, response_id, entries_after_first) = {
        let mut first = Processing::new(
            dir.join("tramite-a"),
            inputs(&dir, &guide, "recibida-a", None),
        )
        .expect("first processing");
        prepare_through_authorize(&mut first, &store);
        first.send(&store, &mut adapter).expect("first send");
        let report = first
            .query_until_ready(&store, &mut adapter, 10)
            .expect("first completes");
        assert_eq!(report.phase, saiakera::processing::PHASE_COMPARED);
        assert_eq!(adapter.send_calls(), 1);
        let ledger = store.current_state().expect("ledger after first");
        (
            report.authorization.operation_id.clone().unwrap(),
            report.response_id.clone().unwrap(),
            ledger.entries.len(),
        )
    };
    assert_eq!(
        ledger_state(&store),
        vec![(operation_id.clone(), OperationState::Confirmed)]
    );

    // Second client, success configured again: it must replay.
    adapter.program(NextSend::Confirm, outcome.clone());
    let mut second = Processing::new(
        dir.join("tramite-b"),
        inputs(&dir, &guide, "recibida-b", None),
    )
    .expect("second processing");
    prepare_through_authorize(&mut second, &store);
    let report = second
        .send(&store, &mut adapter)
        .expect("known receipt replays as a report, not an error");
    eprintln!(
        "SAI128 replay: phase={} sends={} ledger={:?}",
        report.phase,
        adapter.send_calls(),
        ledger_state(&store)
    );
    assert_eq!(report.phase, saiakera::processing::PHASE_SENT_CONFIRMED);
    assert_eq!(report.response_id.as_deref(), Some(response_id.as_str()));
    assert_eq!(adapter.send_calls(), 1, "replay sent nothing");
    assert_eq!(report.transport_uploads, 0);

    let report = second
        .query_until_ready(&store, &mut adapter, 10)
        .expect("replayed receipt completes by query");
    assert_eq!(report.phase, saiakera::processing::PHASE_COMPARED);
    assert_eq!(adapter.send_calls(), 1);
    let ledger = store.current_state().expect("ledger after replay");
    assert_eq!(
        ledger.entries.len(),
        entries_after_first,
        "replay wrote no new ledger entry"
    );
    assert_eq!(
        ledger_state(&store),
        vec![(operation_id, OperationState::Confirmed)]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// AC2: an independent intent still proceeds while another
/// operation stays uncertain in the same store.
#[test]
fn independent_intent_still_proceeds_beside_uncertain() {
    if !ffmpeg_present() {
        return;
    }
    let dir = tmpdir("independiente");
    let guide = make_guide(&dir);
    let outcome = dir.join("resultado.mp4");
    std::fs::copy(&guide, &outcome).expect("copy outcome material");
    let store = open_store(&dir);
    let mut adapter = RecordingAdapter::default();

    adapter.program(NextSend::TimeoutAfterAcceptance, outcome.clone());
    let uncertain_id = {
        let mut first = Processing::new(
            dir.join("tramite-a"),
            inputs(&dir, &guide, "recibida-a", None),
        )
        .expect("first processing");
        prepare_through_authorize(&mut first, &store);
        let report = first.send(&store, &mut adapter).expect("first send");
        assert_eq!(report.phase, saiakera::processing::PHASE_SENT_UNCERTAIN);
        report.authorization.operation_id.clone().unwrap()
    };
    assert_eq!(adapter.send_calls(), 1);

    adapter.program(NextSend::Confirm, outcome.clone());
    let mut independent = Processing::new(
        dir.join("tramite-c"),
        inputs(
            &dir,
            &guide,
            "recibida-c",
            Some("trabajo-independiente-sai128"),
        ),
    )
    .expect("independent processing");
    let report = prepare_through_authorize(&mut independent, &store);
    assert_eq!(report.phase, saiakera::processing::PHASE_AUTHORIZED);
    independent
        .send(&store, &mut adapter)
        .expect("independent send");
    let report = independent
        .query_until_ready(&store, &mut adapter, 10)
        .expect("independent intent completes");
    assert_eq!(report.phase, saiakera::processing::PHASE_COMPARED);
    assert_eq!(
        adapter.send_calls(),
        2,
        "one send per distinct operation, never two for the uncertain one"
    );
    let states = ledger_state(&store);
    assert_eq!(states.len(), 2, "{states:?}");
    assert!(states.contains(&(uncertain_id.clone(), OperationState::SentUncertain)));
    assert!(
        states
            .iter()
            .any(|(id, state)| id != &uncertain_id && *state == OperationState::Confirmed)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// AC3: CLI spellings and default.

fn run_cli(args: &[&str]) -> (i32, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_saiakera"))
        .args(args)
        .output()
        .expect("run the saiakera CLI");
    let code = output.status.code().unwrap_or(-1);
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    if text.trim().is_empty() {
        text = String::from_utf8_lossy(&output.stderr).into_owned();
    }
    (code, text)
}

fn declaration_json() -> serde_json::Value {
    let offer = simulated_offer().expect("simulated offer");
    let amount = offer
        .lines
        .iter()
        .find(|l| l.concept == Concept::FullPass)
        .and_then(|l| l.amount.clone())
        .expect("the simulated offer quotes the full pass");
    let comparison = ComparisonRequest {
        job_id: offer.job_id.clone(),
        sequence_id: "secuencia-paso".to_string(),
        shot_id: "plano-puerto".to_string(),
        substitution_seconds: 3,
        current_identity: offer.identity.clone(),
        prior_spend: credits(40),
        reserved: credits(0),
        total_limit: None,
        chosen_scenario: Scenario::FullPass,
    };
    serde_json::json!({
        "schema": "saiakera.tramite-declaracion.v1",
        "catalogo": serde_json::to_value(reference_catalog().expect("catalog")).expect("catalog json"),
        "solicitud": serde_json::to_value(reference_request()).expect("request json"),
        "oferta": serde_json::to_value(offer).expect("offer json"),
        "comparacion": serde_json::to_value(comparison).expect("comparison json"),
        "base_revision": "revision-puerto-v1",
        "materiales": serde_json::to_value(vec![
            DeclaredMaterial {
                identifier: "guia-movimiento-paso".to_string(),
                blake3_hex: hash_of("material-guia-movimiento-paso"),
                size_bytes: 2048,
                classification: Classification::NonRevealing,
            },
            DeclaredMaterial {
                identifier: "aspecto-puerto-escena".to_string(),
                blake3_hex: hash_of("material-aspecto-puerto-escena"),
                size_bytes: 1024,
                classification: Classification::Unclassified,
            },
        ]).expect("materials json"),
        "importe": serde_json::to_value(amount).expect("amount json"),
        "cuenta_destino_id": "cuenta-tesoro-42",
        "vigencia": serde_json::to_value(Validity {
            from: "2026-12-01".to_string(),
            to: "2026-12-31".to_string(),
        }).expect("validity json"),
        "permiso_envio": true,
        "credenciales_declaradas": true,
        "guia": {"clip": "guia.mp4"},
        "destino_recibida": "registro-recibida",
        "procedencia": {"origin": "simulador-transporte-sai128", "declared_by": "prueba-sai128"},
    })
}

/// One isolated CLI case: own tramite dir, ledger dir, guide,
/// delivered result and declaration, so cases never collide.
fn cli_case(root: &Path, name: &str) -> (PathBuf, PathBuf, PathBuf, String) {
    let case = root.join(name);
    std::fs::create_dir_all(&case).expect("create CLI case dir");
    let guide = make_guide(&case);
    let result = case.join("resultado.mp4");
    std::fs::copy(&guide, &result).expect("copy delivered material");
    let declaration = case.join("declaracion.json");
    std::fs::write(
        &declaration,
        serde_json::to_string_pretty(&declaration_json()).expect("declaration json"),
    )
    .expect("write declaration");
    (
        case.join("tramite"),
        case.join("libro"),
        declaration,
        result.to_str().expect("utf8 result path").to_string(),
    )
}

/// AC3: help documents `pending[:N]` in both languages and the
/// `pending:1` default; the binary accepts the English and the
/// legacy Spanish spellings (with and without `:N`) identically,
/// and a bare execute really uses the documented default
/// (`pending:1` polls twice before the outcome is ready).
#[test]
fn cli_pending_spellings_and_default_match_help() {
    if !ffmpeg_present() {
        return;
    }
    let (help_code, help) = run_cli(&["help"]);
    assert_eq!(help_code, 0, "help runs: {help}");
    for needle in ["pending[:N]", "pendiente[:N]", "default pending:1"] {
        assert!(
            help.contains(needle),
            "help must document {needle:?}:\n{help}"
        );
    }

    let root = tmpdir("cli");
    let limite = "--limit=1000:creditos".to_string();
    let fecha = format!("--date={DATE}");
    let cases: Vec<(&str, Vec<String>, u64)> = vec![
        (
            "english-pending2",
            vec![
                "processing".into(),
                "execute".into(),
                "--provider=pending:2".into(),
                "--limit=1000:creditos".into(),
                fecha.clone(),
            ],
            3,
        ),
        (
            "spanish-pendiente2",
            vec![
                "tramite".into(),
                "ejecutar".into(),
                "--proveedor=pendiente:2".into(),
                "--tope=1000:creditos".into(),
                format!("--fecha={DATE}"),
            ],
            3,
        ),
        (
            "english-bare-pending",
            vec![
                "processing".into(),
                "execute".into(),
                "--provider=pending".into(),
                limite.clone(),
                fecha.clone(),
            ],
            3,
        ),
        (
            "english-default",
            vec![
                "processing".into(),
                "execute".into(),
                limite.clone(),
                fecha.clone(),
            ],
            2,
        ),
    ];
    for (name, mut head, expected_queries) in cases {
        let (tramite_dir, ledger_dir, declaration, result) = cli_case(&root, name);
        let result_flag = if head[0] == "processing" {
            format!("--result={result}")
        } else {
            format!("--resultado={result}")
        };
        head.splice(2..2, [tramite_dir.to_str().expect("utf8").to_string()]);
        head.splice(3..3, [ledger_dir.to_str().expect("utf8").to_string()]);
        head.push(declaration.to_str().expect("utf8").to_string());
        head.push(result_flag);
        let args: Vec<&str> = head.iter().map(String::as_str).collect();
        let (code, text) = run_cli(&args);
        eprintln!("SAI128 cli {name}: exit={code} {text}");
        assert_eq!(code, 0, "case {name} must succeed: {text}");
        let report: serde_json::Value =
            serde_json::from_str(&text).unwrap_or_else(|e| panic!("case {name} JSON: {e}: {text}"));
        assert_eq!(report["fase"], "comparada", "case {name}: {report}");
        assert_eq!(
            report["consultas_transporte"], expected_queries,
            "case {name} queries: {report}"
        );
        assert_eq!(report["cargas_transporte"], 1, "case {name}: {report}");
    }
    let _ = std::fs::remove_dir_all(&root);
}
