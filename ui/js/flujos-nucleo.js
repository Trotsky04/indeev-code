/* Estado de ejecución de los flujos. */

'use strict';

const NUCLEO = { listo: false, dag: false, firmaEspacio: '', firmaFlujos: '', nivelEnviado: null, tSync: 0, flujoVisto: '', idsEnviados: null, enVuelo: null, pendiente: false,
  porEliminar: new Set(),
  hilosCerrados: new Map(),
};

function modosParaDaemon(x) {
  if (x.consultaActiva?.forzarModoPlan) return { modo: 'plan', modoTecho: 'plan' };
  const tope = (m) => (x._forzarSinBypassHttp && m === 'bypassPermissions' ? 'default' : m);
  return { modo: tope(x.modo || 'default'), modoTecho: tope(x.modoTecho ?? x.modo ?? 'default') };
}

const hiloIdDeMotor = (x) => x._sesionMotorAlojado?.hiloId ?? x._hiloLocalNucleo ?? String(x.id);
const hilosPublicables = () => [...E.hilos.values()].filter((x) => !x._provisionalFlujo);

function conversacionParaDaemon(x) {
  const v = x._sesionMotorAlojado;
  if (v?.convId === '' && DAEMON_UI.relevosPorChat && x.conv && x.chatId && v.chatId === x.chatId
    && v.gen === x.gen && v.proveedor === x.proveedor && !x._motorSinIdentidad && !x.forkPendiente
    && !v.forkPadre && !x.esNodoFlujo) return x.conv;
  return v?.convId ?? (x.conv || x.convRust || '');
}

function hilosParaDaemon() {
  return hilosPublicables().map((x) => ({
    hiloId: hiloIdDeMotor(x),
    chatId: x._sesionMotorAlojado?.chatId || x.chatId || null,
    convId: conversacionParaDaemon(x),
    proveedor: x.proveedor || '',
    cwd: x.cwd || '',
    ...modosParaDaemon(x),
    esSala: !!(x.esSalaHost || x.esSalaInvitado),
    esNodoFlujo: !!(x.esNodoFlujo || (x.flujo && !x.eraChatUsuario)),
    flujoId: x.flujo?.flujo || '',

    principalId: (x.esRama || x.esSalaHost || x.esSalaInvitado) && x.padreHiloId != null
      ? hiloIdDeMotor(E.hilos.get(x.padreHiloId) || { id: x.padreHiloId }) : null,
    rol: x.flujo?.rol || (x.esRama ? x.ramaNombre || '' : ''),
    ramaIndice: x.esRama && Number.isInteger(x.ramaIndice) ? x.ramaIndice : null,
    ramaNombre: (x.esRama && x.ramaNombre) || null,
    forzarSinBypassHttp: !!x._forzarSinBypassHttp,
    webhookRestringido: !!x._forzarSinBypassHttp,
    titulo: x.titulo || '',
    sessionId: x.sessionId || '',
  }));
}

async function sincronizarDefinicionesFlujosV2() {
  const lista = flujos();
  const firma = JSON.stringify(lista);
  if (firma === NUCLEO.firmaFlujos) return NUCLEO.dag;
  try {
    await invoke('flujo_v2_sincronizar_definiciones', { flujos: lista });
    NUCLEO.firmaFlujos = firma;
    NUCLEO.dag = true;
  } catch (e) {
    if (!comandoAusente(e)) console.warn('sincronizar flujos:', e);
  }
  return NUCLEO.dag;
}

const idsDeHilos = () => hilosPublicables().map(hiloIdDeMotor).join(',');

function sincronizarEspacioConDaemon() {
  NUCLEO.pendiente = true;
  NUCLEO.enVuelo ||= vaciarSincronizacion();
  return NUCLEO.enVuelo;
}

async function vaciarSincronizacion() {
  await null;
  let llego = false;
  try {
    while (NUCLEO.pendiente) {
      NUCLEO.pendiente = false;
      llego = (await mandarEspacioAlDaemon()) ?? llego;
    }
  } finally {
    NUCLEO.enVuelo = null;
  }
  return llego;
}

async function mandarEspacioAlDaemon() {
  const daemon = typeof DAEMON_UI === 'undefined' ? null : DAEMON_UI;
  const pid = daemon?.pid;
  const hilos = hilosParaDaemon();
  const vivos = new Set(hilos.map((h) => h.hiloId));
  const eliminar = [...NUCLEO.porEliminar].filter((id) => !vivos.has(id));
  const estado = {
    ...(eliminar.length ? { eliminar } : {}),
    preferencias: {
      nivelControlDelegado: pref('nivelControlDelegado', 'supervisado'),
      accionAlSalir: pref('accionAlSalir', 'preguntar'),
    },
    hilos,
    reemplazar: true,
    flujos: flujos(),
  };
  const firma = JSON.stringify(estado);
  if (firma === NUCLEO.firmaEspacio) return null;
  const ids = idsDeHilos();
  try {
    const r = await invoke('daemon_sincronizar_espacio', { estado });

    const faltaAcuse = r?.daemonSincronizado === false && (eliminar.length > 0 ||
      [...E.hilos.values()].some(x => x._colaTrasRegistro && x._colaTrasRegistro.pid === pid));
    if (pid !== daemon?.pid || r?.ok === false || faltaAcuse) {
      Object.assign(NUCLEO, { firmaEspacio: '', idsEnviados:null });
      return false;
    }
    if (eliminar.length) {
      const fotos = new Set(DAEMON_UI.lecturas);
      for (const id of eliminar) {
        NUCLEO.porEliminar.delete(id);
        if (fotos.size) NUCLEO.hilosCerrados.set(id, fotos);
        else NUCLEO.hilosCerrados.delete(id);
      }
    }
    Object.assign(NUCLEO, { firmaEspacio: firma, nivelEnviado: estado.preferencias.nivelControlDelegado, idsEnviados: ids });
    if (r?.daemonSincronizado === true) {
      for (const x of E.hilos.values()) {
        const espera = x._colaTrasRegistro;
        if (!espera) continue;
        if (espera.pid !== pid || espera.chatId !== x.chatId || espera.hiloId !== hiloIdDeMotor(x)) {
          delete x._colaTrasRegistro;
        } else if (hilos.some(h => h.hiloId === espera.hiloId && h.chatId === espera.chatId)) {
          delete x._colaTrasRegistro;
          void refrescarCola(x, true);
        }
      }
    }
    return true;
  } catch (e) {
    Object.assign(NUCLEO, { firmaEspacio: '', idsEnviados: null });
    if (!comandoAusente(e)) console.warn('sincronizar con el daemon:', e);
    return false;
  }
}

function olvidarHiloEnNucleo(id) {
  NUCLEO.porEliminar.add(String(id));
  NUCLEO.hilosCerrados.set(String(id), null);
  programarSyncNucleo();
}

const TOPE_REGISTRO_MS = 2000;

async function asegurarHiloEnNucleo(x, { actualizar = false } = {}) {
  if (!NUCLEO.listo || (!actualizar && NUCLEO.idsEnviados?.split(',').includes(hiloIdDeMotor(x)))) return;
  let t;
  await Promise.race([sincronizarEspacioConDaemon(), new Promise((r) => { t = setTimeout(r, TOPE_REGISTRO_MS); })]);
  clearTimeout(t);
}

function programarSyncNucleo() {
  if (!NUCLEO.listo) return;
  clearTimeout(NUCLEO.tSync);
  const mandar = () => { sincronizarEspacioConDaemon(); sincronizarDefinicionesFlujosV2(); };

  const urgente = pref('nivelControlDelegado', 'supervisado') !== NUCLEO.nivelEnviado || idsDeHilos() !== NUCLEO.idsEnviados;
  if (urgente) return void Promise.resolve().then(mandar);
  NUCLEO.tSync = setTimeout(mandar, 500);
}

const ESPERAS_DAG = new Set();

async function ejecutarDagEnNucleoV2(f, entrada, { ctrl = null, ...opciones } = {}) {
  const espera = { flujoId: f.id, corridaId: `run_${crypto.randomUUID()}`, confirmada: false, cancelar: false };
  const abortar = () => {
    espera.cancelar = true;
    invoke('flujo_v2_cancelar_corrida', { corridaId: espera.corridaId }).catch(() => {});
  };
  ESPERAS_DAG.add(espera);
  ctrl?.alAbortar.add(abortar);
  try {
    const r = await invoke('flujo_v2_ejecutar_dag', {
      flujoId: f.id,
      flujoOverride: f,
      entrada,
      opciones: { ...opciones, corridaId: espera.corridaId },
    });
    if (!r) throw new Error('El núcleo no devolvió el resultado de la corrida.');
    NUCLEO.dag = true;
    const salidaFinal = r.salidaFinal ?? null;
    const res = {
      ok: !!r.ok,
      ...(r.ok ? {} : { error: String(r.error || salidaFinal?.error || ctrl?.motivo || 'La corrida terminó con error') }),
      status: r.status || (r.ok ? 200 : 500),
      headers: r.headers || { 'Content-Type': 'application/json; charset=utf-8' },
      cuerpo: typeof r.cuerpo === 'string' ? r.cuerpo : JSON.stringify(r.cuerpo ?? salidaFinal),
      salidaFinal,
      pasos: r.pasos || [],
      rolesConsultados: r.rolesConsultados || [],
      duracionMs: r.duracionMs || 0,
      corridaId: r.corridaId || espera.corridaId,
      sinVentana: !!r.sinVentana,
    };
    mezclarCorridasV2(f.id, [{ ...res, entrada, origen: opciones.origenEtiqueta, metodo: opciones.metodo, ts: Date.now() - res.duracionMs }]);
    return res;
  } finally {
    ESPERAS_DAG.delete(espera);
    ctrl?.alAbortar.delete(abortar);
  }
}

function normalizarCorridaV2(c) {
  const id = String(c?.corridaId || c?.id || '');
  if (!id) return null;
  const cancelada = !!c.cancelada;
  const interrumpida = !!c.interrumpida;
  return {
    id,
    ts: Number(c.ts ?? c.inicioMs ?? c.tsMs) || 0,
    origen: c.origen || c.origenEtiqueta || 'Corrida',
    metodo: c.metodo || '',
    status: Number(c.status) || 0,
    duracionMs: Number(c.duracionMs) || 0,
    ok: c.ok !== false && !cancelada && !interrumpida,
    cancelada,
    interrumpida,
    truncado: !!c.truncado,
    reanudadaDe: c.reanudadaDe ? String(c.reanudadaDe) : '',
    pasosReutilizados: Array.isArray(c.pasosReutilizados) ? c.pasosReutilizados.map(String) : [],
    enCurso: !!c.enCurso || c.estado === 'en_curso' || c.estado === 'corriendo',
    ...(c.error ? { error: String(c.error) } : {}),
    entrada: c.entrada ?? null,
    salida: c.salidaFinal ?? c.salida ?? null,
    cuerpoHttp: c.cuerpoHttp ?? c.cuerpo ?? '',
    pasos: Array.isArray(c.pasos) ? c.pasos : [],
    sinVentana: !!c.sinVentana,
  };
}

function mezclarCorridasV2(flujoId, nuevas) {
  const porId = new Map((FL_V2.logs[flujoId] || []).map((c) => [c.id, c]));
  for (const cruda of nuevas || []) {
    const c = normalizarCorridaV2(cruda);
    if (!c) continue;
    const previa = porId.get(c.id);

    porId.set(c.id, previa
      ? { ...previa, ...c, pasos: c.pasos.length ? c.pasos : previa.pasos, entrada: c.entrada ?? previa.entrada, salida: c.salida ?? previa.salida }
      : c);
  }
  FL_V2.logs[flujoId] = [...porId.values()].sort((a, b) => (b.ts || 0) - (a.ts || 0)).slice(0, MAX_LOGS_FLUJO_V2);
  refrescarLogsEndpointDomV2(flujoId);
  return FL_V2.logs[flujoId];
}

async function hidratarCorridasV2(flujoId) {
  try {
    const r = await invoke('flujo_v2_corridas_listar', { flujoId, limite: 30 });
    if (Array.isArray(r?.corridas)) mezclarCorridasV2(flujoId, r.corridas);
  } catch (e) {
    if (!comandoAusente(e)) console.warn('corridas del flujo:', e);
  }
  return FL_V2.logs[flujoId] || [];
}

const TELEMETRIA_NODOS = new Map();
const duracionCorta = (ms) => (ms < 1000 ? `${Math.round(ms)} ms` : `${(ms / 1000).toFixed(1)} s`);

function recibirEventoCorridaV2(ev) {
  if (!ev?.flujoId) return;
  if (ev.tipo === 'corrida_inicio') {
    const mias = [...ESPERAS_DAG].filter((e) => e.flujoId === ev.flujoId && !e.confirmada);

    const mia = mias.find((e) => e.corridaId === ev.corridaId) || (mias.length === 1 && !ev.sinVentana ? mias[0] : null);
    if (mia) {
      mia.corridaId = ev.corridaId;
      mia.confirmada = true;
      if (mia.cancelar) invoke('flujo_v2_cancelar_corrida', { corridaId: mia.corridaId }).catch(() => {});
    }
    for (const [k, t] of TELEMETRIA_NODOS) if (k.startsWith(`${ev.flujoId}:`) && t.estado !== 'corriendo') TELEMETRIA_NODOS.delete(k);
  }
  const estado = {
    nodo_inicio: 'corriendo',
    nodo_reintento: 'corriendo',
    nodo_confirmado_reutilizado: 'ok',
    nodo_fin: ev.ok === false ? 'err' : 'ok',
    nodo_error: 'err',
  }[ev.tipo];
  if (estado && ev.nodoId) {
    const k = `${ev.flujoId}:${ev.nodoId}`;
    const previo = TELEMETRIA_NODOS.get(k);
    const base = previo?.corridaId === ev.corridaId ? previo : {};
    TELEMETRIA_NODOS.set(k, {
      corridaId: ev.corridaId,
      estado,
      rama: ev.rama ?? base.rama ?? '',
      intento: ev.intento ?? base.intento ?? 1,
      maxIntentos: ev.maxIntentos ?? base.maxIntentos ?? 3,
      duracionMs: ev.duracionMs ?? null,
      verificacion: ev.tipo === 'nodo_fin' ? ev.verificacion : null,
    });
    marcarEstadoVisualNodoV2(ev.flujoId, ev.nodoId, estado);
  }
  if (ev.tipo === 'corrida_fin') {
    for (const [k, t] of TELEMETRIA_NODOS) {
      if (!k.startsWith(`${ev.flujoId}:`) || t.corridaId !== ev.corridaId || t.estado !== 'corriendo') continue;
      TELEMETRIA_NODOS.delete(k);
      marcarEstadoVisualNodoV2(ev.flujoId, k.slice(ev.flujoId.length + 1), '');
    }
    hidratarCorridasV2(ev.flujoId).then(() => pintarCorridas());
  }
  const f = flujoDe(ev.flujoId);
  if (f) decorarVisorNucleo(f);
}

