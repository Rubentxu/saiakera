# Núcleo único CLI/SDK (SAI-044): baseline de compilación y tests

Medición previa a la unificación (SAI-044), sin tocar la estructura: el
binario redeclaraba los módulos de dominio en `src/main.rs` y la biblioteca
los declaraba en `src/lib.rs` (doble compilación de los mismos ficheros,
doble identidad de tipos). Este documento registra el **antes** con reloj
real y, tras el cambio, el **después** en las mismas condiciones.

## Método (idéntico antes y después)

- Entorno: `CARGO_TARGET_DIR=$PWD/target`, `TMPDIR=$PWD/target/.tmp`
  (con `/tmp` lleno, `cc` muere escribiendo temporales; nada en `/tmp`).
- **Frío**: `rm -rf target` y `cargo build --release --locked`.
- **Caliente**: repetición inmediata del mismo `cargo build --release
  --locked` sin cambios (artefactos presentes; no recompila).
- **Tests**: `cargo test --release --locked` (suite completa en release,
  mismos targets) y, para la feature, `cargo test --release --locked
  --features mcp --test mcp_stdio`. Los conteos salen de las líneas
  `test result` de la propia ejecución; la duración de la primera pasada
  de tests incluye compilar los binarios de prueba sobre el build caliente.

## Antes (doble declaración)

- Fecha: 2026-12-18T17:19:52+01:00. Linux x86_64, 64 núcleos.
- `rustc 1.99.0 (b940084d7 2026-09-28)`, `cargo 1.99.0`.
- Commit base: `1ca8f4f` (rama `feat/sai-044`), sin cambios de estructura.

| Medida | Valor medido |
|---|---|
| Build release frío (`rm -rf target`) | 73.56 s |
| Build release caliente (inmediato) | 0.19 s |
| `cargo test --release --locked` (duración total) | 160.16 s |

| Target (release, sin features) | Passed | Ignored |
|---|---|---|
| `--lib` (`src/lib.rs`) | 161 | 1 |
| `--bin saiakera` (`src/main.rs`, incl. `src/tests.rs`) | 291 | 1 |
| `--test sai023_sdk` (consumidor externo) | 3 | 0 |
| `--test mcp_stdio` (sin feature `mcp`: compila vacío) | 0 | 0 |
| Doc-tests | 0 | 0 |
| **Total ejecutado** | **455** | **2** |

Feature `mcp` **antes**: `cargo test --release --locked --features mcp
--test mcp_stdio` compila (70.72 s con la compilación de la feature) pero
el único test de integración **falla ya en el baseline**:
`cliente_real_negocia_diagnostica_y_cancela` espera
`diag["first_failure"]["frame"] == 72` y recibe `Null` (línea 105). Causa
comprobada sin tocar código: la revisión hardcodeada en
`tests/mcp_stdio.rs` (`9b425d0f…`, de SAI-021) ya no coincide con la
revisión vigente del plano Puerto (`f8154ff8…`, verificada con
`plan examples/puerto.json` sobre el binario sin cambios), porque
`planner.rs`/`scene.rs` cambiaron después (SAI-041/042/043). Es un fallo
preexistente del fixture, ajeno a SAI-044; se espera el mismo resultado
después del cambio (arnés intacto, comportamiento conservado).

## Después (núcleo único)

Diseño aplicado: `src/lib.rs` declara todos los módulos de dominio
(incluidos `diagnose` y `lab`, y `mcp` tras la feature) y `src/main.rs`
queda como binario fino que consume el crate `saiakera`. Los tests del
planificador/caché (`src/tests.rs`) se mudaron a la biblioteca (mismo
crate que los `pub(crate)` que usan); el test de `split_cache` quedó en
el binario junto a su función, mismo nombre y aserciones. Los escritores
GLB de prueba (`scene::glb`) pasaron de `#[cfg(test)] pub(crate)` a
`#[cfg(any(test, feature = "test-support"))] pub`, activados en builds
de tests por una dev-dependency interna (`Cargo.toml`); en builds
normales no existen. Sin tocar `src/planner.rs` ni `src/scene.rs`.

Medido el 2026-12-18T17:29:09+01:00, misma máquina y toolchain, mismo
método. La revisión de Puerto sigue siendo `f8154ff8…` (sin rotación:
no se tocaron los ficheros que hashea) y `schema` es byte a byte
idéntico a `evidence/schema.json`.

| Medida | Antes | Después |
|---|---|---|
| Build release frío (`rm -rf target`) | 73.56 s | **50.19 s** (−23.37 s) |
| Build release caliente (inmediato) | 0.19 s | 0.14 s |
| `cargo test --release --locked` (duración total) | 160.16 s | 204.80 s |

| Target (release, sin features) | Antes (p/i) | Después (p/i) |
|---|---|---|
| `--lib` | 161/1 | 207/1 |
| `--bin saiakera` | 291/1 | 84/0 |
| `--test sai023_sdk` | 3/0 | 3/0 |
| `--test mcp_stdio` (sin feature) | 0/0 | 0/0 |
| Doc-tests | 0/0 | 0/0 |
| Suma por target | 455/2 | 294/1 |
| **Únicos ejecutados** | **291 unit + 3 SDK, 1 ignored** | **291 unit + 3 SDK, 1 ignored** |

La suma «antes» contaba dos veces el subconjunto de la biblioteca (161
tests + el único `#[ignore]` incondicional de `src/`,
`modulos::ciego::ejercicio_el_paso`, corrían en `--lib` y en `--bin`).
Después cada test corre una vez: 207 + 84 = 291 unitarios pasados, los
mismos que el binario anterior completo; el ignored único se conserva.
La duración total de la pasada de tests subió entre ambas mediciones
(la ejecución se concentra ahora en el binario de la biblioteca:
113.50 s de lib + 7.47 s de bin, frente a 41.40 + 46.73 antes); la carga
de la máquina entre pasadas no está controlada, así que esta cifra se
registra como observada, no como efecto atribuible. La ganancia
estructural medida es la compilación fría (el dominio se compila una
sola vez) y la desaparición de ejecuciones duplicadas.

Feature `mcp` **después**: `cargo check --locked --features mcp
--all-targets` pasa y el arnés se comporta igual que en el baseline:
`cargo test --release --locked --features mcp --test mcp_stdio` da el
mismo único fallo preexistente (`Null` frente a `72` en la línea 105,
57.19 s incluyendo la compilación con la feature). Nada cambió ahí.
