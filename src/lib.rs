//! Superficie de biblioteca de Saiakera para SAI-032.
//!
//! Este incremento no cablea la CLI (`src/main.rs` queda intacto
//! hasta integrar SAI-034, criterio SAI-019), así que la única
//! superficie ejercitable es esta biblioteca: declara el módulo
//! `presupuesto` para que `tests/presupuesto.rs` ejercite la API
//! pública sin tocar el binario. Al integrar, el módulo puede
//! declararse en `main.rs` además o en su lugar; el fichero del
//! módulo no depende de esta raíz.
#![warn(missing_docs)]

pub mod presupuesto;
