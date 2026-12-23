/* Catálogo visual de pasos y asistente guiado. */

const FC_ESTADO = {
  catalogoAbierto: false,
  busquedaCatalogo: '',
  categoriaCatalogo: 'todas',
  modoInspector: 'guiado',
  ac: null,
};

const CATEGORIAS_CATALOGO_FLUJO = [
  ['todas', 'Todos'],
  ['agentes', 'Asistentes IA'],
  ['decisiones', 'Decisiones'],
  ['io', 'Entrada y Salida'],
  ['transformar', 'Transformar'],
];

const CATALOGO_NODOS_ESTUDIO = [
  {
    id: 'orquestador',
    esDet: false,
    cat: 'agentes',
    titulo: 'Coordinador del equipo',
    desc: 'Organiza el trabajo, consulta a otros asistentes y arma la respuesta final.',
    tags: 'orquestador coordinador lider jefe ia agente',
  },
  {
    id: 'investigador',
    esDet: false,
    cat: 'agentes',
    titulo: 'Investigador y lector',
    desc: 'Busca, lee documentos o código y resume hallazgos sin modificar archivos.',
    tags: 'investigador buscar leer resumir analizar ia',
  },
  {
    id: 'implementador',
    esDet: false,
    cat: 'agentes',
    titulo: 'Ejecutor de cambios',
    desc: 'Crea o edita archivos en una copia segura antes de integrarlos.',
    tags: 'implementador escribir crear editar codigo archivos worktree',
  },
  {
    id: 'juez',
    esDet: false,
    cat: 'agentes',
    titulo: 'Revisor de calidad',
    desc: 'Audita resultados, detecta errores o huecos y valida antes de entregar.',
    tags: 'juez revisor calidad auditar validar aprobar',
  },
  {
    id: 'datos',
    esDet: false,
    cat: 'agentes',
    titulo: 'Consulta de datos',
    desc: 'Responde preguntas leyendo tablas, esquemas o fuentes de referencia.',
    tags: 'datos base tablas esquemas sql consulta lectura',
  },
  {
    id: 'plataforma',
    esDet: false,
    cat: 'agentes',
    titulo: 'Operador de servicios',
    desc: 'Ejecuta diagnósticos o acciones cuidadosas en herramientas conectadas.',
    tags: 'plataforma servicios cli integraciones diagnostico',
  },
  {
    id: 'personalizado',
    esDet: false,
    cat: 'agentes',
    titulo: 'Asistente a medida',
    desc: 'Un asistente en blanco para darle tus propias instrucciones paso a paso.',
    tags: 'personalizado libre asistente custom instrucciones',
  },
  {
    id: 'condicion_if',
    esDet: true,
    cat: 'decisiones',
    titulo: 'Decisión Sí / No',
    desc: 'Divide el flujo en dos caminos según si se cumple o no una condición.',
    tags: 'if condicion decision si no filtro regla bifurcar',
  },
  {
    id: 'condicion_switch',
    esDet: true,
    cat: 'decisiones',
    titulo: 'Clasificador por casos',
    desc: 'Envía por distintos caminos según el valor de un dato (ej. urgente, normal).',
    tags: 'switch casos rutas multiple clasificar opciones',
  },
  {
    id: 'input_webhook',
    esDet: true,
    cat: 'io',
    titulo: 'Entrada de datos',
    desc: 'Define qué campos recibe tu flujo al iniciar desde un chat o enlace externo.',
    tags: 'input entrada webhook formulario inicio recibir disparador',
  },
  {
    id: 'output_respuesta',
    esDet: true,
    cat: 'io',
    titulo: 'Entrega de resultado',
    desc: 'Personaliza el mensaje o formato final que devuelve el flujo al terminar.',
    tags: 'output salida respuesta final entregar resultado',
  },
  {
    id: 'verificar_proyecto',
    esDet: true,
    cat: 'decisiones',
    titulo: 'Verificar proyecto',
    desc: 'Ejecuta CI sólo sobre el commit HEAD. Conecta aprobado, rechazado y error.',
    tags: 'ci verificar proyecto pruebas build lint git',
  },
  {
    id: 'codigo_python',
    esDet: true,
    cat: 'transformar',
    titulo: 'Transformar datos (Recetas Python)',
    desc: 'Limpia textos, filtra listas o da formato con recetas listas en 1 clic.',
    tags: 'python transformar limpiar filtrar formato script receta',
  },
  {
    id: 'codigo_rust',
    esDet: true,
    cat: 'transformar',
    titulo: 'Transformación ultrarrápida (Rust)',
    desc: 'Procesa o valida datos instantáneamente en menos de 2 milisegundos.',
    tags: 'rust rapido validar transformar instantaneo',
  },
];

const PLANTILLAS_OBJETIVO_IA = {
  orquestador: [
    ['Coordinar paso a paso', 'Analiza lo que pide {{ $input.body.mensaje }}, divide el trabajo entre los especialistas disponibles y entrega una conclusión clara y accionable.'],
    ['Resumen ejecutivo', 'Reúne los aportes del equipo sobre {{ $input.body.mensaje }} y redacta un resumen ejecutivo breve con decisiones y siguientes pasos.'],
  ],
  investigador: [
    ['Investigar y resumir', 'Investiga a fondo sobre {{ $input.body.mensaje }} y devuelve los puntos clave explicados de forma sencilla y verificada.'],
    ['Extraer datos clave', 'Lee la información recibida en {{ $prev }} y extrae únicamente los datos más importantes en orden claro.'],
  ],
  implementador: [
    ['Aplicar mejora segura', 'Realiza los cambios solicitados en {{ $prev }}, verifica que todo funcione sin errores y explica brevemente qué hiciste.'],
    ['Corregir problema', 'Localiza la causa del problema descrito en {{ $input.body.mensaje }}, corrígelo de raíz y comprueba el resultado.'],
  ],
  juez: [
    ['Validar calidad', 'Revisa con ojo crítico el resultado de {{ $prev }}. Señala si cumple todo lo pedido o qué puntos exactos faltan por corregir.'],
    ['Checklist de aprobación', 'Evalúa {{ $prev }} contra las reglas del proyecto y responde APROBADO o AJUSTAR con motivos concretos.'],
  ],
  datos: [
    ['Consultar fuente', 'Revisa los datos disponibles relacionados con {{ $input.body.mensaje }} y responde con cifras y hechos verificados.'],
  ],
  plataforma: [
    ['Diagnóstico rápido', 'Verifica el estado del servicio relacionado con {{ $input.body.mensaje }} y reporta cualquier alerta de forma clara.'],
  ],
  personalizado: [
    ['Responder claro', 'Toma la información de {{ $input.body.mensaje }} y responde de manera directa, amable y fácil de entender.'],
    ['Clasificar y ordenar', 'Analiza {{ $prev }} y ordénalo por prioridad de mayor a menor impacto.'],
  ],
};

