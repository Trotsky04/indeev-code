/* Borradores y pestañas que sobreviven a un reinicio. */

const claveBorrador = (x) => x.chatId;

function copiarEnvioPendiente(envio, { restaurar = false } = {}) {
  if (!envio || typeof envio !== 'object') return null;
  const copia = { ...envio,
    pegados: envio.pegados && typeof envio.pegados === 'object' ? { ...envio.pegados } : undefined,
    adjuntos: Array.isArray(envio.adjuntos) ? envio.adjuntos.map((a) => ({ ...a })) : [],
    preguntaVisible: envio.preguntaVisible ? { ...envio.preguntaVisible } : undefined,
    bifurcarDe: envio.bifurcarDe || undefined,
    arranque: envio.arranque && typeof envio.arranque === 'object' ? { ...envio.arranque } : undefined,
  };

  if (restaurar) Object.defineProperty(copia, '_restauradoEnOtraVista', { value: true });
  if (restaurar && copia.arranque?.modo && typeof degradarModoPersistido === 'function') {
    copia.arranque.modo = degradarModoPersistido(copia.arranque.modo);
  }
  return copia;
}

function guardarEnvioPendientePersistido(x, envio, { retirar = false, anteponer = false } = {}) {
  if (!x?.chatId || !envio?.id || (!retirar && !x.enviosPendientes?.includes(envio))) return;

  if (!retirar && !x._enviosEnCurso?.has(envio.id) && envioEnCurso(x, envio.id)) return;
  const mapa = { ...E.datos.enviosPendientesPorChat };
  const envios = Array.isArray(mapa[x.chatId]) ? [...mapa[x.chatId]] : [];
  const pos = envios.findIndex((e) => e.id === envio.id);
  if (retirar) {
    if (pos >= 0) envios.splice(pos, 1);
  } else if (anteponer) {
    if (pos >= 0) envios.splice(pos, 1);
    envios.unshift(copiarEnvioPendiente(envio));
  } else if (pos < 0) envios.push(copiarEnvioPendiente(envio));
  else envios[pos] = copiarEnvioPendiente(envio);
  if (envios.length) mapa[x.chatId] = envios;
  else delete mapa[x.chatId];
  E.datos.enviosPendientesPorChat = mapa;
  for (const vista of E.hilos.values()) {
    if (vista === x || vista.chatId !== x.chatId) continue;
    const anterior = vista.enviosPendientes?.find(e => e.id === envio.id);
    if (!anterior) continue;
    if (retirar) vista.enviosPendientes = vista.enviosPendientes.filter(e => e.id !== envio.id);
    else vista.enviosPendientes = vista.enviosPendientes.map(e =>
      e === anterior ? copiarEnvioPendiente(envio, { restaurar: true }) : e);
    pintarCola(vista);
  }
}

function envioEnCurso(x, id) {
  for (const vista of E.hilos.values()) {
    if (vista.chatId === x.chatId && vista._enviosEnCurso?.has(id)) return true;
  }
  return false;
}

function restaurarEnviosPendientes(x) {
  if (!x?.chatId) return [];
  const mapa = E.datos.enviosPendientesPorChat || {};
  const guardados = Array.isArray(mapa[x.chatId]) ? mapa[x.chatId] : [];
  x.enviosPendientes = guardados.map((e) => {
    if (x._enviosEnCurso?.has(e?.id)) return x.enviosPendientes?.find(m => m.id === e.id);
    return copiarEnvioPendiente(e, { restaurar: true });
  }).filter(Boolean);
  return x.enviosPendientes;
}

function guardarBorrador(x) {
  x._revisionRedactor = (x._revisionRedactor || 0) + 1;
  if (typeof actualizarEdicionDictado === 'function') actualizarEdicionDictado(x);
  clearTimeout(x._tBorrador);
  x._tBorrador = setTimeout(() => {
    volcarBorradorAhora(x);
    pintarLateral();
  }, 400);
}