function textoTelemetriaNodo(flujoId, nodoId) {
  const t = TELEMETRIA_NODOS.get(`${flujoId}:${nodoId}`);
  if (!t) return '';
  return [
    t.intento > 1 ? `reintento ${t.intento}/${t.maxIntentos}` : '',
    t.estado === 'corriendo' ? 'en curso' : t.estado === 'err' ? 'error' : 'listo',
    t.rama && t.rama !== 'out' && t.rama !== 'error' ? `rama ${t.rama}` : '',
    t.estado !== 'corriendo' && t.duracionMs != null ? duracionCorta(t.duracionMs) : '',
  ].filter(Boolean).join(' · ');
}

const COLAS_PASANTES = new Map();

function recibirColaFlujo(r) {
  if (!r?.flujoId) return;

  const parcial = !!r.rol && r.roles == null;
  const lista = parcial ? [r] : Array.isArray(r.roles) ? r.roles
    : Object.entries(r.roles || {}).map(([rol, v]) => ({ rol, ...v }));
  const n = (v) => (Array.isArray(v) ? v.length : Number(v) || 0);
  const roles = parcial ? COLAS_PASANTES.get(r.flujoId)?.roles || new Map() : new Map();
  for (const q of lista) {
    roles.set(q.rol, { pendientes: n(q.pendientes), corriendo: n(q.corriendo ?? !!q.enCurso),
      completadas: n(q.completadas), fallidas: n(q.fallidas) });
  }
  let totalPendientes = 0, totalCorriendo = 0;
  for (const q of roles.values()) { totalPendientes += q.pendientes; totalCorriendo += q.corriendo; }
  if (!parcial) {
    totalPendientes = n(r.totalPendientes ?? totalPendientes);
    totalCorriendo = n(r.totalCorriendo ?? r.enCurso ?? totalCorriendo);
  }
  const libre = totalPendientes + totalCorriendo === 0;
  COLAS_PASANTES.set(r.flujoId, { barreraLibre: libre && r.barreraLibre !== false, totalPendientes, totalCorriendo, roles });
  const f = flujoDe(r.flujoId);
  if (f) decorarVisorNucleo(f);
}

async function hidratarColaFlujo(flujoId) {
  try {
    const r = await invoke('flujo_v2_estado_cola', { flujoId });
    if (r?.roles) recibirColaFlujo({ ...r, flujoId });
  } catch (e) {
    if (!comandoAusente(e)) console.warn('cola de pasantes:', e);
  }
}

function etiquetaCola(q) {
  if (q.corriendo) return { texto: q.pendientes ? `Trabajando · ${q.pendientes} en cola` : 'Trabajando', tono: 'activo' };
  if (q.pendientes) return { texto: `Cola: ${q.pendientes}`, tono: 'espera' };
  return { texto: 'Drenada', tono: 'libre' };
}

function insigniasNodoHtml(f, n) {
  const partes = [];
  const q = COLAS_PASANTES.get(f.id)?.roles.get(n.rol);
  if (q) {
    const { texto, tono } = etiquetaCola(q);
    partes.push(`<span class="fl-insignia" data-tono="${tono}">${tono === 'libre' ? IC.check : IC.reloj}<span>${esc(texto)}</span></span>`);
  }
  const t = textoTelemetriaNodo(f.id, n.id);
  if (t) {
    const e = TELEMETRIA_NODOS.get(`${f.id}:${n.id}`);
    const tono = e.estado === 'err' ? 'error' : e.intento > 1 ? 'espera' : e.estado === 'corriendo' ? 'activo' : 'libre';
    partes.push(`<span class="fl-insignia" data-tono="${tono}">${IC.pulso}<span>${esc(t)}</span></span>`);
    const v = e.verificacion;
    if (v?.revision) {
      partes.push(`<span class="fl-insignia" title="${esc(v.revision)}">${IC.codigo}<span>Commit de esta ejecución ${esc(v.revision.slice(0, 12))}</span></span>`);
    }
    if (v?.aviso) {
      partes.push(`<span class="fl-insignia" data-tono="espera" title="${esc(v.aviso)}">${IC.alerta}<span>Cambios sin commit excluidos</span></span>`);
    }
  }
  return partes.join('');
}

async function destinosGuiaDag(flujoId) {
  const r = await invoke('flujo_v2_corridas_listar', { flujoId, limite: 1 });
  return (r?.guias || []).filter(d => d.flujoId === flujoId);
}

async function guiarIntentoDag(d, texto) {
  const r = await invoke('flujo_v2_guiar', {
    flujoId: d.flujoId, corridaId: d.corridaId, nodoId: d.nodoId, rol: d.rol, intento: d.intento, texto,
  });
  if (!r?.ok || (!r.nativo && !r.encolado)) throw new Error(r?.error || 'El nodo no confirmó la intervención.');
  return { enviado: true, alVuelo: !!r.nativo, encolado: !!r.encolado, rol: d.rol, corridaId: d.corridaId, intento: d.intento };
}

async function intervenirDag(f) {
  try {
    const destinos = await destinosGuiaDag(f.id);
    if (!destinos.length) return tostada('No hay agentes activos en esta ejecución.', 3000);
    let d = destinos[0];
    if (destinos.length > 1) {
      const r = await dialogo({ titulo: '¿Qué agente recibirá la indicación?',
        botones: [...destinos.map(o => ({ texto: `${o.rol} · intento ${o.intento}`, valor: o })),
          { texto: 'Cancelar', valor: null }], respetarBotones: true });
      if (!r.boton) return;
      d = r.boton;
    }
    const r = await dialogo({ titulo: `Dar una indicación a ${d.rol}`, entrada: '',
      texto: `La recibirá mientras trabaja, sólo en su intento ${d.intento} de esta ejecución.`,
      botones: [{ texto: 'Cancelar', valor: null }, { texto: 'Enviar indicación', valor: true, clase: 'primario' }] });
    if (!r.boton || !r.texto.trim()) return;
    for (let texto = r.texto.trim(); texto;) {
      try {
        const resultado = await guiarIntentoDag(d, texto);
        tostada(resultado.alVuelo ? `Indicación recibida por ${d.rol}`
          : `${d.rol} recibirá la indicación al terminar esta respuesta, antes de avanzar.`, 4200);
        return;
      } catch (e) {
        const detalle = String(e?.message || e || '').replace(/^Error:\s*/i, '').trim();
        const otra = await dialogo({ titulo: 'La indicación no llegó', entrada: texto,
          texto: `${d.rol} no confirmó haberla recibido${detalle && detalle.length <= 140 ? `: ${detalle}` : '.'} Puedes corregirla y volver a enviarla.`,
          botones: [{ texto: 'Cerrar', valor: null }, { texto: 'Reintentar', valor: true, clase: 'primario' }] });
        if (!otra.boton) return;
        texto = otra.texto.trim();
      }
    }
  } catch (e) { avisarErrorFlujo('No se pudo consultar qué agentes están activos', e, () => intervenirDag(f)); }
}

function indicadorBarreraHtml(f, activos) {
  const q = COLAS_PASANTES.get(f.id);
  const partes = [];
  if (activos > 1) partes.push(`<span class="fl-insignia" data-tono="activo">${IC.pulso}<span>${activos} nodos en paralelo</span></span>`);
  if (q?.roles.size) {
    const faltan = q.totalPendientes + q.totalCorriendo;
    partes.push(q.barreraLibre
      ? `<span class="fl-insignia" data-tono="libre" title="Barrera libre: no quedan encargos pendientes">${IC.check}<span>Barrera libre</span></span>`
      : `<span class="fl-insignia" data-tono="espera" title="Barrera: el flujo espera a que terminen estos encargos">${IC.reloj}<span>Barrera · ${faltan} por terminar</span></span>`);
  }
  return partes.join('');
}

function ponerRegionViva(padre, clase, html, antesDe = null) {
  let caja = padre.querySelector(`:scope > .${clase}`);
  if (!caja) {
    if (!html) return;
    caja = document.createElement('span');
    caja.className = clase;
    caja.setAttribute('aria-live', 'polite');
    padre.insertBefore(caja, antesDe);
  }
  if (caja.innerHTML !== html) caja.innerHTML = html;
}

function actualizarBarreraFlujo(f, pista) {
  const activos = [...TELEMETRIA_NODOS].filter(([k, t]) => k.startsWith(`${f.id}:`) && t.estado === 'corriendo').length;
  const guia = pista.querySelector('[data-fl="guiar-dag"]');
  const ocultarGuia = !(daemonPropietario() && (activos || esFlujoPipelineV2(f)));
  const cambioGuia = ocultarGuia !== guia.classList.contains('oculto');
  const pierdeGuia = ocultarGuia && document.activeElement === guia;
  guia.classList.toggle('oculto', ocultarGuia);

  const barrera = pista.querySelector('.fl-barrera');
  const html = indicadorBarreraHtml(f, activos);
  const cambioInsignias = barrera.innerHTML !== html;
  if (cambioInsignias) barrera.innerHTML = html;
  if (pierdeGuia) pista.querySelector('[data-fl-modo][aria-checked="true"]')?.focus({ preventScroll: true });
  if (cambioGuia || cambioInsignias) revelarFocoBarraFlujos(pista);
}

function decorarVisorNucleo(f) {
  if (!f || E.vista?.tipo !== 'flujos' || FL.sel !== f.id) return;
  if (NUCLEO.flujoVisto !== f.id) {
    NUCLEO.flujoVisto = f.id;
    hidratarColaFlujo(f.id);
    hidratarEstadoAlertaFlujo(f.id);
    hidratarEstadoTraspasoFlujo(f.id);
  }
  sincronizarBotonRecursosBarra(f.id);
  sincronizarBotonTraspasoBarra(f.id);
  for (const n of f.nodos || []) {
    const html = insigniasNodoHtml(f, n);
    for (const el of document.querySelectorAll(`#vista-flujos [data-nodo="${n.id}"], #vista-flujos [data-mon-nodo="${n.id}"]`)) {
      ponerRegionViva(el, 'fl-insignias', html);
    }
  }
  const pista = document.querySelector('#vista-flujos .fl-barra-pista');
  if (pista) actualizarBarreraFlujo(f, pista);
  marcarReplayEnLienzo();
}

const REPLAY = { flujoId: '', corridaId: '', paso: 0, reproduciendo: false, timer: 0, volverA: null };
const REANUDAR_DAG_UI = { enVuelo: false, opPendiente: null };

const corridaEnReplay = () => (FL_V2.logs[REPLAY.flujoId] || []).find((c) => c.id === REPLAY.corridaId) || null;

function pasosConfirmadosReutilizablesCorrida(c, f = null) {
  if (!c || c.truncado || c.enCurso || (c.ok && !c.cancelada && !c.interrumpida)) return [];
  const pasos = Array.isArray(c.pasos) ? c.pasos : [];
  const conns = f && Array.isArray(f.conexiones) ? f.conexiones : null;
  return pasos.filter((p) => {
    if (p?.salidaTruncada) return false;
    const intentos = Number(p?.intentos ?? p?.intento ?? 0);
    if (intentos < 1 || p?.salida === undefined || p?.salida === null) return false;
    if (p.ok !== false) return true;
    const rama = String(p.rama || '').trim() || 'out';
    return conns
      ? conns.some((cx) => String(cx.de) === String(p.nodoId) && (String(cx.puerto || 'out').trim() || 'out') === rama)
      : false;
  });
}

function obtenerOperacionReanudarUi(flujoId, corridaId) {
  const clave = `${flujoId}|${corridaId}`;
  if (REANUDAR_DAG_UI.opPendiente?.clave === clave) {
    return REANUDAR_DAG_UI.opPendiente.operacionId;
  }
  const operacionId = crypto.randomUUID().toLowerCase();
  REANUDAR_DAG_UI.opPendiente = { clave, operacionId };
  return operacionId;
}

function esErrorTransporteReanudar(err) {
  const msg = String(err?.message || err || '');
  return /transporte|socket|conectar|timeout|ECONN|EPIPE|IPC|Failed to fetch|NetworkError/i.test(msg);
}

async function reanudarCorridaConfirmadosUi(flujoId, corridaId) {
  if (!flujoId || !corridaId || REANUDAR_DAG_UI.enVuelo) return;
  const operacionId = obtenerOperacionReanudarUi(flujoId, corridaId);
  REANUDAR_DAG_UI.enVuelo = true;
  pintarCorridas();
  try {
    const r = await invoke('flujo_v2_reanudar_corrida', {
      flujoId,
      corridaId,
      operacionId,
    });
    if (REANUDAR_DAG_UI.opPendiente?.operacionId === operacionId) {
      REANUDAR_DAG_UI.opPendiente = null;
    }
    const nReut = Array.isArray(r?.pasosReutilizados) ? r.pasosReutilizados.length : 0;
    tostada(
      r?.idempotente
        ? `Reanudación ya admitida (${r.corridaId})`
        : `Reanudando desde ${nReut} paso${nReut === 1 ? '' : 's'} confirmado${nReut === 1 ? '' : 's'}`,
      3400,
    );
    await hidratarCorridasV2(flujoId);
    if (r?.corridaId && REPLAY.flujoId === flujoId) {
      REPLAY.corridaId = String(r.corridaId);
      REPLAY.paso = 0;
    }
  } catch (e) {
    if (!esErrorTransporteReanudar(e) && REANUDAR_DAG_UI.opPendiente?.operacionId === operacionId) {
      REANUDAR_DAG_UI.opPendiente = null;
    }
    avisarErrorFlujo('No se pudo reanudar la corrida desde pasos confirmados', e);
  } finally {
    REANUDAR_DAG_UI.enVuelo = false;
    pintarCorridas();
  }
}

function pasoDeReplay(corrida, k) {
  const pasos = corrida?.pasos || [];
  const p = pasos[k];
  if (!p) return null;
  return {
    ...p,
    entrada: p.entrada ?? (k > 0 ? pasos[k - 1].salida : corrida.entrada),
    salida: p.salida ?? (k === pasos.length - 1 ? corrida.salida : undefined),
  };
}

