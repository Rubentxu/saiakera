# SAI-025 — Oclusión por actor en GPU sin ventana (IDs enteros)

**Resultado: los cuatro AC quedan demostrados en GPU real (RTX 4060 Ti, headless) extendiendo la sonda SAI-024.** La máscara de IDs enteros es exacta (0 píxeles desconocidos en todos los renderizados), las doce variantes de Puerto conservan en GPU el conjunto de cinco válidas, la elección a 550 cm y el único fallo de un fotograma a 500 cm (F72), con discrepancia máxima de cobertura de 0,0137 puntos porcentuales frente a CPU; la profundidad lineal del oclusor coincide con la CPU en ≤0,5 cm en F71–F73; el orden reordenado no altera ninguna medida; y la escena de dos obstáculos reparte la silueta tapada por ID frontal sin doble conteo (la suma visible + tapados = área aislada, 9312 px).

- Base: `5a94f24` (`origin/main`), rama `feat/sai-025`. Este informe, el código del spike y su evidencia van en el commit de la rama; sin push ni merge. El crate producto (`Cargo.toml`, `Cargo.lock`, `src/**`) no se toca: ver «Forma de aislamiento».
- Oráculo CPU: `evidence/plan.json` (12 candidatas: válidas 550/600/650/700/800, parche a 550) y `evidence/near.json`/`after.json` (muestras F71–F73 a 500/550), confirmados en vivo con la regresión v1 (abajo).
- Decisión SAI-024 ejecutada: condición (1) pase de IDs enteros. Condiciones (2) presupuesto de teselación acotado por activo: declarada y forzada en código (abajo). Condición (3) animación/esquelética y empates de profundidad: **NOT_RUN**, declarada en «Límites».

## Método

| Aspecto | Elección |
|---|---|
| Motor / versión | Bevy **0.19.0**, wgpu **29.0.3** (los mismos del spike SAI-024; sin crates nuevos) |
| Aislamiento | **Spike extendido**, sin tocar el crate raíz: `spike/` sigue siendo crate separado con su `[workspace]` vacío y su `Cargo.lock`. El núcleo conserva cero dependencia gráfica obligatoria (ni siquiera opt-in todavía): la suite por defecto compila y pasa sin descargar nada nuevo (`git status`: solo `spike/**`). Convertir el pase en feature del crate raíz (`src/gpu*.rs` tras feature) queda como decisión de integración para el supervisor; el spike ya es consumible como binario y su `ProbeMaterial`/WGSL es el módulo a mover tal cual. |
| Headless cómo | Igual que SAI-024: sin feature winit no hay `WinitPlugin` ni ventana; `WindowPlugin { primary_window: None, exit_condition: DontExit }`; `SubApps.update()` bombeado a mano; `RenderPlugin { synchronous_pipeline_compilation: true }`. |
| Cámara | La misma de SAI-024 / `View::build` en `scene.rs`: perspectiva FOV vertical 38°, aspecto 576/324, near 0.1, far 100, `looking_at((0, 2.32, -2), Y)`, ojo `(x, 2+0.55u, 8)` con `x = end·u²(3−2u)`, `u = frame/119`; esfera dron en reposo `(0, 2.34+0.12·sin(s·2.7), −2)`, radio 1.21; pilar de Puerto `(−0.99,−0.1,2.50)–(0.99,6.4,3.35)`. Misma pose en CPU y GPU (AC1): el spike copia los valores de `scene.rs`, no lee el crate producto. |
| Material / pase propio | `ProbeMaterial` (custom `Material` de Bevy, WGSL embebido con `Shader::from_wgsl`): `kind=0` escribe el ID entero del actor; `kind=1` escribe la profundidad lineal del mismo fragmento. Vertice por defecto de Bevy (aporta `world_position`); la vista aporta la posición de cámara (`view.world_position`). Sin luz, sin tonemapping (`Tonemapping::None`), `Msaa::Off`. |
| Destino de render | Imagen **576×324 `Rgba8Unorm`** (lineal, no sRGB: condición para que los bytes sean exactos) con `COPY_SRC`. Fondo negro = ID 0. |
| **Formato de máscara (AC1)** | **ID entero u24 little-endian en RGB**: `id = R \| G<<8 \| B<<16`. El ID viaja como entero en datos de material (`u32`) y el shader lo trocea en bytes `k/255`; la decodificación en CPU es por **igualdad exacta** (sin umbrales de color como en SAI-024). **ID 0 = fondo** (color de limpieza), reservado y nunca asignado: actores desde 1 con tope `2^24−1` (forzado por aserción en `ensure_opaque`). Todo píxel cuyo ID decodificado no sea fondo ni un actor asignado se cuenta como `unknown`: **0 en los 6 pares de AC1, en los 2880 renderizados de AC2 y en AC4** — la igualdad byte a byte queda probada, no asumida. Alfa = 255 constante, no decodificado. |
| **Formato de profundidad (AC1)** | **Distancia euclídea cámara→fragmento en milímetros**, mismo empaquetado u24le en RGB (shader: `length(world_position − view.world_position)`). Unidades declaradas: milímetros en la máscara; el informe lo pasa a **cm** (`mm/10`) para comparar con `Occlusion.depth_cm` de la CPU (rayo `t` más cercano del bloqueante, en cm). Resolución: 1 mm. Se informa la profundidad mínima sobre los píxeles tapados por cada ID frontal, igual que `blocked_depth` en `planner.rs`. |
| **Presupuesto de teselación (cond. 2)** | Por activo, medido al arranque y forzado con aserción contra `MAX_TRIS_PER_ASSET = 50_000`: esfera UV **160×120 = 38 080 triángulos** (la teselación de SAI-024), cuboides **12**. Fila `startup` de cada evidencia: `sphere_tris=38080, cuboid_tris=12, tri_budget_per_asset=50000`. La cota es del spike; un activo real futuro debe declarar la suya contra esta regla antes de acreditar concordancia. |
| Medida por actor | Aislado = solo sujeto visible → silueta `iso`. Completo = sujeto + oclusores → frente por píxel. `vis` = píxeles de la silueta con frente = sujeto; `occ_by[id]` = píxeles de la silueta con frente = ese ID (partición exacta: `vis + Σ occ_by = iso`). Evaluador GPU = copia entera de `failure_at` (mismo orden: `out_of_view` → `clipped` → `early_reveal` → `occluded` → `too_small`) con los valores de `examples/puerto.json`. |
| Lectura | `copy_texture_to_buffer` (fila 2304 B, alineada a 256) → `map_async` + `poll(Wait)`, igual que SAI-024. Cada render devuelve sus tiempos (submit / espera GPU / lectura) por separado. |
| Dispositivo | RTX 4060 Ti, driver NVIDIA 620.85.02, Vulkan — tres fuentes como en SAI-024 (`vulkaninfo`, `nvidia-smi`, `AdapterInfo` wgpu en la fila `startup`). Arranque en caliente ≈700–765 ms (construcción ≈450–495 + primer update ≈75 + preroll 3 ≈175–235); el pase de sonda de SAI-025 compila en el preroll. Par iso+vis ≈3,5 ms; el barrido completo de 12×120 fotogramas tardó **8,1 s** de proceso. |