function admiteAdjuntosDeBorrador(x) {
  if (!x.forkPendiente) return true;
  const ids = pref('chatIdsConBorrador', {});
  if (x.chatId === x.forkPendiente || ids[x.forkPendiente] === x.chatId
    || ids[historialDeBorrador(x.forkPendiente)] === x.chatId) return false;
  if ([...E.hilos.values()].some(o => o !== x && o.chatId === x.chatId)) return false;
  const vistas = pref('pestanas', []).filter(p => p.chatId === x.chatId);
  return !vistas.length || (vistas.length === 1 && vistas[0].forkPendiente === x.forkPendiente);
}

function guardarAdjuntosRecuperados(x, adjuntos) {
  if (!x.chatId || !admiteAdjuntosDeBorrador(x)) return;

  if (!x._recuperacionC12 && adjuntos?.length
    && !E.datos.adjuntosRecuperadosPorChat?.[x.chatId]) {
    x._recuperacionC12 = crypto.randomUUID();
  }
  const id = x._recuperacionC12;
  if (!id) return;
  const mapa = { ...E.datos.adjuntosRecuperadosPorChat };
  if (mapa[x.chatId] && mapa[x.chatId].id !== id) return;
  if (adjuntos?.length) {
    mapa[x.chatId] = { id, adjuntos: adjuntos.map(a => ({ ...a })) };
  } else {
    delete mapa[x.chatId];
    delete x._recuperacionC12;
  }
  E.datos.adjuntosRecuperadosPorChat = mapa;
  return true;
}

function borrarBorrador(x) {
  clearTimeout(x._tBorrador);
  x._tBorrador = null;
  if (guardarAdjuntosRecuperados(x, null)) guardar();
  const clave = claveBorrador(x);
  for (const nombre of ['borradores', 'pegados']) {
    const datos = pref(nombre, {});
    if (!Object.hasOwn(datos, clave)) continue;
    const copia = { ...datos };
    delete copia[clave];
    fijarPref(nombre, copia);
  }
}

function volcarBorradorAhora(x, { recordar = true } = {}) {
  clearTimeout(x._tBorrador);
  x._tBorrador = null;
  const clave = claveBorrador(x), texto = x.ui?.texto?.value;
  if (!clave || typeof texto !== 'string') return;
  const datos = pref('borradores', {});
  if (texto.trim() && texto !== datos[clave]) {
    fijarPref('borradores', { ...datos, [clave]: texto });
  } else if (!texto.trim() && Object.hasOwn(datos, clave)) {
    const copia = { ...datos };
    delete copia[clave];
    fijarPref('borradores', copia);
  }
  guardarAdjuntosRecuperados(x, x.adjuntos);
  guardarPegados(x);
  if (texto.trim() || x.adjuntos?.length) recordarIdentidadDelHistorial(x);
  if (recordar) recordarPestanas(true);
}

const historialDeBorrador = (id) => id && (idCanonico(id) || id);

const conversacionDeRedactor = (x) => x.conv || x.convRust || x._sesionMotorAlojado?.convId || x._convIdChat || x.sessionId;

function recordarIdentidadDelHistorial(x, convId = conversacionDeRedactor(x)) {
  if (!x.chatId || x._motorSinIdentidad || x.forkPendiente === convId || esHiloInternoDeFlujo(x)) return false;
  const historial = historialDeBorrador(convId);
  if (!historial) return false;
  const ids = pref('chatIdsConBorrador', {});
  const conocida = ids[historial] || ids[convId];
  if (conocida && conocida !== x.chatId) return false;
  if (!ids[historial] && ![...E.hilos.values()].some((o) => o !== x && !o._motorSinIdentidad
    && historialDeBorrador(conversacionDeRedactor(o)) === historial)) {
    fijarPref('chatIdsConBorrador', { ...ids, [historial]: x.chatId });
  }
  return pref('chatIdsConBorrador', {})[historial] === x.chatId;
}

function hayRedactorLegado(clave) {
  return [pref('borradores', {}), pref('pegados', {}), COLAS.mapa].some((mapa) => Object.hasOwn(mapa, clave));
}

function migrarRedactorLegado(legado, chatId) {
  if (!legado || legado === chatId) return;
  for (const nombre of ['borradores', 'pegados']) {
    const datos = pref(nombre, {});
    if (!Object.hasOwn(datos, legado) || Object.hasOwn(datos, chatId)) continue;
    const copia = { ...datos, [chatId]: datos[legado] };
    delete copia[legado];
    fijarPref(nombre, copia);
  }
  if (COLAS.mapa[legado]?.length && !COLAS.mapa[chatId]) {
    COLAS.mapa[chatId] = COLAS.mapa[legado];
    delete COLAS.mapa[legado];
    volcarColas();
  }
}

