# SAI-024 — ¿Conserva Bevy sin ventana el veredicto de Puerto?

**Decisión (AC3): ampliar el adaptador Bevy sin ventana**, con las condiciones de la sección «Límites» (pase de IDs enteros y presupuesto de teselación en la expansión). En este host y esta escena, Bevy headless reproduce los veredictos CPU en F71–F73 a 500 y 550 cm con discrepancia máxima de 0,0095 puntos porcentuales (≤4 px), frente a un margen mínimo de revelación de 113 px (1,21 pp). F72 es idéntico en aislado, secuencial y reordenado. GPU ejecutada de verdad: no hay NOT_RUN.

- Base: `64e976b` (`origin/main`, «fix(product): regenera la evidencia tras SAI-010»), rama `feat/sai-024`. Este informe y el código del spike van en ese commit; sin push ni merge.
- Oráculo CPU: `evidence/near.json` (500 cm: solo falla F72, 8268/9312) y `evidence/after.json` (550 cm cumple), confirmados en vivo con `diagnose` (ver «Reproducir»). Decisión de referencia: `decision-002` (Bevy modular tras interfaz de muestreo + pase propio de IDs; exigir concordancia de veredicto, repetición al saltar de fotograma y coste medido).

## Método

| Aspecto | Elección |
|---|---|
| Motor / versión | Bevy **0.19.0**, wgpu **29.0.3** (fijado en `spike/Cargo.lock`) |
| Aislamiento | Crate separado `spike/` con su `[workspace]` vacío: el `Cargo.toml`/`Cargo.lock` de `saiakera` no se tocan y la suite por defecto no compila el spike. Sin él, nada cambia (ver regresión). |
| Features Bevy | Recortadas (`default-features = false`): `bevy_asset, bevy_camera, bevy_core_pipeline, bevy_image, bevy_light, bevy_log, bevy_mesh, bevy_pbr, bevy_render, bevy_window, tonemapping_luts, zstd_c, std`. Sin `bevy_winit`, audio, animación, gltf ni UI. |
| Headless cómo | Sin feature winit no entra `WinitPlugin` (ni event loop ni ventana); `WindowPlugin { primary_window: None, exit_condition: DontExit }`; se bombea `SubApps.update()` a mano tras `finish()/cleanup()`; `RenderPlugin { synchronous_pipeline_compilation: true }`. |
| Dispositivo destino | Imagen `RenderTarget::Image` de **576×324** `Rgba8UnormSrgb` con `COPY_SRC`, cámara en esa imagen. |
| Cámara | `PerspectiveProjection`: FOV vertical 38° (= 2×19° de `scene.rs`), aspecto 576/324, near 0.1, far 100; `Transform::looking_at((0, 2.32, -2), Y)`; `Msaa::Off`; `Tonemapping::None`; fondo negro. |
| Escena | Esfera dron (UV 160×120, radio 1.21, centro `(0, 2.34+0.12·sin(s·2.7), -2)`, `s=frame/24`) y pilar `Cuboid` de las extensiones de `Layout::puerto` (centro `(0, 3.15, 2.925)`, tamaño `(1.98, 6.5, 0.85)`). Pose de cámara espejo de `View::build`: `u=frame/119`, `x=end_m·u²(3−2u)`, ojo `(x, 2+0.55u, 8)`. Materiales `unlit` rojo (dron) y azul (pilar): ID por canal dominante (clasificación estricta; píxeles ambiguos = 0 en todos los renderizados). |
| Medida GPU | Aislado = render sin pilar (`Visibility::Hidden`) → `iso_red`. Visible = esfera + pilar → `vis_red`. `% = 100·vis/iso`; fallo de revelación si `100·vis < 90·iso` (misma regla entera que `planner::failure_at`). Ocluido = `iso − vis`, comparable al `occlusion.px` CPU. |
| «Dos cámaras» | Las dos trayectorias de la tarea: extremos de cámara 500 y 550 cm (cada par F71–F73 se renderiza desde ambas poses). |
| Lectura | `copy_texture_to_buffer` (fila 2304 B, ya alineada a 256) → `map_async` + `poll(Wait)`, en el mismo `RenderQueue` tras el submit de Bevy. |
| Tiempos (AC2) | **Arranque** = construcción del App + primer `update()` + 3 renderizados de preroll descartados (compilación de pipelines; se declara dentro del arranque, también en el modo aislado). **Dibujo** = `submit` (CPU, `apps.update()`) + `gpu_wait` (espera a que la GPU termine el submit). **Lectura** = copia + map + espera. |

Dispositivo y driver (tres fuentes coincidentes):

