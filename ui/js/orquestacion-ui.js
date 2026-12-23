/* Renovación de contexto y cambio de proveedor. */

'use strict';

const ORQ = {
  seq: 0,
  consultas: new Map(),
  mensajes: new Map(),
  porEnvio: new Map(),
  entregados: new Set(),
  arranquesConsulta: new Map(),
};

const daemonPropietario = () => DAEMON_UI.propietario === true;
const CONSULTA_ABIERTA = new Set(['enviada', 'en_curso']);

function hidratarOrquestacion(h) {
  const foto = Number(h.seqsDaemon?.orquestacion) || 0;
  const atrasada = foto < ORQ.seq;
  ORQ.seq = Math.max(ORQ.seq, foto);
  proyectarHilosDeRust(h);
  if (!atrasada) {
    ORQ.consultas = new Map((h.consultas || []).filter((c) => CONSULTA_ABIERTA.has(c.estado)).map((c) => [c.consultaId, c]));
    for (const c of ORQ.consultas.values()) anotarEnHistorialDeFlujo(c);
  }
  for (const x of E.hilos.values()) {
    refrescarCola(x);
    pintarAvisoOrquestacion(x);
  }
}

const claveOperacionCola = (x, id) => JSON.stringify([x?.chatId || ['vista', x?.id], id]);

function itemDeCola(i, x) {
  const previo = ORQ.mensajes.get(claveOperacionCola(x, i.itemId)) || ORQ.mensajes.get(claveOperacionCola(x, i.id));
  const preguntaVisible = i.preguntaVisible ?? previo?.preguntaVisible;
  const id = i.id ?? previo?.id ?? i.itemId;
  return { id, envioId: id, itemId: i.itemId, uuid: i.itemId, texto: i.mensaje ?? previo?.texto, textoVisible: preguntaVisible?.texto ?? i.mensaje ?? previo?.texto,
    preguntaVisible, adjuntos: i.adjuntos || [], retencionLegada: i.retencionLegada === true, modo: 'daemon',
    ...(i.entregaIncierta === true ? { entregaIncierta: true } : {}),
    ...(typeof i.errorEnvio === 'string' && i.errorEnvio ? { errorEnvio: i.errorEnvio } : {}) };
}
const enColaDaemon = (x) => (x.cola || []).filter((m) => m.modo === 'daemon');
const colaTieneRechazo = (items) => !!items?.some((m) => typeof m.errorEnvio === 'string' && m.errorEnvio);
const envioC12DetieneCola = (m) => m.conciliacionC12 || m.errorColaC12;

function hayEnvioC12Anterior(x, envio) {
  const envios = x.enviosPendientes || [];
  const indice = envios.indexOf(envio);
  return envios.slice(0, indice < 0 ? envios.length : indice).some(envioC12DetieneCola);
}

const mismosDestinosAlojados = (a, b) => !!a && !!b && a.hiloId === b.hiloId
  && a.vinculo?.chatId === b.vinculo?.chatId && a.vinculo?.gen === b.vinculo?.gen;
function jsonCanonico(valor) {
  return JSON.stringify(valor, (_, dato) => {
    if (!dato || typeof dato !== 'object' || Array.isArray(dato)) return dato;
    return Object.fromEntries(Object.keys(dato).sort().map((clave) => [clave, dato[clave]]));
  });
}
const mismoContenidoDeEnvio = (envio, item) => item && item.texto === envio.textoMotorExpandido
  && jsonCanonico(item.adjuntos || []) === jsonCanonico(envio.adjuntosMotor || [])
  && item.preguntaVisible?.texto === envio.preguntaVisible?.texto
  && item.preguntaVisible?.ts === envio.preguntaVisible?.ts;

async function destinoOrquestacion(x) {
  if (typeof validarDestinoAlojado !== 'function') return { hiloId: hiloIdDeMotor(x), vinculo: undefined };
  return validarDestinoAlojado(x);
}

async function colaRequiereRevision(x, destino) {
  if (colaTieneRechazo(enColaDaemon(x)) || x.enviosPendientes?.some(envioC12DetieneCola)) return true;
  if (!destino) return false;
  const estado = await invoke('cola_estado', { hiloId: destino.hiloId }).catch((e) => ({ error: String(e?.message || e) }));
  if (estado?.ok && colaTieneRechazo(estado.items)) {
    await refrescarCola(x);
    return true;
  }
  return !!errorTransporteC12(estado?.error || '');
}

function referenciaEnvioRol(x, destino, itemId) {
  return { itemId, chatId: destino.vinculo?.chatId || x.chatId, gen: destino.vinculo?.gen,
    proveedor: x.proveedor, convId: x._sesionMotorAlojado?.convId || conversacionDe(x) || '' };
}

async function encolarEnvioPendiente(x, envio, resultado = {}, desdeRedactor = false) {
  if (!x || !envio?.id || !envio.preguntaVisible) return false;
  if (envio.conciliacionC12) return false;
  if (hayEnvioC12Anterior(x, envio) || colaTieneRechazo(enColaDaemon(x))) {
    await actualizarEnvioPendiente(x, envio, 'pendiente');
    return false;
  }
  const mensaje = textoParaMotorDeEnvio(envio);
  const adjuntos = imagenesParaMotor(envio.adjuntos || []);

  const cambioCanal = envio.canal !== 'cola';
  envio.canal = 'cola';
  if (envio.estado !== 'sin_confirmar') {
    if (!(await guardarEnvioAntesDeDespachar(x, envio))) return false;
  } else if (cambioCanal) {
    await actualizarEnvioPendiente(x, envio, 'sin_confirmar');
  }
  let destino = await destinoOrquestacion(x);
  if (!destino) {
    await actualizarEnvioPendiente(x, envio, 'pendiente');
    return false;
  }
  try {
    destino = await destinoOrquestacion(x);
    if (!destino) throw new Error('VINCULO_CAMBIADO');
    const referencia = referenciaEnvioRol(x, destino, envio.id);
    const r = await invoke('cola_encolar', {
      id: envio.id, hiloId: destino.hiloId, ...(destino.vinculo ? { vinculo: destino.vinculo } : {}),
      ...(desdeRedactor && !x._retencionesCola ? { desdeRedactor: true } : {}),
      mensaje, adjuntos, preguntaVisible: envio.preguntaVisible,
    });
    if (!r || r.ok === false) throw new Error(r?.error || 'No se confirmó el encolado.');
    const itemId = r.itemId ?? r.id ?? envio.id;
    resultado.acuseRol = { ...referencia, itemId };
    const m = itemDeCola({ id: envio.id, itemId, mensaje, adjuntos, preguntaVisible: envio.preguntaVisible }, x);
    ORQ.mensajes.set(claveOperacionCola(x, itemId), m);
    ORQ.mensajes.set(claveOperacionCola(x, envio.id), m);
    ORQ.porEnvio.set(claveOperacionCola(x, envio.id), itemId);
    await actualizarEnvioPendiente(x, envio, null);
    if (ORQ.entregados.delete(claveOperacionCola(x, itemId)) || ORQ.entregados.delete(claveOperacionCola(x, envio.id))) alEntregar(x, itemId);
    await refrescarCola(x);
    if (envio.ahora && enColaDaemon(x).some(m => m.itemId === itemId)) resultado.alVuelo = await inyectarEnDaemon(x);
    return true;
  } catch (e) {
    const motivo = String(e?.message || e);
    const transporte = errorTransporteC12(motivo);
    if (transporte) {
      const incierto = transporte === 'incierto';
      envio.errorColaC12 = motivo;
      if (incierto) envio.conciliacionC12 = true;
      await actualizarEnvioPendiente(x, envio, incierto ? 'sin_confirmar' : 'pendiente');
      if (incierto) await refrescarCola(x);
    } else if (motivo.includes('CONFLICTO_ID')) {
      await actualizarEnvioPendiente(x, envio, 'conflicto');
      await refrescarCola(x);
    } else if (motivo.includes('VINCULO_CAMBIADO')) {
      await actualizarEnvioPendiente(x, envio, 'pendiente');
      if (typeof hidratarDaemon === 'function') await hidratarDaemon().catch(() => {});
    } else if (/^(DAEMON|AUTH)_LOCKED\b/.test(motivo)) {
      await actualizarEnvioPendiente(x, envio, 'pendiente');
      tostada('Sesión bloqueada. El mensaje sigue pendiente y puedes reintentarlo.', 4500);
      return false;
    } else if (/rechaz|no se pudo|invalid|permiso|no autorizado|cola llena|capacidad/i.test(motivo)) {
      await actualizarEnvioPendiente(x, envio, 'pendiente');
    }

    tostada(`No se pudo confirmar la entrega: ${motivo}`, 4500);
    pintarCola(x);
    return false;
  }
}

function repintarCola(x) {
  pintarCola(x);
  pintarEstado(x);
}