const OPERADORES_AMIGABLES = [
  ['not_empty', 'tiene contenido'],
  ['==', 'es igual a'],
  ['!=', 'es distinto de'],
  ['contains', 'contiene el texto'],
  ['not_contains', 'no contiene el texto'],
  ['starts_with', 'empieza con'],
  ['ends_with', 'termina con'],
  ['>', 'es mayor que'],
  ['>=', 'es mayor o igual a'],
  ['<', 'es menor que'],
  ['<=', 'es menor o igual a'],
  ['is_true', 'es verdadero (sí)'],
  ['is_false', 'es falso (no)'],
  ['empty', 'está vacío'],
  ['exists', 'existe'],
  ['not_exists', 'no existe'],
];

const RECETAS_TRANSFORMACION = {
  codigo_python: [
    {
      id: 'limpiar',
      titulo: 'Limpiar texto y espacios',
      desc: 'Recorta espacios sobrantes y normaliza saltos de línea del mensaje recibido.',
      codigo: 'cuerpo = datos.get("body", datos) if isinstance(datos, dict) else datos\ntexto = str(cuerpo.get("mensaje", cuerpo) if isinstance(cuerpo, dict) else cuerpo).strip()\nresultado = {\n    "ok": True,\n    "texto_limpio": " ".join(texto.split()),\n    "longitud": len(texto),\n}',
    },
    {
      id: 'lineas',
      titulo: 'Separar texto en lista de puntos',
      desc: 'Convierte un bloque de varias líneas en una lista limpia sin renglones vacíos.',
      codigo: 'cuerpo = datos.get("body", datos) if isinstance(datos, dict) else datos\nbruto = str(cuerpo.get("mensaje", cuerpo) if isinstance(cuerpo, dict) else cuerpo)\nitems = [ln.strip(" -•\\t") for ln in bruto.splitlines() if ln.strip()]\nresultado = {"ok": True, "total": len(items), "elementos": items}',
    },
    {
      id: 'resumen',
      titulo: 'Extraer campos principales',
      desc: 'Conserva únicamente mensaje, prioridad y fecha listos para el siguiente paso.',
      codigo: 'cuerpo = datos.get("body", datos) if isinstance(datos, dict) else {}\nif not isinstance(cuerpo, dict):\n    cuerpo = {"mensaje": str(cuerpo)}\nresultado = {\n    "mensaje": cuerpo.get("mensaje", ""),\n    "prioridad": cuerpo.get("prioridad", "normal"),\n    "evento": cuerpo.get("evento", "general"),\n}',
    },
  ],
  codigo_rust: [
    {
      id: 'envolver',
      titulo: 'Validar y medir carga (< 2 ms)',
      desc: 'Verifica si llegó contenido y devuelve tamaño en bytes junto con el dato original.',
      codigo: 'fn transformar(entrada: &str) -> String {\n    let limpio = entrada.trim();\n    format!("{{\\"ok\\":{},\\"bytes\\":{},\\"payload\\":{}}}", !limpio.is_empty(), entrada.len(), if limpio.is_empty() { "null" } else { limpio })\n}',
    },
    {
      id: 'mayus',
      titulo: 'Normalizar texto limpio',
      desc: 'Recorta bordes y entrega el contenido escapado como JSON seguro.',
      codigo: 'fn transformar(entrada: &str) -> String {\n    let limpio = entrada.trim().replace(\'\\\\\', "\\\\\\\\").replace(\'"\', "\\\\\\"");\n    format!("{{\\"ok\\":true,\\"texto\\":\\"{}\\"}}", limpio)\n}',
    },
  ],
};

function visualSpecDeItemCatalogo(it) {
  if (it.esDet && typeof NODOS_DETERMINISTAS !== 'undefined' && NODOS_DETERMINISTAS[it.id]) {
    return NODOS_DETERMINISTAS[it.id];
  }
  return (typeof ROLES !== 'undefined' && ROLES[it.id]) || { icono: IC.flujo, color: 'var(--tenue)', nombre: it.titulo };
}

function cerrarCatalogoConstructor(f) {
  FC_ESTADO.catalogoAbierto = false;
  pintarFlujos(f?.id);
  $('#vista-flujos [data-fc="toggle-catalogo"]')?.focus({ preventScroll: true });
}

