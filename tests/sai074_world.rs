//! SAI-074 public surface: the standard procedural world
//! catalog (environments, vehicles, creatures, props) from
//! outside the crate — deterministic resolution, dimension
//! bounds, part/anchor integrity, bad-parameter rejection,
//! budgets and catalog folder loading (SAI-060/071 kinds,
//! legacy round-trip). No downloaded assets: every mesh is
//! generated locally by the SAI-071 resolver.

use saiakera::cinematic_catalog::FolderCatalogResolver;
use saiakera::cinematic_composition::Catalog;
use saiakera::geometry::{Budget, DEFAULT_MAX_TOTAL_TRIANGLES};
use saiakera::operation::{CancellationToken, OperationContext};
use saiakera::procedural::world::{
    BENCH_ID, BOAT_ID, BenchParams, BoatParams, ROAD_ID, ROAD_VEHICLE_ID, RoadParams,
    RoadVehicleParams, SEA_CREATURE_ID, STATION_ID, SeaCreatureParams, StationParams, TRAIN_ID,
    TrainParams, asset_bounds, bench_recipe, boat_recipe, load_standard_catalog, road_recipe,
    road_vehicle_recipe, sea_creature_recipe, standard_recipes, station_recipe, train_recipe,
};
use saiakera::procedural::{
    INVALID_PARAMETER, Invocation, ParamValue, RecipeCatalog, ResolvedAsset, UNKNOWN_RECIPE,
};
use saiakera::scene::Meter;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

fn standard_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("standard")
}

fn catalog() -> RecipeCatalog {
    load_standard_catalog(&standard_root(), &OperationContext::unlimited()).unwrap()
}

fn resolve(catalog: &RecipeCatalog, id: &str) -> ResolvedAsset {
    catalog
        .resolve(id, &Invocation::default(), &Budget::default())
        .unwrap_or_else(|error| panic!("{id} resolves by default: {error}"))
}

fn part_ids(asset: &ResolvedAsset) -> BTreeSet<&str> {
    asset.parts.iter().map(|part| part.id.as_str()).collect()
}

fn anchor_names(asset: &ResolvedAsset) -> BTreeSet<&str> {
    asset
        .anchors
        .iter()
        .map(|anchor| anchor.name.as_str())
        .collect()
}

fn span(asset: &ResolvedAsset) -> [f32; 3] {
    let (min, max) = asset_bounds(asset).expect("asset has parts");
    [max[0] - min[0], max[1] - min[1], max[2] - min[2]]
}

fn approx(actual: f32, expected: f32, tolerance: f32, what: &str) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{what}: {actual} vs {expected} (tol {tolerance})"
    );
}

/// AC (catalog): the standard folder loads through the
/// SAI-074 loader, declares exactly the seven family
/// recipes, and every file matches its Rust builder byte
/// for byte in data terms (no builder/file drift).
#[test]
fn standard_folder_loads_all_families_and_matches_builders() {
    let loaded = catalog();
    let mut ids: BTreeSet<&str> = loaded.recipes().keys().map(String::as_str).collect();
    let expected: BTreeSet<&str> = [
        STATION_ID,
        ROAD_ID,
        BOAT_ID,
        TRAIN_ID,
        ROAD_VEHICLE_ID,
        SEA_CREATURE_ID,
        BENCH_ID,
    ]
    .into_iter()
    .collect();
    assert_eq!(ids, expected);
    ids.clear();
    for (_subdir, id, builder) in standard_recipes() {
        assert_eq!(
            loaded.get(id),
            Some(&builder),
            "standard/{id}.json drifted from its builder"
        );
    }
    // The builders alone also form a valid catalog.
    let mut built = RecipeCatalog::new();
    for builder in [
        station_recipe(),
        road_recipe(),
        boat_recipe(),
        train_recipe(),
        road_vehicle_recipe(),
        sea_creature_recipe(),
        bench_recipe(),
    ] {
        let id = match &builder.description {
            text if text.starts_with("Station") => STATION_ID,
            text if text.starts_with("Road set") => ROAD_ID,
            text if text.starts_with("Boat") => BOAT_ID,
            text if text.starts_with("Locomotive") => TRAIN_ID,
            text if text.starts_with("Compact") => ROAD_VEHICLE_ID,
            text if text.starts_with("Original sea") => SEA_CREATURE_ID,
            _ => BENCH_ID,
        };
        built.register(id, builder).unwrap();
    }
    for id in [STATION_ID, ROAD_ID, BOAT_ID, TRAIN_ID, SEA_CREATURE_ID] {
        resolve(&built, id);
    }
}

