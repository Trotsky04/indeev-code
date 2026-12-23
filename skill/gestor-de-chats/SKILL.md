---
name: gestor-de-chats
description: "Mostrar archivos en el visor integrado de indeev-code (gestor ver), consultar historial previo de conversaciones híbridas o bifurcadas (gestor historial), y crear u operar flujos de chats multi-proveedor (claude, codex, gemini/antigravity): convertir el chat actual en un flujo, sumar chats de otros proyectos con un rol (orquestador, juez, datos, plataforma, investigador, implementador), iniciarlos, abrir chats nuevos o consultar el estado activo."
---

# indeev-code · Control de la app, visor, historial y flujos

**indeev-code** es la aplicación de escritorio donde corren estos chats sobre Claude Code, OpenAI Codex y Google Antigravity / Gemini. Un **flujo** conecta varios chats con un **rol** cada uno, que se consultan entre sí con `consultar(rol, mensaje)` del servidor MCP `flujo`. Cada rol puede usar distinto proveedor (`claude`, `codex` o `gemini`), modelo y carpeta (`cwd`).

## Cómo hablar con la app

El daemon `indeev-coded` aloja los agentes y las terminales. Las acciones de ventana, el constructor y el control de pestañas requieren la interfaz abierta. La tabla indica qué admite cada vía.

- **Herramientas MCP** `mcp__gestor__*` (disponibles automáticamente dentro de los chats de la app).
- **CLI** `gestor` (en `~/.local/bin/gestor`): imprime JSON.

El servidor MCP «gestor» expone 94 herramientas en total, 94 con daemon propietario y 87 en el puente de la aplicación.

Para consultar o detener una publicación del mismo proyecto, usa `gestionar_publicacion_flujo` con el ID en `flujo` y `accion` igual a `estado` o `apagar`. Con `accion` igual a `plazo` fija la duración de la publicación vigente o la próxima, sin activar una detenida. Cambiarla requiere un hilo verificado con permiso efectivo «Sin preguntar». También puedes indicar `plazo` en `crear_sala_compartida` o al publicar una sala apagada con `gestionar_sala_compartida`. Se admiten `1h`, `6h`, `12h`, `24h`, `1sem`, `1mes`, `6meses` y `1a`. El vencimiento absoluto se devuelve como `vence_ms`. La inactividad de una sala puede cerrar antes su acceso.

