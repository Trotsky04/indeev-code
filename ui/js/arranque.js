/* Arranque, atajos y enlaces. */

E.preferenciasPendientes = true;
E.restaurandoPestanas = true;
const enCampo = (e) => e.target.closest('input, textarea, select, [contenteditable]');

document.addEventListener('keydown', (e) => {
  if (document.body.classList.contains('boveda-bloqueada')) return;
  if (e.key === 'Escape' && $('#fondo-dialogo') && !$('#fondo-dialogo').classList.contains('oculto')) {
    const btnCerrar = $('#dialogo .rm-cerrar, #dialogo [data-rlv="cerrar"], #dialogo [data-mem-acc="cerrar"], #dialogo [data-pmac-cerrar]');
    if (btnCerrar) { e.preventDefault(); btnCerrar.click(); return; }
  }

  if (e.ctrlKey && !e.metaKey && e.code === 'KeyB' && !e.target.closest?.('textarea')) {
    const x = hiloActual();
    if (x && ocupado(x)) { e.preventDefault(); return segundoPlano(x); }
  }
  if (e.key === 'Escape') {
    if (!$('#visor').classList.contains('oculto')) { $('#visor').classList.add('oculto'); return; }
    if (!$('#menu').classList.contains('oculto')) { cerrarMenu(); return; }
    const x = hiloActual();
    if (!$('#panel').classList.contains('oculto') && !x?.sug) { cerrarVista(); return; }
  }
  if (!e.metaKey) return;
  const k = e.key.toLowerCase();
  const x = hiloActual();
  if (k === 'k') { e.preventDefault(); $('#buscar').focus(); $('#buscar').select(); }
  else if (k === 'n') { e.preventDefault(); $('#nuevo').click(); }
  else if (k === 'b') { e.preventDefault(); alternarLateral(); }
  else if (k === 'j' && !e.shiftKey && !e.altKey) { e.preventDefault(); if (typeof alternarTerminal === 'function') alternarTerminal(); }
  else if (k === 'e') { e.preventDefault(); irExplorador(X.sel || null); }
  else if (k === ',') { e.preventDefault(); irA('ajustes'); }
  else if (k === '.') { if (x && ocupado(x)) { e.preventDefault(); interrumpir(x); } }
  else if (k === 'r' && !e.shiftKey) { e.preventDefault(); recargarChats(); }
  else if (k === 'u' && e.shiftKey) { e.preventDefault(); if (typeof irSiguienteAtencion === 'function') irSiguienteAtencion(); }
  else if (e.code === 'KeyD' && e.shiftKey && e.altKey) {
    e.preventDefault();
    if (typeof alternarModoDevAtajo === 'function') alternarModoDevAtajo();
  }
  else if ((k === 'l' || e.code === 'KeyL') && e.shiftKey && !e.altKey) {
    e.preventDefault();
    if (typeof bloquearBovedaAhora === 'function') bloquearBovedaAhora();
  }
  else if ((k === 'd' || e.code === 'KeyD') && e.shiftKey && !e.altKey) {
    e.preventDefault();
    const cwdGit = (x && E.vista.tipo === 'hilos' ? x.cwd : null) || X?.sel || x?.cwd;
    if (cwdGit && typeof abrirDiffGit === 'function') abrirDiffGit(cwdGit, x || null);
    else tostada('Abre un proyecto o chat Git para ver sus cambios (git diff)');
  }
  else if (k === 'm' && e.altKey && !e.shiftKey) {
    if (E.vista.tipo === 'flujos' && typeof FL !== 'undefined' && FL.sel && typeof minimizarTabFlujo === 'function') {
      e.preventDefault();
      minimizarTabFlujo(FL.sel);
    } else if (x && E.vista.tipo === 'hilos' && typeof minimizarHilo === 'function') {
      e.preventDefault();
      minimizarHilo(x);
    }
  }
  else if (k === 't' && e.shiftKey && !e.altKey) {
    e.preventDefault();
    if (typeof restaurarUltimoCierreReciente === 'function') {
      restaurarUltimoCierreReciente().then((ok) => {
        if (!ok) tostada('No hay subagentes ni pestañas cerradas recientemente', 2200);
      });
    } else if (x && typeof restaurarRamaCerrada === 'function') {
      restaurarRamaCerrada(x).then((ok) => {
        if (!ok) tostada('No hay subagentes cerrados recientemente en esta pestaña', 2200);
      });
    }
  }
  else if (k === 'w') {
    e.preventDefault();
    if (!$('#panel').classList.contains('oculto')) cerrarVista();
    else if (E.vista.tipo === 'flujos' && typeof FL !== 'undefined' && FL.sel && typeof cerrarTabFlujo === 'function') cerrarTabFlujo(FL.sel);
    else if (x && E.vista.tipo === 'hilos') cerrarHilo(x, { desdeCabecera: true });
  }
  else if (k === '\\' || e.code === 'Backslash') { e.preventDefault(); alternarDivision(e.shiftKey); }
  else if ((k === '=' || k === '+') && e.altKey) { e.preventDefault(); cambiarEscalaDivision(0.06); }
  else if (k === '-' && e.altKey) { e.preventDefault(); cambiarEscalaDivision(-0.06); }
  else if (k === '=' || k === '+') { e.preventDefault(); if (zoomVisor(0.1)) return; if (E.vista.tipo === 'flujos' && typeof zoomLienzoFlujo === 'function') return zoomLienzoFlujo(0.14); cambiarEscala(0.06); }
  else if (k === '-') { e.preventDefault(); if (zoomVisor(-0.1)) return; if (E.vista.tipo === 'flujos' && typeof zoomLienzoFlujo === 'function') return zoomLienzoFlujo(-0.14); cambiarEscala(-0.06); }
  else if (k === '0') { e.preventDefault(); if (zoomVisor(0)) return; if (E.vista.tipo === 'flujos' && typeof ajustarLienzoFlujo === 'function') return ajustarLienzoFlujo(); cambiarEscala(0); }
  else if (/^[1-9]$/.test(k) && !e.shiftKey && !e.altKey) {
    const ids = [...E.hilos.values()]
      .filter((h) => !h.minimizado && !(typeof esHiloInternoDeFlujo === 'function' && esHiloInternoDeFlujo(h)) && !(typeof esHiloRama === 'function' && esHiloRama(h)))
      .map((h) => h.id);
    const id = ids[+k - 1];
    if (id !== undefined) { e.preventDefault(); if (E.activo !== id) E._anterior = E.activo; mostrarHilo(id); }
  } else if ((e.code === 'BracketLeft' || e.code === 'BracketRight') && e.altKey && !e.shiftKey) {
    const m = x && typeof mainDeHilo === 'function' ? mainDeHilo(x) : null;
    const grupo = m ? [m, ...(typeof ramasDeMain === 'function' ? ramasDeMain(m) : [])] : [];
    if (grupo.length > 1) {
      e.preventDefault();
      const act = typeof hiloActivoEnTab === 'function' ? hiloActivoEnTab(m) : m;
      const idx = Math.max(0, grupo.findIndex((h) => h.id === act?.id));
      const sig = grupo[(idx + (e.code === 'BracketRight' ? 1 : -1) + grupo.length) % grupo.length];
      seleccionarRamaEnTab(m, sig.id);
    }
  } else if ((e.code === 'BracketLeft' || e.code === 'BracketRight') && e.shiftKey) {
    e.preventDefault();
    const ids = [...E.hilos.values()]
      .filter((h) => !h.minimizado && !(typeof esHiloInternoDeFlujo === 'function' && esHiloInternoDeFlujo(h)) && !(typeof esHiloRama === 'function' && esHiloRama(h)))
      .map((h) => h.id);
    if (!ids.length) return;
    const i = ids.indexOf(E.activo);
    mostrarHilo(ids[(i + (e.code === 'BracketRight' ? 1 : -1) + ids.length) % ids.length]);
  }
});

