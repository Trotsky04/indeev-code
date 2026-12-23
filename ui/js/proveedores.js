/* Proveedores, modelos y nivel de esfuerzo. */

const COMANDOS_CODEX = [
  { name: 'flujo', description: 'Despertar y consultar a un flujo experto reutilizable desde este chat', argumentHint: '@<flujo> <pregunta>' },
  { name: 'compact', description: 'Compactar la conversación para liberar ventana de contexto' },
  { name: 'review', description: 'Revisar los cambios sin confirmar del repositorio' },
  { name: 'model', description: 'Cambiar el modelo de Codex en este chat', argumentHint: '<modelo>' },
  { name: 'effort', description: 'Cambiar el esfuerzo de razonamiento', argumentHint: '<low|medium|high|xhigh>' },
  { name: 'status', description: 'Cuota de Codex: ventana semanal y créditos' },
];

const COMANDOS_ANTIGRAVITY = [
  { name: 'flujo', description: 'Despertar y consultar a un flujo experto reutilizable desde este chat', argumentHint: '@<flujo> <pregunta>' },
  { name: 'model', description: 'Cambiar el modelo en este chat', argumentHint: '<modelo>' },
  { name: 'effort', description: 'Cambiar el esfuerzo de razonamiento', argumentHint: '<low|medium|high|xhigh>' },
  { name: 'plan', description: 'Planear paso a paso antes de ejecutar cambios', argumentHint: '[tarea]' },
  { name: 'grill-me', description: 'Entrevista rápida pregunta por pregunta para alinear decisiones', argumentHint: '[tarea]' },
  { name: 'goal', description: 'Trabajar de forma autónoma hasta verificar la meta completa', argumentHint: '<objetivo>' },
  { name: 'boost', description: 'Razonamiento profundo multi-perspectiva con verificación rigurosa', argumentHint: '<tarea>' },
  { name: 'browser', description: 'Delegar navegación, pruebas web y capturas al subagente browser', argumentHint: '<tarea>' },
  { name: 'compact', description: 'Resumir la conversación para liberar ventana de contexto', argumentHint: '[mensaje]' },
  { name: 'learn', description: 'Guardar una corrección o aprendizaje como regla o skill persistente', argumentHint: '[instrucción]' },
  { name: 'swarm', description: 'Coordinar un enjambre de agentes sobre un tablero compartido', argumentHint: '<tarea>' },
  { name: 'teamwork', description: 'Lanzar un equipo colaborativo de agentes autónomos', argumentHint: '<tarea>' },
];

const PROV = {
  claude: {
    nombre: 'Claude', color: '#d97757', letra: 'A', disponible: true,
    controlesEnVivo: true, rapido: true, iterm: true, prefCuota: 'cuotaClaude',
    guinos: [
      'Claudeando', 'Combobulando', 'Descombobulando', 'Espeleologando',
      'Reticulando splines', 'Percolando', 'Marinándose en contexto', 'Elucubrando',
      'Alquimizando tokens', 'Flibbertigibbeteando', 'Decantando sinapsis', 'Silogizando',
      'Cogitando', 'Cavilando', 'Concoctando', 'Desenmarañando', 'Antropizando', 'Destilando heurísticas',
    ],
    esfuerzos: [['', 'Esfuerzo · auto'], ['low', 'Bajo'], ['medium', 'Medio'], ['high', 'Alto'], ['xhigh', 'Muy alto'], ['max', 'Máximo']],
    comandos: () => [...E.comandos.values()],
    leerCuota: async () => parsearUsoClaude(await invoke('uso_claude')),
  },
  codex: {
    nombre: 'Codex', color: '#10a37f', letra: 'O', disponible: false,
    controlesEnVivo: false, rapido: false, iterm: true, prefCuota: 'cuotaCodex',
    guinos: [
      'Codexeando', 'Arbolizando el AST', 'Desensamblando', 'Sudo-pensando',
      'Transpilando neuronas', 'Bitwiseando', 'Recompilando chakras', 'Tokenizando el vacío',
      'Garbage-colectando dudas', 'Desreferenciando', 'Tensorizando', 'Hasheando conjeturas',
      'Vectorizando', 'Desofuscando', 'Kernelizando', 'Recursivando', 'Punterizando', 'Alineando registros',
    ],
    esfuerzos: [['', 'Esfuerzo · auto'], ['low', 'Bajo'], ['medium', 'Medio'], ['high', 'Alto'], ['xhigh', 'Muy alto']],
    comandos: () => COMANDOS_CODEX,
    leerCuota: async () => parsearCuotaCodex(await invoke('codex_leer', { metodo: 'account/rateLimits/read', params: {} })),
  },
  gemini: {
    nombre: 'Antigravity', color: '#4c8bf5', letra: 'G', disponible: false,
    controlesEnVivo: false, rapido: false, iterm: false, comandosPropios: true, prefCuota: 'cuotaGemini',
    guinos: [
      'Antigravitando', 'Levitando tokens', 'Ionizando carbono', 'Sublimando neón',
      'Curvando el espacio-tiempo', 'Cero-geando', 'Acelerando taquiones', 'Superponiendo qubits',
      'Flotando en órbita', 'Desorbitando bugs', 'Fusionando hidrógeno', 'Ingravitando',
      'Refractando fotones', 'Magnetizando tensores', 'Saltando al hiperespacio',
      'Colapsando la función de onda', 'Desgravitando', 'Teletransportando ideas',
    ],
    esfuerzos: [['', 'Esfuerzo · auto']],
    comandos: () => {
      const base = E.cuentaGemini?.harness === 'antigravity' ? COMANDOS_ANTIGRAVITY : [{ name: 'model', description: 'Cambiar el modelo en este chat', argumentHint: '<modelo>' }];
      const mapa = new Map(base.map((c) => [c.name, c]));
      for (const c of E.comandosGemini || []) if (c?.name) mapa.set(c.name, { ...mapa.get(c.name), ...c });
      return [...mapa.values()];
    },
    leerCuota: async () => {
      const c = await refrescarAntigravity({ sinRepintar: true });
      return parsearCuotaAntigravity(c || E.cuentaGemini);
    },
  },
};
const provDe = (x) => PROV[x?.proveedor] || PROV.claude;
const nombreProv = (x) => provDe(x).nombre;

