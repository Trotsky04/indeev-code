/* Salud de contexto, relevo entre proveedores, mapa del repositorio y memoria. */

const IC_CTX = {
  salud: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M1.8 8.2h2.7l1.7-4.1 2.6 7.8 2-3.7h3.4"/></svg>',
  memoria: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><ellipse cx="8" cy="3.8" rx="5.2" ry="2"/><path d="M2.8 3.8v4.1c0 1.1 2.3 2 5.2 2s5.2-.9 5.2-2V3.8"/><path d="M2.8 7.9v4.3c0 1.1 2.3 2 5.2 2s5.2-.9 5.2-2V7.9"/></svg>',
  mapa: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><circle cx="3.4" cy="4" r="1.6"/><circle cx="12.6" cy="4" r="1.6"/><circle cx="8" cy="12.2" r="1.8"/><path d="M4.9 4.6 6.8 10.6M11.1 4.6 9.2 10.6M5 4h6"/></svg>',
  destilar: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M2.4 3.2h11.2L9.4 8.3v4.3l-2.8 1.2V8.3L2.4 3.2Z"/></svg>',
  mas: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"><path d="M8 3.2v9.6M3.2 8h9.6"/></svg>',
};

const ESTADO_CTX_UI = {
  popAbiertoHiloId: null,
  popEl: null,
};

function extraerComandoDeEntrada(entrada) {
  if (!entrada || typeof entrada !== 'object') return '';
  for (const k of ['command', 'CommandLine', 'cmd', 'script']) {
    if (typeof entrada[k] === 'string' && entrada[k].trim()) return entrada[k].trim();
  }
  return '';
}

function notificarHerramientaContexto(x, nombre, entrada) {
  if (!x || x.esSalaInvitado || !x.cwd) return;
  const nom = String(nombre || '');
  const rutas = typeof extraerRutasDeEntradaHerramienta === 'function'
    ? extraerRutasDeEntradaHerramienta(entrada)
    : [];
  let tipo = '';
  let resumenTexto = null;
  if (['Read', 'read_file', 'NotebookRead', 'mcp__sala__leer_aporte', 'Leer'].includes(nom)) {
    tipo = 'read';
  } else if (['Edit', 'Write', 'MultiEdit', 'NotebookEdit', 'edit_file', 'write_file', 'apply_patch'].includes(nom)) {
    tipo = 'edit';
  } else if (['Bash', 'run_command', 'shell', 'exec_command'].includes(nom)) {
    tipo = 'cmd';
    resumenTexto = extraerComandoDeEntrada(entrada) || null;
  }
  if (!tipo) return;
  invoke('contexto_registrar_evento', {
    hilo: hiloIdDeMotor(x),
    cwd: String(x.cwd || ''),
    tipo,
    rutas,
    bytesSalida: 0,
    esError: false,
    resumenTexto,
  }).catch(() => {});
}

function notificarResultadoContexto(x, textoSalida, esError) {
  if (!x || x.esSalaInvitado) return;
  const txt = String(textoSalida || '');
  invoke('contexto_registrar_evento', {
    hilo: hiloIdDeMotor(x),
    cwd: String(x.cwd || ''),
    tipo: 'tool_output',
    rutas: [],
    bytesSalida: txt.length,
    esError: !!esError,
    resumenTexto: esError ? txt.slice(0, 320) : null,
  }).catch(() => {});
}

function notificarDialogoContexto(x, textoDialogo) {
  if (!x || x.esSalaInvitado || !textoDialogo) return;
  invoke('contexto_registrar_evento', {
    hilo: hiloIdDeMotor(x),
    cwd: String(x.cwd || ''),
    tipo: 'dialogo',
    rutas: [],
    bytesSalida: String(textoDialogo).length,
    esError: false,
    resumenTexto: null,
  }).catch(() => {});
}

async function refrescarSaludContextoHilo(x, { evaluarAlerta = true } = {}) {
  if (!x || x.esSalaInvitado) return null;
  const params = typeof obtenerDevParams === 'function' ? obtenerDevParams() : {};
  const usados = Number(x.contexto?.usados || 0);
  const ventana = Number(x.contexto?.ventana || 0);
  try {
    const rep = await invoke('contexto_evaluar_salud', {
      hilo: hiloIdDeMotor(x),
      cwd: String(x.cwd || ''),
      usadosTokens: usados,
      ventanaTokens: ventana,
      pesos: {
        pesoStale: Number(params.rotPesoStaleReads ?? 0.25),
        pesoRuido: Number(params.rotPesoOutputsViejos ?? 0.15),
        alertaRotPct: Number(params.rotAlertaPct ?? 60),
      },
    });
    x.saludCtx = rep;
    if (typeof pintarCabeceraHilo === 'function') pintarCabeceraHilo(x);
    if (ESTADO_CTX_UI.popAbiertoHiloId === x.id) pintarContenidoPopoverSalud(x);
    if (evaluarAlerta) evaluarAlertaProactivaContextRot(x, rep);
    return rep;
  } catch (_) {
    return null;
  }
}

function evaluarAlertaProactivaContextRot(x, rep) {
  if (!x?.ui?.aviso || !rep || x.pausaCuota || x.efimero || x.flujo) return;
  const pct = Number(rep.ventanaPct ?? 0);
  if (!rep.motivoAlerta && rep.semaforo === 'optimo' && pct < 72) {
    x._avisoRotScoreMostrado = null;
    if (typeof cerrarBannerContexto === 'function') cerrarBannerContexto(x);
    return;
  }
  const flags = typeof obtenerDevFlags === 'function' ? obtenerDevFlags() : { alertaRot: true };
  if (flags.alertaRot === false) return;
  if (!rep.motivoAlerta || (rep.semaforo === 'optimo' && pct < 82)) return;
  if (x._avisoRotScoreMostrado && Math.abs((x._avisoRotScoreMostrado || 100) - rep.score) < 8) return;
  const av = x.ui.aviso;
  if (av.dataset.tipoAviso === 'cuota') return;
  x._avisoRotScoreMostrado = rep.score;
  av.dataset.tipoAviso = 'contexto';
  av.classList.remove('oculto');
  const claseSem = rep.semaforo === 'critico' ? 'critico' : 'atencion';
  av.innerHTML = `<div class="cuota-pausa-banner ctx-sugerencia-banner ctx-rot-${claseSem}">
    <span class="cp-ic">${IC_CTX.salud}</span>
    <div class="cp-txt">
      <b>Salud de contexto ${Math.round(rep.score)}/100${rep.staleReads > 0 ? ` · ${rep.staleReads} archivo${rep.staleReads > 1 ? 's' : ''} cambió en disco` : ''}</b>
      <small>${esc(rep.motivoAlerta)}</small>
    </div>
    <div class="cp-acc">
      <button type="button" class="boton primario" data-ctx-rot="relevo">${IC.relevo} Relevo híbrido…</button>
      <button type="button" class="boton" data-ctx-rot="compactar">${IC.compactar} Compactar</button>
      <button type="button" class="icono" data-ctx-rot="cerrar" title="Ocultar aviso">${IC.cerrar}</button>
    </div>
  </div>`;
  av.onclick = (ev) => {
    const acc = ev.target.closest('[data-ctx-rot]')?.dataset.ctxRot;
    if (!acc) return;
    if (acc === 'cerrar') return cerrarBannerContexto(x);
    if (acc === 'compactar') { cerrarBannerContexto(x); return compactarContextoNativo(x); }
    if (acc === 'relevo') { cerrarBannerContexto(x); return abrirModalRelevoHibrido(x); }
  };
}

function cerrarPopoverSaludContexto() {
  if (ESTADO_CTX_UI.popEl) {
    ESTADO_CTX_UI.popEl.classList.add('oculto');
  }
  ESTADO_CTX_UI.popAbiertoHiloId = null;
}

function asegurarNodoPopoverSalud() {
  if (ESTADO_CTX_UI.popEl) return ESTADO_CTX_UI.popEl;
  const el = document.createElement('div');
  el.id = 'popover-salud-ctx';
  el.className = 'ctx-salud-popover oculto';
  el.setAttribute('role', 'dialog');
  el.setAttribute('aria-label', 'Diagnóstico de salud de contexto');
  document.body.appendChild(el);
  ESTADO_CTX_UI.popEl = el;
  return el;
}

async function abrirPopoverSaludContexto(x, ev) {
  if (!x) return;
  if (ESTADO_CTX_UI.popAbiertoHiloId === x.id && ESTADO_CTX_UI.popEl && !ESTADO_CTX_UI.popEl.classList.contains('oculto')) {
    return cerrarPopoverSaludContexto();
  }
  const el = asegurarNodoPopoverSalud();
  ESTADO_CTX_UI.popAbiertoHiloId = x.id;
  el.classList.remove('oculto');
  pintarContenidoPopoverSalud(x);

  const btn = ev?.target?.closest?.('button');
  const rect = btn ? btn.getBoundingClientRect() : { right: innerWidth - 40, bottom: 52, left: innerWidth - 220 };
  const ancho = 368;
  const left = Math.max(12, Math.min(innerWidth - ancho - 12, Math.round(rect.right - ancho + 24)));
  const top = Math.min(innerHeight - 360, Math.round(rect.bottom + 8));
  el.style.left = `${left}px`;
  el.style.top = `${Math.max(44, top)}px`;

  await refrescarSaludContextoHilo(x, { evaluarAlerta: false });
}