document.addEventListener('click', (e) => {
  const img = e.target.closest('img.miniatura, .p-cuerpo img');
  if (img) { $('#visor-img').src = img.src; $('#visor').classList.remove('oculto'); return; }
  return abrirEnlaceDeChat(e);
}, true);
$('#visor').addEventListener('click', () => $('#visor').classList.add('oculto'));

let tFocoChats = 0;
let tFocoSkills = 0;
addEventListener('focus', () => {
  E.enfocada = true;
  if (E.restaurandoPestanas || document.body.classList.contains('boveda-bloqueada')) return;
  const ahora = Date.now();
  if (ahora - tFocoChats > 25e3) {
    tFocoChats = ahora;
    recargarChats();
  }

  if (ahora - tFocoSkills > 60e3) {
    tFocoSkills = ahora;
    const cwd = (typeof hiloActual === 'function' && hiloActual()?.cwd) || X?.sel || null;
    invoke('skills_sincronizar', { cwd }).then((r) => { if (r?.creadas || r?.actualizadas) SK.lista = []; }).catch(() => {});
  }
  if (E.cuentaGemini?.harness === 'antigravity' && ahora - (CUOTA.tGemini || 0) > 60e3) refrescarAntigravity();
});
addEventListener('blur', () => {
  if (document.activeElement?.tagName === 'IFRAME') {
    document.activeElement.addEventListener('mouseleave', () => window.focus(), { once: true });
    return;
  }
  E.enfocada = false;
});