function contextoPosteriorAlRelevo(actual, reservado) {
  if (typeof actual !== 'string' || typeof reservado !== 'string' || !reservado) return actual;
  if (actual === reservado) return null;
  const prefijo = reservado + '\n\n';
  return actual.startsWith(prefijo) ? actual.slice(prefijo.length) || null : actual;
}

function refrescarCola(x, trasRegistro = false) {
  x._lecturaCola = (x._lecturaCola || Promise.resolve()).then(async () => {
    if (x._sincronizarAlojado?.promesa) await x._sincronizarAlojado.promesa.catch(() => {});
    const destino = await destinoOrquestacion(x);
    if (!destino) return;
    const entregas = x._entregasCola;
    const pid = DAEMON_UI.pid;
    const chatId = x.chatId;
    const r = await invoke('cola_estado', { hiloId: destino.hiloId,
      ...(DAEMON_UI.relevosPorChat && chatId ? { chatId } : {}) }).catch(e => ({ error:String(e?.message || e) }));
    if (pid !== DAEMON_UI.pid || chatId !== x.chatId || E.hilos.get(x.id) !== x) return;
    if (!r?.ok) {
      if (!trasRegistro && r?.error === 'Hilo no registrado' && chatId && !x._provisionalFlujo
          && hiloIdDeMotor(x) === destino.hiloId) {
        x._colaTrasRegistro = { pid, chatId, hiloId:destino.hiloId };
        NUCLEO.firmaEspacio = '';
        if (NUCLEO.listo) void sincronizarEspacioConDaemon();
      }
      return;
    }
    if (r.chatId && r.chatId !== chatId) return;
    delete x._colaTrasRegistro;
    const vigente = await destinoOrquestacion(x);
    if (!mismosDestinosAlojados(destino, vigente) || entregas !== x._entregasCola) return;

    if (x._origenRelevo && r.chatId === x.chatId && r.ultimoRelevo?.id === x._origenRelevo
      && r.ultimoRelevo.itemId) {
      x.traspaso = contextoPosteriorAlRelevo(x.traspaso, x._contextoRelevo);
      delete x._origenRelevo;
      delete x._contextoRelevo;
      delete x._traspasoEnCola;
      if (x.conv) void registrarConversacion(x, { volcar:false });
      recordarPestanas(true);
    }

    const relevo = x._pausaRelevoPendiente;
    const rechazo = colaTieneRechazo(r.items);

    if (relevo?.operacionRelevo && relevo.operacionRelevo === r.operacionRelevo
      && relevo.pid === DAEMON_UI.pid && destino.vinculo?.chatId === relevo.chatId
      && r.chatId === relevo.chatId && r.relevoId) relevo.relevoId = r.relevoId;
    const cambioDePausa = relevo?.relevoId && (r.relevoId !== relevo.relevoId || relevo.pid !== DAEMON_UI.pid);
    if (rechazo || cambioDePausa) delete x._pausaRelevoPendiente;
    if (!rechazo && !cambioDePausa && relevo && !x._retencionesCola && !x.enviosPendientes?.some(envioC12DetieneCola)
      && relevo.hiloId === destino.hiloId
      && relevo.chatId === destino.vinculo?.chatId && relevo.pid === DAEMON_UI.pid) {
      if (r.pausada) {
        try {
          const primero = r.items?.[0];
          const preparado = !relevo.resguardo && x.traspaso && primero?.mensaje?.startsWith(x.traspaso);
          const estado = await reanudarConTraspasoDeCola(x, destino, preparado ? null : primero?.itemId, true, relevo);
          if (estado?.ok === false) throw new Error(estado.error);
          if (x._pausaRelevoPendiente === relevo) delete x._pausaRelevoPendiente;
          if (!mismosDestinosAlojados(destino, await destinoOrquestacion(x)) || entregas !== x._entregasCola) return;

          const actual = await invoke('cola_estado', { hiloId: destino.hiloId });
          if (!actual?.ok || (actual.chatId && actual.chatId !== chatId) || !mismosDestinosAlojados(destino, await destinoOrquestacion(x)) || entregas !== x._entregasCola) return;
          Object.assign(r, { relevoId:null }, actual);
        } catch (e) {
          if (relevo.relevoId && x._pausaRelevoPendiente === relevo) delete x._pausaRelevoPendiente;
          tostada(`No se pudo reanudar la cola del relevo: ${e}`, 4000);
        }
      } else {
        delete x._pausaRelevoPendiente;
      }
    }
    x._relevoRecuperable = r.relevoId && r.chatId === x.chatId
      ? { relevoId:r.relevoId, chatId:r.chatId, pid:DAEMON_UI.pid, operacionRelevo:r.operacionRelevo,
        resguardo:r.resguardo, origenRelevo:r.origenRelevo, sustituyeRelevo:r.sustituyeRelevo } : null;
    const items = (r.items || []).map(i => itemDeCola(i, x));
    for (const m of items) {
      ORQ.mensajes.set(claveOperacionCola(x, m.itemId), m);
      if (m.id) ORQ.mensajes.set(claveOperacionCola(x, m.id), m);
    }
    const porId = new Map(items.flatMap((m) => [[m.id, m], [m.itemId, m]]).filter(([id]) => id));
    for (const envio of [...(x.enviosPendientes || [])]) {
      if (x._retiroEnCurso === envio) continue;
      const item = porId.get(envio.id);
      const textoMotorExpandido = textoParaMotorDeEnvio(envio);
      const adjuntosMotor = imagenesParaMotor(envio.adjuntos || []);
      if (item && mismoContenidoDeEnvio({ ...envio, textoMotorExpandido, adjuntosMotor }, item)) {
        await actualizarEnvioPendiente(x, envio, null);
      }
    }
    if (entregas !== x._entregasCola) return;

    let retirado = false;
    if (items.length) {
      for (let i = x.mensajes.length - 1; i >= 0; i--) {
        const m = x.mensajes[i];
        if (m.rol !== 'usuario' || !m._envioDirecto || !porId.has(m.envioId)) continue;
        m.el?.remove();
        x.mensajes.splice(i, 1);
        retirado = true;
      }
    }
    if (retirado && r.pausada && !r.turnoId && !flujoPendienteDe(x) && !x.textoEnTurno) {
      quitarPensando(x);
      x.estado = 'activo';
      pintarTiras(); pintarLateral();
    }
    x.cola = [...(x.cola || []).filter((m) => m.modo !== 'daemon'), ...items];
    const anterior = x._turnoCola;
    x._turnoCola = r.turnoId || null;
    x._admiteGuia = r.admiteGuia;
    x.colaPausada = r.pausada === true;
    if (anterior !== x._turnoCola || !items.length) cancelarAutoVuelo(x);
    if (!x._inyectando && items.length && x._turnoCola) reprogramarAutoVuelo(x);
    repintarCola(x);
  }).catch((e) => console.warn('cola del daemon:', e));
  return x._lecturaCola;
}

function admiteVuelo(x) {
  return !x._compactandoDesde && (x._admiteGuia ?? ['codex', 'claude', 'gemini'].includes(x.proveedor)) && !x.colaPausada
    && !x._retencionesCola && !x.forkPendiente && !x.esSalaHost && !colaTieneRechazo(enColaDaemon(x))
    && !x.enviosPendientes?.some(envioC12DetieneCola);
}

async function inyectarEnDaemon(x) {
  cancelarAutoVuelo(x);
  if (x._inyectando) return;
  const turnoId = x._turnoCola;
  const lote = enColaDaemon(x);
  if (!turnoId || !ocupado(x) || !admiteVuelo(x) || !lote.length) {
    tostada(x._admiteGuia === false ? 'Este agente recibirá el mensaje al terminar su respuesta.' : 'El mensaje se conserva en la cola.', 3200);
    return;
  }
  x._inyectando = true;
  const items = lote.map(m => m.itemId);
  try {
    const destino = await destinoOrquestacion(x);
    if (!destino || x._turnoCola !== turnoId || !admiteVuelo(x)) return;
    const r = await invoke('cola_inyectar', { hiloId: destino.hiloId, vinculo: destino.vinculo, turnoId, items });
    if (!r?.ok) throw new Error(r?.error || 'No se confirmó la intervención.');
    if (!r.nativo) { tostada('El lote sigue en la cola para su entrega normal.', 3200); return false; }
    if (!mismosDestinosAlojados(destino, await destinoOrquestacion(x))) return true;
    for (const m of lote) {
      ORQ.mensajes.delete(claveOperacionCola(x, m.itemId));
      ORQ.mensajes.delete(claveOperacionCola(x, m.id));
      ORQ.porEnvio.delete(claveOperacionCola(x, m.id));
    }
    const { texto, ts } = r.preguntaVisible;
    const imagenes = imagenesParaVista(lote.flatMap(m => m.adjuntos));
    const operacion = JSON.stringify([turnoId, items]);

    const existente = x.mensajes.find(m => m._guia === operacion)
      || x.mensajes.find(m => !m._guia && m._intervencionRestaurada?.turno === turnoId
        && m.ts === ts && m.texto === texto);
    if (existente) existente._guia = operacion;
    if (!existente) {
      cerrarTexto(x);
      agregar(x, { rol: 'usuario', texto, ts, imagenes, intervencion: true, _guia: operacion });
      abajo(x, true);
    } else if (imagenes.length) {
      existente.imagenes = imagenes;
      delete existente.imagenes_omitidas;
      pintarMensajes(x);
    }
    return true;
  } catch (e) {
    tostada(String(e), 5500);
  } finally {
    await refrescarCola(x);
    x._inyectando = false;
    if (enColaDaemon(x).some(m => !items.includes(m.itemId))) reprogramarAutoVuelo(x);
    repintarCola(x);
  }
}

