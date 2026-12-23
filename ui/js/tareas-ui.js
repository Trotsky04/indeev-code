/* Centro de tareas. */

'use strict';

const TAREAS = {
  instancia: null,
  seq: 0,
  porId: new Map(),
  hilos: new Map(),
  flujos: new Map(),
  presion: { activa: false, seq: 0 },
  reloj: 0,
  pidiendo: null,
  lista: false,
};

const ESPERA_TAREAS_MS = 5000;
const MAX_NOTAS_VISIBLES = 4;
const tareaViva = (t) => ['pendiente', 'en_curso', 'reintentable'].includes(t.estado);

const conversacionDe = (x) => x.conv || x.convRust || null;

function chatDeTarea(hiloId, convId) {
  if (!convId) return null;
  const x = pestanaDeMotor(hiloId);
  return x && (x._sesionMotorAlojado?.convId ?? conversacionDe(x)) === convId ? x
    : [...E.hilos.values()].find((o) => conversacionDe(o) === convId) || null;
}

function hiloDeTarea(t) {
  const chatId = t.recuperacion?.chatId || t.chatId;
  if (chatId) {
    return [...E.hilos.values()].find((x) => x.chatId === chatId && conversacionDe(x) === t.convId) || null;
  }
  if (t.retencionLegada || t.sinPropietario) return null;
  const pedido = TAREAS.flujos.get(t.tarea);
  if (pedido) return E.hilos.get(pedido.hilo) || null;
  const x = chatDeTarea(t.hiloId, t.convId);
  if (x || t.clase !== 'rama') return x;
  const rama = TAREAS.hilos.get(String(t.hiloId));
  const principal = t.convId && rama?.convId === t.convId ? rama.principalId : null;
  return principal ? chatDeTarea(principal, TAREAS.hilos.get(String(principal))?.convId) : null;
}

const tareasDe = (x) => [...TAREAS.porId.values()].filter((t) => hiloDeTarea(t) === x);

function aplicarTarea(t) {
  const antes = TAREAS.porId.get(t.tarea);
  if (antes && !(t.rev > antes.rev)) return;
  const nueva = { ...t };
  delete nueva.instancia;
  TAREAS.porId.set(t.tarea, nueva);
  alCambiarTarea(nueva, antes);
}

function olvidarTarea(id) {
  const t = TAREAS.porId.get(id);
  TAREAS.porId.delete(id);
  if (t) alCambiarTarea({ ...t, estado: 'olvidada' }, t);
}

function aplicarFotoDeTareas(f) {
  const instancia = f.instancia || f.diario?.instancia || TAREAS.instancia;
  const hastaSeq = Number(f.hastaSeq ?? f.diario?.hastaSeq) || 0;
  if (TAREAS.instancia && instancia !== TAREAS.instancia) {
    for (const id of [...TAREAS.porId.keys()]) olvidarTarea(id);
    TAREAS.seq = 0;
    TAREAS.presion = { activa: false, seq: 0 };
  }
  TAREAS.instancia = instancia;
  const traidas = [...(f.tareas || []), ...(f.notas || [])];
  for (const t of traidas) aplicarTarea(t);
  if (f.fotoCompleta) {
    const ids = new Set(traidas.map((t) => t.tarea));
    for (const t of [...TAREAS.porId.values()]) if (!ids.has(t.tarea) && t.seq <= hastaSeq) olvidarTarea(t.tarea);
  }
  TAREAS.seq = Math.max(TAREAS.seq, hastaSeq);
  aplicarPresionDiario(f.presion);
  programarReconciliacion();
}

function hidratarTareas(h) {
  const alojados = new Set((h.motoresAlojados || []).filter((m) => m.convId !== undefined).map((m) => String(m.hiloId)));
  cargarTurnosMotor(alojados);
  if (!h.diario?.instancia) return;
  for (const m of h.hilos || []) TAREAS.hilos.set(String(m.hiloId), { convId: m.convId, principalId: m.principalId });
  aplicarFotoDeTareas({ diario: h.diario, tareas: h.tareas, notas: h.notas, presion: h.presion, fotoCompleta: true });

  for (const f of TAREAS.flujos.values()) {
    const x = !f.cerrado && E.hilos.get(f.hilo);
    if (x && !ocupado(x)) mostrarEnEspera(x);
  }
  repintarAvisosDeTareas();
}

