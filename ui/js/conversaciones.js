/* Conversación canónica con varios proveedores. */

const CONV = { datos: { convs: {} }, idx: new Map() };

function hidratarConversaciones(d) {
  CONV.datos = d && typeof d === 'object' ? d : {};
  CONV.datos.convs ||= {};
  reindexarConversaciones();
}

async function cargarConversaciones({ soloNuevas = false } = {}) {
  const d = await invoke('conversaciones_leer');
  if (!d || typeof d !== 'object') return;
  if (!soloNuevas) return hidratarConversaciones(d);

  for (const [id, ficha] of Object.entries(d.convs || {})) {
    if (!id || ficha?.id !== id || Object.hasOwn(CONV.datos.convs, id) || CONV.idx.has(id)) continue;
    if (Object.values(ficha.sesiones || {}).some(s => s?.id && CONV.idx.has(s.id))) continue;
    CONV.datos.convs[id] = ficha;
  }
  reindexarConversaciones();
}

function reindexarConversaciones() {
  CONV.idx.clear();
  for (const c of Object.values(CONV.datos.convs)) {
    if (!c?.id) continue;
    CONV.idx.set(c.id, c.id);
    for (const s of Object.values(c.sesiones || {})) if (s?.id) CONV.idx.set(s.id, c.id);
  }
}

const idCanonico = (id) => (id && CONV.idx.get(id)) || id;
const convDe = (id) => (id ? CONV.datos.convs[idCanonico(id)] || null : null);

let tConv = 0;
let escrituraConversacionesPendiente = null;

async function escribirConversacionesEnOrden() {
  const anterior = escrituraConversacionesPendiente;

  const datos = anterior ? JSON.parse(JSON.stringify(CONV.datos)) : CONV.datos;
  const enviar = () => invoke('conversaciones_guardar', { datos });
  const escritura = anterior ? anterior.then(enviar) : Promise.resolve(enviar());
  const fin = escritura.then(liberar, liberar);
  escrituraConversacionesPendiente = fin;
  return escritura;

  function liberar() {
    if (escrituraConversacionesPendiente === fin) escrituraConversacionesPendiente = null;
  }
}

function guardarConversaciones(ya = false) {
  clearTimeout(tConv);
  if (ya) return escribirConversacionesEnOrden();
  tConv = setTimeout(() => escribirConversacionesEnOrden().catch((e) => tostada(`No se guardaron las conversaciones: ${e}`, 5000)), 250);
}

function incorporarHistorial(x, historia) {
  const aviso = historia[0], anterior = x._paginaDiario;
  const coincide = anterior && anterior.id === x.conv && anterior.chat === x.chatId;
  let integrarAnexo = false;
  if (aviso?.efimero && aviso.corteLectura && x.chatId && x.conv &&
      Number.isSafeInteger(aviso.anteriores) && aviso.anteriores > 0 &&
      historia[1]?.seq === aviso.anteriores + 1) {
    if (coincide && anterior.corte === aviso.corteLectura) {
      if (historia.at(-1).seq <= anterior.ultimo) return;
      if (historia[1].seq <= anterior.ultimo + 1) {
        historia = historia.filter(m => m.seq > anterior.ultimo);
        integrarAnexo = true;
      }
    }
    if (!integrarAnexo) {
      if (coincide && x.mensajes.every(m => m.historia && m._enDiario)) x.mensajes = [];
      if (!x.mensajes.some(m => Number.isSafeInteger(m.seq))) {
        x._paginaDiario = { id: x.conv, chat: x.chatId, corte: aviso.corteLectura, total: aviso.anteriores,
          ultimo: historia.at(-1).seq, filas: [] };
        historia = historia.slice(1);
      } else if (coincide) {
        anterior.renovar = true;
        return;
      }
    }
  } else {
    if (coincide && x.mensajes.length && !historia.length) return;
    x._paginaDiario = null;
  }
  const presentes = new Set(x.mensajes.map(m => m.seq).filter(Number.isSafeInteger));
  const nativos = new Set(x.mensajes.map(m => m.recuperadoNativo).filter(Boolean));
  const anteriores = historia.filter(m => {
    if (m.recuperadoNativo) {
      if (nativos.has(m.recuperadoNativo)) return false;
      nativos.add(m.recuperadoNativo);
    }
    return !Number.isSafeInteger(m.seq) || !presentes.has(m.seq);
  });
  if (integrarAnexo) {
    const combinadas = [];
    const fin = historia.at(-1).seq;
    const ultimo = x.mensajes.findLastIndex(m => Number.isSafeInteger(m.seq));
    let pendiente = 0;
    for (let i = 0; i <= ultimo; i++) {
      const m = x.mensajes[i];
      if (Number.isSafeInteger(m.seq)) {
        while (pendiente < anteriores.length && anteriores[pendiente].seq < m.seq) {
          combinadas.push(anteriores[pendiente++]);
        }
      }
      combinadas.push(m);
    }
    const propuesta = combinadas.concat(anteriores.slice(pendiente), x.mensajes.slice(ultimo + 1));
    let cursor = anterior.ultimo;
    for (const m of propuesta) {
      if (!Number.isSafeInteger(m.seq) || m.seq <= anterior.ultimo) continue;
      if (m.seq <= fin && m.seq === cursor + 1) cursor++;
      else if (m.seq <= fin || cursor < fin) { anterior.renovar = true; return; }
    }
    if (cursor !== fin) { anterior.renovar = true; return; }
    x.mensajes = propuesta;
    anterior.ultimo = cursor;
  } else {
    x.mensajes = anteriores.concat(x.mensajes);
  }
  x.ultimoSeq = x.mensajes.reduce((n, m) => Math.max(n, m.seq || 0), x.ultimoSeq || 0);
  x.historial = x.mensajes.filter(m => m.rol === 'usuario' && m.texto).map(m => m.texto);
}