- `vulkaninfo --summary`: `NVIDIA GeForce RTX 4060 Ti`, `apiVersion 1.4.357`, `driverInfo 620.85.02`, vendor `0x10de`, device `0x2805`; segundo adapter `llvmpipe` (Mesa 26.3.1) no seleccionado.
- `nvidia-smi`: `NVIDIA GeForce RTX 4060 Ti, 620.85.02`.
- `AdapterInfo` de wgpu dentro del spike (fila `startup` de cada `.jsonl`): mismo nombre, `driver_info 620.85.02`, backend `Vulkan`, `DiscreteGpu`, PCI `0000:85:00.0`.

## AC1 — CPU vs GPU en F71–F73 × 500/550 cm

| Tray. | F | CPU iso/vis | CPU % | GPU iso/vis | GPU % | Δiso | Δvis | Δpp | Margen CPU | Margen GPU |
|---|---|---|---|---|---|---|---|---|---|---|
| 500 | 71 | 9352/8215 | 87,8422 | 9352/8215 | 87,8422 | 0 | 0 | 0,0000 | −202 px | −202 px |
| 500 | 72 | 9312/8268 | 88,7887 | 9312/8268 | 88,7887 | 0 | 0 | 0,0000 | **−113 px** | **−113 px** |
| 500 | 73 | 9266/8394 | 90,5893 | 9264/8392 | 90,5872 | −2 | −2 | −0,0020 | +55 px | +54 px |
| 550 | 71 | 9174/8747 | 95,3455 | 9170/8743 | 95,3435 | −4 | −4 | −0,0020 | +490 px | +490 px |
| 550 | 72 | 9144/8842 | 96,6973 | 9140/8839 | 96,7068 | −4 | −3 | +0,0095 | +612 px | +613 px |
| 550 | 73 | 9092/8900 | 97,8883 | 9091/8899 | 97,8880 | −1 | −1 | −0,0002 | +717 px | +717 px |

- **Discrepancia máxima: 0,0095 pp** (550/F72); en píxeles, ≤4 px en `iso` y en `vis`. Píxeles ocluidos (`iso−vis`): idénticos a CPU salvo 550/F72 (301 GPU vs 302 CPU).
- **Veredictos por trayectoria** (juzgados F72–F73; F71 es anterior a `show_from=72`, su % se informa sin juicio): 500 cm **falla solo por F72** (88,79 % < 90 %) en CPU y en GPU; 550 cm **cumple** en ambos. El margen decisivo más estrecho (F73@500: +55 px CPU) queda a +54 px en GPU: la discrepancia es ~1/25 de ese margen y 0 sobre el margen de F72@500.
- Patrón: la GPU cuenta 0–4 px menos de silueta de esfera que el raycast analítico (teselación/raster), sin contar de más en ningún caso; el borde de oclusión del pilar coincide píxel a píxel salvo 1 px.

## AC2 — F72 aislado, secuencial y reordenado; tiempos

F72 (iso/vis) idéntico en los cuatro contextos medidos:

| Modo | 500 cm | 550 cm |
|---|---|---|
| Secuencial (71,72,73) | 9312 / 8268 | 9140 / 8839 |
| Secuencial repetido (proceso nuevo) | 9312 / 8268 | 9140 / 8839 |
| Aislado (solo F72, proceso nuevo) | 9312 / 8268 | 9140 / 8839 |
| Reordenado (500: 73,71,72 · 550: 73,72,71) | 9312 / 8268 | 9140 / 8839 |

La trayectoria de 500 cm detecta F72 y la de 550 cm pasa, en los tres modos. Sin dependencia del orden ni del historial.

Tiempos separados (medias sobre los 6 pares secuenciales; arranque por proceso):

| Fase | Tiempo | Nota |
|---|---|---|
| Arranque (frío, primer proceso) | 2420,5 ms | construct 550,4 + primer update 493,4 + preroll3 1376,7 (compila shaders) |
| Arranque (caliente) | ≈766–851 ms | procesos siguientes: construct ≈460–540 + primer update ≈75 + preroll3 ≈233–240 |
| Dibujo: submit CPU | iso 1,269 ms · vis 1,254 ms (máx 1,484) | domina el overhead de `apps.update()` de Bevy |
| Dibujo: espera GPU | iso 0,174 ms · vis 0,169 ms | poll hasta completar el submit |
| Lectura: copia + map | iso 0,365 ms · vis 0,332 ms (máx 0,475) | incluye la espera de la copia ya encolada |
| Render visible completo | ≈1,76 ms | par iso+vis ≈3,5 ms por fotograma |
| CPU de referencia | `check` 120 fotogramas ≈245 ms (≈2,0 ms/fotograma, proceso completo) | sin arranque medible |