const PRESUPUESTO_TRASPASO = 18000;
const neutralizarSlash = (s) => String(s ?? '').replace(/(?<=^|\s)\/(?=[^\s/]+(?:\s|$))/gu, '/\u2060');

function lineaTraspaso(m, completo = false) {
  if (m.efimero) return '';
  const referencia = m.seq ? ` [texto completo en historial; consulta \`mcp__gestor__historial(desde: ${m.seq})\`]` : ' [texto completo en el historial]';
  const cabeza = (s, n) => { s = neutralizarSlash(s); return s.length > n ? s.slice(0, n) + '…' + referencia : s; };

  const cola = (s, n) => { s = neutralizarSlash(s); return s.length > n ? `…(truncado; consulta \`mcp__gestor__historial(desde: ${m.seq || 1})\`)\n` + s.slice(-n) : s; };
  const lim = completo ? 12000 : 3000;
  const etiquetaSeq = m.seq ? ` [#${m.seq}]` : '';
  if (m.rol === 'usuario') return `## Persona${etiquetaSeq}\n${cabeza(m.texto, lim)}`;
  if (m.rol === 'asistente') {
    const pClave = typeof claveProvMensaje === 'function' ? claveProvMensaje(m.prov, '') : m.prov;
    const pNom = PROV[pClave]?.nombre || m.prov || 'asistente';
    const mod = m.modelo ? nombreModeloChat(pClave, m.modelo) : '';
    return `## Agente (${mod ? `${pNom} - ${mod}` : pNom})${etiquetaSeq}\n${cabeza(m.texto, lim)}`;
  }
  if (m.rol === 'herramienta') {
    const e = m.entrada || {};
    const arg = e.command || e.CommandLine || e.file_path || e.Path || e.pattern || e.url || e.description || '';
    const limRes = completo ? 1500 : 280;
    return `- herramienta ${m.nombre || 'tool'}${etiquetaSeq}${arg ? `: ${cabeza(arg, 200)}` : ''}${m.resultado ? ` → ${cola(m.resultado, limRes)}` : ''}${m.error ? ' (error)' : ''}`;
  }
  return '';
}

function textoTraspaso(ms, desde, { convId = null } = {}) {
  const utiles = (ms || []).filter((m) => !m.efimero && ['usuario', 'asistente', 'herramienta'].includes(m.rol));
  const conversacion = utiles.map((m, i) => i).filter((i) => utiles[i].rol === 'usuario' || utiles[i].rol === 'asistente');
  const completos = new Set(conversacion.slice(-4));
  const lineas = utiles.map((m, i) => lineaTraspaso(m.seq ? m : { ...m, seq: i + 1 }, completos.has(i))).filter(Boolean);
  if (!lineas.length) return '';
  let total = 0;
  const fin = [];
  for (let i = lineas.length - 1; i >= 0; i--) {
    if (total + lineas[i].length > PRESUPUESTO_TRASPASO && fin.length > 0) break;
    fin.unshift(lineas[i]);
    total += lineas[i].length;
  }
  const omitidas = lineas.length - fin.length;
  const conservaPrimera = omitidas > 0 && !fin.includes(lineas[0]);
  const cantidadOmitida = omitidas - (conservaPrimera ? 1 : 0);
  const primeraOmitidaIndice = conservaPrimera ? 1 : 0;
  const primeraOmitida = utiles[primeraOmitidaIndice]?.seq || primeraOmitidaIndice + 1;
  const notaHistorial = cantidadOmitida > 0
    ? `…(${cantidadOmitida} entradas anteriores omitidas por presupuesto; historial íntegro desde mensaje #${primeraOmitida || 1}: usa \`mcp__gestor__historial\`${convId ? ` con id="${convId}"` : ''} o \`gestor historial${convId ? ' ' + convId : ''} --desde ${primeraOmitida || 1}\`)…`
    : '';
  const cabeza = conservaPrimera ? [lineas[0], notaHistorial] : (cantidadOmitida > 0 ? [notaHistorial] : []);
  return `${desde}\n\n${[...cabeza, ...fin].join('\n\n')}`;
}

function separarModeloAntigravity(id) {
  const s = String(id || '').trim();
  if (!s || /^gemini-pro-orchestrator/i.test(s)) return { base: s, esfuerzo: '' };
  const m = s.match(/^(.+?)-(low|medium|high|xhigh|max)$/i);
  return m ? { base: m[1], esfuerzo: m[2].toLowerCase() } : { base: s, esfuerzo: '' };
}

function ajustesDeProveedor(x) {
  const a = x.ajustesProv?.[x.proveedor] || {};
  x.modelo = a.modelo ?? pref(`modelo:${x.proveedor}`, '');
  x.esfuerzo = a.esfuerzo ?? pref(`esfuerzo:${x.proveedor}`, '');
  if (x.proveedor === 'gemini' && E.cuentaGemini?.harness === 'antigravity' && x.modelo) {
    const sp = separarModeloAntigravity(x.modelo);
    if (sp.esfuerzo && (E.geminiModelos || []).some((m) => m.id === sp.base)) {
      x.modelo = sp.base;
      if (!x.esfuerzo) x.esfuerzo = sp.esfuerzo;
    }
  }
}

async function cambiarProveedor(x, nuevo) {
  if (nuevo === x.proveedor || !daemonPropietario()) return relevarProveedor(x, nuevo);
  const soltar = await retenerColaDaemon(x);
  try {
    await relevarProveedor(x, nuevo);
  } finally {
    await soltar();
  }
}

async function relevarProveedor(x, nuevo) {
  if (nuevo === x.proveedor) return;
  x._recibiendoContexto = (x._recibiendoContexto || 0) + 1;
  try {
    pintarEstado(x);
    return await transferirContextoDeProveedor(x, nuevo);
  } finally {
    x._recibiendoContexto--;
    if (E.hilos.get(x.id) === x) pintarEstado(x);
  }
}