function claveProvMensaje(p, fallback = 'claude') {
  if (!p) return fallback;
  const s = String(p).toLowerCase();
  if (s === 'claude' || s.includes('claude')) return 'claude';
  if (s === 'codex' || s.includes('codex')) return 'codex';
  if (s === 'gemini' || s.includes('antigravity') || s.includes('gemini')) return 'gemini';
  return PROV[p] ? p : fallback;
}

function recortarEntradaDiario(v, maxStr = 8000, prof = 0) {
  if (typeof v === 'string') return v.length > maxStr ? v.slice(0, maxStr) + '\n…(recortado)' : v;
  if (!v || typeof v !== 'object' || prof > 3) return v;
  if (Array.isArray(v)) return v.slice(0, 60).map((it) => recortarEntradaDiario(it, maxStr, prof + 1));
  const out = {};
  for (const [k, val] of Object.entries(v)) out[k] = recortarEntradaDiario(val, maxStr, prof + 1);
  return out;
}

function lineaDiario(m, provDefecto, chatId) {
  const corto = (s, n) => (typeof s === 'string' && s.length > n ? s.slice(0, n) + '\n…(recortado)' : s);
  const l = { rol: m.rol, texto: m.texto || '', ts: m.ts || Date.now() };
  if (m.rol === 'usuario') {
    if (m.intervencion === true) l.intervencion = true;

    if (chatId && m._chatEnvio === chatId && m.envioId && !m.historia && DAEMON_UI.entregaDurable) {
      l.chatId = chatId;
      l.envioId = m._itemEnvio || m.envioId;
      if (m.imagenes?.length) l.adjuntosC12 = m.imagenes;
    }
    const omitidas = (m.imagenes?.length || 0) + (Number(m.imagenes_omitidas) || 0);
    if (omitidas > 0) l.imagenes_omitidas = omitidas;
  }
  if (m.rol === 'asistente' || m.rol === 'herramienta') {
    l.prov = claveProvMensaje(m.prov, provDefecto);
    if (m.modelo) l.modelo = m.modelo;
  }
  if (m.rol === 'herramienta') {
    Object.assign(l, { id: m.id, nombre: m.nombre, entrada: recortarEntradaDiario(m.entrada), resultado: corto(m.resultado, 4000), error: !!m.error });
  }
  return l;
}

const esPersistibleEnDiario = (m) => !m.efimero && (['usuario', 'asistente', 'herramienta'].includes(m.rol) || (m.rol === 'sistema' && m.persistir));

function respaldoDeRol(x) {
  if (!x?.esNodoFlujo || x.conv || x.efimero || x.eraChatUsuario || x.esRama || x.forkPendiente
      || x.esSalaHost || x.esSalaInvitado || x._motorSinIdentidad || x.bifurcarDe
      || !x.chatId || !x.sessionId || !x.cwd || !x.flujo?.flujo || !x.flujo.rol
      || !DAEMON_UI.entregaDurable || E.hilos.get(x.id) !== x) return null;
  const f = flujoDe(x.flujo.flujo);
  const n = f?.nodos?.find(n => n.rol === x.flujo.rol);
  const s = n?.sesionInterna;
  if (!s || n.chat || n.hilo !== x.id || n.proveedor !== x.proveedor || s.id !== x.sessionId
      || s.chatId !== x.chatId || s.proveedor !== x.proveedor
      || (s.convId && conversacionDe(x) && s.convId !== conversacionDe(x))) return null;
  return { flujo:f.id, rol:n.rol, chatId:x.chatId, cwd:x.cwd, proveedor:x.proveedor };
}

function mismoDiario(x, id, rol) {
  if (!rol) return x.conv === id;
  const actual = respaldoDeRol(x);
  return !!actual && x.sessionId === id && Object.keys(rol).every(k => rol[k] === actual[k]);
}

async function recuperarHistorialDeRol(x, vigente) {
  const respaldoRol = respaldoDeRol(x);
  if (!respaldoRol || x.mensajes.some(esPersistibleEnDiario)) return;
  const id = x.sessionId;
  try {
    const filas = await invoke('diario_leer', { id, respaldoRol, max:3000 });
    if (!vigente() || !mismoDiario(x,id,respaldoRol) || x.mensajes.some(esPersistibleEnDiario) || !filas?.length) return;
    incorporarHistorial(x, filas.map(m => ({ ...m, historia:true, _enDiario:true })));
    pintarMensajes(x);
  } catch (_) {
    if (vigente() && mismoDiario(x,id,respaldoRol)) tostada('No se pudo leer el respaldo local del rol.', 5000);
  }
}