## AC1 — Por actor, misma cámara, IDs enteros y profundidad lineal

| fin | F | CPU iso/vis | CPU % | GPU iso/vis | GPU % | Δiso | Δvis | Δpp | prof. CPU (cm) | prof. GPU (cm) |
|---|---|---|---|---|---|---|---|---|---|---|
| 500 | 71 | 9352/8215 | 87,8422 | 9352/8215 | 87,8422 | 0 | 0 | 0,0000 | 538 | 538,1 |
| 500 | 72 | 9312/8268 | 88,7887 | 9312/8268 | 88,7887 | 0 | 0 | 0,0000 | 549 | 548,6 |
| 500 | 73 | 9266/8394 | 90,5893 | 9264/8392 | 90,5872 | −2 | −2 | −0,0020 | 556 | 556,5 |
| 550 | 71 | 9174/8747 | 95,3455 | 9170/8743 | 95,3455 | −4 | −4 | −0,0020 | 582 | 581,8 |
| 550 | 72 | 9144/8842 | 96,6973 | 9140/8839 | 96,7068 | −4 | −3 | +0,0095 | 590 | 589,8 |
| 550 | 73 | 9092/8900 | 97,8883 | 9091/8899 | 97,8880 | −1 | −1 | −0,0002 | 598 | 597,7 |

- Discrepancia máxima de cobertura: **0,0095 pp** (≤4 px), idéntica a la de SAI-024 por color: cambiar el pase a IDs enteros no mueve ni un píxel del conteo.
- Profundidad: diferencia máxima **0,5 cm** en F71–F73 (el píxel bloqueante más cercano coincide salvo redondeo de teselación). Unidades: mm en la máscara → cm en el informe.
- Fondo sin colisión: ID 0 reservado; actores 1 (sujeto), 2 (pilar), 3 (segundo oclusor). `unknown = 0` en los 12 renderizados de esta tabla (y en toda la evidencia): ningún píxel decodifica a un ID no asignado.

## AC2 — Doce variantes de Puerto en GPU (barrido completo 12×120)

Sin identidad de color exigida: se comparan veredictos y diferencias de cobertura cuantificadas en F72 (fotograma del mínimo de revelación en las 12, CPU y GPU).

