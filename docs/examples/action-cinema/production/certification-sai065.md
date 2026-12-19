# Certificación de la academia — SAI-065

Evidencia de ejecución real de las nueve lecciones y del montaje final
«El último enlace». Esta certificación mide geometría, declaraciones
narrativas y ficheros de vídeo; no certifica percepción humana,
fotorrealismo ni una release publicada.

| Campo | Valor |
|---|---|
| Revisión base certificada | `37b43fdd317693eb97e451d48ee6085d108acb93` (`origin/main`) |
| `build_revision` del binario | `37b43fdd317693eb97e451d48ee6085d108acb93` |
| Entorno | Export limpio `saiakera cinematic --academy <dir>`; comandos ejecutados dentro del workspace exportado, con destinos nuevos en un directorio de trabajo propio |
| Herramientas | `ffmpeg`/`ffprobe` 9.0.2 presentes en PATH; sin ellos los checks de vídeo habrían sido `NOT_RUN`, nunca `PASS` |
| Verificación previa | `scripts/verify-cinematic-academy.sh` con `CARGO_TARGET_DIR` y `TMPDIR` dentro del worktree: exit 0 |

## Export limpio

`cinematic --academy` exportó 38 ficheros (+ marcador `.saiakera-complete`)
en el momento de la certificación; con esta evidencia y el montaje
incorporados al allowlist, el export posterior incluye también
`certification-sai065.md`, `certification-contact-sheet.jpg` y
`final-montage.mp4`. Comprobaciones: cada fichero de
`docs/examples/action-cinema/` en el repositorio está presente en el
export con contenido idéntico, y todos los enlaces relativos entre
documentos del curso resuelven dentro del workspace exportado
(incluido `../../MANUAL.es.md`). Las nueve guías del `course.json`
existen en el export. Los fixtures originales no se modificaron.

## Las nueve lecciones

| Lección | Comandos reproducidos | Resultado observado | Estado |
|---|---|---|---|
| 01 Revelación | `inspect` starter/solution, `plan` starter, `lab`, `guide` solution | starter: exit 2, primer fallo F72 `occluded`, 14,36 % en F72; solution: exit 0, 96,70 % desde F72, 0 frames fallidos; `plan` propone 550 cm | PASS |
| 02 Tiempo | `modules --rehearsal` starter/solution directos y sobre las 2 composiciones compiladas | 4 renders exit 0; directo y compilado byte-idénticos por par (ver tabla de renders) | PASS |
| 03 Dojo | Ídem 02 | 4 renders exit 0; pares idénticos | PASS |
| 04 Estación | Ídem 02 + `cinematic --context` (lección 08) | 4 renders y context exit 0; pares idénticos | PASS |
| 05 Persecución | Ídem 02 | 4 renders exit 0; pares idénticos | PASS |
| 06 Continuidad narrativa | `cinematic --continuity` starter/solution | starter: exit 2, `conflict: true` con 2 conflictos (`unexplained_change` de vestuario dark-coat→grey-coat, `lost_object` access-card); solution: exit 0, `declared_transition` con motivo | PASS |
| 07 Propuestas | `--propose`, `--preview-proposal`, `--reverse-proposal`, preview de reversión, `--preview-proposal` sobre la solución, render del candidato | propose/preview/reverse/restored exit 0; `restored == starter.json` y `candidate == solution.json` como valores JSON; preview obsoleto sobre solution: exit 1, código `stale_proposal`; render del candidato exit 0 (byte-idéntico al de la solución 03) | PASS |
| 08 Director | Pasos CLI subyacentes: `--context` de la estación, `--continuity` de la solución 06 («la tarjeta quedó en la estación»), propuesta 07 rechazada al cambiar una copia de la base | context exit 0; base modificada: exit 1 `stale_proposal`. Piloto autónomo con una sesión de agente nueva y la skill instalada: **NOT_RUN** (no se lanzó una sesión independiente; la skill `saiakera-authoring` sí estaba disponible y se siguió su routing) | PASS comandos / NOT_RUN piloto |
| 09 Proyecto final | Compilar estación y carretera (soluciones 04/05), `--continuity production/timeline.json`, renders separados y montaje con ffmpeg (abajo) | timeline exit 0 (`declared_transition` de la tarjeta); renders exit 0; montaje producido y verificado con ffprobe | PASS con limitaciones declaradas |

Exit 2 en 01-starter y 06-starter es el resultado *esperado* del
ejercicio (la toma/diagnóstico correcto), no un fallo de la certificación.

## Renders reales (ffprobe)

Los ocho pares directo/compilado (lecciones 02–05, starter y solution)
son byte-idénticos por par (mismo MD5), lo que demuestra que la
composición compilada reproduce el rehearsal directo. Recuento con
`ffprobe -count_frames`:

