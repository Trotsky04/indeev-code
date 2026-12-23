/* Reintentos y relevo automático por cuota. */

const PATRONES_CUOTA = [
  /you(?:'ve| have) (?:hit|reached) your (?:usage |session )?limit/i,
  /\b5[- ]?hour(?:s)? limit\b/i,
  /\busage[_ ]limit(?:_reached)?\b/i,
  /\bquota[_ ]exceeded\b/i,
  /\brate[_ ]limit(?:_error|_exceeded)?\b/i,
  /\bresource_exhausted\b/i,
  /\bexhausted your (?:capacity|quota)\b/i,
  /\bno (?:quota|capacity) remaining\b/i,
  /\bsin cuota\b|\bcuota agotada\b|\bl[ií]mite de uso\b/i,
  /\b429\b.*(?:quota|limit|exhausted|capacity|too many requests)/i,
  /resets?\s+(?:at\s+|in\s+)?(?:\d{1,2}(?::\d{2})?\s*(?:am|pm)|[A-Z][a-z]{2}\s+\d{1,2})/i,
];

function esErrorDeCuota(texto, proveedor = '') {
  const s = String(texto || '').trim();
  if (!s) {
    const q = typeof CUOTA !== 'undefined' && proveedor && CUOTA[proveedor];
    return !!(q?.ventanas?.some((w) => w.pct >= 99));
  }
  if (/content safety|prohibited use|syntaxerror|enoent|permission denied/i.test(s)) return false;
  if (PATRONES_CUOTA.some((re) => re.test(s))) return true;
  const q = typeof CUOTA !== 'undefined' && proveedor && CUOTA[proveedor];
  if (q?.ventanas?.some((w) => w.pct >= 100) && /limit|quota|429|exhausted|terminated|terminó/i.test(s)) return true;
  return false;
}

const cuotaEnDiario = () => typeof daemonPropietario === 'function' && daemonPropietario();

const cuotaEnVentana = () => typeof DAEMON_UI !== 'undefined' && DAEMON_UI.propietario === false;

function ofertaAutoCuota() {
  const modelos = [];
  for (const proveedor of provDisponibles()) {
    if (proveedor === 'claude' && pref('perfilClaude', 'suscripcion') === 'api') continue;
    if (proveedor === 'gemini' && E.cuentaGemini?.harness !== 'antigravity') continue;
    const lista = { codex:E.codexModelos, claude:E.claudeModelos, gemini:E.geminiModelos }[proveedor];
    for (const m of lista || []) {
      if (m.hidden || m.legado) continue;
      const esfuerzos = proveedor === 'codex' ? m.supportedReasoningEfforts?.map(e => e.reasoningEffort) : m.esfuerzos;
      if (esfuerzos?.length) modelos.push({ proveedor, modelo:m.model || m.id, esfuerzos });
    }
  }
  return modelos;
}

async function relevoCuotaAlojado(x, turnoId, gen, convId) {
  const chatId = x.chatId;
  const pid = DAEMON_UI.pid;
  const origen = x.proveedor;
  const vigente = () => E.hilos.get(x.id) === x && x.chatId === chatId && DAEMON_UI.pid === pid
    && autoFailoverActivo(x) && !x.interrumpido && !hayCambioPedido(x);
  const mismo = () => vigente() && conversacionDe(x) === convId;
  if (!turnoId || !chatId || !convId || x._conmutandoCuota || x._retencionesCola || x.forkPendiente
    || x.esSalaHost || x.esSalaInvitado || x.efimero || !vigente() || gen !== x.gen || !colaEnDaemon()) return;
  x._conmutandoCuota = true;
  let reserva, hiloId, confirmado = false;
  const solicitar = (fase, destino, extra = {}) => invoke('cola_reanudar', {
    hiloId, chatId, vinculo:destino?.vinculo,
    autoCuota:{ fase, turnoId, convId, reserva, modo:x.modo, activo:autoFailoverActivo(x),
      modelo:modeloActivoId(x), esfuerzo:x.esfuerzo || '', ...extra },
  });
  try {
    if (!x.conv && !x.esNodoFlujo && (!x.esRama || x.ramaModo === 'fork')) {
      const v = x._sesionMotorAlojado;
      if (x.estado !== 'activo' || v?.chatId !== chatId || v.pid !== pid || v.gen !== gen
          || v.proveedor !== origen || v.convId !== convId || (v.sesionMotor && v.sesionMotor !== convId)
          || x.sessionId !== convId || (x.convRust && x.convRust !== convId)
          || idCanonico(convId) !== convId || x._motorSinIdentidad) return;
      await registrarConversacion(x, { forzar:true, volcar:true });
      if (!mismo() || x._sesionMotorAlojado !== v || x.gen !== gen || x.proveedor !== origen) return;
      if (x._loteDiario) return;
      await guardarConversaciones(true);
    }
    if (!mismo() || x._loteDiario) return;
    await asegurarHiloEnNucleo(x, { actualizar:true });
    await Promise.race([actualizarCuota(true).catch(() => {}), new Promise(ok => setTimeout(ok, 3000))]);
    const previo = await destinoOrquestacion(x);
    if (!mismo() || previo?.vinculo?.chatId !== chatId || previo.vinculo.gen !== gen
        || x.proveedor !== origen || x.estado !== 'activo') return;
    hiloId = previo.hiloId;
    const r = await solicitar('preparar', previo, { catalogo:ofertaAutoCuota() });
    if (!r?.disponible || !r.reserva) return;
    reserva = r.reserva;
    const spec = r.spec;
    if (!mismo() || x.gen !== gen || x.proveedor !== origen || x.estado !== 'activo') return;

    await relevarProveedor(x, spec.proveedor);
    if (!mismo() || x.proveedor !== spec.proveedor) return;
    x.modelo = spec.modelo;
    x.esfuerzo = spec.esfuerzo;
    (x.ajustesProv ||= {})[spec.proveedor] = { modelo:x.modelo, esfuerzo:x.esfuerzo };
    pintarProveedor(x);
    pintarCabeceraHilo(x);
    recordarPestanas(true);
    await asegurarHiloEnNucleo(x, { actualizar:true });
    if (!mismo()) return;
    x._soloPrecalentado = true;
    if (!await arrancar(x, { estricto:true })) throw new Error('El proveedor de destino no arrancó.');
    await asegurarHiloEnNucleo(x, { actualizar:true });
    const destino = await destinoOrquestacion(x);
    if (!mismo() || destino?.hiloId !== hiloId || destino.vinculo?.chatId !== chatId
        || x.proveedor !== spec.proveedor || x.modelo !== spec.modelo || x.esfuerzo !== spec.esfuerzo) return;
    const contexto = x.traspaso || '';
    const ack = await solicitar('confirmar', destino, { contexto });
    if (!ack?.reservado) throw new Error('No se confirmó la reserva en el nuevo motor.');
    confirmado = true;
    if (contexto && x.traspaso === contexto) x.traspaso = null;
    recordarPestanas(true);
    tostada('Auto-cuota cambió a ' + nombreModelo(x.proveedor, x.modelo), 3600);
  } catch (e) {
    tostada('No se completó el relevo por cuota. Revisa el estado del turno en Actividad.', 4800);
  } finally {
    if (!confirmado && x.estado !== 'arrancando') x._soloPrecalentado = false;
    if (reserva && !confirmado) await solicitar('abandonar', null).catch(() => {});
    x._conmutandoCuota = false;
  }
}

function autoFailoverActivo(x) {
  if (x && typeof x.autoFailoverCuota === 'boolean') return x.autoFailoverCuota;
  return pref('autoFailoverCuota', true) !== false;
}

function alternarAutoFailoverCuota(x) {
  const nuevo = !autoFailoverActivo(x);
  if (x) x.autoFailoverCuota = nuevo;
  fijarPref('autoFailoverCuota', nuevo);
  if (x) pintarEstado(x);
  tostada(nuevo
    ? 'Conmutación automática por cuota activada (cambia al LLM equivalente con más cuota)'
    : 'Conmutación automática desactivada para nuevos rechazos', 3200);
}

const MODELOS_LIGEROS = /(?<![a-z])(haiku|mini|flash|nano|lite)(?![a-z])/;
const MODELOS_GRANDES = /(?<![a-z])(opus|fable|carbon|orchestrator|o1|o3|o4|pro|sol|codex)(?![a-z])|(?<![a-z])gpt-?[56](?!\d)/;
const MODELOS_MEDIOS = /(?<![a-z])(sonnet|neon)(?![a-z])/;
const ORDEN_ESFUERZO = ['minimal', 'low', 'medium', 'high', 'xhigh', 'max', 'ultra'];
const PISO_ESFUERZO = { rapida: 'low', media: 'medium', alta: 'high' };

function esfuerzoNoInferior(actual, piso) {
  return ORDEN_ESFUERZO.indexOf(actual) > ORDEN_ESFUERZO.indexOf(piso) ? actual : piso;
}

function gamaDeHilo(x) {
  const mod = String((typeof modeloActivoId === 'function' ? modeloActivoId(x) : x?.modelo) || '').toLowerCase().trim();
  const esf = String(x?.esfuerzo || '').toLowerCase();
  if (mod && mod !== 'predeterminado' && mod !== 'auto') {
    if (MODELOS_LIGEROS.test(mod)) return 'rapida';
    if (MODELOS_GRANDES.test(mod)) return 'alta';
    if (MODELOS_MEDIOS.test(mod)) return ORDEN_ESFUERZO.indexOf(esf) >= ORDEN_ESFUERZO.indexOf('high') ? 'alta' : 'media';
    return 'alta';
  }
  return esf === 'medium' ? 'media' : 'alta';
}

const ESFUERZOS_BASE = { claude: ['low', 'medium', 'high', 'xhigh', 'max'], codex: ['low', 'medium', 'high', 'xhigh'], gemini: ['low', 'medium', 'high', 'xhigh'] };

function esfuerzoEnDestino(actual, piso, admitidos) {
  const nivel = (e) => ORDEN_ESFUERZO.indexOf(e);
  if (!admitidos.length) return nivel(actual) >= nivel('high') ? null : '';
  const pedido = esfuerzoNoInferior(actual, piso);
  if (admitidos.includes(pedido)) return pedido;
  const orden = ORDEN_ESFUERZO.filter((e) => admitidos.includes(e));
  const maximo = orden.at(-1);
  return orden.find((e) => nivel(e) > nivel(pedido)) ?? (maximo && nivel(maximo) >= nivel(actual) ? maximo : null);
}

function modeloEquivalenteParaGama(prov, gama, esfuerzoActual = '') {
  const piso = PISO_ESFUERZO[gama] || 'high';

  const elegir = (candidatos, idDe, admitidosDe) => {
    for (const m of candidatos.filter(Boolean)) {
      const esfuerzo = esfuerzoEnDestino(esfuerzoActual, piso, admitidosDe(m));
      if (esfuerzo !== null) return { modelo: idDe(m), esfuerzo };
    }
    return null;
  };
  const nombre = (m) => String(m.id || m.model || m.nombre || m.displayName || '').toLowerCase();

  const porGama = (cat) => {
    const grandes = cat.filter((m) => !MODELOS_LIGEROS.test(nombre(m)) && !MODELOS_MEDIOS.test(nombre(m)));
    const medios = cat.filter((m) => MODELOS_MEDIOS.test(nombre(m)));
    if (gama === 'alta') return grandes;
    if (gama === 'media') return [...medios, ...grandes];
    return [...cat.filter((m) => MODELOS_LIGEROS.test(nombre(m))), ...medios, ...grandes];
  };

  if (prov === 'claude') {
    const cat = Array.isArray(E.claudeModelos) && E.claudeModelos.length
      ? E.claudeModelos.filter((m) => !m.legado)
      : ['opus', 'sonnet', 'haiku'].map((fam) => ({ id: aliasClaude(fam) }));

    const conocidos = cat.filter((m) => /opus|fable|sonnet|haiku/.test(nombre(m)));
    return elegir(porGama(conocidos), (m) => m.id, (m) => (m.esfuerzos?.length ? m.esfuerzos : ESFUERZOS_BASE.claude));
  }
  if (prov === 'codex') {
    const cat = Array.isArray(E.codexModelos) ? E.codexModelos : [];
    const ordenado = [...cat.filter((m) => m.isDefault), ...cat.filter((m) => !m.isDefault)];
    return elegir(porGama(ordenado), (m) => m.model, (m) => m.supportedReasoningEfforts?.map((e) => e.reasoningEffort) || ESFUERZOS_BASE.codex);
  }
  if (prov === 'gemini') {
    if (E.cuentaGemini?.harness === 'antigravity') {
      const cat = Array.isArray(E.geminiModelos) ? E.geminiModelos : [];
      const ordenado = [...cat.filter((m) => m.id === E.geminiDefault), ...cat.filter((m) => m.id !== E.geminiDefault)];
      const candidatos = porGama(ordenado);
      if (gama === 'alta') candidatos.sort((a, b) => /carbon/.test(nombre(b)) - /carbon/.test(nombre(a)));
      return elegir(candidatos, (m) => m.id, (m) => m.esfuerzos || ESFUERZOS_BASE.gemini);
    }

    const modelo = gama === 'rapida' ? 'gemini-3-flash-preview' : 'gemini-3.1-pro-preview';
    return elegir([modelo], (m) => m, () => []);
  }
  return gama === 'rapida' ? { modelo: '', esfuerzo: esfuerzoActual || '' } : null;
}

function infoCuotaDisponible(prov) {
  if (!PROV[prov]?.disponible) return { disponible: false, librePct: 0, sinTelemetria: true };
  const q = typeof CUOTA !== 'undefined' ? CUOTA[prov] : null;
  const vs = Array.isArray(q?.ventanas) ? q.ventanas : [];
  if (!vs.length) {
    const esApi = prov === 'claude' && pref('perfilClaude', 'suscripcion') === 'api';
    return { disponible: true, librePct: esApi ? 95 : 55, sinTelemetria: true };
  }
  const maxUsado = Math.max(...vs.map((w) => Number(w.pct || 0)));
  if (maxUsado >= 98) return { disponible: false, librePct: Math.max(0, 100 - maxUsado), sinTelemetria: false };
  return { disponible: true, librePct: Math.max(1, Math.round(100 - maxUsado)), sinTelemetria: false };
}

const puedeRelevar = (x, prov) => !!modeloEquivalenteParaGama(prov, gamaDeHilo(x), x?.esfuerzo);

function elegirMejorProveedorPorCuota(excluirSet = new Set(), elegible = () => true) {
  const disp = typeof provDisponibles === 'function' ? provDisponibles() : [];
  const candidatos = [];
  for (const k of disp) {
    if (excluirSet.has(k) || String(k).startsWith('acp:') || !elegible(k)) continue;
    const info = infoCuotaDisponible(k);
    if (!info.disponible) continue;

    const score = info.librePct + (info.sinTelemetria ? 0 : 4);
    candidatos.push({ prov: k, librePct: info.librePct, sinTelemetria: info.sinTelemetria, score });
  }
  candidatos.sort((a, b) => b.score - a.score);
  return candidatos[0] || null;
}

function catalogoDeRelevo(prov) {
  let cat = [];
  if (prov === 'claude') {
    cat = Array.isArray(E.claudeModelos) && E.claudeModelos.length
      ? E.claudeModelos.filter((m) => !m.legado).map((m) => ({ id: m.id, esfuerzos: m.esfuerzos?.length ? m.esfuerzos : ESFUERZOS_BASE.claude }))
      : ['opus', 'sonnet', 'haiku'].map((fam) => ({ id: aliasClaude(fam), esfuerzos: ESFUERZOS_BASE.claude }));
  } else if (prov === 'codex') {
    cat = (Array.isArray(E.codexModelos) ? E.codexModelos : [])
      .toSorted((a, b) => !!b.isDefault - !!a.isDefault)
      .map((m) => ({ id: m.model, esfuerzos: m.supportedReasoningEfforts?.map((e) => e.reasoningEffort) || ESFUERZOS_BASE.codex }));
  } else if (prov === 'gemini') {
    cat = E.cuentaGemini?.harness !== 'antigravity'

      ? ['gemini-3.1-pro-preview', 'gemini-3-flash-preview'].map((id) => ({ id, esfuerzos: [] }))
      : (Array.isArray(E.geminiModelos) ? E.geminiModelos : [])
        .toSorted((a, b) => (b.id === E.geminiDefault) - (a.id === E.geminiDefault))
        .map((m) => ({ id: m.id, esfuerzos: m.esfuerzos || ESFUERZOS_BASE.gemini }));
  }
  const admitidos = new Set(cat.flatMap((m) => m.esfuerzos));
  return { modelos: cat.map((m) => m.id), esfuerzos: ORDEN_ESFUERZO.filter((e) => admitidos.has(e)) };
}

function modeloParaRelevo(x) {
  const id = String((typeof modeloActivoId === 'function' ? modeloActivoId(x) : x.modelo) || '');
  if (id && id !== 'predeterminado' && id !== 'auto') return id;
  if (gamaDeHilo(x) !== 'alta') return '';
  return catalogoDeRelevo(x.proveedor).modelos.find((m) => MODELOS_GRANDES.test(m)) || '';
}

function solicitudFailover(x, excluidos, provForzado = null) {
  const disp = typeof provDisponibles === 'function' ? provDisponibles() : [];

  const candidatos = provForzado
    ? [provForzado]
    : disp.filter((k) => !excluidos.has(k) && !String(k).startsWith('acp:') && infoCuotaDisponible(k).disponible);
  return {
    proveedorActual: x.proveedor,
    modeloActual: modeloParaRelevo(x),
    esfuerzoActual: x.esfuerzo || '',
    candidatos: candidatos.map((k) => ({ proveedor: k, ...catalogoDeRelevo(k), cuotaUsadaPct: 100 - infoCuotaDisponible(k).librePct })),
  };
}

async function elegirRelevo(x, excluidos, provForzado = null) {
  const forzado = provForzado && PROV[provForzado]?.disponible ? provForzado : null;
  const solicitud = solicitudFailover(x, excluidos, forzado);
  try {
    const r = await invoke('cuota_elegir_failover', { solicitud });

    if (!solicitud.candidatos.some((c) => c.proveedor === r?.proveedor)) return null;
    const { librePct, sinTelemetria } = infoCuotaDisponible(r.proveedor);
    return { prov: r.proveedor, librePct, sinTelemetria, gama: r.gama, eq: { modelo: r.modelo || '', esfuerzo: r.esfuerzo || '' } };
  } catch (e) {
    if (!comandoAusente(e)) {
      console.warn('failover por cuota:', e);
      return null;
    }
  }
  const elegido = forzado
    ? { prov: forzado, ...infoCuotaDisponible(forzado) }
    : elegirMejorProveedorPorCuota(excluidos, (p) => puedeRelevar(x, p));
  return elegido && { ...elegido, eq: modeloEquivalenteParaGama(elegido.prov, gamaDeHilo(x), x.esfuerzo) };
}

async function conmutarPorCuotaAutomatica(x, textoError = '', { manual = false, provForzado = null } = {}) {
  if (!x || x._conmutandoCuota || !cuotaEnVentana()) return false;
  x._conmutandoCuota = true;
  try {
    if (typeof actualizarCuota === 'function') {
      await Promise.race([
        actualizarCuota(true).catch(() => {}),
        new Promise((ok) => setTimeout(ok, 3000)),
      ]);
    }
    const ahora = Date.now();
    x._agotadosCuota = (x._agotadosCuota || []).filter((it) => ahora - it.ts < 4 * 60_000);
    x._agotadosCuota.push({ prov: x.proveedor, ts: ahora });
    const excluidos = new Set(x._agotadosCuota.map((it) => it.prov));

    const elegido = await elegirRelevo(x, excluidos, provForzado);

    if (!elegido || elegido.prov === x.proveedor) {
      if (manual && provForzado && !elegido) tostada(`${PROV[provForzado]?.nombre || provForzado} no ofrece un modelo equivalente sin bajar gama o esfuerzo`, 4200);
      return false;
    }

    const provAnterior = x.proveedor;
    const nomAnt = PROV[provAnterior]?.nombre || provAnterior;
    const nomNuevo = PROV[elegido.prov]?.nombre || elegido.prov;
    const gama = elegido.gama || gamaDeHilo(x);
    const eq = elegido.eq;

    if (!eq) {
      if (manual) tostada(`${nomNuevo} no ofrece un modelo equivalente sin bajar gama o esfuerzo`, 4200);
      return false;
    }

    if (x.pausaCuota) {
      x.pausaCuota = null;
      pintarBannerCuota(x);
      persistirPausasCuota();
    }

    if (x.flujo || x.efimero) {
      if (x.estado !== 'inactivo') {
        x.cerradas.add(x.gen);
        await invoke('hilo_cerrar', { hilo: hiloIdDeMotor(x), conservarTerminales: true }).catch(() => {});
        x.estado = 'inactivo';
      }
      x.sesiones ||= {};
      if (x.sessionId) x.sesiones[provAnterior] = { id: x.sessionId, hastaSeq: x.mensajes.length };
      const previa = x.sesiones[elegido.prov];
      x.traspaso = x.mensajes.length
        ? textoTraspaso(
            x.mensajes,
            `[Contexto de failover automático por cuota: este agente del flujo venía trabajando con ${nomAnt} y agotó su ventana de cuota. Continúa exactamente la tarea pendiente sin repetir pasos ya hechos:]`,
            { convId: x.conv },
          )
        : null;
      x.sessionId = previa?.id || null;
      x.proveedor = elegido.prov;
      x.modelo = eq.modelo;
      x.esfuerzo = eq.esfuerzo;
      pintarProveedor(x);
      pintarCabeceraHilo(x);
    } else {
      await cambiarProveedor(x, elegido.prov);
      x.modelo = eq.modelo;
      x.esfuerzo = eq.esfuerzo;
      (x.ajustesProv ||= {})[elegido.prov] = { modelo: eq.modelo, esfuerzo: eq.esfuerzo };
      pintarProveedor(x);
    }

    const modLegible = (eq.modelo && typeof nombreModeloChat === 'function' && nombreModeloChat(elegido.prov, eq.modelo))
      || eq.modelo
      || 'Auto';
    const etGama = { alta: 'gama alta', media: 'gama media', rapida: 'gama rápida' }[gama] || gama;
    const etCuota = elegido.sinTelemetria ? 'disponible' : `${elegido.librePct}% libre`;

    agregar(x, {
      rol: 'sistema',
      persistir: !x.efimero && !x.flujo,
      texto: `Conmutación ${manual ? 'manual' : 'automática'} por cuota: ${nomAnt} → ${nomNuevo} (${modLegible} · ${etGama} · ${etCuota}). Continuando tarea…`,
    });
    tostada(`Cuota agotada en ${nomAnt} → continúa ${nomNuevo} (${modLegible})`, 4200);

    const promptContinuar = x.consultaActiva && !x.mensajes.some((m) => m.rol === 'usuario')
      ? `[Consulta de «${x.consultaActiva.de}» en el flujo]\n\n${x.consultaActiva.mensaje}`
      : 'Se realizó una conmutación automática de proveedor porque el modelo anterior agotó su cuota de tokens. Revisa el avance en el contexto y continúa exactamente donde se quedó la tarea sin repetir trabajo ya completado.';

    const borradorTexto = x.ui?.texto ? x.ui.texto.value : '';
    const borradorAdj = Array.isArray(x.adjuntos) ? [...x.adjuntos] : [];
    if (x.ui?.texto) {
      x.adjuntos = [];
      x.ui.texto.value = promptContinuar;
      try {
        await enviar(x);
      } finally {
        x.ui.texto.value = borradorTexto;
        x.adjuntos = borradorAdj;
        if (typeof pintarAdjuntos === 'function') pintarAdjuntos(x);
      }
      if (!ocupado(x) && !x.pausaCuota) {
        return false;
      }
    }
    pintarEstado(x);
    pintarLateral();
    pintarTiras();
    if (E.vista.tipo === 'flujos' && typeof refrescarVistaFlujoViva === 'function') refrescarVistaFlujoViva();
    return true;
  } finally {
    x._conmutandoCuota = false;
  }
}

function calcularPlazoCuota(texto, proveedor) {
  const s = String(texto || '');
  const ahora = Date.now();
  const MARGEN_MS = 25_000;

  const mRel = s.match(/\b(?:in|after|en)\s+(?=\d)(?:(\d+)\s*h(?:ours?|oras?)?\s*)?(?:(\d+)\s*m(?:in(?:utes?|utos?)?)?\s*)?(?:(\d+)\s*s(?:ec(?:onds?)?|eg)?)?/i);
  if (mRel && (mRel[1] || mRel[2] || mRel[3])) {
    const ms = ((+(mRel[1] || 0)) * 3600 + (+(mRel[2] || 0)) * 60 + (+(mRel[3] || 0))) * 1000;
    if (ms >= 15_000 && ms <= 7 * 86400e3) return { hasta: ahora + ms + MARGEN_MS, exacto: true };
  }

  const mTxt = s.match(/(?:resets?(?:\s+at)?|until|hasta(?:\s+las)?)\s+([^\n.()]{3,32})/i);
  if (mTxt && typeof parsearFechaReinicioTexto === 'function') {
    const ts = parsearFechaReinicioTexto(mTxt[1]);
    if (ts > ahora + 10_000 && reinicioPlausible(ts)) return { hasta: ts + MARGEN_MS, exacto: true };
  }

  const q = typeof CUOTA !== 'undefined' && proveedor && CUOTA[proveedor];
  if (Array.isArray(q?.ventanas)) {
    const llenas = q.ventanas
      .filter((w) => w.pct >= 95 && w.reiniciaMs > ahora + 5_000 && reinicioPlausible(w.reiniciaMs))
      .sort((a, b) => a.reiniciaMs - b.reiniciaMs);
    if (llenas.length) return { hasta: llenas[0].reiniciaMs + MARGEN_MS, exacto: true };
    const cualquiera = q.ventanas
      .filter((w) => w.reiniciaMs > ahora + 5_000 && reinicioPlausible(w.reiniciaMs))
      .sort((a, b) => a.reiniciaMs - b.reiniciaMs);
    if (cualquiera.length && q.ventanas.some((w) => w.pct >= 95)) {
      return { hasta: cualquiera[0].reiniciaMs + MARGEN_MS, exacto: true };
    }
  }

  return { hasta: ahora + 8 * 60_000, exacto: false };
}

function formatearCuentaRegresiva(hastaMs) {
  const diff = Math.max(0, hastaMs - Date.now());
  const totSeg = Math.ceil(diff / 1000);
  if (totSeg < 60) return `${totSeg}s`;
  const h = Math.floor(totSeg / 3600);
  const m = Math.floor((totSeg % 3600) / 60);
  return h > 0 ? `${h}h ${m}m` : `${m}m`;
}

function formatearHoraCorta(ms) {
  if (!ms) return '';
  return new Date(ms).toLocaleTimeString('es-MX', { hour: '2-digit', minute: '2-digit' });
}

function persistirPausasCuota() {
  const lista = [];
  for (const x of E.hilos.values()) {
    if (!x.pausaCuota) continue;
    lista.push({
      conv: x.conv || null,
      sessionId: x.sessionId || null,
      flujo: x.flujo ? { flujo: x.flujo.flujo, rol: x.flujo.rol } : null,
      cwd: x.cwd,
      proveedor: x.proveedor,
      hasta: x.pausaCuota.hasta,
      exacto: !!x.pausaCuota.exacto,
      motivo: x.pausaCuota.motivo || '',
      diagnostico: x.pausaCuota.diagnostico || null,
      promptReanudar: x.pausaCuota.promptReanudar || '',
      intentos: x.pausaCuota.intentos || 1,
    });
  }
  fijarPref('pausasCuota', lista);
}

function pintarBannerCuota(x) {
  const av = x?.ui?.aviso;
  if (!av) return;
  if (!x.pausaCuota) {
    if (av.dataset.tipoAviso === 'cuota') {
      av.classList.add('oculto');
      av.innerHTML = '';
      delete av.dataset.tipoAviso;
    }
    return;
  }
  const p = x.pausaCuota;
  const provNom = (typeof PROV !== 'undefined' && PROV[x.proveedor]?.nombre) || x.proveedor;
  const falta = formatearCuentaRegresiva(p.hasta);
  const hora = formatearHoraCorta(p.hasta);
  const alt = elegirMejorProveedorPorCuota(new Set([x.proveedor]), (k) => puedeRelevar(x, k));
  const btnConmutar = alt
    ? `<button type="button" class="boton primario" data-cuota-acc="conmutar" data-cuota-prov="${esc(alt.prov)}">${IC.conmutar} Seguir con ${esc(PROV[alt.prov]?.nombre || alt.prov)}${alt.sinTelemetria ? '' : ` (${alt.librePct}%)`}</button>`
    : '';
  const detalles = typeof detallesCuota === 'function' ? detallesCuota(p.diagnostico) : [];
  av.dataset.tipoAviso = 'cuota';
  av.classList.remove('oculto');
  av.innerHTML = `<div class="cuota-pausa-banner">
    <span class="cp-ic">${IC.reloj}</span>
    <div class="cp-txt">
      <b>Cuota agotada en ${esc(provNom)} · Reactivación automática en ${esc(falta)} (${esc(hora)})</b>
      <small>${esc(p.exacto ? 'El turno y cualquier consulta en espera se retomarán solos al abrirse la ventana.' : 'Sondeo automático activo: revisando liberación de cuota para reanudar sin perder progreso.')}</small>
      ${detalles.length ? `<span class="cp-det">${detalles.map((d) => `<em class="cq-${d.k}">${esc(d.t)}</em>`).join('')}</span>` : ''}
    </div>
    <div class="cp-acc">
      ${btnConmutar}
      <button type="button" class="boton${btnConmutar ? '' : ' primario'}" data-cuota-acc="ahora">Reanudar ahora</button>
      <button type="button" class="boton" data-cuota-acc="cancelar">Cancelar</button>
    </div>
  </div>`;
  av.onclick = (ev) => {
    const b = ev.target.closest('[data-cuota-acc]');
    const acc = b?.dataset.cuotaAcc;
    if (acc === 'conmutar') conmutarPorCuotaAutomatica(x, p.motivo, { manual: true, provForzado: b.dataset.cuotaProv });
    if (acc === 'ahora') reanudarHiloTrasCuota(x, { manual: true });
    if (acc === 'cancelar') cancelarPausaCuota(x);
  };
}

async function intentarActivarPausaPorCuota(x, textoError, errorEstructurado = null) {
  if (!x || x.interrumpido || !cuotaEnVentana()) return false;
  const proveedor = x.proveedor;
  let crudo = errorEstructurado
    || (typeof eventoCrudoCuotaReciente === 'function' ? eventoCrudoCuotaReciente(proveedor) : null);
  if (!crudo && /^\s*\{/.test(String(textoError || ''))) {
    try { crudo = JSON.parse(textoError); } catch {  }
  }
  const diag = typeof clasificarCuota === 'function' ? await clasificarCuota(proveedor, crudo, textoError) : null;

  const esCuota = diag?.fuente === 'protocolo'
    ? diag.esCuota
    : esErrorDeCuota(textoError, proveedor) || (!!diag?.esCuota && !/content safety|prohibited use|syntaxerror|enoent|permission denied/i.test(String(textoError || '')));
  if (!esCuota) return false;
  const diagnostico = diag?.esCuota
    ? {
        fuente: diag.fuente, motivoCodigo: diag.motivoCodigo || null, motivoHumano: diag.motivoHumano || null,
        pctRestante: diag.pctRestante ?? null,
        resetUnix: msReinicioCuota(diag) ? Math.floor(msReinicioCuota(diag) / 1000) : null,
        resetIso: msReinicioCuota(diag) ? diag.resetIso || null : null,
      }
    : { fuente: 'heuristica', motivoHumano: null, pctRestante: null, resetUnix: null, resetIso: null };
  if (typeof registrarEventoCuota === 'function') registrarEventoCuota(proveedor, { ...diagnostico, esCuota: true }, crudo);
  const resetNucleo = typeof msReinicioCuota === 'function' ? msReinicioCuota(diagnostico) : 0;
  const plazoDe = () => {
    if (resetNucleo > Date.now()) return { hasta: resetNucleo, exacto: true };
    const espera = diag?.esCuota ? Number(diag.esperaSegs) * 1000 : 0;
    if (espera > 0 && espera <= MAX_ESPERA_CUOTA_MS) return { hasta: Date.now() + espera, exacto: true };
    return calcularPlazoCuota(textoError, proveedor);
  };

  if (autoFailoverActivo(x)) {
    const conmuto = await conmutarPorCuotaAutomatica(x, textoError, { manual: false });
    if (conmuto) return true;
  }

  if (typeof actualizarCuota === 'function') {
    if (x.proveedor === 'gemini') CUOTA.tGemini = 0;
    actualizarCuota(true).then(() => {
      if (!x.pausaCuota) return;
      const mejor = plazoDe();
      if (mejor.exacto && !x.pausaCuota.exacto) {
        x.pausaCuota.hasta = mejor.hasta;
        x.pausaCuota.exacto = true;
        pintarBannerCuota(x);
        persistirPausasCuota();
        if (E.vista.tipo === 'flujos' && typeof refrescarVistaFlujoViva === 'function') refrescarVistaFlujoViva();
      }
    }).catch(() => {});
  }

  const plazo = plazoDe();
  const intentos = (x.pausaCuota?.intentos || 0) + 1;
  const promptReanudar = x.consultaActiva && !x.sessionId
    ? `[Consulta de «${x.consultaActiva.de}» en el flujo]\n\n${x.consultaActiva.mensaje}`
    : 'La ventana de cuota de tokens ya se reactivó. Continúa exactamente donde te quedaste sin repetir lo ya completado.';

  x.pausaCuota = {
    hasta: plazo.hasta,
    exacto: plazo.exacto,
    motivo: String(textoError || 'Límite de cuota alcanzado').slice(0, 220),
    diagnostico,
    promptReanudar,
    intentos,
    ts: Date.now(),
  };
  x.atencion = null;
  agregar(x, {
    rol: 'sistema',
    efimero: true,
    texto: `Cuota agotada (${(PROV[x.proveedor]?.nombre || x.proveedor)}). En espera resiliente: se reanudará automáticamente a las ${formatearHoraCorta(plazo.hasta)} (${formatearCuentaRegresiva(plazo.hasta)}).`,
  });
  pintarBannerCuota(x);
  pintarEstado(x);
  pintarLateral();
  pintarTiras();
  persistirPausasCuota();
  if (E.vista.tipo === 'flujos' && typeof refrescarVistaFlujoViva === 'function') refrescarVistaFlujoViva();
  return true;
}

function cancelarPausaCuota(x) {
  if (!x?.pausaCuota) return;
  x.pausaCuota = null;
  pintarBannerCuota(x);
  if (x.consultaActiva && typeof responderConsulta === 'function') {
    responderConsulta(x, '(espera de cuota cancelada manualmente por la persona)');
  }
  pintarEstado(x);
  pintarLateral();
  pintarTiras();
  persistirPausasCuota();
  if (E.vista.tipo === 'flujos' && typeof refrescarVistaFlujoViva === 'function') refrescarVistaFlujoViva();
}

async function reanudarHiloTrasCuota(x, { manual = false } = {}) {
  if (!x || !x.pausaCuota || x._reanudandoCuota) return;

  if (cuotaEnDiario()) {
    x.pausaCuota = null;
    pintarBannerCuota(x);
    persistirPausasCuota();
    pintarEstado(x);
    return;
  }
  if (!cuotaEnVentana() || ocupado(x)) return;
  x._reanudandoCuota = true;
  try {
    if (!manual && !x.pausaCuota.exacto && typeof actualizarCuota === 'function') {
      if (x.proveedor === 'gemini') CUOTA.tGemini = 0;
      await actualizarCuota(true).catch(() => {});
      const q = CUOTA[x.proveedor];
      const bloqueada = q?.ventanas?.find((w) => w.pct >= 100);
      if (bloqueada) {
        const creible = bloqueada.reiniciaMs > Date.now() + 5_000 && reinicioPlausible(bloqueada.reiniciaMs);
        x.pausaCuota.hasta = creible ? bloqueada.reiniciaMs + 25_000 : Date.now() + 8 * 60_000;
        x.pausaCuota.exacto = creible;
        pintarBannerCuota(x);
        persistirPausasCuota();
        return;
      }
    }
    const pausaPrevia = x.pausaCuota;
    const prompt = pausaPrevia.promptReanudar || 'Continúa exactamente donde te quedaste.';
    x.pausaCuota = null;
    pintarBannerCuota(x);
    persistirPausasCuota();
    agregar(x, { rol: 'sistema', efimero: true, texto: 'Cuota disponible: reanudando automáticamente la tarea…' });

    const borradorTexto = x.ui?.texto ? x.ui.texto.value : '';
    const borradorAdj = Array.isArray(x.adjuntos) ? [...x.adjuntos] : [];
    x.adjuntos = [];
    x.ui.texto.value = prompt;
    try {
      await enviar(x);
    } finally {
      if (x.ui?.texto) {
        x.ui.texto.value = borradorTexto;
        x.adjuntos = borradorAdj;
        if (typeof pintarAdjuntos === 'function') pintarAdjuntos(x);
      }
    }

    if (!ocupado(x) && !x.pausaCuota) {
      const reintentosRed = (pausaPrevia.reintentosRed || 0) + 1;
      if (reintentosRed <= 3) {
        x.pausaCuota = {
          ...pausaPrevia,
          hasta: Date.now() + 45_000,
          exacto: true,
          reintentosRed,
        };
        pintarBannerCuota(x);
        persistirPausasCuota();
        pintarEstado(x);
        return;
      }
    }
    tostada(`Reanudado tras reactivación de cuota: ${x.titulo}`, 3800);
  } finally {
    x._reanudandoCuota = false;
    pintarLateral();
    pintarTiras();
    if (E.vista.tipo === 'flujos' && typeof refrescarVistaFlujoViva === 'function') refrescarVistaFlujoViva();
  }
}

async function latidoResilienciaCuota() {
  const ahora = Date.now();
  let hubo = false;
  for (const x of E.hilos.values()) {
    if (!x.pausaCuota) continue;
    hubo = true;
    if (cuotaEnDiario() || ahora >= x.pausaCuota.hasta) {
      reanudarHiloTrasCuota(x, { manual: false });
    } else {
      pintarBannerCuota(x);
    }
  }
  if (hubo && E.vista.tipo === 'flujos' && typeof refrescarVistaFlujoViva === 'function') {
    refrescarVistaFlujoViva();
  }
}

let pausasPorRestaurar = false;
const restaurarPausasPendientes = () => { if (pausasPorRestaurar) restaurarPausasCuota(); };

async function restaurarPausasCuota() {
  pausasPorRestaurar = !cuotaEnVentana() && !cuotaEnDiario();
  if (pausasPorRestaurar) return;
  if (cuotaEnDiario()) return fijarPref('pausasCuota', []);
  const guardadas = pref('pausasCuota', []);
  if (!Array.isArray(guardadas) || !guardadas.length) return;
  for (const p of guardadas) {
    let x = null;
    if (p.flujo?.flujo && typeof flujoDe === 'function') {
      const f = flujoDe(p.flujo.flujo);
      const n = f?.nodos?.find((o) => o.rol === p.flujo.rol);
      if (f && n) {
        if (!flujoVivo(f)) await iniciarFlujo(f, { enfocar: false, conservarVista: true }).catch(() => {});
        x = hiloDeNodo(f, n);
      }
    } else if (p.conv || p.sessionId) {
      x = hiloDeChat(p.conv || p.sessionId);
    }
    if (!x) continue;

    const absurda = p.hasta - Date.now() > MAX_ESPERA_CUOTA_MS + 60_000;
    x.pausaCuota = {
      hasta: absurda ? Date.now() + 8 * 60_000 : p.hasta || (Date.now() + 30_000),
      exacto: !absurda && !!p.exacto,
      motivo: p.motivo || 'Reanudación pendiente tras límite de cuota',
      diagnostico: p.diagnostico || null,
      promptReanudar: p.promptReanudar || 'Continúa exactamente donde te quedaste.',
      intentos: p.intentos || 1,
      ts: Date.now(),
    };
    pintarBannerCuota(x);
  }
  latidoResilienciaCuota();
}

setInterval(latidoResilienciaCuota, 10_000);
document.addEventListener('visibilitychange', () => { if (!document.hidden) latidoResilienciaCuota(); });
addEventListener('focus', () => setTimeout(latidoResilienciaCuota, 400));
