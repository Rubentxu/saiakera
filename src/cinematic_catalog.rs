//! Optional local folder layout for the cinematic catalog
//! (SAI-060): a deterministic resolver from typed references to
//! files on disk. No registry, database or DSL is introduced —
//! the folder is the catalog, laid out by kind:
//!
//! ```text
//! <root>/
//!   characters/<id>.json    one CharacterDef
//!   props/<id>.json         one PropDef
//!   vehicles/<id>.json      one VehicleDef
//!   environments/<id>.json  one EnvironmentDef
//!   cameras/<id>.json       one CameraRigDef (camera wire shape)
//!   actions/<id>.json       one ActionDef
//!   recipes/<id>.json       one procedural RecipeDef (SAI-071)
//! ```
//!
//! Every kind directory is optional: a missing directory is an
//! empty catalog of that kind. A present directory may contain
//! only `<valid-id>.json` regular files; anything else is
//! rejected, so the layout a folder presents is exactly the
//! layout that was declared. Resolution validates the reference
//! id before joining any path (valid ids contain no separators
//! or dots), and loading additionally canonicalizes every entry
//! and requires it under the canonical root, so a symlink cannot
//! smuggle a definition from outside the folder. Loading order
//! is sorted by file name and charged to the shared
//! [`OperationContext`] (SAI-048), one unit per file.
use crate::cinematic_composition::{
    ActionDef, CameraRigDef, Catalog, CharacterDef, CompositionError, DUPLICATE_ID, EnvironmentDef,
    INVALID_CATALOG, PATH_OUT_OF_SCOPE, PropDef, VehicleDef, parse_document, read_document_bytes,
    valid_catalog_id,
};
use crate::operation::OperationContext;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// One catalog kind: a definition family plus its folder name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CatalogKind {
    /// Character definitions under `characters/`.
    Character,
    /// Prop definitions under `props/`.
    Prop,
    /// Vehicle definitions under `vehicles/`.
    Vehicle,
    /// Environment definitions under `environments/`.
    Environment,
    /// Camera rig definitions under `cameras/`.
    CameraRig,
    /// Action definitions under `actions/`.
    Action,
    /// Procedural recipe definitions under `recipes/` (SAI-071).
    Recipe,
}

impl CatalogKind {
    /// Every kind, in deterministic loading order.
    pub const ALL: [CatalogKind; 7] = [
        CatalogKind::Character,
        CatalogKind::Prop,
        CatalogKind::Vehicle,
        CatalogKind::Environment,
        CatalogKind::CameraRig,
        CatalogKind::Action,
        CatalogKind::Recipe,
    ];

    /// Folder name of this kind inside the catalog root.
    pub fn subdir(self) -> &'static str {
        match self {
            CatalogKind::Character => "characters",
            CatalogKind::Prop => "props",
            CatalogKind::Vehicle => "vehicles",
            CatalogKind::Environment => "environments",
            CatalogKind::CameraRig => "cameras",
            CatalogKind::Action => "actions",
            CatalogKind::Recipe => "recipes",
        }
    }

    /// Singular concept name used in diagnostics.
    pub fn singular(self) -> &'static str {
        match self {
            CatalogKind::Character => "character",
            CatalogKind::Prop => "prop",
            CatalogKind::Vehicle => "vehicle",
            CatalogKind::Environment => "environment",
            CatalogKind::CameraRig => "camera",
            CatalogKind::Action => "action",
            CatalogKind::Recipe => "recipe",
        }
    }
}

fn out_of_scope(kind: CatalogKind, id: &str) -> CompositionError {
    CompositionError {
        code: PATH_OUT_OF_SCOPE,
        message: format!("catalog reference out of scope: {} {id}", kind.singular()),
    }
}

/// The deterministic resolver: maps a typed catalog reference
/// (`kind`, `id`) to its file under `root`, purely lexically.
/// An id that is not a valid catalog identifier — empty, or
/// carrying separators or dots such as `../secret` — is rejected
/// before any path is built, and the joined path must remain
/// under `root` component-wise.
pub fn catalog_file_path(
    root: &Path,
    kind: CatalogKind,
    id: &str,
) -> Result<PathBuf, CompositionError> {
    if !valid_catalog_id(id) {
        return Err(out_of_scope(kind, id));
    }
    let path = root.join(kind.subdir()).join(format!("{id}.json"));
    if !path.starts_with(root) {
        return Err(out_of_scope(kind, id));
    }
    Ok(path)
}

