# Glosario ejecutable del dominio (SAI-043)

Qué significa cada concepto de Saiakera, con qué tipo Rust se
representa y qué responsabilidad tiene. Los tipos viven en
`src/film.rs` (identificadores, relojes e intervalos) y
`src/scene.rs` (unidades de longitud); las conversiones están
probadas en los tests citados, no solo documentadas.

## Identificadores

En v1 todo identificador era `String` pelado. Hoy cada concepto
lleva su envoltorio transparente: en JSON sigue siendo la misma
cadena (`#[serde(transparent)]`), y la validación de forma no
cambia (sigue en `Film::validate`, `Ensamblaje::validate` y
`valid_take_id` de `tomas`). Envolver distingue; validar sigue
siendo trabajo de `validate`.

| Concepto | Tipo | Dónde | Responsabilidad |
|---|---|---|---|
| Película | `FilmId` | `film::Film.film`, informes | Nombra el montaje completo (`"puerto-corte"`); no un plano ni una toma |
| Actor (sujeto) | `ActorId` | `film::Film.subject`, `FilmEvent.subject`, `FilmVerdict.subject` | El sujeto estable que miran reglas y eventos (`"probe"` en Puerto) |
| Plano (shot) | `ShotId` | `film::Shot.id`, cortes, diagnósticos, `FilmPatch` | Único entre los planos de una película (`"A"`, `"B"`) |
| Acontecimiento | `EventId` | `film::FilmEvent.id`, `ResolvedEvent.id` | Único entre los eventos declarados |
| Toma (take) | `TakeId` | `tomas::TakeRecord`, `Selection`, informes | Blake3 del contenido (64 hex); nombra un fichero inmutable del almacén |

Todavía son `String` en v1, a propósito, y el glosario los nombra
para que nadie los confunda con los de arriba: la instancia y el
padre de `modulos::Instance`, el `subject` y el `target_actor` de
`modulos::Ensamblaje`/`Camera` (el actor en la escena editable), el
`id` de `scene::Subject`, y el `shot` de `planner::Brief` (la
superficie de un solo plano; su lógica de selección pertenece a
otra ola). En las costuras con el montaje se convierten con
`to_string()` / `From` sin cambiar el documento.

## Relojes

Hay tres coordenadas para el mismo fotograma, y no son
intercambiables. `film::Clock` (`World` / `Montage`) declara a qué
reloj pertenece una regla o un acontecimiento; los envoltorios de
abajo tipan la posición en cada reloj.

| Concepto | Tipo | Significado |
|---|---|---|
| Montaje | `MontageFrame` | Fotograma de salida: el que cuentan `Film::frames`, `Shot.start/end` y el argumento `frame` de la CLI |
| Mundo | `WorldFrame` | Fotograma de la acción compartida: el de `Shot.world_origin`; mover un corte no lo desplaza |
| Local (del plano) | `LocalFrame` | Fotograma dentro del plano: 0 en el primero, `len - 1` en el último; es el que mueve la cámara de ese plano |

`film::Placement::locate` resuelve un fotograma de montaje a
plano + local + mundo; `Placement::montage/local/world()` devuelven
ese mismo fotograma ya tipado. Las conversiones viven en `Shot` y
devuelven `None` fuera del plano — nunca recortan en silencio:

- `local_of_montage` / `montage_of_local` — dentro del montaje,
  desplazan por `start`.
- `world_of_local` / `local_of_world` — desplazan por `world_origin`.
- `montage_of_world` — compone las dos anteriores.
- `montage_interval()` / `world_interval()` — el intervalo del
  plano en cada reloj.

## Intervalos

Todo intervalo de fotogramas es semiabierto `[inicio, fin)`:
`fin` es el primer fotograma **fuera**. Así son `Shot.start/end`,
las ventanas de `FilmRules` (`[0, keep_hidden_until)` oculta,
`[show_from, …)` revelación) y `film::FrameInterval`
(`len = fin - inicio`, `contains(f) = inicio <= f < fin`). Un
intervalo con `fin <= inicio` está vacío y `Film::validate` lo
rechaza con `empty_interval` (probado en los bordes: F0 pertenece
al primer plano, el fotograma `end` ya pertenece al siguiente).

## Unidades

| Magnitud | Declarado (JSON v1) | Mundo (Rust) | Conversión |
|---|---|---|---|
| Recorrido de cámara (`camera_end_cm`, `end_cm`) | centímetros enteros, carril 0–900 | metros (`f32`) | `scene::Centimeter::to_meters` = `cm × 0,01`; inversa `from_meters` redondea al centímetro |
| Posiciones y tamaños (`position`, `size`, `eye`…) | metros | metros | sin conversión |
| Profundidad de oclusión (`depth_cm`) | centímetros enteros | — | mismo factor `0,01` al llevarla a metros |
| Tasa de fotogramas | entero `fps` (v1) o racional `frame_rate` | segundos exactos (`TimeFraction`) | `FrameRate::time_at`: `f × denominador / numerador`, reducido sin flotantes |

La costura cm→m está en un solo sitio: `View::build` en
`src/scene.rs` (y `Shot::camera_end_m()` en `src/film.rs` para
consumidores de la librería). El campo serializado sigue siendo
el entero en centímetros de v1.

## Tiempos

Un fotograma `n` empieza en el instante `n` veces el periodo de
la tasa efectiva (`Film::rate()`: la racional declarada o el
`fps` entero como `fps/1`). `FrameRate::time_at` devuelve la
fracción reducida exacta — a `24000/1001`, el fotograma 24000
empieza en `1001/1` segundos —; `TimeFraction::to_f64` es solo
para alimentar la vista y el campo heredado, nunca para comparar
tiempos (probado a 24/1, a 25/1 y a 24000/1001 y 30000/1001).

## Qué queda fuera

- `planner::Brief` y su `shot: String` intactos: la ola paralela
  de selección (SAI-037) no se toca.
- Los manifiestos de `guide`, `lab`, `package`, `ensayo`,
  `estilo` y `sonido` conservan sus campos `String`: son la forma
  publicada de sus informes; la conversión ocurre al rellenarlos.
- Sin crates nuevos: todo sale de `serde`/`schemars` ya presentes.

## Tests que lo ejecutan

- `film::tests::ids_tipados_leen_v1_y_serializan_transparentes` —
  fixtures reales (`two-views`, `film-relojes`), forma JSON y
  esquema sin cambio.
- `film::tests::intervalos_y_relojes_en_los_bordes` — F0, frontera
  de corte y mundo desplazado, en ambas direcciones.
- `film::tests::tiempos_exactos_en_los_limites_de_tasa` — 24, 25 y
  tasas racionales en el fotograma exacto.
- `film::tests::centimetros_del_plano_en_metros` y
  `scene::subject_tests::centimetros_y_metros_en_los_limites` —
  ida y vuelta cm↔m en todo el carril 0–900.
