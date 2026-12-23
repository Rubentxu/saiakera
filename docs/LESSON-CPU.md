# Lesson on CPU (SAI-213)

The `lesson` command exists in every build, but only a build
compiled with the `vector-render` feature can rasterize its
scenes. This guide installs the separately identified CPU
bundle, supplies the one local input the bundle deliberately
does not contain (a font), and recovers each missing
component with an exact local command. A baseline or physics
package keeps working without the lesson profile: planning
and cue export never need it.

## 1. Install the lesson CPU bundle (Linux x86_64)

Build it from a checkout with the existing release path:

```sh
./scripts/package-release.sh --profile lesson --target x86_64-unknown-linux-gnu
```

That produces
`dist/saiakera-0.1.0-x86_64-unknown-linux-gnu-lesson.tar.gz`
(version from `Cargo.toml`) plus its entry in
`dist/SHA256SUMS`. Install and verify the bytes:

```sh
tar -xzf dist/saiakera-0.1.0-x86_64-unknown-linux-gnu-lesson.tar.gz
cd saiakera-0.1.0-x86_64-unknown-linux-gnu-lesson
sha256sum -c SHA256SUMS
./bin/saiakera version
./bin/saiakera capabilities --json   # limits.vector_render_feature_enabled: true
```

`VERSION.json` in the archive root declares
`profile: "lesson"`, `features: ["mcp", "vector-render"]`
and the `lesson_profile` block below. The baseline archive
(`saiakera-0.1.0-x86_64-unknown-linux-gnu.tar.gz`, features
`["mcp"]`) and the physics archive
(`...-physics.tar.gz`, features
`["mcp", "rapier-backend"]`) are unchanged contracts and do
not require the lesson archive.

## 2. Supply the font (local file, never downloaded)

The encode rasterizes text from one TrueType/OpenType font
file bound as `lesson-sans` through `--font=PATH`. No font
is bundled and Saiakera never downloads one: the operator
supplies an approved local file. The approved example is
`LiberationSans-Regular.ttf` (SIL Open Font License 1.1 —
see `fixtures/fonts/OFL.txt` in a checkout, or your system
package's license directory); coverage must include Latin-1
the captions use (for example `Ó`, `í`, `·`).

```sh
install -m 0644 /path/to/LiberationSans-Regular.ttf ./LiberationSans-Regular.ttf
file ./LiberationSans-Regular.ttf   # must report TrueType/OpenType data
sha256sum ./LiberationSans-Regular.ttf
```

Licence duties travel with the font file itself: if you
redistribute the font, ship the OFL text with it. Saiakera's
own code licence is unchanged (see `LICENSE-MIT` /
`LICENSE-APACHE` in the bundle).

## 3. Select the media tools

The encode drives the external `ffmpeg` found on `PATH`
(selected per project by `tools adopt` when a lock exists)
and requires its exact `libx264` encoder. Confirm both
tools before encoding:

```sh
ffmpeg -hide_banner -encoders | grep libx264
ffprobe -version | head -n 1
```

## 4. Encode and verify (1,440 frames on CPU)

```sh
./bin/saiakera lesson encode brief.json lesson.mp4 \
  --font=./LiberationSans-Regular.ttf \
  --store=./lesson-store --expires=2099-01-01
./bin/saiakera lesson verify brief.json lesson.mp4
```

`lesson verify` probes the container, then streams and
decodes every frame under a deadline, reporting structural
checks (dimensions, 24 fps rate, exact frame count 1440)
apart from measured content (per-beat signatures, traced
Pod, caption ink). The report's `code_font_px` is the
legibility size at the brief canvas: planning refuses
canvases whose excerpt would fall below 11 px, and human
readability of captions is explicitly not assessed by the
verifier — ink presence is measured, reading is yours.

## 5. Recovery per missing component

| Missing / broken component | Evidence | Exact local recovery |
| --- | --- | --- |
| Build without `vector-render` | encode refuses `device_unavailable`; `capabilities --json` reports `vector_render_feature_enabled: false` | Install the lesson bundle (section 1) or rebuild: `cargo build --release --locked --features mcp,vector-render` |
| No font file | `missing_font` | `install -m 0644 /path/to/LiberationSans-Regular.ttf ./LiberationSans-Regular.ttf`, then retry with `--font=./LiberationSans-Regular.ttf` |
| Broken/truncated font | `font_unusable` (preflight) / `missing_font` at render | Replace the file with a valid local font; confirm with `file <font>`; retry. Never repaired or downloaded by Saiakera |
| ffmpeg without exact `libx264` (or absent) | job fails `encoder_unavailable`, no artifact published | `dnf install ffmpeg` (Fedora/RHEL) or `apt-get install ffmpeg` (Debian/Ubuntu), then confirm: `ffmpeg -hide_banner -encoders \| grep libx264` |
| ffprobe absent | `lesson verify` cannot probe independently | Install the same ffmpeg package (it ships `ffprobe`), or verify with the ffmpeg decoder leg where reported |

Without the lesson profile, `lesson plan` and
`lesson cues` keep working in baseline/physics builds and
`lesson encode` refuses with the typed `device_unavailable`
— an explicit absence, never a silently complete video.
