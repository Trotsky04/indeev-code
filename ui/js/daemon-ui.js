/* Sincronización de la ventana con el daemon. */

'use strict';

const DAEMON_UI = {
  activo: false,
  propietario: null,
  pid: null,
  reservas: [],
  flujosPorConciliar: false,
  deRust: new Set(),
  porAplicar: new Map(),
  vinculos: new Map(),
  alojados: new Set(),
  contratoVinculos: null,
  arranques: new Map(),
  altasExternas: new Map(),
  motoresPorChatId: new Map(),
  contratoSesionMotor: false,
  seqs: {},
  hidratando: null,
  lecturas: new Set(),
  lecturaDeFoto: new WeakMap(),
  repetir: false,
};

const sesionViva = (s) => !!s?.estado && s.estado !== 'terminado' && s.estado !== 'inactivo';
const seqsConocidos = () => ({ ...pref('daemonSeqs', {}), ...DAEMON_UI.seqs });
const anotarSeqDaemon = (hilo, seq) => { DAEMON_UI.seqs[hilo] = Math.max(DAEMON_UI.seqs[hilo] || 0, Number(seq) || 0); };
const contar = (v) => (Array.isArray(v) ? v.length : Number(v) || 0);

async function pedirHidratacionDaemon() {
  const lectura = {};
  DAEMON_UI.lecturas.add(lectura);
  let entregada = false;
  try {
    const h = await invoke('daemon_hidratar_gui', { desdeSeqs: seqsConocidos() });
    if (!h?.ok) return null;
    DAEMON_UI.activo = true;
    DAEMON_UI.propietario = h.daemonPropietario === true;
    DAEMON_UI.lecturaDeFoto.set(h, lectura);
    entregada = true;
    return h;
  } catch (e) {
    if (!comandoAusente(e)) console.warn('hidratar desde el daemon:', e);
    return null;
  } finally {
    if (!entregada) terminarLecturaHidratacion(lectura);
  }
}

function terminarLecturaHidratacion(lectura) {
  DAEMON_UI.lecturas.delete(lectura);
  for (const [id, fotos] of NUCLEO.hilosCerrados) {
    if (!fotos) continue;
    fotos.delete(lectura);
    if (!fotos.size) NUCLEO.hilosCerrados.delete(id);
  }
}

function reservarSesionesDelDaemon(h) {
  DAEMON_UI.relevosPorChat = h?.relevosPorChat === true;
  DAEMON_UI.entregaDurable = h?.daemonPropietario === true && h.entregaDurable === true;
  DAEMON_UI.deRust = new Set((h?.hilos || []).filter((m) => m.creadoPorRust).map((m) => String(m.hiloId)));
  if ([...(h?.motoresAlojados || []), ...(h?.sesiones || [])].some((m) => Object.hasOwn(m || {}, 'sesionMotor'))) {
    DAEMON_UI.contratoSesionMotor = true;
  }
  const alojados = new Set((h?.motoresAlojados ?? h?.claudeAlojados ?? []).filter((m) => m.convId !== undefined).map((m) => String(m.hiloId)));
  DAEMON_UI.reservas = (h?.sesiones || []).filter((s) => sesionViva(s) && !NUCLEO.hilosCerrados.has(String(s.sesionId)) && /^\d+$/.test(String(s.sesionId))
    && (alojados.has(String(s.sesionId)) || !E.hilos.has(+s.sesionId)));
  const sesiones = new Map(DAEMON_UI.reservas.map((s) => [String(s.sesionId), s]));
  DAEMON_UI.motoresPorChatId.clear();
  for (const m of h?.daemonPropietario ? h.motoresAlojados || [] : []) {
    const s = sesiones.get(String(m.hiloId));
    const traeSesionMotor = Object.hasOwn(m, 'sesionMotor') || Object.hasOwn(s || {}, 'sesionMotor');
    const mismaSesionMotor = !traeSesionMotor
      || (typeof m.sesionMotor === 'string' && typeof s?.sesionMotor === 'string' && m.sesionMotor === s.sesionMotor);
    if (m.chatId && h.daemonPid != null && m.gen != null && typeof m.convId === 'string'
      && s?.chatId === m.chatId && s.proveedor === m.proveedor && s.gen === m.gen && s.convId === m.convId && mismaSesionMotor) {
      DAEMON_UI.motoresPorChatId.set(m.chatId, { ...s, ...m, hiloId: String(m.hiloId), pid: h.daemonPid });
    }
  }

  const roles = new Set(pref('flujos', []).flatMap(f => (f.nodos || []).map(n => n.sesionInterna?.chatId)).filter(Boolean));
  const vistasLegadas = pref('pestanas', []).filter((p) => p.motorSinIdentidad);
  DAEMON_UI.reservas = DAEMON_UI.reservas.map((s) => {
    if (roles.has(s.chatId)) return { ...s, flujo: true };
    const vista = !s.chatId && alojados.has(String(s.sesionId)) && vistasLegadas.find((p) =>
      mismoMotorLegado(p.motorSinIdentidad, String(s.sesionId), h.daemonPid, s.gen));
    return vista ? { ...s, chatIdLocal: vista.chatId } : s;
  });

  for (const s of h?.sesiones || []) {
    if (/^\d+$/.test(String(s.sesionId)) && Number.isSafeInteger(+s.sesionId)) idHilo = Math.max(idHilo, +s.sesionId);
  }

  for (const p of h?.permisos || []) idHilo = Math.max(idHilo, Number(p.hiloId) || 0);
}

const mismoMotorLegado = (v, hiloId, pid, gen) =>
  !!v && pid != null && v.hiloId === hiloId && v.pid === pid && v.gen === gen;

function tomarIdDeSesionViva(_cwd, chat) {
  const porChat = chat?.chatId ? DAEMON_UI.reservas.findIndex((s) => (s.chatId || s.chatIdLocal) === chat.chatId) : -1;
  const i = porChat >= 0 ? porChat : DAEMON_UI.reservas.findIndex((s) => !s.chatId && !s.chatIdLocal && !chat?.motorSinIdentidad && chat?.id && s.convId === chat.id);
  if (i < 0) return 0;
  const [s] = DAEMON_UI.reservas.splice(i, 1);
  const id = E.hilos.has(+s.sesionId) ? ++idHilo : +s.sesionId;
  DAEMON_UI.porAplicar.set(id, s);
  return id;
}

function vinculoAlojado(hilo) {
  const v = DAEMON_UI.vinculos.get(String(hilo));
  return v && v.pid === DAEMON_UI.pid && E.hilos.get(v.x.id) === v.x ? v : null;
}

function pestanaDeMotorLocal(hilo) {
  const id = String(hilo);
  const x = E.hilos.get(+id);
  if (x && !x._sesionMotorAlojado && hiloIdDeMotor(x) === id) return x;
  return [...E.hilos.values()].find((o) => o._hiloLocalNucleo === id && !o._sesionMotorAlojado);
}

function pestanaDeMotor(hilo, { gen, daemonPid, alojado } = {}) {
  const id = String(hilo);
  const v = vinculoAlojado(id);
  if (v) return (gen == null || gen === v.gen) && (daemonPid == null || daemonPid === v.pid) ? v.x : null;
  if (DAEMON_UI.alojados.has(id) || (alojado && DAEMON_UI.contratoVinculos !== false)) return null;
  return pestanaDeMotorLocal(id);
}

function conservarDiarioDeRol(x, v, desdeFoto = false) {
  if (!x.esNodoFlujo || x.efimero || x.eraChatUsuario || !x.flujo?.flujo || !x.flujo.rol
    || x.esRama || x.forkPendiente || x._motorSinIdentidad || !v?.convId || v.forkPadre
    || v.x !== x || v !== x._sesionMotorAlojado || vinculoAlojado(v.hiloId) !== v
    || !v.chatId || v.chatId !== x.chatId || v.gen !== x.gen || x.cerradas.has(v.gen)
    || !v.sesionMotorConocida || !v.sesionMotor || (v.sesionMotor !== x.sessionId && (!desdeFoto || x.sessionId))
    || v.proveedor !== x.proveedor || v.flujo !== x.flujo.flujo || v.rol !== x.flujo.rol
    || (conversacionDe(x) && conversacionDe(x) !== v.convId)) return;
  const f = flujoDe(x.flujo.flujo);
  const candidatos = f?.nodos.filter(o => o.rol === x.flujo.rol);
  const n = candidatos?.length === 1 ? candidatos[0] : null;
  const previa = n?.sesionInterna;
  if (!n || n.proveedor !== x.proveedor || !previa || previa.chatId !== x.chatId
    || previa.proveedor !== x.proveedor || (previa.id && previa.id !== v.sesionMotor)
    || (previa.convId && previa.convId !== v.convId)) return;
  if (!x.sessionId) {
    x.sessionId = v.sesionMotor;
    recordarSesionNativaChat(x, x.sessionId);
  }
  if (!conversacionDe(x)) x.convRust = v.convId;
  if (previa.convId === v.convId && previa.id === x.sessionId) return;
  vincularSesionInternaNodo(x);
  if (NUCLEO.listo) void sincronizarEspacioConDaemon();
}

