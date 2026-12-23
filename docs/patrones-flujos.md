# Patrones de referencia para diseñar flujos

Empieza por el resultado pedido, sus restricciones y la evidencia de cierre. Si el encargo justifica sugerir una estructura, presenta el patrón más sencillo que encaje y explica por qué en una frase. Usa solo las piezas que resuelvan una necesidad concreta. Una sugerencia por sí sola no autoriza crear, iniciar ni modificar flujos. Conserva el alcance, los permisos y las decisiones del usuario. Elige modelos y nivel de esfuerzo según la dificultad y el costo de equivocarse en cada rol, dentro de las opciones disponibles.

## Verificación reutilizable en indeev-code

Cuando un proyecto tenga `scripts/ci-local.sh`, considera insertar **Verificar proyecto** antes del revisor. El nodo ejecuta el perfil sobre una copia del commit HEAD y entrega revisión, estado, duración y un diagnóstico acotado. Elige la rama `aprobado`, `rechazado` o `error` para conectar revisión, corrección o diagnóstico de infraestructura según el encargo. Puedes compartir la salida desde `$nodes.<rol>`; las verificaciones equivalentes de una misma corrida comparten el resultado. Una conexión a `rechazado` permite tratar el fallo; sin esa conexión, el fallo termina la corrida.

La herramienta MCP `verificar_proyecto` y la CLI `gestor flujo verificar` verifican el HEAD del proyecto del hilo autorizado. Con `rapido: true` se ejecuta el perfil corto, si el script admite `--rapido`. Selecciona el perfil completo si sus comprobaciones son compatibles con el aislamiento local. La copia excluye cambios sin commit y archivos locales. El perfil corre sin red y necesita que las herramientas y las dependencias estén disponibles localmente. Los flujos HTTP y el modo plan no ejecutan este nodo.

## 1. Ejecución directa con comprobación

