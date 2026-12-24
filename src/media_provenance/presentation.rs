//! Bounded presentation (SAI-265 split of SAI-247): the
//! attribution-preserving, path-free projection of a
//! sealed [`ProvenanceReport`] that granted surfaces may
//! publish. Truncation is budgeted and always named in
//! `truncated_fields`; presentation never inspects bytes
//! and never resolves references.

use super::inspection::{Attributed, ProvenanceReport};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Schema of the bounded surface summary (SAI-247): the
/// compact attributed projection the granted MCP, Code
/// Mode, SDK and CLI `--summary` surfaces publish. It
/// never carries host paths or embedded workflow graphs.
pub const PROVENANCE_SURFACE_SCHEMA: &str = "saiakera.media-provenance-summary.v1";
/// Maximum compact bytes of one bounded surface summary
/// (SAI-247): the same order as the neighbor recipe caps,
/// so a granted inspection answer is budgeted before it
/// travels, never the whole report unbounded.
pub const PROVENANCE_SURFACE_MAX_BYTES: usize = 8192;
/// Character cap of one free-text field (prompt texts,
/// origin references) inside the bounded summary
/// (SAI-247); truncation is always named in
/// `truncated_fields`, never silent.
pub const PROVENANCE_SURFACE_TEXT_CHARS: usize = 256;
/// Entry cap of one list field (keywords, origin
/// references) inside the bounded summary (SAI-247).
pub const PROVENANCE_SURFACE_LIST_MAX: usize = 8;

/// The bounded surface summary (SAI-247): the compact
/// attributed projection of a [`ProvenanceReport`] the
/// granted surfaces publish — MCP (`media_provenance`
/// discovery door), Code Mode (`media_provenance` broker
/// function), the TypeScript SDK and the CLI `--summary`
/// mirror. Every field keeps the report's own attribution
/// (`status`/`value`/`source`); host paths, embedded
/// workflow graphs and cached-node lists never cross, and
/// free text is truncated only with the field named in
/// `truncated_fields`. [`ProvenanceSurfaceSummary::bounded_value`]
/// enforces [`PROVENANCE_SURFACE_MAX_BYTES`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProvenanceSurfaceSummary {
    /// Summary schema ([`PROVENANCE_SURFACE_SCHEMA`]).
    pub schema: String,
    /// Blake3 of the inspected bytes (measured).
    pub artifact_digest: Attributed<String>,
    /// Inspected size in bytes (measured).
    pub artifact_bytes: Attributed<u64>,
    /// Container format (`png` measured, else unknown).
    pub artifact_format: Attributed<String>,
    /// IHDR width in pixels (measured), or unknown.
    pub width_px: Attributed<u32>,
    /// IHDR height in pixels (measured), or unknown.
    pub height_px: Attributed<u32>,
    /// Embedded recovery status (`recovered` or unknown).
    pub embedded_status: Attributed<String>,
    /// Text-chunk keywords recovered, list-capped.
    pub embedded_keywords: Vec<String>,
    /// Blake3 of the canonical embedded prompt graph,
    /// recomputed in this inspection (measured).
    pub prompt_graph_digest: Attributed<String>,
    /// Template workflow digest the receipt declares.
    pub workflow_digest_requested: Attributed<String>,
    /// Backend name the receipt declares.
    pub backend: Attributed<String>,
    /// Job/record id the receipt declares.
    pub job_id: Attributed<String>,
    /// Server prompt id the receipt declares.
    pub prompt_id: Attributed<String>,
    /// ComfyUI server version at generation.
    pub server_version: Attributed<String>,
    /// KSampler seed (exact JSON scalar preserved).
    pub seed: Attributed<Value>,
    /// Sampling steps.
    pub steps: Attributed<Value>,
    /// Guidance scale.
    pub cfg: Attributed<Value>,
    /// Sampler name.
    pub sampler_name: Attributed<String>,
    /// Scheduler name.
    pub scheduler: Attributed<String>,
    /// Positive prompt text, character-capped.
    pub prompt_text: Attributed<String>,
    /// Negative prompt text, character-capped.
    pub negative_text: Attributed<String>,
    /// Checkpoint/model filename.
    pub model_name: Attributed<String>,
    /// Model digest with its evidence attribution
    /// (measured fresh, `observed_historical`, declared
    /// or explicit unknown, SAI-246).
    pub model_digest: Attributed<String>,
    /// Render duration the receipt reports, milliseconds.
    pub duration_ms: Attributed<u64>,
    /// Artifact digest the receipt claims.
    pub artifact_digest_reported: Attributed<String>,
    /// Measured agreement: reported digest == inspected.
    pub artifact_digest_matches_inspected: Attributed<bool>,
    /// Measured agreement: reported size == inspected size.
    pub size_matches_inspected: Attributed<bool>,
    /// Origin references, entry- and character-capped.
    pub origin_refs: Vec<String>,
    /// Aggregate runtime-lock digest, when supplied.
    pub lock_digest: Attributed<String>,
    /// Measured agreement: receipt lock digest == lock.
    pub lock_digest_matches_receipt: Attributed<bool>,
    /// Whether a provisioning receipt was supplied.
    pub provision_present: bool,
    /// Visual-evaluation status word, separate from any
    /// approval (`not_evaluated`/`incomplete`/`evaluated`).
    pub visual_status: String,
    /// Always `false`: inspection never approves.
    pub cinematic_approval: bool,
    /// Always `false`: no regeneration-bitwise claim.
    pub bitwise_deterministic_claim: bool,
    /// Scope statement, truncated only by the budget
    /// ladder of [`ProvenanceSurfaceSummary::bounded_value`].
    pub evidence_scope: String,
    /// Fields truncated to fit the surface budget, named
    /// explicitly; empty when nothing was truncated.
    pub truncated_fields: Vec<String>,
    /// Seal of the full report this summary projects.
    pub report_digest: String,
}