function reconciliarTareas() {
  if (!daemonPropietario()) return Promise.resolve();

  TAREAS.pidiendo ||= invoke('tareas_desde', { instancia: TAREAS.instancia || '', seq: TAREAS.seq })
    .then((r) => { if (r?.ok) aplicarFotoDeTareas(r); return r?.ok === true; })
    .catch((e) => { console.warn('tareas del daemon:', e); return false; })
    .finally(() => { TAREAS.pidiendo = null; });
  return TAREAS.pidiendo;
}

async function reconciliarTareasAlDia() {
  await TAREAS.pidiendo;
  return reconciliarTareas();
}

const hayTrabajoALaVista = () => document.hidden !== true
  && ([...TAREAS.porId.values()].some((t) => tareaViva(t) && hiloDeTarea(t))
    || [...TAREAS.flujos.values()].some((f) => !f.cerrado));

function programarReconciliacion() {
  if (TAREAS.reloj || !daemonPropietario() || !hayTrabajoALaVista()) return;
  TAREAS.reloj = setTimeout(async () => {
    TAREAS.reloj = 0;
    await reconciliarTareas();
    programarReconciliacion();
  }, ESPERA_TAREAS_MS);
}

function alCambiarTarea(t, antes) {
  const x = hiloDeTarea(t) || [...E.hilos.values()].find((o) => o.turnoMotor === t.tarea);
  if (t.clase === 'flujo') {
    if (tareaViva(t) && x) seguirFlujo(x, t.tarea);
    else if (!tareaViva(t)) cerrarFlujo(t);
  }

  if (antes && tareaViva(antes) && !tareaViva(t) && ['mensaje', 'turno'].includes(t.clase)) {
    const v = vinculoAlojado(t.hiloId);
    if (v?.chatId && v.x.esNodoFlujo && v.chatId === v.x.chatId && v.gen === v.x.gen
      && v.x.estado === 'trabajando' && !v.x._enviosEnCurso?.size) {
      void sincronizarMotorAlojado(v.x, { releer: true });
    }
  }
  if (!x) return;

  if (t.clase === 'turno' && antes && tareaViva(antes) && ['error_motor', 'cuota'].includes(t.motivo)) t.dichoEnVivo = true;

  if (t.clase === 'turno' && t.motivo === 'forzada' && antes && tareaViva(antes) && ocupado(x)) {
    quitarPensando(x);
    x.estado = 'inactivo';
    agregar(x, { rol: 'sistema', efimero: true, texto: 'El motor no confirmó «Detener»: se cerró su proceso. Escribe de nuevo para reanudar la sesión.' });
    pintarEstado(x); pintarTiras(); pintarLateral();
  }
  pintarAvisoOrquestacion(x);
}

const turnoDeEsteChat = (aviso, x) => (aviso?.turnoId && (aviso.convId || null) === conversacionDe(x) ? aviso.turnoId : null);

async function recuperarTurnoMotor(x) {
  const lectura = {};
  x._lecturaTurnoLocal = lectura;
  const antes = x.turnoMotor;
  const r = await invoke('turno_motor_actual', { hiloId: hiloIdDeMotor(x) }).catch(() => null);
  if (x._lecturaTurnoLocal !== lectura) return;
  x._lecturaTurnoLocal = null;
  const id = turnoDeEsteChat(r, x);
  if (id && x.turnoMotor === antes) x.turnoMotor = id;
  x.turnoPorCargar = false;
}

async function cargarTurnosMotor(alojados = new Set()) {
  await Promise.all([...E.hilos.values()].map(async (x) => {
    if (alojados.has(hiloIdDeMotor(x)) || x._sesionMotorAlojado) return;
    x.turnoPorCargar ??= true;
    await recuperarTurnoMotor(x);
  }));
  TAREAS.lista = true;
  for (const x of E.hilos.values()) if (x.ui?.enviar) pintarBotonEnviar(x);
  repintarAvisosDeTareas();
}

const puedeDetener = (x) => TAREAS.lista && !x.turnoPorCargar;

function turnoDelMotor(x) {
  const t = x.turnoMotor && TAREAS.porId.get(x.turnoMotor);
  return x.turnoMotor && (!t || tareaViva(t)) ? x.turnoMotor : null;
}

