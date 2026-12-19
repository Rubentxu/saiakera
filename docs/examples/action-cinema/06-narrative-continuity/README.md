# 06 — Continuidad narrativa (25 minutos)

## Objetivo
Distinguir identidad, estado y transición. Un personaje puede cambiar de ropa o perder un objeto, pero la historia debe explicar el cambio. Este laboratorio compara declaraciones, no imágenes.

## Práctica guiada
Desde la raíz, ejecuta:

```sh
saiakera cinematic --continuity docs/examples/action-cinema/06-narrative-continuity/starter.json
saiakera cinematic --continuity docs/examples/action-cinema/06-narrative-continuity/solution.json
```

Predice primero: el protagonista entra con abrigo oscuro y tarjeta; sale con abrigo gris y sin tarjeta. El primer documento debe producir dos conflictos y código 2. La solución conserva el abrigo y declara dónde dejó la tarjeta. Un motivo declarado no demuestra que la acción aparezca en pantalla.

## Experimenta
Copia starter.json. Elimina wardrobe en la segunda escena: el estado pasa a desconocido, no a consistente. Cambia character: la identidad debe generar conflicto. Añade una transición de inventario con motivo no vacío. No alteres la identidad para ocultar el error.

## Tutor
Pide a saiakera-authoring que explique el diagnóstico, ofrezca alternativas y pregunte si el cambio narrativo es intencionado. No debe modificar el original ni aprobar una toma.

## Evaluación
Entrega el JSON modificado, el informe y la explicación de cada estado. Certificado en SAI-065: el starter sale con código 2 y dos conflictos (`unexplained_change`, `lost_object`); la solución sale 0 con `declared_transition`. Ver `../production/certification-sai065.md`. No hay verificación visual ni temporal automática.