function volcarDiario(x, { todo = false, incluirParciales = false } = {}) {
  if (!x) return Promise.resolve();
  x._colaDiario = (x._colaDiario || Promise.resolve()).then(async () => {
    const respaldoRol = respaldoDeRol(x);
    if (!x.conv && !respaldoRol && !x._loteDiario?.respaldoRol) return;

    if (x._loteDiario) {
      const previo = x._loteDiario;
      await confirmarLoteDiario(x, previo, true);
      if (previo.todo) todo = false;
    }
    if (todo) {
      if (DAEMON_UI.entregaDurable && NUCLEO.listo) {
        const id = x.conv;
        await asegurarHiloEnNucleo(x, { actualizar: true }).catch(() => {});
        if (x.conv !== id) throw new Error('Cambió el diario durante el alta');
      }
      for (const m of x.mensajes) delete m._enDiario;
    }
    const pendientes = [];
    const abierto = !todo ? x._turnoAlojado : null;
    const preguntaAbierta = abierto?.usuario ? x.mensajes.indexOf(abierto.usuario) : -1;

    const turnoVivo = typeof ocupado === 'function' ? ocupado(x) : true;
    let ultimoCierre = -1;
    x.mensajes.forEach((m, i) => {
      if (!turnoVivo || (m.rol === 'asistente' && m !== x.texto && String(m.texto || '').trim())) ultimoCierre = i;
    });
    for (const [i, m] of x.mensajes.entries()) {
      if (abierto && (abierto.mensajes.has(m) || (preguntaAbierta >= 0 && i > preguntaAbierta))) break;
      if (!esPersistibleEnDiario(m) || m._enDiario || (respaldoRol && m.historia)) continue;
      const herramientaEnVuelo = m.rol === 'herramienta' && m.resultado == null && i > ultimoCierre;
      const enVuelo = !incluirParciales && (m === x.texto || herramientaEnVuelo);
      if (enVuelo) break;
      if (m.rol === 'asistente' && !String(m.texto || '').trim()) continue;
      pendientes.push(m);
    }
    if (!pendientes.length) return;
    const lineas = pendientes.map((m) => lineaDiario(m, x.proveedor, x.chatId));
    const lote = { id: respaldoRol ? x.sessionId : x.conv, respaldoRol, pendientes, lineas, todo, lote: crypto.randomUUID(), proveedor: x.proveedor, sesion: x.sessionId };
    x._loteDiario = lote;
    await confirmarLoteDiario(x, lote, false);
  }).catch(() => {
    tostada('No se pudo confirmar el guardado del historial. Se conservan los mensajes pendientes.', 6000);
    return false;
  });
  return x._colaDiario;
}

async function confirmarLoteDiario(x, pendiente, reintento) {
  const { id, pendientes, lineas, todo, lote } = pendiente;
  if (!mismoDiario(x,id,pendiente.respaldoRol)) throw new Error('Cambió el diario durante el guardado');

  const res = await invoke('diario_agregar', { id, lineas, lote, reintento, inicial: todo,
    ...(pendiente.respaldoRol ? { respaldoRol:pendiente.respaldoRol } : {}) });
  if (!mismoDiario(x,id,pendiente.respaldoRol) || !Number.isSafeInteger(res?.desde) || res.desde < 1 || !Number.isSafeInteger(res.total)
    || res.total < res.desde + pendientes.length - 1) {
    throw new Error('Acuse de diario incompleto');
  }
  pendientes.forEach((m, i) => {
    m._enDiario = true;
    m.seq = res.desde + i;
  });
  x.ultimoSeq = Math.max(x.ultimoSeq || 0, res.total);
  delete x._loteDiario;
  if (pendiente.respaldoRol) return;
  const c = CONV.datos.convs[id];
  if (c) {
    const { proveedor, sesion } = pendiente;
    if (sesion && sesion === x.sessionId && proveedor === x.proveedor) {
      c.sesiones ||= {};
      c.sesiones[proveedor] = { ...(c.sesiones[proveedor] || {}), id: sesion, hastaSeq: x.ultimoSeq };
    }
    actualizarResumenConv(c, x.mensajes);
    c.modificado = Date.now();
    guardarConversaciones();
  }
}

async function confirmarDiariosAlCerrar(hilos) {
  for (const x of hilos) {
    if (x.efimero || (!x.conv && !respaldoDeRol(x) && !x._loteDiario?.respaldoRol)) continue;

    const admision = x._admisionDirecta;
    if (admision?.fila._envioDirecto && x.mensajes.includes(admision.fila)) {
      const chatId = x.chatId, id = x.conv || x.sessionId;
      await admision.orden.catch(() => {});
      if (x.chatId !== chatId || (x.conv || x.sessionId) !== id) throw new Error('Cambió el diario durante el envío');
    }
    if (await volcarDiario(x, { incluirParciales: true }) === false) {
      throw new Error('No se confirmó el guardado del diario. Se canceló el cierre.');
    }
  }
}