| Acción | CLI | MCP |
|---|---|---|
| Chats abiertos, chat actual y flujos | `gestor estado` | `estado` |
| Ver pestañas y, con `--ramas`, las ramas abiertas del grupo solicitante | `gestor ventana listar [--ramas]` | `ventana_chat` con `accion: listar`, opcionalmente `incluir_ramas: true` |
| Crear una pestaña o reabrir un historial | `gestor ventana crear [--cwd C]`, `gestor ventana enfocar --id ID` | `ventana_chat` con `accion: crear` o `enfocar` con `id` de `chats_buscar` |
| Gestionar una pestaña abierta a petición de la persona. Las ramas sólo se enfocan | `gestor ventana <enfocar\|minimizar\|cerrar\|desacoplar\|acoplar> --chat-id CHAT` | `ventana_chat` con `accion` y `chat_id` del listado |
| Buscar proyectos (carpetas con chats) | `gestor proyectos <palabra>` | `proyectos` |
| Consultar historial completo / turnos omitidos | `gestor historial [id] [--desde N] [--limite N] [--buscar texto] [--corte nuevo\|ID]` | `historial` |
| Roles predefinidos y su prompt | `gestor roles` | `roles` |
| Abrir lienzo del constructor de flujo en vivo | `gestor flujo lienzo '{"nombre":"…"}'` | `abrir_lienzo_flujo` |
| Desplegar un nodo en vivo (animado + conexión + pestaña) | `gestor flujo agregar-nodo '{"flujo":"…","tipo":"…"}'` | `agregar_nodo_flujo` |
| Configurar un nodo existente en vivo | `gestor flujo configurar-nodo '{"flujo":"…","rol":"…"}'` | `configurar_nodo_flujo` |
| Crear flujo completo animado | `gestor flujo crear < flujo.json` | `crear_flujo` |
| Listar flujos reutilizables o incluir los privados con `--todos` (`solo_reutilizables: false`) | `gestor flujo listar [--todos] [filtro]` | `listar_flujos` |
| Despertar y consultar a un flujo experto | `gestor flujo consultar <slug\|id> "<mensaje>"` | `consultar_flujo` |
| Iniciar un flujo ya creado | `gestor flujo iniciar <id>` | `iniciar_flujo` |
| Ver un flujo | `gestor flujo ver <id>` | `ver_flujo` |
| Mandar un mensaje a un rol (permanente o intento temporal activo de una corrida) | `gestor flujo enviar <id> <rol> [--corrida <corrida_id>] [--intento <N>] [--al-vuelo \| --sin-al-vuelo] [--] <mensaje...>` | `enviar_a_rol` |
| **Mostrar un archivo** (HTML, código, md, imagen, PDF, video) en el visor | `gestor ver <ruta>` | `ver` |
| Abrir un chat nuevo en una carpeta | `gestor abrir <carpeta> [--proveedor claude\|codex\|gemini] [--mensaje "…"]` | `abrir_chat` |
| Leer un rango de salida extensa enmascarada (`scratch/`) | `gestor leer-rango <ref_id> [--inicio N] [--fin N]` | `leer_rango` |
| Generar mapa sintáctico AST (`tree-sitter` + PageRank) | — | `mapa_repo` |
| Buscar, guardar o auditar Memoria Unificada del proyecto | — | `memoria_buscar`, `memoria_guardar`, `memoria_timeline` |
| Crear y operar Salas Compartidas cifradas Post-Cuánticas | — | `crear_sala_compartida`, `gestionar_sala_compartida` |
| Replay offline de umbrales contra las etiquetas locales | `gestor telemetria replay [--dias N]` | `telemetria_replay_offline` |
| Comparar las banderas A/B (ON frente a OFF) | `gestor telemetria benchmark [--dias N] [--proyecto P]` | `telemetria_benchmark_flags` |
| Leer o cambiar las 5 banderas A/B | `gestor telemetria flags [--fijar '<json>' \| --kill-switch]` | `telemetria_flags` |
| Consultar la bitácora de seguridad y orquestación | `gestor bitacora [--tabla T] [--nivel N] [--buscar texto]` | `bitacora_consultar` |
| Estado de bóveda, cifrado, visor aislado y firma de `cloudflared` | `gestor seguridad estado` | `seguridad_estado` |
| Compactar y re-cifrar los diarios | `gestor diarios compactar` | `compactar_diarios` |
| Generar un código QR en SVG (hasta 512 bytes) | `gestor qr <texto>` | `generar_qr_svg` |
| Listar solicitudes de permiso pendientes | `gestor permisos [--flujo <id>] [--hilo <id>]` | `permisos_pendientes` |
| Aprobar o rechazar una solicitud de permiso | `gestor permiso responder <hilo> <request_id> <aprobar\|rechazar> [mensaje]` | `responder_permiso` |
| Estado Git estructurado (archivos, diffs, snapshot de PR) | `gestor git estado [cwd]` | `git_estado` |
| Preparar o quitar del índice archivos, todo o un bloque | `gestor git stage [--cwd C] [--todo] [--unstage] [archivos...]` | `git_stage` |
| Confirmar lo preparado | `gestor git commit [--cwd C] [--enmendar] <mensaje...>` | `git_commit` |
| Subir la rama (jamás `--force`) | `gestor git push [--cwd C] [--remoto R] [--rama B] [--set-upstream]` | `git_push` |
| Crear o previsualizar un PR / MR | `gestor git pr [--cwd C] [--titulo T] [--cuerpo X] [--base B] [--borrador] [--preview]` | `git_crear_pr` |
| Índice de punteros del traspaso entre proveedores | `gestor traspaso indice <conv_id>` | `indice_traspaso` |
| Cuota por proveedor, reinicio exacto y ruta recomendada | `gestor cuotas [--proveedor <p>] [--refrescar]` | `cuotas_estado` |
| Catálogo de agentes ACP | `gestor acp listar` | `agentes_acp_listar` |
| Registrar un agente ACP propio | `gestor acp registrar [json]` | `agentes_acp_registrar` |
| Probar el handshake de un agente ACP | `gestor acp probar <id> [--cwd C]` | `agentes_acp_probar` |
| Abrir una terminal integrada | `gestor terminal abrir [--cwd C] [--comando X]` | `terminal_abrir` |
| Escribir en una terminal propia | `gestor terminal enviar <sesion_id> <texto...>` | `terminal_enviar` |
| Leer la salida de una terminal propia | `gestor terminal capturar <sesion_id> [--lineas N] [--crudo]` | `terminal_capturar` |
| Cerrar una terminal propia | `gestor terminal cerrar <sesion_id>` | `terminal_cerrar` |
| Crear o actualizar una skill (proyecto o global) | `gestor skill crear [json]` · `gestor skill actualizar [json]` | `registrar_skill` |
| Vincular o desvincular una skill global en un proyecto | `gestor skill vincular <nombre> [--cwd C] [--excluir-git] [--desvincular]` | `vincular_skill_proyecto` |
| Validar una skill | `gestor skill validar <ruta\|nombre> [--cwd C]` | `validar_skill` |
| Estado del demonio (PID, sesiones, terminales, flujos, colas) | `gestor daemon estado` | `daemon_estado` |
| Encolar un encargo a un pasante de un flujo | `gestor flujo encolar-pasante <flujo_id> <rol> <mensaje...>` | `encolar_pasante` |
| Ver la cola de pasantes | `gestor flujo cola <flujo_id> [--rol R]` | `estado_cola_flujo` |
| Esperar a que los pasantes terminen y recoger sus hallazgos | `gestor flujo esperar-pasantes <flujo_id> [--roles a,b] [--timeout-ms N]` | `esperar_pasantes` |
| Corridas guardadas de un flujo, incluidas las hechas sin ventana | `gestor flujo corridas <flujo_id> [--corrida C] [--limite N]` | `corridas_flujo` |
| Recursos atribuidos a un flujo (RAM RSS, disco, tokens en periodo y alertas) | `gestor flujo recursos <flujo_id> [--desde-ms N] [--hasta-ms N] [--conciliar-tel]` | `recursos_flujo` |
| Leer o configurar alertas informativas de recursos de un flujo (sin cuotas duras) | `gestor flujo alertas <flujo_id> [--configurar '<json>' \| --ram-mib N \| --disco-mib N \| --tokens-in N \| --tokens-out N \| --tokens-ef N \| --igualdad \| --minimo-atestiguado \| --activar \| --desactivar \| --limpiar]` | `alertas_flujo` |
| Previsualizar sin efectos, ejecutar, revertir o consultar el relevo de orquestador limpio de un flujo | `gestor flujo traspaso <previsualizar\|ejecutar\|revertir\|estado> <flujo_id> [--destino-nodo ID] [--destino-chat ID] [--destino-hilo ID] [--objetivo TXT] [--operacion-id UUID] [--token-corte TOK] [--revision N] [--traspaso-id ID] [--devoluciones RUTA] [--decision TXT] [--pendiente TXT] [--evidencia REF]` | `traspaso_flujo` |
| Ejecutar un DAG guardado (exige `bypassPermissions` efectivo) | `gestor flujo ejecutar <flujo_id> [entrada-json]` | `ejecutar_flujo_dag` |
| Reanudar una corrida DAG fallida, cancelada o interrumpida desde sus pasos confirmados sin repetir efectos (exige `bypassPermissions` efectivo) | `gestor flujo reanudar <flujo_id> <corrida_id> [--operacion-id UUID]` | `reanudar_corrida_flujo` |
| Validar un grafo de flujo en Rust sin guardar ni ejecutar (puertos, ciclos, límites y techo de código) | `gestor flujo validar <flujo_id\|json>` | `validar_flujo_grafo` |
| Cancelar una corrida activa iniciada por el chat | `gestor flujo cancelar <corrida_id>` | `cancelar_corrida_flujo` |
| Renombrar la conversación propia, un flujo visible o una reunión guardada del proyecto | `gestor renombrar <chat\|flujo\|reunion> <id> <nombre>` | `renombrar` |
| Listar las terminales del chat | `gestor terminal listar` | `terminal_listar` |
| Leer anomalías recientes sin datos personales | `gestor telemetria anomalias [--dias N] [--proyecto P] [--limite N]` | `telemetria_anomalias` |
| Leer métricas de trazas sin texto de chats ni rutas | `gestor telemetria trazas [--dias N] [--proyecto P] [--limite N]` | `telemetria_trazas` |
| Leer skin, escala, ancho de chat, translucidez y ocultación de temporales | `gestor preferencias [clave...]` | `preferencias` |
| Referencia de patrones para diseñar flujos | `gestor flujo patrones` | `patrones_flujos` |
| Verificar el proyecto (compuertas de calidad) | `gestor flujo verificar [--rapido]` | `verificar_proyecto` |
| Crear una carpeta de proyecto | `gestor carpeta crear <nombre>` | `crear_carpeta` |
| Cambiar el proveedor o el modelo de un chat o de un rol | `gestor modelo <proveedor_o_modelo> [--hilo H] [--flujo F] [--rol R]` | `cambiar_modelo` |
| **Buscar chats guardados** por texto, opcionalmente dentro de un proyecto | `gestor chats buscar [--proyecto P] [--limite N] [texto...]` | `chats_buscar` |
| **Listar skills** o ver el detalle de una (rutas por proveedor) | `gestor skills listar [--cwd C] [--nombre N]` | `skills_listar` |
| **Estado de los proveedores** (instalado, autenticado, versión) | `gestor proveedores estado` | `proveedores_estado` |
| **Listar servidores MCP** de la app y su alcance (sin comandos ni secretos) | `gestor mcp servidores listar [--cwd C]` | `mcp_servidores_listar` |
| **Consultar Microsoft Teams** en el proyecto del chat autorizado | `gestor teams consultar HERRAMIENTA [ARGUMENTOS_JSON]` | `teams_consultar` |
| Listar reuniones guardadas del proyecto | — | `reunion_listar` |
| Leer una reunión guardada (ficha y participantes) | — | `reunion_detalle` |
| Leer los tramos de la transcripción | — | `reunion_tramos` |
| **Leer la minuta** (resumen, decisiones, tareas) y los participantes | — | `reunion_minuta` |
| Transcribir un audio o video con el motor local | — | `transcribir_audio` |
| Estado y búsqueda de actualizaciones (instalar es de la persona) | — | `actualizacion_estado`, `actualizacion_buscar` |
| Versiones de Claude Code, Codex, Antigravity y Gemini CLI; revisar y actualizar ya (indeev lo hace solo cada 6 h: versión probada o la última que arranque; vedado a Salas) | `gestor clis estado`, `gestor clis actualizar` | `clis_estado`, `clis_actualizar` |
| Espacio, cola y estado de la captura de telemetría | — | `telemetria_recursos` |
| Informe agregado de consumo, tiempos y anomalías | — | `telemetria_resumen` |
| Tareas del hilo y de sus ramas (sólo con demonio propietario) | `gestor tareas listar [--hilo <hilo_id>]`, `gestor tareas desde <instancia> <seq>`, `gestor tarea detalle <tarea_id>` | `tareas_listar`, `tareas_desde`, `tarea_detalle` |
| Decisión expresa sobre un turno interrumpido del chat identificado | `gestor recuperacion <continuar\|cancelar> HILO CHAT TURNO` | `recuperacion_resolver` |
| Consultar la cola propia o el recibo de conservación de un envío | `gestor cola estado HILO CHAT`, `gestor cola recibo HILO CHAT ID` | `cola_estado` |
| Retirar un elemento propio o liberar un relevo técnico a petición de la persona | `gestor cola retirar HILO CHAT ID`, `gestor cola liberar-relevo HILO CHAT ID` | `cola_retirar` |
| Capacidad y presión del diario (sólo con demonio propietario) | `gestor diario estado` | `diario_estado` |

