# SAI-269 (DT-10) — Informe de medición de la oleada DT-01..DT-09

**Revisión antes:** `cb3ac15` · **Revisión ahora:** `85b7548` (origin/main) · **Fecha:** 2026-12-24
**Datos:** [`sai269-measurement-report.json`](sai269-measurement-report.json) (este informe es su lectura legible)

**Veredicto en una línea:** el contexto de carga para tocar la familia CLI media bajó un 86,0% (objetivo −50% cumplido por esa definición) y el feedback focalizado sigue en ~4,6 s frente al objetivo de 60 s (cumplido, ya lo estaba en baseline); la compilación no cambió (cold 148,3→149,1 s, warm 9,77→9,76 s). No se aplicó ninguna reducción: cambiar código sin un probe que lo apoye repetiría el error de SAI-249, así que todo candidato queda como hallazgo numerado con sus números.

## Metodología

- **Tamaños:** `git show <rev>:<ruta>` (bytes y líneas `wc -l`) y `git ls-tree -r --long` para sumas de árbol. Atribución por revisión en cada número.
- **Contexto de cambios:** casos representativos re-verificados contra los diffs reales de cada commit de la oleada y la evidencia de su tarea (`evidence/sai26*.json`, citada por caso). Los probes de SAI-261/262/265 se aplicaron y revirtieron en sus tareas; aquí se reportan sus números de contexto con la cota honesta (ficheros y líneas tocadas no bajan).
- **Compilación emparejada:** perfil release (sin `[profile]` en `Cargo.toml`), `--locked`, `jobs=4` (config global en un host de 64 núcleos), wrapper sccache activo, cargo/rustc 1.99.0. Frío = `CARGO_TARGET_DIR` temporal fresco dentro del worktree (`.sai269-target` para `85b7548`; `.sai269-target-before` sobre un export de `cb3ac15` vía `git archive` en `.sai269-before`). El target compartido `/var/mnt/DiscoChino2-fast/cargo-targets` no se tocó ni se limpió. Caliente = `touch` de un fichero representativo (solo mtime; el árbol queda git-limpio) + `cargo check --release --locked` hasta verde, mediana de 3 tras un warmup sin medir. Delta sccache de la sesión: +293 peticiones / +36 hits Rust, así que los fríos son compilación real en su inmensa mayoría.
- **Feedback:** réplica del protocolo de SAI-268 (cinco binarios release ya construidos, ejecución secuencial en orden fijo, 3 rondas, mediana), emparejada `cb3ac15`/`85b7548`, más `cargo test` verde de sai243/sai247 en la revisión actual.
- **Servidores:** ComfyUI/OpenSandbox apagados a propósito; no se levantó ninguno. Todo es offline/fake, como en la evidencia de la oleada.

## Tamaños: antes (`cb3ac15`) y ahora (`85b7548`)

| Unidad | Antes (bytes) | Ahora (bytes) | Δ |
|---|---|---|---|
| `src/main.rs` | 621395 | 538704 | −13,3% |
| `src/media_cli.rs` (nuevo) | — | 86944 | — |
| `src/media_comfy.rs` (fachada) | 336761 | 85991 | −74,5% |
| `media_comfy/` (5 submódulos) | — | 261724 | — |
| **Árbol media_comfy** | **336761** | **347715** | **+3,3%** |
| `src/media_provenance.rs` (fachada) | 206786 | 13633 | −93,4% |
| `media_provenance/` (3 submódulos) | — | 219369 | — |
| **Árbol media_provenance** | **206786** | **233002** | **+12,7%** |
| `src/discovery.rs` | 387792 | 397921 | +2,6% |
| `src/jobs.rs` | 125283 | 149577 | +19,4% |
| `src/mcp.rs` (referencia, sin split) | 396317 | 398174 | +0,5% |
| **Total `src/**/*.rs`** | **9959205** (117 fich.) | **10038257** (126 fich.) | **+0,8%** |

Lectura honesta:

- En `main.rs`, la extracción de SAI-263 por sí sola bajó 621395→535813 bytes (−13,8%, verificado en `439803e`). Commits posteriores de la oleada devolvieron +2891 bytes netos; el neto oleada es −82691 bytes (−13,3%).
- La familia completa no se encogió: `main.rs + media_cli.rs` suman ahora 625648 bytes frente a 621395 antes (+0,7%). Hubo relocalización, no reducción.
- Los árboles crecen (fachadas y re-exports cuestan más que el ahorro del movimiento verbatim): comfy +10954 bytes, provenance +26216 bytes (incluye el enum tipado de SAI-266: `inspection.rs` 126040→142232, +12,8% en `9da34c3`).
- Lo que sí baja fuerte es el **fichero máximo** de cada árbol: media_comfy 336761→111606 (`workflow.rs`, −66,9%) y media_provenance 206786→142232 (`inspection.rs`, −31,2%).
- `jobs.rs` crece por funcionalidad: +20402 bytes en SAI-260 (unión de inputs) y +3892 en SAI-267 (constantes). No es deuda oculta (ver caso D y F-02).