function jsonLegible(v) {
  if (v === undefined || v === null) return 'Sin registro';
  const t = typeof v === 'string' ? v : JSON.stringify(v, null, 2);
  return t.length > 4000 ? `${t.slice(0, 4000)}\n… (recortado)` : t;
}

function textoReintentos(p) {
  const intentos = Number(p.intentos ?? p.intento) || 1;
  return intentos > 1 ? String(intentos - 1) : 'Ninguno';
}

function listaCorridasHtml() {
  const lista = FL_V2.logs[REPLAY.flujoId] || [];
  if (!lista.length) {
    return `<div class="fl-corridas-vacio fl-vacio-lateral"><span class="fl-vacio-glifo" aria-hidden="true">${IC.reloj}</span><p>Este flujo aún no se ha ejecutado.</p></div>`;
  }
  return `<ul class="fl-corridas-lista">${lista.map((c) => {
    const subEstado = c.enCurso
      ? 'en curso'
      : c.interrumpida
        ? 'interrumpida'
        : c.cancelada
          ? 'cancelada'
          : duracionCorta(c.duracionMs);
    return `<li class="fl-corrida-fila"><button type="button" class="fl-corrida" data-corrida="${esc(c.id)}" aria-current="${c.id === REPLAY.corridaId ? 'true' : 'false'}">
      <span class="fl-corrida-estado" data-tono="${c.enCurso ? 'activo' : c.ok ? 'libre' : 'error'}">${c.enCurso ? IC.pulso : c.ok ? IC.check : IC.alerta}</span>
      <span class="fl-corrida-txt"><b>${esc(c.origen)}</b><small>${esc(c.ts ? new Date(c.ts).toLocaleString() : 'sin hora')} · ${esc(subEstado)} · ${c.pasos.length} paso${c.pasos.length === 1 ? '' : 's'}</small></span>
      ${c.reanudadaDe ? `<span class="fl-insignia fl-corrida-chip-reanudada" title="Reanudada desde ${esc(c.reanudadaDe)}">${IC.recargar}<span>Reanudada</span></span>` : ''}
      ${c.sinVentana ? `<span class="fl-insignia fl-sin-ventana">${IC.reloj}<span>24/7 · Sin ventana</span></span>` : ''}
    </button><button type="button" class="fl-corrida-mas" data-corrida-mas="${esc(c.id)}" aria-haspopup="menu" aria-label="Más acciones de esta corrida" title="Más acciones">${IC.puntos}</button></li>`;
  }).join('')}</ul>`;
}

function abrirMenuCorrida(id, x, y, ancla = null) {
  const c = (FL_V2.logs[REPLAY.flujoId] || []).find((o) => o.id === id);
  const f = flujoDe(REPLAY.flujoId);
  if (!c || !f) return;
  const z = typeof zoomActual === 'function' ? zoomActual() : 1;
  const textoDe = (v) => (typeof v === 'string' ? v : JSON.stringify(v, null, 2));
  const copiar = (v, aviso) => llamar('flujo_v2_copiar_texto', { texto: textoDe(v) ?? '' }).then(() => tostada(aviso, 2000)).catch(() => {});
  const confirmados = pasosConfirmadosReutilizablesCorrida(c, f);
  abrirMenu(x / z, y / z, [
    { texto: 'Ver paso a paso', icono: 'ojo', accion: () => elegirCorrida(id) },
    c.pasos.length > 1 && { texto: 'Reproducir', icono: 'play', accion: () => { elegirCorrida(id); accionReplay('reproducir'); } },
    confirmados.length > 0 && {
      texto: `Reanudar confirmados (${confirmados.length})`,
      icono: 'recargar',
      accion: () => reanudarCorridaConfirmadosUi(f.id, id),
    },
    !c.enCurso && typeof repetirEjecucionV2 === 'function' && { texto: 'Repetir con esta entrada', icono: 'recargar', accion: () => repetirEjecucionV2(f, id) },
    '-',
    { texto: 'Copiar la entrada', icono: 'copiar', accion: () => copiar(c.entrada, 'Entrada copiada') },
    !c.enCurso && { texto: 'Copiar la salida', icono: 'copiar', accion: () => copiar(c.salida, 'Salida copiada') },
  ].filter(Boolean));
  if (typeof marcarAnclaMenuFlujos === 'function') marcarAnclaMenuFlujos(ancla);
}

function detalleReplayHtml() {
  const c = corridaEnReplay();
  if (!c) return '';
  const p = pasoDeReplay(c, REPLAY.paso);
  if (!p) return `<div class="fl-corridas-vacio fl-vacio-lateral"><span class="fl-vacio-glifo" aria-hidden="true">${IC.alerta}</span><p>Esta corrida no registró pasos.</p></div>`;
  const verificacion = p.tipo === 'verificar_proyecto' && p.salida?.revision ? p.salida : null;
  const resultado = verificacion && p.rama === 'aprobado' ? 'Aprobado para este commit'
    : verificacion && p.rama === 'rechazado' ? 'Rechazado para este commit'
      : p.ok === false ? 'Error' : 'Correcto';
  return `<section class="fl-replay-detalle">
      <h3>${esc(p.nombre || p.rol || p.nodoId || 'Paso')}</h3>
      <dl>
        <dt>Resultado</dt><dd>${resultado}</dd>
        <dt>Rama</dt><dd>${esc(p.rama || 'única')}</dd>
        <dt>Reintentos</dt><dd>${textoReintentos(p)}</dd>
        <dt>Duración</dt><dd>${duracionCorta(Number(p.duracionMs) || 0)}</dd>
      </dl>
      ${verificacion ? alcanceVerificacionHtml(verificacion) : ''}
      ${p.error ? `<p class="fl-replay-error">${esc(p.error)}</p>` : ''}
      <h4>Entrada</h4><pre class="desplazable" data-lectura="entrada" aria-label="Entrada del paso" tabindex="0">${esc(jsonLegible(p.entrada))}</pre>
      <h4>Salida</h4><pre class="desplazable" data-lectura="salida" aria-label="Salida del paso" tabindex="0">${esc(jsonLegible(p.salida))}</pre>
    </section>`;
}

function controlesReplayHtml() {
  const c = corridaEnReplay();
  const n = c?.pasos.length || 0;
  if (!n) return '';
  const confirmados = pasosConfirmadosReutilizablesCorrida(c, flujoDe(REPLAY.flujoId));
  const boton = (acc, etiqueta, icono, texto, extra = '') => `<button type="button" class="boton" data-replay="${acc}" aria-label="${etiqueta}"${extra}>${icono}<span>${texto}</span></button>`;
  const btnReanudar = confirmados.length > 0
    ? `<button type="button" class="boton fl-btn-reanudar-corrida" data-fl-acc="reanudar-corrida" data-corrida-id="${esc(c.id)}" aria-label="Reanudar corrida desde ${confirmados.length} paso${confirmados.length === 1 ? '' : 's'} confirmado${confirmados.length === 1 ? '' : 's'}"${REANUDAR_DAG_UI.enVuelo ? ' disabled' : ''}>${IC.recargar}<span>Reanudar confirmados</span><b class="fl-reanudar-cuenta">${confirmados.length}</b></button>`
    : (c?.truncado && !c.enCurso && (!c.ok || c.cancelada || c.interrumpida)
      ? '<span class="fl-replay-pos" role="status">Registro truncado (&gt; 64 KiB): salidas no conservadas</span>'
      : '');
  return `${boton('anterior', 'Paso anterior', `<span class="fl-replay-atras">${IC.chevDer}</span>`, 'Anterior', REPLAY.paso <= 0 ? ' disabled' : '')}
    ${boton('reproducir', REPLAY.reproduciendo ? 'Pausar el replay' : 'Reproducir la corrida', REPLAY.reproduciendo ? IC.pausa : IC.play, REPLAY.reproduciendo ? 'Pausa' : 'Reproducir')}
    ${boton('siguiente', 'Paso siguiente', IC.chevDer, 'Siguiente', REPLAY.paso >= n - 1 ? ' disabled' : '')}
    ${btnReanudar}
    <span class="fl-replay-pos" aria-live="polite">Paso ${REPLAY.paso + 1} / ${n}</span>`;
}

function pintarCorridas() {
  const d = document.getElementById('fl-corridas');
  if (!d || !REPLAY.flujoId) return;
  const foco = d.contains(document.activeElement) ? document.activeElement.dataset : null;
  const selector = foco?.flAcc ? `[data-fl-acc="${CSS.escape(foco.flAcc)}"]`
    : foco?.replay ? `[data-replay="${CSS.escape(foco.replay)}"]`
      : foco?.corrida ? `[data-corrida="${CSS.escape(foco.corrida)}"]`
        : foco?.corridaMas ? `[data-corrida-mas="${CSS.escape(foco.corridaMas)}"]`
          : foco?.lectura ? `[data-lectura="${CSS.escape(foco.lectura)}"]` : '';
  const cuerpo = d.querySelector('.fl-corridas-cuerpo');
  const mismoPaso = cuerpo._corrida === REPLAY.corridaId && cuerpo._paso === REPLAY.paso;
  const html = listaCorridasHtml() + detalleReplayHtml();
  if (!mismoPaso || cuerpo._vista !== html) {
    const arriba = cuerpo.scrollTop;
    const posiciones = mismoPaso ? [...cuerpo.querySelectorAll('[data-lectura]')].map(pre => pre.scrollTop) : [];
    cuerpo.innerHTML = html;
    cuerpo._vista = html;
    cuerpo._corrida = REPLAY.corridaId;
    cuerpo._paso = REPLAY.paso;
    cuerpo.scrollTop = arriba;
    if (posiciones.length) cuerpo.querySelectorAll('[data-lectura]').forEach((pre, i) => { pre.scrollTop = posiciones[i] || 0; });
  }
  d.querySelector('.fl-corridas-pie').innerHTML = controlesReplayHtml();
  if (selector) {
    const destino = d.querySelector(`${selector}:not([disabled])`) || d.querySelector('[data-replay="reproducir"]') || d.querySelector('[data-corridas="cerrar"]');
    destino?.focus({ preventScroll: mismoPaso });
  }
  marcarReplayEnLienzo();
}

function marcarReplayEnLienzo() {
  for (const el of document.querySelectorAll('.fl-replay-activo')) el.classList.remove('fl-replay-activo');
  const c = corridaEnReplay();
  const f = c && flujoDe(REPLAY.flujoId);
  const p = c?.pasos[REPLAY.paso];
  if (!f || !p) return;
  for (const el of document.querySelectorAll(`#vista-flujos [data-nodo="${p.nodoId}"], #vista-flujos [data-mon-nodo="${p.nodoId}"]`)) el.classList.add('fl-replay-activo');
  const previo = c.pasos[REPLAY.paso - 1];
  const arista = previo && conexionesValidasFlujo(f).find((a) => a.de === previo.nodoId && a.a === p.nodoId);
  if (arista) document.querySelector(`#vista-flujos [data-arista-id="${arista.id}"]`)?.classList.add('fl-replay-activo');
}

function detenerReplay() {
  clearTimeout(REPLAY.timer);
  REPLAY.reproduciendo = false;
}

function irAPasoReplay(k) {
  const n = corridaEnReplay()?.pasos.length || 0;
  REPLAY.paso = Math.max(0, Math.min(n - 1, k));
  pintarCorridas();
}

function avanzarReplaySolo() {
  REPLAY.timer = setTimeout(() => {
    if (!REPLAY.reproduciendo) return;
    const n = corridaEnReplay()?.pasos.length || 0;
    if (REPLAY.paso >= n - 1) { detenerReplay(); return pintarCorridas(); }
    irAPasoReplay(REPLAY.paso + 1);
    avanzarReplaySolo();
  }, 1200);
}

function accionReplay(accion) {
  if (accion === 'reproducir') {
    if (REPLAY.reproduciendo) { detenerReplay(); return pintarCorridas(); }
    if (REPLAY.paso >= (corridaEnReplay()?.pasos.length || 0) - 1) REPLAY.paso = 0;
    REPLAY.reproduciendo = true;
    pintarCorridas();
    return avanzarReplaySolo();
  }
  detenerReplay();
  irAPasoReplay(REPLAY.paso + (accion === 'siguiente' ? 1 : -1));
}

function elegirCorrida(id) {
  detenerReplay();
  REPLAY.corridaId = id;
  REPLAY.paso = 0;
  pintarCorridas();
}

function cerrarCorridas() {
  detenerReplay();
  document.getElementById('fl-corridas')?.remove();
  const volver = REPLAY.volverA;
  Object.assign(REPLAY, { flujoId: '', corridaId: '', paso: 0, volverA: null });
  marcarReplayEnLienzo();
  volver?.focus?.();
}

async function abrirCorridas(flujoId) {
  const f = flujoDe(flujoId);
  if (!f) return;
  cerrarCorridas();
  Object.assign(REPLAY, { flujoId, volverA: document.activeElement });
  const d = document.createElement('aside');
  d.id = 'fl-corridas';
  d.className = 'fl-corridas';
  d.setAttribute('role', 'dialog');
  d.setAttribute('aria-modal', 'false');
  d.setAttribute('aria-labelledby', 'fl-corridas-tit');
  d.innerHTML = `<header><h2 id="fl-corridas-tit">Corridas de «${esc(f.nombre)}»</h2><button type="button" class="icono" data-corridas="cerrar" aria-label="Cerrar corridas">${IC.cerrar}</button></header>
    <div class="fl-corridas-cuerpo desplazable"></div>
    <footer class="fl-corridas-pie"></footer>`;
  d.addEventListener('click', (e) => {
    const b = e.target.closest('button');
    if (!b) return;
    if (b.dataset.corridas === 'cerrar') return cerrarCorridas();
    if (b.dataset.corridaMas) { const r = b.getBoundingClientRect(); return abrirMenuCorrida(b.dataset.corridaMas, r.left, r.bottom + 4, b); }
    if (b.dataset.corrida) return elegirCorrida(b.dataset.corrida);
    if (b.dataset.flAcc === 'reanudar-corrida') return reanudarCorridaConfirmadosUi(REPLAY.flujoId, b.dataset.corridaId || REPLAY.corridaId);
    if (b.dataset.replay) return accionReplay(b.dataset.replay);
  });
  d.addEventListener('contextmenu', (e) => {
    const fila = e.target.closest('[data-corrida]');
    if (!fila) return;
    e.preventDefault();
    abrirMenuCorrida(fila.dataset.corrida, e.clientX, e.clientY, fila);
  });
  d.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); return cerrarCorridas(); }
    if (!REPLAY.corridaId || (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight')) return;
    if (e.target.tagName === 'PRE') return;
    e.preventDefault();
    accionReplay(e.key === 'ArrowRight' ? 'siguiente' : 'anterior');
  });
  document.body.appendChild(d);
  pintarCorridas();
  d.querySelector('[data-corridas="cerrar"]')?.focus();
  await hidratarCorridasV2(flujoId);
  pintarCorridas();
}

