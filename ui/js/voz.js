/* Dictado. */

'use strict';

const VOZ = { sesion: null, dictado: null, escucha: null, lectura: null, pendientes: [],
  apertura: false, parada: null, cuadroDictado: null, repintar: new Set() };
const VOZ_TERMINAL = new Set(['cerrada', 'interrumpida', 'sin_permiso', 'libre']);
const VOZ_ESTADOS = { preparando: 'Preparando el micrófono', escuchando: 'Escuchando', recuperando: 'Recuperando la transcripción',
  cerrando: 'Terminando la captura', cerrada: 'Captura terminada', interrumpida: 'Captura interrumpida', sin_permiso: 'Micrófono sin permiso' };
const VOZ_ERRORES = {
  MICRO_OCUPADO: 'El micrófono está en uso.', SIN_PERMISO: 'Permite el micrófono en Ajustes del Sistema y vuelve a intentarlo.',
  MODELO_AUSENTE: 'Falta el modelo de idioma. Puedes elegir Whisper local.', IDIOMA_NO_ADMITIDO: 'El motor no admite este idioma. Prueba Whisper local.',
  MOTOR_NO_DISPONIBLE: 'El motor de voz no está disponible. Prueba otro motor.', NO_DISPONIBLE: 'La captura de voz no está disponible.',
  DISPOSITIVO_PERDIDO: 'Se desconectó el micrófono. Vuelve a conectarlo para continuar.',
  DISPOSITIVO: 'Se desconectó el micrófono. Vuelve a conectarlo para continuar.',
  SUSPENSION: 'La captura se interrumpió al suspenderse el equipo.', BLOQUEO: 'La captura se interrumpió al bloquearse la bóveda.',
  SIN_ESPACIO: 'Falta espacio. Libera espacio antes de continuar.', ESCRITURA: 'No se pudo guardar la captura. Revisa el almacenamiento.',
  AUTH_LOCKED: 'Desbloquea la bóveda para usar la voz.', OPERACION_SUPERADA: 'La captura anterior ya terminó. Inicia una nueva cuando quieras.',
  CONFLICTO_ID: 'La operación cambió. Vuelve a seleccionar la acción.',
};
const VOZ_ACCIONES = {
  MICRO_OCUPADO: ['Ir a la reunión', 'dueno'], SIN_PERMISO: ['Abrir Ajustes del sistema', 'permisos'],
  MODELO_AUSENTE: ['Usar Whisper local', 'q5'], PLAZO_CIERRE: ['Volver a la captura', 'dueno'],
  REUNION_ILEGIBLE: ['Volver a la lista', 'lista'], REUNIONES_MIGRACION_PENDIENTE: ['Abrir Seguridad', 'seguridad'],
  VOZ_OCUPADA: ['Reintentar', 'reintentar'], LIMITE_REUNION: ['Guardar reunión', 'guardar'],
  SESION_SUPERADA: ['Actualizar estado', 'estado'], ESCRITURA: ['Reintentar', 'reintentar'],
  SIN_ESPACIO: ['Volver a comprobar', 'estado'], CONFLICTO_ID: ['Actualizar estado', 'estado'],
  OPERACION_SUPERADA: ['Empezar de nuevo', 'reintentar'], MOTOR_NO_DISPONIBLE: ['Usar Whisper local', 'q5'],
};
const VOZ_OTROS_ERRORES = {
  PLAZO_CIERRE: 'La captura tardó demasiado en cerrar. Revisa lo que quedó guardado.',
  REUNION_ILEGIBLE: 'No se pudo leer esta reunión. Las demás siguen disponibles.',
  REUNIONES_MIGRACION_PENDIENTE: 'Las reuniones esperan a que termine la protección de la bóveda.',
  VOZ_OCUPADA: 'La voz está terminando una operación. Inténtalo en un momento.',
  LIMITE_REUNION: 'La reunión llegó a su límite. Guarda lo grabado antes de seguir.',
  SESION_SUPERADA: 'La captura cambió. Actualiza su estado antes de continuar.',
  PROYECTO_NO_DISPONIBLE: 'El proyecto ya no está disponible. Elige otra carpeta.',
  AUDIO_INCOMPLETO: 'Este tramo del audio no está disponible.',
  MINUTA_CANCELADA: 'Generación cancelada. Puedes intentarlo de nuevo.',
  MINUTA_PROVEEDOR: 'Este proveedor todavía no puede generar una minuta sin herramientas.',
  MINUTA_RESPUESTA: 'El proveedor no pudo preparar la minuta. Revisa tu conexión y vuelve a intentarlo.',
  DESTINO_VOZ_INVALIDO: 'La captura no corresponde a la vista abierta.',
  IDENTIDAD_NO_DISPONIBLE: 'No se pudo preparar una captura nueva. Inténtalo otra vez.',
  PRESION_AUDIO: 'La transcripción no pudo seguir el ritmo. Revisa lo guardado antes de continuar.',
  SESION_NO_DISPONIBLE: 'Esa captura ya no está disponible. Puedes iniciar otra.',
  VOZ_NO_DISPONIBLE: 'La voz no está disponible en este momento.',
  FICHA_INVALIDA: 'Revisa el título y los nombres de la reunión.',
  OPERACION_INVALIDA: 'La operación quedó incompleta. Vuelve a seleccionar la acción.',
  REUNION_GUARDADA: 'La reunión está guardada. Puedes abrirla desde la lista.',
  REUNION_NO_ENCONTRADA: 'Esta reunión ya no está disponible.',
  REUNION_EN_CURSO: 'Pausa la grabación antes de eliminar la reunión.',
  AUDIO_NO_ADMITIDO: 'Ese archivo no es un audio o video compatible.',
  AUDIO_ILEGIBLE: 'No se pudo leer el archivo de audio.',
  AUDIO_FUERA_DE_AMBITO: 'El archivo está fuera de la carpeta de este chat.',
  AUDIO_DENEGADO: 'No se permitió transcribir el archivo.',
  AUDIO_DEMASIADO_LARGO: 'El audio supera las seis horas que se pueden transcribir de una vez.',
  AUDIO_SIN_VOZ: 'No se encontró voz en el audio.',
  TRANSCRIPCION_CANCELADA: 'La transcripción se canceló.',
  TRANSCRIPCION_NO_DISPONIBLE: 'Esta transcripción ya no está disponible. Vuelve a transcribir el archivo.',
  REUNION_NO_GUARDADA: 'Guarda la reunión antes de seguir.',
  TRANSCRIPCION_VACIA: 'Esta reunión no tiene tramos confirmados para generar una minuta.',
};
const vozActiva = (s = VOZ.sesion) => !!s?.sesionId && !VOZ_TERMINAL.has(s.estado);
const mismoDestinoVoz = (a, b) => !!a && !!b && a.tipo === b.tipo &&
  (a.tipo === 'dictado' ? a.chatId === b.chatId : a.tipo === 'reunion' && a.reunionId === b.reunionId);