function alEntregar(x, itemId) {
  const aliasEntrega = ORQ.porEnvio.get(claveOperacionCola(x, itemId));
  let m = ORQ.mensajes.get(claveOperacionCola(x, itemId)) || ORQ.mensajes.get(claveOperacionCola(x, aliasEntrega));
  const pendiente = (x.enviosPendientes || []).find((e) => e.id === (m?.id || itemId) || e.id === itemId);

  x._entregasCola = (x._entregasCola || 0) + 1;
  const yaVisible = x.mensajes.findLast(o => o.rol === 'usuario' && (o.envioId === (m?.id || itemId)
    || (itemId && (o.envioId === itemId || o._itemEnvio === itemId))));
  if (yaVisible) delete yaVisible._envioDirecto;
  if (!m && pendiente && !yaVisible) {
    const texto = textoParaMotorDeEnvio(pendiente);
    m = itemDeCola({ id: pendiente.id, itemId, mensaje: texto,
      adjuntos: imagenesParaMotor(pendiente.adjuntos || []), preguntaVisible: pendiente.preguntaVisible }, x);
    ORQ.mensajes.set(claveOperacionCola(x, itemId), m);
  }
  if (pendiente) actualizarEnvioPendiente(x, pendiente, null).catch((e) => console.warn('conciliar envío:', e));
  if (!m && !yaVisible) { ORQ.entregados.add(claveOperacionCola(x, itemId)); return; }
  ORQ.mensajes.delete(claveOperacionCola(x, itemId));
  ORQ.mensajes.delete(claveOperacionCola(x, m?.id));
  ORQ.porEnvio.delete(claveOperacionCola(x, m?.id));
  x.cola = (x.cola || []).filter((o) => o.itemId !== itemId);
  if (!yaVisible) mostrarEntregado(x, m);
}

function mostrarEntregado(x, m) {
  cerrarTexto(x);
  agregar(x, { rol: 'usuario', envioId: m.id, ...(DAEMON_UI.entregaDurable ? { _chatEnvio: x.chatId, _itemEnvio: m.itemId } : {}),
    texto: m.textoVisible ?? m.texto, ts: m.preguntaVisible?.ts ?? Date.now(),
    imagenes: imagenesParaVista(m.adjuntos) });
  x.texto = null; x.interrumpido = false; x.textoEnTurno = false; x.textoTurno = '';
  x.estado = 'trabajando';
  asegurarPensando(x);
  pintarEstado(x); pintarTiras(); pintarLateral(); abajo(x, true);
}

async function encolarEnDaemon(x, texto, adjuntos, ahora, textoVisible = texto || '', meta = {}) {
  const envio = {
    id: crypto.randomUUID(), estado: 'pendiente', textoVisible, textoMotor: texto || '',
    pegados: { ...(x.pegados || {}) }, adjuntos: [...(adjuntos || [])],
    preguntaVisible: { texto: textoVisible, ts: Date.now() }, ahora,
    borrador: meta.conservarRedactor ? null : x.ui.texto.value, revision: x._revisionRedactor || 0, canal: 'cola',
  };
  x.enviosPendientes ||= [];
  if (!x.enviosPendientes.some((e) => e.id === envio.id)) x.enviosPendientes.push(envio);
  const guardado = await guardarEnvioAntesDeDespachar(x, envio);
  const ok = guardado && await encolarEnvioPendiente(x, envio, meta.resultado);
  if (!ok && !meta.conservarRedactor && (x._revisionRedactor || 0) === envio.revision && !x.ui.texto.value) {
    x.ui.texto.value = textoVisible;
    x.adjuntos = [...(adjuntos || [])];
    envio.borrador = textoVisible;
    pintarAdjuntos(x); ajustarTexto(x);
    guardarEnvioPendientePersistido(x, envio); recordarPestanas(true);
    void guardar(true);
  }
  if (ok) {
    if (textoVisible) x.historial.push(textoVisible);
    x.posHist = -1;
    x.actividad = Date.now();
    if (x.ui.texto.value === envio.borrador && (x._revisionRedactor || 0) === envio.revision) {
      x.ui.texto.value = ''; x.adjuntos = []; pintarAdjuntos(x); borrarBorrador(x);
    }
  }
  return ok;
}

async function retirarDeColaDaemon(x, m, editar) {
  let respaldo;
  if (x._retiroEnCurso || (editar && m.entregaIncierta)) return false;
  if (editar) {
    if (x._tBorrador) volcarBorradorAhora(x);
    if (!x.chatId || !m.itemId || !admiteAdjuntosDeBorrador(x)
      || (m.adjuntos?.length && E.datos.adjuntosRecuperadosPorChat?.[x.chatId])
      || x.enviosPendientes?.some(e => e.id === m.itemId)) {
      tostada('Revisa primero el borrador o la entrega sin confirmar.', 4500);
      return false;
    }
    respaldo = { id: m.itemId, canal: 'cola', estado: 'sin_confirmar', conciliacionC12: true,
      textoVisible: m.texto, textoMotor: m.texto, textoMotorExpandido: m.texto,
      preguntaVisible: m.preguntaVisible, adjuntos: m.adjuntos || [], pegados: {} };
    if (envioEnCurso(x, m.itemId)) {
      tostada('Este envío sigue en curso. Espera a que termine para editar el mensaje.', 4500);
      return false;
    }
    x._retiroEnCurso = respaldo;
    (x.enviosPendientes ||= []).unshift(respaldo);
    guardarEnvioPendientePersistido(x, respaldo, { anteponer: true });
    recordarPestanas(true);
    try {
      await guardar(true, { confirmar: true });
    } catch {
      delete x._retiroEnCurso;
      await actualizarEnvioPendiente(x, respaldo, null, { conservarRedactor: true });
      tostada('No se pudo guardar la copia. El mensaje sigue en la cola.', 5000);
      return false;
    }
    if (E.hilos.get(x.id) !== x || !x.enviosPendientes.includes(respaldo)) {
      delete x._retiroEnCurso;
      return false;
    }
  }
  try {
    const r = await invoke('cola_retirar', { hiloId: hiloIdDeMotor(x), itemId: m.itemId,
      ...(!editar && m.entregaIncierta ? { abandonarIncierta:true } : {}) });
    if (r?.ok === false || ((respaldo || m.errorEnvio) && r?.ok !== true)) throw new Error(r?.error || 'No se confirmó el retiro.');
  } catch (e) {
    if (respaldo) delete x._retiroEnCurso;
    tostada(String(e));
    await refrescarCola(x);
    return false;
  }
  if (respaldo) {
    delete x._retiroEnCurso;
    if (E.hilos.get(x.id) !== x || !x.enviosPendientes.includes(respaldo)
      || !admiteAdjuntosDeBorrador(x) || (m.adjuntos?.length && E.datos.adjuntosRecuperadosPorChat?.[x.chatId])) return false;
  }
  ORQ.mensajes.delete(claveOperacionCola(x, m.itemId));
  x.cola = (x.cola || []).filter((o) => o.itemId !== m.itemId);
  if (editar) {
    if (respaldo && m.adjuntos?.length) x._recuperacionC12 = m.itemId;
    devolverAlRedactor(x, m);
    if (respaldo) await actualizarEnvioPendiente(x, respaldo, null, { conservarRedactor: true });
  }
  repintarCola(x);
  return true;
}

function devolverAlRedactor(x, m) {
  x.ui.texto.value = [m.texto, x.ui.texto.value].filter(Boolean).join('\n');
  if (m.adjuntos?.length) { x.adjuntos = [...m.adjuntos, ...(x.adjuntos || [])]; pintarAdjuntos(x); }
  ajustarTexto(x);
  volcarBorradorAhora(x);
}