function desvincularMotor(x) {
  if (x._compactandoDesde) mostrarCompactacion(x, null);
  const v = x._sesionMotorAlojado;
  if (v && DAEMON_UI.vinculos.get(v.hiloId) === v) {
    conservarDiarioDeRol(x, v);
    DAEMON_UI.vinculos.delete(v.hiloId);
  }
  x._sesionMotorAlojado = null;
  x._sincronizarAlojado = null;
  x._seqAlojado = null;
  x._seqCierreAlojado = null;
  x._turnoAlojado = null;
}

function vincularMotor(x, hilo, convId, gen, chatId = null, sesionMotor) {
  const hiloId = String(hilo);
  const actual = vinculoAlojado(hiloId);
  if (convId) recordarIdentidadDelHistorial(x, convId);
  if (actual?.x === x && actual.gen === gen) {
    actual.convId = convId;
    actual.chatId = chatId;
    if (typeof sesionMotor === 'string') {
      actual.sesionMotor = sesionMotor;
      actual.sesionMotorConocida = true;
    }
    return actual;
  }
  if (actual && actual.x !== x) desvincularMotor(actual.x);
  desvincularMotor(x);
  const local = pestanaDeMotorLocal(hiloId);
  if (local && local !== x) local._hiloLocalNucleo = String(++idHilo);
  const v = { x, hiloId, convId, gen, chatId, proveedor: x.proveedor, flujo: x.flujo?.flujo, rol: x.flujo?.rol,
    sesionMotor: typeof sesionMotor === 'string' ? sesionMotor : '',
    sesionMotorConocida: typeof sesionMotor === 'string', pid: DAEMON_UI.pid, avisosTurno: 0 };
  x._sesionMotorAlojado = v;
  x.turnoMotor = undefined;
  x.turnoPorCargar = true;
  x._lecturaTurnoLocal = null;
  DAEMON_UI.vinculos.set(hiloId, v);
  DAEMON_UI.alojados.add(hiloId);

  if (x._pausaRelevoPendiente && !x._retencionesCola) {
    const anterior = x._lecturaCola;
    Promise.resolve().then(() => {
      if (x._sesionMotorAlojado === v && x._pausaRelevoPendiente && x._lecturaCola === anterior) refrescarCola(x);
    });
  }
  if (x.ui?.enviar) pintarBotonEnviar(x);
  programarSyncNucleo();
  return v;
}

function prepararArranqueAlojado(x, hiloId, chatId) {
  if (!DAEMON_UI.contratoVinculos || !DAEMON_UI.propietario) return null;
  const arranque = { x, hiloId, chatId, pid: DAEMON_UI.pid, inicio: null, gen: null };
  DAEMON_UI.arranques.set(hiloId, arranque);
  return arranque;
}

function completarArranqueAlojado(a) {
  if (!a?.inicio || a.gen == null || a.inicio.gen !== a.gen || a.pid !== DAEMON_UI.pid
    || DAEMON_UI.arranques.get(a.hiloId) !== a || E.hilos.get(a.x.id) !== a.x) return null;
  const idNativo = a.inicio.ev.session_id;
  const confirmado = idNativo === a.x.forkPendiente ? null : idNativo;
  const convId = conversacionDe(a.x) || (DAEMON_UI.contratoSesionMotor ? a.x._convIdChat || '' : confirmado || convIdDePestana(a.x));
  if (convId && !conversacionDe(a.x)) a.x._convIdChat = convId;
  const sesionMotor = a.inicio.sesionMotor;
  const forkConfirmado = !a.x.forkPendiente || (!DAEMON_UI.contratoSesionMotor
    && idNativo && idNativo !== a.x.forkPendiente);
  DAEMON_UI.arranques.delete(a.hiloId);
  const v = vincularMotor(a.x, a.hiloId, convId, a.gen, a.chatId, sesionMotor);
  if (!forkConfirmado && a.x.forkPendiente) v.forkPadre = a.x.forkPendiente;
  v.chatIdDelArranque = a.chatId;
  if (forkConfirmado && a.x.forkPendiente) a.x._forkNativoPendiente?.resolver(true);
  else if (v.forkPadre) {
    void hidratarDaemon();
    return null;
  }
  return v;
}

async function validarDestinoAlojado(x) {
  if (!x || E.hilos.get(x.id) !== x || x.forkPendiente) return null;
  const genValida = (gen) => Number.isSafeInteger(gen) && gen >= 0 && x.gen === gen && !x.cerradas.has(gen);
  const v = x._sesionMotorAlojado;
  if (!v) {
    const hiloId = hiloIdDeMotor(x);
    const arranque = DAEMON_UI.arranques.get(String(hiloId));
    if (arranque) {
      if (arranque.x !== x || arranque.pid !== DAEMON_UI.pid || !arranque.chatId
        || arranque.chatId !== x.chatId || !genValida(arranque.gen)) return null;
      const { chatId, gen } = arranque;
      return { hiloId, vinculo: { chatId, gen }, chatId, gen, sesionMotor: '' };
    }
    if (DAEMON_UI.alojados.has(String(hiloId)) || DAEMON_UI.motoresPorChatId.has(x.chatId)) return null;
    return { hiloId, vinculo: undefined, chatId: x.chatId || null, gen: x.gen, sesionMotor: '' };
  }
  if (vinculoAlojado(v.hiloId) !== v || v.x !== x || v.pid !== DAEMON_UI.pid || v.forkPadre) return null;
  const { chatId, gen } = v;
  if (!Number.isSafeInteger(gen) || gen < 0) return null;
  if ((chatId || DAEMON_UI.contratoSesionMotor) && (!chatId || chatId !== x.chatId || !genValida(gen))) return null;
  return {
    hiloId: v.hiloId, vinculo: chatId ? { chatId, gen } : undefined, chatId, gen,
    sesionMotor: v.sesionMotor || '', vinculoMotor: v,
  };
}

function pestanaDeEventoAlojado(payload) {
  if (payload.gen == null) return null;
  const x = pestanaDeMotor(payload.hilo, payload);
  if (x) return x;
  const hilo = String(payload.hilo);
  const a = DAEMON_UI.arranques.get(hilo);

  if (!a && DAEMON_UI.propietario && DAEMON_UI.contratoVinculos
      && (payload.daemonPid == null || payload.daemonPid === DAEMON_UI.pid)
      && !vinculoAlojado(hilo) && !NUCLEO.hilosCerrados.has(hilo)
      && ['iniciado', 'turno', 'texto'].includes(payload.ev?.tipo)) {
    const clave = [DAEMON_UI.pid, hilo, payload.gen].join('/');
    const altas = DAEMON_UI.altasExternas;
    const ahora = Date.now();
    const previa = altas.get(clave);
    if (!previa || ahora - previa >= 5000) {
      if (altas.size >= 128) altas.delete(altas.keys().next().value);
      altas.set(clave, ahora);
      void hidratarDaemon().catch(() => altas.delete(clave));
    }
    return null;
  }

  if (a && payload.ev?.tipo === 'turno' && a.gen === payload.gen
    && a.pid === DAEMON_UI.pid && (payload.daemonPid == null || payload.daemonPid === a.pid)
    && a.chatId && a.chatId === a.x.chatId && a.x.gen === a.gen && !a.x.cerradas.has(a.gen)
    && E.hilos.get(a.x.id) === a.x && !a.x.forkPendiente) {
    void hidratarDaemon();
    return null;
  }
  if (!a || payload.ev?.tipo !== 'iniciado' || (a.gen != null && payload.gen !== a.gen)
    || (payload.daemonPid != null && payload.daemonPid !== a.pid)) return null;
  a.inicio = payload;
  return completarArranqueAlojado(a)?.x;
}

function aplicarSesionDaemon(x, s) {
  if (!s?.estado) return;
  if (x.forkPendiente) {
    x.estado = x._forkNativoPendiente ? 'arrancando' : 'inactivo';
  } else if (!sesionViva(s)) {
    if (x.estado !== 'inactivo') x.estado = 'inactivo';
  } else {
    if (x.estado === 'inactivo') {
      x.gen = -1;
      x.arrancado = { modelo: x.modelo, modo: x.modo, esfuerzo: x.esfuerzo, rapido: x.rapido };
    }
    x.estado = s.estado === 'trabajando' ? 'trabajando' : 'activo';
  }
  if (s.gen != null) x.gen = s.gen;
  anotarSeqDaemon(hiloIdDeMotor(x), s.ultimoSeq);
  pintarEstado(x);
}