/// AC3 (seed reproducibility): equal inputs resolve to equal
/// fingerprints, parts and anchors on every run; a different
/// seed rotates the fingerprint without changing the part
/// structure.
#[test]
fn resolution_is_deterministic_and_seed_sensitive() {
    for id in [
        STATION_ID,
        ROAD_ID,
        BOAT_ID,
        TRAIN_ID,
        ROAD_VEHICLE_ID,
        SEA_CREATURE_ID,
        BENCH_ID,
    ] {
        let first = resolve(&catalog(), id);
        let second = resolve(&catalog(), id);
        assert_eq!(first.fingerprint, second.fingerprint, "{id} fingerprint");
        assert_eq!(first.parts, second.parts, "{id} parts");
        assert_eq!(first.anchors, second.anchors, "{id} anchors");
        let seeded = Invocation {
            seed: 42,
            ..Invocation::default()
        };
        let seeded_asset = catalog().resolve(id, &seeded, &Budget::default()).unwrap();
        assert_ne!(seeded_asset.fingerprint, first.fingerprint, "{id} seed");
        assert_eq!(
            seeded_asset.parts.len(),
            first.parts.len(),
            "{id} seed parts"
        );
        assert_eq!(
            seeded_asset.anchors.len(),
            first.anchors.len(),
            "{id} seed anchors"
        );
    }
}

/// Integrity (all families): part ids and (actor, part)
/// pairs are unique, anchors are unique and owned anchors
/// reference emitted parts, and every mesh is finite.
#[test]
fn part_and_anchor_integrity_holds_for_every_family() {
    let catalog = catalog();
    for id in [
        STATION_ID,
        ROAD_ID,
        BOAT_ID,
        TRAIN_ID,
        ROAD_VEHICLE_ID,
        SEA_CREATURE_ID,
        BENCH_ID,
    ] {
        let asset = resolve(&catalog, id);
        assert!(!asset.parts.is_empty(), "{id} has parts");
        let mut ids = BTreeSet::new();
        let mut actor_parts = BTreeSet::new();
        for part in &asset.parts {
            assert!(
                ids.insert(part.id.clone()),
                "{id} duplicate part {}",
                part.id
            );
            assert!(
                actor_parts.insert((part.actor.clone(), part.part.clone())),
                "{id} duplicate (actor, part) {}",
                part.id
            );
            for vertex in &part.mesh.vertices {
                assert!(
                    vertex.position.iter().all(|c| c.is_finite()),
                    "{id}/{} finite vertices",
                    part.id
                );
            }
        }
        let mut anchor_ids = BTreeSet::new();
        for anchor in &asset.anchors {
            assert!(
                anchor_ids.insert(anchor.id.clone()),
                "{id} duplicate anchor {}",
                anchor.id
            );
            if let Some(owner) = &anchor.part_id {
                assert!(
                    ids.contains(owner),
                    "{id} anchor {} owner {owner}",
                    anchor.id
                );
            }
            assert!(
                anchor.position.iter().all(|c| c.0.is_finite()),
                "{id} anchor {} finite",
                anchor.id
            );
        }
    }
}

/// AC1 (station): platform, columns, tunnel, lights and
/// scale cues (bench prop, sign, door frame) all resolve
/// with inspectable dimensions and anchors.
#[test]
fn station_contains_platform_columns_tunnel_lights_and_scale_cues() {
    let asset = resolve(&catalog(), STATION_ID);
    let parts = part_ids(&asset);
    for required in [
        "platform",
        "canopy",
        "column-0",
        "column-4",
        "lamp-0",
        "lamp-5",
        "tunnel_wall_left",
        "tunnel_wall_right",
        "tunnel_lintel",
        "tunnel_mouth",
        "bench/seat",
        "bench/backrest",
        "sign_post",
        "sign_board",
        "door_jamb_left",
        "door_jamb_right",
        "door_head",
    ] {
        assert!(parts.contains(required), "station part {required}");
    }
    let anchors = anchor_names(&asset);
    for required in [
        "platform_top",
        "tunnel_mouth",
        "bench_mount",
        "sign_top",
        "door_top",
    ] {
        assert!(anchors.contains(required), "station anchor {required}");
    }
    let bench_mount = asset
        .anchors
        .iter()
        .find(|anchor| anchor.name == "bench_mount")
        .unwrap();
    assert_eq!(
        bench_mount.part_id, None,
        "compose owner anchors to the root"
    );
    let size = span(&asset);
    approx(size[0], 24.0, 0.6, "station length (platform)");
    assert!(size[1] > 3.5 && size[1] < 4.6, "station height {}", size[1]);
    assert!(size[2] > 4.0 && size[2] < 5.5, "station width {}", size[2]);
    assert!(
        asset
            .dependencies
            .iter()
            .any(|dep| dep.namespace == "bench" && dep.recipe_id == BENCH_ID),
        "station composes the bench prop"
    );
}

