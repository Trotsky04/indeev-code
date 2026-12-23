/* Mensajes del hilo y su contenido enriquecido. */

const nuevoChatId = () => crypto.randomUUID();

function crearHilo(cwd, chat, proveedor, idFijo) {
  const prov = chat?.forkPendiente ? 'gemini' : (chat?.proveedor || proveedor || pref('proveedor', 'claude'));
  const x = {
    id: idFijo || (typeof tomarIdDeSesionViva === 'function' && tomarIdDeSesionViva(cwd, chat)) || ++idHilo,
    cwd, titulo: chat ? chat.titulo : 'Chat nuevo', archivo: chat?.archivo || null,
    sessionId: chat?.idProveedor === undefined ? chat?.id || null : chat.idProveedor,
    _convIdChat: chat?.id || null, propio: false, gen: 0, estado: 'inactivo', proveedor: chat?.forkPendiente || ((chat?.id || chat?.nuevoSinSesion) && Object.hasOwn(PROV, prov)) || PROV[prov]?.disponible ? prov : (provDisponibles()[0] || 'claude'),
    chatId: chat?.chatId || nuevoChatId(),
    forkPendiente: chat?.forkPendiente || null,
    _motorSinIdentidad: chat?.motorSinIdentidad || null,

    modelo: chat?.configuracionInicial?.modelo ?? (pref(`modelo:${prov}`, '') || ''), modo: chat?.configuracionInicial?.modo ?? modoGlobalPreferido(), esfuerzo: pref(`esfuerzo:${prov}`, '') || '', rapido: false,
    arrancado: { modelo: null, modo: null, esfuerzo: null, rapido: null },
    mensajes: [], permisos: new Set(), cerradas: new Set(), adjuntos: [], historial: [], posHist: -1,
    textoEnTurno: false, controles: 0, dom: null, ui: null, texto: null, interrumpido: false, pegado: true,
    subagentes: new Map(), cargando: false, addDirs: [], agente: null, sandbox: chat?.configuracionInicial?.sandbox ?? !!pref('sandboxDefecto', false),
    archivosTocados: new Set(), contexto: null, mcpEstado: [], gitInfo: null, atencion: null,
  };
  vigilarModoDeHilo(x);
  restaurarEnviosPendientes(x);
  E.hilos.set(x.id, x);
  if (typeof programarSyncNucleo === 'function') programarSyncNucleo();
  crearPane(x);
  if (x.enviosPendientes.length) pintarCola(x);
  if (x.forkPendiente) pintarEstado(x);

  if (typeof repartirPermisos === 'function') repartirPermisos();
  refrescarGitHilo(x);
  return x;
}

async function refrescarGitHilo(x) {
  if (!x?.cwd) return;
  const info = await invoke('git_info', { cwd: x.cwd }).catch(() => null);
  if (!info || !E.hilos.has(x.id)) return;
  const prev = x.gitInfo;
  const cambio = !prev || prev.esGit !== info.esGit || prev.rama !== info.rama
    || prev.esWorktree !== info.esWorktree || prev.cambios !== info.cambios;
  x.gitInfo = info;
  if (info.esGit && info.raiz && (!E._raices?.[x.cwd] || E._raices[x.cwd] !== info.raiz)) {
    (E._raices ||= {})[x.cwd] = info.raiz;
    if (typeof sincronizarColoresProyectos === 'function') sincronizarColoresProyectos();
  }
  if (cambio) {
    pintarCabeceraHilo(x);
    pintarTiras();
    pintarLateral();
    if (!x.mensajes.length && !x.cargando) pintarMensajes(x);
  }
}

async function nuevoHiloWorktree(cwd) {
  if (!cwd) return;
  const info = await invoke('git_info', { cwd }).catch(() => ({ esGit: false }));
  if (!info?.esGit) return tostada('Esta carpeta no es un repositorio Git');
  const sug = `${nombreCarpeta(info.raiz || cwd)}-aislado`;
  const r = await dialogo({
    titulo: 'Nuevo chat aislado en git worktree',
    texto: 'Se creará un árbol de trabajo independiente en ~/.indeev-code/worktrees con su propia rama para trabajar en paralelo sin pisar archivos.',
    entrada: sug,
    botones: [{ texto: 'Cancelar', valor: null }, { texto: 'Crear worktree y abrir chat', valor: 1, clase: 'primario' }],
  });
  if (!r.boton) return;
  let wt;
  try {
    wt = await llamar('worktree_crear', { cwd, nombre: r.texto.trim() || null });
  } catch (_) { return; }
  (E._raices ||= {})[wt.cwd] = wt.raiz || cwd;
  if (typeof sincronizarColoresProyectos === 'function') sincronizarColoresProyectos();
  const x = crearHilo(wt.cwd, null);
  x.gitInfo = wt;
  pintarCabeceraHilo(x);
  pintarMensajes(x);
  mostrarHilo(x.id);
  tostada(`Worktree aislado listo en ${wt.rama || nombreCarpeta(wt.cwd)}`, 3200);
}

function menuWorktreeHilo(x, e) {
  const g = x?.gitInfo;
  if (!g?.esGit) return;
  const b = e?.target?.closest('button');
  const r = b ? b.getBoundingClientRect() : { left: 240, bottom: 52 };
  const items = [
    { texto: 'Revisar diff e integrar worktree (⌘⇧D)', icono: 'merge', accion: () => typeof abrirDiffGit === 'function' && abrirDiffGit(x.cwd, x) },
    { texto: 'Mostrar worktree en Finder', icono: 'carpeta', accion: () => llamar('revelar', { ruta: x.cwd }) },
    { texto: `Abrir ${nombreTerminalActiva()} en este worktree`, icono: 'terminal', accion: () => llamar('abrir_iterm', { cwd: x.cwd, id: null, archivo: null, proveedor: x.proveedor }) },
    g.raiz && g.raiz !== x.cwd && { texto: `Mostrar repositorio principal (${nombreCarpeta(g.raiz)})`, icono: 'explorar', accion: () => llamar('revelar', { ruta: g.raiz }) },
    g.gestionado && '-',
    g.gestionado && { texto: 'Cerrar chat y eliminar worktree…', icono: 'basura', accion: () => cerrarHilo(x, { eliminarWorktree: true }) },
  ].filter(Boolean);
  abrirMenu(Math.max(8, r.left - 110), r.bottom + 6, items);
}

function nuevoHilo(cwd, opciones = {}) {
  if (!cwd) return elegirYNuevo(opciones);
  const provElegido = opciones?.proveedor && PROV[opciones.proveedor]?.disponible
    ? opciones.proveedor
    : (PROV[pref('proveedor', 'claude')]?.disponible ? pref('proveedor', 'claude') : (provDisponibles()[0] || 'claude'));
  const x = crearHilo(cwd, opciones.chatId ? { chatId: opciones.chatId, idProveedor: null, titulo: 'Chat nuevo', proveedor: provElegido } : null, provElegido);
  if (opciones && 'modelo' in opciones && opciones.modelo !== null && opciones.modelo !== undefined) {
    x.modelo = opciones.modelo;
  }
  if (opciones && 'esfuerzo' in opciones && opciones.esfuerzo !== null && opciones.esfuerzo !== undefined) {
    x.esfuerzo = opciones.esfuerzo;
  }
  pintarProveedor(x);
  pintarCabeceraHilo(x);
  pintarMensajes(x);
  mostrarHilo(x.id);
  return x;
}
async function elegirYNuevo(opciones = {}) {
  const p = await llamar('elegir_carpeta');
  if (p) nuevoHilo(p, opciones);
}

function carpetaParaNuevoChat() {
  const x = E.activo != null && E.hilos.get(E.activo);
  if (E.vista.tipo === 'hilos' && x) return x.cwd;
  if (E.vista.tipo === 'explorador' && X.sel) return X.sel;
  const ini = pref('carpetaInicio', '');
  if (ini) return ini.replace(/^~/, E.home);
  return null;
}

function actualizarInsigniaNuevoChat() {
  const prov = PROV[pref('proveedor', 'claude')]?.disponible
    ? pref('proveedor', 'claude')
    : (typeof provDisponibles === 'function' && provDisponibles()[0]) || 'claude';
  const el = $('#nuevo-prov-badge');
  if (el && typeof badgeProv === 'function') {
    el.innerHTML = badgeProv(prov, 'micro');
    el.title = `Predeterminado: ${PROV[prov]?.nombre || prov}`;
  }
}

function abrirMenuNuevoChatConModelo(ev, cwdExplicito = null, refrescar = true) {
  ev?.preventDefault?.();
  ev?.stopPropagation?.();
  const disp = typeof provDisponibles === 'function' ? provDisponibles() : [];
  if (!disp.length) return tostada('Conecta al menos un proveedor en Ajustes › Proveedores');
  const provDef = PROV[pref('proveedor', 'claude')]?.disponible ? pref('proveedor', 'claude') : disp[0];
  const destinoCwd = cwdExplicito || carpetaParaNuevoChat();

  const items = [];
  for (let idx = 0; idx < disp.length; idx++) {
    const k = disp[idx];
    if (idx > 0) items.push('-');
    const q = typeof infoCuotaDisponible === 'function' ? infoCuotaDisponible(k) : null;
    const tagCuota = q && !q.sinTelemetria ? ` · ${q.librePct}%` : '';
    const marcaDef = k === provDef ? ' · predeterminado' : '';

    items.push({
      texto: `${PROV[k].nombre} · Auto${marcaDef}${tagCuota}`,
      icono: k === provDef ? 'estrellaLlena' : 'chat',
      accion: () => nuevoHilo(destinoCwd, { proveedor: k, modelo: pref(`modelo:${k}`, '') || '' }),
    });

    let modelos = [];
    if (k === 'claude') {
      const cat = Array.isArray(E.claudeModelos) && E.claudeModelos.length
        ? E.claudeModelos.filter((m) => !m.legado).slice(0, 4).map((m) => [m.id, m.nombre])
        : (MODELOS.claude || []).filter(([id]) => id).slice(0, 4);
      modelos = cat;
    } else if (k === 'codex') {
      modelos = (Array.isArray(E.codexModelos) && E.codexModelos.length
        ? E.codexModelos.map((m) => [m.model || m.id, m.displayName || m.model || m.id])
        : []);
    } else if (k === 'gemini') {
      modelos = (E.cuentaGemini?.harness === 'antigravity' && Array.isArray(E.geminiModelos) && E.geminiModelos.length)
        ? E.geminiModelos.slice(0, 4).map((m) => [m.id, m.nombre || m.id])
        : (MODELOS.gemini || []).filter(([id]) => id).slice(0, 3);
    }
    for (const [mId, mNom] of modelos) {
      if (!mId) continue;
      const corto = typeof nombreModeloChat === 'function' ? (nombreModeloChat(k, mId) || mNom) : mNom;
      items.push({
        texto: corto,
        icono: 'codoRama',
        accion: () => nuevoHilo(destinoCwd, { proveedor: k, modelo: mId }),
      });
    }
  }
  items.push('-');
  items.push({
    texto: 'Unirse a sala compartida (enlace PQ)…',
    icono: 'escudo',
    accion: () => typeof abrirModalUnirseSala === 'function' && abrirModalUnirseSala(),
  });
  for (const k of disp) {
    if (k === provDef) continue;
    items.push({
      texto: `Fijar ${PROV[k].nombre} como predeterminado`,
      icono: 'estrella',
      accion: () => {
        fijarPref('proveedor', k);
        actualizarInsigniaNuevoChat();
        if (E.vista.tipo === 'explorador' && typeof pintarExplorador === 'function') pintarExplorador();
        tostada(`Proveedor predeterminado: ${PROV[k].nombre}`, 2200);
      },
    });
  }

  const anchor = ev?.target?.closest?.('button, .tira, .item');
  const z = typeof zoomActual === 'function' ? zoomActual() : 1;
  if (anchor) {
    const r = anchor.getBoundingClientRect();
    abrirMenu(Math.max(8, r.left / z), (r.bottom + 5) / z, items);
  } else {
    abrirMenu((ev?.clientX || 120) / z, (ev?.clientY || 80) / z, items);
  }
  if (refrescar && disp.includes('codex')) {
    const menu = $('#menu');
    const accion = menu.onclick;
    void refrescarModelosCodex().then((cambio) => {
      if (cambio && menu.onclick === accion && !menu.classList.contains('oculto')) {
        const foco = menu.contains(document.activeElement) ? document.activeElement.textContent : null;
        abrirMenuNuevoChatConModelo(ev, destinoCwd, false);
        if (foco) [...menu.querySelectorAll('button')].find((b) => b.textContent === foco)?.focus();
      }
    });
  }
}

async function abrirChat(c, { diferir = false, cwdRestaurado } = {}) {
  const candidata = convDe(c.id);
  const registrada = candidata && (!c.chatId || !candidata.chatId || c.chatId === candidata.chatId) ? candidata : null;
  if (c.conv || (registrada && (registrada.sesiones?.[c.proveedor]?.id === c.id
    || (registrada.id === c.id && (!c.proveedor || registrada.activo === c.proveedor))))) {
    return abrirConversacion({ ...c, id: registrada?.id || c.id }, { diferir, cwdRestaurado });
  }
  const nativo = c.idProveedor === undefined ? c.id : c.idProveedor;
  const convId = c.idProveedor === undefined ? undefined : c.id;
  const chatId = await resolverChatId({ chatId: c.chatId, convId, nativo, proveedor: c.proveedor });
  const ya = chatId && pestanaConChatId(chatId);
  if (ya) return diferir ? undefined : mostrarHilo(ya.id);
  const x = crearHilo(cwdRestaurado || c.cwd, { ...c, chatId });
  recordarSesionNativaChat(x, nativo);
  recordarIdentidadDelHistorial(x, c.id);
  if (diferir) { x.porCargar = c; x.cargando = true; pintarMensajes(x); return; }
  mostrarHilo(x.id);
  await cargarHistorial(x, c);
}
async function cargarHistorial(x, c) {
  if (x._cargaHistorial) return x._cargaHistorial;
  const carga = typeof c?.cargar === 'function' ? c.cargar() : cargarHistorialNativo(x, c);
  x._cargaHistorial = carga;
  try {
    return await carga;
  } finally {
    x._cargaHistorial = null;
  }
}