**Cuándo sugerirlo.** El objetivo es acotado y la comprobación es barata.
**Recorrido.** Un agente ejecuta y verifica el resultado con el procedimiento existente.
**Cuándo simplificar.** Si basta una operación determinista, ejecútala directamente.
**Referencia.** Anthropic recomienda empezar con la solución más sencilla. [Building effective agents](https://www.anthropic.com/research/building-effective-agents)

## 2. Un escritor con revisión independiente

**Cuándo sugerirlo.** Un cambio cohesivo exige decisiones consistentes y el costo de una regresión justifica una segunda lectura.
**Recorrido.** Acordar objetivo, alcance y aceptación → un escritor mantiene el hilo de decisiones → correr las comprobaciones relevantes del proyecto → un evaluador con contexto limpio recibe el encargo, los criterios y el artefacto y, si aplica, reproduce el recorrido real. Los hallazgos reproducibles dentro del alcance vuelven al escritor. Si hace falta, el escritor consulta a lectores sobre preguntas acotadas o pide una segunda opinión sobre una decisión difícil. La persona interviene en el punto de aprobación que corresponda.
**Cuándo simplificar.** Omite el planificador separado, las consultas o la revisión independiente cuando el riesgo y la evidencia disponible lo permitan.
**Referencias.** Síntesis de experiencias de escritura en un hilo y revisión independiente, y del experimento de evaluación de aplicaciones. [Cognition](https://cognition.com/blog/multi-agents-working) · [Anthropic](https://www.anthropic.com/research/harness-design-long-running-apps)

## 3. Entrega incremental con estado durable

**Cuándo sugerirlo.** El trabajo puede cruzar sesiones, reinicios o ventanas de contexto.
**Recorrido.** Registrar alcance y criterios → ejecutar un incremento verificable → guardar en el repositorio o registro autorizado el estado, la evidencia y el siguiente paso → reanudar desde ese registro y comprobar el estado real.
**Cuándo simplificar.** Si el trabajo cabe en una sesión y su estado ya se reconstruye fácilmente, basta el seguimiento existente.
**Referencias.** Anthropic documentó progreso y Git entre sesiones. OpenAI documentó un mapa corto hacia la información durable del repositorio. Anthropic también observó que pudo quitar los sprints de un experimento al cambiar de modelo. [Anthropic, continuidad](https://www.anthropic.com/research/effective-harnesses-for-long-running-agents) · [OpenAI](https://openai.com/index/harness-engineering/) · [Anthropic, diseño del harness](https://www.anthropic.com/research/harness-design-long-running-apps)

## 4. Investigación paralela y síntesis

**Cuándo sugerirlo.** Una pregunta admite facetas independientes o requiere contrastar fuentes de distinto tipo.
**Recorrido.** Formular preguntas sin solapamiento → lectores entregan hallazgos con referencias, límites y desacuerdos → un responsable redacta la síntesis y resuelve discrepancias con la evidencia.
**Cuándo simplificar.** Si las preguntas dependen unas de otras o la lectura es corta, conserva un solo hilo.
**Referencia.** Patrón de paralelización por secciones. [Building effective agents](https://www.anthropic.com/research/building-effective-agents)

## 5. Clasificación y derivación

**Cuándo sugerirlo.** Las entradas tienen categorías reconocibles y cada categoría necesita un procedimiento distinto.
**Recorrido.** Clasificar con reglas cuando sea posible → derivar al procedimiento correspondiente → enviar entradas ambiguas a una revisión acotada.
**Cuándo simplificar.** Si el mismo procedimiento resuelve todas las clases, elimina la derivación.
**Referencia.** Patrón de routing. [Building effective agents](https://www.anthropic.com/research/building-effective-agents)

## 6. Transformación por etapas con validación

**Cuándo sugerirlo.** El resultado necesita etapas conocidas con productos intermedios comprobables, como extracción, normalización y generación.
**Recorrido.** Ejecutar cada etapa con entradas y salidas explícitas → validar antes de pasar la salida al siguiente paso → corregir el paso que produjo el fallo.
**Cuándo simplificar.** Une etapas si sus resultados intermedios no ayudan a detectar ni aislar errores.
**Referencia.** Patrón de encadenamiento de prompts con comprobaciones intermedias. [Building effective agents](https://www.anthropic.com/research/building-effective-agents)

## 7. Refinamiento con criterios claros y límite de rondas

**Cuándo sugerirlo.** Un entregable mejora con iteraciones y existe una rúbrica estable para reconocer esa mejora.
**Recorrido.** Generar → revisar contra la misma rúbrica → devolver evidencia y correcciones dentro del alcance → repetir mientras haya progreso y presupuesto. Ante una ronda fallida o un bloqueo, comprobar contra el encargo si el hallazgo es reproducible, si cambia el alcance y si impide la aceptación. Cerrar con la mejor versión y las dudas pendientes al llegar al límite.
**Cuándo simplificar.** Si una comprobación determinista basta o la rúbrica es ambigua, usa una comprobación directa o aclara los criterios antes de iterar.
**Referencia.** Adaptación del patrón evaluador-optimizador. [Building effective agents](https://www.anthropic.com/research/building-effective-agents)

## 8. Orquestador y trabajadores con responsabilidades independientes

**Cuándo sugerirlo.** Las subtareas se descubren durante la ejecución y tienen fronteras verificables.
**Recorrido.** El orquestador descubre y delega partes delimitadas → cada trabajador devuelve un entregable con evidencia → un responsable integra y verifica el resultado completo. Si comparten contratos o archivos, conserva un escritor para esas decisiones y limita los demás encargos a lectura o artefactos aislados.
**Cuándo simplificar.** Si las partes cambian juntas o la coordinación cuesta más que resolverlas en un hilo, reduce los roles.
**Referencias.** Combina la delegación dinámica de Anthropic con los límites de coordinación descritos por Cognition. [Anthropic](https://www.anthropic.com/research/building-effective-agents) · [Cognition](https://cognition.com/blog/dont-build-multi-agents)

Estas fichas sintetizan patrones y experiencias publicadas en contextos concretos. Reevalúa cada pieza cuando cambien la tarea, el costo de coordinación o las capacidades del modelo. [Scaling Managed Agents](https://www.anthropic.com/research/managed-agents)