async function reanudarColaPausada(x) {
  const destinoInicial = await destinoOrquestacion(x);
  if (!destinoInicial) return false;
  if (await colaRequiereRevision(x, destinoInicial)) {
    tostada('Revisa el envío pendiente antes de reanudar la cola.', 4000);
    return false;
  }
  for (const envio of [...(x.enviosPendientes || [])]) {
    if (envio.estado === 'esperando_hijo') {
      if (!(await encolarEnvioPendiente(x, envio))) return false;
    } else if (envio.estado === 'sin_confirmar' || envio.estado === 'conflicto') {
      tostada('Hay un envío sin confirmar. Revísalo antes de reanudar la cola.', 4000);
      return false;
    }
  }
  try {
    const despertar = enColaDaemon(x).length && x.estado === 'inactivo' && !destinoInicial.vinculo
      && DAEMON_UI.contratoVinculos && !x.esSalaHost && !x.esSalaInvitado;
    if (despertar) {
      x._soloPrecalentado = true;
      try {
        if (!(await arrancar(x))) return false;
      } finally {
        if (x.estado !== 'arrancando') x._soloPrecalentado = false;
      }
    }
    const destino = await destinoOrquestacion(x);
    if (!destino || destino.hiloId !== destinoInicial.hiloId
      || (despertar && destino.vinculo?.chatId !== x.chatId)) return false;
    await reanudarConTraspasoDeCola(x, destino, enColaDaemon(x)[0]?.itemId);
    if (!mismosDestinosAlojados(destino, await destinoOrquestacion(x))) return false;
  } catch (e) {
    return tostada(`No se pudo reanudar la cola: ${e}`, 4000);
  }
  await refrescarCola(x);
}

async function programarModeloEnDaemon(x, spec) {
  const texto = spec.continuarMensaje;
  const envio = texto ? capturarEnvio(x, { textoVisible: texto, textoMotor: texto, adjuntos: [] }, false) : null;
  if (envio && !(await guardarEnvioAntesDeDespachar(x, envio))) throw new Error('No se pudo guardar el envío que acompaña al cambio de modelo.');
  await asegurarHiloEnNucleo(x);
  const pedido = { modelo: spec.modelo ?? x.modelo ?? null, esfuerzo: spec.esfuerzo ?? x.esfuerzo ?? null, modo: x.modo };
  await invoke('modelo_programar', { hiloId: hiloIdDeMotor(x), spec: pedido });
  if (envio && !(await encolarEnvioPendiente(x, envio))) throw new Error('El envío que acompaña al cambio de modelo sigue pendiente.');
  return {
    ok: true,
    programadoAlCerrarTurno: true,
    hilo: hiloIdDeMotor(x),
    proveedorActual: x.proveedor,
    proveedorDestino: x.proveedor,
    modeloDestino: pedido.modelo || 'auto',
    esfuerzoDestino: pedido.esfuerzo || 'auto',
  };
}

function alModeloPendiente(x, p) {
  x.modeloPendiente = p.cancelado ? null : p.spec || null;
  if (p.error) tostada(`No se pudo cambiar de modelo, sigue pendiente: ${p.error}`, 4000);
  pintarAvisoOrquestacion(x);
}

function alModeloAplicado(x, p) {
  x.modeloPendiente = null;
  if (p.spec?.modelo != null) x.modelo = p.spec.modelo;
  if (p.spec?.esfuerzo != null) x.esfuerzo = p.spec.esfuerzo;
  x.arrancado = { ...x.arrancado, modelo: x.modelo, esfuerzo: x.esfuerzo };
  pintarCabeceraHilo(x);
  pintarEstado(x);
  tostada(`Modelo cambiado${x.modelo ? ` a ${nombreModelo(x.proveedor, x.modelo) || x.modelo}` : ''}`, 2800);
  pintarAvisoOrquestacion(x);
}

async function retenerColaDaemon(x, sustituyeRelevo = null, renovacion = null) {
  if (!daemonPropietario()) return async () => {};
  x._retencionesCola = (x._retencionesCola || 0) + 1;
  if (x._retencionesCola === 1) x._pausaCola = asegurarHiloEnNucleo(x).then(async () => {
    const pausa = { hiloId: hiloIdDeMotor(x), chatId: x.chatId, pid: DAEMON_UI.pid };
    const porChat = DAEMON_UI.relevosPorChat && pausa.chatId;
    const r = await invoke('cola_pausar', { hiloId: hiloIdDeMotor(x), ...(porChat ? { chatId:pausa.chatId } : {}),
      ...(porChat && sustituyeRelevo ? { sustituyeRelevo, renovacion } : {}) });
    if (r?.ok === false || (porChat && (!r?.relevoId || r.chatId !== pausa.chatId))) {
      void refrescarCola(x);
      throw new Error(r?.error || 'El núcleo no confirmó la pausa de este chat');
    }
    if (porChat) {
      pausa.relevoId = r.relevoId;
      pausa.operacionRelevo = r.operacionRelevo;
      if (renovacion && r.renovacionGuardada) pausa.sinConfirmar = true;
    }
    return pausa;
  });
  let pausa;
  try {
    pausa = await x._pausaCola;
  } catch (e) {
    x._retencionesCola--;
    const motivo = `No se pudo pausar la cola, así que no se cambia de proveedor: ${e?.message || e}`;
    tostada(motivo, 5000);
    throw new Error(motivo);
  }
  let suelta = false;
  return async () => {
    if (suelta) return;
    suelta = true;
    if (--x._retencionesCola === 0) {
      if (pausa.sinConfirmar) await refrescarCola(x);
      else await reanudarColaDaemon(x, pausa);
    }
  };
}

async function resguardarContextoRelevo(x, proveedor) {
  if (!x._retencionesCola || !x.traspaso || !x.conv || !DAEMON_UI.relevosPorChat) return;
  const pausa = await x._pausaCola;
  if (!pausa?.operacionRelevo) return;
  pausa.sinConfirmar = true;
  const resguardo = { convId:x.conv, proveedor, contexto:x.traspaso };

  await sincronizarEspacioConDaemon();
  if (pausa.hiloId !== hiloIdDeMotor(x) || pausa.chatId !== x.chatId) throw new Error('El chat cambió durante el relevo.');
  const r = await invoke('daemon_comando_cmd', { comando:{ accion:'cola_pausar', hiloId:hiloIdDeMotor(x),
    chatId:pausa.chatId, relevoId:pausa.relevoId, resguardo } });
  if (!r?.ok || !r.resguardado || !r.origenRelevo || pausa.pid !== DAEMON_UI.pid
    || x.chatId !== pausa.chatId || E.hilos.get(x.id) !== x || x.conv !== resguardo.convId) {
    throw new Error(r?.error || 'No se confirmó el contexto del relevo. Revisa la cola.');
  }
  pausa.resguardo = resguardo;
  pausa.sinConfirmar = false;
  x._origenRelevo = r.origenRelevo;
  x._contextoRelevo = resguardo.contexto;
}

async function actualizarContextoResguardado(x, contexto, proveedor, aplicar = () => {}) {
  const origenAnterior = x._origenRelevo;
  if (!origenAnterior || !DAEMON_UI.relevosPorChat) {
    await aplicar();
    x.traspaso = contexto;
    return false;
  }
  if (x._retencionesCola) throw new Error('No se renueva la cápsula mientras otra operación retiene la cola.');
  const chatId = x.chatId, convId = x.conv;
  const soltar = await retenerColaDaemon(x, origenAnterior, { convId, contexto, proveedor });
  let cambioAplicado = false;
  try {
    if (x._origenRelevo !== origenAnterior || x.chatId !== chatId || x.conv !== convId
      || E.hilos.get(x.id) !== x || !convId) {
      throw new Error('El resguardo del chat cambió durante la renovación.');
    }
    await aplicar();
    x.traspaso = contexto;
    cambioAplicado = true;
    await resguardarContextoRelevo(x, proveedor);
    if (!x._origenRelevo || x._origenRelevo === origenAnterior || x._contextoRelevo !== contexto) {
      throw new Error('El núcleo no confirmó la renovación de la cápsula.');
    }
    if (x.conv && typeof registrarConversacion === 'function') {
      await registrarConversacion(x, { forzar:true, volcar:false });
    }
    if (typeof recordarPestanas === 'function') recordarPestanas(true);
  } catch (e) {
    if (cambioAplicado) (await x._pausaCola).sinConfirmar = true;
    await soltar();
    throw e;
  }
  await soltar();
  return true;
}