function paletaConstructorFlujoHtml(f) {
  if (!f) return '';
  const q = FC_ESTADO.busquedaCatalogo.trim().toLowerCase();
  const cat = FC_ESTADO.categoriaCatalogo || 'todas';
  const items = CATALOGO_NODOS_ESTUDIO.filter((it) => {
    if (it.esDet && typeof NODOS_DETERMINISTAS === 'undefined') return false;
    if (cat !== 'todas' && it.cat !== cat) return false;
    if (!q) return true;
    return `${it.titulo} ${it.desc} ${it.tags}`.toLowerCase().includes(q);
  });

  return `<div class="fl-paleta-flotante fc-dock-wrap${FC_ESTADO.catalogoAbierto ? ' abierto' : ''}">
    <div class="fc-dock-bar">
      <button type="button" class="fc-btn-principal${FC_ESTADO.catalogoAbierto ? ' on' : ''}" data-fc="toggle-catalogo" aria-expanded="${FC_ESTADO.catalogoAbierto ? 'true' : 'false'}" aria-haspopup="dialog" title="Ver todos los pasos y asistentes disponibles (N)">
        ${IC.mas}<span>Agregar paso</span><span class="fc-chev">${FC_ESTADO.catalogoAbierto ? IC.chevArriba : IC.chevAbajo}</span>
      </button>
      <span class="fl-pf-sep"></span>
      <button type="button" class="fl-pf-btn" data-agregar="investigador" title="Agregar un asistente investigador de IA"><i style="color:${ROLES.investigador.color}">${ROLES.investigador.icono}</i><span>Asistente IA</span></button>
      ${typeof NODOS_DETERMINISTAS !== 'undefined' ? `
        <button type="button" class="fl-pf-btn fl-pf-det" data-agregar-det="condicion_if" title="Agregar una decisión Sí / No sin código"><i style="color:${NODOS_DETERMINISTAS.condicion_if.color}">${NODOS_DETERMINISTAS.condicion_if.icono}</i><span>Decisión Sí / No</span></button>
        <button type="button" class="fl-pf-btn fl-pf-det" data-agregar-det="output_respuesta" title="Agregar entrega de resultado final"><i style="color:${NODOS_DETERMINISTAS.output_respuesta.color}">${NODOS_DETERMINISTAS.output_respuesta.icono}</i><span>Resultado</span></button>
      ` : ''}
    </div>
    ${FC_ESTADO.catalogoAbierto ? `<div class="fc-catalogo-pop" role="dialog" aria-label="Catálogo de pasos disponibles">
      <div class="fc-cat-top">
        <div class="fc-cat-busq">
          ${IC.buscar}
          <input type="search" id="fc-input-catalogo" data-fc-buscar="1" value="${esc(FC_ESTADO.busquedaCatalogo)}" placeholder="¿Qué necesitas hacer? Decidir, leer, resumir…" aria-label="Buscar un paso" spellcheck="false" autocomplete="off">
        </div>
        <button type="button" class="icono" data-fc="cerrar-catalogo" aria-label="Cerrar la lista de pasos" title="Cerrar (Esc)">${IC.cerrar}</button>
      </div>
      ${pestanasConstructorHtml('fc-cat-tabs', 'fc-cat', 'Tipo de paso', cat, CATEGORIAS_CATALOGO_FLUJO)}
      <div class="fc-cat-grid desplazable" id="fc-cat-panel" role="tabpanel" aria-labelledby="fc-cat-${esc(cat)}">
        ${items.length ? items.map((it) => {
          const sp = visualSpecDeItemCatalogo(it);
          const attrAdd = it.esDet ? `data-agregar-det="${esc(it.id)}"` : `data-agregar="${esc(it.id)}"`;
          return `<button type="button" class="fc-nodo-opcion" ${attrAdd} data-fc-cerrar-al-agregar="1" style="--c:${sp.color}">
            <span class="fc-no-ic" aria-hidden="true">${sp.icono}</span>
            <span class="fc-no-txt">
              <b>${esc(it.titulo)}</b>
              <small>${esc(it.desc)}</small>
            </span>
          </button>`;
        }).join('') : `<div class="fc-cat-vacio">No encontramos un paso con «${esc(FC_ESTADO.busquedaCatalogo)}». <button type="button" class="enlace-inline" data-fc="limpiar-busqueda">Ver todos</button></div>`}
      </div>
    </div>` : ''}
  </div>`;
}

function extraerCamposEntradaFlujo(f) {
  const campos = [];
  const vistos = new Set();
  const empujar = (clave, ejemplo, etiqueta) => {
    const k = String(clave || '').trim();
    if (!k || vistos.has(k)) return;
    vistos.add(k);
    campos.push({
      clave: k,
      etiqueta: etiqueta || k.replace(/_/g, ' ').replace(/^\w/, (c) => c.toUpperCase()),
      ejemplo: ejemplo == null ? '' : String(ejemplo),
      token: `{{ $input.body.${k} }}`,
      rutaRegla: `body.${k}`,
      origen: 'Dato de entrada',
    });
  };

  const nIn = (f?.nodos || []).find((o) => o.tipo === 'input_webhook');
  if (nIn?.cfg?.ejemploJson) {
    try {
      const obj = JSON.parse(nIn.cfg.ejemploJson);
      if (obj && typeof obj === 'object' && !Array.isArray(obj)) {
        for (const [k, v] of Object.entries(obj)) {
          empujar(k, typeof v === 'object' ? JSON.stringify(v) : v);
        }
      }
    } catch (_) {}
  }
  empujar('mensaje', 'Consulta del usuario', 'Mensaje inicial');
  empujar('prioridad', 'alta', 'Prioridad');
  empujar('evento', 'consulta', 'Tipo de evento');
  return campos;
}

function catalogoVariablesFlujo(f, nodoActual) {
  const vars = [
    {
      etiqueta: 'Resultado del paso anterior',
      detalle: 'Lo que entregó el paso inmediato anterior',
      token: '{{ $prev }}',
      rutaRegla: 'ok',
      origen: 'Flujo',
    },
  ];
  for (const c of extraerCamposEntradaFlujo(f)) {
    vars.push({
      etiqueta: c.etiqueta,
      detalle: c.ejemplo ? `Ej: ${c.ejemplo.slice(0, 34)}` : `Entrada (${c.clave})`,
      token: c.token,
      rutaRegla: c.rutaRegla,
      origen: c.origen,
    });
  }
  for (const o of f?.nodos || []) {
    if (!o || o.id === nodoActual?.id || o.tipo === 'input_webhook' || o.tipo === 'output_respuesta') continue;
    vars.push({
      etiqueta: `Respuesta de «${o.nombre}»`,
      detalle: `@${o.rol}`,
      token: `{{ $nodes.${o.rol} }}`,
      rutaRegla: `$nodes.${o.rol}`,
      origen: 'Otro paso',
    });
  }
  return vars;
}

function barraFichasDatosHtml(f, n, selectorDestino) {
  const vars = catalogoVariablesFlujo(f, n).slice(0, 6);
  if (!vars.length) return '';
  return `<div class="fc-fichas-datos">
    <span class="fc-fichas-lbl">Inserta un dato con un clic, o escribe <b>@</b></span>
    <div class="fc-fichas-lista">
      ${vars.map((v) => `<button type="button" class="fc-ficha-dato" data-fc-insertar="${esc(v.token)}" data-fc-destino="${esc(selectorDestino)}" title="${esc(`Inserta ${v.etiqueta}: ${v.token}`)}">${IC.mas}<span>${esc(v.etiqueta)}</span></button>`).join('')}
    </div>
  </div>`;
}

