# Tutorial SAI-243: el recorrido completo de una imagen por las tres superficies (y qué se midió de verdad)

Este tutorial explica, paso a paso y sin dar nada por sabido, cómo se certificó el
recorrido de media (SAI-243) en este repositorio: la misma tarea de imagen ejecutada
por tres superficies distintas, un disparo (*shot*) condicionado desde un ensayo
existente, y la medición honesta del esfuerzo (llamadas, tiempos, reintentos, caché,
presupuesto). También explica por qué la generación real en GPU quedó `NOT_RUN` en
esta máquina, con la causa exacta, en lugar de disfrazarla de éxito.

Al terminar sabrás:

1. Ejecutar la certificación completa con un solo comando.
2. Leer `evidence/sai243-media-journey.json` y entender qué significa cada veredicto
   (`PASS`, `MOCK`, `NOT_RUN`, `FAIL`).
3. Repetir cada pieza por separado (superficies, reintentos, caché, disparo
   condicionado) con los comandos reales del harness.
4. Comprobar tú mismo por qué no hubo generación GPU real aquí, y qué haría falta
   para hacerla en tu máquina.

## 0. Antes de empezar: tres palabras que importan

- **`PASS`**: la comprobación se ejecutó y cumplió lo que afirmaba.
- **`MOCK`**: la comprobación se ejecutó contra un servidor *falso* determinista
  (un programa de test que escucha en loopback y responde siempre lo mismo). El
  código del producto que se ejercita es el real (HTTP, trabajos, recetas,
  condicionamiento, procedencia); lo falso es solo el servidor ComfyUI. Un `MOCK`
  **nunca** cuenta como generación real.
- **`NOT_RUN`**: no se ejecutó, y el informe dice exactamente por qué. `NOT_RUN`
  es honesto; fingir un `PASS` sin ejecutar sería mentir. En concreto: «no hay GPU
  en esta pierna» es `NOT_RUN`, jamás `PASS` de GPU.

## 1. Qué se compara exactamente (la misma tarea, tres puertas)

Las tres superficies reciben **la misma tarea fijada**:

| Campo | Valor |
|---|---|
| prompt | `a lighthouse at dawn, calm sea` |
| negative | `blurry, watermark` |
| modelo | `v1-5-pruned-emaonly.safetensors` (solo el *nombre*: ningún peso viaja en el repo) |
| seed / steps / cfg | `42` / `20` / `7.0` |
| tamaño | `512x512` |

Y la ejecutan por tres puertas distintas:

1. **JSON de API crudo**: el grafo ComfyUI escrito a mano, literal, en el test
   (`tests/sai243_media_journey.rs`, función `raw_graph()`). Es lo que enviarías
   con un `POST /prompt` si escribieras el JSON tú.
2. **Builder tipado de Rust**: `ComfyImageMaterial::builtin(prompt, negative, model, cfg)`
   rellena la plantilla aprobada con centinelas (`{{saiakera.prompt}}`, etc.) y los
   sustituye por los parámetros. (La tarea permitía builder Rust y/o SDK TypeScript;
   se certificó el de Rust. El SDK TS tiene sus propios tests fuera del foco.)
3. **Receta semántica**: `portrait_recipe()` describe la intención («retrato de
   personaje desde una petición corta») y `compile_recipe_plan` la compila a un plan
   con digest; `execute_recipe_plan` lo ejecuta. Es la puerta más corta de escribir
   para un agente: dices qué quieres, no la forma del grafo.

El harness afirma, para cada una de las 3 ejecuciones por superficie (9 en total),
que el grafo que llegó al servidor es **idéntico** en las tres puertas. Si alguna
puerta cambiara el significado, el test fallaría.

## 2. Ejecutar la certificación completa (un comando)

Desde la raíz del repo (este worktree):

```bash
scripts/certify-media-journey.sh
```

Qué hace, en orden:

1. Crea un directorio temporal *fuera* del repo, junto al worktree
   (`.sai243-cert-*`). Nunca dentro del repo y nunca en `/tmp`: una sesión anterior
   perdió `/tmp` entero, así que el harness no depende de cachés volátiles sin
   registrarlo. Puedes ver dónde quedó: lo imprime (`cert_tmp: ...`) y lo guarda en
   el JSON.
2. Ejecuta el harness de integración:
   `SAI243_OUT=<tmp>/measurements.json cargo test --locked --test sai243_media_journey -- --nocapture`.
   Cada ejecución imprime una línea `SAI243_MEASUREMENTS {...}` con las mediciones.