`ventana_chat` exige un chat identificado fuera de plan, Salas y webhooks, incluso para listar. No cierra el chat solicitante ni pestañas con trabajo asociado. Incluir flujos privados en un listado no los habilita para consultas de expertos.

Para Teams usa `teams_consultar` con `herramienta` (por ejemplo, `auth_status` o `list_chats`) y `argumentos` opcionales. Sólo admite lecturas sin descarga en chats y proyectos autorizados. Si falta sesión, indica **Ajustes › Integraciones y MCP › Microsoft Teams › Iniciar sesión**. La persona completa el acceso fuera del chat.

Las lecturas `chats_buscar`, `skills_listar`, `proveedores_estado` y `mcp_servidores_listar` se resuelven en Rust y exigen un chat identificado. No funcionan desde una Sala Compartida ni en ejecuciones por webhook, y nunca devuelven credenciales, variables de entorno ni comandos. Igual que `estado` y `proyectos`, ven todos los proyectos de la persona, no sólo el del chat que llama. Las cuatro de reuniones sólo ven reuniones guardadas en el proyecto del chat que llama; las de «Mis notas» no salen. `transcribir_audio` devuelve el texto y deja a la persona, en una tarjeta del chat, la decisión de guardarlo como reunión; fuera de la carpeta del chat pide permiso antes de abrir el archivo.