function recuperarSesionLegadaC12(datos, conversaciones) {
  const pestañas = datos.pestanas;
  if (!Array.isArray(pestañas)) return;
  const sesiones = Object.entries(datos.chatIdsPorSesionNativa || {});
  const dueños = datos.chatIdsConBorrador || {};
  const fichas = Object.values(conversaciones?.convs || {});
  for (const p of pestañas) {
    const { chatId, traspaso } = p || {};
    if (!chatId || p.id !== chatId || p.nuevoSinSesion !== true || p.conv || p.forkPendiente || p.motorSinIdentidad
      || p.proveedor !== 'codex' || (p.actual && p.actual !== 'codex')
      || typeof traspaso !== 'string'
      || !traspaso.startsWith('[Contexto: la sesión nativa anterior de Codex ya no estaba disponible; continúa esta conversación desde su diario:]')) continue;

    const vinculadas = sesiones.filter(([, proveedores]) => proveedores?.codex === chatId);
    if (vinculadas.length !== 1) continue;
    const [[nativa, proveedores]] = vinculadas;
    if (dueños[nativa] !== chatId || Object.values(proveedores).some((dueño) => dueño !== chatId)
      || pestañas.some((otra) => otra !== p && (otra.chatId === chatId || otra.id === nativa || otra.conv === nativa
        || otra.sesiones?.codex?.id === nativa))) continue;

    const coincidencias = fichas.filter((f) => f?.sesiones?.codex?.id === nativa);
    if (coincidencias.length > 1) continue;
    const [ficha] = coincidencias;
    if ((ficha && (!ficha.id || ficha.esRamaFork || ficha.esNodoFlujo || ficha.activo !== 'codex'
      || [ficha.chatId, dueños[ficha.id]].some((dueño) => dueño && dueño !== chatId)))
      || fichas.some((f) => f?.id === nativa && f !== ficha)) continue;

    const envios = datos.enviosPendientesPorChat?.[chatId];
    if (!Array.isArray(envios)) continue;
    const anterior = envios.find((e) => e?.id && e.canal === 'directo' && e.estado === 'sin_confirmar'
      && e.textoVisible && traspaso.includes(e.textoVisible));
    if (!anterior) continue;
    const posteriores = envios.slice(envios.indexOf(anterior) + 1).filter((e) => e?.id && e.canal === 'directo'
      && e.id !== anterior.id && e.estado === 'pendiente' && e.traspaso === traspaso
      && typeof e.textoMotorExpandido === 'string'
      && e.textoMotorExpandido.startsWith(expandirPegados(e, `${traspaso}\n\n---\n\n`)));
    if (!posteriores.length) continue;

    const destino = ficha?.id || nativa;
    const colision = fichas.some(f => f && f !== ficha && (f.id === destino
      || Object.values(f.sesiones || {}).some(s => s?.id === destino || s?.id === nativa)));
    if (colision || (typeof idCanonico === 'function' && idCanonico(destino) !== destino)
      || E.chats?.some(c => c.id === destino && ((c.chatId && c.chatId !== chatId)
        || (c.proveedor && c.proveedor !== 'codex')))) {
      anterior.conciliacionC12 = true;
      continue;
    }
    p.id = destino;
    if (ficha) p.conv = ficha.id;
    delete p.nuevoSinSesion;
    delete p.traspaso;
    if (ficha?.traspaso === traspaso) delete ficha.traspaso;

    anterior.conciliacionC12 = true;
    for (const e of posteriores) e.omitirTraspasoC12 = true;
  }
}