function pestanasConstructorHtml(clase, grupo, etiqueta, actual, opciones, panel = grupo + '-panel') {
  return `<div class="${clase}" role="tablist" aria-label="${etiqueta}">
    ${opciones.map(([valor, texto]) => {
      const on = actual === valor;
      return `<button type="button" id="${grupo}-${valor}" class="${grupo}-tab${on ? ' on' : ''}"
        role="tab" aria-selected="${on}" aria-controls="${panel}" tabindex="${on ? 0 : -1}"
        data-${grupo}="${valor}">${esc(texto)}</button>`;
    }).join('')}
  </div>`;
}

function conmutadorModoInspectorHtml() {
  return pestanasConstructorHtml('fc-modo-switch', 'fc-modo', 'Nivel de edición del paso', FC_ESTADO.modoInspector,
    [['guiado', 'Asistente guiado'], ['avanzado', 'Avanzado']], 'fl-inspector-panel');
}

function paresCamposEntradaEditable(cfg) {
  try {
    const obj = JSON.parse(cfg.ejemploJson || '{}');
    if (obj && typeof obj === 'object' && !Array.isArray(obj)) {
      const pares = Object.entries(obj).map(([k, v]) => ({
        clave: k,
        valor: typeof v === 'string' ? v : JSON.stringify(v),
      }));
      if (pares.length) return pares;
    }
  } catch (_) {}
  return [{ clave: 'mensaje', valor: 'Verifica el estado del proyecto' }];
}

function guardarParesCamposEnJson(cfg, pares) {
  const out = {};
  for (const p of pares) {
    const k = String(p.clave || '').trim().replace(/[^\w.-]/g, '_');
    if (!k) continue;
    const raw = String(p.valor ?? '').trim();
    if (raw === 'true') out[k] = true;
    else if (raw === 'false') out[k] = false;
    else if (raw !== '' && !isNaN(Number(raw)) && /^-?\d+(\.\d+)?$/.test(raw)) out[k] = Number(raw);
    else out[k] = p.valor ?? '';
  }
  cfg.ejemploJson = JSON.stringify(out, null, 2);
}

function editorGuiadoAgenteHtml(f, n) {
  const r = ROLES[n.tipo] || ROLES.personalizado;
  const esOrq = n === orquestadorDe(f);
  const recetas = PLANTILLAS_OBJETIVO_IA[n.tipo] || PLANTILLAS_OBJETIVO_IA.personalizado;
  const esfActual = n.esfuerzo || 'medium';
  const nivelSimple = esfActual === 'low' ? 'rapido' : (esfActual === 'high' || esfActual === 'xhigh' || esfActual === 'max') ? 'profundo' : 'equilibrado';

  return `${cabeceraInspectorFlujoHtml(n, r, esOrq ? 'Coordina al resto del equipo' : 'Asistente de inteligencia artificial')}
    <div id="fl-inspector-panel" role="tabpanel" aria-labelledby="fc-modo-guiado" class="fl-inspector-panel">
    <label>Nombre fácil de identificar
      <input class="campo" data-nodo-campo="nombre" value="${esc(n.nombre)}" placeholder="Ej. Revisor de contratos">
    </label>

    <div class="fc-bloque-guia">
      <div class="fc-guia-tit">${IC.rayo}<span>Ideas para empezar</span></div>
      <div class="fc-recetas-chips">
        ${recetas.map(([tit, txt]) => `<button type="button" class="fc-receta-chip" data-fc-plantilla-prompt="${esc(txt)}">${esc(tit)}</button>`).join('')}
      </div>
      <label>¿Qué quieres que haga este asistente?
        <textarea class="campo fc-autocompletable fl-area-alta" id="fc-prompt-guiado" data-nodo-campo="prompt" placeholder="Explícale con tus propias palabras qué debe revisar o responder…">${esc(n.prompt || '')}</textarea>
      </label>
      ${barraFichasDatosHtml(f, n, '#fc-prompt-guiado')}
    </div>

    <div class="fc-bloque-guia">
      <div class="fc-guia-tit">${IC.esfuerzo}<span>Profundidad de análisis</span></div>
      <div class="fc-opciones-3" role="radiogroup" aria-label="Profundidad de análisis">
        ${[['low', 'rapido', 'Rápido', 'Respuestas al instante'], ['medium', 'equilibrado', 'Equilibrado', 'Ideal para uso diario'], ['high', 'profundo', 'Profundo', 'Máximo razonamiento']].map(([v, k, tit, sub]) => `<button type="button" class="fc-op-card${nivelSimple === k ? ' on' : ''}" role="radio" aria-checked="${nivelSimple === k}" tabindex="${nivelSimple === k ? 0 : -1}" data-fc-nivel-ia="${v}">
          <b>${tit}</b><small>${sub}</small>
        </button>`).join('')}
      </div>
      ${selectorProveedorInspectorHtml(n, 'Motor de IA')}
    </div>
    ${bloqueConexionesSalidaInspectorHtml(f, n, true)}
    ${pieInspectorFlujoHtml(f, false)}
    </div>`;
}

