//! SAI-171 example: measure the native opaque fixture with
//! the decoration behind the subject (`finish`, pass
//! `geometry`), in front of it, and absent (`baseline`)
//! at the same sample, then print the Director summary as
//! JSON. Run with:
//!
//! `cargo run --release --locked --example finish-visibility`
use saiakera::finish::{
    DecorationPlacement, FinishPolicy, compare_finish_series, director_summary,
    fixture_declaration, fixture_windows, measure_fixture_frame,
};

fn main() {
    let declarations = vec![fixture_declaration()];
    let windows = fixture_windows();
    let revision = "sai171-example-r1";
    let measure = |placement, representation| {
        measure_fixture_frame(
            placement,
            0,
            revision,
            "concrete",
            representation,
            "geometry",
        )
        .unwrap()
    };
    let baseline = vec![measure(DecorationPlacement::Absent, "baseline")];
    let policy = FinishPolicy {
        required_samples: Some(1),
        ..FinishPolicy::default()
    };

    let rear = vec![measure(DecorationPlacement::Rear, "finish")];
    let rear_summary = director_summary(
        &compare_finish_series(&baseline, &rear, &declarations, &windows, &policy).unwrap(),
    );

    let front = vec![measure(DecorationPlacement::Front, "finish")];
    let front_comparison =
        compare_finish_series(&baseline, &front, &declarations, &windows, &policy).unwrap();
    let front_summary = director_summary(&front_comparison);

    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "rear_rail": rear_summary,
            "front_rail": front_summary,
            "first_divergent_index": front_comparison.first_divergent_index,
            "divergences": front_comparison.divergences,
        }))
        .unwrap()
    );
}