function objetivosAlPulsar(x) {
  const mias = tareasDe(x);
  return {
    turno: x._sesionMotorAlojado ? x.turnoMotor : turnoDelMotor(x) || mias.find((t) => t.clase === 'turno' && ['en_curso', 'reintentable'].includes(t.estado))?.tarea,
    flujo: mias.reverse().find((t) => t.clase === 'flujo' && t.estado === 'en_curso')?.tarea

      || [...TAREAS.flujos].reverse().find(([id, f]) => f.hilo === x.id && !f.cerrado && !TAREAS.porId.has(id))?.[0],
  };
}

async function consultarObjetivo(id) {
  let compactado = false;
  const detalle = await invoke('tarea_detalle', { tareaId: id }).catch((e) => {
    compactado = String(e).includes('Tarea desconocida');
    return null;
  });
  if (compactado) {
    olvidarTarea(id);
    return null;
  }
  if (detalle?.tarea?.tarea === id) aplicarTarea(detalle.tarea);
  const t = TAREAS.porId.get(id);
  return t && (tareaViva(t) ? t : null);
}

const flujoPendienteDe = (x) => [...TAREAS.flujos.values()].some((f) => f.hilo === x.id && !f.cerrado);

async function detenerEnNucleo(x) {
  const vinculo = x._sesionMotorAlojado;
  if (!puedeDetener(x)) {
    if (vinculo && !x._sincronizarAlojado) sincronizarMotorAlojado(x);
    tostada('Aún se está cargando el estado del núcleo: no se detuvo nada. Vuelve a pulsar «Detener» en un momento.', 3500);
    return;
  }
  const { turno, flujo: flujoVisible } = objetivosAlPulsar(x);
  const flujo = !vinculo || x.turnoMotor === null ? flujoVisible : null;
  if (!turno && !flujo) {
    if (vinculo && ocupado(x) && x.turnoMotor === undefined) await sincronizarMotorAlojado(x);
    else await cancelarConsultasDaemon(x);
    tostada('No se detuvo ningún turno: la ventana no sabe cuál está en curso en este chat. Si sigue trabajando, vuelve a pulsar «Detener».', 4500);
    await reconciliarTareasAlDia();
    return;
  }
  let t = turno ? await consultarObjetivo(turno) : null;

  if (t === null && flujo) t = await consultarObjetivo(flujo);
  if (vinculo && (vinculoAlojado(vinculo.hiloId) !== vinculo
    || (turno && t && (t.tarea !== turno || t.clase !== 'turno' || String(t.hiloId) !== vinculo.hiloId)))) return;
  if (!t) {
    tostada(t === null ? 'Ya había terminado: no se detuvo nada' : 'No se pudo consultar ese turno: no se detuvo nada', 3000);
    await reconciliarTareasAlDia();
    return;
  }
  if (t.cancelando) {
    tostada('Ya se está deteniendo: falta que el motor lo confirme', 2600);
    return;
  }
  const objetivo = { clase: t.clase, id: t.tarea, rev: t.rev };

  if (objetivo.clase === 'turno') x.interrumpido = true;
  try {
    const r = await invoke('hilo_detener', { hiloId: turno && vinculo ? hiloIdDeMotor(x) : String(t.hiloId), objetivo });
    if (r?.resultado === 'ya_terminada') {
      x.interrumpido = false;
      tostada('Ya había terminado: no se detuvo nada', 2600);
    } else if (r?.resultado === 'cancelando' && TAREAS.porId.get(t.tarea) === t) {
      t.cancelando = true;
    }
  } catch (e) {
    x.interrumpido = false;
    tostada(String(e).includes('CONFLICTO_REV')
      ? 'El trabajo cambió mientras pulsabas «Detener». Vuelve a pulsarlo si sigue en curso.'
      : `No se pudo detener: ${e?.message || e}`, 4000);
  }
  pintarAvisoOrquestacion(x);
  await reconciliarTareasAlDia();
  await refrescarCola(x);
}

const detenerSubagente = (x, taskId) => invoke('hilo_detener_tarea', { hilo: hiloIdDeMotor(x), taskId });

function turnoSinCuota(x) {
  const todas = [...TAREAS.porId.values()];
  const suyas = todas.filter((t) => t.tarea === x.turnoMotor || hiloDeTarea(t) === x);

  const porHacer = todas.some((t) => ['turno', 'modelo'].includes(t.clase) && tareaViva(t)
    && (suyas.includes(t) || String(t.hiloId) === hiloIdDeMotor(x)));
  const ultimo = suyas.filter((t) => t.clase === 'turno').sort((a, b) => b.seq - a.seq)[0];
  return !porHacer && ultimo?.estado === 'fallida' && ultimo.motivo === 'cuota' ? ultimo : null;
}