Las siete herramientas de cobertura (renombrar, preferencias, telemetría y ejecución de grafos) requieren `GESTOR_HILO_TOKEN` verificado, incluso en modo plan para las lecturas. Están vedadas a Salas y webhooks. Para telemetría el límite es de 100 filas y 365 días. El parámetro MCP `leer` de `preferencias` selecciona claves de la lista permitida. `fijar` no está disponible.

`recursos_flujo` y `alertas_flujo` requieren `GESTOR_HILO_TOKEN` verificado y están vedadas a Salas Compartidas, webhooks y peticiones anónimas. La lectura (`recursos_flujo` y `alertas_flujo` con `accion: "leer"`) se admite en modo `plan` sobre flujos visibles al chat (propio, del mismo proyecto o reutilizable); configurar umbrales (`alertas_flujo` con `accion: "configurar"`) exige permiso de escritura sobre el proyecto o flujo. Las alertas son estrictamente informativas y jamás suspenden, pausan ni recortan el trabajo de los agentes.

`traspaso_flujo` exige `GESTOR_HILO_TOKEN` verificado y está vedada a Salas Compartidas, webhooks y peticiones anónimas. `previsualizar` y `estado` son lecturas sin efectos laterales permitidas en modo `plan` sobre flujos visibles; `ejecutar` y `revertir` exigen permiso de escritura fuera de `plan` y autoridad sobre el flujo (no roles subordinados ni proyectos ajenos), validan el token de la vista previa al ejecutar y la revisión esperada al revertir e idempotencia por `operacion_id` (UUID), nunca amplían el techo de permisos del destino y bloquean el corte si hay reservas `1 -> 0` sin acuse, entregas inciertas, corridas o pasantes en vuelo, contradicciones legadas de dueño, evidencias faltantes o compuerta de tercer regreso abierta. Ni el corte ni la reversión archivan, purgan ni reenvían mensajes o nodos.

