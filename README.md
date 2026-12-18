# Saiakera

**Dirección de planos con agentes y Rust** · Proyecto independiente · 17 de diciembre de 2026

> Oculta la sonda al principio. A partir del segundo tres quiero ver al menos el 90 %. Deja el plano anterior tal como está.

La primera parte se puede ensayar hoy con la CLI de Puerto. La última frase fija el salto de producto. Para respetarla hay que compartir mundo entre cámaras, evaluar la continuidad del corte y mantener el plano aprobado fuera del alcance del agente.

| Cámara inicial · 2 m | Casi válida · 5 m | Propuesta · 5,50 m |
|---|---|---|
| ![El pilar tapa la sonda](evidence/before.jpg) | ![Una parte de la sonda aún queda tapada](evidence/near.jpg) | ![La sonda supera el umbral](evidence/after.jpg) |
| 14,36 % visible en F72 | 88,79 %. Solo falla F72 | 96,70 %. Cumple todo el plano |

[Reproducir la guía de cinco segundos](evidence/guide.mp4) · [Ejecutar el prototipo](PUERTO.md) · La propuesta de producto, las decisiones y el tablero `SAI-*` viven en el Home Repo privado del workspace (`saiakera-home`).

## Abrir el proyecto

Este repositorio es el producto público `saiakera`. El workspace lo forman dos repositorios hermanos: `saiakera` (este repo: código Rust, ejemplos, evidencias y guion) y `saiakera-home` (home repo privado con el steering y el **backlog único** `SAI-*`). El tablero no vive en este repositorio; las tareas se operan con la CLI desde `saiakera-home/`.

La CLI verificada es **Backlog.md 1.57.4**. Con el ejecutable `backlog` en PATH, estos comandos leen el tablero desde `saiakera-home/`.

```bash
backlog --version
backlog doctor
backlog milestone list --plain
backlog task list --ready --sort priority --plain
backlog task view SAI-001 --plain
```

Si aún no se dispone del ejecutable, la alternativa puntual con Node y npm es `npx --yes backlog.md@1.57.4 task list --ready --plain`. El primer uso descarga la herramienta. Para abrir el tablero web local se puede usar `backlog browser` y la dirección que imprima. El programa de ensayo funciona sin Backlog.md.

## Qué probar primero

Con Rust y Cargo, desde la raíz y con el directorio de compilación predeterminado, ejecutar lo siguiente.

```bash
cargo test --release --locked
cargo run --release --locked -- plan examples/puerto.json
cargo run --release --locked -- lab examples/puerto.json ensayo.html
```

Los niveles de verificación del repo (desarrollo, tarea, integración CPU con regresión Puerto/F72 y multimedia) se ejecutan con `./scripts/gates.sh g0|g1|g2|g3|all`; cada uno registra duración y si compiló en frío o en caliente. Detalle y mediciones reales en [docs/gates.md](docs/gates.md).

Abre el informe local generado en un navegador con JavaScript. No necesita cuenta de IA. La última orden protege archivos existentes. Usa otro nombre si ya hay un informe. Para revisar el caso de 500 cm usa `check examples/puerto.json examples/near.json`. La salida 2 es el fallo esperado. Para pedir solo el primer fallo, con su motivo y la referencia de la imagen, usa `cargo run --release --locked -- diagnose examples/puerto.json examples/near.json`: la respuesta es una línea JSON y no trae las 120 muestras del informe.

## Leer la propuesta en el tablero

El tablero único y sus documentos nativos viven en el Home Repo privado del workspace (`saiakera-home/backlog/`). Desde `saiakera-home/`:

| Pregunta | Documento nativo |
|---|---|
| ¿Qué conviene construir y qué delegar en bibliotecas? | `doc-001` — De una nota de dirección a una toma verificable |
| ¿Qué película sirve de prueba? | `doc-002` — El paso. Guion técnico y prueba de continuidad |
| ¿Cómo separar encargos y cuándo comprobar la integración? | `doc-003` — Delegar un cambio sin perder la autoridad del tablero |
| ¿Qué está verificado y con qué límites? | `doc-004` — Evidencia de Puerto y límites de la propuesta |

Los documentos se consultan con `backlog doc view doc-001 --plain`. Las decisiones propuestas están en `backlog decision list --plain`. Las líneas de investigación condicionadas se consultan con `backlog draft list --plain`. El estado vigente siempre se lee del tablero.

**Entraría por SAI-001.** La entrega mínima es poder inspeccionar los dos lados de un corte sin reiniciar la acción. SAI-002 permite corregir el visor de forma independiente si los archivos reservados no se solapan. Las primeras tareas se pueden trabajar sin servicio externo ni GPU.

## Prompt para empezar con un agente local

> Trabaja en el workspace Saiakera. La autoridad de planificación es el backlog único de `saiakera-home/` (tareas `SAI-*`, etiquetadas `repo:saiakera`); el producto está en `saiakera/`. Usa backlog-agile-workflow y delegated-task-loop si están disponibles. Consulta las instrucciones del proyecto, el tablero vigente y SAI-001. Si sigue disponible y se puede reservar, implementa solo ese incremento y comprueba la continuidad de F59 y F60 sin romper Puerto v1. Registra el resultado por la CLI de Backlog.md. Conserva el trabajo ajeno, no publiques y no uses servicios de pago. Si falta evidencia, indica con precisión qué queda pendiente.

## Qué contiene esta edición

El ejecutable actual ensaya un solo plano de geometría fija en CPU. El caso nuevo [El paso](fixtures/paso/guion.json) es una referencia de diseño para probar tiempos, montaje y relato. Todavía no es una entrada ejecutable ni una película generada. El soporte de varios planos, GPU, GLB, MCP y generación externa está propuesto en el tablero. Las tareas nuevas parten abiertas. No se presupone que una decisión propuesta haya sido aprobada.

El repositorio no contiene credenciales, herramientas compiladas ni instrucciones para arrancar servicios automáticamente. Las operaciones remotas y los commits automáticos del tablero están desactivados en la configuración del home.
