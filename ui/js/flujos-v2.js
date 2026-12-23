/* Pasos deterministas, webhooks y túnel. */

const NODOS_DETERMINISTAS = {
  input_webhook: {
    icono: IC.webhook,
    color: 'var(--bien)',
    nombre: 'Entrada',
    subtitulo: 'Recibe los datos que inician el flujo',
    tieneEntrada: false,
    cfgDef: () => ({
      ejemploJson: '{\n  "evento": "consulta",\n  "prioridad": "alta",\n  "mensaje": "Verifica el estado general del proyecto"\n}',
    }),
  },
  condicion_if: {
    icono: IC.condicion,
    color: 'var(--aviso)',
    nombre: 'Decisión Sí / No',
    subtitulo: 'Elige un camino según una condición',
    tieneEntrada: true,
    cfgDef: () => ({
      combinador: 'and',
      reglas: [{ ruta: 'body.mensaje', op: 'not_empty', valor: '' }],
    }),
  },
  condicion_switch: {
    icono: IC.condicion,
    color: 'color-mix(in srgb, var(--acento) 60%, var(--mal))',
    nombre: 'Clasificador',
    subtitulo: 'Reparte entre varios caminos',
    tieneEntrada: true,
    cfgDef: () => ({
      reglas: [
        { puerto: 'urgente', ruta: 'body.prioridad', op: '==', valor: 'alta' },
        { puerto: 'normal', ruta: 'body.prioridad', op: '==', valor: 'normal' },
      ],
    }),
  },
  codigo_python: {
    icono: IC.codigo,
    color: 'color-mix(in srgb, var(--acento) 72%, var(--texto))',
    nombre: 'Código Python',
    subtitulo: 'Transforma los datos con Python',
    tieneEntrada: true,
    cfgDef: () => ({
      timeoutMs: 10000,
      codigo: '# `datos` contiene el JSON recibido del nodo anterior.\n# Asigna el valor o diccionario de salida a `resultado`.\ncuerpo = datos.get("body", datos) if isinstance(datos, dict) else datos\nresultado = {\n    "ok": True,\n    "datos": cuerpo,\n}',
    }),
  },
  codigo_rust: {
    icono: IC.codigo,
    color: 'color-mix(in srgb, var(--aviso) 60%, var(--mal))',
    nombre: 'Código Rust',
    subtitulo: 'Transforma los datos con Rust',
    tieneEntrada: true,
    cfgDef: () => ({
      timeoutMs: 5000,
      codigo: '// Compilado una sola vez con `rustc -O` y cacheado por SHA-256 (< 2 ms).\nfn transformar(entrada: &str) -> String {\n    let limpio = entrada.trim();\n    format!("{{\\"ok\\":true,\\"bytes\\":{},\\"payload\\":{}}}", entrada.len(), if limpio.is_empty() { "null" } else { limpio })\n}',
    }),
  },
  verificar_proyecto: {
    icono: IC.codigo,
    color: 'color-mix(in srgb, var(--bien) 70%, var(--acento))',
    nombre: 'Verificar proyecto',
    subtitulo: 'Comprueba sólo el commit HEAD',
    tieneEntrada: true,
    cfgDef: () => ({ rapido: false, timeoutMs: 900000 }),
  },
  output_respuesta: {
    icono: IC.salidaHttp,
    color: 'color-mix(in srgb, var(--bien) 55%, var(--acento))',
    nombre: 'Resultado',
    subtitulo: 'Entrega la respuesta final',
    tieneEntrada: true,
    cfgDef: () => ({
      status: 200,
      modoCuerpo: 'auto',
      plantilla: '{\n  "ok": true,\n  "resultado": {{ $prev | json }}\n}',
      headersJson: '{\n  "Content-Type": "application/json; charset=utf-8"\n}',
    }),
  },
};

const ROL_BASE_DETERMINISTA = {
  input_webhook: 'input-webhook',
  condicion_if: 'condicion-if',
  condicion_switch: 'switch',
  codigo_python: 'codigo-python',
  codigo_rust: 'codigo-rust',
  verificar_proyecto: 'verificar-proyecto',
  output_respuesta: 'output-respuesta',
};

const OPERADORES_CONDICION_V2 = [
  ['==', 'igual a (==)'],
  ['!=', 'distinto de (!=)'],
  ['contains', 'contiene'],
  ['not_contains', 'no contiene'],
  ['starts_with', 'empieza con'],
  ['ends_with', 'termina con'],
  ['>', 'mayor que (>)'],
  ['>=', 'mayor o igual (>=)'],
  ['<', 'menor que (<)'],
  ['<=', 'menor o igual (<=)'],
  ['exists', 'existe (no nulo)'],
  ['not_exists', 'no existe / nulo'],
  ['not_empty', 'no está vacío'],
  ['empty', 'está vacío'],
  ['is_true', 'es verdadero'],
  ['is_false', 'es falso'],
];

const MAX_PASOS_DAG = 128;
const MAX_LOGS_FLUJO_V2 = 60;

const FL_V2 = {
  estados: {},
  logs: {},
  logAbierto: {},
  borradorPrueba: {},
  probando: {},
  publicando: {},
  detenciones: new Map(),
  revisionesEstado: new Map(),
  errorFirma: {},
  firma: null,
  nodosCorriendo: new Set(),
  ultimoEstadoNodo: new Map(),
  seqRun: 1000,
};

function esNodoDeterminista(n) {
  return !!(n && NODOS_DETERMINISTAS[n.tipo]);
}

function metaNodoV2(n) {
  if (!n) return null;
  if (NODOS_DETERMINISTAS[n.tipo]) return NODOS_DETERMINISTAS[n.tipo];
  return ROLES[n.tipo] || ROLES.personalizado;
}

function esFlujoPipelineV2(f) {
  if (!f) return false;
  if (Array.isArray(f.conexiones) && f.conexiones.length > 0) return true;
  return (f.nodos || []).some((n) => esNodoDeterminista(n));
}

function asegurarCfgNodoDeterminista(n) {
  if (!esNodoDeterminista(n)) return null;
  const spec = NODOS_DETERMINISTAS[n.tipo];
  if (!n.cfg || typeof n.cfg !== 'object') {
    n.cfg = spec.cfgDef();
  } else {
    const def = spec.cfgDef();
    for (const [k, v] of Object.entries(def)) {
      if (n.cfg[k] === undefined) n.cfg[k] = v;
    }
  }
  if ((n.tipo === 'condicion_if' || n.tipo === 'condicion_switch') && !Array.isArray(n.cfg.reglas)) {
    n.cfg.reglas = spec.cfgDef().reglas;
  }
  return n.cfg;
}

const PLAZOS_PUBLICACION = new Map([
  ['1h', '1 hora'], ['6h', '6 horas'], ['12h', '12 horas'], ['24h', '24 horas'],
  ['1sem', '1 semana'], ['1mes', '1 mes'], ['6meses', '6 meses'], ['1a', '1 año'],
]);

function fechaApagado(ms) {
  return new Date(ms).toLocaleString('es-MX', { dateStyle: 'medium', timeStyle: 'short' });
}

function campoApagadoPublicacion(nombre, plazo = '1h', vence = null) {
  const radios = [...PLAZOS_PUBLICACION].map(([valor, texto]) =>
    `<label><input type="radio" name="${esc(nombre)}" value="${valor}"${nombre === 'ep-plazo' ? ' data-v2-ep="plazo"' : ''}${valor === plazo ? ' checked' : ''}><span>${texto}</span></label>`).join('');
  const ayuda = vence ? 'Se cerrará el ' + fechaApagado(vence) + '. Cambiar el plazo inicia una cuenta nueva.'
    : nombre === 'ep-plazo' ? 'Se cuenta desde la publicación. Reiniciar Indeev no amplía el plazo.'
      : 'Desde que se enciende la sala. Si se alcanza antes el límite de inactividad, se cerrará antes.';
  return `<fieldset class="plazo-publicacion"><legend>Apagado automático</legend><div>${radios}</div><small>${esc(ayuda)}</small></fieldset>`;
}

function asegurarCfgEndpointFlujo(f) {
  if (!f) return null;
  const def = {
    plazo: '1h',
    modoTunel: 'local',
    metodos: ['POST'],
    permitirLan: false,
    maxRpm: 30,
    maxConcurrencia: 4,
    timeoutSeg: 180,
    techoPermisoHttp: 'plan',
    usarHmacPrueba: false,
  };
  if (!f.endpoint || typeof f.endpoint !== 'object') {
    f.endpoint = { ...def };
  } else {
    for (const [k, v] of Object.entries(def)) {
      if (f.endpoint[k] === undefined) f.endpoint[k] = v;
    }
  }
  return f.endpoint;
}

const NOMBRE_TUNEL = { auto: 'Auto', cloudflared: 'Cloudflare', tailscale: 'Tailscale' };
const AYUDA_TUNEL = new Map([
  ['local', 'Sin túnel. El servicio escucha en este Mac. Si permites peticiones por LAN, también escucha en tu red local.'],
  ['auto', 'Intenta abrir un túnel público con Cloudflare. Si falla, busca una configuración existente de Tailscale para esta publicación. Si no la encuentra, sigue sin túnel.'],
  ['cloudflared', 'La app intenta abrir una dirección HTTPS pública con Cloudflare.'],
  ['tailscale', 'La app sólo detecta una ruta de Tailscale Serve o Funnel ya configurada para esta publicación.'],
]);

const modoTunelEfectivo = (ep) => (ep?.modoTunelElegido === true && ep.modoTunel) || 'local';

async function elegirTunelEndpointV2(f, modo) {
  const ep = asegurarCfgEndpointFlujo(f);
  ep.modoTunel = modo;
  ep.modoTunelElegido = true;
  guardarFlujo(f);
  if (FL_V2.estados[f.id]?.activo) await publicarEndpointFlujoV2(f);
  else pintarFlujos(f.id);
}

function nodoDeterministaNuevo(tipo, x, y, extra = {}) {
  const spec = NODOS_DETERMINISTAS[tipo] || NODOS_DETERMINISTAS.condicion_if;
  const cfgBase = spec.cfgDef();
  const cfgExtra = extra.cfg && typeof extra.cfg === 'object' ? { ...cfgBase, ...extra.cfg } : cfgBase;
  return {
    id: nuevoId(),
    tipo,
    rol: slug(extra.rol || extra.nombre || ROL_BASE_DETERMINISTA[tipo] || spec.nombre),
    nombre: extra.nombre || spec.nombre,
    x,
    y,
    cfg: cfgExtra,
  };
}

function nodoTienePuertoEntrada(n) {
  if (!n) return false;
  if (NODOS_DETERMINISTAS[n.tipo]) return NODOS_DETERMINISTAS[n.tipo].tieneEntrada !== false;
  return true;
}

function puertosSalidaNodo(n) {
  if (!n) return [];
  if (n.tipo === 'output_respuesta') return [];
  if (n.tipo === 'condicion_if') return ['true', 'false'];
  if (n.tipo === 'verificar_proyecto') return ['aprobado', 'rechazado', 'error'];
  if (n.tipo === 'condicion_switch') {
    asegurarCfgNodoDeterminista(n);
    const vistos = new Set();
    const out = [];
    for (const [idx, r] of (n.cfg.reglas || []).entries()) {
      const p = slug(r.puerto || `caso_${idx + 1}`).replace(/-/g, '_');
      if (p && p !== 'default' && !vistos.has(p)) {
        vistos.add(p);
        out.push(p);
      }
    }
    out.push('default');
    return out;
  }
  return ['out'];
}

function conexionesValidasFlujo(f) {
  if (!f || !Array.isArray(f.conexiones)) return [];
  const porId = new Map((f.nodos || []).map((n) => [n.id, n]));
  return f.conexiones.filter((c) => {
    if (!c || !porId.has(c.de) || !porId.has(c.a) || c.de === c.a) return false;
    const nDe = porId.get(c.de);
    const nA = porId.get(c.a);
    if (!nodoTienePuertoEntrada(nA)) return false;
    const puertos = puertosSalidaNodo(nDe);
    return puertos.includes(c.puerto || 'out');
  });
}

function creariaCicloDag(f, deId, aId, ignorarConexionId = null) {
  if (deId === aId) return true;
  const conns = conexionesValidasFlujo(f).filter((c) => c.id !== ignorarConexionId && !(c.de === deId && c.a === aId));
  const ady = new Map();
  for (const c of conns) {
    if (!ady.has(c.de)) ady.set(c.de, []);
    ady.get(c.de).push(c.a);
  }
  const cola = [aId];
  const vistos = new Set([aId]);
  while (cola.length) {
    const act = cola.shift();
    if (act === deId) return true;
    for (const sig of ady.get(act) || []) {
      if (!vistos.has(sig)) {
        vistos.add(sig);
        cola.push(sig);
      }
    }
  }
  return false;
}

function conectarNodosFlujo(f, deId, puertoRaw, aId) {
  if (!f || !deId) return false;
  const nDe = f.nodos.find((n) => n.id === deId);
  if (!nDe) return false;
  const puertos = puertosSalidaNodo(nDe);
  const puerto = puertos.includes(puertoRaw) ? puertoRaw : (puertos[0] || 'out');
  f.conexiones = conexionesValidasFlujo(f);

  if (!aId) {
    f.conexiones = f.conexiones.filter((c) => !(c.de === deId && c.puerto === puerto));
    guardarFlujo(f);
    return true;
  }

  const nA = f.nodos.find((n) => n.id === aId);
  if (!nA || !nodoTienePuertoEntrada(nA)) {
    tostada('El nodo destino no admite conexiones de entrada');
    return false;
  }
  const existenteMismoPuerto = f.conexiones.find((c) => c.de === deId && c.puerto === puerto);
  if (creariaCicloDag(f, deId, aId, existenteMismoPuerto?.id || null)) {
    tostada('Conexión bloqueada: crearía un ciclo en el pipeline');
    return false;
  }
  f.conexiones = f.conexiones.filter((c) => !(c.de === deId && c.puerto === puerto));
  const nueva = { id: nuevoId(), de: deId, puerto, a: aId };
  f.conexiones.push(nueva);
  FL._aristaRecien = nueva.id;
  setTimeout(() => { if (FL._aristaRecien === nueva.id) FL._aristaRecien = null; }, 900);
  guardarFlujo(f);
  return true;
}