async function cancelarModeloDeTarea(tareaId, x) {
  try {
    const r = await invoke('modelo_cancelar', { tareaId, hiloId: hiloIdDeMotor(x) });
    if (r?.resultado === 'ya_aplicado') tostada('El cambio de modelo ya se había enviado: no se canceló', 3200);
  } catch (e) {
    tostada(`No se pudo cancelar el cambio de modelo: ${e?.message || e}`, 4000);
  }
  await reconciliarTareasAlDia();
}

async function preguntarAlFlujoPorTareas(x, flujo, mensaje) {
  try {
    if (!esHiloInternoDeFlujo(x)) await registrarConversacion(x, { forzar: true, volcar: true })?.catch(() => {});
    await asegurarHiloEnNucleo(x);
    const r = await invoke('flujo_consultar_desde_chat', { hiloId: hiloIdDeMotor(x), flujo, mensaje });
    if (!r?.tareaId) throw new Error(r?.error || 'El núcleo no abrió la consulta al flujo');
    seguirFlujo(x, r.tareaId);
    const t = TAREAS.porId.get(r.tareaId);
    if (t && !tareaViva(t)) await cerrarFlujo(t);
    else programarReconciliacion();
  } catch (e) {
    soltarEsperaDelFlujo(x);
    agregar(x, { rol: 'sistema', efimero: true, mal: true, texto: String(e?.message || e) });
    abajo(x, true);
  }
}

function seguirFlujo(x, id) {
  if (TAREAS.flujos.has(id)) return;
  TAREAS.flujos.set(id, { hilo: x.id, cerrado: false });
  mostrarEnEspera(x);
}

function mostrarEnEspera(x) {
  x.estado = 'trabajando';
  asegurarPensando(x);
  pintarEstado(x); pintarTiras(); pintarLateral();
}

function soltarEsperaDelFlujo(x) {
  if (flujoPendienteDe(x) || tareasDe(x).some((t) => t.clase === 'turno' && t.estado === 'en_curso')) return;
  quitarPensando(x);
  x.estado = x.sessionId ? 'activo' : 'inactivo';
  pintarEstado(x); pintarTiras(); pintarLateral();
}

async function cerrarFlujo(t) {
  const f = TAREAS.flujos.get(t.tarea);
  if (!f || f.cerrado) return;
  f.cerrado = true;
  const x = E.hilos.get(f.hilo);
  if (!x) return;
  const detalle = ['terminada', 'fallida'].includes(t.estado)
    ? await invoke('tarea_detalle', { tareaId: t.tarea }).catch(() => null)
    : null;
  soltarEsperaDelFlujo(x);
  if (x.mensajes.some((m) => m.tareaId === t.tarea)) return;
  const r = detalle?.carga?.resultado;
  const slug = r?.flujo?.slug || detalle?.carga?.flujo || '';
  const decir = (texto, mal) => agregar(x, { rol: 'sistema', efimero: true, mal, tareaId: t.tarea, texto });
  if (t.estado === 'terminada' && r) {
    agregar(x, {
      rol: 'asistente', efimero: true, tareaId: t.tarea, prov: x.proveedor,
      texto: `**[Flujo experto · ${r.flujo?.nombre || slug} (@${slug})]**\n\n${r.respuesta || '(sin respuesta)'}`,
    });
    if (r.duracionMs) {
      const t2 = r.duracionMs < 60000 ? `${(r.duracionMs / 1000).toFixed(1)} s` : `${Math.round(r.duracionMs / 60000)} min`;
      agregar(x, { rol: 'pie', efimero: true, texto: `${t2} · flujo @${slug} (${(r.rolesConsultados || []).join(', ')})` });
    }
  } else if (t.estado === 'terminada') {
    decir('El flujo terminó, pero su respuesta no se pudo leer ahora.', true);
  } else if (t.estado === 'olvidada') {
    decir('El núcleo ya no tiene esta consulta al flujo, así que no hay respuesta que esperar.', true);
  } else if (t.estado === 'cancelada') {
    decir('Consulta al flujo experto detenida.');
  } else if (t.estado === 'expirada') {
    decir('La consulta al flujo experto venció sin respuesta.', true);
  } else {
    decir(`El flujo no pudo completar la consulta: ${r?.error || r?.respuesta || MOTIVOS_TAREA[t.motivo] || 'sin detalle'}`, true);
  }
  abajo(x, true);
}