async function resolverRelevoVisible(x) {
  const p = x._relevoRecuperable;
  if (!p || x._resolviendoRelevo || x._retencionesCola) return;
  x._resolviendoRelevo = true;
  try {
    let destino = await destinoOrquestacion(x);
    const vigente = () => p.chatId === x.chatId && p.pid === DAEMON_UI.pid
      && !x._retencionesCola && E.hilos.get(x.id) === x;
    if (!destino || p !== x._relevoRecuperable || !vigente()) return;
    const primero = enColaDaemon(x)[0]?.itemId;
    if (colaTieneRechazo(enColaDaemon(x))) throw new Error('Revisa la entrega anterior antes de continuar.');
    const copia = p.resguardo;
    const aceptaCopia = (pausa) => !x.traspaso || x.traspaso === copia.contexto
      || (pausa.sustituyeRelevo && pausa.sustituyeRelevo === x._origenRelevo
        && x.traspaso === x._contextoRelevo);
    if (copia && (copia.convId !== conversacionDe(x) || !aceptaCopia(p))) {
      throw new Error('El contexto pertenece a otra conversación. Revisa el chat.');
    }
    let pausa = p;
    if (copia && p.sustituyeRelevo) {
      if (!p.operacionRelevo || !PROV[copia.proveedor] || ocupado(x) || x.forkPendiente
          || x.esSalaHost || x.esSalaInvitado) throw new Error('Espera a que termine el turno antes de renovar.');
      if (copia.proveedor !== x.proveedor) {
        const decision = await dialogo({ titulo:'¿Completar la renovación?',
          texto:'Se iniciará una sesión nueva de ' + PROV[copia.proveedor].nombre + ' conservando el historial del chat.',
          botones:[{texto:'Cancelar',valor:null},{texto:'Continuar',valor:1,clase:'primario'}] });
        if (!decision?.boton) return;
      }
      if (!vigente() || ocupado(x)) return;
      await refrescarCola(x);
      pausa = x._relevoRecuperable;
      if (!vigente() || ocupado(x) || pausa?.operacionRelevo !== p.operacionRelevo
          || pausa.sustituyeRelevo !== p.sustituyeRelevo || pausa.origenRelevo !== p.origenRelevo
          || pausa.resguardo?.contexto !== copia.contexto || pausa.resguardo?.proveedor !== copia.proveedor
          || copia.convId !== conversacionDe(x) || !aceptaCopia(pausa)
          || enColaDaemon(x)[0]?.itemId !== primero || colaTieneRechazo(enColaDaemon(x))) return;
      await rotarSesionDeContexto(x, copia.proveedor, true);
      if (!vigente() || copia.convId !== conversacionDe(x)) return;
      x.traspaso = x._contextoRelevo = copia.contexto;
      x._origenRelevo = pausa.origenRelevo;
      await registrarConversacion(x, { forzar:true, volcar:false });
      await guardarConversaciones(true);
      recordarPestanas(true);
      await refrescarCola(x);
      pausa = x._relevoRecuperable;
      destino = await destinoOrquestacion(x);
      if (!vigente() || !destino || destino.vinculo || x.sessionId || x.estado !== 'inactivo'
          || pausa?.operacionRelevo !== p.operacionRelevo || enColaDaemon(x)[0]?.itemId !== primero
          || colaTieneRechazo(enColaDaemon(x))) return;
    } else if (copia && copia.proveedor !== x.proveedor) {
      if (!PROV[copia.proveedor] || !p.operacionRelevo || ocupado(x) || x.forkPendiente
          || x.esSalaHost || x.esSalaInvitado) throw new Error('Revisa el destino del relevo antes de continuar.');
      const decision = await dialogo({ titulo:'¿Completar el cambio de proveedor?',
        texto:'El relevo pendiente guardó el contexto para ' + PROV[copia.proveedor].nombre + '.',
        botones:[{texto:'Cancelar',valor:null},{texto:'Continuar',valor:1,clase:'primario'}] });
      if (!decision?.boton || !vigente() || ocupado(x) || copia.convId !== conversacionDe(x)) return;
      await refrescarCola(x);
      pausa = x._relevoRecuperable;
      if (!vigente() || pausa?.operacionRelevo !== p.operacionRelevo || pausa?.pid !== p.pid
        || pausa.resguardo?.contexto !== copia.contexto || !aceptaCopia(pausa)
        || pausa.resguardo?.proveedor !== copia.proveedor || enColaDaemon(x)[0]?.itemId !== primero
        || colaTieneRechazo(enColaDaemon(x))) return;
      await transferirContextoDeProveedor(x, copia.proveedor, pausa);
      await guardarConversaciones(true);
      destino = await destinoOrquestacion(x);
      if (!destino || !vigente()) return;
    }
    if (primero && !destino.vinculo) {
      if (!p.operacionRelevo || x.estado !== 'inactivo' || !DAEMON_UI.contratoVinculos
          || x.esSalaHost || x.esSalaInvitado || x.forkPendiente) throw new Error('Espera a que se vincule el nuevo motor.');
      const hilo = destino.hiloId;
      x._soloPrecalentado = true;
      try {
        if (!(await arrancar(x))) return;
      } finally {
        if (x.estado !== 'arrancando') x._soloPrecalentado = false;
      }
      await refrescarCola(x);
      destino = await destinoOrquestacion(x);
      pausa = x._relevoRecuperable;
      if (!vigente() || destino?.hiloId !== hilo || destino.vinculo?.chatId !== p.chatId
          || pausa?.operacionRelevo !== p.operacionRelevo || pausa.pid !== p.pid
          || enColaDaemon(x)[0]?.itemId !== primero || colaTieneRechazo(enColaDaemon(x))) return;
    }
    if (copia) {
      if (copia.proveedor !== x.proveedor || copia.convId !== conversacionDe(x)
          || copia.contexto !== pausa.resguardo?.contexto) return;
      if (!aceptaCopia(pausa) || pausa.resguardo?.proveedor !== x.proveedor) return;
      x.traspaso = x._contextoRelevo = copia.contexto;
      x._origenRelevo = pausa.origenRelevo;
    }
    const r = await reanudarConTraspasoDeCola(x, destino, primero, true, pausa);
    if (!r?.ok) throw new Error(r?.error || 'No se confirmó el relevo');
    if (p === x._relevoRecuperable) x._relevoRecuperable = null;
  } catch (e) {
    tostada(String(e?.message || e), 4500);
  } finally {
    delete x._resolviendoRelevo;
    await refrescarCola(x);
  }
}

function reanudarConTraspasoDeCola(x, destino, itemId, soloTecnica = false, pausa) {
  const ambito = pausa?.relevoId ? { chatId:pausa.chatId, relevoId:pausa.relevoId } : {};
  if (pausa?.resguardo) {
    ambito.resguardo = pausa.resguardo;
    if (destino.hiloId !== hiloIdDeMotor(x) || pausa.chatId !== x.chatId) return Promise.reject(new Error('El destino del relevo cambió.'));
    if (!itemId) return invoke('daemon_comando_cmd', { comando:{ accion:'cola_reanudar',
      hiloId:hiloIdDeMotor(x), ...(destino.vinculo ? { vinculo:destino.vinculo } : {}), soloTecnica, ...ambito } })
      .then(r => { if (!r?.ok) throw new Error(r?.error || 'No se confirmó el relevo'); return r; });
  }
  if (!itemId || !x.traspaso) return invoke('cola_reanudar', {
    hiloId: destino.hiloId, ...(destino.vinculo ? { vinculo: destino.vinculo } : {}),
    ...ambito, ...(soloTecnica ? { soloTecnica: true } : {}),
  });
  if (!destino.vinculo || !conversacionDe(x) || destino.hiloId !== hiloIdDeMotor(x)) {
    return Promise.reject(new Error('Confirma el vínculo del motor nuevo'));
  }
  x._traspasoEnCola = { contexto:x.traspaso, gen:destino.vinculo.gen, itemId };
  return invoke('daemon_comando_cmd', { comando: { accion: 'cola_reanudar',
    hiloId: hiloIdDeMotor(x), vinculo: destino.vinculo, soloTecnica, ...ambito,
    relevo: { itemId, convId: conversacionDe(x), contexto: x.traspaso },
  } }).then((r) => {
    if (!r?.ok) throw new Error(r?.error || 'El núcleo no confirmó el relevo');
    return r;
  });
}

async function reanudarColaDaemon(x, pausa) {
  if (x._retencionesCola || pausa.pid !== DAEMON_UI.pid || pausa.chatId !== x.chatId || E.hilos.get(x.id) !== x) return;
  const destinoInicial = await destinoOrquestacion(x);
  if (await colaRequiereRevision(x, destinoInicial) || E.hilos.get(x.id) !== x) return;
  const m = enColaDaemon(x)[0];
  if (m && !m.retencionLegada && x.estado === 'inactivo') {
    if (!(await arrancar(x))) {
      x._pausaRelevoPendiente = pausa;
      return;
    }
  }

  const sinMotor = !m && pausa.resguardo && pausa.relevoId && x.estado === 'inactivo'
    && !x.forkPendiente && pausa.hiloId === hiloIdDeMotor(x);
  const destino = sinMotor ? { hiloId: pausa.hiloId } : await destinoOrquestacion(x);
  if (x._retencionesCola || pausa.pid !== DAEMON_UI.pid || pausa.chatId !== x.chatId || E.hilos.get(x.id) !== x
    || colaTieneRechazo(enColaDaemon(x)) || x.enviosPendientes?.some(envioC12DetieneCola)) return;
  if (!destino || (m && !m.retencionLegada && x.traspaso && !destino.vinculo)) {
    if (pausa.chatId && !x.forkPendiente) x._pausaRelevoPendiente = pausa;
    return;
  }
  if (pausa.hiloId !== destino.hiloId) return;
  if (!mismosDestinosAlojados(destinoInicial, destino) && await colaRequiereRevision(x, destino)) return;
  delete x._pausaRelevoPendiente;
  try {
    await reanudarConTraspasoDeCola(x, destino, enColaDaemon(x)[0]?.itemId, true, pausa);
    if (pausa.relevoId && x._relevoRecuperable?.relevoId === pausa.relevoId) x._relevoRecuperable = null;
  } catch (e) {
    if (!x._pausaRelevoPendiente && pausa.chatId === x.chatId) x._pausaRelevoPendiente = pausa;
    tostada(`No se pudo reanudar la cola: ${e}`, 4000);
  }
}

