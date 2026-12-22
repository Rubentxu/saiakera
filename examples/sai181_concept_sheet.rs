//! SAI-181 example: three palettes against two roof
//! silhouettes of the installed station, one batch, one
//! selected candidate reopened and replayed. Run with:
//!
//! `cargo run --release --locked --example sai181_concept_sheet`

use saiakera::concept_sheet::{
    ConceptRequest, ConceptSheetSession, replay_selected, station_catalog,
};
use saiakera::geometry::Budget;
use saiakera::operation::OperationContext;
use saiakera::procedural::ResolutionCache;

fn main() {
    let catalog = station_catalog();
    let ctx = OperationContext::unlimited();
    let mut cache = ResolutionCache::new();
    let mut request = ConceptRequest::installed(7);
    request.thumbnails = 3;
    let mut session =
        ConceptSheetSession::build(&catalog, &request, &Budget::default(), &ctx, &mut cache)
            .expect("concept sheet evaluates");

    let report = session.report();
    println!(
        "status={} complete={} concepts={} charged={} generations={} cache_hits={} encodings={}",
        report.status,
        report.complete,
        report.counters.concepts,
        report.counters.charged_variants,
        report.counters.generations,
        report.counters.cache_hits,
        report.counters.encodings,
    );
    for candidate in &report.candidates {
        let bounds = candidate.bounds.as_ref().expect("bounds measured");
        println!(
            "{} silhouette={} palette={} fits={} cache_hit={} bounds_max_y={:.2}",
            candidate.concept_id,
            candidate.silhouette,
            candidate.palette,
            candidate.fits_frame,
            candidate.cache_hit,
            bounds.max[1],
        );
    }
    for pick in &report.picks {
        println!("pick {} reasons={:?}", pick.concept_id, pick.reasons);
    }
    println!(
        "thumbnails={} omitted={}",
        report.thumbnails.len(),
        report.omitted_count
    );

    // Select one candidate, reopen it, replay it, undo it.
    let proposal = session.select("raised-canopy-wet-night").expect("select");
    let reopened = session.reopen(&proposal.reference).expect("reopen");
    assert_eq!(
        reopened.fingerprint.to_string(),
        proposal.geometry_fingerprint
    );
    let proof = replay_selected(&catalog, &proposal, &Budget::default()).expect("replay");
    println!(
        "selected={} fingerprint={} replay_geometry={} seed={} companions={}",
        proposal.concept_id,
        proposal.fingerprint,
        proof.geometry_fingerprint,
        proof.seed,
        proof.companions.len(),
    );
    let other = session.select("flat-canopy-dusk").expect("select other");
    let undone = session.undo().expect("undo");
    assert_eq!(undone.fingerprint, proposal.fingerprint);
    println!(
        "undo restored {} (was {})",
        undone.concept_id, other.concept_id
    );
    println!(
        "host operation: calls={} variants={}",
        ctx.usage().calls.used,
        ctx.usage().variants.used,
    );
}
