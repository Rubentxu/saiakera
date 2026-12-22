//! PCM guide track of pulses at the montage joins (SAI-015).
//!
//! Chosen format: WAV PCM `s16le`, 48 kHz, stereo, written by this
//! module without invoking FFmpeg, network or credits. It is the option that keeps
//! the exact sample: a codec such as AAC adds coding delay and
//! would shift the onset, so the track is never muxed inside the MP4;
//! `guide --sound` publishes it as a sibling file `<guide>.sound.wav`.
//! Both channels carry the same pulse (mono-compatible when mixed).
//!
//! Marks are frames of the montage clock, anchored to the global
//! frame and not to any event index: editing a cut does not move them.
//! Without a marks file, the starts of each shot except the first are used
//! (the montage cuts). With `--marks`, the JSON file's marks rule:
//! a list `[576, 720]` or an object `{"marks": [576, 720]}`. Editing that
//! file (moving or deleting an entry) regenerates the full track and only
//! changes the edited pulse window; the rest stays sample by sample.
//!
//! Frame → sample rounding policy (central decision of
//! SAI-015): `round_half_even(frame * 48000 * denominator / numerator)`
//! computed in `u128` with the exact `film::FrameRate` fraction,
//! independently per mark and with no floats or accumulation between
//! events. An exact tie at `.5` falls to the nearest even sample
//! (half-even): unbiased over many marks and deterministic. Because
//! each mark is computed from its global frame, its rounding error
//! never carries over to the next ones (no drift); at `30000/1001`
//! frame 99999 lands on 160158398 although adding the rounded
//! increment (1602 per frame) would give 160198398. The total duration in
//! samples applies the same policy to the total frame count. With
//! an integer rate the result is exact: at 24 fps, F576 → 1152000 and
//! F720 → 1440000.
//!
//! Each pulse lasts 960 samples (20 ms): a 1 kHz square carrier with
//! linear decay in integer arithmetic, whose first value is the
//! maximum amplitude (24000). The start is therefore unambiguous at
//! the declared sample, with no threshold search. If two pulses overlap
//! they add and saturate to `i16`; a pulse reaching past the end is truncated.
use crate::film::{self, Film, FrameRate, TimeFraction};
use serde::Serialize;
use std::collections::BTreeSet;
use std::error::Error;
use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Identifier of the sound report schema.
pub const SCHEMA: &str = "saiakera.sound.v1";
/// Samples per second of the PCM track.
pub const SAMPLE_RATE: u32 = 48_000;
/// Channels of the PCM track (both identical).
pub const CHANNELS: u16 = 2;
/// Bits per sample (signed PCM `s16le`).
pub const BITS_PER_SAMPLE: u16 = 16;
/// Duration of each pulse in samples (20 ms at 48 kHz).
pub const PULSE_LEN_SAMPLES: u64 = 960;
/// Machine-readable declaration of the rounding policy.
pub const ROUNDING_POLICY: &str = "round_half_even_exact_rational";
/// The destination already exists and is not touched.
pub const DESTINATION_EXISTS: &str = "destination_exists";
/// The marks file does not match the format or contains duplicates.
pub const INVALID_MARKS: &str = "invalid_marks";
/// A mark falls outside the montage (`[0, frames)` in frames).
pub const MARK_OUT_OF_RANGE: &str = "mark_out_of_range";
/// I/O failure when publishing the track.
pub const IO_ERROR: &str = "io_error";

const PULSE_AMPLITUDE: i32 = 24_000;
/// Half period of the 1 kHz carrier at 48 kHz, in samples.
const PULSE_HALF_PERIOD: u64 = 24;

/// Sound error with a stable code for the client.
#[derive(Debug, Clone)]
pub struct SoundError {
    /// Stable code, readable without interpreting human text.
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
}
impl SoundError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}
impl fmt::Display for SoundError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl Error for SoundError {}
impl Serialize for SoundError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            error: Detail<'a>,
        }
        #[derive(Serialize)]
        struct Detail<'a> {
            code: &'a str,
            message: &'a str,
        }
        Body {
            error: Detail {
                code: self.code,
                message: &self.message,
            },
        }
        .serialize(serializer)
    }
}

