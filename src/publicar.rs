//! Publicación de ficheros nuevos sin parciales (SAI-040).
//!
//! Escribir directamente sobre el destino final deja un informe a
//! medias si la escritura falla a mitad, y ocupar el nombre impide
//! reintentar. El patrón de este módulo escribe primero en un
//! temporal del mismo directorio, lo sincroniza y lo publica con un
//! enlace duro: el destino aparece completo o no aparece, y dos
//! escritores concurrentes no se pisan —el segundo enlace falla con
//! [`std::io::ErrorKind::AlreadyExists`] y el primero queda íntegro—.
//! Es el mismo patrón que `guide`, `sonido` y `modulos::ciego` ya
//! aplicaban a sus MP4 y documentos, extraído para reutilizarlo en
//! los informes que escribían con `create_new` sobre el destino.
//!
//! El error conserva su `kind`: quien llama mapea
//! `AlreadyExists` a su código de destino existente y el resto a su
//! error de E/S, sin cambiar los códigos que cada ruta ya emitía.
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Reserva un temporal junto al destino con `create_new`, sin pisar
/// nada existente, y devuelve su ruta y el fichero ya abierto.
fn reservar_temporal(dir: &Path, destino: &Path) -> io::Result<(PathBuf, File)> {
    for i in 0..1000u32 {
        let candidato = dir.join(format!(".saiakera-tmp-{}-{i}.part", std::process::id()));
        match File::create_new(&candidato) {
            Ok(fichero) => return Ok((candidato, fichero)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(io::Error::new(
                    e.kind(),
                    format!(
                        "No se puede crear el temporal junto a {}: {e}",
                        destino.display()
                    ),
                ));
            }
        }
    }
    Err(io::Error::other(format!(
        "No queda un nombre temporal libre junto a {}",
        destino.display()
    )))
}

/// Escribe un fichero nuevo en `destino` sin dejar parciales: el
/// contenido va a un temporal del mismo directorio (lo escribe
/// `escribir`), se sincroniza y se publica con enlace duro. Si
/// `escribir` o la sincronización fallan, el temporal se retira y
/// el destino nunca llega a existir por esta llamada. Si el destino
/// ya existe —antes o aparecido entretanto— el enlace falla con
/// `AlreadyExists` y el contenido previo no se toca.
pub fn publicar_nuevo(
    destino: &Path,
    escribir: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    let dir = destino
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let (temporal, mut fichero) = reservar_temporal(dir, destino)?;
    let escrito = escribir(&mut fichero).and_then(|()| fichero.sync_all());
    drop(fichero);
    if let Err(e) = escrito {
        let _ = fs::remove_file(&temporal);
        return Err(e);
    }
    match fs::hard_link(&temporal, destino) {
        Ok(()) => {
            let _ = fs::remove_file(&temporal);
            Ok(())
        }
        Err(e) => {
            let _ = fs::remove_file(&temporal);
            Err(e)
        }
    }
}

/// Publica `contenido`, ya completo en memoria, en un destino nuevo
/// (véase [`publicar_nuevo`]).
pub fn publicar_bytes(destino: &Path, contenido: &[u8]) -> io::Result<()> {
    publicar_nuevo(destino, |fichero| fichero.write_all(contenido))
}

/// Copia el fichero `origen`, completo en disco, a un destino nuevo
/// sin dejar una copia parcial ocupando el nombre final.
pub fn publicar_copia(origen: &Path, destino: &Path) -> io::Result<()> {
    let mut entrada = File::open(origen)?;
    publicar_nuevo(destino, |salida| {
        io::copy(&mut entrada, salida)?;
        Ok(())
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
            std::env::temp_dir().join(format!("sai040-publicar-{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn entradas(dir: &Path) -> Vec<String> {
        let mut nombres: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        nombres.sort();
        nombres
    }

    /// Éxito: el contenido completo queda publicado y no queda
    /// ningún temporal huérfano junto al destino.
    #[test]
    fn exito_publica_el_contenido_completo_sin_temporal() {
        let dir = tmpdir("exito");
        let dest = dir.join("informe.json");
        publicar_bytes(&dest, b"{\"ok\":true}\n").unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"{\"ok\":true}\n");
        assert_eq!(entradas(&dir), ["informe.json"]);
        let _ = fs::remove_dir_all(&dir);
    }

    /// Destino existente: se rechaza con `AlreadyExists` y el
    /// contenido previo queda intacto, sin temporal huérfano.
    #[test]
    fn destino_existente_queda_intacto() {
        let dir = tmpdir("existente");
        let dest = dir.join("informe.json");
        fs::write(&dest, b"contenido previo\n").unwrap();
        let err = publicar_bytes(&dest, b"contenido nuevo\n").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&dest).unwrap(), b"contenido previo\n");
        assert_eq!(entradas(&dir), ["informe.json"]);
        let _ = fs::remove_dir_all(&dir);
    }

    /// Fallo simulado a mitad de escritura: no aparece el destino
    /// final ni queda un temporal huérfano visible como final.
    #[test]
    fn fallo_a_mitad_no_deja_final_ni_temporal() {
        let dir = tmpdir("fallo");
        let dest = dir.join("informe.html");
        let err = publicar_nuevo(&dest, |fichero| {
            fichero.write_all(b"mitad del informe")?;
            Err(io::Error::other("fallo simulado de escritura"))
        })
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Other);
        assert!(!dest.exists());
        assert!(
            entradas(&dir).is_empty(),
            "sin temporales: {:?}",
            entradas(&dir)
        );
        let _ = fs::remove_dir_all(&dir);
    }

    /// Concurrencia: dos escritores sobre el mismo destino; uno
    /// publica completo y el otro falla, sin pisarse ni mezclarse.
    #[test]
    fn escritores_concurrentes_no_se_pisan() {
        let dir = tmpdir("concurrencia");
        let dest = dir.join("informe.txt");
        let a = dest.clone();
        let hilo_a = std::thread::spawn(move || publicar_bytes(&a, b"contenido A completo\n"));
        let b = dest.clone();
        let hilo_b = std::thread::spawn(move || publicar_bytes(&b, b"contenido B completo\n"));
        let ra = hilo_a.join().unwrap();
        let rb = hilo_b.join().unwrap();
        assert_eq!([ra.is_ok(), rb.is_ok()].iter().filter(|ok| **ok).count(), 1);
        let perdedor = if ra.is_ok() { &rb } else { &ra };
        assert_eq!(
            perdedor.as_ref().unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        let publicado = fs::read(&dest).unwrap();
        assert!(
            publicado == b"contenido A completo\n" || publicado == b"contenido B completo\n",
            "contenido íntegro de un solo escritor: {:?}",
            String::from_utf8_lossy(&publicado)
        );
        assert_eq!(entradas(&dir), ["informe.txt"]);
        let _ = fs::remove_dir_all(&dir);
    }

    /// La copia publica el contenido completo del origen.
    #[test]
    fn copia_publica_el_origen_completo() {
        let dir = tmpdir("copia");
        let origen = dir.join("origen.bin");
        fs::write(&origen, b"bytes del origen").unwrap();
        let dest = dir.join("copia.bin");
        publicar_copia(&origen, &dest).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"bytes del origen");
        assert_eq!(fs::read(&origen).unwrap(), b"bytes del origen");
        let _ = fs::remove_dir_all(&dir);
    }
}
