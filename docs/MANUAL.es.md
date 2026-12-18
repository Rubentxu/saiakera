# Saiakera — Manual de usuario

Guía para usar Saiakera **instalado**, sin Rust y sin clonar el
código fuente. Si algo aquí contradice a `saiakera help`, prevalece
la ayuda instalada: es la sintaxis exacta de tu binario.

> **Estado de publicación (honesto):** al escribir esta guía no
> existe ninguna GitHub Release publicada de Saiakera, y este
> repositorio no declara ninguna. La ruta real y probada hoy es la
> del **archivo candidato local**: un `.tar.gz` construido con las
> herramientas del proyecto y entregado tal cual. Los pasos de
> verificación e instalación de ese candidato son exactamente los
> mismos que seguirán cuando una release se publique; la única
> diferencia futura será el origen de la descarga. Nunca uses el
> ZIP/tarball automático del código fuente de GitHub como si fuera
> el producto: no contiene el binario.

## Qué necesitas y qué no

- **Sin Rust, sin Cargo, sin cuenta de IA, sin GPU.** El archivo
  trae el binario ya compilado (`bin/saiakera`, Linux x86_64).
- Solo necesitas un shell con `tar` y `sha256sum` (habituales en
  cualquier Linux).
- **FFmpeg/FFprobe son opcionales.** Solo los usan los comandos
  que producen vídeo (`guide`, y el paso `guide_video` de `demo`).
  Sin ellos, ese paso se declara `not_run` en el informe: no se
  fabrica ningún vídeo falso. `saiakera doctor --json` te dice si
  están en tu `PATH`.
- Plataformas: solo está probado localmente Linux x86_64
  (`x86_64-unknown-linux-gnu`). Linux arm64 y macOS están **sin
  probar**; Windows **no soportado** (el binario es ELF). No
  presupongas que otra plataforma funciona sin una prueba de humo
  propia. El detalle por plataforma vive en `docs/DISTRIBUTION.md`
  del repositorio fuente.

## 1. Obtener el archivo

Necesitas dos ficheros del mismo origen:

- `saiakera-<versión>-<target>.tar.gz` (p. ej.
  `saiakera-0.1.0-x86_64-unknown-linux-gnu.tar.gz`)
- `SHA256SUMS` externo, junto al archivo, con el hash del propio
  archivo dentro.

Ruta actual (candidato local): el archivo que te hayan entregado
construido desde el código fuente. Ruta futura (release): la
página de releases del proyecto, cuando se publique. **Si todavía
no hay release, no hay descarga pública que buscar**: usa el
candidato que te entreguen.

## 2. Verificar la descarga

```sh
# Junto al archivo descargado, antes de extraer:
sha256sum -c SHA256SUMS
# Debe responder: saiakera-<versión>-<target>.tar.gz: OK

tar -xzf saiakera-<versión>-<target>.tar.gz
cd saiakera-<versión>-<target>
sha256sum -c SHA256SUMS
# Debe responder OK para cada fichero empaquetado.
./bin/saiakera version --json
```

`version --json` imprime `name`, `version` y `build_revision`.
Debes comprobar que coinciden con `name`, `version` y
`build_revision` de `VERSION.json` en la raíz del archivo
extraído. Si algo no coincide, no instales: vuelve a obtener el
archivo.

Límite honesto: `SHA256SUMS` prueba integridad contra el
manifiesto entregado; **no es una firma** y no existe
infraestructura de firma todavía. `share/saiakera/sbom.json` es
un inventario generado de dependencias, no una atestación
firmada.

## 3. Instalar en un directorio de usuario

Instala siempre en un directorio que sea tuyo. En sistemas
inmutables como **Bazzite** el árbol del sistema operativo es de
sólo lectura por diseño: nunca instales en `/usr`. La ruta
siguiente funciona ahí igual que en cualquier otro Linux:

```sh
mkdir -p "$HOME/.local/saiakera"
tar -xzf saiakera-<versión>-<target>.tar.gz \
    -C "$HOME/.local/saiakera" --strip-components=1
export PATH="$HOME/.local/saiakera/bin:$PATH"
saiakera help
```

Para que el `PATH` sobreviva a nuevas terminales, añade esa línea
`export PATH=...` al fichero de arranque de tu shell (p. ej.
`~/.bashrc` o `~/.zshrc`).