/// AC1 (road): lane markings, edge lines, sidewalks,
/// streetlights and the composed vehicle resolve together.
#[test]
fn road_contains_markings_and_vehicle() {
    let asset = resolve(&catalog(), ROAD_ID);
    let parts = part_ids(&asset);
    for required in [
        "roadway",
        "lane_dash-0",
        "lane_dash-11",
        "edge_line_left",
        "edge_line_right",
        "sidewalk_left",
        "sidewalk_right",
        "streetlight_post-0",
        "streetlight_head-3",
        "vehicle/body",
        "vehicle/cabin",
        "vehicle/wheel_front_left",
        "vehicle/wheel_rear_right",
    ] {
        assert!(parts.contains(required), "road part {required}");
    }
    let anchors = anchor_names(&asset);
    for required in ["road_center", "vehicle_mount", "road_start"] {
        assert!(anchors.contains(required), "road anchor {required}");
    }
    assert!(
        asset
            .dependencies
            .iter()
            .any(|dep| dep.namespace == "vehicle" && dep.recipe_id == ROAD_VEHICLE_ID),
        "road composes the road vehicle"
    );
    let size = span(&asset);
    approx(size[0], 60.0, 1.0, "road length");
    assert!(
        size[2] > 9.0 && size[2] < 11.0,
        "road+sidewalks width {}",
        size[2]
    );
}

/// AC2 (boat): hull and cabin resolve locally with named
/// mast/boom/rudder parts and inspectable dimensions.
#[test]
fn boat_contains_hull_cabin_and_named_running_parts() {
    let asset = resolve(&catalog(), BOAT_ID);
    let parts = part_ids(&asset);
    for required in [
        "hull",
        "deck",
        "keel",
        "cabin",
        "cabin_roof",
        "mast",
        "boom",
        "sail_furl",
        "rudder",
    ] {
        assert!(parts.contains(required), "boat part {required}");
    }
    let anchors = anchor_names(&asset);
    for required in ["bow", "stern", "rudder_pivot", "mast_top", "cabin_door"] {
        assert!(anchors.contains(required), "boat anchor {required}");
    }
    let rudder_pivot = asset
        .anchors
        .iter()
        .find(|anchor| anchor.name == "rudder_pivot")
        .unwrap();
    assert_eq!(rudder_pivot.part_id.as_deref(), Some("rudder"));
    let size = span(&asset);
    approx(size[0], 7.475, 0.3, "boat length incl. rudder");
    approx(size[2], 2.4, 0.15, "boat beam");
    let (_min, max) = asset_bounds(&asset).unwrap();
    approx(max[1], 5.5, 0.15, "boat mast top");
}

/// Vehicle family (train): boiler, cab and wheel rows with
/// coupler anchors.
#[test]
fn train_contains_boiler_cab_and_wheel_rows() {
    let asset = resolve(&catalog(), TRAIN_ID);
    let parts = part_ids(&asset);
    for required in [
        "frame",
        "boiler",
        "smokebox",
        "chimney",
        "chimney_lip",
        "steam_dome",
        "cab",
        "cab_roof",
        "cowcatcher",
        "wheel_left-0",
        "wheel_left-2",
        "wheel_right-1",
    ] {
        assert!(parts.contains(required), "train part {required}");
    }
    let anchors = anchor_names(&asset);
    for required in ["coupler_front", "coupler_rear", "boiler_axis"] {
        assert!(anchors.contains(required), "train anchor {required}");
    }
    let size = span(&asset);
    assert!(size[0] > 11.0 && size[0] < 14.0, "train length {}", size[0]);
}

