# Conversación de ejemplo registrada: una nota sobre B (SAI-020)

Registro de las ejecuciones reales del 2026-12-18 en la rama
`feat/sai-020`, tal como las reproduce
[`repetir-sai020.sh`](repetir-sai020.sh) sin red. Los textos entre
comillas de salida son literales del binario. Los turnos de propuestas
son las respuestas registradas de los fixtures
`examples/respuestas-*.json`, fabricados al implementar la tarea:
reproducirlos demuestra los caminos del bucle, no la comprensión de
ningún modelo. Una sesión con un agente real es **NOT_RUN** y se
informaría aparte con su procedencia (receta §5 y §10).

Prompt mínimo ejecutado: el de la receta §3 («Trabaja solo con la CLI
de Saiakera…»). Entradas controladas: `examples/film-repara.json`,
`examples/film-repara-libre.json`, `examples/nota-descubre-b.json`,
`examples/nota-f72-fuera.json` y los tres ficheros de respuestas.

## Hilo permitido: «descubre la sonda antes sin tocar A»

**Director** → nota en prosa: «descubre la sonda antes sin tocar A».

**Transformación a datos** (`examples/nota-descubre-b.json`): plano
destino B, bloqueado A, intención `reveal_by_frame` en mundo 72,
finales autorizados `[400, 500, 550, 900]`, presupuesto 3. El plazo
72 coincide con el `show_from` bloqueado: la nota no pide moverlo,
pide cumplirlo con la cámara de B. Permiso: solo `camera_end_cm` de B.

**Descubrimiento** — `schema` declara `director_note`,
`recorded_proposals` y `note_report`; `repair` sobre la variante con
dirección liberada (`film-repara-libre.json`) parte de la revisión real
`c2ba0a3609b5591628b0c9ff5215d1a821671d8b825a7049bebc1233673f0802`.

**Consulta pertinente** — tres instantes, ninguno más:
`frame examples/film-repara-libre.json 102` → B, local 42, mundo 72,
`partial`, 86,92 % visible (bajo el 90 % exigido); lados del corte:
F59 en A y F60 en B. El agente no recibe la película completa ni las
120 muestras: recibe el primer fallo y el corte.

**Propuestas registradas** (`examples/respuestas-b-libre.json`):

1. 400 cm — «probar primero el final ya declarado».
2. 500 cm — «subir el recorrido hasta descubrir la sonda en F72».

**Veredicto del motor** — intento 1: `visibility_passed: false`,
`reveal_min_pct: 86.9151890621662`, `discard_code: visibility_failed`
(«F102 en B (local 42, mundo 72): occluded»). Intento 2: visibilidad
cumplida, elegible, `improved: true` y `check_passed: true` en la
comprobación independiente (`measures_match`, `selectable`).

**Resultado** (salida 0):

> la propuesta registrada de 500 cm se reproduce en check-film
> (medidas, visibilidad y corte certificado)

Y sin propuestas registradas, la misma nota devuelve directamente las
dos opciones verificadas: `minimal_change` 500 cm y
`max_visibility_margin` 900 cm, ambas `passed: true` sobre la revisión
`c2ba0a36…`, con `consulted_instants: [59, 60, 102]`. La película no se
escribe: elegir una opción y guardarla como toma es el paso autorizado
del anfitrión (`accept`, SAI-008), fuera de esta conversación.

## Hilo con dirección exigida: la misma nota, sin opciones

Sobre `film-repara.json` (la continuidad exige conservar la dirección),
la búsqueda no certifica el corte para ningún final: 500, 550 y 900 cm
cumplen visibilidad al 100 % pero se descartan, y 400 cm falla la
revelación. Resultado (salida 2, sin parche):

> ninguna candidata autorizada cumple a la vez la revelación en 72 y
> el corte certificado (400 cm: visibility_failed; 500 cm:
> direction_not_certified; 550 cm: direction_not_certified; 900 cm:
> direction_not_certified)

Esto es el motivo que pide AC1 cuando no hay dos opciones: no se
fabrica una candidata, no se certifica la inversión y ambos planos se
conservan (SAI-007). La variante liberada del primer hilo existe
porque la dirección ya tomó esa decisión editorial al declarar
`preserve_direction: false`; la receta no la toma por ella.

## Hilo denegado: «descubre la sonda en F71 sin tocar A»

**Director** → la misma nota, pero exigiendo el fotograma 71
(`examples/nota-f72-fuera.json`, reloj mundo).

**Puerta de permisos** — 71 ≠ 72: cumplirla exige desplazar el
instante bloqueado de la revelación, que pertenece a la dirección.
No hay propiedad de cámara que entregue ese fotograma sin tocar la
regla, así que no se busca, no se propone y no se emite parche.
Resultado (salida 2):

> la nota exige revelar en 71 (world) pero las reglas bloquean la
> revelación en 72 (world); desplazar ese instante exige una decisión
> editorial y no se emite parche

Con su solicitud estructurada (`requested_frame: 71`, `held_frame: 72`,
`clock: world`) para que la dirección decida —mover el plazo es su
decisión, con su coste de revisión— y los planos A y B intactos.

## Codas del bucle (registradas, sin red)

- **Repetida sin mejora**: propuestas 400 → 400 sobre la variante
  liberada. El segundo 400 se marca `repeated: true, improved: false`
  y el bucle se detiene (salida 2): «la propuesta de 400 cm repite un
  final ya probado sobre la misma revisión, sin información nueva».
- **Presupuesto agotado**: propuestas 550 → 900 con `--budget=2`
  sobre la película con dirección exigida. Ambas ven al 100 % y ambas
  caen por `direction_not_certified`; al segundo intento el resultado
  es (salida 2): «presupuesto de 2 intentos agotado sin candidata
  verificada; la búsqueda es determinista sobre la revisión y seguir
  insistiendo no aporta información nueva».
- **Fuera de los finales autorizados**: una propuesta registrada con
  un final no declarado se descarta como `end_not_authorized` sin
  tocar el motor (probado en los tests de `note`, no en esta
  conversación).

## Nota pendiente

Queda una sola cosa por decidir fuera de esta entrega: una sesión con
un agente real, informada aparte con su procedencia, ejecutando el
prompt de la receta §3 sobre una nota nueva. Hasta entonces, todo lo
anterior es reproducción local de respuestas registradas —útil para
verificar el contrato, insuficiente para afirmar que un modelo
entiende la nota—. NOT_RUN, sin maquillaje.