async function transferirContextoDeProveedor(x, nuevo, recuperado = null) {
  (x.ajustesProv ||= {})[x.proveedor] = { modelo: x.modelo, esfuerzo: x.esfuerzo };
  if (nuevo === x.proveedor) return;
  const anterior = x.proveedor;
  if (!recuperado && !x.sessionId && !x.mensajes.some((m) => !m.efimero && (m.rol === 'usuario' || m.rol === 'asistente'))) {
    x.proveedor = nuevo; fijarPref('proveedor', nuevo); ajustesDeProveedor(x);
    if (x.conv && typeof registrarConversacion === 'function') await registrarConversacion(x, { forzar: false, volcar: false }).catch(() => {});
    pintarProveedor(x); pintarCabeceraHilo(x); pintarMensajes(x); return;
  }
  if (x.estado !== 'inactivo') {
    clearTimeout(x._tKeepWarm);
    x._tKeepWarm = 0;
    x.cerradas.add(x.gen);
    await invoke('hilo_cerrar', { hilo: hiloIdDeMotor(x), conservarTerminales: true }).catch(() => {});
    x.estado = 'inactivo';
  }

  await registrarConversacion(x, { forzar: true, volcar: true });
  x.sesiones ||= {};
  if (x.sessionId) x.sesiones[anterior] = { id: x.sessionId, hastaSeq: x.ultimoSeq || 0 };

  const previa = x.sesiones[nuevo];
  const delta = previa ? mensajesDesdeSeq(x, previa.hastaSeq || 0) : x.mensajes;
  const intro = previa
    ? `[Contexto: mientras no estabas, la persona siguió esta conversación con ${PROV[anterior].nombre}. Esto es únicamente lo que ocurrió desde tu último turno:]`
    : `[Contexto: esta conversación empezó con ${PROV[anterior].nombre} y la persona la continúa contigo. Esto es lo trabajado hasta ahora; continúa desde ahí sin repetir trabajo:]`;

  const indice = !recuperado && delta.length && typeof archivarTraspaso === 'function' ? await archivarTraspaso(x, delta) : null;
  if (recuperado) x.traspaso = recuperado.resguardo.contexto;
  else if (indice) x.traspaso = `${intro}\n\n${neutralizarSlash(indice.textoInyeccion)}`;
  else x.traspaso = delta.length ? textoTraspaso(delta, intro, { convId: x.conv }) : null;

  delete x._origenRelevo;
  delete x._contextoRelevo;
  if (recuperado) {
    x._origenRelevo = recuperado.origenRelevo;
    x._contextoRelevo = x.traspaso;
  } else if (x._retencionesCola && DAEMON_UI.relevosPorChat) {
    await resguardarContextoRelevo(x, nuevo);
  }
  (x.contextoPorProv ||= {})[anterior] = x.contexto || null;
  x.sessionId = previa?.id || null;
  x.proveedor = nuevo;
  x.contexto = previa ? (x.contextoPorProv?.[nuevo] || null) : null;
  x.saludCtx = null;
  x._avisoRotScoreMostrado = null;
  if (typeof cerrarBannerContexto === 'function') cerrarBannerContexto(x);
  ajustesDeProveedor(x);
  x.propio = true;

  await registrarConversacion(x, { forzar: true, volcar: false });

  invoke('daemon_comando_cmd', {
    comando: {
      accion: 'registrar_sesion',
      sesionId: hiloIdDeMotor(x),
      proveedor: String(nuevo),
      cwd: String(x.cwd || ''),
      titulo: String(x.titulo || 'Chat'),
      estado: 'activo',
    },
  }).catch(() => {});
  pintarProveedor(x); pintarCabeceraHilo(x); pintarEstado(x);
  agregar(x, {
    rol: 'sistema',
    efimero: true,
    texto: previa
      ? `Regresaste a ${PROV[nuevo].nombre}: retoma su sesión nativa y recibe sólo lo nuevo de ${PROV[anterior].nombre}.`
      : `Cambiaste a ${PROV[nuevo].nombre}: continúa en esta misma conversación.`,
  });
  if (indice) mostrarCapsulaTraspaso(x, indice, { origen: anterior, destino: nuevo });
  pintarTiras();
  await recargarChats({ soloLocal: true });
  recordarPestanas();
}

function modeloActivoId(x) {
  if (!x) return '';
  if (x.modelo && x.modelo !== 'auto') return x.modelo;
  if (x.modeloReal && !String(x.modeloReal).startsWith('<')) return x.modeloReal;
  const c = x.conv && typeof convDe === 'function' && convDe(x.conv);
  if (c?.modelos?.[x.proveedor]) return c.modelos[x.proveedor];
  if (x.proveedor === 'claude') return E.claudeAjustes?.model || '';
  if (x.proveedor === 'codex') return (E.codexModelos || []).find((m) => m.isDefault)?.model || '';
  if (x.proveedor === 'gemini') {
    return E.cuentaGemini?.harness === 'antigravity' ? (E.geminiDefault || E.geminiModelos?.[0]?.id || '') : '';
  }
  return '';
}

function nombreModelo(prov, id) {
  if (!id || String(id).startsWith('<')) return '';
  const s = String(id).trim();
  if (prov === 'claude') return nombreModeloClaude(s);
  if (prov === 'codex') return (E.codexModelos || []).find((m) => m.model === s || m.id === s)?.displayName || s;
  if (prov === 'gemini') {
    const m = (E.geminiModelos || []).find((x) => x.id === s || x.nombre === s);
    if (m?.nombre) return m.nombre;
    if (/\s/.test(s)) return s;
    const cap = (w) => (w ? w[0].toUpperCase() + w.slice(1) : '');
    const esfMap = { low: 'Low', medium: 'Medium', high: 'High', xhigh: 'XHigh', max: 'Max' };
    if (/^claude-/i.test(s)) {
      const em = s.match(/-(low|medium|high|xhigh|max)$/i);
      const base = nombreModeloClaude(em ? s.slice(0, -em[0].length) : s);
      return `Claude ${base}${em ? ` (${esfMap[em[1].toLowerCase()] || cap(em[1])})` : ''}`;
    }
    const orq = s.match(/^gemini-pro-orchestrator(?:-([a-z0-9]+))?$/i);
    if (orq) return `Orchestrator (${cap(orq[1] || 'carbon')})`;
    const gm4 = s.match(/^gemini-(\d+(?:\.\d+)?)-([a-z0-9]+?)(?:-(low|medium|high|xhigh|max))?$/i);
    if (gm4 && !/^(pro|flash|ultra|nano|lite)$/i.test(gm4[2])) {
      return `Gemini ${gm4[1]} ${cap(gm4[2])}${gm4[3] ? ` (${esfMap[gm4[3].toLowerCase()] || cap(gm4[3])})` : ''}`;
    }
  }
  return s.replace(/^gemini-/i, 'Gemini ').replace(/-preview$/i, ' (preview)').replace(/-/g, ' ');
}