Coste honesto: en esta escena de dos primitivas la GPU **no** es más rápida (el submit de Bevy y el arranque de ~0,8 s en caliente pesan más que el raster). El valor de ampliar —según `decision-002`— es capacidad de mallas/animación sin desarrollarlas, no velocidad.

## AC3 — Decisión

Criterio aplicado (fijado antes de medir): ampliar solo si (a) GPU conserva ambos veredictos de trayectoria, (b) la discrepancia máxima es pequeña frente al margen decisivo más estrecho, y (c) F72 no depende del orden. Se cumple todo con holgura: veredictos idénticos; Δmáx 0,0095 pp / 4 px frente a márgenes de 55–717 px (el margen que decide la trayectoria, F72@500, tiene discrepancia 0); F72 invariable en 4 contextos. Por tanto: **ampliar**. No se comparó wgpu directo (no hubo impedimento reproducible de Bevy) y no se acreditan dos motores.

Condiciones al ampliar (no son hallazgos negativos de este spike, son el alcance real de la evidencia):

1. **IDs enteros, no color**: aquí el ID por color funcionó (0 píxeles ambiguos en 12 renderizados) porque se forzaron materiales `unlit`, `Tonemapping::None` y `Msaa::Off`. La expansión debe implementar el pase de IDs enteros de `decision-002` para no depender de sRGB/tonemapping/iluminación.
2. **Presupuesto de teselación**: el error de silueta (0–4 px con UV 160×120) crecerá con mallas más gruesas; validar por activo frente a CPU o fijar subdivisión mínima.
3. **Animación y empates sin probar**: pose esquelética/mallas deformadas y la convención de empate de profundidad (CPU: pilar gana) quedan fuera de esta sonda de esfera+pilar; la expansión debe medirlas antes de acreditar concordancia general.

## Regresión (suite y CLI por defecto, sin el spike)

- `cargo test --release --locked` → **81 passed, 0 failed**.
- `plan examples/puerto.json` → exit 0, parche a 550 cm. `check … near.json` (500) → exit **2** (esperado). `check … camera.json` (550) → exit 0. `inspect examples/puerto.json` → exit 2 (la toma original falla por diseño). `diagnose … near.json 72` → `8268/9312`, `occluded`, exit 2; con `camera.json` → `8842/9144`, exit 0. Idéntico a la base; `Cargo.lock` raíz sin cambios (`git status`: solo `spike/` nuevo).

## Reproducir (este host, offline con la caché local de crates)

```bash
cd .worktrees/sai-024   # rama feat/sai-024 sobre 64e976b
cargo build --release --offline --manifest-path spike/Cargo.toml
cargo run --release --offline --manifest-path spike/Cargo.toml -q -- sequential
cargo run --release --offline --manifest-path spike/Cargo.toml -q -- isolated-f72
cargo run --release --offline --manifest-path spike/Cargo.toml -q -- reordered
python3 spike/analyze.py   # tablas AC1/AC2 desde spike/evidence/*.jsonl + evidence/*.json
cargo test --release --locked
```

La evidencia versionada (`spike/evidence/*.jsonl`, cuatro ejecuciones) permite regenerar las tablas sin GPU con `python3 spike/analyze.py`.

## Límites y NOT_RUN

- **Un dispositivo, un driver, un SO**: RTX 4060 Ti + NVIDIA 620.85.02 + Vulkan en Linux x86_64. Sin afirmación multiplataforma ni sobre `llvmpipe`/otros ICD.
- **Alcance de escena**: esfera convexa + caja opaca, sin transparencia, reflejos, deformación ni animación esquelética. Barrido GPU completo de 120 fotogramas no ejecutado (fuera de los AC; los veredictos de trayectoria se deciden en F72–F73 medidos).
- **Impedimento offline resuelto** (no de GPU): el set por defecto de Bevy 0.19 no compila offline en este host (`bevy_audio v0.19.0` ausente de la caché; `owned_ttf_parser 0.25.1` yanked pero fijado en el lock publicado de Bevy). Solución aplicada: features recortadas sin winit/audio, `spike/Cargo.lock` sembrado desde el `Cargo.lock` publicado de bevy-0.19.0 y adaptado por cargo, backend `zstd_c` (ruzstd 0.8.x tampoco está en caché). Todo ello queda en el manifiesto del spike; el crate principal no se entera.
- Nada quedó sin ejecutar por falta de GPU: la sonda corrió headless real (sin ventana ni servidor gráfico) sobre la GPU discreta.
