# 01 — Revelación entre columnas

**Duración orientativa:** 25 min

## Objetivos de aprendizaje
Al terminar podrás explicar la técnica, modificar una entrada JSON y justificar el resultado con evidencia.

## Conceptos previos
Visibilidad: proporción de la silueta proyectada que no queda tapada. Ocupación: proporción de pantalla ocupada. Son medidas diferentes.

## Laboratorio guiado
Aprende a distinguir intención y medición. Desde la raíz del repositorio, crea una carpeta de salida nueva y usa:

```sh
saiakera inspect docs/examples/action-cinema/01-pillar-reveal/starter.json
saiakera plan docs/examples/action-cinema/01-pillar-reveal/starter.json
saiakera lab docs/examples/action-cinema/01-pillar-reveal/starter.json reveal.html
saiakera inspect docs/examples/action-cinema/01-pillar-reveal/solution.json
saiakera guide docs/examples/action-cinema/01-pillar-reveal/solution.json reveal.mp4
```
El actor es la sonda de Puerto, no un personaje humano. Mantén las reglas: ocultación inicial hasta F24, revelación desde F72, visibilidad mínima 90 %, ocupación mínima 3 %. Prueba 500 cm en una copia y diagnostica el primer fallo; pista: F72. La solución usa 550 cm. Los resultados históricos de Puerto son referencia, no una nueva ejecución. Reto: busca la alternativa válida más cercana y explica el compromiso. No cambies los umbrales.

## Práctica autónoma
Predice el resultado de 200, 500 y 550 cm antes de medir. Anota el primer fallo y compara con el umbral.

## Evaluación formativa
Identifica F72 y explica por qué cambiar el umbral no arregla la cámara.

Registra predicción, cambio realizado, comando, resultado observado y conclusión. Si el motor no ejecuta la escena, marca NOT_RUN o FAIL según corresponda; no inventes una evidencia.

## Pistas y solución
Primero revisa los nombres de campos y la ayuda del motor. Después compara starter.json y solution.json. La solución es candidata, no un resultado certificado.

[Volver al índice](../README.md)