| fin (cm) | CPU pasado / reveal_min % | GPU pasado / reveal_min % | Δpp en F72 | prof. oclusor F72 CPU/GPU (cm) | fotogramas fallidos CPU/GPU |
|---|---|---|---|---|---|
| 200 | no / 14,3589 | no / 14,3603 | +0,0014 | 466 / 466,1 | 48 / 48 |
| 250 | no / 26,9361 | no / 26,9223 | −0,0137 | 470 / 469,6 | 48 / 48 |
| 300 | no / 39,8471 | no / 39,8491 | +0,0020 | 475 / 475,2 | 48 / 48 |
| 350 | no / 53,4149 | no / 53,4156 | +0,0007 | 483 / 483,0 | 31 / 31 |
| 400 | no / 67,0257 | no / 67,0190 | −0,0067 | 493 / 492,9 | 16 / 16 |
| 450 | no / 78,9490 | no / 78,9551 | +0,0061 | 505 / 504,8 | 7 / 7 |
| 500 | no / 88,7887 | no / 88,7887 | +0,0000 | 549 / 548,6 | **1 / 1** |
| 550 | sí / 96,6973 | sí / 96,7068 | +0,0095 | — / 589,8 | 0 / 0 |
| 600 | sí / 100 | sí / 100 | 0 | — | 0 / 0 |
| 650 | sí / 100 | sí / 100 | 0 | — | 0 / 0 |
| 700 | sí / 100 | sí / 100 | 0 | — | 0 / 0 |
| 800 | sí / 100 | sí / 100 | 0 | — | 0 / 0 |

- **Conjunto de cinco válidas conservado**: GPU `{550, 600, 650, 700, 800}` = CPU.
- **Elección conservada**: mínimo recorrido válido desde la base 200 → **550 cm** en ambos (el parche CPU de `evidence/plan.json` también elige 550).
- **Único fallo de un fotograma conservado**: 500 cm falla exactamente **1** fotograma (F72, `occluded`) en CPU y en GPU; el resto falla 7–48. Primer fallo en las 12: F72 `occluded`, igual que la CPU.
- Diferencia de cobertura en F72: máximo **0,0137 pp** (250 cm); en el resto ≤0,0095 pp. Sin exigir identidad de color: la comparación es de conteos, porcentajes y veredictos.

## AC3 — Reordenado, transparencia y dispositivo ausente; CPU intacta

- **Reordenado conserva toma y fotograma**: modo `reordered` (500: 73,71,72 · 550: 73,72,71) reproduce los seis pares `(fin, fotograma) → (iso, vis, occ, profundidad)` **idénticos** al secuencial (`analyze025.py`: `all 6 pairs identical = True`). Cada lectura conserva su identidad (fin, fotograma) aunque el orden de finalización difiera del secuencial; la copia+map es por render encolado tras su submit, igual que en SAI-024.
- **Transparencia no admitida → limitación explícita**: sonda `limitations` con un actor declarado transparente emite `{"row":"limitation","kind":"transparent_actor","status":"unsupported","actor":"pier","actor_id":2,...}` y **no emite veredicto**. La misma guarda (`ensure_opaque`) corre en todos los modos GPU antes de renderizar. La transparencia real (alfa < 1, orden de mezcla) no se renderiza: es **NOT_RUN** más allá de la limitación declarada.
- **Dispositivo ausente → limitación explícita**: sonda con ausencia simulada emite `{"kind":"device_absent","status":"simulated_absent",...}` sin veredicto (también comprobado por la vía real del binario: `SAI025_FORCE_NO_DEVICE=1` sobre `sequential` → misma fila, exit 2). Además, un fallo real de creación de dispositivo en `Spike::new` se captura (`catch_unwind`) y se reporta como `device_unavailable` con el mensaje, exit 2, nunca como veredicto. Ausencia **real** de GPU en este host: no forzable sin retirar el dispositivo; la vía simulada ejercita el mismo código de guarda.
- **CPU por separado**: suite del producto intacta y en verde sin la feature GPU (abajo); el spike no comparte código con `src/planner.rs` más allá de copiar valores y la regla `failure_at`.

## AC4 — Dos obstáculos: desglose por ID frontal sin doble conteo

Fixture nuevo en el spike (`two-obstacles`, F72 @500 cm, misma cámara): sujeto = esfera de Puerto; oclusor A (ID 2, centro `(0.90, 2.4, 0.9)`, tamaño `1.6×3.2×0.5`) y oclusor B (ID 3, centro `(0.45, 2.4, 1.6)`, mismo tamaño, **más cercano** a la cámara). Ambos tapan el interior de la silueta y se solapan sobre ella.

