//! SAI-154: short creative briefs routed through
//! discoverable authoring examples by lens.
//!
//! The CLI probes are the three fresh prompts of the first
//! check (orbit, ambiguous actor, unavailable finish) plus
//! the board/selected-render follow-up. The grant-level
//! probes pin the branches the CLI grant cannot show: a
//! schema without `rig`, a build without the `mcp` feature
//! and isolated composition without a cinematic pair. Topic
//! budgets (at most five results, 2,048 bytes) are the
//! preserved SAI-144 limits, asserted on the wire.

use saiakera::discovery::{
    DiscoveryGrant, IsolatedVerification, TOPIC_MAX_BYTES, TOPIC_MAX_RESULTS, describe_operation,
    route_value, topic_value,
};
use serde_json::Value;
use std::process::{Command, Output};

fn run_cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_saiakera"))
        .args(args)
        .output()
        .expect("run saiakera CLI")
}

fn stdout_json(output: &Output) -> Value {
    let text = String::from_utf8_lossy(&output.stdout);
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("stdout is not JSON ({e}): {text}"))
}

fn route_cli(brief: &str) -> Value {
    let out = run_cli(&["capabilities", "--route", brief]);
    assert!(out.status.success(), "exit {:?}", out.status);
    let wire = String::from_utf8_lossy(&out.stdout);
    assert!(
        wire.trim().len() <= TOPIC_MAX_BYTES,
        "route wire answer is {} bytes, over the topic budget",
        wire.trim().len()
    );
    stdout_json(&out)
}

#[test]
fn orbit_brief_routes_to_camera_compare_on_the_direct_path() {
    // AC1/AC5: one short brief, the camera lens, the compare
    // descriptor and the shortest permitted path
    // (`direct` -> `findBestTakes(2)`), no decision asked.
    let route = route_cli("orbit around the orrery and show the transit");
    assert_eq!(route["schema"], "saiakera.discovery.route.v1");
    assert_eq!(route["lens"], "camera");
    assert_eq!(route["operation"], "compare");
    assert_eq!(route["descriptor"], "compare");
    assert_eq!(route["path"], "direct");
    assert_eq!(route["decision_required"], false);
    assert_eq!(route["available"], true);
    assert_eq!(route["callable"], true);
    assert!(
        route["next_action"]
            .as_str()
            .is_some_and(|next| next.contains("sai.direct") && next.contains("findBestTakes(2)")),
        "bounded next action is the shortest path: {}",
        route["next_action"]
    );
    assert_eq!(route["topic_max_results"], TOPIC_MAX_RESULTS);
    assert_eq!(route["topic_max_bytes"], TOPIC_MAX_BYTES);
}

#[test]
fn ambiguous_actor_brief_asks_one_material_decision() {
    // AC2/AC3: the biped lens is identified, but actor and
    // action are both material and both missing, so exactly
    // one decision is asked and no operation is callable
    // through this answer (`ask-decision` is the next action).
    let route = route_cli("put a person in the shot");
    assert_eq!(route["lens"], "biped");
    assert_eq!(route["operation"], "rehearsal");
    assert_eq!(route["descriptor"], "rehearsal");
    assert_eq!(route["decision_required"], true);
    let question = route["decision_question"]
        .as_str()
        .expect("decision question");
    assert!(question.contains("actor"), "names the actor: {question}");
    assert!(question.contains("action"), "names the action: {question}");
    assert_eq!(route["next_action"], "ask-decision");

    // The answered form routes on with no further question:
    // actor and action are now both named.
    let answered = route_value("the actor walks across the yard", &DiscoveryGrant::cli());
    assert_eq!(answered["lens"], "biped");
    assert_eq!(answered["decision_required"], false);
}

