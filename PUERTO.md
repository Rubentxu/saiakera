# Saiakera · Ensayo de cámara

Prototipo independiente en Rust. Un agente externo puede examinar un plano, pedir una propuesta restringida, verificarla y ver el fotograma crítico. El planificador realiza una búsqueda exhaustiva acotada. No hay un modelo de IA embebido ni llamadas a servicios. La construcción inicial con Cargo necesita las dependencias de crates.io o una caché local.

**Para empezar sin compilar**, abre [la toma propuesta](evidence/guide.mp4) o compara el fotograma 72 en [la toma original](evidence/before.jpg), [la alternativa que falla por un fotograma](evidence/near.jpg) y [la propuesta](evidence/after.jpg). El [documento de arquitectura](backlog/docs/doc-001%20-%20De-una-nota-de-direcci%C3%B3n-a-una-toma-verificable.md) separa las funciones implementadas de la propuesta de producto.

## Ejecutar

Se ha comprobado con Rust 1.96.0 en Linux x86_64. Desde la raíz descomprimida, en un terminal Bash con Cargo instalado y el directorio de compilación por defecto, ejecuta lo siguiente.

```bash
cargo test --release --locked
cargo build --release --locked
bin=./target/release/saiakera
"$bin" plan examples/puerto.json
"$bin" check examples/puerto.json examples/camera.json
"$bin" lab examples/puerto.json ensayo.html
```

Abre el informe local con JavaScript activado. El visor se genera en una ruta nueva e incorpora todas las imágenes. El modo de comparación requiere una cámara original que falle y una propuesta válida. El ejemplo se ejecuta en CPU y no necesita navegador para calcular las mediciones.

## Contrato de CLI

| Comando tras el nombre del binario | Salida |
|---|---|
| `schema` | Dos esquemas JSON de estructura. La validación semántica se ejecuta en Rust |
| `inspect ESCENA` | Revisión y medidas completas de la toma original |
| `plan ESCENA` | Estado, resumen de candidatas y parche opcional |
| `check ESCENA PARCHE` | Revisión de procedencia, permisos y nueva medición de la alternativa |
| `still ESCENA F [PARCHE]` | JPEG por salida estándar. Admite alternativas autorizadas que fallan la regla para poder ver la causa |
| `rgb ESCENA [PARCHE]` | Flujo RGB24 a 576 × 324. Con parche exige que haya superado todas las comprobaciones |
| `lab ESCENA DESTINO.html` | Informe interactivo local, sin dependencias externas |

Códigos de salida. **0** indica éxito. **2** conserva el informe JSON de una evaluación fallida o de una búsqueda sin solución en el conjunto permitido. **1** indica entrada inválida, revisión desfasada, destino prohibido u otro error de ejecución. El error va a stderr. El fallo de la toma original es intencionado.

El parche permite una sola operación, `set_camera_end`. La revisión vincula el documento deserializado y el código de geometría y planificación. Si modificas la escena o esos módulos, extrae el nuevo parche de `plan`. Es una ayuda de concurrencia, no una firma ni un mecanismo de aislamiento. Si se usa como herramienta de un agente, el anfitrión debe mantener la especificación original y los permisos fuera del control del agente.

## Reproducir la investigación

```bash
bin=./target/release/saiakera
"$bin" inspect examples/puerto.json > medidas.json || test "$?" -eq 2
"$bin" check examples/puerto.json examples/near.json > casi.json || test "$?" -eq 2
"$bin" still examples/puerto.json 72 examples/near.json > casi.jpg
"$bin" still examples/puerto.json 72 examples/camera.json > elegida.jpg
"$bin" plan examples/fine.json
"$bin" plan examples/late.json
```

- `puerto.json` contiene la prueba base. Verifica los 120 fotogramas de las doce variantes, incluida la original. Elige el menor desplazamiento absoluto respecto al final original y desempata por el menor valor en centímetros.
- `fine.json` permite extremos entre 500 y 520 cm en pasos de 1 cm, más el original. Mantiene el plazo. La cámara válida más próxima de este conjunto termina a 506 cm.
- `late.json` es otra decisión editorial. Permite mostrar la sonda desde F73 en vez de F72. Sirve un recorrido de 500 cm. Las tres revisiones son incompatibles por diseño.
- `evidence/` incluye los informes generados, el esquema, mediciones, tres JPEG y un MP4 sin audio. El visor se genera con `lab`.

Para generar un parche nuevo con jq y exportar la guía de este ejemplo con FFmpeg, usa la frecuencia declarada en la escena.

```bash
set -eo pipefail
bin=./target/release/saiakera
scene=examples/puerto.json
"$bin" plan "$scene" | jq -e '.patch' > propuesta.json
"$bin" check "$scene" propuesta.json > comprobacion.json
"$bin" rgb "$scene" propuesta.json | ffmpeg -v error -f rawvideo \
    -video_size 576x324 -pixel_format rgb24 -framerate "$(jq -r '.fps' "$scene")" \
    -i - -c:v libx264 -preset fast -crf 17 -pix_fmt yuv420p -movflags +faststart -an guia.mp4
```

## Instrucción breve para un agente con acceso a la CLI

> Analiza el plano de examples/puerto.json sin modificar el original. Ejecuta plan, identifica el primer fallo y explica qué alternativa cumple con el menor cambio autorizado. Verifica su parche con check. Pide con still el fotograma del fallo antes y después y evalúa si la composición se entiende. Distingue las medidas de tu opinión. Si no hay solución, enumera la restricción que lo impide y qué decisión necesita el director. No cambies los umbrales.

## Alcance

La geometría está definida en Rust para esta escena. El JSON modifica duración, frecuencia, límites y candidatos. No admite todavía actores arbitrarios, edición multipista, interpretación directa de texto, GPU, gestión de créditos, MCP o generación externa. El análisis compara rayos contra una esfera y un pilar opaco con orden espacial conocido. No evalúa oclusiones de geometría genérica, reflejos ni intención artística.

Se han probado nueve casos con `cargo test --release --locked` y se ha ejecutado Clippy con advertencias tratadas como errores. El test de barrido completo se omite en modo debug. La reproducibilidad bit a bit entre arquitecturas distintas queda fuera del alcance.