impl ProvenanceSurfaceSummary {
    /// The summary as a JSON value within
    /// [`PROVENANCE_SURFACE_MAX_BYTES`] compact bytes
    /// (SAI-247): a deterministic degrade ladder — scope,
    /// list tails, then free texts — records every further
    /// truncation in `truncated_fields` and never changes a
    /// field's type, so the value always re-reads as a
    /// [`ProvenanceSurfaceSummary`].
    pub fn bounded_value(&self) -> Value {
        let mut value = serde_json::to_value(self).unwrap_or(Value::Null);
        let byte_len =
            |current: &Value| serde_json::to_string(current).map_or(0, |text| text.len());
        let note = |value: &mut Value, field: &str| {
            if let Some(list) = value
                .get_mut("truncated_fields")
                .and_then(Value::as_array_mut)
                && !list.iter().any(|seen| seen.as_str() == Some(field))
            {
                list.push(Value::String(field.to_string()));
            }
        };
        let shrink_text = |value: &mut Value, field: &str, keep: usize| {
            let mut truncated: Vec<String> = Vec::new();
            if let Some(text) = value
                .get(field)
                .and_then(|entry| entry.get("value"))
                .and_then(Value::as_str)
            {
                let bounded = bounded_text(text, keep, &mut truncated, field);
                if let Some(slot) = value
                    .get_mut(field)
                    .and_then(|entry| entry.get_mut("value"))
                {
                    *slot = Value::String(bounded);
                }
            }
            if !truncated.is_empty() {
                let name = field.to_string();
                note(value, &name);
            }
        };
        // Step 1: the scope sentence is the longest prose.
        if byte_len(&value) > PROVENANCE_SURFACE_MAX_BYTES
            && let Some(scope) = value.get("evidence_scope").and_then(Value::as_str)
        {
            let mut truncated: Vec<String> = Vec::new();
            let bounded = bounded_text(scope, 200, &mut truncated, "evidence_scope");
            if let Some(slot) = value.get_mut("evidence_scope") {
                *slot = Value::String(bounded);
            }
            if !truncated.is_empty() {
                note(&mut value, "evidence_scope");
            }
        }
        // Step 2: list tails.
        if byte_len(&value) > PROVENANCE_SURFACE_MAX_BYTES {
            for field in ["origin_refs", "embedded_keywords"] {
                if let Some(list) = value.get(field).and_then(Value::as_array)
                    && list.len() > 4
                {
                    value[field] = json_list(&list[..4]);
                    note(&mut value, field);
                }
            }
        }
        // Step 3: free texts, tighter.
        if byte_len(&value) > PROVENANCE_SURFACE_MAX_BYTES {
            shrink_text(&mut value, "prompt_text", 128);
            shrink_text(&mut value, "negative_text", 128);
        }
        // Step 4: last resort — empty lists and scope, texts
        // at 64 characters. Field count and types stay.
        if byte_len(&value) > PROVENANCE_SURFACE_MAX_BYTES {
            value["origin_refs"] = json_list(&[]);
            value["embedded_keywords"] = json_list(&[]);
            note(&mut value, "origin_refs");
            note(&mut value, "embedded_keywords");
            if let Some(slot) = value.get_mut("evidence_scope") {
                *slot = Value::String("...".to_string());
            }
            note(&mut value, "evidence_scope");
            shrink_text(&mut value, "prompt_text", 64);
            shrink_text(&mut value, "negative_text", 64);
        }
        value
    }