function reproducirEventosPerdidos(perdidos, base) {
  const planos = Array.isArray(perdidos)
    ? perdidos.flatMap((p) => (p.eventos ? p.eventos.map((e) => ({ ...e, sesionId: p.sesionId })) : [p]))
    : Object.entries(perdidos || {}).flatMap(([sesionId, lista]) => (lista || []).map((e) => ({ ...e, sesionId })));
  for (const e of planos.sort((a, b) => a.seq - b.seq)) {
    const id = String(e.sesionId);
    const alojado = e.payload?.alojado === true;
    const gen = e.payload?.gen;
    if (alojado && gen == null) continue;
    const x = alojado ? pestanaDeMotor(id, { alojado, gen, daemonPid: e.daemonPid ?? e.payload?.daemonPid }) : pestanaDeMotorLocal(id);
    if (!x || base[id] === undefined || e.seq <= base[id] || e.tipo !== 'hilo') continue;
    const ev = e.payload?.ev || e.payload;

    if (ev?.tipo && ev.tipo !== 'permiso') recibirEventoDeHilo({ payload: { ...e.payload, hilo: id, gen: gen ?? x.gen, ev, alojado, seq: e.seq } });
    anotarSeqDaemon(id, e.seq);
  }
}

const convIdDePestana = (x) => conversacionDe(x) ?? x._convIdChat ?? DAEMON_UI.porAplicar.get(x.id)?.convId ?? x._sesionMotorAlojado?.convId ?? '';

function mostrarCierrePendiente(x, foto, cierre) {
  const { turno, seq, tsMs } = cierre;
  const pregunta = turno?.pregunta;
  const continuacion = pregunta?.continuacion === true;
  if (foto.estado !== 'activo' || !foto.chatId || foto.chatId !== x.chatId
    || !foto.sesionMotor || foto.sesionMotor !== x.sessionId || x.forkPendiente || x._turnoAlojado
    || !foto.convId || pregunta?.convId !== foto.convId || !pregunta.turnoId
    || !(pregunta.ts > 0 && pregunta.ts <= tsMs) || (!pregunta.texto && !continuacion) || !turno.texto
    || cierre.ev.ok !== true || turno.compactacionManual
    || seq <= (x._seqCierreAlojado ?? 0)) return;
  const ultimo = x.mensajes.findLast(m => (!m.efimero || m.recuperadoNativo) && ['usuario', 'asistente', 'herramienta'].includes(m.rol));
  const ts = typeof ultimo?.ts === 'number' ? ultimo.ts : Date.parse(ultimo?.ts);
  const anclada = !continuacion && ultimo?.rol === 'usuario' && ts === pregunta.ts && ultimo.texto === pregunta.texto;
  if (ultimo && !anclada && !(ts < pregunta.ts)) return;
  const intervenciones = turno.intervenciones || [];
  if (!Array.isArray(intervenciones) || intervenciones.some(i => typeof i?.texto !== 'string'
    || !(i.ts >= pregunta.ts && i.ts <= tsMs))) return;
  const herramientas = turno.herramientas || [];
  const ids = new Set(herramientas.map(h => h.id).filter(Boolean));
  if (ids.size && x.mensajes.some(m => m.rol === 'herramienta' && ids.has(m.id))) return;
  if (!anclada && !continuacion) agregar(x, { rol: 'usuario', texto: pregunta.texto, ts: pregunta.ts, historia: true });
  const intervencion = (i) => agregar(x, { rol: 'usuario', texto: i.texto, ts: i.ts, historia: true,
    intervencion: true, imagenes_omitidas: Number.isInteger(i.imagenes) ? i.imagenes : 0 });
  const herramienta = (h) => agregar(x, { rol: 'herramienta', historia: true, prov: x.proveedor, ts: tsMs,
    id: h.id, nombre: h.nombre, entrada: h.entrada, resultado: h.resultado?.texto, error: h.resultado?.error,
    detalle: h.resultado?.detalle, imagenes: h.resultado?.imagenes, imagenes_omitidas: h.resultado?.imagenes_omitidas });
  const asistente = (texto) => agregar(x, { rol: 'asistente', texto, ts: tsMs, prov: x.proveedor, historia: true });
  const pasos = pasosDeTurno(turno);
  if (pasos) {
    for (const paso of pasos) {
      if (paso.herramienta) herramienta(paso.herramienta);
      else if (paso.texto != null) asistente(paso.texto);
      else intervencion(intervenciones[paso.intervencion]);
    }
  } else {
    for (const i of intervenciones) intervencion(i);
    for (const h of herramientas) herramienta(h);
    asistente(turno.texto);
  }
  x._seqCierreAlojado = seq;
  if (x.conv && !x.efimero && !x.esNodoFlujo) volcarDiario(x);
}

