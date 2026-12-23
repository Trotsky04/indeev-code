/* Ramas dentro de una conversación. */

const esHiloRama = (x) => !!x?.esRama;
const prefijoConvRama = (m) => String(m?.conv || m?.id || 'main').replace(/[^A-Za-z0-9_-]/g, '').slice(0, 24) || 'main';

function mainDeHilo(x) {
  if (!x) return null;
  if (!x.esRama) return x;
  return (x.padreHiloId != null && E.hilos.get(x.padreHiloId)) || x;
}

function idTabRaiz(x) {
  const m = mainDeHilo(x);
  return m ? m.id : x?.id;
}

function hiloActivoEnTab(main) {
  const m = mainDeHilo(main);
  if (!m) return null;
  if (m.ramaVistaId && m.ramaVistaId !== m.id) {
    const r = E.hilos.get(m.ramaVistaId);
    if (r && r.padreHiloId === m.id) return r;
  }
  m.ramaVistaId = m.id;
  return m;
}

function hiloVisibleEnPane(x) {
  const m = mainDeHilo(x);
  return !!m && hiloActivoEnTab(m)?.id === x.id;
}

function panelesRamasEnPantalla(main) {
  const m = mainDeHilo(main);
  if (!m || !m.divRamas?.activa) return [];
  if (!m.ventanaChat && (E.visibles || []).length > 1) return [];
  const ramas = ramasDeMain(m);
  if (!ramas.length) {
    m.divRamas.activa = false;
    return [];
  }
  const validos = new Map([[m.id, m], ...ramas.map((r) => [r.id, r])]);
  const ids = (m.divRamas.ids || []).filter((id) => validos.has(id)).slice(0, 4);
  if (ids.length < 2) {
    const foco = hiloActivoEnTab(m)?.id || m.id;
    const pareja = foco !== m.id
      ? foco
      : ((m._anteriorRamaId && validos.has(m._anteriorRamaId) && m._anteriorRamaId !== m.id)
        ? m._anteriorRamaId
        : ramas[ramas.length - 1].id);
    const sem = [...new Set([m.id, pareja])];
    m.divRamas.ids = sem;
    return sem.map((id) => validos.get(id)).filter(Boolean);
  }
  m.divRamas.ids = ids;
  return ids.map((id) => validos.get(id)).filter(Boolean);
}

function alternarDivisionRamas(main, forzar = null) {
  const m = mainDeHilo(main);
  if (!m) return;
  if (!m.ventanaChat && (E.visibles || []).length > 1) {
    return tostada('Vuelve a un solo chat (⌘⇧\\) para dividir internamente con sus subagentes', 2800);
  }
  const ramas = ramasDeMain(m);
  if (!ramas.length) return tostada('Crea primero un subagente o sala en esta pestaña para dividir la pantalla', 2600);
  const st = (m.divRamas ||= { activa: false, ids: [], presetPorN: {}, pesos: {} });
  const validos = new Set([m.id, ...ramas.map((r) => r.id)]);

  if (forzar === 'sumar' && st.activa) {
    const actuales = (st.ids || []).filter((id) => validos.has(id));
    const libre = [m.id, ...ramas.map((r) => r.id)].find((id) => !actuales.includes(id));
    if (!libre) return tostada('Ya están en pantalla todos los subagentes de esta pestaña', 2200);
    if (actuales.length >= 4) return tostada('Máximo 4 paneles en pantalla dividida', 2200);
    st.ids = [...actuales, libre];
    m.ramaVistaId = libre;
    pintarBarraRamasGrupo(m);
    if (!m.ventanaChat) colocarPaneles();
    pintarTiras();
    if (m.conv) persistirMetadatosRamas(m);
    return;
  }

  const encender = forzar !== null ? !!forzar : !st.activa;
  st.activa = encender;
  if (encender) {
    const foco = hiloActivoEnTab(m)?.id || m.id;
    const pareja = foco !== m.id
      ? foco
      : ((m._anteriorRamaId && validos.has(m._anteriorRamaId) && m._anteriorRamaId !== m.id)
        ? m._anteriorRamaId
        : ramas[ramas.length - 1].id);
    st.ids = [...new Set([m.id, pareja])].slice(0, 2);
  } else {
    st.ids = [];
  }
  pintarBarraRamasGrupo(m);
  if (!m.ventanaChat) colocarPaneles();
  pintarTiras();
  if (m.conv) persistirMetadatosRamas(m);
}

function alternarPinRamaEnDivision(main, hiloId) {
  const m = mainDeHilo(main);
  if (!m) return;
  if (!m.ventanaChat && (E.visibles || []).length > 1) {
    return seleccionarRamaEnTab(m, hiloId);
  }
  const ramas = ramasDeMain(m);
  const validos = new Set([m.id, ...ramas.map((r) => r.id)]);
  if (!validos.has(hiloId)) return;
  const st = (m.divRamas ||= { activa: true, ids: [], presetPorN: {}, pesos: {} });
  if (!st.activa) {
    const focoActual = hiloActivoEnTab(m)?.id || m.id;
    st.activa = true;
    st.ids = [...new Set([focoActual, hiloId])].slice(0, 4);
    if (st.ids.length < 2) st.ids = [...new Set([m.id, ...ramas.map((r) => r.id)])].slice(0, 2);
  } else if (st.ids.includes(hiloId)) {
    const resto = st.ids.filter((id) => id !== hiloId);
    if (resto.length < 2) {
      st.activa = false;
      st.ids = resto;
      if (resto[0]) m.ramaVistaId = resto[0];
    } else {
      st.ids = resto;
      if (m.ramaVistaId === hiloId) m.ramaVistaId = resto[0];
    }
  } else if (st.ids.length < 4) {
    st.ids = [...st.ids, hiloId];
    m.ramaVistaId = hiloId;
  } else {
    tostada('Máximo 4 paneles en pantalla · desmarca uno primero', 2200);
    return;
  }
  pintarBarraRamasGrupo(m);
  if (!m.ventanaChat) colocarPaneles();
  pintarTiras();
  if (m.conv) persistirMetadatosRamas(m);
}

function fijarPresetDivisionRamas(main, presetId) {
  const m = mainDeHilo(main);
  if (!m || typeof PRESETS_DIVISION === 'undefined' || !PRESETS_DIVISION[presetId]) return;
  const pr = PRESETS_DIVISION[presetId];
  const st = (m.divRamas ||= { activa: true, ids: [], presetPorN: {}, pesos: {} });
  (st.presetPorN ||= {})[pr.n] = presetId;
  pintarBarraRamasGrupo(m);
  if (!m.ventanaChat) colocarPaneles();
  pintarTiras();
  if (m.conv) persistirMetadatosRamas(m);
}

function ramasDeMain(main) {
  const m = mainDeHilo(main);
  if (!m) return [];
  m.ramasIds = (m.ramasIds || []).filter((id) => {
    const r = E.hilos.get(id);
    return r && r.esRama && r.padreHiloId === m.id;
  });
  return m.ramasIds.map((id) => E.hilos.get(id)).filter(Boolean);
}

function claseLuzGrupoTab(main) {
  const m = mainDeHilo(main);
  if (!m) return '';
  const todos = [m, ...ramasDeMain(m)];
  if (todos.some((h) => h.permisos?.size || h.pausaCuota)) return 'espera';
  if (todos.some((h) => h.atencion?.tipo === 'error')) return 'error';
  if (todos.some((h) => h.estado === 'trabajando' || h.estado === 'arrancando')) return 'trabajando';
  if (todos.some((h) => h.atencion?.tipo === 'listo')) return 'listo-nuevo';
  if (todos.some((h) => h.estado === 'activo')) return 'activo';
  return '';
}

function rolRamaParaInicio(x) {
  if (!x || x.flujo || x.efimero) return null;
  const m = mainDeHilo(x);
  const ramas = ramasDeMain(m);
  if (x.esRama) {
    const hermanas = ramas
      .filter((r) => r.id !== x.id)
      .map((r) => `#${r.ramaIndice} «${r.ramaNombre}» (${PROV[r.proveedor]?.nombre || r.proveedor})`)
      .join(', ');
    return {
      es_rama: true,
      sistema: `[Subagente on-demand / Rama #${x.ramaIndice} «${x.ramaNombre}» (${x.ramaModo === 'fork' ? 'Fork del hilo principal' : 'En blanco sobre el mismo proyecto'})]\n`
        + `- Perteneces al hilo principal «${m?.titulo || 'Main'}» dentro de la misma pestaña. Total de ramas actuales del hilo principal: ${ramas.length}${hermanas ? ` (hermanas: ${hermanas})` : ''}.\n`
        + `- Como eres una rama, NO puedes crear sub-ramas.\n`
        + `- Dispones del servidor MCP nativo \`ramas\` (\`mcp__ramas__listar_ramas\`, \`mcp__ramas__leer_rama\`, \`mcp__ramas__solicitar_trabajo\`) para consultar el contexto de \`"main"\` o de otras ramas (\`"#1"\`, \`"#2"\`) y para entregar o solicitar trabajo.`,
    };
  }
  if (!ramas.length) return null;
  const descRamas = `Tienes actualmente ${ramas.length} rama${ramas.length === 1 ? '' : 's'} on-demand en tu pestaña: ${ramas.map((r) => {
    const etModo = r.esSalaHost
      ? `sala compartida Host${r.salaEstado?.publico ? ' PÚBLICA' : ' privada'}`
      : r.esSalaInvitado
        ? `sala compartida Invitado${r.salaOffline ? ' OFFLINE (histórico)' : ' conectada PQ'}`
        : `${r.ramaModo}, ${PROV[r.proveedor]?.nombre || r.proveedor}`;
    return `#${r.ramaIndice} «${r.ramaNombre}» (${etModo})`;
  }).join(', ')}.`;
  return {
    es_rama: false,
    sistema: `[Coordinación de ramas on-demand en la misma pestaña]\n`
      + `- Eres el hilo principal (\`main\`). ${descRamas}\n`
      + `- Cuentas con el servidor MCP nativo \`ramas\`: \`mcp__ramas__listar_ramas\`, \`mcp__ramas__crear_rama\` (modo \`"blanco"\` o \`"fork"\`), \`mcp__ramas__solicitar_trabajo\` y \`mcp__ramas__leer_rama\` para coordinarte con tus ramas sin abrir otras pestañas.`,
  };
}