function programarVolcadoIncremental(x) {
  if (!x || x.efimero || (typeof esHiloInternoDeFlujo === 'function' && esHiloInternoDeFlujo(x))) return;
  if (!(x.conv || x.proveedor === 'gemini')) return;
  clearTimeout(x._tVolcadoVivo);
  x._tVolcadoVivo = setTimeout(() => {
    x._tVolcadoVivo = 0;
    if (x.conv) volcarDiario(x, { incluirParciales: false });
    else if (x.sessionId) registrarConversacion(x, { forzar: x.proveedor === 'gemini', volcar: true });
  }, 900);
}

function actualizarResumenConv(c, mensajes) {
  const us = (mensajes || []).filter((m) => m.rol === 'usuario' && m.texto && !m.efimero);
  if (us.length) {
    c.primero ||= us[0].texto.slice(0, 240);
    c.ultimo = us[us.length - 1].texto.slice(0, 240);
  }
}

function mensajesDesdeSeq(x, desdeSeq) {
  const lim = Number(desdeSeq || 0);
  return x.mensajes.filter((m) => esPersistibleEnDiario(m) && (m.seq ? m.seq > lim : true));
}

async function registrarConversacion(x, { forzar = false, volcar = true } = {}) {
  if (!x || x.efimero) return null;
  if (x.esRama && x.ramaModo !== 'fork') {
    await volcarDiario(x);
    const m = typeof mainDeHilo === 'function' ? mainDeHilo(x) : null;
    if (m && typeof persistirMetadatosRamas === 'function') await persistirMetadatosRamas(m);
    return null;
  }
  if (typeof esHiloInternoDeFlujo === 'function' && esHiloInternoDeFlujo(x)) {
    if (x.sessionId && typeof registrarSesionFlujoOculta === 'function') registrarSesionFlujoOculta(x.sessionId);
    return null;
  }
  const debe = forzar || !!x.conv || x.proveedor === 'gemini' || Object.keys(x.sesiones || {}).length > 0;
  if (!debe) return null;

  let c = x.conv && CONV.datos.convs[x.conv];
  let recienCreada = false;
  if (!c) {
    const base = Object.values(x.sesiones || {})[0]?.id || x.sessionId;
    if (!base) return null;
    c = CONV.datos.convs[idCanonico(base)] || null;
    if (!c) {
      c = { id: base, cwd: x.cwd, titulo: x.titulo, sesiones: {}, tramos: [], modelos: {}, creado: Date.now() };
      CONV.datos.convs[c.id] = c;
      recienCreada = true;
    }
    x.conv = c.id;
  }
  recordarIdentidadDelHistorial(x, c.id);

  if (recienCreada && volcar) {
    await volcarDiario(x, { todo: true });
  } else if (volcar) {
    await volcarDiario(x);
  }

  c.sesiones ||= {};
  for (const [p, s] of Object.entries(x.sesiones || {})) {
    if (s?.id) {
      const ant = c.sesiones[p] || {};
      c.sesiones[p] = { ...ant, id: s.id, hastaSeq: s.hastaSeq ?? s.hasta ?? s.salida ?? ant.hastaSeq ?? 0 };
    }
  }
  if (x.sessionId) {
    recordarSesionNativaChat(x, x.sessionId);
    const ant = c.sesiones[x.proveedor] || {};
    c.sesiones[x.proveedor] = { ...ant, id: x.sessionId, hastaSeq: Math.max(ant.hastaSeq || 0, x.ultimoSeq || 0) };
  }
  c.activo = x.proveedor;
  const esFork = x.esRama && x.ramaModo === 'fork';
  if (!esFork && x.titulo && x.titulo !== 'Chat nuevo') c.titulo = x.titulo;
  c.cwd = x.cwd;
  c.modificado = Date.now();
  if (x.traspaso) c.traspaso = x.traspaso; else delete c.traspaso;
  delete c.prefijoRelevo;
  if (x._origenRelevo && x._contextoRelevo && typeof x.traspaso === 'string'
      && (x.traspaso === x._contextoRelevo || x.traspaso.startsWith(x._contextoRelevo + '\n\n'))) {
    c.origenRelevo = x._origenRelevo;
    if (x.traspaso !== x._contextoRelevo) c.prefijoRelevo = x._contextoRelevo.length;
  } else delete c.origenRelevo;
  if (x.origen) c.origen = x.origen;
  if (esFork) {
    const m = typeof mainDeHilo === 'function' ? mainDeHilo(x) : null;
    c.esRamaFork = true;
    if (m?.conv) c.padreConvId = m.conv;
    c.ramaIndice = x.ramaIndice;
    c.ramaModo = 'fork';
    aplicarNombreConversacion(c, x, c.renombradoMs ? c.titulo : (x.ramaNombre || x.titulo));
  }
  (c.modelos ||= {})[x.proveedor] = (x.modelo && x.modelo !== 'auto' ? x.modelo : x.modeloReal) || c.modelos[x.proveedor] || undefined;
  actualizarResumenConv(c, x.mensajes);
  const ult = c.tramos[c.tramos.length - 1];
  if (!ult || ult.prov !== x.proveedor) c.tramos.push({ prov: x.proveedor, ts: Date.now() });

  reindexarConversaciones();
  guardarConversaciones();
  return c;
}