const mismaSesionVoz = (a, b) => !!a?.sesionId && a.sesionId === b?.sesionId && mismoDestinoVoz(a.destino, b.destino);
const ordenVoz = (a, b) => a.orden - b.orden;

function errorVoz(error) {
  const mensaje = String(error?.message || error || '');
  const codigo = error?.codigo?.toUpperCase() || [...Object.keys(VOZ_ERRORES), ...Object.keys(VOZ_OTROS_ERRORES)]
    .find((c) => mensaje.startsWith(c));
  const [etiqueta, tipo] = VOZ_ACCIONES[codigo] || ['Reintentar', 'reintentar'];
  const texto = VOZ_ERRORES[codigo] || VOZ_OTROS_ERRORES[codigo] || 'Algo falló al usar la voz';
  return { codigo, texto, accion: { texto: etiqueta, tipo }, destino: error?.destino };
}

function atajoDictado(x, e) {
  if (e.isComposing || x.esSalaHost || x.esSalaInvitado || x.ui.texto.readOnly) return false;
  const parar = e.key === 'Escape' && hayDictadoParaEnviar(x);
  const alternar = e.code === 'Space' && e.altKey && !e.ctrlKey && !e.metaKey && !e.shiftKey;
  if (!parar && !alternar) return false;
  e.preventDefault();
  if (!e.repeat) {
    if (parar && VOZ.abriendoDictado?.x === x) void VOZ.abriendoDictado.apertura.then(() => detenerDictado(x));
    else if (parar) void detenerDictado(x);
    else void iniciarDictado(x);
  }
  return true;
}