function pintarBarraRamasGrupo(x) {
  const m = mainDeHilo(x);
  if (!m) return;
  const ramas = ramasDeMain(m);
  if (typeof pintarActividadHilo === 'function') pintarActividadHilo(m);
  if (m.ventanaChat?.marco) return pintarGrupoPanel(m);
  const todos = [m, ...ramas];
  const vista = hiloActivoEnTab(m);
  const chatsDivididos = (E.visibles || []).length > 1;
  const enPantalla = panelesRamasEnPantalla(m);
  const idsEnPantalla = new Set(enPantalla.map((p) => p.id));
  const splitInterno = !chatsDivididos && enPantalla.length > 1;
  const cfgPreset = (splitInterno && typeof resolverConfigDivisionActiva === 'function')
    ? resolverConfigDivisionActiva('ramas', enPantalla.length, m)
    : null;
  const presetsDisp = (splitInterno && typeof presetsParaN === 'function')
    ? presetsParaN(enPantalla.length)
    : [];

  const barraGlobal = $('#barra-ramas-global');

  const activoEnTab = E.activo != null ? E.hilos.get(E.activo) : null;
  const tabActivoEsDeM = E.activo === m.id || (!!activoEnTab && mainDeHilo(activoEnTab)?.id === m.id);
  const esTabUnicoActivo = E.vista?.tipo === 'hilos' && !chatsDivididos && tabActivoEsDeM && !!barraGlobal;

  for (const h of todos) {
    const barraVisible = h.ui?.barraRamas;
    if (barraVisible && !barraVisible.classList.contains('oculto') && barraVisible.offsetParent !== null) {
      const pistaViva = barraVisible.querySelector('.br-pista');
      if (pistaViva) m._scrollBarraRamas = pistaViva.scrollLeft;
    }
  }
  if (barraGlobal && !barraGlobal.classList.contains('oculto') && barraGlobal.offsetParent !== null && barraGlobal.dataset.mainId === String(m.id)) {
    const pistaGlobalViva = barraGlobal.querySelector('.br-pista');
    if (pistaGlobalViva) m._scrollBarraRamas = pistaGlobalViva.scrollLeft;
  }

  if (!ramas.length) {
    if (esTabUnicoActivo || barraGlobal?.dataset.mainId === String(m.id)) {
      barraGlobal.classList.add('oculto');
      barraGlobal.innerHTML = '';
      delete barraGlobal.dataset.mainId;
    }
    for (const h of todos) {
      const barra = h.ui?.barraRamas;
      if (!barra) continue;
      barra.classList.add('oculto');
      barra.innerHTML = '';
    }
    return;
  }

  const mainFoco = vista.id === m.id;
  const mainPin = splitInterno && idsEnPantalla.has(m.id);
  const luzM = typeof claseLuz === 'function' ? claseLuz(m) : '';
  const htmlMain = `<div class="rama-pill es-main${mainFoco ? ' on' : ''}${mainPin ? ' en-split' : ''}" data-rama-ver="${m.id}" title="Hilo principal · ${esc(m.titulo)} · clic para ver, ⇧-clic para sumar a vista dividida">
    <span class="luz ${luzM || 'activo'}"></span>
    <span class="rp-nom">Principal</span>
  </div>`;

  const htmlRamas = ramas.map((r) => {
    const on = vista.id === r.id;
    const pin = splitInterno && idsEnPantalla.has(r.id);
    const luzR = typeof claseLuz === 'function' ? claseLuz(r) : '';
    const esHost = !!r.esSalaHost;
    const esInv = !!r.esSalaInvitado;
    const pubHost = esHost && !!r.salaEstado?.publico;
    const offInv = esInv && !!r.salaOffline;
    const mod = esInv
      ? (offInv ? 'Offline' : 'Cifrado PQ')
      : ((typeof nombreModeloChat === 'function' && modeloActivoId(r) ? nombreModeloChat(r.proveedor, modeloActivoId(r)) : '') || PROV[r.proveedor]?.nombre || r.proveedor);
    const icModo = esHost ? IC.escudo : esInv ? IC.compartir : (r.ramaModo === 'fork' ? IC.rama : IC.nodoBlanco);
    const clsTipo = esHost
      ? ` es-sala-host${pubHost ? ' sala-on' : ' sala-off'}`
      : esInv
        ? ` es-sala-invitado${offInv ? ' sala-offline' : ' sala-pq'}`
        : (r.ramaModo === 'fork' ? ' es-fork' : ' es-blanco');
    const tipModo = esHost
      ? `Sala Compartida Host (${pubHost ? 'Público ON' : 'Privado OFF'})`
      : esInv
        ? `Sala Invitado (${offInv ? 'Offline · Histórico' : 'Conectado PQ'})`
        : (r.ramaModo === 'fork' ? 'Fork del principal' : 'En blanco');
    const tagSala = esHost
      ? `<span class="rp-sala-tag ${pubHost ? 'on' : 'off'}">${pubHost ? 'ON' : 'OFF'}</span>`
      : esInv
        ? `<span class="rp-sala-tag ${offInv ? 'off' : 'pq'}">${offInv ? 'OFF' : 'PQ'}</span>`
        : '';
    return `<div class="rama-pill${on ? ' on' : ''}${pin ? ' en-split' : ''}${clsTipo}" data-rama-ver="${r.id}" title="Rama #${r.ramaIndice} (${tipModo}) · ${esc(r.ramaNombre)} · ${esc(mod)} · clic para ver, ⇧-clic para sumar al lado, clic derecho para más opciones">
      <span class="luz ${esInv ? (offInv ? '' : 'activo') : luzR}"></span>
      <span class="rp-modo">${icModo}</span>
      <span class="rp-nom">#${r.ramaIndice} ${esc(r.ramaNombre)}</span>
      ${tagSala}
      <button type="button" class="rp-cerrar" data-rama-cerrar="${r.id}" title="Archivar este subagente (⌘⇧T para reabrir)">${IC.cerrar}</button>
    </div>`;
  }).join('');

  const htmlControlesSplit = chatsDivididos
    ? ''
    : `<div class="br-split-bar">
        ${ presetsDisp.length && splitInterno ? `<div class="br-presets" role="group" aria-label="Distribución de paneles">${presetsDisp.map((pr) => `<button type="button" class="br-preset-btn${cfgPreset?.presetId === pr.id ? ' on' : ''}" data-rama-preset="${m.id}:${pr.id}" title="${esc(pr.etiqueta)}">${typeof iconoPresetDivision === 'function' ? iconoPresetDivision(pr.id) : IC.rejilla}</button>`).join('')}</div>` : '' }
        <button type="button" class="rama-pill rama-split-btn${splitInterno ? ' on salir-split' : ''}" data-rama-split="${m.id}" title="${splitInterno ? 'Volver a 1 solo panel (⌘⇧\\) · ⇧-clic suma otro panel' : 'Ver lado a lado en pantalla dividida (50 / 50)'}">${splitInterno ? IC.cerrar : IC.dividir}<span>${splitInterno ? 'Salir' : 'Dividir'}</span></button>
      </div>`;

  const btnMas = `<button type="button" class="rama-pill rama-add" data-rama-nueva="${m.id}" title="Crear otro subagente o Sala Compartida en esta pestaña">${IC.mas}</button>`;
  const htmlPills = `${htmlMain}${htmlRamas}`;
  const htmlAcciones = `${htmlControlesSplit}${btnMas}`;

  const montarEnBarra = (barra, esGlobal = false) => {
    barra.classList.remove('oculto');
    if (esGlobal) barra.dataset.mainId = String(m.id);
    let pista = barra.querySelector('.br-pista');
    let accionesDer = barra.querySelector('.br-acciones-der');
    if (!pista || !accionesDer) {
      barra.innerHTML = '<div class="br-pista"></div><div class="br-acciones-der"></div>';
      pista = barra.querySelector('.br-pista');
      accionesDer = barra.querySelector('.br-acciones-der');
      vincularRuedaHorizontal(pista);
      pista.addEventListener('scroll', () => {
        const ownerId = esGlobal ? +barra.dataset.mainId : m.id;
        const owner = E.hilos.get(ownerId) || m;
        if (!barra.classList.contains('oculto') && barra.offsetParent !== null) {
          owner._scrollBarraRamas = pista.scrollLeft;
        }
      }, { passive: true });
    }
    const slObjetivo = typeof m._scrollBarraRamas === 'number' ? m._scrollBarraRamas : pista.scrollLeft;
    if (typeof reconciliarPistaHorizontal === 'function') {
      reconciliarPistaHorizontal(pista, htmlPills, slObjetivo);
    } else {
      pista.innerHTML = htmlPills;
      pista.scrollLeft = slObjetivo;
    }
    if (accionesDer._htmlPrevio !== htmlAcciones) {
      accionesDer._htmlPrevio = htmlAcciones;
      accionesDer.innerHTML = htmlAcciones;
    }
  };

  if (esTabUnicoActivo) {
    for (const h of todos) {
      h.ui?.barraRamas?.classList.add('oculto');
    }
    montarEnBarra(barraGlobal, true);
    return;
  }

  if (barraGlobal && (chatsDivididos || barraGlobal.dataset.mainId === String(m.id))) {
    barraGlobal.classList.add('oculto');
  }

  for (const h of todos) {
    const barra = h.ui?.barraRamas;
    if (!barra) continue;
    montarEnBarra(barra, false);
  }
}

function seleccionarRamaEnTab(mainOrRama, targetId = null, { sumar = false } = {}) {
  const m = mainDeHilo(mainOrRama);
  if (!m) return;
  if (!m.ventanaChat && m.minimizado) m.minimizado = false;
  const focoPrevio = hiloActivoEnTab(m)?.id || m.id;
  const destinoId = targetId != null ? +targetId : (mainOrRama.esRama ? mainOrRama.id : m.id);
  const destino = destinoId === m.id ? m : E.hilos.get(destinoId);
  if (!destino || (destino !== m && destino.padreHiloId !== m.id)) return;
  if (destino.atencion) destino.atencion = null;
  if (destino.porCargar) cargarHistorial(destino, destino.porCargar);
  if (focoPrevio !== destino.id && focoPrevio !== m.id) {
    m._anteriorRamaId = focoPrevio;
  } else if (destino.id !== m.id) {
    m._anteriorRamaId = destino.id;
  }
  m.ramaVistaId = destino.id;
  if (m.divRamas?.activa && (m.ventanaChat || (E.visibles || []).length <= 1)) {
    const ids = [...(m.divRamas.ids || [])];
    if (!ids.includes(destino.id)) {
      if (sumar && ids.length < 4) {
        ids.push(destino.id);
      } else if (focoPrevio === m.id && destino.id !== m.id && ids.length === 2 && ids[0] === m.id) {
        ids[1] = destino.id;
      } else {
        const idxReemplazo = ids.indexOf(focoPrevio);
        if (idxReemplazo >= 0) ids[idxReemplazo] = destino.id;
        else if (ids.length) ids[ids.length - 1] = destino.id;
        else ids.push(m.id, destino.id);
      }
      m.divRamas.ids = [...new Set(ids)].slice(0, 4);
    }
  }
  if (m.ventanaChat?.marco) {
    pintarGrupoPanel(m, true);
    pintarEstado(destino);
    if (m.conv) void persistirMetadatosRamas(m);
    return;
  }
  const v = visibles();
  if (!v.includes(m.id)) {
    const idx = v.indexOf(E.activo);
    if (idx >= 0) v[idx] = m.id;
    else E.visibles = [m.id];
  }
  E.activo = m.id;
  pintarBarraRamasGrupo(m);
  irA('hilos');
  pintarEstado(destino);
  setTimeout(() => { ajustarTexto(destino); destino.ui?.texto?.focus(); }, 0);
}

function guardarSesionDeRama(r) {
  const m = E.hilos.get(r.padreHiloId);
  if (!m || !r.conv || !r.sessionId || E.hilos.get(r.id) !== r || !m.ramasIds?.includes(r.id)) return;
  persistirMetadatosRamas(m).catch(e => console.warn('Guardar sesión de rama', e));
}

async function persistirMetadatosRamas(main) {
  const m = mainDeHilo(main);
  if (!m || m.efimero || m.flujo) return;

  if (!m.conv) {
    const baseId = m.sessionId || `conv-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 7)}`;
    if (!CONV.datos.convs[baseId]) {
      CONV.datos.convs[baseId] = {
        id: baseId,
        cwd: m.cwd,
        titulo: m.titulo,
        activo: m.proveedor,
        sesiones: m.sessionId ? { [m.proveedor]: { id: m.sessionId, hastaSeq: m.ultimoSeq || 0 } } : {},
        tramos: [{ prov: m.proveedor, ts: Date.now() }],
        modelos: {},
        creado: Date.now(),
        modificado: Date.now(),
      };
    }
    m.conv = baseId;
  }
  const cMain = CONV.datos.convs[m.conv];
  if (!cMain) return;

  if (!m._ramasHidratadas && cMain.ramas?.length) await hidratarRamasDeMain(m);
  m._ramasHidratadas = true;
  const ramas = ramasDeMain(m);

  cMain.ramas = [...(m._ramasSinResolver || [])];
  for (const r of ramas) {
    if (!r.conv) {
      r.conv = `rama-${prefijoConvRama(m)}-${r.ramaIndice}-${Date.now().toString(36)}`;
    }
    if (r.ramaModo === 'fork') {
      const cr = CONV.datos.convs[r.conv] || {
        id: r.conv,
        cwd: r.cwd,
        creado: r.creadoRama || Date.now(),
        sesiones: {},
        tramos: [{ prov: r.proveedor, ts: Date.now() }],
        modelos: {},
      };
      aplicarNombreConversacion(cr, r, cr.renombradoMs ? cr.titulo : (r.ramaNombre || r.titulo));
      cr.activo = r.proveedor;
      cr.esRamaFork = true;
      cr.padreConvId = m.conv;
      cr.ramaIndice = r.ramaIndice;
      cr.ramaModo = 'fork';
      cr.modificado = r.actividad || cr.modificado || Date.now();
      if (r.modelo) (cr.modelos ||= {})[r.proveedor] = r.modelo;
      if (r.sessionId) (cr.sesiones ||= {})[r.proveedor] = { id: r.sessionId, hastaSeq: r.ultimoSeq || 0 };
      CONV.datos.convs[r.conv] = cr;
    }
    cMain.ramas.push({
      conv: r.conv,
      chatId: r.chatId,
      indice: r.ramaIndice,
      nombre: r.ramaNombre,
      modo: r.ramaModo,
      permisos: degradarModoPersistido(r.modo),
      proveedor: r.proveedor,
      modelo: r.modelo || '',
      esfuerzo: r.esfuerzo || '',
      sessionId: r.sessionId || null,
      sesiones: r.sesiones,
      creado: r.creadoRama || Date.now(),
      tipoSala: r.esSalaHost ? 'host' : (r.esSalaInvitado ? 'invitado' : undefined),
      salaId: r.salaId || undefined,
      salaEpoch: r.salaEstado?.epoch || r.salaEpoch || r.salaCfg?.epoch || undefined,
      salaWorkspace: r.esSalaHost ? r.cwd : undefined,
      salaCfg: r.salaCfg || undefined,
      salaBienvenida: r.salaBienvenida || undefined,
      salaSas: r.salaSas || undefined,
    });
  }
  if (m.divRamas) {
    const convs = (m.divRamas.ids || [])
      .map((id) => (id === m.id ? 'main' : E.hilos.get(id)?.conv))
      .filter(Boolean);
    cMain.divRamas = {
      activa: !!m.divRamas.activa && convs.length >= 2,
      convs,
      presetPorN: m.divRamas.presetPorN || {},
      pesos: m.divRamas.pesos || {},
    };
  } else {
    delete cMain.divRamas;
  }
  if (Array.isArray(m._ramasCerradasMem)) {
    cMain.ramasCerradas = m._ramasCerradasMem;
  }
  reindexarConversaciones();
  guardarConversaciones();
}