function fusionarConversaciones(chats, ocultos = null) {
  const todosConvs = Object.values(CONV.datos.convs || {});
  if (!todosConvs.length) return chats;
  let purgado = false;
  const convs = [];
  for (const v of todosConvs) {
    if (!v?.id) continue;
    if (typeof esChatDerivadoDeFlujo === 'function' && esChatDerivadoDeFlujo(v, ocultos)) {
      continue;
    }
    if (!v.esRamaFork && (/^rama-/.test(v.id) || (typeof esWorkspaceDeSala === 'function' && esWorkspaceDeSala(v.cwd)))) {
      delete CONV.datos.convs[v.id];
      purgado = true;
      continue;
    }
    convs.push(v);
  }
  if (purgado) { reindexarConversaciones(); guardarConversaciones(); }
  if (!convs.length) return chats;
  const miembros = new Map();
  const sueltos = chats.filter((c) => {
    const cid = CONV.idx.get(c.id);
    if (!cid) return true;
    (miembros.get(cid) || miembros.set(cid, []).get(cid)).push(c);
    return false;
  });
  for (const v of convs) {
    if (!v?.id || !v.cwd) continue;
    const ms = miembros.get(v.id) || [];
    const provActivo = v.activo || 'claude';
    const provs = [...new Set([...(v.tramos || []).map((t) => t.prov), ...Object.keys(v.sesiones || {}), provActivo].filter(Boolean))];
    sueltos.push({
      id: v.id,
      conv: true,
      cwd: v.cwd,
      titulo: v.titulo || ms[0]?.titulo || 'Conversación',
      proveedor: provActivo,
      provs,
      modelo: v.modelos?.[provActivo] || ms.find((m) => m.proveedor === provActivo)?.modelo,
      modificado: Math.max(v.modificado || 0, ...ms.map((m) => m.modificado || 0)),
      archivo: ms.find((m) => m.proveedor === 'claude')?.archivo || '',
      primero: v.primero || ms[0]?.primero || '',
      ultimo: v.ultimo || ms[0]?.ultimo || '',
      esRamaFork: !!v.esRamaFork,
      padreConvId: v.padreConvId || null,
      ramaIndice: v.ramaIndice || null,
    });
  }
  return sueltos;
}

async function abrirConversacion(c, { diferir = false, cwdRestaurado } = {}) {
  const cid = idCanonico(c.id);
  const v = CONV.datos.convs[cid];
  if (!v) return false;
  const provActivo = v.activo || c.proveedor || 'claude';
  const sesionActiva = v.sesiones?.[provActivo]?.id || null;
  const chatId = await resolverChatId({ chatId: c.chatId, convId: v.id, nativo: sesionActiva, proveedor: provActivo }) || v.chatId;
  if (v.chatId && v.chatId !== chatId) return false;
  const ya = chatId && pestanaConChatId(chatId);
  if (ya) { if (!diferir) mostrarHilo(ya.id); return true; }

  const archivoClaude = c.archivo || E.chats.find((m) => m.id && m.id === v.sesiones?.claude?.id
    && (m.proveedor || 'claude') === 'claude' && (!m.chatId || m.chatId === chatId))?.archivo || null;
  const x = crearHilo(cwdRestaurado || v.cwd, {
    id: v.id, idProveedor: sesionActiva, chatId, forkPendiente: c.forkPendiente, motorSinIdentidad: c.motorSinIdentidad,
    titulo: v.titulo || c.titulo, proveedor: provActivo, archivo: archivoClaude,
  }, provActivo);
  x.proveedor = provActivo;
  const cargar = prepararHistorialUnificado(x, v, archivoClaude);
  if (diferir) { x.porCargar = { conv: true, cargar }; x.cargando = true; pintarMensajes(x); return true; }
  mostrarHilo(x.id);
  await cargarHistorial(x, { cargar });
  return true;
}

function prepararHistorialAlojado(x, motor) {
  if (!motor?.chatId || motor.chatId !== x.chatId || !motor.sesionMotor || x.forkPendiente || x._motorSinIdentidad) return;
  const v = CONV.datos.convs[motor.convId];
  if (v && v.id === motor.convId && (!v.chatId || v.chatId === x.chatId) && v.activo === x.proveedor && v.sesiones?.[x.proveedor]?.id === motor.sesionMotor
    && pref('chatIdsConBorrador', {})[v.id] === x.chatId && !v.esRamaFork
    && (pref('chatIdsPorSesionNativa', {})[motor.sesionMotor]?.[x.proveedor] || x.chatId) === x.chatId) {
    const cargar = prepararHistorialUnificado(x, v, x.archivo);
    x.porCargar = { conv: true, cargar };
  } else if (!v && motor.sesionMotor === x.sessionId && motor.sesionMotor === motor.convId
    && ['codex','claude'].includes(x.proveedor)) {
    x.porCargar = { id: x.sessionId, proveedor: x.proveedor };
  }
}

