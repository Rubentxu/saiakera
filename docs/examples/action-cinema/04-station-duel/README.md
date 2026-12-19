# 04 — Tensión en la estación

**Duración orientativa:** 35 min

## Objetivos de aprendizaje
Al terminar podrás explicar la técnica, modificar una entrada JSON y justificar el resultado con evidencia.

## Conceptos previos
Un plano general orienta; un plano cercano dirige la atención. El campo visual (fov_deg) controla cuánto espacio entra en cuadro.

## Laboratorio guiado

Compara tres planos idénticos con un general y dos planos más cercanos. Experimenta con fov_deg y duración.

Desde la raíz del repositorio, usa destinos nuevos:

```sh
saiakera modules docs/examples/action-cinema/04-station-duel/starter.json --rehearsal lesson-4-before.mp4
saiakera modules docs/examples/action-cinema/04-station-duel/solution.json --rehearsal lesson-4-after.mp4
```

Abre ambos vídeos y sus manifiestos. Si falla la validación, consulta help y schema; conserva el error. Certificado en SAI-065: ambos renders salen con código 0 (MP4 de 4,0 s, 96 frames a 24 fps, 576×324) y coinciden byte a byte con los renders de las composiciones compiladas; detalles en `../production/certification-sai065.md`. Pista: cambia una sola variable cada vez. Reto: Explica qué información aporta cada corte. La comprensión narrativa requiere revisión humana.

## Práctica autónoma
Identifica la información nueva en cada plano. Cambia solo fov_deg y compara antes/después.

## Evaluación formativa
Explica el ritmo y solicita una revisión humana sin contarle previamente la intención.

Registra predicción, cambio realizado, comando, resultado observado y conclusión. Si el motor no ejecuta la escena, marca NOT_RUN o FAIL según corresponda; no inventes una evidencia.

## Pistas y solución
Primero revisa los nombres de campos y la ayuda del motor. Después compara starter.json y solution.json. La solución está certificada en SAI-065 para el binario indicado; no certifica percepción humana.

[Volver al índice](../README.md)