function nombreModeloChat(prov, id) {
  if (!id || String(id).startsWith('<')) return '';
  if (prov === 'claude') return nombreModeloClaude(id);
  if (prov === 'codex') {
    const base = String(nombreModelo('codex', id) || id).trim();
    if (/^codex-mini/i.test(base)) return 'Mini';
    return base.replace(/[-\s]+codex$/i, '').trim() || base;
  }
  if (prov === 'gemini') {
    let s = String(nombreModelo('gemini', id) || id).trim();
    s = s.replace(/(?:\s*\((?:low|medium|high|xhigh|max|auto|preview)\))+\s*$/i, '').trim();
    s = s.replace(/-(?:low|medium|high|xhigh|max|preview)$/i, '').trim();
    if (/^claude[\s-]/i.test(s)) {
      const cm = nombreModeloClaude(s);
      return PROV.gemini.nombre === 'Antigravity' && !/^claude\s/i.test(cm) ? `Claude ${cm}` : cm;
    }
    if (/^orchestrator/i.test(s)) return s;
    const codename = s.match(/^Gemini\s+\d+(?:\.\d+)?\s+([A-Za-zÀ-ÿ][A-Za-z0-9À-ÿ-]*)$/i);
    if (codename && !/^(pro|flash|ultra|nano|lite)$/i.test(codename[1])) {
      const c = codename[1];
      return c[0].toUpperCase() + c.slice(1);
    }
    if (PROV.gemini.nombre === 'Gemini') return s.replace(/^Gemini\s+/i, '').trim() || s;
    return s;
  }
  return nombreModelo(prov, id);
}

function agenteDe(c, x = null) {
  const conv = (x?.conv && convDe(x.conv)) || (c?.id && convDe(c.id));
  const prov = x?.proveedor || conv?.activo || c?.proveedor || 'claude';
  const provs = conv
    ? [...new Set([...(conv.tramos || []).map((t) => t.prov), ...Object.keys(conv.sesiones || {}), prov].filter(Boolean))]
    : (c?.provs || [prov]);
  const idMod = x ? (modeloActivoId(x) || c?.modelo) : (conv?.modelos?.[prov] || c?.modelo);
  return { prov, provs, modelo: nombreModelo(prov, idMod) };
}
const LOGO_SVG_PROV = {
  claude: '<svg class="prov-svg prov-svg-claude" viewBox="0 0 24 24" preserveAspectRatio="xMidYMid meet" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 4.2v5.1M12 14.7v5.1M4.2 12h5.1M14.7 12h5.1M6.48 6.48l3.6 3.6M13.92 13.92l3.6 3.6M17.52 6.48l-3.6 3.6M10.08 13.92l-3.6 3.6"/></svg>',
  codex: '<svg class="prov-svg prov-svg-codex" viewBox="0 0 24 24" preserveAspectRatio="xMidYMid meet" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 4.2L18.75 8.1v7.8L12 19.8 5.25 15.9V8.1Z"/><path d="M12 4.2l3.05 8.33M18.75 8.1l-5.68 6.81M18.75 15.9l-8.74-1.52M12 19.8l-3.05-8.33M5.25 15.9l5.68-6.81M5.25 8.1l8.74 1.52"/></svg>',
  gemini: '<svg class="prov-svg prov-svg-agy" viewBox="0 0 24 24" preserveAspectRatio="xMidYMid meet" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M5.1 19.2C7.9 14.8 9.6 4.5 12 4.5s4.1 10.3 6.9 14.7"/><path d="M7.9 15.3c1.8-2.2 6.4-2.2 8.2 0"/></svg>',
};
const logoProv = (k) => LOGO_SVG_PROV[k] || (String(k).startsWith('acp:') && typeof logoAcp === 'function' ? logoAcp(k) : LOGO_SVG_PROV.claude);
const badgeProv = (k, cls = '', extra = '') => `<span class="skill-prov prov-${esc(k)}${cls ? ' ' + cls : ''}"${extra ? ' ' + extra : ''}>${logoProv(k)}</span>`;

function insigniaAgente({ prov, provs = [], modelo }, conModelo = false) {
  const p = PROV[prov] || PROV.claude;
  const otros = (provs || []).filter((k) => k !== prov && PROV[k]);
  const nombres = [p.nombre, ...otros.map((k) => PROV[k].nombre)].join(' + ');
  const marcasExtra = otros.map((k) => badgeProv(k, 'micro', `title="También participó ${esc(PROV[k].nombre)}"`)).join('');
  return `<span class="agente" data-prov="${esc(prov)}" title="${esc(nombres)}${modelo ? ` · ${esc(modelo)}` : ''}">${marcasExtra}${badgeProv(prov, 'mini')}${conModelo && modelo ? `<span class="agente-m">${esc(modelo)}</span>` : ''}</span>`;
}

const NOMBRE_ESFUERZO = { none: 'Sin razonamiento', minimal: 'Mínimo', low: 'Bajo', medium: 'Medio', high: 'Alto', xhigh: 'Muy alto', max: 'Máximo', ultra: 'Ultra (delega tareas)' };
const esfuerzoLegible = (k) => `${NOMBRE_ESFUERZO[k] || k} · ${k}`;
const modeloCodex = (x) => (E.codexModelos || []).find((m) => m.model === (x.modelo || '')) || (E.codexModelos || []).find((m) => m.isDefault);
const modeloClaudeInfo = (x) => {
  const lista = E.claudeModelos || [];
  if (!lista.length) return null;
  const id = x?.modelo || E.claudeAjustes?.model || x?.modeloReal || '';
  return lista.find((m) => m.id === id) || lista.find((m) => m.esDefault) || lista[0];
};