function opcionesVoz() {
  return { idioma: pref('idiomaVoz', 'es-MX'), motor: pref('motorVoz', 'auto') };
}

const leerEstadoVoz = (sesionId, desdeSeq) => sesionId
  ? invoke('voz_estado', { sesionId, desdeSeq }) : invoke('voz_estado', {});

function escucharVoz() {
  VOZ.escucha ??= Promise.all([
    listen('voz_evento', ({ payload }) => recibirEventoVoz(payload)),
    listen('voz_nivel', ({ payload }) => {
      const sesion = VOZ.sesion;
      if (!vozActiva(sesion) || sesion.sesionId !== payload?.sesionId || !Number.isFinite(payload.nivel)) return;
      sesion.nivel = Math.min(1, Math.max(0, payload.nivel));
      repintarVoz(sesion.destino);
    }),
  ]).catch((e) => {
    VOZ.escucha = null;
    throw e;
  });
  return VOZ.escucha;
}

function conLecturaVoz(accion) {
  if (VOZ.lectura) return VOZ.lectura;
  const lectura = Promise.resolve().then(accion).finally(() => {
    if (VOZ.lectura === lectura) VOZ.lectura = null;
  });
  VOZ.lectura = lectura;
  return lectura;
}

async function seguirVoz() {
  return conLecturaVoz(async () => {
    await escucharVoz();
    const foto = await leerEstadoVoz();
    await recuperarVoz(foto);

    for (const [chatId, cursor] of Object.entries(pref('vozDictado', {}))) {
      if (cursor.sellado || VOZ.sesion?.sesionId === cursor.sesionId || !pestanaConChatId(chatId)) continue;
      const cerrada = await leerEstadoVoz(cursor.sesionId, cursor.seq).catch(() => null);
      if (cerrada?.sesionId === cursor.sesionId && mismoDestinoVoz(cerrada.destino, { tipo: 'dictado', chatId })) {
        proyectarFotoDictado(cerrada);
      }
    }
    await ponerseAlDiaVoz();
  }).catch(() => {});
}

async function recuperarVoz(foto, { salto = false, conFinales = false } = {}) {
  if (!foto?.sesionId) {
    if (foto?.estado === 'libre' && !salto) {
      repintarVoz(VOZ.sesion?.destino);
      VOZ.sesion = null;
    }
    return;
  }
  if (mismaSesionVoz(VOZ.sesion, foto) && foto.seq < VOZ.sesion.seq) return;
  const anterior = VOZ.sesion;
  const destino = foto.destino;
  if (destino?.tipo === 'dictado') {
    const d = dictadoParaFoto(foto);
    if (d && !conFinales) {
      const recuperada = await leerEstadoVoz(foto.sesionId, d.secuenciaFinal).catch(() => null);
      if (mismaSesionVoz(foto, recuperada) && recuperada.seq >= foto.seq) foto = recuperada;
      else if (salto || foto.seq > d.secuenciaFinal) return;
    }
    if (d) proyectarFotoDictado(foto);
  } else if (destino?.tipo === 'reunion' && salto) {
    const abierto = anterior?.provisionales?.slice().sort(ordenVoz)[0]?.orden;
    const vigente = foto.provisionales?.slice().sort(ordenVoz)[0]?.orden;
    const desde = Math.min(abierto ?? Infinity, vigente ?? Infinity) - 1;
    if (!(await recuperarTramosReunion(destino.reunionId, Number.isFinite(desde) ? desde : undefined))) return;
  }
  VOZ.sesion = foto;
  if (destino?.tipo === 'reunion') estadoCapturaReunion(foto);
  if (!mismaSesionVoz(anterior, foto)) repintarVoz(anterior?.destino);
  repintarVoz(destino);
}

function recibirEventoVoz(ev) {
  if (!ev?.sesionId || !Number.isSafeInteger(ev.seq)) return;
  if (VOZ.lectura || VOZ.apertura) {
    VOZ.pendientes.push(ev);
    if (VOZ.pendientes.length > 128) VOZ.pendientes.shift();
    return;
  }
  const s = VOZ.sesion;
  if (!mismaSesionVoz(s, ev) || VOZ_TERMINAL.has(s.estado) || ev.seq <= s.seq) return;
  if (ev.seq === s.seq + 1) return aplicarEventoVoz(ev);
  VOZ.pendientes.push(ev);
  return conLecturaVoz(ponerseAlDiaVoz).catch(() => {});
}