#[test]
fn unavailable_finish_names_limitation_and_native_route() {
    // AC2: lens flare / rain reflections cannot be
    // certified by a look; the route names that limitation
    // and offers the working native wet-night route instead
    // of asking or failing silently.
    let route = route_cli("add lens flare and rain reflections to the finish");
    assert_eq!(route["lens"], "finish");
    assert_eq!(route["operation"], "look");
    assert_eq!(route["decision_required"], false);
    assert!(
        route["limitation"]
            .as_str()
            .is_some_and(|text| text.contains("cannot certify")),
        "specific limitation: {}",
        route["limitation"]
    );
    assert!(
        route["native_route"]
            .as_str()
            .is_some_and(|text| text.contains("wet-night")),
        "native wet-night route: {}",
        route["native_route"]
    );
}

#[test]
fn board_request_follows_link_to_review_with_one_descriptor() {
    // AC6: a one-line board/selected-render request routes
    // through the camera lens capability link to the review
    // descriptor; the filtered topic keeps the five-result
    // and 2,048-byte limits and ranks review first.
    let route = route_cli("show a board of the selected render");
    assert_eq!(route["lens"], "camera");
    assert_eq!(route["operation"], "review");
    assert_eq!(route["descriptor"], "review");
    assert_eq!(route["decision_required"], false);

    let out = run_cli(&["capabilities", "--topic", "board selected render"]);
    assert!(out.status.success(), "exit {:?}", out.status);
    let wire = String::from_utf8_lossy(&out.stdout);
    assert!(wire.trim().len() <= TOPIC_MAX_BYTES);
    let topic = stdout_json(&out);
    let results = topic["results"].as_array().expect("topic results");
    assert!(results.len() <= TOPIC_MAX_RESULTS);
    assert_eq!(results[0]["name"], "review");

    // Exactly one descriptor is loaded next, and it is the
    // callable review card with its real stable codes.
    let card = describe_operation("review", &DiscoveryGrant::cli()).expect("review describes");
    assert_eq!(card["callable"], true);
    assert!(
        card["errors"]
            .as_array()
            .expect("errors")
            .iter()
            .any(|e| e == saiakera::review::INVALID_LIMIT)
    );
}

#[test]
fn missing_rig_reports_capability_and_offers_native_route() {
    // AC2/AC6 missing-capability branch: under a grant whose
    // schema lacks `rig`, rehearsal is reported
    // unavailable — never executable — and the route offers
    // the rig-free native measurement instead.
    let mut grant = DiscoveryGrant::cli();
    grant.scene_fields.retain(|field| field != "rig");
    let route = route_value("the actor walks across the yard", &grant);
    assert_eq!(route["lens"], "biped");
    assert_eq!(route["available"], false);
    assert_eq!(route["callable"], false);
    assert_eq!(route["missing_capabilities"], serde_json::json!(["rig"]));
    assert_eq!(
        route["missing_capability_code"],
        saiakera::discovery::MISSING_CAPABILITY
    );
    assert!(
        route["native_route"]
            .as_str()
            .is_some_and(|text| text.contains("rig-free static instance")),
        "native route: {}",
        route["native_route"]
    );
    let topic = topic_value("rehearsal actor rig", &grant);
    let rehearsal = &topic["results"][0];
    assert_eq!(rehearsal["available"], false);
    assert!(
        rehearsal["unavailable_reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("rig")),
        "topic names the missing capability: {}",
        rehearsal["unavailable_reason"]
    );
}

#[test]
fn environment_without_mcp_feature_offers_cli_compose() {
    // AC2/AC6: the cinematic preview needs the mcp feature;
    // without it the profile is not executable and the CLI
    // compose (every build) is the offered native route.
    let mut grant = DiscoveryGrant::cli();
    grant.mcp_feature = false;
    grant.features.retain(|feature| feature != "mcp");
    let route = route_value("change the background environment", &grant);
    assert_eq!(route["lens"], "environment");
    assert_eq!(route["available"], false);
    assert_eq!(route["callable"], false);
    assert!(
        route["native_route"]
            .as_str()
            .is_some_and(|text| text.contains("saiakera cinematic")),
        "CLI compose route: {}",
        route["native_route"]
    );
}

#[test]
fn isolated_composition_only_under_matching_grant() {
    // AC5 + SAI-203: a new rule asks for isolated composition;
    // it is offered only at the verified rung under a matching
    // grant, otherwise the direct portable route stays
    // permitted with the limitation named.
    let brief = "a new rule for the camera orbit";
    let mut no_pair = DiscoveryGrant::cli();
    no_pair.cinematic_pair_fixed = false;
    let ungranted = route_value(brief, &no_pair);
    assert_eq!(ungranted["path"], "direct");
    assert!(
        ungranted["composition_limitation"]
            .as_str()
            .is_some_and(|text| text.contains("not callable at state")),
        "limitation named: {}",
        ungranted["composition_limitation"]
    );
    // SAI-203: a matching grant alone (pair fixed, endpoint
    // unset, never verified) no longer presents an isolated
    // run: the direct portable route is selected instead.
    let granted = route_value(brief, &DiscoveryGrant::cli());
    assert_eq!(granted["path"], "direct", "{granted}");
    assert_eq!(granted["isolated_route"]["callable"], false);
    // Only with current disposable-host verification under the
    // grant does the same brief route to isolated composition.
    let mut verified_grant = DiscoveryGrant::cli();
    verified_grant.isolated_compiled = true;
    verified_grant.isolated_endpoint = Some("http://127.0.0.1:18099".to_string());
    verified_grant.isolated_verification = Some(IsolatedVerification {
        endpoint: "http://127.0.0.1:18099".to_string(),
        image_by_digest: format!("docker.io/library/node@sha256:{}", "a".repeat(64)),
        recipe_digest: "b".repeat(64),
        stance: "broker_only".to_string(),
        target_ip: "169.254.1.2".to_string(),
        port: 38117,
        policy_mode: "enforcing".to_string(),
        enforcement_mode: "dns+nft".to_string(),
        backend_type: "docker".to_string(),
        cleanup_confirmed: true,
        verified_unix_secs: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_secs())
            .unwrap_or(0),
    });
    let verified = route_value(brief, &verified_grant);
    assert_eq!(verified["path"], "isolated-composition", "{verified}");
    assert_eq!(verified["isolated_route"]["state"], "verified");
}