function svgAnilloSalud(score, semaforo) {
  const s = Math.max(0, Math.min(100, Math.round(score)));
  const r = 18;
  const c = 2 * Math.PI * r;
  const lleno = ((s / 100) * c).toFixed(2);
  return `<svg class="ctx-gauge-svg sem-${esc(semaforo || 'optimo')}" width="46" height="46" viewBox="0 0 46 46" aria-hidden="true">
    <circle cx="23" cy="23" r="${r}" fill="none" stroke="currentColor" stroke-width="3.4" opacity=".16"/>
    <circle cx="23" cy="23" r="${r}" fill="none" stroke="currentColor" stroke-width="3.6" stroke-linecap="round" stroke-dasharray="${lleno} ${c.toFixed(2)}" transform="rotate(-90 23 23)"/>
    <text x="23" y="26.5" text-anchor="middle" fill="currentColor" font-size="11.5" font-weight="700">${s}</text>
  </svg>`;
}

function pintarContenidoPopoverSalud(x) {
  const el = ESTADO_CTX_UI.popEl;
  if (!el || ESTADO_CTX_UI.popAbiertoHiloId !== x.id) return;
  const rep = x.saludCtx || {
    score: x.contexto?.ventana > 0 ? Math.max(20, 100 - Math.round((x.contexto.usados / x.contexto.ventana) * 80)) : 98,
    semaforo: 'optimo',
    ventanaPct: x.contexto?.ventana > 0 ? Math.round((x.contexto.usados / x.contexto.ventana) * 100) : 0,
    usadosTokens: x.contexto?.usados || 0,
    ventanaTokens: x.contexto?.ventana || 0,
    staleReads: 0,
    archivosDesactualizados: [],
    lecturasRastreadas: 0,
    ratioRuidoPct: 0,
    erroresConsecutivos: 0,
    penalizaciones: { volumen: 0, lecturasObsoletas: 0, ruidoHerramientas: 0, erroresRecientes: 0 },
  };
  const k = (n) => (n >= 1000 ? `${(n / 1000).toFixed(n >= 10000 ? 0 : 1)}k` : String(n || 0));
  const etSem = {
    optimo: 'Contexto saludable',
    atencion: 'Atención · deriva moderada',
    critico: 'Degradación activa (Context Rot)',
  }[rep.semaforo] || 'Contexto saludable';

  const flags = typeof obtenerDevFlags === 'function' ? obtenerDevFlags() : { masking: true, memPush: false };
  const barra = (lbl, val, sub, cls = '') => {
    const pct = Math.max(0, Math.min(100, Math.round(val || 0)));
    return `<div class="ctx-dim-row">
      <div class="ctx-dim-top"><span>${esc(lbl)}</span><small>${esc(sub)}</small></div>
      <div class="ctx-dim-bar"><span class="${cls}" style="width:${pct}%"></span></div>
    </div>`;
  };

  const staleChips = (rep.archivosDesactualizados || []).slice(0, 5).map((ruta) =>
    `<button type="button" class="ctx-stale-chip" data-ctx-ver="${esc(ruta)}" title="Cambió en disco tras la última lectura · clic para abrir en el visor">${IC.alerta}<span>${esc(corta(ruta))}</span></button>`
  ).join('');

  const ventTok = Number(rep.ventanaTokens ?? 0);
  const usadosTok = Number(rep.usadosTokens ?? 0);
  const ventPct = Number(rep.ventanaPct ?? 0);
  const staleN = Number(rep.staleReads ?? 0);
  const rastreadasN = Number(rep.lecturasRastreadas ?? 0);
  const ruidoPct = Number(rep.ratioRuidoPct ?? 0);
  const errRacha = Number(rep.erroresConsecutivos ?? 0);

  el.innerHTML = `
    <div class="ctx-pop-cab">
      <div class="ctx-pop-hero">
        ${svgAnilloSalud(rep.score ?? 98, rep.semaforo)}
        <div class="ctx-pop-tit">
          <div class="ctx-pop-badge sem-${esc(rep.semaforo)}">${esc(etSem)}</div>
          <small>${ventTok > 0 ? `${k(usadosTok)} / ${k(ventTok)} tokens (${Math.round(ventPct)}%)` : `${esc(nombreProv(x))} · monitoreo en disco activo`}</small>
        </div>
      </div>
      <button type="button" class="icono" data-ctx-pop="cerrar" title="Cerrar">${IC.cerrar}</button>
    </div>

    <div class="ctx-pop-dims">
      ${barra('Presión de ventana', rep.penalizaciones?.volumen, `${Math.round(ventPct)}% ocupación`, ventPct >= 80 ? 'crit' : ventPct >= 60 ? 'warn' : '')}
      ${barra('Lecturas obsoletas en disco', rep.penalizaciones?.lecturasObsoletas, `${staleN} de ${rastreadasN} archivos cambiaron`, staleN > 0 ? 'warn' : '')}
      ${barra('Ruido de salidas extensas', rep.penalizaciones?.ruidoHerramientas, `${ruidoPct}% · Masking ${flags.masking !== false ? 'ON' : 'OFF'}`, ruidoPct > 35 ? 'warn' : '')}
      ${barra('Errores consecutivos', rep.penalizaciones?.erroresRecientes, `${errRacha} en racha`, errRacha > 0 ? 'crit' : '')}
    </div>

    ${staleChips ? `<div class="ctx-stale-box"><small>Archivos desactualizados respecto a disco:</small><div class="ctx-stale-lista">${staleChips}</div></div>` : ''}

    <div class="ctx-pop-acciones">
      <button type="button" class="boton primario ctx-btn-full" data-ctx-pop="relevo">${IC.relevo}<span>Relevo híbrido / Cambiar proveedor…</span></button>
      <button type="button" class="boton" data-ctx-pop="compactar">${IC.compactar}<span>Compactar nativo</span></button>
      <button type="button" class="boton" data-ctx-pop="repomap">${IC_CTX.mapa}<span>Mapa AST Repo</span></button>
      <button type="button" class="boton" data-ctx-pop="memoria">${IC_CTX.memoria}<span>Memoria (3 capas)</span></button>
      <button type="button" class="boton" data-ctx-pop="sesion">${IC.ajustes}<span>Sesión y MCP</span></button>
    </div>
  `;

  el.onclick = (ev) => {
    const ver = ev.target.closest('[data-ctx-ver]')?.dataset.ctxVer;
    if (ver) {
      cerrarPopoverSaludContexto();
      const abs = ver.startsWith('/') || ver.startsWith('~/') ? ver.replace(/^~/, E.home) : `${x.cwd}/${ver}`;
      return abrirVista(abs);
    }
    const acc = ev.target.closest('[data-ctx-pop]')?.dataset.ctxPop;
    if (!acc) return;
    cerrarPopoverSaludContexto();
    if (acc === 'cerrar') return;
    if (acc === 'relevo') return abrirModalRelevoHibrido(x);
    if (acc === 'compactar') return typeof compactarContextoNativo === 'function' && compactarContextoNativo(x);
    if (acc === 'repomap') return abrirModalMemoriaProyecto(x, 'repomap');
    if (acc === 'memoria') return abrirModalMemoriaProyecto(x, 'memorias');
    if (acc === 'sesion') return typeof alternarPopoverSesion === 'function' && alternarPopoverSesion(x);
  };
}

document.addEventListener('mousedown', (e) => {
  if (!ESTADO_CTX_UI.popEl || ESTADO_CTX_UI.popEl.classList.contains('oculto')) return;
  if (e.target.closest?.('#popover-salud-ctx, .ctx-chip')) return;
  cerrarPopoverSaludContexto();
}, true);

function extraerPasosPlanActivos(x) {
  const plan = [...(x?.mensajes || [])].reverse().find((m) => m.rol === 'plan' && Array.isArray(m.pasos) && m.pasos.length);
  if (!plan) return [];
  return plan.pasos.map((p) => ({
    titulo: String(p.title || p.titulo || p.step || '').trim(),
    estado: String(p.status || p.estado || 'pending').trim(),
  })).filter((p) => p.titulo);
}

async function obtenerSnapshotRelevoHilo(x, provDestino = null) {
  return invoke('contexto_snapshot_relevo', {
    solicitud: {
      hiloId: hiloIdDeMotor(x),
      cwd: String(x.cwd || ''),
      convId: x.conv || null,
      proveedorOrigen: x.proveedor || 'claude',
      proveedorDestino: provDestino || x.proveedor || 'claude',
      pasosPlan: extraerPasosPlanActivos(x),
      archivosTocados: [...(x.archivosTocados || [])],
      ultimoTest: null,
      ultimoError: null,
    },
  });
}