function migrarRedactoresConIdentidad() {
  const destinos = new Map();
  function asociar(id, chatId) {
    if (!id || !chatId) return;
    destinos.set(id, destinos.has(id) && destinos.get(id) !== chatId ? null : chatId);
  }
  const ids = pref('chatIdsConBorrador', {});
  for (const [id, chatId] of Object.entries(ids)) asociar(id, chatId);
  for (const c of Object.values(CONV.datos.convs)) {
    for (const s of Object.values(c.sesiones || {})) asociar(s?.id, ids[c.id]);
  }
  for (const f of pref('flujos', [])) {
    for (const n of f.nodos || []) asociar(n.sesionInterna?.id, n.sesionInterna?.chatId);
  }
  for (const p of pref('pestanas', [])) if (!p.forkPendiente) asociar(p.conv || p.id, p.chatId);
  for (const [id, chatId] of destinos) if (chatId && hayRedactorLegado(id)) migrarRedactorLegado(id, chatId);
}

function identidadDeChatGuardado(id) {
  const historial = historialDeBorrador(id);
  if (!historial) return undefined;
  const ids = pref('chatIdsConBorrador', {});
  const existente = ids[historial] || ids[id];
  if (existente) return existente;
  const viejo = [historial, id].find(hayRedactorLegado);
  if (!viejo) return undefined;
  const chatId = nuevoChatId();
  migrarRedactorLegado(viejo, chatId);
  fijarPref('chatIdsConBorrador', { ...ids, [historial]: chatId });
  return chatId;
}

const harnessDeSesion = (proveedor) => proveedor === 'gemini' ? (E.cuentaGemini?.harness || 'gemini') : proveedor;

function recordarSesionNativaChat(x, id, proveedor = x.proveedor) {
  if (!x.chatId || typeof id !== 'string' || !id || x.forkPendiente === id || x._motorSinIdentidad || esHiloInternoDeFlujo(x)) return;
  const harness = harnessDeSesion(proveedor);
  const sesiones = pref('chatIdsPorSesionNativa', {});
  const ids = Object.hasOwn(sesiones, id) ? sesiones[id] : {};
  if (harness && !Object.hasOwn(ids, harness)) {
    fijarPref('chatIdsPorSesionNativa', { ...sesiones, [id]: { ...ids, [harness]: x.chatId } });
  }
}

async function resolverChatId({ chatId, convId, nativo, proveedor }) {
  if (chatId) return chatId;
  const harness = harnessDeSesion(proveedor);
  const conocido = () => {
    const abierta = [...E.hilos.values()].find((x) => !x._motorSinIdentidad && !esHiloInternoDeFlujo(x) && (
      convId ? conversacionDeRedactor(x) === convId
        : nativo && ((harnessDeSesion(x.proveedor) === harness && x.sessionId === nativo) || x.sesiones?.[proveedor]?.id === nativo)
    ));
    if (abierta) return abierta.chatId;
    const motor = [...DAEMON_UI.motoresPorChatId.values()].find((m) => {
      if (!(convId ? m.convId === convId : nativo && m.proveedor === proveedor && (m.idProveedor || m.convId) === nativo)) return false;
      const vista = pestanaConChatId(m.chatId) || pref('pestanas', []).find((p) => p.chatId === m.chatId);
      return !vista?.forkPendiente || vista.forkPendiente !== (nativo || convId);
    });
    if (motor) return motor.chatId;
    const sesiones = pref('chatIdsPorSesionNativa', {});
    const ids = Object.hasOwn(sesiones, nativo) ? sesiones[nativo] : null;
    if (ids && Object.hasOwn(ids, harness)) return ids[harness];
    if (convId || !ids) return identidadDeChatGuardado(convId || nativo);
    return undefined;
  };
  const previa = conocido();
  if (previa || typeof nativo !== 'string' || !nativo || !['claude', 'codex'].includes(harness)) return previa;
  const datos = new TextEncoder().encode(JSON.stringify([harness, nativo]));
  const hash = new Uint8Array(await crypto.subtle.digest('SHA-256', datos));
  return conocido() || `ext-v1-${Array.from(hash, (b) => b.toString(16).padStart(2, '0')).join('')}`;
}