function editorGuiadoDeterministaHtml(f, n) {
  const spec = NODOS_DETERMINISTAS[n.tipo] || NODOS_DETERMINISTAS.condicion_if;
  const cfg = asegurarCfgNodoDeterminista(n);
  const camposDisp = extraerCamposEntradaFlujo(f);
  let cuerpo = '';

  if (n.tipo === 'input_webhook') {
    const pares = paresCamposEntradaEditable(cfg);
    cuerpo = `<div class="fc-bloque-guia">
      <div class="fc-guia-tit">${IC.webhook}<span>¿Qué datos recibirá tu flujo al iniciar?</span></div>
      <small class="fc-ayuda">Agrega los campos que esperas recibir; estarán listos para autocompletar en todos los demás pasos sin escribir código.</small>
      <div class="fc-campos-entrada">
        ${pares.map((p, idx) => `<div class="fc-campo-par">
          <input class="campo" data-fc-par-in="${idx}:clave" value="${esc(p.clave)}" placeholder="Nombre (ej. cliente)" aria-label="Nombre del dato ${idx + 1}" spellcheck="false">
          <input class="campo" data-fc-par-in="${idx}:valor" value="${esc(p.valor)}" placeholder="Ejemplo (ej. Ana)" aria-label="Ejemplo del dato ${idx + 1}">
          ${pares.length > 1 ? `<button type="button" class="icono" data-fc="quitar-campo-in" data-idx="${idx}" aria-label="Quitar el dato «${esc(p.clave)}»" title="Quitar">${IC.basura}</button>` : ''}
        </div>`).join('')}
      </div>
      <div class="fc-recetas-chips">
        <button type="button" class="fc-receta-chip" data-fc-sumar-campo="mensaje:Hola, necesito ayuda">${IC.mas} Mensaje</button>
        <button type="button" class="fc-receta-chip" data-fc-sumar-campo="prioridad:alta">${IC.mas} Prioridad</button>
        <button type="button" class="fc-receta-chip" data-fc-sumar-campo="correo:persona@ejemplo.com">${IC.mas} Correo</button>
        <button type="button" class="fc-receta-chip" data-fc-sumar-campo="archivo_url:https://">${IC.mas} Enlace</button>
        <button type="button" class="fc-receta-chip" data-fc="nuevo-campo-vacio">${IC.mas} Otro dato</button>
      </div>
    </div>`;
  } else if (n.tipo === 'condicion_if' || n.tipo === 'condicion_switch') {
    const esSwitch = n.tipo === 'condicion_switch';
    const reglas = Array.isArray(cfg.reglas) ? cfg.reglas : [];
    const opcionesRutas = [
      ...camposDisp.map((c) => ({ ruta: c.rutaRegla, etiqueta: `${c.etiqueta} (${c.clave})` })),
      { ruta: 'ok', etiqueta: 'Si el paso anterior salió bien (ok)' },
    ];
    cuerpo = `<div class="fc-bloque-guia">
      <div class="fc-guia-tit">${IC.condicion}<span>${esSwitch ? '¿Cómo clasificar en distintos caminos?' : '¿Cuándo debe tomar el camino «Sí»?'}</span></div>
      ${!esSwitch && reglas.length > 1 ? radiosCombinadorHtmlV2(cfg) : ''}
      <div class="fl-v2-reglas-lista">
        ${reglas.map((r, idx) => {
          const usaValor = comparacionUsaValorFlujo(r.op);
          return `<div class="fl-v2-regla-card fc-regla-amigable">
            <div class="fl-v2-regla-top">
              ${esSwitch
                ? `<label class="fc-inline-lbl">Camino:<input class="campo" data-v2-regla="${idx}:puerto" value="${esc(r.puerto || `caso_${idx + 1}`)}" placeholder="urgente" spellcheck="false"></label>`
                : `<span class="fl-v2-regla-num">Condición ${idx + 1}</span>`}
              ${reglas.length > 1 ? `<button type="button" class="icono" data-fl-v2="quitar-regla" data-idx="${idx}" aria-label="Quitar ${esSwitch ? 'el camino' : 'la condición'} ${idx + 1}" title="Quitar">${IC.basura}</button>` : ''}
            </div>
            <label>Si el dato
              <input class="campo fc-ruta-autocompletable" data-v2-regla="${idx}:ruta" value="${esc(r.ruta || '')}" placeholder="Elige abajo o escribe un campo…" spellcheck="false" autocomplete="off">
            </label>
            <div class="fc-chips-mini">
              ${opcionesRutas.slice(0, 5).map((op) => `<button type="button" class="fc-chip-campo${r.ruta === op.ruta ? ' on' : ''}" data-fc-set-ruta="${idx}:${esc(op.ruta)}">${esc(op.etiqueta.split(' (')[0])}</button>`).join('')}
            </div>
            <div class="fila2">
              ${campoSelectorInspectorHtml('Condición', 'data-v2-regla', `${idx}:op`, r.op, OPERADORES_AMIGABLES)}
              ${usaValor ? `<label>Valor esperado
                <input class="campo" data-v2-regla="${idx}:valor" value="${esc(r.valor ?? '')}" placeholder="Ej. alta">
              </label>` : ''}
            </div>
          </div>`;
        }).join('')}
        <button type="button" class="boton" data-fl-v2="agregar-regla">${IC.mas} ${esSwitch ? 'Agregar otro camino' : 'Agregar otra condición'}</button>
      </div>
    </div>`;
  } else if (n.tipo === 'verificar_proyecto') {
    cuerpo = `<div class="fc-bloque-guia">
      <div class="fc-guia-tit">${IC.check}<span>¿Qué pruebas debe correr?</span></div>
      ${configuracionVerificarProyectoHtml(cfg)}
      <small class="fc-ayuda">Las rápidas sólo están disponibles si el proyecto las ofrece.</small>
    </div>`;
  } else if (n.tipo === 'codigo_python' || n.tipo === 'codigo_rust') {
    const recetas = RECETAS_TRANSFORMACION[n.tipo] || [];
    cuerpo = `<div class="fc-bloque-guia">
      <div class="fc-guia-tit">${IC.codigo}<span>Elige una transformación lista</span></div>
      <div class="fc-recetas-tarjetas" role="radiogroup" aria-label="Transformaciones listas">
        ${recetas.map((rc) => {
          const activa = String(cfg.codigo || '').trim() === rc.codigo.trim();
          return `<button type="button" class="fc-receta-card${activa ? ' on' : ''}" role="radio" aria-checked="${activa}" data-fc-receta-cod="${esc(rc.id)}">
            <div class="fc-rc-top"><b>${esc(rc.titulo)}</b>${activa ? `<span class="chip bien">Activa</span>` : ''}</div>
            <small>${esc(rc.desc)}</small>
          </button>`;
        }).join('')}
      </div>
      <small class="fc-ayuda">¿Quieres escribir o ajustar código personalizado? Cambia arriba a la pestaña <b>Avanzado</b>.</small>
    </div>`;
  } else if (n.tipo === 'output_respuesta') {
    const esAuto = cfg.modoCuerpo !== 'plantilla';
    cuerpo = `<div class="fc-bloque-guia">
      <div class="fc-guia-tit">${IC.salidaHttp}<span>¿Qué resultado debe entregar el flujo?</span></div>
      <div class="fc-opciones-2" role="radiogroup" aria-label="Resultado que entrega el flujo">
        <button type="button" class="fc-op-card${esAuto ? ' on' : ''}" role="radio" aria-checked="${esAuto}" tabindex="${esAuto ? 0 : -1}" data-fc-modo-salida="auto">
          <b>Automático</b><small>Entrega tal cual la respuesta del último paso</small>
        </button>
        <button type="button" class="fc-op-card${!esAuto ? ' on' : ''}" role="radio" aria-checked="${!esAuto}" tabindex="${!esAuto ? 0 : -1}" data-fc-modo-salida="plantilla">
          <b>Personalizado</b><small>Combina texto y datos de varios pasos</small>
        </button>
      </div>
      ${!esAuto ? `<label>Mensaje o plantilla de entrega
        <textarea class="campo fc-autocompletable fl-area-alta" id="fc-salida-plantilla" data-v2-cfg="plantilla" placeholder="Escribe la respuesta final e inserta datos con los botones de abajo…">${esc(cfg.plantilla || '')}</textarea>
      </label>
      ${barraFichasDatosHtml(f, n, '#fc-salida-plantilla')}` : ''}
      ${campoRadiosFlujoHtml('Cómo se reporta el resultado', radiosFlujoHtml('cfg', 'status', String(Number(cfg.status || 200)), [
        ['200', 'Completado', 'Todo salió bien', 'Código HTTP 200'],
        ['201', 'Creado', 'Se registró algo nuevo', 'Código HTTP 201'],
        ['400', 'Datos inválidos', 'Faltó información', 'Código HTTP 400'],
      ], { etiqueta: 'Cómo se reporta el resultado', clase: 'fc-opciones-3' }))}
    </div>`;
  }

  return `${cabeceraInspectorFlujoHtml(n, spec, spec.subtitulo)}
    <div id="fl-inspector-panel" role="tabpanel" aria-labelledby="fc-modo-guiado" class="fl-inspector-panel">
    <label>Nombre fácil de identificar
      <input class="campo" data-nodo-campo="nombre" value="${esc(n.nombre)}">
    </label>
    ${cuerpo}
    ${bloqueConexionesSalidaInspectorHtml(f, n, true)}
    ${pieInspectorFlujoHtml(f, true)}
    </div>`;
}