function sincronizarMotorAlojado(x, { releer = false } = {}) {
  const proveedor = x.proveedor;
  const tomada = DAEMON_UI.porAplicar.get(x.id);
  const identidad = x._sesionMotorAlojado || tomada;
  const convId = identidad?.convId ?? convIdDePestana(x);
  const chatId = identidad?.chatId || null;
  const genInicial = x.gen;
  const gen = identidad?.gen ?? genInicial;
  const sesionMotor = identidad?.sesionMotor;
  const avisosTurno = identidad?.avisosTurno;
  if (!identidad && DAEMON_UI.contratoVinculos === true) return Promise.resolve();
  if (x._sincronizarAlojado?.proveedor === proveedor && x._sincronizarAlojado.convId === convId && x._sincronizarAlojado.chatId === chatId && x._sincronizarAlojado.gen === gen && x._sincronizarAlojado.sesionMotor === sesionMotor) {
    if (releer) x._sincronizarAlojado.repetir = true;
    return x._sincronizarAlojado.promesa;
  }
  const previa = x._sincronizarAlojado;
  const eventos = previa?.proveedor === proveedor && (previa.convId === convId || (identidad && previa.identidad === identidad)) ? previa.eventos : [];
  const sincronizacion = { proveedor, convId, chatId, gen, sesionMotor, identidad, eventos };
  x._sincronizarAlojado = sincronizacion;
  sincronizacion.promesa = (async () => {
    const hilo = hiloIdDeMotor(x);
    try {
      if (x.porCargar) await cargarHistorial(x, x.porCargar);
      else if (x._cargaHistorial) await x._cargaHistorial;
      if (x._sincronizarAlojado !== sincronizacion) return;
      const desdeSeq = x._seqAlojado ?? 0;
      let r;
      do {
        sincronizacion.repetir = false;
        try {
          r = await invoke('hilo_eventos_desde', { hiloId: hilo, desdeSeq });
        } catch (e) {
          if (!sincronizacion.repetir) throw e;
        }
        if (x._sincronizarAlojado !== sincronizacion) return;
      } while (sincronizacion.repetir);
      const foto = r?.instantanea;
      if (E.hilos.get(x.id) !== x || x.proveedor !== proveedor || foto?.gen == null || x.cerradas.has(foto.gen)) return;

      const fotoD5 = Object.hasOwn(foto, 'convId');
      const chatDeFoto = foto.chatId || null;
      const mismoChat = chatId
        ? (chatDeFoto === chatId && x.chatId === chatId) || (!DAEMON_UI.contratoSesionMotor && !chatDeFoto && x.chatId === chatId)
        : !chatDeFoto || (chatDeFoto === identidad?.chatIdDelArranque && chatDeFoto === x.chatId);
      if ((identidad || fotoD5) && (!identidad || vinculoAlojado(hilo) !== identidad
        || (identidad.convId && foto.convId !== identidad.convId) || (!identidad.convId && convId && foto.convId !== convId) || foto.gen !== gen
        || !mismoChat || identidad.proveedor !== x.proveedor || (x.gen !== genInicial && x.gen !== gen)
        || ((foto.daemonPid ?? r.daemonPid ?? identidad.pid) !== identidad.pid))) return;
      if (DAEMON_UI.contratoSesionMotor && (!Object.hasOwn(foto, 'sesionMotor') || typeof foto.sesionMotor !== 'string'
        || (identidad?.sesionMotorConocida && foto.sesionMotor !== sesionMotor))) return;
      if (r.sesion?.proveedor && r.sesion.proveedor !== proveedor) return;
      if (foto.seq < desdeSeq) return;

      if (x.esRama && x.gen > 0 && x.gen !== gen) return;
      if (identidad && DAEMON_UI.contratoSesionMotor && !identidad.sesionMotorConocida) {
        identidad.sesionMotor = foto.sesionMotor;
        identidad.sesionMotorConocida = true;
      }
      if (identidad && !identidad.convId && typeof foto.convId === 'string') {
        identidad.convId = foto.convId;
        if (!conversacionDe(x)) x._convIdChat = foto.convId;
      }
      if (identidad?.forkPadre) {
        if (foto.gen !== gen || !foto.sesionMotor || foto.sesionMotor === identidad.forkPadre) return;
        if (typeof confirmarForkAlojadoDesdeFoto === 'function') await confirmarForkAlojadoDesdeFoto(x, foto);
        else x._forkNativoPendiente?.resolver(true);
        if (E.hilos.get(x.id) !== x || vinculoAlojado(hilo) !== identidad || (x.gen !== genInicial && x.gen !== gen)
          || x.proveedor !== proveedor || x.cerradas.has(gen) || x.chatId !== chatDeFoto) return;
        identidad.forkPadre = null;
      }
      if (identidad && chatDeFoto) identidad.chatId = chatDeFoto;
      if (x.esRama && !x.sessionId && !x.forkPendiente && chatDeFoto === x.chatId
        && foto.convId === x.conv && foto.sesionMotor && DAEMON_UI.contratoSesionMotor) {
        x.sessionId = foto.sesionMotor;
        recordarSesionNativaChat(x, x.sessionId);
        guardarSesionDeRama(x);
      } else if (!x.sessionId && !x.esRama && !x.forkPendiente && !x._motorSinIdentidad
        && !x.efimero && !esHiloInternoDeFlujo(x) && !x.esSalaHost && !x.esSalaInvitado
        && DAEMON_UI.contratoSesionMotor && foto.sesionMotor && chatDeFoto && chatDeFoto === x.chatId
        && identidad?.proveedor === x.proveedor && identidad.gen === x.gen && !x.cerradas.has(x.gen)
        && x.conv && foto.convId === x.conv) {
        const ficha = CONV.datos.convs[x.conv];
        const previa = ficha?.sesiones?.[x.proveedor]?.id || x.sesiones?.[x.proveedor]?.id;
        const titular = pref('chatIdsPorSesionNativa', {})[foto.sesionMotor]?.[harnessDeSesion(x.proveedor)];
        if (ficha?.chatId === chatDeFoto && (!titular || titular === chatDeFoto)
          && (!previa || previa === foto.sesionMotor)) {
          x.sessionId = foto.sesionMotor;
          (x.sesiones ||= {})[x.proveedor] = { ...ficha.sesiones?.[x.proveedor], id:x.sessionId };
          recordarSesionNativaChat(x, x.sessionId);
          recordarPestanas(true);
          void registrarConversacion(x, { volcar:false }).catch(() => tostada('No se guardó la sesión recuperada.', 4500));
        }
      }
      const cubiertos = new Map();
      for (const payload of sincronizacion.eventos) {
        if (payload.gen === foto.gen && (esDeltaDeTurnoAlojado(payload.ev) || ['iniciado', 'compactado'].includes(payload.ev.tipo)) && payload.seq > desdeSeq && payload.seq <= foto.seq) {
          cubiertos.set(payload.seq, payload);
        }
      }
      const cierresPendientes = [];
      for (const evento of r.eventos || []) {
        if (!evento.payload?.alojado || !evento.payload.ev) continue;
        const payload = { ...evento.payload, hilo, seq: evento.seq };
        if (evento.seq > foto.seq) sincronizacion.eventos.push(payload);

        else if (payload.gen === foto.gen && (evento.tipo === 'turno_fin' || ['iniciado', 'compactado'].includes(payload.ev.tipo)) && evento.seq > desdeSeq) {
          if (evento.tipo === 'turno_fin') cierresPendientes.push({ ...payload, tsMs: evento.tsMs });
          cubiertos.set(evento.seq, payload);
        }
      }
      x.gen = foto.gen;
      for (const payload of [...cubiertos.values()].sort((a, b) => a.seq - b.seq)) {
        if (!x._turnoAlojado && payload.ev.tipo === 'turno' && !payload.ev.compactacionManual
          && foto.turno?.pregunta && foto.turno.pregunta.turnoId !== payload.turno?.pregunta?.turnoId) continue;
        recibirEventoDeHilo({ payload, desdeReproduccion: true });
      }
      if (identidad && identidad.convId !== foto.convId) return;
      if (fotoD5 && chatDeFoto && foto.sesionMotor) conservarDiarioDeRol(x, identidad, DAEMON_UI.contratoSesionMotor);

      if (fotoD5 && x.estado === 'trabajando' && !x._turnoAlojado && !foto.turno?.pregunta
        && cierresPendientes.some(c => c.seq > (x._seqCierreAlojado ?? 0))) {
        const usuario = ultimoUsuarioDelHilo(x);
        if (x.turnoMotor || (usuario?.envioId && !usuario.historia && usuario !== x._usuarioCerradoAlojado)) return;
      }
      if (identidad?.avisosTurno === avisosTurno) {
        for (const cierre of cierresPendientes.sort((a, b) => a.seq - b.seq)) mostrarCierrePendiente(x, foto, cierre);
      }
      if (fotoD5 && identidad.avisosTurno === avisosTurno) {
        const pregunta = foto.turno?.pregunta;
        const turnoId = (pregunta?.convId ?? '') === foto.convId ? pregunta?.turnoId : undefined;
        x.turnoMotor = foto.turno?.compactacionManual ?? turnoId ?? (foto.estado === 'trabajando' ? undefined : null);
      }
      if (fotoD5 && identidad && identidad.avisosTurno !== avisosTurno) return;
      if (fotoD5 && x.esNodoFlujo && foto.estado !== 'trabajando' && !foto.turno?.pregunta
        && x.estado === 'trabajando' && !flujoPendienteDe(x)) quitarPensando(x);
      aplicarSesionDaemon(x, { estado: foto.estado, ultimoSeq: foto.seq, gen: foto.gen });
      if (!x.forkPendiente && (foto.turno?.texto || foto.turno?.herramientas?.length || foto.turno?.intervenciones?.length)) proyectarTurnoAlojado(x, foto.turno, foto.seq);
      if (!x.forkPendiente && (x._compactandoDesde || foto.turno?.compactandoDesde)) {
        mostrarCompactacion(x, foto.turno?.compactandoDesde);
      }
      x._seqAlojado = foto.seq;
      if (fotoD5 && x.turnoPorCargar) {
        x.turnoPorCargar = false;
        if (x.ui?.enviar) pintarBotonEnviar(x);
      }
    } catch (e) {
      if (x._sincronizarAlojado === sincronizacion) console.warn('sincronizar turno desde el daemon:', e);
    } finally {
      if (x._sincronizarAlojado === sincronizacion) {
        x._sincronizarAlojado = null;
        if (E.hilos.get(x.id) === x && x.proveedor === proveedor) {
          for (const payload of sincronizacion.eventos.sort((a, b) => a.seq - b.seq)) recibirEventoDeHilo({ payload });
          if (!ocupado(x) && flujoPendienteDe(x)) mostrarEnEspera(x);
        }
      }
    }
  })();
  return sincronizacion.promesa;
}

function reutilizarMotorDelChat(x, opciones) {
  const m = DAEMON_UI.motoresPorChatId.get(x.chatId);
  if (x.forkPendiente || !m || m.estado === 'inactivo' || m.proveedor !== x.proveedor
    || x.cerradas.has(m.gen) || NUCLEO.hilosCerrados.has(m.hiloId) || (DAEMON_UI.pid != null && m.pid !== DAEMON_UI.pid)) return false;
  const vinculo = vinculoAlojado(m.hiloId);
  if (vinculo?.x === x && vinculo.gen === m.gen && vinculo.chatId === x.chatId) {
    const llegoAlGuardar = opciones && (opciones.vinculoPrevio !== vinculo || x.estado !== 'arrancando');
    return llegoAlGuardar ? Promise.resolve(x._sincronizarAlojado?.promesa).then(() => true) : false;
  }
  reconocerDaemon({ daemonPid: m.pid });
  vincularMotor(x, m.hiloId, m.convId, m.gen, m.chatId, m.sesionMotor);
  aplicarSesionDaemon(x, m);
  return sincronizarMotorAlojado(x).then(() => true);
}

function seleccionarPestanaAlojada(hilo, { chatId, convId, gen, proveedor, sesionMotor }, sesion) {
  const anterior = vinculoAlojado(hilo);
  if (anterior && gen < anterior.gen) return false;
  const abierta = [...E.hilos.values()];
  const esLegada = (x) => x.proveedor === proveedor && mismoMotorLegado(x._motorSinIdentidad, hilo, DAEMON_UI.pid, gen);
  const porConversacion = (x) => !x._motorSinIdentidad && x.proveedor === proveedor && convId && convIdDePestana(x) === convId;
  const x = chatId ? pestanaConChatId(chatId)
    : abierta.find(esLegada)
      || (anterior && porConversacion(anterior.x) ? anterior.x : null)
      || abierta.find((o) => !o._sesionMotorAlojado && porConversacion(o));
  if (anterior && anterior.x !== x) desvincularMotor(anterior.x);
  if (x) {
    if (x.proveedor !== proveedor) {
      x.proveedor = proveedor;
      x.sessionId = sesion.idProveedor || x.sesiones?.[proveedor]?.id || null;
      pintarProveedor(x);
    }
    const vinculo = vincularMotor(x, hilo, convId, gen, chatId, sesionMotor);
    const arranque = DAEMON_UI.arranques.get(String(hilo));
    if (arranque?.x === x && arranque.gen === gen && arranque.chatId === chatId) DAEMON_UI.arranques.delete(String(hilo));
    if (x.forkPendiente && DAEMON_UI.contratoSesionMotor) vinculo.forkPadre ||= x.forkPendiente;
    recordarSesionNativaChat(x, sesion.idProveedor, proveedor);
  }
  return true;
}