## Contexto de cambios representativos

Formato por caso: ficheros tocados y líneas cambiadas **no bajan** cuando el cambio es intra-capa (cota honesta, ya declarada en SAI-261/262/265); lo que baja es el **contexto a cargar** para hacer el cambio. Bytes/líneas de contexto, antes → después.

| Caso | Cambio representativo | Contexto antes | Contexto después | Δ contexto |
|---|---|---|---|---|
| A · SAI-263 | Handler `media recipe` | `main.rs` 621395 B / 13076 L (línea 5596) | `media_cli.rs` 86944 B / 1862 L (línea 980) | **−86,0% bytes** |
| B1 · SAI-261 | Probe validación workflow (SAI-228) | `media_comfy.rs` 339703 B / 8544 L (edición 3476) | `workflow.rs` 111606 B / 2757 L (edición 547) | −67,1% bytes, −68% líneas |
| B2 · SAI-262 | Probe reconciliación en `find_existing_prompt` | `media_comfy.rs` 180048 B / 4501 L (edición 1491) | `execution.rs` 31772 B / 835 L (edición 204) | −82,4% bytes, −81% líneas |
| C1 · SAI-265 | Probe topes de presentación provenance | `media_provenance.rs` 4999 L (span 2505) | `presentation.rs` 454 L (span 279) | **−91% líneas** |

- **Caso A (familia CLI media, SAI-263** — `evidence/sai263-media-cli.json`, commit `439803e`**).** Caracterización byte-idéntica: 25 invocaciones con sha256 de stdout/stderr/exit iguales antes/después (`diff -r` vacío); bloque movido byte-idéntico salvo dos `pub(crate)`. Re-verificado aquí: tamaños en `439803e^`/`439803e` y handler en `media_cli.rs:980` sobre `85b7548`. Ficheros tocados: 1→1 (en `main.rs` queda solo el dispatch de una línea).
- **Casos B1/B2 (validación workflow y ejecución, SAI-261/262).** Probes aplicados y revertidos en sus tareas (solo evidencia): B1 tocó 3+/2− en ambos lados (diff 800 B → 778 B) y B2 1+/1− en ambos (555 B → 566 B). Baterías idénticas antes/después en ambos casos. Los diffs no se encogen; el contexto sí (−68% / −81% líneas).
- **Caso B3 (regla de validación, SAI-267** — `evidence/sai267-shared-limits.json`, commit `85b7548`**).** Cambiar la cota de semilla ejecutable (65535) exigía antes ≥3 sitios Rust (constante + 3 mensajes `format!` en `jobs.rs` + `seed_bound_error` en `media_comfy.rs`) y ≥3 sitios TS (`seed.ts` —cuyo mensaje ni interpolaba su propia constante—, `client.ts`, `media-recipe.ts`); lo mismo en menor medida para dimensiones 16..=8192 y cfg 0..=100. Después: una constante Rust (`ExecutableSeed::MAX` y familia) publicada al esquema, generada a TS (`EXECUTABLE_SEED_MAX`) y consumida interpolando en chequeos y mensajes; códigos (`invalid_intencion` / `seed_out_of_range` / `comfy_recipe_invalid_request`) intactos a propósito. Conteo bruto de líneas con `65535` en `src + sdk/typescript/src`: 102 (`80c6683`) → 88 (`85b7548`); los residuales son sobre todo máximos legítimos de esquema (ver F-10). Esta es la reducción de copias más clara de la oleada.
- **Caso C1 (tope de presentación, SAI-265).** Probe de 2 líneas en ambos lados; contexto 4999→454 líneas (−91%) y span entre puntos de edición 2505→279 (−89%). Hoy `presentation.rs` tiene 515 líneas (tras SAI-266): sigue a −89,7% del monolito.
- **Caso C2 (campo de procedencia, SAI-266** — `evidence/sai266-typed-evidence.json`**).** `Attributed<T>` pasa de struct con campos públicos a enum tipado. Estados incoherentes (p. ej. `measured`+null, `unknown`+valor, status `verified`) eran construibles y deserializables antes; ahora son irrepresentables en memoria y `Err` al deserializar. El JSON en cable es byte-idéntico (diff de captura vacío; digest de fixture `165a634f…` idéntico antes/después; esquema schemars idéntico). Coste: +16192 bytes en `inspection.rs`. Beneficio = rechazo en la frontera de tipos, no reducción de contexto.
- **Caso D (unión de inputs de jobs, SAI-260).** Ruta evolucionada: 4 escrituras + 4 lecturas con significado ajeno (`count:=steps`, `fps:=width`, `end_cm:=height`, `seed<-frame`) → 0; dos validaciones por round-trip eliminadas. Coste: +20402 bytes en `jobs.rs`. Se cuenta aquí para que el crecimiento de `jobs.rs` no se lea como regresión.