async function cargarHistorialNativo(x, c) {
  x.porCargar = null;
  x.cargando = true;
  pintarMensajes(x);
  try {
    const delIndice = E.chatsPorId?.get(c.id);
    const compatible = delIndice && (delIndice.proveedor || 'claude') === (c.proveedor || x.proveedor || 'claude')
      && (!delIndice.chatId || delIndice.chatId === x.chatId);
    const arch = c.archivo || x.archivo || (compatible && delIndice.archivo) || '';
    if (arch && !x.archivo) x.archivo = arch;
    let msgs;
    if (c.proveedor === 'gemini') {
      msgs = await invoke('diario_leer', { id: c.id, max: 3000 }).catch(() => []);
    } else if (c.proveedor === 'codex') {
      msgs = await invoke('codex_transcripcion', { id: c.id });
    } else if (arch) {
      msgs = await invoke('transcripcion', { archivo: arch });
    } else if (c.id) {
      msgs = await invoke('transcripcion', { archivo: c.id }).catch(() => invoke('diario_leer', { id: c.id, max: 3000 }).catch(() => []));
    } else {
      msgs = [];
    }
    x.modeloChat = c.modelo || null;

    const mapaSub = (x.subagentes ||= new Map());
    for (const m of msgs || []) {
      if (m?.subagente && m.subagente.id && !mapaSub.has(m.subagente.id)) {
        const sb = m.subagente;
        const mensajesSub = (sb.mensajes || []).map((sm) => ({
          ...sm,
          prov: sm.prov || (sm.rol === 'asistente' ? c.proveedor : undefined),
          modelo: sm.modelo || sb.modelo || (sm.rol === 'asistente' ? c.modelo : undefined),
          historia: true,
        }));
        mapaSub.set(sb.id, {
          id: sb.id,
          descripcion: sb.descripcion || 'Subagente',
          clase: sb.clase || sb.modelo || 'subagente',
          modelo: sb.modelo || '',
          estado: sb.estado || 'completed',
          mensajes: mensajesSub,
          pasos: Number(sb.pasos || 0),
          inicio: Date.now(),
          fin: Date.now(),
          hidratado: true,
          resultado: typeof m.resultado === 'string' ? m.resultado : '',
          dom: null,
          texto: null,
        });
      }
      if (Array.isArray(m?.subpasos_crudos) && !m.subpasos?.length) {
        m.subpasos = m.subpasos_crudos.map((sp) => ({
          nombre: sp.nombre,
          resumen: typeof resumen === 'function' ? resumen(sp.nombre, sp.entrada) : '',
        }));
        delete m.subpasos_crudos;
      }
    }
    const msgsVisibles = (msgs || []).filter((m) => m?.rol !== 'subagente_hidratado');

    const vieneDeDiarioPropio = c.proveedor === 'gemini' || (c.proveedor !== 'codex' && !arch && !(msgs || []).some((m) => m?.subagente));
    incorporarHistorial(x, msgsVisibles.map((m, i) => ({
      ...m,

      ...(vieneDeDiarioPropio && !m.seq && !m.efimero && !msgsVisibles[0]?.efimero ? { seq: i + 1 } : {}),
      prov: m.prov || (m.rol === 'asistente' ? c.proveedor : undefined),
      modelo: m.modelo || (m.rol === 'asistente' ? c.modelo : undefined),
      historia: true,
      _enDiario: vieneDeDiarioPropio ? !m.efimero : Boolean(m._enDiario),
      resultado: typeof m.resultado === 'string' && m.resultado.length > 20000 ? m.resultado.slice(0, 20000) + '\n…(recortado)' : m.resultado,
    })));
    x.archivosTocados = new Set();
    for (const m of x.mensajes) {
      if (m.rol === 'herramienta' && ['Write', 'Edit', 'MultiEdit', 'NotebookEdit', 'write_file', 'edit_file'].includes(m.nombre)) {
        const rf = m.entrada?.file_path || m.entrada?.notebook_path || m.entrada?.Path;
        if (rf && typeof rf === 'string') x.archivosTocados.add(rf);
      }
    }
  } catch (e) { tostada(String(e)); }
  x.cargando = false;
  pintarCabeceraHilo(x);
  pintarMensajes(x);
  if (x.subagentes?.size && x.ui?.lateral?.classList && !x.ui.lateral.classList.contains('oculto') && typeof pintarSubagentes === 'function') {
    pintarSubagentes(x);
  }

  if (typeof pintarAvisoOrquestacion === 'function') pintarAvisoOrquestacion(x);
}

function svgMedidorContexto(pct) {
  const p = Math.max(0, Math.min(100, pct));
  const c = 2 * Math.PI * 5.4;
  const lleno = ((p / 100) * c).toFixed(2);
  return `<svg class="ctx-ring" width="15" height="15" viewBox="0 0 16 16" fill="none" aria-hidden="true"><circle cx="8" cy="8" r="5.4" stroke="currentColor" stroke-width="1.65" opacity=".22"/><circle cx="8" cy="8" r="5.4" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-dasharray="${lleno} ${c.toFixed(2)}" transform="rotate(-90 8 8)"/></svg>`;
}

function menuContextoHilo(x, e) {
  if (!x) return;
  if (typeof abrirPopoverSaludContexto === 'function') {
    return abrirPopoverSaludContexto(x, e);
  }
  const b = e?.target?.closest?.('button');
  const z = typeof zoomActual === 'function' ? zoomActual() : 1;
  const r = b ? b.getBoundingClientRect() : { left: 320, bottom: 52 };
  const k = (n) => (n >= 1000 ? `${Math.round(n / 1000)}k` : String(n || 0));
  const pct = x.contexto?.ventana > 0 ? Math.min(100, Math.round((x.contexto.usados / x.contexto.ventana) * 100)) : 0;
  const items = [
    {
      texto: `Compactar en esta sesión (nativo · ${pct ? `${pct}% · ${k(x.contexto?.usados)}` : nombreProv(x)})`,
      icono: 'compactar',
      accion: () => typeof compactarContextoNativo === 'function' && compactarContextoNativo(x),
    },
    {
      texto: 'Relevo limpio aquí (síntesis del LLM · 0% saturación)',
      icono: 'relevo',
      accion: () => typeof relevoLimpioPorLlm === 'function' && relevoLimpioPorLlm(x, { modo: 'mismo' }),
    },
    !x.esRama && !x.flujo && !x.efimero && {
      texto: 'Relevo limpio en nueva rama (para ascender después)',
      icono: 'rama',
      accion: () => typeof relevoLimpioPorLlm === 'function' && relevoLimpioPorLlm(x, { modo: 'rama' }),
    },
    '-',
    {
      texto: 'Opciones de sesión y servidores MCP…',
      icono: 'ajustes',
      accion: () => typeof alternarPopoverSesion === 'function' && alternarPopoverSesion(x),
    },
  ].filter(Boolean);
  abrirMenu(Math.max(8, (r.left - 130) / z), (r.bottom + 6) / z, items);
}