function esfuerzosDe(x) {
  if (String(x.proveedor).startsWith('acp:')) return PROV[x.proveedor]?.esfuerzos || [['', 'Esfuerzo · del agente']];
  if (x.proveedor === 'codex') {
    const m = modeloCodex(x);
    const sop = m?.supportedReasoningEfforts?.map((e) => e.reasoningEffort) || ['low', 'medium', 'high', 'xhigh'];
    const def = m?.defaultReasoningEffort;
    return [['', `Esfuerzo · auto${def ? ` (${NOMBRE_ESFUERZO[def] || def})` : ''}`], ...sop.map((k) => [k, esfuerzoLegible(k)])];
  }
  if (x.proveedor === 'gemini') {
    if (E.cuentaGemini?.harness === 'antigravity') {
      const idAct = (x.modelo && separarModeloAntigravity(x.modelo).base) || E.geminiDefault || E.geminiModelos?.[0]?.id;
      const m = (E.geminiModelos || []).find((o) => o.id === idAct);
      if (m && !m.esfuerzos?.length) return [['', 'Orquestador · auto']];
      const sop = m?.esfuerzos || ['low', 'medium', 'high', 'xhigh'];
      return [['', 'Esfuerzo · auto (Alto)'], ...sop.map((k) => [k, esfuerzoLegible(k)])];
    }
    return PROV.gemini.esfuerzos;
  }
  const mc = modeloClaudeInfo(x);
  const niveles = mc?.esfuerzos?.length ? mc.esfuerzos : ['low', 'medium', 'high', 'xhigh', 'max'];
  const def = E.claudeAjustes?.effortLevel;
  return [['', `Esfuerzo · auto${def ? ` (${NOMBRE_ESFUERZO[def] || def})` : ''}`], ...niveles.map((k) => [k, esfuerzoLegible(k)])];
}

function velocidadesDe(x) {
  if (x.proveedor === 'claude') {
    const mc = modeloClaudeInfo(x);
    if (mc && mc.rapido === false) return [];
    return [['', 'Velocidad normal'], ['fast', 'Rápido (fast mode, cuesta más)']];
  }
  if (x.proveedor === 'codex') return [['', 'Velocidad normal'], ...(modeloCodex(x)?.serviceTiers || []).map((t) => [t.id, `${t.name} (${t.description})`])];
  return [];
}
const velocidadDe = (x) => (x.proveedor === 'claude' ? (x.rapido ? 'fast' : '') : x.velocidad || '');

const provDisponibles = () => Object.entries(PROV).filter(([, p]) => p.disponible).map(([k]) => k);

function aplicarCatalogoGemini(datos) {
  if (!datos) return;
  if (datos.plan) E.geminiPlan = datos.plan;
  if (datos.default) E.geminiDefault = datos.default;
  const ms = Array.isArray(datos.modelos) ? datos.modelos.filter((m) => m?.id) : [];
  if (ms.length) {
    E.geminiModelos = ms;
    if (!E.geminiDefault || !ms.some((m) => m.id === E.geminiDefault)) E.geminiDefault = ms[0].id;
    MODELOS.gemini = [['', 'Auto'], ...ms.map((m) => [m.id, m.nombre || m.id])];
  } else if (datos.harness === 'antigravity') {
    E.geminiModelos = [];
    MODELOS.gemini = [['', 'Auto']];
  }
  for (const x of E.hilos.values()) {
    if (x.proveedor === 'gemini') pintarProveedor(x);
    if (typeof actualizarAutoresHilo === 'function') actualizarAutoresHilo(x);
  }
  if (typeof pintarTiras === 'function') pintarTiras();
  if (typeof guardarCacheEstado === 'function') guardarCacheEstado();
}

listen('gemini_catalogo', ({ payload }) => {
  aplicarCatalogoGemini(payload);
  if (typeof CUOTA !== 'undefined' && CUOTA.gemini && payload?.plan) {
    CUOTA.gemini.plan = payload.plan;
    if (typeof pintarCuota === 'function') pintarCuota();
  }
});

function idDesdeNombreClaude(alias, displayName) {
  const m = String(displayName || '').match(/\b(fable|opus|sonnet|haiku)\s+(\d+)(?:\.(\d+))?\b/i);
  if (!m || m[1].toLowerCase() !== alias) return null;
  return `claude-${alias}-${m[2]}${m[3] ? `-${m[3]}` : ''}`;
}

function aplicarCatalogoClaude(datos) {
  if (!datos) return;
  if (Array.isArray(datos.agentes)) E.claudeAgentes = datos.agentes;
  if (datos.cuenta) E.claudeCuenta = datos.cuenta;
  const crudos = Array.isArray(datos.modelos) ? datos.modelos : [];
  const vistos = new Map();
  const limpios = [];
  for (const m of crudos) {
    const raw = String(m?.value || m?.id || '').trim();
    if (!raw || raw === 'default') continue;

    const alias = Object.hasOwn(ALIAS_CLAUDE, raw.toLowerCase()) ? raw.toLowerCase() : null;
    const id = alias ? (idDesdeNombreClaude(alias, m.displayName) || ALIAS_CLAUDE[alias]) : raw;

    if (vistos.has(id)) {
      if (alias) vistos.get(id).alias = alias;
      continue;
    }
    const verMatch = id.match(/(?:fable|opus|sonnet|haiku)-(\d+)/i);
    const mayor = verMatch ? +verMatch[1] : 5;
    const nom = (m.displayName && !/^default\b/i.test(m.displayName))
      ? String(m.displayName).replace(/\s*·.*$/, '').trim()
      : `Claude ${nombreModeloClaude(id)}`;
    const entrada = {
      id,
      nombre: /^claude\b/i.test(nom) ? nom : `Claude ${nom}`,
      esfuerzos: Array.isArray(m.supportedEffortLevels) ? m.supportedEffortLevels : null,
      rapido: typeof m.supportsFastMode === 'boolean' ? m.supportsFastMode : true,
      esDefault: raw === 'default' || !!m.isDefault,
      legado: mayor < 5,
      ...(alias ? { alias } : {}),
    };
    vistos.set(id, entrada);
    limpios.push(entrada);
  }
  if (limpios.length) {
    E.claudeModelos = limpios;
    MODELOS.claude = [['', 'Auto'], ...limpios.map((m) => [m.id, m.nombre])];
    for (const x of E.hilos.values()) {
      if (x.proveedor === 'claude') pintarProveedor(x);
    }
    if (typeof guardarCacheEstado === 'function') guardarCacheEstado();
  }
}

