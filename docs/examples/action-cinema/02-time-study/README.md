# 02 — Tiempo y perspectiva

**Duración orientativa:** 30 min

## Objetivos de aprendizaje
Al terminar podrás explicar la técnica, modificar una entrada JSON y justificar el resultado con evidencia.

## Conceptos previos
Un fotograma es una muestra temporal. A 24 FPS, 48 fotogramas equivalen a dos segundos. world_origin indica dónde comienza la acción de cada plano.

## Laboratorio guiado

Compara world_origin 48 frente a 24: repetición temporal deliberada, no cámara lenta continua. El travelling es recto, no una órbita. No hay animación humana ni bullet time certificado.

Desde la raíz del repositorio, usa destinos nuevos:

```sh
saiakera modules docs/examples/action-cinema/02-time-study/starter.json --rehearsal lesson-2-before.mp4
saiakera modules docs/examples/action-cinema/02-time-study/solution.json --rehearsal lesson-2-after.mp4
```

Abre ambos vídeos y sus manifiestos. Si falla la validación, consulta help y schema; conserva el error. Certificado en SAI-065: ambos renders salen con código 0 (MP4 de 4,0 s, 96 frames a 24 fps, 576×324) y coinciden byte a byte con los renders de las composiciones compiladas; detalles en `../production/certification-sai065.md`. Pista: cambia una sola variable cada vez. Reto: Identifica el salto temporal y explica cuándo sería un recurso expresivo.

## Práctica autónoma
Compara los orígenes 48 y 24. Dibuja la correspondencia entre montaje y mundo; después cambia únicamente el travelling.

## Evaluación formativa
Explica por qué repetir tiempo no equivale a ralentizarlo.

Registra predicción, cambio realizado, comando, resultado observado y conclusión. Si el motor no ejecuta la escena, marca NOT_RUN o FAIL según corresponda; no inventes una evidencia.

## Pistas y solución
Primero revisa los nombres de campos y la ayuda del motor. Después compara starter.json y solution.json. La solución está certificada en SAI-065 para el binario indicado; no certifica percepción humana.

## Requalification variants (SAI-083, English)

Two single-variable variants sit next to this lesson, each changing
one thing against `solution.json`: `variant-freeze.json` (shot B gains
a SAI-076 `time_mapping` with a rate-0 freeze segment; prove it with
`frame` on the extracted `.film`) and `variant-orbit.json` (camera B
`travelling` → `orbital`, same endpoints, curved path). Full script:
[procedural README](../procedural/README.md). The starter and solution
above are byte-identical to the certified baseline.

[Volver al índice](../README.md)