function desconectarAristaFlujo(f, conexionId) {
  if (!f || !Array.isArray(f.conexiones)) return;
  f.conexiones = f.conexiones.filter((c) => c.id !== conexionId);
  guardarFlujo(f);
}

function leerRutaObjeto(raiz, rutaRaw) {
  if (raiz == null) return undefined;
  const limpia = String(rutaRaw || '').trim().replace(/^\$\.?/, '');
  if (!limpia) return raiz;
  let act = raiz;
  for (const seg of limpia.split('.')) {
    const s = seg.trim();
    if (!s) continue;
    if (s === '__proto__' || s === 'constructor' || s === 'prototype') return undefined;
    if (act != null && typeof act === 'object' && Object.prototype.hasOwnProperty.call(act, s)) {
      act = act[s];
    } else {
      return undefined;
    }
  }
  return act;
}

function evaluarExpresionPlantillaV2(exprRaw, ctx) {
  const partes = String(exprRaw || '').split('|');
  const ruta = partes[0].trim();
  const filtro = (partes[1] || '').trim().toLowerCase();

  let val;
  if (ruta === '$input' || ruta.startsWith('$input.')) {
    val = leerRutaObjeto(ctx.input, ruta.slice(6));
  } else if (ruta === '$prev' || ruta.startsWith('$prev.')) {
    val = leerRutaObjeto(ctx.prev, ruta.slice(5));
  } else if (ruta.startsWith('$nodes.')) {
    const resto = ruta.slice(7);
    const punto = resto.indexOf('.');
    const claveNodo = punto >= 0 ? resto.slice(0, punto) : resto;
    const subRuta = punto >= 0 ? resto.slice(punto + 1) : '';
    const baseNodo = ctx.nodes?.[claveNodo];
    val = leerRutaObjeto(baseNodo, subRuta);
  } else {
    val = leerRutaObjeto(ctx.prev, ruta);
    if (val === undefined) val = leerRutaObjeto(ctx.input, ruta);
  }

  if (filtro === 'json') {
    return JSON.stringify(val === undefined ? null : val);
  }
  if (val === undefined || val === null) return '';
  if (typeof val === 'object') return JSON.stringify(val, null, 2);
  return String(val);
}

function interpolarPlantillaV2(plantilla, ctx, { neutralizarComandos = false } = {}) {
  let tieneTokens = false;
  let texto = String(plantilla || '').replace(/\{\{\s*([^}]+?)\s*\}\}/g, (_, expr) => {
    tieneTokens = true;
    const reemplazo = evaluarExpresionPlantillaV2(expr, ctx);
    return neutralizarComandos && typeof neutralizarSlash === 'function'
      ? neutralizarSlash(reemplazo)
      : reemplazo;
  });
  if (neutralizarComandos && tieneTokens && typeof neutralizarSlash === 'function') {
    texto = neutralizarSlash(texto);
  }
  return { texto, tieneTokens };
}

function serializarValorSeguroPrompt(val, maxChars = 16000) {
  let txt = typeof val === 'string' ? val : JSON.stringify(val ?? null, null, 2);
  if (typeof neutralizarSlash === 'function') txt = neutralizarSlash(txt);
  if (txt.length > maxChars) txt = txt.slice(0, maxChars) + '\n…(truncado)';
  return txt;
}

function normalizarEntradaPipelineV2(f, entradaRaw, { esHttp = false } = {}) {
  if (esHttp && entradaRaw && typeof entradaRaw === 'object') {
    return entradaRaw;
  }
  let body = entradaRaw;
  if (typeof entradaRaw === 'string') {
    const t = entradaRaw.trim();
    if ((t.startsWith('{') && t.endsWith('}')) || (t.startsWith('[') && t.endsWith(']'))) {
      try { body = JSON.parse(t); } catch (_) { body = { mensaje: entradaRaw, texto: entradaRaw }; }
    } else {
      body = { mensaje: entradaRaw, texto: entradaRaw };
    }
  } else if (entradaRaw == null) {
    body = { mensaje: '' };
  }
  const camposRaiz = (body && typeof body === 'object' && !Array.isArray(body)) ? body : { valor: body };
  return {
    method: 'CHAT',
    path: `/flujo/${slugDeFlujo(f)}`,
    query: {},
    headers: {},
    body,
    ...camposRaiz,
  };
}