listen('claude_catalogo', ({ payload }) => aplicarCatalogoClaude(payload));

let consultaModelosCodex = null;
let consultaModelosCodexEn = 0;

function refrescarModelosCodex({ motorReiniciado = false } = {}) {
  if (motorReiniciado) {
    consultaModelosCodex = null;
    consultaModelosCodexEn = 0;
  }
  if (!PROV.codex.disponible) return Promise.resolve(false);
  if (consultaModelosCodex) return consultaModelosCodex;
  if (Date.now() - consultaModelosCodexEn < 10_000) return Promise.resolve(false);
  consultaModelosCodexEn = Date.now();
  const consulta = invoke('codex_leer', { metodo: 'model/list', params: {} }).then((r) => {
    if (consultaModelosCodex !== consulta || !PROV.codex.disponible) return false;
    const datos = r?.data || r?.models;
    if (!Array.isArray(datos)) return false;
    const visibles = datos.filter((m) => m && !m.hidden && typeof (m.model || m.id) === 'string' && (m.model || m.id));
    if (JSON.stringify(E.codexModelos) === JSON.stringify(visibles)) return false;
    E.codexModelos = visibles;
    MODELOS.codex = [['', 'Auto'], ...visibles.map((m) => [m.model || m.id, m.displayName || m.model || m.id])];
    for (const x of E.hilos.values()) {
      if (x.proveedor !== 'codex') continue;
      pintarProveedor(x);
      if (typeof actualizarAutoresHilo === 'function') actualizarAutoresHilo(x);
    }
    if (typeof guardarCacheEstado === 'function') guardarCacheEstado();
    return true;
  }).catch(() => false).finally(() => {
    if (consultaModelosCodex === consulta) consultaModelosCodex = null;
  });
  consultaModelosCodex = consulta;
  return consulta;
}

async function detectarProveedores() {
  const [e, cuentaG] = await Promise.all([
    invoke('proveedores_estado').catch(() => null),
    invoke('gemini_cuenta').catch(() => null),
    typeof cargarAgentesAcp === 'function' ? cargarAgentesAcp() : null,
  ]);
  if (e) E.proveedores = e;
  invoke('leer_archivo', { ruta: `${E.home}/.claude/settings.json` }).then((r) => {
    try {
      E.claudeAjustes = JSON.parse(r.texto || '{}');
      for (const x of E.hilos.values()) {
        if (x.proveedor === 'claude') pintarProveedor(x);
        if (typeof actualizarAutoresHilo === 'function') actualizarAutoresHilo(x);
      }
    } catch {}
  }).catch(() => {});

  if (e) {
    PROV.claude.disponible = !!e.claude?.instalado && pref('provClaude', true);
    PROV.codex.disponible = !!e.codex?.instalado && pref('provCodex', true);
  }
  if (cuentaG) E.cuentaGemini = cuentaG;
  const agy = E.cuentaGemini?.harness === 'antigravity';
  PROV.gemini.nombre = agy ? 'Antigravity' : 'Gemini';
  PROV.gemini.iterm = agy || !!E.proveedores?.gemini?.instalado;
  PROV.gemini.disponible = (agy || !!E.proveedores?.gemini?.instalado) && !!E.cuentaGemini?.tipo && pref('provGemini', true);

  if (agy && E.cuentaGemini) {
    aplicarCatalogoGemini(E.cuentaGemini);
    if (typeof CUOTA !== 'undefined' && typeof parsearCuotaAntigravity === 'function') {
      CUOTA.tGemini = Date.now();
      CUOTA.gemini = PROV.gemini.disponible ? parsearCuotaAntigravity(E.cuentaGemini) : null;
      if (typeof pintarCuota === 'function') pintarCuota();
    }
  }
  if (!PROV.codex.disponible && typeof CUOTA !== 'undefined') CUOTA.codex = null;
  if (!PROV.gemini.disponible && typeof CUOTA !== 'undefined') CUOTA.gemini = null;
  if (typeof pintarCuota === 'function') pintarCuota();

  void refrescarModelosCodex();
  if (e || cuentaG) {
    E._tsProveedores = Date.now();
    if (typeof guardarCacheEstado === 'function') guardarCacheEstado();
  }
  for (const x of E.hilos.values()) pintarProveedor(x);
  if (typeof actualizarInsigniaNuevoChat === 'function') actualizarInsigniaNuevoChat();
  if (typeof revisarProveedoresRecienIntegrados === 'function') revisarProveedoresRecienIntegrados();
  return E.proveedores;
}

