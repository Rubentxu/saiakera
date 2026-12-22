# Narration mix and synchronized WebVTT (SAI-190)

Local narration over an existing cut: one authorized PCM voice
asset, the SAI-015 timing pulses, a WebVTT sidecar and a muxed
MP4 — all resolved from absolute montage positions, so a world
hold or a cut cannot shift speech or subtitles. No TTS provider,
no cloud upload, no new player.

## Commands

```bash
# Full mix over an existing guide (voice + pulses, muxed MP4)
saiakera narration mix FILM CUES.json VOICE.wav GUIDE.mp4 DEST.mp4 \
  [--voice-gain=N] [--pulse-gain=N] \
  [--channel-policy=mono-duplicate|stereo-passthrough]

# Guide-only mix (pulses over silence, no voice asset)
saiakera narration mix FILM CUES.json - GUIDE.mp4 DEST.mp4 --guide-only

# Correct subtitle text only (MP4 untouched, timings preserved)
saiakera narration correct MUXED.mp4 OLD.vtt CORRECTIONS.json NEW.vtt
```

`mix` publishes `DEST.mp4` (guide video stream-copied, mix encoded
as AAC), `DEST.mixed.wav` (the exact PCM mix sidecar) and
`DEST.vtt` (WebVTT sidecar), and prints `saiakera.narration.v1`
with drift, coverage and bounded references (path, bytes, Blake3
per file). A library consumer can use the same boundary through
`saiakera::narration` (`run`, `publish_pcm_and_vtt`,
`correct_subtitles`, `parse_webvtt`, `resolve_cues`); see
`examples/narration_lesson.rs` for the lesson fixture driver.

## Cue manifest (`saiakera.narration-cues.v1`)

```json
{
  "schema": "saiakera.narration-cues.v1",
  "film": "narration-lesson",
  "cues": [
    { "id": "cue-001", "start": 0, "end": 36, "text": "Before the hold." }
  ]
}
```

`start`/`end` are absolute montage frames; the interval is
`[start, end)` with an exclusive end. At most 512 cues, texts at
most 1024 bytes, ids unique. Zero-length, overlapping and
out-of-range cues are rejected before anything is published.

## Voice asset and mix policy

The voice is one WAV file: PCM `s16le` at 48 kHz, mono or stereo
under the declared channel policy (`mono-duplicate` duplicates a
mono asset to both channels; `stereo-passthrough` passes stereo
through; a mismatch is rejected, never guessed). Oversized
(default cap 64 MiB) and malformed assets are rejected before
publication; a voice longer than the montage is rejected, a
shorter one is padded with silence and counted. Gains are integer
permille (1000 = unity, at most 2000) applied per source with
truncation toward zero. Clipping saturates to `i16` and every
saturated sample is counted in the report (`mix.clipped_*`).

## Timing rules

Frame-to-sample uses the SAI-015 exact rule
`round_half_even(frame * 48000 * denominator / numerator)` per
cue from its absolute frame — no floats, no accumulation. At
24 fps, F36/F84/F96 start at samples 72000/168000/192000; the
1,440-frame lesson fixture in `examples/` fixes those answers
until the lesson export exists (its voice is a deterministic
synthetic fixture with the same contract).

WebVTT timestamps derive from the resolved samples
(`sample / 48` ms, round-half-even, `round_half_even_from_sample`);
payload escapes `&`, `<`, `>`. The muxed MP4 is probed for its
AAC priming (`initial_padding`) and decoded back: every cue pulse
must land within one video frame of its source sample after
priming accounting, at both 24 fps and 30000/1001 fps, or nothing
is published.

## Limits

One local voice asset and one existing guide per mix; ffmpeg and
ffprobe must be on `PATH` for the muxed path (the PCM+WebVTT
library path needs neither). Destinations are never overwritten;
cancellation removes temporaries and retains prior valid outputs.
The guide command's behaviour is unchanged: its MP4 still carries
no audio and its sister WAV is never muxed.