/// Resolves references to files under one catalog folder and
/// loads whole catalogs from it. See the module docs for the
/// layout and the containment rules.
#[derive(Clone, Debug)]
pub struct FolderCatalogResolver {
    root: PathBuf,
}

impl FolderCatalogResolver {
    /// A resolver rooted at `root` (read only; nothing is
    /// created, registered or cached).
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// The catalog folder this resolver reads from.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Maps one reference to its file; see [`catalog_file_path`].
    pub fn resolve(&self, kind: CatalogKind, id: &str) -> Result<PathBuf, CompositionError> {
        catalog_file_path(&self.root, kind, id)
    }

    /// Loads the whole folder layout as a validated [`Catalog`],
    /// charging one operation unit per file read.
    pub fn load(&self, ctx: &OperationContext) -> Result<Catalog, CompositionError> {
        load_folder_catalog(&self.root, ctx)
    }
}

fn invalid_catalog(message: String) -> CompositionError {
    CompositionError {
        code: INVALID_CATALOG,
        message,
    }
}

fn recode_catalog(error: CompositionError) -> CompositionError {
    if error.code == crate::cinematic_composition::INVALID_COMPOSITION {
        CompositionError {
            code: INVALID_CATALOG,
            message: error.message,
        }
    } else {
        error
    }
}

/// The id a catalog file declares, from its `<id>.json` name.
/// Anything else present in a kind directory is an unexpected
/// entry: the folder must present exactly the declared layout.
fn catalog_entry_id(kind: CatalogKind, path: &Path) -> Result<String, CompositionError> {
    let unexpected = |name: &str| {
        invalid_catalog(format!(
            "unexpected catalog entry in {}: {name}",
            kind.subdir()
        ))
    };
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| unexpected(""))?;
    let id = name.strip_suffix(".json").ok_or_else(|| unexpected(name))?;
    if !valid_catalog_id(id) {
        return Err(unexpected(name));
    }
    Ok(id.to_owned())
}

fn insert_definition<V>(
    kind: CatalogKind,
    map: &mut BTreeMap<String, V>,
    id: String,
    definition: V,
) -> Result<(), CompositionError> {
    if map.insert(id.clone(), definition).is_some() {
        return Err(CompositionError {
            code: DUPLICATE_ID,
            message: format!("duplicate {} definition: {id}", kind.singular()),
        });
    }
    Ok(())
}

/// Loads the folder layout under `root` as one validated
/// [`Catalog`] (version 1). Missing kind directories are empty;
/// a missing or non-directory root, an unexpected entry, a
/// symlink escaping the root, or an unreadable definition file
/// rejects the load. Files are read in sorted name order, each
/// bounded at the document cap and charged to `ctx` before
/// reading, so cancellation or budget exhaustion aborts the
/// load with no partial catalog.
pub fn load_folder_catalog(
    root: &Path,
    ctx: &OperationContext,
) -> Result<Catalog, CompositionError> {
    ctx.check()?;
    let root_meta = fs::metadata(root).map_err(|_| {
        invalid_catalog(format!("catalog folder does not exist: {}", root.display()))
    })?;
    if !root_meta.is_dir() {
        return Err(invalid_catalog(format!(
            "catalog folder is not a directory: {}",
            root.display()
        )));
    }
    let canonical_root = fs::canonicalize(root)?;
    let mut catalog = Catalog {
        version: 1,
        ..Catalog::default()
    };
    for kind in CatalogKind::ALL {
        let dir = root.join(kind.subdir());
        match fs::symlink_metadata(&dir) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        }
        if !fs::metadata(&dir)?.is_dir() {
            return Err(invalid_catalog(format!(
                "catalog {} is not a directory: {}",
                kind.subdir(),
                dir.display()
            )));
        }
        let canonical_dir = fs::canonicalize(&dir)?;
        if !canonical_dir.starts_with(&canonical_root) {
            return Err(CompositionError {
                code: PATH_OUT_OF_SCOPE,
                message: format!("catalog directory escapes the folder: {}", dir.display()),
            });
        }
        let mut entries: Vec<PathBuf> = Vec::new();
        for entry in fs::read_dir(&dir)? {
            entries.push(entry?.path());
        }
        entries.sort();
        for path in entries {
            ctx.charge(1)?;
            let id = catalog_entry_id(kind, &path)?;
            let canonical = fs::canonicalize(&path)?;
            if !canonical.starts_with(&canonical_root) {
                return Err(CompositionError {
                    code: PATH_OUT_OF_SCOPE,
                    message: format!("catalog file escapes the folder: {}", path.display()),
                });
            }
            if !path.is_file() {
                return Err(invalid_catalog(format!(
                    "catalog entry is not a file: {}",
                    path.display()
                )));
            }
            let bytes = read_document_bytes(&path)?;
            match kind {
                CatalogKind::Character => {
                    let definition: CharacterDef =
                        parse_document(&bytes).map_err(recode_catalog)?;
                    insert_definition(kind, &mut catalog.characters, id, definition)?;
                }
                CatalogKind::Prop => {
                    let definition: PropDef = parse_document(&bytes).map_err(recode_catalog)?;
                    insert_definition(kind, &mut catalog.props, id, definition)?;
                }
                CatalogKind::Vehicle => {
                    let definition: VehicleDef = parse_document(&bytes).map_err(recode_catalog)?;
                    insert_definition(kind, &mut catalog.vehicles, id, definition)?;
                }
                CatalogKind::Environment => {
                    let definition: EnvironmentDef =
                        parse_document(&bytes).map_err(recode_catalog)?;
                    insert_definition(kind, &mut catalog.environments, id, definition)?;
                }
                CatalogKind::CameraRig => {
                    let definition: CameraRigDef =
                        parse_document(&bytes).map_err(recode_catalog)?;
                    insert_definition(kind, &mut catalog.cameras, id, definition)?;
                }
                CatalogKind::Action => {
                    let definition: ActionDef = parse_document(&bytes).map_err(recode_catalog)?;
                    insert_definition(kind, &mut catalog.actions, id, definition)?;
                }
                CatalogKind::Recipe => {
                    let definition: crate::procedural::RecipeDef =
                        parse_document(&bytes).map_err(recode_catalog)?;
                    insert_definition(kind, &mut catalog.recipes, id, definition)?;
                }
            }
        }
    }
    catalog.validate()?;
    Ok(catalog)
}