const CLASES_TAREA = {
  turno: 'Turno', flujo: 'Consulta a un flujo', consulta: 'Consulta entre chats', rama: 'Rama',
  modelo: 'Cambio de modelo', permiso: 'Permiso', mensaje: 'Mensaje en cola',
};

const MOTIVOS_TAREA = {
  incierto: 'no se sabe si el motor llegó a ejecutarlo; revísalo antes de repetirlo',
  reinicio: 'se interrumpió al reiniciarse el núcleo',
  vencida: 'venció sin completarse',
  no_incorporada: 'su resultado no llegó a la conversación',
  rechazada: 'ya no era válido y no se envió',
  traspasada: 'se canceló al cambiar de almacén',
  hermetico: 'se canceló por el Cierre Hermético',
  error_motor: 'el motor devolvió un error',
  cuota: 'se agotó la cuota',
};

const notasOcultas = () => pref('tareasOcultas', []);

function ocultarNota(...ids) {
  fijarPref('tareasOcultas', [...notasOcultas(), ...ids].slice(-200));
  repintarAvisosDeTareas();
}

function textoDeNota(t) {
  if (t.clase === 'consulta' && t.estado === 'fallida' && t.detalle) {
    return `Consulta entre chats · ${t.detalle}`;
  }
  if (t.clase === 'rama' && t.estado === 'fallida') {
    return `La rama no arrancó: ${t.detalle || 'el motor falló al iniciarla'}`;
  }
  if (t.clase === 'flujo' && t.estado === 'fallida') {
    return `El flujo experto no pudo completar la consulta: ${t.detalle || MOTIVOS_TAREA[t.motivo] || 'sin detalle'}`;
  }
  if (tareaViva(t) || t.estado === 'traspasada' || !MOTIVOS_TAREA[t.motivo]) return null;
  return `${CLASES_TAREA[t.clase] || 'Tarea'}: ${MOTIVOS_TAREA[t.motivo]}`;
}

const DETALLE_DE_CARGA = {
  consulta: (c) => {
    const { rol, proveedor } = c?.destinoConsulta || {};

    const causa = c?.resultado?.error;
    if (!rol || !proveedor) return causa;
    return [rol, PROV[proveedor]?.nombre || proveedor, causa || 'La consulta no se completó'].join(' · ');
  },
  rama: (c) => c?.resultado?.error || c?.error,
  flujo: (c) => c?.resultado?.error || c?.resultado?.respuesta,
  modelo: (c) => c?.spec?.modelo,
};

function pedirDetalle(t) {
  if (!DETALLE_DE_CARGA[t.clase] || t.detalle !== undefined) return;
  t.detalle = null;
  invoke('tarea_detalle', { tareaId: t.tarea }).then((d) => {
    t.detalle = DETALLE_DE_CARGA[t.clase](d?.carga) || null;
    if (t.detalle) repintarAvisosDeTareas();
  }).catch(() => {});
}

const PASOS_RECUPERACION = {
  reserva: 'El turno quedó reservado antes del envío.',
  envio_incierto: 'Falta confirmar si el motor recibió el envío.',
  envio_recibido: 'El motor recibió el envío y falta confirmar su ejecución.',
  envio_confirmado: 'El envío se confirmó y falta el cierre del turno.',
  texto_confirmado: 'Hay texto confirmado y falta el cierre del turno.',
  herramientas_confirmadas: 'Hay resultados de herramientas confirmados.',
  herramienta_incierta: 'Quedó una herramienta sin confirmar.',
};

function permiteContinuar(t, tareas) {
  return t.recuperacion.puedeContinuar !== false
    && !tareas.some((otra) => otra.clase === 'turno' && otra.estado === 'terminada'
      && otra.chatId === t.recuperacion.chatId && Number(otra.seq) > Number(t.seq));
}