function cerrarAutocompletadoFlujo() {
  FC_ESTADO.ac = null;
  document.getElementById('fc-ac-pop')?.remove();
}

function insertarTextoEnCampoControlado(el, texto, rangoIni = null, rangoFin = null) {
  if (!el) return;
  const val = el.value || '';
  const ini = rangoIni != null ? rangoIni : (el.selectionStart ?? val.length);
  const fin = rangoFin != null ? rangoFin : (el.selectionEnd ?? ini);
  el.value = val.slice(0, ini) + texto + val.slice(fin);
  const pos = ini + texto.length;
  el.focus();
  try { el.setSelectionRange(pos, pos); } catch (_) {}
  el.dispatchEvent(new Event('change', { bubbles: true }));
}

function mostrarAutocompletadoFlujo(inputEl, items, { modo = 'token', rangoIni = 0, rangoFin = 0 } = {}) {
  if (!inputEl || !items.length) return cerrarAutocompletadoFlujo();
  FC_ESTADO.ac = { inputEl, items, idx: 0, modo, rangoIni, rangoFin };
  let pop = document.getElementById('fc-ac-pop');
  if (!pop) {
    pop = document.createElement('div');
    pop.id = 'fc-ac-pop';
    pop.className = 'fc-ac-pop';
    document.body.appendChild(pop);
    pop.addEventListener('mousedown', (ev) => {
      const op = ev.target.closest('[data-fc-ac-idx]');
      if (!op || !FC_ESTADO.ac) return;
      ev.preventDefault();
      aplicarSeleccionAutocompletado(+op.dataset.fcAcIdx);
    });
  }
  pintarOpcionesAutocompletado();
  const r = inputEl.getBoundingClientRect();
  const z = typeof zoomActual === 'function' ? zoomActual() : 1;
  const top = Math.min((innerHeight / z) - 210, (r.bottom / z) + 4);
  const left = Math.max(10, Math.min((innerWidth / z) - 290, r.left / z));
  pop.style.top = `${Math.max(10, top)}px`;
  pop.style.left = `${left}px`;
  pop.style.width = `${Math.min(310, Math.max(240, r.width / z))}px`;
}

function pintarOpcionesAutocompletado() {
  const pop = document.getElementById('fc-ac-pop');
  const ac = FC_ESTADO.ac;
  if (!pop || !ac) return;
  pop.innerHTML = `<div class="fc-ac-hdr">Datos disponibles del flujo</div>` + ac.items.map((it, i) => {
    const valorMuestra = ac.modo === 'ruta' ? it.rutaRegla : it.token;
    return `<button type="button" class="fc-ac-item${i === ac.idx ? ' on' : ''}" data-fc-ac-idx="${i}">
      <div class="fc-ac-main"><b>${esc(it.etiqueta)}</b><small>${esc(it.detalle || it.origen || '')}</small></div>
      <code>${esc(valorMuestra)}</code>
    </button>`;
  }).join('');
}

function aplicarSeleccionAutocompletado(idx) {
  const ac = FC_ESTADO.ac;
  if (!ac || !ac.items[idx]) return cerrarAutocompletadoFlujo();
  const it = ac.items[idx];
  const valInsertar = ac.modo === 'ruta' ? it.rutaRegla : it.token;
  if (ac.modo === 'ruta') {
    ac.inputEl.value = valInsertar;
    ac.inputEl.dispatchEvent(new Event('change', { bubbles: true }));
  } else {
    insertarTextoEnCampoControlado(ac.inputEl, valInsertar, ac.rangoIni, ac.rangoFin);
  }
  cerrarAutocompletadoFlujo();
}

