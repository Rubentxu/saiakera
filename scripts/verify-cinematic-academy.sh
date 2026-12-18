#!/usr/bin/env bash
# Local certification gate; no network or publication requested.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo test --locked --lib cinematic_project
cargo test --locked --lib narrative_continuity
cargo test --locked --lib creative_proposal
cargo test --locked --lib academy
cargo build --release --locked --features mcp
bin="$(pwd)/target/release/saiakera"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
"$bin" capabilities --json
"$bin" cinematic --academy "$work/course"
cd "$work/course"
root=docs/examples/action-cinema
for lesson in 02-time-study 03-dojo-continuity 04-station-duel 05-road-chase; do
  for variant in starter solution; do
    "$bin" cinematic "$root/project.json" "$root/$lesson/$variant.composition.json" "$work/$lesson-$variant.json"
  done
done
status=0
"$bin" cinematic --continuity "$root/06-narrative-continuity/starter.json" || status=$?
test "$status" -eq 2
"$bin" cinematic --continuity "$root/production/timeline.json"
"$bin" cinematic --propose "$root/03-dojo-continuity/starter.json" "$root/03-dojo-continuity/solution.json" "Preserve direction" > "$work/proposal.json"
"$bin" cinematic --preview-proposal "$root/03-dojo-continuity/starter.json" "$work/proposal.json" > "$work/candidate.json"
"$bin" cinematic --reverse-proposal "$work/proposal.json" > "$work/reverse.json"
"$bin" cinematic --preview-proposal "$work/candidate.json" "$work/reverse.json" > "$work/restored.json"
if command -v ffmpeg >/dev/null && command -v ffprobe >/dev/null; then
  "$bin" modules "$work/04-station-duel-solution.json" --rehearsal "$work/station.mp4"
  ffprobe -v error -show_streams "$work/station.mp4"
else
  printf '%s\n' 'Video: NOT_RUN (ffmpeg or ffprobe missing)'
fi
printf '%s\n' 'Selected checks completed; human/agent pilot and full regression not covered.'