listen('flujo_v2_corrida_evento', ({ payload }) => recibirEventoCorridaV2(payload));
listen('flujo_cola_actualizada', ({ payload }) => recibirColaFlujo(payload));
document.addEventListener('click', (e) => {
  if (e.target.closest?.('[data-fl="corridas"]')) abrirCorridas(FL.sel);
});

const RECURSOS_UI = {
  flujoId: '',
  rango: 'todo',
  cargando: false,
  guardando: false,
  error: '',
  datos: null,
  borrador: null,
  volverA: null,
  refrescandoEvento: false,
  alertasPorFlujo: new Map(),
  huellasNotificadas: new Map(),
};

function huellasNotificadasDeFlujo(flujoId) {
  let set = RECURSOS_UI.huellasNotificadas.get(flujoId);
  if (!set) {
    set = new Set();
    RECURSOS_UI.huellasNotificadas.set(flujoId, set);
  }
  return set;
}

function tieneAlertaRecursosFlujo(flujoId) {
  return RECURSOS_UI.alertasPorFlujo.get(flujoId) === true;
}

function sincronizarBotonRecursosBarra(flujoId) {
  if (!flujoId || E.vista?.tipo !== 'flujos' || FL.sel !== flujoId) return;
  const btn = document.querySelector('#vista-flujos [data-fl="recursos-flujo"]');
  if (!btn) return;
  const activa = tieneAlertaRecursosFlujo(flujoId);
  btn.classList.toggle('con-alerta', activa);
  btn.setAttribute('aria-label', activa ? 'Recursos del flujo (alerta informativa activa)' : 'Recursos del flujo');
  btn.setAttribute('title', activa ? 'Recursos y alertas informativas del flujo (hay un aviso activo)' : 'Recursos consumidos y alertas informativas del flujo');
  let punto = btn.querySelector('.fl-punto-aviso');
  if (activa && !punto) {
    punto = document.createElement('i');
    punto.className = 'fl-punto-aviso';
    punto.setAttribute('aria-hidden', 'true');
    btn.appendChild(punto);
  } else if (!activa && punto) {
    punto.remove();
  }
}

function registrarEstadoAlertasUi(flujoId, nombreFlujo, alertas) {
  if (!flujoId || !alertas || typeof alertas !== 'object') return false;
  const activa = alertas.activa === true;
  RECURSOS_UI.alertasPorFlujo.set(flujoId, activa);
  sincronizarBotonRecursosBarra(flujoId);

  const vistas = huellasNotificadasDeFlujo(flujoId);
  if (!activa) {
    vistas.clear();
    return false;
  }

  const tieneListaMetricas = Array.isArray(alertas.metricas);
  if (tieneListaMetricas && !alertas._parcialEvento) {
    const huellasActivas = new Set(
      alertas.metricas
        .filter((m) => m && (m.activa === true || m.estado === 'alerta') && m.huella)
        .map((m) => m.huella),
    );
    for (const h of [...vistas]) {
      if (!huellasActivas.has(h)) vistas.delete(h);
    }
  }

  if (alertas.emitidaNueva !== true || alertas.suprimidaPorRepeticion === true) return false;

  const nuevas = tieneListaMetricas
    ? alertas.metricas.filter((m) => m && m.emitidaNueva === true && m.suprimidaPorRepeticion !== true)
    : [];
  if (tieneListaMetricas && !nuevas.length) return false;

  const huellas = nuevas.map((m) => m.huella).filter(Boolean);
  const hayHuellaSinVer = huellas.length
    ? huellas.some((h) => !vistas.has(h))
    : !tieneListaMetricas;
  for (const h of huellas) vistas.add(h);
  if (hayHuellaSinVer) {
    const etiqueta = nombreFlujo || flujoDe(flujoId)?.nombre || flujoId;
    tostada(`Aviso informativo de recursos en «${etiqueta}» (sin detener agentes)`, 4200);
    return true;
  }
  return false;
}

async function hidratarEstadoAlertaFlujo(flujoId) {
  if (!flujoId) return;
  try {
    const r = await invoke('fabrica_alertas_flujo_cmd', { flujoId, accion: 'leer' });
    if (r?.evaluacion) {
      registrarEstadoAlertasUi(flujoId, flujoDe(flujoId)?.nombre, r.evaluacion);
    }
  } catch (e) {
    if (!comandoAusente(e)) console.warn('alertas de flujo:', e);
  }
}

listen('fabrica_alerta_flujo', ({ payload }) => {
  if (!payload?.flujoId) return;
  const metricas = Array.isArray(payload.metricasEnAlerta)
    ? payload.metricasEnAlerta.map((m) => ({
        ...m,
        emitidaNueva: m?.emitidaNueva === true && m?.suprimidaPorRepeticion !== true,
        suprimidaPorRepeticion: m?.suprimidaPorRepeticion === true,
      }))
    : [];
  const emitidaNueva = payload.emitidaNueva === true && payload.suprimidaPorRepeticion !== true;
  const notificoNueva = registrarEstadoAlertasUi(payload.flujoId, payload.nombre, {
    _parcialEvento: true,
    activa: payload.activa !== false,
    emitidaNueva,
    suprimidaPorRepeticion: payload.suprimidaPorRepeticion === true,
    metricas,
  });
  if (
    emitidaNueva &&
    notificoNueva &&
    !RECURSOS_UI.cargando &&
    !RECURSOS_UI.guardando &&
    !RECURSOS_UI.refrescandoEvento &&
    RECURSOS_UI.flujoId === payload.flujoId &&
    document.getElementById('fl-recursos')
  ) {
    RECURSOS_UI.refrescandoEvento = true;
    void cargarRecursosFlujo(payload.flujoId, { conservarBorrador: true }).finally(() => {
      RECURSOS_UI.refrescandoEvento = false;
    });
  }
});

function bytesLegiblesRecursos(valor, { sufijoObservado = false } = {}) {
  if (valor === null || valor === undefined || Number.isNaN(Number(valor))) return 'Sin dato / Indeterminado';
  const n = Math.max(0, Number(valor));
  let txt;
  if (n === 0) txt = '0 B';
  else if (n < 1024) txt = `${Math.round(n)} B`;
  else if (n < 1024 * 1024) txt = `${(n / 1024).toFixed(1)} KiB`;
  else if (n < 1024 * 1024 * 1024) txt = `${(n / (1024 * 1024)).toFixed(1)} MiB`;
  else txt = `${(n / (1024 * 1024 * 1024)).toFixed(2)} GiB`;
  return sufijoObservado && n === 0 ? `${txt} observado` : txt;
}

function enteroTabulado(n) {
  return Math.round(Number(n) || 0).toLocaleString('es-MX');
}

function decimalTabulado(n) {
  const num = Number(n) || 0;
  return num % 1 === 0 ? enteroTabulado(num) : num.toLocaleString('es-MX', { minimumFractionDigits: 1, maximumFractionDigits: 2 });
}

function formatearContadorTokenUi(c, { esDecimal = false } = {}) {
  if (!c || typeof c !== 'object') return { principal: 'Sin dato / Indeterminado', nota: 'Indeterminado', tono: 'indeterminado' };
  const fmt = esDecimal ? decimalTabulado : enteroTabulado;
  const est = Number(c.estimado) || 0;
  const falt = Number(c.turnosFaltantes) || 0;
  if (c.estado === 'observado' && c.observado !== null && c.observado !== undefined) {
    const val = Number(c.observado);
    return {
      principal: val === 0 ? '0 observado' : `${fmt(val)} observado`,
      nota: c.turnosObservados ? `${c.turnosObservados} turno${c.turnosObservados === 1 ? '' : 's'}` : 'Cobertura verificada',
      tono: 'sano',
    };
  }
  if (c.observado !== null && c.observado !== undefined) {
    const partes = [];
    if (est > 0) partes.push(`+${fmt(est)} estimado`);
    if (falt > 0) partes.push(`${falt} sin dato`);
    return {
      principal: `${fmt(c.observado)} observado`,
      nota: partes.join(' · ') || 'Cobertura parcial',
      tono: 'parcial',
    };
  }
  if (est > 0) {
    return {
      principal: `${fmt(est)} estimado`,
      nota: falt > 0 ? `Estimado · ${falt} sin dato` : 'Estimado',
      tono: 'parcial',
    };
  }
  return {
    principal: 'Sin dato / Indeterminado',
    nota: falt > 0 ? `${falt} turno${falt === 1 ? '' : 's'} sin dato` : 'Indeterminado',
    tono: 'indeterminado',
  };
}

function etiquetaCoberturaUi(estado) {
  if (estado === 'completa') return { texto: 'Cobertura completa', tono: 'sano', icono: IC.check };
  if (estado === 'parcial') return { texto: 'Cobertura parcial', tono: 'parcial', icono: IC.reloj };
  return { texto: 'Sin cobertura / Indeterminado', tono: 'indeterminado', icono: IC.alerta };
}

function nombreMetricaAlertaUi(m) {
  return {
    ramExclusivaBytes: 'RAM exclusiva',
    ramUnionBytes: 'RAM total con compartida',
    discoLogicoBytes: 'Disco lógico',
    tokensEntrada: 'Tokens de entrada',
    tokensSalida: 'Tokens de salida',
    tokensEfectivos: 'Tokens efectivos',
  }[m] || m;
}

function borradorDesdeConfigAlertas(cfg) {
  const c = cfg || {};
  const aMib = (b) => (b && Number(b) > 0 ? String(Math.round((Number(b) / (1024 * 1024)) * 10) / 10) : '');
  const aInt = (v) => (v && Number(v) > 0 ? String(Math.round(Number(v))) : '');
  return {
    habilitadas: !!c.habilitadas,
    incluirIgualdad: !!c.incluirIgualdad,
    alertarEnMinimoAtestiguado: !!c.alertarEnMinimoAtestiguado,
    ramMib: aMib(c.ramExclusivaBytes),
    discoMib: aMib(c.discoLogicoBytes),
    tokensEntrada: aInt(c.tokensEntrada),
    tokensSalida: aInt(c.tokensSalida),
    tokensEfectivos: aInt(c.tokensEfectivos),
  };
}

function rangoPeriodoRecursosMs(rango) {
  const ahora = Date.now();
  if (rango === '1h') return { desdeMs: ahora - 3600_000, hastaMs: ahora };
  if (rango === '24h') return { desdeMs: ahora - 24 * 3600_000, hastaMs: ahora };
  return { desdeMs: null, hastaMs: null };
}

async function cargarRecursosFlujo(flujoId, { conservarBorrador = false } = {}) {
  if (!flujoId) return;
  RECURSOS_UI.cargando = true;
  RECURSOS_UI.error = '';
  pintarRecursosFlujo();
  try {
    await sincronizarDefinicionesFlujosV2();
    const { desdeMs, hastaMs } = rangoPeriodoRecursosMs(RECURSOS_UI.rango);
    const r = await invoke('fabrica_recursos_flujo_cmd', {
      flujoId,
      desdeMs,
      hastaMs,
      incluirConciliacionTel: false,
    });
    if (RECURSOS_UI.flujoId !== flujoId) return;
    RECURSOS_UI.datos = r;
    if (!conservarBorrador || !RECURSOS_UI.borrador) {
      RECURSOS_UI.borrador = borradorDesdeConfigAlertas(r?.alertas?.configuracion);
    }
    if (r?.alertas) {
      registrarEstadoAlertasUi(flujoId, r?.flujoMeta?.nombre || flujoDe(flujoId)?.nombre, r.alertas);
    }
  } catch (e) {
    if (RECURSOS_UI.flujoId === flujoId) {
      RECURSOS_UI.error = String(e?.message || e || 'No se pudieron consultar los recursos del flujo.');
    }
  } finally {
    if (RECURSOS_UI.flujoId === flujoId) {
      RECURSOS_UI.cargando = false;
      pintarRecursosFlujo();
    }
  }
}

function leerBorradorDesdeDomRecursos(raiz) {
  if (!raiz || !RECURSOS_UI.borrador) return;
  for (const inp of raiz.querySelectorAll('[data-rec-campo]')) {
    RECURSOS_UI.borrador[inp.dataset.recCampo] = inp.value.trim();
  }
}

async function guardarAlertasRecursosFlujo({ limpiar = false } = {}) {
  const flujoId = RECURSOS_UI.flujoId;
  if (!flujoId || RECURSOS_UI.guardando) return;
  const raiz = document.getElementById('fl-recursos');
  leerBorradorDesdeDomRecursos(raiz);
  const b = RECURSOS_UI.borrador || borradorDesdeConfigAlertas(null);

  const parsearPositivo = (txt, nombre, esEntero = false) => {
    if (!txt) return null;
    const num = Number(txt);
    if (!Number.isFinite(num) || num < 0 || (esEntero && !Number.isInteger(num))) {
      throw new Error(`Revisa el umbral de ${nombre}: usa un número válido mayor o igual a cero.`);
    }
    return num > 0 ? num : null;
  };

  let configurar;
  try {
    if (limpiar) {
      configurar = { limpiar: true };
    } else {
      const ramMib = parsearPositivo(b.ramMib, 'RAM (MiB)');
      const discoMib = parsearPositivo(b.discoMib, 'Disco (MiB)');
      const tokIn = parsearPositivo(b.tokensEntrada, 'Tokens de entrada', true);
      const tokOut = parsearPositivo(b.tokensSalida, 'Tokens de salida', true);
      const tokEf = parsearPositivo(b.tokensEfectivos, 'Tokens efectivos', true);
      const hayAlgunUmbral = [ramMib, discoMib, tokIn, tokOut, tokEf].some((v) => v !== null);
      configurar = {
        habilitadas: b.habilitadas || hayAlgunUmbral ? b.habilitadas : false,
        incluirIgualdad: !!b.incluirIgualdad,
        alertarEnMinimoAtestiguado: !!b.alertarEnMinimoAtestiguado,
        ramExclusivaBytes: ramMib !== null ? Math.round(ramMib * 1024 * 1024) : null,
        discoLogicoBytes: discoMib !== null ? Math.round(discoMib * 1024 * 1024) : null,
        tokensEntrada: tokIn,
        tokensSalida: tokOut,
        tokensEfectivos: tokEf,
      };
    }
  } catch (err) {
    tostada(err.message, 3800);
    return;
  }

  RECURSOS_UI.guardando = true;
  pintarRecursosFlujo();
  try {
    const r = await invoke('fabrica_alertas_flujo_cmd', {
      flujoId,
      accion: 'configurar',
      configurar,
    });
    if (RECURSOS_UI.flujoId !== flujoId) return;
    RECURSOS_UI.huellasNotificadas.delete(flujoId);
    RECURSOS_UI.borrador = borradorDesdeConfigAlertas(r?.configuracion);
    if (r?.evaluacion) {
      registrarEstadoAlertasUi(flujoId, flujoDe(flujoId)?.nombre, r.evaluacion);
    }
    await cargarRecursosFlujo(flujoId, { conservarBorrador: false });
    tostada(limpiar ? 'Alertas informativas restablecidas' : 'Alertas informativas actualizadas', 2400);
  } catch (e) {
    tostada(`No se pudieron guardar las alertas: ${e?.message || e}`, 4200);
  } finally {
    if (RECURSOS_UI.flujoId === flujoId) {
      RECURSOS_UI.guardando = false;
      pintarRecursosFlujo();
    }
  }
}

