//! SAI-117: concurrent mutations of the local authorization ledger must
//! serialize across independent clients (separate handles in threads and
//! separate CLI processes) over one store. Two distinct requests of 12
//! against a cap of 20 credits must produce exactly one reservation and
//! one `fondos_insuficientes` denial; the same intention retried
//! concurrently stays idempotent; concurrent cancellations release
//! exactly once. Zero provider calls, network traffic or charges: the
//! provider here is the in-process double and these tests never send.

use saiakera::authorization::{
    AuthorizationStore, AuthorizedMaterial, INSUFFICIENT_FUNDS, IntentionIdentity, OperationState,
    Validity,
};
use saiakera::budget::{Amount, QuotedIdentity, QuotedResolution};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Barrier;

const DATE: &str = "2026-12-20";

fn amount(value: u64) -> Amount {
    Amount {
        amount_value: value,
        unit: "credits".to_string(),
    }
}

fn intention(job_id: &str, value: u64) -> IntentionIdentity {
    IntentionIdentity {
        job_id: job_id.to_string(),
        base_revision: "rev-0001".to_string(),
        quoted_identity: QuotedIdentity {
            resolution: QuotedResolution {
                width: 1920,
                height: 1080,
            },
            prompt_id: format!("prompt-{job_id}"),
            references: vec!["ref-a".to_string(), "ref-b".to_string()],
            final_quality: "1080p".to_string(),
        },
        materials: vec![AuthorizedMaterial {
            identifier: "material-1".to_string(),
            blake3_hex: "1".repeat(64),
            size_bytes: 128,
        }],
        amount: amount(value),
        destination_account_id: "synthetic".to_string(),
        validity: Validity {
            from: "2026-01-01".to_string(),
            to: "2026-12-31".to_string(),
        },
        send_permission: false,
    }
}

fn store_dir(tag: &str, round: u32) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sai117-{tag}-{}-{round}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn open_store(dir: &Path) -> AuthorizationStore {
    AuthorizationStore::open(dir.to_path_buf(), amount(20)).expect("open the store")
}

fn assert_no_temp_leftovers(dir: &Path) {
    let leftovers: Vec<String> = std::fs::read_dir(dir)
        .expect("read store dir")
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".tmp"))
        .collect();
    assert!(
        leftovers.is_empty(),
        "temporary writes left behind: {leftovers:?}"
    );
}