**Regla de oro:** mantén tus proyectos **fuera** del directorio de
instalación (por ejemplo en `~/projects/`). Actualizar,
retroceder y desinstalar solo tocan el directorio de
instalación; así tus proyectos sobreviven a las tres operaciones.

Contenido instalado (lista exacta): `bin/saiakera`,
`LICENSE-MIT`, `LICENSE-APACHE`, `SHA256SUMS`, `VERSION.json`,
este manual y `docs/QUICKSTART.md`, y en `share/saiakera/` los
ejemplos (`puerto.json`, `near.json`, `two-views.json`), el
esquema (`schema.json`, salida del propio binario) y el
inventario de dependencias (`sbom.json`).

## 4. Comprobar la instalación

```sh
saiakera version --json
saiakera doctor --json
saiakera capabilities --json
```

Qué esperar (valores reales del candidato probado):

- `doctor --json` emite `saiakera.doctor.v1` y el informe es
  **código de salida 0 aunque haya avisos**: los hallazgos son
  datos, no un fallo del informe. Comprueba:
  - `binary_version`: `pass` y **obligatorio** (`required: true`).
  - `ffmpeg` / `ffprobe`: `pass` si están en el `PATH`; si faltan
    serán `warn` con `required: false` (no rompen el resto de
    comandos, solo el vídeo).
  - `mcp_configuration`: en el binario entregado, `pass` con
    «8 tools» (ver §7).
  - `disk_space`: `pass` con los bytes libres en el directorio
    actual.
- `capabilities --json` emite `saiakera.capabilities.v1`: la
  lista derivada del registro real de comandos (39 comandos en
  el candidato probado) y, solo en compilaciones con
  `--features mcp`, la lista de herramientas MCP. No existe un
  catálogo aparte que mantener: lo que lista es lo que el binario
  puede despachar de verdad.
- Errores de uso o de entrada: código 1 con un JSON
  `{"error": {"code", "message", "path"}}` en stderr.

## 5. Primer proyecto: recorrido ejecutado tal cual

Esto se ejecutó desde un directorio limpio, sin Rust en el `PATH`,
solo con los bytes extraídos del candidato. Los códigos de salida
y valores siguientes son los reales de esa ejecución; ejecútalo
igual y compáralos.

```sh
saiakera init --template puerto ~/projects/puerto
# exit 0 — crea puerto.json, near.json, README.md y el marcador
# .saiakera-complete (schema saiakera.init.v1). El destino debe
# ser nuevo: si ya existe, se rechaza sin tocarlo.

cd ~/projects/puerto
saiakera inspect puerto.json
# exit 2 — por diseño: la toma base incumple. evaluation.passed=false,
# 48 frames fallidos, primer fallo [72, "occluded"], y solo un
# 14.36 % visible en el frame 72 (mínimo exigido: 90 %).

saiakera plan puerto.json
# exit 0 — status "proposed": propone un parche de cámara; el
# candidato seleccionado llega a end_cm 550 (5.50 m).

saiakera check puerto.json near.json
# exit 2 — el parche de ejemplo (500 cm) es «casi válido» pero
# sigue fallando solo el frame 72: passed=false, 1 frame fallido,
# first_failure [72, "occluded"], 88.79 % visible (< 90 %).

saiakera diagnose puerto.json near.json
# exit 2 — una sola línea JSON (saiakera.diagnose.v1) con el primer
# fallo: frame 72, reason "occluded", visible_pct 88.79 frente a
# threshold_pct 90, y una referencia para renderizar ese frame:
# saiakera still puerto.json 72 near.json

saiakera lab puerto.json rehearsal.html
# exit 0 — genera el informe HTML (13 438 902 bytes en la ejecución
# de referencia). Ábrelo en tu navegador; no necesita cuenta ni red.
# Si rehearsal.html ya existe, elige otro nombre: no se sobrescribe.

saiakera demo ~/projects/saiakera-demo
# exit 0 — escribe los ejemplos embebidos y los informes medidos
# (puerto-inspect.json, puerto-plan.json, two-views-film.json,
# demo-report.json). Con ffmpeg en el PATH, el paso guide_video
# queda "encoded" y deja guide.mp4; sin ffmpeg queda "not_run"
# con razón ffmpeg_not_found_on_path, sin fingir vídeo.
```

