# Saiakera · Ensayo de cámara

Prototipo independiente en Rust. Un agente externo puede examinar un plano, pedir una propuesta restringida, verificarla y ver el fotograma crítico. El planificador realiza una búsqueda exhaustiva acotada. No hay un modelo de IA embebido ni llamadas a servicios. La construcción inicial con Cargo necesita las dependencias de crates.io o una caché local.

**Para empezar sin compilar**, abre [la toma propuesta](evidence/guide.mp4) o compara el fotograma 72 en [la toma original](evidence/before.jpg), [la alternativa que falla por un fotograma](evidence/near.jpg) y [la propuesta](evidence/after.jpg). La propuesta de producto y su evidencia completa se leen en el tablero del Home Repo privado del workspace (`saiakera-home`, documento `doc-001`), que separa las funciones implementadas de lo propuesto.

## Ejecutar

Se ha comprobado con Rust 1.99.0 en Linux x86_64. Desde la raíz descomprimida, en un terminal Bash con Cargo instalado y el directorio de compilación por defecto, ejecuta lo siguiente.

```bash
cargo test --release --locked
cargo build --release --locked
bin=./target/release/saiakera
"$bin" plan examples/puerto.json
"$bin" check examples/puerto.json examples/camera.json
"$bin" lab examples/puerto.json ensayo.html
```

Abre el informe local con JavaScript activado. El visor se genera en una ruta nueva e incorpora todas las imágenes. Ya no exige una cámara original que falle ni una propuesta válida: si la toma original cumple, abre una vista de conservación sin inventar una segunda cámara ni un parche; si la búsqueda se agota, muestra las alternativas fallidas y explica que la lista se agotó sin relajar ninguna regla. El ejemplo se ejecuta en CPU y no necesita navegador para calcular las mediciones.

## Contrato de CLI

| Comando tras el nombre del binario | Salida |
|---|---|
| `schema` | Esquemas JSON de estructura: escena, parche, diagnóstico y error del diagnóstico. La validación semántica se ejecuta en Rust |
| `inspect ESCENA` | Revisión y medidas completas de la toma original |
| `plan ESCENA` | Estado, resumen de candidatas y parche opcional |
| `check ESCENA PARCHE` | Revisión de procedencia, permisos y nueva medición de la alternativa |
| `diagnose ESCENA [PARCHE] [F]` | Diagnóstico compacto en una línea: primer fallo o fotograma pedido, con su referencia de imagen. Admite `--subject NOMBRE` |
| `still ESCENA F [PARCHE]` | JPEG por salida estándar. Admite alternativas autorizadas que fallan la regla para poder ver la causa |
| `rgb ESCENA [PARCHE]` | Flujo RGB24 a 576 × 324. Con parche exige que haya superado todas las comprobaciones |
| `lab ESCENA DESTINO.html` | Informe interactivo local, sin dependencias externas |
| `film ESCENA` | Montaje: planos, intervalos, orígenes en el mundo y consulta de los dos lados de cada corte |
| `frame ESCENA F` | Consulta de un fotograma del montaje: plano, fotograma local, tiempo de mundo y medida del sujeto |

Códigos de salida. **0** indica éxito. **2** conserva el informe JSON de una evaluación fallida o de una búsqueda sin solución en el conjunto permitido. **1** indica entrada inválida, revisión desfasada, destino prohibido u otro error de ejecución. El error va a stderr. El fallo de la toma original es intencionado.

El error de `diagnose` lleva dentro de `error` un código estable (`stale_revision`, `end_not_allowed`, `frame_out_of_range`, `invalid_scene`, `invalid_patch`, `invalid_argument`) y un mensaje legible, para que un cliente no tenga que interpretar el texto.

`diagnose` responde con una sola línea JSON y sin incrustar imágenes ni la lista completa de muestras: la revisión, el sujeto, el primer fotograma que incumple con su motivo, el umbral, los píxeles visibles sobre los aislados y una referencia recuperable (`still ESCENA F [PARCHE]`) para obtener la imagen. El código de salida es el de la toma, **2** si la toma incumple y **0** si cumple. Con `F` se diagnostica un fotograma suelto y el orden entre el parche y el fotograma no importa. El sujeto es el identificador de plano de la escena, o el nombre recibido con `--subject`.

El parche permite una sola operación, `set_camera_end`. La revisión vincula el documento deserializado y el código de geometría y planificación. Si modificas la escena o esos módulos, extrae el nuevo parche de `plan`. Es una ayuda de concurrencia, no una firma ni un mecanismo de aislamiento. Si se usa como herramienta de un agente, el anfitrión debe mantener la especificación original y los permisos fuera del control del agente.

## Montaje de dos vistas

Un cambio de cámara no reinicia el mundo. Una película declara sus planos en orden y cada plano lleva su intervalo de salida `[inicio, fin)`, su origen en el reloj del mundo y su cámara. La cámara puede cambiar al cortar; el sujeto sigue el reloj del mundo, así que el último fotograma de A y el primero de B se consultan con el mismo reloj.

La entrada de una película es un documento propio, distinto del de v1:

