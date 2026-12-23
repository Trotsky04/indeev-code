/* Panel de telemetría local. */

const FLAGS_NUCLEO = [
  ['staticHarness', 'Harness estático Cache-Safe', 'Mantiene estable el prefijo de sistema entre turnos para no invalidar la caché de prompt. Lo aplica el núcleo al armar la sesión.'],
  ['scopedSkillsMcp', 'MCP acotado por alcance', 'Monta el servidor MCP «ramas» sólo en pestañas que tienen ramas. Lo aplica el núcleo al iniciar cada chat.'],
  ['preToolReadGuard', 'Guardián PreToolUse anti-relectura', 'Intercepta relecturas redundantes de archivos antes de que gasten contexto. Lo aplica el núcleo en el hook PreToolUse.'],
  ['turn1RepoMap', 'Mapa AST en Turno 1', 'Adjunta un RepoMap compacto al primer mensaje de cada chat nuevo. Lo comprueban la interfaz y el núcleo.'],
  ['zeroTokenRelay', 'Relevo determinista 0-tokens', 'Preselecciona el relevo armado desde el disco, sin pedir síntesis al modelo. El núcleo guarda la bandera; la aplica la interfaz.'],
];
const esFlagNucleo = (clave) => FLAGS_NUCLEO.some(([k]) => k === clave);

const FAMILIAS_SCRUBBER = 'Bloques PEM de llaves privadas, encabezados Bearer, prefijos sk-ant-*, sk-*, ghp_*, gho_*, github_pat_*, glpat-*, AKIA*, ASIA*, xox* y AIza*, parámetros de URL token, api_key, access_token y sig, credenciales usuario:clave@host y claves sensibles de JSON en minúsculas, camelCase o MAYÚSCULAS, incluidas password, contraseña, pwd, passphrase y PGPASSWORD.';

const DEV_FLAGS_BASE = {
  staticHarness: true,
  scopedSkillsMcp: true,
  preToolReadGuard: true,
  turn1RepoMap: true,
  zeroTokenRelay: true,
  masking: true,
  memPush: false,
  alertaRot: true,
};

const DEV_PARAMS_BASE = {
  rotAlertaPct: 60,
  rotPesoStaleReads: 0.25,
  rotPesoOutputsViejos: 0.15,
  repoMapMaxTokens: 1500,
  memoriaUmbralPush: 0.78,
  pesoBm25: 0.45,
  pesoVector: 0.55,
  decayDias: 45,
  memoriaMaxTokens: 800,
  retencionDias: 60,
};

const IC_DEV = {
  lab: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M6 2.2h4M6.8 2.2v3.4L3.1 12a1.4 1.4 0 0 0 1.2 2.1h7.4a1.4 1.4 0 0 0 1.2-2.1L9.2 5.6V2.2"/><path d="M4.6 10.2h6.8"/></svg>',
  util: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M5.2 7.4 7.8 2.6a1.2 1.2 0 0 1 2.2.6v3.2h2.7a1.3 1.3 0 0 1 1.3 1.5l-.8 4.6a1.4 1.4 0 0 1-1.4 1.2H5.2V7.4Z"/><path d="M2.4 7.4h2.8v6.3H2.4z"/></svg>',
  ruido: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M10.8 8.6 8.2 13.4a1.2 1.2 0 0 1-2.2-.6V9.6H3.3A1.3 1.3 0 0 1 2 8.1l.8-4.6a1.4 1.4 0 0 1 1.4-1.2h6.6v6.3Z"/><path d="M10.8 2.3h2.8v6.3h-2.8z"/></svg>',
  obsoleta: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"><circle cx="8" cy="8" r="5.8"/><path d="M4.1 11.9 11.9 4.1"/></svg>',
  alerta: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M8 2.4 1.9 13.2h12.2L8 2.4Z"/><path d="M8 6.4v3.4M8 11.7h.01"/></svg>',
  exportar: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M8 2.4v7.8M5.2 5.2 8 2.4l2.8 2.8"/><path d="M2.6 10.6v2.2a1 1 0 0 0 1 1h8.8a1 1 0 0 0 1-1v-2.2"/></svg>',
  chatDiag: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M2.4 3.4h11.2v7.6H6.2l-3.8 2.6V3.4Z"/><path d="M5.4 7.2h5.2M8 4.8v4.8"/></svg>',
};

const LAB_ESTADO = {
  tab: 'kpis',
  benchmark: null,
  benchmarkError: '',
  flagsError: '',
  genFlags: 0,
  bitacora: { tabla: 'todas', nivel: 'todas', rango: 0, buscar: '', datos: null, error: '', gen: 0, abiertos: new Set() },
  dias: 7,
  proyecto: '',
  proveedor: '',
  serieRotProv: 'global',
  filtroTrazas: 'todos',
  convFiltro: '',
  trazaSelKey: '',
  dash: null,
  trazas: [],
  replayRes: null,
  borradorParams: null,
  cargando: false,
};

function modoDevActivo() {
  return !!pref('modoDev', false);
}

function obtenerDevFlags() {
  return { ...DEV_FLAGS_BASE, ...(pref('devFlags', {}) || {}) };
}

function obtenerDevParams() {
  return { ...DEV_PARAMS_BASE, ...(pref('devParams', {}) || {}) };
}

function flagsNucleoActuales() {
  const f = obtenerDevFlags();
  return Object.fromEntries(FLAGS_NUCLEO.map(([k]) => [k, f[k] !== false]));
}

function leerFlagsNucleo(dato) {
  const fuente = dato?.flags && typeof dato.flags === 'object' ? dato.flags : dato;
  if (!fuente || typeof fuente !== 'object') return {};
  if (fuente.killSwitchAll === true) return Object.fromEntries(FLAGS_NUCLEO.map(([k]) => [k, false]));
  return Object.fromEntries(FLAGS_NUCLEO.filter(([k]) => typeof fuente[k] === 'boolean').map(([k]) => [k, fuente[k]]));
}

function pintarFlagsEnLab() {
  const flags = flagsNucleoActuales();
  const activas = Object.values(flags).filter(Boolean).length;
  for (const [k] of FLAGS_NUCLEO) {
    for (const sw of document.querySelectorAll(`[data-alternar="devf:${k}"]`)) {
      sw.classList.toggle('on', flags[k]);
      sw.setAttribute('aria-checked', String(flags[k]));
    }
  }
  const conteo = document.getElementById('dev-flags-conteo');
  if (conteo) {
    conteo.textContent = `${activas}/${FLAGS_NUCLEO.length} activas`;
    conteo.classList.toggle('bien', activas === FLAGS_NUCLEO.length);
  }
  const apagar = document.querySelector('[data-dev-acc="kill-switch"]');
  if (apagar) apagar.disabled = activas === 0;
  const restaurar = document.querySelector('[data-dev-acc="restaurar-flags"]');
  if (restaurar) restaurar.disabled = activas === FLAGS_NUCLEO.length;
}

function reflejarFlagsNucleo(leidas) {
  if (!Object.keys(leidas).length) return;
  fijarPref('devFlags', { ...obtenerDevFlags(), ...leidas });
  pintarFlagsEnLab();
}

function alCambiarFlagsEnNucleo(dato) {
  if (!E.home) return;
  const leidas = leerFlagsNucleo(dato);
  if (!Object.keys(leidas).length) return;
  LAB_ESTADO.genFlags += 1;
  LAB_ESTADO.flagsError = '';
  reflejarFlagsNucleo(leidas);
}
listen('flags_ab', ({ payload }) => alCambiarFlagsEnNucleo(payload));

function fijarFlagsNucleo(parcial, { killSwitch = false } = {}) {
  fijarPref('devFlags', { ...obtenerDevFlags(), ...parcial });
  const gen = ++LAB_ESTADO.genFlags;

  const flags = killSwitch ? { killSwitchAll: true } : { ...parcial };
  return invoke('telemetria_flags_fijar', { flags })
    .then(async (estado) => {
      LAB_ESTADO.flagsError = '';
      if (gen === LAB_ESTADO.genFlags) reflejarFlagsNucleo(leerFlagsNucleo(estado));
      else await sincronizarFlagsNucleo();
      return true;
    })
    .catch((e) => {
      LAB_ESTADO.flagsError = String(e);
      tostada(`El núcleo no confirmó las banderas: ${e}`, 4500);
      return false;
    });
}

async function sincronizarFlagsNucleo() {
  const gen = LAB_ESTADO.genFlags;
  try {
    const r = await invoke('telemetria_flags_obtener');
    if (gen !== LAB_ESTADO.genFlags) return;
    reflejarFlagsNucleo(leerFlagsNucleo(r));
    LAB_ESTADO.flagsError = '';
  } catch (e) {
    LAB_ESTADO.flagsError = String(e);
  }
}

function alternarModoDevAtajo() {
  const estaba = modoDevActivo();
  if (!estaba) {
    fijarPref('modoDev', true);
    tostada('Modo desarrollador activado · abriendo Lab Dev', 2400);
  }
  E._seccionAjustes = 'labdev';
  if (E.vista?.tipo === 'ajustes') {
    pintarAjustes('labdev');
  } else {
    irA('ajustes');
  }
}

function extraerRutasDeEntradaHerramienta(entrada) {
  if (!entrada || typeof entrada !== 'object') return [];
  const out = [];
  const pushRuta = (v) => {
    if (typeof v === 'string' && v.trim()) out.push(v.trim());
  };
  for (const k of ['file_path', 'path', 'Path', 'DirectoryPath', 'SearchPath', 'notebook_path', 'ruta', 'target_file']) {
    pushRuta(entrada[k]);
  }
  if (Array.isArray(entrada.paths)) entrada.paths.forEach(pushRuta);
  if (Array.isArray(entrada.archivos)) entrada.archivos.forEach(pushRuta);
  return [...new Set(out)];
}

function iniciarTelemetriaTurno(x, textoPrompt = '', turnoClave = x?.turnoMotor || null) {
  if (!x || x.esSalaInvitado) return;
  const pctAntes = x.contexto?.ventana > 0
    ? Math.min(100, Math.round((x.contexto.usados / x.contexto.ventana) * 1000) / 10)
    : 0;
  const esCorreccion = /\b(ya te dije|otra vez|no le[ií]ste|olvidaste|te hab[ií]a dicho|repetiste)\b/i.test(String(textoPrompt || ''));
  x._telArchivosSesion ||= new Set();
  x._telTurno = {
    turnoClave,
    herramientas: 0, reintentos: 0, textoVisibleMs: null,
    tsInicio: Date.now(),
    reads: 0,
    greps: 0,
    edits: 0,
    erroresTool: 0,
    archivosLeidos: new Set(),
    archivosEditados: new Set(),
    ventanaPctAntes: pctAntes,
    correccionHumana: esCorreccion ? 1 : 0,
  };
}

function registrarHerramientaTelemetria(x, nombre, entrada) {
  if (!x || x.esSalaInvitado) return;
  if (!x._telTurno) iniciarTelemetriaTurno(x, '');
  const t = x._telTurno;
  t.herramientas += 1;
  const nom = String(nombre || '');
  const rutas = extraerRutasDeEntradaHerramienta(entrada);

  if (['Read', 'read_file', 'NotebookRead', 'mcp__sala__leer_aporte', 'Leer'].includes(nom)) {
    t.reads += 1;
    for (const r of rutas) {
      t.archivosLeidos.add(r);
      x._telArchivosSesion.add(r);
      if (x._postRelevo?.archivosPrevios.has(r) && !x._postRelevo.archivosEditadosPost.has(r)) {
        x._postRelevo.reLeidos.add(r);
      }
    }
  } else if (['Grep', 'Glob', 'LS', 'grep_search', 'find_by_name', 'list_dir', 'Buscar'].includes(nom)) {
    t.greps += 1;
  } else if (['Edit', 'Write', 'MultiEdit', 'NotebookEdit', 'edit_file', 'write_file', 'apply_patch'].includes(nom)) {
    t.edits += 1;
    for (const r of rutas) {
      t.archivosEditados.add(r);
      x._telArchivosSesion.add(r);
      if (x._postRelevo?.archivosPrevios) {
        x._postRelevo.archivosEditadosPost.add(r);
      }
    }
  }
}

