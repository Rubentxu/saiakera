//! Superficie de biblioteca provisional para SAI-033.
//!
//! Este incremento no cablea la CLI (`src/main.rs` queda intacto
//! hasta integrar SAI-035, criterio SAI-019), así que la única
//! superficie ejercitable es esta biblioteca: declara `presupuesto`
//! (SAI-032, del que `autorizacion` reutiliza sus tipos) y
//! `autorizacion` para que `tests/autorizacion.rs` ejercite la API
//! pública sin tocar el binario. Al integrar, el cableado declara
//! `autorizacion` en `main.rs` junto al comando correspondiente y
//! este fichero se retira, como hizo SAI-032 con su biblioteca
//! provisional; los ficheros de módulo no dependen de esta raíz.
//!
//! NOTA de integración: al declarar `autorizacion` en el binario
//! habrá que dar uso a su superficie (comando) o el binario
//! acumulará código muerto; la consolidación es del cableado.
#![warn(missing_docs)]

/// Simulador local persistente de autorizaciones (SAI-033).
pub mod autorizacion;
/// Comparador de presupuestos (SAI-032), reutilizado por `autorizacion`.
pub mod presupuesto;