const COLAS = { mapa: {}, cargadas: false, carga: null, escritura: Promise.resolve() };

function cargarColasPersistidas() {
  if (COLAS.cargadas) return Promise.resolve(true);
  return (COLAS.carga ||= (async () => {
    try {
      const r = await invoke('colas_mensajes_leer');
      const legado = E.datos.colas;
      COLAS.mapa = { ...(legado || {}), ...(r?.colas ?? r ?? {}), ...COLAS.mapa };
      if (legado) {
        await invoke('colas_mensajes_guardar', { colas: { ...COLAS.mapa } });
        delete E.datos.colas;
        await guardar(true);
      }
      COLAS.cargadas = true;
    } catch (e) {
      console.warn('colas de mensajes:', e);
    } finally {
      COLAS.carga = null;
    }
    return COLAS.cargadas;
  })());
}

function volcarColas() {
  COLAS.escritura = COLAS.escritura.then(async () => {
    if (!(await cargarColasPersistidas())) return false;
    await invoke('colas_mensajes_guardar', { colas: { ...COLAS.mapa } });
    return true;
  }).catch((e) => { console.warn('colas de mensajes:', e); return false; });
  return COLAS.escritura;
}

function guardarColaPersistida(x, items = x?.cola) {
  if (!x) return;

  const expandir = (t) => (typeof expandirPegados === 'function' ? expandirPegados(x, t) : t);

  const textos = (items || []).filter((m) => m.modo !== 'daemon').map((m) => expandir(m.textoVisible || m.texto)).filter(Boolean);
  const clave = claveBorrador(x);
  if (!clave || (!textos.length && !COLAS.mapa[clave])) return;
  if (textos.length) COLAS.mapa[clave] = textos;
  else delete COLAS.mapa[clave];
  volcarColas();
  if (textos.length) { recordarIdentidadDelHistorial(x); recordarPestanas(); }
}

function restaurarBorrador(x) {
  const clave = claveBorrador(x);
  if (!clave) return;
  if (typeof restaurarPegados === 'function') restaurarPegados(x);
  const borrador = pref('borradores', {})[clave];
  const recuperado = E.datos.adjuntosRecuperadosPorChat?.[clave];
  if (recuperado?.id && recuperado.adjuntos?.length && !x.adjuntos?.length && admiteAdjuntosDeBorrador(x)
    && (!x.ui.texto.value || x.ui.texto.value === borrador)) {
    x._recuperacionC12 = recuperado.id;
    x.adjuntos = recuperado.adjuntos.map(a => ({ ...a }));
    pintarAdjuntos(x);
  }
  const cola = COLAS.mapa[clave];

  if (cola?.length && ![...E.hilos.values()].some((o) => o.cola?.length && claveBorrador(o) === clave)) {
    const previo = x.ui.texto.value || borrador || '';
    const combinado = [...cola, previo].filter(Boolean).join('\n\n');
    x.ui.texto.value = combinado;
    x._colaRestaurada = { combinado, previo, cola };
    fijarPref('borradores', { ...pref('borradores', {}), [clave]: combinado });
    delete COLAS.mapa[clave];
    volcarColas();
    setTimeout(() => ajustarTexto(x), 0);
    return;
  }
  if (borrador && !x.ui.texto.value) { x.ui.texto.value = borrador; setTimeout(() => ajustarTexto(x), 0); }
}

function retirarColaRestaurada(x) {
  const r = x._colaRestaurada;
  x._colaRestaurada = null;
  if (!r) return COLAS.mapa[claveBorrador(x)] || [];
  if (x.ui.texto.value !== r.combinado) return [];
  x.ui.texto.value = r.previo;
  volcarBorradorAhora(x);
  return r.cola;
}

let tPestanas = 0;
function tieneSesionPersistida(x) {
  return !!(x.conv || x._sesionMotorAlojado || (x._motorLanzado && x.estado !== 'inactivo') || x.sessionId || Object.values(x.sesiones || {}).some((s) => s?.id));
}