```json
{
  "version": 1,
  "film": "puerto-corte",
  "fps": 24,
  "shots": [
    { "id": "A", "start": 0, "end": 60, "world_origin": 0, "camera_end_cm": 200 },
    { "id": "B", "start": 60, "end": 120, "world_origin": 60, "camera_end_cm": 400 }
  ]
}
```

`examples/two-views.json` es ese ejemplo, editable a mano. Desde la raíz del repositorio:

```bash
bin=./target/release/saiakera
"$bin" film examples/two-views.json      # estructura y los dos lados del corte
"$bin" frame examples/two-views.json 59   # A59, mundo 59
"$bin" frame examples/two-views.json 60   # B0, mundo 60
```

`film` informa del montaje y consulta las dos caras de cada corte: el último fotograma del plano anterior y el primero del siguiente, con su plano, su fotograma local, su tiempo de mundo, la posición de la cámara y de la sonda y la medida del sujeto. `frame` consulta un solo fotograma del montaje con los mismos datos. Consultar los mismos fotogramas en distinto orden devuelve las mismas posiciones: el mundo avanza con el montaje, no con la consulta.

Los planos del montaje se siguen sin huecos ni solapes y cada uno tiene su identificador. El origen en el mundo es libre: puede desplazar una acción sin mover el corte. El error va a stderr con un código estable: `invalid_scene`, `invalid_argument`, `frame_out_of_range`, `gap_in_timeline`, `overlapping_shots` y `duplicate_shot_id`. El código de salida es 1.

La película no altera la lectura de v1 ni la revisión vigente, porque no toca la geometría ni el planificador. `schema` publica las dos entradas por separado.

## Reproducir la investigación

```bash
bin=./target/release/saiakera
"$bin" inspect examples/puerto.json > medidas.json || test "$?" -eq 2
"$bin" check examples/puerto.json examples/near.json > casi.json || test "$?" -eq 2
"$bin" diagnose examples/puerto.json examples/near.json || test "$?" -eq 2
"$bin" diagnose examples/puerto.json examples/near.json 72
"$bin" still examples/puerto.json 72 examples/near.json > casi.jpg
"$bin" still examples/puerto.json 72 examples/camera.json > elegida.jpg
"$bin" plan examples/fine.json
"$bin" plan examples/late.json
```

- `puerto.json` contiene la prueba base. Verifica los 120 fotogramas de las doce variantes, incluida la original. Elige el menor desplazamiento absoluto respecto al final original y desempata por el menor valor en centímetros.
- `fine.json` permite extremos entre 500 y 520 cm en pasos de 1 cm, más el original. Mantiene el plazo. La cámara válida más próxima de este conjunto termina a 506 cm.
- `late.json` es otra decisión editorial. Permite mostrar la sonda desde F73 en vez de F72. Sirve un recorrido de 500 cm. Las tres revisiones son incompatibles por diseño.
- `valida.json`, `agotada.json` y `temprana.json` son escenas de ensayo del visor: una toma que ya cumple todas las reglas, una búsqueda agotada por el mínimo de pantalla al 100 % y una toma que falla antes de su plazo de revelación.
- `margen.json` enfrenta tres finales de cámara (500, 506 y 550 cm) con el plazo en F72. Sin preferencia el planificador elige 506 cm, el cambio mínimo; con `"preference": "one_frame_margin"` en la escena elige 550 cm, que conserva la revelación si el plazo se adelanta un fotograma. La preferencia es un campo opcional del documento de escena y su ausencia conserva el desempate anterior. El plan informa del peor valor de cada candidata, del fotograma donde ocurre y de los fotogramas de margen disponibles, y señala desde qué fotograma sería viable una alternativa que hoy falla.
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

> Analiza el plano de examples/puerto.json sin modificar el original. Ejecuta plan, identifica el primer fallo y explica qué alternativa cumple con el menor cambio autorizado. Verifica su parche con check. Usa diagnose para pedir el primer fallo en una línea, con su motivo y la referencia de la imagen, en lugar de leer el informe entero. Pide con still el fotograma del fallo antes y después y evalúa si la composición se entiende. Distingue las medidas de tu opinión. Si no hay solución, enumera la restricción que lo impide y qué decisión necesita el director. No cambies los umbrales.

## Alcance

La geometría está definida en Rust para esta escena. El JSON modifica duración, frecuencia, límites y candidatos. El montaje de dos planos con un reloj de mundo común vive en la entrada `film`, descrita en «Montaje de dos vistas»; todavía no admite actores arbitrarios, más de dos planos, interpretación directa de texto, GPU, gestión de créditos, MCP o generación externa. El análisis compara rayos contra una esfera y un pilar opaco; en cada rayo manda el objeto más cercano bajo una convención de empate explícita, y el informe nombra el obstáculo y su profundidad. No evalúa oclusiones de geometría genérica, reflejos ni intención artística.

Se han probado treinta y dos casos con `cargo test --release --locked` y se ha ejecutado Clippy con advertencias tratadas como errores. El test de barrido completo se omite en modo debug. La reproducibilidad bit a bit entre arquitecturas distintas queda fuera del alcance.