Lectura de códigos: **exit 0** = informe emitido sin hallazgos que
lo invaliden (ojo: `plan`/`demo`/`doctor` emiten exit 0 aunque
declaren hallazgos como datos). **exit 2** = incumplimiento
medido: es el resultado esperado en `inspect` sobre la toma base
y en `check`/`diagnose` con el parche de 500 cm; no es un crash.
**exit 1** = uso incorrecto, entrada inválida o destino ocupado,
con el JSON de error estructurado en stderr. Nunca interpretes
exit 0 como «las restricciones se cumplen»: lee el veredicto del
JSON (`passed`, `first_failure`).

### Ejemplos que viajan en el paquete

Sin proyecto creado, sobre los ejemplos instalados:

```sh
saiakera film "$HOME/.local/saiakera/share/saiakera/examples/two-views.json"
# exit 0 — saiakera.film.v1: 120 frames, 2 tomas, 1 corte.
saiakera frame "$HOME/.local/saiakera/share/saiakera/examples/two-views.json" 59
saiakera frame "$HOME/.local/saiakera/share/saiakera/examples/two-views.json" 60
# exit 0 en ambos: a un lado y otro del corte F59/F60.
```

`init` y `demo` descartan el directorio entero si se abortan a
mitad: o el proyecto queda completo con su marcador
`.saiakera-complete`, o no queda nada certificado.

## 6. Actualizar, retroceder, desinstalar

Las tres operaciones tocan **solo** el directorio de instalación.
Tus proyectos, fuera de él, no se pierden en ninguna.

**Actualizar** — extrae el archivo nuevo sobre el mismo destino
y comprueba la versión:

```sh
tar -xzf saiakera-<versión-nueva>-<target>.tar.gz \
    -C "$HOME/.local/saiakera" --strip-components=1
saiakera version --json
```

**Retroceder (rollback)** — vuelve a extraer el archivo anterior
exactamente igual y pruébalo contra su manifiesto:

```sh
cd "$HOME/.local/saiakera" && sha256sum -c SHA256SUMS
saiakera version --json   # build_revision debe ser la anterior
```

La retrocesión restauró los bytes exactos en la verificación con
dos archivos distintos (A → B → A, hash del binario idéntico al
volver a A); con un único archivo es la misma operación de
extracción, sin un «antes» distinto que comparar.

**Desinstalar** — borra la instalación y tu línea de `PATH`:

```sh
rm -rf "$HOME/.local/saiakera"
# y elimina la línea export PATH=... de tu fichero de arranque
```

**Ruta de desarrollo (opcional, requiere Rust):** si tienes el
código fuente y Rust estable, `cargo install --path . --locked
--features mcp` compila el mismo binario; `cargo uninstall
saiakera` lo retira. Esta ruta no es necesaria para consumir el
producto y el manual no la prescribe.

## 7. Continuidad entre tomas (referencia)

Sobre un documento de film válido (los ejemplos del paquete y
`demo` traen uno en `two-views.json`). Estos comandos existen en
el registro que publica `capabilities --json`; `saiakera help` da
la firma exacta de cada uno:

```sh
saiakera film FILM.json
saiakera frame FILM.json 59
saiakera frame FILM.json 60
saiakera repair FILM.json SHOT ENDS
saiakera check-film FILM.json PATCH.json SHOT ENDS
saiakera takes FILM.json
```

Distingue reloj local, mundo y montaje: cada toma tiene su
reloj, comparten mundo, y el montaje declara el orden. `repair`
propone alternativas sin escribir el film; `check-film` verifica
un parche por la ruta independiente. `accept` y `select`
modifican la tienda local de tomas y exigen autorización
explícita; `takes` y `open-take` consultan sin gastar. Conserva
siempre la toma aprobada y sus restricciones: un parche pensado
para una revisión anterior hay que replanificarlo, no reutilizarlo
a ciegas.

## 8. Recetas avanzadas (referencia, no ejecutadas en esta guía)

La superficie completa es la que lista `capabilities --json`
(39 comandos en el candidato probado). Los nombres en MAYÚSCULAS
son entradas tuyas compatibles con el esquema y los ejemplos; sin
esas entradas no son comandos ejecutables. Esta sección es un
mapa, no evidencia: lo ejecutado y medido en esta guía es solo
§4–§6.