function extraerSalidaAgenteV2(respTexto) {
  const t = String(respTexto || '').trim();
  const esFallo = /^\[Error\b|^\((?:el turno falló|el chat consultado|la sesión del chat consultado|consulta interrumpida|tiempo de espera agotado|espera de cuota cancelada|ejecución interrumpida)/i.test(t);
  if (esFallo) {
    return { ok: false, error: t, salida: { ok: false, error: t, texto: t } };
  }
  if ((t.startsWith('{') && t.endsWith('}')) || (t.startsWith('[') && t.endsWith(']'))) {
    try {
      return { ok: true, salida: JSON.parse(t) };
    } catch (_) {}
  }
  const mFence = t.match(/```json\s*([\s\S]*?)```/i);
  if (mFence && mFence[1]) {
    try {
      return { ok: true, salida: JSON.parse(mFence[1].trim()) };
    } catch (_) {}
  }
  return { ok: true, salida: { ok: true, texto: t } };
}

function marcarEstadoVisualNodoV2(flujoId, nodoId, estado) {
  const k = `${flujoId}:${nodoId}`;
  if (estado === 'corriendo') {
    FL_V2.nodosCorriendo.add(k);
    FL_V2.ultimoEstadoNodo.delete(k);
  } else {
    FL_V2.nodosCorriendo.delete(k);
    if (estado === 'ok' || estado === 'err') {
      FL_V2.ultimoEstadoNodo.set(k, estado);
      setTimeout(() => {
        if (FL_V2.ultimoEstadoNodo.get(k) === estado) {
          FL_V2.ultimoEstadoNodo.delete(k);
          sincronizarClasesNodoDomV2(flujoId, nodoId);
        }
      }, 4200);
    }
  }
  sincronizarClasesNodoDomV2(flujoId, nodoId);
}

function sincronizarClasesNodoDomV2(flujoId, nodoId) {
  if (E.vista?.tipo !== 'flujos' || FL.sel !== flujoId) return;
  const k = `${flujoId}:${nodoId}`;
  const corriendo = FL_V2.nodosCorriendo.has(k);
  const ult = FL_V2.ultimoEstadoNodo.get(k) || '';
  for (const sel of [`[data-nodo="${nodoId}"]`, `[data-mon-nodo="${nodoId}"]`]) {
    const el = document.querySelector(sel);
    if (!el) continue;
    el.classList.toggle('v2-corriendo', corriendo);
    el.classList.toggle('v2-ok', !corriendo && ult === 'ok');
    el.classList.toggle('v2-err', !corriendo && ult === 'err');
  }
}

async function ejecutarNodoAgenteEnPipelineV2(f, n, ctx, opts = {}) {
  const modoEjecucion = opts.modoAgente === 'persistente' && !opts.forzarModoPlan && !opts.sinBypass ? 'persistente' : 'efimero';
  const interp = interpolarPlantillaV2(n.prompt || '', ctx, { neutralizarComandos: true });
  const bloqueDatos = interp.tieneTokens
    ? interp.texto
    : `${interp.texto ? interp.texto + '\n\n' : ''}[Entrada recibida del paso anterior en el pipeline «${f.nombre}»]\n\`\`\`json\n${serializarValorSeguroPrompt(ctx.prev)}\n\`\`\``;

  const qId = ++seqConsultaExterna;
  const etiquetaOrigen = opts.etiquetaOrigen || 'pipeline-v2';

  return new Promise(async (resolve, reject) => {
    let resuelto = false;
    let destino = null;

    const finalizar = (txt) => {
      if (resuelto) return;
      resuelto = true;
      if (opts.ctrl) opts.ctrl.alAbortar.delete(abortarPaso);
      resolve(txt);
    };

    const qObj = {
      id: qId,
      flujo: f.id,
      de: etiquetaOrigen.slice(0, 64),
      para: n.rol,
      mensaje: bloqueDatos,
      modo_ejecucion: modoEjecucion === 'efimero' ? 'efimero' : 'main',
      profundidadFlujo: opts.profundidadFlujo || 1,
      forzarModoPlan: !!opts.forzarModoPlan,
      sinBypass: !!opts.sinBypass,
      resolver: finalizar,
    };

    const abortarPaso = (motivo = '(ejecución interrumpida)') => {
      if (resuelto) return;
      if (destino) {
        if (destino.consultaActiva?.id === qId) {
          for (const hHijo of E.hilos.values()) {
            if (hHijo.id !== destino.id && hHijo.flujo?.flujo === f.id && hHijo.consultaActiva?.de === n.rol) {
              invoke('hilo_interrumpir', { hilo: hiloIdDeMotor(hHijo) }).catch(() => {});
              if (typeof responderConsulta === 'function') responderConsulta(hHijo, motivo);
            }
          }
          invoke('hilo_interrumpir', { hilo: hiloIdDeMotor(destino) }).catch(() => {});
          if (typeof responderConsulta === 'function') responderConsulta(destino, motivo);
          finalizar(motivo);
          return;
        }
        if (Array.isArray(destino.consultas)) {
          const idx = destino.consultas.findIndex((c) => c.id === qId);
          if (idx >= 0) destino.consultas.splice(idx, 1);
        }
      }
      registrarConsultaFlujo({ ...qObj, respuesta: motivo });
      finalizar(motivo);
    };

    if (opts.ctrl) {
      if (opts.ctrl.abortado) return resolve(opts.ctrl.motivo || '(ejecución interrumpida)');
      opts.ctrl.alAbortar.add(abortarPaso);
    }

    try {
      if (modoEjecucion === 'efimero') {
        destino = await crearSubagenteEfimeroFlujo(f, n, qObj);
        if (destino) {
          destino._invocacionExternaEfimera = true;
          destino._profundidadFlujo = opts.profundidadFlujo || 1;
        }
      } else {
        destino = hiloDeNodo(f, n) || (await desplegarChatDeNodo(f, n));
      }

      if (resuelto || opts.ctrl?.abortado) {
        if (destino?.efimero && typeof responderConsulta === 'function') {
          responderConsulta(destino, opts.ctrl?.motivo || '(ejecución interrumpida)');
        }
        return;
      }
      if (!destino) {
        if (opts.ctrl) opts.ctrl.alAbortar.delete(abortarPaso);
        return reject(new Error(`No se pudo iniciar el nodo de agente «${n.nombre}».`));
      }

      registrarConsultaFlujo({ ...qObj, ...(modoEjecucion === 'efimero' ? { hiloEfimero: destino.id } : {}) });
      (destino.consultas ||= []).push(qObj);
      if (destino.consultas.length === 1 && typeof entregarConsulta === 'function') {
        await entregarConsulta(destino);
      }
    } catch (err) {
      if (opts.ctrl) opts.ctrl.alAbortar.delete(abortarPaso);
      reject(err);
    }
  });
}

function elegirNodoInicialPipelineV2(f, conns) {
  const webhooks = (f.nodos || []).filter((n) => n.tipo === 'input_webhook');
  if (webhooks.length) {
    return webhooks.find((w) => conns.some((c) => c.de === w.id)) || webhooks[0];
  }
  const entrantes = new Set(conns.map((c) => c.a));
  const raicesConSalida = (f.nodos || []).filter((n) => !entrantes.has(n.id) && conns.some((c) => c.de === n.id));
  if (raicesConSalida.length) return raicesConSalida[0];
  const raices = (f.nodos || []).filter((n) => !entrantes.has(n.id));
  return raices[0] || orquestadorDe(f) || f.nodos?.[0] || null;
}

const _timersLogsV2Disco = new Map();
function persistirLogsFlujoV2Disco(flujoId, inmediato = false) {
  if (!flujoId) return;
  clearTimeout(_timersLogsV2Disco.get(flujoId));

  if (typeof NUCLEO !== 'undefined' && NUCLEO.dag) return;
  const escribir = () => {
    _timersLogsV2Disco.delete(flujoId);
    const arr = Array.isArray(FL_V2.logs[flujoId]) ? FL_V2.logs[flujoId].slice(0, MAX_LOGS_FLUJO_V2) : [];
    invoke('flujo_v2_guardar_logs', { flujoId, logs: arr }).catch(() => {});
  };
  if (inmediato) escribir();
  else _timersLogsV2Disco.set(flujoId, setTimeout(escribir, 240));
}

function registrarLogPipelineV2(flujoId, item) {
  if (!FL_V2.logs[flujoId]) FL_V2.logs[flujoId] = [];
  const arr = FL_V2.logs[flujoId];
  const idx = arr.findIndex((x) => x.id === item.id);
  if (idx >= 0) arr[idx] = item;
  else arr.unshift(item);
  if (arr.length > MAX_LOGS_FLUJO_V2) arr.length = MAX_LOGS_FLUJO_V2;
  if (!FL_V2.logAbierto[flujoId]) FL_V2.logAbierto[flujoId] = item.id;
  persistirLogsFlujoV2Disco(flujoId, !item.enCurso);
  refrescarLogsEndpointDomV2(flujoId);
}

async function ejecutarPipelineFlujoV2(f, entradaRaw, opts = {}) {
  if (!f || !Array.isArray(f.nodos) || !f.nodos.length) {
    throw new Error('El flujo no tiene nodos configurados.');
  }
  if (typeof asegurarProveedoresDetectados === 'function') {
    await asegurarProveedoresDetectados();
  }
  const { esHttp = false, origenEtiqueta = 'Prueba', metodo = 'POST', modoAgente = 'efimero', forzarModoPlan = false, sinBypass = false, profundidadFlujo = 1, ctrl = null } = opts;
  if (!ctrl?.abortado) {
    try {
      return await ejecutarDagEnNucleoV2(f, normalizarEntradaPipelineV2(f, entradaRaw, { esHttp }), {
        esHttp, origenEtiqueta, metodo, modoAgente, forzarModoPlan, sinBypass: esHttp || sinBypass, profundidadFlujo, ctrl,
      });
    } catch (e) {
      if (!comandoAusente(e)) throw e;
    }
  }
  return ejecutarPipelineLocalV2(f, entradaRaw, opts);
}

async function ejecutarPipelineLocalV2(f, entradaRaw, {
  esHttp = false,
  origenEtiqueta = 'Prueba',
  metodo = 'POST',
  modoAgente = 'efimero',
  forzarModoPlan = false,
  sinBypass = false,
  profundidadFlujo = 1,
  ctrl = null,
} = {}) {
  if (f.nodos.length > MAX_PASOS_DAG) {
    throw new Error(`El flujo excede el tope de seguridad de ${MAX_PASOS_DAG} nodos ejecutables.`);
  }
  if (f.nodos.some((n) => n.tipo === 'verificar_proyecto')) {
    throw new Error('Verificar proyecto requiere el ejecutor de flujos nativo.');
  }
  const runId = `run_${++FL_V2.seqRun}`;
  const tInicio = Date.now();
  const conns = conexionesValidasFlujo(f);
  const porId = new Map(f.nodos.map((n) => [n.id, n]));
  const entradaNorm = normalizarEntradaPipelineV2(f, entradaRaw, { esHttp });

  const ctx = {
    input: entradaNorm,
    prev: entradaNorm,
    nodes: {},
  };

  const pasos = [];
  const rolesToc = [];
  let statusHttp = 200;
  let headersHttp = { 'Content-Type': 'application/json; charset=utf-8' };
  let cuerpoHttp = null;
  let okGlobal = true;
  let errorGlobal = '';

  const logBase = {
    id: runId,
    ts: tInicio,
    origen: origenEtiqueta,
    metodo,
    status: 0,
    duracionMs: 0,
    ok: true,
    enCurso: true,
    entrada: entradaNorm,
    salida: null,
    pasos,
  };
  registrarLogPipelineV2(f.id, { ...logBase });

  let actual = elegirNodoInicialPipelineV2(f, conns);
  let nPasos = 0;

  try {
    while (actual) {
      if (ctrl?.abortado) {
        throw new Error(ctrl.motivo || '(ejecución interrumpida)');
      }
      nPasos++;
      if (nPasos > MAX_PASOS_DAG) {
        throw new Error(`Se alcanzó el límite de seguridad del pipeline (${MAX_PASOS_DAG} saltos).`);
      }

      const tPaso = performance.now();
      marcarEstadoVisualNodoV2(f.id, actual.id, 'corriendo');

      let rama = 'out';
      let salidaPaso = ctx.prev;
      let durNodoMs = 0;
      let logsNodo = '';

      try {
        if (actual.tipo === 'input_webhook') {
          salidaPaso = entradaNorm;
          rama = 'out';
          durNodoMs = Math.round((performance.now() - tPaso) * 100) / 100;
        } else if (actual.tipo === 'condicion_if' || actual.tipo === 'condicion_switch' || actual.tipo === 'codigo_python' || actual.tipo === 'codigo_rust') {
          if ((actual.tipo === 'codigo_python' || actual.tipo === 'codigo_rust') && forzarModoPlan && !esHttp) {
            throw new Error('[Seguridad] Un chat en modo sólo lectura (plan) no puede disparar nodos de código nativo en un pipeline.');
          }
          const cfg = asegurarCfgNodoDeterminista(actual);
          const res = await invoke('flujo_v2_ejecutar_nodo', {
            spec: {
              tipo: actual.tipo,
              entrada: ctx.prev ?? null,
              reglas: Array.isArray(cfg.reglas) ? cfg.reglas : [],
              combinador: cfg.combinador || 'and',
              codigo: cfg.codigo || '',
              timeout_ms: Number(cfg.timeoutMs) || 10000,
            },
          });
          rama = res?.rama || 'out';
          salidaPaso = res?.salida !== undefined ? res.salida : ctx.prev;
          durNodoMs = typeof res?.duracion_ms === 'number'
            ? res.duracion_ms
            : Math.round((performance.now() - tPaso) * 100) / 100;
          if (res?.logs) logsNodo = String(res.logs);
          if (res?.cache_hit === false && res?.compilacion_ms) {
            logsNodo = `${logsNodo ? logsNodo + '\n' : ''}[rustc compilado en ${res.compilacion_ms} ms · cacheado]`;
          }
        } else if (actual.tipo === 'output_respuesta') {
          const cfg = asegurarCfgNodoDeterminista(actual);
          statusHttp = Math.min(599, Math.max(100, parseInt(cfg.status, 10) || 200));
          if (cfg.headersJson && String(cfg.headersJson).trim()) {
            try {
              const hParsed = JSON.parse(cfg.headersJson);
              if (hParsed && typeof hParsed === 'object' && !Array.isArray(hParsed)) {
                headersHttp = {};
                for (const [hk, hv] of Object.entries(hParsed)) {
                  headersHttp[String(hk)] = String(hv);
                }
              }
            } catch (_) {}
          }
          if (cfg.modoCuerpo === 'plantilla' && String(cfg.plantilla || '').trim()) {
            const { texto } = interpolarPlantillaV2(cfg.plantilla, ctx, { neutralizarComandos: false });
            cuerpoHttp = texto;
            try { salidaPaso = JSON.parse(texto); } catch (_) { salidaPaso = texto; }
          } else {
            salidaPaso = ctx.prev;
            cuerpoHttp = typeof salidaPaso === 'string' ? salidaPaso : JSON.stringify(salidaPaso ?? { ok: true });
          }
          rama = '';
          durNodoMs = Math.round((performance.now() - tPaso) * 100) / 100;
        } else {
          rolesToc.push(actual.rol);
          const respTexto = await ejecutarNodoAgenteEnPipelineV2(f, actual, ctx, {
            modoAgente,
            forzarModoPlan,

            sinBypass: esHttp || sinBypass,
            profundidadFlujo,
            etiquetaOrigen: `${esHttp ? 'webhook' : 'pipeline'}:${origenEtiqueta}`,
            ctrl,
          });
          durNodoMs = Math.round(performance.now() - tPaso);
          const ext = extraerSalidaAgenteV2(respTexto);
          salidaPaso = ext.salida;
          if (!ext.ok) {
            throw new Error(ext.error || 'El agente devolvió un error.');
          }
          rama = 'out';
        }

        ctx.prev = salidaPaso;
        ctx.nodes[actual.rol] = salidaPaso;
        ctx.nodes[actual.id] = salidaPaso;

        pasos.push({
          nodoId: actual.id,
          rol: actual.rol,
          nombre: actual.nombre,
          tipo: actual.tipo,
          rama,
          duracionMs: durNodoMs,
          ok: true,
          ...(logsNodo ? { logs: logsNodo } : {}),
        });
        marcarEstadoVisualNodoV2(f.id, actual.id, 'ok');
      } catch (errNodo) {
        durNodoMs = Math.round((performance.now() - tPaso) * 100) / 100;
        pasos.push({
          nodoId: actual.id,
          rol: actual.rol,
          nombre: actual.nombre,
          tipo: actual.tipo,
          rama: 'error',
          duracionMs: durNodoMs,
          ok: false,
          error: String(errNodo?.message || errNodo),
        });
        marcarEstadoVisualNodoV2(f.id, actual.id, 'err');
        throw errNodo;
      }

      registrarLogPipelineV2(f.id, {
        ...logBase,
        duracionMs: Date.now() - tInicio,
        pasos: [...pasos],
      });

      if (!rama || actual.tipo === 'output_respuesta') break;
      const aristaSig = conns.find((c) => c.de === actual.id && c.puerto === rama);
      if (!aristaSig) break;
      actual = porId.get(aristaSig.a) || null;
    }
  } catch (err) {
    okGlobal = false;
    errorGlobal = String(err?.message || err);
    statusHttp = /interrumpid|tiempo límite|agotado/i.test(errorGlobal) ? 504 : 500;
    const errObj = { ok: false, error: errorGlobal };
    ctx.prev = errObj;
    cuerpoHttp = JSON.stringify(errObj);
  }

  if (cuerpoHttp === null) {
    cuerpoHttp = typeof ctx.prev === 'string'
      ? ctx.prev
      : JSON.stringify(ctx.prev !== undefined ? ctx.prev : { ok: okGlobal });
  }

  const durTotal = Date.now() - tInicio;
  const registroFinal = {
    id: runId,
    ts: tInicio,
    origen: origenEtiqueta,
    metodo,
    status: statusHttp,
    duracionMs: durTotal,
    ok: okGlobal,
    enCurso: false,
    ...(errorGlobal ? { error: errorGlobal } : {}),
    entrada: entradaNorm,
    salida: ctx.prev,
    cuerpoHttp,
    pasos,
  };
  registrarLogPipelineV2(f.id, registroFinal);

  return {
    ok: okGlobal,
    ...(errorGlobal ? { error: errorGlobal } : {}),
    status: statusHttp,
    headers: headersHttp,
    cuerpo: cuerpoHttp,
    salidaFinal: ctx.prev,
    pasos,
    rolesConsultados: [...new Set(rolesToc)],
    duracionMs: durTotal,
  };
}

listen('webhook_peticion', async ({ payload: ev }) => {
  if (!ev || !ev.req_id || (typeof NUCLEO !== 'undefined' && NUCLEO.dag)) return;
  const f = flujoDe(ev.flujo_id);
  if (!f) {
    invoke('flujo_v2_responder_http', {
      reqId: ev.req_id,
      status: 404,
      headers: { 'Content-Type': 'application/json; charset=utf-8' },
      cuerpo: JSON.stringify({ ok: false, error: 'Flujo no encontrado en esta sesión' }),
    }).catch(() => {});
    return;
  }

  const epCfg = asegurarCfgEndpointFlujo(f);
  const ctrl = { abortado: false, motivo: '', alAbortar: new Set() };
  const timeoutMs = Math.max(5000, (Number(epCfg.timeoutSeg) || 180) * 1000 - 250);
  const timer = setTimeout(() => {
    ctrl.abortado = true;
    ctrl.motivo = `(tiempo límite HTTP agotado tras ${epCfg.timeoutSeg || 180} s)`;
    for (const fn of [...ctrl.alAbortar]) {
      try { fn(ctrl.motivo); } catch (_) {}
    }
  }, timeoutMs);

  try {
    const res = await ejecutarPipelineFlujoV2(f, ev.entrada, {
      esHttp: true,
      origenEtiqueta: `HTTP ${ev.metodo || 'POST'} (${ev.auth_modo || 'auth'})`,
      metodo: ev.metodo || 'POST',
      modoAgente: 'efimero',
      forzarModoPlan: epCfg.techoPermisoHttp !== 'nodo',
      profundidadFlujo: 1,
      ctrl,
    });
    clearTimeout(timer);
    await invoke('flujo_v2_responder_http', {
      reqId: ev.req_id,
      status: res.status || 200,
      headers: res.headers || { 'Content-Type': 'application/json; charset=utf-8' },
      cuerpo: typeof res.cuerpo === 'string' ? res.cuerpo : JSON.stringify(res.salidaFinal ?? { ok: res.ok }),
    });
  } catch (err) {
    clearTimeout(timer);
    await invoke('flujo_v2_responder_http', {
      reqId: ev.req_id,
      status: 500,
      headers: { 'Content-Type': 'application/json; charset=utf-8' },
      cuerpo: JSON.stringify({ ok: false, error: String(err?.message || err) }),
    }).catch(() => {});
  }
});

async function refrescarEstadoEndpointFlujoV2(f, { reRender = true, duranteDetencion = false } = {}) {
  if (!f) return null;
  const detencion = FL_V2.detenciones.get(f.id);
  if (detencion?.pendiente && !duranteDetencion) return null;
  const revision = FL_V2.revisionesEstado.get(f.id);
  try {
    const [est, firma] = await Promise.all([
      invoke('flujo_v2_estado', { flujoId: f.id }),
      estadoFirmaCloudflared(),
    ]);
    if (FL_V2.revisionesEstado.get(f.id) !== revision || typeof est?.activo !== 'boolean') return null;
    FL_V2.estados[f.id] = est;
    FL_V2.firma = firma;
    if (detencion && !detencion.pendiente) detencion.incierta = false;
    if (reRender && E.vista?.tipo === 'flujos' && FL.sel === f.id && modoFlujo(f) === 'endpoint') {
      pintarFlujos(f.id);
    }
    return est;
  } catch (_) {
    return null;
  }
}

function publicarEndpointFlujoV2(f, opciones = {}) {
  if (!f) return Promise.resolve(null);
  const detencion = FL_V2.detenciones.get(f.id);
  if (detencion?.pendiente || detencion?.incierta || detencion?.sinGuardar) return Promise.resolve(null);
  const anterior = FL_V2.publicando[f.id];
  if (anterior) return anterior.promesa;
  const publicacion = FL_V2.publicando[f.id] = {};
  FL_V2.revisionesEstado.set(f.id, {});
  publicacion.promesa = publicarHastaVigenteV2(f, publicacion, opciones);
  return publicacion.promesa;
}

function decisionPublicacionV2(f) {
  const { usarHmacPrueba, ...ep } = asegurarCfgEndpointFlujo(f);
  return JSON.stringify([slugDeFlujo(f), ep]);
}

async function publicarHastaVigenteV2(f, publicacion, { silencioso = false, restaurar = false } = {}) {
  const detencion = FL_V2.detenciones.get(f.id);
  const vigente = () => FL_V2.publicando[f.id] === publicacion;
  await null;
  try {
    if (!vigente()) return null;
    if (!silencioso && E.vista?.tipo === 'flujos' && FL.sel === f.id && modoFlujo(f) === 'endpoint') {
      pintarFlujos(f.id);
    }
    for (;;) {
      if (typeof sincronizarDefinicionesFlujosV2 === 'function') await sincronizarDefinicionesFlujosV2();
      if (!vigente()) return null;
      const enviada = decisionPublicacionV2(f);
      try {
        const plazo = f.endpoint.plazo;
        publicacion.ipc = mandarPublicacionV2(f, restaurar);
        const est = await publicacion.ipc;
        publicacion.ipc = null;
        if (!vigente()) return null;
        const firma = await estadoFirmaCloudflared();
        if (!vigente()) return null;
        if (!est?.activo) throw new Error('La publicación ya no está activa.');
        aplicarPublicacionEndpointV2(f, est, firma, plazo);
        restaurar = false;
        if (decisionPublicacionV2(f) !== enviada) continue;
        if (!silencioso) avisarEndpointPublicadoV2(est);
        return est;
      } catch (e) {
        if (!vigente()) return null;
        if (decisionPublicacionV2(f) !== enviada) continue;
        if (esErrorFirmaCloudflared(e)) FL_V2.errorFirma[f.id] = String(e.message || e);
        if (esErrorFirmaCloudflared(e)) tostada('No se pudo verificar la firma de cloudflared. Revisa el aviso en Publicación.', 5000);
        else avisarErrorFlujo('No se pudo publicar el flujo', e, () => {
          if (FL_V2.detenciones.get(f.id) === detencion) publicarEndpointFlujoV2(f).catch(() => {});
        });
        throw e;
      } finally {
        publicacion.ipc = null;
      }
    }
  } finally {
    if (vigente()) {
      delete FL_V2.publicando[f.id];
      if (E.vista?.tipo === 'flujos' && FL.sel === f.id) pintarFlujos(f.id);
    }
  }
}

function mandarPublicacionV2(f, restaurar) {
  const ep = asegurarCfgEndpointFlujo(f);
  return invoke('flujo_v2_publicar', {
    config: {
      flujo_id: f.id,
      slug: slugDeFlujo(f),
      metodos: Array.isArray(ep.metodos) && ep.metodos.length ? ep.metodos : ['POST'],
      max_rpm: Math.min(600, Math.max(1, parseInt(ep.maxRpm, 10) || 30)),
      max_concurrencia: Math.min(16, Math.max(1, parseInt(ep.maxConcurrencia, 10) || 4)),
      timeout_seg: Math.min(900, Math.max(5, parseInt(ep.timeoutSeg, 10) || 180)),
      permitir_lan: !!ep.permitirLan,
      modo_tunel: modoTunelEfectivo(ep),
      plazo: ep.plazo,
      restaurar,
      vence_ms: f.endpointPlazo === ep.plazo ? f.endpointVenceMs ?? null : null,
      techo_permiso_http: ep.techoPermisoHttp === 'nodo' ? 'nodo' : 'plan',
      puerto_preferido: Number(f.endpointUltimoPuerto) >= 1024 ? Number(f.endpointUltimoPuerto) : null,
    },
  });
}

function aplicarPublicacionEndpointV2(f, est, firma, plazo) {
  FL_V2.revisionesEstado.set(f.id, {});
  FL_V2.estados[f.id] = est;
  FL_V2.errorFirma[f.id] = '';
  FL_V2.firma = firma;
  f.endpointActivo = true;
  f.endpointPlazo = plazo;
  f.endpointVenceMs = est.vence_ms ?? null;
  if (Number(est?.puerto_local || est?.puerto) >= 1024) {
    f.endpointUltimoPuerto = Number(est.puerto_local || est.puerto);
  }
  guardarFlujo(f);
  pintarTiras();
  pintarLateral();
}

function avisarEndpointPublicadoV2(est) {
  const etiquetaNivel = est?.nivel_ssl === 'cloudflared'
    ? 'Túnel HTTPS TryCloudflare activo'
    : est?.nivel_ssl === 'tailscale'
      ? 'Túnel Tailscale activo'
      : est?.nivel_ssl === 'lan'
        ? 'Endpoint LAN + Localhost activo'
        : 'Endpoint Localhost activo';
  tostada(`${etiquetaNivel}: ${est?.url_principal || ''}`, 3600);
}

async function detenerEndpointFlujoV2(f, { silencioso = false } = {}) {
  if (!f || FL_V2.detenciones.get(f.id)?.pendiente) return;
  const detencion = { pendiente: true };
  FL_V2.detenciones.set(f.id, detencion);
  FL_V2.revisionesEstado.set(f.id, detencion);
  const ipcPublicacion = FL_V2.publicando[f.id]?.ipc;
  delete FL_V2.publicando[f.id];
  marcarEndpointApagado(f);
  guardarFlujo(f);

  const persistida = guardar(true, { confirmar: true }).then(() => true, (e) => {
    avisarErrorFlujo('No se pudo guardar la detención del endpoint', e);
    return false;
  });
  if (E.vista?.tipo === 'flujos' && FL.sel === f.id) pintarFlujos(f.id);
  try {
    const mandarDetencion = () => llamar('flujo_v2_detener', { flujoId: f.id }).catch(() => null);
    const consultarEstado = () => refrescarEstadoEndpointFlujoV2(f, { reRender: false, duranteDetencion: true });

    let acuse = await mandarDetencion();
    if (ipcPublicacion) await ipcPublicacion.catch(() => {});
    let acuseOrdenado = ipcPublicacion ? null : acuse;
    let est = await consultarEstado();
    if (ipcPublicacion && acuse && est?.activo !== false) {
      acuse = acuseOrdenado = await mandarDetencion();
      est = await consultarEstado();
    }
    if (!est && acuseOrdenado) {
      est = FL_V2.estados[f.id] = { activo: false, herramientas: acuseOrdenado.herramientas };
    }
    if (!est) {
      detencion.incierta = true;
      delete FL_V2.estados[f.id];
    }
    const guardada = await persistida;
    detencion.sinGuardar = !guardada;
    if (acuse && est?.activo === false && guardada && !silencioso) {
      tostada(`Endpoint de «${f.nombre}» detenido`, 2400);
    }
  } finally {
    detencion.pendiente = false;
    pintarTiras();
    pintarLateral();
    if (E.vista?.tipo === 'flujos' && FL.sel === f.id) pintarFlujos(f.id);
  }
}

function marcarEndpointApagado(f) {
  f.endpointActivo = false;
  delete f.endpointPlazo;
  delete f.endpointVenceMs;
}

listen('flujo_v2_vencido', ({ payload }) => {
  const f = flujoDe(payload.flujo_id);
  if (!f?.endpointActivo || f.endpointVenceMs !== payload.vence_ms) return;
  marcarEndpointApagado(f);
  FL_V2.revisionesEstado.set(f.id, {});
  FL_V2.estados[f.id] = { activo: false };
  guardarFlujo(f);
  if (E.vista?.tipo === 'flujos' && FL.sel === f.id) pintarFlujos(f.id);
  pintarTiras(); pintarLateral();
  tostada('Se cerró la publicación de «' + f.nombre + '» al vencer el plazo.', 4200);
});

async function rehidratarEndpointsFlujosV2() {
  if (typeof sincronizarDefinicionesFlujosV2 === 'function') await sincronizarDefinicionesFlujosV2();
  try {
    const mapa = await invoke('flujo_v2_cargar_todos_logs').catch(() => null);
    if (mapa && typeof mapa === 'object') {
      let maxSeq = FL_V2.seqRun || 1000;
      for (const [fid, arr] of Object.entries(mapa)) {
        if (!Array.isArray(arr) || !arr.length) continue;
        FL_V2.logs[fid] = arr;
        if (!FL_V2.logAbierto[fid] && arr[0]?.id) FL_V2.logAbierto[fid] = arr[0].id;
        for (const it of arr) {
          const m = /^run_(\d+)$/.exec(String(it?.id || ''));
          if (m) maxSeq = Math.max(maxSeq, Number(m[1]));
        }
      }
      FL_V2.seqRun = maxSeq;
    }
  } catch (_) {}

  const cerradas = [];
  for (const f of (typeof flujos === 'function' ? flujos() : [])) {
    if (f?.endpointActivo === true) {
      const ep = asegurarCfgEndpointFlujo(f);
      if ((modoTunelEfectivo(ep) !== 'local' || ep.permitirLan)
          && (!Number.isSafeInteger(f.endpointVenceMs) || f.endpointVenceMs <= Date.now() || ep.plazo !== f.endpointPlazo)) {
        marcarEndpointApagado(f);
        guardarFlujo(f);
        cerradas.push(f.nombre || 'Flujo sin nombre');
        continue;
      }
      await publicarEndpointFlujoV2(f, { silencioso: true, restaurar: true }).catch(() => {});
    }
  }
  if (cerradas.length && typeof tostada === 'function') {
    const lista = cerradas.length > 3 ? `${cerradas.slice(0, 3).join(', ')} y ${cerradas.length - 3} más` : cerradas.join(', ');
    tostada(`Se cerró la publicación en red de ${lista} porque no tenía un plazo vigente. Vuelve a publicarla eligiendo un plazo.`, 12000);
  }
  if (E.vista?.tipo === 'flujos' && FL.sel) pintarFlujos(FL.sel);
}

function payloadPruebaPorDefectoV2(f) {
  if (FL_V2.borradorPrueba[f.id] !== undefined) return FL_V2.borradorPrueba[f.id];
  const nIn = (f.nodos || []).find((n) => n.tipo === 'input_webhook');
  const ej = nIn?.cfg?.ejemploJson;
  return ej || '{\n  "evento": "consulta",\n  "prioridad": "alta",\n  "mensaje": "Prueba rápida del pipeline"\n}';
}

async function ejecutarPruebaEndpointV2(f, { forzarSeco = false, entradaOverride = null } = {}) {
  if (!f || FL_V2.probando[f.id]) return;
  const est = FL_V2.estados[f.id];
  const ep = asegurarCfgEndpointFlujo(f);
  const rawTxt = entradaOverride != null
    ? (typeof entradaOverride === 'string' ? entradaOverride : JSON.stringify(entradaOverride, null, 2))
    : payloadPruebaPorDefectoV2(f);

  let jsonVal;
  try {
    jsonVal = rawTxt.trim() ? JSON.parse(rawTxt) : {};
  } catch (e) {
    return tostada(`El JSON de prueba tiene un error de sintaxis: ${e.message}`, 4200);
  }

  FL_V2.probando[f.id] = true;
  const btnProbar = $('#fl-v2-btn-probar');
  if (btnProbar) btnProbar.disabled = true;

  try {
    if (!forzarSeco && est?.activo) {
      const metodo = (ep.metodos || ['POST']).includes('POST') ? 'POST' : (ep.metodos?.[0] || 'POST');
      const r = await llamar('flujo_v2_probar_http', {
        flujoId: f.id,
        metodo,
        cuerpo: JSON.stringify(jsonVal),
        query: metodo === 'GET' ? 'prueba=1' : '',
        usarHmac: !!ep.usarHmacPrueba,
      });
      tostada(`Respuesta HTTP ${r.status} en ${r.duracion_ms} ms`, 2800);
    } else {
      const entradaSimulada = {
        method: 'POST',
        path: `/wh/${slugDeFlujo(f)}`,
        query: {},
        headers: { 'content-type': 'application/json', 'user-agent': 'indeev-code-dryrun/2.0' },
        body: jsonVal,
      };
      const r = await ejecutarPipelineFlujoV2(f, entradaSimulada, {
        esHttp: true,
        origenEtiqueta: 'Simulación local',
        metodo: 'POST',
        modoAgente: 'efimero',
        forzarModoPlan: ep.techoPermisoHttp !== 'nodo',
      });
      tostada(`Pipeline ejecutado (${r.ok ? `HTTP ${r.status}` : 'Error'}) en ${r.duracionMs} ms`, 2800);
    }
  } finally {
    FL_V2.probando[f.id] = false;
    if (btnProbar) btnProbar.disabled = false;
    refrescarLogsEndpointDomV2(f.id);
  }
}

function resumenTarjetaDeterministaV2(n) {
  const cfg = asegurarCfgNodoDeterminista(n);
  if (n.tipo === 'input_webhook') {
    return 'Recibe una petición web o una pregunta desde otro chat';
  }
  if (n.tipo === 'condicion_if') {
    const r0 = cfg.reglas?.[0];
    if (!r0) return 'Sin condiciones: siempre sigue por «Sí»';
    const mas = cfg.reglas.length > 1 ? ` (${cfg.combinador === 'or' ? 'o' : 'y'} ${cfg.reglas.length - 1} más)` : '';
    return `${r0.ruta || '$'} ${r0.op} ${r0.valor ? `«${r0.valor}»` : ''}${mas}`.trim();
  }
  if (n.tipo === 'condicion_switch') {
    const nCasos = (cfg.reglas || []).length;
    return `${nCasos} caso${nCasos === 1 ? '' : 's'} en orden y un camino para el resto`;
  }
  if (n.tipo === 'codigo_python' || n.tipo === 'codigo_rust') {
    const primera = String(cfg.codigo || '')
      .split('\n')
      .map((l) => l.trim())
      .find((l) => l && !l.startsWith('#') && !l.startsWith('//')) || '(sin código)';
    return primera.slice(0, 90);
  }
  if (n.tipo === 'output_respuesta') {
    return `${cfg.modoCuerpo === 'plantilla' ? 'Respuesta personalizada' : 'Entrega el resultado del último paso'} · código ${cfg.status || 200}`;
  }
  return '';
}

function puertosHtmlNodoV2(n) {
  const tieneIn = nodoTienePuertoEntrada(n);
  const salidas = puertosSalidaNodo(n);
  const inHtml = tieneIn
    ? `<span class="n-puerto n-puerto-in" data-puerto-in="in" title="Entrada del paso: suelta aquí una conexión desde otro paso"></span>`
    : '';
  if (!salidas.length) return inHtml;
  if (salidas.length === 1 && salidas[0] === 'out') {
    return `${inHtml}<span class="n-puerto n-puerto-out" data-puerto="out" title="Arrastra hacia otro paso para conectarlo"></span>`;
  }
  return `${inHtml}<div class="n-puertos-multi">${salidas.map((p) => `<span class="n-puerto-rama n-puerto-out" data-puerto="${esc(p)}" title="Arrastra el camino «${esc(p)}» hacia el paso que sigue"><i>${esc(p)}</i><b></b></span>`).join('')}</div>`;
}

function nodoDeterministaHtmlV2(f, n) {
  const spec = NODOS_DETERMINISTAS[n.tipo] || NODOS_DETERMINISTAS.condicion_if;
  const k = `${f.id}:${n.id}`;
  const corriendo = FL_V2.nodosCorriendo.has(k);
  const ult = FL_V2.ultimoEstadoNodo.get(k) || '';
  const clsAnim = (FL._nodoRecien === n.id ? ' recien-creado' : '')
    + (FL._nodoConfigurando === n.id ? ' configurando' : '')
    + (corriendo ? ' v2-corriendo' : '')
    + (!corriendo && ult === 'ok' ? ' v2-ok' : '')
    + (!corriendo && ult === 'err' ? ' v2-err' : '');
  const chipTipo = n.tipo === 'codigo_rust'
    ? 'Rust'
    : n.tipo === 'codigo_python'
      ? 'Python'
      : n.tipo === 'input_webhook'
        ? 'Web y chats'
        : n.tipo === 'output_respuesta'
          ? `Código ${n.cfg?.status || 200}`
          : 'Sin IA · instantáneo';

  const salidas = puertosSalidaNodo(n);
  const esMultiPuerto = salidas.length > 1 || (salidas.length === 1 && salidas[0] !== 'out');

  return `<div class="nodo nodo-det${esMultiPuerto ? ' nodo-multi-puerto' : ''} nodo-tipo-${esc(n.tipo)}${FL.nodoSel === n.id ? ' sel' : ''}${clsAnim}" data-nodo="${esc(n.id)}" role="button" tabindex="0" aria-pressed="${FL.nodoSel === n.id}" aria-label="Paso «${esc(n.nombre)}». Enter para editarlo." style="left:${n.x}px;top:${n.y}px;--c:${spec.color}">
    ${puertosHtmlNodoV2(n)}
    <div class="n-cab">
      <span class="n-rol">${spec.icono}</span>
      <div class="n-titulos">
        <span class="n-nom">${esc(n.nombre)}</span>
        <small class="n-rol-id" title="En las instrucciones de otros pasos: {{ $nodes.${esc(n.rol)} }}">@${esc(n.rol)}</small>
      </div>
      <button type="button" class="fl-nodo-mas" data-fl-nodo-mas="${esc(n.id)}" aria-haspopup="menu" aria-label="Más acciones de «${esc(n.nombre)}»" title="Más acciones">${IC.puntos}</button>
    </div>
    <div class="n-cuerpo">
      <div class="n-prompt n-resumen-det">${esc(resumenTarjetaDeterministaV2(n))}</div>
      <div class="n-meta-det"><span class="chip chip-det-mini">${esc(chipTipo)}</span></div>
    </div>
  </div>`;
}

function comparacionUsaValorFlujo(op) {
  return !['exists', 'not_exists', 'empty', 'not_empty', 'is_true', 'is_false'].includes(op);
}

function bloqueConexionesSalidaInspectorHtml(f, n, guiado = false) {
  const puertos = puertosSalidaNodo(n);
  const candidatos = f.nodos.filter(o => o.id !== n.id && nodoTienePuertoEntrada(o));
  if (!puertos.length || (guiado && !candidatos.length)) return '';
  const conns = conexionesValidasFlujo(f);
  const nombres = guiado
    ? { out: 'Siguiente paso', true: 'Si se cumple (Sí)', false: 'Si no se cumple (No)', default: 'En cualquier otro caso' }
    : { out: 'Siguiente', true: 'Sí', false: 'No', default: 'El resto' };
  return `<div class="${guiado ? 'fc-bloque-guia' : 'fl-v2-conn-box'}">
    <div class="${guiado ? 'fc-guia-tit' : 'fl-v2-subtit'}">${IC.flujo}<span>${guiado ? '¿Hacia dónde continúa después?' : '¿A dónde continúa?'}</span></div>
    ${puertos.map(p => {
      const conexion = conns.find(c => c.de === n.id && c.puerto === p);
      const actual = conexion?.a || '';
      const rotulo = Object.hasOwn(nombres, p) ? nombres[p] : guiado ? `Caso «${p}»` : p;
      const claseP = p === 'true' ? 'si' : p === 'false' ? 'no' : '';
      const opciones = candidatos
        .filter(cand => cand.id === actual || !creariaCicloDag(f, n.id, cand.id, conexion?.id || null))
        .map(cand => [cand.id, guiado ? cand.nombre : `${cand.nombre} (@${cand.rol})`]);
      return `<div class="${guiado ? 'fc-conn-amigable' : 'fl-v2-conn-row'}">
        <span class="${guiado ? 'fc-puerto-lbl ' + claseP : 'fl-v2-puerto-tag'}">${esc(rotulo)}</span>
        ${selectorInspectorFlujoHtml('data-v2-conectar-puerto', p, actual,
          [['', 'Sin conectar'], ...opciones], `Paso que sigue por «${rotulo}»`)}
      </div>`;
    }).join('')}
    ${guiado ? '' : '<small class="fl-v2-ayuda">También puedes arrastrar desde los conectores del lado derecho de cada paso.</small>'}
  </div>`;
}

function editorNodoDeterministaV2(f, n) {
  if (typeof FC_ESTADO !== 'undefined' && FC_ESTADO.modoInspector !== 'avanzado' && typeof editorGuiadoDeterministaHtml === 'function') {
    return editorGuiadoDeterministaHtml(f, n);
  }
  const spec = NODOS_DETERMINISTAS[n.tipo] || NODOS_DETERMINISTAS.condicion_if;
  const cfg = asegurarCfgNodoDeterminista(n);

  let cuerpoCfg = '';
  if (n.tipo === 'input_webhook') {
    cuerpoCfg = `<div class="fl-v2-nota">
        Expone <code>$input.body</code>, <code>$input.query</code>, <code>$input.headers</code> (con credenciales redactadas) y <code>$input.method</code>. Cuando el flujo se consume desde un chat con <code>/flujo @${esc(slugDeFlujo(f))}</code>, la pregunta llega normalizada en <code>$input.body.mensaje</code>.
      </div>
      <label title="JSON de ejemplo: lo usa la prueba de la pestaña Publicación">Datos de ejemplo
        <textarea class="campo fl-v2-code fl-area-alta" data-v2-cfg="ejemploJson" spellcheck="false">${esc(cfg.ejemploJson || '')}</textarea>
      </label>`;
  } else if (n.tipo === 'condicion_if' || n.tipo === 'condicion_switch') {
    const esSwitch = n.tipo === 'condicion_switch';
    const reglas = Array.isArray(cfg.reglas) ? cfg.reglas : [];
    cuerpoCfg = `${!esSwitch ? radiosCombinadorHtmlV2(cfg) : ''}
      <div class="fl-v2-reglas-lista">
        <div class="fl-v2-subtit"><span>${esSwitch ? 'Caminos, en orden' : 'Condiciones sobre el resultado anterior'}</span></div>
        ${reglas.map((r, idx) => {
          const sinValor = !comparacionUsaValorFlujo(r.op);
          return `<div class="fl-v2-regla-card">
            <div class="fl-v2-regla-top">
              ${esSwitch
                ? `<input class="campo" data-v2-regla="${idx}:puerto" value="${esc(r.puerto || `caso_${idx + 1}`)}" placeholder="nombre_del_camino" spellcheck="false" aria-label="Nombre del camino" title="Nombre del camino (puerto de salida)">`
                : `<span class="fl-v2-regla-num">Condición ${idx + 1}</span>`}
              ${reglas.length > 1 ? `<button type="button" class="icono" data-fl-v2="quitar-regla" data-idx="${idx}" aria-label="Quitar la condición ${idx + 1}" title="Quitar">${IC.basura}</button>` : ''}
            </div>
            <input class="campo" data-v2-regla="${idx}:ruta" value="${esc(r.ruta || '')}" placeholder="Dato a revisar, ej. body.prioridad" aria-label="Dato a revisar" title="Ruta dentro del JSON recibido" spellcheck="false">
            <div class="fila2">
              ${selectorInspectorFlujoHtml('data-v2-regla', `${idx}:op`, r.op, OPERADORES_CONDICION_V2, 'Comparación')}
              <input class="campo${sinValor ? ' oculto' : ''}" data-v2-regla="${idx}:valor" value="${esc(r.valor ?? '')}" placeholder="Valor esperado" aria-label="Valor esperado" spellcheck="false">
            </div>
          </div>`;
        }).join('')}
        <button type="button" class="boton" data-fl-v2="agregar-regla">${IC.mas} ${esSwitch ? 'Agregar camino' : 'Agregar condición'}</button>
      </div>`;
  } else if (n.tipo === 'verificar_proyecto') {
    cuerpoCfg = configuracionVerificarProyectoHtml(cfg);
  } else if (n.tipo === 'codigo_python' || n.tipo === 'codigo_rust') {
    const esRust = n.tipo === 'codigo_rust';
    cuerpoCfg = `<div class="fl-v2-nota">
        ${esRust
          ? 'Se compila con <code>rustc -O --edition 2021</code> en caché SHA-256 local y corre en <b>&lt; 2 ms</b> con entorno limpio. Define <code>fn transformar(entrada: &amp;str) -&gt; String</code> o tu propio <code>fn main()</code>.'
          : 'Se ejecuta con <code>python3 -I</code> aislado y variables de entorno limpias. Lee <code>datos</code> (dict/list) y asigna la salida a <code>resultado</code>.'}
      </div>
      <label>Tiempo límite, en milisegundos
        <input type="number" class="campo" data-v2-cfg="timeoutMs" min="250" max="60000" step="250" value="${esc(cfg.timeoutMs || (esRust ? 5000 : 10000))}">
      </label>
      <label>Código ${esRust ? 'Rust' : 'Python'}
        <textarea class="campo fl-v2-code fl-area-codigo" data-v2-cfg="codigo" spellcheck="false">${esc(cfg.codigo || '')}</textarea>
      </label>`;
  } else if (n.tipo === 'output_respuesta') {
    cuerpoCfg = `<div class="fila2">
        <label title="Código de estado HTTP de la respuesta">Código de respuesta
          <input type="number" class="campo" data-v2-cfg="status" min="100" max="599" value="${esc(cfg.status || 200)}">
        </label>
      </div>
      ${campoRadiosFlujoHtml('Contenido de la respuesta', radiosFlujoHtml('cfg', 'modoCuerpo', cfg.modoCuerpo === 'plantilla' ? 'plantilla' : 'auto', [
        ['auto', 'Automático', 'El resultado del último paso', 'JSON automático ($prev)'],
        ['plantilla', 'Personalizado', 'Una plantilla con datos de varios pasos', 'Plantilla con {{ … }}'],
      ], { etiqueta: 'Contenido de la respuesta' }))}
      ${cfg.modoCuerpo === 'plantilla' ? `<label title="Admite {{ $prev | json }}, {{ $input.body.id }} y {{ $nodes.rol }}">Plantilla de la respuesta
        <textarea class="campo fl-v2-code fl-area-alta" data-v2-cfg="plantilla" spellcheck="false">${esc(cfg.plantilla || '')}</textarea>
      </label>` : ''}
      <label title="Cabeceras HTTP en formato JSON">Cabeceras de la respuesta
        <textarea class="campo fl-v2-code fl-area-baja" data-v2-cfg="headersJson" spellcheck="false">${esc(cfg.headersJson || '')}</textarea>
      </label>`;
  }

  return `${cabeceraInspectorFlujoHtml(n, spec, spec.subtitulo)}
    <div id="fl-inspector-panel" role="tabpanel" aria-labelledby="fc-modo-avanzado" class="fl-inspector-panel">
    <div class="fila2">
      <label>Nombre<input class="campo" data-nodo-campo="nombre" value="${esc(n.nombre)}"></label>
      <label title="Clave del paso: otros pasos leen su resultado con {{ $nodes.clave }}">Nombre corto<input class="campo" data-nodo-campo="rol" value="${esc(n.rol)}" spellcheck="false"></label>
    </div>
    ${cuerpoCfg}
    ${bloqueConexionesSalidaInspectorHtml(f, n)}
    ${!orquestadorDe(f) && (n.tipo === 'input_webhook' || n === f.nodos[0]) ? `<div class="fl-experto-box">
      <div class="aj-toggle-card fl-wt-card">
        <div>
          <b>${IC.enlace} Disponible desde otros chats</b>
          <small>Cualquier chat o agente puede usarlo escribiendo <code>/flujo @${esc(slugDeFlujo(f))}</code>.</small>
        </div>
        <button type="button" class="interruptor-ui${esFlujoReutilizable(f) ? ' on' : ''}" role="switch" aria-checked="${esFlujoReutilizable(f)}" aria-label="Disponible desde otros chats" data-fl="toggle-reutilizable"></button>
      </div>
      <div class="fila2">
        <label title="Identificador corto (slug): se usa en /flujo @nombre y en la dirección web">Nombre para invocarlo<input class="campo" data-fl-campo="slug" value="${esc(slugDeFlujo(f))}" spellcheck="false"></label>
        <label>¿Para qué sirve?<input class="campo" data-fl-campo="descripcion" value="${esc(f.descripcion || '')}" placeholder="Ej. Valida los datos antes de guardarlos"></label>
      </div>
    </div>` : ''}
    ${pieInspectorFlujoHtml(f, true)}
    </div>`;
}

function radiosCombinadorHtmlV2(cfg) {
  return campoRadiosFlujoHtml('Cuándo se cumple', radiosFlujoHtml('cfg', 'combinador', cfg.combinador === 'or' ? 'or' : 'and', [
    ['and', 'Todas', 'Deben cumplirse todas las condiciones', 'AND'],
    ['or', 'Alguna', 'Basta con que se cumpla una', 'OR'],
  ], { etiqueta: 'Cuándo se cumple' }));
}

function radiosPerfilCiHtmlV2(cfg) {
  return campoRadiosFlujoHtml('Qué pruebas corre', radiosFlujoHtml('cfg', 'rapido', cfg.rapido ? 'true' : 'false', [
    ['false', 'Completas', 'Todas las compuertas del proyecto'],
    ['true', 'Rápidas', 'Sólo las esenciales', 'Requiere que scripts/ci-local.sh admita --rapido'],
  ], { etiqueta: 'Qué pruebas corre' }));
}

function configuracionVerificarProyectoHtml(cfg) {
  return `${radiosPerfilCiHtmlV2(cfg)}
    <p class="fl-v2-nota">Se comprueba una copia del commit HEAD. Los cambios sin commit quedan fuera.</p>`;
}

function alcanceVerificacionHtml(resultado) {
  if (!resultado?.revision) return '';
  return `<p>Commit de esta ejecución <code>${esc(resultado.revision)}</code></p>
    ${resultado.aviso ? `<p class="fl-v2-nota"><span aria-hidden="true">${IC.alerta}</span> ${esc(resultado.aviso)}</p>` : ''}`;
}

function aplicarCfgNodoV2(f, n, k, valor) {
  if (!esNodoDeterminista(n)) return;
  const cfg = asegurarCfgNodoDeterminista(n);
  if (k === 'status' || k === 'timeoutMs') cfg[k] = parseInt(valor, 10) || cfg[k];
  else if (k === 'rapido') cfg[k] = valor === 'true';
  else cfg[k] = valor;
  guardarFlujo(f);
  pintarFlujos(f.id);
}

async function aplicarCampoEndpointV2(f, k, valor, marcado = false) {
  const ep = asegurarCfgEndpointFlujo(f);
  if (k === 'modoTunel') return elegirTunelEndpointV2(f, valor);
  if (k === 'metodos') ep.metodos = String(valor).split(',').map((s) => s.trim()).filter(Boolean);
  else if (k === 'usarHmacPrueba') ep.usarHmacPrueba = !!marcado;
  else if (['maxRpm', 'maxConcurrencia', 'timeoutSeg'].includes(k)) ep[k] = parseInt(valor, 10) || ep[k];
  else ep[k] = valor;
  guardarFlujo(f);
  if (k !== 'usarHmacPrueba' && FL_V2.estados[f.id]?.activo) {
    await publicarEndpointFlujoV2(f, { silencioso: false });
  } else if (k !== 'usarHmacPrueba' && E.vista?.tipo === 'flujos' && FL.sel === f.id) {
    pintarFlujos(f.id);
  }
}

function coordenadasPuertoSalidaDom(elNodo, boxNodo, puerto) {
  if (elNodo) {
    const pin = elNodo.querySelector(`.n-puerto-out[data-puerto="${CSS.escape(puerto)}"] b, .n-puerto-out[data-puerto="${CSS.escape(puerto)}"]`);
    if (pin) {
      const rN = elNodo.getBoundingClientRect();
      const rP = pin.getBoundingClientRect();
      if (rN.width > 0) {
        const escalaDom = rN.width / (elNodo.offsetWidth || 244);
        return {
          x: boxNodo.x + (rP.left - rN.left + rP.width / 2) / escalaDom,
          y: boxNodo.y + (rP.top - rN.top + rP.height / 2) / escalaDom,
        };
      }
    }
  }
  return { x: boxNodo.x + boxNodo.w, y: boxNodo.y + boxNodo.h / 2 };
}

function coordenadasPuertoEntradaDom(boxNodo) {
  return { x: boxNodo.x, y: boxNodo.y + Math.min(56, boxNodo.h / 2) };
}

function dibujarAristasPipelineV2(f, svg, cableBorrador = null) {
  const conns = conexionesValidasFlujo(f);
  const porId = new Map(f.nodos.map((n) => [n.id, n]));
  const caja = (n) => {
    const el = document.querySelector(`#lienzo [data-nodo="${n.id}"]`);
    return { el, x: n.x, y: n.y, w: el?.offsetWidth || 244, h: el?.offsetHeight || 118 };
  };

  const partes = conns.map((c, idx) => {
    const nDe = porId.get(c.de);
    const nA = porId.get(c.a);
    if (!nDe || !nA) return '';
    const boxA = caja(nDe);
    const boxB = caja(nA);
    const p1 = coordenadasPuertoSalidaDom(boxA.el, boxA, c.puerto);
    const p2 = coordenadasPuertoEntradaDom(boxB);
    const dx = Math.max(58, Math.abs(p2.x - p1.x) * 0.48);
    let cy1 = p1.y;
    let cy2 = p2.y;
    const minX = Math.min(p1.x, p2.x) + 18;
    const maxX = Math.max(p1.x, p2.x) - 18;
    if (maxX > minX) {
      let desvioAbajo = null;
      for (const nObs of f.nodos) {
        if (nObs.id === c.de || nObs.id === c.a) continue;
        const bO = caja(nObs);
        if (bO.x + bO.w <= minX || bO.x >= maxX) continue;
        const yLinea = (p1.y + p2.y) / 2;
        if (yLinea >= bO.y - 22 && yLinea <= bO.y + bO.h + 26) {
          desvioAbajo = Math.max(desvioAbajo ?? -Infinity, bO.y + bO.h + 46);
        }
      }
      if (desvioAbajo !== null) {
        cy1 = desvioAbajo;
        cy2 = desvioAbajo;
      }
    }
    const cx1 = p1.x + dx;
    const cx2 = p2.x - dx;
    const d = `M${Math.round(p1.x)},${Math.round(p1.y)} C${Math.round(cx1)},${Math.round(cy1)} ${Math.round(cx2)},${Math.round(cy2)} ${Math.round(p2.x)},${Math.round(p2.y)}`;
    const mx = Math.round(0.125 * p1.x + 0.375 * cx1 + 0.375 * cx2 + 0.125 * p2.x);
    const my = Math.round(0.125 * p1.y + 0.375 * cy1 + 0.375 * cy2 + 0.125 * p2.y);
    const colorRama = c.puerto === 'true'
      ? 'var(--bien)'
      : c.puerto === 'false'
        ? 'var(--mal)'
        : c.puerto !== 'out'
          ? COLOR_RAMA_CASO
          : '';
    const esNueva = FL._aristaRecien === c.id;
    const mostrarEtiqueta = c.puerto && c.puerto !== 'out';
    const stCol = colorRama ? ` style="--c-cable:${colorRama}"` : '';
    const delay = `${((idx % 6) * -0.52).toFixed(2)}s`;
    return `<g class="arista-v2-grupo arista-energia-grupo${esNueva ? ' recien' : ''}" data-arista-id="${esc(c.id)}"${stCol}>
      <path class="arista-hit" d="${d}" data-borrar-arista="${esc(c.id)}"><title>Clic para desconectar «${esc(nDe.nombre)}» de «${esc(nA.nombre)}»</title></path>
      <path class="arista-halo" d="${d}"/>
      <path class="arista-v2 arista-base${esNueva ? ' arista-entrando' : ''}"${esNueva ? ' pathLength="1"' : ''} d="${d}"/>
      <path class="arista-energia" pathLength="100" d="${d}" style="animation-delay:${delay}"/>
      <circle cx="${Math.round(p2.x)}" cy="${Math.round(p2.y)}" r="3.2" class="arista-punta"/>
      ${mostrarEtiqueta ? `<g class="arista-lbl" transform="translate(${mx},${my - 8})" data-borrar-arista="${esc(c.id)}"><rect x="-26" y="-9" width="52" height="17" rx="6"/><text text-anchor="middle" y="3">${esc(c.puerto.slice(0, 10))}</text></g>` : ''}
    </g>`;
  });

  if (cableBorrador) {
    const { x1, y1, x2, y2 } = cableBorrador;
    const dx = Math.max(50, Math.abs(x2 - x1) * 0.45);
    const d = `M${Math.round(x1)},${Math.round(y1)} C${Math.round(x1 + dx)},${Math.round(y1)} ${Math.round(x2 - dx)},${Math.round(y2)} ${Math.round(x2)},${Math.round(y2)}`;
    partes.push(`<path class="arista-borrador" d="${d}"/>`);
  }

  svg.innerHTML = partes.join('');
}

function iniciarArrastreCablePuertoV2(e, f, nodoOrigen, puertoEl) {
  e.preventDefault();
  e.stopPropagation();
  const lienzo = $('#lienzo');
  const svg = $('#lienzo svg.aristas');
  if (!lienzo || !svg) return;

  const deId = nodoOrigen.dataset.nodo;
  const nDe = f.nodos.find((n) => n.id === deId);
  if (!nDe) return;
  const puerto = puertoEl.dataset.puerto || 'out';
  const boxA = { x: nDe.x, y: nDe.y, w: nodoOrigen.offsetWidth || 244, h: nodoOrigen.offsetHeight || 118 };
  const p1 = coordenadasPuertoSalidaDom(nodoOrigen, boxA, puerto);
  const st = estadoZoom(f);

  const puntoLienzo = (ev) => {
    const r = lienzo.getBoundingClientRect();
    const zApp = typeof zoomActual === 'function' ? zoomActual() : 1;
    const lx = (ev.clientX / zApp - r.left / zApp - st.px) / st.z;
    const ly = (ev.clientY / zApp - r.top / zApp - st.py) / st.z;
    return { x: lx, y: ly };
  };

  let ultimoDestino = null;
  const mover = (ev) => {
    const pt = puntoLienzo(ev);
    dibujarAristasPipelineV2(f, svg, { x1: p1.x, y1: p1.y, x2: pt.x, y2: pt.y });
    const bajoCursor = document.elementFromPoint(ev.clientX, ev.clientY)?.closest?.('#lienzo .nodo');
    if (ultimoDestino && ultimoDestino !== bajoCursor) ultimoDestino.classList.remove('destino-cable');
    if (bajoCursor && bajoCursor.dataset.nodo !== deId) {
      bajoCursor.classList.add('destino-cable');
      ultimoDestino = bajoCursor;
    } else {
      ultimoDestino = null;
    }
  };

  const soltar = (ev) => {
    removeEventListener('mousemove', mover);
    removeEventListener('mouseup', soltar);
    if (ultimoDestino) ultimoDestino.classList.remove('destino-cable');
    const destinoEl = document.elementFromPoint(ev.clientX, ev.clientY)?.closest?.('#lienzo .nodo');
    if (destinoEl && destinoEl.dataset.nodo && destinoEl.dataset.nodo !== deId) {
      conectarNodosFlujo(f, deId, puerto, destinoEl.dataset.nodo);
      pintarFlujos(f.id);
    } else {
      dibujarAristas(f);
    }
  };

  addEventListener('mousemove', mover);
  addEventListener('mouseup', soltar);
}

function badgeNivelSslHtml(est) {
  if (!est?.activo) return `<span class="chip fl-v2-ssl-chip apagado">Sin publicar</span>`;
  const niv = est.nivel_ssl;
  if (niv === 'cloudflared') return `<span class="chip bien fl-v2-ssl-chip">${IC.candado} HTTPS público · TryCloudflare</span>`;
  if (niv === 'tailscale') return `<span class="chip bien fl-v2-ssl-chip">${IC.candado} Red privada · Tailscale</span>`;
  if (niv === 'lan') return `<span class="chip fl-v2-ssl-chip">${IC.enlace} Red local (LAN + Localhost)</span>`;
  return `<span class="chip fl-v2-ssl-chip">${IC.candado} Sólo este Mac (127.0.0.1)</span>`;
}

function logsEndpointHtmlV2(f) {
  const lista = FL_V2.logs[f.id] || [];
  if (!lista.length) {
    return `<div class="fl-v2-logs-vacio">
      <span class="fl-vacio-glifo" aria-hidden="true">${IC.pulso}</span>
      <b>Aún no hay ejecuciones</b>
      <small>Usa la prueba rápida o escribe <code>/flujo @${esc(slugDeFlujo(f))}</code> en cualquier chat; aquí verás cada paso con su entrada y su salida.</small>
    </div>`;
  }
  const abiertoId = FL_V2.logAbierto[f.id] || lista[0]?.id;
  return lista.map((item) => {
    const abierto = item.id === abiertoId;
    const clsStatus = item.enCurso
      ? 'curso'
      : (item.ok && item.status < 400 ? 'ok' : 'err');
    const hora = new Date(item.ts).toLocaleTimeString('es-MX', { hour12: false });
    return `<div class="fl-v2-log-card ${clsStatus}${abierto ? ' abierto' : ''}">
      <button type="button" class="fl-v2-log-cab" data-fl-v2="abrir-log" data-log-id="${esc(item.id)}" aria-expanded="${abierto}" aria-haspopup="menu" title="Clic para ver el detalle · clic derecho para más acciones">
        <span class="fl-v2-status-pill ${clsStatus}" title="${item.enCurso ? 'En curso' : `Código HTTP ${item.status || 200}`}">${item.enCurso ? 'En curso' : (clsStatus === 'ok' ? 'Correcto' : `Error ${item.status || 500}`)}</span>
        <b class="fl-v2-log-orig">${esc(item.origen)}</b>
        <span class="fl-v2-log-hora">${esc(hora)}</span>
        <span class="fl-v2-log-dur">${item.duracionMs} ms</span>
        <span class="espacio"></span>
        <span class="fl-v2-trazo-mini">
          ${(item.pasos || []).map((p) => {
            const m = metaNodoV2({ tipo: p.tipo });
            return `<span class="fl-v2-paso-chip ${p.ok ? 'ok' : 'err'}" style="--c:${m?.color || 'var(--tenue)'}" title="${esc(`${p.nombre}${p.rama && p.rama !== 'out' ? ` [${p.rama}]` : ''} · ${p.duracionMs} ms${p.error ? `\n${p.error}` : ''}`)}">${m?.icono || ''}<span>${esc(p.nombre)}</span><i>${p.duracionMs}ms</i></span>`;
          }).join(`<span class="fl-v2-flecha-mini" aria-hidden="true">${IC.chevDer}</span>`)}
        </span>
      </button>
      ${abierto ? `<div class="fl-v2-log-detalle">
        <div class="fl-v2-log-bar">
          <span>${(item.pasos || []).length} paso${(item.pasos || []).length === 1 ? '' : 's'} ejecutado${(item.pasos || []).length === 1 ? '' : 's'}</span>
          <span class="espacio"></span>
          <button type="button" class="boton" data-fl-v2="re-ejecutar-log" data-log-id="${esc(item.id)}">${IC.recargar} Repetir con esta entrada</button>
          <button type="button" class="boton fl-btn-mas" data-fl-v2="mas-log" data-log-id="${esc(item.id)}" aria-haspopup="menu" aria-label="Más acciones de esta ejecución" title="Más acciones">${IC.puntos}</button>
        </div>
        ${(item.pasos || []).filter((p) => p.tipo === 'verificar_proyecto').map((p) => alcanceVerificacionHtml(p.salida)).join('')}
        ${(item.pasos || []).some((p) => p.error || p.logs) ? `<div class="fl-v2-pasos-notas">
          ${item.pasos.filter((p) => p.error || p.logs).map((p) => `<div class="fl-v2-paso-nota ${p.ok ? '' : 'err'}"><b>${esc(p.nombre)}:</b> <pre>${esc(p.error || p.logs)}</pre></div>`).join('')}
        </div>` : ''}
        <div class="fl-v2-io-grid">
          <div>
            <div class="fl-v2-subtit" title="$input · las cabeceras sensibles se ocultan"><span>Entrada</span></div>
            <pre class="fl-v2-json-pre">${esc(JSON.stringify(item.entrada, null, 2))}</pre>
          </div>
          <div>
            <div class="fl-v2-subtit"><span>Salida · código ${item.status || 200}</span></div>
            <pre class="fl-v2-json-pre">${esc(typeof item.salida === 'string' ? item.salida : JSON.stringify(item.salida, null, 2))}</pre>
          </div>
        </div>
      </div>` : ''}
    </div>`;
  }).join('');
}

function refrescarLogsEndpointDomV2(flujoId) {
  if (E.vista?.tipo !== 'flujos' || FL.sel !== flujoId) return;
  const slot = $('#fl-v2-logs-slot');
  const f = flujoDe(flujoId);
  if (slot && f) {
    slot.innerHTML = logsEndpointHtmlV2(f);
    const cnt = $('#fl-v2-logs-count');
    if (cnt) cnt.textContent = String((FL_V2.logs[flujoId] || []).length);
  }
}

function vistaEndpointFlujoHtmlV2(f) {
  const ep = asegurarCfgEndpointFlujo(f);
  const est = FL_V2.estados[f.id] || null;
  if (!est && !FL_V2._cargandoEst?.[f.id]) {
    (FL_V2._cargandoEst ||= {})[f.id] = true;
    refrescarEstadoEndpointFlujoV2(f).finally(() => { delete FL_V2._cargandoEst[f.id]; });
  }
  const activo = !!est?.activo;
  const publicando = !!FL_V2.publicando[f.id];
  const detencion = FL_V2.detenciones.get(f.id);
  const deteniendo = !!detencion?.pendiente;
  const reintentar = detencion?.incierta || detencion?.sinGuardar;
  const publicarDeshabilitado = publicando || deteniendo || reintentar;
  const herr = est?.herramientas || {};
  const modoTunel = modoTunelEfectivo(ep);
  const ayudaTunel = AYUDA_TUNEL.get(modoTunel);
  const usaCloudflare = modoTunel === 'auto' || modoTunel === 'cloudflared';
  const tunelSinElegir = !ep.modoTunelElegido ? NOMBRE_TUNEL[ep.modoTunel] : '';
  const urlMostrar = activo
    ? (est.url_principal || est.url_local)
    : `http://127.0.0.1:<puerto>/wh/${slugDeFlujo(f)}`;

  return `<div class="fl-v2-endpoint-vista desplazable">
    <div class="fl-v2-ep-hero">
      <div class="fl-v2-ep-tit">
        <span class="fl-v2-ep-ic">${IC.webhook}</span>
        <div>
          <b>Publica este flujo en una dirección web</b>
          <small title="Autenticación por Bearer o firma X-Hub-Signature-256 · cuenta del Llavero wh:${esc(f.id)}">Otras aplicaciones podrán llamarlo. Cada petición debe traer la clave del flujo, guardada en el Llavero de macOS.</small>
        </div>
      </div>
      <div class="fl-v2-ep-acciones">
        ${detencion?.incierta
          ? '<span class="chip fl-v2-ssl-chip" role="status">Detención sin confirmar</span>'
          : badgeNivelSslHtml(est)}
        ${detencion?.sinGuardar ? '<span class="chip" role="status">Preferencia sin guardar</span>' : ''}
        ${activo
          ? `<button type="button" class="boton" data-fl-v2="republicar" ${publicarDeshabilitado ? 'disabled' : ''}>${IC.recargar} Aplicar cambios</button>`
          : `<button type="button" class="boton primario" data-fl-v2="publicar-ep" ${publicarDeshabilitado ? 'disabled' : ''}>${IC.rayo} ${publicando ? 'Publicando…' : 'Publicar'}</button>`}
        ${activo || publicando || deteniendo || reintentar
          ? `<button type="button" class="boton fl-btn-apagar" data-fl-v2="detener-ep" ${deteniendo ? 'disabled' : ''}>${IC.parar} ${deteniendo ? 'Dejando de publicar…' : reintentar ? 'Reintentar detención' : 'Dejar de publicar'}</button>`
          : ''}
      </div>
    </div>

    <div class="fl-v2-url-barra${activo ? ' activo' : ''}">
      <span class="fl-v2-metodo-tag">${esc((ep.metodos || ['POST']).join(' · '))}</span>
      <code class="fl-v2-url-txt">${esc(urlMostrar)}</code>
      ${activo ? `<button type="button" class="boton" data-fl-v2="copiar-url" title="Copiar la dirección web del flujo">${IC.copiar} Copiar dirección</button>` : ''}
      <button type="button" class="boton fl-btn-mas" data-fl-v2="mas-copiar" aria-haspopup="menu" aria-label="Copiar un comando de ejemplo" title="Copiar un comando de ejemplo">${IC.puntos}</button>
    </div>

    ${activo && (est.url_publica || est.url_lan) ? `<div class="fl-v2-urls-alt">
      ${est.url_publica ? `<span><b>Pública SSL:</b> <code>${esc(est.url_publica)}</code></span>` : ''}
      ${est.url_lan ? `<span><b>LAN:</b> <code>${esc(est.url_lan)}</code></span>` : ''}
      <span><b>Localhost:</b> <code>${esc(est.url_local)}</code></span>
    </div>` : ''}

    ${tunelSinElegir ? `<div class="fl-v2-aviso-ssl" role="status">
      ${IC.candado}
      <span><b>El túnel público ahora se activa sólo si lo eliges.</b> Este endpoint tenía guardado «${tunelSinElegir}» y no abre ningún túnel hasta que lo confirmes.</span>
      <button type="button" class="boton" data-fl-v2="tunel-elegir">Activar «${tunelSinElegir}»</button>
      <button type="button" class="boton" data-fl-v2="tunel-local">Dejar sólo local</button>
    </div>` : ''}

    ${usaCloudflare && (FL_V2.errorFirma[f.id] || FL_V2.firma?.firmaVerificada === false)
      ? htmlAvisoFirmaCloudflared({ detalle: FL_V2.errorFirma[f.id] || FL_V2.firma?.detalle, attrs: (accion) => `data-fl-v2="firma-${accion}"` })
      : ''}
    ${usaCloudflare && !herr.cloudflared && !FL_V2.firma?.instalado && !FL_V2.errorFirma[f.id] ? `<div class="fl-v2-aviso-ssl">
      ${IC.candado}
      <span><b>Túnel HTTPS de Cloudflare:</b> para abrirlo, este Mac necesita un <code>cloudflared</code> firmado por Cloudflare Inc. ${NOTA_FIRMA_REEMPAQUETADA}</span>
      <button type="button" class="boton" data-fl-v2="firma-reinstalar">Instalar binario oficial</button>
    </div>` : ''}

    <div class="fl-v2-grid fl-v2-grid-split" style="--fl-pct-ep:${Math.min(74, Math.max(26, +pref('flPctEpCols', 52) || 52))}%">
      <section class="fl-v2-panel fl-v2-col-izq">
        <h3 class="fl-v2-subtit">${IC.candado}<span>Acceso y límites</span></h3>
        <div class="fl-v2-ep-grupo">
          <h4>Acceso</h4>
          <div class="fl-v2-ep-campos">
            ${campoRadiosFlujoHtml('Quién puede llegar a esta dirección', radiosFlujoHtml('ep', 'modoTunel', modoTunel, [
              ['local', 'Sólo este Mac'],
              ['auto', 'Automático'],
              ['cloudflared', 'Cloudflare'],
              ['tailscale', 'Tailscale'],
            ], { etiqueta: 'Quién puede llegar a esta dirección', segmentado: true, describe: ayudaTunel ? 'fl-v2-tunel-ayuda' : '' }),
            ayudaTunel ? `<p class="ayuda" id="fl-v2-tunel-ayuda">${esc(ayudaTunel)}</p>` : '')}
            ${campoRadiosFlujoHtml('Tipo de petición que acepta', radiosFlujoHtml('ep', 'metodos', (ep.metodos || []).includes('GET') ? 'GET,POST' : 'POST', [
              ['POST', 'Sólo envíos', '', 'Sólo POST'],
              ['GET,POST', 'Envíos y consultas', '', 'GET y POST'],
            ], { etiqueta: 'Tipo de petición que acepta', segmentado: true }))}
          </div>
        </div>

        <div class="fl-v2-ep-grupo">
          ${modoTunel !== 'local' || ep.permitirLan ? campoApagadoPublicacion('ep-plazo', ep.plazo, est?.vence_ms) : ''}
          <h4>Límites de ejecución</h4>
          <div class="fl-v2-ep-campos fl-v2-limites">
            <label>Peticiones por minuto
              <input type="number" class="campo" data-v2-ep="maxRpm" min="1" max="600" value="${esc(ep.maxRpm || 30)}">
            </label>
            <label title="Concurrencia máxima">A la vez, como máximo
              <input type="number" class="campo" data-v2-ep="maxConcurrencia" min="1" max="16" value="${esc(ep.maxConcurrencia || 4)}">
            </label>
            <label title="Timeout HTTP">Espera máxima, en segundos
              <input type="number" class="campo" data-v2-ep="timeoutSeg" min="5" max="900" value="${esc(ep.timeoutSeg || 180)}">
            </label>
          </div>
        </div>

        <div class="fl-v2-ep-grupo">
          <h4>Permisos y autenticación</h4>
          ${campoRadiosFlujoHtml('Qué pueden hacer los agentes cuando la petición viene de fuera', radiosFlujoHtml('ep', 'techoPermisoHttp', ep.techoPermisoHttp === 'nodo' ? 'nodo' : 'plan', [
            ['plan', 'Sólo leer y analizar', 'Recomendado para peticiones externas', 'Modo plan'],
            ['nodo', 'Lo que permita cada paso', 'Cada agente usa sus propios permisos', 'Permisos de cada nodo'],
          ], { etiqueta: 'Qué pueden hacer los agentes cuando la petición viene de fuera', describe: 'fl-v2-permiso-ayuda' }))}

          <p class="ayuda" id="fl-v2-permiso-ayuda">Con «Sólo leer y analizar», una petición externa no puede modificar archivos.</p>
          <div class="aj-toggle-card fl-wt-card">
            <div>
              <b>${IC.enlace} Permitir peticiones desde tu red local (LAN)</b>
              <small>${herr.ip_lan ? `IP LAN detectada: ${esc(herr.ip_lan)} (sigue exigiendo Bearer o HMAC válido)` : 'Abre escucha en la interfaz local además de 127.0.0.1'}</small>
            </div>
            <button type="button" class="interruptor-ui${ep.permitirLan ? ' on' : ''}" role="switch" aria-label="Permitir peticiones desde tu red local" aria-checked="${!!ep.permitirLan}" data-fl-v2="toggle-lan"></button>
          </div>

          <div class="fl-v2-secreto-box">
            <div>
              <b>${IC.llave} Secreto en Llavero de macOS</b>
              <small>Cuenta <code>wh:${esc(f.id)}</code> · ${esc(est?.pista_secreto || (est?.tiene_secreto ? 'wh_•••••••• (guardado)' : 'Se genera automáticamente al publicar o copiar'))}</small>
            </div>
            <div class="fl-v2-sec-btns">
              <button type="button" class="boton" data-fl-v2="copiar-secreto" title="Copiar secreto al portapapeles sin exponerlo en pantalla">${IC.copiar} Copiar</button>
              <button type="button" class="boton" data-fl-v2="rotar-secreto" title="Generar un secreto nuevo de 192 bits e invalidar el anterior">${IC.recargar} Rotar</button>
            </div>
          </div>
        </div>

        <div class="fl-v2-runtimes">
          <span class="chip ${herr.python3 ? 'bien' : ''}">${IC.codigo} Python3: ${herr.python3 ? 'listo' : 'no detectado'}</span>
          <span class="chip ${herr.rustc ? 'bien' : ''}">${IC.codigo} Rustc: ${herr.rustc ? 'listo (<2ms caché)' : 'no detectado'}</span>
          <span class="chip ${herr.cloudflared ? 'bien' : ''}">${IC.candado} Cloudflared: ${herr.cloudflared ? 'listo' : 'no instalado'}</span>
          ${chipFirmaCloudflared(FL_V2.firma)}
        </div>
      </section>

      ${divisorFlujoHtml('ep-cols', 'fl-div-ep')}

      <section class="fl-v2-panel fl-v2-col-der">
        <h3 class="fl-v2-subtit">${IC.rayo}<span>Prueba rápida</span></h3>
        <p class="fl-v2-probador-ayuda">${activo ? 'Envía una petición real a la dirección publicada o prueba el flujo sin pasar por la web.' : 'Prueba el flujo antes de publicarlo.'}</p>
        <label title="Cuerpo JSON de la petición de prueba">Datos de prueba
          <textarea class="campo fl-v2-code fl-area-prueba" id="fl-v2-test-json" data-v2-test-json="1" spellcheck="false">${esc(payloadPruebaPorDefectoV2(f))}</textarea>
        </label>
        <div class="fl-v2-test-bar">
          <label class="fl-v2-chk">
            <input type="checkbox" data-v2-ep="usarHmacPrueba" ${ep.usarHmacPrueba ? 'checked' : ''}>
            <span>Firmar prueba con HMAC-SHA256</span>
          </label>
          ${activo ? `<button type="button" class="boton" data-fl-v2="probar-seco">Probar sin la web</button>` : ''}
          <button type="button" class="boton${activo ? ' primario' : ''}" id="fl-v2-btn-probar" data-fl-v2="probar-ep">
            ${IC.play} ${activo ? 'Enviar petición de prueba' : 'Probar sin publicar'}
          </button>
        </div>
        <div class="fl-v2-nota">
          Desde cualquier chat de Claude, Codex o Antigravity también puedes consumir este mismo pipeline escribiendo <code>/flujo @${esc(slugDeFlujo(f))} tu consulta</code>.
        </div>
      </section>
    </div>

    <section class="fl-v2-logs-sec">
      <div class="fl-v2-logs-top">
        <div class="fl-v2-subtit">${IC.pulso}<span>Peticiones y ejecuciones (<b id="fl-v2-logs-count">${(FL_V2.logs[f.id] || []).length}</b>)</span></div>
        ${(FL_V2.logs[f.id] || []).length ? `<button type="button" class="boton" data-fl-v2="limpiar-logs">${IC.basura} Limpiar historial</button>` : ''}
      </div>
      <div id="fl-v2-logs-slot" class="fl-v2-logs-lista">${logsEndpointHtmlV2(f)}</div>
    </section>
  </div>`;
}

async function copiarCurlFlujoV2(f, usarHmac) {
  const ep = asegurarCfgEndpointFlujo(f);
  const metodo = (ep.metodos || ['POST']).includes('POST') ? 'POST' : (ep.metodos?.[0] || 'POST');
  const ej = payloadPruebaPorDefectoV2(f).trim();
  await llamar('flujo_v2_copiar_curl', {
    flujoId: f.id,
    url: FL_V2.estados[f.id]?.url_principal || null,
    metodo,
    ejemploJson: ej,
    usarHmac,
  });
  tostada(`Comando curl (${usarHmac ? 'HMAC-SHA256' : 'Bearer'}) copiado al portapapeles`, 2600);
}

async function repetirEjecucionV2(f, logId) {
  const hit = (FL_V2.logs[f.id] || []).find((x) => x.id === logId);
  if (!hit) return;
  const cuerpoOrig = hit.entrada?.body !== undefined ? hit.entrada.body : hit.entrada;
  await ejecutarPruebaEndpointV2(f, {
    forzarSeco: !FL_V2.estados[f.id]?.activo,
    entradaOverride: cuerpoOrig,
  });
}

function abrirMenuEjecucionV2(f, logId, x, y, ancla = null) {
  const item = (FL_V2.logs[f.id] || []).find((o) => o.id === logId);
  if (!item) return;
  const z = typeof zoomActual === 'function' ? zoomActual() : 1;
  const abierto = (FL_V2.logAbierto[f.id] || FL_V2.logs[f.id]?.[0]?.id) === logId;
  const textoDe = (v) => (typeof v === 'string' ? v : JSON.stringify(v, null, 2));
  const copiar = (v, aviso) => llamar('flujo_v2_copiar_texto', { texto: textoDe(v) ?? '' }).then(() => tostada(aviso, 2000)).catch(() => {});
  abrirMenu(x / z, y / z, [
    { texto: abierto ? 'Ocultar el detalle' : 'Ver el detalle', icono: 'ojo', accion: () => { FL_V2.logAbierto[f.id] = abierto ? '' : logId; refrescarLogsEndpointDomV2(f.id); } },
    !item.enCurso && { texto: 'Repetir con esta entrada', icono: 'recargar', accion: () => repetirEjecucionV2(f, logId) },
    typeof abrirCorridas === 'function' && { texto: 'Ver paso a paso…', icono: 'reloj', accion: () => abrirCorridas(f.id).then(() => typeof elegirCorrida === 'function' && elegirCorrida(logId)) },
    '-',
    { texto: 'Copiar la entrada', icono: 'copiar', accion: () => copiar(item.entrada, 'Entrada copiada') },
    !item.enCurso && { texto: 'Copiar la salida', icono: 'copiar', accion: () => copiar(item.salida, 'Salida copiada') },
  ].filter(Boolean));
  marcarAnclaMenuFlujos(ancla);
}

document.addEventListener('DOMContentLoaded', () => {
  invoke('flujo_v2_estado', {})
    .then((g) => {
      for (const ep of g?.endpoints || []) {
        if (ep?.flujo_id && !FL_V2.revisionesEstado.has(ep.flujo_id)) FL_V2.estados[ep.flujo_id] = ep;
      }
      if (typeof pintarTiras === 'function') pintarTiras();
      if (typeof pintarLateral === 'function') pintarLateral();
    })
    .catch(() => {});

  const vf = $('#vista-flujos');
  if (!vf) return;

  vf.addEventListener('click', async (e) => {
    const f = flujoDe(FL.sel);
    if (!f) return;

    const addDet = e.target.closest('[data-agregar-det]');
    if (addDet) {
      const tipo = addDet.dataset.agregarDet;
      if (!NODOS_DETERMINISTAS[tipo]) return;
      const pos = posicionAutoNodo(f, tipo);
      const n = nodoDeterministaNuevo(tipo, pos.x, pos.y);
      let baseRol = n.rol, k = 2;
      while (f.nodos.some((o) => o.rol === n.rol)) n.rol = `${baseRol}-${k++}`;
      f.nodos.push(n);
      guardarFlujo(f);
      FL.nodoSel = n.id;
      FL._nodoRecien = n.id;
      setTimeout(() => { if (FL._nodoRecien === n.id) FL._nodoRecien = null; }, 900);
      pintarFlujos(f.id);
      return;
    }

    const delArista = e.target.closest('[data-borrar-arista]');
    if (delArista) {
      e.stopPropagation();
      desconectarAristaFlujo(f, delArista.dataset.borrarArista);
      tostada('Conexión eliminada', 1600);
      pintarFlujos(f.id);
      return;
    }

    const btn = e.target.closest('[data-fl-v2]');
    if (!btn) return;
    const acc = btn.dataset.flV2;

    if (acc === 'mas-log') {
      const r = btn.getBoundingClientRect();
      return abrirMenuEjecucionV2(f, btn.dataset.logId, r.left, r.bottom + 4, btn);
    }
    if (acc === 'mas-copiar') {
      const r = btn.getBoundingClientRect();
      const z = typeof zoomActual === 'function' ? zoomActual() : 1;
      abrirMenu(r.left / z, (r.bottom + 4) / z, [
        { seccion: 'Copiar un comando de ejemplo' },
        { texto: 'Con la clave del flujo', icono: 'copiar', sub: 'curl Bearer', accion: () => copiarCurlFlujoV2(f, false) },
        { texto: 'Firmado', icono: 'candado', sub: 'curl HMAC', accion: () => copiarCurlFlujoV2(f, true) },
      ]);
      return marcarAnclaMenuFlujos(btn);
    }

    if (acc === 'agregar-regla') {
      const n = f.nodos.find((o) => o.id === FL.nodoSel);
      if (!n) return;
      const cfg = asegurarCfgNodoDeterminista(n);
      const idxSig = (cfg.reglas || []).length + 1;
      cfg.reglas.push(
        n.tipo === 'condicion_switch'
          ? { puerto: `caso_${idxSig}`, ruta: 'body.evento', op: '==', valor: '' }
          : { ruta: 'body.mensaje', op: 'not_empty', valor: '' },
      );
      guardarFlujo(f);
      pintarFlujos(f.id);
      return;
    }

    if (acc === 'quitar-regla') {
      const n = f.nodos.find((o) => o.id === FL.nodoSel);
      if (!n) return;
      const cfg = asegurarCfgNodoDeterminista(n);
      const idx = parseInt(btn.dataset.idx, 10);
      if (!isNaN(idx) && cfg.reglas.length > 1) {
        cfg.reglas.splice(idx, 1);
        f.conexiones = conexionesValidasFlujo(f);
        guardarFlujo(f);
        pintarFlujos(f.id);
      }
      return;
    }

    if (acc === 'publicar-ep' || acc === 'republicar') {
      await publicarEndpointFlujoV2(f).catch(() => {});
      return;
    }
    if (acc === 'tunel-elegir') {
      await elegirTunelEndpointV2(f, asegurarCfgEndpointFlujo(f).modoTunel).catch(() => {});
      return;
    }
    if (acc === 'tunel-local') {
      await elegirTunelEndpointV2(f, 'local').catch(() => {});
      return;
    }
    if (acc === 'firma-local') {
      asegurarCfgEndpointFlujo(f).modoTunel = 'local';
      FL_V2.errorFirma[f.id] = '';
      guardarFlujo(f);
      await publicarEndpointFlujoV2(f).catch(() => {});
      return;
    }
    if (acc === 'firma-reinstalar') {
      btn.disabled = true;
      try {
        tostada('Descargando la release oficial de cloudflared…', 3200);
        await reinstalarCloudflaredFirmado();
        FL_V2.errorFirma[f.id] = '';
        if (FL_V2.estados[f.id]?.activo) await publicarEndpointFlujoV2(f);
        else {
          await refrescarEstadoEndpointFlujoV2(f);
          tostada('cloudflared verificado y listo', 3000);
        }
      } catch (e) {
        if (esErrorFirmaCloudflared(e)) FL_V2.errorFirma[f.id] = String(e.message || e);
        else avisarErrorFlujo('No se pudo instalar cloudflared', e, () => $('#vista-flujos [data-fl-v2="firma-reinstalar"]')?.click());
        pintarFlujos(f.id);
      }
      return;
    }
    if (acc === 'detener-ep') {
      await detenerEndpointFlujoV2(f);
      return;
    }
    if (acc === 'toggle-lan') {
      const ep = asegurarCfgEndpointFlujo(f);
      ep.permitirLan = !ep.permitirLan;
      guardarFlujo(f);
      if (FL_V2.estados[f.id]?.activo) await publicarEndpointFlujoV2(f);
      else pintarFlujos(f.id);
      return;
    }
    if (acc === 'copiar-url') {
      const url = FL_V2.estados[f.id]?.url_principal;
      if (url) {
        await llamar('flujo_v2_copiar_texto', { texto: url });
        tostada('URL del endpoint copiada al portapapeles', 2200);
      }
      return;
    }
    if (acc === 'copiar-secreto') {
      const r = await llamar('flujo_v2_copiar_secreto', { flujoId: f.id });
      await refrescarEstadoEndpointFlujoV2(f);
      tostada(`Secreto copiado (${r?.pista_secreto || 'Llavero'})`, 2400);
      return;
    }
    if (acc === 'rotar-secreto') {
      const conf = await dialogo({
        titulo: '¿Rotar secreto del Webhook?',
        texto: 'Se generará una nueva llave aleatoria en el Llavero de macOS y cualquier cliente externo con el token anterior recibirá HTTP 401 de inmediato.',
        botones: [{ texto: 'Cancelar', valor: null }, { texto: 'Rotar secreto', valor: 1, clase: 'peligro' }],
      });
      if (!conf.boton) return;
      const r = await llamar('flujo_v2_rotar_secreto', { flujoId: f.id });
      await refrescarEstadoEndpointFlujoV2(f);
      tostada(`Secreto rotado (${r?.pista_secreto || ''})`, 2600);
      return;
    }
    if (acc === 'copiar-curl-bearer' || acc === 'copiar-curl-hmac') {
      await copiarCurlFlujoV2(f, acc === 'copiar-curl-hmac');
      return;
    }
    if (acc === 'probar-ep') {
      await ejecutarPruebaEndpointV2(f, { forzarSeco: false });
      return;
    }
    if (acc === 'probar-seco') {
      await ejecutarPruebaEndpointV2(f, { forzarSeco: true });
      return;
    }
    if (acc === 'abrir-log') {
      const lid = btn.dataset.logId;
      FL_V2.logAbierto[f.id] = FL_V2.logAbierto[f.id] === lid ? '' : lid;
      refrescarLogsEndpointDomV2(f.id);
      return;
    }
    if (acc === 're-ejecutar-log') {
      await repetirEjecucionV2(f, btn.dataset.logId);
      return;
    }
    if (acc === 'limpiar-logs') {
      clearTimeout(_timersLogsV2Disco.get(f.id));
      _timersLogsV2Disco.delete(f.id);
      FL_V2.logs[f.id] = [];
      delete FL_V2.logAbierto[f.id];
      invoke('flujo_v2_limpiar_logs', { flujoId: f.id }).catch(() => {});
      refrescarLogsEndpointDomV2(f.id);
    }
  });

  vf.addEventListener('contextmenu', (e) => {
    const cab = e.target.closest('.fl-v2-log-cab[data-log-id]');
    const f = flujoDe(FL.sel);
    if (!cab || !f) return;
    e.preventDefault();
    abrirMenuEjecucionV2(f, cab.dataset.logId, e.clientX, e.clientY, cab);
  });

  vf.addEventListener('input', (e) => {
    const t = e.target;
    const f = flujoDe(FL.sel);
    if (!f) return;
    if (t.dataset.v2TestJson) {
      FL_V2.borradorPrueba[f.id] = t.value;
    }
  });

  vf.addEventListener('change', async (e) => {
    const t = e.target;
    const f = flujoDe(FL.sel);
    if (!f) return;

    if (t.dataset.v2Ep) {
      if (t.matches('input[type="number"], input[type="checkbox"]')) {
        const ep = asegurarCfgEndpointFlujo(f);
        const k = t.dataset.v2Ep;
        if (k === 'usarHmacPrueba') ep.usarHmacPrueba = !!t.checked;
        else ep[k] = parseInt(t.value, 10) || ep[k];
        guardarFlujo(f);
        if (k !== 'usarHmacPrueba' && FL_V2.estados[f.id]?.activo) await publicarEndpointFlujoV2(f, { silencioso: false });
        return;
      }
      const k = t.dataset.v2Ep;
      if (k === 'modoTunel') return elegirTunelEndpointV2(f, t.value);
      await aplicarCampoEndpointV2(f, k, t.value, t.checked);
      if (k === 'plazo' && FL.sel === f.id && !t.isConnected && document.activeElement === document.body) {
        vf.querySelector('input[name="ep-plazo"]:checked')?.focus({ preventScroll: true });
      }
      return;
    }

    const n = f.nodos.find((o) => o.id === FL.nodoSel);
    if (!n) return;

    if (t.dataset.v2ConectarPuerto) {
      conectarNodosFlujo(f, n.id, t.dataset.v2ConectarPuerto, t.value);
      pintarFlujos(f.id);
      return;
    }

    if (t.dataset.v2Cfg && esNodoDeterminista(n)) {
      aplicarCfgNodoV2(f, n, t.dataset.v2Cfg, t.value);
      return;
    }

    if (t.dataset.v2Regla && esNodoDeterminista(n)) {
      const cfg = asegurarCfgNodoDeterminista(n);
      const [idxStr, campo] = t.dataset.v2Regla.split(':');
      const idx = parseInt(idxStr, 10);
      if (!isNaN(idx) && cfg.reglas?.[idx]) {
        const puertoAnt = cfg.reglas[idx].puerto;
        cfg.reglas[idx][campo] = campo === 'puerto'
          ? (slug(t.value).replace(/-/g, '_') || `caso_${idx + 1}`)
          : t.value;
        if (campo === 'puerto' && n.tipo === 'condicion_switch' && puertoAnt && Array.isArray(f.conexiones)) {
          const pAntNorm = slug(puertoAnt).replace(/-/g, '_');
          const pNuevoNorm = cfg.reglas[idx].puerto;
          for (const c of f.conexiones) {
            if (c.de === n.id && c.puerto === pAntNorm) c.puerto = pNuevoNorm;
          }
        }
        guardarFlujo(f);
        pintarFlujos(f.id);
      }
    }
  });
});