## Compilación (emparejada, esta sesión)

| Unidad de build | `cb3ac15` (antes) | `85b7548` (ahora) | Δ |
|---|---|---|---|
| Cold release (default) | 148,32 s | 149,10 s | +0,5% (ruido) |
| Warm check release (default) | 9,77 s (mediana ×3) | 9,76 s (mediana ×3) | ≈ 0 |
| Warm check release (`--features mcp`) | NOT_RUN¹ | 10,06 s (mediana ×3) | — |
| Warm check release (`--features opensandbox`) | NOT_RUN¹ | 9,97 s (mediana ×3) | — |
| Feature-cold release (`--features mcp` / `opensandbox`) | NOT_RUN¹ | 137,59 s / 136,53 s | — |

¹ NOT_RUN con causa: las builds por feature se exigían en la revisión actual; el cold/warm default emparejado ya establece la paridad antes/después y el delta por feature en actual es ~0 (9,76 vs 10,06/9,97 s), así que medir `cb3ac15` con features (~5 min extra) no cambiaría ningún veredicto. Sin números inventados.

Lectura: los splits dentro de un único crate no mueven el tiempo de compilación en ninguna dirección medible. El crate `saiakera` domina el frío (~137 s recompilando solo él con dependencias calientes) y el recheck caliente (~10 s toque donde toque, porque es el mismo crate). Bajar estos tiempos exigiría trocear crates (riesgo de API pública) o retirar código: esta medición no apoya ninguna de las dos (F-06).

## Feedback focalizado

- **SAI-268** (`evidence/sai268-shared-fixtures.json`, base `80c6683`): medianas directas en caliente 5,12 s antes → 5,04 s después, rangos solapados, sin speedup causal atribuible a los fixtures compartidos; objetivo de 60 s ya cumplido en su base.
- **Réplica emparejada de esta sesión** (`cb3ac15` → `85b7548`, mismo protocolo, 3 rondas): **4,87 s → 4,64 s** de mediana (Δ −0,23 s, −4,7%; rondas 4,81/4,87/5,37 → 4,69/4,62/4,64). Tercera medición independiente con la misma lectura: no hay speedup causal que atribuir; hay paridad con margen.
- **Verde ahora:** `cargo test --release --locked --features opensandbox --test sai243_media_journey --test sai247_provenance_surfaces` en `85b7548`: 1+3 passed. Y las 12 pruebas de las cinco suites verdes en las 3 rondas directas de ambas revisiones.
- El tiempo lo domina producto, no fixtures: `sai237_media_codemode` consume 3,76 s de los 4,64 s (81%) en esperas de poll del fake; `sai243` 0,40 s; `sai247`/`sai255` ~0,25 s; `sai256` 0,00 s (su pata live invitada queda NOT_RUN sin endpoint en ambas revisiones).

## Veredicto por objetivo del plan

1. **Contexto −50% (familia CLI media): CUMPLIDO** por la definición de contexto de carga del handler: 621395 → 86944 bytes (−86,0%, caso A). **No cumplido** como reducción de código total: `main.rs` neto −13,3% en la oleada y la familia `main.rs + media_cli.rs` +0,7%. Se reportan ambas lecturas para no vender una relocalización como una reducción.
2. **Feedback <60 s: CUMPLIDO** con margen ~13× (4,64 s mediana directa en caliente; ~10 s de `cargo check` incremental en las tres feature sets). Ya estaba cumplido en baseline (4,87 s emparejado; 5,12 s en SAI-268): la oleada lo preservó, no lo creó. El cold completo (149 s) no es el bucle de feedback focalizado y queda fuera de este objetivo, declarado como tal.

## Hallazgos (sin refactor: ninguno tiene probe de apoyo en esta tarea)

