# 08 — Dirige mediante lenguaje natural (35 minutos)

## Objetivo
Aprender a continuar una producción sin repetir su contexto. Reutiliza la estación de la lección 04, la continuidad de la 06 y las propuestas de la 07. No necesitas conocer Rust para dirigir, aunque los adaptadores experimentales requieren un checkout y Rust para ejecutarse.

## Preparación
Instala la skill saiakera-authoring según el manual y verifica que el agente la descubre. Comprueba las capacidades reales de Saiakera. Si no tienes el adaptador experimental, usa los JSON originales y declara qué comprobaciones no puedes ejecutar.

## Laboratorio
Abre el proyecto del curso y pide al agente:

> Continúa la escena de la estación. Haz la cámara B más dramática, conserva el personaje y la columna y no modifiques las otras escenas.

Antes de editar, el agente debe localizar project.json y la composición de la lección 04, identificar referencias y explicar su supuesto creativo. Pídele una variante local, no una edición global. Comprueba el diff y ejecuta la composición y el ensayo si están disponibles.

Después utiliza el timeline de la lección 06 y pide:

> El protagonista vuelve a utilizar su tarjeta.

El agente debe detectar que la solución declara que la dejó en la estación, y preguntar si la recuperó o si quieres cambiar la acción. No debe inventar una transición.

Finalmente prepara una propuesta de la lección 07, cambia una copia de la base y comprueba el rechazo por revisión obsoleta. Reanuda la sesión y exige que el agente lea la revisión actual.

## Evaluación
Entrega referencias consultadas, decisiones inferidas, preguntas necesarias, diff, comandos, resultados y límites. No se acepta una afirmación de continuidad visual sin evidencia. No se modifica ninguna toma aprobada. Certificado en SAI-065 para los comandos subyacentes (contexto de la estación, continuidad de la solución 06 y rechazo `stale_proposal` tras cambiar la base). El piloto autónomo con una sesión de agente nueva sigue NOT_RUN y no se presenta como ejecutado.