async function aplicarHidratacionDaemon(h, base = {}) {
  if (!h) return 0;
  const lectura = DAEMON_UI.lecturaDeFoto.get(h);
  try {
    return await proyectarHidratacionDaemon(h, base);
  } finally {
    if (lectura) {
      DAEMON_UI.lecturaDeFoto.delete(h);
      terminarLecturaHidratacion(lectura);
    }
  }
}

async function proyectarHidratacionDaemon(h, base) {
  reconocerDaemon(h);
  reservarSesionesDelDaemon(h);
  if (DAEMON_UI.flujosPorConciliar) {
    DAEMON_UI.flujosPorConciliar = false;
    if (DAEMON_UI.motoresPorChatId.size) await restaurarRolesDeFlujos({ soloPendientes: true });
  }
  const alojados = new Map(h.daemonPropietario
    ? (h.motoresAlojados ?? (h.claudeAlojados || []).map((s) => ({ ...s, proveedor: 'claude' })))
      .map((s) => [String(s.hiloId), s])
    : []);
  const sesiones = new Map((h.sesiones || []).map((s) => [String(s.sesionId), s]));
  if (h.actividad || [...alojados.values()].some((m) => m.convId !== undefined)) DAEMON_UI.contratoVinculos = true;
  else if (h.daemonPropietario) DAEMON_UI.contratoVinculos ??= false;

  const confirmados = new Map();
  for (const [id, motor] of alojados) {
    if (motor.convId === undefined) continue;
    DAEMON_UI.alojados.add(id);
    if (NUCLEO.hilosCerrados.has(id)) continue;
    const sesion = sesiones.get(id);
    const traeSesionMotor = Object.hasOwn(motor, 'sesionMotor') || Object.hasOwn(sesion || {}, 'sesionMotor');
    const mismaSesionMotor = !traeSesionMotor
      || (typeof motor.sesionMotor === 'string' && typeof sesion?.sesionMotor === 'string' && motor.sesionMotor === sesion.sesionMotor);
    if (typeof motor.convId !== 'string' || motor.gen == null || sesion?.convId !== motor.convId || sesion.gen !== motor.gen
      || (sesion.chatId || null) !== (motor.chatId || null) || sesion.proveedor !== motor.proveedor || !mismaSesionMotor) continue;

    if (DAEMON_UI.deRust.has(id) && motor.chatId && !pestanaConChatId(motor.chatId)) {
      const meta = h.hilos?.find(m => String(m.hiloId) === id && m.creadoPorRust && (m.principalId || m.esNodoFlujo));
      if (meta && (!meta.chatId || meta.chatId === motor.chatId) && meta.convId === motor.convId && meta.proveedor === motor.proveedor) {
        proyectarHiloDeRust({ ...meta, chatId: motor.chatId }, { modoRama: meta.modoRama });
      }
    }
    if (seleccionarPestanaAlojada(id, motor, sesion)) confirmados.set(id, motor);
  }
  abrirSesionesSinPestana(confirmados);
  let n = 0;
  for (const [id, s] of sesiones) {
    const x = pestanaDeMotor(id);
    if (!x) continue;
    if (!alojados.has(id)) {
      if (s.convId === undefined || s.convId === convIdDePestana(x)) aplicarSesionDaemon(x, s);
      DAEMON_UI.porAplicar.delete(x.id);
    }
    if (sesionViva(s)) n++;
  }
  const sincronizaciones = [];
  for (const [id, motor] of alojados) {
    const x = motor.convId === undefined
      ? pestanaDeMotor(id, { alojado: true })
      : confirmados.has(id) && pestanaDeMotor(id, { alojado: true, gen: motor.gen });
    if (!x || x.proveedor !== motor.proveedor) continue;
    DAEMON_UI.porAplicar.delete(x.id);
    sincronizaciones.push(sincronizarMotorAlojado(x));
  }
  reproducirEventosPerdidos(h.eventosPerdidos, base);
  for (const p of h.permisosPendientes || []) {
    const id = String(p.sesionId ?? p.hilo ?? '');
    const x = pestanaDeMotor(id, { gen: p.gen, daemonPid: h.daemonPid });
    const ev = p.ev || p.evento || p;
    const requestId = ev.request_id ?? ev.requestId;
    if (!x || !requestId || x.permisos.has(requestId)) continue;
    recibirEventoDeHilo({ payload: { hilo: id, gen: x.gen, ev: { ...ev, tipo: 'permiso', request_id: requestId } } });
  }
  if (Array.isArray(h.permisos)) hidratarPermisos(h);
  if (h.daemonPropietario === true) {
    hidratarOrquestacion(h);
    hidratarTareas(h);
  }
  if (h.terminales?.length) {
    for (const t of h.terminales) registrarSesionPty(t);
    rehidratarTerminalesTrasDesbloqueo();
  }
  if (Array.isArray(h.colasPasantes)) {
    COLAS_PASANTES.clear();
    for (const c of h.colasPasantes) recibirColaFlujo(c);
  }
  for (const r of h.flujosEnCurso || []) {
    for (const nodoId of r.nodosActivos || []) {
      recibirEventoCorridaV2({ tipo: 'nodo_inicio', flujoId: r.flujoId, corridaId: r.corridaId, nodoId });
    }
    if (r.flujoId) hidratarCorridasV2(r.flujoId);
  }
  if (n) { pintarTiras(); pintarLateral(); }
  retomarLoPendienteDelArranque();
  await Promise.all(sincronizaciones);
  return n;
}

async function retomarLoPendienteDelArranque() {
  if (typeof reanudarReinicioPendiente === 'function') await reanudarReinicioPendiente();
  if (typeof restaurarPausasPendientes === 'function') restaurarPausasPendientes();
}

function reconocerDaemon(h) {
  if (h.daemonPid == null || h.daemonPid === DAEMON_UI.pid) return;
  if (DAEMON_UI.pid != null) {
    PERMISOS_DAEMON.seq = 0;
    PERMISOS_DAEMON.cerrados.clear();
    ORQ.seq = 0;
    DAEMON_UI.alojados.clear();
    DAEMON_UI.arranques.clear();
    for (const x of E.hilos.values()) {
      if (!x._sesionMotorAlojado && x._seqAlojado == null && !x._sincronizarAlojado) continue;
      delete DAEMON_UI.seqs[hiloIdDeMotor(x)];
      const anterior = x._sesionMotorAlojado;
      desvincularMotor(x);

      if (anterior?.pid === DAEMON_UI.pid && anterior.proveedor === x.proveedor
        && (!anterior.chatId || anterior.chatId === x.chatId)) {
        x.estado = 'inactivo';
        x.turnoMotor = undefined;
        x.turnoPorCargar = false;
        quitarPensando(x);
        pintarEstado(x);
      }
    }
    DAEMON_UI.vinculos.clear();
  }
  DAEMON_UI.pid = h.daemonPid;

  Object.assign(NUCLEO, { firmaEspacio: '', idsEnviados: null });
  if (NUCLEO.listo) programarSyncNucleo();
}

function abrirSesionesSinPestana(confirmados = new Map()) {
  for (const s of DAEMON_UI.reservas.splice(0)) {
    const hilo = String(s.sesionId);
    const motor = confirmados.get(hilo);
    if (NUCLEO.hilosCerrados.has(hilo) || s.flujo || DAEMON_UI.deRust.has(hilo) || vinculoAlojado(hilo)
      || (DAEMON_UI.alojados.has(hilo) && !motor) || (!motor && E.hilos.has(+hilo))) continue;
    const id = E.hilos.has(+hilo) ? ++idHilo : +hilo;
    DAEMON_UI.porAplicar.set(id, s);
    const x = crearHilo(s.cwd, {
      id: s.convId || null, idProveedor: motor?.sesionMotor || s.idProveedor || null, chatId: s.chatId,
      titulo: s.titulo || 'Chat', proveedor: s.proveedor,
    }, s.proveedor, id);
    x.convRust = s.convId || null;
    if (motor) {
      if (!motor.chatId && !motor.convId) x._motorSinIdentidad = { hiloId: hilo, pid: DAEMON_UI.pid, gen: motor.gen };
      if (typeof prepararHistorialAlojado === 'function') prepararHistorialAlojado(x, motor);
      recordarSesionNativaChat(x, x.sessionId);
      vincularMotor(x, hilo, motor.convId, motor.gen, motor.chatId, motor.sesionMotor);
    } else {
      recordarIdentidadDelHistorial(x);
    }
    aplicarSesionDaemon(x, s);
    pintarCabeceraHilo(x);
  }
}