fn film_err(e: film::FilmError) -> SoundError {
    SoundError::new(e.code, e.message)
}

/// Mark already resolved: montage frame and its exact start sample.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct ResolvedMark {
    /// Declared montage frame.
    pub frame: u32,
    /// Per-channel sample where the pulse starts.
    pub sample: u64,
}

/// Report of the `sound` command: the published track and its event listing.
#[derive(Clone, Debug, Serialize)]
pub struct SoundReport {
    /// Sound schema identifier.
    pub schema: &'static str,
    /// Film identifier.
    pub film: String,
    /// Path of the published WAV track.
    pub track: String,
    /// Effective rational frame rate of the montage.
    pub frame_rate: FrameRate,
    /// Samples per second of the track.
    pub sample_rate: u32,
    /// Channels of the track.
    pub channels: u16,
    /// Bits per sample.
    pub bits_per_sample: u16,
    /// Frames of the montage.
    pub frames: u32,
    /// Samples per channel of the full track (rounded duration).
    pub samples_per_channel: u64,
    /// Exact duration of the montage in fractional seconds.
    pub duration: TimeFraction,
    /// Provenance of the marks: `cuts` or `file:<path>`.
    pub marks_source: String,
    /// Frame → sample rounding policy applied.
    pub rounding_policy: &'static str,
    /// Duration of each pulse in samples.
    pub pulse_length_samples: u64,
    /// Event listing, in frame order.
    pub events: Vec<SoundEvent>,
}

/// Listing event: a mark with its sample and its shot.
#[derive(Clone, Debug, Serialize)]
pub struct SoundEvent {
    /// Declared montage frame.
    pub frame: u32,
    /// Per-channel sample where the pulse starts.
    pub sample: u64,
    /// Montage shot the frame belongs to.
    pub shot: String,
}

/// Per-channel sample where frame `frame` starts.
///
/// Exact arithmetic in `u128`: `frame * 48000 * denominator /
/// numerator`, rounded to the nearest integer with ties to the even
/// sample (`round_half_even`). No floats and no state between calls:
/// two marks with the same frame always land on the same sample.
pub fn sample_at_frame(rate: FrameRate, frame: u64) -> u64 {
    let numerator =
        u128::from(frame) * u128::from(SAMPLE_RATE) * u128::from(rate.denominator.max(1));
    let denominator = u128::from(rate.numerator.max(1));
    let quotient = numerator / denominator;
    let remainder = numerator % denominator;
    let doubled = remainder * 2;
    let rounded = if doubled > denominator || (doubled == denominator && quotient % 2 == 1) {
        quotient + 1
    } else {
        quotient
    };
    u64::try_from(rounded).unwrap_or(u64::MAX)
}

/// Samples per channel of a track of `frames` frames at this rate:
/// the same policy applied to the total, never the sum of increments.
pub fn total_samples_per_channel(rate: FrameRate, frames: u32) -> u64 {
    sample_at_frame(rate, u64::from(frames))
}

/// Sorts the marks and rejects duplicates and those outside the montage.
pub fn resolve_marks(marks: &[u32], frames: u32) -> Result<Vec<u32>, SoundError> {
    let mut sorted: Vec<u32> = marks.to_vec();
    sorted.sort_unstable();
    for pair in sorted.windows(2) {
        if pair[0] == pair[1] {
            return Err(SoundError::new(
                INVALID_MARKS,
                format!("$.marks: mark {} is duplicated", pair[0]),
            ));
        }
    }
    for mark in &sorted {
        if *mark >= frames {
            return Err(SoundError::new(
                MARK_OUT_OF_RANGE,
                format!(
                    "$.marks: frame {mark} is outside the montage of {frames} frames [0, {frames})"
                ),
            ));
        }
    }
    Ok(sorted)
}