function pestanaRecordable(x) {
  if (x.forkPendiente || x._recuperacionC12 || x.adjuntos?.length || x.enviosPendientes?.length || tieneSesionPersistida(x) || x.estado === 'arrancando') return true;
  if (!x.cwd) return false;
  const escrito = x.ui?.texto?.value || pref('borradores', {})[claveBorrador(x)] || '';
  return !!String(escrito).trim() || !!COLAS.mapa[claveBorrador(x)]?.length;
}

function recordarPestanas(inmediato = false) {
  clearTimeout(tPestanas);
  if (E.restaurandoPestanas) return;
  const capturar = () => {
    if (E.restaurandoPestanas) return;

    const ab = [...E.hilos.values()]
      .filter((x) => !(typeof esHiloInternoDeFlujo === 'function' && esHiloInternoDeFlujo(x)))
      .filter((x) => !(typeof esHiloRama === 'function' && esHiloRama(x)))
      .filter(pestanaRecordable)
      .map(fotoPestana);
    fijarPref('pestanas', ab);
  };
  if (inmediato) capturar();
  else tPestanas = setTimeout(capturar, 600);
}

function fotoPestana(x) {
  const parSes = Object.entries(x.sesiones || {}).find(([, s]) => s?.id);
  const sesion = !x.forkPendiente && (x.sessionId || (!x._motorSinIdentidad && x._sesionMotorAlojado?.convId));
  const base = x.conv
    ? { id: x.conv, conv: x.conv, proveedor: x.proveedor }
    : sesion
      ? { id: sesion, proveedor: x.proveedor }
      : parSes
        ? { id: parSes[1].id, proveedor: parSes[0] }
        : {
            id: x.chatId,
            nuevoSinSesion: true,
            proveedor: x.proveedor,
            modelo: x.modelo || undefined,
            esfuerzo: x.esfuerzo || undefined,
            modo: x.modo || undefined,
            sandbox: !!x.sandbox,
            origen: x.origen || undefined,
            borrador: x.ui?.texto?.value || undefined,
          };
  return { ...base, chatId: x.chatId, forkPendiente: x.forkPendiente || undefined, bifurcarDe: x.bifurcarDe || undefined,
    sandbox: !!x.sandbox, origen: x.origen || undefined, modelo: x.modelo || undefined,
    esfuerzo: x.esfuerzo || undefined, modo: x.modo || undefined, rapido: !!x.rapido || undefined,
    origenRelevo: x.traspaso && x.traspaso === x._contextoRelevo ? x._origenRelevo : undefined,
    motorSinIdentidad: x._motorSinIdentidad || undefined, actual: x.proveedor, archivo: x.archivo || undefined, sesiones: parSes ? x.sesiones : undefined, traspaso: x.traspaso || undefined, cwd: x.cwd, titulo: x.titulo,
    minimizado: x.minimizado || undefined,
    activo: (!x.minimizado && x.id === E.activo) || undefined, visible: (!x.minimizado && E.visibles?.includes(x.id)) || undefined };
}

const AVISO_REINICIO = 'La app se reinició para aplicar una actualización y tu turno se cortó a la mitad. Continúa exactamente donde te quedaste. Si ya habías terminado, responde sólo «listo».';

