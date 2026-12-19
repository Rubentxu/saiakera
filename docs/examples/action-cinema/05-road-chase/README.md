# 05 — Persecución abstracta

**Duración orientativa:** 40 min

## Objetivos de aprendizaje
Al terminar podrás explicar la técnica, modificar una entrada JSON y justificar el resultado con evidencia.

## Conceptos previos
Una trayectoria define posiciones en fotogramas clave. Un travelling mueve la cámara; no modifica la trayectoria del actor.

## Laboratorio guiado

Dos cajas móviles representan vehículos. Compara cámara fija y travelling. Cambia solo la cámara B en una copia.

Desde la raíz del repositorio, usa destinos nuevos:

```sh
saiakera modules docs/examples/action-cinema/05-road-chase/starter.json --rehearsal lesson-5-before.mp4
saiakera modules docs/examples/action-cinema/05-road-chase/solution.json --rehearsal lesson-5-after.mp4
```

Abre ambos vídeos y sus manifiestos. Si falla la validación, consulta help y schema; conserva el error. Certificado en SAI-065: ambos renders salen con código 0 (MP4 de 4,0 s, 96 frames a 24 fps, 576×324) y coinciden byte a byte con los renders de las composiciones compiladas; detalles en `../production/certification-sai065.md`. Pista: cambia una sola variable cada vez. Reto: Comprueba que las trayectorias y la cámara A permanecen iguales; no afirmes regeneración selectiva automática sin evidencia.

## Práctica autónoma
Compara los dos vídeos. Cambia solo eye_end de la cámara B y conserva las demás entradas.

## Evaluación formativa
Demuestra con un diff que las trayectorias y la cámara A no cambiaron.

Registra predicción, cambio realizado, comando, resultado observado y conclusión. Si el motor no ejecuta la escena, marca NOT_RUN o FAIL según corresponda; no inventes una evidencia.

## Pistas y solución
Primero revisa los nombres de campos y la ayuda del motor. Después compara starter.json y solution.json. La solución está certificada en SAI-065 para el binario indicado; no certifica percepción humana.

[Volver al índice](../README.md)