(async () => {
  const i = await llamar('inicio');
  if (typeof inicializarEstadoAuthArranque === 'function' && inicializarEstadoAuthArranque(i.auth_estado, !i.auth_estado?.bloqueada)) {
    return;
  }
  E.home = i.home;
  E.gestorCli = !!i.gestor_cli;
  E.respaldosRolLocales = i.respaldos_rol != null;
  if (i.respaldos_rol === 'recuperado') {
    tostada('Se interrumpió la eliminación de un flujo. Se reanudaron sus respaldos. Revisa las copias anteriores en la papelera.', 8000);
  } else if (i.respaldos_rol === 'pendiente') {
    tostada('No se pudo confirmar el estado de algunos respaldos de flujo. Revisa la papelera antes de continuar.', 8000);
  }
  E.nuevoUsuario = !!i.nuevo_usuario;
  if (!i.datos || typeof i.datos !== 'object' || Array.isArray(i.datos) || i.auth_estado?.bloqueada) return;
  E.datos = Object.assign(E.datos, i.datos);
  E.preferenciasPendientes = false;

  if (E.datos.modo === MODO_SIN_PREGUNTAR && !autonomiaTotal()) fijarPref('modo', 'default');
  degradarModosHeredadosDeFlujos();

  let migroListas = false;
  for (const k of ['colapsados', 'expandidos']) {
    const v = E.datos[k];
    if (v && !Array.isArray(v) && typeof v === 'object') {
      E.datos[k] = Object.keys(v).filter((r) => v[r]);
      migroListas = true;
    }
  }
  if (migroListas) guardar();
  E.enfocada = document.hasFocus();
  if (typeof sincronizarFlagsNucleo === 'function') sincronizarFlagsNucleo();
  if (typeof hidratarConversaciones === 'function') hidratarConversaciones(i.conversaciones);
  if (i.vista_rapida?.raices) E._raices = Object.assign(E._raices || {}, i.vista_rapida.raices);

  aplicarSkin(pref('skin', 'prettycode'));
  document.body.classList.toggle('sin-lateral', ANGOSTO.matches || !!pref('lateralOculto', false));
  document.querySelectorAll('[data-lateral]').forEach((b) => { b.innerHTML = IC.lateral; });
  aplicarEscala();
  if (typeof cargarTerminales === 'function') cargarTerminales();
  if (typeof actualizarInsigniaNuevoChat === 'function') actualizarInsigniaNuevoChat();
  document.querySelectorAll('#pie-lateral [data-ir]').forEach((b) => { b.innerHTML = IC[{ explorador: 'explorar', skills: 'skills', flujos: 'flujo', reuniones: 'reuniones', ajustes: 'ajustes' }[b.dataset.ir]]; });
  if (E.datos.modelo !== undefined && E.datos['modelo:claude'] === undefined) {
    if (/^claude|^(fable|opus|sonnet|haiku)$/.test(E.datos.modelo || '')) fijarPref('modelo:claude', E.datos.modelo);
  }

  const esInstalacionVirgen = (E.nuevoUsuario && !pref('onboardingCompletado', false)) || E.datos.onboardingCompletado === false;
  if (esInstalacionVirgen) {
    if (E.nuevoUsuario) {
      try { localStorage.clear(); } catch (_) {}
      E.datos.provClaude = false;
      E.datos.provCodex = false;
      E.datos.provGemini = false;
    }
    E.datos.onboardingCompletado = false;
    document.body.classList.add('en-onboarding-inicial');
  }

  if (!esInstalacionVirgen) {
    if (i.cache_estado && typeof hidratarCacheEstado === 'function') {
      hidratarCacheEstado(i.cache_estado);
      if (typeof pintarCuota === 'function') pintarCuota();
      if (typeof actualizarInsigniaNuevoChat === 'function') actualizarInsigniaNuevoChat();
    }
    if (Array.isArray(i.vista_rapida?.chats) && i.vista_rapida.chats.length) {
      aplicarListaChats(i.vista_rapida.chats);
    } else if (Object.keys(CONV.datos.convs || {}).length) {
      aplicarListaChats([]);
    }
  }

  const ini = pref('carpetaInicio', '');

  if (typeof cargarColasPersistidas === 'function') await cargarColasPersistidas();
  if (!esInstalacionVirgen) {
    recuperarSesionLegadaC12(E.datos, i.conversaciones);
    migrarRedactoresConIdentidad();
    guardar();
  }

  const delDaemon = esInstalacionVirgen ? null : await pedirHidratacionDaemon();
  reservarSesionesDelDaemon(delDaemon);
  const basePerdidos = seqsConocidos();
  const habiaPestanas = esInstalacionVirgen ? false : await restaurarPestanas();
  E.restaurandoPestanas = false;
  if (!esInstalacionVirgen && typeof seguirVoz === 'function') void seguirVoz();
  const alojados = new Set((delDaemon?.motoresAlojados || delDaemon?.claudeAlojados || []).map((m) => String(m.hiloId)));
  for (const s of delDaemon?.sesiones || []) {
    if (alojados.has(String(s.sesionId))) continue;
    const x = pestanaDeMotor(s.sesionId);
    if (x && (s.convId === undefined || s.convId === convIdDePestana(x))) aplicarSesionDaemon(x, s);
  }
  if (!habiaPestanas && !esInstalacionVirgen) {
    const fav0 = pref('favCarpetas', [])[0];
    const destino = fav0 || (ini ? ini.replace(/^~/, E.home) : E.home);
    nuevoHilo(destino);
  }

  if (esInstalacionVirgen && typeof iniciarPrimeraInstalacion === 'function') {
    const pProvsVirgen = detectarProveedores().then(() => { actualizarCuota(true); }).catch(() => {});
    await iniciarPrimeraInstalacion(pProvsVirgen);
    return;
  }

  const pChats = recargarChats();
  const pProvs = detectarProveedores().then(() => {
    if (PROV.codex.disponible) recargarChats();
    actualizarCuota(false);
  }).finally(async () => {
    if (typeof rehidratarEndpointsFlujosV2 === 'function') await rehidratarEndpointsFlujosV2();
    if (typeof rehidratarFlujosPersistidosArranque === 'function') await rehidratarFlujosPersistidosArranque();
    await aplicarHidratacionDaemon(delDaemon, basePerdidos);

    NUCLEO.listo = true;
    if (typeof iniciarOta === 'function') iniciarOta();
    programarSyncNucleo();
    if (habiaPestanas && typeof reanudarTrasReinicio === 'function') await reanudarTrasReinicio();
    if (typeof restaurarPausasCuota === 'function') restaurarPausasCuota();
  });

  if (!i.claude) {
    pProvs.then(() => { if (!provDisponibles().length) tostada('Conecta al menos un proveedor en Ajustes › Proveedores', 7000); });
  }
  if (typeof iniciarMotorSalasUi === 'function') iniciarMotorSalasUi();
  await Promise.allSettled([pChats, pProvs]);

  if (typeof verificarPermisosPendientesArranque === 'function') {
    setTimeout(() => verificarPermisosPendientesArranque().catch(() => {}), 320);
  }
})();