    /// Bounded value restricted to `fields` (SAI-264): the
    /// execution of the canonical `media-provenance` `fields`
    /// argument, shared by every granted transport. `schema`
    /// is always retained; an empty selection is the full
    /// bounded value (pre-SAI-264 behavior). Callers validate
    /// names against the canonical declaration first; unknown
    /// names simply never appear here.
    pub fn bounded_value_fields(&self, fields: &[String]) -> Value {
        let value = self.bounded_value();
        if fields.is_empty() {
            return value;
        }
        let Some(object) = value.as_object() else {
            return value;
        };
        let mut out = serde_json::Map::new();
        if let Some(schema) = object.get("schema") {
            out.insert("schema".to_string(), schema.clone());
        }
        for field in fields {
            if let Some(entry) = object.get(field) {
                out.insert(field.clone(), entry.clone());
            }
        }
        Value::Object(out)
    }
}

fn json_list(items: &[Value]) -> Value {
    Value::Array(items.to_vec())
}

/// Bounds one text to `max_chars` characters (SAI-247),
/// recording `field` in `truncated` when anything was cut.
/// The bound is character-based, never byte-splitting.
fn bounded_text(text: &str, max_chars: usize, truncated: &mut Vec<String>, field: &str) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    if !truncated.iter().any(|seen| seen == field) {
        truncated.push(field.to_string());
    }
    if max_chars <= 3 {
        return "...".chars().take(max_chars).collect();
    }
    let keep: String = text.chars().take(max_chars - 3).collect();
    format!("{keep}...")
}

/// Bounds one attributed JSON scalar for the summary
/// (SAI-247): strings cap by characters; arrays/objects
/// travel as their bounded canonical text, named in
/// `truncated`; numbers, booleans and null pass verbatim.
fn bounded_json_scalar(value: &Value, field: &str, truncated: &mut Vec<String>) -> Value {
    match value {
        Value::String(text) => Value::String(bounded_text(
            text,
            PROVENANCE_SURFACE_TEXT_CHARS,
            truncated,
            field,
        )),
        Value::Array(_) | Value::Object(_) => {
            let wire = serde_json::to_string(value).unwrap_or_default();
            Value::String(bounded_text(
                &wire,
                PROVENANCE_SURFACE_TEXT_CHARS,
                truncated,
                field,
            ))
        }
        other => other.clone(),
    }
}

fn bound_attributed_json(
    attributed: &Attributed<Value>,
    field: &str,
    truncated: &mut Vec<String>,
) -> Attributed<Value> {
    match attributed.value() {
        Some(value) => attributed
            .clone()
            .with_value(bounded_json_scalar(value, field, truncated)),
        None => attributed.clone(),
    }
}

fn bound_attributed_text(
    attributed: &Attributed<String>,
    field: &str,
    truncated: &mut Vec<String>,
) -> Attributed<String> {
    match attributed.value() {
        Some(value) => attributed.clone().with_value(bounded_text(
            value,
            PROVENANCE_SURFACE_TEXT_CHARS,
            truncated,
            field,
        )),
        None => attributed.clone(),
    }
}