function relevarAlCerrarTurno(x, spec) {
  x._relevoPedido = spec;
  x._preparandoRelevo ||= prepararRelevo(x);
  return x._preparandoRelevo;
}

async function prepararRelevo(x) {
  try {
    x._soltarColaDelRelevo ||= await retenerColaDaemon(x);

    await invoke('modelo_cancelar', { hiloId: hiloIdDeMotor(x) }).catch(() => {});
  } finally {
    x._preparandoRelevo = null;
  }
  const spec = x._relevoPedido;
  if (ocupado(x)) {
    x._cambioModeloPendiente = spec;
    return null;
  }
  delete x._cambioModeloPendiente;
  const soltar = tomarRetencionDelRelevo(x);
  try {
    return await aplicarCambioModeloEnHilo(x, spec);
  } catch (e) {
    tostada(`No se pudo cambiar de proveedor: ${e?.message || e}`, 5000);
    throw e;
  } finally {
    await soltar();
  }
}

const hayCambioPedido = (x) => !!(x._cambioModeloPendiente || x._preparandoRelevo);

function relevarSiQuedoPendiente(x) {
  const spec = x._cambioModeloPendiente;
  if (!spec) return;
  delete x._cambioModeloPendiente;
  ejecutarCambioModeloDiferido(x, spec);
}

function tomarRetencionDelRelevo(x) {
  const soltar = x._soltarColaDelRelevo;
  x._soltarColaDelRelevo = null;
  return soltar || (async () => {});
}

const soltarColaDelRelevo = (x) => tomarRetencionDelRelevo(x)();

function proyectarHiloDeRust(meta, { gen = null, modoRama = 'blanco' } = {}) {
  const id = Number(meta?.hiloId);
  if (!Number.isSafeInteger(id) || id <= 0 || NUCLEO.hilosCerrados.has(String(meta.hiloId))) return null;
  let x = pestanaDeMotor(id);
  if (x && ((meta.convId && convIdDePestana(x) !== meta.convId) || (meta.chatId && meta.chatId !== x.chatId))) return null;
  if (x && meta.principalId && (!x.esRama
    || x.proveedor !== meta.proveedor || pestanaDeMotor(meta.principalId)?.id !== x.padreHiloId
    || (gen != null && (x.cerradas.has(gen) || x.gen > gen)))) return null;
  if (!x) {
    if (E.hilos.has(id) || (meta.chatId && pestanaConChatId(meta.chatId)) || (meta.convId && [...E.hilos.values()].some((o) => convIdDePestana(o) === meta.convId))) return null;
    x = meta.principalId ? abrirRamaDeRust(meta, id, modoRama) : abrirNodoDeRust(meta, id);
    if (!x) return null;
  }
  x.creadoPorRust = true;
  if (gen != null) {
    x.gen = gen;

    if (meta.chatId && !x._sesionMotorAlojado) {
      const hilo = String(meta.hiloId);
      if (gen === -1) prepararArranqueAlojado(x, hilo, x.chatId);
      else {
        const a = DAEMON_UI.arranques.get(hilo);
        if (a?.x === x && a.chatId === meta.chatId) {
          a.gen = gen;
          if (completarArranqueAlojado(a)) {
            recibirEventoDeHilo({ payload: a.inicio });
            void sincronizarMotorAlojado(x);
          }
        }
        if (!x._sesionMotorAlojado) void hidratarDaemon().catch(e => console.warn('Sincronizar rama', e));
      }
    }
    if (x.estado === 'inactivo') x.estado = 'activo';
    x.arrancado = { modelo: x.modelo, modo: x.modo, esfuerzo: x.esfuerzo, rapido: x.rapido };
  }
  pintarEstado(x); pintarTiras(); pintarLateral();
  return x;
}

function abrirRamaDeRust(meta, id, modoRama) {
  const principal = pestanaDeMotor(meta.principalId);
  if (!principal) return null;
  const nombre = meta.ramaNombre || `Rama #${meta.ramaIndice}`;
  const r = crearHilo(meta.cwd || principal.cwd, {
    id: meta.convId, idProveedor: meta.sessionId || null, chatId: meta.chatId, titulo: nombre, proveedor: meta.proveedor,
  }, meta.proveedor, id);
  Object.assign(r, {
    esRama: true, padreHiloId: principal.id, ramaIndice: meta.ramaIndice, ramaNombre: nombre, ramaModo: modoRama,
    titulo: nombre, conv: meta.convId, modo: meta.modo || 'default', proveedor: meta.proveedor || r.proveedor,
    sessionId: meta.sessionId || null, creadoRama: Date.now(), propio: true,
  });
  if (r.ui?.modo) r.ui.modo.value = r.modo;
  (principal.ramasIds ||= []).push(r.id);
  principal._sigRamaIndice = Math.max(principal._sigRamaIndice || 0, meta.ramaIndice || 0);
  pintarProveedor(r); pintarCabeceraHilo(r); pintarMensajes(r);
  pintarBarraRamasGrupo(principal);
  colocarPaneles();
  persistirMetadatosRamas(principal).catch((e) => console.warn('guardar la rama:', e));
  return r;
}

function abrirNodoDeRust(meta, id) {
  const f = flujos().find((o) => o.id === meta.flujoId);
  const n = f?.nodos.find((o) => (o.rol?.trim() ? o.rol : o.id) === meta.rol);
  if (!n) return null;
  if (n.sesionInterna?.chatId && meta.chatId && n.sesionInterna.chatId !== meta.chatId) return null;
  if (n.sesionInterna?.proveedor && meta.proveedor && n.sesionInterna.proveedor !== meta.proveedor) return null;
  const x = crearHilo(meta.cwd || f.cwd, {
    id: meta.convId, idProveedor: meta.sessionId || null, chatId: meta.chatId || n.sesionInterna?.chatId, proveedor: meta.proveedor,
  }, meta.proveedor, id);
  if (!n.sesionInterna?.chatId && meta.chatId) {
    n.sesionInterna = { chatId: meta.chatId, proveedor: meta.proveedor,
      id: meta.sessionId || n.sesionInterna?.id, convId: meta.convId || undefined };
  }
  Object.assign(x, {
    esNodoFlujo: true, convRust: meta.convId, modo: meta.modo || 'default', proveedor: meta.proveedor || x.proveedor,
    modelo: n.modelo || '', esfuerzo: n.esfuerzo || '', titulo: `${n.nombre} · ${f.nombre}`.slice(0, 70),
    sessionId: meta.sessionId || null,
  });
  const roles = f.nodos.filter((o) => !esNodoDeterminista(o)).map((o) => o.rol);
  x.flujo = { flujo: f.id, rol: n.rol, roles, sistema: sistemaDeRol(f, n) };
  if (x.ui?.raiz?.parentElement === $('#vista-hilos')) x.ui.raiz.classList.add('oculto');
  if (x.ui?.modo) x.ui.modo.value = x.modo;
  n.hilo = x.id;
  guardarFlujo(f);
  pintarProveedor(x); pintarCabeceraHilo(x); pintarMensajes(x);
  return x;
}

function proyectarHilosDeRust(h) {
  for (const meta of h.hilos || []) {
    if (!meta.creadoPorRust) continue;
    const nuevo = !pestanaDeMotor(meta.hiloId);
    const x = proyectarHiloDeRust(meta, { modoRama: meta.modoRama });
    const sesion = x && nuevo && (h.sesiones || []).find((s) => String(s.sesionId) === String(meta.hiloId));
    if (sesion) aplicarSesionDaemon(x, sesion);
  }
}

async function instruirSalaEnNucleo(principal, sala, mensaje, esperar) {
  if (sala.estado === 'inactivo' && !(await arrancar(sala))) throw new Error('No se pudo iniciar el agente de la Sala.');
  await asegurarHiloEnNucleo(principal);
  await asegurarHiloEnNucleo(sala);
  const r = await invoke('sala_host_instruir', {
    hiloId: hiloIdDeMotor(principal), salaHiloId: hiloIdDeMotor(sala), salaId: sala.salaId, mensaje, esperar,
  });
  if (!r || r.ok === false || ['error', 'cancelada'].includes(r.estado)) {
    throw new Error(r?.error || r?.respuesta || 'La Sala no pudo atender la instrucción.');
  }
  return r;
}

const consultasAbiertasDe = (hiloId) => [...ORQ.consultas.values()].filter((c) => c.origen === String(hiloId));

const nombreDeParte = (x) => x?.flujo?.rol || x?.titulo || 'chat';