function registrarResultadoHerramientaTelemetria(x, esError) {
  if (!x || !esError || !x._telTurno) return;
  x._telTurno.erroresTool += 1;
  if (x._postRelevo) x._postRelevo.erroresAcum += 1;
}

function medirEsperaPermisos(x) {
  const t = x._telTurno;
  if (!t || t.desdePermiso == null || x.permisos.size) return;
  t.esperaMs = (t.esperaMs ?? 0) + Math.max(0, Date.now() - t.desdePermiso);
  t.desdePermiso = null;
}

function emitirTelemetriaFinTurno(x, ev, claveRecuperada = null) {
  if (!x || x.esSalaInvitado || x.controles > 0) return;
  const enCurso = x._telTurno;
  const t = (enCurso && (!claveRecuperada || enCurso.turnoClave === claveRecuperada) ? enCurso : null) || {
    tsInicio: Date.now(),
    reads: 0,
    greps: 0,
    edits: 0,
    erroresTool: 0,
    archivosLeidos: new Set(),
    archivosEditados: new Set(),
    ventanaPctAntes: 0,
    correccionHumana: 0,
  };
  if (!claveRecuperada || enCurso?.turnoClave === claveRecuperada) x._telTurno = null;

  const ventanaMax = x.contexto?.ventana || 0;
  const pctDespues = ventanaMax > 0
    ? Math.min(100, Math.round((x.contexto.usados / ventanaMax) * 1000) / 10)
    : t.ventanaPctAntes;
  const durMs = ev?.duracion_ms != null ? Number(ev.duracion_ms) : Math.max(0, Date.now() - t.tsInicio);
  const modelo = (typeof modeloActivoId === 'function' ? modeloActivoId(x) : x.modeloReal || x.modelo) || 'auto';
  const flags = obtenerDevFlags();

  invoke('telemetria_turno', {
    registro: {
      tsMs: Date.now(),
      turnoClave: t.turnoClave || claveRecuperada,
      convId: String(x.conv || x.sessionId || `hilo-${hiloIdDeMotor(x)}`),
      hiloId: hiloIdDeMotor(x),
      proyecto: String(x.cwd || ''),
      proveedor: String(x.proveedor || 'claude'),
      modelo: String(modelo),
      duracionMs: Math.round(durMs),
      medicion: ev?.medicion ?? null,
      clase: x.flujo ? 'rol' : x.esRama ? (x.modoRama === 'fork' ? 'fork' : 'rama') : 'principal',
      herramientas: ev?.herramientas ?? t.herramientas ?? null,
      bytesSalida: ev?.bytes_salida ?? null,
      esperaMs: t.desdePermiso == null ? (t.esperaMs ?? null) : null,
      reintentos: t.reintentos ?? null,
      textoVisibleMs: t.textoVisibleMs ?? null,
      tokensIn: Number(ev?.tokens_entrada || 0),
      tokensOut: Number(ev?.tokens_salida || 0),
      cacheReadTokens: Number(ev?.cache_read_tokens || 0),
      cacheWriteTokens: Number(ev?.cache_write_tokens || 0),
      ventanaMax: Number(ventanaMax),
      ventanaPctAntes: Number(t.ventanaPctAntes || 0),
      ventanaPctDespues: Number(pctDespues || 0),
      saludCtxScore: x.saludCtx?.score != null ? Number(x.saludCtx.score) : null,
      staleReadsCount: Number(x.saludCtx?.staleReads || 0),
      numReads: t.reads,
      numGreps: t.greps,
      numEdits: t.edits,
      numErroresTool: t.erroresTool,
      ok: !!ev?.ok,
      experimentoFlags: flags,
      costoUsd: ev?.costo != null ? Number(ev.costo) : 0,
      archivosLeidos: [...t.archivosLeidos],
      archivosEditados: [...t.archivosEditados],
    },
  }).catch(() => {});

  const pr = x._postRelevo;
  if (pr && t === enCurso && pr.turnosRestantes > 0) {
    if (pr.enCurso && pr.enCurso === t.turnoClave) {
      pr.enCurso = null;
    } else {
      pr.erroresAcum += ev?.ok ? 0 : 1;
      pr.correccionAcum = Math.max(pr.correccionAcum, t.correccionHumana || 0);
      pr.turnosRestantes -= 1;
    }
    const muestra = {
      convId: pr.convId,
      archivosReLeidos3t: pr.reLeidos.size,
      erroresEn3t: pr.erroresAcum,
      correccionHumana3t: pr.correccionAcum,
    };
    pr.id.then((eventoId) => eventoId > 0 && invoke('telemetria_actualizar_post_relevo', {
      actualizacion: { eventoId, ...muestra },
    })).catch(() => {});

    if (pr.turnosRestantes <= 0) {
      x._postRelevo = null;
    }
  }
}

async function registrarCompactacionTelemetria(hiloOrigen, hiloDestino, {
  tipo = 'nativo',
  tokensAntes = 0,
  tokensDespues = 0,
  latenciaMs = null,
  turnoClave = hiloOrigen?._telTurno?.turnoClave ?? null,
  eventoClave = null,
  mensajeCompactado = null,
  historico = false,
} = {}) {
  if (!hiloOrigen) return 0;
  const destino = hiloDestino || hiloOrigen;
  const archivosPrev = new Set([
    ...(hiloOrigen.archivosTocados || []),
    ...(hiloOrigen._telArchivosSesion || []),
  ]);

  const pr = {
    convId: String(destino.conv || hiloOrigen.conv || `hilo-${hiloIdDeMotor(destino)}`),
    enCurso: destino._telTurno?.turnoClave ?? null,
    turnosRestantes: 3, archivosPrevios: archivosPrev,
    archivosEditadosPost: new Set(), reLeidos: new Set(), erroresAcum: 0, correccionAcum: 0,
  };
  if (!historico && (!eventoClave || destino._ultimoCorteTel !== eventoClave)) {
    destino._postRelevo = pr;
    destino._ultimoCorteTel = eventoClave;
  }
  pr.id = invoke('telemetria_compactacion', {
      registro: {
        tsMs: Date.now(),
        turnoClave,
        eventoClave,
        convId: pr.convId,
        proyecto: String(destino.cwd || hiloOrigen.cwd || ''),
        proveedorOrigen: String(hiloOrigen.proveedor || 'claude'),
        proveedorDestino: String(destino.proveedor || hiloOrigen.proveedor || 'claude'),
        tipo,
        tokensAntes: Math.round(Number(tokensAntes || 0)),
        tokensDespues: Math.round(Number(tokensDespues || 0)),
        latenciaMs: Number.isFinite(latenciaMs) && latenciaMs >= 0 ? Math.round(latenciaMs) : null,
      },
    }).then((res) => Number(res?.id || 0)).catch(() => 0);
  const eventoId = await pr.id;

  if (mensajeCompactado && eventoId > 0) {
    mensajeCompactado._telCompId = eventoId;
    adjuntarChipFeedbackCompactado(mensajeCompactado);
  }
  return eventoId;
}

function adjuntarChipFeedbackCompactado(m) {
  if (!modoDevActivo() || !m?.el || !m._telCompId) return;
  if (m.el.querySelector('.dev-fb-inline')) return;
  const barra = document.createElement('span');
  barra.className = 'dev-fb-inline';
  barra.innerHTML = `<button type="button" class="dev-fb-mini${m._fbVal === 1 ? ' on-ok' : ''}" data-fb-comp="${m._telCompId}" data-fb-val="1" title="Marcar relevo/compactación como útil (Lab Dev)">${IC_DEV.util}</button>`
    + `<button type="button" class="dev-fb-mini${m._fbVal === -1 ? ' on-mal' : ''}" data-fb-comp="${m._telCompId}" data-fb-val="-1" title="Marcar relevo/compactación con pérdida de contexto (Lab Dev)">${IC_DEV.ruido}</button>`;
  barra.addEventListener('click', async (ev) => {
    const btn = ev.target.closest('[data-fb-comp]');
    if (!btn) return;
    ev.stopPropagation();
    const id = Number(btn.dataset.fbComp);
    const val = Number(btn.dataset.fbVal);
    const nuevo = m._fbVal === val ? 0 : val;
    m._fbVal = nuevo;
    await invoke('telemetria_calificar', { tabla: 'relevo', id, feedback: nuevo, marcarObsoleta: null, candidatoId: null }).catch(() => {});
    barra.querySelectorAll('.dev-fb-mini').forEach((b) => {
      const bv = Number(b.dataset.fbVal);
      b.classList.toggle('on-ok', nuevo === 1 && bv === 1);
      b.classList.toggle('on-mal', nuevo === -1 && bv === -1);
    });
    tostada(nuevo === 1 ? 'Relevo etiquetado como útil en Lab Dev' : nuevo === -1 ? 'Relevo etiquetado con pérdida en Lab Dev' : 'Etiqueta eliminada', 1800);
  });
  m.el.appendChild(barra);
}

function latenciaTelemetria(ms) { return ms == null ? 'Sin medición' : ms + ' ms'; }

function fmtNum(n) {
  const v = Number(n || 0);
  if (v >= 1_000_000) return `${(v / 1_000_000).toFixed(2)}M`;
  if (v >= 10_000) return `${(v / 1_000).toFixed(1)}k`;
  return v.toLocaleString('es-MX');
}

function fmtBytesCorto(b) {
  const v = Number(b || 0);
  if (v >= 1024 * 1024) return `${(v / (1024 * 1024)).toFixed(1)} MB`;
  if (v >= 1024) return `${Math.round(v / 1024)} KB`;
  return `${v} B`;
}