| Magnitud | Píxeles |
|---|---|
| Área aislada del sujeto (`iso`) | 9312 |
| Visible (frente = sujeto) | 126 |
| Tapado con frente A (ID 2) | 3447 |
| Tapado con frente B (ID 3) | 5739 |
| **vis + tapados = 126 + 3447 + 5739** | **9312 = iso ✓** |
| A solo (render solo-A) | 9186 |
| B solo (render solo-B) | 5739 |
| Solapamiento (cubierto por ambos a la vez) | 5739 |
| Suma ingenua A+B | 14925 (contaría el solape dos veces) |
| Tapado por partición frontal | 9186 (el solape cuenta una vez, para B) |

- Identidades: `A_solo + B_solo − solape = 9186 = tapado frontal` y `visible + Σ tapados por ID frontal = iso`. Sin doble conteo por construcción (un ID frontal por píxel) y verificado numéricamente contra los renders solo-A / solo-B.
- Profundidades mínimas (cm): A = 703,0; B = 647,8 — B más cercano, como manda la geometría, y es quien gana el solape.
- `unknown = 0/0`.

## Regresión v1 (producto por defecto, sin el spike)

- `cargo test --release --locked` → **114 passed, 0 failed** (núcleo sin dependencia gráfica: el `Cargo.lock` raíz no cambia; `git status` solo muestra `spike/**`).
- CLI por defecto: `inspect examples/puerto.json` → exit **2**; `plan examples/puerto.json` → **0** (parche a 550); `check examples/puerto.json examples/near.json` (parche 500) → **2**; `check … examples/camera.json` (550) → **0**. Idéntico a la base.
- Tests propios del spike: `cargo test --offline --manifest-path spike/Cargo.toml` → **4 passed** (roundtrip u24 exacto y fondo sin colisión, partición sin doble conteo, precedencia de la regla espejo, decodificación de profundidad en cm).

## Límites y NOT_RUN

- **Un dispositivo, un driver, un SO**: RTX 4060 Ti + NVIDIA 620.85.02 + Vulkan en Linux x86_64 (igual que SAI-024). Sin afirmación multiplataforma.
- **NOT_RUN (condición 3 de SAI-024)**: animación esquelética / mallas deformadas — fuera de esta sonda de esfera + cajas opacas; y **empates exactos de profundidad** (CPU: gana el pilar por `p <= d`): el rasterizador GPU resuelve el empate por orden/precisión de hardware y esta sonda no lo acredita; ningún píxel de las escenas medidas cae en empate exacto documentado.
- **NOT_RUN**: transparencia renderizada (solo limitación explícita, AC3), mallas con más de 50 000 triángulos por activo (la guarda aborta antes de acreditar nada), más de 16 777 215 actores (tope del formato u24), antialiasing (MSAA off por diseño: bordes de 1 px contra el raycast analítico, ya cuantificados en SAI-024).
- **Decisión a validar en integración**: superficie = spike/binario sin tocar `main.rs` ni el crate raíz. Si el supervisor quiere el adaptador en el producto, el incremento es mover `ProbeMaterial` + WGSL + este pase a un `src/gpu*.rs` tras feature optativa (`bevy`/`wgpu` opcionales) y cablear el CLI fino; nada de lo medido depende de esa ubicación. El presupuesto de 50 000 triángulos/activo y el tope u24 deben renegociarse ahí si el producto necesita más.
- Nada quedó sin ejecutar por falta de GPU: barrido completo de 12×120 fotogramas ejecutado en GPU real headless.

## Reproducir (este host, offline con la caché local de crates)

```bash
cd .worktrees/sai-025   # rama feat/sai-025 sobre 5a94f24
cargo build --release --offline --manifest-path spike/Cargo.toml
cargo run --release --offline --manifest-path spike/Cargo.toml -q -- sequential    > spike/evidence/sai025-sequential.jsonl
cargo run --release --offline --manifest-path spike/Cargo.toml -q -- reordered     > spike/evidence/sai025-reordered.jsonl
cargo run --release --offline --manifest-path spike/Cargo.toml -q -- sweep12        > spike/evidence/sai025-sweep12.jsonl
cargo run --release --offline --manifest-path spike/Cargo.toml -q -- two-obstacles  > spike/evidence/sai025-two-obstacles.jsonl
cargo run --release --offline --manifest-path spike/Cargo.toml -q -- limitations    > spike/evidence/sai025-limitations.jsonl
cargo test --offline --manifest-path spike/Cargo.toml
python3 spike/analyze025.py   # tablas AC1-AC4 desde spike/evidence/sai025-*.jsonl + evidence/*.json
cargo test --release --locked
```

La evidencia versionada (`spike/evidence/sai025-*.jsonl`) permite regenerar las tablas sin GPU. Los stderr de log de Bevy no se versionan.
