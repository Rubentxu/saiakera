//! SAI-060 public surface exercised from outside the crate: a
//! consumer builds no JSON by hand — it loads the legacy v1
//! catalog and composition through the typed loaders, composes
//! through the pure API, and resolves folder references through
//! the deterministic resolver.

use saiakera::cinematic_catalog::{CatalogKind, FolderCatalogResolver, catalog_file_path};
use saiakera::cinematic_composition::{
    Catalog, compose, compose_with_context, load_catalog, load_composition, parse_document,
};
use saiakera::modules::rehearsal::Rehearsal;
use saiakera::operation::OperationContext;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

fn example(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(relative)
}

fn canonical(value: Value) -> Value {
    let typed: Rehearsal = serde_json::from_value(value).unwrap();
    typed.validate().unwrap();
    serde_json::to_value(typed).unwrap()
}

#[test]
fn public_api_compiles_legacy_station_in_declaration_order() {
    let ctx = OperationContext::with_default_budget();
    let catalog = load_catalog(&example("docs/examples/action-cinema/project.json"), &ctx).unwrap();
    let composition = load_composition(
        &example("docs/examples/action-cinema/04-station-duel/solution.composition.json"),
        &ctx,
    )
    .unwrap();
    let compiled = compose_with_context(&catalog, &composition, &ctx).unwrap();
    let typed: Rehearsal = serde_json::from_value(compiled.clone()).unwrap();
    typed.validate().unwrap();
    let ids: Vec<&str> = typed
        .scene
        .instances
        .iter()
        .map(|instance| instance.id.as_str())
        .collect();
    assert_eq!(ids, ["traveller", "rival", "column"]);
    let original: Value = serde_json::from_slice(
        &fs::read(example(
            "docs/examples/action-cinema/04-station-duel/solution.json",
        ))
        .unwrap(),
    )
    .unwrap();
    let expected = canonical(original);
    assert_eq!(canonical(compiled), expected);
    // The plain entry point delegates with an unlimited context.
    assert_eq!(
        canonical(compose(&catalog, &composition).unwrap()),
        expected
    );
}

#[test]
fn public_loaders_reject_duplicate_keys_before_typing() {
    let error =
        parse_document::<Catalog>(br#"{"version":1,"version":1,"characters":{}}"#).unwrap_err();
    assert_eq!(error.code, "duplicate_key");
    assert!(error.message.contains("duplicate key: version"));
}

#[test]
fn public_resolver_maps_references_into_the_folder() {
    let root = Path::new("catalog-root");
    let path = catalog_file_path(root, CatalogKind::CameraRig, "station-solution-A").unwrap();
    assert_eq!(path, root.join("cameras/station-solution-A.json"));
    let resolver = FolderCatalogResolver::new(root);
    assert_eq!(
        resolver.resolve(CatalogKind::Prop, "column").unwrap(),
        root.join("props/column.json")
    );
    let error = resolver
        .resolve(CatalogKind::Character, "../secret")
        .unwrap_err();
    assert_eq!(error.code, "path_out_of_scope");
}
