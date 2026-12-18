//! Pista guía PCM de pulsos en las uniones del montaje (SAI-015).
//!
//! Formato elegido: WAV PCM `s16le`, 48 kHz, estéreo, escrito por este
//! módulo sin invocar FFmpeg, red ni créditos. Es la opción que conserva
//! la muestra exacta: un códec como AAC añade retardo de codificación y
//! desplazaría el onset, así que la pista nunca se muxa dentro del MP4;
//! `guide --sonido` la publica como fichero hermano `<guía>.sound.wav`.
//! Ambos canales llevan el mismo pulso (compatible con mono al mezclar).
//!
//! Las marcas son fotogramas del reloj de montaje, ancladas al fotograma
//! global y no al índice de ningún evento: editar un corte no las mueve.
//! Sin fichero de marcas se toman los inicios de plano salvo el primero
//! (los cortes del montaje). Con `--marcas` mandan las del fichero JSON:
//! una lista `[576, 720]` o un objeto `{"marks": [576, 720]}`. Editar ese
//! fichero (mover o borrar una entrada) regenera la pista completa y solo
//! cambia la ventana del pulso editado; el resto queda muestra a muestra.
//!
//! Política de redondeo fotograma → muestra (decisión central de
//! SAI-015): `round_half_even(frame * 48000 * denominador / numerador)`
//! calculado en `u128` con la fracción exacta de `film::FrameRate`, de
//! forma independiente por marca y sin flotantes ni acumulación entre
//! eventos. El empate exacto en `.5` cae en la muestra par más cercana
//! (mitad-par): es insesgado sobre muchas marcas y determinista. Como
//! cada marca se calcula desde su fotograma global, el error de redondeo
//! de una nunca se arrastra a las siguientes (sin deriva); a `30000/1001`
//! el fotograma 99999 cae en 160158398 aunque sumar el incremento
//! redondeado (1602 por fotograma) daría 160198398. La duración total en
//! muestras aplica la misma política al número total de fotogramas. Con
//! una tasa entera el resultado es exacto: a 24 fps, F576 → 1152000 y
//! F720 → 1440000.
//!
//! Cada pulso dura 960 muestras (20 ms): portadora cuadrada de 1 kHz con
//! decaimiento lineal en aritmética entera, cuyo primer valor es la
//! amplitud máxima (24000). El inicio es por tanto inequívoco en la
//! muestra declarada, sin buscar un umbral. Si dos pulsos se solapan
//! suman y se saturan a `i16`; un pulso que asoma al final se trunca.
use crate::film::{self, Film, FrameRate, TimeFraction};
use serde::Serialize;
use std::collections::BTreeSet;
use std::error::Error;
use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Identificador del esquema del informe de sonido.
pub const SCHEMA: &str = "saiakera.sound.v1";
/// Muestras por segundo de la pista PCM.
pub const SAMPLE_RATE: u32 = 48_000;
/// Canales de la pista PCM (ambos idénticos).
pub const CHANNELS: u16 = 2;
/// Bits por muestra (PCM con signo `s16le`).
pub const BITS_PER_SAMPLE: u16 = 16;
/// Duración de cada pulso en muestras (20 ms a 48 kHz).
pub const PULSE_LEN_SAMPLES: u64 = 960;
/// Declaración machine-readable de la política de redondeo.
pub const ROUNDING_POLICY: &str = "round_half_even_exact_rational";
/// El destino ya existe y no se toca.
pub const DESTINATION_EXISTS: &str = "destination_exists";
/// El fichero de marcas no cumple el formato o trae repetidas.
pub const INVALID_MARKS: &str = "invalid_marks";
/// Una marca cae fuera del montaje (`[0, frames)` en fotogramas).
pub const MARK_OUT_OF_RANGE: &str = "mark_out_of_range";
/// Fallo de entrada/salida al publicar la pista.
pub const IO_ERROR: &str = "io_error";

const PULSE_AMPLITUDE: i32 = 24_000;
/// Medio periodo de la portadora de 1 kHz a 48 kHz, en muestras.
const PULSE_HALF_PERIOD: u64 = 24;