function interruptorRecursosHtml(clave, activo, etiqueta, sub = '') {
  return `<button type="button" class="fl-rec-switch-fila" role="switch" aria-checked="${activo ? 'true' : 'false'}" data-rec-sw="${esc(clave)}">
    <span class="fl-rec-switch-txt"><b>${esc(etiqueta)}</b>${sub ? `<small>${esc(sub)}</small>` : ''}</span>
    <span class="fl-rec-switch-pista${activo ? ' on' : ''}" aria-hidden="true"><i class="fl-rec-switch-pulgar"></i></span>
  </button>`;
}

function cuerpoRecursosFlujoHtml() {
  if (RECURSOS_UI.error) {
    return `<div class="fl-rec-estado-caja" role="status">
      <span class="fl-rec-ic-estado" data-tono="alerta" aria-hidden="true">${IC.alerta}</span>
      <div><b>No se pudieron cargar los recursos</b><p>${esc(RECURSOS_UI.error)}</p></div>
    </div>`;
  }
  const d = RECURSOS_UI.datos;
  if (!d) {
    return `<div class="fl-rec-estado-caja" role="status">
      <span class="fl-rec-ic-estado" aria-hidden="true">${IC.reloj}</span>
      <div><b>Consultando recursos del flujo…</b><p>Midiendo procesos alojados, artefactos en disco y registro de turnos.</p></div>
    </div>`;
  }

  const mem = d.memoria || {};
  const cobMem = etiquetaCoberturaUi(mem.cobertura);
  const dis = d.disco || {};
  const disExc = dis.exclusivo || {};
  const disComp = dis.compartido || {};
  const cobDis = etiquetaCoberturaUi(dis.cobertura);

  const tok = d.tokens || {};
  const tokUni = tok.union || {};
  const tokComp = tok.compartido || {};
  const cobTok = etiquetaCoberturaUi(tok.cobertura?.estado);
  const tIn = formatearContadorTokenUi(tokUni.entrada);
  const tOut = formatearContadorTokenUi(tokUni.salida);
  const tCr = formatearContadorTokenUi(tokUni.cacheLectura);
  const tCw = formatearContadorTokenUi(tokUni.cacheEscritura);
  const tEf = formatearContadorTokenUi(tokUni.tokensEfectivos, { esDecimal: true });
  const fuentesTxt = Array.isArray(tok.fuentesObservadas) && tok.fuentesObservadas.length
    ? tok.fuentesObservadas.join(', ')
    : (tok.fuentePrimaria || 'registro_fabrica_daemon');

  const al = d.alertas || {};
  const b = RECURSOS_UI.borrador || borradorDesdeConfigAlertas(al.configuracion);
  const metricasAl = Array.isArray(al.metricas) ? al.metricas : [];
  const pillEstado = (est) => {
    const mapa = {
      alerta: { txt: 'Alerta informativa', tono: 'alerta', ic: IC.alerta },
      sano: { txt: 'Bajo umbral', tono: 'sano', ic: IC.check },
      indeterminado: { txt: 'Indeterminado', tono: 'indeterminado', ic: IC.reloj },
    }[est] || { txt: 'Sin evaluar', tono: 'indeterminado', ic: IC.reloj };
    return `<span class="fl-rec-pill" data-tono="${mapa.tono}">${mapa.ic}<span>${esc(mapa.txt)}</span></span>`;
  };

  return `<div class="fl-rec-barra-periodo">
      <div class="segmentado" role="radiogroup" aria-label="Periodo de tokens">
        ${[
          ['todo', 'Todo el historial'],
          ['24h', 'Últimas 24 h'],
          ['1h', 'Última hora'],
        ].map(([k, lbl]) => `<button type="button" role="radio" aria-checked="${RECURSOS_UI.rango === k ? 'true' : 'false'}" class="${RECURSOS_UI.rango === k ? 'activo' : ''}" data-rec-rango="${k}">${esc(lbl)}</button>`).join('')}
      </div>
      <button type="button" class="boton" data-rec-acc="recargar" aria-label="Actualizar medición de recursos"${RECURSOS_UI.cargando ? ' disabled' : ''}>${IC.recargar}<span>Actualizar</span></button>
    </div>

    <div class="fl-rec-grid">
      <section class="fl-rec-card" aria-labelledby="fl-rec-mem-tit">
        <header class="fl-rec-card-cab">
          <span class="fl-rec-card-tit" id="fl-rec-mem-tit">${IC.pulso}<span>Memoria RSS</span></span>
          <span class="fl-rec-pill" data-tono="${cobMem.tono}">${cobMem.icono}<span>${esc(cobMem.texto)}</span></span>
        </header>
        <dl class="fl-rec-dl">
          <div><dt>Exclusiva actual</dt><dd>${esc(bytesLegiblesRecursos(mem.exclusivoBytes, { sufijoObservado: mem.cobertura === 'completa' }))}</dd><small>${enteroTabulado(mem.procesosExclusivos)} proceso${mem.procesosExclusivos === 1 ? '' : 's'} propio${mem.procesosExclusivos === 1 ? '' : 's'}</small></div>
          <div><dt>Compartida actual</dt><dd>${esc(bytesLegiblesRecursos(mem.compartidoBytes, { sufijoObservado: mem.cobertura === 'completa' }))}</dd><small>${enteroTabulado(mem.procesosCompartidos)} motor${mem.procesosCompartidos === 1 ? '' : 'es'} compartido${mem.procesosCompartidos === 1 ? '' : 's'}</small></div>
          <div><dt>Pico exclusivo observado</dt><dd>${esc(bytesLegiblesRecursos(mem.picoObservadoExclusivoBytes, { sufijoObservado: mem.cobertura === 'completa' }))}</dd><small>Cortes simultáneos completos: ${enteroTabulado(mem.cortesObservados)}</small></div>
          <div><dt>Pico con compartida</dt><dd>${esc(bytesLegiblesRecursos(mem.picoObservadoUnionBytes, { sufijoObservado: mem.cobertura === 'completa' }))}</dd><small>${mem.cortesParciales ? `${enteroTabulado(mem.cortesParciales)} corte${mem.cortesParciales === 1 ? '' : 's'} parcial${mem.cortesParciales === 1 ? '' : 'es'}` : 'Sin cortes parciales'}</small></div>
        </dl>
      </section>

      <section class="fl-rec-card" aria-labelledby="fl-rec-dis-tit">
        <header class="fl-rec-card-cab">
          <span class="fl-rec-card-tit" id="fl-rec-dis-tit">${IC.uso}<span>Disco</span></span>
          <span class="fl-rec-pill" data-tono="${cobDis.tono}">${cobDis.icono}<span>${esc(cobDis.texto)}</span></span>
        </header>
        <dl class="fl-rec-dl">
          <div><dt>Lógico exclusivo</dt><dd>${esc(bytesLegiblesRecursos(disExc.bytesLogicosMedidos, { sufijoObservado: true }))}</dd><small>${enteroTabulado(disExc.archivosMedidos)} archivo${disExc.archivosMedidos === 1 ? '' : 's'} del flujo</small></div>
          <div><dt>Asignado en bloques</dt><dd>${esc(bytesLegiblesRecursos(disExc.bytesAsignadosMedidos, { sufijoObservado: true }))}</dd><small>Bloques físicos en disco</small></div>
          <div><dt>Estimado en memoria</dt><dd>${disExc.bytesEstimados > 0 ? `${esc(bytesLegiblesRecursos(disExc.bytesEstimados))} estimado` : '0 B'}</dd><small>${dis.rutasFaltantes ? `${enteroTabulado(dis.rutasFaltantes)} ruta${dis.rutasFaltantes === 1 ? '' : 's'} faltante${dis.rutasFaltantes === 1 ? '' : 's'}` : 'Sin rutas pendientes'}</small></div>
          <div><dt>Compartido agregado</dt><dd>${esc(bytesLegiblesRecursos(disComp.bytesLogicosMedidos, { sufijoObservado: true }))}</dd><small>${enteroTabulado(disComp.archivosMedidos)} archivo${disComp.archivosMedidos === 1 ? '' : 's'}${disComp.enlacesDurosDeduplicados ? ` · ${enteroTabulado(disComp.enlacesDurosDeduplicados)} enlaces deduplicados` : ''}</small></div>
        </dl>
      </section>
    </div>

    <section class="fl-rec-card" aria-labelledby="fl-rec-tok-tit">
      <header class="fl-rec-card-cab">
        <span class="fl-rec-card-tit" id="fl-rec-tok-tit">${IC.reloj}<span>Tokens en periodo</span></span>
        <span class="fl-rec-pill" data-tono="${cobTok.tono}">${cobTok.icono}<span>${esc(cobTok.texto)}</span></span>
      </header>
      <dl class="fl-rec-dl fl-rec-dl-tokens">
        <div><dt>Entrada</dt><dd>${esc(tIn.principal)}</dd><small>${esc(tIn.nota)}</small></div>
        <div><dt>Salida</dt><dd>${esc(tOut.principal)}</dd><small>${esc(tOut.nota)}</small></div>
        <div><dt>Caché lectura</dt><dd>${esc(tCr.principal)}</dd><small>${esc(tCr.nota)}</small></div>
        <div><dt>Caché escritura</dt><dd>${esc(tCw.principal)}</dd><small>${esc(tCw.nota)}</small></div>
        <div><dt>Tokens efectivos</dt><dd>${esc(tEf.principal)}</dd><small>${esc(tEf.nota)}</small></div>
        <div><dt>Fuente y turnos</dt><dd>${enteroTabulado(tok.cobertura?.turnosAtribuibles)} / ${enteroTabulado(tok.cobertura?.turnosIdentificados)} turnos</dd><small>Fuente: ${esc(fuentesTxt)}${tokComp.turnos ? ` · ${enteroTabulado(tokComp.turnos)} compartido${tokComp.turnos === 1 ? '' : 's'}` : ''}${tok.cobertura?.conflictos ? ` · ${enteroTabulado(tok.cobertura.conflictos)} en conflicto` : ''}${tok.cobertura?.turnosSinPeriodo ? ` · ${enteroTabulado(tok.cobertura.turnosSinPeriodo)} sin periodo` : ''}</small></div>
      </dl>
    </section>

    <section class="fl-rec-card fl-rec-alertas" aria-labelledby="fl-rec-al-tit">
      <header class="fl-rec-card-cab">
        <span class="fl-rec-card-tit" id="fl-rec-al-tit">${IC.ajustes}<span>Alertas informativas</span></span>
        <div role="status" aria-live="polite">
          ${al.habilitadas
            ? (al.estadoGlobal === 'alerta' ? pillEstado('alerta') : al.estadoGlobal === 'sano' ? pillEstado('sano') : pillEstado('indeterminado'))
            : `<span class="fl-rec-pill" data-tono="indeterminado"><span>Desactivadas</span></span>`}
        </div>
      </header>
      <p class="fl-rec-microcopia">Son avisos informativos para observar el consumo del flujo: nunca detienen, pausan ni limitan el trabajo de los agentes.</p>

      ${interruptorRecursosHtml('habilitadas', b.habilitadas, 'Activar alertas informativas en este flujo', 'Muestra un indicador discreto y un aviso único cuando una métrica supere su umbral.')}

      <div class="fl-rec-campos">
        <label class="fl-rec-campo">
          <span>RAM exclusiva (MiB)</span>
          <input type="number" class="campo" min="0" step="any" inputmode="decimal" placeholder="Opcional" data-rec-campo="ramMib" value="${esc(b.ramMib)}">
        </label>
        <label class="fl-rec-campo">
          <span>Disco lógico (MiB)</span>
          <input type="number" class="campo" min="0" step="any" inputmode="decimal" placeholder="Opcional" data-rec-campo="discoMib" value="${esc(b.discoMib)}">
        </label>
        <label class="fl-rec-campo">
          <span>Tokens de entrada</span>
          <input type="number" class="campo" min="0" step="1" inputmode="numeric" placeholder="Opcional" data-rec-campo="tokensEntrada" value="${esc(b.tokensEntrada)}">
        </label>
        <label class="fl-rec-campo">
          <span>Tokens de salida</span>
          <input type="number" class="campo" min="0" step="1" inputmode="numeric" placeholder="Opcional" data-rec-campo="tokensSalida" value="${esc(b.tokensSalida)}">
        </label>
        <label class="fl-rec-campo">
          <span>Tokens efectivos</span>
          <input type="number" class="campo" min="0" step="1" inputmode="numeric" placeholder="Opcional" data-rec-campo="tokensEfectivos" value="${esc(b.tokensEfectivos)}">
        </label>
      </div>

      <div class="fl-rec-opciones-sw">
        ${interruptorRecursosHtml('incluirIgualdad', b.incluirIgualdad, 'Avisar también al empatar exactamente el umbral', 'Usa comparación mayor o igual (>=) en vez de mayor estricto (>).')}
        ${interruptorRecursosHtml('alertarEnMinimoAtestiguado', b.alertarEnMinimoAtestiguado, 'Avisar en cobertura parcial si el mínimo confirmado ya lo supera', 'Con cobertura incompleta nunca se marca bajo umbral, pero sí avisa cuando la suma observada ya lo rebasó.')}
      </div>

      ${metricasAl.length ? `<ul class="fl-rec-metricas-lista" aria-label="Evaluación actual de umbrales">
        ${metricasAl.map((m) => `<li>
          <span class="fl-rec-met-nom">${esc(nombreMetricaAlertaUi(m.metrica))}</span>
          ${pillEstado(m.estado)}
        </li>`).join('')}
      </ul>` : ''}

      <div class="fl-rec-acciones-pie">
        <button type="button" class="boton" data-rec-acc="limpiar"${RECURSOS_UI.guardando ? ' disabled' : ''}>Limpiar umbrales</button>
        <button type="button" class="boton primario" data-rec-acc="guardar"${RECURSOS_UI.guardando ? ' disabled' : ''}>${IC.check}<span>Guardar alertas</span></button>
      </div>
    </section>`;
}