function hidratarDaemon() {
  if (DAEMON_UI.hidratando) { DAEMON_UI.repetir = true; return DAEMON_UI.hidratando; }
  DAEMON_UI.hidratando = (async () => {
    do {
      DAEMON_UI.repetir = false;
      const base = seqsConocidos();
      await aplicarHidratacionDaemon(await pedirHidratacionDaemon(), base);
    } while (DAEMON_UI.repetir);
  })().finally(() => { DAEMON_UI.hidratando = null; });
  return DAEMON_UI.hidratando;
}

const PERMISOS_DAEMON = {
  seq: 0,
  cambios: 0,
  pendientes: new Map(),
  cerrados: new Map(),
  anfitrion: null,
  sueltos: new Map(),
  sesiones: [],
  panel: null,
  pidiendo: null,
  repetir: false,
};

const clavePermiso = (hiloId, gen, requestId) => JSON.stringify([String(hiloId), gen, requestId]);
const tarjetaDePermiso = (x, p) => x?.mensajes?.find((m) => m.rol === 'permiso' && m.requestId === p.requestId && m.daemonGen === p.gen);
const mensajeDeSolicitud = (p) => ({
  request_id: p.requestId, nombre: p.herramienta, entrada: p.entrada || {}, descripcion: p.descripcion || '',
  razon: p.razon || undefined, interaccion: p.interaccion === true, soloPersona: p.soloPersona === true,
  sugerencias: p.sugerencias || undefined, daemonGen: p.gen, daemonHiloId: String(p.hiloId), daemonPid: DAEMON_UI.pid,
});

function anotarCierre(clave, seq) {
  PERMISOS_DAEMON.cerrados.set(clave, Math.max(PERMISOS_DAEMON.cerrados.get(clave) ?? 0, seq));
}

function hidratarPermisos(h) {
  const foto = Number(h.seqsDaemon?.permisos) || 0;
  PERMISOS_DAEMON.seq = Math.max(PERMISOS_DAEMON.seq, foto);
  PERMISOS_DAEMON.cambios++;
  PERMISOS_DAEMON.sesiones = h.sesiones || [];
  for (const [clave, p] of porClave(h.permisos)) {
    if (PERMISOS_DAEMON.cerrados.get(clave) >= foto) continue;
    PERMISOS_DAEMON.pendientes.set(clave, p);
  }
  repartirPermisos();
  refrescarPermisos();
}

const porClave = (lista) => new Map((lista || [])
  .filter((p) => p?.hiloId != null && p.requestId)
  .map((p) => [clavePermiso(p.hiloId, p.gen, p.requestId), p]));

function proyectarPermisos(lista) {
  const vivos = porClave(lista);
  for (const [clave, p] of PERMISOS_DAEMON.pendientes) if (!vivos.has(clave)) cerrarPermiso(p, 'Ya no está pendiente');

  for (const x of E.hilos.values()) {
    for (const m of x.mensajes || []) {
      if (m.rol !== 'permiso' || m.resuelto || m.daemonGen == null || vivos.has(clavePermiso(hiloIdDeMotor(x), m.daemonGen, m.requestId))) continue;
      cerrarPermiso({ hiloId: hiloIdDeMotor(x), gen: m.daemonGen, requestId: m.requestId }, 'Ya no está pendiente');
    }
  }
  PERMISOS_DAEMON.pendientes = vivos;
  for (const clave of vivos.keys()) PERMISOS_DAEMON.cerrados.delete(clave);
  repartirPermisos();
}

function repartirPermisos() {
  for (const p of PERMISOS_DAEMON.pendientes.values()) {
    const x = pestanaDeMotor(p.hiloId, p);
    if (!x || p.bloqueadaPorSala || !p.herramienta) continue;
    const previa = tarjetaDePermiso(x, p);
    if (previa) {
      if (previa.resuelto) reabrirTarjeta(x, previa);
      continue;
    }
    const ev = mensajeDeSolicitud(p);
    if (x.esSalaHost && typeof evaluarPermisoSandboxSalaHost === 'function' && evaluarPermisoSandboxSalaHost(x, ev)) {
      p.bloqueadaPorSala = true;
      continue;
    }
    pedirPermisoALaPersona(x, ev);
  }
  pintarBandejaPermisos();
}

function reabrirTarjeta(x, m) {
  m.resuelto = null;
  x.permisos.add(m.requestId);
  if (m.el) pintarPermiso(x, m.el, m);
  pintarEstado(x); pintarTiras(); pintarLateral();
}

function cerrarPermiso(p, etiqueta) {
  const clave = clavePermiso(p.hiloId, p.gen, p.requestId);
  PERMISOS_DAEMON.pendientes.delete(clave);
  anotarCierre(clave, PERMISOS_DAEMON.seq);
  const x = pestanaDeMotor(p.hiloId, p);
  const m = tarjetaDePermiso(x, p);
  if (m) {
    x.permisos.delete(p.requestId);
    if (!m.resuelto) {
      m.resuelto = etiqueta;
      m.el?.classList.add('resuelto');
      const v = m.el?.querySelector('.veredicto');
      if (v) v.textContent = etiqueta;
    }
    pintarEstado(x); pintarTiras(); pintarLateral();
  }
  pintarBandejaPermisos();
}

function refrescarPermisos() {
  if (PERMISOS_DAEMON.pidiendo) { PERMISOS_DAEMON.repetir = true; return PERMISOS_DAEMON.pidiendo; }
  PERMISOS_DAEMON.pidiendo = (async () => {
    do {
      PERMISOS_DAEMON.repetir = false;
      const cambios = PERMISOS_DAEMON.cambios;
      const r = await invoke('permisos_listar').catch(() => null);
      if (!r?.ok) break;
      if (cambios !== PERMISOS_DAEMON.cambios) PERMISOS_DAEMON.repetir = true;
      else proyectarPermisos(r.permisos);
    } while (PERMISOS_DAEMON.repetir);
  })().finally(() => { PERMISOS_DAEMON.pidiendo = null; });
  return PERMISOS_DAEMON.pidiendo;
}

function etiquetaDeEstado({ estado, por }) {
  const quien = por === 'agente' ? ' por un agente' : por === 'politica' ? ' automáticamente' : '';
  if (estado === 'aprobado') return `Aprobado${quien}`;
  if (estado === 'denegado') return `Rechazado${quien}`;
  return estado === 'expirado' ? 'Expiró sin respuesta' : 'Cancelado';
}

function alEventoDePermiso(p) {
  if (!p?.requestId) return;

  if (p.genMotor != null) {
    const x = pestanaDeMotorLocal(p.hiloId);
    if (x && p.estado !== 'pendiente') cerrarPermisoDelMotor(x, p.genMotor, p.requestId, etiquetaDeEstado(p));
    return;
  }
  if (!(Number(p.seq) > PERMISOS_DAEMON.seq)) return;
  PERMISOS_DAEMON.seq = Number(p.seq);
  PERMISOS_DAEMON.cambios++;
  if (p.estado !== 'pendiente') return cerrarPermiso(p, etiquetaDeEstado(p));
  PERMISOS_DAEMON.cerrados.delete(clavePermiso(p.hiloId, p.gen, p.requestId));
  refrescarPermisos();
}

async function resolverPermisoEnDaemon(x, m, decision) {
  const hiloId = hiloIdDeMotor(x);
  const v = x._sesionMotorAlojado;
  if ((m.daemonHiloId != null && m.daemonHiloId !== hiloId) || (m.daemonPid != null && m.daemonPid !== DAEMON_UI.pid)
    || (v && (vinculoAlojado(hiloId) !== v || m.daemonGen !== v.gen || x.gen !== v.gen
      || v.proveedor !== x.proveedor || (v.chatId && x.chatId !== v.chatId)))) throw new Error('El permiso pertenece a una sesión anterior.');
  const { permitir, ...respuestaMotor } = decision;
  return invoke('permiso_resolver', {
    hiloId, gen: m.daemonGen, requestId: m.requestId, decision: permitir ? 'permitir' : 'denegar', respuestaMotor,
  });
}

function olvidarPermiso(x, m) {
  PERMISOS_DAEMON.cambios++;
  const clave = clavePermiso(hiloIdDeMotor(x), m.daemonGen, m.requestId);
  PERMISOS_DAEMON.pendientes.delete(clave);
  anotarCierre(clave, Infinity);
  pintarBandejaPermisos();
}

