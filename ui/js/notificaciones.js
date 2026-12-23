/* Notificaciones nativas. */

const NOTIF_DEF = { permisos: true, terminados: true, errores: true, sonido: true, soloSinFoco: true, umbralSeg: 20 };
const notifPref = () => ({ ...NOTIF_DEF, ...pref('notificaciones', {}) });

const N = { ultimo: new Map(), lote: [], tLote: 0, estadoSistema: null, inicioTurno: new Map() };

async function consultarPermisoNotificaciones(pedir = false) {
  try {
    const r = await invoke('notificaciones_estado', { pedir });
    N.estadoSistema = r;
    return r;
  } catch (e) {
    N.estadoSistema = { concedido: false, estado: 'error', error: String(e) };
    return N.estadoSistema;
  }
}

async function permisoNotificar() {
  if (N.estadoSistema?.concedido) return true;
  const r = await consultarPermisoNotificaciones(true);
  return !!r?.concedido;
}

function registrarInicioTurnoNotif(x) {
  if (x?.id != null) N.inicioTurno.set(x.id, Date.now());
}

const loEstaViendo = (x) => E.enfocada && !document.hidden && (
  (E.vista.tipo === 'hilos' && (E.visibles || []).includes(typeof idTabRaiz === 'function' ? idTabRaiz(x) : x.id) && (typeof hiloVisibleEnPane === 'function' ? hiloVisibleEnPane(x) : true))
  || (E.vista.tipo === 'flujos' && typeof hiloEnVisorFlujo === 'function' && hiloEnVisorFlujo()?.id === x.id)
);

function resumenPermiso(ev) {
  const e = ev?.entrada || {};
  if (ev?.nombre === 'AskUserQuestion') return (e.questions || []).map((q) => q.question).join(' · ');
  if (ev?.nombre === 'ExitPlanMode') return 'Revisa el plan propuesto';
  if (ev?.nombre === 'Elicitacion') return `${e.servidor || 'Un servidor MCP'} pide ${e.modo === 'url' ? 'abrir un enlace' : 'datos'}`;
  if (ev?.nombre === 'Bash' || ev?.nombre === 'run_command') return `Ejecutar: ${String(e.command || e.CommandLine || '').slice(0, 120)}`;
  if (e.file_path || e.Path) return `${ev.nombre}: ${corta(e.file_path || e.Path)}`;
  return `Autorizar ${ev?.nombre || 'acción'}`;
}

async function enviarNotificacionMac({ titulo, subtitulo = null, cuerpo = '', sonido = null, hilo = null }) {
  return invoke('notificacion_enviar', {
    titulo: String(titulo || 'indeev-code').slice(0, 90),
    subtitulo: subtitulo ? String(subtitulo).slice(0, 90) : null,
    cuerpo: String(cuerpo || '').slice(0, 240),
    sonido: sonido || null,
    hilo: hilo != null ? String(hilo) : null,
  });
}

async function notificar(x, tipo, ev) {
  if (!x) return;
  const p = notifPref();
  const urgente = tipo === 'permiso' || tipo === 'pregunta' || tipo === 'plan';
  if (urgente && !p.permisos) return;
  if (tipo === 'terminado' && !p.terminados) return;
  if (tipo === 'error' && !p.errores) return;

  const t0 = N.inicioTurno.get(x.id);
  const durMs = ev?.duracion_ms || (t0 ? Math.max(0, Date.now() - t0) : 0);
  if (tipo === 'terminado' || tipo === 'error') N.inicioTurno.delete(x.id);

  if (tipo === 'terminado') {
    const durSeg = durMs / 1000;
    if (E.enfocada && !document.hidden && durSeg < p.umbralSeg) return;
  }
  if (loEstaViendo(x)) return;

  const clave = `${x.id}:${tipo}`;
  if (Date.now() - (N.ultimo.get(clave) || 0) < 4000) return;
  N.ultimo.set(clave, Date.now());

  const proyecto = nombreCarpeta(proyectoDe(x.cwd));
  const tituloAccion = {
    permiso: 'Pide permiso',
    pregunta: 'Te hizo una pregunta',
    plan: 'Propone un plan',
    terminado: 'Terminó',
    error: 'Se detuvo con un error',
  }[tipo] || 'Aviso';
  const cuerpo = urgente
    ? resumenPermiso(ev)
    : tipo === 'terminado'
      ? (ev?.texto || '').replace(/\s+/g, ' ').trim().slice(0, 150) || 'Turno completado'
      : String(ev?.error || ev?.detalle || 'Revisa el chat').replace(/\s+/g, ' ').trim().slice(0, 150);

  if (E.enfocada && !document.hidden && p.soloSinFoco) {
    return tostada(`${proyecto} · ${x.titulo}: ${tituloAccion.toLowerCase()}`, urgente ? 5000 : 3200);
  }

  if (tipo === 'terminado') {
    N.lote.push({ x, proyecto, cuerpo });
    clearTimeout(N.tLote);
    N.tLote = setTimeout(() => enviarLote(p), 1200);
    return;
  }

  if (!(await permisoNotificar())) return;
  await enviarNotificacionMac({
    titulo: `${proyecto} · ${x.titulo}`,
    subtitulo: tituloAccion,
    cuerpo,
    sonido: p.sonido ? 'Glass' : null,
    hilo: x.id,
  }).catch(() => {});

  if (urgente) window.__TAURI__.window?.getCurrentWindow?.().requestUserAttention(2).catch(() => {});
}

async function enviarLote(p) {
  const lote = N.lote.splice(0);
  if (!lote.length || !(await permisoNotificar())) return;
  if (lote.length === 1) {
    const { x, proyecto, cuerpo } = lote[0];
    await enviarNotificacionMac({
      titulo: `${proyecto} · ${x.titulo}`,
      subtitulo: 'Turno completado',
      cuerpo,
      sonido: p.sonido ? 'Pop' : null,
      hilo: x.id,
    }).catch(() => {});
  } else {
    await enviarNotificacionMac({
      titulo: `${lote.length} chats terminaron`,
      cuerpo: lote.map((l) => `${l.proyecto} · ${l.x.titulo}`).join('\n'),
      sonido: p.sonido ? 'Pop' : null,
      hilo: lote[0].x.id,
    }).catch(() => {});
  }
}

listen('notif_clic', ({ payload }) => {
  const id = Number(payload?.hilo || 0);
  if (!id || !E.hilos.has(id)) return;
  if (typeof enfocarAtencionHilo === 'function') enfocarAtencionHilo(id);
  else mostrarHilo(id);
});
