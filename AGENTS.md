# Trabajar en Saiakera

Este repositorio es el producto Rust público `saiakera`. **No tiene backlog propio**: la autoridad de planificación es el tablero único del Home Repo privado hermano, `../saiakera-home/backlog/` (tareas `SAI-*`, etiquetadas `repo:saiakera`).

Antes de trabajar aquí:

1. Lee `../saiakera-home/AGENTS.md` (autoridad, arranque de sesión y reglas de colaboración) y reconcilia con `../saiakera-home/repos.md`.
2. Lee las instrucciones vigentes de Backlog.md desde `../saiakera-home/` (`backlog instructions overview`) y consulta `backlog task view <ID> --json` antes de modificar el producto. Las tareas se mantienen mediante la CLI o MCP oficial desde el home; no crees un tablero paralelo ni edites Markdown de backlog en este repositorio.
3. La coordinación y la delegación se guían por `backlog-agile-workflow` y `delegated-task-loop`: un encargo por tarea con contexto mínimo, alcance, revisión, presupuesto, reserva real y evidencia verificable (guía `doc-003` del tablero del home). Un proceso pendiente conserva su titularidad hasta reconciliarlo.
4. No hagas `push` ni operaciones remotas sin instrucción expresa del usuario en la sesión. Con agentes paralelos sobre este producto, cada uno usa un `git worktree` independiente.

El código actual está en `src/`. `examples/` y `evidence/` contienen entradas y resultados de referencia del plano Puerto. El guion en `fixtures/paso/` es material de prueba editorial. Las decisiones propuestas (`decision-001`..`decision-005` en el home) no describen capacidades ya instaladas.

La prueba de Puerto se completa con `cargo test --release --locked`. Ajusta la verificación al cambio y demuestra los criterios desde la interfaz de uso correspondiente. No sustituyas automáticamente evidencias previas si una regresión altera un recuento. Si cambian las fuentes que participan en la revisión, comprueba los ejemplos de parche frente al binario nuevo.

Este repositorio no concede autorización para publicar, enviar medios a terceros ni gastar créditos. Cuando una tarea trate esas operaciones, usa simulaciones locales salvo autorización expresa aplicable al destino real. Registra siempre qué se ejecutó y qué no se pudo comprobar.