/// Default marks: the cuts, i.e. the start of each shot
/// except the first, in the montage clock.
pub fn cuts_marks(film: &Film) -> Vec<u32> {
    film.shots.iter().skip(1).map(|shot| shot.start).collect()
}

/// Reads the marks from a JSON text and validates them against the montage.
pub fn parse_marks(text: &str, frames: u32) -> Result<Vec<u32>, SoundError> {
    let value: serde_json::Value = serde_json::from_str(text).map_err(|e| {
        SoundError::new(
            INVALID_MARKS,
            format!("The marks file is not valid JSON: {e}"),
        )
    })?;
    let items = match &value {
        serde_json::Value::Array(items) => items.clone(),
        serde_json::Value::Object(map) => match map.get("marks") {
            Some(serde_json::Value::Array(items)) => items.clone(),
            _ => {
                return Err(SoundError::new(
                    INVALID_MARKS,
                    "$: expected a list of frames or an object {\"marks\":[...]}",
                ));
            }
        },
        _ => {
            return Err(SoundError::new(
                INVALID_MARKS,
                "$: expected a list of frames or an object {\"marks\":[...]}",
            ));
        }
    };
    let mut seen: BTreeSet<i64> = BTreeSet::new();
    let mut marks: Vec<u32> = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let Some(frame) = item.as_i64() else {
            return Err(SoundError::new(
                INVALID_MARKS,
                format!("$.marks[{index}]: expected an integer frame, got {item}"),
            ));
        };
        if frame < 0 {
            return Err(SoundError::new(
                MARK_OUT_OF_RANGE,
                format!("$.marks[{index}]: frame {frame} is negative"),
            ));
        }
        if frame >= i64::from(frames) {
            return Err(SoundError::new(
                MARK_OUT_OF_RANGE,
                format!(
                    "$.marks[{index}]: frame {frame} is outside the montage of {frames} frames [0, {frames})"
                ),
            ));
        }
        if !seen.insert(frame) {
            return Err(SoundError::new(
                INVALID_MARKS,
                format!("$.marks[{index}]: mark {frame} is duplicated"),
            ));
        }
        marks.push(frame as u32);
    }
    marks.sort_unstable();
    Ok(marks)
}

/// Reads and validates the marks file; the path heads every cause.
pub fn parse_marks_file(path: &Path, frames: u32) -> Result<Vec<u32>, SoundError> {
    let text = fs::read_to_string(path).map_err(|e| {
        SoundError::new(
            INVALID_MARKS,
            format!("Cannot read {}: {e}", path.display()),
        )
    })?;
    parse_marks(&text, frames)
        .map_err(|e| SoundError::new(e.code, format!("{}: {}", path.display(), e.message)))
}

/// Integer pulse value at its sample `index` (`0` at the onset).
/// Crate-visible since SAI-190 so the narration mix reuses the one
/// pulse definition instead of re-deriving it.
pub(crate) fn pulse_value(index: u64) -> i32 {
    let envelope = PULSE_LEN_SAMPLES - index;
    let magnitude = PULSE_AMPLITUDE * envelope as i32 / PULSE_LEN_SAMPLES as i32;
    if (index / PULSE_HALF_PERIOD).is_multiple_of(2) {
        magnitude
    } else {
        -magnitude
    }
}

