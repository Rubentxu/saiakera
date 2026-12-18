//! Contrato público de Saiakera para consumidores externos (SAI-023).
//!
//! Un consumidor Rust fuera del binario (por ejemplo
//! `examples/sai023_puente.rs`) construye escenas y películas con los
//! tipos de esta biblioteca y emite el JSON que la CLI ya abre, sin
//! recompilar el motor, sin GPU y sin proveedor de IA. No hay un
//! segundo modelo: la biblioteca y el binario compilan los mismos
//! ficheros fuente de `src/`, así que los documentos JSON y las
//! revisiones (huella de los mismos bytes) coinciden por construcción.
//!
//! El binario conserva sus propias declaraciones de módulo en
//! `main.rs`, intacto: su arnés de pruebas usa ítems `pub(crate)` del
//! árbol (la caché de medidas y los escritores GLB de prueba) y tipos
//! definidos en la raíz del propio `main.rs`, que no cruzan la frontera
//! de crate sin un refactor mayor que esta tarea no pide. La biblioteca
//! declara el subconjunto público que el ejemplo consume, cerrado
//! sobre sí mismo: `scene`/`planner`/`render` al fondo, `film` y
//! `modulos` (con `ensayo`, `ciego` y `montaje`) encima, y el cableado
//! que esos módulos ya usan (`guide`, `sonido`, `package`, `tomas`,
//! `recibida`). Sin la feature `mcp` el resto del motor no forma parte
//! del contrato.
//!
//! SAI-036 añade mecánicamente `autorizacion`, `estilo`,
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
pub mod estilo;
pub mod film;
#[allow(clippy::useless_conversion)]
pub mod guide;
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