/// Error de sonido con código estable para el cliente.
#[derive(Debug, Clone)]
pub struct SoundError {
    /// Código estable, legible sin interpretar texto humano.
    pub code: &'static str,
    /// Explicación para la persona que lee el error.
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

/// Marca ya resuelta: fotograma de montaje y su muestra exacta de inicio.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct ResolvedMark {
    /// Fotograma del montaje declarado.
    pub frame: u32,
    /// Muestra por canal en la que empieza el pulso.
    pub sample: u64,
}

/// Informe del comando `sonido`: la pista publicada y su listado de eventos.
#[derive(Clone, Debug, Serialize)]
pub struct SoundReport {
    /// Identificador del esquema de sonido.
    pub schema: &'static str,
    /// Identificador de la película.
    pub film: String,
    /// Ruta de la pista WAV publicada.
    pub track: String,
    /// Tasa de fotogramas racional efectiva del montaje.
    pub frame_rate: FrameRate,
    /// Muestras por segundo de la pista.
    pub sample_rate: u32,
    /// Canales de la pista.
    pub channels: u16,
    /// Bits por muestra.
    pub bits_per_sample: u16,
    /// Fotogramas del montaje.
    pub frames: u32,
    /// Muestras por canal de la pista completa (duración redondeada).
    pub samples_per_channel: u64,
    /// Duración exacta del montaje en segundos fraccionarios.
    pub duration: TimeFraction,
    /// Procedencia de las marcas: `cuts` o `file:<ruta>`.
    pub marks_source: String,
    /// Política de redondeo fotograma → muestra aplicada.
    pub rounding_policy: &'static str,
    /// Duración de cada pulso en muestras.
    pub pulse_length_samples: u64,
    /// Listado de eventos, en orden de fotograma.
    pub events: Vec<SoundEvent>,
}

/// Evento del listado: una marca con su muestra y su plano.
#[derive(Clone, Debug, Serialize)]
pub struct SoundEvent {
    /// Fotograma del montaje declarado.
    pub frame: u32,
    /// Muestra por canal en la que empieza el pulso.
    pub sample: u64,
    /// Plano del montaje al que pertenece el fotograma.
    pub shot: String,
}

/// Muestra por canal en la que empieza el fotograma `frame`.
///
/// Aritmética exacta en `u128`: `frame * 48000 * denominador /
/// numerador`, redondeada al entero más próximo con empate a la muestra
/// par (`round_half_even`). Sin flotantes y sin estado entre llamadas:
/// dos marcas con el mismo fotograma siempre caen en la misma muestra.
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

/// Muestras por canal de una pista de `frames` fotogramas a esta tasa:
/// la misma política aplicada al total, nunca la suma de incrementos.
pub fn total_samples_per_channel(rate: FrameRate, frames: u32) -> u64 {
    sample_at_frame(rate, u64::from(frames))
}

/// Ordena las marcas y rechaza duplicadas y las que salen del montaje.
pub fn resolve_marks(marks: &[u32], frames: u32) -> Result<Vec<u32>, SoundError> {
    let mut sorted: Vec<u32> = marks.to_vec();
    sorted.sort_unstable();
    for pair in sorted.windows(2) {
        if pair[0] == pair[1] {
            return Err(SoundError::new(
                INVALID_MARKS,
                format!("$.marks: la marca {} está repetida", pair[0]),
            ));
        }
    }
    for mark in &sorted {
        if *mark >= frames {
            return Err(SoundError::new(
                MARK_OUT_OF_RANGE,
                format!(
                    "$.marks: el fotograma {mark} está fuera del montaje de {frames} fotogramas [0, {frames})"
                ),
            ));
        }
    }
    Ok(sorted)
}

/// Marcas por defecto: los cortes, es decir el inicio de cada plano
/// salvo el primero, en el reloj de montaje.
pub fn cuts_marks(film: &Film) -> Vec<u32> {
    film.shots.iter().skip(1).map(|shot| shot.start).collect()
}

