//! The recipe catalog (SAI-071): registration and resolution
//! over the reusable catalog's `recipes` map.
//!
//! [`RecipeCatalog`] wraps the same `BTreeMap<String, RecipeDef>`
//! the cinematic [`Catalog`](crate::cinematic_composition::Catalog)
//! carries, with duplicate-safe registration (a second claim on
//! an id is rejected, never an override) and exact-id lookups:
//! unknown ids are explicit rejections, and because ids are map
//! keys there is no ambiguity left to guess at. Resolution
//! delegates to [`super::resolve`] without mutating any shared
//! definition.

use super::resolve::{RecipeFingerprint, ResolvedAsset, resolve_with_context};
use super::schema::{DUPLICATE_ID, Invocation, ProceduralError, RecipeDef};
use crate::cinematic_composition::{Catalog, valid_catalog_id};
use crate::geometry::Budget;
use crate::operation::OperationContext;
use std::collections::BTreeMap;

/// A validated set of recipe definitions by catalog id.
#[derive(Clone, Debug, Default)]
pub struct RecipeCatalog {
    recipes: BTreeMap<String, RecipeDef>,
}

impl RecipeCatalog {
    /// An empty catalog.
    pub fn new() -> Self {
        Self::default()
    }

    /// Builds a catalog from a cinematic catalog's `recipes`
    /// map (cloned; the source catalog is not retained).
    pub fn from_catalog(catalog: &Catalog) -> Self {
        Self {
            recipes: catalog.recipes.clone(),
        }
    }

    /// The underlying id-to-definition map.
    pub fn recipes(&self) -> &BTreeMap<String, RecipeDef> {
        &self.recipes
    }

    /// Number of declared recipes.
    pub fn len(&self) -> usize {
        self.recipes.len()
    }

    /// Whether the catalog declares nothing.
    pub fn is_empty(&self) -> bool {
        self.recipes.is_empty()
    }

    /// The definition registered under `id`, when present.
    pub fn get(&self, id: &str) -> Option<&RecipeDef> {
        self.recipes.get(id)
    }

    /// Registers `definition` under `id` after validating both.
    /// A duplicate id is rejected with [`DUPLICATE_ID`]: no
    /// silent override, whichever side would have won.
    pub fn register(
        &mut self,
        id: impl Into<String>,
        definition: RecipeDef,
    ) -> Result<(), ProceduralError> {
        let id = id.into();
        if !valid_catalog_id(&id) {
            return Err(ProceduralError::at(
                super::schema::INVALID_RECIPE,
                format!("recipe id `{id}` is not a valid identifier"),
                "id",
            ));
        }
        definition.validate(&id)?;
        if self.recipes.contains_key(&id) {
            return Err(ProceduralError::new(
                DUPLICATE_ID,
                format!("duplicate recipe definition: {id}"),
            ));
        }
        self.recipes.insert(id, definition);
        Ok(())
    }

    /// Validates every registered definition (registration
    /// already did; this re-checks maps built by hand).
    pub fn validate(&self) -> Result<(), ProceduralError> {
        for (id, definition) in &self.recipes {
            if !valid_catalog_id(id) {
                return Err(ProceduralError::at(
                    super::schema::INVALID_RECIPE,
                    format!("recipe id `{id}` is not a valid identifier"),
                    "id",
                ));
            }
            definition.validate(id)?;
        }
        Ok(())
    }

    /// Fingerprint of one invocation, without geometry.
    pub fn fingerprint(
        &self,
        id: &str,
        invocation: &Invocation,
        generator_version: u32,
    ) -> Result<RecipeFingerprint, ProceduralError> {
        super::resolve::recipe_fingerprint(&self.recipes, id, invocation, generator_version)
    }

    /// Resolves one invocation of `id` under `budget` and `ctx`.
    /// Unknown ids are rejected with `unknown_recipe`; the
    /// shared definitions are only read, never mutated.
    pub fn resolve_with_context(
        &self,
        id: &str,
        invocation: &Invocation,
        budget: &Budget,
        ctx: &OperationContext,
    ) -> Result<ResolvedAsset, ProceduralError> {
        resolve_with_context(&self.recipes, id, invocation, budget, ctx)
    }

