# Saiakera Film Academy — Action Cinema

Nueve lecciones con ejercicios originales inspirados en técnicas de Matrix, sin recursos de la película. Empieza por Puerto, luego tiempo, continuidad, tensión y persecución abstracta. Cada carpeta tiene guía, entrada editable y solución candidata. Requiere Saiakera instalado y FFmpeg/FFprobe para vídeo. Ejecuta desde la raíz; usa destinos nuevos. No se incluyen vídeos generados ni se acredita ejecución: NOT_RUN. Los ejercicios 02–05 usan el contrato de rehearsal observado en examples/el-paso-ensayo.json; no son recreaciones fotorrealistas ni certifican percepción humana. Las lecciones 01–07 pueden realizarse sin IA; 08–09 utilizan la skill con un agente. No requieren proveedores de vídeo externos.

1. [01-pillar-reveal](01-pillar-reveal/README.md)
2. [02-time-study](02-time-study/README.md)
3. [03-dojo-continuity](03-dojo-continuity/README.md)
4. [04-station-duel](04-station-duel/README.md)
5. [05-road-chase](05-road-chase/README.md)

Tutor: explica intención, deja probar, ofrece una pista, compara solución solo a petición. Registra comandos, revisión, resultados y límites. No modifiques originales.

## Guía docente

**Nivel:** inicial, sin conocimientos de cine ni Rust. **Duración:** aproximadamente 5 horas y 15 minutos, más instalación. **Resultados:** interpretar JSON, distinguir mundo y montaje, evaluar visibilidad, comparar encuadres y justificar cambios con evidencia.

### Preparación (15 minutos)
Instala Saiakera siguiendo [el manual](../../MANUAL.es.md). Comprueba `saiakera help`, `saiakera schema`, `ffmpeg -version` y `ffprobe -version`. Trabaja desde la raíz del checkout. Copia las escenas antes de modificarlas. Usa un directorio de trabajo propio y destinos nuevos; no sobrescribas originales. JSON usa comillas dobles, números y listas; no admite comentarios.

### Método de aprendizaje
1. Lee el objetivo y predice el resultado.
2. Ejecuta el ejemplo inicial y observa el informe o vídeo.
3. Cambia una variable, ejecuta de nuevo y compara.
4. Explica el resultado antes de consultar la solución.
5. Completa el reto y registra evidencia.

### Evaluación final
Entrega una escena editable, dos variantes, comandos reproducibles, revisión del motor, evidencia visual si se generó y una explicación de continuidad, encuadre y limitaciones. Rúbrica: comprensión 25%, edición reproducible 25%, evidencia 30%, reflexión 20%. No se penaliza una limitación del motor correctamente identificada. No se acredita un resultado no ejecutado.

### Glosario
Actor: entidad de escena. Cámara: punto de vista. Plano: intervalo de montaje. Toma: variante de un plano. Fotograma: muestra temporal. Oclusión: objeto que tapa a otro. Travelling: desplazamiento de cámara. FOV: campo visual. Restricción: intención verificable. Evidencia: resultado observado, no una suposición.

## Framework lab — shared characters

Lessons 02–05 now also have starter.composition.json and solution.composition.json. project.json is the shared character catalog. The actor defines its position and trajectory; the character defines size and identity. The first Puerto lesson remains a legacy compatibility exercise.

From the repository or exported workspace root:

```sh
saiakera cinematic docs/examples/action-cinema/project.json docs/examples/action-cinema/03-dojo-continuity/starter.composition.json dojo-compiled.json
saiakera modules dojo-compiled.json --rehearsal dojo-compiled.mp4
saiakera capabilities --json
```

Ask the tutor: “Make the runner taller in the dojo, but preserve the other scenes.” Discover that changing the shared definition affects other lessons; propose an explicit variant instead of silently editing the catalog. Compare compiled JSON and the original. Ask before changing shared identity or approved takes. The native cinematic command is integrated in source; runtime tests and renders are NOT_RUN. Check the installed binary capabilities before use.

### Context and reusable props (experimental)

Lesson 04 also resolves the shared column and camera definitions. Before editing, inspect the declared context:

```sh
saiakera cinematic --context docs/examples/action-cinema/project.json docs/examples/action-cinema/04-station-duel/starter.composition.json
```

A null definition means unresolved, not permission to invent it. The projection is not a validation result. Compose with the existing three-path command and then rehearse. Try changing a camera reference rather than duplicating its definition. Narrative state remains unknown. Runtime NOT_RUN.

## Advanced lab: narrative continuity

[06 — Continuidad narrativa](06-narrative-continuity/README.md) (25 minutos adicionales). Compare declared identity, wardrobe and inventory across scenes. This is separate from visual validation.

[07 — Propuestas creativas reversibles](07-creative-proposals/README.md) (30 minutos adicionales). Compare variants without changing originals.

[08 — Dirige mediante lenguaje natural](08-director-workflow/README.md) (35 minutos adicionales). Integrates contextual skill, composition, narrative continuity and reversible proposals in a capstone exercise. Pilot NOT_RUN.

## Proyecto final — El último enlace

[09 — Proyecto final](09-final-production/README.md) (45 minutos). Sigue el [guion](production/story.md), la [dirección artística](production/visual-bible.md), el [índice de recursos](production/resource-index.md) y el timeline declarado. El [manifiesto del curso](course.json) es un índice educativo, no un contrato del motor. Las lecciones 01–03 son ensayos técnicos; 04–05 aportan escenas de producción y 06–08 herramientas de dirección. Entrega la [plantilla de evidencias](production/evidence-template.md). Piloto y render NOT_RUN.

## Distribución autónoma

Con un binario que anuncie cinematic, ejecuta `saiakera cinematic --academy academy-workspace` y entra en el directorio nuevo. El curso conserva docs/examples/action-cinema y sus rutas relativas. No requiere checkout ni Rust. Los comandos nativos y la extracción están integrados en código, no certificados en una release. Runtime NOT_RUN.