function etiquetaCuotaProveedorRelevo(pk) {
  const q = typeof CUOTA !== 'undefined' ? CUOTA[pk] : null;
  if (!q) return 'Disponible';
  const b = Array.isArray(q.barras) && q.barras[0] ? q.barras[0] : null;
  if (!b || b.usado == null) return 'Activo';
  const libre = Math.max(0, Math.round(100 - b.usado));
  return `${libre}% libre`;
}

async function abrirModalRelevoHibrido(x, opciones = {}) {
  if (!x) return;
  cerrarPopoverSaludContexto();
  if (typeof cerrarPopoverSesion === 'function') cerrarPopoverSesion(x);
  if (typeof cerrarBannerContexto === 'function') cerrarBannerContexto(x);
  if (ocupado(x)) return tostada('Espera a que termine el turno en curso antes de iniciar el relevo');

  const tieneDialogo = x.mensajes.some((m) => !m.efimero && (m.rol === 'usuario' || m.rol === 'asistente'));
  if (!tieneDialogo && !opciones.anclaMensaje) {
    return tostada('Aún no hay conversación para sintetizar en este hilo');
  }

  let destinoModo = opciones.modo === 'rama' && !x.esRama ? 'rama' : 'mismo';
  let provDestino = opciones.proveedorDestino || x.proveedor || 'claude';

  const preferirCeroTokens = typeof obtenerDevFlags === 'function' && obtenerDevFlags().zeroTokenRelay !== false;
  let tipoSintesis = opciones.anclaMensaje || preferirCeroTokens ? 'instantaneo' : 'hibrido';

  const snap = await obtenerSnapshotRelevoHilo(x, provDestino).catch(() => ({
    latenciaMs: 0,
    archivosModificados: [],
    firmasAstModificadas: [],
    tokensEstimados: 180,
    markdown: `### A. Estado Determinista\n- **Proyecto:** \`${x.cwd}\`\n`,
  }));

  const f = $('#fondo-dialogo');
  const d = $('#dialogo');
  d.className = 'dialogo rm-dialogo ctx-dialogo';

  const usadosAntes = x.contexto?.usados || 0;
  const k = (n) => (n >= 1000 ? `${Math.round(n / 1000)}k` : String(n || 0));
  const provs = ['claude', 'codex', 'gemini'];

  const tituloModal = opciones.anclaMensaje
    ? 'Destilar conversación desde este punto'
    : 'Relevo Híbrido y Cambio Limpio de Proveedor';
  const subModal = opciones.anclaMensaje
    ? 'Poda intentos fallidos posteriores conservando el diario JSONL completo y el estado real en disco.'
    : `Combina estado determinista en disco (${snap.latenciaMs || 1} ms · 0 tokens) con síntesis semántica tipada sin romper Prompt Cache.`;

  return new Promise((resolver) => {
    const cerrar = (val = null) => {
      f.classList.add('oculto');
      d.className = 'dialogo';
      d.innerHTML = '';
      f.onclick = null;
      resolver(val);
    };

    const pintar = () => {
      const ahorroTxt = usadosAntes > 2500
        ? `${k(usadosAntes)} → ~${k((snap.tokensEstimados || 180) + (tipoSintesis === 'hibrido' ? 380 : 180))} tok`
        : `Snapshot ${snap.latenciaMs || 1} ms`;

      d.innerHTML = `
        <div class="rm-cab">
          <div class="rm-cab-tit">
            <h3>${esc(tituloModal)}</h3>
            <p>${esc(subModal)}</p>
          </div>
          <span class="ctx-pill-ahorro">${esc(ahorroTxt)}</span>
          <button type="button" class="icono rm-cerrar" data-rlv="cerrar" aria-label="Cerrar">${IC.cerrar}</button>
        </div>

        <div class="rm-cuerpo">
          ${!x.esRama ? `<div class="rm-campo">
            <label>Dónde continuar</label>
            <div class="rm-grid-2">
              <button type="button" class="rm-card-opcion${destinoModo === 'mismo' ? ' activo' : ''}" data-rlv-modo="mismo">
                <div class="rm-card-top">${IC.relevo}<b>En este mismo hilo</b></div>
                <small>Rota el proceso a una ventana limpia conservando todo el historial arriba.</small>
              </button>
              <button type="button" class="rm-card-opcion${destinoModo === 'rama' ? ' activo' : ''}" data-rlv-modo="rama">
                <div class="rm-card-top">${IC.rama}<b>En nuevo subagente (rama)</b></div>
                <small>Abre una rama paralela limpia para probar o ascender a Principal después.</small>
              </button>
            </div>
          </div>` : ''}

          <div class="rm-campo">
            <label>Proveedor IA de destino (Relevo Cross-Provider en 1 clic)</label>
            <div class="rm-grid-3">
              ${provs.map((pk) => {
                const info = PROV[pk] || { nombre: pk };
                const disp = !!info.disponible || pk === x.proveedor;
                const esOrigen = pk === x.proveedor;
                return `<button type="button" class="rm-prov-card${provDestino === pk ? ' activo' : ''}${!disp ? ' deshab' : ''}" data-rlv-prov="${pk}" ${!disp ? 'disabled' : ''}>
                  <div class="rm-prov-top">${typeof badgeProv === 'function' ? badgeProv(pk, 'mini') : ''}<b>${esc(info.nombre || pk)}</b></div>
                  <small>${esOrigen ? 'Actual · ' : 'Cambiar · '}${esc(etiquetaCuotaProveedorRelevo(pk))}</small>
                </button>`;
              }).join('')}
            </div>
          </div>

          ${!opciones.anclaMensaje ? `<div class="rm-campo">
            <label>Estrategia de cápsula de relevo</label>
            <div class="rm-grid-2">
              <button type="button" class="rm-card-opcion${tipoSintesis === 'hibrido' ? ' activo' : ''}" data-rlv-tipo="hibrido">
                <div class="rm-card-top">${IC_CTX.salud}<b>Híbrido Completo${preferirCeroTokens ? '' : ' (Recomendado)'}</b></div>
                <small>Snapshot Rust determinista + síntesis semántica tipada (decisiones, callejones evitados y siguiente paso).</small>
              </button>
              <button type="button" class="rm-card-opcion${tipoSintesis === 'instantaneo' ? ' activo' : ''}" data-rlv-tipo="instantaneo">
                <div class="rm-card-top">${IC.rayo}<b>Instantáneo 0-Tokens${preferirCeroTokens ? ' · Recomendado' : ''}</b></div>
                <small>Usa sólo el Snapshot Rust en disco + última conclusión verificada. Ideal si se agotó la cuota del proveedor actual.</small>
              </button>
            </div>
          </div>` : ''}

          <div class="rm-campo">
            <label for="rlv-nota">Instrucción inmediata al continuar (opcional)</label>
            <input id="rlv-nota" type="text" placeholder="Ej. Continúa con el paso pendiente y ejecuta los tests al terminar…" value="${esc(opciones.notaInicial || '')}">
          </div>

          <details class="rm-avanzado ctx-preview-det" ${opciones.anclaMensaje ? 'open' : ''}>
            <summary>Vista previa · Mitad A Determinista verificada en disco (${(snap.archivosModificados || []).length} archivos · ${(snap.firmasAstModificadas || []).length} firmas AST)</summary>
            <pre class="ctx-snap-pre">${esc(snap.markdown || '')}</pre>
          </details>
        </div>

        <div class="rm-pie">
          <button type="button" class="boton" data-rlv="cerrar">Cancelar</button>
          <button type="button" class="boton primario" data-rlv="ejecutar">${IC.relevo}<span>${opciones.anclaMensaje ? 'Destilar y continuar en limpio' : (provDestino !== x.proveedor ? `Hacer relevo hacia ${PROV[provDestino]?.nombre || provDestino}` : 'Ejecutar relevo limpio')}</span></button>
        </div>
      `;

      d.querySelectorAll('[data-rlv-modo]').forEach((b) => {
        b.onclick = () => { destinoModo = b.dataset.rlvModo; pintar(); };
      });
      d.querySelectorAll('[data-rlv-prov]').forEach((b) => {
        b.onclick = () => { provDestino = b.dataset.rlvProv; pintar(); };
      });
      d.querySelectorAll('[data-rlv-tipo]').forEach((b) => {
        b.onclick = () => { tipoSintesis = b.dataset.rlvTipo; pintar(); };
      });
      d.querySelectorAll('[data-rlv="cerrar"]').forEach((b) => { b.onclick = () => cerrar(null); });
      const btnEj = d.querySelector('[data-rlv="ejecutar"]');
      if (btnEj) {
        btnEj.onclick = async () => {
          const nota = d.querySelector('#rlv-nota')?.value?.trim() || '';
          cerrar(true);
          if (opciones.anclaMensaje) {
            await ejecutarDestiladoDesdeAncla(x, opciones.anclaMensaje, {
              modo: destinoModo,
              proveedorDestino: provDestino,
              nota,
              snap,
            });
          } else if (tipoSintesis === 'instantaneo') {
            await ejecutarRelevoInstantaneoDeterminista(x, {
              modo: destinoModo,
              proveedorDestino: provDestino,
              nota,
              snap,
            });
          } else {
            await iniciarRelevoHibridoConLlm(x, {
              modo: destinoModo,
              proveedorDestino: provDestino,
              nota,
              snap,
            });
          }
        };
      }
    };

    f.classList.remove('oculto');
    f.onclick = (e) => { if (e.target === f) cerrar(null); };
    pintar();
  });
}