function sesionGuardadaDeRama(sp, prov) {
  const canonica = CONV.datos.convs[sp.conv]?.sesiones?.[prov]?.id;
  if (canonica) return canonica;
  if (sp.proveedor !== prov) return null;
  if (sp.sessionId) return sp.sessionId;
  if (sp.sesiones?.[prov]?.id) return sp.sesiones[prov].id;
  if (!sp.chatId || sp.tipoSala) return null;
  const clave = harnessDeSesion(prov);
  const ids = Object.entries(pref('chatIdsPorSesionNativa', {})).filter(([, tabla]) => tabla?.[clave] === sp.chatId);
  return ids.length === 1 ? ids[0][0] : null;
}

function permisosDeRama(m) {
  if (m.esSalaHost || m.esSalaInvitado || m.consultaActiva?.forzarModoPlan) return 'plan';
  return clamplearModoAlTecho(m.modo || 'default', m._forzarSinBypassHttp ? 'default' : (m.modoTecho || m.modo));
}

function restaurarPermisosRama(r, m, sp) {
  const techo = clamplearModoAlTecho(permisosDeRama(m), r.modo);
  r.modo = clamplearModoAlTecho(sp.permisos || techo, techo);
  if (r.ui?.modo) r.ui.modo.value = r.modo;
}

async function cargarHistorialRama(r) {
  const conv = r.conv;
  const sesion = r.sessionId;
  const lectura = iniciarLecturaDiario(r, conv);
  r.porCargar = null;
  r.cargando = true;
  if (!r.mensajes.length) pintarMensajes(r);
  try {
    const chatIdLectura = lectura.chat;
    let ls = await invoke('diario_leer', { id: conv, max: 3000, chatIdLectura });
    if (!lectura.vigente()) return;
    if (!Array.isArray(ls)) throw new Error('El diario no devolvió un historial');
    if (turnoReservadoAlAbrir(r)) ls = ls.filter(m => !(m.prov === 'gemini' && m.recuperadoNativo));
    const desdeDiario = ls.length > 0;
    const prov = r.proveedor;
    if ((!desdeDiario || (turnoReservadoAlAbrir(r) && !ls.some(m => m.recuperadoNativo)))
        && sesion && !r.esSalaHost && !r.esSalaInvitado && !r.mensajes.length && !r._turnoAlojado
        && !r.forkPendiente && !r._motorSinIdentidad) {
      let nativos = [];
      const fallo = e => { if (!desdeDiario) throw e; return []; };
      if (prov === 'codex') nativos = await invoke('codex_transcripcion', { id: sesion }).catch(fallo);
      if (prov === 'claude') {
        const archivo = E.chats?.find(c => c.id === sesion && c.proveedor === 'claude')?.archivo;
        if (archivo) nativos = await invoke('transcripcion', { archivo }).catch(fallo);
      }
      if (!lectura.vigente() || r.sessionId !== sesion || r.proveedor !== prov) return;
      nativos = tramoNativoCerrado(r, nativos || [], lectura);
      if (desdeDiario) ls = await completarDiarioNativo(r, lectura, ls, nativos);
      else if (!r.mensajes.length && !r._turnoAlojado) ls = nativos;
    }
    if (!lectura.vigente() || r.sessionId !== sesion || r.proveedor !== prov) return;
    incorporarHistorial(r, ls.map(msg => ({
      ...msg, prov: msg.prov || (msg.rol === 'asistente' ? r.proveedor : undefined),
      ...(!desdeDiario && lectura.posterior ? { _anteriorATurno: lectura.posterior } : {}),
      historia: true, _enDiario: desdeDiario && !msg.efimero,
    })));
    if (!desdeDiario && ls.length) await volcarDiario(r, { todo: true });
    if (!lectura.vigente()) return;

    const fin = ls.at(-1);
    if (fin?.sesionRecuperada && fin.prov === 'claude' && r.proveedor === 'codex'
      && r.modelo === fin.modelo && /^claude-/.test(r.modelo) && !r._sesionMotorAlojado && !r._turnoAlojado
      && r.sessionId === sesion && !r.traspaso && !ocupado(r)
      && pref('chatIdsPorSesionNativa', {})[fin.sesionRecuperada]?.claude === r.chatId) {
      r.sesiones = { ...r.sesiones, ...(sesion ? { codex: { id: sesion, hastaSeq: r.ultimoSeq } } : {}) };
      r.proveedor = 'claude';
      r.sessionId = fin.sesionRecuperada;
      guardarSesionDeRama(r);
      pintarProveedor(r);
      pintarCabeceraHilo(r);
    }
  } catch (e) {
    if (!lectura.vigente()) return;
    r.porCargar = { cargar: () => cargarHistorialRama(r) };
    console.warn('No se pudo leer la rama', e);
  } finally {
    if (lectura.vigente()) {
      r.cargando = false;
      pintarMensajes(r);
    }
  }
}

async function hidratarRamasDeMain(main) {
  const m = mainDeHilo(main);
  if (!m || !m.conv || m.esRama || m._ramasHidratadas) return;
  const cMain = CONV.datos.convs[m.conv];
  const specs = Array.isArray(cMain?.ramas) ? cMain.ramas : [];
  if (!specs.length) return;
  m._ramasHidratadas = true;
  const candidatos = specs.map(sp => {
    const prov = PROV[sp.proveedor] ? sp.proveedor : m.proveedor;
    const cr = CONV.datos.convs[sp.conv];
    const sesId = sesionGuardadaDeRama(sp, prov);
    const nativo = sesId && pref('chatIdsPorSesionNativa', {})[sesId]?.[harnessDeSesion(prov)];
    const ids = new Set([sp.chatId, cr?.chatId, pref('chatIdsConBorrador', {})[sp.conv], nativo].filter(Boolean));
    const chatId = ids.values().next().value;
    return { sp, prov, cr, sesId, chatId, conflicto: ids.size > 1 };
  });
  m._ramasSinResolver = [];
  for (const candidato of candidatos) {
    const { sp, prov, cr, sesId, chatId, conflicto } = candidato;
    if (ramasDeMain(m).some((r) => r.conv === sp.conv)) continue;
    const colision = o => (chatId && o.chatId === chatId) || (sesId && o.prov === prov && o.sesId === sesId);
    if (conflicto || (cMain.chatId && cMain.chatId !== m.chatId) || sp.conv === m.conv
      || candidatos.some(o => o !== candidato && (o.sp.conv === sp.conv || colision(o)))
      || [...E.hilos.values()].some(h => colision({ chatId: h.chatId, prov: h.proveedor, sesId: h.sessionId }))) {
      m._ramasSinResolver.push(sp);
      continue;
    }
    const cwdRama = (sp.tipoSala === 'host' && sp.salaWorkspace) ? sp.salaWorkspace : m.cwd;
    const r = crearHilo(cwdRama, { id: sp.conv, idProveedor: sesId, chatId: chatId || identidadDeChatGuardado(sp.conv), titulo: sp.nombre || `Rama #${sp.indice}`, proveedor: prov, archivo: null }, prov);
    r.esRama = true;
    r.padreHiloId = m.id;
    r.ramaModo = sp.tipoSala === 'host' ? 'sala_host' : sp.tipoSala === 'invitado' ? 'sala_invitado' : (sp.modo === 'fork' ? 'fork' : 'blanco');
    r.ramaIndice = sp.indice || (ramasDeMain(m).length + 1);
    r.ramaNombre = (cr?.esRamaFork && cr.renombradoMs ? cr.titulo : sp.nombre) || `Rama #${r.ramaIndice}`;
    r.titulo = r.ramaNombre;
    r.conv = sp.conv;
    if (sp.sesiones && !sp.tipoSala) r.sesiones = { ...sp.sesiones };
    r.modelo = sp.modelo || cr?.modelos?.[prov] || pref(`modelo:${prov}`, '');
    r.esfuerzo = sp.esfuerzo || pref(`esfuerzo:${prov}`, '');
    r.creadoRama = sp.creado || Date.now();
    r.propio = true;
    restaurarPermisosRama(r, m, sp);
    if (sp.tipoSala === 'host' && sp.salaId) {
      r.esSalaHost = true;
      r.salaId = sp.salaId;
      r.salaEpoch = sp.salaEpoch || sp.salaCfg?.epoch || 1;
      r.salaCfg = sp.salaCfg ? { ...sp.salaCfg, epoch: r.salaEpoch } : null;
      r.sandbox = true;
      r.modo = 'default';
    } else if (sp.tipoSala === 'invitado' && sp.salaId) {
      r.esSalaInvitado = true;
      r.modo = 'default';
      r.salaId = sp.salaId;
      r.salaEpoch = sp.salaEpoch || 1;
      r.salaBienvenida = sp.salaBienvenida || null;
      r.salaSas = sp.salaSas || '';
      r.salaOffline = true;
    }
    (m.ramasIds ||= []).push(r.id);
    pintarProveedor(r);
    pintarCabeceraHilo(r);
    if (r.esSalaHost && typeof montarControlesSalaHost === 'function') {
      montarControlesSalaHost(r);
    } else if (r.esSalaInvitado && typeof montarControlesSalaInvitado === 'function') {
      montarControlesSalaInvitado(r);
    }
    r.porCargar = { cargar: () => cargarHistorialRama(r) };
  }
  m._sigRamaIndice = Math.max(0, ...ramasDeMain(m).map((r) => r.ramaIndice || 0));
  if (cMain?.divRamas && !m.divRamas) {
    const porConv = new Map(ramasDeMain(m).map((r) => [r.conv, r.id]));
    const ids = (cMain.divRamas.convs || [])
      .map((cv) => (cv === 'main' ? m.id : porConv.get(cv)))
      .filter((id) => id != null);
    m.divRamas = {
      activa: !!cMain.divRamas.activa && ids.length >= 2,
      ids: [...new Set(ids)].slice(0, 4),
      presetPorN: { ...(cMain.divRamas.presetPorN || {}) },
      pesos: { ...(cMain.divRamas.pesos || {}) },
    };
    if (m.divRamas.activa && E.vista.tipo === 'hilos' && E.activo === m.id && (E.visibles || []).length <= 1) {
      setTimeout(() => colocarPaneles(), 0);
    }
  }
  pintarCabeceraHilo(m);
  pintarBarraRamasGrupo(m);
  if (typeof pintarLateral === 'function') pintarLateral();
}

async function crearRamaEnHilo(hiloOrigen, {
  nombre = '',
  permisos,
  modo = 'blanco',
  proveedor = '',
  modelo = '',
  esfuerzo = '',
  mensaje = '',
  enfocar = true,
} = {}) {
  if (!hiloOrigen) throw new Error('No hay hilo activo para crear la rama');
  if (hiloOrigen.esRama) {
    throw new Error('Las ramas no pueden crear sub-ramas; sólo el hilo principal (Main) puede crear ramas.');
  }
  const m = hiloOrigen;
  const efectivo = permisosDeRama(m);
  if (permisos != null && (!Object.hasOwn(RANGO_MODO, permisos) || clamplearModoAlTecho(permisos, efectivo) !== permisos)) {
    throw new Error('Permisos de rama incompatibles con el principal');
  }
  const modoNorm = modo === 'fork' ? 'fork' : 'blanco';
  const disp = provDisponibles();
  const prov = (proveedor && PROV[proveedor]?.disponible) ? proveedor : (PROV[m.proveedor]?.disponible ? m.proveedor : (disp[0] || 'claude'));

  m._sigRamaIndice = Math.max(m._sigRamaIndice || 0, ...ramasDeMain(m).map((r) => r.ramaIndice || 0)) + 1;
  const idx = m._sigRamaIndice;
  const nomLimpio = String(nombre || '').trim() || (modoNorm === 'fork' ? `Fork #${idx}` : `Subagente #${idx}`);

  if (modoNorm === 'fork' && m.mensajes.some((msg) => !msg.efimero)) {
    await registrarConversacion(m, { forzar: true, volcar: true }).catch(() => {});
  }

  const r = crearHilo(m.cwd, null, prov);
  r.esRama = true;
  r.padreHiloId = m.id;
  r.ramaIndice = idx;
  r.ramaModo = modoNorm;
  r.ramaNombre = nomLimpio.slice(0, 60);
  r.titulo = r.ramaNombre;
  r.creadoRama = Date.now();
  r.modo = permisos || efectivo;
  r.modelo = modelo !== undefined && modelo !== null && modelo !== '' ? modelo : (prov === m.proveedor ? m.modelo : pref(`modelo:${prov}`, ''));
  r.esfuerzo = esfuerzo !== undefined && esfuerzo !== null && esfuerzo !== '' ? esfuerzo : (prov === m.proveedor ? m.esfuerzo : pref(`esfuerzo:${prov}`, ''));
  r.conv = `rama-${prefijoConvRama(m)}-${idx}-${Date.now().toString(36)}`;

  if (modoNorm === 'fork') {
    const msBase = m.mensajes.filter((msg) => !msg.efimero && ['usuario', 'asistente', 'herramienta', 'sistema'].includes(msg.rol));
    r.mensajes = msBase.map((msg) => ({ ...msg, el: undefined, historia: true, _enDiario: false }));
    r.historial = msBase.filter((msg) => msg.rol === 'usuario' && msg.texto).map((msg) => msg.texto);

    const soportaFork = ['claude', 'codex'].includes(prov) || (prov === 'gemini' && E.cuentaGemini?.harness === 'antigravity');
    const idNativo = (m.conv && convDe(m.conv)?.sesiones?.[prov]?.id) || (prov === m.proveedor ? m.sessionId : null);
    const usarForkNativo = prov === m.proveedor && soportaFork && !!idNativo && Object.keys(m.sesiones || {}).length <= 1;
    if (usarForkNativo) {
      r.bifurcarDe = idNativo;
      r.propio = true;
    } else if (msBase.length) {
      r.traspaso = textoTraspaso(
        msBase,
        `[Contexto: eres la Rama Fork #${idx} «${r.ramaNombre}» bifurcada del hilo principal «${m.titulo}» (${PROV[m.proveedor]?.nombre || m.proveedor}). Conoces todo lo trabajado hasta este punto; continúa con el encargo de tu rama y usa \`mcp__ramas__*\` si necesitas sincronizarte con \`main\`:]`,
        { convId: m.conv },
      );
    }
  }

  (m.ramasIds ||= []).push(r.id);
  pintarProveedor(r);
  pintarCabeceraHilo(r);
  pintarMensajes(r);
  pintarCabeceraHilo(m);

  await persistirMetadatosRamas(m);
  if (modoNorm === 'fork' && r.mensajes.length) {
    await volcarDiario(r, { todo: true }).catch(() => {});
  }

  pintarBarraRamasGrupo(m);
  if (enfocar) seleccionarRamaEnTab(m, r.id);
  else { colocarPaneles(); pintarTiras(); }
  await recargarChats({ soloLocal: true }).catch(() => {});
  pintarLateral();

  if (String(mensaje || '').trim()) {
    r.ui.texto.value = String(mensaje).trim();
    enviar(r);
  }
  return r;
}