`reanudar_corrida_flujo` exige `GESTOR_HILO_TOKEN` verificado y techo efectivo `bypassPermissions` (vedada en `plan`, Salas y webhooks); prehidrata únicamente pasos confirmados compatibles con el grafo actual (`GRAFO_INCOMPATIBLE_PARA_REANUDAR` si la topología divergió) sin repetir sus efectos, admite `operacion_id` UUID opcional para idempotencia y rechaza corridas activas o ya completadas. `validar_flujo_grafo` valida en Rust sin guardar ni ejecutar (permitida en `plan` sobre flujos visibles o JSON en línea, vedada en Salas y webhooks). Al intervenir un intento temporal con `enviar_a_rol` (`corrida_id` / `intento`), si la corrida terminó o el intento expiró devuelve error terminal `INTENTO_TEMPORAL_EXPIRADO` sin desviarse jamás al chat permanente del rol.

Para diseñar o recomendar un flujo, consulta `patrones_flujos` o `gestor flujo patrones` si necesitas orientación. Sugiere únicamente las piezas que ayuden al encargo. La referencia se consulta en modo de solo lectura. Considera el nodo `verificar_proyecto` cuando el repo tenga `scripts/ci-local.sh`; sus puertos son `aprobado`, `rechazado` y `error`. Para verificar solo el HEAD del proyecto del hilo, usa `verificar_proyecto` o `gestor flujo verificar` con un hilo identificado y techo bypassPermissions.