fn merge_map<V>(
    kind: CatalogKind,
    base: &mut BTreeMap<String, V>,
    overlay: BTreeMap<String, V>,
) -> Result<(), CompositionError> {
    for id in overlay.keys() {
        if base.contains_key(id) {
            return Err(CompositionError {
                code: DUPLICATE_ID,
                message: format!("catalog merge duplicates {} {id}", kind.singular()),
            });
        }
    }
    base.extend(overlay);
    Ok(())
}

/// Merges two validated catalogs (for example an inline manifest
/// with a folder catalog). An id declared by both is a duplicate
/// and rejects the merge: no silent override, whichever side
/// would have won.
pub fn merge_catalogs(mut base: Catalog, overlay: Catalog) -> Result<Catalog, CompositionError> {
    base.validate()?;
    overlay.validate()?;
    merge_map(
        CatalogKind::Character,
        &mut base.characters,
        overlay.characters,
    )?;
    merge_map(CatalogKind::Prop, &mut base.props, overlay.props)?;
    merge_map(CatalogKind::Vehicle, &mut base.vehicles, overlay.vehicles)?;
    merge_map(
        CatalogKind::Environment,
        &mut base.environments,
        overlay.environments,
    )?;
    merge_map(CatalogKind::CameraRig, &mut base.cameras, overlay.cameras)?;
    merge_map(CatalogKind::Action, &mut base.actions, overlay.actions)?;
    merge_map(CatalogKind::Recipe, &mut base.recipes, overlay.recipes)?;
    Ok(base)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cinematic_composition::{Composition, compose};
    use crate::modules::rehearsal::Rehearsal;
    use serde_json::Value;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn temp_root(name: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let base = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("target"));
        let dir = base.join(format!(
            "test-sai060-catalog-{name}-{}-{}",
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

    fn write_json(path: &Path, value: &Value) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, serde_json::to_string_pretty(value).unwrap()).unwrap();
    }

    fn canonical(value: Value) -> Value {
        let typed: Rehearsal = serde_json::from_value(value).unwrap();
        typed.validate().unwrap();
        serde_json::to_value(typed).unwrap()
    }

    #[test]
    fn resolver_rejects_out_of_scope_ids() {
        let resolver = FolderCatalogResolver::new("catalog-root");
        for id in [
            "../secret",
            "..",
            "a/b",
            "a\\b",
            "/abs",
            "",
            "a b",
            "a.b",
            ".hidden",
        ] {
            let error = resolver.resolve(CatalogKind::Character, id).unwrap_err();
            assert_eq!(error.code, PATH_OUT_OF_SCOPE, "{id}: {error}");
        }
        let path = resolver
            .resolve(CatalogKind::CameraRig, "station-solution-A")
            .unwrap();
        assert_eq!(
            path,
            Path::new("catalog-root/cameras/station-solution-A.json")
        );
    }

    #[test]
    fn folder_load_matches_inline_project_and_composes_identically() {
        let base = temp_root("load-match");
        let _cleanup = Cleanup(base.clone());
        let root = base.join("catalog");
        let project: Value =
            serde_json::from_str(include_str!("../docs/examples/action-cinema/project.json"))
                .unwrap();
        for (subdir, key) in [
            ("characters", "characters"),
            ("props", "props"),
            ("cameras", "cameras"),
        ] {
            for (id, definition) in project[key].as_object().unwrap() {
                write_json(&root.join(subdir).join(format!("{id}.json")), definition);
            }
        }
        let inline: Catalog =
            parse_document(include_str!("../docs/examples/action-cinema/project.json").as_bytes())
                .unwrap();
        let folder = FolderCatalogResolver::new(&root)
            .load(&OperationContext::unlimited())
            .unwrap();
        assert_eq!(folder.version, 1);
        assert_eq!(folder.characters, inline.characters);
        assert_eq!(folder.props, inline.props);
        assert_eq!(
            serde_json::to_value(&folder.cameras).unwrap(),
            serde_json::to_value(&inline.cameras).unwrap()
        );
        let composition: Composition = parse_document(
            include_str!(
                "../docs/examples/action-cinema/04-station-duel/solution.composition.json"
            )
            .as_bytes(),
        )
        .unwrap();
        assert_eq!(
            canonical(compose(&folder, &composition).unwrap()),
            canonical(compose(&inline, &composition).unwrap())
        );
    }

    #[cfg(unix)]
    #[test]
    fn folder_rejects_symlink_escape() {
        let base = temp_root("symlink");
        let _cleanup = Cleanup(base.clone());
        let root = base.join("catalog");
        let characters = root.join("characters");
        fs::create_dir_all(&characters).unwrap();
        let outside = base.join("outside.json");
        write_json(
            &outside,
            &serde_json::json!({"size": [1, 1, 1], "description": "Outside"}),
        );
        std::os::unix::fs::symlink(&outside, characters.join("escape.json")).unwrap();
        let error = FolderCatalogResolver::new(&root)
            .load(&OperationContext::unlimited())
            .unwrap_err();
        assert_eq!(error.code, PATH_OUT_OF_SCOPE, "{error}");
    }

    #[test]
    fn folder_rejects_unexpected_entry_and_missing_root() {
        let base = temp_root("unexpected");
        let _cleanup = Cleanup(base.clone());
        let root = base.join("catalog");
        write_json(
            &root.join("characters/runner.json"),
            &serde_json::json!({"size": [1, 1, 1], "description": "Runner"}),
        );
        fs::write(root.join("characters/notes.txt"), "not a definition").unwrap();
        let error = FolderCatalogResolver::new(&root)
            .load(&OperationContext::unlimited())
            .unwrap_err();
        assert_eq!(error.code, INVALID_CATALOG, "{error}");
        assert!(
            error.message.contains("unexpected catalog entry"),
            "{error}"
        );
        let error = FolderCatalogResolver::new(base.join("missing"))
            .load(&OperationContext::unlimited())
            .unwrap_err();
        assert_eq!(error.code, INVALID_CATALOG, "{error}");
        let empty = base.join("empty");
        fs::create_dir_all(&empty).unwrap();
        let catalog = FolderCatalogResolver::new(&empty)
            .load(&OperationContext::unlimited())
            .unwrap();
        assert_eq!(catalog.version, 1);
        assert_eq!(catalog.entry_count(), 0);
    }

    #[test]
    fn merge_rejects_overlap_and_merges_disjoint() {
        let one: Catalog = parse_document(
            br#"{"version":1,"characters":{"one":{"size":[1,1,1],"description":"One"}}}"#,
        )
        .unwrap();
        let same: Catalog = parse_document(
            br#"{"version":1,"characters":{"one":{"size":[2,2,2],"description":"Uno"}}}"#,
        )
        .unwrap();
        let error = merge_catalogs(one.clone(), same).unwrap_err();
        assert_eq!(error.code, DUPLICATE_ID, "{error}");
        let two: Catalog = parse_document(
            br#"{"version":1,"characters":{"two":{"size":[1,1,1],"description":"Two"}}}"#,
        )
        .unwrap();
        let merged = merge_catalogs(one, two).unwrap();
        assert_eq!(merged.characters.len(), 2);
        assert!(merged.characters.contains_key("one"));
        assert!(merged.characters.contains_key("two"));
    }
}