async function iniciarRelevoHibridoConLlm(x, { modo, proveedorDestino, nota, snap }) {
  const snapFresco = await obtenerSnapshotRelevoHilo(x, proveedorDestino).catch(() => snap);
  x._relevoPendiente = {
    modo: modo === 'rama' && !x.esRama ? 'rama' : 'mismo',
    proveedorDestino: proveedorDestino || x.proveedor,
    antesTokens: x.contexto?.usados || null,
    snapshotDeterminista: snapFresco,
    notaContinuacion: nota || '',
    tsInicioMs: Date.now(),
  };

  const promptSintesis = '[Síntesis Semántica Tipada para Relevo Híbrido — NO repitas git status ni listas largas de archivos, ya fueron capturados por Rust]\n'
    + 'Devuelve exclusivamente estos 5 bloques concisos en Markdown (máximo 240 palabras en total, cero saludos):\n'
    + '1. **Objetivo activo**: qué estamos resolviendo exactamente.\n'
    + '2. **Decisiones cerradas e invariantes**: contratos o reglas que no deben romperse.\n'
    + '3. **Callejones sin salida descartados**: qué enfoque falló o se descartó para NO repetirlo.\n'
    + '4. **Riesgos o bloqueos abiertos**: dependencias o puntos delicados.\n'
    + '5. **Siguiente paso inmediato**: acción concreta verificable.';

  const borradorTexto = x.ui?.texto ? x.ui.texto.value : '';
  const borradorAdj = Array.isArray(x.adjuntos) ? [...x.adjuntos] : [];
  x.adjuntos = [];
  x.ui.texto.value = promptSintesis;
  try {
    await enviar(x);
  } finally {
    if (x.ui?.texto) {
      x.ui.texto.value = borradorTexto;
      x.adjuntos = borradorAdj;
      if (typeof pintarAdjuntos === 'function') pintarAdjuntos(x);
      x.ui.texto.dispatchEvent(new Event('input'));
    }
  }
}

function ensamblarCapsulaHibrida(x, snap, parteSemantica, provDestino) {
  const mdSnap = snap?.markdown || `### A. Estado Determinista\n- **Proyecto:** \`${x.cwd}\`\n`;
  const provOrigNom = PROV[x.proveedor]?.nombre || x.proveedor;
  const provDestNom = PROV[provDestino || x.proveedor]?.nombre || provDestino || x.proveedor;
  const cab = provDestino && provDestino !== x.proveedor
    ? `[Relevo Híbrido Cross-Provider (${provOrigNom} → ${provDestNom}) · inyectado como contexto de usuario preservando intacto el Prompt Cache]`
    : '[Relevo Híbrido Verificado · sesión renovada con 0% de degradación de contexto]';
  return `${cab}\n\n${mdSnap}\n### B. Síntesis Semántica Verificada\n${parteSemantica.trim()}`;
}

function latenciaSintesisRelevo(spec) {
  if (!Number.isFinite(spec?.tsInicioMs)) return null;
  const transcurrido = Date.now() - spec.tsInicioMs;
  return transcurrido >= 0 ? transcurrido : null;
}

async function rotarSesionDeContexto(xOrigen, provDestino, recuperar = false) {
    const provOrigen = xOrigen.proveedor;
    const hilo = hiloIdDeMotor(xOrigen), gen = xOrigen.gen, chat = xOrigen.chatId;
    const vinculo = xOrigen._sesionMotorAlojado;
    const exigirCierre = recuperar || !!(xOrigen._origenRelevo && DAEMON_UI.relevosPorChat);
    if (exigirCierre) {
      await invoke('hilo_cerrar', { hilo: hiloIdDeMotor(xOrigen), conservarTerminales: true });
      if (E.hilos.get(xOrigen.id) !== xOrigen || xOrigen.chatId !== chat || xOrigen.gen !== gen
          || xOrigen.proveedor !== provOrigen || hiloIdDeMotor(xOrigen) !== hilo
          || (xOrigen._sesionMotorAlojado && xOrigen._sesionMotorAlojado !== vinculo)) {
        throw new Error('Cambió el motor mientras se renovaba el contexto.');
      }
      xOrigen.cerradas.add(gen);
      desvincularMotor(xOrigen);
      DAEMON_UI.alojados.delete(String(hilo));
      if (String(DAEMON_UI.motoresPorChatId.get(chat)?.hiloId) === String(hilo)) DAEMON_UI.motoresPorChatId.delete(chat);
    } else {
      xOrigen.cerradas.add(gen);
      await invoke('hilo_cerrar', { hilo: hiloIdDeMotor(xOrigen), conservarTerminales: true }).catch(() => {});
    }
    await invoke('contexto_reiniciar_hilo', { hilo: hiloIdDeMotor(xOrigen), cwd: xOrigen.cwd || null }).catch(() => {});
    xOrigen.estado = 'inactivo';
    xOrigen.sessionId = null;
    xOrigen.bifurcarDe = null;
    if (xOrigen.sesiones) delete xOrigen.sesiones[provOrigen];
    if (xOrigen.sesiones) delete xOrigen.sesiones[provDestino];
    if (xOrigen.conv && typeof CONV !== 'undefined' && CONV.datos?.convs?.[xOrigen.conv]?.sesiones) {
      delete CONV.datos.convs[xOrigen.conv].sesiones[provOrigen];
      delete CONV.datos.convs[xOrigen.conv].sesiones[provDestino];
      if (typeof guardarConversaciones === 'function') guardarConversaciones();
    }

    if (provDestino !== provOrigen && PROV[provDestino]) {
      (xOrigen.ajustesProv ||= {})[provOrigen] = { modelo: xOrigen.modelo, esfuerzo: xOrigen.esfuerzo };
      const elegido = modeloElegidoPara(xOrigen, provDestino);
      xOrigen.proveedor = provDestino;
      xOrigen.modelo = elegido.modelo;
      xOrigen.esfuerzo = elegido.esfuerzo;
      xOrigen.modeloReal = '';
      if (typeof pintarProveedor === 'function') pintarProveedor(xOrigen);
    }

    xOrigen.contexto = null;
    xOrigen.saludCtx = null;
    xOrigen._avisoCtxMostrado = false;
    xOrigen._avisoRotScoreMostrado = 0;
    if (typeof cerrarBannerContexto === 'function') cerrarBannerContexto(xOrigen);
    pintarCabeceraHilo(xOrigen);
    pintarEstado(xOrigen);
}

async function aplicarRotacionHibridaEnDestino(xOrigen, spec, capsulaCompleta, resumenVisible, tipoTelemetria = 'relevo_hibrido') {
  const provDestino = spec.proveedorDestino || xOrigen.proveedor;
  const latenciaMs = latenciaSintesisRelevo(spec);

  if (spec.modo === 'rama' && !xOrigen.esRama && typeof crearRamaEnHilo === 'function') {
    const r = await crearRamaEnHilo(xOrigen, {
      nombre: provDestino !== xOrigen.proveedor ? `Relevo · ${PROV[provDestino]?.nombre || provDestino}` : 'Relevo híbrido',
      modo: 'blanco',
      proveedor: provDestino,
      ...modeloElegidoPara(xOrigen, provDestino),
      enfocar: true,
    });
    r.traspaso = capsulaCompleta;
    const msgCompR = agregar(r, {
      rol: 'compactado',
      texto: `Rama iniciada con Relevo Híbrido${provDestino !== xOrigen.proveedor ? ` (${PROV[provDestino]?.nombre || provDestino})` : ''}`,
    });
    agregar(r, { rol: 'asistente', prov: provDestino, texto: resumenVisible });
    if (spec.indiceTraspaso) mostrarCapsulaTraspaso(r, spec.indiceTraspaso, { origen: xOrigen.proveedor, destino: provDestino });
    if (typeof registrarCompactacionTelemetria === 'function') {
      registrarCompactacionTelemetria(xOrigen, r, {
        tipo: provDestino !== xOrigen.proveedor ? 'cross_provider' : tipoTelemetria,
        tokensAntes: spec.antesTokens || 0,
        tokensDespues: Math.round(capsulaCompleta.length / 4),
        latenciaMs,
        turnoClave: spec.turnoClave ?? null,
        mensajeCompactado: msgCompR,
      }).catch(() => {});
    }
    if (r.conv && typeof volcarDiario === 'function') await volcarDiario(r, { todo: true }).catch(() => {});
    if (spec.notaContinuacion) {
      r.ui.texto.value = spec.notaContinuacion;
      await enviar(r);
    }
    return;
  }

  let provOrigen;
  await actualizarContextoResguardado(xOrigen, capsulaCompleta, provDestino, async () => {
    provOrigen = xOrigen.proveedor;
    await rotarSesionDeContexto(xOrigen, provDestino);
  });

  const etAntes = spec.antesTokens ? ` desde ${Math.round(spec.antesTokens / 1000)}k tok` : '';
  const etProv = provDestino !== provOrigen ? ` → ${PROV[provDestino]?.nombre || provDestino}` : '';
  const msgCompX = agregar(xOrigen, {
    rol: 'compactado',
    texto: `Relevo híbrido aplicado${etAntes}${etProv} · diario completo preservado`,
  });
  if (spec.indiceTraspaso) mostrarCapsulaTraspaso(xOrigen, spec.indiceTraspaso, { origen: provOrigen, destino: provDestino });

  if (typeof registrarCompactacionTelemetria === 'function') {
    registrarCompactacionTelemetria(xOrigen, xOrigen, {
      tipo: provDestino !== provOrigen ? 'cross_provider' : tipoTelemetria,
      tokensAntes: spec.antesTokens || 0,
      tokensDespues: Math.round(capsulaCompleta.length / 4),
      latenciaMs,
      turnoClave: spec.turnoClave ?? null,
      mensajeCompactado: msgCompX,
    }).catch(() => {});
  }

  tostada(
    provDestino !== provOrigen
      ? `Relevo híbrido listo en ${PROV[provDestino]?.nombre || provDestino}`
      : 'Sesión renovada en limpio con Relevo Híbrido',
    3600,
  );

  if (spec.notaContinuacion) {
    xOrigen.ui.texto.value = spec.notaContinuacion;
    await enviar(xOrigen);
  }
}