/// Lee las marcas de un texto JSON y las valida contra el montaje.
pub fn parse_marks(text: &str, frames: u32) -> Result<Vec<u32>, SoundError> {
    let value: serde_json::Value = serde_json::from_str(text).map_err(|e| {
        SoundError::new(
            INVALID_MARKS,
            format!("El fichero de marcas no es JSON válido: {e}"),
        )
    })?;
    let items = match &value {
        serde_json::Value::Array(items) => items.clone(),
        serde_json::Value::Object(map) => match map.get("marks") {
            Some(serde_json::Value::Array(items)) => items.clone(),
            _ => {
                return Err(SoundError::new(
                    INVALID_MARKS,
                    "$: se esperaba una lista de fotogramas o un objeto {\"marks\":[...]}",
                ));
            }
        },
        _ => {
            return Err(SoundError::new(
                INVALID_MARKS,
                "$: se esperaba una lista de fotogramas o un objeto {\"marks\":[...]}",
            ));
        }
    };
    let mut seen: BTreeSet<i64> = BTreeSet::new();
    let mut marks: Vec<u32> = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let Some(frame) = item.as_i64() else {
            return Err(SoundError::new(
                INVALID_MARKS,
                format!("$.marks[{index}]: se esperaba un entero de fotograma, llegó {item}"),
            ));
        };
        if frame < 0 {
            return Err(SoundError::new(
                MARK_OUT_OF_RANGE,
                format!("$.marks[{index}]: el fotograma {frame} es negativo"),
            ));
        }
        if frame >= i64::from(frames) {
            return Err(SoundError::new(
                MARK_OUT_OF_RANGE,
                format!(
                    "$.marks[{index}]: el fotograma {frame} está fuera del montaje de {frames} fotogramas [0, {frames})"
                ),
            ));
        }
        if !seen.insert(frame) {
            return Err(SoundError::new(
                INVALID_MARKS,
                format!("$.marks[{index}]: la marca {frame} está repetida"),
            ));
        }
        marks.push(frame as u32);
    }
    marks.sort_unstable();
    Ok(marks)
}

/// Lee y valida el fichero de marcas; la ruta preside cada causa.
pub fn parse_marks_file(path: &Path, frames: u32) -> Result<Vec<u32>, SoundError> {
    let text = fs::read_to_string(path).map_err(|e| {
        SoundError::new(
            INVALID_MARKS,
            format!("No se puede leer {}: {e}", path.display()),
        )
    })?;
    parse_marks(&text, frames)
        .map_err(|e| SoundError::new(e.code, format!("{}: {}", path.display(), e.message)))
}

/// Valor entero del pulso en su muestra `index` (`0` en el onset).
fn pulse_value(index: u64) -> i32 {
    let envelope = PULSE_LEN_SAMPLES - index;
    let magnitude = PULSE_AMPLITUDE * envelope as i32 / PULSE_LEN_SAMPLES as i32;
    if (index / PULSE_HALF_PERIOD).is_multiple_of(2) {
        magnitude
    } else {
        -magnitude
    }
}

/// Escribe la cabecera RIFF/WAVE de 44 bytes para `total` muestras.
fn write_header<W: Write>(out: &mut W, total: u64) -> Result<(), SoundError> {
    let data_bytes = u32::try_from(total * u64::from(CHANNELS) * 2)
        .map_err(|_| SoundError::new(IO_ERROR, "La pista supera el tamaño máximo de un WAV"))?;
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
    out.write_all(&header).map_err(|e| {
        SoundError::new(
            IO_ERROR,
            format!("No se puede escribir la cabecera WAV: {e}"),
        )
    })
}

/// Vuelca `total` muestras estéreo mezclando los pulsos activos.
///
/// Recorre las muestras una sola vez, en bloques: no materializa la
/// pista entera en memoria sea cual sea su duración.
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
                SoundError::new(
                    IO_ERROR,
                    format!("No se puede escribir la pista de sonido: {e}"),
                )
            })?;
            buffer.clear();
        }
    }
    if !buffer.is_empty() {
        out.write_all(&buffer).map_err(|e| {
            SoundError::new(
                IO_ERROR,
                format!("No se puede escribir la pista de sonido: {e}"),
            )
        })?;
    }
    Ok(())
}

/// Escribe el WAV completo y devuelve el total por canal y las marcas
/// resueltas a su muestra exacta, en orden de fotograma.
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