function renderGraficaContextRotSvg(serie) {
  const puntos = Array.isArray(serie) && serie.length === 5
    ? serie
    : ['0-25%', '25-50%', '50-70%', '70-85%', '85%+'].map((b) => ({ bucket: b, turnos: 0, tasaErrorPct: 0, duracionPromMs: 0, readsProm: 0 }));

  const W = 620, H = 208, padL = 44, padR = 46, padT = 20, padB = 42;
  const plotW = W - padL - padR;
  const plotH = H - padT - padB;
  const maxErr = Math.max(25, ...puntos.map((p) => Number(p.tasaErrorPct || 0) * 1.18));
  const maxDurS = Math.max(10, ...puntos.map((p) => (Number(p.duracionPromMs || 0) / 1000) * 1.18));

  const stepX = plotW / puntos.length;
  const gridLines = [0, 0.25, 0.5, 0.75, 1].map((f) => {
    const y = (padT + plotH * (1 - f)).toFixed(1);
    const valErr = Math.round(maxErr * f);
    const valDur = Math.round(maxDurS * f);
    return `<line x1="${padL}" y1="${y}" x2="${W - padR}" y2="${y}" stroke="var(--linea)" stroke-dasharray="3 3" stroke-width="1"/>`
      + `<text x="${padL - 7}" y="${Number(y) + 3.5}" text-anchor="end" font-size="10" fill="var(--tenue)">${valErr}%</text>`
      + `<text x="${W - padR + 7}" y="${Number(y) + 3.5}" text-anchor="start" font-size="10" fill="var(--tenue)">${valDur}s</text>`;
  }).join('');

  const polyCoords = [];
  const barras = puntos.map((p, i) => {
    const cx = padL + stepX * i + stepX / 2;
    const bw = Math.min(44, stepX * 0.46);
    const errPct = Number(p.tasaErrorPct || 0);
    const durS = Number(p.duracionPromMs || 0) / 1000;
    const hErr = Math.max(errPct > 0 ? 3 : 0, (errPct / maxErr) * plotH);
    const yErr = padT + plotH - hErr;
    const yDur = padT + plotH - Math.min(plotH, (durS / maxDurS) * plotH);
    polyCoords.push(`${cx.toFixed(1)},${yDur.toFixed(1)}`);

    const colorBarra = errPct >= 30 ? 'var(--mal)' : errPct >= 14 ? '#e0af68' : 'color-mix(in srgb, var(--acento) 72%, transparent)';
    return `<g class="dev-rot-col">
      <title>${esc(p.bucket)} · ${p.turnos} turnos · Tasa error tool: ${errPct}% · Duración prom: ${durS.toFixed(1)}s · Reads/turno: ${p.readsProm}</title>
      <rect x="${(cx - bw / 2).toFixed(1)}" y="${yErr.toFixed(1)}" width="${bw.toFixed(1)}" height="${hErr.toFixed(1)}" rx="5" fill="${colorBarra}" opacity="0.88"/>
      <text x="${cx.toFixed(1)}" y="${H - 22}" text-anchor="middle" font-size="11" font-weight="600" fill="var(--texto)">${esc(p.bucket)}</text>
      <text x="${cx.toFixed(1)}" y="${H - 8}" text-anchor="middle" font-size="9.5" fill="var(--tenue)">n=${p.turnos}</text>
    </g>`;
  }).join('');

  const nodosLinea = polyCoords.map((pt, i) => {
    const [x, y] = pt.split(',');
    const durS = (Number(puntos[i].duracionPromMs || 0) / 1000).toFixed(1);
    return `<circle cx="${x}" cy="${y}" r="3.6" fill="var(--superficie)" stroke="var(--bien)" stroke-width="2"><title>Duración promedio: ${durS}s</title></circle>`;
  }).join('');

  return `<div class="dev-svg-wrap">
    <svg viewBox="0 0 ${W} ${H}" class="dev-rot-svg" role="img" aria-label="Curva de Context Rot por porcentaje de ventana">
      ${gridLines}
      ${barras}
      <polyline points="${polyCoords.join(' ')}" fill="none" stroke="var(--bien)" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/>
      ${nodosLinea}
    </svg>
    <div class="dev-rot-leyenda">
      <span><i class="dev-leg-box" style="background:var(--acento)"></i> Barras: % de turnos con errores de herramientas (eje izq.)</span>
      <span><i class="dev-leg-line" style="background:var(--bien)"></i> Línea: duración promedio por turno en segundos (eje der.)</span>
    </div>
  </div>`;
}

function htmlSubvistaKpis(dash) {
  const k = dash?.kpis || {};
  const m = dash?.motor || {};
  const provsDisp = Object.keys(dash?.curvaRot?.porProveedor || {});
  const serieActiva = LAB_ESTADO.serieRotProv !== 'global' && dash?.curvaRot?.porProveedor?.[LAB_ESTADO.serieRotProv]
    ? dash.curvaRot.porProveedor[LAB_ESTADO.serieRotProv]
    : dash?.curvaRot?.global;

  const anomalias = dash?.anomalias || [];

  return `
    <section class="aj-panel">
      <div class="aj-panel-cab">
        <div>
          <h2>Métricas reales de línea base y Prompt Caching</h2>
          <p>SQLite WAL local (${esc(fmtBytesCorto(m.tamanoDbBytes))}) · ${fmtNum(m.escritos)} eventos persistidos · <b>${m.drops || 0} drops</b> · último flush ${m.ultimoFlushUs || 0} µs.</p>
        </div>
        <div class="secreto-fila">
          <div class="segmentado">
            ${[[7, '7d'], [30, '30d'], [0, 'Todo']].map(([d, et]) => `<button type="button" data-dev-dias="${d}" class="${LAB_ESTADO.dias === d ? 'on' : ''}">${et}</button>`).join('')}
          </div>
          <select class="campo dev-sel-compacto" id="dev-sel-proy" title="Filtrar por proyecto">
            <option value="">Todos los proyectos</option>
            ${(dash?.proyectos || []).map(({ hash, etiqueta }) => `<option value="${esc(hash)}" ${LAB_ESTADO.proyecto === hash ? 'selected' : ''}>${esc(etiqueta)}</option>`).join('')}
          </select>
          <select class="campo dev-sel-compacto" id="dev-sel-prov" title="Filtrar por proveedor">
            <option value="">Todos los motores</option>
            ${['claude', 'codex', 'gemini'].map((pv) => `<option value="${pv}" ${LAB_ESTADO.proveedor === pv ? 'selected' : ''}>${esc(PROV[pv]?.nombre || pv)}</option>`).join('')}
          </select>
          <button type="button" class="boton" data-dev-acc="refrescar">${IC.recargar} Actualizar</button>
        </div>
      </div>

      <div class="aj-grid3 dev-kpis-grid">
        <div class="aj-kpi">
          <span>Prompt Cache Hit</span>
          <strong style="color:${(k.cacheHitPct || 0) >= 55 ? 'var(--bien)' : 'var(--texto)'}">${(k.cacheHitPct || 0).toFixed(1)} %</strong>
          <small>${fmtNum(k.cacheReadTokens)} leídos de caché / ${fmtNum(k.tokensIn)} tokens entrada</small>
        </div>
        <div class="aj-kpi">
          <span>Amnesia Post-Relevo (3t)</span>
          <strong style="color:${(k.amnesiaPostRelevo || 0) >= 3 ? 'var(--mal)' : 'var(--texto)'}">${(k.amnesiaPostRelevo || 0).toFixed(2)} arch.</strong>
          <small>${k.relevos || 0} relevos/compactaciones · fracción restante ${k.ratioCompresionProm == null ? 'sin medición' : Math.round(k.ratioCompresionProm * 100) + '%'}</small>
        </div>
        <div class="aj-kpi">
          <span>Exploración por turno</span>
          <strong>${(k.readsPorTurno || 0).toFixed(1)} reads · ${(k.grepsPorTurno || 0).toFixed(1)} greps</strong>
          <small>${fmtNum(k.turnos)} turnos medidos · ${fmtNum(k.editsTotales)} ediciones</small>
        </div>
        <div class="aj-kpi">
          <span>Edit Recall (Repo Map)</span>
          <strong>${k.editRecallPct != null ? `${k.editRecallPct.toFixed(1)} %` : 'Línea base'}</strong>
          <small>${k.repomapEventos ? `${k.repomapEventos} mapas evaluados` : 'Listo para comparar Repo Map AST ON vs OFF'}</small>
        </div>
        <div class="aj-kpi">
          <span>Precisión Etiquetada</span>
          <strong>${k.precisionHumanaPct != null ? `${k.precisionHumanaPct.toFixed(1)} %` : 'Sin etiquetas'}</strong>
          <small>${(k.memoriaCalificados || 0) + (k.relevosCalificados || 0)} trazas calificadas en Inspector</small>
        </div>
        <div class="aj-kpi">
          <span>Salud Contexto & Latencia p95</span>
          <strong>${(k.saludPromedio ?? 100).toFixed(0)}/100 · ${((k.latenciaP95TurnoMs || 0) / 1000).toFixed(1)}s</strong>
          <small>AST p95: ${k.latenciaP95AstMs || 0} ms · Memoria p95: ${latenciaTelemetria(k.latenciaP95MemoriaMs)}</small>
        </div>
      </div>
    </section>

    <section class="aj-panel">
      <div class="aj-panel-cab">
        <div>
          <h2>Curva empírica de Context Rot por saturación de ventana</h2>
          <p>Identifica en qué porcentaje exacto de ventana se disparan los fallos de herramientas y la latencia en tus repositorios.</p>
        </div>
        <div class="segmentado">
          <button type="button" data-dev-rot-prov="global" class="${LAB_ESTADO.serieRotProv === 'global' ? 'on' : ''}">Global</button>
          ${provsDisp.map((pv) => `<button type="button" data-dev-rot-prov="${esc(pv)}" class="${LAB_ESTADO.serieRotProv === pv ? 'on' : ''}">${esc(PROV[pv]?.nombre || pv)}</button>`).join('')}
        </div>
      </div>
      ${renderGraficaContextRotSvg(serieActiva)}
    </section>

      <section class="aj-panel">
        <div class="aj-panel-cab">
          <div>
            <h2>${IC_DEV.alerta} Anomalías detectadas por el harness</h2>
            <p>Vigilancia automática de <code>CACHE_DROP</code>, <code>THRASHING_READ</code>, <code>RELEVO_AMNESIA</code> y <code>HIGH_ROT</code>.</p>
          </div>
        </div>
        ${!anomalias.length
          ? '<p class="ayuda" style="margin:0">Cero anomalías detectadas en el rango seleccionado.</p>'
          : `<div class="dev-anom-lista">${anomalias.slice(0, 12).map((a) => `<div class="dev-anom-item${a.resuelta ? ' resuelta' : ''}">
              <div class="dev-anom-top">
                <span class="chip ${a.severidad === 'crit' ? 'mal' : 'acento'}">${esc(a.codigo)}</span>
                <small>${esc(hace(a.tsMs))}</small>
                <div style="margin-left:auto;display:flex;gap:6px">
                  ${a.convId ? `<button type="button" class="ps-link-btn" data-dev-saltar-conv="${esc(a.convId)}">Ver traza</button>` : ''}
                  ${!a.resuelta ? `<button type="button" class="ps-link-btn" data-dev-resolver-anom="${a.id}">Resolver</button>` : '<span class="chip">Resuelta</span>'}
                </div>
              </div>
              <p>${esc(a.detalle?.mensaje || JSON.stringify(a.detalle || {}))}</p>
            </div>`).join('')}</div>`}
      </section>`;
}

function htmlPanelFlagsNucleo() {
  const flags = flagsNucleoActuales();
  const activas = Object.values(flags).filter(Boolean).length;
  return `
    <section class="aj-panel">
      <div class="aj-panel-cab">
        <div>
          <h2>Optimizaciones del núcleo (A/B en vivo)</h2>
          <p>Cada turno queda etiquetado en <code>experimento_flags</code> con estas 5 banderas. Los cambios aplican de inmediato.</p>
        </div>
        <div class="secreto-fila">
          <span class="chip${activas === FLAGS_NUCLEO.length ? ' bien' : ''}" id="dev-flags-conteo">${activas}/${FLAGS_NUCLEO.length} activas</span>
          <button type="button" class="boton" data-dev-acc="kill-switch" ${activas === 0 ? 'disabled' : ''}>${IC.parar}<span>Kill-Switch 0 ms · Desactivar optimizaciones</span></button>
          <button type="button" class="boton primario" data-dev-acc="restaurar-flags" ${activas === FLAGS_NUCLEO.length ? 'disabled' : ''}>${IC.recargar}<span>Restaurar 5 optimizaciones</span></button>
        </div>
      </div>
      ${LAB_ESTADO.flagsError ? `<p class="dev-aviso-nucleo" role="status">${IC_DEV.alerta}<span>El núcleo no respondió: ${esc(LAB_ESTADO.flagsError)}. Se muestra la preferencia local.</span></p>` : ''}
      <div class="aj-pm-toggles">
        ${FLAGS_NUCLEO.map(([k, titulo, sub]) => tarjetaToggle(titulo, sub, `devf:${k}`, flags[k])).join('')}
      </div>
    </section>`;
}

function filasBenchmark(res) {
  const porClave = new Map((res?.porFlag || []).map((f) => [f.flag, f]));
  return FLAGS_NUCLEO.map(([clave, titulo]) => ({ clave, titulo, datos: porClave.get(clave) || null }));
}