function pintarRecursosFlujo() {
  const d = document.getElementById('fl-recursos');
  if (!d || !RECURSOS_UI.flujoId) return;
  const cuerpo = d.querySelector('.fl-recursos-cuerpo');
  if (!cuerpo) return;
  leerBorradorDesdeDomRecursos(cuerpo);

  const activo = d.contains(document.activeElement) ? document.activeElement : null;
  const selFoco = activo?.dataset?.recCampo
    ? `[data-rec-campo="${CSS.escape(activo.dataset.recCampo)}"]`
    : activo?.dataset?.recSw
      ? `[data-rec-sw="${CSS.escape(activo.dataset.recSw)}"]`
      : activo?.dataset?.recRango
        ? `[data-rec-rango="${CSS.escape(activo.dataset.recRango)}"]`
        : activo?.dataset?.recAcc
          ? `[data-rec-acc="${CSS.escape(activo.dataset.recAcc)}"]`
          : '';
  const cursorPos = activo?.tagName === 'INPUT' && typeof activo.selectionStart === 'number' ? activo.selectionStart : null;
  const arriba = cuerpo.scrollTop;

  cuerpo.innerHTML = cuerpoRecursosFlujoHtml();
  cuerpo.scrollTop = arriba;
  if (selFoco) {
    const dest = d.querySelector(`${selFoco}:not([disabled])`);
    if (dest) {
      dest.focus({ preventScroll: true });
      if (cursorPos !== null && typeof dest.setSelectionRange === 'function') {
        try { dest.setSelectionRange(cursorPos, cursorPos); } catch (_) {}
      }
    }
  }
}

function cerrarRecursosFlujo() {
  document.getElementById('fl-recursos')?.remove();
  const volver = RECURSOS_UI.volverA;
  Object.assign(RECURSOS_UI, {
    flujoId: '',
    cargando: false,
    guardando: false,
    error: '',
    datos: null,
    borrador: null,
    volverA: null,
  });
  volver?.focus?.({ preventScroll: true });
}

async function abrirRecursosFlujo(flujoId) {
  const f = flujoDe(flujoId);
  if (!f) return;
  cerrarCorridas();
  cerrarTraspasoFlujo();
  cerrarRecursosFlujo();
  Object.assign(RECURSOS_UI, {
    flujoId: f.id,
    rango: RECURSOS_UI.rango || 'todo',
    volverA: document.activeElement,
    datos: null,
    borrador: null,
    error: '',
  });

  const d = document.createElement('aside');
  d.id = 'fl-recursos';
  d.className = 'fl-recursos';
  d.setAttribute('role', 'dialog');
  d.setAttribute('aria-modal', 'false');
  d.setAttribute('aria-labelledby', 'fl-recursos-tit');
  d.innerHTML = `<header class="fl-recursos-cab">
      <div class="fl-recursos-tit-wrap">
        <span class="fl-recursos-ic" aria-hidden="true">${IC.uso}</span>
        <h2 id="fl-recursos-tit">Recursos de «${esc(f.nombre)}»</h2>
      </div>
      <button type="button" class="icono" data-rec-acc="cerrar" aria-label="Cerrar recursos del flujo">${IC.cerrar}</button>
    </header>
    <div class="fl-recursos-cuerpo desplazable"></div>`;

  d.addEventListener('click', (e) => {
    const sw = e.target.closest('[data-rec-sw]');
    if (sw) {
      leerBorradorDesdeDomRecursos(d);
      const k = sw.dataset.recSw;
      if (RECURSOS_UI.borrador && k in RECURSOS_UI.borrador) {
        RECURSOS_UI.borrador[k] = !RECURSOS_UI.borrador[k];
        pintarRecursosFlujo();
      }
      return;
    }
    const rg = e.target.closest('[data-rec-rango]');
    if (rg) {
      const nuevo = rg.dataset.recRango;
      if (nuevo && nuevo !== RECURSOS_UI.rango) {
        leerBorradorDesdeDomRecursos(d);
        RECURSOS_UI.rango = nuevo;
        void cargarRecursosFlujo(RECURSOS_UI.flujoId, { conservarBorrador: true });
      }
      return;
    }
    const acc = e.target.closest('[data-rec-acc]')?.dataset.recAcc;
    if (!acc) return;
    if (acc === 'cerrar') return cerrarRecursosFlujo();
    if (acc === 'recargar') {
      leerBorradorDesdeDomRecursos(d);
      return void cargarRecursosFlujo(RECURSOS_UI.flujoId, { conservarBorrador: true });
    }
    if (acc === 'guardar') return void guardarAlertasRecursosFlujo({ limpiar: false });
    if (acc === 'limpiar') return void guardarAlertasRecursosFlujo({ limpiar: true });
  });

  d.addEventListener('input', (e) => {
    const inp = e.target.closest('[data-rec-campo]');
    if (inp && RECURSOS_UI.borrador) {
      RECURSOS_UI.borrador[inp.dataset.recCampo] = inp.value.trim();
      if (inp.value.trim() && !RECURSOS_UI.borrador.habilitadas) {
        RECURSOS_UI.borrador.habilitadas = true;
        const sw = d.querySelector('[data-rec-sw="habilitadas"]');
        if (sw) {
          sw.setAttribute('aria-checked', 'true');
          sw.querySelector('.fl-rec-switch-pista')?.classList.add('on');
        }
      }
    }
  });

  d.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      cerrarRecursosFlujo();
    }
  });

  document.body.appendChild(d);
  pintarRecursosFlujo();
  d.querySelector('[data-rec-acc="cerrar"]')?.focus({ preventScroll: true });
  await cargarRecursosFlujo(f.id);
}

const TRASPASO_UI = {
  flujoId: '',
  cargando: false,
  operando: false,
  error: '',
  avisoBloqueo: '',
  vistaPrevia: null,
  estado: null,
  destinoNodoId: '',
  objetivo: '',
  decisiones: '',
  pendientes: '',
  rutaDevoluciones: '',
  volverA: null,
  opEjecutarPendiente: null,
  opRevertirPendiente: null,
  estadoPorFlujo: new Map(),
};

function esRechazoDefinitivoTraspasoUi(msg) {
  return (
    msg.includes('CONFLICTO_REV') ||
    msg.includes('CONFLICTO_ID') ||
    msg.includes('REVERSION_INVALIDADA_POR_ACTIVIDAD_POSTERIOR') ||
    msg.includes('COMPUERTA_TERCER_REGRESO') ||
    msg.includes('[Seguridad]') ||
    msg.includes('DAEMON_LOCKED') ||
    msg.includes('AUTH_LOCKED') ||
    msg.includes('INTEGRIDAD_TRASPASO_CORRUPTA')
  );
}

function obtenerOperacionIdPendienteUi(campo, claveTupla) {
  const actual = TRASPASO_UI[campo];
  if (actual && actual.clave === claveTupla && actual.operacionId) {
    return actual.operacionId;
  }
  const nuevo = uuidOperacionTraspasoUi();
  TRASPASO_UI[campo] = { clave: claveTupla, operacionId: nuevo };
  return nuevo;
}

function uuidOperacionTraspasoUi() {
  if (globalThis.crypto && typeof globalThis.crypto.randomUUID === 'function') {
    return globalThis.crypto.randomUUID().toLowerCase();
  }
  const bytes = new Uint8Array(16);
  if (globalThis.crypto && typeof globalThis.crypto.getRandomValues === 'function') {
    globalThis.crypto.getRandomValues(bytes);
  } else {
    for (let i = 0; i < 16; i++) bytes[i] = Math.floor(Math.random() * 256);
  }
  bytes[6] = (bytes[6] & 0x0f) | 0x40;
  bytes[8] = (bytes[8] & 0x3f) | 0x80;
  const hex = [...bytes].map((b) => b.toString(16).padStart(2, '0')).join('');
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}

function titularAutorizadoFlujoUi(flujoId) {
  const st = TRASPASO_UI.estadoPorFlujo.get(flujoId);
  return st && st.revisionTraspaso > 0 ? st.titularActual || null : null;
}

function revisionTraspasoFlujoUi(flujoId) {
  return Number(TRASPASO_UI.estadoPorFlujo.get(flujoId)?.revisionTraspaso) || 0;
}

function sincronizarBotonTraspasoBarra(flujoId) {
  if (!flujoId || E.vista?.tipo !== 'flujos' || FL.sel !== flujoId) return;
  const btn = document.querySelector('#vista-flujos [data-fl="traspaso-flujo"]');
  if (!btn) return;
  const rev = revisionTraspasoFlujoUi(flujoId);
  btn.classList.toggle('con-relevo', rev > 0);
  btn.setAttribute('aria-label', rev > 0 ? `Relevo del flujo (revisión ${rev})` : 'Relevo del flujo');
  let chip = btn.querySelector('.fl-trp-rev-chip');
  if (rev > 0) {
    if (!chip) {
      chip = document.createElement('small');
      chip.className = 'fl-trp-rev-chip';
      btn.appendChild(chip);
    }
    chip.textContent = `v${rev}`;
  } else if (chip) {
    chip.remove();
  }
}

function registrarEstadoTraspasoUi(flujoId, est) {
  const rev = est?.revisionTraspaso;
  if (!flujoId || !Number.isSafeInteger(rev) || rev < 0 || (est.flujoId && est.flujoId !== flujoId)) return false;
  const previo = TRASPASO_UI.estadoPorFlujo.get(flujoId);
  const titular = est.titularActual;
  if (previo && rev < previo.revisionTraspaso) return false;
  if (rev > 0) {
    if (!titular?.nodoId || !titular.rol || (titular.flujoId && titular.flujoId !== flujoId)) return false;
    if (previo?.revisionTraspaso === rev && ['nodoId', 'rol', 'chatId', 'convId'].some(
      (k) => previo.titularActual?.[k] !== titular[k])) return false;
  }
  TRASPASO_UI.estadoPorFlujo.set(flujoId, {
    revisionTraspaso: rev,
    titularActual: est.titularActual || null,
    corteVigenteReversible: est.corteVigenteReversible || null,
  });
  sincronizarBotonTraspasoBarra(flujoId);
  return true;
}

async function hidratarEstadoTraspasoFlujo(flujoId) {
  if (!flujoId) return null;
  try {
    await sincronizarDefinicionesFlujosV2();
    const r = await invoke('fabrica_traspaso_flujo_cmd', { flujoId, accion: 'estado', datos: {} });
    return r?.ok && registrarEstadoTraspasoUi(flujoId, r) ? r : null;
  } catch (e) {
    if (!comandoAusente(e)) console.warn('estado de relevo del flujo:', e);
    return null;
  }
}

listen('fabrica_traspaso_flujo', ({ payload }) => {
  if (!payload?.flujoId) return;
  void hidratarEstadoTraspasoFlujo(payload.flujoId).then((st) => {
    if (E.vista?.tipo === 'flujos' && FL.sel === payload.flujoId && typeof refrescarVistaFlujoViva === 'function') {
      refrescarVistaFlujoViva();
    }
    if (st && TRASPASO_UI.flujoId === payload.flujoId && document.getElementById('fl-traspaso') && !TRASPASO_UI.operando) {
      TRASPASO_UI.estado = st;
      void cargarVistaPreviaTraspasoFlujo(payload.flujoId, { conservarCampos: true });
    }
  });
});

function etiquetaBloqueoCorteUi(codigo) {
  return {
    reserva_sin_acuse: 'Operación en reserva (1 a 0 en cola) sin recibo final',
    acuse_incierto: 'Desenlace incierto pendiente de conciliación',
    corrida_dag_activa: 'Corrida DAG en ejecución',
    pasantes_en_vuelo: 'Pasantes en vuelo o pendientes en cola',
    relevo_chat_en_pausa: 'Retención o relevo técnico de chat en pausa',
    contradiccion_dueno_legado: 'Contradicción de dueño legado sin versión',
    compuerta_tercer_regreso: 'Compuerta de 3.er regreso abierta',
    evidencia_faltante: 'Evidencia requerida no verificada',
    destino_invalido: 'Destino de relevo inválido o ausente',
    destino_no_limpio: 'El orquestador destino no está limpio',
    ampliacion_permisos: 'El destino amplía el techo de permisos',
  }[codigo] || codigo;
}

function leerCamposDomTraspaso(raiz) {
  const scope = raiz || document.getElementById('fl-traspaso');
  if (!scope) return;
  for (const nombre of ['objetivo', 'decisiones', 'pendientes', 'rutaDevoluciones']) {
    const campo = scope.querySelector('[data-trp-campo="' + nombre + '"]');
    if (campo) TRASPASO_UI[nombre] = nombre === 'rutaDevoluciones' ? campo.value.trim() : campo.value;
  }
}

function notasTraspasoUi() {
  const lineas = (texto) => texto.split('\n').map((s) => s.trim()).filter(Boolean);
  return { decisiones: lineas(TRASPASO_UI.decisiones), pendientes_ordenados: lineas(TRASPASO_UI.pendientes) };
}