function ramasCerradasDeMain(main) {
  const m = mainDeHilo(main);
  if (!m) return [];
  const desdeConv = m.conv && Array.isArray(CONV.datos.convs?.[m.conv]?.ramasCerradas)
    ? CONV.datos.convs[m.conv].ramasCerradas
    : null;
  const lista = desdeConv || m._ramasCerradasMem || [];
  const vivas = new Set(ramasDeMain(m).map((r) => r.conv).filter(Boolean));
  return lista.filter((sp) => sp?.conv && !vivas.has(sp.conv));
}

async function restaurarRamaCerrada(mainOrHilo, convObjetivo = null) {
  const m = mainDeHilo(mainOrHilo);
  if (!m) return false;
  const cerradas = ramasCerradasDeMain(m);
  let huerfanas = Array.isArray(m._huerfanasDetectadas) ? m._huerfanasDetectadas : [];
  if (!cerradas.length && !huerfanas.length && m.conv) {
    const enDisco = await invoke('diarios_ramas_huerfanas', { convId: m.conv }).catch(() => []);
    const vivas = new Set(ramasDeMain(m).map((r) => r.conv).filter(Boolean));
    huerfanas = (enDisco || [])
      .filter((h) => h?.conv && !vivas.has(h.conv))
      .map((h) => ({
        conv: h.conv,
        indice: h.indice || 1,
        nombre: h.titulo || h.resumen || h.conv,
        modo: 'blanco',
        proveedor: h.proveedor || m.proveedor,
        huerfanaDisco: true,
        mensajesCount: h.mensajes || 1,
      }));
    m._huerfanasDetectadas = huerfanas;
  }
  const combinadas = [
    ...cerradas,
    ...huerfanas.filter((h) => !cerradas.some((c) => c.conv === h.conv)),
  ];
  if (!combinadas.length) return false;
  const sp = (convObjetivo && combinadas.find((c) => c.conv === convObjetivo)) || combinadas[0];
  if (!sp) return false;

  const prov = PROV[sp.proveedor] ? sp.proveedor : m.proveedor;
  const usadosIdx = new Set(ramasDeMain(m).map((r) => r.ramaIndice));
  const idx = sp.indice && !usadosIdx.has(sp.indice)
    ? sp.indice
    : (Math.max(m._sigRamaIndice || 0, ...usadosIdx, 0) + 1);
  m._sigRamaIndice = Math.max(m._sigRamaIndice || 0, idx);

  const cwdRama = (sp.tipoSala === 'host' && sp.salaWorkspace) ? sp.salaWorkspace : m.cwd;
  const r = crearHilo(cwdRama, { id: sp.conv, idProveedor: sesionGuardadaDeRama(sp, prov), chatId: sp.chatId || identidadDeChatGuardado(sp.conv), titulo: sp.nombre || `Rama #${idx}`, proveedor: prov, archivo: null }, prov);
  r.esRama = true;
  r.padreHiloId = m.id;
  r.ramaModo = sp.tipoSala === 'host' ? 'sala_host' : sp.tipoSala === 'invitado' ? 'sala_invitado' : (sp.modo === 'fork' ? 'fork' : 'blanco');
  r.ramaIndice = idx;
  const cr = CONV.datos.convs[sp.conv];
  r.ramaNombre = (cr?.esRamaFork && cr.renombradoMs ? cr.titulo : sp.nombre) || `Rama #${idx}`;
  r.titulo = r.ramaNombre;
  r.conv = sp.conv;
  if (sp.sesiones && !sp.tipoSala) r.sesiones = { ...sp.sesiones };
  r.modelo = sp.modelo || pref(`modelo:${prov}`, '');
  r.esfuerzo = sp.esfuerzo || pref(`esfuerzo:${prov}`, '');
  r.creadoRama = sp.creado || Date.now();
  r.propio = true;
  restaurarPermisosRama(r, m, sp);
  if (sp.tipoSala === 'host' && sp.salaId) {
    r.esSalaHost = true;
    r.salaId = sp.salaId;
    r.salaEpoch = sp.salaEpoch || sp.salaCfg?.epoch || 1;
    r.salaCfg = sp.salaCfg ? { ...sp.salaCfg, epoch: r.salaEpoch } : null;
    r.sandbox = true;
    r.modo = prov === 'claude' ? 'default' : 'plan';
  } else if (sp.tipoSala === 'invitado' && sp.salaId) {
    r.esSalaInvitado = true;
    r.modo = 'default';
    r.salaId = sp.salaId;
    r.salaEpoch = sp.salaEpoch || 1;
    r.salaBienvenida = sp.salaBienvenida || null;
    r.salaSas = sp.salaSas || '';
    r.salaOffline = true;
  }
  (m.ramasIds ||= []).push(r.id);

  await cargarHistorial(r, { cargar: () => cargarHistorialRama(r) });
  pintarProveedor(r);
  pintarCabeceraHilo(r);
  pintarMensajes(r);
  if (r.esSalaHost && typeof montarControlesSalaHost === 'function') {
    montarControlesSalaHost(r);
  } else if (r.esSalaInvitado && typeof montarControlesSalaInvitado === 'function') {
    montarControlesSalaInvitado(r);
  }

  const restantes = cerradas.filter((c) => c.conv !== sp.conv);
  m._ramasCerradasMem = restantes;
  if (Array.isArray(m._huerfanasDetectadas)) {
    m._huerfanasDetectadas = m._huerfanasDetectadas.filter((h) => h.conv !== sp.conv);
  }
  if (m.conv && CONV.datos.convs[m.conv]) {
    CONV.datos.convs[m.conv].ramasCerradas = restantes;
  }
  await persistirMetadatosRamas(m);
  pintarCabeceraHilo(m);
  pintarBarraRamasGrupo(m);
  seleccionarRamaEnTab(m, r.id);
  await recargarChats({ soloLocal: true }).catch(() => {});
  pintarTiras();
  pintarLateral();
  tostada(`Subagente «#${r.ramaIndice} ${r.ramaNombre}» restaurado con su historial`, 2800);
  return true;
}

async function eliminarRamaCerradaDefinitiva(mainOrHilo, convObjetivo, interactivo = true) {
  const m = mainDeHilo(mainOrHilo);
  if (!m || !convObjetivo) return false;
  const cerradas = ramasCerradasDeMain(m);
  const sp = cerradas.find((c) => c.conv === convObjetivo);
  if (!await moverHistorialAPapelera('diario_papelera', { id: convObjetivo }, interactivo)) return false;
  if (sp?.tipoSala === 'host' && sp.salaId) {
    await invoke('sala_host_apagar', { salaId: sp.salaId, eliminar: true }).catch(() => {});
  }
  const restantes = cerradas.filter((c) => c.conv !== convObjetivo);
  m._ramasCerradasMem = restantes;
  if (Array.isArray(m._huerfanasDetectadas)) {
    m._huerfanasDetectadas = m._huerfanasDetectadas.filter((h) => h.conv !== convObjetivo);
  }
  if (m.conv && CONV.datos.convs[m.conv]) {
    CONV.datos.convs[m.conv].ramasCerradas = restantes;
    guardarConversaciones();
  }
  if (Array.isArray(E._cierresRecientes)) {
    E._cierresRecientes = E._cierresRecientes.filter((it) => !(it.tipo === 'rama' && it.ramaConv === convObjetivo));
  }
  pintarCabeceraHilo(m);
  pintarBarraRamasGrupo(m);
  return true;
}

async function cerrarRamaEnTab(ramaId, { desdeCabecera = false, eliminarDefinitivo = false } = {}) {
  const r = E.hilos.get(+ramaId);
  if (!r || !r.esRama) return;
  const m = mainDeHilo(r);
  const enSplitInterno = !!(m && panelesRamasEnPantalla(m).length > 1 && panelesRamasEnPantalla(m).some((p) => p.id === r.id));

  if (!eliminarDefinitivo && enSplitInterno && desdeCabecera && !ocupado(r)) {
    const resp = await dialogo({
      titulo: `¿Salir de vista dividida o archivar «#${r.ramaIndice} ${r.ramaNombre}»?`,
      texto: 'Puedes volver a un solo panel conservando el subagente abierto en la pestaña, o archivarlo (podrás reabrirlo después con ⌘⇧T).',
      botones: [
        { texto: 'Cancelar', valor: null },
        { texto: 'Archivar subagente', valor: 'archivar' },
        { texto: 'Salir de división (conservar)', valor: 'unir', clase: 'primario' },
      ],
    });
    if (!resp.boton) return;
    if (resp.boton === 'unir') {
      alternarPinRamaEnDivision(m, r.id);
      return;
    }
  } else if (!eliminarDefinitivo && ocupado(r)) {
    const ok = await dialogo({
      titulo: `¿Archivar rama «#${r.ramaIndice} ${r.ramaNombre}»?`,
      texto: `${nombreProv(r)} sigue trabajando en esta rama y se detendrá. Su historial quedará archivado por si deseas reabrirla con ⌘⇧T.`,
      botones: [{ texto: 'Cancelar', valor: null }, { texto: 'Detener y archivar', valor: 1, clase: 'peligro' }],
    });
    if (!ok.boton) return;
  }

  if (!eliminarDefinitivo) {
    try {
      await confirmarDiariosAlCerrar([r]);
    } catch (e) {
      tostada(e.message, 6000);
      return;
    }
  }
  if (eliminarDefinitivo && r.conv && !await moverHistorialAPapelera('diario_papelera', { id: r.conv })) return false;

  if (r.esSalaHost && r.salaId) {
    await invoke('sala_host_apagar', { salaId: r.salaId, eliminar: !!eliminarDefinitivo }).catch(() => {});
  }
  if (r.esSalaInvitado && r.salaId) {
    if (typeof detenerSyncSalaInvitado === 'function') detenerSyncSalaInvitado(r);
    await invoke('sala_invitado_desconectar', { salaId: r.salaId }).catch(() => {});
  }

  const tieneContenido = (r.mensajes || []).some((msg) => !msg.efimero) || !!r.sessionId || !!r.esSalaHost || !!r.esSalaInvitado;
  const fichaArchivo = (!eliminarDefinitivo && r.conv && tieneContenido) ? {
    conv: r.conv,
    chatId: r.chatId,
    indice: r.ramaIndice,
    nombre: r.ramaNombre || r.titulo,
    modo: r.ramaModo,
    permisos: degradarModoPersistido(r.modo),
    proveedor: r.proveedor,
    modelo: r.modelo || '',
    esfuerzo: r.esfuerzo || '',
    sessionId: r.sessionId || null,
    sesiones: r.sesiones,
    creado: r.creadoRama || Date.now(),
    cerradoEn: Date.now(),
    tipoSala: r.esSalaHost ? 'host' : (r.esSalaInvitado ? 'invitado' : undefined),
    salaId: r.salaId || undefined,
    salaEpoch: r.salaEstado?.epoch || r.salaEpoch || r.salaCfg?.epoch || undefined,
    salaWorkspace: r.esSalaHost ? r.cwd : undefined,
    salaCfg: r.salaCfg || undefined,
    salaBienvenida: r.salaBienvenida || undefined,
    salaSas: r.salaSas || undefined,
  } : null;

  notificarFinTurnoRama(r, '[Cancelado] El subagente fue archivado.');
  r.cerradas.add(r.gen);
  if (r.estado !== 'inactivo') await invoke('hilo_cerrar', { hilo: hiloIdDeMotor(r), conservarTerminales: false }).catch(() => {});
  if (typeof cerrarTerminalesDeHilo === 'function') await cerrarTerminalesDeHilo(hiloIdDeMotor(r));
  if (r.conv && CONV.datos.convs[r.conv]) {
    delete CONV.datos.convs[r.conv];
  }
  desmontarHiloCerrado(r);

  if (m) {
    m.ramasIds = (m.ramasIds || []).filter((id) => id !== r.id);
    if (m.divRamas?.ids) {
      m.divRamas.ids = m.divRamas.ids.filter((id) => id !== r.id);
      if (m.divRamas.ids.length < 2) m.divRamas.activa = false;
    }
    if (m.ramaVistaId === r.id) m.ramaVistaId = m.divRamas?.ids?.[0] || m.id;
    if (fichaArchivo) {
      const prevCerradas = ramasCerradasDeMain(m).filter((c) => c.conv !== fichaArchivo.conv);
      const nuevasCerradas = [fichaArchivo, ...prevCerradas].slice(0, 15);
      m._ramasCerradasMem = nuevasCerradas;
      await persistirMetadatosRamas(m);
      if (m.conv && CONV.datos.convs[m.conv]) {
        CONV.datos.convs[m.conv].ramasCerradas = nuevasCerradas;
        guardarConversaciones();
      }
    } else {
      await persistirMetadatosRamas(m);
    }
    pintarCabeceraHilo(m);
    pintarBarraRamasGrupo(m);
    colocarPaneles();
  }
  await recargarChats({ soloLocal: true }).catch(() => {});
  pintarTiras();
  pintarLateral();
  if (eliminarDefinitivo) {
    tostada(`Subagente «#${r.ramaIndice} ${r.ramaNombre}» eliminado definitivamente`, 2800);
  } else if (fichaArchivo) {
    if (typeof registrarCierreReciente === 'function') {
      registrarCierreReciente({
        tipo: 'rama',
        mainConv: m?.conv || null,
        mainHiloId: m?.id ?? null,
        ramaConv: fichaArchivo.conv,
        nombre: fichaArchivo.nombre,
      });
    }
    tostada(`Subagente «#${fichaArchivo.indice} ${fichaArchivo.nombre}» archivado`, 6000, {
      texto: 'Deshacer',
      fn: () => restaurarRamaCerrada(m, fichaArchivo.conv),
    });
  }
}