function pintarProveedor(x) {
  if (!x?.ui) return;
  if (x.proveedor === 'gemini' && E.cuentaGemini?.harness === 'antigravity' && x.modelo) {
    const sp = separarModeloAntigravity(x.modelo);
    if (sp.esfuerzo && (E.geminiModelos || []).some((m) => m.id === sp.base)) {
      x.modelo = sp.base;
      if (!x.esfuerzo) x.esfuerzo = sp.esfuerzo;
    }
  }
  const u = x.ui, p = provDe(x);
  const disp = provDisponibles();
  u.proveedor.innerHTML = Object.entries(PROV).filter(([k]) => disp.includes(k) || k === x.proveedor)
    .map(([k, v]) => `<option value="${esc(k)}">${esc(v.nombre)}</option>`).join('');
  u.proveedor.value = x.proveedor;
  u.proveedor.disabled = ocupado(x);
  const pillProv = u.proveedor.closest('.pastilla');
  pillProv.classList.toggle('oculto', disp.length < 2 && !x.sessionId && !x.conv);
  pillProv.style.setProperty('--prov', p.color);
  const icoProv = pillProv.querySelector('.ico-prov');
  if (icoProv) icoProv.innerHTML = badgeProv(x.proveedor, 'mini');
  const esf = esfuerzosDe(x);
  u.esfuerzo.innerHTML = esf.map(([v, t]) => `<option value="${v}">${esc(t)}</option>`).join('');
  u.esfuerzo.value = esf.some(([v]) => v === x.esfuerzo) ? x.esfuerzo : '';
  u.esfuerzo.disabled = esf.length < 2;
  const vs = velocidadesDe(x);
  u.rapido.classList.toggle('oculto', vs.length < 2);
  u.texto.placeholder = `Escribe a ${p.nombre}…   @ archivos · /flujo expertos · / comandos · ⌘V imágenes`;
  u.raiz.dataset.proveedor = x.proveedor;
  pintarModelos(x);
}

async function comandoLocal(x, texto, { conservarRedactor = false } = {}) {
  if (provDe(x).controlesEnVivo || !texto.startsWith('/')) return false;
  const [cmd, ...resto] = texto.slice(1).split(/\s+/);
  if (provDe(x).comandosPropios && cmd !== 'model' && cmd !== 'effort') return false;
  const arg = resto.join(' ').trim();
  if (!conservarRedactor) { x.ui.texto.value = ''; ajustarTexto(x); }
  if (cmd === 'model') {
    x.modelo = arg; pintarModelos(x);
    agregar(x, { rol: 'sistema', efimero: true, texto: arg ? `Modelo: ${arg} (desde tu siguiente mensaje)` : 'Modelo predeterminado' });
  } else if (cmd === 'effort') {
    x.esfuerzo = arg === 'auto' ? '' : arg; x.ui.esfuerzo.value = x.esfuerzo;
    agregar(x, { rol: 'sistema', efimero: true, texto: `Esfuerzo: ${arg || 'auto'}` });
  } else if (cmd === 'status') {
    const r = await invoke('codex_leer', { metodo: 'account/rateLimits/read', params: {} }).catch((e) => ({ error: String(e) }));
    agregar(x, { rol: 'asistente', prov: x.proveedor, texto: r.error ? r.error : textoCuotaCodex(r) });
  } else if ((cmd === 'compact' || cmd === 'review') && x.proveedor === 'codex') {
    if (x.estado === 'inactivo' && !(await arrancar(x))) return true;
    const acc = cmd === 'compact' ? 'compactar' : 'revisar';
    try {
      await invoke('hilo_accion', { hilo: hiloIdDeMotor(x), accion: acc });
      if (cmd === 'review') {
        agregar(x, { rol: 'sistema', efimero: true, texto: 'Iniciando revisión de cambios con Codex…' });
        x.estado = 'trabajando'; asegurarPensando(x); pintarEstado(x);
      }
    } catch (e) { tostada(String(e)); }
    return true;
  } else {
    agregar(x, { rol: 'sistema', efimero: true, texto: `/${cmd} no existe en ${nombreProv(x)}` });
  }
  return true;
}

function normalizarAliasProveedorControl(raw) {
  const s = String(raw || '').trim();
  if (!s) return '';
  if (s.startsWith('acp:')) return s;
  const low = s.toLowerCase();
  if (low === 'antigravity' || low === 'agy' || low === 'gemini') return 'gemini';
  if (low === 'claude' || low === 'anthropic') return 'claude';
  if (low === 'codex' || low === 'openai') return 'codex';
  return low;
}

function inferirProveedorDesdeModeloControl(modeloRaw) {
  const m = String(modeloRaw || '').trim().toLowerCase();
  if (!m || m === 'auto' || m === 'default' || m === 'predeterminado') return '';
  if (/(^claude|fable|opus|sonnet|haiku)/.test(m)) return 'claude';
  if (/(^gemini|carbon|neon|antigravity|flash|pro)/.test(m) && !/^gpt/.test(m)) return 'gemini';
  if (/(^gpt|^o[134]|codex)/.test(m)) return 'codex';
  return '';
}

function resolverIdModeloDeProveedorControl(prov, modeloRaw, modeloOrigenParaGama = '') {
  const raw = String(modeloRaw || '').trim();
  if (raw === 'auto' || raw === 'default' || raw === 'predeterminado') return '';
  const low = raw.toLowerCase();

  if (prov === 'claude') {
    const cat = Array.isArray(E.claudeModelos) && E.claudeModelos.length
      ? E.claudeModelos.map((m) => m.id)
      : (MODELOS.claude || []).map(([id]) => id).filter(Boolean);
    if (raw) {
      const exacto = cat.find((id) => id.toLowerCase() === low);
      if (exacto) return exacto;

      const porAlias = aliasClaude(low);
      if (porAlias) return porAlias;
      for (const fam of ['fable', 'opus', 'sonnet', 'haiku']) {
        if (low.includes(fam)) {
          return aliasClaude(fam) || cat.find((id) => id.toLowerCase().includes(fam));
        }
      }
      return aliasClaude(low) || raw;
    }
    if (modeloOrigenParaGama) {
      const oLow = String(modeloOrigenParaGama).toLowerCase();
      if (/(?<![a-z])(neon|sonnet|flash|mini|haiku)(?![a-z])/.test(oLow)) {
        return cat.find((id) => /sonnet/i.test(id)) || aliasClaude('sonnet');
      }
      if (/(?<![a-z])(carbon|opus|fable|xhigh)(?![a-z])|gpt-?[56]/.test(oLow)) {
        return cat.find((id) => /opus/i.test(id)) || aliasClaude('opus');
      }
    }
    return '';
  }

  if (prov === 'gemini') {
    const cat = Array.isArray(E.geminiModelos) && E.geminiModelos.length
      ? E.geminiModelos.map((m) => m.id)
      : (MODELOS.gemini || []).map(([id]) => id).filter(Boolean);
    if (raw) {
      const exacto = cat.find((id) => id.toLowerCase() === low);
      if (exacto) return exacto;
      if (low.includes('carbon')) return cat.find((id) => /carbon/i.test(id)) || 'gemini-4-carbon';
      if (low.includes('neon')) return cat.find((id) => /neon/i.test(id)) || 'gemini-4-neon';
      const sub = cat.find((id) => id.toLowerCase().includes(low));
      return sub || raw;
    }
    if (modeloOrigenParaGama) {
      const oLow = String(modeloOrigenParaGama).toLowerCase();
      if (/(?<![a-z])(sonnet|haiku|neon|mini|flash)(?![a-z])/.test(oLow)) {
        return cat.find((id) => /neon/i.test(id)) || 'gemini-4-neon';
      }
      if (/(?<![a-z])(opus|fable|carbon)(?![a-z])|gpt-?[56]/.test(oLow)) {
        return cat.find((id) => /carbon/i.test(id)) || 'gemini-4-carbon';
      }
    }
    return '';
  }

  if (prov === 'codex') {
    const cat = Array.isArray(E.codexModelos) && E.codexModelos.length
      ? E.codexModelos.map((m) => m.model || m.id).filter(Boolean)
      : [];
    if (raw) {
      return cat.find((id) => id.toLowerCase() === low) || cat.find((id) => id.toLowerCase().includes(low)) || raw;
    }
    return '';
  }

  return raw;
}