async function ponerseAlDiaVoz() {
  drenarEventosVoz();
  const ev = VOZ.pendientes[0];
  if (!ev) return;
  const dictado = ev.destino.tipo === 'dictado';
  const foto = dictado ? await leerEstadoVoz(ev.sesionId, VOZ.dictado?.secuenciaFinal ?? 0) : await leerEstadoVoz();
  if (mismaSesionVoz(ev, foto)) await recuperarVoz(foto, { salto: true, conFinales: dictado });
  drenarEventosVoz();
}

function drenarEventosVoz() {
  const pendientes = VOZ.pendientes.splice(0).sort((a, b) => a.seq - b.seq);
  for (const ev of pendientes) {
    const s = VOZ.sesion;
    if (!mismaSesionVoz(s, ev) || !vozActiva(s) || ev.seq <= s.seq) continue;
    if (ev.seq !== s.seq + 1) VOZ.pendientes.push(ev);
    else aplicarEventoVoz(ev);
  }
}

function aplicarEventoVoz(ev) {
  const s = VOZ.sesion;
  const d = VOZ.dictado?.sesionId === s.sesionId && VOZ.dictado.x.chatId === s.destino.chatId ? VOZ.dictado : null;
  s.seq = ev.seq;
  if (ev.tipo === 'estado') {
    Object.assign(s, { estado: ev.estado, motivo: ev.motivo, duracionMs: ev.duracionMs, motor: ev.motor });
    if (!vozActiva(s)) s.provisionales = [];
    if (s.destino.tipo === 'reunion') estadoCapturaReunion(s);
    else if (!vozActiva(s)) sellarDictado(d, s.seq);
  } else if (ev.tipo === 'tramo') {
    if (s.destino.tipo === 'dictado') aplicarTramoDictado(d, ev);
    else aplicarTramoReunion(ev);
  }
  repintarVoz(s.destino);
}

function repintarVoz(destino) {
  if (destino?.tipo === 'reunion') programarPintadoReunion();
  if (destino?.tipo !== 'dictado') return;
  const x = pestanaConChatId(destino.chatId);
  if (x) VOZ.repintar.add(x);
  if (VOZ.cuadroDictado !== null) return;
  VOZ.cuadroDictado = requestAnimationFrame(() => {
    VOZ.cuadroDictado = null;
    for (const x of VOZ.repintar) pintarDictado(x);
    VOZ.repintar.clear();
  });
}

function nuevaAnclaDictado(x, sesionId, cursor = null) {
  const t = x.ui.texto;
  return { x, sesionId, anterior: t.value,
    inicio: Math.min(cursor?.inicio ?? t.selectionStart ?? t.value.length, t.value.length),
    fin: Math.min(cursor?.fin ?? t.selectionEnd ?? t.value.length, t.value.length),
    secuenciaFinal: cursor?.seq ?? 0, tramos: new Map((cursor?.marcas || []).map((m) => [m.tramoId, { ...m }])),
    ordenSellado: cursor?.ordenSellado ?? 0, sellado: !!cursor?.sellado,
    ediciones: 0, revisionesVoz: 0, provisionalOculto: false };
}

function dictadoParaFoto(foto) {
  if (VOZ.dictado?.sesionId === foto.sesionId && VOZ.dictado.x.chatId === foto.destino.chatId) return VOZ.dictado;
  const x = pestanaConChatId(foto.destino.chatId);
  if (!x?.ui?.texto) return null;
  const cursor = pref('vozDictado', {})[x.chatId];
  return nuevaAnclaDictado(x, foto.sesionId, cursor?.sesionId === foto.sesionId ? cursor : null);
}