3. Ejecuta la regresión focal CPU/offline (sin GPU, sin red):
   `media_package`, `media_recipe`, `rehearsal_exchange`, `media_provenance`
   (tests de librería) y `sai240_package` (integración). Esta última incluye la
   pierna de *consumidor limpio*: copia `examples/creative-package/` a un directorio
   nuevo y lo valida/ejecuta desde ahí, como haría un agente que lo recibe sin
   registro ni red. No hay pierna de archivo empaquetado porque eso exigiría un
   build *release*, prohibido en esta tarea.
4. Sonda la ruta GPU real **sin descargar nada ni arrancar servidores**: identifica
   la GPU con `nvidia-smi`, intenta importar `torch` y `PIL` con el Python del
   bundle SAI-241 (solo lectura) y pregunta a `media doctor` si hay un servidor
   vivo. El resultado queda registrado tal cual.
5. Escribe `evidence/sai243-media-journey.json` y termina con código de salida `0`
   si ninguna pierna falló (`MOCK` y `NOT_RUN` están declarados, no escondidos).

Opciones útiles: `--out OTRO.json` (escribir la evidencia en otro sitio),
`--tmp DIR` (elegir el temporal, fuera del repo), `--bundle DIR` (ruta del bundle
SAI-241), `--skip-tests` (solo sondas; todo lo demás `NOT_RUN` declarado),
`--clean` (borrar el temporal al terminar). `--help` imprime la cabecera del script.

> Nota de tiempos: la primera vez compila en depuración y puede tardar minutos.
> Las cifras del informe son de esa compilación *debug* contra el falso servidor
> en loopback; no son tiempos de un servidor real ni de un build release.

## 3. Leer el informe sin perderse

Abre `evidence/sai243-media-journey.json`. Las claves que importan:

- `acceptance_criteria`: un objeto por criterio (AC1–AC5) con `result`
  (`MOCK`, `MOCK_WITH_NOT_RUN_LEGS`, `PASS`, `NOT_RUN`…), `detail` y, en AC2,
  `sub_results` con el desglose honesto (tokens `NOT_RUN`, VRAM real `NOT_RUN`).
- `surface_comparison`: la tabla comparable — mediana de tiempo de pared
  (`wall_ms_median`), duración que midió el producto (`evidence_duration_ms_median`),
  total de llamadas HTTP por ejecución, POSTs, bytes del cuerpo POST, polls y
  contadores de presupuesto, todo por superficie. En esta máquina las tres
  superficies empataron (mismo trabajo HTTP real; la diferencia es de autoría, no
  de protocolo).
- `measurements`: el detalle completo del harness (las 9 ejecuciones, reintentos,
  caché y disparo condicionado, con digests).
- `legs`: cada pierna del script con su veredicto y detalle.
- `real_gpu_probe`: la sonda GPU real con sus causas exactas.
- `honest_limits`: lo que **no** se hizo y por qué. Léelo antes de citar ningún número.

Un detalle que sorprende al leerlo: `workflow_digest` difiere entre la superficie
cruda y las otras dos. No es un error: la superficie cruda usa como plantilla el
grafo ya ligado, mientras el builder y la receta usan la plantilla con centinelas;
son digests de *plantillas distintas* que producen el mismo grafo final. Por eso el
harness compara los grafos publicados (`posted_graphs_all_equal: true`), no esos
digests entre sí.

## 4. Repetir solo el harness (sin el script)

```bash
SAI243_OUT=/tmp/meas.json cargo test --locked --test sai243_media_journey -- --nocapture
```

`--nocapture` deja ver la línea `SAI243_MEASUREMENTS {...}`. Sin `SAI243_OUT` el
test igual pasa y solo imprime; con la variable escribe además el JSON de
mediciones en esa ruta. Es un único test (`media_journey_three_surfaces_retry_cache_and_conditioned_shot`)
que ejecuta las tres superficies, las dos patas de fallo inducido, la caché y el
disparo condicionado, en orden.

## 5. El disparo condicionado, paso a paso (SAI-238 → SAI-239)

La segunda mitad del recorrido no pide una imagen suelta: parte de un ensayo ya
existente (`examples/el-paso-ensayo.json`, 960 frames a 24 fps) y condiciona un
frame concreto. En el harness:

1. `export_conditioning_pack` exporta el *pack* de condicionamiento (reloj, tomas,
   dimensiones 576x324, revisión origen, digest sellado). Cada toma lleva además
   el digest de su cámara declarada (SAI-250): un cambio solo de cámara mueve el
   `pack_digest` —y vuelve `stale_revision` al candidato condicionado bajo la
   cámara vieja— sin mover la revisión del film ni la pose muestreada. Desde
   SAI-253 la promoción ya no compara ese digest global: cada candidato lleva
   un `shot_dependency_digest` por toma (su fila, los hechos del pack que le
   aplican, su pose/marco sellados y las filas de las tomas con quienes
   comparte intervalo de mundo), así que una toma intacta e independiente
   promociona contra el pack nuevo sin regenerar, mientras la toma editada —
   y cualquier dependiente por solape de mundo — sigue `stale_revision` en
   ambas direcciones. Un candidato anterior a SAI-253 conserva solo la regla
   antigua: promociona contra su pack exacto y es stale contra cualquier otro.
