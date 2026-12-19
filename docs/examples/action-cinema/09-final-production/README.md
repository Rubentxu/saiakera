# 09 — Proyecto final: El último enlace (45 minutos)

## Objetivo
Dirigir una secuencia coherente reutilizando el catálogo, la skill y las composiciones. No necesitas diseñar todos los recursos desde cero.

## Preparación
Lee ../production/story.md, visual-bible.md y resource-index.md. Consulta ../project.json solo para las referencias necesarias. Instala y descubre saiakera-authoring. Usa una carpeta de trabajo nueva.

## Laboratorio
Pide al agente: "Dirige El último enlace. Conserva la identidad de Alex y su abrigo; mejora la cámara B de la estación sin modificar la carretera. Explica las decisiones y verifica lo que puedas."

1. Consulta contexto de la composición de estación con el adaptador experimental.
2. Crea una variante local de cámara, preservando catálogo y originales.
3. Compón estación y carretera con el catálogo compartido.
4. Evalúa el timeline declarado de producción.
5. Genera ensayos separados con modules --rehearsal si el motor lo permite.
6. Monta ambos clips con ffmpeg (ver el bloque siguiente) y verifica el resultado con ffprobe.
7. Compara la propuesta con el original, explica las limitaciones y solicita revisión humana.

Desde la raíz, ejemplos de comandos (destinos nuevos):

```sh
saiakera cinematic docs/examples/action-cinema/project.json docs/examples/action-cinema/04-station-duel/solution.composition.json station-final.json
saiakera cinematic docs/examples/action-cinema/project.json docs/examples/action-cinema/05-road-chase/solution.composition.json road-final.json
saiakera cinematic --continuity docs/examples/action-cinema/production/timeline.json
saiakera modules station-final.json --rehearsal station-final.mp4
saiakera modules road-final.json --rehearsal road-final.mp4
printf "file '%s'\nfile '%s'\n" station-final.mp4 road-final.mp4 > montage-list.txt
ffmpeg -f concat -safe 0 -i montage-list.txt -c copy final-montage.mp4
ffprobe -v error -count_frames -show_entries stream=avg_frame_rate,nb_read_frames -show_entries format=duration final-montage.mp4
```

La certificación SAI-065 montó estos dos clips en `../production/final-montage.mp4` (concatenación ffmpeg sin re-codificar: 8,0 s, 192 frames a 24 fps), con las limitaciones declaradas en `../production/certification-sai065.md`. El vínculo narrativo, el vestuario y la entrega de tarjeta siguen sin estar renderizados: son declaración narrativa, no geometría.

## Entrega
Usa ../production/evidence-template.md. Incluye referencias, cambios, revisiones, resultados y decisiones pendientes. Rúbrica del índice. No se requiere proveedor externo.