function pintarCabeceraHilo(x) {
  if (!x?.ui) return;
  const u = x.ui;
  const cwdVis = typeof cwdProyectoVisual === 'function' ? cwdProyectoVisual(x) : x.cwd;
  const colProy = colorProyecto(cwdVis);
  const enSplitChats = (E.visibles || []).length > 1;
  const mRaiz = typeof mainDeHilo === 'function' ? mainDeHilo(x) : x;
  const enSplitInterno = !enSplitChats
    && typeof panelesRamasEnPantalla === 'function'
    && panelesRamasEnPantalla(mRaiz).length > 1;
  const nRamas = (!x.esRama && typeof ramasDeMain === 'function') ? ramasDeMain(x).length : 0;

  u.titulo.textContent = x.esRama ? `#${x.ramaIndice} ${x.ramaNombre || x.titulo}` : x.titulo;
  u.ruta.textContent = x.esSalaHost
    ? `Sandbox aislado · ${corta(x.cwd)}`
    : x.esSalaInvitado
      ? `${x.salaOffline ? 'Histórico local' : 'Canal cifrado PQ'} · ${x.salaId || ''}`
      : corta(x.cwd);
  u.raiz?.style.setProperty('--p', colProy);
  u.proyecto.style.setProperty('--p', colProy);
  u.proyecto.textContent = nombreCarpeta(proyectoDe(cwdVis));

  u.proyecto.classList.toggle('oculto', !enSplitChats);

  let chips = '';

  if (!x.esRama && !x.flujo && !x.efimero && nRamas === 0) {
    chips += `<button class="h-chip" data-accion="h-rama-nueva" title="Crear un subagente o Sala Compartida en esta pestaña">${IC.rama}<span>Subagente</span></button>`;
  }

  if (x.contexto?.ventana > 0 || x.saludCtx) {
    const pct = x.contexto?.ventana > 0
      ? Math.min(100, Math.round((x.contexto.usados / x.contexto.ventana) * 100))
      : Math.round(x.saludCtx?.ventanaPct || 0);
    const score = x.saludCtx?.score != null ? Math.round(x.saludCtx.score) : null;
    const sem = x.saludCtx?.semaforo || (pct >= 88 ? 'critico' : pct >= 72 ? 'atencion' : 'optimo');
    const cls = sem === 'critico' ? ' critico salud-critico' : sem === 'atencion' ? ' alto salud-atencion' : ' salud-optimo';
    const k = (n) => (n >= 1000 ? `${Math.round(n / 1000)}k` : String(n));
    const etChip = x.contexto?.ventana > 0 ? `${pct}%` : `Contexto`;
    const titSalud = x.contexto?.ventana > 0
      ? `Salud de contexto: ${score ?? '—'}/100 · Ventana: ${k(x.contexto.usados)} / ${k(x.contexto.ventana)} tokens (${pct}%)${x.saludCtx?.staleReads ? ` · ${x.saludCtx.staleReads} archivo(s) desactualizado(s)` : ''} · clic para diagnóstico, relevo híbrido o cambio de proveedor`
      : `Salud de contexto: ${score ?? 98}/100 · clic para diagnóstico, relevo híbrido, Mapa AST o Memoria`;
    chips += `<button class="h-chip ctx-chip${cls}" data-accion="h-ctx" title="${esc(titSalud)}">${svgMedidorContexto(pct)}<span>${esc(etChip)}</span></button>`;
  } else if (!x.esSalaInvitado && !x.flujo && !x.efimero) {
    chips += `<button class="h-chip ctx-chip salud-optimo" data-accion="h-ctx" title="Salud de contexto, Relevo Híbrido, Mapa AST del repositorio y Memoria">${svgMedidorContexto(8)}<span>Contexto</span></button>`;
  }

  if (!x.esSalaHost && !x.esSalaInvitado && x.gitInfo?.esWorktree) {
    const ramaCorta = String(x.gitInfo.rama || 'worktree').replace(/^indeev\//, '');
    chips += `<button class="h-chip wt-chip" data-accion="h-worktree" title="Aislado en git worktree (${esc(x.gitInfo.rama || 'worktree')})">${IC.rama}<span>${esc(ramaCorta)}</span></button>`;
  }
  if (!x.esSalaHost && !x.esSalaInvitado && x.gitInfo?.esGit) {
    const nc = x.gitInfo.cambios || 0;
    chips += `<button class="h-chip git-chip${nc > 0 ? ' con-cambios' : ''}" data-accion="h-diff" title="Ver cambios Git del repositorio en el visor lateral (⌘⇧D)">${nc > 0 ? `Diff · ${nc}` : 'Diff'}</button>`;
  }

  if (typeof opcionDesacoplar === 'function' && opcionDesacoplar(x)) {
    chips += `<button type="button" class="icono mover-grupo" data-accion="h-mover" title="Mover a otra ventana" aria-label="Mover a otra ventana">${IC.abrir}</button>`;
  }
  u.acciones.innerHTML = chips +
    btn('subagente', 'Subagentes internos', 'h-sub', x.subagentes.size ? '' : 'oculto') +
    btn('puntos', 'Más opciones (Memoria, Terminal, Integraciones, Flujo…)', 'h-mas') +
    (enSplitChats
      ? btn('cerrar', 'Quitar chat de la vista dividida', 'h-quitar')
      : (enSplitInterno ? btn('cerrar', 'Quitar panel de la vista dividida (⌘⇧\\)', 'h-quitar-rama') : ''));
}

function liberarRecursosHilo(h) {
  if (h?.ventanaChat) acoplarChat(h, false);
  if (!h) return;
  h._roScroll?.disconnect?.();
  h._roScroll = null;
  cancelAnimationFrame(h.raf);
  h.raf = null;
  clearTimeout(h._tVolcadoVivo);
  clearTimeout(h._tVuelo);
  cancelarConsultasLocales(h, '(el chat solicitante fue cerrado)');
  cancelarConsultasDaemon(h);
  const motivoCierre = '(el chat consultado fue cerrado)';
  const pendientes = [];
  if (h.consultaActiva) {
    pendientes.push(h.consultaActiva);
    h.consultaActiva = null;
  }
  if (Array.isArray(h.consultas) && h.consultas.length) {
    for (const q of h.consultas) if (!pendientes.includes(q)) pendientes.push(q);
    h.consultas = [];
  }
  for (const q of pendientes) {
    try {
      if (typeof q.resolver === 'function') q.resolver(motivoCierre);
      else invoke('consulta_responder', { id: q.id, texto: motivoCierre }).catch(() => {});
      if (typeof registrarConsultaFlujo === 'function') registrarConsultaFlujo({ ...q, respuesta: motivoCierre });
    } catch (_) {}
  }
}

function desmontarHiloCerrado(h) {
  const hiloId = hiloIdDeMotor(h);
  h.ui?.raiz?.remove();
  if (E.hilos.get(h.id) !== h) return;
  volcarBorradorAhora(h, { recordar: false });
  E.hilos.delete(h.id);
  if (h.creadoPorRust) olvidarHiloEnNucleo(hiloId);
}

function encontrarCorteBloqueCerrado(texto) {
  return analizarBloquesStreaming(texto || '').corteCerrado;
}

function activarRutaConTeclado(e) {
  if (e.defaultPrevented || e.key !== 'Enter' || e.isComposing || e.repeat) return;
  const enlace = e.target.closest?.('a[data-ruta][role="link"]');
  if (!enlace) return;
  e.preventDefault();
  enlace.click();
}
document.addEventListener('keydown', activarRutaConTeclado);

function abrirEnlaceDeChat(e, carpeta = '') {
  const r = e.target.closest('[data-ruta]');
  if (r) {
    e.preventDefault();
    e.stopPropagation();
    const paneHilo = r.closest('.hilo-pane[data-hilo]');
    const cwdCtx = carpeta || (paneHilo && E.hilos.get(+paneHilo.dataset.hilo)?.cwd)
      || (typeof hiloActual === 'function' && hiloActual()?.cwd)
      || (typeof flujoDe === 'function' && typeof FL !== 'undefined' && flujoDe(FL?.sel)?.cwd)
      || '';
    return abrirVista(r.dataset.ruta, cwdCtx);
  }
  const a = e.target.closest('a[href]');
  if (!a) return;
  e.preventDefault();
  const href = a.getAttribute('href');
  if (href.startsWith('file://')) return abrirVista(href);
  llamar('abrir_url', { url: href });
}

function conectarEnlacesPanel(doc, x) {
  doc.addEventListener('keydown', activarRutaConTeclado);
  doc.addEventListener('click', e => {
    const pane = e.target.closest('.hilo-pane[data-hilo]');
    const h = pane && E.hilos.get(+pane.dataset.hilo);
    abrirEnlaceDeChat(e, h && mainDeHilo(h) === x ? h.cwd : x.cwd);
  }, true);
}

function prepararFormatoChat(el) {
  for (const a of el.querySelectorAll('a[data-ruta]')) {
    a.tabIndex = 0;
    a.setAttribute('role', 'link');
  }
  for (const bloque of el.querySelectorAll('pre, table')) bloque.classList.add('desplazable');
}

function cerrarMarkdown(el, texto) {
  const s = texto || '';
  const prefijo = el._prefijoFijo || '';
  const cola = el._corteFijo != null && s.startsWith(prefijo) && el.querySelector(':scope > .md-cola');
  if (cola) {
    const resto = s.slice(prefijo.length);
    if (resto !== cola._ultimoColaMd) {
      cola.innerHTML = md(resto, true);
      prepararFormatoChat(cola);
    }
    delete cola._prefCerca;
    delete cola._ultimoColaMd;
  } else if (s !== el._ultimoSimple) {
    el.innerHTML = md(s, true);
    prepararFormatoChat(el);
  }
  delete el._prefijoFijo;
  delete el._ultimoSimple;
  delete el._corteFijo;
}

function pintarMarkdownStreaming(el, texto) {
  if (!el) return;
  const s = texto || '';
  if (el._prefijoFijo && !s.startsWith(el._prefijoFijo)) {
    delete el._prefijoFijo;
    delete el._corteFijo;
    el.textContent = '';
  }
  if (!s || (s.length < 360 && !s.includes('```') && !s.includes('~~~') && !el._corteFijo)) {
    if (el._ultimoSimple === s) return;
    delete el._corteFijo;
    el._ultimoSimple = s;
    el.innerHTML = md(s, true);
    prepararFormatoChat(el);
    return;
  }
  delete el._ultimoSimple;
  let fijo = el.querySelector(':scope > .md-fijo');
  let cola = el.querySelector(':scope > .md-cola');
  if (!fijo || !cola) {
    el.innerHTML = '<div class="md-fijo"></div><div class="md-cola"></div>';
    fijo = el.firstElementChild;
    cola = el.lastElementChild;
    el._corteFijo = 0;
    delete el._prefijoFijo;
  }
  const prev = el._corteFijo || 0;
  const info = analizarBloquesStreaming(s.slice(prev));
  info.corteCerrado += prev;
  info.inicioCerca += prev;
  info.inicioCodigo += prev;
  if (info.codigoCerrado || info.corteCerrado > prev + 280) {
    const tramo = document.createElement('template');
    tramo.innerHTML = md(s.slice(prev, info.corteCerrado), true);
    prepararFormatoChat(tramo.content);
    fijo.appendChild(tramo.content);
    el._corteFijo = info.corteCerrado;
    el._prefijoFijo = s.slice(0, info.corteCerrado);
  }
  const corteActual = el._corteFijo || 0;
  if (info.enCerca && info.inicioCerca >= corteActual) {
    let preMd = cola.querySelector(':scope > .md-cola-pre');
    let codeVivo = cola.querySelector(':scope > pre.md-fenced-vivo > code');
    if (!preMd || !codeVivo) {
      cola.innerHTML = '<div class="md-cola-pre"></div><pre class="md-fenced-vivo desplazable"><code></code></pre>';
      preMd = cola.firstElementChild;
      codeVivo = cola.lastElementChild.firstElementChild;
      delete cola._prefCerca;
    }
    const antesCerca = s.slice(corteActual, info.inicioCerca);
    if (cola._prefCerca !== antesCerca) {
      preMd.innerHTML = antesCerca.trim() ? md(antesCerca, true) : '';
      prepararFormatoChat(preMd);
      cola._prefCerca = antesCerca;
    }
    const codAbierto = s.slice(info.inicioCodigo);
    const anterior = codeVivo._visible;
    if (anterior && codAbierto.startsWith(anterior) && codeVivo.firstChild) {
      if (codAbierto.length > anterior.length) codeVivo.firstChild.appendData(codAbierto.slice(anterior.length));
    } else if (anterior !== codAbierto) codeVivo.textContent = codAbierto;
    codeVivo._visible = codAbierto;
    delete cola._ultimoColaMd;
    return;
  }
  delete cola._prefCerca;
  const resto = s.slice(corteActual);
  if (cola._ultimoColaMd !== resto) {
    cola.innerHTML = md(resto, true);
    prepararFormatoChat(cola);
    cola._ultimoColaMd = resto;
  }
}

async function cerrarHilo(x, opciones = {}) {
  if (x?.esRama && typeof cerrarRamaEnTab === 'function') {
    return cerrarRamaEnTab(x.id, { desdeCabecera: !!opciones.desdeCabecera });
  }
  if (!x?.esRama && opciones.desdeCabecera && (E.visibles || []).length <= 1 && typeof panelesRamasEnPantalla === 'function' && panelesRamasEnPantalla(x).length > 1) {
    const resp = await dialogo({
      titulo: '¿Salir de vista dividida o cerrar toda la pestaña?',
      texto: `Esta pestaña tiene subagentes en pantalla dividida. Puedes volver a 1 solo panel o cerrar la pestaña completa «${x.titulo}».`,
      botones: [
        { texto: 'Cancelar', valor: null },
        { texto: 'Cerrar toda la pestaña', valor: 'cerrar', clase: 'peligro' },
        { texto: 'Salir de vista dividida', valor: 'unir', clase: 'primario' },
      ],
    });
    if (!resp.boton) return;
    if (resp.boton === 'unir') {
      if (typeof alternarDivisionRamas === 'function') alternarDivisionRamas(x, false);
      return;
    }
  }
  const ramasHijas = typeof ramasDeMain === 'function' ? ramasDeMain(x) : [];
  const algunaRamaOcupada = ramasHijas.some((r) => ocupado(r));
  const infoWt = x.gitInfo?.gestionado
    ? (await invoke('git_info', { cwd: x.cwd }).catch(() => x.gitInfo))
    : null;
  const compartido = infoWt?.gestionado && [...E.hilos.values()].some((o) => o.id !== x.id && o.cwd === x.cwd);
  let borrarWt = false;
  let forzarWt = false;

  if (infoWt?.gestionado && !compartido) {
    const cambios = infoWt.cambios || 0;
    const avisoTrabajando = ocupado(x) ? `${nombreProv(x)} sigue trabajando y se detendrá.\n\n` : '';
    const r = await dialogo({
      titulo: opciones.eliminarWorktree ? '¿Cerrar y eliminar worktree aislado?' : '¿Qué hacer con el worktree aislado?',
      texto: `${avisoTrabajando}Este chat corre en el worktree aislado «${infoWt.rama || nombreCarpeta(x.cwd)}» (${corta(x.cwd)})${cambios ? ` con ${cambios} archivo${cambios > 1 ? 's' : ''} sin confirmar` : ' (árbol limpio)'}.`,
      botones: [
        { texto: 'Cancelar', valor: null },
        { texto: cambios ? 'Eliminar descartando cambios' : 'Cerrar y eliminar worktree', valor: 'borrar', clase: cambios ? 'peligro' : (opciones.eliminarWorktree ? 'primario' : '') },
        ...(!opciones.eliminarWorktree ? [{ texto: 'Sólo cerrar pestaña', valor: 'conservar', clase: 'primario' }] : []),
      ],
    });
    if (!r.boton) return;
    borrarWt = r.boton === 'borrar';
    forzarWt = cambios > 0;
  } else if (x.estado === 'trabajando' || x.estado === 'arrancando' || algunaRamaOcupada) {
    const r = await dialogo({ titulo: '¿Cerrar el chat?', texto: `${algunaRamaOcupada && !(x.estado === 'trabajando' || x.estado === 'arrancando') ? 'Una rama anidada' : nombreProv(x)} está trabajando; se detendrá.`, botones: [{ texto: 'Cancelar', valor: null }, { texto: 'Cerrar', valor: 1, clase: 'peligro' }] });
    if (!r.boton) return;
  }
  try {
    await confirmarDiariosAlCerrar([x, ...ramasHijas]);
  } catch (e) {
    tostada(e.message, 6000);
    return;
  }
  const tieneHistorial = (x.mensajes || []).some((msg) => !msg.efimero) || !!(x.conv || x.sessionId);
  const fichaChatReabrir = (!borrarWt && !x.efimero && !x.flujo && tieneHistorial && typeof chatDeHilo === 'function')
    ? { ...chatDeHilo(x), chatId: x.chatId }
    : null;
  for (const r of ramasHijas) {
    if (typeof notificarFinTurnoRama === 'function') {
      notificarFinTurnoRama(r, '[Cancelado] La pestaña fue cerrada.');
    }
    if (r.esSalaHost && r.salaId) {
      invoke('sala_host_apagar', { salaId: r.salaId, eliminar: false }).catch(() => {});
    }
    if (r.esSalaInvitado && r.salaId) {
      if (typeof detenerSyncSalaInvitado === 'function') detenerSyncSalaInvitado(r);
      invoke('sala_invitado_desconectar', { salaId: r.salaId }).catch(() => {});
    }
    liberarRecursosHilo(r);
    r.cerradas.add(r.gen);
    if (r.estado !== 'inactivo') await invoke('hilo_cerrar', { hilo: hiloIdDeMotor(r), conservarTerminales: false }).catch(() => {});
    if (typeof cerrarTerminalesDeHilo === 'function') await cerrarTerminalesDeHilo(hiloIdDeMotor(r));
    desmontarHiloCerrado(r);
  }
  liberarRecursosHilo(x);
  x.cerradas.add(x.gen);
  if (x.estado !== 'inactivo') await invoke('hilo_cerrar', { hilo: hiloIdDeMotor(x), conservarTerminales: false }).catch(() => {});
  if (typeof cerrarTerminalesDeHilo === 'function') await cerrarTerminalesDeHilo(hiloIdDeMotor(x));
  if (borrarWt) {
    try {
      await invoke('worktree_eliminar', { cwd: x.cwd, forzar: forzarWt });

      if (typeof flujos === 'function') {
        for (const f of flujos()) {
          let toco = false;
          for (const n of f.nodos || []) if (n._wtCwd === x.cwd) { delete n._wtCwd; toco = true; }
          if (toco) guardarFlujo(f);
        }
      }
      tostada('Worktree aislado eliminado', 2600);
    } catch (e) {
      tostada(String(e), 5000);
    }
  }
  const eraMinimizado = !!x.minimizado;
  const idsBarra = [...E.hilos.values()]
    .filter((h) =>
      !h.minimizado
      && !(typeof esHiloInternoDeFlujo === 'function' && esHiloInternoDeFlujo(h))
      && !(typeof esHiloRama === 'function' && esHiloRama(h))
    )
    .map((h) => h.id);
  const i = idsBarra.indexOf(x.id);
  desmontarHiloCerrado(x);
  E.visibles = (E.visibles || []).filter((id) => id !== x.id);
  if (E.activo === x.id) {
    const sig = E.visibles[0] ?? idsBarra[i + 1] ?? idsBarra[i - 1];
    E.activo = sig !== undefined && sig !== x.id ? sig : null;
  }
  if (!eraMinimizado && E.vista.tipo === 'hilos') {
    if (E.activo != null) mostrarHilo(E.activo);
    else irA('explorador');
  } else {
    pintarLateral();
  }
  pintarTiras();
  recordarPestanas(true);
  await recargarChats({ soloLocal: true }).catch(() => {});
  recargarChats();
  if (fichaChatReabrir?.id) {
    if (typeof registrarCierreReciente === 'function') {
      registrarCierreReciente({ tipo: 'chat', chat: fichaChatReabrir });
    }
    tostada(`Pestaña «${(x.titulo || 'Chat').slice(0, 38)}» cerrada`, 5500, {
      texto: 'Deshacer',
      fn: () => typeof abrirChat === 'function' && abrirChat(fichaChatReabrir),
    });
  }
}

const enVista = (x) => !!x.ui;

const VENTANA = 150, TANDA = 200;
function pintarMensajes(x) {
  const cont = x.ui.mensajes;
  cont.innerHTML = '<div class="carril"></div>';
  x.dom = cont.firstChild;
  if (typeof conectarObservadorScroll === 'function') conectarObservadorScroll(x);
  x.texto = null;
  x._planActual = null;
  for (const m of x.mensajes) delete m._grupo;
  x.desde = Math.max(0, x.mensajes.length - VENTANA);
  if (paginaVigente(x)?.filas.length) x.desde = 0;
  if (x.desde > 0 || quedanAnteriores(x)) x.dom.appendChild(botonAnteriores(x));
  if (paginaVigente(x)?.filas.length) pintarListaMensajes(x, x._paginaDiario.filas, x.dom);
  pintarListaMensajes(x, x.mensajes.slice(x.desde), x.dom, { recordarUltimoGrupo: true });
  if (x.cargando && !x.mensajes.length) x.dom.innerHTML = '<div class="vacio cargando"><b>Cargando el historial…</b></div>';
  else if (!x.mensajes.length) {
    const nomUsr = (pref('perfil', {})?.nombre || '').trim();
    const favs = [...new Set(pref('favCarpetas', []).filter(Boolean))].slice(0, 4);
    const proyAct = proyectoDe(x.cwd);
    const chipsFav = favs.length > 1
      ? `<div class="inicio-favs">${favs.map((r) => `<button type="button" class="inicio-fav-pill${proyectoDe(r) === proyAct ? ' on' : ''}" data-cambiar-cwd-hilo="${esc(r)}"><span class="pdot" style="--p:${colorProyecto(r)}"></span>${esc(nombreCarpeta(r))}</button>`).join('')}</div>`
      : '';
    x.dom.innerHTML = `<div class="vacio inicio-sereno">
      <div class="is-cab"><span class="pdot grande" style="--p:${colorProyecto(x.cwd)}"></span></div>
      <b class="is-tit">${nomUsr ? `Listo, ${esc(nomUsr)}` : esc(nombreCarpeta(proyAct))}</b>
      <span class="is-sub">${esc(nombreProv(x))} activo en <code>${esc(corta(x.cwd))}</code></span>
      ${x.gitInfo?.esWorktree ? `<span class="chip wt-badge">${IC.rama} Worktree aislado · ${esc(x.gitInfo.rama || 'rama propia')}</span>` : ''}
      ${x.flujo ? `<span class="chip acento">Flujo · ${esc(x.flujo.rol)}</span>` : ''}
      ${chipsFav}
      <span class="atajos">@ archivos · / comandos · ⌘V imágenes · ⌘⇧D git diff</span>
    </div>`;
    x.dom.querySelectorAll('[data-cambiar-cwd-hilo]').forEach((b) => {
      b.onclick = () => {
        if (ocupado(x) || x.sessionId) return nuevoHilo(b.dataset.cambiarCwdHilo);
        x.cwd = b.dataset.cambiarCwdHilo;
        pintarCabeceraHilo(x);
        pintarMensajes(x);
        pintarTiras();
      };
    });
  }
  abajo(x, true);
}

function repintarFluidez(x) {
  if (!x.dom || x.porCargar || x.cargando || !x.mensajes.length) return;
  const cont = x.ui.mensajes;
  const scroll = cont.scrollTop;
  const frag = document.createDocumentFragment();
  for (const m of x.mensajes.slice(x.desde)) delete m._grupo;
  if (x.desde > 0 || quedanAnteriores(x)) frag.appendChild(botonAnteriores(x));
  if (paginaVigente(x)?.filas.length) pintarListaMensajes(x, x._paginaDiario.filas, frag, { cambioFluidez: true });
  pintarListaMensajes(x, x.mensajes.slice(x.desde), frag, { recordarUltimoGrupo: true, cambioFluidez: true });
  x.dom.replaceChildren(frag);
  if (x.pegado) abajo(x, true);
  else if (cont.offsetParent) cont.scrollTop = scroll;
}

function paginaVigente(x) {
  const p = x._paginaDiario;
  return p && p.id === x.conv && p.chat === x.chatId ? p : null;
}

function faltanEnDiario(x) {
  const p = paginaVigente(x);
  return p ? p.total - p.filas.length : 0;
}

function quedanAnteriores(x) {
  return faltanEnDiario(x) > 0 || paginaVigente(x)?.compatible;
}

function botonAnteriores(x, disponibles = x.desde) {
  const b = document.createElement('button');
  b.className = 'ver-anteriores';
  const total = disponibles + faltanEnDiario(x);
  b.textContent = paginaVigente(x)?.compatible ? 'Ver mensajes anteriores' : 'Ver ' + Math.min(TANDA, disponibles || total) + ' de ' + total + ' mensajes anteriores';
  b.onclick = async () => {
    if (b.getAttribute('aria-busy') === 'true') return;
    const desde = Math.max(0, x.desde - TANDA);
    let filas = x.mensajes.slice(desde, x.desde);
    if (!x.desde) {
      const p = paginaVigente(x);
      if (!p) return;
      const fin = faltanEnDiario(x);
      const limite = Math.min(TANDA, fin);
      const inicio = fin - limite + 1;
      const vigente = () => b.isConnected && E.hilos.get(x.id) === x && p === paginaVigente(x) && fin === faltanEnDiario(x);
      if (p.renovar && (x._turnoAlojado || x.mensajes.some(m => !m.historia || !m._enDiario))) {
        b.textContent = 'Consultar mensajes anteriores al terminar el turno';
        tostada('Se conservó el turno actual. Al terminar, reabre el chat para ver el historial anterior.', 6000);
        return;
      }
      b.setAttribute('aria-busy', 'true');
      b.textContent = 'Cargando mensajes anteriores…';
      try {
        if (p.renovar) {
          const lectura = x._lecturaDiario;
          const max = 3000 + p.filas.length + TANDA;
          const ls = await invoke('diario_leer', { id: p.id, chatIdLectura: p.chat, max });
          if (!vigente()) return;
          if (lectura !== x._lecturaDiario || x.cargando || !Array.isArray(ls) || !ls.length || ls.at(-1)?.colaIncompleta ||
              x._turnoAlojado || x.mensajes.some(m => !m.historia || !m._enDiario)) throw new Error();

          const aviso = ls[0]?.efimero && !ls[0].mal && ls[0].seq == null && ls.length === max + 1 &&
            (ls[0].corteLectura || ls[0].rol === 'sistema') ? ls[0] : null;
          const datos = aviso ? ls.slice(1) : ls;
          if (!datos.length || datos.some(m => m.efimero || !Number.isSafeInteger(m.seq))) throw new Error();
          const llenas = datos.map(m => ({...m, historia:true, _enDiario:true}));
          const extra = Math.max(0, llenas.length - 3000);
          const separadas = llenas.splice(0, extra).map(m => ({...m, _paginaAnterior:true}));
          if (aviso?.corteLectura) llenas.unshift({...aviso, anteriores: aviso.anteriores + extra});
          const nuevo = { conv: x.conv, chatId: x.chatId, mensajes: [] };
          incorporarHistorial(nuevo, llenas);
          if (aviso?.corteLectura && !nuevo._paginaDiario) throw new Error();
          if (extra && !aviso?.corteLectura) {
            nuevo._paginaDiario = { id:p.id, chat:p.chat, total:extra, ultimo:llenas.at(-1).seq,
              compatible:!!aviso, renovar:!!aviso };
          }
          if (nuevo._paginaDiario) nuevo._paginaDiario.filas = separadas;
          const cont = x.ui.mensajes, alto = cont.scrollHeight, scroll = cont.scrollTop;
          const enfocado = document.activeElement === b;
          x.mensajes = nuevo.mensajes;
          x.historial = nuevo.historial;
          x._paginaDiario = nuevo._paginaDiario;
          x.ultimoSeq = nuevo.ultimoSeq;
          x.desde = 0;
          repintarFluidez(x);
          if (enfocado) (x.dom.querySelector('.ver-anteriores') || cont).focus({preventScroll:true});
          cont.scrollTop = scroll + cont.scrollHeight - alto;
          return;
        }
        const r = await invoke('diario_consultar', {
          id: p.id, chatIdLectura: p.chat, corte: p.corte, desde: inicio, limite, buscar: null,
        });
        if (!vigente()) return;
        if (r?.corte !== p.corte || r.id !== p.id || r.mensajes?.length !== limite ||
            r.mensajes[0]?.seq !== inicio || r.mensajes.at(-1)?.seq !== fin) throw new Error();
        filas = r.mensajes.map(m => ({ ...m, prov: m.prov || x.proveedor, historia: true, _enDiario: true, _paginaAnterior: true }));
        p.filas = filas.concat(p.filas);
      } catch {
        if (vigente()) {
          p.renovar = true;
          b.removeAttribute('aria-busy');
          b.textContent = 'Reintentar la lectura de mensajes anteriores';
          tostada('Se conservó la conversación. Reintenta para actualizar el historial.', 5000);
        }
        return;
      }
    }
    const cont = x.ui.mensajes, alto = cont.scrollHeight;
    const frag = document.createDocumentFragment();
    const siguiente = desde > 0 || quedanAnteriores(x) ? botonAnteriores(x, desde) : null;
    if (siguiente) frag.appendChild(siguiente);
    pintarListaMensajes(x, filas, frag);
    x.desde = desde;
    const enfocado = document.activeElement === b;
    b.replaceWith(frag);
    if (enfocado) (siguiente || cont).focus({ preventScroll: true });
    cont.scrollTop += cont.scrollHeight - alto;
  };
  return b;
}

const HERR_PLAN = new Set(['TodoWrite', 'update_steps', 'Run update_steps', 'update_plan']);
const esHerramientaPlan = (m) => m?.rol === 'herramienta' && HERR_PLAN.has(m.nombre);
const continuaRachaExploracion = (m) => ['pensando', 'plan', 'razonamiento'].includes(m.rol) || esHerramientaPlan(m);

function pasosDeEntradaPlan(e) {
  if (!e || typeof e !== 'object') return [];
  const crudos = Array.isArray(e.steps) ? e.steps : Array.isArray(e.todos) ? e.todos : Array.isArray(e.plan) ? e.plan : [];
  return crudos.map((p) => {
    const titulo = String(p?.title || p?.content || p?.step || p?.titulo || '').trim();
    if (!titulo) return null;
    const st = String(p?.status || p?.estado || 'pending');
    const estado = /^(completed|done)$/i.test(st) ? 'done'
      : /^(in_progress|inprogress|running)$/i.test(st) ? 'in_progress'
      : /^(failed|error)$/i.test(st) ? 'failed'
      : /^(skipped|cancelled)$/i.test(st) ? 'skipped' : 'pending';
    return { titulo, estado };
  }).filter(Boolean);
}

const HERR_EXPLORACION = new Set([
  'Read', 'Grep', 'Glob', 'WebSearch', 'WebFetch', 'ToolSearch',
  'ListMcpResourcesTool', 'ReadMcpResourceTool', 'read_file', 'search_web',
  'list_resources', 'read_resource',
  'mcp__gestor__estado', 'mcp__gestor__proyectos', 'mcp__gestor__roles',
  'mcp__gestor__ver_flujo', 'mcp__gestor__historial',
]);
const CMD_ACCION = /\b(cargo\s+(?:build|test|check|run|tauri|clippy)|npm\s+(?:run|test|i|install|ci)|pnpm\s+(?:run|test|i|add)|yarn\s+(?:build|test|add)|pytest|jest|vitest|playwright|tsc\b|node\s+(?:--check|-e\b)|git\s+(?:commit|push|pull|merge|rebase|checkout|reset|stash|apply|cherry-pick)|rm\s+-|mv\s+|cp\s+-R|mkdir\s+|touch\s+|sed\s+-i|perl\s+-pi|pkill\b|killall\b|osascript\b|hdiutil\b|open\s+)/i;
const CMD_INSPECCION = /^\s*(?:cd\s+[^;&|]+\s*&&\s*)?(?:for\s+\w+\s+in\b|ls|rg|grep|egrep|fgrep|find|fd|cat|head|tail|sed\s+-n|awk|wc|pwd|which|whereis|type|file|stat|du|df|echo|printf|strings|nm|otool|agy\s+(?:models|agents|usage|--help|acp\s+--help)|claude\s+--help|codex\s+--help|git\s+(?:status|log|diff|show|branch|rev-parse|remote)|curl\s+-[A-Za-z]*s|python3?\s+-c)\b/i;

function esHerramientaExploracion(m) {
  if (!m || m.rol !== 'herramienta' || m.error || esHerramientaPlan(m)) return false;
  if (m.imagenes?.length || m.detalle?.structuredPatch?.length) return false;
  if (HERR_EXPLORACION.has(m.nombre)) return true;
  if (m.nombre === 'Bash' || m.nombre === 'run_command') {
    const cmd = String(m.entrada?.command || m.entrada?.CommandLine || m.vistaParcial || '').trim();
    if (!cmd) return !!m.entrada?.__preparando;
    if (CMD_ACCION.test(cmd)) return false;
    return CMD_INSPECCION.test(cmd);
  }
  return false;
}

function clasificarExploracion(m) {
  if (m.nombre === 'Read' || m.nombre === 'read_file') return 'lectura';
  if (['Grep', 'Glob', 'WebSearch', 'WebFetch', 'search_web'].includes(m.nombre)) return 'busqueda';
  return 'consulta';
}

function etiquetaCortaExploracion(m) {
  const e = m.entrada || {};
  const parcial = vistaParcialHerramienta(m);
  const ruta = e.file_path || e.notebook_path || e.Path || (pareceRuta(parcial) ? parcial : '');
  if (ruta) return String(ruta).split('/').filter(Boolean).pop() || corta(String(ruta));
  if (m.nombre === 'Grep' || m.nombre === 'Glob') return e.pattern ? `«${String(e.pattern).slice(0, 26)}»` : m.nombre;
  if (m.nombre === 'WebSearch' || m.nombre === 'search_web') return e.query ? `«${String(e.query).slice(0, 26)}»` : 'web';
  const cmd = String(e.command || e.CommandLine || parcial).trim();
  if (cmd) return cmd.split(/\s+/).slice(0, 2).join(' ').slice(0, 28);
  return m.nombre;
}

function actualizarCabeceraGrupo(g, soloTiempo = false) {
  if (!g?.raiz) return;
  const corriendo = g.items.some((m) => m.resultado == null);
  if (soloTiempo) {
    const tEl = g.raiz.querySelector('.gh-t');
    if (tEl) {
      const ini = g.items.find((m) => m.inicio)?.inicio;
      tEl.textContent = corriendo && ini ? formatoSegundosVivo(Date.now() - ini) : '';
    }
    pintarSalidaGrupo(g);
    return;
  }
  let lecturas = 0, busquedas = 0, consultas = 0;
  const muestras = [];
  for (const m of g.items) {
    const cl = clasificarExploracion(m);
    if (cl === 'lectura') lecturas++; else if (cl === 'busqueda') busquedas++; else consultas++;
    const et = etiquetaCortaExploracion(m);
    if (et && !muestras.includes(et)) muestras.push(et);
  }
  const partes = [];
  if (lecturas) partes.push(`${lecturas} archivo${lecturas > 1 ? 's' : ''}`);
  if (busquedas) partes.push(`${busquedas} búsqueda${busquedas > 1 ? 's' : ''}`);
  if (consultas) partes.push(`${consultas} consulta${consultas > 1 ? 's' : ''}`);
  const conteo = partes.join(' · ') || `${g.items.length} pasos`;

  const activa = [...g.items].reverse().find((m) => m.resultado == null) || g.items[g.items.length - 1];
  const detalle = corriendo && activa
    ? `${clasificarExploracion(activa) === 'lectura' ? 'leyendo' : 'consultando'} ${etiquetaCortaExploracion(activa)}`
    : muestras.slice(0, 4).join(', ') + (muestras.length > 4 ? ` +${muestras.length - 4}` : '');
  const ini = g.items.find((m) => m.inicio)?.inicio;
  const seg = corriendo && ini ? formatoSegundosVivo(Date.now() - ini) : '';

  g.raiz.classList.toggle('corre', corriendo);
  g.raiz.classList.toggle('ok', !corriendo);
  g.cab.innerHTML = `<span class="luz"></span><span class="nom">${corriendo ? 'Explorando' : 'Exploró'}</span><span class="gh-conteo">${esc(conteo)}</span>${detalle ? `<span class="res">${esc(detalle)}</span>` : '<span class="res"></span>'}<span class="gh-t">${esc(seg)}</span><span class="gh-chev">${IC.flecha}</span>`;
  pintarSalidaGrupo(g);
}

function pintarSalidaGrupo(g) {
  const activa = fluidezDe() === 'fluido' && !g.raiz.classList.contains('abierta')
    ? g.items.findLast((m) => m.resultado == null && m.salidaViva)
    : null;
  const salida = activa ? resumenSusurro(activa.salidaViva, 2) : '';
  if (g.vivo.textContent !== salida) {
    g.vivo.textContent = salida;
    g.vivo.classList.toggle('oculto', !salida);
  }
}

function crearGrupoExploracion() {
  const raiz = document.createElement('div');
  raiz.className = 'grupo-herr';
  const cab = document.createElement('div');
  cab.className = 'cab';
  const vivo = document.createElement('div');
  vivo.className = 'herr-vivo oculto';
  const lista = document.createElement('div');
  lista.className = 'grupo-herr-lista';
  const g = { raiz, cab, lista, vivo, items: [] };
  cab.onclick = () => {
    raiz.classList.toggle('abierta');
    pintarSalidaGrupo(g);
  };
  raiz.append(cab, vivo, lista);
  return g;
}

function insertarNodoEnRacha(contenedor, m, d, anterior) {
  if (fluidezDe() === 'detallado' || !esHerramientaExploracion(m) || !esHerramientaExploracion(anterior)) {
    contenedor.appendChild(d);
    return;
  }
  let g = anterior._grupo;
  if (g?.raiz.parentNode !== contenedor) {
    if (anterior.el?.parentNode !== contenedor) {
      contenedor.appendChild(d);
      return;
    }
    g = crearGrupoExploracion();
    anterior.el.replaceWith(g.raiz);
    anterior._grupo = g;
    g.items.push(anterior);
    g.lista.appendChild(anterior.el);
  }
  m._grupo = g;
  g.items.push(m);
  g.lista.appendChild(d);
  actualizarCabeceraGrupo(g);
}

function sacarDeGrupo(_x, m) {
  const g = m?._grupo;
  if (!g) return;
  delete m._grupo;
  const idx = g.items.indexOf(m);
  if (idx >= 0) g.items.splice(idx, 1);
  if (g.raiz.parentElement && m.el) g.raiz.after(m.el);
  if (g.items.length === 1) {
    const restante = g.items[0];
    delete restante._grupo;
    if (restante.el) g.raiz.replaceWith(restante.el);
  } else if (!g.items.length) {
    g.raiz.remove();
  } else {
    actualizarCabeceraGrupo(g);
  }
}

function pintarListaMensajes(x, lista, contenedor, { recordarUltimoGrupo = false, cambioFluidez = false } = {}) {
  const renderizar = (m) => cambioFluidez ? nodoConFluidez(x, m) : nodo(x, m);
  let anterior = null;
  let planTurno = null;
  for (const m of lista) {
    if (esHerramientaPlan(m)) {
      const pasos = pasosDeEntradaPlan(m.entrada);
      if (pasos.length) {
        if (!planTurno) {
          planTurno = { rol: 'plan', efimero: true, prov: m.prov || x.proveedor, pasos };
          contenedor.appendChild(nodo(x, planTurno));
        } else {
          planTurno.pasos = pasos;
          pintarNodoPlan(planTurno);
        }
      }
      continue;
    }
    if (m.rol === 'usuario') planTurno = null;
    if (m.rol === 'plan') planTurno = m;
    insertarNodoEnRacha(contenedor, m, renderizar(m), anterior);
    if (!continuaRachaExploracion(m)) anterior = m;
  }
  if (recordarUltimoGrupo) x._planActual = planTurno;
}

function pintarNodoPlan(m) {
  const d = m?.el;
  if (!d) return;
  d.classList.toggle('oculto', fluidezDe() === 'compacto');
  const pasos = m.pasos || [];
  const hechos = pasos.filter((p) => p.estado === 'done').length;
  const activo = pasos.find((p) => p.estado === 'in_progress') || pasos.find((p) => p.estado === 'pending') || pasos[pasos.length - 1];
  const todoListo = pasos.length > 0 && hechos === pasos.length;
  d.classList.toggle('completo', todoListo);
  const iconoDe = (e) => (e === 'done' ? IC.check : e === 'in_progress' ? IC.pasoActivo : e === 'failed' ? IC.cerrar : e === 'skipped' ? '–' : IC.pasoPend);
  d.innerHTML = `<div class="plan-cab">
      <span class="plan-ind ${todoListo ? 'ok' : 'vivo'}">${todoListo ? IC.check : IC.pasoActivo}</span>
      <span class="plan-tit">Progreso · ${hechos}/${pasos.length}</span>
      <span class="plan-act">${activo ? esc(activo.titulo) : ''}</span>
      <span class="gh-chev">${IC.flecha}</span>
    </div>
    <div class="plan-pasos">${pasos.map((p) => `<div class="plan-paso ${esc(p.estado)}"><span class="p-ic">${iconoDe(p.estado)}</span><span>${esc(p.titulo)}</span></div>`).join('')}</div>`;
  d.querySelector('.plan-cab').onclick = () => { m.cerrado = !m.cerrado; d.classList.toggle('cerrado', !!m.cerrado); };
}

function actualizarPlanHilo(x, pasos) {
  if (!Array.isArray(pasos) || !pasos.length) return;
  if (x._planActual && x._planActual.el?.isConnected) {
    x._planActual.pasos = pasos;
    pintarNodoPlan(x._planActual);
    return;
  }
  const m = { rol: 'plan', efimero: true, prov: x.proveedor, pasos };
  x._planActual = m;
  agregar(x, m);
}

const fluidezDe = () => pref('fluidezChat', 'detallado');

function elegirGuino(provClave, previo) {
  const pk = PROV[provClave] ? provClave : 'claude';
  const base = PROV[pk]?.guinos || ['Pensando'];
  const lista = pk === 'gemini' && PROV.gemini.nombre === 'Gemini'
    ? base.map((w) => (w === 'Antigravitando' ? 'Geminizando' : w))
    : base;
  if (lista.length <= 1) return lista[0] || 'Pensando';
  let cand = lista[Math.floor(Math.random() * lista.length)];
  for (let k = 0; k < 5 && cand === previo; k++) cand = lista[Math.floor(Math.random() * lista.length)];
  return cand;
}

function formatoSegundosVivo(ms) {
  if (!ms || ms < 1000) return '';
  const s = Math.floor(ms / 1000);
  return s < 60 ? `${s}s` : `${Math.floor(s / 60)}m ${String(s % 60).padStart(2, '0')}s`;
}

const formatoBytesCorto = (b) => (!b ? '' : b < 1024 ? `${b} B` : `${(b / 1024).toFixed(1)} KB`);

function resumenSusurro(txt, maxLineas = 2) {
  if (!txt) return '';
  const lineas = String(txt)
    .replace(/```[\w-]*/g, '')
    .replace(/\*\*([^*]+)\*\*/g, '$1')
    .replace(/^#{1,4}\s+/gm, '')
    .split('\n')
    .map((l) => l.trim())
    .filter(Boolean);
  if (!lineas.length) return '';
  const cola = lineas.slice(-maxLineas).map((l) => (l.length > 220 ? '…' + l.slice(-215) : l));
  return cola.join('\n');
}

function htmlInteriorAutor(x, m) {
  const pClave = typeof claveProvMensaje === 'function' ? claveProvMensaje(m.prov, x.proveedor) : (m.prov || x.proveedor);
  const pNom = PROV[pClave]?.nombre || m.prov || nombreProv(x);
  const mId = m.modelo || (!m.historia && pClave === x.proveedor && typeof modeloActivoId === 'function'
    ? modeloActivoId(x)
    : ((x.conv && typeof convDe === 'function' && convDe(x.conv)?.modelos?.[pClave]) || x.modeloChat || ''));
  const mCorto = typeof nombreModeloChat === 'function' ? nombreModeloChat(pClave, mId) : '';
  const mLargo = typeof nombreModelo === 'function' ? nombreModelo(pClave, mId) : '';
  const titulo = mLargo && mLargo !== mCorto ? `${pNom} · ${mLargo}` : (mCorto ? `${pNom} - ${mCorto}` : pNom);
  return {
    pClave,
    titulo,
    html: `${typeof badgeProv === 'function' ? badgeProv(pClave, 'mini autor-logo') : `<span class="luz" style="background:${PROV[pClave]?.color || 'var(--acento)'}"></span>`}<span class="autor-prov">${esc(pNom)}</span>${mCorto ? `<span class="autor-sep"> - </span><span class="autor-modelo">${esc(mCorto)}</span>` : ''}`,
  };
}

function actualizarAutoresHilo(x) {
  if (!x) return;
  const act = typeof modeloActivoId === 'function' ? modeloActivoId(x) : '';
  for (const m of x.mensajes || []) {
    if (m.rol !== 'asistente') continue;
    if (!m.historia && !m.modelo && act && (m.prov || x.proveedor) === x.proveedor) m.modelo = act;
    if (m.elAutor) {
      const a = htmlInteriorAutor(x, m);
      m.elAutor.title = a.titulo;
      m.elAutor.innerHTML = a.html;
    }
  }
}

function pintarNodoPensando(m, actualizarSusurro = false) {
  const d = m?.el;
  if (!d) return;
  const pk = m.prov || 'claude';
  const gEl = d.querySelector('.pensando-glifo');
  const vEl = d.querySelector('.pensando-verbo');
  const mEl = d.querySelector('.pensando-meta');
  const sEl = d.querySelector('.pensando-susurro');
  if (gEl && gEl.dataset.provIc !== pk) {
    gEl.dataset.provIc = pk;
    gEl.innerHTML = typeof logoProv === 'function' ? logoProv(pk) : IC.pensando;
  }
  const verbo = m.compactandoDesde ? 'Compactando contexto' : m.verbo;
  if (vEl && vEl.dataset.verbo !== verbo) {
    const anterior = vEl.dataset.verbo;
    vEl.dataset.verbo = verbo;
    d.classList.toggle('compactando', !!m.compactandoDesde);
    if (m.compactandoDesde) vEl.setAttribute('role', 'status');
    else vEl.removeAttribute('role');
    vEl.textContent = `${verbo}…`;
    if (anterior) {
      const alt = !vEl.classList.contains('cambio-b');
      vEl.classList.toggle('cambio', !alt);
      vEl.classList.toggle('cambio-b', alt);
    }
  }
  if (mEl) {
    const partes = [];
    const seg = formatoSegundosVivo(Date.now() - (m.compactandoDesde || m.inicio || Date.now()));
    if (seg) partes.push(seg);
    const tok = m.tokens || m.tokensEst || 0;
    if (!m.compactandoDesde && tok > 0) partes.push(`~${tok.toLocaleString('es-MX')} tok`);
    mEl.textContent = partes.join(' · ');
  }
  if (sEl && actualizarSusurro) {
    const modo = fluidezDe();
    const vista = modo === 'compacto' ? '' : resumenSusurro(m.pensamiento, m.ampliado ? 10 : 2);
    sEl.classList.toggle('oculto', !vista);
    if (vista) sEl.textContent = vista;
  }
}

const nodosMensaje = new WeakMap();

function nodo(x, m) {
  const d = crearNodoMensaje(x, m);
  nodosMensaje.set(m, d);
  return d;
}

function nodoConFluidez(x, m) {
  const d = nodosMensaje.get(m);
  if (!d) return nodo(x, m);
  if (m.rol === 'pensando') pintarNodoPensando(m, true);
  if (m.rol === 'plan') d.classList.toggle('oculto', fluidezDe() === 'compacto');
  if (m.rol === 'razonamiento') d.classList.toggle('oculto', fluidezDe() !== 'detallado');
  if (m.rol === 'herramienta') {
    pintarProgresoHerramienta(m);
    d.querySelector('.subpasos')?.classList.toggle('oculto', fluidezDe() === 'compacto');
  }
  return d;
}

function crearNodoMensaje(x, m) {
  const d = document.createElement('div');
  if (m.rol === 'usuario') {
    if (m._envioDirecto) m.el = d;
    d.className = `msg usuario${m.historia ? ' historia' : ''}`;
    const imgs = miniaturas(m.imagenes, m.imagenes_omitidas);
    d.innerHTML = `<div class="col">${imgs}${m.texto ? `<div class="burbuja">${esc(m.texto)}</div>` : ''}</div>`;
    if (typeof adjuntarAccionesMensajeContexto === 'function') adjuntarAccionesMensajeContexto(x, m, d);
  } else if (m.rol === 'asistente') {
    const a = htmlInteriorAutor(x, m);
    d.className = `msg asistente${m.historia ? ' historia' : ''}`;
    d.dataset.prov = a.pClave;
    d.innerHTML = `<div class="autor" title="${esc(a.titulo)}">${a.html}</div><div class="md">${md(m.texto, true)}</div>`;
    m.elAutor = d.querySelector('.autor');
    m.el = d.querySelector('.md');
    prepararFormatoChat(m.el);
    medios(m.el);
    if (typeof adjuntarAccionesMensajeContexto === 'function') adjuntarAccionesMensajeContexto(x, m, d);
  } else if (m.rol === 'herramienta') {
    pintarHerramienta(d, m);
    m.el = d;
  } else if (m.rol === 'permiso') {
    pintarPermiso(x, d, m);
    m.el = d;
  } else if (m.rol === 'audio') {
    pintarTarjetaAudioChat(x, d, m);
    m.el = d;
  } else if (m.rol === 'pensando') {
    const pk = typeof claveProvMensaje === 'function' ? claveProvMensaje(m.prov, x.proveedor) : (m.prov || x.proveedor);
    const p = PROV[pk] || PROV.claude;
    m.prov = pk;
    m.inicio ||= Date.now();
    m.cambioEn ||= m.inicio;
    m.paso = m.paso ?? 0;
    m.verbo ||= elegirGuino(pk, null);
    d.className = 'pensando' + (m.ampliado ? ' ampliado' : '');
    d.dataset.prov = pk;
    d.style.setProperty('--prov-c', p.color || 'var(--acento)');
    d.title = 'Clic para ampliar o plegar el razonamiento en vivo';
    d.innerHTML = `<div class="pensando-cab"><span class="pensando-glifo" aria-hidden="true"></span><span class="pensando-verbo"></span><span class="pensando-meta"></span></div><div class="pensando-susurro oculto"></div>`;
    d.onclick = () => {
      if (!m.pensamiento || fluidezDe() === 'compacto') return;
      m.ampliado = !m.ampliado;
      d.classList.toggle('ampliado', m.ampliado);
      pintarNodoPensando(m, true);
    };
    d.addEventListener('animationend', () => d.classList.add('montado'), { once: true });
    setTimeout(() => d.classList.add('montado'), 220);
    m.el = d;
    pintarNodoPensando(m, true);
  } else if (m.rol === 'razonamiento') {
    const pk = typeof claveProvMensaje === 'function' ? claveProvMensaje(m.prov, x.proveedor) : (m.prov || x.proveedor);
    const p = PROV[pk] || PROV.claude;
    const dur = m.duracionMs >= 500 ? ` · ${(m.duracionMs / 1000).toFixed(1)} s` : '';
    const det = document.createElement('details');
    det.className = 'razonamiento-plegado';
    det.classList.toggle('oculto', fluidezDe() !== 'detallado');
    det.dataset.prov = pk;
    det.style.setProperty('--prov-c', p.color || 'var(--acento)');
    det.innerHTML = `<summary><span class="pensando-glifo">${typeof logoProv === 'function' ? logoProv(pk) : IC.pensando}</span><span>Razonamiento de ${esc(p.nombre)}${esc(dur)}</span></summary><div class="razonamiento-cuerpo">${esc(m.texto || '')}</div>`;
    m.el = det;
    return det;
  } else if (m.rol === 'plan') {
    const pk = typeof claveProvMensaje === 'function' ? claveProvMensaje(m.prov, x.proveedor) : (m.prov || x.proveedor);
    d.className = 'plan-tarjeta' + (m.cerrado ? ' cerrado' : '');
    d.dataset.prov = pk;
    d.style.setProperty('--prov-c', PROV[pk]?.color || 'var(--acento)');
    m.el = d;
    pintarNodoPlan(m);
  } else if (m.rol === 'traspaso') {
    const capsula = nodoCapsulaTraspaso(m);
    m.el = capsula;
    return capsula;
  } else if (m.rol === 'compactado') {
    d.className = 'compactado-div';
    const k = (n) => `${Math.round(n / 1000)}k`;
    const etiqueta = m.texto || `Contexto compactado${m.antes && m.despues ? ` · ${k(m.antes)} → ${k(m.despues)} tokens` : ''}`;
    d.innerHTML = `<span class="cd-pill">${IC.compactar}<span>${esc(etiqueta)}</span></span>`;
    m.el = d;
    if (m._telCompId && typeof adjuntarChipFeedbackCompactado === 'function') adjuntarChipFeedbackCompactado(m);
  } else if (m.rol === 'contexto') {
    d.className = 'ctx-sembrado';
    d.innerHTML = `<div class="ctx-sembrado-cab">${IC.citar}<b>Contexto seleccionado de «${esc(m.origen || 'conversación')}»</b><span>${(m.fragmento || '').length.toLocaleString('es-MX')} car.</span></div><pre class="ctx-sembrado-txt">${esc(m.fragmento || '')}</pre>`;
  } else if (m.rol === 'pie') {
    d.className = 'pie-turno';
    if (m.desglose) d.innerHTML = htmlPieTurnoConDesglose(m.texto, m.desglose);
    else d.textContent = m.texto;
  } else {
    d.className = 'sistema' + (m.mal ? ' mal' : '');
    d.textContent = m.texto;
  }
  return d;
}

function htmlPieTurnoConDesglose(texto, g) {
  const n = (v) => Math.round(Number(v || 0)).toLocaleString('es-MX');
  const formula = 'tok. efectivos = no-caché + 1.25×escritura + 0.10×lectura + 5×salida';
  const titulo = `${formula}\n${n(g.uncachedIn)} + 1.25×${n(g.cacheWrite)} + 0.10×${n(g.cacheRead)} + 5×${n(g.tokensOut)} = ${n(g.tokEfectivos)}`;
  const fila = (nombre, tokens, peso) => `<tr><th scope="row">${nombre}</th><td>${n(tokens)}</td><td>${peso}</td></tr>`;
  return `<details class="pt-det">
    <summary title="${esc(titulo)}">${esc(texto)}</summary>
    <div class="pt-caja">
      <table class="pt-tabla">
        <thead><tr><th scope="col">Componente</th><th scope="col">Tokens</th><th scope="col">Peso</th></tr></thead>
        <tbody>
          ${fila('Entrada sin caché', g.uncachedIn, '×1.00')}
          ${fila('Escritura en caché', g.cacheWrite, '×1.25')}
          ${fila('Lectura de caché', g.cacheRead, '×0.10')}
          ${fila('Salida', g.tokensOut, '×5.00')}
        </tbody>
        <tfoot><tr><th scope="row">Tokens efectivos</th><td>${n(g.tokEfectivos)}</td><td></td></tr></tfoot>
      </table>
      <small>${formula}. Entrada total del turno: ${n(g.tokensIn)} (${g.pctCache}% leída de caché).</small>
    </div>
  </details>`;
}

const EXT_MEDIO = /\.(mp4|mov|m4v|webm|mp3|m4a|wav|aac|ogg|opus|flac|aiff?)$/i;
function medios(el) {
  if (!el) return;
  el.querySelectorAll('.medio-envoltura').forEach((m) => m.remove());
  const vistos = new Set();
  for (const a of el.querySelectorAll('[data-ruta], a[href^="file://"]')) {
    const r = (a.dataset.ruta || a.getAttribute('href')).replace(/^file:\/\//, '');
    if (!EXT_MEDIO.test(r) || vistos.has(r) || vistos.size >= 4) continue;
    vistos.add(r);
    let ruta;
    try { ruta = decodeURIComponent(r).replace(/^~/, E.home); } catch { continue; }
    const video = /\.(mp4|mov|m4v|webm)$/i.test(ruta);
    el.insertAdjacentHTML('beforeend', `<div class="medio-envoltura">${video ? `<video class="medio" controls preload="metadata" src="${urlLocal(ruta)}"></video>` : `<audio class="medio" controls preload="metadata" src="${urlLocal(ruta)}"></audio>`}</div>`);
  }
}

const urlImagen = (i) => {
  const mime = String(i?.mime || '');
  const datos = String(i?.datos || '');
  if (!/^image\/[a-z0-9.+-]+$/i.test(mime) || !/^[a-z0-9+/=\s_-]+$/i.test(datos)) return '';
  return `data:${mime};base64,${datos}`;
};
function miniaturas(imgs, omitidas) {
  if (!(imgs && imgs.length) && !omitidas) return '';
  const validas = (imgs || []).map(urlImagen).filter(Boolean);
  return `<div class="miniaturas">${validas.map((u) => `<img class="miniatura" src="${u}" alt="">`).join('')}${omitidas ? `<span class="omitidas">${omitidas} imagen${omitidas > 1 ? 'es' : ''} sin mostrar</span>` : ''}</div>`;
}

const enlaceRuta = (p) => (p ? `<a class="ruta-link" role="link" tabindex="0" data-ruta="${esc(p)}">${esc(corta(String(p)))}</a>` : '');

function contarParche(parche) {
  let mas = 0, menos = 0;
  for (const h of parche || []) for (const l of h.lines || []) { if (l[0] === '+') mas++; else if (l[0] === '-') menos++; }
  return { mas, menos };
}

function vistaParche(parche, max = 120) {
  const filas = [];
  let totalLineas = 0;
  for (const h of parche || []) {
    let a = h.oldStart || 1, b = h.newStart || 1;
    if (filas.length < max) filas.push(`<tr class="h"><td class="n"></td><td>@@ línea ${b}</td></tr>`);
    for (const l of h.lines || []) {
      totalLineas++;
      if (filas.length >= max) continue;
      const t = l.slice(1);
      if (l[0] === '\\') { filas.push(`<tr class="h"><td class="n"></td><td>${l.includes('newline') ? 'sin salto de línea al final' : esc(t.trim())}</td></tr>`); continue; }
      if (l[0] === '+') filas.push(`<tr class="s"><td class="n">${b++}</td><td>+ ${esc(t)}</td></tr>`);
      else if (l[0] === '-') filas.push(`<tr class="r"><td class="n">${a++}</td><td>− ${esc(t)}</td></tr>`);
      else { filas.push(`<tr><td class="n">${b}</td><td>  ${esc(t)}</td></tr>`); a++; b++; }
    }
  }
  const restan = Math.max(0, totalLineas - max);
  const botonMas = restan > 0 ? `<a class="mas-lineas" data-mas-parche="${max + 400}">Ver ${restan} líneas más del diff</a>` : '';
  return `<div class="codigo"><table>${filas.join('')}</table>${botonMas}</div>`;
}

function vistaCodigo(texto, inicio = 1, max = 60) {
  const lineas = String(texto ?? '').replace(/\n$/, '').split('\n');
  const fila = (l, i) => `<tr><td class="n">${inicio + i}</td><td>${esc(l)}</td></tr>`;
  const visibles = lineas.slice(0, max).map(fila).join('');
  const resto = lineas.length > max ? `<a class="mas-lineas" data-mas="${lineas.length - max}">Ver ${lineas.length - max} líneas más</a>` : '';
  const div = `<div class="codigo"><table>${visibles}</table>${resto}</div>`;
  return { html: div, lineas, inicio, max };
}

const esTerminalDetallada = (m) => fluidezDe() === 'detallado' && (m.nombre === 'Bash' || m.nombre === 'run_command');

function vistaTerminal(m, comando, salida) {
  const detalle = esTerminalDetallada(m);
  const orden = String(comando).replace(/\r\n?/g, '\n');
  const respuesta = salida == null ? '' : '\n' + String(salida || '(sin salida)').replace(/\r\n?/g, '\n').replace(/\n$/, '');
  const terminal = (cmd, res) => `<div class="terminal desplazable${detalle ? ' terminal-detallada' : ''}"><span class="prompt">$</span> ${esc(cmd)}${res ? `<span class="${m.error ? 'err' : ''}">${esc(res)}</span>` : ''}</div>`;
  if (!detalle || m.error) return terminal(orden, respuesta);
  const contenido = orden + respuesta;
  let fin = -1;
  for (let i = 0; i < 4; i++) {
    fin = contenido.indexOf('\n', fin + 1);
    if (fin === -1) return terminal(orden, respuesta);
  }
  const resto = contenido.slice(fin).split('\n').length - 1;
  const limite = m.terminalCompleta ? contenido.length : fin;
  const etiqueta = m.terminalCompleta ? 'Mostrar menos' : `Ver ${resto} línea${resto === 1 ? '' : 's'} más`;
  return terminal(orden.slice(0, limite), respuesta.slice(0, Math.max(0, limite - orden.length)))
    + `<button type="button" class="mas-terminal" aria-expanded="${!!m.terminalCompleta}">${etiqueta}</button>`;
}

function cuerpoHerramienta(m) {
  const e = m.entrada || {}, det = m.detalle || {};
  if (e.__preparando && m.resultado == null) {
    return `<pre>Preparando argumentos${m.preparandoBytes ? ` (${formatoBytesCorto(m.preparandoBytes)})` : ''}…</pre>`;
  }
  const imgs = miniaturas(m.imagenes, m.imagenes_omitidas);
  const parche = det.structuredPatch;
  if (['Edit', 'MultiEdit', 'Write', 'NotebookEdit', 'edit_file', 'write_file'].includes(m.nombre)) {
    if (parche && parche.length) return vistaParche(parche);
    const contenidoEscrito = det.content ?? e.content ?? e.Content;
    if ((m.nombre === 'Write' || m.nombre === 'write_file') && contenidoEscrito != null) return vistaCodigo(contenidoEscrito).html;
    const viejoTxt = e.old_string ?? e.Target;
    const nuevoTxt = e.new_string ?? e.Replacement;
    if ((m.nombre === 'Edit' || m.nombre === 'edit_file') && viejoTxt != null) {
      return vistaParche([{ oldStart: 1, newStart: 1, lines: [...String(viejoTxt).split('\n').map((l) => '-' + l), ...String(nuevoTxt ?? '').split('\n').map((l) => '+' + l)] }]);
    }
  }
  if (m.nombre === 'Read' || m.nombre === 'read_file') {
    if (imgs) return imgs;
    const f = det.file;
    if (f && typeof f.content === 'string') return vistaCodigo(f.content, f.startLine || 1).html;
  }
  if (m.nombre === 'Bash' || m.nombre === 'run_command') {
    const cmdTxt = e.command || e.CommandLine || '';
    const salida = det.stdout != null || det.stderr != null ? [det.stdout, det.stderr].filter(Boolean).join('\n') || m.resultado : m.resultado;
    return vistaTerminal(m, cmdTxt, salida);
  }
  if (m.nombre === 'AskUserQuestion' && det.answers) {
    return `<div class="terminal">${Object.entries(det.answers).map(([q, r]) => `${esc(q)}\n→ ${esc(r)}`).join('\n\n')}</div>`;
  }
  if ((m.nombre === 'Task' || m.nombre === 'Agent') && m.resultado != null) {
    return `<div class="plan-md md">${md(m.resultado)}</div>`;
  }
  const partes = [`<pre>${esc(JSON.stringify(e, null, 2))}</pre>`];
  if (imgs) partes.push(imgs);
  if (m.resultado != null) partes.push(`<pre>${esc(m.resultado || '(sin salida)')}</pre>`);
  return partes.join('');
}

function textoMetaHerramienta(m) {
  if (m.resultado != null) return '';
  const partes = [];
  if (m.preparandoBytes && fluidezDe() !== 'compacto') partes.push(formatoBytesCorto(m.preparandoBytes));
  const seg = m.inicio ? formatoSegundosVivo(Date.now() - m.inicio) : '';
  if (seg) partes.push(seg);
  return partes.join(' · ');
}

const pareceRuta = (s) => typeof s === 'string' && (/^(\/|~\/)/.test(s) || /^[\w.-]+\/[\w./-]+$/.test(s));

function vistaSalidaViva(m) {
  return m.resultado == null && m.salidaViva && fluidezDe() !== 'compacto' ? resumenSusurro(m.salidaViva, 2) : '';
}

function vistaParcialHerramienta(m) {
  return m.resultado == null && m.entrada?.__preparando && fluidezDe() !== 'compacto' ? (m.vistaParcial || '') : '';
}

function resumenCabeceraHerramienta(m) {
  const e = m.entrada || {};
  const parcial = vistaParcialHerramienta(m);
  const ruta = e.file_path || e.notebook_path || e.Path || (pareceRuta(parcial) ? parcial : '');
  if (ruta) return enlaceRuta(ruta);
  const texto = e.__preparando ? parcial : resumen(m.nombre, e);
  if (texto) return esc(texto);
  return e.__preparando && m.resultado == null ? '<span class="herr-prep">preparando…</span>' : '';
}

function pintarProgresoHerramienta(m) {
  const t = m.el.querySelector('.herr-t');
  if (t) t.textContent = textoMetaHerramienta(m);
  if (m.entrada?.__preparando) {
    const res = m.el.querySelector('.res');
    const html = resumenCabeceraHerramienta(m);
    if (res && res.innerHTML !== html) res.innerHTML = html;
  }
  const vivo = m.el.querySelector('.herr-vivo');
  const salida = vistaSalidaViva(m);
  if (vivo) {
    vivo.classList.toggle('oculto', !salida);
    vivo.textContent = salida;
  }
  return !!salida;
}

function pintarHerramienta(d, m) {
  const e = m.entrada || {};
  const hecho = m.resultado != null;
  if (!hecho && !m.inicio && !m.historia) m.inicio = Date.now();
  d.className = 'herr ' + (hecho ? (m.error ? 'err' : 'ok') : 'corre');
  let extra = '';
  const parche = m.detalle?.structuredPatch;
  if (parche && parche.length) { const c = contarParche(parche); extra = `<span class="mas">+${c.mas}</span><span class="menos">−${c.menos}</span>`; }
  if (m.subpasos?.length) extra += `<span class="sub">${m.subpasos.length} paso${m.subpasos.length > 1 ? 's' : ''}</span>`;
  if (!hecho) extra += `<span class="herr-t">${esc(textoMetaHerramienta(m))}</span>`;
  if ((m.nombre === 'Agent' || m.nombre === 'Task') && !e.__preparando) extra += `<button class="ver-sub" data-ver-sub="${esc(m.id)}" title="Ver el trabajo del subagente">${IC.subagente} Ver</button>`;
  const res = resumenCabeceraHerramienta(m);
  const vistaViva = vistaSalidaViva(m);
  d.innerHTML = `<div class="cab"><button type="button" class="herr-abrir" aria-expanded="false"><span class="luz"></span><span class="nom">${esc(m.nombre)}</span></button><span class="res">${res}</span>${extra}</div>
    ${m.subpasos?.length && !hecho ? `<div class="subpasos${fluidezDe() === 'compacto' ? ' oculto' : ''}">${m.subpasos.slice(-3).map((s) => `<div>${IC.codoRama} ${esc(s.nombre)} ${esc(s.resumen || '')}</div>`).join('')}</div>` : ''}
    <div class="herr-vivo${vistaViva ? '' : ' oculto'}">${vistaViva ? esc(vistaViva) : ''}</div>
    <div class="det">${cuerpoHerramienta(m)}</div>`;
  const terminal = esTerminalDetallada(m) && !e.__preparando;
  const abrirDetalle = d.querySelector('.herr-abrir');
  d.querySelector('.cab').onclick = (ev) => {
    if (ev.target.closest('[data-ruta],[data-ver-sub]')) return;
    const visible = d.classList.toggle('abierta');
    abrirDetalle.setAttribute('aria-expanded', String(visible));
    if (terminal) m.terminalPlegada = !visible;
  };
  if (terminal) {
    if (m.error || !m.terminalPlegada) d.classList.add('abierta');
    const det = d.querySelector('.det');
    det.onclick = (ev) => {
      if (!ev.target.closest('.mas-terminal')) return;
      m.terminalCompleta = !m.terminalCompleta;
      det.innerHTML = cuerpoHerramienta(m);
      det.querySelector('.mas-terminal')?.focus({ preventScroll: true });
    };
  }

  const abrir = (parche && parche.length) || (m.imagenes && m.imagenes.length) || ((m.nombre === 'Write' || m.nombre === 'write_file' || m.nombre === 'ImageGen') && hecho) || (m.error && hecho) || (m.nombre === 'AskUserQuestion' && hecho);
  if (abrir || m.abierta) d.classList.add('abierta');
  abrirDetalle.setAttribute('aria-expanded', String(d.classList.contains('abierta')));
  d.querySelectorAll('[data-mas]').forEach((a) => {
    a.onclick = () => {
      const f = m.detalle?.file;
      const texto = f?.content ?? m.detalle?.content ?? m.entrada?.content ?? m.entrada?.Content ?? '';
      a.closest('.codigo').outerHTML = vistaCodigo(texto, f?.startLine || 1, Infinity).html;
    };
  });
  const conectarParcheMas = (raiz) => {
    raiz.querySelectorAll('[data-mas-parche]').forEach((a) => {
      a.onclick = () => {
        const nuevoMax = +a.dataset.masParche || 600;
        const e2 = m.entrada || {};
        const p2 = m.detalle?.structuredPatch?.length
          ? m.detalle.structuredPatch
          : [{ oldStart: 1, newStart: 1, lines: [...String(e2.old_string ?? e2.Target ?? '').split('\n').map((l) => '-' + l), ...String(e2.new_string ?? e2.Replacement ?? '').split('\n').map((l) => '+' + l)] }];
        const wrap = a.closest('.codigo');
        if (wrap) {
          wrap.outerHTML = vistaParche(p2, nuevoMax);
          conectarParcheMas(d);
        }
      };
    });
  };
  conectarParcheMas(d);
}

function resumen(nombre, e) {
  e = e || {};
  switch (nombre) {
    case 'Bash': case 'run_command': return e.command || e.CommandLine || '';
    case 'Glob': return e.pattern || '';
    case 'Grep': return `${e.pattern || ''}${e.path ? '  en ' + corta(e.path) : ''}`;
    case 'WebFetch': return e.url || '';
    case 'WebSearch': case 'search_web': return e.query || '';
    case 'ImageGen': return e.prompt || '';
    case 'Task': case 'Agent': return e.description || '';
    case 'Skill': return e.skill || e.command || '';
    case 'AskUserQuestion': return (e.questions || []).map((q) => q.question).join(' · ');
    case 'Elicitacion': return `${e.servidor || 'MCP'}: ${String(e.mensaje || '').slice(0, 120)}`;
    case 'ExitPlanMode': return 'plan';
    case 'TodoWrite': return `${(e.todos || []).length} tareas`;
    default: { const v = Object.values(e).find((v) => typeof v === 'string'); return v ? v.slice(0, 140) : ''; }
  }
}

function pintarPermiso(x, d, m) {
  d.className = 'permiso' + (m.resuelto ? ' resuelto' : '');
  const e = m.entrada || {};
  const veredicto = `<div class="veredicto">${esc(m.resuelto || '')}</div>`;
  if (m.nombre === 'AskUserQuestion') {
    const qs = e.questions || [];
    d.innerHTML = `<div class="q">${esc(nombreProv(x))} te pregunta</div>${veredicto}` + qs.map((q, i) => `
      <div class="pregunta" data-i="${i}">
        ${q.header ? `<span class="chip">${esc(q.header)}</span>` : ''}
        <div><b>${esc(q.question)}</b>${q.multiSelect ? ' <span class="veredicto">(puedes elegir varias)</span>' : ''}</div>
        <div class="opciones">${(q.options || []).map((o, k) => `<button class="opcion" data-k="${k}"><b>${esc(o.label)}</b>${o.description ? `<span>${esc(o.description)}</span>` : ''}</button>`).join('')}</div>
        <input class="otra" ${q.secreto ? 'type="password" autocomplete="off" placeholder="Respuesta (no se guarda en el chat)"' : 'placeholder="Otra respuesta (opcional)"'} spellcheck="false">
      </div>`).join('') + `
      <div class="b"><button class="boton primario" data-p="responder">Responder</button><span class="espacio"></span><button class="boton" data-p="no">No responder</button></div>`;
    d.querySelectorAll('.pregunta').forEach((pq) => {
      const q = qs[+pq.dataset.i];
      pq.querySelector('.opciones').onclick = (ev) => {
        const b = ev.target.closest('.opcion'); if (!b) return;
        if (!q.multiSelect) pq.querySelectorAll('.opcion').forEach((o) => o !== b && o.classList.remove('sel'));
        b.classList.toggle('sel');
      };
    });
    d.querySelector('.b').onclick = (ev) => {
      const p = ev.target.closest('[data-p]')?.dataset.p; if (!p) return;
      if (p === 'no') return decidir(x, m, { permitir: false, mensaje: 'La persona prefirió no responder.' }, 'Sin respuesta');
      const answers = {}, respuestas = {}, vista = [];
      d.querySelectorAll('.pregunta').forEach((pq) => {
        const q = qs[+pq.dataset.i];
        const elegidas = [...pq.querySelectorAll('.opcion.sel')].map((b) => q.options[+b.dataset.k].label);
        const otra = pq.querySelector('.otra').value.trim();
        if (otra) elegidas.push(otra);
        if (!elegidas.length) return;
        answers[q.question] = elegidas.join(', ');
        respuestas[q.question] = elegidas;
        vista.push(q.secreto ? '••••••' : answers[q.question]);
      });
      if (!Object.keys(answers).length) return tostada('Elige una opción o escribe una respuesta');
      const entrada = { ...e, answers };
      if (x.proveedor !== 'claude') entrada.respuestas = respuestas;
      decidir(x, m, { permitir: true, entrada }, 'Respondido: ' + vista.join(' · '));
    };
    return;
  }
  if (m.nombre === 'Elicitacion') return pintarElicitacion(x, d, m, veredicto);
  if (m.nombre === 'ExitPlanMode') {
    d.innerHTML = `<div class="q">${esc(nombreProv(x))} propone este plan</div>${veredicto}
      <div class="plan-md md">${md(e.plan || '')}</div>
      <textarea class="oculto" rows="3" placeholder="¿Qué quieres que cambie del plan?" spellcheck="false"></textarea>
      <div class="b">
        <button class="boton primario" data-p="editar">Aprobar y aceptar ediciones</button>
        <button class="boton" data-p="auto">Aprobar en Auto inteligente</button>
        <button class="boton" data-p="aprobar">Aprobar (supervisado)</button>
        <span class="espacio"></span>
        <button class="boton" data-p="seguir">Seguir planeando</button>
      </div>`;
    const ta = d.querySelector('textarea');
    d.querySelector('.b').onclick = (ev) => {
      const p = ev.target.closest('[data-p]')?.dataset.p; if (!p) return;
      if (p === 'seguir') {
        if (ta.classList.contains('oculto')) { ta.classList.remove('oculto'); ta.focus(); ev.target.textContent = 'Enviar comentarios'; return; }
        return decidir(x, m, { permitir: false, mensaje: ta.value.trim() ? `La persona quiere ajustar el plan: ${ta.value.trim()}` : 'La persona quiere seguir planeando antes de empezar.' }, 'Sigue planeando');
      }
      const modo = p === 'editar' ? 'acceptEdits' : p === 'auto' ? 'auto' : 'default';

      fijarModoPorPersona(x, modo);
      fijarModoGlobal(modo);
      if (x.ui?.modo) x.ui.modo.value = modo;
      pintarEstado(x);

      const techoNucleo = x.proveedor === 'claude'
        ? null
        : Promise.resolve(invoke('hilo_configurar', { hilo: hiloIdDeMotor(x), modo })).catch(() => {});
      const responder = () => decidir(x, m, { permitir: true, permisos: [{ type: 'setMode', mode: modo, destination: 'session' }] },
        p === 'editar' ? 'Plan aprobado · acepta ediciones' : p === 'auto' ? 'Plan aprobado · auto inteligente' : 'Plan aprobado · supervisado');
      if (techoNucleo) techoNucleo.then(responder);
      else responder();
    };
    return;
  }
  const vista = (m.nombre === 'Edit' || m.nombre === 'Write')
    ? cuerpoHerramienta({ nombre: m.nombre, entrada: e })
    : `<pre>${esc(m.nombre === 'Bash' ? (e.command || '') + (e.description ? `\n\n# ${e.description}` : '') : JSON.stringify(e, null, 2).slice(0, 3000))}</pre>`;
  const sugs = Array.isArray(m.sugerencias) ? m.sugerencias.map(etiquetaSugerenciaPermiso).filter(Boolean) : [];
  const mostrarRazon = !m.resuelto && m.razon && m.razon !== m.descripcion;
  d.innerHTML = `<div class="q">¿Permitir <span>${esc(m.nombre)}</span>?</div>
    <div class="veredicto">${esc(m.resuelto || m.descripcion || '')}</div>
    ${mostrarRazon ? `<div class="perm-razon">${IC.bandera}<span>${esc(m.razon)}</span></div>` : ''}
    ${e.file_path ? `<div class="veredicto">${enlaceRuta(e.file_path)}</div>` : ''}
    ${vista}
    ${!m.resuelto && sugs.length ? `<div class="perm-sugs">${sugs.map((s, idx) => `<button class="perm-sug" data-sug="${idx}" title="Sugerencia granular del harness">${esc(s.etiqueta)}</button>`).join('')}</div>` : ''}
    <div class="b">
      <button class="boton primario" data-p="si">Permitir una vez</button>
      ${e.requiereAlcance || e.grantRoot ? '' : m.nombre !== 'Permisos' ? `<button class="boton" data-p="siempre">Permitir ${esc(m.nombre)} en esta sesión</button>` : '<button class="boton" data-p="siempre">Permitir por esta sesión</button>'}
      <span class="espacio"></span>
      <button class="boton" data-p="no">Rechazar</button>
    </div>`;
  d.querySelector('.perm-sugs')?.addEventListener('click', (ev) => {
    const b = ev.target.closest('[data-sug]');
    if (!b) return;
    const elegida = sugs[+b.dataset.sug];
    if (!elegida) return;
    if (elegida.raw?.type === 'setMode' && elegida.raw.mode) {
      fijarModoPorPersona(x, elegida.raw.mode);
      fijarModoGlobal(x.modo);
      if (x.ui?.modo) x.ui.modo.value = x.modo;
      pintarEstado(x);
    }
    decidir(x, m, { permitir: true, permisos: [elegida.raw] }, elegida.etiqueta);
  });
  d.querySelector('.b').onclick = (ev) => {
    const p = ev.target.closest('[data-p]')?.dataset.p; if (!p) return;
    if (p === 'no') return decidir(x, m, { permitir: false }, 'Rechazado');
    decidir(x, m, { permitir: true, siempre: p === 'siempre' ? m.nombre : null }, p === 'siempre' ? 'Permitido en esta sesión' : 'Permitido');
  };
}

function etiquetaSugerenciaPermiso(sug) {
  if (!sug || typeof sug !== 'object') return null;
  const ambito = sug.destination === 'localSettings' ? ' en este proyecto' : sug.destination === 'userSettings' ? ' siempre' : ' en esta sesión';
  if (sug.type === 'setMode' && sug.mode) {
    const nom = { acceptEdits: 'Acepta ediciones', auto: 'Auto inteligente', bypassPermissions: 'Sin preguntar', default: 'Supervisado' }[sug.mode] || sug.mode;
    return { raw: sug, etiqueta: `Cambiar a «${nom}»${ambito}` };
  }
  if (sug.type === 'addDirectories' && Array.isArray(sug.directories) && sug.directories.length) {
    return { raw: sug, etiqueta: `Permitir carpeta ${sug.directories.map(corta).join(', ')}${ambito}` };
  }
  if (sug.type === 'addRules' && Array.isArray(sug.rules) && sug.rules.length) {
    const reglas = sug.rules.map((r) => (r.ruleContent ? `${r.toolName}(${r.ruleContent})` : r.toolName)).join(', ');
    return { raw: sug, etiqueta: `Permitir ${reglas}${ambito}` };
  }
  return null;
}

function pintarElicitacion(x, d, m, veredicto) {
  const e = m.entrada || {};
  const props = e.esquema?.properties || {};
  const req = new Set(e.esquema?.required || []);
  const claves = (Array.isArray(e.orden) && e.orden.length ? e.orden : Object.keys(props)).filter((k) => props[k]);
  const opcionesDe = (p) => p.oneOf?.map((o) => [o.const, o.title || o.const])
    || p.enum?.map((v, i) => [v, p.enumNames?.[i] || v])
    || p.items?.anyOf?.map((o) => [o.const, o.title || o.const]) || p.items?.enum?.map((v) => [v, v]) || null;
  const campo = (k) => {
    const p = props[k], t = p.title || k, ops = opcionesDe(p), multi = p.type === 'array';
    const def = p.default;
    let control;
    if (p.type === 'boolean') control = `<label class="eli-si"><input type="checkbox" data-k="${esc(k)}" ${def ? 'checked' : ''}> Sí</label>`;
    else if (ops) control = `<div class="opciones" data-k="${esc(k)}" data-multi="${multi}">${ops.map(([v, n]) => `<button class="opcion${(multi ? (def || []).includes(v) : def === v) ? ' sel' : ''}" data-v="${esc(String(v))}"><b>${esc(String(n))}</b></button>`).join('')}</div>`;
    else control = `<input class="otra" data-k="${esc(k)}" data-tipo="${esc(p.type || 'string')}" ${p.format === 'password' || /contrase|password|secret|token/i.test(k + t) ? 'type="password" autocomplete="off"' : ''} value="${def != null ? esc(String(def)) : ''}" placeholder="${esc(p.description || '')}" spellcheck="false">`;
    return `<div class="pregunta"><div><b>${esc(t)}</b>${req.has(k) ? '' : ' <span class="veredicto">(opcional)</span>'}</div>${p.description && !ops && p.type !== 'string' ? `<div class="veredicto">${esc(p.description)}</div>` : ''}${control}</div>`;
  };
  const url = e.modo === 'url' && e.url;
  d.innerHTML = `<div class="q">${esc(e.servidor || 'Un servidor MCP')} te pide ${url ? 'abrir un enlace' : 'datos'}</div>${veredicto}
    ${e.mensaje ? `<div class="md">${md(String(e.mensaje))}</div>` : ''}
    ${url ? `<pre>${esc(e.url)}</pre>` : claves.map(campo).join('')}
    <div class="b">
      ${url ? '<button class="boton" data-p="abrir">Abrir enlace</button><button class="boton primario" data-p="enviar">Ya terminé</button>' : '<button class="boton primario" data-p="enviar">Enviar</button>'}
      <span class="espacio"></span>
      <button class="boton" data-p="no">Rechazar</button>
    </div>`;
  d.querySelectorAll('.opciones').forEach((g) => g.onclick = (ev) => {
    const b = ev.target.closest('.opcion'); if (!b) return;
    if (g.dataset.multi !== 'true') g.querySelectorAll('.opcion').forEach((o) => o !== b && o.classList.remove('sel'));
    b.classList.toggle('sel');
  });
  d.querySelector('.b').onclick = (ev) => {
    const p = ev.target.closest('[data-p]')?.dataset.p; if (!p) return;
    if (p === 'abrir') return invoke('abrir', { ruta: e.url }).catch((er) => tostada(String(er)));
    if (p === 'no') return decidir(x, m, { permitir: false, entrada: { accion: 'decline' } }, 'Rechazado');
    const contenido = {};
    for (const k of url ? [] : claves) {
      const pr = props[k];
      const g = d.querySelector(`[data-k="${CSS.escape(k)}"]`);
      let v;
      if (pr.type === 'boolean') v = g.checked;
      else if (g.classList.contains('opciones')) { const s = [...g.querySelectorAll('.opcion.sel')].map((b) => b.dataset.v); v = g.dataset.multi === 'true' ? s : s[0]; }
      else { v = g.value.trim(); if (v && (pr.type === 'number' || pr.type === 'integer')) v = Number(v); }
      if (v === '' || v == null || (Array.isArray(v) && !v.length)) { if (req.has(k)) return tostada(`Falta «${pr.title || k}»`); continue; }
      contenido[k] = v;
    }
    decidir(x, m, { permitir: true, entrada: { contenido } }, url ? 'Enlace completado' : 'Datos enviados');
  };
}

function agregar(x, m) {
  if (x.ui?.mensajes && (!x.dom || x.ui.mensajes.firstChild !== x.dom)) pintarMensajes(x);
  if (x.dom && x.dom.querySelector(':scope > .vacio')) x.dom.innerHTML = '';
  const anterior = x.dom && fluidezDe() !== 'detallado' && esHerramientaExploracion(m)
    ? x.mensajes.findLast((h) => !continuaRachaExploracion(h))
    : null;
  x.mensajes.push(m);
  if (m.rol === 'usuario') x._planActual = null;
  if (x.dom) {
    insertarNodoEnRacha(x.dom, m, nodo(x, m), anterior);
    abajo(x);
  }
  return m;
}
function quitarPensando(x) {
  const i = x.mensajes.findIndex((m) => m.rol === 'pensando');
  if (i >= 0) {
    const p = x.mensajes[i];
    cancelAnimationFrame(p._raf);
    p._raf = null;
    p.el?.remove();
    x.mensajes.splice(i, 1);
  }
}

function finalizarPensando(x) {
  const i = x.mensajes.findIndex((m) => m.rol === 'pensando');
  if (i < 0) return;
  const p = x.mensajes[i];
  cancelAnimationFrame(p._raf);
  p._raf = null;
  const txt = (p.pensamiento || '').trim();
  if (txt) {
    const r = { rol: 'razonamiento', efimero: true, prov: p.prov || x.proveedor, texto: txt, duracionMs: Date.now() - (p.inicio || Date.now()) };
    x.mensajes.splice(i, 1, r);
    if (p.el) p.el.replaceWith(nodo(x, r));
    return;
  }
  p.el?.remove();
  x.mensajes.splice(i, 1);
}

function asegurarPensando(x, { tokens = null, delta = null } = {}) {
  let p = x.mensajes.find((m) => m.rol === 'pensando');
  if (!p) {
    p = agregar(x, { rol: 'pensando', efimero: true, prov: x.proveedor, tokens: tokens || 0, pensamiento: '' });
  } else if (x.mensajes[x.mensajes.length - 1] !== p) {
    const idx = x.mensajes.indexOf(p);
    if (idx >= 0) x.mensajes.splice(idx, 1);
    x.mensajes.push(p);
    if (x.dom && p.el) x.dom.appendChild(p.el);
  }
  if (tokens) p.tokens = tokens;
  if (delta) {
    p.pensamiento = (p.pensamiento || '') + delta;
    if (p.pensamiento.length > 12000) p.pensamiento = p.pensamiento.slice(-12000);
    p.tokensEst = Math.max(p.tokensEst || 0, Math.round(p.pensamiento.length / 4));
  }
  if (delta) p._pensamientoPendiente = true;
  if (p._raf == null) {
    p._raf = requestAnimationFrame(() => {
      p._raf = null;
      const hayDelta = !!p._pensamientoPendiente;
      p._pensamientoPendiente = false;
      pintarNodoPensando(p, hayDelta);
      if (hayDelta) abajo(x);
    });
  }
  asegurarRelojVivo();
  return p;
}

let tRelojVivo = 0;
function asegurarRelojVivo() {
  if (tRelojVivo) return;
  tRelojVivo = setInterval(() => {
    let hayActivo = false;
    const ahora = Date.now();
    for (const x of E.hilos.values()) {
      if (x.estado !== 'trabajando' && x.estado !== 'arrancando') continue;
      hayActivo = true;
      for (const m of x.mensajes) {
        if (m.rol === 'pensando') {
          m.paso = (m.paso || 0) + 1;
          if (!x._compactandoDesde && ahora - (m.cambioEn || m.inicio || ahora) >= 3500) {
            m.verbo = elegirGuino(m.prov || x.proveedor, m.verbo);
            m.cambioEn = ahora;
            if (x.ui?.estado && x.estado === 'trabajando' && !x.permisos.size) x.ui.estado.textContent = `${m.verbo}…`;
          }
          pintarNodoPensando(m, false);
        } else if (m.rol === 'herramienta' && m.resultado == null && m.el) {
          const tEl = m.el.querySelector('.herr-t');
          if (tEl) tEl.textContent = textoMetaHerramienta(m);
          if (m._grupo) actualizarCabeceraGrupo(m._grupo, true);
        }
      }
    }
    if (!hayActivo) { clearInterval(tRelojVivo); tRelojVivo = 0; }
  }, 160);
}

function abajo(x, forzar, suave) {
  const c = x?.ui?.mensajes;
  if (!c) return;
  if (forzar) {
    x.pegado = true;
    x._gestoUsuarioTs = 0;
    x.ui.irAbajo?.classList.remove('nuevo');
    pintarIrAbajo(x);
  }
  if (x.pegado) {
    x.scrollProgramado = performance.now() + (suave ? 650 : 140);
    if (forzar && !suave) c.scrollTop = c.scrollHeight;
    if (x._rafScroll && !forzar && !suave) return;
    if (x._rafScroll) cancelAnimationFrame(x._rafScroll);
    x._rafScroll = requestAnimationFrame(() => {
      x._rafScroll = 0;
      if (!x.pegado && !forzar) return;
      x.scrollProgramado = performance.now() + (suave ? 650 : 140);
      if (suave) c.scrollTo({ top: c.scrollHeight, behavior: 'smooth' });
      else c.scrollTop = c.scrollHeight;
      pintarIrAbajo(x);
    });
  } else {
    x.ui.irAbajo?.classList.add('nuevo');
    pintarIrAbajo(x);
  }
}

function pintarIrAbajo(x) {
  if (!x?.ui?.irAbajo) return;
  x.ui.irAbajo.classList.toggle('oculto', !!x.pegado);
}

document.addEventListener('click', async (e) => {
  const boton = e.target.closest?.('.md [data-copiar-codigo]');
  const codigo = boton?.parentElement.querySelector(':scope > pre > code');
  if (!codigo) return;
  try {
    const texto = codigo.textContent;
    try {
      await navigator.clipboard.writeText(texto);
    } catch {
      await invoke('flujo_v2_copiar_texto', { texto });
    }
    tostada('Código copiado');
  } catch {
    tostada('No se pudo copiar el código');
  }
});
