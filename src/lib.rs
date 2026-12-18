//! Contrato público de Saiakera para consumidores externos (SAI-023).
//!
//! Un consumidor Rust fuera del binario (por ejemplo
//! `examples/sai023_puente.rs`) construye escenas y películas con los
//! tipos de esta biblioteca y emite el JSON que la CLI ya abre, sin
//! recompilar el motor, sin GPU y sin proveedor de IA.
//!
//! Desde SAI-044 hay un único núcleo: esta biblioteca declara todos
//! los módulos de dominio y el binario (`src/main.rs`) es fino —
//! consume el crate `saiakera` y solo conserva el cableado CLI
//! (banderas, lectores acotados, tipos de la nota del director) y sus
//! tests de cableado. CLI y SDK comparten así una única identidad de
//! tipos, sin redeclarar módulos. Los ítems `pub(crate)` que antes
//! obligaban a la doble declaración no cruzan la frontera: los tests
//! del planificador y la caché (`src/tests.rs`) viven ahora en esta
//! biblioteca, en el mismo crate que los define, y el test de
//! `split_cache` vive en el binario junto a su función, con el mismo
//! nombre y las mismas aserciones. La superficie MCP vive tras la
//! feature `mcp`, igual que antes.
//!
//! SAI-036 añadió mecánicamente `autorizacion`, `estilo`,
//! `peticion`, `presupuesto` y `tramite`: el trámite compone esos
//! cuatro módulos y necesita sus tipos públicos en la misma
//! superficie. Su cableado CLI (`tramite ejecutar|estado` en el
//! binario, sobre el mismo fichero fuente) llegó tras integrar
//! SAI-030, con `SimuladorTransporte` como único adaptador.
//!
//! Superficie mínima ejercitada por el ejemplo:
//!
//! - [`film`]: la película editable (`Film`, `Shot`, `FrameRate`,
//!   `Clock`), su validación ([`film::Film::validate`]), su revisión
//!   ([`film::Film::revision`]) y la consulta de fotogramas
//!   ([`film::Film::query`]). Desde SAI-043 los identificadores son
//!   tipos por concepto (`FilmId`, `ActorId`, `ShotId`, `EventId`,
//!   `TakeId`), los fotogramas se tipan por reloj (`MontageFrame`,
//!   `WorldFrame`, `LocalFrame`) y los intervalos son
//!   `[inicio, fin)` (`FrameInterval`); el glosario completo está en
//!   `docs/dominio.md` y la lectura JSON v1 no cambia.
//! - [`modulos`]: la escena editable (`Ensamblaje`, `Instance`,
//!   `Camera`), su validación ([`modulos::Ensamblaje::validate`]) con
//!   códigos estables y la resolución de poses
//!   ([`modulos::resolver`]).
//! - [`planner`]: el encargo de un plano (`Brief`) y su revisión.
//! - [`scene`]: la geometría de Puerto y el sujeto medible.
pub mod autorizacion;
pub mod diagnose;
pub mod estilo;
pub mod film;
#[allow(clippy::useless_conversion)]
pub mod guide;
pub mod lab;
#[cfg(feature = "mcp")]
pub mod mcp;
pub mod modulos;
pub mod package;
pub mod peticion;
pub mod planner;
pub mod presupuesto;
pub mod publicar;
pub mod recibida;
pub mod render;
pub mod scene;
pub mod sonido;
pub mod tomas;
pub mod tramite;

#[cfg(test)]
mod tests;