function iniciarLecturaDiario(x, conv) {
  const lectura = { chat: x.chatId || null };
  const marca = {};
  x._lecturaDiario = marca;
  lectura.vigente = () => {
    if (x._lecturaDiario !== marca || E.hilos.get(x.id) !== x || x.conv !== conv) return false;
    if (lectura.chat && lectura.chat !== x.chatId) {
      x.cargando = false;
      return false;
    }
    if (!lectura.chat && x.chatId) lectura.chat = x.chatId;
    return true;
  };
  return lectura;
}

function turnoReservadoAlAbrir(x) {
  const reserva = DAEMON_UI.porAplicar.get(x.id) || DAEMON_UI.motoresPorChatId.get(x.chatId);
  return !!x._turnoAlojado || ocupado(x) || !!(reserva && ocupado(reserva)
    && (!reserva.chatId || reserva.chatId === x.chatId) && reserva.proveedor === x.proveedor);
}

function tramoNativoCerrado(x, filas, lectura) {
  if (!turnoReservadoAlAbrir(x)) return filas;
  const reserva = DAEMON_UI.porAplicar.get(x.id) || DAEMON_UI.motoresPorChatId.get(x.chatId);
  const turno = reserva?.reservaTurno;
  if (turno) {
    const vinculo = x._sesionMotorAlojado;
    if (!turno.turnoId || !(turno.desdeMs > 0) || reserva.gen == null || !reserva.chatId || reserva.chatId !== x.chatId
        || reserva.proveedor !== x.proveedor || reserva.convId !== x.conv || !reserva.sesionMotor || reserva.sesionMotor !== x.sessionId
        || (vinculo && (vinculo.gen !== reserva.gen || vinculo.pid !== DAEMON_UI.pid || vinculo.chatId !== x.chatId))
        || (x.turnoMotor && x.turnoMotor !== turno.turnoId) || x._motorSinIdentidad || x.forkPendiente) return [];

    const fin = filas.findLastIndex(m => m.rol === 'asistente' && m.sesionNativa === reserva.sesionMotor
      && m.cierreNativoMs > 0 && m.cierreNativoMs < turno.desdeMs);
    if (fin >= 0 && lectura) lectura.posterior = turno.turnoId;
    return filas.slice(0, fin + 1);
  }

  const ultimo = filas.findLastIndex(m => m.rol === 'usuario' && !m.intervencion);
  return ultimo > 0 ? filas.slice(0, ultimo) : [];
}

async function completarDiarioNativo(x, lectura, ls, nativos) {
  if (ls.some(m => m.recuperadoNativo || m.colaIncompleta)) return ls;
  const reales = ls.filter(m => !m.efimero);

  const desde = (reales[0]?.seq || 1) - 1;
  const hasta = desde + reales.length;
  const coincide = (m, n) => n?.rol === m.rol && (!m.prov || m.prov === x.proveedor)
    && (m.rol === 'herramienta' ? !!m.id && n.id === m.id : n.texto === m.texto);
  if (!reales.length || nativos.length < hasta || !reales.every((m, i) =>
    (!m.seq || m.seq === desde + i + 1) && coincide(m, nativos[desde + i]))) return ls;
  const anteriores = (filas, fin) => lectura.posterior ? filas.map(m =>
    m.rol === 'usuario' && m.seq > 0 && m.seq <= fin ? { ...m, _anteriorATurno: lectura.posterior } : m) : filas;
  if (x.mensajes.length || x._turnoAlojado || hasta === nativos.length) return anteriores(ls, hasta);
  const id = x.conv;
  const lineas = nativos.slice(hasta).map(m => lineaDiario(m, x.proveedor));

  const anexo = lectura.posterior ? crypto.randomUUID() : null;
  if (anexo) lineas.at(-1).anexoHistorico = anexo;
  await invoke('diario_agregar', { id, lineas, trasSeq: hasta }).catch(() => null);
  if (!lectura.vigente()) return ls;
  const actual = await invoke('diario_leer', { id, max: 3000, chatIdLectura: lectura.chat }).catch(() => null);
  if (!actual?.length) return anteriores(ls, hasta);
  if (!lectura.posterior) return actual;

  let fin = 0, siguiente;
  for (const m of actual) {
    if (m.efimero) continue;
    if (!Number.isSafeInteger(m.seq) || m.seq < 1 || m.recuperadoNativo
        || (siguiente != null && m.seq !== siguiente) || !coincide(m, nativos[m.seq - 1])) break;
    siguiente = m.seq + 1;
    if (m.seq <= hasta || (m.seq === nativos.length && m.anexoHistorico === anexo)) fin = m.seq;
  }
  return anteriores(actual, fin);
}