fn bound_refs(refs: &[String], truncated: &mut Vec<String>) -> Vec<String> {
    if refs.len() > PROVENANCE_SURFACE_LIST_MAX
        && !truncated.iter().any(|seen| seen == "origin_refs")
    {
        truncated.push("origin_refs".to_string());
    }
    refs.iter()
        .take(PROVENANCE_SURFACE_LIST_MAX)
        .map(|entry| bounded_text(entry, 128, truncated, "origin_refs"))
        .collect()
}

impl ProvenanceReport {
    /// The bounded surface summary of this report
    /// (SAI-247): attribution-preserving, path-free and
    /// graph-free. Two inspections of the same bytes with
    /// the same receipts project the same summary on every
    /// surface, which is what the equivalence legs compare.
    pub fn surface_summary(&self) -> ProvenanceSurfaceSummary {
        let mut truncated: Vec<String> = Vec::new();
        if self.embedded.keywords.len() > PROVENANCE_SURFACE_LIST_MAX {
            truncated.push("embedded_keywords".to_string());
        }
        ProvenanceSurfaceSummary {
            schema: PROVENANCE_SURFACE_SCHEMA.to_string(),
            artifact_digest: self.artifact_digest.clone(),
            artifact_bytes: self.artifact_bytes.clone(),
            artifact_format: self.artifact_format.clone(),
            width_px: self.width_px.clone(),
            height_px: self.height_px.clone(),
            embedded_status: self.embedded.status.clone(),
            embedded_keywords: self
                .embedded
                .keywords
                .iter()
                .take(PROVENANCE_SURFACE_LIST_MAX)
                .cloned()
                .collect(),
            prompt_graph_digest: self.embedded.prompt_graph_digest.clone(),
            workflow_digest_requested: self.generation.workflow_digest_requested.clone(),
            backend: self.generation.backend.clone(),
            job_id: self.generation.job_id.clone(),
            prompt_id: self.generation.prompt_id.clone(),
            server_version: self.generation.server_version.clone(),
            seed: bound_attributed_json(&self.generation.seed, "seed", &mut truncated),
            steps: bound_attributed_json(&self.generation.steps, "steps", &mut truncated),
            cfg: bound_attributed_json(&self.generation.cfg, "cfg", &mut truncated),
            sampler_name: self.generation.sampler_name.clone(),
            scheduler: self.generation.scheduler.clone(),
            prompt_text: bound_attributed_text(
                &self.generation.prompt_text,
                "prompt_text",
                &mut truncated,
            ),
            negative_text: bound_attributed_text(
                &self.generation.negative_text,
                "negative_text",
                &mut truncated,
            ),
            model_name: self.generation.model_name.clone(),
            model_digest: self.generation.model_digest.clone(),
            duration_ms: self.generation.duration_ms.clone(),
            artifact_digest_reported: self.generation.artifact_digest_reported.clone(),
            artifact_digest_matches_inspected: self
                .generation
                .artifact_digest_matches_inspected
                .clone(),
            size_matches_inspected: self.generation.size_matches_inspected.clone(),
            origin_refs: bound_refs(&self.generation.origin_refs, &mut truncated),
            lock_digest: self.runtime.lock_digest.clone(),
            lock_digest_matches_receipt: self.runtime.lock_digest_matches_receipt.clone(),
            provision_present: self.runtime.provision.present,
            visual_status: self.visual_evaluation.status.clone(),
            cinematic_approval: self.cinematic_approval,
            bitwise_deterministic_claim: self.bitwise_deterministic_claim,
            evidence_scope: self.evidence_scope.clone(),
            truncated_fields: truncated,
            report_digest: self.report_digest.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media_comfy::blake3_hex;
    use crate::media_provenance::inspection::{STATUS_MEASURED, inspect_artifact_bytes};
    use crate::media_provenance::test_support::{inputs_with, png_with_texts, receipt_fixture};

    #[test]
    fn sai247_surface_summary_is_bounded_path_free_and_attributed() {
        // AC1/AC2 (library seam): the summary keeps each
        // field's attribution, drops host paths and the
        // embedded graphs, truncates long free text with
        // the field named, and stays within the surface
        // byte budget on the bounded value.
        let long_prompt = "x".repeat(900);
        let graph = serde_json::json!({
            "3": {"class_type": "KSampler", "inputs": {
                "seed": 42, "steps": 12, "cfg": 7.0,
                "sampler_name": "euler", "scheduler": "normal",
                "model": ["4", 0], "positive": ["6", 0], "negative": ["7", 0],
                "latent_image": ["5", 0]}},
            "4": {"class_type": "CheckpointLoaderSimple", "inputs": {"ckpt_name": "model.safetensors"}},
            "5": {"class_type": "EmptyLatentImage", "inputs": {"width": 512, "height": 384, "batch_size": 1}},
            "6": {"class_type": "CLIPTextEncode", "inputs": {"text": long_prompt, "clip": ["4", 1]}},
            "7": {"class_type": "CLIPTextEncode", "inputs": {"text": "blurry", "clip": ["4", 1]}}
        })
        .to_string();
        let bytes = png_with_texts(&[("prompt", &graph)], 512, 384);
        let digest = blake3_hex(&bytes);
        let report = inspect_artifact_bytes(
            "/some/host/path/fixture.png",
            &bytes,
            &inputs_with(receipt_fixture(&digest, bytes.len() as u64)),
        )
        .unwrap();
        let summary = report.surface_summary();
        assert_eq!(summary.schema, PROVENANCE_SURFACE_SCHEMA);
        assert_eq!(
            summary.artifact_digest.value().map(|v| v.as_str()),
            Some(digest.as_str())
        );
        assert_eq!(summary.artifact_digest.status(), STATUS_MEASURED);
        assert!(!summary.cinematic_approval);
        assert!(!summary.bitwise_deterministic_claim);
        assert_eq!(summary.report_digest, report.report_digest);
        assert!(
            summary
                .truncated_fields
                .contains(&"prompt_text".to_string())
        );
        assert!(
            summary
                .prompt_text
                .value()
                .as_deref()
                .is_some_and(|text| text.chars().count() <= PROVENANCE_SURFACE_TEXT_CHARS)
        );
        let bounded = summary.bounded_value();
        let wire = serde_json::to_string(&bounded).unwrap();
        assert!(
            wire.len() <= PROVENANCE_SURFACE_MAX_BYTES,
            "bounded summary is {} bytes, over the {} cap",
            wire.len(),
            PROVENANCE_SURFACE_MAX_BYTES
        );
        assert!(!wire.contains("/some/host/path"), "no host paths: {wire}");
        assert!(
            !wire.contains("class_type"),
            "no embedded graph crosses: {wire}"
        );
        // The bounded value re-reads as the typed summary.
        let reread: ProvenanceSurfaceSummary =
            serde_json::from_value(bounded).expect("summary re-reads");
        assert_eq!(reread.artifact_digest, summary.artifact_digest);
    }

    #[test]
    fn sai264_bounded_value_fields_selects_subset_and_keeps_schema() {
        // SAI-264 execution of the canonical `fields`
        // argument: empty is the full bounded value (pre-pilot
        // behavior byte-identical); a subset retains schema
        // plus exactly the requested fields, values unchanged.
        let bytes = png_with_texts(&[], 512, 384);
        let digest = blake3_hex(&bytes);
        let report = inspect_artifact_bytes(
            "/some/host/path/fixture.png",
            &bytes,
            &inputs_with(receipt_fixture(&digest, bytes.len() as u64)),
        )
        .unwrap();
        let summary = report.surface_summary();
        assert_eq!(summary.bounded_value_fields(&[]), summary.bounded_value());
        let subset = summary
            .bounded_value_fields(&["artifact_digest".to_string(), "artifact_bytes".to_string()]);
        let keys: std::collections::BTreeSet<&str> = subset
            .as_object()
            .expect("object")
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            ["artifact_bytes", "artifact_digest", "schema"]
                .into_iter()
                .collect()
        );
        assert_eq!(
            subset["artifact_digest"],
            summary.bounded_value()["artifact_digest"]
        );
        assert_eq!(
            subset["schema"],
            serde_json::json!(PROVENANCE_SURFACE_SCHEMA)
        );
    }
}