function proyectarFotoDictado(foto) {
  const d = dictadoParaFoto(foto);
  if (!d) return;
  if (vozActiva(foto) || d === VOZ.dictado) VOZ.dictado = d;
  const hastaLaFoto = VOZ.pendientes.filter((ev) => ev.tipo === 'tramo' && ev.seq <= foto.seq && mismaSesionVoz(foto, ev));
  for (const ev of [...(foto.finales || []), ...hastaLaFoto].sort((a, b) => a.seq - b.seq)) {
    if (mismaSesionVoz(foto, ev)) aplicarTramoDictado(d, ev);
  }
  for (const [id, tramo] of d.tramos) if (!tramo.final) d.tramos.delete(id);
  if (VOZ_TERMINAL.has(foto.estado)) sellarDictado(d, foto.seq);
  else for (const ev of foto.provisionales || []) aplicarTramoDictado(d, ev);
}

function actualizarEdicionDictado(x) {
  const d = VOZ.abriendoDictado?.x === x ? VOZ.abriendoDictado : VOZ.dictado;
  if (!d || d.x !== x || d.sellado) return;
  const texto = x.ui.texto.value, previo = d.anterior;
  if (previo === texto) return;
  let a = 0, b = previo.length, c = texto.length;
  while (a < b && a < c && previo[a] === texto[a]) a++;
  while (b > a && c > a && previo[b - 1] === texto[c - 1]) { b--; c--; }
  const mover = (p) => p < a ? p : p >= b ? p + c - b : c;
  const insercionEnElAncla = a === b && a === d.inicio && d.inicio === d.fin &&
    [...d.tramos.values()].some((t) => !t.final);
  if ((a < d.fin && b > d.inicio) || insercionEnElAncla) {
    d.inicio = d.fin = c;
    d.provisionalOculto = true;
  } else {
    d.inicio = mover(d.inicio);
    d.fin = mover(d.fin);
  }
  for (const tramo of d.tramos.values()) {
    if (tramo.final) { tramo.inicio = mover(tramo.inicio); tramo.fin = mover(tramo.fin); }
  }
  d.anterior = texto;
  d.ediciones++;
  if (d.sesionId) guardarCursorDictado(d);
  repintarVoz({ tipo: 'dictado', chatId: x.chatId });
}

function aplicarTramoDictado(d, ev) {
  if (!d || d.sellado || ev.orden <= d.ordenSellado || (ev.final && ev.seq <= d.secuenciaFinal)) return;
  const anterior = d.tramos.get(ev.tramoId);
  if (anterior?.final || (anterior && anterior.revision >= ev.revision)) return;
  if (!ev.final) { d.tramos.set(ev.tramoId, ev); return; }
  const x = d.x;
  actualizarEdicionDictado(x);
  const t = x.ui.texto, texto = t.value;
  const finales = finalesDictado(d);
  const { inicio, siguiente } = posicionTramoDictado(d, finales, ev.orden);
  const fin = finales.length ? inicio : d.fin;
  const fragmento = ev.texto || '';
  const izq = fragmento && inicio > 0 && !/\s/.test(texto[inicio - 1]) && !/^\s/.test(fragmento) ? ' ' : '';
  const der = fragmento && fin < texto.length && !/\s/.test(texto[fin]) && !/\s$/.test(fragmento) ? ' ' : '';
  const insercion = izq + fragmento + der;
  const limite = inicio + insercion.length;
  if (fragmento) {
    const delta = limite - fin;
    const moverSeleccion = (p) => p < inicio ? p : p >= fin ? p + delta : limite;
    const sel = [moverSeleccion(t.selectionStart ?? fin), moverSeleccion(t.selectionEnd ?? fin)];
    const scroll = t.scrollTop;
    t.value = texto.slice(0, inicio) + insercion + texto.slice(fin);
    t.setSelectionRange?.(...sel);
    t.scrollTop = scroll;
    for (const tramo of finales) {
      if (tramo.orden > ev.orden) { tramo.inicio += delta; tramo.fin += delta; }
    }
    d.inicio = d.fin = siguiente ? d.fin + delta : limite;
  }
  d.tramos.set(ev.tramoId, { tramoId: ev.tramoId, orden: ev.orden, final: true, inicio, fin: limite });
  const primerAbierto = [...d.tramos.values()].reduce((orden, t) => t.final ? orden : Math.min(orden, t.orden), Infinity);
  const anteriorAlAbierto = [...d.tramos.values()].filter((t) => t.final && t.orden < primerAbierto).sort(ordenVoz).at(-1);
  if (anteriorAlAbierto) {
    d.ordenSellado = Math.max(d.ordenSellado, anteriorAlAbierto.orden - 1);
    for (const [id, t] of d.tramos) if (t.final && t.orden <= d.ordenSellado) d.tramos.delete(id);
  }
  d.anterior = t.value;
  d.secuenciaFinal = ev.seq;
  d.provisionalOculto = false;
  guardarBorrador(x);
  d.revisionesVoz++;
  ajustarTexto(x);
  persistirDictado(d);
}

