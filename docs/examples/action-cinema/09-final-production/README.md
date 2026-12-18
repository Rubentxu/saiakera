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
6. Compara la propuesta con el original, explica las limitaciones y solicita revisión humana.

Desde la raíz, ejemplos de comandos (destinos nuevos):

```sh
cargo run --release --locked --example cinematic_project -- docs/examples/action-cinema/project.json docs/examples/action-cinema/04-station-duel/solution.composition.json station-final.json
cargo run --release --locked --example cinematic_project -- docs/examples/action-cinema/project.json docs/examples/action-cinema/05-road-chase/solution.composition.json road-final.json
cargo run --release --locked --example cinematic_project -- --continuity docs/examples/action-cinema/production/timeline.json
saiakera modules station-final.json --rehearsal station-final.mp4
saiakera modules road-final.json --rehearsal road-final.mp4
```

No afirmes que estos dos clips forman una película montada. El vínculo narrativo, el vestuario y la entrega de tarjeta no están renderizados. Si falta una capacidad, registra NOT_RUN y explica la alternativa.

## Entrega
Usa ../production/evidence-template.md. Incluye referencias, cambios, revisiones, resultados y decisiones pendientes. Rúbrica del índice. No se requiere proveedor externo.