/// AC2 (creature): eyes, jaw and repeated teeth (upper and
/// lower rows), fins and a two-segment tail resolve with
/// rig-ready pivot anchors owned by their parts.
#[test]
fn creature_contains_eyes_jaw_teeth_fins_and_tail_pivots() {
    let asset = resolve(&catalog(), SEA_CREATURE_ID);
    let parts = part_ids(&asset);
    for required in [
        "body",
        "head",
        "eye_left",
        "eye_right",
        "jaw",
        "upper_tooth-0",
        "upper_tooth-7",
        "lower_tooth-0",
        "lower_tooth-7",
        "fin_left",
        "fin_right",
        "dorsal_fin",
        "tail_1",
        "tail_2",
        "fluke_left",
        "fluke_right",
    ] {
        assert!(parts.contains(required), "creature part {required}");
    }
    let teeth = parts
        .iter()
        .filter(|id| id.starts_with("upper_tooth-"))
        .count();
    assert_eq!(teeth, 8, "eight repeated upper teeth");
    let anchors = anchor_names(&asset);
    for required in [
        "head",
        "jaw_pivot",
        "eye_left",
        "eye_right",
        "fin_left_pivot",
        "fin_right_pivot",
        "tail_pivot_1",
        "tail_pivot_2",
        "dorsal_fin",
    ] {
        assert!(anchors.contains(required), "creature anchor {required}");
    }
    for (name, owner) in [
        ("jaw_pivot", "jaw"),
        ("tail_pivot_1", "tail_1"),
        ("tail_pivot_2", "tail_2"),
        ("fin_left_pivot", "fin_left"),
        ("fin_right_pivot", "fin_right"),
        ("eye_left", "eye_left"),
    ] {
        let anchor = asset.anchors.iter().find(|a| a.name == name).unwrap();
        assert_eq!(anchor.part_id.as_deref(), Some(owner), "{name} owner");
    }
    let size = span(&asset);
    assert!(
        size[0] > 7.0 && size[0] < 8.4,
        "creature length {}",
        size[0]
    );
}

/// Typed defaults agree with the recipe defaults: resolving
/// through each `*Params` default yields the same dimensions
/// (within float derivation tolerance) as the bare default
/// invocation, so the ergonomic layer cannot drift silently.
#[test]
fn typed_defaults_match_recipe_defaults() {
    let catalog = catalog();
    let cases: Vec<(&str, Invocation)> = vec![
        (STATION_ID, StationParams::default().invocation(0).unwrap()),
        (ROAD_ID, RoadParams::default().invocation(0).unwrap()),
        (
            ROAD_VEHICLE_ID,
            RoadVehicleParams::default().invocation(0).unwrap(),
        ),
        (BOAT_ID, BoatParams::default().invocation(0).unwrap()),
        (TRAIN_ID, TrainParams::default().invocation(0).unwrap()),
        (
            SEA_CREATURE_ID,
            SeaCreatureParams::default().invocation(0).unwrap(),
        ),
        (BENCH_ID, BenchParams::default().invocation(0).unwrap()),
    ];
    for (id, invocation) in cases {
        let typed = catalog
            .resolve(id, &invocation, &Budget::default())
            .unwrap_or_else(|error| panic!("{id} typed defaults resolve: {error}"));
        let bare = resolve(&catalog, id);
        assert_eq!(typed.parts.len(), bare.parts.len(), "{id} part count");
        assert_eq!(typed.anchors.len(), bare.anchors.len(), "{id} anchor count");
        let (typed_size, bare_size) = (span(&typed), span(&bare));
        for axis in 0..3 {
            approx(
                typed_size[axis],
                bare_size[axis],
                0.05,
                &format!("{id} span[{axis}]"),
            );
        }
    }
}