/// Writes the 44-byte RIFF/WAVE header for `total` samples.
fn write_header<W: Write>(out: &mut W, total: u64) -> Result<(), SoundError> {
    let data_bytes = u32::try_from(total * u64::from(CHANNELS) * 2)
        .map_err(|_| SoundError::new(IO_ERROR, "The track exceeds the maximum WAV size"))?;
    let mut header = [0u8; 44];
    header[0..4].copy_from_slice(b"RIFF");
    header[4..8].copy_from_slice(&(36 + data_bytes).to_le_bytes());
    header[8..12].copy_from_slice(b"WAVE");
    header[12..16].copy_from_slice(b"fmt ");
    header[16..20].copy_from_slice(&16u32.to_le_bytes());
    header[20..22].copy_from_slice(&1u16.to_le_bytes());
    header[22..24].copy_from_slice(&CHANNELS.to_le_bytes());
    header[24..28].copy_from_slice(&SAMPLE_RATE.to_le_bytes());
    header[28..32].copy_from_slice(&(SAMPLE_RATE * u32::from(CHANNELS) * 2).to_le_bytes());
    header[32..34].copy_from_slice(&(CHANNELS * 2).to_le_bytes());
    header[34..36].copy_from_slice(&BITS_PER_SAMPLE.to_le_bytes());
    header[36..40].copy_from_slice(b"data");
    header[40..44].copy_from_slice(&data_bytes.to_le_bytes());
    out.write_all(&header)
        .map_err(|e| SoundError::new(IO_ERROR, format!("Cannot write the WAV header: {e}")))
}

/// Dumps `total` stereo samples mixing the active pulses.
///
/// Walks the samples once, in blocks: it does not materialize the
/// whole track in memory whatever its duration.
fn write_pcm<W: Write>(out: &mut W, total: u64, starts: &[u64]) -> Result<(), SoundError> {
    const CHUNK_SAMPLES: u64 = 8192;
    let mut buffer: Vec<u8> = Vec::with_capacity((CHUNK_SAMPLES * 4) as usize);
    let mut next = 0usize;
    let mut active: Vec<u64> = Vec::new();
    for sample in 0..total {
        while next < starts.len() && starts[next] <= sample {
            active.push(starts[next]);
            next += 1;
        }
        active.retain(|&start| sample - start < PULSE_LEN_SAMPLES);
        let mut value: i32 = 0;
        for &start in &active {
            value += pulse_value(sample - start);
        }
        let value = value.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        buffer.extend_from_slice(&value.to_le_bytes());
        buffer.extend_from_slice(&value.to_le_bytes());
        if buffer.len() as u64 >= CHUNK_SAMPLES * 4 {
            out.write_all(&buffer).map_err(|e| {
                SoundError::new(IO_ERROR, format!("Cannot write the sound track: {e}"))
            })?;
            buffer.clear();
        }
    }
    if !buffer.is_empty() {
        out.write_all(&buffer)
            .map_err(|e| SoundError::new(IO_ERROR, format!("Cannot write the sound track: {e}")))?;
    }
    Ok(())
}

/// Writes the full WAV and returns the per-channel total and the marks
/// resolved to their exact sample, in frame order.
pub fn write_wav<W: Write>(
    out: &mut W,
    rate: FrameRate,
    frames: u32,
    marks: &[u32],
) -> Result<(u64, Vec<ResolvedMark>), SoundError> {
    let marks = resolve_marks(marks, frames)?;
    let total = total_samples_per_channel(rate, frames);
    let resolved: Vec<ResolvedMark> = marks
        .iter()
        .map(|&frame| ResolvedMark {
            frame,
            sample: sample_at_frame(rate, u64::from(frame)),
        })
        .collect();
    let starts: Vec<u64> = resolved.iter().map(|mark| mark.sample).collect();
    write_header(out, total)?;
    write_pcm(out, total, &starts)?;
    Ok((total, resolved))
}

/// Reserve a temporary name next to the destination, clobbering nothing
/// existing (same precedent as `guide::reserve_temp`).
fn reserve_temp(dest: &Path, suffix: &str) -> Result<PathBuf, SoundError> {
    let dir = dest.parent().map_or_else(|| Path::new("."), Path::new);
    for i in 0..1000u32 {
        let candidate = dir.join(format!(".sound.tmp-{}-{i}{suffix}", std::process::id()));
        match fs::File::create_new(&candidate) {
            Ok(_) => return Ok(candidate),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(SoundError::new(
                    IO_ERROR,
                    format!(
                        "Cannot create the temporary file next to {}: {e}",
                        dest.display()
                    ),
                ));
            }
        }
    }
    Err(SoundError::new(
        IO_ERROR,
        format!("No free temporary name remains next to {}", dest.display()),
    ))
}