function prepararHistorialUnificado(x, v, archivoClaude) {
  const provActivo = x.proveedor;
  x.conv = v.id;
  recordarIdentidadDelHistorial(x, v.id);
  for (const [proveedor, s] of Object.entries(v.sesiones || {})) recordarSesionNativaChat(x, s.id, proveedor);
  x.origen = v.origen || null;
  x.sesiones = Object.fromEntries(Object.entries(v.sesiones || {}).map(([p, s]) => [p, { id: s.id, hastaSeq: s.hastaSeq ?? s.hasta ?? s.salida ?? 0 }]));
  x.traspaso = v.traspaso || null;
  x._origenRelevo = v.origenRelevo;
  x._contextoRelevo = v.origenRelevo ? x.traspaso : null;
  if (v.origenRelevo && v.prefijoRelevo != null) {
    const n = v.prefijoRelevo;
    x._contextoRelevo = Number.isSafeInteger(n) && n > 0 && typeof x.traspaso === 'string'
      && x.traspaso.slice(n, n + 2) === '\n\n' ? x.traspaso.slice(0, n) : null;
  }
  x.ajustesProv = Object.fromEntries(Object.entries(v.modelos || {}).map(([p, m]) => [p, { modelo: m || '' }]));
  x.modelo = v.modelos?.[provActivo] || pref(`modelo:${provActivo}`, '');
  x.propio = true;
  pintarProveedor(x);
  pintarCabeceraHilo(x);

  const cargar = async () => {
    const lectura = iniciarLecturaDiario(x, v.id);
    x.porCargar = null; x.cargando = true; pintarMensajes(x);

    if (v.sesiones?.gemini?.id && !turnoReservadoAlAbrir(x)) {
      const sync = await invoke('agy_sincronizar_diario', { id: v.id, agyId: v.sesiones.gemini.id }).catch(() => null);
      if (!lectura.vigente()) return;
      if (sync?.sincronizado) {
        await cargarConversaciones();
        if (!lectura.vigente()) return;
        const vNuevo = CONV.datos.convs[v.id];
        if (vNuevo?.titulo && (x.titulo?.includes('<indeev_code_harness>') || x.titulo === 'Chat nuevo')) {
          x.titulo = vNuevo.titulo;
          pintarCabeceraHilo(x);
          pintarLateral();
          pintarTiras();
        }
      }
    }
    const chatIdLectura = lectura.chat;
    let ls = await invoke('diario_leer', { id: v.id, max: 3000, chatIdLectura }).catch(() => null);
    if (!lectura.vigente()) return;
    if (!Array.isArray(ls)) {
      x.cargando = false;
      x.porCargar = { conv: true, cargar };
      pintarMensajes(x);
      return;
    }
    if (turnoReservadoAlAbrir(x)) ls = ls.filter(m => !(m.prov === 'gemini' && m.recuperadoNativo));

    let inicialNativo = false;
    const tramosUnicos = [...new Set((v.tramos || []).map((t) => t.prov).filter(Boolean))];
    if (!ls.some(m => m.recuperadoNativo) && (!ls.length || (tramosUnicos.length <= 1 && (archivoClaude || v.sesiones?.codex?.id)))) {
      let nativos = [];
      if (provActivo === 'claude' && archivoClaude && (!tramosUnicos.length || tramosUnicos[0] === 'claude')) {
        nativos = (await invoke('transcripcion', { archivo: archivoClaude }).catch(() => [])) || [];
      } else if (provActivo === 'codex' && v.sesiones?.codex?.id && (!tramosUnicos.length || tramosUnicos[0] === 'codex')) {
        nativos = (await invoke('codex_transcripcion', { id: v.sesiones.codex.id }).catch(() => [])) || [];
      }
      if (!lectura.vigente()) return;
      if (x.proveedor !== provActivo || (v.sesiones?.[provActivo]?.id && x.sessionId !== v.sesiones[provActivo].id)) nativos = [];
      nativos = tramoNativoCerrado(x, nativos, lectura);
      if (!ls.length && nativos.length && !x.mensajes.length && !x._turnoAlojado) {
        ls = nativos;
        inicialNativo = true;
      } else if (ls.length) {
        ls = await completarDiarioNativo(x, lectura, ls, nativos);
      }
    }
    if (!lectura.vigente()) return;
    incorporarHistorial(x, ls.map((m) => {
      const pClave = m.prov ? claveProvMensaje(m.prov, provActivo) : (m.rol === 'asistente' ? provActivo : undefined);
      return {
        ...m,
        prov: pClave,
        modelo: m.modelo || (m.rol === 'asistente' && pClave ? v.modelos?.[pClave] : undefined),
        historia: true,
        ...(inicialNativo && lectura.posterior ? { _anteriorATurno: lectura.posterior } : {}),
        _enDiario: !inicialNativo && !m.efimero,
      };
    }));
    if (inicialNativo) {
      await volcarDiario(x, { todo: true });
      if (!lectura.vigente()) return;
    }
    const conSeq = x.mensajes.filter((m) => typeof m.seq === 'number');
    x.ultimoSeq = conSeq.length ? Math.max(...conSeq.map((m) => m.seq)) : x.mensajes.filter((m) => m._enDiario).length;
    x.cargando = false;
    pintarMensajes(x);
  };

  return cargar;
}