async function cargarVistaPreviaTraspasoFlujo(flujoId, { conservarCampos = false } = {}) {
  if (!flujoId) return;
  TRASPASO_UI.cargando = true;
  TRASPASO_UI.error = '';
  pintarTraspasoFlujo();
  try {
    await sincronizarDefinicionesFlujosV2();
    const datos = notasTraspasoUi();
    if (TRASPASO_UI.destinoNodoId) datos.destino_nodo_id = TRASPASO_UI.destinoNodoId;
    if (TRASPASO_UI.rutaDevoluciones) datos.ruta_devoluciones = TRASPASO_UI.rutaDevoluciones;
    if (TRASPASO_UI.objetivo.trim()) datos.objetivo = TRASPASO_UI.objetivo.trim();
    const [prev, est] = await Promise.all([
      invoke('fabrica_traspaso_flujo_cmd', { flujoId, accion: 'previsualizar', datos }),
      invoke('fabrica_traspaso_flujo_cmd', { flujoId, accion: 'estado', datos: {} }),
    ]);
    if (TRASPASO_UI.flujoId !== flujoId) return;
    if (!est?.ok || !registrarEstadoTraspasoUi(flujoId, est) || prev?.revisionTraspaso !== est.revisionTraspaso) {
      TRASPASO_UI.vistaPrevia = null;
      throw new Error('La revisión del flujo cambió. Actualiza la vista previa para continuar.');
    }
    TRASPASO_UI.vistaPrevia = prev;
    TRASPASO_UI.estado = est;
    const paq = prev?.paqueteTraspaso || {};
    if (!conservarCampos && !TRASPASO_UI.objetivo.trim() && typeof paq.objetivo === 'string') {
      TRASPASO_UI.objetivo = paq.objetivo;
    }
    if (!TRASPASO_UI.destinoNodoId && paq.destinoCandidato?.nodoId) {
      TRASPASO_UI.destinoNodoId = paq.destinoCandidato.nodoId;
    }
  } catch (e) {
    if (TRASPASO_UI.flujoId !== flujoId) return;
    TRASPASO_UI.error = String(e?.message || e || 'No se pudo capturar la vista previa del relevo.');
  } finally {
    if (TRASPASO_UI.flujoId === flujoId) {
      TRASPASO_UI.cargando = false;
      pintarTraspasoFlujo();
    }
  }
}

async function ejecutarCorteTraspasoUi() {
  const flujoId = TRASPASO_UI.flujoId;
  const prev = TRASPASO_UI.vistaPrevia;
  if (!flujoId || !prev || TRASPASO_UI.operando) return;
  leerCamposDomTraspaso();
  const objetivo = TRASPASO_UI.objetivo.trim();
  if (!objetivo) {
    tostada('Escribe el objetivo del encargo antes de confirmar el relevo.', 3600);
    document.querySelector('#fl-traspaso [data-trp-campo="objetivo"]')?.focus();
    return;
  }
  const destId = TRASPASO_UI.destinoNodoId || prev.paqueteTraspaso?.destinoCandidato?.nodoId || '';
  if (!destId) {
    tostada('Selecciona un orquestador destino limpio.', 3600);
    return;
  }
  const rutaDev = TRASPASO_UI.rutaDevoluciones || '';
  const claveIntencion = JSON.stringify([
    flujoId,
    String(prev.tokenCorte || ''),
    Number(prev.revisionTraspaso) || 0,
    destId,
    objetivo,
    notasTraspasoUi(),
    rutaDev,
  ]);
  const opId = obtenerOperacionIdPendienteUi('opEjecutarPendiente', claveIntencion);
  TRASPASO_UI.operando = true;
  TRASPASO_UI.error = '';
  TRASPASO_UI.avisoBloqueo = '';
  pintarTraspasoFlujo();
  try {
    const datos = {
      operacion_id: opId,
      token_corte: prev.tokenCorte,
      corte_revision: prev.revisionTraspaso,
      destino_nodo_id: destId,
      objetivo,
      ...notasTraspasoUi(),
    };
    if (rutaDev) datos.ruta_devoluciones = rutaDev;
    const r = await invoke('fabrica_traspaso_flujo_cmd', { flujoId, accion: 'ejecutar', datos });
    TRASPASO_UI.opEjecutarPendiente = null;
    if (r?.aplicado === false) {
      TRASPASO_UI.avisoBloqueo = 'El corte quedó retenido porque existen bloqueos activos. No se alteró la titularidad.';
      tostada('Relevo retenido: revisa los bloqueos activos.', 4200);
    } else if (r?.aplicado === true) {
      tostada(`Relevo confirmado a «${r.titularActual?.nombre || r.titularActual?.rol || destId}» (v${r.revisionTraspaso})`, 4000);
    }
    await cargarVistaPreviaTraspasoFlujo(flujoId, { conservarCampos: true });
    if (E.vista?.tipo === 'flujos' && FL.sel === flujoId) pintarFlujos(flujoId);
  } catch (e) {
    const msg = String(e?.message || e || 'No se pudo confirmar el relevo.');
    if (esRechazoDefinitivoTraspasoUi(msg)) {
      TRASPASO_UI.opEjecutarPendiente = null;
    }
    TRASPASO_UI.error = msg;
    tostada(msg, 4600);
    if (msg.includes('CONFLICTO_REV')) {
      await cargarVistaPreviaTraspasoFlujo(flujoId, { conservarCampos: true });
    }
  } finally {
    TRASPASO_UI.operando = false;
    pintarTraspasoFlujo();
  }
}

async function revertirCorteTraspasoUi() {
  const flujoId = TRASPASO_UI.flujoId;
  const revCorte = TRASPASO_UI.estado?.corteVigenteReversible;
  if (!flujoId || !revCorte || TRASPASO_UI.operando) return;
  leerCamposDomTraspaso();
  const rutaDev = TRASPASO_UI.rutaDevoluciones || '';
  const claveIntencion = JSON.stringify([
    flujoId,
    String(revCorte.traspasoId || ''),
    Number(revCorte.revision) || 0,
    rutaDev,
  ]);
  const opId = obtenerOperacionIdPendienteUi('opRevertirPendiente', claveIntencion);
  TRASPASO_UI.operando = true;
  TRASPASO_UI.error = '';
  TRASPASO_UI.avisoBloqueo = '';
  pintarTraspasoFlujo();
  try {
    const datos = {
      operacion_id: opId,
      traspaso_id: revCorte.traspasoId,
      revision_esperada: revCorte.revision,
    };
    if (rutaDev) datos.ruta_devoluciones = rutaDev;
    const r = await invoke('fabrica_traspaso_flujo_cmd', { flujoId, accion: 'revertir', datos });
    TRASPASO_UI.opRevertirPendiente = null;
    if (r?.aplicado === true) {
      TRASPASO_UI.destinoNodoId = '';
      tostada(`Relevo revertido a «${r.titularActual?.nombre || r.titularActual?.rol || 'origen'}» (v${r.revisionTraspaso})`, 4000);
    }
    await cargarVistaPreviaTraspasoFlujo(flujoId, { conservarCampos: true });
    if (E.vista?.tipo === 'flujos' && FL.sel === flujoId) pintarFlujos(flujoId);
  } catch (e) {
    const msg = String(e?.message || e || 'No se pudo revertir el relevo.');
    if (esRechazoDefinitivoTraspasoUi(msg)) {
      TRASPASO_UI.opRevertirPendiente = null;
    }
    TRASPASO_UI.error = msg;
    tostada(msg, 4800);
  } finally {
    TRASPASO_UI.operando = false;
    pintarTraspasoFlujo();
  }
}