2. `condition_sample(doc, 10)` resuelve el frame de montaje 10 → toma `S01`,
   frame local 10, pose y cámara efectivas.
3. `conditioned_recipe_request` mapea eso a una petición de receta: las dimensiones
   las fuerza el pack (nunca las elige quien llama) y la semilla se deriva del
   digest de la pose si no se da una.
4. Esa receta se ejecuta contra el falso (es la superficie «receta» en este tramo).
5. `produce_candidate` sella un candidato inerte con su *receipt* (qué se pidió vs
   qué se produjo). Producir **no aprueba nada**: `approved_candidate` sigue `None`.
6. `inspect_artifact_bytes` (SAI-239) inspecciona los bytes entregados junto a un
   recibo independiente y publica procedencia atribuida (declarado/medido/desconocido).
   La procedencia **nunca aprueba** cinematográficamente (`cinematically_approved: false`).
7. Solo el Director promociona: `promote_candidate` con una revisión equivocada
   se niega y no toca nada; con la revisión del pack aprueba el candidato sellado
   si además su digest por toma recomputa sobre el pack vigente (SAI-253). El
   recibo nombra en `pack_digest` el pack contra el que se concedió la
   aprobación —para una toma independiente promocionada tras editar otra,
   distinto del pack bajo el que fue condicionada— y en
   `shot_dependency_digest` la ligadura por toma validada.

Puedes ver el mismo paso 1–5 desde la CLI (con el ejecutor falso determinista,
etiquetado `deterministic-fake-mock` en su propio recibo):

```bash
# Sin adivinar rutas: `cargo run` usa el target dir que toque (CARGO_TARGET_DIR o target/).
cargo run --locked --bin saiakera -- conditioning examples/el-paso-ensayo.json --candidate --shot=S01 --frame=10 --store=/tmp/ensayo-store
cargo run --locked --bin saiakera -- conditioning examples/el-paso-ensayo.json --promote=<CANDIDATE_ID> --store=/tmp/ensayo-store --expected-revision=<SOURCE_REVISION>
# y la procedencia de un artefacto:
cargo run --locked --bin saiakera -- provenance ruta/al/artefacto.png --receipt=recibo.json
```

(Los valores `<...>` salen del JSON que imprime el primer comando; la promoción
exige exactamente la `source_revision` del pack.)

## 6. Reintentos y caché: qué se indujo y qué se observó

- **Reintentos de lectura**: el falso responde `500` dos veces a `GET /history/{id}`
  y luego completa. El producto reintenta los GET (leer es seguro) y termina bien,
  con **1 solo POST**: total 11 llamadas HTTP frente a las 9 normales.
- **POST nunca se reenvía a ciegas**: si el primer `POST /prompt` falla con `500`,
  el producto declara el envío ambiguo (`outcome_unknown`) y no reintenta el POST.
  Recuperarse es buscar antes de enviar (reconciliación por `client_id`), no repetir.
- **Caché/adopción**: segunda ejecución idéntica contra el mismo servidor (tienda
  de trabajos nueva). El producto encuentra el prompt previo por `client_id`, lo
  adopta y hace **0 POSTs nuevos**; el falso además emite `execution_cached` para
  los nodos `6`,`7` en la repetición, y el producto lo reporta tal cual
  (`server_reported_cached_nodes`). Ojo: esos eventos los sintetiza el falso para
  ejercitar el parser real (SAI-236); ninguna caché de un ComfyUI real fue observada.

## 7. Esfuerzo del agente: presupuesto sí, tokens no (y por qué)

Cada ejecución guarda los contadores reales de `OperationContext` (la misma
telemetría que usa el broker de Code Mode, SAI-237): en esta máquina,
`samples_used=1` y `result_bytes_used=1024` por ejecución, `calls/variants/pixels=0`,
y el cuerpo del POST mide 935 bytes.

¿Y los *tokens*? **No existen como contador en el repo.** Ni `src/codemode.rs` ni
`src/operation.rs` cuentan tokens (lo único parecido es el «generation token» de
sesión, que es un secreto de sesión, no una medida). Inventar una estimación y
llamarla medición sería exactamente el fraude que esta tarea prohíbe. Por eso
`measurements.tokens.status` es `NOT_RUN` con su causa, y los bytes de payload se
registran aparte, con su nombre propio. Si algún día el broker registra tokens de
verdad, este harness los leerá de ahí; hasta entonces, `NOT_RUN`.