async function prepararReinicio({ reanudar = true } = {}) {
  if (E.restaurandoPestanas) throw new Error('Espera a que termine la restauración de las pestañas.');
  const regulares = [...E.hilos.values()].filter((x) =>
    !(typeof esHiloInternoDeFlujo === 'function' && esHiloInternoDeFlujo(x))
    && !(typeof esHiloRama === 'function' && esHiloRama(x))
  );
  const pendientes = (x) => (x.cola || []).filter((m) => m.modo !== 'daemon' && (m.modo !== 'nativo' || ocupado(x))).filter((m) => m.texto);
  for (const x of E.hilos.values()) if (x.cola?.length) guardarColaPersistida(x, pendientes(x));
  const foto = regulares.filter(tieneSesionPersistida).map((x) => ({
    id: x.conv || x.sessionId, chatId: x.chatId, proveedor: x.proveedor, cwd: x.cwd, titulo: x.titulo,
    trabajando: ocupado(x) || (x.cola || []).some((m) => m.modo === 'nativo'),
    enCola: pendientes(x).length,
    flujo: null,
    activo: x.id === E.activo || undefined, visible: E.visibles?.includes(x.id) || undefined,
  }));

  const flujosTrabajando = [...E.hilos.values()]
    .filter((x) => x.flujo?.flujo && !x.efimero && (ocupado(x) || (x.cola || []).length > 0))
    .map((x) => ({ flujo: x.flujo.flujo, rol: x.flujo.rol, trabajando: ocupado(x), enCola: (x.cola || []).filter((m) => m.texto).length }));
  await confirmarDiariosAlCerrar([...E.hilos.values()]);
  if (typeof guardarConversaciones === 'function') await guardarConversaciones(true);
  E.datos.pestanas = regulares.filter(pestanaRecordable).map(fotoPestana);
  E.datos.reanudar = !reanudar ? null : {
    t: Date.now(),
    chats: foto.filter((c) => c.trabajando || c.enCola),
    flujos: flujosTrabajando,
    vistaFlujo: E.vista?.tipo === 'flujos' ? (typeof FL !== 'undefined' ? FL.sel : null) : null,
  };

  const tieneBorrador = x => x.ui?.texto?.value?.trim() || x.adjuntos?.length;
  const conContenido = new Set([...E.hilos.values()].filter(tieneBorrador).map(claveBorrador));
  for (const x of E.hilos.values()) {
    if (conContenido.has(claveBorrador(x)) && !tieneBorrador(x)) clearTimeout(x._tBorrador);
    else volcarBorradorAhora(x, { recordar: false });
  }
  await COLAS.escritura;
  await guardar(true, { confirmar: true });
  return { listo: true, chats: foto.length, trabajando: foto.filter((c) => c.trabajando).length };
}

function migrarPestanasGuardadas(guardadas) {
  const ab = guardadas.map((p) => ({ ...p, chatId: p.chatId || nuevoChatId() }));
  const clavesHistorial = guardadas.map((p) => p.nuevoSinSesion ? null : historialDeBorrador(p.conv || p.id));
  for (const [i, p] of guardadas.entries()) {
    if (p.chatId) continue;
    const historial = clavesHistorial[i];
    if (historial && clavesHistorial.filter((id) => id === historial).length === 1) {
      const id = p.conv || p.id;
      ab[i].chatId = identidadDeChatGuardado(id) || ab[i].chatId;
    }

    if (p.nuevoSinSesion && p.id?.startsWith('borrador-local:')) migrarRedactorLegado(p.id, ab[i].chatId);
  }
  const clavesLegadas = new Set([pref('borradores', {}), pref('pegados', {}), COLAS.mapa]
    .flatMap(Object.keys).filter((clave) => clave.startsWith('nuevo:')));
  for (const clave of clavesLegadas) {
    const cwd = clave.slice('nuevo:'.length);
    const candidatas = ab.filter((p, i) => !guardadas[i]?.chatId && p.nuevoSinSesion && p.cwd === cwd);
    const destino = candidatas.length === 1 && !hayRedactorLegado(candidatas[0].chatId)
      && (!candidatas[0].borrador || candidatas[0].borrador === pref('borradores', {})[clave])
      ? candidatas[0]
      : { chatId: nuevoChatId(), cwd, nuevoSinSesion: true, titulo: 'Borrador recuperado' };
    if (!destino.id) { destino.id = destino.chatId; ab.push(destino); }
    migrarRedactorLegado(clave, destino.chatId);
  }
  if (guardadas.some((p) => !p.chatId) || clavesLegadas.size) fijarPref('pestanas', ab);
  return ab;
}