function filasDeTareas(x) {
  const fila = (icono, texto, extra = '') => `<div class="aviso-orq-fila">${icono}<span>${esc(texto)}</span>${extra}</div>`;
  const filas = [];
  if (TAREAS.presion.activa) filas.push(fila(IC.alerta, 'El diario del núcleo está lleno: no acepta trabajo nuevo hasta liberar espacio.'));
  const mias = tareasDe(x);
  for (const t of mias.filter((t) => t.recuperacion)) {
    const continuar = permiteContinuar(t, mias);
    const paso = PASOS_RECUPERACION[t.recuperacion.paso] || 'Turno interrumpido.';
    const texto = continuar ? paso : `${paso} Este chat ya completó un turno posterior.`;
    const boton = (decision, etiqueta) => `<button type="button" class="boton" data-recuperacion="${esc(t.tarea)}" data-decision="${decision}">${etiqueta}</button>`;
    filas.push(fila(IC.alerta, texto, `${continuar ? boton('continuar', 'Continuar') : ''}${boton('cancelar', 'Cancelar')}`));
  }
  const ocultas = new Set(notasOcultas());
  const sinCuota = turnoSinCuota(x);
  if (sinCuota && !ocultas.has(sinCuota.tarea)) {
    const pausa = sinCuota.cuota;
    const hasta = Number.isSafeInteger(pausa?.hastaMs) ? pausa.hastaMs : 0;
    const hora = hasta > Date.now() && hasta <= 8640000000000000 ? new Date(hasta).toLocaleString() : '';
    const previsto = pausa?.estado === 'pausa' && hora;
    const texto = pausa?.estado === 'revisar' ? 'Entrega sin confirmar. Revisa el historial antes de volver a enviar.'
      : pausa?.estado === 'seleccion' ? 'Cuota agotada. Revisa el cambio de proveedor antes de continuar.'
      : pausa?.estado === 'vence' && hora ? 'El turno vence antes del restablecimiento de la cuota. Sin reenvío automático.'
      : previsto ? 'Cuota agotada. Restablecimiento previsto el ' + hora + '. Sin reenvío automático.'
      : pausa?.estado === 'pausa' || pausa?.estado === 'vence'
        ? (hasta && pausa.estado === 'pausa' ? 'Ya pasó la hora prevista. ' : 'Cuota agotada. ') + 'Verifica la disponibilidad del proveedor. Sin reenvío automático.'
        : 'Turno: se agotó la cuota y no se reintentará solo. Cambia de proveedor y reenvía tu mensaje.';
    const cuenta = previsto ? '<small data-cuota-hasta="' + hasta + '"></small>' : '';
    filas.push(fila(IC.alerta, texto, cuenta +
      `<button type="button" class="boton" data-tarea-ocultar="${esc(sinCuota.tarea)}">Ocultar</button>`));
  }
  for (const t of mias.filter(tareaViva)) {
    if (t.cancelando) filas.push(fila(IC.reloj, `Cancelando ${t.clase === 'flujo' ? 'la consulta al flujo' : 'el turno'}: falta que el motor lo confirme`));
    else if (t.clase === 'flujo') filas.push(fila(IC.reloj, 'Consultando a un flujo experto'));
    else if (t.clase === 'turno' && t.estado === 'reintentable') filas.push(fila(IC.reloj, 'Cuota agotada: el turno se reintentará al cambiar de modelo'));
    else if (t.clase === 'modelo' && t.estado === 'pendiente') {
      pedirDetalle(t);
      filas.push(fila(IC.reloj, `Cambio de modelo al terminar el turno${t.detalle ? `: ${t.detalle}` : ''}`,
        `<button type="button" class="boton" data-modelo-tarea="${esc(t.tarea)}">Cancelar</button>`));
    } else if (t.clase === 'modelo') filas.push(fila(IC.reloj, 'Aplicando el cambio de modelo'));
  }

  const ultimoBien = Math.max(0, ...mias.filter((t) => t.clase === 'turno' && t.estado === 'terminada').map((t) => Number(t.seq) || 0));
  const superado = (t) => t.clase === 'turno' && t.estado === 'fallida' && (Number(t.seq) || 0) < ultimoBien;
  const notas = mias.filter((t) => !t.recuperacion && t !== sinCuota && !ocultas.has(t.tarea) && !t.dichoEnVivo && !superado(t) && !TAREAS.flujos.has(t.tarea) && textoDeNota(t))
    .slice(-MAX_NOTAS_VISIBLES);
  const grupos = new Map();
  for (const t of notas) {
    if (t.estado === 'fallida') pedirDetalle(t);
    const texto = textoDeNota(t);
    if (!grupos.has(texto)) grupos.set(texto, []);
    grupos.get(texto).push(t.tarea);
  }
  for (const [texto, ids] of grupos) {
    const uno = ids.length === 1;
    const datos = uno ? `data-tarea-ocultar="${esc(ids[0])}"` : `data-notas="${esc(JSON.stringify(ids))}"`;
    filas.push(fila(IC.alerta, uno ? texto : `${texto} (×${ids.length})`, `<button type="button" class="boton" ${datos}>Ocultar</button>`));
  }
  return filas;
}