function entradaDeBandeja(p) {
  const s = PERMISOS_DAEMON.sesiones.find((o) => String(o.sesionId) === String(p.hiloId));
  const titulo = p.titulo || s?.titulo || `Chat ${p.hiloId}`;
  const el = document.createElement('details');
  el.className = 'bandeja-item';
  el.setAttribute('name', 'solicitudes-daemon');
  const origen = document.createElement('summary');
  origen.className = 'bandeja-origen';
  const herramienta = p.herramienta || 'Permiso';
  origen.textContent = herramienta + ' · ' + (p.titulo || s?.titulo || 'Chat …' + String(p.hiloId).slice(-6));
  origen.title = titulo;
  if (!p.herramienta) {
    const aviso = 'Permiso pendiente: disponible al desbloquear.';
    const nota = document.createElement('div');
    nota.className = 'bandeja-sin-carga';
    nota.textContent = aviso;
    el.append(origen, nota);
    return { sinCarga: true, titulo, aviso, el };
  }
  const x = {
    id: String(p.hiloId), proveedor: s?.proveedor || 'claude', modo: p.modo || s?.modo || 'default', titulo,
    mensajes: [], permisos: new Set([p.requestId]), cerradas: new Set(),
  };
  const m = { ...mensajeDeSolicitud(p), rol: 'permiso', requestId: p.requestId };
  x.mensajes.push(m);
  const tarjeta = document.createElement('div');
  m.el = tarjeta;
  pintarPermiso(x, tarjeta, m);
  el.append(origen, tarjeta);
  return { x, m, el };
}

function pintarBandejaPermisos() {
  const { sueltos, pendientes } = PERMISOS_DAEMON;

  const sinTarjeta = (p) => {
    const x = pestanaDeMotor(p.hiloId, p);
    return !x || (!p.herramienta && !tarjetaDePermiso(x, p));
  };
  const fuera = new Map([...pendientes].filter(([, p]) => sinTarjeta(p)));
  for (const [clave, item] of sueltos) {
    if (!fuera.has(clave) || (item.sinCarga && fuera.get(clave).herramienta)) { item.el.remove(); sueltos.delete(clave); }
  }
  if (!fuera.size) return retirarBandejaPermisos();
  let panel = PERMISOS_DAEMON.panel;
  if (!panel) {
    panel = PERMISOS_DAEMON.panel = document.createElement('section');
    panel.className = 'bandeja-permisos';
    panel.setAttribute('aria-label', 'Permisos de otros chats');
    const titulo = document.createElement('h4');
    titulo.className = 'bandeja-titulo';
    panel.append(titulo);
  }
  for (const [clave, p] of fuera) {
    if (sueltos.has(clave)) continue;
    const item = entradaDeBandeja(p);
    sueltos.set(clave, item);
    panel.append(item.el);
  }
  panel.querySelector('.bandeja-titulo').textContent = `Permisos de otros chats · ${fuera.size}`;
  if (PERMISOS_DAEMON.anfitrion) pintarActividadHilo(PERMISOS_DAEMON.anfitrion);
  pintarLateral();
}

function consultarPermisosSueltos() {
  const { panel, anfitrion } = PERMISOS_DAEMON;
  if (!panel) return;
  const x = hiloActual() || [...E.hilos.values()].find(o => !o.esNodoFlujo && !o.esRama);
  if (!x) {
    irA('hilos');
    document.querySelector('#vista-hilos').append(panel);
    return;
  }
  PERMISOS_DAEMON.anfitrion = x;
  if (anfitrion && anfitrion !== x) pintarActividadHilo(anfitrion);
  mostrarHilo(x.id);
  consultarActividadHilo(x);
  refrescarPermisos();
}

function retirarBandejaPermisos() {
  const { panel, anfitrion } = PERMISOS_DAEMON;
  PERMISOS_DAEMON.anfitrion = null;
  panel?.remove();
  PERMISOS_DAEMON.panel = null;
  if (anfitrion && E.hilos.get(anfitrion.id) === anfitrion) pintarActividadHilo(anfitrion);
  if (panel) pintarLateral();
}

function vaciarBandejaPermisos() {
  PERMISOS_DAEMON.cambios++;
  PERMISOS_DAEMON.pendientes.clear();
  PERMISOS_DAEMON.sueltos.clear();
  retirarBandejaPermisos();
}

function textoVigilante(e) {
  if (e.evento === 'caida_detectada') return { tono: 'espera', texto: 'El proceso del agente se detuvo. El daemon va a reiniciarlo.' };
  if (e.evento === 'reintentando') return { tono: 'espera', texto: `Reiniciando el agente · intento ${e.intento || 1}${e.backoffMs ? ` en ${duracionCorta(e.backoffMs)}` : ''}` };
  if (e.evento === 'recuperado') return { tono: 'libre', texto: 'Agente recuperado. Sigue donde estaba.' };
  if (e.evento === 'agotado') return { tono: 'error', texto: `No se pudo recuperar el agente${e.detalle ? `: ${e.detalle}` : ''}. Envía un mensaje para iniciarlo de nuevo.` };
  return null;
}

function pintarAvisoDaemon(x) {
  const u = x.ui;
  if (!u?.raiz || !u.adjuntos) return;
  let el = u.raiz.querySelector('.aviso-daemon');
  if (!x.avisoDaemon) { el?.remove(); return; }
  if (!el) {
    el = document.createElement('div');
    el.className = 'aviso-daemon';
    el.setAttribute('role', 'status');
    u.adjuntos.before(el);
  }
  el.dataset.tono = x.avisoDaemon.tono;
  el.innerHTML = `${x.avisoDaemon.tono === 'libre' ? IC.check : IC.alerta}<span>${esc(x.avisoDaemon.texto)}</span>`;
}

function alVigilanteDaemon(e) {
  if (e?.evento === 'recuperado') reconciliarTareas();
  const x = pestanaDeMotor(e?.sesionId, e);
  const aviso = x && textoVigilante(e);
  if (!aviso) return;
  if (e.evento === 'agotado') { x.estado = 'inactivo'; pintarEstado(x); pintarTiras(); pintarLateral(); }
  x.avisoDaemon = aviso;
  pintarAvisoDaemon(x);
  clearTimeout(x._tAvisoDaemon);
  if (e.evento === 'recuperado') {
    x._tAvisoDaemon = setTimeout(() => { x.avisoDaemon = null; pintarAvisoDaemon(x); }, 5000);
    if (DAEMON_UI.propietario && (!e.proveedor || e.proveedor === x.proveedor)) {
      return x._seqAlojado != null || x._sincronizarAlojado ? sincronizarMotorAlojado(x, { releer: true }) : hidratarDaemon();
    }
  }
}

const ACCIONES_AL_SALIR = [
  ['preguntar', 'Preguntar cada vez'],
  ['conservar_daemon', 'Salir y conservar'],
  ['apagar_todo', 'Apagar todo y salir'],
];
const TEXTO_APAGAR_TODO = 'Se detienen agentes, terminales, flujos y salas. No queda nada corriendo.';
const SALIDA = { velo: null, soltar: null, volverA: null, enDaemon: null };

function resumenDeSalida(r) {
  const parte = (v, uno, varios) => `${contar(v)} ${contar(v) === 1 ? uno : varios}`;
  const salas = contar(r?.salasPublicadas);
  return `${parte(r?.agentesVivos, 'agente', 'agentes')} (${contar(r?.sesionesActivas)} trabajando) · ${parte(r?.terminalesVivas, 'terminal', 'terminales')} · ${parte(r?.flujosEnCurso, 'flujo', 'flujos')}${salas ? ` · ${parte(salas, 'sala', 'salas')}` : ''}`;
}

async function salirDeLaApp(modo) {
  fijarPref('daemonSeqs', { ...DAEMON_UI.seqs });

  try {
    if (typeof prepararReinicio === 'function') await prepararReinicio({ reanudar: false });

    if (modo === 'conservar_daemon' && SALIDA.enDaemon === false) return;
    await guardar(true, { confirmar: true });
    await sincronizarEspacioConDaemon();
  } catch (_) {
    tostada('No se guardó el historial completo. La ventana sigue abierta para que puedas reintentar.', 6000);
    return;
  }
  if (modo === 'conservar_daemon' && SALIDA.enDaemon === false) return;
  try {
    await invoke('app_salir_modo', { modo });
  } catch (e) {
    tostada(`No se pudo salir: ${e}`, 5000);
  }
}

function dialogoSalidaHtml(r) {
  const enDaemon = r?.enDaemon === true;
  return `<div class="salida-modal" role="dialog" aria-modal="true" aria-labelledby="salida-tit" aria-describedby="salida-desc">
      <div class="salida-cuerpo">
        <h2 id="salida-tit">¿Salir de indeev-code?</h2>
        <div id="salida-desc">
          <p>Hay trabajo en marcha: <b>${esc(resumenDeSalida(r))}</b>.</p>
          ${enDaemon
            ? `<p>Los agentes, terminales y flujos siguen en segundo plano. Al abrir indeev-code retomas cada chat donde iba.</p><p>${TEXTO_APAGAR_TODO}</p>`
            : '<p>Al salir se detienen los agentes, terminales y flujos de esta ventana.</p>'}
        </div>
        <label class="salida-recordar"><input type="checkbox" id="salida-recordar"> Recordar mi elección (se cambia en Ajustes › Seguridad e Identidad)</label>
      </div>
      <div class="salida-pie">
        <button type="button" class="boton peligro" data-salida="apagar_todo">Apagar todo y salir</button>
        <button type="button" class="boton" data-salida="cancelar">Cancelar</button>
        ${enDaemon ? '<button type="button" class="boton primario" data-salida="conservar_daemon">Salir y conservar</button>' : ''}
      </div>
    </div>`;
}