function modeloElegidoPara(x, prov) {
  if (prov === x.proveedor) return { modelo: x.modelo || '', esfuerzo: x.esfuerzo || '' };
  const a = x.ajustesProv?.[prov] || {};
  return { modelo: a.modelo ?? pref(`modelo:${prov}`, ''), esfuerzo: a.esfuerzo ?? pref(`esfuerzo:${prov}`, '') };
}

function entradasDeTraspaso(mensajes) {
  return (mensajes || [])
    .filter((m) => !m.efimero && ['usuario', 'asistente', 'herramienta'].includes(m.rol))
    .map((m, i) => {
      const base = { seq: m.seq || i + 1, rol: m.rol };
      if (m.rol !== 'herramienta') return { ...base, etiqueta: null, tipo: 'mensaje', contenido: String(m.texto || '') };
      const entrada = m.entrada == null ? '' : typeof m.entrada === 'string' ? m.entrada : JSON.stringify(m.entrada);
      const objeto = m.entrada?.file_path || m.entrada?.path || m.entrada?.command || '';
      return {
        ...base,
        etiqueta: [m.nombre || 'herramienta', String(objeto).split('\n')[0].slice(0, 80)].filter(Boolean).join(' · '),
        tipo: /^(edit|write|multiedit|apply_patch)$/i.test(m.nombre || '') ? 'diff' : 'herramienta',
        contenido: `${entrada ? `Entrada: ${entrada}\n\n` : ''}${String(m.resultado ?? '')}`,
      };
    })
    .filter((e) => e.contenido.trim());
}

async function archivarTraspaso(x, mensajes = x?.mensajes) {
  const flags = typeof obtenerDevFlags === 'function' ? obtenerDevFlags() : {};
  if (flags.zeroTokenRelay === false || !x?.conv || x.esSalaHost || x.esSalaInvitado) return null;
  const entradas = entradasDeTraspaso(mensajes);
  if (!entradas.length) return null;
  const r = await invoke('contexto_archivar_traspaso', { convId: x.conv, entradas, cwd: x.cwd || null }).catch(() => null);
  return r?.textoInyeccion ? r : null;
}

function mostrarCapsulaTraspaso(x, indice, { origen, destino }) {
  const bloques = (indice.entradas || []).map((e) => ({ ...e, vistaPrevia: e.resumenCabeza }));
  agregar(x, { rol: 'traspaso', efimero: true, texto: 'Traspaso', origen, destino, bloques });
}

function nodoCapsulaTraspaso(m) {
  const bloques = m.bloques || [];
  const nombre = (p) => PROV[p]?.nombre || p || 'agente';
  const det = document.createElement('details');
  det.className = 'capsula-traspaso';
  det.innerHTML = `<summary>${IC.relevo}<span><b>Traspaso ${m.origen !== m.destino ? `de ${esc(nombre(m.origen))} a ${esc(nombre(m.destino))}` : 'en limpio'}</b><small>${bloques.length} bloque${bloques.length === 1 ? '' : 's'} en disco · sin tokens de resumen</small></span></summary>
    <ul>${bloques.map((b, i) => `<li><button type="button" data-bloque="${i}" aria-label="Abrir ${esc(b.etiqueta || b.refId)} en el visor">
        <span class="ct-tipo">${esc(b.tipo || b.rol || 'bloque')}</span>
        <span class="ct-etiqueta">${esc(b.etiqueta || b.vistaPrevia || b.refId)}</span>
        <span class="ct-meta">${+b.lineas || 0} líneas</span>
      </button></li>`).join('')}</ul>`;
  det.addEventListener('click', (e) => {
    const boton = e.target.closest('[data-bloque]');
    if (boton) abrirBloqueTraspaso(bloques[+boton.dataset.bloque]);
  });
  return det;
}

async function abrirBloqueTraspaso(bloque) {
  if (!bloque?.refId) return;
  let r;
  try {
    r = await invoke('contexto_leer_rango', { refId: bloque.refId, inicio: 1, fin: Math.max(1, +bloque.lineas || 400) });
  } catch (e) {
    return tostada(`No se pudo leer el bloque: ${e}`, 5000);
  }
  const texto = String(r?.contenido ?? '');
  VP._seqVista = (VP._seqVista || 0) + 1;
  VP.modo = 'traspaso';
  const panel = $('#panel');
  const cuerpo = $('#p-cuerpo');
  delete panel.dataset.archivo;
  $('#p-nombre').textContent = bloque.etiqueta || 'Bloque del traspaso';
  $('#p-ruta').textContent = `${bloque.refId} · ${+r?.total_lineas || +bloque.lineas || 0} líneas`;
  $('#p-acciones').innerHTML = `<button class="p-cerrar" data-accion="p-cerrar" title="Cerrar (Esc · ⌘W)">${IC.cerrar}<span>Cerrar</span></button>`;
  $('#p-tabs')?.classList.add('oculto');
  cuerpo.classList.remove('modo-html-iframe');
  cuerpo._textoCodigo = texto;
  cuerpo.innerHTML = vistaCodigo(texto, 1, 600).html;
  panel.classList.remove('oculto');
  document.body.classList.add('con-panel');
  aplicarAnchoSidebarVisor();
}

async function ejecutarRelevoInstantaneoDeterminista(x, { modo, proveedorDestino, nota, snap }) {
  const snapFresco = await obtenerSnapshotRelevoHilo(x, proveedorDestino).catch(() => snap);
  const ultimosDialogo = x.mensajes
    .filter((m) => !m.efimero && (m.rol === 'usuario' || m.rol === 'asistente') && m.texto)
    .slice(-4)
    .map((m) => `- **${m.rol === 'usuario' ? 'Persona' : 'Agente'}:** ${String(m.texto).trim().slice(0, 420)}`)
    .join('\n');
  const parteB = ultimosDialogo || '- Continuar desde el estado actual verificado en disco.';
  if (!x.conv && typeof registrarConversacion === 'function') await registrarConversacion(x, { forzar: true, volcar: true }).catch(() => {});
  const indice = await archivarTraspaso(x);
  const capsula = indice
    ? `${neutralizarSlash(indice.textoInyeccion)}\n\n### Último contexto activo\n${parteB}`
    : ensamblarCapsulaHibrida(x, snapFresco, parteB, proveedorDestino);
  await aplicarRotacionHibridaEnDestino(
    x,
    {
      modo,
      proveedorDestino,
      antesTokens: x.contexto?.usados || 0,
      snapshotDeterminista: snapFresco,
      notaContinuacion: nota,
      tsInicioMs: Date.now(),
      indiceTraspaso: indice,
    },
    capsula,
    `${snapFresco.markdown}\n### Último contexto activo\n${parteB}`,
    'relevo_instantaneo',
  );
}

