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

Pendiente de medir tras la unificación, con el mismo método.