async function resolverRecuperacionDeTarea(x, boton) {
  const turnoId = boton.dataset.recuperacion;
  const decision = boton.dataset.decision;
  const t = TAREAS.porId.get(turnoId);
  if (boton.disabled || !t?.recuperacion || hiloDeTarea(t) !== x || x._resolviendoRecuperacion) return;
  const puedeDecidir = () => decision === 'cancelar' || (decision === 'continuar' && permiteContinuar(t, tareasDe(x)));
  if (!puedeDecidir()) return;
  x._resolviendoRecuperacion = true;
  boton.disabled = true;
  const vigente = () => E.hilos.get(x.id) === x && TAREAS.porId.get(turnoId) === t && hiloDeTarea(t) === x && puedeDecidir();
  const resolver = async () => {
    const r = await invoke('recuperacion_resolver', { hiloId: hiloIdDeMotor(x),
      chatId: t.recuperacion.chatId, turnoId, decision });
    if (!r?.ok) throw new Error(r?.error || 'El núcleo no confirmó la decisión.');
  };
  try {
    await asegurarHiloEnNucleo(x);
    if (!vigente()) return;
    try { await resolver(); }
    catch (e) {
      if (decision !== 'continuar' || !String(e).includes('RECUPERACION_MOTOR') || !vigente()
        || x.proveedor !== t.recuperacion.proveedor || x.sessionId !== t.recuperacion.sesionMotor
        || x.forkPendiente || x.bifurcarDe) throw e;
      if (!(await arrancar(x, { estricto: true })) || !vigente()) return;
      await resolver();
    }
    await reconciliarTareasAlDia();
  } catch (e) {
    if (vigente()) tostada(String(e).replace(/^.*RECUPERACION_MOTOR:\s*/, ''));
  } finally {
    boton.disabled = false;
    x._resolviendoRecuperacion = false;
  }
}

function repintarAvisosDeTareas() {
  for (const x of E.hilos.values()) pintarAvisoOrquestacion(x);
}

function aplicarPresionDiario(p) {
  if (!p || !(Number(p.seq) > TAREAS.presion.seq)) return;
  TAREAS.presion = { activa: p.activa === true, seq: Number(p.seq) };
  repintarAvisosDeTareas();
}

listen('tareas_resincronizar', () => reconciliarTareasAlDia());
listen('tarea_estado', ({ payload }) => {
  if (!daemonPropietario() || !payload?.tarea) return;

  if (TAREAS.instancia && payload.instancia !== TAREAS.instancia) return reconciliarTareas();
  TAREAS.instancia ||= payload.instancia;
  aplicarTarea(payload);
  programarReconciliacion();
});
listen('diario_presion', ({ payload }) => { if (daemonPropietario()) aplicarPresionDiario(payload); });

listen('turno_motor', ({ payload }) => {
  if (!daemonPropietario()) return;
  const x = pestanaDeMotor(payload?.hiloId, payload);
  const vinculo = x?._sesionMotorAlojado;
  if (vinculo) {
    if (!payload.turnoId || (payload.convId ?? '') !== vinculo.convId) return;
    if (payload.gen == null) {
      x.turnoPorCargar = true;
      if (x.ui?.enviar) pintarBotonEnviar(x);
      return sincronizarMotorAlojado(x, { releer: true });
    }
    vinculo.avisosTurno++;
    x.turnoMotor = payload.turnoId;
    return;
  }
  const id = x && (payload.convId || DAEMON_UI.contratoVinculos === false || x._genMotorLocal === x.gen) && turnoDeEsteChat(payload, x);
  if (id) x.turnoMotor = id;
});

listen('rama_inicio_fallido', ({ payload }) => {
  if (!daemonPropietario()) return;
  const id = String(payload?.hiloId);
  const a = DAEMON_UI.arranques.get(id);
  if (a?.x.esRama && a.gen == null) DAEMON_UI.arranques.delete(id);
  tostada(`Una rama no pudo arrancar${payload?.error ? `: ${payload.error}` : ''}`, 4000);
  reconciliarTareas();
});
document.addEventListener('visibilitychange', () => {
  if (!document.hidden) reconciliarTareas().then(programarReconciliacion);
});