fn remove_quiet(path: &Path) {
    let _ = fs::remove_file(path);
}

/// Publish a temporary file to its destination without overwriting: the hard link
/// fails if the destination appeared meanwhile (precedent `guide::publish`).
fn publish(temp: &Path, dest: &Path) -> Result<(), SoundError> {
    match fs::hard_link(temp, dest) {
        Ok(()) => {
            remove_quiet(temp);
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(SoundError::new(
            DESTINATION_EXISTS,
            format!("The destination already exists: {}", dest.display()),
        )),
        Err(e) => Err(SoundError::new(
            IO_ERROR,
            format!("Cannot publish {}: {e}", dest.display()),
        )),
    }
}

/// Generate the guide track of `film_path` into `dest` (WAV PCM s16le at
/// 48 kHz). Without `marks_path` the marks are the montage cuts; with
/// it, those of the validated JSON file. Never overwrites the destination.
pub fn run(
    film_path: &str,
    dest: &str,
    marks_path: Option<&Path>,
) -> Result<SoundReport, SoundError> {
    let dest_path = Path::new(dest);
    if dest_path.exists() {
        return Err(SoundError::new(
            DESTINATION_EXISTS,
            format!("The destination already exists: {dest}"),
        ));
    }
    let film = film::load(film_path).map_err(film_err)?;
    let frames = film.frames();
    let rate = film.rate();
    let (marks, marks_source) = match marks_path {
        Some(path) => (
            parse_marks_file(path, frames)?,
            format!("file:{}", path.display()),
        ),
        None => (cuts_marks(&film), "cuts".to_string()),
    };
    let temp = reserve_temp(dest_path, ".wav.part")?;
    let written = (|| -> Result<(u64, Vec<ResolvedMark>), SoundError> {
        // The temporary file was already reserved by `reserve_temp`; truncating is safe.
        let mut file = fs::File::create(&temp).map_err(|e| {
            SoundError::new(
                IO_ERROR,
                format!("Cannot create the sound temporary file: {e}"),
            )
        })?;
        let outcome = write_wav(&mut file, rate, frames, &marks);
        let synced = file
            .sync_all()
            .map_err(|e| SoundError::new(IO_ERROR, format!("Cannot close the sound track: {e}")));
        match (outcome, synced) {
            (Ok(pair), Ok(())) => Ok(pair),
            (Err(e), _) => Err(e),
            (Ok(_), Err(e)) => Err(e),
        }
    })();
    let (total, resolved) = match written {
        Ok(pair) => pair,
        Err(e) => {
            remove_quiet(&temp);
            return Err(e);
        }
    };
    let mut events: Vec<SoundEvent> = Vec::with_capacity(resolved.len());
    for mark in &resolved {
        match film.locate(mark.frame) {
            Ok(placement) => events.push(SoundEvent {
                frame: mark.frame,
                sample: mark.sample,
                shot: placement.shot.id.to_string(),
            }),
            Err(e) => {
                remove_quiet(&temp);
                return Err(film_err(e));
            }
        }
    }
    if let Err(e) = publish(&temp, dest_path) {
        remove_quiet(&temp);
        return Err(e);
    }
    Ok(SoundReport {
        schema: SCHEMA,
        film: film.film.to_string(),
        track: dest.to_string(),
        frame_rate: rate,
        sample_rate: SAMPLE_RATE,
        channels: CHANNELS,
        bits_per_sample: BITS_PER_SAMPLE,
        frames,
        samples_per_channel: total,
        duration: film.duration(),
        marks_source,
        rounding_policy: ROUNDING_POLICY,
        pulse_length_samples: PULSE_LEN_SAMPLES,
        events,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static SEQ: AtomicU32 = AtomicU32::new(0);

    fn tmpdir(name: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("sai015-sound-{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn example(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("examples")
            .join(name)
    }

    /// Minimal WAV parser independent of the writer: reads the header
    /// by offset and decodes interleaved `s16le`.
    fn parse_wav(bytes: &[u8]) -> (u16, u32, u16, Vec<i16>) {
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(
            u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize,
            bytes.len() - 8
        );
        assert_eq!(&bytes[8..12], b"WAVE");
        assert_eq!(&bytes[12..16], b"fmt ");
        assert_eq!(u16::from_le_bytes(bytes[20..22].try_into().unwrap()), 1);
        let channels = u16::from_le_bytes(bytes[22..24].try_into().unwrap());
        let rate = u32::from_le_bytes(bytes[24..28].try_into().unwrap());
        let bits = u16::from_le_bytes(bytes[34..36].try_into().unwrap());
        assert_eq!(&bytes[36..40], b"data");
        let data_len = u32::from_le_bytes(bytes[40..44].try_into().unwrap()) as usize;
        assert_eq!(44 + data_len, bytes.len());
        let samples = bytes[44..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| i16::from_le_bytes(*pair))
            .collect();
        (channels, rate, bits, samples)
    }

    fn render_bytes(rate: FrameRate, frames: u32, marks: &[u32]) -> Vec<u8> {
        let mut bytes: Vec<u8> = Vec::new();
        write_wav(&mut bytes, rate, frames, marks).unwrap();
        bytes
    }

    fn channel0(samples: &[i16], index: u64) -> i16 {
        samples[index as usize * usize::from(CHANNELS)]
    }

    const RATE_24: FrameRate = FrameRate {
        numerator: 24,
        denominator: 1,
    };

    /// AC1: 960 frames at 24 fps = 40 s → 1920000 samples/channel,
    /// with the F576 pulse at 1152000 and the F720 pulse at 1440000.
    #[test]
    fn ac1_step_40s_has_1920000_samples_and_exact_marks() {
        let film = film::load(example("paso.json").to_str().unwrap()).unwrap();
        assert_eq!(film.frames(), 960);
        let marks = cuts_marks(&film);
        assert_eq!(
            marks,
            [72, 144, 192, 288, 360, 432, 480, 576, 648, 720, 816, 888]
        );
        let bytes = render_bytes(film.rate(), film.frames(), &marks);
        let (channels, rate, bits, samples) = parse_wav(&bytes);
        assert_eq!((channels, rate, bits), (2, 48_000, 16));
        assert_eq!(samples.len() as u64 / u64::from(channels), 1_920_000);
        for (index, pair) in samples.as_chunks::<2>().0.iter().enumerate() {
            assert_eq!(pair[0], pair[1], "identical channels at {index}");
        }
        for &frame in &marks {
            let onset = u64::from(frame) * 2000;
            assert_eq!(channel0(&samples, onset), 24_000, "onset F{frame}");
            assert_eq!(channel0(&samples, onset - 1), 0, "silence before F{frame}");
            assert_eq!(channel0(&samples, onset + 960), 0, "end of pulse F{frame}");
        }
        assert_eq!(channel0(&samples, 1_152_000), 24_000);
        assert_eq!(channel0(&samples, 1_440_000), 24_000);
        // Nothing sounds outside the declared pulse windows.
        let windows: Vec<(u64, u64)> = marks
            .iter()
            .map(|&f| (u64::from(f) * 2000, u64::from(f) * 2000 + 960))
            .collect();
        for index in 0..1_920_000u64 {
            let inside = windows.iter().any(|&(a, b)| a <= index && index < b);
            assert_eq!(channel0(&samples, index) != 0, inside, "sample {index}");
        }
    }

    /// AC2: moving or deleting a mark only alters its window; the rest
    /// of the track stays identical sample by sample.
    #[test]
    fn ac2_editing_one_mark_moves_only_its_pulse() {
        let base = render_bytes(RATE_24, 960, &[576, 720]);
        let moved = render_bytes(RATE_24, 960, &[576, 721]);
        let removed = render_bytes(RATE_24, 960, &[576]);
        let (_, _, _, base_pcm) = parse_wav(&base);
        let (_, _, _, moved_pcm) = parse_wav(&moved);
        let (_, _, _, removed_pcm) = parse_wav(&removed);
        assert_eq!(base_pcm.len(), moved_pcm.len());
        assert_eq!(base_pcm.len(), removed_pcm.len());
        let in_window = |index: u64, starts: &[u64]| {
            starts
                .iter()
                .any(|&start| start <= index && index < start + PULSE_LEN_SAMPLES)
        };
        // F720 → F721: the diff lives in the join of both windows.
        let old_start = 720 * 2000u64;
        let new_start = 721 * 2000u64;
        for index in 0..1_920_000u64 {
            let changed = channel0(&base_pcm, index) != channel0(&moved_pcm, index);
            let allowed = in_window(index, &[old_start, new_start]);
            assert_eq!(changed, allowed, "sample {index}");
        }
        assert_eq!(channel0(&moved_pcm, new_start), 24_000);
        assert_eq!(channel0(&moved_pcm, old_start), 0);
        assert_eq!(channel0(&moved_pcm, 1_152_000), 24_000);
        // Deleting F720: the diff lives only in its old window.
        for index in 0..1_920_000u64 {
            let changed = channel0(&base_pcm, index) != channel0(&removed_pcm, index);
            let allowed = in_window(index, &[old_start]);
            assert_eq!(changed, allowed, "sample {index}");
        }
        assert_eq!(channel0(&removed_pcm, old_start), 0);
        assert_eq!(channel0(&removed_pcm, 1_152_000), 24_000);
    }

    /// AC2: the exact half-even policy does not drift with fractional
    /// rates, not even at distant marks.
    #[test]
    fn ac2_fractional_rounding_without_drift() {
        // 30000/1001: 1601.6 exact samples/frame. Accumulating the
        // rounded increment (1602) at F99999 would give 160198398: the
        // drift would be 40000 samples (0.83 s). The policy computes
        // each mark from its frame: 99999*48000*1001/30000 =
        // 800791992/5 = 160158398.4 → 160158398.
        let rate = FrameRate {
            numerator: 30_000,
            denominator: 1001,
        };
        assert_eq!(sample_at_frame(rate, 1), 1602);
        assert_eq!(sample_at_frame(rate, 2), 3203);
        assert_eq!(sample_at_frame(rate, 3), 4805);
        assert_eq!(sample_at_frame(rate, 5), 8008);
        assert_eq!(sample_at_frame(rate, 99_999), 160_158_398);
        assert_eq!(sample_at_frame(rate, 100_000), 160_160_000);
        assert_eq!(total_samples_per_channel(rate, 300), 480_480);
        // Exact ties at .5 with 32000/1001 (1501.5 samples/frame):
        // half-even rounds down at F3 (4504.5 → 4504) where half-up would give 4505.
        let tie = FrameRate {
            numerator: 32_000,
            denominator: 1001,
        };
        assert_eq!(sample_at_frame(tie, 1), 1502);
        assert_eq!(sample_at_frame(tie, 2), 3003);
        assert_eq!(sample_at_frame(tie, 3), 4504);
        assert_eq!(sample_at_frame(tie, 5), 7508);
        // With an integer rate there is no rounding: exact multiples.
        assert_eq!(sample_at_frame(RATE_24, 576), 1_152_000);
        assert_eq!(sample_at_frame(RATE_24, 720), 1_440_000);
        assert_eq!(total_samples_per_channel(RATE_24, 960), 1_920_000);
    }

    /// AC2 on the rendered track: a late mark at 30000/1001 sounds
    /// at the sample dictated by the exact fraction (299*8008/5 = 478878.4).
    #[test]
    fn ac2_distant_pulse_lands_on_its_exact_sample() {
        let rate = FrameRate {
            numerator: 30_000,
            denominator: 1001,
        };
        let bytes = render_bytes(rate, 300, &[299]);
        let (_, _, _, samples) = parse_wav(&bytes);
        assert_eq!(samples.len() as u64 / 2, 480_480);
        assert_eq!(channel0(&samples, 478_878), 24_000);
        assert_eq!(channel0(&samples, 478_877), 0);
    }

    /// AC3: negative, equal to the duration, nonexistent or repeated: the
    /// mark is rejected with code, JSON path and cause.
    #[test]
    fn ac3_out_of_range_marks_are_rejected() {
        let err = parse_marks("[-1]", 960).unwrap_err();
        assert_eq!(err.code, MARK_OUT_OF_RANGE);
        assert!(err.message.contains("$.marks[0]"), "{}", err.message);
        assert!(err.message.contains("-1"), "{}", err.message);
        let err = parse_marks("[960]", 960).unwrap_err();
        assert_eq!(err.code, MARK_OUT_OF_RANGE, "{}", err.message);
        assert!(err.message.contains("960"), "{}", err.message);
        let err = parse_marks("[100000]", 960).unwrap_err();
        assert_eq!(err.code, MARK_OUT_OF_RANGE);
        let err = parse_marks("[576.5]", 960).unwrap_err();
        assert_eq!(err.code, INVALID_MARKS, "{}", err.message);
        let err = parse_marks("[576, 576]", 960).unwrap_err();
        assert_eq!(err.code, INVALID_MARKS, "{}", err.message);
        assert!(err.message.contains("$.marks[1]"), "{}", err.message);
        // File order does not matter: the output is sorted.
        assert_eq!(parse_marks("[720, 576]", 960).unwrap(), [576, 720]);
        assert_eq!(
            parse_marks("{\"marks\": [720, 576]}", 960).unwrap(),
            [576, 720]
        );
        assert_eq!(parse_marks("[]", 960).unwrap(), Vec::<u32>::new());
        // The same guard covers direct synthesis.
        let mut sink: Vec<u8> = Vec::new();
        let err = write_wav(&mut sink, RATE_24, 960, &[960]).unwrap_err();
        assert_eq!(err.code, MARK_OUT_OF_RANGE);
        let err = write_wav(&mut sink, RATE_24, 960, &[720, 720]).unwrap_err();
        assert_eq!(err.code, INVALID_MARKS);
    }

    /// AC3: an occupied destination is not touched and no temporaries remain.
    #[test]
    fn ac3_occupied_destination_stays_intact() {
        let dir = tmpdir("occupied");
        let dest = dir.join("track.wav");
        fs::write(&dest, b"original").unwrap();
        let err = run(
            example("paso.json").to_str().unwrap(),
            dest.to_str().unwrap(),
            None,
        )
        .unwrap_err();
        assert_eq!(err.code, DESTINATION_EXISTS);
        assert_eq!(fs::read(&dest).unwrap(), b"original");
        let names: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
            .collect();
        assert_eq!(names, ["track.wav"]);
        let _ = fs::remove_dir_all(&dir);
    }

    /// The full command publishes the track and lists the events with their
    /// shot; the declared duration is the exact fraction of the montage.
    #[test]
    fn command_publishes_track_and_listing() {
        let dir = tmpdir("command");
        let dest = dir.join("step.wav");
        let report = run(
            example("paso.json").to_str().unwrap(),
            dest.to_str().unwrap(),
            None,
        )
        .unwrap();
        assert_eq!(report.samples_per_channel, 1_920_000);
        assert_eq!(report.marks_source, "cuts");
        assert_eq!(report.rounding_policy, ROUNDING_POLICY);
        assert_eq!(report.events.len(), 12);
        let f576 = report.events.iter().find(|e| e.frame == 576).unwrap();
        assert_eq!(f576.sample, 1_152_000);
        assert_eq!(f576.shot, "S09");
        let f720 = report.events.iter().find(|e| e.frame == 720).unwrap();
        assert_eq!(f720.sample, 1_440_000);
        assert_eq!(f720.shot, "S11");
        assert_eq!(fs::metadata(&dest).unwrap().len(), 44 + 1_920_000 * 4);
        let _ = fs::remove_dir_all(&dir);
    }
}