async function ejecutarDestiladoDesdeAncla(x, mAncla, { modo, proveedorDestino, nota, snap }) {
  const idx = x.mensajes.indexOf(mAncla);
  if (idx < 0 || mAncla._paginaAnterior) {
    tostada('El punto elegido ya no está en la conversación activa. Elige otro mensaje.', 5000);
    return;
  }
  const chat = x.chatId, conv = x.conv;
  const hasta = idx + 1;
  const conservados = x.mensajes
    .slice(0, hasta)
    .filter((m) => !m.efimero && (m.rol === 'usuario' || m.rol === 'asistente') && m.texto);
  const podados = x.mensajes.slice(hasta).filter((m) => !m.efimero).length;

  const extractoAncla = conservados
    .slice(-5)
    .map((m) => `- **${m.rol === 'usuario' ? 'Persona' : 'Agente'}:** ${String(m.texto).trim().slice(0, 480)}`)
    .join('\n');
  const sintesisPodada = `_(Se destilaron y descartaron ${podados} bloques posteriores de exploración/error para retomar limpio desde este punto ancla.)_\n\n${extractoAncla || '- Punto de anclaje inicial.'}`;

  const snapFresco = await obtenerSnapshotRelevoHilo(x, proveedorDestino).catch(() => snap);
  if (x.conv !== conv || x.chatId !== chat || x.mensajes[idx] !== mAncla) {
    tostada('Cambió la conversación. Vuelve a elegir el punto de partida.', 5000);
    return;
  }
  const capsula = ensamblarCapsulaHibrida(x, snapFresco, sintesisPodada, proveedorDestino);

  await aplicarRotacionHibridaEnDestino(
    x,
    {
      modo,
      proveedorDestino,
      antesTokens: x.contexto?.usados || 0,
      snapshotDeterminista: snapFresco,
      notaContinuacion: nota,
      tsInicioMs: Date.now(),
    },
    capsula,
    sintesisPodada,
    'destilar_ancla',
  );
}