function cuerpoTraspasoFlujoHtml() {
  if (TRASPASO_UI.cargando && !TRASPASO_UI.vistaPrevia) {
    return `<div class="fl-rec-estado-caja" role="status">
      <span class="fl-rec-ic-estado">${IC.reloj}</span>
      <div><b>Capturando instantánea sin efectos</b><p>Inspeccionando titularidad, base Git, diario de acuses y candidatos limpios…</p></div>
    </div>`;
  }
  if (TRASPASO_UI.error && !TRASPASO_UI.vistaPrevia) {
    return `<div class="fl-rec-estado-caja" data-tono="alerta" role="status">
      <span class="fl-rec-ic-estado" data-tono="alerta">${IC.alerta}</span>
      <div>
        <b>No se pudo previsualizar el relevo</b>
        <p>${esc(TRASPASO_UI.error)}</p>
        <div class="fl-trp-inline-acc"><button type="button" class="boton" data-trp-acc="recargar">${IC.recargar}<span>Reintentar</span></button></div>
      </div>
    </div>`;
  }

  const prev = TRASPASO_UI.vistaPrevia || {};
  const paq = prev.paqueteTraspaso || {};
  const titular = prev.titularActual || paq.origen || {};
  const git = paq.baseGit || {};
  const colas = paq.colasAcuses || {};
  const dag = colas.actividadDag || {};
  const dev = paq.devoluciones || {};
  const bloqueos = Array.isArray(prev.bloqueosCorte) ? prev.bloqueosCorte : [];
  const candidatos = Array.isArray(paq.candidatosEvaluados) ? paq.candidatosEvaluados : [];
  const revActual = Number(prev.revisionTraspaso) || 0;
  const apto = prev.aptoParaCorte === true;
  const revCorte = TRASPASO_UI.estado?.corteVigenteReversible || null;
  const selDest = TRASPASO_UI.destinoNodoId || paq.destinoCandidato?.nodoId || '';

  const nPend = Array.isArray(colas.pendientes) ? colas.pendientes.length : 0;
  const nRes = Array.isArray(colas.reservadosSinAcuse) ? colas.reservadosSinAcuse.length : 0;
  const nInc = Array.isArray(colas.inciertos) ? colas.inciertos.length : 0;
  const nApl = Array.isArray(colas.aplicadosConRecibo) ? colas.aplicadosConRecibo.length : 0;
  const nRet = Array.isArray(colas.retiradosAcreditados) ? colas.retiradosAcreditados.length : 0;
  const nContradicciones = Array.isArray(colas.contradiccionesG4d) ? colas.contradiccionesG4d.length : 0;
  const nDag = Array.isArray(dag.corridasVivas) ? dag.corridasVivas.length : 0;
  const nPas = (Number(dag.colaPasantes?.enCurso) || 0) + (Number(dag.colaPasantes?.totalPendientes) || 0);
  const nDetener = Array.isArray(colas.pausas?.detenerExplicito) ? colas.pausas.detenerExplicito.length : 0;
  const nPausaTec = (Array.isArray(colas.pausas?.pausaTecnica) ? colas.pausas.pausaTecnica.length : 0)
    + (Array.isArray(colas.pausas?.relevoChatEnPausa) ? colas.pausas.relevoChatEnPausa.length : 0)
    + (Array.isArray(colas.pausas?.pausaLegada) ? colas.pausas.pausaLegada.length : 0);

  const shaCorto = git.headSha ? git.headSha.slice(0, 12) : 'Sin commit';
  const estadoGitTxt = !git.esRepositorioGit
    ? 'Sin repositorio Git'
    : git.limpio
      ? 'Copia limpia'
      : `${enteroTabulado(git.totalSucios || 0)} cambio${git.totalSucios === 1 ? '' : 's'} local${git.totalSucios === 1 ? '' : 'es'}`;

  return `<div class="fl-rec-barra-periodo">
      <div class="fl-trp-estado-fila" role="status">
        <span class="fl-rec-pill" data-tono="sano">${IC.escudo}<span>Vista previa sin efectos</span></span>
        <span class="fl-rec-pill"><span class="fl-trp-num">Revisión ${enteroTabulado(revActual)}</span></span>
      </div>
      <button type="button" class="boton" data-trp-acc="recargar" title="Recapturar instantánea sin mutar estado"${TRASPASO_UI.cargando || TRASPASO_UI.operando ? ' disabled' : ''}>${IC.recargar}<span>Recapturar</span></button>
    </div>

    ${TRASPASO_UI.error ? `<div class="fl-rec-estado-caja" data-tono="alerta" role="status">
      <span class="fl-rec-ic-estado" data-tono="alerta">${IC.alerta}</span>
      <div><b>Operación rechazada</b><p>${esc(TRASPASO_UI.error)}</p></div>
    </div>` : ''}

    ${TRASPASO_UI.avisoBloqueo ? `<div class="fl-rec-estado-caja" data-tono="alerta" role="status">
      <span class="fl-rec-ic-estado" data-tono="alerta">${IC.alerta}</span>
      <div><b>Corte pendiente</b><p>${esc(TRASPASO_UI.avisoBloqueo)}</p></div>
    </div>` : ''}

    <div class="fl-rec-grid">
      <section class="fl-rec-card" aria-label="Titular actual del encargo">
        <header class="fl-rec-card-cab">
          <span class="fl-rec-card-tit">${IC.rolOrquestador}<span>Titular actual</span></span>
          <span class="fl-rec-pill" data-tono="sano">${IC.check}<span>Único dueño</span></span>
        </header>
        <dl class="fl-rec-dl">
          <div><dt>Rol / Nodo</dt><dd>${esc(titular.nombre || titular.rol || titular.nodoId || 'Orquestador')}</dd><small>${esc(titular.rol || titular.nodoId || '')}</small></div>
          <div><dt>Proveedor y techo</dt><dd>${esc(titular.proveedor || 'claude')}</dd><small>${esc(titular.modoEfectivo || 'default')}</small></div>
          <div><dt>Vínculo de chat</dt><dd>${esc(titular.chatId || titular.convId || 'Sin sesión abierta')}</dd><small>${titular.hiloId ? `Hilo ${esc(titular.hiloId)}` : 'Persistente'}</small></div>
          <div><dt>Desde revisión</dt><dd>${enteroTabulado(titular.desdeRevision || 0)}</dd><small>${titular.traspasoId ? esc(titular.traspasoId) : 'Definición base'}</small></div>
        </dl>
      </section>

      <section class="fl-rec-card" aria-label="Base Git del flujo">
        <header class="fl-rec-card-cab">
          <span class="fl-rec-card-tit">${IC.rama}<span>Base Git</span></span>
          <span class="fl-rec-pill" data-tono="${git.esRepositorioGit && git.limpio ? 'sano' : 'parcial'}">${git.esRepositorioGit && git.limpio ? IC.check : IC.reloj}<span>${esc(estadoGitTxt)}</span></span>
        </header>
        <dl class="fl-rec-dl">
          <div><dt>Rama</dt><dd>${esc(git.rama || (git.headDesacoplado ? 'HEAD desacoplado' : 'Sin rama'))}</dd><small>${git.esRepositorioGit ? 'Repositorio verificado' : 'Fuera de Git'}</small></div>
          <div><dt>Commit HEAD</dt><dd title="${esc(git.headSha || '')}">${esc(shaCorto)}</dd><small>${git.headSha ? `${git.headSha.length} hex` : 'Sin HEAD'}</small></div>
          <div><dt>Modificados</dt><dd>${enteroTabulado(git.modificados || 0)}</dd><small>En stage: ${enteroTabulado(git.enStage || 0)}</small></div>
          <div><dt>Sin seguimiento</dt><dd>${enteroTabulado(git.sinSeguimiento || 0)}</dd><small>Total sucios: ${enteroTabulado(git.totalSucios || 0)}</small></div>
        </dl>
      </section>
    </div>

    <section class="fl-rec-card" aria-label="Selección de orquestador destino limpio">
      <header class="fl-rec-card-cab">
        <span class="fl-rec-card-tit">${IC.relevo}<span>Orquestador destino limpio</span></span>
        <span class="fl-rec-pill" data-tono="${paq.candidatosLimpios?.length ? 'sano' : 'parcial'}">${enteroTabulado(paq.candidatosLimpios?.length || 0)} disponible${paq.candidatosLimpios?.length === 1 ? '' : 's'}</span>
      </header>
      <p class="fl-rec-microcopia">El destino debe pertenecer a la misma copia verificada, estar libre de turnos o reservas previas y no ampliar el techo de permisos. Ningún nodo ni historial anterior se archiva ni se borra.</p>
      ${candidatos.length ? `<div class="fl-trp-radios" role="radiogroup" aria-label="Candidatos a nuevo orquestador">
        ${candidatos.map((c) => {
          const on = c.nodoId === selDest;
          const motivos = [];
          if (!c.cwdCompatible) motivos.push('carpeta distinta');
          if (!c.limpio && Array.isArray(c.motivosNoLimpio)) motivos.push(...c.motivosNoLimpio);
          if (c.ampliaPermisos) motivos.push('amplía permisos');
          return `<button type="button" class="fl-trp-radio${on ? ' on' : ''}${c.elegible ? '' : ' no-elegible'}" role="radio" aria-checked="${on ? 'true' : 'false'}" data-trp-dest="${esc(c.nodoId)}">
            <span class="fl-trp-radio-marca" aria-hidden="true"></span>
            <span class="fl-trp-radio-txt">
              <b>${esc(c.nombre || c.rol || c.nodoId)} <small>· ${esc(c.rol)}</small></b>
              <small>${esc(c.proveedor || 'claude')}${c.modelo ? ` · ${esc(c.modelo)}` : ''} · techo ${esc(c.modoEfectivo || 'default')}</small>
            </span>
            <span class="fl-rec-pill" data-tono="${c.elegible ? 'sano' : 'alerta'}">${c.elegible ? 'Limpio' : esc(motivos[0] || 'No apto')}</span>
          </button>`;
        }).join('')}
      </div>` : `<div class="fl-trp-vacio-cand">Agrega un segundo nodo de agente limpio al flujo en la vista Diseño para habilitar un destino de relevo.</div>`}
    </section>

    <section class="fl-rec-card" aria-label="Colas, recibos y estado de actividad">
      <header class="fl-rec-card-cab">
        <span class="fl-rec-card-tit">${IC.pulso}<span>Colas y recibos del diario</span></span>
        <span class="fl-rec-pill" data-tono="${nRes === 0 && nInc === 0 && nContradicciones === 0 && nDag === 0 && nPas === 0 ? 'sano' : 'alerta'}">${nRes === 0 && nInc === 0 && nContradicciones === 0 && nDag === 0 && nPas === 0 ? 'Sin reservas en vuelo' : 'Actividad por conciliar'}</span>
      </header>
      <p class="fl-rec-microcopia">Cero pendientes en cola nunca equivale por sí solo a un acuse: las reservas en vuelo (1 a 0) y entregas inciertas retienen el corte hasta conciliarse.</p>
      <dl class="fl-rec-dl fl-rec-dl-tokens">
        <div><dt>Pendientes</dt><dd>${enteroTabulado(nPend)}</dd><small>En orden de secuencia</small></div>
        <div><dt>En reserva sin acuse (1 a 0)</dt><dd>${enteroTabulado(nRes)}</dd><small>${nRes > 0 ? 'Bloquea corte' : 'Libre'}</small></div>
        <div><dt>Inciertos</dt><dd>${enteroTabulado(nInc)}</dd><small>${nInc > 0 ? 'Requiere conciliar' : '0 inciertos'}</small></div>
        <div><dt>Aplicados con recibo</dt><dd>${enteroTabulado(nApl)}</dd><small>Conservados en su chat</small></div>
        <div><dt>Retirados</dt><dd>${enteroTabulado(nRet)}</dd><small>Baja acreditada</small></div>
        <div><dt>DAG / Pasantes / Contradicciones</dt><dd>${enteroTabulado(nDag)} / ${enteroTabulado(nPas)} / ${enteroTabulado(nContradicciones)}</dd><small>Detener: ${enteroTabulado(nDetener)} · Técnica: ${enteroTabulado(nPausaTec)}</small></div>
      </dl>
    </section>

    <section class="fl-rec-card" aria-label="Devoluciones, bloqueos y confirmación explícita">
      <header class="fl-rec-card-cab">
        <span class="fl-rec-card-tit">${IC.huella}<span>Compuerta y confirmación de relevo</span></span>
        <span class="fl-rec-pill" data-tono="${apto ? 'sano' : 'alerta'}" role="status">${apto ? IC.check : IC.alerta}<span>${apto ? 'Apto para corte' : `${enteroTabulado(bloqueos.length)} bloqueo${bloqueos.length === 1 ? '' : 's'}`}</span></span>
      </header>

      <div class="fl-trp-campos">
        <label class="fl-rec-campo">
          <span>Objetivo del encargo para el nuevo orquestador</span>
          <textarea class="campo fl-trp-textarea" rows="2" data-trp-campo="objetivo" placeholder="Describe el estado verificado y el siguiente paso del flujo">${esc(TRASPASO_UI.objetivo)}</textarea>
        </label>
        <label class="fl-rec-campo">
          <span>Decisiones que se deben respetar</span>
          <textarea class="campo fl-trp-textarea" rows="2" data-trp-campo="decisiones" placeholder="Una decisión por línea">${esc(TRASPASO_UI.decisiones)}</textarea>
        </label>
        <label class="fl-rec-campo">
          <span>Pendientes en orden de ejecución</span>
          <textarea class="campo fl-trp-textarea" rows="2" data-trp-campo="pendientes" placeholder="Un pendiente por línea">${esc(TRASPASO_UI.pendientes)}</textarea>
        </label>
        <label class="fl-rec-campo">
          <span>Registro TSV de devoluciones (opcional, confinado al repo o ../evidencia)</span>
          <div class="fl-trp-input-fila">
            <input type="text" class="campo" data-trp-campo="rutaDevoluciones" spellcheck="false" placeholder="../evidencia/devoluciones.tsv" value="${esc(TRASPASO_UI.rutaDevoluciones)}">
            <button type="button" class="boton" data-trp-acc="recargar"${TRASPASO_UI.cargando || TRASPASO_UI.operando ? ' disabled' : ''}>Verificar</button>
          </div>
        </label>
      </div>

      ${dev.presente ? `<div class="fl-trp-devoluciones-resumen" role="status">
        <span class="fl-rec-pill" data-tono="${dev.valido && !dev.compuertaTercerRegresoAbierta ? 'sano' : 'alerta'}">${dev.valido && !dev.compuertaTercerRegresoAbierta ? IC.check : IC.alerta}<span>${!dev.valido ? 'TSV inválido' : dev.compuertaTercerRegresoAbierta ? 'Compuerta de 3.er regreso abierta' : 'Compuerta de 3.er regreso cerrada'}</span></span>
        <small>${enteroTabulado(dev.totalDevoluciones || 0)} devoluciones · ${enteroTabulado(dev.totalDecisiones || 0)} decisiones D</small>
      </div>` : ''}

      ${bloqueos.length ? `<ul class="fl-trp-bloqueos" aria-label="Bloqueos que impiden el corte">
        ${bloqueos.map((b) => `<li>
          <span class="fl-trp-bloq-ic" aria-hidden="true">${IC.alerta}</span>
          <div><b>${esc(etiquetaBloqueoCorteUi(b.codigo))}</b><small>${esc(b.detalle || '')}</small></div>
        </li>`).join('')}
      </ul>` : `<p class="fl-rec-microcopia">Instantánea verificada (${esc((prev.tokenCorte || '').slice(0, 22))}). Cerrar esta hoja descarta la vista previa sin alterar nada.</p>`}

      <div class="fl-rec-acciones-pie">
        ${revCorte ? `<button type="button" class="boton" data-trp-acc="revertir" title="Restaurar la titularidad a «${esc(revCorte.origen?.nombre || revCorte.origen?.rol || 'origen')}» si el destino no tuvo actividad posterior"${TRASPASO_UI.operando ? ' disabled' : ''}>${IC.volver}<span>Revertir relevo</span></button>` : ''}
        <button type="button" class="boton primario" data-trp-acc="ejecutar"${!apto || TRASPASO_UI.operando ? ' disabled' : ''}>${IC.relevo}<span>Confirmar relevo</span></button>
      </div>
    </section>`;
}

function pintarTraspasoFlujo() {
  const d = document.getElementById('fl-traspaso');
  if (!d || !TRASPASO_UI.flujoId) return;
  const cuerpo = d.querySelector('.fl-traspaso-cuerpo');
  if (!cuerpo) return;
  leerCamposDomTraspaso(cuerpo);

  const activo = d.contains(document.activeElement) ? document.activeElement : null;
  const selFoco = activo?.dataset?.trpCampo
    ? `[data-trp-campo="${CSS.escape(activo.dataset.trpCampo)}"]`
    : activo?.dataset?.trpDest
      ? `[data-trp-dest="${CSS.escape(activo.dataset.trpDest)}"]`
      : activo?.dataset?.trpAcc
        ? `[data-trp-acc="${CSS.escape(activo.dataset.trpAcc)}"]`
        : '';
  const cursorPos = (activo?.tagName === 'INPUT' || activo?.tagName === 'TEXTAREA') && typeof activo.selectionStart === 'number'
    ? activo.selectionStart
    : null;
  const arriba = cuerpo.scrollTop;

  cuerpo.innerHTML = cuerpoTraspasoFlujoHtml();
  cuerpo.scrollTop = arriba;
  if (selFoco) {
    const dest = d.querySelector(`${selFoco}:not([disabled])`);
    if (dest) {
      dest.focus({ preventScroll: true });
      if (cursorPos !== null && typeof dest.setSelectionRange === 'function') {
        try { dest.setSelectionRange(cursorPos, cursorPos); } catch (_) {}
      }
    }
  }
}

function cerrarTraspasoFlujo() {
  document.getElementById('fl-traspaso')?.remove();
  const volver = TRASPASO_UI.volverA;
  Object.assign(TRASPASO_UI, {
    flujoId: '',
    cargando: false,
    operando: false,
    error: '',
    avisoBloqueo: '',
    vistaPrevia: null,
    estado: null,
    destinoNodoId: '',
    objetivo: '',
    decisiones: '',
    pendientes: '',
    rutaDevoluciones: '',
    volverA: null,
    opEjecutarPendiente: null,
    opRevertirPendiente: null,
  });
  volver?.focus?.({ preventScroll: true });
}

async function abrirTraspasoFlujo(flujoId) {
  const f = flujoDe(flujoId);
  if (!f) return;
  cerrarCorridas();
  cerrarRecursosFlujo();
  cerrarTraspasoFlujo();
  Object.assign(TRASPASO_UI, {
    flujoId: f.id,
    volverA: document.activeElement,
    vistaPrevia: null,
    estado: null,
    destinoNodoId: '',
    objetivo: '',
    decisiones: '',
    pendientes: '',
    rutaDevoluciones: '',
    error: '',
    avisoBloqueo: '',
    opEjecutarPendiente: null,
    opRevertirPendiente: null,
  });

  const d = document.createElement('aside');
  d.id = 'fl-traspaso';
  d.className = 'fl-recursos fl-traspaso';
  d.setAttribute('role', 'dialog');
  d.setAttribute('aria-modal', 'false');
  d.setAttribute('aria-labelledby', 'fl-traspaso-tit');
  d.innerHTML = `<header class="fl-recursos-cab">
      <div class="fl-recursos-tit-wrap">
        <span class="fl-recursos-ic" aria-hidden="true">${IC.relevo}</span>
        <h2 id="fl-traspaso-tit">Relevo de «${esc(f.nombre)}»</h2>
      </div>
      <button type="button" class="icono" data-trp-acc="cerrar" aria-label="Cerrar vista previa de relevo">${IC.cerrar}</button>
    </header>
    <div class="fl-recursos-cuerpo fl-traspaso-cuerpo desplazable"></div>`;

  d.addEventListener('click', (e) => {
    const cand = e.target.closest('[data-trp-dest]');
    if (cand) {
      leerCamposDomTraspaso(d);
      const id = cand.dataset.trpDest;
      if (id && id !== TRASPASO_UI.destinoNodoId) {
        TRASPASO_UI.destinoNodoId = id;
        void cargarVistaPreviaTraspasoFlujo(TRASPASO_UI.flujoId, { conservarCampos: true });
      }
      return;
    }
    const acc = e.target.closest('[data-trp-acc]')?.dataset.trpAcc;
    if (!acc) return;
    if (acc === 'cerrar') return cerrarTraspasoFlujo();
    if (acc === 'recargar') {
      leerCamposDomTraspaso(d);
      return void cargarVistaPreviaTraspasoFlujo(TRASPASO_UI.flujoId, { conservarCampos: true });
    }
    if (acc === 'ejecutar') return void ejecutarCorteTraspasoUi();
    if (acc === 'revertir') return void revertirCorteTraspasoUi();
  });

  d.addEventListener('input', (e) => {
    const campo = e.target.closest('[data-trp-campo]');
    if (!campo) return;
    if (['objetivo', 'decisiones', 'pendientes'].includes(campo.dataset.trpCampo)) {
      TRASPASO_UI[campo.dataset.trpCampo] = campo.value;
    } else if (campo.dataset.trpCampo === 'rutaDevoluciones') {
      TRASPASO_UI.rutaDevoluciones = campo.value.trim();
    }
  });

  d.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      return cerrarTraspasoFlujo();
    }
    if ((e.key === 'ArrowDown' || e.key === 'ArrowUp') && e.target.closest('[data-trp-dest]')) {
      const radios = [...d.querySelectorAll('[data-trp-dest]')];
      const idx = radios.indexOf(e.target.closest('[data-trp-dest]'));
      if (idx >= 0 && radios.length > 1) {
        e.preventDefault();
        const sig = radios[(idx + (e.key === 'ArrowDown' ? 1 : radios.length - 1)) % radios.length];
        sig?.focus();
        sig?.click();
      }
    }
  });

  document.body.appendChild(d);
  pintarTraspasoFlujo();
  d.querySelector('[data-trp-acc="cerrar"]')?.focus({ preventScroll: true });
  await cargarVistaPreviaTraspasoFlujo(f.id);
}