function anotarEnHistorialDeFlujo(c) {
  const origen = pestanaDeMotor(c.origen);
  const destino = pestanaDeMotor(c.destino);
  const flujo = destino?.flujo?.flujo || origen?.flujo?.flujo;
  if (!flujo) return;
  registrarConsultaFlujo({
    id: c.consultaId, flujo, de: nombreDeParte(origen), para: nombreDeParte(destino), mensaje: c.pregunta || '',
    ...(CONSULTA_ABIERTA.has(c.estado) ? {} : { respuesta: c.respuesta || `(consulta ${c.estado})` }),
  });
}

function alEstadoDeConsulta(c) {
  const antes = ORQ.consultas.get(c.consultaId)?.estado;
  if (CONSULTA_ABIERTA.has(c.estado)) ORQ.consultas.set(c.consultaId, c);
  else ORQ.consultas.delete(c.consultaId);
  anotarEnHistorialDeFlujo(c);
  const origen = pestanaDeMotor(c.origen);
  const destino = pestanaDeMotor(c.destino);
  if (origen && antes && !CONSULTA_ABIERTA.has(c.estado)) {
    const { consultaId, destino, estado, creadaEn, terminadaEn } = c;
    origen._consultasRecientes = [{ consultaId, origen: c.origen, destino, estado, creadaEn, terminadaEn },
      ...(origen._consultasRecientes || []).slice(0, 19)];
  }

  if (destino && antes === 'enviada' && c.estado === 'en_curso') {
    mostrarEntregado(destino, { texto: `[Consulta de «${nombreDeParte(origen)}»]\n\n${c.pregunta || ''}`, adjuntos: [] });
  }
  for (const x of [origen, destino]) if (x) pintarAvisoOrquestacion(x);
  if (destino?.esRama && typeof pintarLateral === 'function') pintarLateral();
}

async function cancelarConsultasDaemon(x) {
  const vinculo = x._sesionMotorAlojado;
  const hiloId = hiloIdDeMotor(x);
  const consultas = consultasAbiertasDe(hiloId);
  for (const c of consultas) {
    if (hiloIdDeMotor(x) !== hiloId || x._sesionMotorAlojado !== vinculo
      || (vinculo && vinculoAlojado(hiloId) !== vinculo)) return;
    await invoke('consulta_cancelar', { consultaId: c.consultaId }).catch((e) => tostada(String(e)));
  }
}

function anotarConsultaLocal(x, cancelar) {
  if (x) (x._consultasFlujoActivas ||= new Set()).add(cancelar);
}

const olvidarConsultaLocal = (x, cancelar) => x?._consultasFlujoActivas?.delete(cancelar);

function cancelarConsultasLocales(x, motivo) {
  const abiertas = [...(x._consultasFlujoActivas || [])];
  for (const cancelar of abiertas) {
    try { cancelar(motivo); } catch (_) {}
  }
  x._consultasFlujoActivas?.clear();
  return abiertas.length;
}

const nombreDeHilo = (id) => pestanaDeMotor(id)?.titulo || `chat ${id}`;

function estadoActividad(c) {
  if (['respondida', 'terminada'].includes(c.estado)) return 'Finalizada';
  if (c.estado === 'cancelada') return 'Cancelada';
  if (c.estado === 'error') return 'Error';
  if (!CONSULTA_ABIERTA.has(c.estado)) return c.estado;
  const h = pestanaDeMotor(c.destino);
  if (h?.permisos?.size) return 'Permiso pendiente';
  if (h?.pausaCuota) return 'En pausa por cuota';
  return c.estado === 'enviada' ? 'En espera' : 'En curso';
}

function actividadDeRama(r) {
  const id = String(hiloIdDeMotor(r));
  const c = [...ORQ.consultas.values()].find(c => c.destino === id);
  if (!c) return '';
  return estadoActividad(c) + (c.creadaEn ? ' · ' + tiempoEncendido(Math.max(0, Date.now() - c.creadaEn) / 1000) : '');
}

function consultarActividadHilo(x) {
  pintarActividadHilo(x);
  const seccion = x.ui?.actividad;
  if (!seccion) return;
  seccion.open = true;
  pintarActividadHilo(x);
  seccion.querySelector('.actividad-panel').scrollTop = 0;
  seccion.querySelector('summary').focus({ preventScroll: true });
}

function pintarActividadHilo(x) {
  const u = x.ui;
  if (!u?.barraRamas?.parentElement) return;
  const id = String(hiloIdDeMotor(x));
  const abiertas = [...ORQ.consultas.values()].filter(c => c.origen === id || c.destino === id);
  const recientes = x._consultasRecientes || [];
  const ramas = !x.esRama && x.ramasIds?.length ? ramasDeMain(x) : [];
  const avisos = filasDeTareas(x);
  const pendientes = enviosPorRevisar(x);
  const ajenos = PERMISOS_DAEMON.anfitrion === x ? PERMISOS_DAEMON.panel : null;
  const porRevisar = avisos.length + pendientes.length;
  if ((u.porRevisar || 0) !== porRevisar) {
    u.porRevisar = porRevisar;
    pintarLateral();
  }
  if (!abiertas.length && !recientes.length && !porRevisar && !ramas.length && !ajenos) {
    clearInterval(u.relojActividad);
    u.actividad?.remove();
    u.actividad = null;
    return;
  }
  if (!u.actividad) {
    u.htmlActividad = null;
    const caja = document.createElement('details');
    caja.className = 'actividad-hilo';
    caja.innerHTML = `<summary>${IC.rama}<span></span></summary>
      <section class="actividad-panel desplazable" aria-label="Actividad del hilo"><div class="actividad-lista"></div></section>`;
    u.barraRamas.after(caja);
    u.actividad = caja;
    const panel = caja.querySelector('.actividad-panel');
    caja.ontoggle = () => {
      clearInterval(u.relojActividad);
      if (!caja.open || !caja.isConnected) return;
      pintarActividadHilo(x);
      u.relojActividad = setInterval(() => {
        if (!caja.isConnected || !caja.open) return clearInterval(u.relojActividad);
        if (caja.getClientRects().length) pintarActividadHilo(x);
      }, 1000);
    };
    panel.onclick = async e => {
      const rama = e.target.closest('[data-ir-rama]');
      if (rama) {
        const r = E.hilos.get(Number(rama.dataset.irRama));
        if (r?.esRama && r.padreHiloId === x.id) enfocarAtencionHilo(r.id);
        return;
      }
      const envio = e.target.closest('[data-envio]');
      if (envio) return accionEnvioPendiente(x, envio);
      const recuperacion = e.target.closest('[data-recuperacion]');
      if (recuperacion) return resolverRecuperacionDeTarea(x, recuperacion);
      const grupo = e.target.closest('[data-notas]')?.dataset.notas;
      if (grupo) return ocultarNota(...JSON.parse(grupo));
      const nota = e.target.closest('[data-tarea-ocultar]')?.dataset.tareaOcultar;
      if (nota) return ocultarNota(nota);
      const modelo = e.target.closest('[data-modelo-tarea]')?.dataset.modeloTarea;
      if (modelo) return cancelarModeloDeTarea(modelo, x);
      const b = e.target.closest('[data-consulta]');
      if (!b || b.disabled) return;
      b.disabled = true;
      try { await invoke('consulta_cancelar', { consultaId: b.dataset.consulta }); }
      catch (err) { b.disabled = false; tostada(String(err)); }
    };
  }
  const boton = u.actividad.querySelector('summary');
  const panel = u.actividad.querySelector('.actividad-panel');
  const lista = panel.querySelector('.actividad-lista');
  if (ajenos && ajenos.parentElement !== panel) panel.prepend(ajenos);
  const n = abiertas.length;
  const titulo = [
    ramas.length ? `Subagentes (${ramas.length})` : 'Actividad',
    n ? (n === 1 ? '1 consulta' : `${n} consultas`) : '',
    porRevisar ? `${porRevisar} por revisar` : '',
    ajenos ? 'Permisos de otros chats' : '',
  ].filter(Boolean).join(' · ');
  const texto = boton.querySelector('span');
  if (texto.textContent !== titulo) texto.textContent = titulo;
  boton.classList.toggle('con-avisos', porRevisar > 0 || !!ajenos);
  if (!u.actividad.open) return;
  const porDestino = new Map();
  for (const c of abiertas) if (c.origen === id && !porDestino.has(c.destino)) porDestino.set(c.destino, c);
  const representadas = new Set();
  const agentes = ramas.map(r => {
    const c = porDestino.get(String(hiloIdDeMotor(r)));
    if (c) representadas.add(c);
    const espera = r.permisos?.size;
    const estado = c ? estadoActividad(c) : espera ? 'Permiso pendiente' : (r.pausaCuota ? 'En pausa por cuota' :
      r.estado === 'trabajando' ? 'Trabajando' : r.estado === 'arrancando' ? 'Iniciando' :
      r.atencion?.tipo === 'error' ? 'Error' : r.estado === 'activo' ? 'Disponible' : 'Inactivo');
    const cancelar = c ? `<button class="boton" type="button" data-consulta="${esc(c.consultaId)}">Cancelar</button>` : '';
    return `<div class="actividad-fila"><button type="button" class="actividad-ir" data-ir-rama="${r.id}">${esc(r.ramaNombre || r.titulo)}</button>
      <small>${esc(estado)}</small>${cancelar}</div>`;
  });
  const filas = [...abiertas, ...recientes].map((c, i) => {
    const propia = c.origen === id;
    if (representadas.has(c)) return '';
    const nombre = nombreDeHilo(propia ? c.destino : c.origen);
    const tiempo = c.creadaEn ? ` · <time data-desde="${Number(c.creadaEn)}" data-fin="${Number(c.terminadaEn || 0)}"></time>` : '';
    const cancelar = propia && i < n ? `<button type="button" class="boton" data-consulta="${esc(c.consultaId)}" aria-label="Cancelar consulta a ${esc(nombre)}">Cancelar</button>` : '';
    return `${i === n ? '<h4>Recientes</h4>' : ''}<div class="actividad-fila"><div>${propia ? '' : 'De '}${esc(nombre)}<small>${esc(estadoActividad(c))}${tiempo}</small></div>${cancelar}</div>`;
  });
  const html = (pendientes.length ? '<h4>Envíos por revisar</h4>' + filasEnviosPendientes(x, pendientes) : '')
    + (avisos.length ? '<h4>Avisos</h4>' + avisos.join('') : '') + agentes.join('')
    + (filas.slice(0, n).some(Boolean) ? '<h4>Consultas activas</h4>' : '') + filas.join('');
  const actualizarTiempos = () => {
    for (const t of panel.querySelectorAll('[data-cuota-hasta]')) {
      const valor = formatearCuentaRegresiva(Number(t.dataset.cuotaHasta));
      if (valor !== t.textContent) t.textContent = valor;
    }
    for (const t of panel.querySelectorAll('time')) {
      const valor = tiempoEncendido(Math.max(0, (Number(t.dataset.fin) || Date.now()) - Number(t.dataset.desde)) / 1000);
      if (valor !== t.textContent) t.textContent = valor;
    }
  };
  if (u.htmlActividad === html) return actualizarTiempos();
  u.htmlActividad = html;
  const foco = document.activeElement?.dataset?.consulta;
  const top = panel.scrollTop;
  lista.innerHTML = html;
  actualizarTiempos();
  panel.scrollTop = top;
  if (foco) [...panel.querySelectorAll('[data-consulta]')].find(b => b.dataset.consulta === foco)?.focus({ preventScroll: true });
}