/// Dimensions are inspectable and follow the typed totals:
/// a longer boat, platform or creature measures longer.
#[test]
fn dimensions_follow_typed_totals() {
    let catalog = catalog();
    let boat = BoatParams {
        length: Meter(10.0),
        beam: Meter(3.0),
        ..BoatParams::default()
    };
    let asset = catalog
        .resolve(BOAT_ID, &boat.invocation(1).unwrap(), &Budget::default())
        .unwrap();
    approx(span(&asset)[0], 10.475, 0.35, "10 m boat incl. rudder");
    approx(span(&asset)[2], 3.0, 0.15, "3 m beam");

    let station = StationParams {
        platform_length: Meter(40.0),
        column_count: 7,
        ..StationParams::default()
    };
    let asset = catalog
        .resolve(
            STATION_ID,
            &station.invocation(1).unwrap(),
            &Budget::default(),
        )
        .unwrap();
    approx(span(&asset)[0], 40.0, 0.6, "40 m platform");

    let default_creature = span(&resolve(&catalog, SEA_CREATURE_ID))[0];
    let creature = SeaCreatureParams {
        body_length: Meter(6.0),
        body_height: Meter(2.2),
        ..SeaCreatureParams::default()
    };
    let asset = catalog
        .resolve(
            SEA_CREATURE_ID,
            &creature.invocation(1).unwrap(),
            &Budget::default(),
        )
        .unwrap();
    assert!(
        span(&asset)[0] > default_creature + 1.0,
        "larger creature measures longer: {} vs {default_creature}",
        span(&asset)[0]
    );
}

/// Bad proportions are rejected by the typed layer before
/// any geometry exists, and bad recipe invocations (wrong
/// unit, out of range, unknown name, unknown recipe) are
/// rejected by the resolver with stable codes.
#[test]
fn bad_parameters_are_rejected() {
    let too_many_columns = StationParams {
        column_count: 12,
        ..StationParams::default()
    };
    assert_eq!(
        too_many_columns.invocation(0).unwrap_err().code,
        INVALID_PARAMETER
    );
    let wide_boat = BoatParams {
        beam: Meter(5.0),
        ..BoatParams::default()
    };
    assert_eq!(wide_boat.invocation(0).unwrap_err().code, INVALID_PARAMETER);
    let off_lane = RoadParams {
        vehicle_z: Meter(-3.4),
        ..RoadParams::default()
    };
    assert_eq!(off_lane.invocation(0).unwrap_err().code, INVALID_PARAMETER);
    let long_teeth = SeaCreatureParams {
        tooth_count: 16,
        tooth_spacing: Meter(0.3),
        ..SeaCreatureParams::default()
    };
    assert_eq!(
        long_teeth.invocation(0).unwrap_err().code,
        INVALID_PARAMETER
    );
    let long_boiler = TrainParams {
        boiler_length: Meter(9.0),
        ..TrainParams::default()
    };
    assert_eq!(
        long_boiler.invocation(0).unwrap_err().code,
        INVALID_PARAMETER
    );
    let tiny_bench = BenchParams {
        length: Meter(0.3),
        ..BenchParams::default()
    };
    assert_eq!(
        tiny_bench.invocation(0).unwrap_err().code,
        INVALID_PARAMETER
    );

    let catalog = catalog();
    let mut wrong_unit = Invocation::default();
    wrong_unit
        .parameters
        .insert("hull_depth".to_string(), ParamValue::Scalar(1.0));
    assert_eq!(
        catalog
            .resolve(BOAT_ID, &wrong_unit, &Budget::default())
            .unwrap_err()
            .code,
        INVALID_PARAMETER
    );
    let mut out_of_range = Invocation::default();
    out_of_range
        .parameters
        .insert("hull_depth".to_string(), ParamValue::Length(Meter(99.0)));
    assert_eq!(
        catalog
            .resolve(BOAT_ID, &out_of_range, &Budget::default())
            .unwrap_err()
            .code,
        INVALID_PARAMETER
    );
    let mut unknown_param = Invocation::default();
    unknown_param
        .parameters
        .insert("warp".to_string(), ParamValue::Length(Meter(1.0)));
    assert_eq!(
        catalog
            .resolve(BOAT_ID, &unknown_param, &Budget::default())
            .unwrap_err()
            .code,
        INVALID_PARAMETER
    );
    assert_eq!(
        catalog
            .resolve("ghost", &Invocation::default(), &Budget::default())
            .unwrap_err()
            .code,
        UNKNOWN_RECIPE
    );
}