    /// Resolves with an unlimited operation context.
    pub fn resolve(
        &self,
        id: &str,
        invocation: &Invocation,
        budget: &Budget,
    ) -> Result<ResolvedAsset, ProceduralError> {
        self.resolve_with_context(id, invocation, budget, &OperationContext::unlimited())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cinematic_catalog::{FolderCatalogResolver, merge_catalogs};
    use crate::cinematic_composition::INVALID_CATALOG;
    use crate::procedural::schema::{
        DUPLICATE_ID, LengthExpr, ParamDef, ParamKind, ParamValue, PlacementSpec, RecipeOp,
        ShapeTemplate, UNKNOWN_RECIPE,
    };
    use crate::scene::Meter;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn simple_recipe(description: &str) -> RecipeDef {
        RecipeDef {
            version: 1,
            description: description.to_string(),
            provenance: String::new(),
            actor: None,
            parameters: vec![ParamDef {
                name: "height".to_string(),
                kind: ParamKind::Length {
                    min: Meter(0.5),
                    max: Meter(4.0),
                },
                default: Some(ParamValue::Length(Meter(1.2))),
            }],
            parts: vec![RecipeOp::Shape {
                part: "post".to_string(),
                template: ShapeTemplate::Cylinder {
                    radius: LengthExpr::Literal(Meter(0.3)),
                    height: LengthExpr::Param("height".to_string()),
                    segments: super::super::schema::CountExpr::Literal(16),
                },
                placement: PlacementSpec::default(),
            }],
            anchors: Vec::new(),
        }
    }

    /// AC (catalog): a second registration under the same id is
    /// rejected and the first definition survives intact.
    #[test]
    fn duplicate_registration_is_rejected_and_preserves_first() {
        let mut catalog = RecipeCatalog::new();
        catalog.register("bollard", simple_recipe("first")).unwrap();
        let error = catalog
            .register("bollard", simple_recipe("second"))
            .unwrap_err();
        assert_eq!(error.code, DUPLICATE_ID, "{error}");
        assert_eq!(catalog.get("bollard").unwrap().description, "first");
        assert_eq!(catalog.len(), 1);
    }

    /// AC (catalog): resolving an undeclared id is an explicit
    /// missing reference.
    #[test]
    fn unknown_recipe_resolution_is_rejected() {
        let catalog = RecipeCatalog::new();
        let error = catalog
            .resolve("ghost", &Invocation::default(), &Budget::default())
            .unwrap_err();
        assert_eq!(error.code, UNKNOWN_RECIPE, "{error}");
    }

    /// AC3: local overrides never mutate the shared definition,
    /// and the default invocation keeps its fingerprint after
    /// an overridden resolution ran through the same catalog.
    #[test]
    fn local_overrides_do_not_mutate_shared_definitions() {
        let mut catalog = RecipeCatalog::new();
        catalog
            .register("bollard", simple_recipe("shared"))
            .unwrap();
        let before = serde_json::to_vec(catalog.get("bollard").unwrap()).unwrap();
        let default_fingerprint = super::super::resolve::recipe_fingerprint(
            catalog.recipes(),
            "bollard",
            &Invocation::default(),
            super::super::resolve::GENERATOR_VERSION,
        )
        .unwrap();

        let mut overridden = Invocation::default();
        overridden
            .parameters
            .insert("height".to_string(), ParamValue::Length(Meter(2.5)));
        let asset = catalog
            .resolve("bollard", &overridden, &Budget::default())
            .unwrap();
        assert_ne!(asset.fingerprint, default_fingerprint);

        let after = serde_json::to_vec(catalog.get("bollard").unwrap()).unwrap();
        assert_eq!(before, after, "the shared definition must be untouched");
        let again = super::super::resolve::recipe_fingerprint(
            catalog.recipes(),
            "bollard",
            &Invocation::default(),
            super::super::resolve::GENERATOR_VERSION,
        )
        .unwrap();
        assert_eq!(again, default_fingerprint);
    }

    /// AC (catalog integration): recipes round-trip through the
    /// cinematic catalog document, and a legacy document
    /// without the key keeps its original key set.
    #[test]
    fn recipes_round_trip_through_cinematic_catalog() {
        let mut catalog = Catalog {
            version: 1,
            ..Catalog::default()
        };
        catalog
            .recipes
            .insert("bollard".to_string(), simple_recipe("round trip"));
        catalog.validate().unwrap();
        let written = serde_json::to_string(&catalog).unwrap();
        assert!(written.contains("\"recipes\""), "{written}");
        let reread: Catalog = serde_json::from_str(&written).unwrap();
        assert_eq!(reread.recipes, catalog.recipes);
        reread.validate().unwrap();

        let legacy = r#"{"version":1,"characters":{},"props":{}}"#;
        let legacy_catalog: Catalog = serde_json::from_str(legacy).unwrap();
        let rewritten = serde_json::to_string(&legacy_catalog).unwrap();
        assert!(!rewritten.contains("recipes"), "{rewritten}");
        assert!(legacy_catalog.recipes.is_empty());
    }

    fn temp_root(name: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let base = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("target"));
        let dir = base.join(format!(
            "test-sai071-catalog-{name}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    struct Cleanup(PathBuf);

    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// AC (catalog integration): the folder layout loads a
    /// `recipes/` kind like every other kind, and the loaded
    /// recipes resolve through the catalog view.
    #[test]
    fn folder_catalog_loads_recipes_kind() {
        let base = temp_root("load-recipes");
        let _cleanup = Cleanup(base.clone());
        let root = base.join("catalog");
        let recipes_dir = root.join("recipes");
        fs::create_dir_all(&recipes_dir).unwrap();
        fs::write(
            recipes_dir.join("bollard.json"),
            serde_json::to_string_pretty(&simple_recipe("folder bollard")).unwrap(),
        )
        .unwrap();
        let catalog = FolderCatalogResolver::new(&root)
            .load(&OperationContext::unlimited())
            .unwrap();
        assert_eq!(catalog.recipes.len(), 1);
        let view = RecipeCatalog::from_catalog(&catalog);
        let asset = view
            .resolve("bollard", &Invocation::default(), &Budget::default())
            .unwrap();
        assert_eq!(asset.parts.len(), 1);
        assert_eq!(asset.parts[0].id, "post");
    }

    /// AC (catalog integration): an unexpected entry in
    /// `recipes/` rejects the folder load like any other kind.
    #[test]
    fn folder_catalog_rejects_unexpected_recipe_entry() {
        let base = temp_root("unexpected-recipe");
        let _cleanup = Cleanup(base.clone());
        let root = base.join("catalog");
        let recipes_dir = root.join("recipes");
        fs::create_dir_all(&recipes_dir).unwrap();
        fs::write(recipes_dir.join("notes.txt"), "not a recipe").unwrap();
        let error = FolderCatalogResolver::new(&root)
            .load(&OperationContext::unlimited())
            .unwrap_err();
        assert_eq!(error.code, INVALID_CATALOG, "{error}");
        assert!(
            error.message.contains("unexpected catalog entry"),
            "{error}"
        );
    }

    /// AC (catalog integration): merging catalogs that both
    /// declare a recipe id is a duplicate, never an override.
    #[test]
    fn merge_catalogs_duplicate_recipe_is_rejected() {
        let mut base = Catalog {
            version: 1,
            ..Catalog::default()
        };
        base.recipes
            .insert("bollard".to_string(), simple_recipe("base"));
        let mut overlay = Catalog {
            version: 1,
            ..Catalog::default()
        };
        overlay
            .recipes
            .insert("bollard".to_string(), simple_recipe("overlay"));
        let error = merge_catalogs(base, overlay).unwrap_err();
        assert_eq!(
            error.code,
            crate::cinematic_composition::DUPLICATE_ID,
            "{error}"
        );
    }
}