function aplicarNombreConversacion(ficha, hilo, nombre) {
  if (ficha) ficha.titulo = nombre;
  if (hilo) hilo.titulo = nombre;
  if (!ficha?.esRamaFork && hilo?.ramaModo !== 'fork') return;
  if (hilo) hilo.ramaNombre = nombre;
  const padre = CONV.datos.convs[ficha?.padreConvId || (hilo && mainDeHilo(hilo)?.conv)];
  for (const ramas of [padre?.ramas, padre?.ramasCerradas]) {
    const rama = Array.isArray(ramas) && ramas.find((r) => r.conv === ficha?.id);
    if (rama) rama.nombre = nombre;
  }
}

listen('gestor_renombrado', ({ payload: p }) => {
  if (p.tipo !== 'chat' && p.tipo !== 'flujo') return;
  const ficha = p.tipo === 'chat' ? convDe(p.id) : flujos().find((f) => f.id === p.id);
  if (!ficha || p.renombradoMs <= (ficha.renombradoMs || 0)) return;
  ficha.renombradoMs = p.renombradoMs;
  ficha.modificado = Math.max(ficha.modificado || 0, p.renombradoMs);
  if (p.tipo === 'chat') {
    const x = hiloDeChat(p.id);
    aplicarNombreConversacion(ficha, x, p.nombre);
    if (x) pintarCabeceraHilo(x);
    recargarChats({ soloLocal: true }).catch(() => {});
  } else {
    ficha.nombre = p.nombre;
    if (E.vista.tipo === 'flujos') pintarFlujos(FL.sel);
  }
  pintarLateral();
  pintarTiras();
}).catch(() => {});

async function renombrarConversacion(c, nuevoNombre) {
  const cid = idCanonico(c.id);
  const v = CONV.datos.convs[cid];
  const x = hiloDeChat(cid);
  aplicarNombreConversacion(v, x, nuevoNombre.trim());
  if (v) {
    v.renombradoMs = Math.max(Date.now(), (v.renombradoMs || 0) + 1);
    v.modificado = v.renombradoMs;
    await guardarConversaciones(true);
  }
  if (x) { pintarCabeceraHilo(x); pintarTiras(); }
  if (c.archivo) await invoke('renombrar', { archivo: c.archivo, id: v?.sesiones?.claude?.id || c.id, nombre: nuevoNombre.trim(), proveedor: 'claude' }).catch(() => {});
  if (v?.sesiones?.codex?.id) await invoke('renombrar', { archivo: '', id: v.sesiones.codex.id, nombre: nuevoNombre.trim(), proveedor: 'codex' }).catch(() => {});
}

async function moverHistorialAPapelera(comando, { id, archivo, proveedor }, interactivo = true) {
  const mover = (conservar) => {
    if (comando === 'diario_papelera') return invoke('diario_papelera', { id, conservar });
    if (comando === 'a_papelera') return invoke('a_papelera', { archivo, id, proveedor, conservar });
    throw new Error('Operación de papelera desconocida.');
  };
  try {
    try {
      await mover();
    } catch (e) {
      const firma = /^DIARIO_NO_VERIFICABLE:([a-f0-9]{64})$/.exec(String(e?.message || e))?.[1];
      if (!firma || !interactivo) throw e;
      const decision = await dialogo({
        titulo: '¿Guardar una copia y mover el historial?',
        texto: 'No se pudo verificar todo el historial. Indeev guardará una copia local antes de mover el original a la papelera. Los adjuntos se conservarán y la copia puede contener mensajes incompletos.',
        respetarBotones: true,
        botones: [{ texto: 'Guardar copia y mover', valor: 'resguardar', clase: 'peligro' }, { texto: 'Cancelar', valor: null }],
      });
      if (decision?.boton !== 'resguardar') return false;
      await mover(firma);
    }
    return true;
  } catch (e) {
    if (interactivo) tostada('No se completó el movimiento a la papelera. ' + String(e?.message || e).replace(/DIARIO_NO_VERIFICABLE:.*/, 'Revisa el historial.'), 6000);
    return false;
  }
}

async function papeleraConversacion(c) {
  const cid = idCanonico(c.id);
  const v = CONV.datos.convs[cid];
  if (c.archivo) {
    if (!await moverHistorialAPapelera('a_papelera', { archivo: c.archivo, id: v?.sesiones?.claude?.id || c.id, proveedor: 'claude' })) return false;
  } else {
    if (!await moverHistorialAPapelera('diario_papelera', { id: cid })) return false;
  }
  if (v?.sesiones?.codex?.id) {
    if (!await moverHistorialAPapelera('a_papelera', { archivo: '', id: v.sesiones.codex.id, proveedor: 'codex' })) {
      tostada('La primera parte ya se movió a la papelera. Conservamos la ficha para revisar el archivo de Codex.', 6000);
      return false;
    }
  }
  if (v) {
    delete CONV.datos.convs[cid];
    reindexarConversaciones();
    await guardarConversaciones(true);
  }
  return true;
}