function alternarLateral() {
  const oculto = !document.body.classList.contains('sin-lateral');
  document.body.classList.toggle('sin-lateral', oculto);
  if (!ANGOSTO.matches) fijarPref('lateralOculto', oculto);
}

const ANGOSTO = matchMedia('(max-width: 640px)');
const cajonAbierto = () => ANGOSTO.matches && !document.body.classList.contains('sin-lateral');
const cerrarCajon = () => document.body.classList.add('sin-lateral');
ANGOSTO.addEventListener('change', () => {
  document.body.classList.toggle('sin-lateral', ANGOSTO.matches || !!pref('lateralOculto', false));
});
document.addEventListener('click', (e) => {
  if (!cajonAbierto() || e.target.closest('[data-lateral], #menu, #menu-select, #velo, #fondo-dialogo')) return;

  if (!e.target.closest('#lateral')) { e.preventDefault(); e.stopPropagation(); cerrarCajon(); return; }
  if (e.target.closest('.chat-item, .flujo-item, [data-ir], #nuevo')) requestAnimationFrame(cerrarCajon);
}, true);
document.addEventListener('keydown', (e) => {
  if (e.key === 'Escape' && cajonAbierto() && $('#menu').classList.contains('oculto')) { e.stopPropagation(); cerrarCajon(); }
}, true);
document.addEventListener('click', (e) => { if (e.target.closest('[data-lateral]')) alternarLateral(); });