| Render | Duración | fps medio | Frames | Tamaño (bytes) | MD5 |
|---|---|---|---|---|---|
| 02 starter | 4,000 s | 24/1 | 96 | 16487 | `113d32057f950d0f3e45958aadc02d3f` |
| 02 solution | 4,000 s | 24/1 | 96 | 30833 | `5383c7046b1b475308c579157fe5e714` |
| 03 starter | 4,000 s | 24/1 | 96 | 15148 | `f825225bb89501435014ed45a71043eb` |
| 03 solution | 4,000 s | 24/1 | 96 | 19848 | `69dd84a165c8bf4c41f76e4b09102059` |
| 04 starter | 4,000 s | 24/1 | 96 | 5602 | `adf9b141f34c2776f62a2569f9990092` |
| 04 solution | 4,000 s | 24/1 | 96 | 7981 | `1c292f6f99ebbb6c0dd5e5bdf4156cf9` |
| 05 starter | 4,000 s | 24/1 | 96 | 15022 | `64ac27b9024f1eba7f1ff1ab4da3d801` |
| 05 solution | 4,000 s | 24/1 | 96 | 35291 | `0e118f875a91dafb4a396c08ceaae181` |
| 01 solution (`guide`) | 5,000 s | 24/1 | 120 | 913338 | — (manifiesto `reveal.manifest.json`) |
| 07 candidato | 4,000 s | 24/1 | 96 | 19848 | idéntico a 03 solution |
| **Montaje final** | **8,000 s** | **24/1** | **192** | **42499** | `1ea944b4f3807343c92fac96fcccdab4` |

Todos los vídeos: h264, 576×324, `yuv420p`.

## Inspección visual de continuidad

Fotogramas extraídos en los cortes (f47/f48 en 02–03, f23/f24 y f71/f72
en 04, f47/f48 en 05, f0/f72 en 01, f95/f96/f191 del montaje) en
[`certification-contact-sheet.jpg`](certification-contact-sheet.jpg):

- **01:** f0 oculta la sonda tras el pilar; f72 de la solución la muestra
  a la derecha, visible. Coincide con `inspect` (96,70 %).
- **02:** en la solución, el corte A→B repite tiempo (`world_origin` 24
  frente a 48 del starter): el runner retrocede en el mundo al cambiar
  de cámara, como anuncia la guía; no es cámara lenta. La cámara B es
  travelling (`eye_end`), el starter no.
- **03:** el starter corta a la cámara B del lado opuesto del eje
  (`[0,3,-9]`), con dirección de pantalla invertida y la carretera
  vista desde atrás; la solución mantiene el mismo lado (`[4,3,9]`) y
  la dirección se conserva hasta f95.
- **04:** starter con tres planos idénticos; solución con general y dos
  planos cercanos (traveller y rival) con la columna en el borde. Los
  actores son cajas estáticas idénticas en tamaño: traveller y rival
  solo se distinguen por posición/etiqueta, no por vestuario.
- **05:** dos cajas-vehículo avanzan por la carretera; en la solución
  la cámara B hace travelling. Las trayectorias no cambian entre
  starter y solution (mismos renders base salvo cámara).
- **Montaje:** corte seco estación→carretera entre f95 (primer plano
  de la estación, columna a la izquierda) y f96 (carretera). No hay
  transición, rótulo ni plano de enlace entre ambos espacios.

## Montaje final — «El último enlace»

[`final-montage.mp4`](final-montage.mp4): concatenación sin
re-codificar (mismo códec/resolución/fps) del render compilado de la
solución 04 (estación) y el de la solución 05 (carretera):

```sh
printf "file '%s'\nfile '%s'\n" station-solution.mp4 road-solution.mp4 > montage-list.txt
ffmpeg -f concat -safe 0 -i montage-list.txt -c copy final-montage.mp4
```

Limitaciones declaradas (no son defectos ocultos; son el estado real):

1. **Sin vestuario ni tarjeta renderizados.** Alex es la caja abstracta
   `traveller`; el abrigo oscuro, la tarjeta de acceso y el mostrador
   existen solo como declaración narrativa (`production/timeline.json`,
   `06-narrative-continuity`). Ningún render inventa esas piezas.
2. **El rival no aparece en la carretera** y no se afirma que Alex
   conduzca un vehículo (`lead`/`follower` son vehículos abstractos).
3. **Separación de ejercicios:** solo 04 y 05 forman el montaje. 01–03
   son ensayos técnicos (Puerto, tiempo, eje) con dobles
   (`runner`/`partner`, sonda), no identidades canónicas de la historia.
4. **Corte seco** estación→carretera sin continuidad audiovisual
   adicional; la relación narrativa la aporta el timeline declarado.
5. **Sin música, texturas ni catálogo de entornos** resoluble todavía;
   la dirección de arte (`visual-bible.md`) es intención de autoría, no
   parámetros consumidos por el render.
6. **Release no certificada:** la academia está certificada en código
   fuente y en export limpio desde el binario local; no se afirma una
   release publicada ni un piloto con agente nuevo (lección 08).

## Criterios de aceptación (SAI-065)

| Criterio | Estado | Evidencia |
|---|---|---|
| 1. Nueve lecciones reproducibles con evidencia esperada y explicaciones; export limpio completo | PASS (08: piloto NOT_RUN declarado) | Tabla de lecciones; export verificado fichero a fichero |
| 2. Ocho composiciones ejecutadas y renders reales, ffprobe y continuidad inspeccionada; montaje final con limitaciones | PASS | Tabla ffprobe; contact sheet; `final-montage.mp4` 8,000 s / 192 frames / 24 fps |
| 3. Ningún render inventado de vestuario/tarjeta; gaps explícitos; fixtures originales preservados | PASS | Limitaciones 1–6; `git status` sin cambios en los JSON de las lecciones |