function evaluarDisparoAutocompletado(el) {
  const f = typeof flujoDe === 'function' ? flujoDe(FL?.sel) : null;
  const n = f?.nodos?.find((o) => o.id === FL?.nodoSel);
  if (!f || !n || !el) return cerrarAutocompletadoFlujo();
  const todos = catalogoVariablesFlujo(f, n);

  if (el.classList.contains('fc-ruta-autocompletable')) {
    const q = (el.value || '').trim().toLowerCase();
    const filtrados = todos.filter((it) => !q || `${it.etiqueta} ${it.rutaRegla}`.toLowerCase().includes(q));
    return mostrarAutocompletadoFlujo(el, filtrados.slice(0, 8), { modo: 'ruta' });
  }

  if (!el.classList.contains('fc-autocompletable') && !el.dataset.nodoCampo && !el.dataset.v2Cfg) {
    return cerrarAutocompletadoFlujo();
  }
  const pos = el.selectionStart ?? (el.value || '').length;
  const antes = (el.value || '').slice(0, pos);
  const mAt = /(?:^|\s)@([\w.-]*)$/.exec(antes);
  const mBr = /\{\{?\s*([\w$.-]*)$/.exec(antes);
  const hit = mAt || mBr;
  if (!hit) return cerrarAutocompletadoFlujo();
  const q = (hit[1] || '').toLowerCase();
  const inicioToken = mAt ? (pos - hit[1].length - 1) : (pos - hit[0].length);
  const filtrados = todos.filter((it) => !q || `${it.etiqueta} ${it.token} ${it.detalle}`.toLowerCase().includes(q));
  mostrarAutocompletadoFlujo(el, filtrados.slice(0, 8), { modo: 'token', rangoIni: inicioToken, rangoFin: pos });
}

document.addEventListener('DOMContentLoaded', () => {
  const vf = document.getElementById('vista-flujos');
  if (!vf) return;

  vf.addEventListener('click', (e) => {
    const f = typeof flujoDe === 'function' ? flujoDe(FL?.sel) : null;
    const n = f?.nodos?.find((o) => o.id === FL?.nodoSel);

    if (e.target.closest('[data-fc-cerrar-al-agregar]')) {
      FC_ESTADO.catalogoAbierto = false;
      FC_ESTADO.busquedaCatalogo = '';
    }

    const modoBtn = e.target.closest('[data-fc-modo]');
    if (modoBtn) {
      if (FC_ESTADO.modoInspector === modoBtn.dataset.fcModo) return;
      modoBtn.focus({ preventScroll: true });
      FC_ESTADO.modoInspector = modoBtn.dataset.fcModo;
      cerrarAutocompletadoFlujo();
      pintarFlujos(f?.id);
      return;
    }

    const catBtn = e.target.closest('[data-fc-cat]');
    if (catBtn) {
      if (FC_ESTADO.categoriaCatalogo === catBtn.dataset.fcCat) return;
      catBtn.focus({ preventScroll: true });
      FC_ESTADO.categoriaCatalogo = catBtn.dataset.fcCat;
      pintarFlujos(f?.id);
      return;
    }

    const insBtn = e.target.closest('[data-fc-insertar]');
    if (insBtn) {
      const dest = vf.querySelector(insBtn.dataset.fcDestino);
      if (dest) insertarTextoEnCampoControlado(dest, insBtn.dataset.fcInsertar);
      return;
    }

    const plPrompt = e.target.closest('[data-fc-plantilla-prompt]');
    if (plPrompt && f && n) {
      n.prompt = plPrompt.dataset.fcPlantillaPrompt;
      (n._editadoUsuario ||= {}).prompt = true;
      guardarFlujo(f);
      pintarFlujos(f.id);
      return;
    }

    const nivBtn = e.target.closest('[data-fc-nivel-ia]');
    if (nivBtn && f && n) {
      n.esfuerzo = nivBtn.dataset.fcNivelIa;
      (n._editadoUsuario ||= {}).esfuerzo = true;
      guardarFlujo(f);
      pintarFlujos(f.id);
      return;
    }

    const setRuta = e.target.closest('[data-fc-set-ruta]');
    if (setRuta && f && n) {
      const sep = setRuta.dataset.fcSetRuta.indexOf(':');
      const idx = parseInt(setRuta.dataset.fcSetRuta.slice(0, sep), 10);
      const ruta = setRuta.dataset.fcSetRuta.slice(sep + 1);
      const cfg = asegurarCfgNodoDeterminista(n);
      if (!isNaN(idx) && cfg?.reglas?.[idx]) {
        cfg.reglas[idx].ruta = ruta;
        guardarFlujo(f);
        pintarFlujos(f.id);
      }
      return;
    }

    const recCod = e.target.closest('[data-fc-receta-cod]');
    if (recCod && f && n) {
      const hit = (RECETAS_TRANSFORMACION[n.tipo] || []).find((r) => r.id === recCod.dataset.fcRecetaCod);
      const cfg = asegurarCfgNodoDeterminista(n);
      if (hit && cfg) {
        cfg.codigo = hit.codigo;
        guardarFlujo(f);
        tostada(`Receta «${hit.titulo}» aplicada`, 1800);
        pintarFlujos(f.id);
      }
      return;
    }

    const modoSal = e.target.closest('[data-fc-modo-salida]');
    if (modoSal && f && n) {
      const cfg = asegurarCfgNodoDeterminista(n);
      if (cfg) {
        cfg.modoCuerpo = modoSal.dataset.fcModoSalida === 'plantilla' ? 'plantilla' : 'auto';
        guardarFlujo(f);
        pintarFlujos(f.id);
      }
      return;
    }

    const sumCampo = e.target.closest('[data-fc-sumar-campo]');
    if (sumCampo && f && n) {
      const cfg = asegurarCfgNodoDeterminista(n);
      if (cfg) {
        const sep = sumCampo.dataset.fcSumarCampo.indexOf(':');
        const k = sumCampo.dataset.fcSumarCampo.slice(0, sep);
        const v = sumCampo.dataset.fcSumarCampo.slice(sep + 1);
        const pares = paresCamposEntradaEditable(cfg);
        if (!pares.some((p) => p.clave === k)) pares.push({ clave: k, valor: v });
        guardarParesCamposEnJson(cfg, pares);
        guardarFlujo(f);
        pintarFlujos(f.id);
      }
      return;
    }

    const acc = e.target.closest('[data-fc]')?.dataset.fc;
    if (!acc) return;
    if (acc === 'toggle-catalogo') {
      if (FC_ESTADO.catalogoAbierto) return cerrarCatalogoConstructor(f);
      FC_ESTADO.catalogoAbierto = true;
      pintarFlujos(f?.id);
      requestAnimationFrame(() => document.getElementById('fc-input-catalogo')?.focus());
    } else if (acc === 'cerrar-catalogo') {
      cerrarCatalogoConstructor(f);
    } else if (acc === 'limpiar-busqueda') {
      FC_ESTADO.busquedaCatalogo = '';
      FC_ESTADO.categoriaCatalogo = 'todas';
      pintarFlujos(f?.id);
      requestAnimationFrame(() => document.getElementById('fc-input-catalogo')?.focus());
    } else if (acc === 'nuevo-campo-vacio' && f && n) {
      const cfg = asegurarCfgNodoDeterminista(n);
      if (cfg) {
        const pares = paresCamposEntradaEditable(cfg);
        pares.push({ clave: `dato_${pares.length + 1}`, valor: '' });
        guardarParesCamposEnJson(cfg, pares);
        guardarFlujo(f);
        pintarFlujos(f.id);
      }
    } else if (acc === 'quitar-campo-in' && f && n) {
      const cfg = asegurarCfgNodoDeterminista(n);
      const idx = parseInt(e.target.closest('[data-idx]')?.dataset.idx || '', 10);
      if (cfg && !isNaN(idx)) {
        const pares = paresCamposEntradaEditable(cfg);
        if (pares.length > 1) {
          pares.splice(idx, 1);
          guardarParesCamposEnJson(cfg, pares);
          guardarFlujo(f);
          pintarFlujos(f.id);
        }
      }
    }
  });

  vf.addEventListener('input', (e) => {
    const t = e.target;
    if (t?.dataset?.fcBuscar) {
      FC_ESTADO.busquedaCatalogo = t.value || '';
      const f = typeof flujoDe === 'function' ? flujoDe(FL?.sel) : null;
      const pos = t.selectionStart ?? t.value.length;
      pintarFlujos(f?.id);
      requestAnimationFrame(() => {
        const inp = document.getElementById('fc-input-catalogo');
        if (inp) { inp.focus(); try { inp.setSelectionRange(pos, pos); } catch (_) {} }
      });
      return;
    }
    evaluarDisparoAutocompletado(t);
  });

  vf.addEventListener('focusin', (e) => {
    if (e.target?.classList?.contains('fc-ruta-autocompletable')) {
      evaluarDisparoAutocompletado(e.target);
    }
  });

  vf.addEventListener('change', (e) => {
    const t = e.target;
    if (!t?.dataset?.fcParIn) return;
    const f = typeof flujoDe === 'function' ? flujoDe(FL?.sel) : null;
    const n = f?.nodos?.find((o) => o.id === FL?.nodoSel);
    if (!f || !n) return;
    const cfg = asegurarCfgNodoDeterminista(n);
    if (!cfg) return;
    const [idxStr, campo] = t.dataset.fcParIn.split(':');
    const idx = parseInt(idxStr, 10);
    const pares = paresCamposEntradaEditable(cfg);
    if (!isNaN(idx) && pares[idx]) {
      pares[idx][campo] = t.value;
      guardarParesCamposEnJson(cfg, pares);
      guardarFlujo(f);
      pintarFlujos(f.id);
    }
  });

  vf.addEventListener('keydown', e => {
    const tab = e.target.closest('[data-fc-cat], [data-fc-modo]');
    if (!tab) return;
    const tabs = [...tab.closest('[role="tablist"]').querySelectorAll('[role="tab"]')];
    const i = tabs.indexOf(tab);
    const destino = { ArrowLeft: (i + tabs.length - 1) % tabs.length, ArrowRight: (i + 1) % tabs.length,
      Home: 0, End: tabs.length - 1 }[e.key];
    if (destino === undefined) return;
    e.preventDefault();
    tabs[destino].click();
  });

  document.addEventListener('keydown', (e) => {
    if (FC_ESTADO.ac) {
      if (e.key === 'ArrowDown') {
        e.preventDefault();
        FC_ESTADO.ac.idx = (FC_ESTADO.ac.idx + 1) % FC_ESTADO.ac.items.length;
        pintarOpcionesAutocompletado();
        return;
      }
      if (e.key === 'ArrowUp') {
        e.preventDefault();
        FC_ESTADO.ac.idx = (FC_ESTADO.ac.idx - 1 + FC_ESTADO.ac.items.length) % FC_ESTADO.ac.items.length;
        pintarOpcionesAutocompletado();
        return;
      }
      if (e.key === 'Enter' || e.key === 'Tab') {
        e.preventDefault();
        aplicarSeleccionAutocompletado(FC_ESTADO.ac.idx);
        return;
      }
      if (e.key === 'Escape') {
        e.preventDefault();
        cerrarAutocompletadoFlujo();
        return;
      }
    }
    if (e.key === 'Escape' && FC_ESTADO.catalogoAbierto && E.vista?.tipo === 'flujos') {
      e.preventDefault();
      cerrarCatalogoConstructor(flujoDe(FL.sel));
      return;
    }
    if ((e.key === 'n' || e.key === 'N') && !e.metaKey && !e.ctrlKey && !e.altKey
        && E.vista?.tipo === 'flujos' && !$('#menu:not(.oculto)')
        && !e.target?.closest?.('input, textarea, select, [contenteditable]')) {
      const f = typeof flujoDe === 'function' ? flujoDe(FL?.sel) : null;
      if (f && typeof modoFlujo === 'function' && modoFlujo(f) === 'diseno') {
        e.preventDefault();
        FC_ESTADO.catalogoAbierto = !FC_ESTADO.catalogoAbierto;
        pintarFlujos(f.id);
        if (FC_ESTADO.catalogoAbierto) requestAnimationFrame(() => document.getElementById('fc-input-catalogo')?.focus());
      }
    }
  }, true);

  document.addEventListener('mousedown', (e) => {
    if (FC_ESTADO.ac && !e.target.closest('#fc-ac-pop') && e.target !== FC_ESTADO.ac.inputEl) {
      cerrarAutocompletadoFlujo();
    }
    if (FC_ESTADO.catalogoAbierto && !e.target.closest('.fc-dock-wrap')) {
      FC_ESTADO.catalogoAbierto = false;
      const f = typeof flujoDe === 'function' ? flujoDe(FL?.sel) : null;
      if (f && E.vista?.tipo === 'flujos' && modoFlujo(f) === 'diseno') pintarFlujos(f.id);
    }
  });
});