function resolverDestinoModeloControl({ proveedor = '', modelo = '', esfuerzo = '' } = {}, provActual = 'claude', modeloOrigen = '') {
  let prov = normalizarAliasProveedorControl(proveedor) || inferirProveedorDesdeModeloControl(modelo) || provActual;
  if (!prov.startsWith('acp:') && !PROV[prov]) {
    throw new Error(`Proveedor desconocido «${prov}». Usa claude, codex, gemini (antigravity) o acp:<id>.`);
  }
  if (!prov.startsWith('acp:') && PROV[prov] && PROV[prov].disponible === false) {
    throw new Error(`El proveedor «${PROV[prov].nombre || prov}» no está activo o disponible en este equipo.`);
  }
  const cambioProv = prov !== provActual;
  const tieneModeloExplicito = String(modelo || '').trim() !== '';
  const idModelo = tieneModeloExplicito
    ? resolverIdModeloDeProveedorControl(prov, modelo, '')
    : (cambioProv && modeloOrigen ? resolverIdModeloDeProveedorControl(prov, '', modeloOrigen) : null);
  const esfRaw = String(esfuerzo || '').trim().toLowerCase();
  const idEsfuerzo = !esfRaw ? null : (esfRaw === 'auto' || esfRaw === 'default' ? '' : esfRaw);
  return { proveedor: prov, modelo: idModelo, esfuerzo: idEsfuerzo };
}

async function aplicarCambioModeloEnHilo(x, spec = {}) {
  if (!x) throw new Error('No se encontró el chat destino');

  const relevo = daemonPropietario() && spec.proveedor && spec.proveedor !== x.proveedor;
  const soltar = relevo ? await retenerColaDaemon(x) : null;
  try {
    return await configurarModeloEnHilo(x, spec);
  } finally {
    await soltar?.();
  }
}

async function configurarModeloEnHilo(x, { proveedor, modelo = null, esfuerzo = null, continuarMensaje = '' }) {
  const provAnt = x.proveedor;
  const modAnt = x.modelo || '';
  if (proveedor && proveedor !== x.proveedor) {
    await cambiarProveedor(x, proveedor);
  }
  if (modelo !== null && modelo !== undefined) {
    x.modelo = modelo;
    fijarPref(`modelo:${x.proveedor}`, modelo);
  }
  if (esfuerzo !== null && esfuerzo !== undefined) {
    x.esfuerzo = esfuerzo;
    fijarPref(`esfuerzo:${x.proveedor}`, esfuerzo);
  }
  if (x.conv && typeof CONV !== 'undefined' && CONV.datos?.convs?.[x.conv]) {
    const c = CONV.datos.convs[x.conv];
    c.activo = x.proveedor;
    if (x.modelo) (c.modelos ||= {})[x.proveedor] = x.modelo;
    if (typeof guardarConversaciones === 'function') guardarConversaciones();
  }
  pintarProveedor(x);
  pintarCabeceraHilo(x);
  pintarTiras();
  if (x.estado !== 'inactivo' && provAnt === x.proveedor && typeof aplicarConfigEnVivo === 'function') {
    aplicarConfigEnVivo(x, { modelo: x.modelo, esfuerzo: x.esfuerzo });
  } else if (provAnt === x.proveedor && modAnt !== x.modelo) {
    agregar(x, {
      rol: 'sistema',
      efimero: true,
      texto: `Modelo actualizado a ${nombreModelo(x.proveedor, x.modelo) || x.modelo || 'Auto'} (${PROV[x.proveedor]?.nombre || x.proveedor}).`,
    });
  }
  const msgCont = String(continuarMensaje || '').trim();
  if (msgCont && !ocupado(x) && typeof enviar === 'function') {
    const prev = x.ui?.texto ? x.ui.texto.value : '';
    if (x.ui?.texto) x.ui.texto.value = msgCont;
    const envio = enviar(x).catch(() => {});
    if (x.ui?.texto && x.ui.texto.value === msgCont) x.ui.texto.value = prev;
    if (daemonPropietario()) await envio;
  }
  return {
    ok: true,
    hilo: hiloIdDeMotor(x),
    proveedorAnterior: provAnt,
    proveedor: x.proveedor,
    modelo: x.modelo || 'auto',
    esfuerzo: x.esfuerzo || 'auto',
  };
}

async function ejecutarCambioModeloDiferido(x, spec) {
  if (!x || !spec) return;
  const soltar = tomarRetencionDelRelevo(x);
  try {
    await aplicarCambioModeloEnHilo(x, spec);
    tostada(`Cambiado a ${PROV[x.proveedor]?.nombre || x.proveedor}${x.modelo ? ` · ${nombreModelo(x.proveedor, x.modelo) || x.modelo}` : ''}`, 2800);
  } catch (e) {
    tostada(String(e?.message || e), 4000);
  } finally {
    await soltar();
  }
}
