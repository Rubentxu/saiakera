# Saiakera — Manual de usuario

Guía preliminar basada en la superficie CLI/MCP inspeccionada. Comandos no ejecutados; prevalece la ayuda instalada. No necesitas el home privado ni Backlog.md.

## Instalación
Instala Git y Rust estable desde https://rustup.rs/. Para multimedia instala FFmpeg y FFprobe desde una fuente de confianza. Puerto no requiere GPU ni cuenta de IA.

```sh
git clone https://github.com/Rubentxu/saiakera.git
cd saiakera
git rev-parse HEAD
cargo install --path . --locked --features mcp
saiakera help
```

Conserva el checkout para los ejemplos. Añade el directorio bin de Cargo al PATH si hace falta. Desinstala con cargo uninstall saiakera; conserva tus proyectos. Compatibilidad de plataformas pendiente de prueba.

Alternativa sin Rust: cuando una release esté publicada, descarga su archivo precompilado, verifica `SHA256SUMS` e instálalo en un directorio de usuario (también en sistemas inmutables como Bazzite); el paso a paso está en `docs/QUICKSTART.md` del propio archivo. El estado por plataforma (probado / no probado / no soportado) y si hay algo publicado lo declara `docs/DISTRIBUTION.md`; no presupongas plataformas sin esa prueba.

## Primer ensayo
```sh
saiakera inspect examples/puerto.json
saiakera plan examples/puerto.json
saiakera check examples/puerto.json examples/near.json
saiakera diagnose examples/puerto.json examples/near.json
saiakera lab examples/puerto.json rehearsal.html
saiakera guide examples/puerto.json guide.mp4
```
El caso near falla intencionadamente en F72 (check devuelve 2). Abre rehearsal.html en el navegador. El vídeo sin parche representa la toma original. Usa un parche válido de la revisión actual como tercer argumento de guide para ensayar una variante. Usa destinos nuevos.

## Continuidad
```sh
saiakera film examples/two-views.json
saiakera frame examples/two-views.json 59
saiakera frame examples/two-views.json 60
saiakera film examples/paso.json
```
Distingue reloj local, mundo y montaje. repair FILM SHOT ENDS propone alternativas; check-film FILM PATCH SHOT ENDS verifica. Consulta help para formato exacto. accept y select requieren autorización; takes y open-take consultan variantes. Conserva tomas aprobadas y restricciones.

## Recetas avanzadas
Sustituye los nombres en mayúsculas por archivos reales compatibles con schema y ejemplos. No son comandos ejecutables sin entradas.

| Objetivo | Comando |
|---|---|
| Comparar revisiones | lab --compare BEFORE.json AFTER.json REPORT.html |
| Nota de dirección | note FILM NOTE --budget=N |
| Medir GLB | glb SUBJECT.json --view=detailed |
| Pose | glb SUBJECT.json --at=SECONDS --clip=N |
| Previsualizar | modules SCENE --preview PATH |
| Ensayo | modules SCENE --rehearsal DEST.mp4 |
| Audio | sound FILM DEST.wav |
| Apariencia | style preview REHEARSAL DECLARATION REPORT.html |
| Prueba ciega | blind build REHEARSAL.json DEST |
| Petición | request CATALOG.json REQUEST.json |
| Presupuesto | budget --simulated REQUEST.json |
| Comparar clip | received compare GUIDE.mp4 RECORD_DIR |
| Montaje | assembly build DECLARATION.json MANIFEST.json |
| Exportar | assembly export MANIFEST.json DEST.mp4 |
| Entorno | environment compose DECLARATION.json DEST.mp4 |

GLB local autocontenido: geometría y poses LINEAR/STEP, no certificación de silueta rasterizada. No presupongas Bevy/GPU ni proveedor HappyWan real. La prueba ciega requiere respuesta humana real para acreditar percepción; etiqueta simulaciones synthetic. Mantén el resto del vídeo en custodia hasta registrar respuesta. Autorización y processing tienen efectos: usa simulación local y no comprometas presupuesto sin permiso.

## Agentes
Cuando la skill esté publicada: npx skills add Rubentxu/agent-skills --skill saiakera-authoring. No instala el motor. MCP stdio opcional: saiakera mcp --root DIR --scene REL --film REL (al menos un documento, rutas relativas al root). Configura el cliente y descubre tools/list; no presupongas paridad CLI/MCP. No expongas stdio a red.

## Diagnóstico y resultados
help es autoridad de sintaxis; schema de documentos. Exit 0 no implica restricciones satisfechas. Examina JSON y veredicto; exit 2 puede ser incumplimiento esperado. Replanifica parches obsoletos. Comprueba FFmpeg y espacio para vídeo. Conserva entrada editable, revisión, propuesta, evidencia y límites. No confundas medición geométrica con comprensión narrativa ni NOT_RUN con PASS.