function cerrarDialogoSalida() {
  SALIDA.soltar?.();
  SALIDA.velo?.remove();
  const volver = SALIDA.volverA;
  Object.assign(SALIDA, { velo: null, soltar: null, volverA: null });
  volver?.focus?.();
}

function resolverSalida(opcion, recordar = false) {
  if (opcion === 'conservar_daemon' && SALIDA.enDaemon === false) return null;
  cerrarDialogoSalida();
  if (opcion !== 'conservar_daemon' && opcion !== 'apagar_todo') return null;
  if (recordar === true) fijarPref('accionAlSalir', opcion);
  return salirDeLaApp(opcion);
}

function alPedirSalida(resumen) {
  const preferida = pref('accionAlSalir', 'preguntar');
  const enDaemon = resumen?.enDaemon === true;
  SALIDA.enDaemon = enDaemon;
  if (!SALIDA.velo) {
    if ((enDaemon && preferida === 'conservar_daemon') || preferida === 'apagar_todo') return salirDeLaApp(preferida);
    const velo = document.createElement('div');
    const volverA = document.activeElement;
    velo.className = 'salida-velo';
    velo.addEventListener('click', (e) => {
      const b = e.target.closest('[data-salida]');
      if (b && SALIDA.velo === velo) resolverSalida(b.dataset.salida, velo.querySelector('#salida-recordar')?.checked);
    });
    document.body.appendChild(velo);
    Object.assign(SALIDA, { velo, volverA, soltar: activarFocusTrap(velo, () => resolverSalida('cancelar')) });
  }
  const velo = SALIDA.velo;
  const recordar = velo.querySelector('#salida-recordar')?.checked;
  velo.innerHTML = dialogoSalidaHtml(resumen);
  if (recordar === true) velo.querySelector('#salida-recordar').checked = true;
  if (enDaemon) velo.querySelector('[data-salida="conservar_daemon"]')?.focus();
  else velo.querySelector('[data-salida="cancelar"]')?.focus();
  return null;
}

function tiempoEncendido(segs) {
  const s = Number(segs) || 0;
  if (s < 60) return `${Math.floor(s)} s`;
  if (s < 3600) return `${Math.floor(s / 60)} min`;
  return `${Math.floor(s / 3600)} h ${Math.floor((s % 3600) / 60)} min`;
}

function ajustesDaemonHtml(estado, diario = estado?.diario) {
  const accion = pref('accionAlSalir', 'preguntar');
  const dato = (k, v, tecnico = '') => `<div${tecnico ? ` title="${esc(tecnico)}"` : ''}><dt>${k}</dt><dd>${esc(String(v))}</dd></div>`;
  const segSalir = typeof segmentadoAj === 'function'
    ? segmentadoAj('Al salir con ⌘Q', 'data-accion-salir', ACCIONES_AL_SALIR, accion, 'id="seg-accion-salir"')
    : '';
  const terminales = estado?.terminalesVivas ?? [...PTY.sesiones.values()].filter((s) => s.vivo).length;
  return `<section class="seg-daemon" aria-labelledby="seg-daemon-tit">
      <h3 id="seg-daemon-tit">Procesos en segundo plano</h3>
      ${estado?.ok
        ? `<dl class="seg-daemon-datos">${dato('Encendido hace', tiempoEncendido(estado.uptimeSegs), `indeev-coded · PID ${estado.pid ?? 'sin dato'}`)}${dato('Sesiones', contar(estado.sesionesActivas))}${dato('Terminales', contar(terminales))}${dato('Flujos en curso', contar(estado.flujosEnCurso))}</dl>`
        : `<div class="seg-daemon-sin" role="status">
            <span class="luz espera"></span>
            <div><b>El servicio en segundo plano no responde</b><small>Los agentes que dejaste trabajando pueden estar detenidos. Comprueba de nuevo; si sigue así, sal de la app con ⌘Q y vuelve a abrirla.</small></div>
            <button type="button" class="boton" id="seg-daemon-reintentar">${typeof IC !== 'undefined' ? IC.recargar : ''}<span>Comprobar de nuevo</span></button>
          </div>`}
      <div class="seg-daemon-fila">
        <span class="seg-daemon-rotulo">Al salir con ⌘Q</span>
        ${segSalir}
        <button type="button" class="boton peligro" id="seg-apagar-daemon" title="Apaga el daemon indeev-coded y todo lo que tenga en marcha">Apagar todo y salir…</button>
      </div>
      ${diario?.ilegible === true ? `<div class="seg-daemon-fila">
        <p role="status">No se puede leer el registro de tareas en segundo plano.</p>
        <button type="button" class="boton peligro" id="seg-descartar-diario">Descartar el diario ilegible</button>
      </div>` : ''}
    </section>`;
}

async function confirmarApagadoDaemon() {
  const r = await dialogo({
    titulo: '¿Apagar todo y salir de indeev-code?',
    texto: TEXTO_APAGAR_TODO,
    botones: [{ texto: 'Apagar todo y salir', valor: 1, clase: 'peligro' }, { texto: 'Cancelar', valor: null }],
  });
  if (r.boton === 1) await salirDeLaApp('apagar_todo');
}

async function confirmarDescarteDiario(boton) {
  boton.disabled = true;
  try {
    const confirmacion = await dialogo({
      titulo: '¿Descartar el diario ilegible?',
      texto: 'El diario se borrará de forma permanente y se abrirá uno nuevo. Las tareas del diario anterior no podrán recuperarse.',
      botones: [{ texto: 'Cancelar', valor: null }, { texto: 'Descartar el diario ilegible', valor: 1, clase: 'peligro' }],
    });
    if (confirmacion.boton !== 1 || !await solicitarStepUpAuth('Autoriza el descarte del diario ilegible')) return;
    const r = await invoke('diario_descartar_ilegible');
    if (!r?.ok) throw new Error(r?.error || 'El daemon no confirmó el descarte.');
    tostada('Se descartó el diario ilegible.');
    if (boton.isConnected) await pintarAjustes('seguridad');
  } catch (e) {
    tostada(`No se pudo descartar el diario: ${e}`, 5000);
  } finally {
    boton.disabled = false;
  }
}

function montarAjustesDaemon(raiz) {
  raiz.querySelector('#seg-accion-salir')?.addEventListener('click', (e) => {
    const b = e.target.closest?.('[data-accion-salir]');
    if (!b) return;
    fijarPref('accionAlSalir', b.dataset.accionSalir);
    if (typeof marcarSegmentadoAj === 'function') marcarSegmentadoAj(b);
  });
  raiz.querySelector('#seg-daemon-reintentar')?.addEventListener('click', () => pintarAjustes('seguridad'));
  raiz.querySelector('#seg-apagar-daemon')?.addEventListener('click', confirmarApagadoDaemon);
  raiz.querySelector('#seg-descartar-diario')?.addEventListener('click', (e) => confirmarDescarteDiario(e.currentTarget));
}

listen('solicitar_confirmacion_salida', ({ payload }) => alPedirSalida(payload));

listen('preparar_salida', async () => {
  try {
    if (typeof prepararReinicio === 'function') await prepararReinicio({ reanudar: false });
    else await guardar(true);
  } catch (_) {  }
  invoke('app_salida_lista').catch(() => {});
});
listen('daemon_watchdog', ({ payload }) => alVigilanteDaemon(payload));
listen('daemon_hilo_sincronizar', () => hidratarDaemon());
listen('permiso_pendiente', ({ payload }) => alEventoDePermiso(payload));
listen('permiso_estado', ({ payload }) => alEventoDePermiso(payload));
listen('permiso_no_entregado', ({ payload }) => {
  const x = pestanaDeMotor(payload.hiloId, payload);
  if (!x) return;
  clearTimeout(x._tAvisoDaemon);
  x.avisoDaemon = { tono: 'error', texto: 'No se entregó una solicitud de permiso. La cola de reintentos está llena.' };
  pintarAvisoDaemon(x);
});
listen('hilo_reserva_rechazada', ({ payload }) => {
  const x = pestanaDeMotor(payload.hiloId, payload);
  if (!x) return;
  clearTimeout(x._tAvisoDaemon);
  x.avisoDaemon = { tono: 'error', texto: 'No se pudo recuperar la reserva de este chat en el daemon.' };
  pintarAvisoDaemon(x);
});
listen('daemon_estado_mutado', () => { hidratarDaemon(); recargarChats(); });