const finalesDictado = (d) => [...d.tramos.values()].filter((tramo) => tramo.final).sort(ordenVoz);

function posicionTramoDictado(d, finales, orden) {
  const previo = finales.findLast((tramo) => tramo.orden < orden);
  const siguiente = finales.find((tramo) => tramo.orden > orden);
  return { inicio: siguiente?.inicio ?? previo?.fin ?? d.inicio, siguiente };
}

function guardarCursorDictado(d) {
  const x = d.x;
  const cursor = { sesionId: d.sesionId, seq: d.secuenciaFinal, inicio: d.inicio, fin: d.fin,
    sellado: d.sellado, ordenSellado: d.ordenSellado, marcas: [...d.tramos.values()].filter((t) => t.final).map((t) => ({ ...t })) };
  E.datos.vozDictado = { ...E.datos.vozDictado, [x.chatId]: cursor };
}

function persistirDictado(d) {
  const x = d.x;
  guardarCursorDictado(d);
  volcarBorradorAhora(x);
  const escritura = guardar(true, { confirmar: true }).then(() => true, () => {
    if (d.guardado !== escritura) return false;
    x._errorDictado = { texto: 'No se pudo guardar el dictado. El texto sigue disponible en el redactor.' };
    repintarVoz({ tipo: 'dictado', chatId: x.chatId });
    return false;
  });
  d.guardado = escritura;
}

function sellarDictado(d, seq) {
  if (!d || d.sellado) return;
  d.sellado = true;
  d.secuenciaFinal = Math.max(d.secuenciaFinal, seq);
  d.tramos.clear();
  persistirDictado(d);
}

function iniciarDictado(x) {
  if (!x?.chatId || x.esSalaInvitado || x.esSalaHost || x.ui.texto.readOnly || VOZ.apertura) return;
  if (vozActiva() && mismoDestinoVoz(VOZ.sesion.destino, { tipo: 'dictado', chatId: x.chatId })) return detenerDictado(x);
  const d = nuevaAnclaDictado(x, null);
  VOZ.apertura = true;
  VOZ.abriendoDictado = d;
  x._errorDictado = null;
  pintarDictado(x);
  d.apertura = abrirDictado(d);
  return d.apertura;
}

async function abrirDictado(d) {
  const x = d.x, destino = { tipo: 'dictado', chatId: x.chatId };
  try {
    if (VOZ.lectura) await VOZ.lectura;
    await escucharVoz();
    const foto = await invoke('voz_iniciar', { destino, ...opcionesVoz() });
    if (!mismoDestinoVoz(destino, foto?.destino) || !foto.sesionId) return;
    repintarVoz(VOZ.sesion?.destino);
    VOZ.dictado = d;
    d.sesionId = foto.sesionId;
    VOZ.sesion = { ...foto, seq: 0, provisionales: [] };
    if (!VOZ_TERMINAL.has(foto.estado)) persistirDictado(d);
    await recuperarVoz(foto);
    await ponerseAlDiaVoz();
  } catch (e) {
    x._errorDictado = errorVoz(e);
    if (x._errorDictado.codigo === 'MICRO_OCUPADO') {
      await seguirVoz();
      const reunionId = VOZ.sesion?.destino?.reunionId;
      if (reunionId) {
        const ficha = await invoke('reunion_detalle', { reunionId }).catch(() => null);
        if (ficha?.reunionId === VOZ.sesion?.destino?.reunionId) x._errorDictado.texto =
          'El micrófono está en uso por la reunión «' + ficha.titulo + '».';
      }
    }
  } finally {
    VOZ.apertura = false;
    VOZ.abriendoDictado = null;
    pintarDictado(x);
  }
}

