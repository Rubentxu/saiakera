# Gates de calidad y coste (SAI-038)

Mecanismo reproducible: [`scripts/gates.sh`](../scripts/gates.sh). Cada gate
imprime líneas `STEP-RESULT`/`GATE-RESULT` con `cold`, `duration_s` (reloj
`date +%s%N`, nada inventado) y `result`. Salida: `0` PASS, `1` FAIL,
`3` NOT_RUN. `CARGO_TARGET_DIR` se fija a `$PWD/target` y `TMPDIR` a
`target/.tmp` (con `/tmp` lleno, `cc` muere escribiendo temporales).

**Fría** = sin `.fingerprint` del perfil en el target antes del gate (compila
ese perfil desde cero); **caliente** = artefactos ya presentes. El método
para reproducir el frío es `rm -rf target` antes de la primera ejecución.

## Contraste AC ↔ estado previo (auditoría 18-12-2026)

| AC | Ya existía | Faltaba | Hecho por SAI-038 |
|---|---|---|---|
| 1. Separar puras/integración/multimedia | Targets Cargo separados: unit en `src/` (lib+bin), integración externa `tests/sai023_sdk.rs`, `tests/mcp_stdio.rs` (vacío sin feature `mcp`); `repetir-sai020.sh` repetía la CLI de SAI-020 | Nivel único, multimedia como gate, Puerto como gate, duraciones | Niveles g0–g3 en `scripts/gates.sh` sin mover tests |
| 2. Duración y resultado por gate, frío vs caliente | Nada (`repetir-sai020.sh` no cronometra) | Todo | `STEP/GATE-RESULT` con reloj y método frío declarado |
| 3. Conservar F72 en integración | Tests de F72 en `src/tests.rs`, `src/main.rs`, `src/film.rs`; caso `f72` de `repetir-sai020.sh`; comandos en `PUERTO.md` | F72 con códigos Puerto dentro del gate de integración | Regresión Puerto en g2 (abajo) |

## Niveles

| Gate | Qué corre | Cuándo |
|---|---|---|
| `g0` Desarrollo | `cargo fmt -- --check`; `cargo clippy --locked --all-targets -- -D warnings`; tests puros `--lib` en debug (`scene:: film:: estilo:: sonido:: render:: tramite:: tomas::`) | Bucle de trabajo |
| `g1 [FILTRO...]` Tarea | `cargo test --release --locked -- <filtros>` (sin filtro: completa) | Suite afectada por la tarea |
| `g2` Integración CPU | `cargo test --release --locked` + `cargo build --release --locked` + regresión Puerto | Cierre/integración |
| `g3` Multimedia | Build release + `film two-views` + `guide --sonido` + `sonido` con verificación de artefactos (ffprobe/WAV) | Si hay ffmpeg; si no, NOT_RUN |
| `all` | g0 + g2 + g3 | Pre-entrega completa |

Trampa declarada: 24 tests llevan `cfg_attr(debug_assertions, ignore)`
(`src/film.rs`, `src/planner.rs`): miden fotogramas completos y solo corren
en release. g0 (debug) es rápido pero **no** es la suite plena; g2 sí.

### Regresión Puerto (g2, AC3)

Contra el contrato de `PUERTO.md`, con el binario release:

- `inspect examples/puerto.json` → **2** (la toma original falla por diseño)
- `plan examples/puerto.json` → **0** y `patch != null`
- `diagnose examples/puerto.json examples/near.json` → **2** y
  `first_failure.frame == 72` (F72 conservado, no solo el código)
- `diagnose examples/puerto.json examples/near.json 72` → **2**, `frame.frame == 72`
- `film examples/two-views.json` → **0**; `frame ... 59` y `frame ... 60` → **0**
- `still examples/puerto.json 72 examples/near.json` → JPEG no vacío

## Mediciones reales

2026-12-18, Linux x86_64, `rustc 1.99.0 (b940084d7 2026-09-28)`, sobre el
commit del script (`0a63828`); este documento se añade en el commit siguiente
sin cambiar el script. Duraciones de reloj del propio script, no del harness.

| Gate | Modo | duration_s | Resultado (evidencia) |
|---|---|---|---|
| g0 | Frío (`rm -rf target`) | 47.95 | PASS — fmt 1.25, clippy 21.88, tests 24.80; 64 passed, 13 ignored |
| g0 | Caliente | 7.80 | PASS — fmt 1.24, clippy 0.23, tests 6.30 |
| g2 | Frío release | 168.39 | PASS — suite 163.95 (lib 146 + bin 266 + sai023_sdk 3, 2 ignored), build 0.10, regresión Puerto ≈4.1 |
| g2 | Caliente | 81.87 | PASS — misma suite sin compilar |
| g1 `f72` (ejemplo de uso) | Caliente | 18.37 | PASS — 6 tests con filtro `f72` en release |
| g3 | Caliente | 6.77 | PASS — guide 5.74 s; MP4 120 fotogramas/5.0 s (ffprobe), WAV 240000 muestras PCM s16le 48 kHz estéreo |

Descartado con medición: la suite debug completa como g0 — en frío costó
339.65 s en PASS (lib 127 passed/20 ignored en 100.22 s; bin 243/24 en
146.25 s). Por eso g0 selecciona el subconjunto puro de arriba: `guide`
(61.42 s), `package` (71.53 s), `modulos` (30.60 s) y `recibida` (28.40 s)
en debug generan media o barren ensayo completo y pertenecen a g2/g3.

`repetir-sai020.sh` sigue en verde tal cual (con `TMPDIR` redirigido al
target y `SAIAKERA_BIN` al binario release): el precedente no se sustituye.

## Límites y NOT_RUN

- g3 sin `ffmpeg`/`ffprobe` en PATH: `NOT_RUN` (salida 3), nunca PASS.
- Ningún gate corre con `--features mcp`: `tests/mcp_stdio.rs` compila vacío
  sin la feature y queda fuera de estas mediciones.
- La regresión Puerto verifica códigos, `first_failure.frame == 72` y que
  `still` emite un JPEG; no compara píxeles contra `evidence/*.jpg`.
- Frío/caliente es por perfil y por `.fingerprint`: tras g0 en debug, g2
  sigue siendo frío en release dentro del mismo target (así se midió).
- Las duraciones dependen de la máquina; sirven como coste observado aquí,
  no como presupuesto portable entre equipos.