/// Two independent clients (separate handles over one directory) released
/// by one barrier authorize distinct 12-credit intentions against a
/// 20-credit cap. Exactly one reservation and one denial must survive a
/// reopen, in every round.
#[test]
fn concurrent_distinct_reservations_exactly_one_wins() {
    for round in 0..30 {
        let dir = store_dir("distinct", round);
        let client_a = open_store(&dir);
        let client_b = open_store(&dir);
        let barrier = Barrier::new(2);
        let (result_a, result_b) = std::thread::scope(|scope| {
            let barrier = &barrier;
            let handle_a = scope.spawn(|| {
                barrier.wait();
                client_a.authorize("cliente-a", &intention("trabajo-a", 12), DATE)
            });
            let handle_b = scope.spawn(|| {
                barrier.wait();
                client_b.authorize("cliente-b", &intention("trabajo-b", 12), DATE)
            });
            (
                handle_a.join().expect("client a thread"),
                handle_b.join().expect("client b thread"),
            )
        });
        let results = [result_a, result_b];
        let winners: Vec<_> = results.iter().filter(|r| r.is_ok()).collect();
        let losers: Vec<_> = results.iter().filter(|r| r.is_err()).collect();
        assert_eq!(winners.len(), 1, "round {round}: results {results:?}");
        assert!(winners[0].as_ref().expect("winner").created);
        assert_eq!(losers.len(), 1, "round {round}: results {results:?}");
        assert_eq!(
            losers[0].as_ref().expect_err("loser").code,
            INSUFFICIENT_FUNDS,
            "round {round}"
        );

        let reopened = open_store(&dir);
        let ledger = reopened.current_state().expect("reopen the ledger");
        assert_eq!(ledger.operations.len(), 1, "round {round}");
        assert_eq!(ledger.operations[0].state, OperationState::Reserved);
        assert_eq!(ledger.committed_amount(), 12, "round {round}");
        assert_eq!(ledger.denials.len(), 1, "round {round}");
        assert_eq!(ledger.denials[0].reason, "fondos_insuficientes");
        assert_eq!(
            ledger.entries.len(),
            1,
            "round {round}: one reservation entry"
        );
        assert_no_temp_leftovers(&dir);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Retrying the same intention concurrently from two clients stays
/// idempotent under contention: both calls succeed, exactly one creates
/// the operation, and one reserved operation of 12 survives a reopen.
#[test]
fn concurrent_same_intention_retry_is_idempotent() {
    for round in 0..15 {
        let dir = store_dir("retry", round);
        let client_a = open_store(&dir);
        let client_b = open_store(&dir);
        let shared = intention("trabajo-x", 12);
        let barrier = Barrier::new(2);
        let (result_a, result_b) = std::thread::scope(|scope| {
            let barrier = &barrier;
            let handle_a = scope.spawn(|| {
                barrier.wait();
                client_a.authorize("cliente-a", &shared, DATE)
            });
            let handle_b = scope.spawn(|| {
                barrier.wait();
                client_b.authorize("cliente-b", &shared, DATE)
            });
            (
                handle_a.join().expect("client a thread"),
                handle_b.join().expect("client b thread"),
            )
        });
        let outcome_a = result_a.expect("retry a succeeds");
        let outcome_b = result_b.expect("retry b succeeds");
        assert_eq!(
            outcome_a.operation.operation_id, outcome_b.operation.operation_id,
            "round {round}"
        );
        assert_eq!(
            usize::from(outcome_a.created) + usize::from(outcome_b.created),
            1,
            "round {round}: exactly one creation"
        );

        let reopened = open_store(&dir);
        let ledger = reopened.current_state().expect("reopen the ledger");
        assert_eq!(ledger.operations.len(), 1, "round {round}");
        assert_eq!(ledger.committed_amount(), 12, "round {round}");
        assert!(ledger.denials.is_empty(), "round {round}");
        assert_no_temp_leftovers(&dir);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Concurrent cancellations of one reservation release exactly once:
/// one caller applies the release, the other observes the terminal
/// no-op, and the ledger keeps one reservation and one release entry.
#[test]
fn concurrent_cancel_releases_exactly_once() {
    for round in 0..15 {
        let dir = store_dir("cancel", round);
        let client_a = open_store(&dir);
        let client_b = open_store(&dir);
        let reserved = client_a
            .authorize("cliente-a", &intention("trabajo-x", 12), DATE)
            .expect("reserve before racing cancellations");
        let operation_id = reserved.operation.operation_id.clone();
        let barrier = Barrier::new(2);
        let (result_a, result_b) = std::thread::scope(|scope| {
            let barrier = &barrier;
            let handle_a = scope.spawn(|| {
                barrier.wait();
                client_a.cancel("cliente-a", &operation_id, DATE, "motivo-a")
            });
            let handle_b = scope.spawn(|| {
                barrier.wait();
                client_b.cancel("cliente-b", &operation_id, DATE, "motivo-b")
            });
            (
                handle_a.join().expect("client a thread"),
                handle_b.join().expect("client b thread"),
            )
        });
        let outcome_a = result_a.expect("cancel a");
        let outcome_b = result_b.expect("cancel b");
        assert_eq!(
            usize::from(outcome_a.applied) + usize::from(outcome_b.applied),
            1,
            "round {round}: exactly one release"
        );

        let reopened = open_store(&dir);
        let ledger = reopened.current_state().expect("reopen the ledger");
        assert_eq!(ledger.operations.len(), 1, "round {round}");
        assert_eq!(ledger.operations[0].state, OperationState::Cancelled);
        assert_eq!(ledger.committed_amount(), 0, "round {round}");
        assert_eq!(
            ledger.entries.len(),
            2,
            "round {round}: reservation + release"
        );
        assert_no_temp_leftovers(&dir);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Two clients race to open a fresh directory: initialization itself is
/// serialized, so both opens succeed over one ledger and the usual
/// one-reservation outcome follows when they then authorize.
#[test]
fn concurrent_open_of_fresh_store_then_race() {
    for round in 0..15 {
        let dir = store_dir("fresh-open", round);
        let barrier = Barrier::new(2);
        let results = std::thread::scope(|scope| {
            let barrier = &barrier;
            let handle_a = scope.spawn(|| {
                barrier.wait();
                let store = open_store(&dir);
                store.authorize("cliente-a", &intention("trabajo-a", 12), DATE)
            });
            let handle_b = scope.spawn(|| {
                barrier.wait();
                let store = open_store(&dir);
                store.authorize("cliente-b", &intention("trabajo-b", 12), DATE)
            });
            vec![
                handle_a.join().expect("client a thread"),
                handle_b.join().expect("client b thread"),
            ]
        });
        let winners = results.iter().filter(|r| r.is_ok()).count();
        let denied = results
            .iter()
            .filter(|r| r.as_ref().is_err_and(|e| e.code == INSUFFICIENT_FUNDS))
            .count();
        assert_eq!(winners, 1, "round {round}: {results:?}");
        assert_eq!(denied, 1, "round {round}: {results:?}");

        let reopened = open_store(&dir);
        let ledger = reopened.current_state().expect("reopen the ledger");
        assert_eq!(ledger.operations.len(), 1, "round {round}");
        assert_eq!(ledger.denials.len(), 1, "round {round}");
        assert_eq!(ledger.committed_amount(), 12, "round {round}");
        assert_no_temp_leftovers(&dir);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

fn cli_payload(job_id: &str) -> serde_json::Value {
    serde_json::json!({
        "job_id": job_id,
        "base_revision": "rev-0001",
        "quoted_identity": {
            "resolution": {"width": 1920, "height": 1080},
            "prompt_id": format!("prompt-{job_id}"),
            "references": ["ref-a", "ref-b"],
            "final_quality": "1080p"
        },
        "materials": [{
            "identifier": "material-1",
            "blake3_hex": "1".repeat(64),
            "size_bytes": 128
        }],
        "amount": {"amount_value": 12, "unit": "credits"},
        "destination_account_id": "synthetic",
        "validity": {"from": "2026-01-01", "to": "2026-12-31"},
        "send_permission": false
    })
}

fn run_cli(args: &[&str]) -> (i32, serde_json::Value) {
    let output = Command::new(env!("CARGO_BIN_EXE_saiakera"))
        .args(args)
        .output()
        .expect("run the saiakera CLI");
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let text = if text.trim().is_empty() {
        String::from_utf8_lossy(&output.stderr).into_owned()
    } else {
        text
    };
    let value: serde_json::Value =
        serde_json::from_str(&text).expect("CLI emits one JSON document");
    (output.status.code().unwrap_or(-1), value)
}

fn cli_code(value: &serde_json::Value) -> String {
    value["codigo"]
        .as_str()
        .or_else(|| value["error"]["code"].as_str())
        .unwrap_or("error")
        .to_string()
}

/// Cross-process replay of the audit probe: two CLI processes released at
/// one barrier authorize distinct 12-credit intentions against one fresh
/// store capped at 20. Every round must end with exactly one `ok`, one
/// `fondos_insuficientes`, and a reopened state holding one operation,
/// one denial and 12 committed credits.
#[test]
fn cli_concurrent_clients_one_reservation_per_store() {
    let work = store_dir("cli-files", 0);
    std::fs::create_dir_all(&work).expect("create CLI work dir");
    for (client, job) in [("A", "job-A"), ("B", "job-B")] {
        std::fs::write(
            work.join(format!("{client}.json")),
            cli_payload(job).to_string(),
        )
        .expect("write intention payload");
    }
    for round in 0..12 {
        let dir = store_dir("cli", round);
        let dir_arg = dir.to_str().expect("utf8 dir").to_string();
        let (rc, _) = run_cli(&["authorization", "open", &dir_arg, "--limit=20:credits"]);
        assert_eq!(rc, 0, "round {round}: open");

        let file_a = work.join("A.json").to_str().expect("utf8").to_string();
        let file_b = work.join("B.json").to_str().expect("utf8").to_string();
        let barrier = Barrier::new(2);
        let codes = std::thread::scope(|scope| {
            let barrier = &barrier;
            let handle_a = scope.spawn(|| {
                barrier.wait();
                let (_, value) = run_cli(&[
                    "authorization",
                    "authorize",
                    &dir_arg,
                    &file_a,
                    &format!("--date={DATE}"),
                    "--client=A",
                ]);
                cli_code(&value)
            });
            let handle_b = scope.spawn(|| {
                barrier.wait();
                let (_, value) = run_cli(&[
                    "authorization",
                    "authorize",
                    &dir_arg,
                    &file_b,
                    &format!("--date={DATE}"),
                    "--client=B",
                ]);
                cli_code(&value)
            });
            vec![
                handle_a.join().expect("CLI client A"),
                handle_b.join().expect("CLI client B"),
            ]
        });
        let mut sorted = codes.clone();
        sorted.sort();
        assert_eq!(
            sorted,
            ["fondos_insuficientes", "ok"],
            "round {round}: codes {codes:?}"
        );

        let (rc, state) = run_cli(&["authorization", "state", &dir_arg]);
        assert_eq!(rc, 0, "round {round}: state");
        assert_eq!(state["comprometido"]["cantidad"], 12, "round {round}");
        assert_eq!(state["operaciones"].as_array().map(Vec::len), Some(1));
        assert_eq!(state["denegaciones"].as_array().map(Vec::len), Some(1));
        assert_no_temp_leftovers(&dir);
        let _ = std::fs::remove_dir_all(&dir);
    }
    let _ = std::fs::remove_dir_all(&work);
}