function detenerDictado(x, { enfocar = true } = {}) {
  const s = VOZ.sesion;
  if (!vozActiva(s) || !mismoDestinoVoz(s.destino, { tipo: 'dictado', chatId: x.chatId })) return Promise.resolve(true);
  if (VOZ.parada?.sesionId === s.sesionId) return VOZ.parada.promesa;
  const parar = { sesionId: s.sesionId };
  parar.promesa = (async () => {
    try {
      const acuse = await invoke('voz_detener', { sesionId: s.sesionId });
      if (VOZ.lectura) await VOZ.lectura;
      if (!acuse || !mismaSesionVoz(VOZ.sesion, s)) return false;
      if (vozActiva(s) || s.seq < acuse.seq) {
        await conLecturaVoz(async () => {
          const foto = await leerEstadoVoz(s.sesionId, VOZ.dictado?.secuenciaFinal ?? 0);
          if (mismaSesionVoz(s, foto)) await recuperarVoz(foto, { conFinales: true });
          await ponerseAlDiaVoz();
        });
      }
      if (!mismaSesionVoz(VOZ.sesion, s) || vozActiva() || VOZ.sesion.seq < acuse.seq) return false;
      const guardado = await VOZ.dictado?.guardado;
      if (enfocar && E.vista.tipo === 'hilos' && hiloActual() === x) x.ui.texto.focus();
      return guardado !== false;
    } catch (e) {
      x._errorDictado = errorVoz(e);
      return false;
    } finally {
      if (VOZ.parada === parar) VOZ.parada = null;
      pintarDictado(x);
    }
  })();
  VOZ.parada = parar;
  pintarDictado(x);
  return parar.promesa;
}

const hayDictadoParaEnviar = (x) => VOZ.abriendoDictado?.x === x ||
  (vozActiva() && mismoDestinoVoz(VOZ.sesion.destino, { tipo: 'dictado', chatId: x.chatId }));

async function prepararEnvioConDictado(x) {
  const d = VOZ.abriendoDictado?.x === x ? VOZ.abriendoDictado : VOZ.dictado;
  if (!d || d.x !== x || x._envioDrenandoVoz) return false;
  actualizarEdicionDictado(x);
  const ediciones = d.ediciones, revision = (x._revisionRedactor || 0) - d.revisionesVoz;
  x._envioDrenandoVoz = true;
  try {
    if (d.apertura) await d.apertura;
    if (!(await detenerDictado(x, { enfocar: false }))) return false;
    return E.hilos.get(x.id) === x && x.ui.texto.value === d.anterior && d.ediciones === ediciones &&
      (x._revisionRedactor || 0) - d.revisionesVoz === revision;
  } finally {
    x._envioDrenandoVoz = false;
  }
}

function pintarTextoVoz(nodo, texto, menciones = []) {
  let desde = 0;
  for (const { inicio, fin } of menciones) {
    if (!Number.isSafeInteger(inicio) || !Number.isSafeInteger(fin) || inicio < desde || fin <= inicio || fin > texto.length) continue;
    if (inicio > desde) nodo.append(document.createTextNode(texto.slice(desde, inicio)));
    const fuerte = document.createElement('strong');
    fuerte.textContent = texto.slice(inicio, fin);
    nodo.append(fuerte);
    desde = fin;
  }
  if (desde < texto.length) nodo.append(document.createTextNode(texto.slice(desde)));
}

function conectarDictado(x) {
  const b = x.ui.microfono;
  b.innerHTML = IC.microfono;
  b.hidden = x.esSalaInvitado || x.esSalaHost;
  b.onclick = () => iniciarDictado(x);
  x.ui.volverVoz.onclick = () => volverACapturaVoz();
  x.ui.q5Voz.onclick = () => { fijarPref('motorVoz', 'q5'); iniciarDictado(x); };
  x.ui.texto.addEventListener('scroll', () => repintarVoz({ tipo: 'dictado', chatId: x.chatId }), { passive: true });
  pintarDictado(x);
}

function restaurarDictadoEnPane(x) {
  const d = VOZ.dictado;
  if (d && d.x !== x && d.x.chatId === x.chatId && !d.sellado) {
    d.x = x;
    actualizarEdicionDictado(x);
    pintarDictado(x);
  } else if (VOZ.escucha && !VOZ.lectura && pref('vozDictado', {})[x.chatId]?.sellado === false && d?.x !== x) {
    void seguirVoz();
  }
}