## Pasos para «convierte este chat en flujo con el proyecto A y B»

1. `gestor estado` → confirma cuál es el chat actual (`actual`) y si ya está en un flujo.
2. `gestor proyectos A` y `gestor proyectos B` → elige la ruta real. Si hay ambigüedad, pregunta antes de crear.
3. Arma el flujo. El chat actual suele ser el **orquestador** (`"chat": "actual"`). Cada proyecto extra lleva su `cwd` y un `prompt` específico para la tarea.
4. `gestor flujo crear` con `"iniciar": true` → abre los chats de cada rol en su carpeta.
5. Responde con un resumen por rol (`rol · proyecto · proveedor/modelo`).

```json
{
  "nombre": "Migración de API y cliente web",
  "nodos": [
    { "tipo": "orquestador", "chat": "actual" },
    { "tipo": "datos", "rol": "backend", "nombre": "Contexto Backend", "cwd": "/ruta/al/backend",
      "prompt": "Eres la fuente de verdad del backend: esquemas, contratos y consultas de sólo lectura." },
    { "tipo": "implementador", "rol": "web", "cwd": "/ruta/al/frontend", "proveedor": "codex" }
  ],
  "iniciar": true
}
```

Campos por nodo: `tipo` (`orquestador` · `juez` · `datos` · `plataforma` · `investigador` · `implementador` · `personalizado`), `rol` (identificador corto y único), `nombre`, `prompt`, `cwd`, `proveedor` (`claude` · `codex` · `gemini`), `modelo`, `esfuerzo` (`low`…`max`), `modo` (`default` · `acceptEdits` · `plan` · `bypassPermissions`) y `chat` (`"actual"`, id de sesión existente, o vacío para chat nuevo).

## Reglas y convenciones de la app