async function abrirModalNuevaRama(hilo, opts = {}) {
  const tabSol = opts.tabInicial || 'local';
  const enlaceIni = String(opts.enlaceInicial || '');
  const m = hilo ? mainDeHilo(hilo) : null;

  if (!m && !opts.permitirSinMain) return;
  if (hilo?.esRama && !opts.permitirDesdeRama) {
    return tostada('Sólo el hilo principal puede crear ramas (las ramas no crean sub-ramas)', 3400);
  }
  const disp = provDisponibles();
  if (!disp.length && tabSol !== 'sala-invitado') {
    return tostada('Activa al menos un proveedor primero');
  }

  const nextIdx = m
    ? Math.max(m._sigRamaIndice || 0, ...ramasDeMain(m).map((r) => r.ramaIndice || 0)) + 1
    : 1;
  const provBase = m && disp.includes(m.proveedor) ? m.proveedor : (disp[0] || 'claude');
  const estado = {
    tab: !m || !disp.length ? 'sala-invitado' : tabSol,
    modo: 'blanco',
    prov: provBase,
    modelo: m?.modelo || '',
    esfuerzo: m?.esfuerzo || '',
    shProv: provBase,
    shModelo: m?.modelo || '',
  };

  const opcionesModeloHtml = (prov) => {
    if (prov === 'claude' && Array.isArray(E.claudeModelos) && E.claudeModelos.length) {
      const lista = E.claudeModelos.filter((o) => !o.legado);
      return `<option value="">Auto · Claude Code</option>` + lista.map((o) => `<option value="${esc(o.id)}">${esc(o.nombre)}</option>`).join('');
    }
    const base = MODELOS[prov] || (String(prov).startsWith('acp:') ? [['', 'Auto']] : MODELOS.claude) || [['', 'Auto']];
    return base.map(([v, t]) => `<option value="${esc(v)}">${esc(v ? t : `Auto · ${PROV[prov]?.nombre || prov}`)}</option>`).join('');
  };

  const opcionesEsfuerzoHtml = (prov, mod) => {
    const lista = esfuerzosDe({ proveedor: prov, modelo: mod });
    return lista.map(([v, t]) => `<option value="${esc(v)}">${esc(t)}</option>`).join('');
  };

  let cerradas = [];
  if (m) {
    const cerradasMeta = ramasCerradasDeMain(m);
    const vivasSet = new Set(ramasDeMain(m).map((r) => r.conv).filter(Boolean));
    const cerradasSet = new Set(cerradasMeta.map((c) => c.conv));
    const reclamadasOtrosChats = new Set();
    for (const [cid, cvObj] of Object.entries(CONV.datos.convs || {})) {
      if (cid === m.conv || !cvObj) continue;
      for (const r of (cvObj.ramas || [])) if (r?.conv) reclamadasOtrosChats.add(r.conv);
      for (const r of (cvObj.ramasCerradas || [])) if (r?.conv) reclamadasOtrosChats.add(r.conv);
    }
    for (const hAbierto of E.hilos.values()) {
      if (hAbierto.esRama && hAbierto.conv && hAbierto.padreHiloId !== m.id) {
        reclamadasOtrosChats.add(hAbierto.conv);
      }
    }
    const huerfanasRaw = m.conv
      ? await invoke('diarios_ramas_huerfanas', { convId: m.conv }).catch(() => [])
      : [];
    const huerfanas = (huerfanasRaw || [])
      .filter((h) => h?.conv && !vivasSet.has(h.conv) && !cerradasSet.has(h.conv) && !reclamadasOtrosChats.has(h.conv))
      .map((h) => ({
        conv: h.conv,
        indice: h.indice || 1,
        nombre: h.titulo || h.resumen || h.conv,
        modo: 'blanco',
        proveedor: h.proveedor || m.proveedor,
        huerfanaDisco: true,
        mensajesCount: h.mensajes || 1,
      }));
    m._huerfanasDetectadas = huerfanas;
    cerradas = [...cerradasMeta, ...huerfanas];
  }

  const cfEstado = await invoke('sala_estado_cloudflared').catch(() => ({ instalado: false }));
  const cfFirma = typeof leerFirmaCloudflared === 'function' ? leerFirmaCloudflared(cfEstado) : { firmaVerificada: null };
  const mainsAbiertos = [...E.hilos.values()].filter((h) => !h.esRama && !h.flujo && !h.efimero);
  const activoMain = m || mainsAbiertos[0] || null;
  const esLoopIni = typeof detectarEnlaceLoopbackLocal === 'function' && detectarEnlaceLoopbackLocal(enlaceIni);

  const htmlCerradas = cerradas.length
    ? `<details class="rm-cerradas-box" ${cerradas.length <= 3 ? 'open' : ''}>
        <summary class="rm-cerradas-sum">
          <span>Recuperar archivados (${cerradas.length})</span>
          <kbd class="rm-kbd">⌘⇧T</kbd>
        </summary>
        <div class="rm-cerradas-lista">
          ${cerradas.slice(0, 10).map((sp) => `<div class="rm-cerrada-fila" data-rm-fila="${esc(sp.conv)}">
            <span class="rm-cerrada-ic">${sp.tipoSala === 'host' ? IC.escudo : sp.tipoSala === 'invitado' ? IC.compartir : (typeof badgeProv === 'function' ? badgeProv(sp.proveedor, 'micro') : '')}</span>
            <span class="rm-cerrada-nom"><b>#${sp.indice || 1}</b> ${esc(sp.nombre || 'Subagente')}${sp.huerfanaDisco ? ` <small>(${sp.mensajesCount || 1} msgs)</small>` : ''}</span>
            <button type="button" class="boton rm-btn-sm" data-rm-restaurar="${esc(sp.conv)}">${IC.recargar}<span>Restaurar</span></button>
            <button type="button" class="icono rm-ic-sm" title="Eliminar definitivamente del disco" data-rm-eliminar-def="${esc(sp.conv)}">${IC.basura}</button>
          </div>`).join('')}
        </div>
      </details>`
    : '';

  const capsulaDef = m && typeof sugerirCapsulaSegura === 'function' ? sugerirCapsulaSegura(m) : '';
  const titSalaDef = m ? `Sala · ${nombreCarpeta(m.cwd)}` : 'Sala compartida';
  const misionSalaDef = m ? `Colaboración técnica controlada sobre ${nombreCarpeta(m.cwd)}` : '';

  const html = `<div class="rm-wrap">
    <nav class="rm-tabs" role="tablist" aria-label="Tipo de subagente">
      <button type="button" role="tab" class="rm-tab${estado.tab === 'local' ? ' on' : ''}" data-rm-tab="local" ${!m || !disp.length ? 'disabled' : ''}>
        ${IC.rama}<span>Subagente local</span>
      </button>
      <button type="button" role="tab" class="rm-tab${estado.tab === 'sala-host' ? ' on' : ''}" data-rm-tab="sala-host" ${!m || !disp.length ? 'disabled' : ''}>
        ${IC.escudo}<span>Sala compartida (Host PQ)</span>
      </button>
      <button type="button" role="tab" class="rm-tab${estado.tab === 'sala-invitado' ? ' on' : ''}" data-rm-tab="sala-invitado">
        ${IC.compartir}<span>Unirse a sala (Invitado)</span>
      </button>
    </nav>

    <div class="rm-cuerpo-scroll">
      <section class="rm-pane${estado.tab === 'local' ? '' : ' oculto'}" data-rm-pane="local">
        ${htmlCerradas}
        <p class="rm-lead">Trabaja en paralelo dentro de esta misma pestaña con comunicación bidireccional nativa hacia el hilo Principal.</p>

        <div class="rm-grid2">
          <button type="button" class="rm-card-op on" data-rm-modo="blanco">
            <span class="rm-card-ic">${IC.nodoBlanco}</span>
            <div class="rm-card-txt">
              <b>En blanco · Mismo proyecto</b>
              <small>Contexto limpio sobre <code>${esc(nombreCarpeta(m?.cwd || ''))}</code> conectado al Main</small>
            </div>
          </button>
          <button type="button" class="rm-card-op" data-rm-modo="fork">
            <span class="rm-card-ic">${IC.rama}</span>
            <div class="rm-card-txt">
              <b>Fork del hilo principal</b>
              <small>Clona el historial actual para explorar una alternativa sin ensuciar el Main</small>
            </div>
          </button>
        </div>

        <div class="rm-bloque">
          <span class="rm-lbl">Proveedor del subagente</span>
          <div class="rm-grid3">
            ${disp.map((k) => {
              const q = typeof infoCuotaDisponible === 'function' ? infoCuotaDisponible(k) : null;
              const subQ = q && !q.sinTelemetria ? `${q.librePct}% libre` : (k === m?.proveedor ? 'Actual del hilo' : 'Disponible');
              return `<button type="button" class="rm-prov-card${k === estado.prov ? ' on' : ''}" data-rm-prov="${k}">
                ${typeof badgeProv === 'function' ? badgeProv(k) : ''}
                <div class="rm-prov-txt"><b>${esc(PROV[k].nombre)}</b><small>${esc(subQ)}</small></div>
              </button>`;
            }).join('')}
          </div>
        </div>

        <div class="rm-grid2">
          <div class="rm-field">
            <label for="rm-modelo">Modelo</label>
            <select class="campo" id="rm-modelo">${opcionesModeloHtml(estado.prov)}</select>
          </div>
          <div class="rm-field">
            <label for="rm-esfuerzo">Esfuerzo de razonamiento</label>
            <select class="campo" id="rm-esfuerzo">${opcionesEsfuerzoHtml(estado.prov, estado.modelo)}</select>
          </div>
        </div>

        <div class="rm-field">
          <label for="rm-nombre">Nombre del subagente (#${nextIdx})</label>
          <input class="campo" id="rm-nombre" value="" placeholder="p. ej. Auditoría de seguridad, Pruebas unitarias, Refactor UI…" spellcheck="false">
        </div>

        <div class="rm-field">
          <label for="rm-msg">Encargo inicial (opcional)</label>
          <textarea class="campo rm-textarea" id="rm-msg" placeholder="Si lo escribes aquí, el subagente empezará a trabajar de inmediato…"></textarea>
        </div>
      </section>

      <section class="rm-pane${estado.tab === 'sala-host' ? '' : ' oculto'}" data-rm-pane="sala-host">
        <p class="rm-lead">Crea un subagente en <b>Sandbox Seatbelt aislado</b> con enlace cifrado híbrido post-cuántico (<code>ML-KEM-768 + X25519 + AES-256-GCM</code>). El invitado sólo interactúa con este agente.</p>

        <div class="rm-grid2">
          <div class="rm-field">
            <label for="sh-titulo">Título de la sala</label>
            <input class="campo" id="sh-titulo" value="${esc(titSalaDef)}" placeholder="p. ej. Esquema API Pagos…" spellcheck="false">
          </div>
          <div class="rm-field">
            <label for="sh-mision">Objetivo / Misión (visible al invitado)</label>
            <input class="campo" id="sh-mision" value="${esc(misionSalaDef)}" placeholder="Qué contexto o archivos necesitas recibir…" spellcheck="false">
          </div>
        </div>

        <div class="rm-grid2">
          <div class="rm-field">
            <label for="sh-prov">Proveedor del subagente en sandbox</label>
            <select class="campo" id="sh-prov">${disp.map((k) => `<option value="${esc(k)}"${k === estado.shProv ? ' selected' : ''}>${esc(PROV[k].nombre)}</option>`).join('')}</select>
          </div>
          <div class="rm-field">
            <label for="sh-modelo">Modelo</label>
            <select class="campo" id="sh-modelo">${opcionesModeloHtml(estado.shProv)}</select>
          </div>
        </div>

        <div class="rm-tunel-fila">
          <label class="rm-chk-inline">
            <input type="checkbox" id="sh-publicar" checked>
            <span>Publicar enlace cifrado al crear (<b>Público ON</b>)</span>
          </label>
          <div class="rm-tunel-estado" id="sh-tunel-slot">
            ${cfEstado?.instalado
              ? (cfFirma.firmaVerificada === false ? chipFirmaCloudflared(cfFirma) : `<span class="chip bien">${IC.escudo} Túnel público HTTPS listo</span>${chipFirmaCloudflared(cfFirma)}`)
              : `<span class="chip acento">Auto-instalación HTTPS activa</span><button type="button" class="boton rm-btn-sm" data-sh-instalar-cf="1">Pre-instalar túnel</button>`}
          </div>
        </div>
        ${campoApagadoPublicacion('sh-plazo')}
        <div id="sh-firma-aviso">${cfEstado?.instalado && cfFirma.firmaVerificada === false ? htmlAvisoFirmaCloudflared({ detalle: cfFirma.detalle }) : ''}</div>

        <details class="rm-avanzado">
          <summary>Opciones avanzadas (cápsula de contexto, reglas al invitado, límite de turnos y auto-off)</summary>
          <div class="rm-avanzado-cuerpo">
            <div class="rm-field">
              <label for="sh-capsula">Cápsula de contexto curada para <code>MISION.md</code></label>
              <textarea class="campo rm-textarea rm-mono" id="sh-capsula">${esc(capsulaDef)}</textarea>
            </div>
            <div class="rm-field">
              <label for="sh-reglas">Instrucciones visibles al invitado</label>
              <textarea class="campo rm-textarea" id="sh-reglas">Pega esquemas, fragmentos de código, contexto de tu LLM o adjunta archivos (máx. 5 MB). Evita incluir credenciales productivas.</textarea>
            </div>
            <div class="rm-grid2">
              <div class="rm-field">
                <label for="sh-turnos">Presupuesto de turnos por enlace</label>
                <input class="campo" id="sh-turnos" type="number" min="3" max="200" value="30">
              </div>
              <div class="rm-field">
                <label for="sh-autooff">Auto-apagado sin actividad (minutos)</label>
                <input class="campo" id="sh-autooff" type="number" min="5" max="720" value="60">
              </div>
            </div>
          </div>
        </details>
      </section>

      <section class="rm-pane${estado.tab === 'sala-invitado' ? '' : ' oculto'}" data-rm-pane="sala-invitado">
        <p class="rm-lead">Conecta un enlace cifrado <code>https://.../s/...#k=...</code> o <code>indeev://sala</code>. Tu hilo Principal podrá comunicarse nativamente con la sala mediante <code>mcp__ramas__*</code>.</p>

        <div class="rm-field">
          <label for="si-enlace">Enlace cifrado de la sala compartida</label>
          <input class="campo rm-mono" id="si-enlace" value="${esc(enlaceIni)}" placeholder="https://...trycloudflare.com/s/sala_...#k=...&e=1" spellcheck="false">
        </div>

        <div class="rm-grid2">
          <div class="rm-field">
            <label for="si-main">Asociar al chat Principal</label>
            <select class="campo" id="si-main">
              ${mainsAbiertos.map((h) => `<option value="hilo:${h.id}"${activoMain?.id === h.id ? ' selected' : ''}>${esc(h.titulo.slice(0, 40))} (${esc(nombreCarpeta(proyectoDe(h.cwd)))})</option>`).join('')}
              <option value="nuevo"${!mainsAbiertos.length ? ' selected' : ''}>+ Crear nuevo chat Principal para esta sala</option>
            </select>
          </div>
          <div class="rm-field">
            <label for="si-alias">Tu alias visible al Host</label>
            <input class="campo" id="si-alias" value="${esc(pref('aliasSalaInvitado', '') || 'Colega (indeev-code)')}" spellcheck="false">
          </div>
        </div>

        <label id="si-box-loopback" class="rm-alerta-loopback${esLoopIni ? '' : ' oculto'}">
          <input type="checkbox" id="si-loopback">
          <span>Confirmar conexión <b>loopback local (<code>127.0.0.1</code>)</b> en este mismo equipo (pruebas locales)</span>
        </label>
      </section>
    </div>

    <footer class="rm-pie">
      <button type="button" class="boton" data-rm-cancelar="1">Cancelar</button>
      <button type="button" class="boton primario${estado.tab === 'local' ? '' : ' oculto'}" data-rm-submit="local">Crear subagente</button>
      <button type="button" class="boton primario${estado.tab === 'sala-host' ? '' : ' oculto'}" data-rm-submit="sala-host">${IC.escudo}<span>Crear sala y copiar enlace</span></button>
      <button type="button" class="boton primario${estado.tab === 'sala-invitado' ? '' : ' oculto'}" data-rm-submit="sala-invitado">${IC.compartir}<span>Conectar con cifrado PQ</span></button>
    </footer>
  </div>`;

  const titCabecera = m
    ? `Subagentes y Salas PQ · «${m.titulo.slice(0, 38)}»`
    : 'Unirse a Sala Compartida PQ';

  abrirModal(titCabecera, html, (d) => {
    const inpNom = d.querySelector('#rm-nombre');
    const selMod = d.querySelector('#rm-modelo');
    const selEsf = d.querySelector('#rm-esfuerzo');
    const inpMsg = d.querySelector('#rm-msg');
    const selShProv = d.querySelector('#sh-prov');
    const selShMod = d.querySelector('#sh-modelo');
    const inpEnlace = d.querySelector('#si-enlace');
    const boxLoop = d.querySelector('#si-box-loopback');
    const chkLoop = d.querySelector('#si-loopback');

    if (estado.modelo && selMod && [...selMod.options].some((o) => o.value === estado.modelo)) selMod.value = estado.modelo;
    if (estado.esfuerzo && selEsf && [...selEsf.options].some((o) => o.value === estado.esfuerzo)) selEsf.value = estado.esfuerzo;
    if (estado.shModelo && selShMod && [...selShMod.options].some((o) => o.value === estado.shModelo)) selShMod.value = estado.shModelo;

    const enfocarCampoTab = () => {
      if (estado.tab === 'local') inpNom?.focus();
      else if (estado.tab === 'sala-host') d.querySelector('#sh-mision')?.focus();
      else inpEnlace?.focus();
    };
    setTimeout(enfocarCampoTab, 35);

    const cambiarTab = (nuevoTab) => {
      estado.tab = nuevoTab;
      d.querySelectorAll('[data-rm-tab]').forEach((b) => b.classList.toggle('on', b.dataset.rmTab === nuevoTab));
      d.querySelectorAll('[data-rm-pane]').forEach((p) => p.classList.toggle('oculto', p.dataset.rmPane !== nuevoTab));
      d.querySelectorAll('[data-rm-submit]').forEach((b) => b.classList.toggle('oculto', b.dataset.rmSubmit !== nuevoTab));
      enfocarCampoTab();
    };

    if (selMod) {
      selMod.onchange = () => {
        estado.modelo = selMod.value;
        if (selEsf) selEsf.innerHTML = opcionesEsfuerzoHtml(estado.prov, estado.modelo);
      };
    }
    if (selEsf) selEsf.onchange = () => { estado.esfuerzo = selEsf.value; };
    if (selShProv) {
      selShProv.onchange = () => {
        estado.shProv = selShProv.value;
        if (selShMod) selShMod.innerHTML = opcionesModeloHtml(estado.shProv);
      };
    }
    if (inpEnlace && boxLoop) {
      inpEnlace.addEventListener('input', () => {
        const esL = typeof detectarEnlaceLoopbackLocal === 'function' && detectarEnlaceLoopbackLocal(inpEnlace.value);
        boxLoop.classList.toggle('oculto', !esL);
      });
    }

    d.addEventListener('keydown', (e) => {
      if (e.key !== 'Enter' || e.isComposing) return;
      const tag = e.target?.tagName;
      if (tag === 'TEXTAREA' && !(e.metaKey || e.ctrlKey)) return;
      if (tag === 'INPUT' && e.target?.type !== 'checkbox' || (tag === 'TEXTAREA' && (e.metaKey || e.ctrlKey))) {
        const btnSub = d.querySelector(`[data-rm-submit="${estado.tab}"]`);
        if (btnSub && !btnSub.disabled) {
          e.preventDefault();
          btnSub.click();
        }
      }
    });

    d.onclick = async (e) => {
      const bTab = e.target.closest('[data-rm-tab]');
      if (bTab && !bTab.disabled) {
        cambiarTab(bTab.dataset.rmTab);
        return;
      }
      const bDel = e.target.closest('[data-rm-eliminar-def]');
      if (bDel && m) {
        const cv = bDel.dataset.rmEliminarDef;
        if (!await eliminarRamaCerradaDefinitiva(m, cv)) return;
        d.querySelector(`[data-rm-fila="${CSS.escape(cv)}"]`)?.remove();
        if (!d.querySelector('[data-rm-fila]')) d.querySelector('.rm-cerradas-box')?.remove();
        tostada('Historial del subagente movido a la papelera', 2400);
        return;
      }
      const br = e.target.closest('[data-rm-restaurar]');
      if (br && m) {
        const cv = br.dataset.rmRestaurar;
        cerrarModal();
        await restaurarRamaCerrada(m, cv);
        return;
      }
      const bFirma = e.target.closest('[data-firma]');
      if (bFirma?.dataset.firma === 'local') {
        estado.modoTunel = 'local';
        const slot = d.querySelector('#sh-tunel-slot');
        if (slot) slot.innerHTML = `<span class="chip">${IC.candado} Modo Local: sin túnel externo</span>`;
        d.querySelector('#sh-firma-aviso').innerHTML = '';
        return;
      }
      const bCf = e.target.closest('[data-sh-instalar-cf], [data-firma="reinstalar"]');
      if (bCf) {
        bCf.disabled = true;
        bCf.textContent = 'Instalando…';
        const aviso = d.querySelector('#sh-firma-aviso');
        try {
          await reinstalarCloudflaredFirmado();
          const firma = await estadoFirmaCloudflared();
          estado.modoTunel = 'auto';
          const slot = d.querySelector('#sh-tunel-slot');
          if (slot) slot.innerHTML = `<span class="chip bien">${IC.escudo} Túnel público HTTPS listo</span>${chipFirmaCloudflared(firma)}`;
          if (aviso) aviso.innerHTML = '';
          tostada('cloudflared instalado localmente y listo para túneles HTTPS', 3000);
        } catch (err) {
          if (esErrorFirmaCloudflared(err) && aviso) {
            aviso.innerHTML = htmlAvisoFirmaCloudflared({ detalle: String(err.message || err) });
          } else {
            bCf.disabled = false;
            bCf.textContent = 'Reintentar túnel';
            tostada(String(err), 5000);
          }
        }
        return;
      }
      const bm = e.target.closest('[data-rm-modo]');
      if (bm) {
        estado.modo = bm.dataset.rmModo;
        d.querySelectorAll('[data-rm-modo]').forEach((b) => b.classList.toggle('on', b === bm));
        return;
      }
      const bp = e.target.closest('[data-rm-prov]');
      if (bp) {
        estado.prov = bp.dataset.rmProv;
        d.querySelectorAll('[data-rm-prov]').forEach((b) => b.classList.toggle('on', b === bp));
        estado.modelo = pref(`modelo:${estado.prov}`, '');
        estado.esfuerzo = pref(`esfuerzo:${estado.prov}`, '');
        selMod.innerHTML = opcionesModeloHtml(estado.prov);
        if (estado.modelo && [...selMod.options].some((o) => o.value === estado.modelo)) selMod.value = estado.modelo;
        selEsf.innerHTML = opcionesEsfuerzoHtml(estado.prov, selMod.value);
        if (estado.esfuerzo && [...selEsf.options].some((o) => o.value === estado.esfuerzo)) selEsf.value = estado.esfuerzo;
        return;
      }
      if (e.target.closest('[data-rm-cancelar]')) return cerrarModal();

      const btnSub = e.target.closest('[data-rm-submit]');
      if (!btnSub) return;
      const accion = btnSub.dataset.rmSubmit;

      if (accion === 'local' && m) {
        const nom = inpNom.value.trim() || (estado.modo === 'fork' ? `Fork #${nextIdx}` : `Subagente #${nextIdx}`);
        const msg = inpMsg.value.trim();
        const modElegido = selMod.value;
        const esfElegido = selEsf.value;
        cerrarModal();
        try {
          await crearRamaEnHilo(m, {
            nombre: nom,
            modo: estado.modo,
            proveedor: estado.prov,
            modelo: modElegido,
            esfuerzo: esfElegido,
            mensaje: msg,
            enfocar: true,
          });
          tostada(`${estado.modo === 'fork' ? 'Rama Fork' : 'Subagente'} «${nom}» listo en esta pestaña`, 2800);
        } catch (err) {
          tostada(String(err.message || err), 5000);
        }
        return;
      }

      if (accion === 'sala-host' && m && typeof crearSalaHostEnMain === 'function') {
        const titulo = d.querySelector('#sh-titulo')?.value.trim() || titSalaDef;
        const mision = d.querySelector('#sh-mision')?.value.trim() || `Colaboración técnica controlada para ${titulo}`;
        const reglas = d.querySelector('#sh-reglas')?.value.trim() || '';
        const capsula = d.querySelector('#sh-capsula')?.value.trim() || '';
        const maxTurnos = Math.max(3, Math.min(200, Number(d.querySelector('#sh-turnos')?.value) || 30));
        const autoOffMin = Math.max(5, Math.min(720, Number(d.querySelector('#sh-autooff')?.value) || 60));
        const plazo = d.querySelector('input[name="sh-plazo"]:checked')?.value || '1h';
        const publicar = !!d.querySelector('#sh-publicar')?.checked;
        const prov = selShProv?.value || estado.shProv;
        const mod = selShMod?.value || '';
        btnSub.disabled = true;
        cerrarModal();
        try {
          await crearSalaHostEnMain(m, {
            titulo,
            mision,
            reglas,
            capsula,
            maxTurnos,
            autoOffMin, plazo,
            proveedor: prov,
            modelo: mod,
            publicar,
            modoTunel: estado.modoTunel,
          });
        } catch (err) {
          if (esErrorFirmaCloudflared(err)) {
            const res = await dialogo({
              titulo: 'cloudflared rechazado: sin la firma oficial de Cloudflare',
              texto: `El binario no está firmado por Cloudflare Inc. (Team ID ${TEAM_ID_CLOUDFLARE}) y no se ejecutó. ${NOTA_FIRMA_REEMPAQUETADA} La sala no se publicó.`,
              botones: [{ texto: 'Cerrar', valor: null }, { texto: 'Crear en modo Local', valor: 'local', clase: 'primario' }],
            });
            if (res.boton === 'local') {
              await crearSalaHostEnMain(m, { titulo, mision, reglas, capsula, maxTurnos, autoOffMin, plazo, proveedor: prov, modelo: mod, publicar, modoTunel: 'local' })
                .catch((e2) => tostada(String(e2.message || e2), 5200));
            }
          } else {
            tostada(String(err.message || err), 5200);
          }
        }
        return;
      }

      if (accion === 'sala-invitado' && typeof conectarSalaInvitadoEnMain === 'function') {
        const enlace = inpEnlace?.value.trim() || '';
        if (!enlace) return tostada('Pega el enlace completo con #k=...', 2800);
        const esLoop = typeof detectarEnlaceLoopbackLocal === 'function' && detectarEnlaceLoopbackLocal(enlace);
        if (esLoop && !chkLoop?.checked) {
          boxLoop?.classList.remove('oculto');
          return tostada('Marca la casilla de confirmación para conectar a un puerto local 127.0.0.1', 3600);
        }
        const alias = d.querySelector('#si-alias')?.value.trim() || 'Colega (indeev-code)';
        fijarPref('aliasSalaInvitado', alias);
        const destVal = d.querySelector('#si-main')?.value || 'nuevo';
        cerrarModal();
        try {
          let mDestino = null;
          if (destVal.startsWith('hilo:')) {
            mDestino = E.hilos.get(+destVal.slice(5)) || null;
          }
          if (!mDestino) {
            const cwdNuevo = X?.sel || pref('favCarpetas', [])[0] || E.home;
            nuevoHilo(cwdNuevo);
            mDestino = E.activo != null ? E.hilos.get(E.activo) : null;
          }
          if (!mDestino) throw new Error('No se pudo preparar el chat Principal destino');
          await conectarSalaInvitadoEnMain(mDestino, enlace, alias, esLoop && !!chkLoop?.checked);
        } catch (err) {
          tostada(String(err.message || err), 5200);
        }
      }
    };
  }, 'rm-dialogo');
}