async function restaurarPestanas() {
  const ab = migrarPestanasGuardadas(pref('pestanas', []));
  if (!ab.length) return false;
  let activo = null;
  const visibles = [];
  for (const p of ab) {
    if (p.nuevoSinSesion && p.cwd) {
      const provCand = p.actual || p.proveedor;
      const prov = Object.hasOwn(PROV, provCand) ? provCand : (provDisponibles()[0] || 'claude');
      const x = crearHilo(p.cwd, { chatId: p.chatId, nuevoSinSesion: true, forkPendiente: p.forkPendiente, motorSinIdentidad: p.motorSinIdentidad, titulo: p.titulo, idProveedor: null }, prov);
      x.titulo = p.titulo || 'Chat nuevo';
      x.bifurcarDe = p.bifurcarDe || null;
      restaurarEnviosPendientes(x);
      if (p.modelo) x.modelo = p.modelo;
      if (p.esfuerzo) x.esfuerzo = p.esfuerzo;
      if (p.modo) {
        x.modo = degradarModoPersistido(p.modo);
        if (x.ui?.modo) x.ui.modo.value = x.modo;
      }
      if (p.sandbox != null) x.sandbox = !!p.sandbox;
      if (p.origen) x.origen = p.origen;
      if (p.borrador && x.ui?.texto && !x.ui.texto.value) {
        x.ui.texto.value = p.borrador;
      }
      x.minimizado = !!p.minimizado;
      pintarProveedor(x);
      pintarCabeceraHilo(x);
      if (!x.minimizado && p.activo) activo = x.id;
      if (!x.minimizado && p.visible) visibles.push(x.id);
      continue;
    }
    const registrada = typeof convDe === 'function' && convDe(p.conv || p.id);
    const enConv = registrada && (!registrada.chatId || registrada.chatId === p.chatId)
      && (p.conv || !p.proveedor || registrada.id === p.id || registrada.sesiones?.[p.proveedor]?.id === p.id)
      ? registrada : null;
    const cid = enConv?.id || p.conv || p.id;
    const ocultos = typeof idsOcultosDeFlujos === 'function' ? idsOcultosDeFlujos() : new Set();
    if (typeof esChatDerivadoDeFlujo === 'function' && esChatDerivadoDeFlujo(p, ocultos)) continue;

    const proveedorIndice = enConv?.activo || p.proveedor || p.actual;
    const c = E.chats.find((c) => (c.id === cid || c.id === p.id)
      && (!c.chatId || c.chatId === p.chatId)
      && (!proveedorIndice || (c.proveedor || 'claude') === proveedorIndice))
      || (enConv ? { id: enConv.id, conv: true, cwd: enConv.cwd, titulo: enConv.titulo || p.titulo || 'Chat', archivo: p.archivo || '', proveedor: enConv.activo || p.actual || p.proveedor || 'claude', modificado: enConv.modificado || Date.now() } : null)
      || (p.cwd ? { id: p.id, cwd: p.cwd, titulo: p.titulo || 'Chat', archivo: p.archivo || '', proveedor: p.proveedor || 'claude', modificado: Date.now() } : null);
    if (!c) continue;

    const motor = DAEMON_UI.motoresPorChatId.get(p.chatId);
    const enCurso = motor && motor.pid === DAEMON_UI.pid && motor.chatId === p.chatId
      && motor.proveedor === (p.actual || p.proveedor) && motor.convId === cid;
    const cwdRestaurado = (enCurso && motor.cwd) || p.cwd;
    await abrirChat({ ...c, chatId: p.chatId, forkPendiente: p.forkPendiente, motorSinIdentidad: p.motorSinIdentidad },
      { diferir: !p.activo && !p.visible, cwdRestaurado });
    const x = hiloDeChat(p.chatId);
    if (!x) continue;
    x.bifurcarDe = p.bifurcarDe || x.bifurcarDe || null;
    restaurarEnviosPendientes(x);
    if (p.sandbox != null) x.sandbox = !!p.sandbox;
    if (p.origen) x.origen = p.origen;
    if (p.modelo) x.modelo = p.modelo;
    if (p.esfuerzo) x.esfuerzo = p.esfuerzo;
    if (p.modo) {
      x.modo = degradarModoPersistido(p.modo);
      if (x.ui?.modo) x.ui.modo.value = x.modo;
    }
    if (p.rapido != null) x.rapido = !!p.rapido;
    if (typeof hidratarRamasDeMain === 'function') hidratarRamasDeMain(x);
    if (!x.conv && p.sesiones) x.sesiones = p.sesiones;
    if (!x.conv && p.actual && p.actual !== x.proveedor) {
      x.sesiones = { ...(x.sesiones || {}), [x.proveedor]: x.sesiones?.[x.proveedor] || { id: x.sessionId, hastaSeq: x.mensajes.length } };
      x.proveedor = p.actual; x.sessionId = x.sesiones[p.actual]?.id || null; x.propio = true;
      pintarProveedor(x); pintarCabeceraHilo(x);
    }
    if (p.traspaso && !x.traspaso) {
      x.traspaso = p.traspaso;
      x._origenRelevo = p.origenRelevo;
      x._contextoRelevo = p.origenRelevo ? p.traspaso : null;
    }
    if (p.minimizado && !p.activo) x.minimizado = true;
    if (p.activo && !p.minimizado) activo = x.id;
    if (p.visible && !p.minimizado) visibles.push(x.id);
  }
  if (activo != null) { E.visibles = visibles.includes(activo) ? visibles : [activo]; mostrarHilo(activo); }
  else if (E.hilos.size > 0) { irA('explorador'); }
  return activo != null || E.hilos.size > 0;
}