function celdasBenchmark(lado) {
  const turnos = Number(lado?.turnos || 0);
  const hay = turnos > 0;
  const cache = lado?.cacheHitPct == null ? null : Number(lado.cacheHitPct);
  const efProm = lado?.tokEfectivosProm == null ? null : Number(lado.tokEfectivosProm);
  const efEdit = lado?.tokEfectivosPorEdicion == null ? null : Number(lado.tokEfectivosPorEdicion);
  return {
    turnos,
    cache: hay && cache != null ? `${cache.toFixed(1)} %` : '—',
    efProm: hay && efProm != null ? fmtNum(Math.round(efProm)) : '—',
    efEdit: hay && efEdit != null && efEdit > 0 ? fmtNum(Math.round(efEdit)) : '—',
  };
}

function htmlPanelBenchmark() {
  const filas = filasBenchmark(LAB_ESTADO.benchmark);
  const hayDatos = filas.some((f) => f.datos);
  const filaLado = (nombre, c, extra = '') => `<tr>
    ${extra}
    <td data-col="Estado"><span class="chip${nombre === 'ON' ? ' bien' : ''}">${nombre}</span></td>
    <td data-col="Turnos">${fmtNum(c.turnos)}</td>
    <td data-col="% Caché">${c.cache}</td>
    <td data-col="tok_efectivos prom.">${c.efProm}</td>
    <td data-col="tok_efectivos / edición exitosa">${c.efEdit}</td>`;
  const cuerpo = filas.map((f) => {
    const on = celdasBenchmark(f.datos?.on);
    const off = celdasBenchmark(f.datos?.off);

    const ahorro = on.turnos && off.turnos && f.datos?.ahorroPct != null ? Number(f.datos.ahorroPct) : null;
    const tdAhorro = ahorro == null
      ? '<span class="tenue" title="Hacen falta turnos con la bandera encendida y apagada">Sin muestra</span>'
      : `<b class="${ahorro > 0 ? 'dev-ahorro-bien' : ahorro < 0 ? 'dev-ahorro-mal' : ''}">${ahorro > 0 ? '+' : ''}${ahorro.toFixed(1)} %</b>`;
    return `<tbody>
      ${filaLado('ON', on, `<th scope="rowgroup" rowspan="2" class="dev-bench-flag">${esc(f.titulo)}</th>`)}
      <td rowspan="2" class="dev-bench-ahorro" data-col="% ahorro">${tdAhorro}</td></tr>
      ${filaLado('OFF', off)}</tr>
    </tbody>`;
  }).join('');

  return `
    <section class="aj-panel dev-bench">
      <div class="aj-panel-cab">
        <div>
          <h2><span>Comparativa <code>tok_efectivos</code> / edición exitosa</span></h2>
          <p>Turnos reales con cada bandera encendida frente a apagada. Ahorro positivo: la optimización gasta menos tokens ponderados por cada edición que sale bien.</p>
        </div>
        <div class="segmentado" role="group" aria-label="Rango de la comparativa">
          ${[[7, '7d'], [30, '30d'], [0, 'Todo']].map(([d, et]) => `<button type="button" data-dev-dias="${d}" class="${LAB_ESTADO.dias === d ? 'on' : ''}" aria-pressed="${LAB_ESTADO.dias === d}">${et}</button>`).join('')}
        </div>
      </div>
      ${LAB_ESTADO.benchmarkError ? `<p class="dev-aviso-nucleo" role="status">${IC_DEV.alerta}<span>No se pudo calcular la comparativa: ${esc(LAB_ESTADO.benchmarkError)}</span></p>` : ''}
      ${!hayDatos && !LAB_ESTADO.benchmarkError ? '<p class="ayuda">Aún no hay turnos etiquetados en este rango.</p>' : ''}
      <div class="dev-tabla-wrap">
        <table class="dev-tabla dev-tabla-bench">
          <thead>
            <tr><th scope="col">Bandera</th><th scope="col">Estado</th><th scope="col">Turnos</th><th scope="col">% Caché</th><th scope="col"><code>tok_efectivos</code> prom.</th><th scope="col"><code>tok_efectivos</code> / edición exitosa</th><th scope="col">% ahorro</th></tr>
          </thead>
          ${cuerpo}
        </table>
      </div>
    </section>`;
}

const NIVELES_BITACORA = { info: ['Info', ''], warn: ['Aviso', 'aviso'], error: ['Error', 'mal'], crit: ['Crítico', 'mal crit'] };

function filtroBitacora() {
  const b = LAB_ESTADO.bitacora;
  return {
    tabla: b.tabla,
    nivel: b.nivel,
    buscar: b.buscar.trim() || null,
    desdeMs: b.rango ? Date.now() - b.rango * 3600_000 : null,
    limite: 200,
  };
}

async function consultarBitacora() {
  const b = LAB_ESTADO.bitacora;
  const gen = ++b.gen;
  try {
    const datos = await invoke('bitacora_consultar', { filtro: filtroBitacora() });
    if (gen !== b.gen) return false;
    b.datos = datos;
    b.error = '';
  } catch (e) {
    if (gen !== b.gen) return false;
    b.datos = null;
    b.error = String(e);
  }
  return true;
}

function htmlResumenBitacora() {
  const r = LAB_ESTADO.bitacora.datos?.resumen;
  const a = r?.archivoJsonl;
  const mb = (n) => Math.round(Number(n || 0) / (1024 * 1024));
  const criticos = Number(r?.seguridadCriticos || 0);
  return `
    <div class="dev-bit-resumen">
      <div class="aj-kpi">
        <span>Rotación del archivo</span>
        <strong>${a ? `${a.maxArchivos} × ${mb(a.maxBytesPorArchivo)} MB` : '—'}</strong>
        <small>${a ? `${Number(a.rotacionesActivas || 0) + 1} de ${a.maxArchivos} en uso · ${a.permisos0600 ? 'permisos 0600 verificados' : 'permisos distintos de 0600'}` : 'Sin lectura del archivo'}</small>
      </div>
      <div class="aj-kpi">
        <span>Tamaño actual</span>
        <strong>${a ? esc(fmtBytesCorto(a.bytesActuales)) : '—'}</strong>
        <small title="${esc(a?.ruta || '')}">indeev-ops.jsonl</small>
      </div>
      <div class="aj-kpi${criticos ? ' dev-kpi-critico' : ''}">
        <span>Eventos críticos</span>
        <strong>${r ? fmtNum(criticos) : '—'}</strong>
        <small>${r ? `${fmtNum(r.seguridadTotal)} de seguridad · ${fmtNum(r.orquestacionTotal)} de orquestación` : 'Sin datos'}</small>
      </div>
      <div class="aj-kpi">
        <span>Sanitización</span>
        <strong class="dev-sello">${IC.escudo}<span>Secret Scrubber activo</span></strong>
        <small title="${esc(FAMILIAS_SCRUBBER)}">Redacta llaves PEM, Bearer, claves de API conocidas y credenciales en URL</small>
      </div>
    </div>`;
}

function htmlEventosBitacora() {
  const b = LAB_ESTADO.bitacora;
  if (b.error) return `<p class="dev-aviso-nucleo" role="status">${IC_DEV.alerta}<span>No se pudo consultar la bitácora: ${esc(b.error)}</span></p>`;
  const eventos = b.datos?.eventos || [];
  if (!eventos.length) return '<p class="ayuda dev-bit-vacio">Ningún evento coincide con estos filtros.</p>';
  return `<ul class="dev-bit-lista">${eventos.map((ev) => {
    const [etiqueta, clase] = NIVELES_BITACORA[ev.nivel] || NIVELES_BITACORA.info;
    const clave = `${ev.tabla}-${ev.id}`;
    const fecha = new Date(Number(ev.tsMs || 0));
    const detalle = {
      actor: ev.actor || undefined,
      resultado: ev.resultado || undefined,
      convId: ev.convId || undefined,
      flujoId: ev.flujoId || undefined,
      duracionMs: ev.duracionMs ?? undefined,
      detalle: ev.detalle || {},
    };
    return `<li>
      <details class="dev-bit-ev" data-bit-clave="${esc(clave)}" ${b.abiertos.has(clave) ? 'open' : ''}>
        <summary>
          <time datetime="${esc(fecha.toISOString())}">${esc(fecha.toLocaleString('es-MX', { day: '2-digit', month: 'short', hour: '2-digit', minute: '2-digit', second: '2-digit' }))}</time>
          <span class="dev-bit-nivel ${clase}">${etiqueta}</span>
          <span class="dev-bit-que"><b>${esc(ev.accion || '')}</b><small>${esc(ev.tabla === 'seguridad' ? 'Seguridad' : 'Orquestación')} · ${esc(ev.origen || '')}${ev.resultado ? ` · ${esc(ev.resultado)}` : ''}</small></span>
          <span class="dev-bit-chev" aria-hidden="true">${IC.chevDer}</span>
        </summary>
        <pre>${esc(JSON.stringify(detalle, null, 2))}</pre>
      </details>
    </li>`;
  }).join('')}</ul>`;
}

function htmlSubvistaBitacora() {
  const b = LAB_ESTADO.bitacora;
  const seg = (attr, opciones, actual, rotulo) => `<div class="segmentado" role="group" aria-label="${rotulo}">
    ${opciones.map(([v, t]) => `<button type="button" ${attr}="${v}" class="${String(actual) === String(v) ? 'on' : ''}" aria-pressed="${String(actual) === String(v)}">${t}</button>`).join('')}
  </div>`;
  return `
    <section class="aj-panel dev-bit">
      <div class="aj-panel-cab">
        <div>
          <h2><span>Bitácora Forense y Seguridad (<code>indeev-ops.jsonl</code>)</span></h2>
          <p>Registro local de eventos de seguridad (90 días) y de orquestación (30 días). Nada sale de este Mac.</p>
        </div>
        <button type="button" class="boton" data-dev-acc="bitacora-actualizar">${IC.recargar}<span>Actualizar</span></button>
      </div>
      <div id="dev-bit-resumen">${htmlResumenBitacora()}</div>
      <div class="dev-bit-filtros">
        ${seg('data-bit-tabla', [['todas', 'Todas'], ['seguridad', 'Auditoría de Seguridad · 90d'], ['orquestacion', 'Operaciones y Orquestación · 30d']], b.tabla, 'Tabla')}
        ${seg('data-bit-nivel', [['todas', 'Todas'], ['info', 'Info'], ['warn', 'Aviso'], ['error', 'Error'], ['crit', 'Crítico']], b.nivel, 'Severidad')}
        <div class="dev-bit-busqueda">
          <input type="search" class="campo" id="dev-bit-buscar" value="${esc(b.buscar)}" placeholder="Buscar acción, origen o detalle…" aria-label="Buscar en la bitácora" spellcheck="false">
          <select class="campo dev-sel-compacto" id="dev-bit-rango" aria-label="Periodo">
            ${[[0, 'Todo el periodo'], [24, 'Últimas 24 h'], [168, 'Últimos 7 días'], [720, 'Últimos 30 días']].map(([v, t]) => `<option value="${v}" ${b.rango === v ? 'selected' : ''}>${t}</option>`).join('')}
          </select>
        </div>
      </div>
      <div id="dev-bit-eventos" aria-live="polite">${htmlEventosBitacora()}</div>
    </section>`;
}

async function refrescarBitacora(contenedor) {
  if (!(await consultarBitacora())) return;
  const res = contenedor.querySelector('#dev-bit-resumen');
  const lista = contenedor.querySelector('#dev-bit-eventos');
  if (res) res.innerHTML = htmlResumenBitacora();
  if (lista) lista.innerHTML = htmlEventosBitacora();
}