La VRAM se muestreó con `nvidia-smi` mientras corrían las piernas MOCK: el pico
observado (~2 GiB) es simplemente la memoria ocupada del host en reposo, porque el
falso no hace trabajo de GPU. Queda registrado como medido-idle, y la VRAM de
generación real es `NOT_RUN`.

¿Y la instalación limpia de un usuario nuevo (P07)? Su evidencia es la de SAI-242,
`evidence/sai242-certification.json` (commit `b54bd7c`): **23 PASS, 0 FAIL y
2 `NOT_RUN`** (`driver_absent`, `real_image`) en `x86_64-linux`, en la misma RTX 4060 Ti
con driver 620.85.02; queda enlazada desde el bloque `ac5_p07` del informe. Comparando
las tres superficies contra el JSON crudo con lo ya medido aquí arriba: mismas llamadas
(9 HTTP, 1 solo POST por ejecución) y mismo éxito en el falso (3/3 completas con recibo),
tiempos prácticamente empatados (medianas de 22/22/23 ms en loopback). ¿Y el famoso
«50 % menos tokens»? Sería una ventaja preciosa de la receta frente al JSON crudo, pero
hoy es solo una **hipótesis, no un resultado medido**: sin contador de tokens en el
producto no hay porcentaje que medir, así que en las tres superficies los tokens figuran
`NOT_RUN` y este informe no se inventa ninguno.

## 8. Por qué la GPU real es NOT_RUN aquí (compruébalo tú)

La GPU existe (`NVIDIA GeForce RTX 4060 Ti`, driver 620.85.02), pero falta todo lo
demás. Compruébalo sin descargar nada:

```bash
nvidia-smi --query-gpu=name,driver_version,memory.total,memory.used --format=csv,noheader
# python del bundle SAI-241 (solo lectura):
BUNDLE=../.worktrees/sai241-bundle-out/saiakera-media-bundle-x86_64-linux-comfyui0.50.0
timeout 20 "$BUNDLE/runtime/venv/bin/python" -c 'import torch'   # -> ModuleNotFoundError
timeout 20 "$BUNDLE/runtime/venv/bin/python" -c 'import PIL'     # -> ModuleNotFoundError
find "$BUNDLE" -name '*.safetensors' -size +1M | wc -l           # -> 0
cargo run --locked --bin saiakera -- media doctor --timeout-ms=800  # -> available=false (JSON por stdout)
```

Causas exactas: el bundle no trae `torch` ni `PIL` en su venv; el checkpoint
SD1.5 está excluido por decisión de licencia (referencia, no redistribución) y sus
pesos no están en el repo; no hay servidor ComfyUI levantado; y la antigua
workspace de `/tmp/sai230-ws` ya no existe (el runtime perdió `/tmp` una vez).
Arreglarlo de verdad exigiría descargar un provisioner de ~20 GB o `torch` más el
checkpoint: ambas cosas están **prohibidas** en esta tarea, así que la pierna real
queda `NOT_RUN` con causa, no forzada. En una máquina con torch, checkpoint y un
servidor ComfyUI propio, la ruta manual sería: `media doctor` para confirmar el
servidor, `media recipe plan`/`media recipe run` (o `media image`) contra ese
endpoint, y repetir este mismo informe — el harness detectaría los activos en su
sonda y su rama de «todo presente» lo declararía explícitamente.

## 9. Qué no hace este harness (a propósito)

- No publica nada: ni GitHub Releases, ni Actions, ni servicios de pago. «Publicar»
  aquí es commitear el informe y este tutorial en el repo.
- No descarga provisioners gigantes ni `torch`; no arranca servidores.
- No corre la suite completa ni un build release (el foco es proporcional al cambio:
  tests/harness/docs, cero cambios de producto en `src/`).
- No convierte ausencia de GPU en éxito, ni bytes en tokens, ni un MOCK en generación.

## 10. Si algo falla al repetirlo

- `cargo test` no encuentra el paquete: ejecuta desde la raíz del worktree
  (donde está `Cargo.toml`), no desde el directorio padre.
- El script se niega a usar el `--tmp` dado: debe estar fuera del repo (escríbelo
  como ruta absoluta junto al worktree, p. ej. `../.sai243-x`).
- `shellcheck` ausente: la pierna se registra `NOT_RUN`; `bash -n` seguirá pasando/fallando por su cuenta.
- Cambian los tiempos entre máquinas: normal. Lo comparable es la *igualdad* de
  grafos y conteos por superficie, y que cada cifra venga con su método al lado.