- **Techo para modificar el equipo:** todo lo que escribe exige tu chat identificado (`GESTOR_HILO_TOKEN`), fuera de Salas Compartidas, webhooks y modo plan. `git_push`, `git_crear_pr` (salvo `solo_previsualizar`), `git_commit` con `enmendar`, `terminal_*`, `agentes_acp_registrar`, `agentes_acp_probar` y `registrar_skill` con `ambito: "global"` exigen además «Sin preguntar» (`bypassPermissions`). `encolar_pasante` exige chat identificado fuera de modo plan y de webhook. No hay preferencia que lo relaje. Un rechazo por seguridad es definitivo.
- **CLI y token:** las acciones que modifican el equipo (`gestor git stage|commit|push|pr`, `gestor acp registrar|probar`, `gestor terminal *`, `gestor skill crear|actualizar|vincular`, `gestor flujo encolar-pasante`) requieren `GESTOR_HILO_TOKEN`, que el servidor emite a un chat verificado. No intentes quitarla ni rodearla.
- **Git:** usa `git_commit`, `git_push` y `git_crear_pr` sólo cuando la persona lo pida. `git_push` nunca fuerza. Sin `bypassPermissions`, `git_stage` y `git_commit` no ejecutan los hooks del repositorio y se rechazan si éste define configuración que ejecuta programas (`filter.*`, `core.sshCommand`, `receivepack`, `url.*.insteadOf`). Un `parche` exige indicar exactamente un `archivo` y no admite altas, bajas, renombres ni enlaces simbólicos.
- **Terminal:** sólo puedes escribir, leer y cerrar las terminales que abrió tu propio chat; las de la persona son privadas. Al cerrarse tu chat se cierran las tuyas. La bitácora no guarda el texto que envías, sólo cuántos bytes.
- **Agentes ACP:** `envLlavero` lleva nombres de entradas del Llavero que empiecen con `acp-`, nunca valores. La persona guarda el valor desde Ajustes › Proveedores. A un agente `acp:*` la app no le inyecta los tokens de GitHub ni de GitLab del Llavero (sí hereda el entorno del shell), no puede ser un shell ni un intérprete con código en línea, y no puede subir su propio modo de permisos.
- **Skills nativas:** una skill de ámbito `proyecto` no puede apuntar a la carpeta personal; para eso está `global` (con `bypassPermissions`).
- **Traspaso:** si recibes un índice con referencias `obs_trp_…`, lee sólo los bloques que necesites con `leer_rango`. Se conservan 7 días.
- **Visor integrado:** usa `gestor ver <ruta absoluta>` (o `mcp__gestor__ver`) para abrir archivos generados o solicitados. En HTML y con hilo verificado puedes ajustar la vista con `--dispositivo auto|escritorio|tablet|movil` o `--ancho N --alto N`, `--zoom 0` para ajustar o 10 a 300 en porcentaje y `--presentacion panel|ventana|completa`. `--fuentes solicitar` abre una confirmación para guardar fuentes de Google. En MCP usa las mismas claves sin guiones. Comprueba `vista.medidaRecibida` antes de afirmar que el documento respondió.
- **Historial híbrido:** cuando un traspaso entre proveedores indique entradas anteriores omitidas, recupéralas con `historial` (`desde`, `limite`, `buscar`) sólo si la tarea lo requiere.
- **Skills universales:** cualquier `SKILL.md` creado o editado en `.claude/skills`, `.agents/skills` o `.gemini/skills` se sincroniza y tropicaliza automáticamente para los demás proveedores. Conserva el bloque `<!-- indeev-code:adaptacion -->`.
- **Flujos expertos reutilizables:** cuando la persona pida consultar a un flujo experto de otro dominio o proyecto (o mencione `@flujo:<slug>`), usa `listar_flujos` para ubicar su `slug` si no lo conoces e invoca `consultar_flujo(flujo, mensaje)` con contexto autocontenido.
- **Flujos:** iniciar un flujo abre los chats sin enviarles trabajo; usa `enviar_a_rol` únicamente cuando la persona lo pida.
- **Pasantes:** para repartir trabajo sin bloquearte, usa `encolar_pasante` (vuelve al instante, hasta 100 pendientes por rol) y después `esperar_pasantes`, que espera sin sondear y devuelve los hallazgos o avisa del tiempo agotado. El pasante nunca recibe un techo de permisos mayor que el tuyo. Ninguna de estas herramientas funciona desde una Sala Compartida.
- **Nodos en «Sin preguntar»:** un agente sin techo `bypassPermissions` no puede producir ni reconfigurar nodos en «Sin preguntar» (`crear_flujo`, `abrir_lienzo_flujo`, `agregar_nodo_flujo`, `configurar_nodo_flujo`): el nodo conserva el modo recortado a tu techo y no se autoaprueba. «Autónomo total» ya no estampa `sinPreguntar` en flujos nuevos.
- **Permisos de otros chats:** usa `responder_permiso` sólo cuando la persona te lo haya encargado. Aprobar exige que tu chat opere en «Sin preguntar» (`bypassPermissions`) y que no sea el mismo que pide el permiso; nunca se aprueban chats en modo plan, preguntas dirigidas a la persona, Salas Compartidas ni ejecuciones por webhook. Un rechazo por seguridad es definitivo: no busques otra vía.
