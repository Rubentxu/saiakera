# 03 — Continuidad en el dojo

**Duración orientativa:** 35 min

## Objetivos de aprendizaje
Al terminar podrás explicar la técnica, modificar una entrada JSON y justificar el resultado con evidencia.

## Conceptos previos
El eje de acción es una línea imaginaria entre sujetos o en la dirección del movimiento. Cruzarlo puede invertir la dirección aparente.

## Laboratorio guiado

Compara cámaras a lados opuestos y al mismo lado del eje. Los actores son cajas móviles, no una pelea animada.

Desde la raíz del repositorio, usa destinos nuevos:

```sh
saiakera modules docs/examples/action-cinema/03-dojo-continuity/starter.json --rehearsal lesson-3-before.mp4
saiakera modules docs/examples/action-cinema/03-dojo-continuity/solution.json --rehearsal lesson-3-after.mp4
```

Abre ambos vídeos y sus manifiestos. Si falla la validación, consulta help y schema; conserva el error. Estas escenas son candidatas no ejecutadas. Pista: cambia una sola variable cada vez. Reto: Inspecciona la dirección de pantalla a ambos lados del corte; no confundas un juicio visual con una regla certificada.

## Práctica autónoma
Compara F46–49 en los vídeos y manifiestos. Dibuja la posición de las cámaras respecto al eje.

## Evaluación formativa
Justifica qué versión mantiene mejor la orientación; si no hay evidencia suficiente, declara indeterminado.

Registra predicción, cambio realizado, comando, resultado observado y conclusión. Si el motor no ejecuta la escena, marca NOT_RUN o FAIL según corresponda; no inventes una evidencia.

## Pistas y solución
Primero revisa los nombres de campos y la ayuda del motor. Después compara starter.json y solution.json. La solución es candidata, no un resultado certificado.

[Volver al índice](../README.md)