function adjuntarAccionesMensajeContexto(x, m, nodoDom) {
  if (!x || !m || !nodoDom || m.efimero || x.esSalaInvitado) return;
  if (m.rol !== 'asistente' && m.rol !== 'usuario') return;
  if (m._paginaAnterior && m.rol === 'usuario') return;
  const barra = document.createElement('div');
  barra.className = 'msg-ctx-acciones';
  barra.innerHTML = `
    ${m._paginaAnterior ? '' : `<button type="button" class="msg-ctx-btn" data-mctx="destilar" title="Destilar conversación desde este punto (poda desvíos posteriores de la ventana activa conservando el diario)">${IC_CTX.destilar}<span>Destilar desde aquí</span></button>`}
    ${m.rol === 'asistente' ? `<button type="button" class="msg-ctx-btn" data-mctx="memoria" title="Guardar hallazgo o decisión de este mensaje en la Memoria del Proyecto">${IC_CTX.memoria}<span>Memorizar</span></button>` : ''}
  `;
  barra.onclick = (ev) => {
    const acc = ev.target.closest('[data-mctx]')?.dataset.mctx;
    if (!acc) return;
    ev.stopPropagation();
    if (acc === 'destilar' && !m._paginaAnterior) {
      abrirModalRelevoHibrido(x, { anclaMensaje: m });
    } else if (acc === 'memoria') {
      const txt = String(m.texto || '').trim();
      const primera = txt.split('\n').map((l) => l.replace(/^[#*>\-\s`]+/, '').trim()).find(Boolean) || 'Decisión verificada';
      abrirModalMemoriaProyecto(x, 'memorias', {
        borradorNueva: {
          titulo: primera.slice(0, 72),
          contenido: txt.slice(0, 900),
          capa: 'decision',
        },
      });
    }
  };
  nodoDom.appendChild(barra);
}

async function enriquecerMensajeTurno1RepoMap(x, textoMotor) {
  if (!x || x.esSalaHost || x.esSalaInvitado || !x.cwd || !textoMotor) return textoMotor;
  if (x._repoMapTurno1Inyectado || x.sessionId) return textoMotor;
  const flags = typeof obtenerDevFlags === 'function' ? obtenerDevFlags() : {};
  if (flags.turn1RepoMap === false) return textoMotor;
  const limpio = String(textoMotor).trim();
  if (limpio.length < 18 || /^\s*\//.test(limpio)) return textoMotor;
  const turnosPrevios = (x.mensajes || []).filter((m) => !m.efimero && m.rol === 'asistente').length;
  if (turnosPrevios > 0) return textoMotor;
  x._repoMapTurno1Inyectado = true;
  try {
    const mapa = await invoke('repomap_generar', {
      solicitud: {
        cwd: String(x.cwd),
        enfoque: limpio.slice(0, 240),
        archivosFoco: [],
        archivosSesion: [],
        maxTokens: 950,
        autoTurno1: true,
      },
    });
    if (mapa && Number(mapa.archivosIndexados || 0) >= 8 && mapa.mapaTexto) {
      return `${textoMotor}\n\n<repo_map_ast archivos="${mapa.archivosIndexados}" tokens_aprox="${mapa.tokensEstimados || 900}">\n${String(mapa.mapaTexto).trim()}\n</repo_map_ast>`;
    }
  } catch (_) {}
  return textoMotor;
}

async function enriquecerMensajeConMemoriaPush(x, textoMotor) {
  if (!x || x.esSalaHost || x.esSalaInvitado || !x.cwd || !textoMotor) return textoMotor;
  const flags = typeof obtenerDevFlags === 'function' ? obtenerDevFlags() : {};
  if (!flags.memPush) return textoMotor;
  if (/^\s*\//.test(textoMotor)) return textoMotor;
  const turnoClave = x._telTurno?.turnoClave ?? null;
  const yaVistas = (x._memoriasInyectadas ||= new Set());
  const params = typeof obtenerDevParams === 'function' ? obtenerDevParams() : {};
  try {
    const res = await invoke('memoria_preparar_push_cmd', {
      proyecto: String(x.cwd),
      prompt: String(textoMotor).slice(0, 1200),
      umbralPush: Number(params.memoriaUmbralPush ?? 0.78),
      maxTokens: Number(params.memoriaMaxTokens ?? 800),
      pesoBm25: Number(params.pesoBm25 ?? 0.45),
      pesoVector: Number(params.pesoVector ?? 0.55),
      decayDias: Number(params.decayDias ?? 45),
      turnoClave,
      huellasVistas: [...yaVistas],
    });
    if (res?.inyectar && res.bloqueUsuario) {
      if (res.huellaBloque) yaVistas.add(res.huellaBloque);
      return `${res.bloqueUsuario}\n---\n\n${textoMotor}`;
    }
  } catch (_) {}
  return textoMotor;
}

async function abrirModalMemoriaProyecto(x, tabInicial = 'memorias', opciones = {}) {
  cerrarPopoverSaludContexto();
  const cwd = x?.cwd || X?.sel || E.home || '';
  const f = $('#fondo-dialogo');
  const d = $('#dialogo');
  d.className = 'dialogo rm-dialogo ctx-dialogo ctx-dialogo-ancho';

  let tab = tabInicial || 'memorias';
  let consulta = '';
  let capaFiltro = 'todas';
  let incluirObsoletas = false;
  let mostrarFormNueva = !!opciones.borradorNueva;
  let borrador = opciones.borradorNueva || { titulo: '', contenido: '', capa: 'decision', tags: '', reemplazaA: '' };
  let estadoTimeline = null;
  let resultadosBusq = null;
  let mapaAst = null;
  let enfoqueAst = '';
  let maxTokensAst = (typeof obtenerDevParams === 'function' ? obtenerDevParams().repoMapMaxTokens : 1500) || 1500;
  let cargando = false;

  const cargarDatos = async () => {
    cargando = true;
    pintar();
    try {
      if (tab === 'memorias' || tab === 'core') {
        estadoTimeline = await invoke('memoria_timeline_cmd', {
          proyecto: cwd || '*',
          limite: 60,
          incluirObsoletas,
        });
        if (consulta.trim()) {
          const params = typeof obtenerDevParams === 'function' ? obtenerDevParams() : {};
          resultadosBusq = await invoke('memoria_buscar_cmd', {
            solicitud: {
              proyecto: cwd || '*',
              consulta: consulta.trim(),
              limite: 25,
              incluirObsoletas,
              pesoBm25: Number(params.pesoBm25 ?? 0.45),
              pesoVector: Number(params.pesoVector ?? 0.55),
              decayDias: Number(params.decayDias ?? 45),
            },
          });
        } else {
          resultadosBusq = null;
        }
      } else if (tab === 'repomap' && !mapaAst && cwd) {
        mapaAst = await invoke('repomap_generar', {
          solicitud: {
            cwd,
            enfoque: enfoqueAst.trim() || null,
            archivosFoco: [],
            archivosSesion: [...(x?.archivosTocados || [])],
            maxTokens: Number(maxTokensAst || 1500),
          },
        });
      }
    } catch (e) {
      tostada(String(e));
    } finally {
      cargando = false;
      pintar();
    }
  };

  const cerrar = () => {
    f.classList.add('oculto');
    d.className = 'dialogo';
    d.innerHTML = '';
    f.onclick = null;
  };

  function pintar() {
    const listaBase = resultadosBusq ? (resultadosBusq.resultados || []) : (estadoTimeline?.memorias || []);
    const listaFiltrada = capaFiltro === 'todas'
      ? listaBase
      : listaBase.filter((m) => m.capa === capaFiltro);
    const coreInfo = estadoTimeline?.coreMarkdown || {};

    d.innerHTML = `
      <div class="rm-cab">
        <div class="rm-cab-tit">
          <h3>Memoria del Proyecto y Mapa Arquitectónico AST</h3>
          <p>${esc(cwd ? `${nombreCarpeta(cwd)} · ${corta(cwd)}` : 'Ámbito global')} · 100 % local en SQLite FTS5 + Vector + Tree-sitter</p>
        </div>
        <button type="button" class="icono rm-cerrar" data-mem-acc="cerrar" aria-label="Cerrar">${IC.cerrar}</button>
      </div>

      <div class="rm-tabs">
        <button type="button" class="rm-tab${tab === 'memorias' ? ' on' : ''}" data-mem-tab="memorias">${IC_CTX.memoria}<span>Memorias (${(estadoTimeline?.memorias || []).length})</span></button>
        <button type="button" class="rm-tab${tab === 'core' ? ' on' : ''}" data-mem-tab="core">${IC.archivo}<span>Capa 1 · Core Markdown</span></button>
        <button type="button" class="rm-tab${tab === 'repomap' ? ' on' : ''}" data-mem-tab="repomap">${IC_CTX.mapa}<span>Mapa AST (Tree-sitter)</span></button>
      </div>

      <div class="rm-cuerpo">
        ${tab === 'memorias' ? pintarTabMemorias(listaFiltrada, estadoTimeline?.memorias || []) : ''}
        ${tab === 'core' ? pintarTabCore(coreInfo) : ''}
        ${tab === 'repomap' ? pintarTabRepomap() : ''}
      </div>

      <div class="rm-pie">
        <button type="button" class="boton" data-mem-acc="cerrar">Cerrar</button>
        ${tab === 'memorias' ? `<button type="button" class="boton primario" data-mem-acc="toggle-nueva">${IC_CTX.mas}<span>${mostrarFormNueva ? 'Ocultar formulario' : 'Nueva memoria verificada'}</span></button>` : ''}
        ${tab === 'core' && cwd ? `<button type="button" class="boton primario" data-mem-acc="sync-core">${IC.recargar}<span>Sincronizar .indeev/memory.md</span></button>` : ''}
        ${tab === 'repomap' && mapaAst?.markdown && x ? `<button type="button" class="boton primario" data-mem-acc="inyectar-mapa">${IC.citar}<span>Adjuntar mapa al chat activo</span></button>` : ''}
      </div>
    `;

    conectarEventosModal();
  }

  function pintarTabMemorias(lista, todasParaReemplazo) {
    const capas = [
      ['todas', 'Todas'],
      ['core', 'Core'],
      ['arquitectura', 'Arquitectura'],
      ['decision', 'Decisión'],
      ['bugfix', 'Bugfix'],
      ['preferencia', 'Preferencia'],
    ];

    return `
      <div class="ctx-mem-toolbar">
        <input id="mem-busq-in" type="search" placeholder="Búsqueda híbrida BM25 + Vector + RRF (ej. autenticación, caché, invariantes)…" value="${esc(consulta)}">
        <button type="button" class="boton" data-mem-acc="buscar">Buscar</button>
        <label class="rm-check ctx-check-compacto">
          <input type="checkbox" id="mem-chk-obs" ${incluirObsoletas ? 'checked' : ''}>
          <span>Ver obsoletas</span>
        </label>
      </div>

      <div class="ctx-chip-filtros">
        ${capas.map(([id, nom]) => `<button type="button" class="ctx-filtro-pill${capaFiltro === id ? ' on' : ''}" data-mem-capa="${id}">${esc(nom)}</button>`).join('')}
        ${resultadosBusq ? `<span class="ctx-lat-pill">${resultadosBusq.latenciaMs} ms · RRF</span>` : ''}
      </div>

      ${mostrarFormNueva ? `
        <div class="ctx-mem-form">
          <div class="rm-grid-2">
            <div class="rm-campo">
              <label for="mem-f-tit">Título del hecho o decisión</label>
              <input id="mem-f-tit" type="text" placeholder="Ej. Regla de aislamiento en salas Seatbelt" value="${esc(borrador.titulo || '')}">
            </div>
            <div class="rm-campo">
              <label for="mem-f-capa">Capa / categoría</label>
              <select id="mem-f-capa">
                ${['core', 'arquitectura', 'decision', 'bugfix', 'preferencia', 'episodio'].map((c) => `<option value="${c}" ${borrador.capa === c ? 'selected' : ''}>${c.toUpperCase()}</option>`).join('')}
              </select>
            </div>
          </div>
          <div class="rm-campo">
            <label for="mem-f-cont">Contenido técnico verificado (se sanitizan secretos automáticamente)</label>
            <textarea id="mem-f-cont" rows="3" placeholder="Describe la invariante, contrato o causa raíz verificada…">${esc(borrador.contenido || '')}</textarea>
          </div>
          <div class="rm-grid-2">
            <div class="rm-campo">
              <label for="mem-f-tags">Etiquetas (separadas por coma)</label>
              <input id="mem-f-tags" type="text" placeholder="rust, sqlite, seguridad" value="${esc(borrador.tags || '')}">
            </div>
            <div class="rm-campo">
              <label for="mem-f-reemp">Reemplaza e invalida a (opcional)</label>
              <select id="mem-f-reemp">
                <option value="">— Ninguna (hecho nuevo) —</option>
                ${todasParaReemplazo.filter((m) => !m.obsoleta).slice(0, 25).map((m) => `<option value="${esc(m.id)}" ${borrador.reemplazaA === m.id ? 'selected' : ''}>${esc(m.titulo.slice(0, 46))} (${esc(m.id)})</option>`).join('')}
              </select>
            </div>
          </div>
          <div class="ctx-mem-form-acc">
            <button type="button" class="boton" data-mem-acc="cancelar-nueva">Cancelar</button>
            <button type="button" class="boton primario" data-mem-acc="guardar-nueva">${IC.check}<span>Guardar en Memoria Unificada</span></button>
          </div>
        </div>
      ` : ''}

      ${cargando ? '<div class="ctx-vacio">Consultando memoria híbrida local…</div>' : (!lista.length ? `
        <div class="ctx-vacio">
          <b>${consulta.trim() ? 'Sin coincidencias para esta búsqueda' : 'Aún no hay memorias registradas en este proyecto'}</b>
          <small>Guarda decisiones arquitectónicas, invariantes o bugfixes para que los agentes de Claude, Codex y Antigravity las reutilicen sin repetir tropiezos.</small>
          ${!mostrarFormNueva ? `<button type="button" class="boton primario" data-mem-acc="abrir-nueva">${IC_CTX.mas}<span>Registrar primera memoria</span></button>` : ''}
        </div>
      ` : `<div class="ctx-mem-lista">
        ${lista.map((m) => `
          <div class="ctx-mem-card${m.obsoleta ? ' obsoleta' : ''}">
            <div class="ctx-mem-top">
              <span class="ctx-capa-badge capa-${esc(m.capa)}">${esc(m.capa)}</span>
              <b>${esc(m.titulo)}</b>
              ${resultadosBusq ? `<span class="ctx-score-pill" title="BM25 ${m.scoreBm25} · Vector ${m.scoreVector}">RRF ${Math.round((m.scoreFinal || 0) * 100)}%</span>` : ''}
              ${m.archivosAlterados ? '<span class="ctx-drift-pill" title="Uno o más archivos vinculados cambiaron en disco desde que se guardó este hecho">Archivo modificado</span>' : ''}
              ${m.obsoleta ? `<span class="ctx-obs-pill">Obsoleta</span>` : ''}
            </div>
            <p class="ctx-mem-txt">${esc(m.contenido)}</p>
            ${m.motivoObsoleta ? `<small class="ctx-mem-motivo">${esc(m.motivoObsoleta)}</small>` : ''}
            <div class="ctx-mem-meta">
              <span><code>${esc(m.id)}</code>${m.commitHash ? ` · git ${esc(m.commitHash)}` : ''}${m.usos > 0 ? ` · ${m.usos} inyecciones` : ''}</span>
              <div class="ctx-mem-btns">
                ${x && !m.obsoleta ? `<button type="button" class="ctx-mini-btn" data-mem-citar="${esc(m.id)}" title="Citar en el redactor del chat">Citar</button>` : ''}
                ${!m.obsoleta ? `<button type="button" class="ctx-mini-btn${m.feedbackHumano > 0 ? ' on' : ''}" data-mem-fb="${esc(m.id)}" data-val="1" title="Marcar útil (+prioridad RRF)">Útil</button>` : ''}
                <button type="button" class="ctx-mini-btn" data-mem-obs="${esc(m.id)}" data-val="${m.obsoleta ? '0' : '1'}">${m.obsoleta ? 'Reactivar' : 'Invalidar'}</button>
                <button type="button" class="ctx-mini-btn peligro" data-mem-del="${esc(m.id)}" title="Eliminar permanentemente">Borrar</button>
              </div>
            </div>
          </div>
        `).join('')}
      </div>`)}
    `;
  }

  function pintarTabCore(coreInfo) {
    return `
      <div class="ctx-core-panel">
        <div class="ctx-core-stats">
          <div class="ctx-core-card">
            <b>.indeev/memory.md</b>
            <span>${coreInfo.existeIndeev ? `${coreInfo.bytesIndeev} / 1536 bytes sincronizados` : 'Aún no generado en disco'}</span>
          </div>
          <div class="ctx-core-card">
            <b>CLAUDE.md / AGENTS.md</b>
            <span>CLAUDE.md: ${coreInfo.tieneClaudeMd ? 'Detectado (lectura segura)' : 'No'} · AGENTS.md: ${coreInfo.tieneAgentsMd ? 'Detectado' : 'No'}</span>
          </div>
        </div>
        <p class="ctx-core-nota">Toda memoria guardada en la categoría <b>CORE</b> se consolida automáticamente en <code>.indeev/memory.md</code> (&lt; 1.5 KB) sin sobrescribir tus archivos manuales <code>CLAUDE.md</code> ni <code>AGENTS.md</code>.</p>
        <pre class="ctx-snap-pre">${esc(coreInfo.contenidoIndeev || '# Memoria Core del Proyecto\n\n(Guarda memorias con categoría CORE y pulsa «Sincronizar .indeev/memory.md» para materializarlas en el repositorio.)')}</pre>
      </div>
    `;
  }

  function pintarTabRepomap() {
    return `
      <div class="ctx-mem-toolbar">
        <input id="ast-enfoque-in" type="text" placeholder="Enfoque opcional para PageRank (ej. auth, telemetria, salas)…" value="${esc(enfoqueAst)}">
        <select id="ast-maxtok-sel">
          ${[800, 1500, 2500, 4000].map((n) => `<option value="${n}" ${Number(maxTokensAst) === n ? 'selected' : ''}>${n} tokens</option>`).join('')}
        </select>
        <button type="button" class="boton primario" data-mem-acc="regen-ast">${IC.recargar}<span>Generar AST</span></button>
      </div>
      ${cargando ? '<div class="ctx-vacio">Indexando AST con Tree-sitter y calculando PageRank…</div>' : (!mapaAst ? '<div class="ctx-vacio">Selecciona una carpeta de proyecto para generar su Mapa AST.</div>' : `
        <div class="ctx-chip-filtros">
          <span class="ctx-lat-pill">${mapaAst.latenciaMs} ms · ${mapaAst.archivosTotales} archivos (${mapaAst.archivosCacheHit} caché / ${mapaAst.archivosParseados} parseados)</span>
          <span class="ctx-lat-pill">${mapaAst.archivosEnMapa} en mapa · ~${mapaAst.tokensMapa} tokens</span>
        </div>
        <pre class="ctx-snap-pre ctx-repomap-pre">${esc(mapaAst.markdown || '')}</pre>
      `)}
    `;
  }

  function conectarEventosModal() {
    d.querySelectorAll('[data-mem-acc="cerrar"]').forEach((b) => { b.onclick = cerrar; });
    d.querySelectorAll('[data-mem-tab]').forEach((b) => {
      b.onclick = () => { tab = b.dataset.memTab; cargarDatos(); };
    });
    d.querySelectorAll('[data-mem-capa]').forEach((b) => {
      b.onclick = () => { capaFiltro = b.dataset.memCapa; pintar(); };
    });

    const inBusq = d.querySelector('#mem-busq-in');
    if (inBusq) {
      inBusq.onkeydown = (e) => {
        if (e.key === 'Enter') { consulta = inBusq.value; cargarDatos(); }
      };
    }
    const chkObs = d.querySelector('#mem-chk-obs');
    if (chkObs) {
      chkObs.onchange = () => { incluirObsoletas = chkObs.checked; cargarDatos(); };
    }

    d.querySelector('[data-mem-acc="buscar"]')?.addEventListener('click', () => {
      consulta = d.querySelector('#mem-busq-in')?.value || '';
      cargarDatos();
    });
    d.querySelector('[data-mem-acc="toggle-nueva"]')?.addEventListener('click', () => {
      mostrarFormNueva = !mostrarFormNueva;
      pintar();
    });
    d.querySelector('[data-mem-acc="abrir-nueva"]')?.addEventListener('click', () => {
      mostrarFormNueva = true;
      pintar();
    });
    d.querySelector('[data-mem-acc="cancelar-nueva"]')?.addEventListener('click', () => {
      mostrarFormNueva = false;
      pintar();
    });
    d.querySelector('[data-mem-acc="guardar-nueva"]')?.addEventListener('click', async () => {
      const titulo = d.querySelector('#mem-f-tit')?.value?.trim() || '';
      const contenido = d.querySelector('#mem-f-cont')?.value?.trim() || '';
      const capa = d.querySelector('#mem-f-capa')?.value || 'decision';
      const tagsRaw = d.querySelector('#mem-f-tags')?.value || '';
      const reemplazaA = d.querySelector('#mem-f-reemp')?.value || null;
      if (!titulo || !contenido) return tostada('Completa el título y el contenido de la memoria');
      try {
        await invoke('memoria_guardar_cmd', {
          entrada: {
            proyecto: cwd || '*',
            capa,
            titulo,
            contenido,
            tags: tagsRaw.split(',').map((s) => s.trim()).filter(Boolean),
            archivosVinculados: [...(x?.archivosTocados || [])].slice(0, 8),
            convId: x?.conv || null,
            reemplazaA: reemplazaA || null,
          },
        });
        mostrarFormNueva = false;
        borrador = { titulo: '', contenido: '', capa: 'decision', tags: '', reemplazaA: '' };
        tostada('Memoria verificada guardada');
        await cargarDatos();
      } catch (e) {
        tostada(String(e));
      }
    });

    d.querySelector('[data-mem-acc="sync-core"]')?.addEventListener('click', async () => {
      try {
        const r = await invoke('memoria_sincronizar_core_cmd', { proyecto: cwd });
        tostada(`Sincronizado en ${corta(r.ruta || '.indeev/memory.md')}`);
        await cargarDatos();
      } catch (e) {
        tostada(String(e));
      }
    });

    d.querySelector('[data-mem-acc="regen-ast"]')?.addEventListener('click', async () => {
      enfoqueAst = d.querySelector('#ast-enfoque-in')?.value || '';
      maxTokensAst = Number(d.querySelector('#ast-maxtok-sel')?.value || 1500);
      mapaAst = null;
      await cargarDatos();
    });

    d.querySelector('[data-mem-acc="inyectar-mapa"]')?.addEventListener('click', () => {
      if (!x?.ui?.texto || !mapaAst?.markdown) return;
      const prev = x.ui.texto.value.trim();
      x.ui.texto.value = `${prev ? `${prev}\n\n` : ''}${mapaAst.markdown}`;
      if (typeof ajustarTexto === 'function') ajustarTexto(x);
      cerrar();
      x.ui.texto.focus();
      tostada('Mapa AST adjuntado al redactor del chat');
    });

    d.querySelectorAll('[data-mem-citar]').forEach((b) => {
      b.onclick = () => {
        const mem = (estadoTimeline?.memorias || []).find((m) => m.id === b.dataset.memCitar)
          || (resultadosBusq?.resultados || []).find((m) => m.id === b.dataset.memCitar);
        if (!mem || !x?.ui?.texto) return;
        const prev = x.ui.texto.value.trim();
        x.ui.texto.value = `${prev ? `${prev}\n\n` : ''}[Memoria · ${mem.titulo}]: ${mem.contenido}`;
        if (typeof ajustarTexto === 'function') ajustarTexto(x);
        cerrar();
        x.ui.texto.focus();
      };
    });

    d.querySelectorAll('[data-mem-fb]').forEach((b) => {
      b.onclick = async () => {
        await invoke('memoria_calificar_cmd', { id: b.dataset.memFb, feedback: Number(b.dataset.val), obsoleta: null, eliminar: false }).catch(() => {});
        cargarDatos();
      };
    });
    d.querySelectorAll('[data-mem-obs]').forEach((b) => {
      b.onclick = async () => {
        await invoke('memoria_calificar_cmd', { id: b.dataset.memObs, feedback: null, obsoleta: b.dataset.val === '1', eliminar: false }).catch(() => {});
        cargarDatos();
      };
    });
    d.querySelectorAll('[data-mem-del]').forEach((b) => {
      b.onclick = async () => {
        await invoke('memoria_calificar_cmd', { id: b.dataset.memDel, feedback: null, obsoleta: null, eliminar: true }).catch(() => {});
        cargarDatos();
      };
    });
  }

  f.classList.remove('oculto');
  f.onclick = (e) => { if (e.target === f) cerrar(); };
  await cargarDatos();
}