- **F-01 · `discovery.rs` creció y sigue arriba.** 387792→397921 bytes (+2,6%). La oleada añadió superficie (inputs media en SAI-260, límites publicados en SAI-267) sin partirlo. Split solo con probe representativo.
- **F-02 · El crecimiento de `jobs.rs` es funcional.** 125283→149577 (+19,4%): unión SAI-260 (+20402) y constantes SAI-267 (+3892). El caso D contabiliza su beneficio; no leerlo como regresión.
- **F-03 · `main.rs` sigue siendo el fichero mayor** (538704 bytes / 11302 líneas). SAI-263 dejó fuera a propósito las superficies CLI de jobs/provenance. Extraer otra familia es plausible, pero sin probe medido no se hace.
- **F-04 · `media_provenance/inspection.rs` concentra 142232 bytes.** La fachada ya es fina (13633); inspection acumula recuperación PNG + parseo + atribución + informe + tests y fue el único submódulo que creció (SAI-266). Split adicional solo con probe.
- **F-05 · Los splits redistribuyen y engordan levemente los árboles.** comfy +3,3%, provenance +12,7%, total `src` +0,8% (9959205→10038257). El beneficio medido es contexto-por-cambio (−68%…−91%), nunca tamaño total: declararlo evita vender splits como reducción.
- **F-06 · La compilación es invariante a los splits de módulos (un solo crate).** Cold emparejado 148,32→149,10 s; warm 9,77→9,76 s (default), 10,06 s (mcp), 9,97 s (opensandbox). Recortar tiempos exigiría trocear crates o retirar código; sin evidencia que lo apoye aquí.
- **F-07 · El feedback lo dominan esperas de producto, no fixtures.** `sai237` quema el 81% de la mediana (3,76/4,64 s) en polls. Tres mediciones coinciden en que los fixtures compartidos no aceleran (5,12→5,04 en SAI-268; 4,87→4,64 emparejado aquí, rangos casi tocándose). Siguiente palanca si hiciera falta: cadencia de poll, fuera del alcance DT.
- **F-08 · `mcp.rs` (398174 bytes) quedó prácticamente intacto** (+0,5%) y compite con `discovery.rs` como mayor unidad. Misma regla que F-01/F-03: sin probe, sin split.
- **F-09 · Inconsistencia preexistente de la cota `steps` (registrada por SAI-267, sigue abierta).** TS recipe rechaza `steps>65535`; Rust ejecuta con `steps!=0`; el esquema MCP anuncia máximo 4294967295. Canonizar la cota TS en Rust sería cambio de comportamiento, no refactor; DT-10 no lo toca.
- **F-10 · El conteo bruto de `65535` engaña.** 102→88 líneas en `src + sdk` contienen el literal, pero la mayoría ya son máximos legítimos de esquema (discovery/mcp/film/guide) o la propia constante generada. Lo consolidado por SAI-267 es el single-source de mensajes de validación (caso B3); no perseguir el cero bruto.

## Reducciones aplicadas: ninguna

AC2 y AC3 se cumplen trivialmente: SAI-269 no cambia código de producción ni de tests, solo añade este informe y sus datos. Cero regresiones de contrato público y cero dependencias nuevas por construcción. Cada candidato anterior queda como hallazgo con números, a la espera de un probe de cambio representativo que lo apoye (lección SAI-249).

## Límites

- **Tiempos de compilación:** una máquina y una sesión, `jobs=4` por config global (host de 64 núcleos), release sin overrides de perfil, sccache activo (delta de sesión +36 hits sobre +293 peticiones: los fríos fueron ~88% compilación real). Los segundos absolutos dependen del entorno; el delta emparejado antes/después en el mismo setup es la afirmación soportada.
- **Feature builds en `cb3ac15`: NOT_RUN** con la causa en la tabla de compilación. **Patas live** de sai237/sai256: NOT_RUN sin endpoint en ambas revisiones (servidores apagados por instrucción).
- **Diffs de probes B1/B2/C1:** vienen de probes aplicados y revertidos en SAI-261/262/265 (evidencia citada); los contextos de fichero a su alrededor sí se re-verificaron contra git en esta sesión. Ningún probe es comportamiento publicado.
- **Líneas** = conteo de saltos de línea (`wc -l`); porcentajes calculados sobre los enteros exactos citados.

## Comandos exactos de la evidencia

```bash
git show cb3ac15:src/main.rs | wc -c -l            # y equivalentes por unidad/revisión
git ls-tree -r --long <rev> src/                   # sumas de árbol y totales
git log --oneline cb3ac15..85b7548
git grep -c 65535 80c6683 -- src sdk/typescript/src   # y 85b7548
CARGO_TARGET_DIR=<wt>/.sai269-target cargo build --release --locked   # (+ --features mcp|opensandbox)
CARGO_TARGET_DIR=<wt>/.sai269-target-before cargo build --release --locked   # export git-archive de cb3ac15
touch src/media_comfy/workflow.rs && cargo check --release --locked [--features mcp|opensandbox]   # ×3 + warmup
cargo test --release --locked --features opensandbox --test sai243_media_journey --test sai247_provenance_surfaces
# protocolo directo SAI-268: .sai269-target/release/deps/sai243*-* sai247*-* sai255*-* sai256*-* sai237*-* (×3 rondas)
```

**Limpieza:** targets temporales eliminados tras medir y verificado con `git status`: `.sai269-target` (1,4 GB), `.sai269-target-before` (839 MB), `.sai269-before` (24 MB, export de `cb3ac15`). El target compartido nunca se limpió ni se usó como frío. Árbol limpio salvo los dos ficheros de evidencia de esta tarea.