function htmlDetalleTraza(item) {
  if (!item) {
    return '<div class="dev-traza-vacia"><p class="ayuda">Selecciona un turno, relevo o evento de memoria para inspeccionar su paquete sanitizado y etiquetarlo.</p></div>';
  }
  if (item.clase === 'turno') {
    return `<div class="dev-traza-det">
      <div class="dev-traza-det-cab">
        <div>
          <span class="chip acento">Turno #${item.id}</span>
          <b>${esc(PROV[item.proveedor]?.nombre || item.proveedor)} · ${esc(item.modelo)}</b>
          <small>${esc(item.proyecto || 'Sin ruta')} · conv <code>${esc(item.convId)}</code></small>
        </div>
      </div>
      <div class="aj-grid3" style="margin:10px 0">
        <div class="aj-kpi"><span>Tokens & Caché</span><strong>${fmtNum(item.tokensIn)} in · ${item.cacheHitPct}% hit</strong><small>Read: ${fmtNum(item.cacheReadTokens)} · Write: ${fmtNum(item.cacheWriteTokens)} · Out: ${fmtNum(item.tokensOut)}</small><small>${fmtNum(item.tokEfectivos)} efectivos · ${item.compactaciones || 0} compactaciones · ${item.tokensInyectados == null ? 'Memoria sin medición' : fmtNum(item.tokensInyectados) + ' tokens de memoria añadidos'}</small></div>
        <div class="aj-kpi"><span>Ventana & Salud</span><strong>${item.ventanaPctAntes.toFixed(0)}% → ${item.ventanaPctDespues.toFixed(0)}%</strong><small>Salud: ${item.saludCtxScore.toFixed(0)}/100 · Stale reads: ${item.staleReads}</small></div>
        <div class="aj-kpi"><span>Herramientas</span><strong>${item.numReads} rd · ${item.numGreps} gr · ${item.numEdits} ed</strong><small>Errores tool: ${item.numErroresTool} · Duración: ${(item.duracionMs / 1000).toFixed(1)}s</small></div>
      </div>
      <div class="dev-code-box">
        <b>Banderas A/B activas en este turno (<code>experimento_flags</code>)</b>
        <pre>${esc(JSON.stringify(item.experimentoFlags || {}, null, 2))}</pre>
      </div>
    </div>`;
  }

  if (item.clase === 'relevo') {
    const fb = Number(item.feedbackHumano || 0);
    return `<div class="dev-traza-det">
      <div class="dev-traza-det-cab">
        <div>
          <span class="chip bien">Relevo #${item.id} · ${esc(item.subtipo)}</span>
          <b>${esc(item.proveedor)} → ${esc(item.proveedorDestino)}</b>
          <small>${item.ratioCompresion == null ? 'Sin medición completa' : fmtNum(item.tokensAntes) + ' a ' + fmtNum(item.tokensDespues) + ' tokens'}</small>
        </div>
        <div class="secreto-fila">
          <button type="button" class="boton${fb === 1 ? ' primario' : ''}" data-dev-fb-tabla="relevo" data-dev-fb-id="${item.id}" data-dev-fb-val="${fb === 1 ? 0 : 1}">${IC_DEV.util} Útil</button>
          <button type="button" class="boton${fb === -1 ? ' peligro' : ''}" data-dev-fb-tabla="relevo" data-dev-fb-id="${item.id}" data-dev-fb-val="${fb === -1 ? 0 : -1}">${IC_DEV.ruido} Ruido / Amnesia</button>
        </div>
      </div>
      <div class="aj-grid3" style="margin:10px 0">
        <div class="aj-kpi"><span>Re-lecturas en 3 turnos</span><strong style="color:${item.archivosReLeidos3t >= 3 ? 'var(--mal)' : 'var(--texto)'}">${item.archivosReLeidos3t}</strong><small>Proxy automático de amnesia</small></div>
        <div class="aj-kpi"><span>Errores en 3 turnos</span><strong>${item.erroresEn3t}</strong><small>Corrección humana: ${item.correccionHumana3t ? 'Sí' : 'No'}</small></div>
        <div class="aj-kpi"><span>Latencia de síntesis</span><strong>${latenciaTelemetria(item.latenciaMs)}</strong><small>Proyecto: ${esc(nombreCarpeta(item.proyecto || ''))}</small></div>
      </div>
    </div>`;
  }

  const fb = Number(item.feedbackHumano || 0);
  const cands = Array.isArray(item.candidatos) ? item.candidatos : [];
  const algunaObs = cands.some((c) => c?.obsoleta === true);
  return `<div class="dev-traza-det">
    <div class="dev-traza-det-cab">
      <div>
        <span class="chip">Memoria #${item.id} · ${esc(item.modo)}</span>
        <b>${item.turnoId ? `Turno #${item.turnoId}` : 'Sin turno vinculado'}</b>
        <small>${latenciaTelemetria(item.latenciaMs)} · ${item.tokensInyectados} tokens inyectados${item.cacheHitPctTurno != null ? ` · Cache turno: ${item.cacheHitPctTurno}%` : ''}</small>
      </div>
      <div class="secreto-fila">
        <button type="button" class="boton${fb === 1 ? ' primario' : ''}" data-dev-fb-tabla="memoria" data-dev-fb-id="${item.id}" data-dev-fb-val="${fb === 1 ? 0 : 1}">${IC_DEV.util} Útil</button>
        <button type="button" class="boton${fb === -1 ? ' peligro' : ''}" data-dev-fb-tabla="memoria" data-dev-fb-id="${item.id}" data-dev-fb-val="${fb === -1 ? 0 : -1}">${IC_DEV.ruido} Ruido</button>
        <button type="button" class="boton${algunaObs ? ' primario' : ''}" data-dev-fb-obs="${item.id}" data-dev-fb-obs-val="${algunaObs ? '0' : '1'}">${IC_DEV.obsoleta} Obsoleta</button>
      </div>
    </div>
    <div class="dev-code-box" style="margin-top:10px">
      <b>Candidatos evaluados (BM25 / Vector / RRF / Obsoleta / Inyectado)</b>
      <pre>${esc(JSON.stringify(cands, null, 2))}</pre>
    </div>
  </div>`;
}

function htmlSubvistaTrazas() {
  const lista = LAB_ESTADO.trazas || [];
  const sel = lista.find((it) => `${it.clase}-${it.id}` === LAB_ESTADO.trazaSelKey) || lista[0] || null;
  if (sel) LAB_ESTADO.trazaSelKey = `${sel.clase}-${sel.id}`;

  return `<section class="aj-panel">
    <div class="aj-panel-cab">
      <div>
        <h2>Inspector de Trazas («DevTools del Harness»)</h2>
        <p>Audita cada turno, relevo o recall de memoria y califícalo en 1 clic para alimentar el motor de Replay Offline.</p>
      </div>
      <div class="secreto-fila">
        ${LAB_ESTADO.convFiltro ? `<button type="button" class="boton" data-dev-limpiar-conv="1">Conv: ${esc(LAB_ESTADO.convFiltro.slice(0, 14))} ×</button>` : ''}
        <div class="segmentado">
          ${[['todos', 'Todos'], ['turnos', 'Turnos'], ['relevos', 'Relevos'], ['memoria', 'Memoria']].map(([k, t]) => `<button type="button" data-dev-filtro-traza="${k}" class="${LAB_ESTADO.filtroTrazas === k ? 'on' : ''}">${t}</button>`).join('')}
        </div>
      </div>
    </div>

    <div class="dev-inspector-split">
      <div class="dev-trazas-lista">
        ${!lista.length
          ? `<div class="dev-empty-state">
              <p class="ayuda">Aún no hay eventos de este tipo registrados en SQLite local.</p>
              <div class="secreto-fila">
                <button type="button" class="boton" data-dev-tab="lab">Configurar experimentos A/B</button>
                <button type="button" class="boton primario" data-dev-acc="ir-chat-base">Abrir chat para capturar línea base</button>
              </div>
            </div>`
          : lista.map((it) => {
            const key = `${it.clase}-${it.id}`;
            const on = key === LAB_ESTADO.trazaSelKey;
            const tit = it.clase === 'turno'
              ? `${PROV[it.proveedor]?.nombre || it.proveedor} · ${it.modelo}`
              : it.clase === 'relevo'
                ? `Relevo ${it.subtipo} (${it.proveedor} → ${it.proveedorDestino})`
                : `Memoria ${it.modo}`;
            const sub = it.clase === 'turno'
              ? `Cache ${it.cacheHitPct}% · ${it.numReads} rd · ${it.numErroresTool} err · Ventana ${it.ventanaPctDespues.toFixed(0)}%`
              : it.clase === 'relevo'
                ? `${it.archivosReLeidos3t} re-leídos (3t) · ${it.ratioCompresion == null ? 'Sin medición' : Math.round(it.ratioCompresion * 100) + '% restante'}`
                : `${it.tokensInyectados} tok · ${latenciaTelemetria(it.latenciaMs)}`;
            const fbBadge = it.feedbackHumano === 1
              ? '<span class="chip bien">+1</span>'
              : it.feedbackHumano === -1
                ? '<span class="chip mal">-1</span>'
                : '';
            return `<button type="button" class="dev-traza-fila${on ? ' on' : ''}" data-dev-sel-traza="${esc(key)}">
              <div class="dev-traza-fila-top">
                <span class="chip">${esc(it.clase)}</span>
                <b>${esc(tit)}</b>
                ${fbBadge}
                <small style="margin-left:auto">${esc(hace(it.tsMs))}</small>
              </div>
              <small>${esc(nombreCarpeta(it.proyecto || ''))} · ${esc(sub)}</small>
            </button>`;
          }).join('')}
      </div>
      <div class="dev-traza-panel" id="dev-traza-detalle">
        ${htmlDetalleTraza(sel)}
      </div>
    </div>
  </section>`;
}

function htmlSubvistaLaboratorio() {
  const flags = obtenerDevFlags();
  const p = LAB_ESTADO.borradorParams || (LAB_ESTADO.borradorParams = obtenerDevParams());
  const rep = LAB_ESTADO.replayRes;

  const sliderFila = (clave, titulo, min, max, step, suf = '', multVista = 1) => {
    const val = Number(p[clave] ?? DEV_PARAMS_BASE[clave]);
    const txtVal = multVista !== 1 ? `${Math.round(val * multVista)}${suf}` : `${val}${suf}`;
    return `<div class="dev-slider-card">
      <div class="dev-slider-top">
        <b>${esc(titulo)}</b>
        <code id="dev-val-${clave}">${esc(txtVal)}</code>
      </div>
      <input type="range" min="${min}" max="${max}" step="${step}" value="${val}" data-dev-param="${clave}" data-dev-suf="${esc(suf)}" data-dev-mult="${multVista}">
    </div>`;
  };

  const fmtDelta = (d) => {
    if (d == null) return 'Sin evidencia';
    const v = Number(d || 0);
    const signo = v > 0 ? '+' : '';
    const col = v > 0 ? 'var(--bien)' : v < 0 ? 'var(--mal)' : 'var(--tenue)';
    return `<b style="color:${col}">${signo}${v.toFixed(1)} %</b>`;
  };

  return `
    ${htmlPanelFlagsNucleo()}
    ${htmlPanelBenchmark()}

    <section class="aj-panel">
      <div class="aj-panel-cab">
        <div>
          <h2>Experimentos de interfaz</h2>
          <p>Ajustes de la app que también quedan registrados en cada turno.</p>
        </div>
      </div>
      <div class="aj-pm-toggles">
        ${tarjetaToggle('Observation Masking (> 4 KB)', 'Vuelca payloads MCP masivos a scratch/ con puntero leer_rango', 'devf:masking', !!flags.masking)}
        ${tarjetaToggle('Memoria Push Pre-Turno', 'Inyección quirúrgica en turno de usuario sin tocar system prompt', 'devf:memPush', !!flags.memPush)}
        ${tarjetaToggle('Auto-alerta proactiva de Context Rot', 'Sugiere relevo antes del 82% cuando baja la salud de contexto', 'devf:alertaRot', !!flags.alertaRot)}
      </div>
    </section>

    <section class="aj-panel">
      <div class="aj-panel-cab">
        <div>
          <h2>Calibración de umbrales + Replay Offline (0 tokens LLM)</h2>
          <p>Ajusta pesos RRF y umbrales de Context Rot; re-evalúa en Rust en <code>&lt; 2 s</code> contra tus etiquetas reales antes de guardar.</p>
        </div>
        <div class="secreto-fila">
          <button type="button" class="boton" data-dev-acc="reset-params">Valores base</button>
          <button type="button" class="boton" data-dev-acc="replay-offline">${IC.pulso} Re-evaluar contra mis etiquetas</button>
          <button type="button" class="boton primario" data-dev-acc="guardar-params">Guardar calibración activa</button>
        </div>
      </div>

      <div class="aj-grid3">
        ${sliderFila('rotAlertaPct', 'Umbral alerta Context Rot', 45, 85, 1, ' %')}
        ${sliderFila('rotPesoStaleReads', 'Peso lecturas caducadas (P_stale)', 0.05, 0.50, 0.05)}
        ${sliderFila('rotPesoOutputsViejos', 'Peso ruido de logs (P_ruido)', 0.05, 0.40, 0.05)}
        ${sliderFila('repoMapMaxTokens', 'Presupuesto Repo Map', 600, 4000, 100, ' tok')}
        ${sliderFila('memoriaUmbralPush', 'Umbral RRF Memoria Push', 0.50, 0.95, 0.02)}
        ${sliderFila('pesoBm25', 'Peso léxico FTS5 (BM25)', 0.10, 0.90, 0.05)}
        ${sliderFila('pesoVector', 'Peso semántico Vector INT8', 0.10, 0.90, 0.05)}
        ${sliderFila('decayDias', 'Semivida temporal (Decay)', 7, 180, 1, ' d')}
        ${sliderFila('memoriaMaxTokens', 'Tope tokens Memoria Push', 300, 1500, 50, ' tok')}
      </div>

      ${rep ? `<div class="dev-replay-box">
        <div class="dev-replay-cab">
          <b>Resultado de Replay Offline determinista en Rust (${rep.duracionUs} µs · 0 llamadas de red · 0 tokens LLM)</b>
          <span class="chip bien">${rep.memoria.totalEtiquetados} eventos de memoria etiquetados · ${rep.contextRotSim.turnosEvaluados} turnos simulados</span>
        </div>
        <div class="aj-grid3" style="margin-top:10px">
          <div class="aj-kpi">
            <span>Precision (Memoria Push)</span>
            <strong>${rep.memoria.totalEtiquetados ? rep.memoria.actual.precision + '% a ' + rep.memoria.simulado.precision + '%' : 'Sin etiquetas'}</strong>
            <small>Delta: ${fmtDelta(rep.memoria.delta.precision)} (TP ${rep.memoria.simulado.tp} · FP ${rep.memoria.simulado.fp})</small>
          </div>
          <div class="aj-kpi">
            <span>Recall & F1 (Memoria Push)</span>
            <strong>${rep.memoria.totalEtiquetados ? 'F1 ' + rep.memoria.actual.f1 + '% a ' + rep.memoria.simulado.f1 + '%' : 'Sin etiquetas'}</strong>
            <small>Delta F1: ${fmtDelta(rep.memoria.delta.f1)} ${rep.memoria.totalEtiquetados ? '· Recall ' + rep.memoria.simulado.recall + '%' : ''}</small>
          </div>
          <div class="aj-kpi">
            <span>Anticipación Context Rot</span>
            <strong>${rep.contextRotSim.coberturaRotPct == null ? 'Sin casos' : rep.contextRotSim.coberturaRotPct + '% capturados'}</strong>
            <small>Simulado: ${rep.contextRotSim.anticipadosSimulado}/${rep.contextRotSim.turnosDegradados} vs fijo 82%: ${rep.contextRotSim.anticipadosFijo82}/${rep.contextRotSim.turnosDegradados}</small>
          </div>
        </div>
      </div>` : ''}
    </section>`;
}

function htmlSubvistaExportacion(dash) {
  const p = obtenerDevParams();
  const m = dash?.motor || {};
  return `
    <div class="aj-grid2" style="align-items:start">
      <section class="aj-panel">
        <div class="aj-panel-cab">
          <div>
            <h2>${IC_DEV.chatDiag} Auto-diagnóstico asistido en 1 clic</h2>
            <p>Construye un reporte sanitizado con tus KPIs reales, anomalías activas y los 5 turnos/relevos con mayor fricción, y lo abre en un chat nuevo listo para iterar mejoras del harness.</p>
          </div>
        </div>
        <div class="secreto-fila">
          <button type="button" class="boton primario" data-dev-acc="analizar-en-chat">${IC_DEV.chatDiag} Analizar anomalías en nuevo chat</button>
        </div>
      </section>

      <section class="aj-panel">
        <div class="aj-panel-cab">
          <div>
            <h2>${IC_DEV.exportar} Exportación JSONL sanitizada</h2>
            <p>Genera <code>eval-turnos.jsonl</code>, <code>eval-relevos.jsonl</code> y <code>eval-memoria.jsonl</code> pasando por doble filtro del <em>Secret Scrubber</em>.</p>
            <p>Redacta: ${esc(FAMILIAS_SCRUBBER)} Un secreto con otro formato no se detecta.</p>
          </div>
        </div>
        <div class="secreto-fila">
          <button type="button" class="boton primario" data-dev-acc="exportar-jsonl">${IC_DEV.exportar} Exportar JSONL a carpeta…</button>
          <button type="button" class="boton" data-dev-acc="exportar-default">Exportar en soporte local</button>
        </div>
      </section>
    </div>

    <section class="aj-panel">
      <div class="aj-panel-cab">
        <div>
          <h2>Retención automática y limpieza de SQLite WAL</h2>
          <p>Ruta local: <code>${esc(m.rutaDb || '~/Library/Application Support/indeev-code/telemetria.db')}</code> (${esc(fmtBytesCorto(m.tamanoDbBytes))}).</p>
        </div>
      </div>
      <div class="dev-retencion-fila">
        <div style="flex:1;min-width:220px">
          <label style="display:block;font-size:12px;margin-bottom:4px">Retención automática: <b id="dev-val-retencion">${p.retencionDias || 60} días</b></label>
          <input type="range" min="7" max="180" step="1" value="${p.retencionDias || 60}" id="dev-rng-retencion" style="width:100%">
        </div>
        <div class="secreto-fila">
          <button type="button" class="boton" data-dev-acc="purgar-antiguos">Purgar antiguos ahora</button>
          <button type="button" class="boton peligro" data-dev-acc="vaciar-todo">Vaciar telemetría…</button>
        </div>
      </div>
    </section>`;
}

function navegacionLab() {
  const tabs = [['kpis', 'Resumen'], ['trazas', 'Trazas'], ['lab', 'Experimentos'],
    ['bitacora', 'Bitácora'], ['export', 'Exportar'], ['recursos', 'Recursos']];
  return `<nav class="dev-subnav" aria-label="Lab Dev">
    <div class="segmentado">${tabs.map(([id, titulo]) =>
      `<button type="button" data-dev-tab="${id}" aria-pressed="${LAB_ESTADO.tab === id}"
       class="${LAB_ESTADO.tab === id ? 'on' : ''}">${titulo}</button>`).join('')}</div>
    <span role="status" class="tel-aviso" hidden></span>
  </nav>`;
}

const ESTADOS_RECURSOS = {
  vacio: 'Sin actividad', normal: 'Normal', aviso: 'Aviso', degradado: 'Detalle reducido', pausa: 'Pausa automática',
  manual: 'Pausa manual', recuperando: 'Recuperando', error: 'Error de escritura',
};

function panelRecursos() {
  const lista = filas => `<dl>${filas.map(([k, titulo]) =>
    `<div><dt>${titulo}</dt><dd data-tel="${k}">—</dd></div>`).join('')}</dl>`;
  return `<section class="tel-recursos" data-estado="carga" aria-label="Recursos de telemetría">
    <header class="tel-portada">
      <div class="tel-linea">
        <h2>${IC.pulso} Telemetría local</h2>
        <span role="status" class="tel-estado" data-tel="estado">Consultando…</span>
      </div>
      <p data-tel="motivo">Midiendo el espacio y la cola de escritura…</p>
      <div class="tel-esqueleto" aria-hidden="true"><i></i><i></i></div>
      <div class="tel-linea tel-volumen">
        <div><strong data-tel="total">—</strong> de <span data-tel="limite">—</span></div>
        <span data-tel="libre">—</span>
      </div>
      <div class="tel-medidor" role="meter" aria-label="Presupuesto de almacenamiento" aria-valuemin="0" aria-valuemax="100" hidden><i></i><i></i><i></i><i></i></div>
      <div class="tel-leyenda" hidden>
        <span>Base</span><span>Diario</span><span>Índice</span><span>Bitácora</span>
      </div>
      <div class="tel-linea tel-acciones">
        <button type="button" class="boton primario" data-tel-pausa disabled>
          <span>${IC.pausa} Pausar captura</span><span hidden>${IC.play} Reanudar captura</span>
        </button>
        <button type="button" class="boton primario" data-tel-retencion data-dev-tab="export" hidden>${IC.escudo} Revisar retención</button>
        <button type="button" class="boton" data-tel-leer>${IC.recargar} <span data-tel="actualizar">Actualizar</span></button>
        <span class="tel-muestra" data-tel="muestra"></span>
      </div>
      <p class="tel-nota">${IC.escudo} La pausa afecta a la captura opcional de este proceso. El chat sigue activo.</p>
    </header>
    <div class="tel-columnas">
      <section class="aj-panel"><h3>Almacenamiento</h3>
        ${lista([['base','Base de datos'],['wal','Cambios pendientes (WAL)'],['shm','Índice del diario'],['logs','Bitácora y rotaciones']])}
        <h3>Cambio de tamaño</h3>
        ${lista([['t15','15 minutos'],['t60','Una hora'],['t1440','Un día'],['t10080','Una semana']])}
        <button type="button" class="boton" data-dev-tab="export">Exportación y retención</button>
      </section>
      <section class="aj-panel"><h3>Escritura en este proceso</h3>
        ${lista([['confirmados','Confirmados'],['descartados','Descartados'],['fallidos','Fallidos'],['repetidos','Repeticiones omitidas'],
          ['omisionesBitacora','Operaciones omitidas'],['fallosJsonl','Fallos de archivo'],
          ['ultimo','Último lote'],['latencia','Escritura típica / p95']])}
        <h3>Cola</h3>
        ${lista([['cola','Pendientes'],['bytesCola','Memoria'],['picoBytes','Máximo observado'],['edad','Más antiguo']])}
      </section>
    </div>
    <section class="aj-panel">
      <h3>Actividad por origen</h3>
      <p class="tel-vacio">Todavía no hay actividad en este proceso. Las cifras de disco incluyen registros de sesiones anteriores.</p>
      <dl data-tel-origen></dl>
      <p>El guion indica que aún falta una muestra. Las tendencias requieren observaciones del mismo proceso.</p>
    </section>
    <section class="aj-panel">
      <div class="tel-linea"><h3>Últimos siete días</h3>
        <button type="button" class="boton" data-tel-informe>Consultar diagnóstico</button></div>
      <p data-tel="informe" role="status">Compara los turnos y las compactaciones con los siete días anteriores.</p>
      <dl data-tel-comparacion></dl>
    </section>
  </section>`;
}

function montarRecursos(panel) {
  const pausa = panel.querySelector('[data-tel-pausa]');
  const leer = panel.querySelector('[data-tel-leer]');
  const medidor = panel.querySelector('.tel-medidor');
  const leyenda = panel.querySelector('.tel-leyenda');
  const retencion = panel.querySelector('[data-tel-retencion]');
  function acciones(estado) {
    const corregir = estado === 'pausa';
    const reintentar = estado === 'fallo' || estado === 'error';
    const foco = document.activeElement;
    pausa.hidden = corregir || reintentar;
    retencion.hidden = !corregir;
    leer.classList.toggle('primario', reintentar);
    dato('actualizar', reintentar ? 'Reintentar' : 'Actualizar');
    if ((foco === pausa && pausa.hidden) || (foco === retencion && retencion.hidden)) {
      (corregir ? retencion : leer).focus({ preventScroll: true });
    }
  }
  const dato = (k, texto) => {
    const nodo = panel.querySelector(`[data-tel="${k}"]`);
    if (nodo.textContent !== texto) nodo.textContent = texto;
  };
  const num = n => Number.isFinite(n) ? n.toLocaleString('es-MX', { maximumFractionDigits: 1 }) : '—';
  const medida = (n, u) => Number.isFinite(n) ? num(n) + ' ' + u : '—';
  const bytes = n => Math.abs(n) >= 1073741824 ? medida(n / 1073741824, 'GiB')
    : Math.abs(n) >= 1048576 ? medida(n / 1048576, 'MiB')
      : Math.abs(n) >= 1024 ? medida(n / 1024, 'KiB') : medida(n, 'B');
  const hora = ms => ms ? new Date(ms).toLocaleTimeString('es-MX', { hour12: false }) : '—';
  function filas(selector, datos) {
    const dl = panel.querySelector(selector);
    datos.forEach(([titulo, valor], i) => {
      let fila = dl.children[i];
      if (!fila) {
        fila = document.createElement('div');
        fila.append(document.createElement('dt'), document.createElement('dd'));
        dl.append(fila);
      }
      fila.firstChild.textContent = titulo;
      fila.lastChild.textContent = valor;
    });
    while (dl.children.length > datos.length) dl.lastChild.remove();
  }
  let manual = false;
  function mostrar(r) {
    manual = r.manual;
    panel.dataset.estado = r.estado;
    dato('estado', ESTADOS_RECURSOS[r.estado] || 'Sin estado');
    dato('motivo', r.motivo);
    acciones(r.estado);
    dato('muestra', 'Muestra · ' + hora(r.muestraMs));
    pausa.children[0].hidden = manual;
    pausa.children[1].hidden = !manual;
    for (const k of ['base', 'wal', 'shm', 'logs', 'total']) dato(k, bytes(r.disco?.[k]));
    dato('limite', bytes(r.limite));
    const uso = r.disco?.porcentaje;
    leyenda.hidden = medidor.hidden = !Number.isFinite(uso);
    if (!medidor.hidden) {
      const pct = Math.min(100, Math.max(0, uso));
      medidor.setAttribute('aria-valuenow', String(pct));
      for (const [i, tramo] of r.disco.tramos.entries()) {
        medidor.children[i].style.flexBasis = `${100 * tramo}%`;
        leyenda.children[i].title = bytes(r.disco[['base', 'wal', 'shm', 'logs'][i]]);
      }
      medidor.setAttribute('aria-valuetext', medida(uso, '%') + ' del presupuesto');
    }
    dato('libre', r.disco ? medida(uso, '%') + ' · ' + bytes(r.disco.libre) + ' libres' : 'Sin medición de disco');
    for (const k of ['confirmados', 'descartados', 'fallidos', 'repetidos', 'omisionesBitacora', 'fallosJsonl']) dato(k, num(r[k]));
    dato('ultimo', hora(r.ultimoMs));
    dato('latencia', medida(r.p50Us, 'µs') + ' / ' + medida(r.p95Us, 'µs'));
    dato('cola', num(r.cola) + ' de ' + num(r.capacidad));
    dato('bytesCola', bytes(r.bytesCola) + ' de ' + bytes(r.maxBytes));
    dato('picoBytes', bytes(r.picoBytes));
    dato('edad', r.cola ? medida(r.edadMs, 'ms') : '—');
    for (const t of r.tendencias) dato('t' + t.minutos, (t.cambioBytes > 0 ? '+' : '') + bytes(t.cambioBytes));
    const origenes = r.productores.map(p =>
      [p.nombre, num(p.eventos) + ' eventos · ' + bytes(p.bytes)]);
    const op = r.operativa;
    if (op) {
      const estados = { activa: 'Activo', degradada: 'Con incidencias', pausada: 'En pausa', sin_fuente: 'Sin conexión', apagada: 'Apagado' };
      origenes.push(['Canal operativo', estados[op.estado] || 'Sin datos'],
        ['Última secuencia confirmada', num(op.confirmada) + ' de ' + num(op.observada)],
        ['Descartes y errores', num(op.descartados) + ' descartes · ' + num(op.errores) + ' errores']);
    }
    filas('[data-tel-origen]', origenes);
  }
  let pendiente = false;
  let cambio = null;
  let reloj;
  async function consultar(pausar = null) {
    if (!panel.isConnected) return;
    if (pendiente) {
      if (pausar !== null) cambio = pausar;
      return;
    }
    clearTimeout(reloj);
    pendiente = true;
    if (pausar !== null) pausa.setAttribute('aria-busy', 'true');
    try {
      if (pausar === null && (document.hidden || !panel.getClientRects().length)) return;
      const r = await invoke('telemetria_recursos', { pausar });
      if (!panel.isConnected) return;
      mostrar(r);
      pausa.disabled = false;
    } catch {
      panel.dataset.estado = 'fallo';
      dato('estado', 'Sin conexión');
      dato('motivo', 'No se pudo consultar el monitor. La última muestra puede estar desactualizada.');
      acciones('fallo');
      pausa.disabled = true;
    } finally {
      pausa.removeAttribute('aria-busy');
      pendiente = false;
      if (cambio !== null) {
        const valor = cambio;
        cambio = null;
        if (valor !== manual && !pausa.hidden) consultar(valor);
      } else if (panel.isConnected) reloj = setTimeout(consultar, 5000);
    }
  }
  pausa.onclick = () => consultar(!manual);
  leer.onclick = () => consultar();
  const informe = panel.querySelector('[data-tel-informe]');
  informe.onclick = async () => {
    if (informe.getAttribute('aria-busy') === 'true') return;
    informe.setAttribute('aria-busy', 'true');
    dato('informe', 'Consultando los turnos guardados…');
    try {
      const { actual, anterior } = await invoke('telemetria_resumen', { dias: 7, comparar: true });
      if (!panel.isConnected) return;
      const comparar = (titulo, valor) => [titulo, valor(actual) + ' / ' + valor(anterior)];
      filas('[data-tel-comparacion]', [
        comparar('Turnos medidos', p => num(p.latencia.turno.n)),
        comparar('Duración p95', p => medida(p.latencia.turno.p95Ms, 'ms')),
        comparar('Primer texto del motor p50', p => medida(p.latencia.primerTextoMotor.p50Ms, 'ms')),
        comparar('Primer texto en la interfaz p50', p => medida(p.latencia.primerTextoUI.p50Ms, 'ms')),
        comparar('Espera de permisos p50', p => medida(p.latencia.permisos.p50Ms, 'ms')),
        comparar('Compactaciones', p => num(p.compactaciones.eventos)),
        comparar('Con ambos contadores', p => num(p.compactaciones.conContadores)),
        comparar('Relecturas', p => num(p.compactaciones.relecturas)),
        comparar('Tokens de memoria', p => num(p.memoria.inyectados)),
      ]);
      dato('informe', 'Periodo actual / anterior · hasta 50 000 turnos recientes por periodo para las latencias.');
    } catch {
      filas('[data-tel-comparacion]', []);
      dato('informe', 'No se pudo consultar el historial. Vuelve a intentarlo.');
    } finally { informe.removeAttribute('aria-busy'); }
  };
  consultar();
}

async function renderSeccionLabDev() {
  if (LAB_ESTADO.tab === 'recursos') return navegacionLab() + panelRecursos();
  if (LAB_ESTADO.tab === 'lab') {
    await sincronizarFlagsNucleo();
    try {
      LAB_ESTADO.benchmark = await invoke('telemetria_benchmark_flags', { dias: LAB_ESTADO.dias, proyecto: LAB_ESTADO.proyecto || null });
      LAB_ESTADO.benchmarkError = '';
    } catch (e) {
      LAB_ESTADO.benchmark = null;
      LAB_ESTADO.benchmarkError = String(e);
    }
  }
  if (LAB_ESTADO.tab === 'bitacora') await consultarBitacora();
  const [dash, trRes] = await Promise.all([
    invoke('telemetria_dashboard', {
      dias: LAB_ESTADO.dias,
      proyecto: LAB_ESTADO.proyecto || null,
      proveedor: LAB_ESTADO.proveedor || null,
      proyectosConocidos: [...new Set([
        ...(E._proyectos || []),
        ...E.chats.map((c) => c.cwd),
        ...[...E.hilos.values()].map((h) => h.cwd),
        ...(typeof flujos === 'function' ? flujos().map((f) => f.cwd) : []),
        ...pref('favCarpetas', []),
      ].filter(Boolean))],
    }).catch(() => ({})),
    LAB_ESTADO.tab === 'trazas'
      ? invoke('telemetria_trazas', {
        filtroTipo: LAB_ESTADO.filtroTrazas,
        convId: LAB_ESTADO.convFiltro || null,
        limite: 100,
      }).catch(() => ({ trazas: [] }))
      : Promise.resolve(null),
  ]);
  LAB_ESTADO.dash = dash;
  if (trRes) LAB_ESTADO.trazas = trRes.trazas || [];

  const cuerpoTab = LAB_ESTADO.tab === 'trazas'
    ? htmlSubvistaTrazas()
    : LAB_ESTADO.tab === 'lab'
      ? htmlSubvistaLaboratorio()
      : LAB_ESTADO.tab === 'bitacora'
        ? htmlSubvistaBitacora()
        : LAB_ESTADO.tab === 'export'
          ? htmlSubvistaExportacion(dash)
          : htmlSubvistaKpis(dash);

  return navegacionLab() + cuerpoTab;
}

const cuerposLabConEventos = new WeakSet();

function montarEventosLabDev(contenedor) {
  if (!contenedor) return;
  const panel = contenedor.querySelector('.tel-recursos');
  if (panel) montarRecursos(panel);
  else {
    const aviso = contenedor.querySelector('.tel-aviso');
    if (aviso) invoke('telemetria_recursos', { pausar: null }).then(r => {
      if (r.estado !== 'normal' && r.estado !== 'vacio') {
        aviso.textContent = ESTADOS_RECURSOS[r.estado] + ' · ' + r.motivo;
        aviso.hidden = false;
      }
    }).catch(() => {});
  }
  contenedor.querySelector('.dev-subnav')?.addEventListener('keydown', ev => {
    const botones = [...ev.currentTarget.querySelectorAll('[data-dev-tab]')];
    const i = botones.indexOf(ev.target);
    if (i < 0 || !['ArrowLeft', 'ArrowRight'].includes(ev.key)) return;
    ev.preventDefault();
    botones[(i + (ev.key === 'ArrowLeft' ? -1 : 1) + botones.length) % botones.length].focus();
  });

  if (cuerposLabConEventos.has(contenedor)) return;
  cuerposLabConEventos.add(contenedor);

  contenedor.addEventListener('toggle', (ev) => {
    const clave = ev.target?.dataset?.bitClave;
    if (!clave) return;
    if (ev.target.open) LAB_ESTADO.bitacora.abiertos.add(clave);
    else LAB_ESTADO.bitacora.abiertos.delete(clave);
  }, true);

  let tBuscarBitacora = 0;

  contenedor.addEventListener('change', (ev) => {
    const t = ev.target;
    if (t.id === 'dev-bit-rango') {
      LAB_ESTADO.bitacora.rango = Number(t.value) || 0;
      refrescarBitacora(contenedor);
    } else if (t.id === 'dev-sel-proy') {
      LAB_ESTADO.proyecto = t.value;
      pintarAjustes('labdev');
    } else if (t.id === 'dev-sel-prov') {
      LAB_ESTADO.proveedor = t.value;
      pintarAjustes('labdev');
    } else if (t.id === 'dev-rng-retencion') {
      const dias = Number(t.value) || 60;
      fijarPref('devParams', { ...obtenerDevParams(), retencionDias: dias });
      tostada(`Retención fijada en ${dias} días`, 1600);
    }
  });

  contenedor.addEventListener('input', (ev) => {
    const t = ev.target;
    if (t.id === 'dev-bit-buscar') {
      LAB_ESTADO.bitacora.buscar = t.value;
      clearTimeout(tBuscarBitacora);
      tBuscarBitacora = setTimeout(() => refrescarBitacora(contenedor), 180);
      return;
    }
    if (t.id === 'dev-rng-retencion') {
      const el = $('#dev-val-retencion');
      if (el) el.textContent = `${t.value} días`;
      return;
    }
    const clave = t.dataset?.devParam;
    if (clave) {
      const v = Number(t.value);
      LAB_ESTADO.borradorParams = { ...(LAB_ESTADO.borradorParams || obtenerDevParams()), [clave]: v };
      const mult = Number(t.dataset.devMult || 1);
      const suf = t.dataset.devSuf || '';
      const out = $(`#dev-val-${clave}`);
      if (out) out.textContent = mult !== 1 ? `${Math.round(v * mult)}${suf}` : `${v}${suf}`;
    }
  });

  contenedor.addEventListener('click', async (ev) => {
    const dentro = (sel) => ev.target.closest(sel);

    const bt = dentro('[data-bit-tabla]') || dentro('[data-bit-nivel]');
    if (bt) {
      if (bt.dataset.bitTabla) LAB_ESTADO.bitacora.tabla = bt.dataset.bitTabla;
      else LAB_ESTADO.bitacora.nivel = bt.dataset.bitNivel;
      bt.parentElement.querySelectorAll('button').forEach((b) => {
        b.classList.toggle('on', b === bt);
        b.setAttribute('aria-pressed', String(b === bt));
      });
      return refrescarBitacora(contenedor);
    }

    const tb = dentro('[data-dev-tab]');
    if (tb) {
      LAB_ESTADO.tab = tb.dataset.devTab;
      return pintarAjustes('labdev').then(() => {
        document.querySelector('.dev-subnav [aria-pressed="true"]')?.focus({ preventScroll: true });
      });
    }
    const bd = dentro('[data-dev-dias]');
    if (bd) {
      LAB_ESTADO.dias = Number(bd.dataset.devDias);
      return pintarAjustes('labdev');
    }
    const rp = dentro('[data-dev-rot-prov]');
    if (rp) {
      LAB_ESTADO.serieRotProv = rp.dataset.devRotProv;
      return pintarAjustes('labdev');
    }
    const sc = dentro('[data-dev-saltar-conv]');
    if (sc) {
      LAB_ESTADO.convFiltro = sc.dataset.devSaltarConv;
      LAB_ESTADO.filtroTrazas = 'todos';
      LAB_ESTADO.tab = 'trazas';
      return pintarAjustes('labdev');
    }
    const lc = dentro('[data-dev-limpiar-conv]');
    if (lc) {
      LAB_ESTADO.convFiltro = '';
      return pintarAjustes('labdev');
    }
    const ra = dentro('[data-dev-resolver-anom]');
    if (ra) {
      const id = Number(ra.dataset.devResolverAnom);
      await invoke('telemetria_calificar', { tabla: 'anomalia', id, feedback: 1, marcarObsoleta: null, candidatoId: null }).catch(() => {});
      return pintarAjustes('labdev');
    }
    const ft = dentro('[data-dev-filtro-traza]');
    if (ft) {
      LAB_ESTADO.filtroTrazas = ft.dataset.devFiltroTraza;
      return pintarAjustes('labdev');
    }
    const st = dentro('[data-dev-sel-traza]');
    if (st) {
      LAB_ESTADO.trazaSelKey = st.dataset.devSelTraza;
      contenedor.querySelectorAll('.dev-traza-fila').forEach((b) => b.classList.toggle('on', b.dataset.devSelTraza === LAB_ESTADO.trazaSelKey));
      const item = (LAB_ESTADO.trazas || []).find((it) => `${it.clase}-${it.id}` === LAB_ESTADO.trazaSelKey);
      const panel = $('#dev-traza-detalle');
      if (panel) panel.innerHTML = htmlDetalleTraza(item);
      return;
    }
    const fb = dentro('[data-dev-fb-tabla]');
    if (fb) {
      const tabla = fb.dataset.devFbTabla;
      const id = Number(fb.dataset.devFbId);
      const val = Number(fb.dataset.devFbVal);
      await invoke('telemetria_calificar', { tabla, id, feedback: val, marcarObsoleta: null, candidatoId: null }).catch((e) => tostada(String(e)));
      tostada(val === 1 ? 'Marcado como útil (+1)' : val === -1 ? 'Marcado como ruido (-1)' : 'Calificación reiniciada', 1600);
      return pintarAjustes('labdev');
    }
    const obs = dentro('[data-dev-fb-obs]');
    if (obs) {
      const id = Number(obs.dataset.devFbObs);
      const marcar = obs.dataset.devFbObsVal === '1';
      const itemActual = (LAB_ESTADO.trazas || []).find((it) => it.clase === 'memoria' && Number(it.id) === id);
      const fbConservar = marcar ? -1 : Number(itemActual?.feedbackHumano || 0);
      await invoke('telemetria_calificar', { tabla: 'memoria', id, feedback: fbConservar, marcarObsoleta: marcar, candidatoId: null }).catch((e) => tostada(String(e)));
      tostada(marcar ? 'Candidatos marcados como obsoletos' : 'Marca de obsolescencia quitada', 1800);
      return pintarAjustes('labdev');
    }

    const acc = dentro('[data-dev-acc]')?.dataset.devAcc;
    if (!acc) return;

    if (acc === 'refrescar') return pintarAjustes('labdev');
    if (acc === 'bitacora-actualizar') return refrescarBitacora(contenedor);
    if (acc === 'kill-switch' || acc === 'restaurar-flags') {
      const valor = acc === 'restaurar-flags';
      const confirmacion = fijarFlagsNucleo(Object.fromEntries(FLAGS_NUCLEO.map(([k]) => [k, valor])), { killSwitch: !valor });

      FLAGS_NUCLEO.forEach(([k]) => {
        const sw = contenedor.querySelector(`[data-alternar="devf:${k}"]`);
        sw?.classList.toggle('on', valor);
        sw?.setAttribute('aria-checked', String(valor));
      });
      tostada(valor ? '5 optimizaciones restauradas' : 'Kill-Switch aplicado: optimizaciones desactivadas', 2200);
      await confirmacion;
      return pintarAjustes('labdev');
    }
    if (acc === 'ir-chat-base') {
      irA('hilos');
      return;
    }
    if (acc === 'reset-params') {
      LAB_ESTADO.borradorParams = { ...DEV_PARAMS_BASE };
      fijarPref('devParams', { ...DEV_PARAMS_BASE });
      LAB_ESTADO.replayRes = null;
      tostada('Parámetros restaurados a valores base', 1800);
      return pintarAjustes('labdev');
    }
    if (acc === 'guardar-params') {
      const guardar = { ...obtenerDevParams(), ...(LAB_ESTADO.borradorParams || {}) };
      fijarPref('devParams', guardar);
      tostada('Calibración guardada en preferencias locales', 2000);
      return;
    }
    if (acc === 'replay-offline') {
      const p = LAB_ESTADO.borradorParams || obtenerDevParams();
      const res = await invoke('telemetria_replay_offline', {
        parametros: {
          umbralPush: Number(p.memoriaUmbralPush),
          pesoBm25: Number(p.pesoBm25),
          pesoVector: Number(p.pesoVector),
          decayDias: Number(p.decayDias),
          maxTokens: Math.round(Number(p.memoriaMaxTokens)),
          rotAlertaPct: Number(p.rotAlertaPct),
          rotPesoStale: Number(p.rotPesoStaleReads),
          rotPesoRuido: Number(p.rotPesoOutputsViejos),
        },
      }).catch((e) => { tostada(String(e), 4500); return null; });
      if (res) {
        LAB_ESTADO.replayRes = res;
        pintarAjustes('labdev');
      }
      return;
    }
    if (acc === 'exportar-jsonl' || acc === 'exportar-default') {
      let dir = null;
      if (acc === 'exportar-jsonl') {
        dir = await invoke('elegir_carpeta').catch(() => null);
        if (!dir) return;
      }
      const res = await invoke('telemetria_exportar_jsonl', { destinoDir: dir }).catch((e) => { tostada(String(e), 5000); return null; });
      if (res?.ok) {
        const tot = (res.archivos || []).reduce((s, a) => s + (a.filas || 0), 0);
        tostada(`Exportados ${tot} registros sanitizados en ${res.carpeta}`, 3800);
        invoke('revelar', { ruta: res.carpeta }).catch(() => {});
      }
      return;
    }
    if (acc === 'analizar-en-chat') {
      const rep = await invoke('telemetria_reporte_anomalias', { dias: LAB_ESTADO.dias }).catch((e) => { tostada(String(e), 5000); return null; });
      if (!rep?.prompt) return;
      const cwdDestino = (typeof hiloActual === 'function' && hiloActual()?.cwd) || X?.sel || pref('carpetaInicio', '') || E.home;
      irA('hilos');
      const h = abrirHilo({ cwd: cwdDestino, titulo: 'Diagnóstico Lab Dev · Telemetría', proveedor: pref('proveedor', 'claude') });
      if (h?.ui?.texto) {
        h.ui.texto.value = rep.prompt;
        h.ui.texto.dispatchEvent(new Event('input'));
        h.ui.texto.focus();
      }
      tostada('Reporte de anomalías cargado en nuevo chat listo para enviar', 3000);
      return;
    }
    if (acc === 'purgar-antiguos') {
      const dias = Number(obtenerDevParams().retencionDias || 60);
      const r = await invoke('telemetria_purgar', { dias, vaciarTodo: false }).catch((e) => { tostada(String(e)); return null; });
      if (r?.ok) {
        tostada(`Purga completada (${r.eliminados || 0} filas anteriores a ${dias} días)`, 2600);
        pintarAjustes('labdev');
      }
      return;
    }
    if (acc === 'vaciar-todo') {
      const conf = await dialogo({
        titulo: 'Vaciar base local de telemetría',
        texto: 'Se eliminarán todos los turnos, relevos, métricas y anomalías de telemetria.db. Tus conversaciones y diarios permanecen intactos.',
        botones: [{ texto: 'Cancelar', valor: null }, { texto: 'Vaciar telemetria.db', valor: 1, clase: 'peligro' }],
      });
      if (!conf?.boton) return;
      await invoke('telemetria_purgar', { dias: null, vaciarTodo: true }).catch((e) => tostada(String(e)));
      LAB_ESTADO.replayRes = null;
      tostada('Base local telemetria.db vaciada', 2200);
      return pintarAjustes('labdev');
    }
  });
}
