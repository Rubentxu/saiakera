//! SAI-062 continuity contracts through the public library surface:
//! declared flashback vs contradiction, teleportation, lost object
//! and catalog validation against the SAI-060 typed catalog.
use saiakera::cinematic_composition::Catalog;
use saiakera::narrative_continuity::{
    Timeline, UNKNOWN_REFERENCE, evaluate, evaluate_with_context,
};
use saiakera::operation::OperationContext;
use serde_json::json;

fn timeline(value: serde_json::Value) -> Timeline {
    serde_json::from_value(value).unwrap()
}

fn catalog() -> Catalog {
    serde_json::from_value(json!({
        "version": 1,
        "characters": {
            "alex": {"size": [1.0, 2.0, 1.0], "description": "Alex"}
        },
        "props": {
            "card": {"size": [0.1, 0.1, 0.1], "description": "Card"}
        },
        "environments": {
            "station": {"road": {"x_limits": [0.0, 10.0], "z_limits": [0.0, 10.0]}, "description": "Station"}
        }
    }))
    .unwrap()
}

#[test]
fn public_flashback_cut_is_intentional_not_conflict() {
    let value = timeline(json!({"version": 1, "scenes": [
        {"id": "now", "world": {"start": 100, "end": 200},
         "actors": {"hero": {"character": "alex", "wardrobe": "black", "inventory": ["card"], "location": [0, 0, 0]}}},
        {"id": "then", "world": {"start": 0, "end": 100},
         "cut": {"kind": "flashback", "reason": "remembered arrival"},
         "actors": {"hero": {"character": "alex", "wardrobe": "grey", "inventory": ["card"], "location": [5, 0, 0]}}}
    ]}));
    let report =
        evaluate_with_context(&OperationContext::unlimited(), &value, Some(&catalog())).unwrap();
    assert!(report.catalog_validated);
    assert!(report.declared_checks_pass());
    assert!(!report.render_verified);
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.field == "world" && d.status == "intentional_discontinuity")
    );
}

#[test]
fn public_teleportation_without_transition_conflicts() {
    let value = timeline(json!({"version": 1, "scenes": [
        {"id": "a", "actors": {"hero": {"character": "alex", "inventory": [], "location": [0, 0, 0]}}},
        {"id": "b", "actors": {"hero": {"character": "alex", "inventory": [], "location": [40, 0, 0]}}}
    ]}));
    let diagnostics = evaluate(&value).unwrap();
    let location = diagnostics
        .iter()
        .find(|d| d.field == "location")
        .expect("location diagnostic");
    assert_eq!(location.status, "conflict");
    assert_eq!(location.code, "teleportation");
}

#[test]
fn public_unknown_reference_rejects_evaluation() {
    let value = timeline(json!({"version": 1, "scenes": [
        {"id": "a", "actors": {"hero": {"character": "ghost", "inventory": []}}}
    ]}));
    let error = evaluate_with_context(&OperationContext::unlimited(), &value, Some(&catalog()))
        .unwrap_err();
    assert_eq!(error.code, UNKNOWN_REFERENCE);
}

#[test]
fn public_lost_object_and_unknown_state_stay_unverified() {
    let value = timeline(json!({"version": 1, "scenes": [
        {"id": "a", "actors": {"hero": {"character": "alex", "wardrobe": "black", "inventory": ["card"]}}},
        {"id": "b", "actors": {"hero": {"character": "alex", "inventory": []}}}
    ]}));
    let report = evaluate_with_context(&OperationContext::unlimited(), &value, None).unwrap();
    assert!(report.has_conflict());
    assert!(report.has_unknown());
    assert!(!report.declared_checks_pass());
    assert!(!report.render_verified);
    assert!(!report.catalog_validated);
}
