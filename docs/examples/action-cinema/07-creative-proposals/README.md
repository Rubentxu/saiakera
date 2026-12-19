# 07 — Propuestas creativas reversibles (30 minutos)

## Objetivo
Experimentar con una cámara sin alterar la escena original. Una propuesta guarda intención, revisión base y documentos antes/después. No equivale a aprobación.

## Laboratorio
Desde la raíz, utiliza una carpeta de trabajo nueva y estos comandos. Los ficheros de salida no deben existir.

```sh
saiakera cinematic --propose docs/examples/action-cinema/03-dojo-continuity/starter.json docs/examples/action-cinema/03-dojo-continuity/solution.json "Preserve screen direction" > proposal.json
saiakera cinematic --preview-proposal docs/examples/action-cinema/03-dojo-continuity/starter.json proposal.json > candidate.json
saiakera modules candidate.json --rehearsal candidate.mp4
saiakera cinematic --reverse-proposal proposal.json > reverse.json
saiakera cinematic --preview-proposal candidate.json reverse.json > restored.json
```

Compara restored.json con starter.json como valores JSON, no por espacios. Prueba a previsualizar proposal.json sobre solution.json: debe rechazarse por revisión obsoleta. No sobrescribas originales.

## Reflexión
¿Qué cambia en la cámara B? ¿Qué permanece? ¿Por qué una propuesta válida no garantiza una buena escena? El agente debe explicar el alcance y solicitar autorización antes de sustituir una toma aprobada. El adaptador solo previsualiza: no integra el almacén de tomas ni aplica cambios.

## Evaluación
Entrega propuesta, candidato, reversión y evidencia de rechazo obsoleto. Certificado en SAI-065: propose/preview/reverse/restored salen 0, `restored` reproduce el starter como valor JSON, la preview sobre la solución sale 1 con `stale_proposal` y el render del candidato sale 0. Ver `../production/certification-sai065.md`.