async function abrirRamaForkDesdeLateral(convRamaId) {
  const cr = CONV.datos.convs[convRamaId];
  if (!cr?.padreConvId) return;
  const cPadre = E.chats.find((c) => c.id === cr.padreConvId)
    || (CONV.datos.convs[cr.padreConvId] ? { id: cr.padreConvId, conv: true, cwd: CONV.datos.convs[cr.padreConvId].cwd, titulo: CONV.datos.convs[cr.padreConvId].titulo || 'Chat' } : null);
  if (!cPadre) return;
  await abrirChat(cPadre);
  const m = hiloDeChat(cr.padreConvId);
  if (!m) return;
  await hidratarRamasDeMain(m);
  const r = ramasDeMain(m).find((h) => h.conv === convRamaId);
  if (r) seleccionarRamaEnTab(m, r.id);
}

const GRAFO_ESPERA_RAMAS = new Map();

function hayCicloRamas(origenId, destinoId) {
  if (origenId === destinoId) return true;
  const vis = new Set();
  const cola = [destinoId];
  while (cola.length) {
    const act = cola.shift();
    if (act === origenId) return true;
    if (vis.has(act)) continue;
    vis.add(act);
    for (const s of GRAFO_ESPERA_RAMAS.get(act) || []) cola.push(s);
  }
  return false;
}