function pintarAvisoOrquestacion(x) {
  if (x?.ui) pintarActividadHilo(x);
}

function alEventoDeOrquestacion(p, aplicar) {
  if (!daemonPropietario() || !(Number(p?.seq) > ORQ.seq)) return;
  ORQ.seq = Number(p.seq);
  aplicar(p);
}
const deHilo = (fn) => (p) => alEventoDeOrquestacion(p, () => {
  const x = pestanaDeMotor(p.hiloId, p);
  if (x) fn(x, p);
});

listen('cola_estado', ({ payload }) => deHilo((x, p) => {
  if ((p.chatId != null && p.chatId !== x.chatId)
    || (p.convId && p.convId !== conversacionDe(x))
    || (p.gen != null && p.gen !== x.gen)) return;
  if (p.itemId) {
    const traspaso = x._traspasoEnCola;
    if (p.traspasoRelevo && traspaso?.gen === p.gen && (!x._origenRelevo || traspaso.itemId === p.itemId)
        && traspaso.contexto === x.traspaso) {
      delete x._traspasoEnCola;
      x.traspaso = null;
      if (x.conv && typeof registrarConversacion === 'function') void registrarConversacion(x, { volcar: false });
      recordarPestanas(true);
    }
    alEntregar(x, p.itemId);
  }
  refrescarCola(x);
})(payload));
listen('modelo_pendiente', ({ payload }) => deHilo(alModeloPendiente)(payload));
listen('modelo_aplicado', ({ payload }) => deHilo(alModeloAplicado)(payload));
async function arrancarRolParaConsulta(p) {
  if (!daemonPropietario() || !p?.consultaId || !p.chatId) return;
  const pid = DAEMON_UI.pid;
  const verificar = async (x) => {
    const r = await invoke('daemon_comando_cmd', { comando: { accion: 'consulta_arranque_rol_estado',
      consultaId: p.consultaId, hiloId: hiloIdDeMotor(x), chatId: p.chatId, convId: p.convId,
      proveedor: p.proveedor, flujoId: p.flujoId, rol: p.rol } });
    if (pid !== DAEMON_UI.pid || !r?.ok || !['resuelto', 'alojado', 'iniciar'].includes(r.estado)) {
      throw new Error(r?.error || 'No se pudo comprobar el motor del rol');
    }
    return r.estado;
  };
  let arranque = ORQ.arranquesConsulta.get(p.chatId);
  const iniciadora = !arranque;
  if (iniciadora) {
    arranque = (async () => {
      const f = flujoDe(p.flujoId);
      const n = f?.nodos?.find((nodo) => nodo.rol === p.rol);
      if (!n) throw new Error('El rol no está disponible en el flujo');
      const x = await desplegarChatDeNodo(f, n, { interactivo: false });
      const conv = p.convId || p.sesionMotor || p.chatId;
      const mismaPestana = () => x && E.hilos.get(x.id) === x && x.chatId === p.chatId
        && hiloIdDeMotor(x) === p.hiloId;
      if (!p.convId && mismaPestana() && (x.sessionId || '') === (p.sesionMotor || '') && !conversacionDe(x)
          && x.flujo?.flujo === p.flujoId && x.flujo?.rol === p.rol) {
        x.convRust = conv;
        await sincronizarEspacioConDaemon();
      }
      const vigente = () => mismaPestana() && conversacionDe(x) === conv
        && (!p.sesionMotor || p.sesionMotor === x.sessionId);
      if (!vigente()) throw new Error('Cambió la identidad del chat del rol');
      let destino = await destinoOrquestacion(x);
      if (p.verificarMotor) {
        const previo = x._sesionMotorAlojado;
        const gen = x.gen;
        const estado = await verificar(x);
        if (estado === 'resuelto') return false;
        if (!vigente() || x.flujo?.flujo !== p.flujoId || x.flujo?.rol !== p.rol
          || (p.proveedor && x.proveedor !== p.proveedor)) throw new Error('Cambió el destino de la consulta');

        if (estado === 'alojado') return true;
        if (previo !== x._sesionMotorAlojado || gen !== x.gen || x.forkPendiente || x.bifurcarDe
          || (previo && (previo.x !== x || previo.hiloId !== p.hiloId || previo.chatId !== p.chatId
            || previo.gen !== gen || previo.proveedor !== x.proveedor || previo.forkPadre
            || (previo.convId && previo.convId !== conv)))) {
          throw new Error('Cambió la sesión durante el arranque del rol');
        }
        const publicado = DAEMON_UI.motoresPorChatId.get(x.chatId);
        if (publicado && (publicado.gen !== gen || publicado.hiloId !== p.hiloId || publicado.pid !== pid)) {
          throw new Error('Cambió la generación del motor del rol');
        }
        if (publicado) DAEMON_UI.motoresPorChatId.delete(x.chatId);

        destino = null;
      }
      if (!destino?.vinculo) {
        if (!(await arrancar(x, { estricto: true }))) throw new Error('El motor del rol no pudo arrancar');
        destino = await destinoOrquestacion(x);
      }
      if (!vigente() || destino?.vinculo?.chatId !== p.chatId) {
        throw new Error('El motor no confirmó la sesión solicitada');
      }
    })();
    ORQ.arranquesConsulta.set(p.chatId, arranque);
  }
  let error;
  let resuelto;
  try { resuelto = await arranque === false; } catch (e) { error = e?.message || String(e); }
  finally {
    if (ORQ.arranquesConsulta.get(p.chatId) === arranque) ORQ.arranquesConsulta.delete(p.chatId);
  }
  if (pid !== DAEMON_UI.pid) return;
  if (resuelto) {
    if (!iniciadora) return arrancarRolParaConsulta(p);
    return;
  }
  await invoke('daemon_comando_cmd', { comando: { accion: 'consulta_arranque_rol_resultado',
    consultaId: p.consultaId, convId: p.convId, chatId: p.chatId, ok: !error, error } }).catch(() => {});
}

listen('consulta_arrancar_rol', ({ payload }) => arrancarRolParaConsulta(payload));
listen('consulta_estado', ({ payload }) => alEventoDeOrquestacion(payload, alEstadoDeConsulta));
listen('rama_creada', ({ payload }) => { if (daemonPropietario()) proyectarHiloDeRust(payload, payload); });
listen('flujo_hilo_despertado', ({ payload }) => { if (daemonPropietario()) proyectarHiloDeRust(payload.hilo, { gen: payload.gen }); });