/// Reserva un nombre temporal junto al destino, sin pisar nada
/// existente (mismo precedente que `guide::reserve_temp`).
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
                        "No se puede crear el temporal junto a {}: {e}",
                        dest.display()
                    ),
                ));
            }
        }
    }
    Err(SoundError::new(
        IO_ERROR,
        format!(
            "No queda un nombre temporal libre junto a {}",
            dest.display()
        ),
    ))
}

fn remove_quiet(path: &Path) {
    let _ = fs::remove_file(path);
}

/// Publica un temporal en su destino sin sobrescribir: el enlace duro
/// falla si el destino apareció entretanto (precedente `guide::publish`).
fn publish(temp: &Path, dest: &Path) -> Result<(), SoundError> {
    match fs::hard_link(temp, dest) {
        Ok(()) => {
            remove_quiet(temp);
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(SoundError::new(
            DESTINATION_EXISTS,
            format!("El destino ya existe: {}", dest.display()),
        )),
        Err(e) => Err(SoundError::new(
            IO_ERROR,
            format!("No se puede publicar {}: {e}", dest.display()),
        )),
    }
}

/// Genera la pista guía de `film_path` en `dest` (WAV PCM s16le a
/// 48 kHz). Sin `marks_path` las marcas son los cortes del montaje; con
/// él, las del fichero JSON validado. Nunca sobrescribe el destino.
pub fn run(
    film_path: &str,
    dest: &str,
    marks_path: Option<&Path>,
) -> Result<SoundReport, SoundError> {
    let dest_path = Path::new(dest);
    if dest_path.exists() {
        return Err(SoundError::new(
            DESTINATION_EXISTS,
            format!("El destino ya existe: {dest}"),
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
        // El temporal ya quedó reservado por `reserve_temp`; truncar es seguro.
        let mut file = fs::File::create(&temp).map_err(|e| {
            SoundError::new(
                IO_ERROR,
                format!("No se puede crear el temporal de sonido: {e}"),
            )
        })?;
        let outcome = write_wav(&mut file, rate, frames, &marks);
        let synced = file.sync_all().map_err(|e| {
            SoundError::new(
                IO_ERROR,
                format!("No se puede cerrar la pista de sonido: {e}"),
            )
        });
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
            std::env::temp_dir().join(format!("sai015-sonido-{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn example(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("examples")
            .join(name)
    }

    /// Parser WAV mínimo e independiente del escritor: lee la cabecera
    /// por desplazamiento y decodifica `s16le` entrelazado.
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

    /// AC1: 960 fotogramas a 24 fps = 40 s → 1920000 muestras/canal,
    /// con el pulso de F576 en 1152000 y el de F720 en 1440000.
    #[test]
    fn ac1_paso_40s_tiene_1920000_muestras_y_marcas_exactas() {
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
            assert_eq!(pair[0], pair[1], "canales idénticos en {index}");
        }
        for &frame in &marks {
            let onset = u64::from(frame) * 2000;
            assert_eq!(channel0(&samples, onset), 24_000, "onset F{frame}");
            assert_eq!(
                channel0(&samples, onset - 1),
                0,
                "silencio antes de F{frame}"
            );
            assert_eq!(channel0(&samples, onset + 960), 0, "fin del pulso F{frame}");
        }
        assert_eq!(channel0(&samples, 1_152_000), 24_000);
        assert_eq!(channel0(&samples, 1_440_000), 24_000);
        // Nada suena fuera de las ventanas de pulso declaradas.
        let windows: Vec<(u64, u64)> = marks
            .iter()
            .map(|&f| (u64::from(f) * 2000, u64::from(f) * 2000 + 960))
            .collect();
        for index in 0..1_920_000u64 {
            let inside = windows.iter().any(|&(a, b)| a <= index && index < b);
            assert_eq!(channel0(&samples, index) != 0, inside, "muestra {index}");
        }
    }

    /// AC2: mover o borrar una marca solo altera su ventana; el resto
    /// de la pista queda idéntico muestra a muestra.
    #[test]
    fn ac2_editar_una_marca_solo_mueve_su_pulso() {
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
        // F720 → F721: el diff vive en la unión de ambas ventanas.
        let old_start = 720 * 2000u64;
        let new_start = 721 * 2000u64;
        for index in 0..1_920_000u64 {
            let changed = channel0(&base_pcm, index) != channel0(&moved_pcm, index);
            let allowed = in_window(index, &[old_start, new_start]);
            assert_eq!(changed, allowed, "muestra {index}");
        }
        assert_eq!(channel0(&moved_pcm, new_start), 24_000);
        assert_eq!(channel0(&moved_pcm, old_start), 0);
        assert_eq!(channel0(&moved_pcm, 1_152_000), 24_000);
        // Borrar F720: el diff vive solo en su ventana antigua.
        for index in 0..1_920_000u64 {
            let changed = channel0(&base_pcm, index) != channel0(&removed_pcm, index);
            let allowed = in_window(index, &[old_start]);
            assert_eq!(changed, allowed, "muestra {index}");
        }
        assert_eq!(channel0(&removed_pcm, old_start), 0);
        assert_eq!(channel0(&removed_pcm, 1_152_000), 24_000);
    }

    /// AC2: la política mitad-par exacta no deriva con tasas
    /// fraccionarias, ni siquiera en marcas lejanas.
    #[test]
    fn ac2_redondeo_fraccionario_sin_deriva() {
        // 30000/1001: 1601.6 muestras/fotograma exactas. Acumular el
        // incremento redondeado (1602) en F99999 daría 160198398: la
        // deriva sería de 40000 muestras (0,83 s). La política calcula
        // cada marca desde su fotograma: 99999*48000*1001/30000 =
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
        // Empates exactos en .5 con 32000/1001 (1501.5 muestras/fotograma):
        // mitad-par baja en F3 (4504.5 → 4504) donde mitad-arriba daría 4505.
        let tie = FrameRate {
            numerator: 32_000,
            denominator: 1001,
        };
        assert_eq!(sample_at_frame(tie, 1), 1502);
        assert_eq!(sample_at_frame(tie, 2), 3003);
        assert_eq!(sample_at_frame(tie, 3), 4504);
        assert_eq!(sample_at_frame(tie, 5), 7508);
        // Con tasa entera no hay redondeo: múltiplos exactos.
        assert_eq!(sample_at_frame(RATE_24, 576), 1_152_000);
        assert_eq!(sample_at_frame(RATE_24, 720), 1_440_000);
        assert_eq!(total_samples_per_channel(RATE_24, 960), 1_920_000);
    }

    /// AC2 en la pista renderizada: una marca tardía a 30000/1001 suena
    /// en la muestra que dicta la fracción exacta (299*8008/5 = 478878.4).
    #[test]
    fn ac2_pulso_lejano_cae_en_su_muestra_exacta() {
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

    /// AC3: negativa, igual a la duración, inexistente o repetida: la
    /// marca se rechaza con código, ruta JSON y causa.
    #[test]
    fn ac3_marcas_fuera_de_rango_se_rechazan() {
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
        // El orden del fichero no importa: la salida va ordenada.
        assert_eq!(parse_marks("[720, 576]", 960).unwrap(), [576, 720]);
        assert_eq!(
            parse_marks("{\"marks\": [720, 576]}", 960).unwrap(),
            [576, 720]
        );
        assert_eq!(parse_marks("[]", 960).unwrap(), Vec::<u32>::new());
        // La misma guarda cubre la síntesis directa.
        let mut sink: Vec<u8> = Vec::new();
        let err = write_wav(&mut sink, RATE_24, 960, &[960]).unwrap_err();
        assert_eq!(err.code, MARK_OUT_OF_RANGE);
        let err = write_wav(&mut sink, RATE_24, 960, &[720, 720]).unwrap_err();
        assert_eq!(err.code, INVALID_MARKS);
    }

    /// AC3: un destino ocupado no se toca y no quedan temporales.
    #[test]
    fn ac3_destino_ocupado_queda_intacto() {
        let dir = tmpdir("ocupado");
        let dest = dir.join("pista.wav");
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
        assert_eq!(names, ["pista.wav"]);
        let _ = fs::remove_dir_all(&dir);
    }

    /// El comando completo publica la pista y lista los eventos con su
    /// plano; la duración declarada es la fracción exacta del montaje.
    #[test]
    fn comando_publica_pista_y_listado() {
        let dir = tmpdir("comando");
        let dest = dir.join("paso.wav");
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