function volverACapturaVoz() {
  const destino = VOZ.sesion?.destino;
  if (destino?.tipo === 'reunion') return irA('reuniones', { reunionId: destino.reunionId });
  const x = destino?.tipo === 'dictado' && pestanaConChatId(destino.chatId);
  if (x) mostrarHilo(x.id);
}

function pintarDictado(x) {
  const u = x.ui;
  if (!u?.microfono) return;
  const d = VOZ.dictado, s = VOZ.sesion;
  const propio = mismoDestinoVoz(s?.destino, { tipo: 'dictado', chatId: x.chatId });
  const preparando = VOZ.abriendoDictado?.x === x;
  const activo = propio && vozActiva(s);
  const parando = activo && VOZ.parada?.sesionId === s.sesionId;
  const error = x._errorDictado;
  const motivo = propio && s.motivo && errorVoz({ codigo: s.motivo }).texto;
  const titulo = activo ? 'Parar dictado' : 'Dictar mensaje';
  u.microfono.hidden = x.esSalaInvitado || x.esSalaHost;
  const estado = preparando ? 'preparando' : parando ? 'cerrando' : activo ? s.estado : 'libre';
  u.microfono.title = [titulo, VOZ_ESTADOS[estado], activo && (s.motor === 'q5' ? 'Whisper local' : 'Apple'), '⌥Espacio', error?.texto].filter(Boolean).join(' · ');
  u.microfono.dataset.voz = error ? 'error' : estado;
  u.microfono.style?.setProperty('--voz-anillo', String(1.08 + Math.min(1, s?.nivel || 0) * .16));
  if (u.medidorVoz) {
    u.medidorVoz.hidden = !activo;
    u.medidorVoz.dataset.voz = activo ? s.estado : 'libre';
    [...u.medidorVoz.children].forEach((barra, i) => {
      barra.style.setProperty('--voz-nivel', String(Math.max(.12, Math.min(1, (s?.nivel || 0) * (2.1 - Math.abs(i - 2) * .36)))));
    });
  }
  u.microfono.setAttribute('aria-label', titulo);
  u.microfono.setAttribute('aria-pressed', String(activo));
  u.microfono.disabled = preparando || parando || u.texto.readOnly;
  if (u.enviar) {
    if (!ocupado(x)) u.enviar.disabled = !u.texto.value.trim() && !x.adjuntos.length && !activo && !preparando;
    pintarBotonEnviar(x);
  }
  u.audioEstado.textContent = error?.texto || (propio && !activo ? motivo : '') || '';
  const accion = error?.accion;
  u.volverVoz.hidden = !accion || accion.tipo === 'q5';
  if (accion) {
    u.volverVoz.textContent = accion.texto;
    u.volverVoz.onclick = () => ejecutarAccionVoz(accion.tipo, () => iniciarDictado(x));
  }
  u.q5Voz.hidden = error?.codigo !== 'MODELO_AUSENTE';
  const provisionales = activo && d?.x === x && !d.provisionalOculto ?
    [...d.tramos.values()].filter((t) => !t.final && t.texto).sort(ordenVoz) : [];
  u.provisionalVoz.hidden = !provisionales.length;
  if (u.texto.dataset) u.texto.dataset.vozProvisional = String(!!provisionales.length);
  if (!provisionales.length) { u.provisionalVoz.replaceChildren(); return; }
  const nodos = [], finales = finalesDictado(d);
  let desde = 0;
  for (const [i, tramo] of provisionales.entries()) {
    const { inicio } = posicionTramoDictado(d, finales, tramo.orden);
    const antes = document.createElement('span');
    antes.className = 'voz-prefijo-insercion';
    antes.textContent = u.texto.value.slice(desde, inicio);
    if (inicio > desde) nodos.push(antes);
    else if (i) nodos.push(document.createTextNode(' '));
    const texto = document.createElement('span');
    texto.className = 'voz-texto-insercion';
    texto.textContent = tramo.texto;
    nodos.push(texto);
    desde = inicio;
  }
  u.provisionalVoz.replaceChildren(...nodos);
  u.provisionalVoz.scrollTop = u.texto.scrollTop;
}