function resolverDestinoRama(origen, refRaw) {
  const m = mainDeHilo(origen);
  if (!m) return null;
  const ref = String(refRaw || '').trim().toLowerCase();
  if (!ref || ref === 'main' || ref === 'principal' || ref === 'padre') return m;
  const ramas = ramasDeMain(m);
  const numM = ref.match(/^#?(\d+)$/);
  if (numM) {
    const n = Number(numM[1]);
    return ramas.find((r) => r.ramaIndice === n) || ramas[n - 1] || null;
  }
  return ramas.find((r) =>
    String(r.id) === ref
    || String(r.conv || '').toLowerCase() === ref
    || r.ramaNombre.toLowerCase() === ref
    || r.ramaNombre.toLowerCase().includes(ref)
  ) || null;
}

function resumenEstadoGrupoRamas(origen) {
  const m = mainDeHilo(origen);
  if (!m) throw new Error('No se encontró el hilo del grupo');
  const ramas = ramasDeMain(m);
  const ultTexto = (h) => {
    const msg = [...(h.mensajes || [])].reverse().find((it) => it.rol === 'asistente' && it.texto);
    return msg ? msg.texto.replace(/\s+/g, ' ').trim().slice(0, 220) : '';
  };
  return {
    yo: origen.esRama ? `#${origen.ramaIndice} (${origen.ramaNombre})` : 'main',
    esRama: !!origen.esRama,
    puedeCrearRamas: !origen.esRama,
    totalRamas: ramas.length,
    main: {
      referencia: 'main',
      hilo: hiloIdDeMotor(m),
      titulo: m.titulo,
      proveedor: m.proveedor,
      modelo: modeloActivoId(m) || 'auto',
      estado: m.estado,
      ultimoResumen: ultTexto(m),
    },
    ramas: ramas.map((r) => ({
      referencia: `#${r.ramaIndice}`,
      indice: r.ramaIndice,
      hilo: hiloIdDeMotor(r),
      nombre: r.ramaNombre,
      modo: r.ramaModo,
      tipoSala: r.esSalaHost ? 'sala_host' : (r.esSalaInvitado ? 'sala_invitado' : null),
      publico: r.esSalaHost ? !!r.salaEstado?.publico : undefined,
      offline: r.esSalaInvitado ? !!r.salaOffline : undefined,
      proveedor: r.esSalaInvitado ? 'remoto-pq' : r.proveedor,
      modelo: r.esSalaInvitado ? 'cifrado-pq' : (modeloActivoId(r) || 'auto'),
      estado: r.esSalaInvitado ? (r.salaOffline ? 'offline' : r.estado) : r.estado,
      ultimoResumen: ultTexto(r),
    })),
  };
}

function leerMensajesDeMiembroRama(origen, destinoRaw, ultimos = 8) {
  const dest = resolverDestinoRama(origen, destinoRaw);
  if (!dest) throw new Error(`No encontré la rama o hilo «${destinoRaw}». Usa listar_ramas para ver las referencias válidas.`);
  const lim = Math.max(1, Math.min(30, Number(ultimos) || 8));
  const utiles = (dest.mensajes || [])
    .filter((it) => (!it.efimero || it.recuperadoNativo) && ['usuario', 'asistente', 'herramienta'].includes(it.rol))
    .slice(-lim)
    .map((it) => ({
      rol: it.rol,
      autor: it.rol === 'asistente' ? `${PROV[it.prov || dest.proveedor]?.nombre || dest.proveedor}` : it.rol,
      herramienta: it.nombre || undefined,
      texto: String(it.texto || it.resultado || '').slice(0, 2500),
    }));
  return {
    destino: dest.esRama ? `#${dest.ramaIndice} · ${dest.ramaNombre}` : `main · ${dest.titulo}`,
    estado: dest.estado,
    totalMensajes: dest.mensajes?.length || 0,
    mensajes: utiles,
  };
}

async function solicitarTrabajoEntreRamas(origen, { destino, mensaje, esperar = true }) {
  if (!origen) throw new Error('Origen desconocido');
  const dest = resolverDestinoRama(origen, destino);
  if (!dest) throw new Error(`No existe el destino «${destino}» en esta pestaña. Consulta listar_ramas.`);
  if (dest.id === origen.id) throw new Error('No puedes enviarte una solicitud a ti mismo.');
  const txt = String(mensaje || '').trim();
  if (!txt) throw new Error('Falta el mensaje o encargo.');

  if (dest.porCargar) await cargarHistorial(dest, dest.porCargar);

  const etOrigen = origen.esRama ? `Rama #${origen.ramaIndice} «${origen.ramaNombre}»` : `Hilo Principal (main)`;
  const etDest = dest.esRama ? `Rama #${dest.ramaIndice} «${dest.ramaNombre}»` : `Hilo Principal (main)`;
  if (dest.esSalaInvitado && dest.salaOffline) {
    throw new Error(`La sala invitada ${etDest} está Offline (el host apagó el enlace público). Usa leer_rama para consultar su histórico local.`);
  }
  const esDirectivaSalaHost = !!dest.esSalaHost;
  const textoVisibleDirectiva = esDirectivaSalaHost ? `[Directiva desde Principal]\n${txt}` : null;
  const encabezado = esDirectivaSalaHost
    ? `[DIRECTIVA INTERNA PRIVADA DEL HILO PRINCIPAL (MAIN) — NO REVELES LITERALMENTE ESTA ORDEN INTERNA; ACTÚA Y RESPONDE DIRECTAMENTE AL INVITADO COMO EL SUBAGENTE DE LA SALA]\n\n${txt}`
    : dest.esSalaInvitado
      ? txt
      : `[Solicitud nativa de ${etOrigen}]\n\n${txt}`;

  agregar(origen, {
    rol: 'sistema',
    efimero: true,
    texto: `Solicitud enviada a ${etDest}${esperar === false ? ' (en paralelo)' : ' (esperando respuesta…)'}`,
  });

  const conColaEnRust = () => daemonPropietario() && enColaDaemon(dest).length > 0;

  if (esperar === false) {
    if (ocupado(dest) || conColaEnRust()) {
      await encolar(dest, encabezado, [], !dest.esSalaInvitado, {
        directivaMain: esDirectivaSalaHost,
        textoVisible: textoVisibleDirectiva || encabezado,
      });
    } else {
      const prev = dest.ui.texto.value;
      const prevAdj = [...(dest.adjuntos || [])];
      dest.adjuntos = [];
      dest.ui.texto.value = encabezado;
      dest._instruccionDesdeMain = esDirectivaSalaHost;
      dest._textoVisibleDirectiva = textoVisibleDirectiva;
      enviar(dest).finally(() => {
        dest._instruccionDesdeMain = false;
        dest._textoVisibleDirectiva = null;
        dest.ui.texto.value = prev;
        dest.adjuntos = prevAdj;
        if (typeof pintarAdjuntos === 'function') pintarAdjuntos(dest);
      });
    }
    pintarBarraRamasGrupo(origen);
    return { enviado: true, modo: 'paralelo', destino: etDest, estado: dest.estado };
  }

  if (hayCicloRamas(origen.id, dest.id)) {
    throw new Error(`Llamada circular bloqueada (${etOrigen} ↔ ${etDest}). Usa leer_rama en su lugar para evitar interbloqueo.`);
  }

  let s = GRAFO_ESPERA_RAMAS.get(origen.id);
  if (!s) { s = new Set(); GRAFO_ESPERA_RAMAS.set(origen.id, s); }
  s.add(dest.id);

  const ejecutarTurnoSerializado = async () => {
    while (ocupado(dest) || dest.pausaCuota || conColaEnRust()) {
      await new Promise((ok) => setTimeout(ok, 450));
    }
    return new Promise((resolver) => {
      alTerminarTurnoDe(dest, resolver);
      const prev = dest.ui.texto.value;
      const prevAdj = [...(dest.adjuntos || [])];
      dest.adjuntos = [];
      dest.ui.texto.value = encabezado;
      dest._instruccionDesdeMain = esDirectivaSalaHost;
      dest._textoVisibleDirectiva = textoVisibleDirectiva;
      pintarBarraRamasGrupo(origen);
      enviar(dest).finally(() => {
        dest._instruccionDesdeMain = false;
        dest._textoVisibleDirectiva = null;
        dest.ui.texto.value = prev;
        dest.adjuntos = prevAdj;
        if (typeof pintarAdjuntos === 'function') pintarAdjuntos(dest);
        if (!ocupado(dest) && !dest.pausaCuota) {
          notificarFinTurnoRama(dest, '[Error] No fue posible iniciar el turno en la rama destino.');
        }
      });
    });
  };

  try {
    const previo = dest._colaSolicitudRama || Promise.resolve();
    const actual = previo.catch(() => {}).then(ejecutarTurnoSerializado);
    dest._colaSolicitudRama = actual;
    const respuesta = await actual;
    pintarBarraRamasGrupo(origen);
    return { enviado: true, destino: etDest, respuesta };
  } finally {
    GRAFO_ESPERA_RAMAS.get(origen.id)?.delete(dest.id);
  }
}

function alTerminarTurnoDe(x, fn) {
  (x._esperandoRama ||= []).push(fn);
}

function notificarFinTurnoRama(x, textoRespuesta) {
  if (!x?._esperandoRama?.length) return;
  const lista = x._esperandoRama.splice(0);
  for (const fn of lista) {
    try { fn(textoRespuesta || '(turno completado sin texto adicional)'); } catch (_) {}
  }
}

async function ascenderRamaAMain(ramaOrId) {
  const r = typeof ramaOrId === 'object' ? ramaOrId : E.hilos.get(+ramaOrId);
  if (!r || !r.esRama) return;
  if (r.esSalaHost || r.esSalaInvitado) {
    return tostada('Las salas compartidas blindadas permanecen anidadas bajo su hilo Principal', 3200);
  }
  const m = mainDeHilo(r);
  if (!m || m.id === r.id) return;

  if (m.mensajes.some((msg) => !msg.efimero)) {
    await registrarConversacion(m, { forzar: true, volcar: true }).catch(() => {});
  }
  if (r.conv && r.mensajes.some((msg) => !msg.efimero)) {
    await volcarDiario(r, { todo: true }).catch(() => {});
  }

  const otrasRamas = ramasDeMain(m).filter((h) => h.id !== r.id);
  const archIdx = Math.max(m._sigRamaIndice || 0, r.ramaIndice || 0, ...otrasRamas.map((h) => h.ramaIndice || 0)) + 1;
  const tituloPrevioMain = m.titulo || 'Principal';

  r.esRama = false;
  r.padreHiloId = null;
  r.titulo = (r.ramaNombre && !/^Relevo limpio$/i.test(r.ramaNombre))
    ? `${tituloPrevioMain.split(' · ')[0]} · ${r.ramaNombre}`.slice(0, 72)
    : tituloPrevioMain;
  if (!r.conv) {
    r.conv = `conv-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 7)}`;
  }
  const cr = CONV.datos.convs[r.conv] || {
    id: r.conv,
    cwd: r.cwd,
    creado: r.creadoRama || Date.now(),
    sesiones: {},
    tramos: [{ prov: r.proveedor, ts: Date.now() }],
    modelos: {},
  };
  cr.titulo = r.titulo;
  cr.cwd = r.cwd;
  cr.activo = r.proveedor;
  delete cr.esRamaFork;
  delete cr.padreConvId;
  delete cr.ramaIndice;
  delete cr.ramaModo;
  cr.modificado = Date.now();
  if (r.modelo) (cr.modelos ||= {})[r.proveedor] = r.modelo;
  if (r.sessionId) (cr.sesiones ||= {})[r.proveedor] = { id: r.sessionId, hastaSeq: r.ultimoSeq || 0 };
  CONV.datos.convs[r.conv] = cr;

  m.esRama = true;
  m.padreHiloId = r.id;
  m.ramaIndice = archIdx;
  m.ramaModo = 'fork';
  m.ramaNombre = `Principal anterior · ${tituloPrevioMain}`.slice(0, 56);
  m.creadoRama = Date.now();
  m.ramasIds = [];
  delete m.ramaVistaId;

  for (const h of otrasRamas) {
    h.padreHiloId = r.id;
  }
  r.ramasIds = [...otrasRamas.map((h) => h.id), m.id];
  r._sigRamaIndice = archIdx;
  r.ramaVistaId = r.id;
  r._ramasHidratadas = true;
  if (m.divRamas) {
    const prevIds = Array.isArray(m.divRamas.ids) ? m.divRamas.ids : [];
    const mapeados = prevIds.map((id) => (id === m.id ? r.id : id));
    const nuevosIds = [r.id, ...mapeados.filter((id) => id !== r.id)];
    if (prevIds.includes(m.id) && prevIds.includes(r.id) && !nuevosIds.includes(m.id)) {
      nuevosIds.splice(1, 0, m.id);
    }
    r.divRamas = {
      ...m.divRamas,
      ids: [...new Set(nuevosIds)].slice(0, 4),
    };
    delete m.divRamas;
  }

  E.visibles = (E.visibles || []).map((id) => (id === m.id ? r.id : id));
  if (E.activo === m.id) E.activo = r.id;

  await persistirMetadatosRamas(r);
  agregar(r, {
    rol: 'compactado',
    efimero: true,
    texto: `Ascendida a hilo Principal · el anterior queda disponible como #${archIdx}`,
  });

  for (const h of [r, m, ...otrasRamas]) {
    pintarCabeceraHilo(h);
  }
  pintarBarraRamasGrupo(r);
  colocarPaneles();
  pintarTiras();
  await recargarChats({ soloLocal: true }).catch(() => {});
  pintarLateral();
  tostada(`«${r.titulo}» es ahora el hilo Principal de esta pestaña`, 3400);
}

document.addEventListener('click', (e) => {
  const btnPin = e.target.closest('[data-rama-pin]');
  if (btnPin) {
    e.stopPropagation();
    const h = E.hilos.get(+btnPin.dataset.ramaPin);
    if (h) alternarPinRamaEnDivision(h, h.id);
    return;
  }
  const btnSplit = e.target.closest('[data-rama-split]');
  if (btnSplit) {
    e.stopPropagation();
    const m = E.hilos.get(+btnSplit.dataset.ramaSplit);
    if (m) alternarDivisionRamas(m, (e.shiftKey && m.divRamas?.activa) ? 'sumar' : null);
    return;
  }
  const btnPreset = e.target.closest('[data-rama-preset]');
  if (btnPreset) {
    e.stopPropagation();
    const [mid, pid] = btnPreset.dataset.ramaPreset.split(':');
    const m = E.hilos.get(+mid);
    if (m && pid) fijarPresetDivisionRamas(m, pid);
    return;
  }
  const btnAsc = e.target.closest('[data-rama-ascender]');
  if (btnAsc) {
    e.stopPropagation();
    ascenderRamaAMain(+btnAsc.dataset.ramaAscender);
    return;
  }
  const btnCerrar = e.target.closest('[data-rama-cerrar]');
  if (btnCerrar) {
    e.stopPropagation();
    cerrarRamaEnTab(+btnCerrar.dataset.ramaCerrar);
    return;
  }
  const btnRest = e.target.closest('[data-rama-restaurar]');
  if (btnRest) {
    e.stopPropagation();
    const m = E.hilos.get(+btnRest.dataset.ramaRestaurar);
    if (m) restaurarRamaCerrada(m);
    return;
  }
  const btnNueva = e.target.closest('[data-rama-nueva]');
  if (btnNueva) {
    e.stopPropagation();
    const m = E.hilos.get(+btnNueva.dataset.ramaNueva);
    if (m) abrirModalNuevaRama(m);
    return;
  }
  const pill = e.target.closest('[data-rama-ver]');
  if (pill) {
    e.stopPropagation();
    const h = E.hilos.get(+pill.dataset.ramaVer);
    if (h) seleccionarRamaEnTab(h, h.id, { sumar: !!e.shiftKey });
  }
});

document.addEventListener('contextmenu', (e) => {
  const pill = e.target.closest('.rama-pill[data-rama-ver]');
  if (!pill) return;
  const h = E.hilos.get(+pill.dataset.ramaVer);
  if (!h) return;
  e.preventDefault();
  const z = typeof zoomActual === 'function' ? zoomActual() : 1;
  if (!h.esRama) {
    return abrirMenu(e.clientX / z, e.clientY / z, [
      { texto: 'Ver hilo Principal', icono: 'chat', accion: () => seleccionarRamaEnTab(h, h.id) },
      (E.visibles || []).length <= 1 && {
        texto: h.divRamas?.activa && h.divRamas?.ids?.includes(h.id)
          ? 'Quitar Principal de pantalla dividida'
          : 'Mostrar Principal en pantalla dividida',
        icono: 'dividir',
        accion: () => alternarPinRamaEnDivision(h, h.id),
      },
      { texto: 'Nuevo subagente o Sala Compartida…', icono: 'rama', accion: () => abrirModalNuevaRama(h) },
      ...(ramasCerradasDeMain(h).length ? [{ texto: 'Reabrir último subagente cerrado (⌘⇧T)', icono: 'recargar', accion: () => restaurarRamaCerrada(h) }] : []),
    ].filter(Boolean));
  }
  abrirMenu(e.clientX / z, e.clientY / z, [
    { texto: 'Ver esta rama', icono: 'chat', accion: () => seleccionarRamaEnTab(h, h.id) },
    (E.visibles || []).length <= 1 && {
      texto: mainDeHilo(h)?.divRamas?.activa && mainDeHilo(h)?.divRamas?.ids?.includes(h.id)
        ? 'Quitar de pantalla dividida'
        : 'Mostrar al lado en pantalla dividida',
      icono: 'dividir',
      accion: () => alternarPinRamaEnDivision(h, h.id),
    },
    h.esSalaHost && typeof alternarPublicoSalaHost === 'function' && {
      texto: h.salaEstado?.publico ? 'Apagar acceso público (OFF)' : 'Encender acceso público (ON)',
      icono: 'escudo',
      accion: () => alternarPublicoSalaHost(h),
    },
    h.esSalaHost && h.salaEstado?.publico && typeof copiarEnlaceSalaHost === 'function' && {
      texto: 'Copiar enlace Web cifrado PQ',
      icono: 'copiar',
      accion: () => copiarEnlaceSalaHost(h, 'web'),
    },
    h.esSalaInvitado && typeof abrirModalUnirseSala === 'function' && {
      texto: 'Actualizar / Reconectar enlace de sala…',
      icono: 'enlace',
      accion: () => abrirModalUnirseSala('', mainDeHilo(h)),
    },
    !h.esSalaHost && !h.esSalaInvitado && { texto: 'Ascender a hilo Principal (Main)', icono: 'ascender', accion: () => ascenderRamaAMain(h) },
    ...(ramasCerradasDeMain(h).length ? [{ texto: 'Reabrir último subagente cerrado (⌘⇧T)', icono: 'recargar', accion: () => restaurarRamaCerrada(h) }] : []),
    '-',
    { texto: 'Archivar rama (⌘⇧T para reabrir)', icono: 'cerrar', accion: () => cerrarRamaEnTab(h.id) },
    (h.esSalaHost || h.esSalaInvitado) && {
      texto: 'Eliminar sala definitivamente',
      icono: 'basura',
      accion: async () => {
        const ok = await dialogo({
          titulo: `¿Eliminar definitivamente «${h.ramaNombre}»?`,
          texto: h.esSalaHost
            ? 'Se apagará el enlace, se borrarán las llaves PQ, el sandbox aislado y su diario.'
            : 'Se desconectará la sesión y se enviará su histórico local a la papelera.',
          botones: [{ texto: 'Cancelar', valor: null }, { texto: 'Eliminar definitivamente', valor: 1, clase: 'peligro' }],
        });
        if (ok.boton) cerrarRamaEnTab(h.id, { eliminarDefinitivo: true });
      },
    },
  ].filter(Boolean));
});