let reinicioPorReanudar = false;
const reanudarReinicioPendiente = () => (reinicioPorReanudar ? reanudarTrasReinicio() : null);

async function reanudarTrasReinicio() {
  reinicioPorReanudar = typeof DAEMON_UI !== 'undefined' && DAEMON_UI.propietario === null;
  if (reinicioPorReanudar) return;
  const r = pref('reanudar', null);
  fijarPref('reanudar', null);
  if (!r || Date.now() - r.t > 30 * 60e3) return;

  const restaurarFoco = () => {
    if (r.vistaFlujo && typeof flujosParaTiras === 'function'
        && flujosParaTiras().some(f => f.id === r.vistaFlujo)) abrirVisorFlujo(r.vistaFlujo);
  };

  if (typeof daemonPropietario === 'function' && daemonPropietario()) {
    restaurarFoco();
    return;
  }
  const flujosIds = [...new Set([
    ...(r.chats || []).filter((c) => c.flujo).map((c) => c.flujo.flujo),
    ...(r.flujos || []).map((fn) => fn.flujo),
  ])];
  for (const id of flujosIds) { const f = flujoDe(id); if (f) await iniciarFlujo(f, { enfocar: false, conservarVista: true }).catch(() => {}); }
  let n = 0;
  for (const fn of r.flujos || []) {
    const f = flujoDe(fn.flujo);
    const nodo = f?.nodos?.find((o) => o.rol === fn.rol);
    const x = f && nodo && hiloDeNodo(f, nodo);
    if (!x) continue;
    const recuperada = fn.cola?.length || fn.enCola ? retirarColaRestaurada(x) : [];
    if (fn.trabajando) {
      const previo = x.ui.texto.value;
      x.ui.texto.value = AVISO_REINICIO;
      await enviar(x);
      x.ui.texto.value = previo;
      n++;
    }

    for (const t of fn.cola?.length ? fn.cola : recuperada) (x.cola ||= []).push({ texto: t, adjuntos: [], uuid: crypto.randomUUID(), modo: 'local' });
    guardarColaPersistida(x);
    pintarCola(x);
    if (!ocupado(x)) enviarDeCola(x);
  }
  restaurarFoco();
  for (const c of r.chats) {
    const x = hiloDeChat(c.chatId || c.id);
    if (!x) continue;
    if (x.porCargar) await cargarHistorial(x, x.porCargar);
    const recuperada = c.cola?.length || c.enCola ? retirarColaRestaurada(x) : [];
    if (c.trabajando) {
      const previo = x.ui.texto.value;
      x.ui.texto.value = AVISO_REINICIO;
      await enviar(x);
      x.ui.texto.value = previo;
      n++;
    }
    for (const t of c.cola?.length ? c.cola : recuperada) (x.cola ||= []).push({ texto: t, adjuntos: [], uuid: crypto.randomUUID(), modo: 'local' });
    guardarColaPersistida(x);
    pintarCola(x);
    if (!ocupado(x)) enviarDeCola(x);
  }
  if (n) tostada(`La app se actualizó: ${n} chat${n > 1 ? 's retoman' : ' retoma'} su trabajo`, 5000);
}