| Objetivo | Comando |
|---|---|
| Comparar revisiones | `lab --compare BEFORE.json AFTER.json REPORT.html` |
| Nota de dirección | `note FILM NOTE --budget=N` |
| Medir GLB | `glb SUBJECT.json --view=detailed` |
| Pose en un instante | `glb SUBJECT.json --at=SECONDS --clip=N` |
| Previsualizar módulos | `modules SCENE --preview PATH` |
| Ensayo con vídeo | `modules SCENE --rehearsal DEST.mp4` |
| Audio lateral | `sound FILM DEST.wav` |
| Apariencia | `style preview REHEARSAL DECLARATION REPORT.html` |
| Prueba ciega | `blind build REHEARSAL.json DEST` |
| Petición a catálogo | `request CATALOG.json REQUEST.json` |
| Presupuesto simulado | `budget --simulated REQUEST.json` |
| Comparar clip recibido | `received compare GUIDE.mp4 RECORD_DIR` |
| Montar | `assembly build DECLARATION.json MANIFEST.json` |
| Exportar montaje | `assembly export MANIFEST.json DEST.mp4` |
| Componer entorno | `environment compose DECLARATION.json DEST.mp4` |

Límites que no debes cruzar en silencio: el GLB local
autocontenido cubre geometría y poses LINEAR/STEP, sin
certificación de silueta rasterizada. No presupongas GPU/Bevy ni
ningún proveedor externo real: autorización y processing operan
en simulación local salvo autorización explícita. La prueba
ciega necesita una respuesta humana real, de una persona sin
contexto, para acreditar percepción; lo sintético se etiqueta
`synthetic` y el resto del vídeo queda en custodia hasta
registrar la respuesta. No comprometas presupuesto sin permiso
explícito.

## 9. Agentes y MCP

Lo que sigue sale de `capabilities --json` y `doctor --json`
reales del binario entregado, no de una promesa:

- El candidato empaquetado se compila con `--features mcp`
  (así lo declara `VERSION.json`: `"features": ["mcp"]`, y
  `doctor` responde `mcp_feature_enabled: true`). Un binario
  compilado sin esa feature **no** tiene comando `mcp`, y
  `capabilities` lo declarará `available: false`. MCP es,
  siempre, solo-en-compilaciones-con-feature.
- Con la feature activa, `capabilities --json` publica
  `mcp.available: true` y estas 8 herramientas: `saiakera_discover`,
  `saiakera_diagnose`, `saiakera_film_report`, `saiakera_repair`,
  `saiakera_check_film`, `saiakera_list_takes`,
  `saiakera_open_take`, `saiakera_read_frame`. Son espejos de
  comandos CLI (`discover` no guarda; `diagnose`, `film`,
  `repair`, `check-film`, `takes`, `open-take` y el frame de
  `still`/`frame`); no presupongas paridad total más allá de esa
  lista publicada, ni aceptes rutas: los documentos se fijan al
  arrancar y los frames se leen por identificador/revisión.
- Arranque local por stdio (JSON-RPC 2.0, sin red):

```sh
saiakera mcp --root DIR --scene REL --film REL
# Al menos un documento; las rutas son relativas a --root.
# Habla: initialize -> notifications/initialized -> tools/list
# -> tools/call. Protocolo negociado en la prueba: 2024-11-05.
```

- No expongas nunca este stdio a una red: es un canal local entre
  tu cliente y el proceso. Configura tu cliente MCP con el
  comando anterior y descubre las herramientas con `tools/list`
  antes de llamarlas.
- Skill de agente: la skill `saiakera-authoring` se distribuye
  por separado del binario y **no instala el motor**. Si todavía
  no está publicada en el registro que uses, trátala como futura:
  el flujo soportado hoy es este manual + `capabilities`.

## 10. Diagnóstico y resultados

- `saiakera help` es la autoridad de sintaxis; `schema.json`
  (también `saiakera schema`) la de los documentos.
- Exit 0 no implica restricciones satisfechas (§5): examina el
  JSON y su veredicto. Exit 2 puede ser el incumplimiento
  esperado y medido. NOT_RUN nunca es un PASS: es «no ejecutado»
  declarado (p. ej. el vídeo de `demo` sin ffmpeg).
- Un parche obsoleto (otra revisión, otro medidor) se
  replanifica: `plan`/`repair` siempre contra la revisión actual.
- Para vídeo, comprueba ffmpeg/ffprobe con `doctor --json` y
  deja espacio en disco; los destinos se crean nuevos, nunca se
  sobrescriben.
- Conserva entrada editable, revisión, propuesta, evidencia y
  límites juntos. No confundas una medición geométrica con
  comprensión narrativa, ni un informe de demo de sintéticos con
  una sesión ciega real.