/// AC3 (budgets): every family resolves inside the default
/// SAI-069 budgets, a starved budget rejects with the total
/// budget code, and a cancelled operation context aborts.
#[test]
fn geometry_budgets_are_enforced() {
    let catalog = catalog();
    for id in [
        STATION_ID,
        ROAD_ID,
        BOAT_ID,
        TRAIN_ID,
        ROAD_VEHICLE_ID,
        SEA_CREATURE_ID,
        BENCH_ID,
    ] {
        let asset = resolve(&catalog, id);
        let total: usize = asset.parts.iter().map(|part| part.mesh.triangles()).sum();
        assert!(total > 0, "{id} generates triangles");
        assert!(
            total <= DEFAULT_MAX_TOTAL_TRIANGLES as usize,
            "{id} total {total} within default total budget"
        );
        for part in &asset.parts {
            assert!(
                part.mesh.triangles() <= Budget::default().max_triangles as usize,
                "{id}/{} within per-mesh budget",
                part.id
            );
        }
    }
    let starved = Budget {
        max_triangles: Budget::default().max_triangles,
        max_vertices: Budget::default().max_vertices,
        max_total_triangles: 10,
    };
    assert_eq!(
        catalog
            .resolve(BOAT_ID, &Invocation::default(), &starved)
            .unwrap_err()
            .code,
        saiakera::geometry::TOTAL_BUDGET_EXCEEDED
    );
    let token = CancellationToken::new();
    token.cancel();
    let ctx = OperationContext::with_token(token, 1_000_000);
    assert_eq!(
        catalog
            .resolve_with_context(BOAT_ID, &Invocation::default(), &Budget::default(), &ctx)
            .unwrap_err()
            .code,
        saiakera::operation::OPERATION_CANCELLED
    );
}

fn temp_root(name: &str) -> PathBuf {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let base = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("target"));
    let dir = base.join(format!(
        "test-sai074-world-{name}-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct Cleanup(PathBuf);
impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Catalog integration (SAI-060/071): the standard recipes
/// embed unchanged into the cinematic catalog `recipes`
/// map and round-trip; a legacy catalog without the key
/// keeps its original key set; and the SAI-060 folder
/// resolver loads the same document under its `recipes/`
/// kind and resolves it.
#[test]
fn catalog_integration_round_trip_and_folder_kind() {
    let loaded = catalog();
    let mut cinematic = Catalog {
        version: 1,
        ..Catalog::default()
    };
    for (id, definition) in loaded.recipes() {
        cinematic.recipes.insert(id.clone(), definition.clone());
    }
    cinematic.validate().unwrap();
    let written = serde_json::to_string(&cinematic).unwrap();
    assert!(written.contains("\"recipes\""));
    let reread: Catalog = serde_json::from_str(&written).unwrap();
    assert_eq!(reread.recipes, cinematic.recipes);
    let view = RecipeCatalog::from_catalog(&reread);
    assert_eq!(view.len(), 7);
    resolve(&view, STATION_ID);
    resolve(&view, SEA_CREATURE_ID);

    let legacy = r#"{"version":1,"characters":{},"props":{}}"#;
    let legacy_catalog: Catalog = serde_json::from_str(legacy).unwrap();
    let rewritten = serde_json::to_string(&legacy_catalog).unwrap();
    assert!(!rewritten.contains("recipes"), "{rewritten}");
    assert!(legacy_catalog.recipes.is_empty());

    let base = temp_root("folder-kind");
    let _cleanup = Cleanup(base.clone());
    let root = base.join("catalog");
    let recipes_dir = root.join("recipes");
    std::fs::create_dir_all(&recipes_dir).unwrap();
    let boat_bytes = std::fs::read(standard_root().join("vehicles/boat.json")).unwrap();
    std::fs::write(recipes_dir.join("boat.json"), &boat_bytes).unwrap();
    let folder = FolderCatalogResolver::new(&root)
        .load(&OperationContext::unlimited())
        .unwrap();
    assert_eq!(folder.recipes.len(), 1);
    let view = RecipeCatalog::from_catalog(&folder);
    resolve(&view, BOAT_ID);
}

/// Loader strictness: an unexpected entry in a standard
/// family folder rejects the load, naming the entry.
#[test]
fn standard_loader_rejects_unexpected_entry() {
    let base = temp_root("unexpected");
    let _cleanup = Cleanup(base.clone());
    let root = base.join("standard");
    let vehicles = root.join("vehicles");
    std::fs::create_dir_all(&vehicles).unwrap();
    std::fs::write(vehicles.join("notes.txt"), "not a recipe").unwrap();
    let error = load_standard_catalog(&root, &OperationContext::unlimited()).unwrap_err();
    assert_eq!(error.code, saiakera::procedural::INVALID_RECIPE, "{error}");
    assert!(
        error.message.contains("unexpected catalog entry"),
        "{error}"
    );
}