#[test]
fn unknown_and_long_briefs_stay_bounded() {
    // AC3/AC6: an unmatched brief asks which lens (material
    // here) instead of guessing; a very long brief still
    // answers inside the byte budget (echo truncated).
    let unknown = route_cli("zzqxwobble");
    assert_eq!(unknown["lens"], Value::Null);
    assert_eq!(unknown["operation"], Value::Null);
    assert_eq!(unknown["decision_required"], true);
    assert!(
        unknown["decision_question"]
            .as_str()
            .is_some_and(|text| text.contains("camera")),
        "question lists the lenses: {}",
        unknown["decision_question"]
    );

    let long = format!("orbit {}", "camera ".repeat(600));
    let route = route_value(&long, &DiscoveryGrant::cli());
    assert_eq!(route["lens"], "camera");
    let text = serde_json::to_string(&route).expect("route serializes");
    assert!(
        text.len() <= TOPIC_MAX_BYTES,
        "route answer is {} bytes, over the topic budget",
        text.len()
    );
}

#[test]
fn lens_descriptors_carry_real_error_codes() {
    // AC4/AC6: one discovery vocabulary — the descriptors
    // the lenses name are the registry cards, with errors
    // from the modules that enforce them.
    let grant = DiscoveryGrant::cli();
    let compare = describe_operation("compare", &grant).expect("compare describes");
    assert!(
        compare["errors"]
            .as_array()
            .expect("errors")
            .iter()
            .any(|e| e == saiakera::compare::IMAGES_NOT_SUPPORTED)
    );
    let look = describe_operation("look", &grant).expect("look describes");
    assert!(
        look["errors"]
            .as_array()
            .expect("errors")
            .iter()
            .any(|e| e == "unknown_look")
    );
    // Aliases resolve to the same canonical cards.
    let facade = describe_operation("findBestTakes", &grant).expect("alias describes");
    assert_eq!(facade["name"], "compare");
    let board = describe_operation("board", &grant).expect("alias describes");
    assert_eq!(board["name"], "review");
}
