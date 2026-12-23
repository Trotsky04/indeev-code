/* Barra lateral por actividad reciente. */

const CHATS_POR_PROYECTO = 5;

const INACTIVO_MS = 4 * 3600e3;

const actividadHilo = (x) => (ocupado(x) ? Date.now() : x.actividad || 0);
const proyectoTieneFlujoVivo = (ruta) => (typeof flujos === 'function' ? flujos() : []).some((f) => proyectoDe(f.cwd) === ruta && (typeof metricasFlujo === 'function' && metricasFlujo(f).vivo));
const proyectoActivo = (ruta) => proyectoTieneFlujoVivo(ruta) || [...E.hilos.values()].some((x) => {
  if (typeof esHiloInternoDeFlujo === 'function' && esHiloInternoDeFlujo(x)) return false;
  if (typeof esHiloRama === 'function' && esHiloRama(x)) return false;
  if (proyectoDe(x.cwd) !== ruta) return false;
  if (x.minimizado) return true;
  const grupo = [x, ...(typeof ramasDeMain === 'function' ? ramasDeMain(x) : [])];
  return grupo.some((h) => ocupado(h) || Date.now() - actividadHilo(h) < INACTIVO_MS);
});

function proyectos() {
  const todosFlujos = typeof flujos === 'function' ? flujos() : [];
  E._proyectos = [...new Set([
    ...E.chats.flatMap((c) => [c.cwd, proyectoDe(c.cwd)]),
    ...todosFlujos.flatMap((f) => [f.cwd, proyectoDe(f.cwd)]),
  ].filter(Boolean))];
  if (typeof sincronizarColoresProyectos === 'function') sincronizarColoresProyectos();
  const m = new Map();
  const asegurarGrupo = (p) => {
    let g = m.get(p);
    if (!g) { g = { ruta: p, chats: [], forksPorPadre: new Map(), flujos: [], ultimo: 0 }; m.set(p, g); }
    return g;
  };
  for (const c of E.chats) {
    const p = proyectoDe(c.cwd);
    const g = asegurarGrupo(p);
    if (c.esRamaFork && c.padreConvId) {
      const arr = g.forksPorPadre.get(c.padreConvId) || [];
      arr.push(c);
      g.forksPorPadre.set(c.padreConvId, arr);
    } else {
      g.chats.push(c);
    }
    g.ultimo = Math.max(g.ultimo, c.modificado || 0);
  }
  for (const f of todosFlujos) {
    if (!f?.cwd) continue;
    const p = proyectoDe(f.cwd);
    const g = asegurarGrupo(p);
    g.flujos.push(f);
    const st = typeof metricasFlujo === 'function' ? metricasFlujo(f) : null;
    const tFl = st?.corriendo > 0 ? Date.now() : (f.modificado || f.creado || 0);
    g.ultimo = Math.max(g.ultimo, tFl);
  }
  for (const x of E.hilos.values()) {
    if (typeof esHiloInternoDeFlujo === 'function' && esHiloInternoDeFlujo(x)) continue;
    if (typeof esHiloRama === 'function' && esHiloRama(x)) continue;
    const p = proyectoDe(x.cwd);
    const t = Math.max(actividadHilo(x), x.minimizado ? (x.actividad || Date.now()) : 0);
    const g = asegurarGrupo(p);
    if (t) g.ultimo = Math.max(g.ultimo, t);
    const yaEnLista = g.chats.some((c) => {
      const cid = typeof idCanonico === 'function' ? idCanonico(c.id) : c.id;
      return x.conv === cid || x.sessionId === c.id || x.sessionId === cid
        || Object.values(x.sesiones || {}).some((s) => s?.id === c.id || s?.id === cid);
    });
    if (!yaEnLista) {
      g.chats.push({
        id: x.conv || x.sessionId || `hilo:${x.id}`,
        _hiloVivoId: x.id,
        cwd: x.cwd,
        titulo: x.titulo || 'Chat nuevo',
        proveedor: x.proveedor,
        modificado: t || Date.now(),
      });
    }
  }
  for (const g of m.values()) {
    g.chats.sort((a, b) => b.modificado - a.modificado);
    g.flujos.sort((a, b) => (b.modificado || b.creado || 0) - (a.modificado || a.creado || 0));
    for (const arr of g.forksPorPadre.values()) arr.sort((a, b) => (a.ramaIndice || 0) - (b.ramaIndice || 0));
  }
  return [...m.values()].sort((a, b) => b.ultimo - a.ultimo);
}

const pestanaConChatId = (chatId) => [...E.hilos.values()].find((x) => x.chatId === chatId);

function hiloDeChat(id) {
  if (!id) return undefined;
  if (String(id).startsWith('hilo:')) return E.hilos.get(+String(id).slice(5));
  const cid = typeof idCanonico === 'function' ? idCanonico(id) : id;
  const abiertos = [...E.hilos.values()];
  const coincide = (x) => x.forkPendiente !== cid && (x._sesionMotorAlojado?.convId === cid || x.conv === cid || x.convRust === cid
    || x.sessionId === id || x.sessionId === cid || Object.values(x.sesiones || {}).some((s) => s?.id === id || s?.id === cid));
  return abiertos.find((x) => x.chatId === id)
    || abiertos.find((x) => !x._motorSinIdentidad && x.forkPendiente !== cid && x._sesionMotorAlojado?.convId === cid)
    || abiertos.find((x) => !x._motorSinIdentidad && coincide(x))
    || abiertos.find(coincide);
}

const plegar = (t) => String(t || '').toLowerCase().normalize('NFD').replace(/[̀-ͯ]/g, '');
const tieneBorrador = (c) => {
  const b = pref('borradores', {});
  const cid = typeof idCanonico === 'function' ? idCanonico(c.id) : c.id;
  const chatId = hiloDeChat(c.id)?.chatId || pref('chatIdsConBorrador', {})[cid];
  return !!((b[chatId] || b[cid] || b[c.id] || '').trim());
};

function filaChat(c, conProyecto = false, extra = '') {
  const x = hiloDeChat(c.id);
  const xRaiz = x && typeof mainDeHilo === 'function' ? mainDeHilo(x) : x;
  const tabRaiz = x && typeof idTabRaiz === 'function' ? idTabRaiz(x) : x?.id;
  const esActivoExacto = x && !xRaiz?.minimizado && E.vista.tipo === 'hilos' && E.activo === tabRaiz
    && (typeof hiloVisibleEnPane !== 'function' || hiloVisibleEnPane(x));
  const clsEstado = esActivoExacto ? ' activo' : (xRaiz?.minimizado ? ' minimizado-activo' : '');
  const luzViva = x ? ((typeof claseLuzGrupoTab === 'function' && xRaiz ? claseLuzGrupoTab(xRaiz) : claseLuz(x)) || 'activo') : 'apagada';
  const et = etiquetaDe(c.id);
  const marcaWt = x?.gitInfo?.esWorktree ? `<span class="wt-marca" title="Aislado en git worktree (${esc(x.gitInfo.rama || 'worktree')})">${IC.rama}</span>` : '';
  const pillMin = xRaiz?.minimizado
    ? `<span class="pill-min-activo${luzViva === 'trabajando' ? ' trabajando' : ''}" title="Chat abierto y minimizado (proceso activo · clic para restaurar pestaña)">${IC.minimizar}<span>activo</span></span>`
    : '';
  const agInfo = agenteDe(c, x);
  const agCompacto = extra ? { ...agInfo, provs: [agInfo.prov] } : agInfo;
  const tRel = c.modificado ? hace(c.modificado) : '';
  return `<div class="item chat-item${clsEstado}" data-chat="${esc(c.id)}" title="${esc(c.titulo)}${tRel ? ` · ${esc(tRel)}` : ''}${xRaiz?.minimizado ? ' · Minimizado (proceso activo)' : ''}">
    <span class="luz ${luzViva}"></span>
    <span class="nombre">${esc(c.titulo)}</span>
    ${pillMin}
    ${marcaWt}
    ${tieneBorrador(c) ? `<span class="borrador" title="Tiene un borrador sin enviar">${IC.lapiz}</span>` : ''}
    ${insigniaAgente(agCompacto)}
    ${et ? `<span class="etiqueta" style="--c:${ETIQUETAS[et]}"></span>` : ''}
    ${extra}
    ${conProyecto ? `<span class="mini-proy" style="--p:${colorProyecto(c.cwd)}">${esc(nombreCarpeta(proyectoDe(c.cwd)))}</span>` : ((xRaiz?.minimizado || extra) ? '' : `<span class="n">${tRel}</span>`)}
  </div>`;
}

function filaSubagenteVivo(r) {
  const m = typeof mainDeHilo === 'function' ? mainDeHilo(r) : r;
  const on = (m && !m.minimizado && E.vista.tipo === 'hilos' && E.activo === m.id && typeof hiloVisibleEnPane === 'function' && hiloVisibleEnPane(r))
    ? ' activo'
    : '';
  const esHost = !!r.esSalaHost;
  const esInv = !!r.esSalaInvitado;
  const icTipo = esHost ? IC.escudo : esInv ? IC.compartir : (r.ramaModo === 'fork' ? IC.rama : IC.nodoBlanco);
  const etTipo = esHost
    ? `Sala Host (${r.salaEstado?.publico ? 'ON' : 'OFF'})`
    : esInv
      ? `Sala Invitado (${r.salaOffline ? 'Offline' : 'PQ'})`
      : (r.ramaModo === 'fork' ? 'Fork' : 'En blanco');
  const luz = esInv ? (r.salaOffline ? 'apagada' : 'activo') : (claseLuz(r) || 'activo');
  const actividad = typeof actividadDeRama === 'function' ? actividadDeRama(r) : '';
  const nom = `#${r.ramaIndice || ''} ${r.ramaNombre || r.titulo || 'Subagente'}`.trim();
  return `<div class="item chat-item rama-fork-item${on}" data-subhilo="${r.id}" title="Subagente ${esc(etTipo)} · ${esc(nom)}">
    <span class="rama-tabulador" aria-hidden="true">${IC.codoRama}</span>
    <span class="luz ${luz}"></span>
    <span class="rama-glifo" aria-hidden="true">${icTipo}</span>
    <span class="nombre">${esc(nom)}${actividad ? `<small class="actividad-rama">${esc(actividad)}</small>` : ''}</span>
    ${insigniaAgente(agenteDe(null, r))}
  </div>`;
}

function filaRamaFork(c) {
  const x = hiloDeChat(c.id);
  if (x && x.esRama) return filaSubagenteVivo(x);
  const tabRaiz = x && typeof idTabRaiz === 'function' ? idTabRaiz(x) : null;
  const on = (x && E.vista.tipo === 'hilos' && E.activo === tabRaiz && typeof hiloVisibleEnPane === 'function' && hiloVisibleEnPane(x)) ? ' activo' : '';
  const nom = c.ramaIndice ? `#${c.ramaIndice} ${c.titulo}` : c.titulo;
  return `<div class="item chat-item rama-fork-item${on}" data-rama-fork="${esc(c.id)}" title="Rama Fork · ${esc(nom)} (se abre dentro de la pestaña del hilo principal)">
    <span class="rama-tabulador" aria-hidden="true">${IC.codoRama}</span>
    ${x ? `<span class="luz ${claseLuz(x)}"></span>` : `<span class="luz apagada"></span>`}
    <span class="rama-glifo" aria-hidden="true">${IC.rama}</span>
    <span class="nombre">${esc(nom)}</span>
    ${insigniaAgente(agenteDe(c, x))}
  </div>`;
}

function subagentesDeChatLateral(c, g) {
  const cid = typeof idCanonico === 'function' ? idCanonico(c.id) : c.id;
  const x = hiloDeChat(c.id);
  const xRaiz = x && typeof mainDeHilo === 'function' ? mainDeHilo(x) : x;
  const ramasVivas = (xRaiz && !xRaiz.esRama && typeof ramasDeMain === 'function')
    ? ramasDeMain(xRaiz)
    : [];
  const convsVivos = new Set(ramasVivas.map((r) => r.conv).filter(Boolean));
  const forksCandidatos = [
    ...(g?.forksPorPadre?.get(cid) || []),
    ...(c.id !== cid ? (g?.forksPorPadre?.get(c.id) || []) : []),
    ...(xRaiz?.conv && xRaiz.conv !== cid && xRaiz.conv !== c.id ? (g?.forksPorPadre?.get(xRaiz.conv) || []) : []),
  ];
  const vistos = new Set();
  const forksDisco = [];
  for (const fk of forksCandidatos) {
    if (!fk?.id || vistos.has(fk.id) || convsVivos.has(fk.id)) continue;
    vistos.add(fk.id);
    forksDisco.push(fk);
  }
  const items = [
    ...ramasVivas.map((r) => ({ tipo: 'vivo', indice: r.ramaIndice || 0, r })),
    ...forksDisco.map((fk) => ({ tipo: 'disco', indice: fk.ramaIndice || 0, fk })),
  ].sort((a, b) => a.indice - b.indice);
  const clave = xRaiz ? `hilo:${xRaiz.id}` : `chat:${cid}`;
  return { clave, items };
}

function describirAtencionHilo(x) {
  if (!x) return null;
  if (x.permisos?.size > 0) {
    const pend = x.mensajes.filter((m) => m.rol === 'permiso' && !m.resuelto);
    const m = pend[pend.length - 1];
    if (pend.some((p) => p.nombre === 'AskUserQuestion')) {
      const q = pend.find((p) => p.nombre === 'AskUserQuestion')?.entrada?.questions?.[0]?.question || 'Espera tu respuesta';
      return { x, prioridad: 0, clase: 'espera', luz: 'espera', etiqueta: 'Pregunta', detalle: q, ts: x.actividad || Date.now(), bloqueado: true };
    }
    if (pend.some((p) => p.nombre === 'ExitPlanMode')) {
      return { x, prioridad: 0, clase: 'plan', luz: 'espera', etiqueta: 'Plan', detalle: 'Propone un plan para continuar', ts: x.actividad || Date.now(), bloqueado: true };
    }
    if (pend.some((p) => p.nombre === 'Elicitacion')) {
      const srv = pend.find((p) => p.nombre === 'Elicitacion')?.entrada?.servidor || 'MCP';
      return { x, prioridad: 0, clase: 'espera', luz: 'espera', etiqueta: 'Datos MCP', detalle: `${srv} solicita confirmación`, ts: x.actividad || Date.now(), bloqueado: true };
    }
    const nom = m?.nombre || 'Herramienta';
    const e = m?.entrada || {};
    const det = nom === 'Bash' || nom === 'run_command'
      ? String(e.command || e.CommandLine || '').replace(/\s+/g, ' ').trim().slice(0, 80)
      : (e.file_path || e.Path ? corta(String(e.file_path || e.Path)) : (m?.descripcion || `Autorizar ${nom}`));
    return { x, prioridad: 0, clase: 'espera', luz: 'espera', etiqueta: `Permiso · ${nom}`, detalle: det || `Autorizar ${nom}`, ts: x.actividad || Date.now(), bloqueado: true };
  }
  if (x.ui?.porRevisar) {
    return { x, prioridad: 1, clase: 'error', luz: 'espera', etiqueta: 'Revisar',
      detalle: x.ui.porRevisar === 1 ? 'Un aviso pendiente' : `${x.ui.porRevisar} avisos pendientes`,
      ts: x.actividad || 0, bloqueado: true };
  }
  if (x.atencion?.tipo === 'error') {
    return { x, prioridad: 1, clase: 'error', luz: 'error', etiqueta: 'Error', detalle: x.atencion.resumen || 'Terminó con error', ts: x.atencion.ts || Date.now(), bloqueado: false };
  }
  if (x.atencion?.tipo === 'listo') {
    return { x, prioridad: 2, clase: 'listo', luz: 'listo-nuevo', etiqueta: `Listo · ${hace(x.atencion.ts || Date.now())}`, detalle: x.atencion.resumen || 'Turno completado sin leer', ts: x.atencion.ts || Date.now(), bloqueado: false };
  }
  return null;
}

function itemsAtencion() {
  const out = [];
  for (const x of E.hilos.values()) {
    const it = describirAtencionHilo(x);
    if (it) out.push(it);
  }
  return out.sort((a, b) => (a.prioridad - b.prioridad) || (b.ts - a.ts));
}

function bandejaAtencionHtml() {
  const items = itemsAtencion();
  const sueltos = PERMISOS_DAEMON.sueltos.size;
  if (!items.length && !sueltos) return '';
  const hayBloqueo = sueltos || items.some((i) => i.prioridad === 0);
  const hayError = !hayBloqueo && items.some((i) => i.prioridad === 1);
  const hayDescartables = items.some((i) => !i.bloqueado);
  const tono = hayBloqueo ? 'urgente' : hayError ? 'alerta' : 'calma';
  return `<section class="bandeja-atencion ${tono}" aria-label="Chats que requieren tu atención">
    <header class="ba-cab">
      <span class="ba-pulso"></span>
      <span class="ba-titulo">Requieren tu atención</span>
      <span class="ba-cuenta">${items.length + (sueltos ? 1 : 0)}</span>
      <span class="espacio"></span>
      ${hayDescartables ? '<button type="button" class="ba-limpiar" data-limpiar-atencion="1" title="Marcar terminados como vistos">Limpiar</button>' : ''}
      <kbd class="ba-atajo" title="Saltar al siguiente chat pendiente (⌘⇧U)">⌘⇧U</kbd>
    </header>
    <div class="ba-lista">
      ${sueltos ? `<button type="button" class="ba-item espera" data-permisos-sueltos>
        <span class="ba-fila1"><span class="luz espera"></span><span class="ba-nom">Otros chats</span>
        <span class="ba-pill espera">${sueltos === 1 ? '1 permiso' : sueltos + ' permisos'}</span></span></button>` : ''}
      ${items.map((it) => {
        const x = it.x;
        const cwdVis = typeof cwdProyectoVisual === 'function' ? cwdProyectoVisual(x) : x.cwd;
        const proy = nombreCarpeta(proyectoDe(cwdVis));
        const col = colorProyecto(cwdVis);
        const logo = typeof badgeProv === 'function' ? badgeProv(x.proveedor, 'mini') : '';
        return `<div class="ba-item ${it.clase}" data-atencion-hilo="${x.id}" title="${esc(proy)} · ${esc(x.titulo)} — ${esc(it.detalle)}">
          <div class="ba-fila1">
            <span class="luz ${it.luz}"></span>
            ${logo}
            <span class="ba-nom">${esc(x.titulo)}</span>
            ${x.gitInfo?.esWorktree ? `<span class="wt-marca" title="Worktree aislado">${IC.rama}</span>` : ''}
            <span class="ba-pill ${it.clase}">${esc(it.etiqueta)}</span>
            ${!it.bloqueado ? `<button type="button" class="ba-descartar" data-descartar-atencion="${x.id}" title="Marcar como visto">${IC.cerrar}</button>` : ''}
          </div>
          <div class="ba-fila2">
            <span class="mini-proy" style="--p:${col}">${esc(proy)}</span>
            <span class="ba-det">${esc(it.detalle)}</span>
          </div>
        </div>`;
      }).join('')}
    </div>
  </section>`;
}

function enfocarAtencionHilo(id) {
  const x = E.hilos.get(+id);
  if (!x) return;
  if (x.atencion) x.atencion = null;
  if (!x.esRama && x.ramaVistaId && x.ramaVistaId !== x.id) seleccionarRamaEnTab(x, x.id);
  else mostrarHilo(x.id);
  if (!x.permisos?.size && x.ui?.porRevisar) consultarActividadHilo(x);
  if (x.permisos?.size > 0 && x.ui?.mensajes) {
    setTimeout(() => {
      const card = x.ui.mensajes.querySelector('.permiso:not(.resuelto)');
      if (card) {
        card.scrollIntoView({ behavior: 'smooth', block: 'center' });
        card.classList.add('destello-atencion');
        setTimeout(() => card.classList.remove('destello-atencion'), 1400);
      }
    }, 40);
  }
}

function irSiguienteAtencion() {
  const items = itemsAtencion();
  if (!items.length && PERMISOS_DAEMON.sueltos.size) return consultarPermisosSueltos();
  if (!items.length) return tostada('Ningún chat requiere tu atención ahora mismo', 2000);
  const idxActual = items.findIndex((it) => it.x.id === E.activo && E.vista.tipo === 'hilos');
  const elegido = items[(idxActual + 1) % items.length];
  enfocarAtencionHilo(elegido.x.id);
}

function listaPrefRutas(k) {
  const v = pref(k, []);
  if (Array.isArray(v)) return v;
  if (v && typeof v === 'object') return Object.keys(v).filter((r) => v[r]);
  return [];
}

function proyectoAbierto(ruta, enSeccionActivos = false) {
  const colapsados = (E._proyColapsados ||= new Set());
  const expandidos = (E._proyExpandidos ||= new Set());
  if (enSeccionActivos) return !colapsados.has(ruta);
  return expandidos.has(ruta);
}
function alternarProyecto(ruta, enSeccionActivos = false) {
  const colapsados = (E._proyColapsados ||= new Set());
  const expandidos = (E._proyExpandidos ||= new Set());
  const abierto = proyectoAbierto(ruta, enSeccionActivos);
  if (enSeccionActivos) {
    if (abierto) colapsados.add(ruta);
    else colapsados.delete(ruta);
  } else {
    if (abierto) expandidos.delete(ruta);
    else expandidos.add(ruta);
  }
}
function expandirProyectoSesion(ruta) {
  if (!ruta) return;
  (E._proyColapsados ||= new Set()).delete(ruta);
  (E._proyExpandidos ||= new Set()).add(ruta);
}

function grupoProyecto(g, modoSeccion = 'otros') {
  const enActivos = modoSeccion === 'activos';
  const abierto = proyectoAbierto(g.ruta, enActivos);
  const h = [cabProyecto(g, false, !abierto, modoSeccion)];
  if (!abierto) return h.join('');
  const abiertos = g.chats.filter((c) => {
    const x = hiloDeChat(c.id);
    if (!x) return false;
    const xRaiz = typeof mainDeHilo === 'function' ? mainDeHilo(x) : x;
    if (xRaiz?.minimizado) return true;
    const grupo = [xRaiz, ...(typeof ramasDeMain === 'function' ? ramasDeMain(xRaiz) : [])];
    return grupo.some((s) => ocupado(s) || Date.now() - actividadHilo(s) < INACTIVO_MS) || E.activo === xRaiz.id;
  });
  let listaEfectiva;
  if (enActivos) {
    listaEfectiva = abiertos.length ? abiertos : g.chats.slice(0, 1);
  } else {
    const todosAbiertos = g.chats.filter((c) => hiloDeChat(c.id));
    listaEfectiva = [...new Set([...todosAbiertos, ...g.chats.slice(0, CHATS_POR_PROYECTO)])];
  }
  const htmlFlujos = typeof filaFlujoLateral === 'function'
    ? (g.flujos || [])
      .filter((f) => !enActivos || (typeof metricasFlujo === 'function' && metricasFlujo(f).vivo))
      .map((f) => filaFlujoLateral(f, false))
      .join('')
    : '';
  const subExp = (E._subExpandidosChat ||= new Set());
  const htmlChats = listaEfectiva.map((c) => {
    const { clave, items } = subagentesDeChatLateral(c, g);
    if (!items.length) return filaChat(c);
    const abiertoSub = subExp.has(clave);
    const haySubTrabajando = items.some((it) => it.tipo === 'vivo' && (ocupado(it.r) || it.r.permisos?.size));
    const pillToggle = `<button type="button" class="chat-sub-toggle${abiertoSub ? ' abierto' : ''}${haySubTrabajando ? ' vivo' : ''}" data-toggle-subchats="${esc(clave)}" title="${abiertoSub ? 'Ocultar' : 'Mostrar'} ${items.length} subagente${items.length === 1 ? '' : 's'} de este chat">${IC.flecha}${IC.rama}<span>${items.length}</span></button>`;
    const htmlHijos = abiertoSub
      ? items.map((it) => (it.tipo === 'vivo' ? filaSubagenteVivo(it.r) : filaRamaFork(it.fk))).join('')
      : '';
    return filaChat(c, false, pillToggle) + htmlHijos;
  }).join('');
  const vacioProy = (!htmlFlujos && !htmlChats)
    ? `<div class="item ver-todos" data-nuevo="${esc(g.ruta)}">+ Nuevo chat en ${esc(nombreCarpeta(g.ruta))}</div>`
    : '';
  h.push(`<div class="grupo" style="--p:${colorProyecto(g.ruta)}">${htmlFlujos}${htmlChats}${vacioProy}
    ${g.chats.length > listaEfectiva.length ? `<div class="item ver-todos" data-explorar="${esc(g.ruta)}">Ver los ${g.chats.length} chats</div>` : ''}</div>`);
  return h.join('');
}

let _tsScrollNav = 0;
let _timerPintarLatDiferido = 0;
$('#navegacion')?.addEventListener('scroll', () => {
  _tsScrollNav = performance.now();
}, { passive: true });

function aplicarHtmlNavegacion(nav, html) {
  if (!nav || nav._htmlPrevio === html) return;
  const st = nav.scrollTop;
  nav._htmlPrevio = html;
  nav.innerHTML = html;
  if (st > 0) nav.scrollTop = st;
}

function pintarLateral({ inmediato = false } = {}) {
  const nav = $('#navegacion');
  if (!nav) return;
  const q = $('#buscar').value.trim();
  if (!inmediato && !q && performance.now() - _tsScrollNav < 260) {
    clearTimeout(_timerPintarLatDiferido);
    _timerPintarLatDiferido = setTimeout(() => pintarLateral({ inmediato: true }), 270);
    return;
  }
  const grupos = proyectos();
  const h = [];

  if (q) {
    const pq = plegar(q), palabras = pq.split(/\s+/).filter(Boolean);
    const texto = (c) => c._busqueda || plegar(`${c.titulo} ${c.primero || ''} ${c.ultimo || ''} ${nombreCarpeta(proyectoDe(c.cwd))}`);
    const sinteticosVivos = grupos.flatMap((g) => g.chats).filter((c) => String(c.id).startsWith('hilo:'));
    const ramas = [...E.hilos.values()].filter(r => r.esRama && !r.efimero && !r.esSalaHost && !r.esSalaInvitado
      && !r.flujo && palabras.every(p => plegar(r.ramaNombre || r.titulo || '').includes(p))).slice(0, 40);
    const hits = [...sinteticosVivos, ...E.chats].filter((c) => !c.esRamaFork && palabras.every((p) => texto(c).includes(p))).slice(0, 40);
    const flHits = (typeof flujos === 'function' ? flujos() : []).filter((f) => palabras.every((p) => plegar(`${f.nombre} ${nombreCarpeta(proyectoDe(f.cwd))}`).includes(p)));
    const proys = grupos.filter((g) => plegar(g.ruta).includes(pq)).slice(0, 6);
    if (proys.length) h.push('<div class="seccion">Proyectos</div>', ...proys.map((g) => cabProyecto(g, true)));
    if (flHits.length && typeof filaFlujoLateral === 'function') h.push(`<div class="seccion">Flujos · ${flHits.length}</div>`, ...flHits.map((f) => filaFlujoLateral(f, true)));
    if (ramas.length) h.push(`<div class="seccion">Subagentes · ${ramas.length}</div>`, ...ramas.map(filaSubagenteVivo));
    if (hits.length) h.push(`<div class="seccion">Coinciden · ${hits.length}</div>`, ...hits.map((c) => filaChat(c, true)));
    const sem = (E._semantica?.q === q ? E._semantica.ids : [])
      .map((id) => E.chatsPorId?.get(id) || E.chats.find((c) => c.id === id))
      .filter((c) => c && !c.esRamaFork && !hits.includes(c));
    const ollamaDisponible = E.proveedores?.herramientasMac?.ollama !== false || pref('urlOllama', 'http://localhost:11434') !== 'http://localhost:11434';
    if (sem.length) h.push('<div class="seccion">Por significado</div>', ...sem.map((c) => filaChat(c, true)));
    else if (ollamaDisponible && E._semantica?.q !== q && pref('busquedaSemantica', true) && q.length >= 3) h.push('<div class="vacio-lateral buscando">Buscando por significado…</div>');
    if (E._semantica?.q === q && E._semantica.error) h.push(`<div class="vacio-lateral">${esc(E._semantica.error)}</div>`);
    if (!ramas.length && !hits.length && !flHits.length && !proys.length && !sem.length && (!ollamaDisponible || E._semantica?.q === q)) h.push('<div class="vacio-lateral">Sin resultados</div>');
    aplicarHtmlNavegacion(nav, h.join(''));
    return;
  }

  const bandeja = bandejaAtencionHtml();
  if (bandeja) h.push(bandeja);

  const mapaGrupos = new Map(grupos.map((g) => [g.ruta, g]));
  const favRutas = [...new Set(pref('favCarpetas', []).filter(Boolean).map((p) => proyectoDe(p)))];
  const favRutasSet = new Set(favRutas);
  const gruposFav = favRutas
    .map((ruta) => mapaGrupos.get(ruta) || { ruta, chats: [], forksPorPadre: new Map(), flujos: [], ultimo: 0 })
    .sort((a, b) => (proyectoActivo(b.ruta) - proyectoActivo(a.ruta)) || (b.ultimo - a.ultimo));
  const favC = pref('favChats', [])
    .map((id) => E.chatsPorId?.get(id) || E.chats.find((c) => c.id === id))
    .filter((c) => c && !favRutasSet.has(proyectoDe(c.cwd)));
  if (gruposFav.length || favC.length) {
    h.push('<div class="seccion">Favoritos</div>');
    for (const g of gruposFav) h.push(grupoProyecto(g, 'favoritos'));
    for (const c of favC) h.push(filaChat(c, true));
  }

  const restoGrupos = grupos.filter((g) => !favRutasSet.has(g.ruta));
  const SEMANA = 7 * 86400e3, ahora = Date.now();
  const activos = restoGrupos.filter((g) => proyectoActivo(g.ruta));
  if (activos.length) h.push('<div class="seccion">Activos</div>', ...activos.map((g) => grupoProyecto(g, 'activos')));
  const recientes = restoGrupos.filter((g) => !activos.includes(g) && ahora - g.ultimo < SEMANA).slice(0, 5);
  if (recientes.length) h.push('<div class="seccion">Recientes</div>', ...recientes.map((g) => grupoProyecto(g, 'recientes')));
  const otros = restoGrupos.filter((g) => !activos.includes(g) && !recientes.includes(g));
  if (otros.length) {
    const abierta = !!E._seccionProyectosAbierta;
    h.push(`<div class="seccion seccion-plegable${abierta ? ' abierta' : ''}" data-toggle-proyectos="1"><span>Proyectos · ${otros.length}</span><span class="chev">${IC.flecha}</span></div>`);
    if (abierta) {
      const visibles = E._verTodosProyectos ? otros : otros.slice(0, 14);
      h.push(...visibles.map((g) => grupoProyecto(g, 'proyectos')));
      if (otros.length > visibles.length) h.push(`<div class="item ver-todos" data-mas-proyectos="1">Ver ${otros.length - visibles.length} proyectos más</div>`);
    }
  }
  if (!grupos.length && !gruposFav.length) h.push('<div class="vacio-lateral">Aún no hay chats. Empieza uno con ⌘N.</div>');
  aplicarHtmlNavegacion(nav, h.join(''));
}

let tSemantica = 0;
function buscarPorSignificado() {
  clearTimeout(tSemantica);
  const q = $('#buscar').value.trim();
  if (!q || q.length < 3 || !pref('busquedaSemantica', true)) return;
  const url = pref('urlOllama', 'http://localhost:11434');
  if (E.proveedores?.herramientasMac?.ollama === false && url === 'http://localhost:11434') {
    E._semantica = { q, ids: [] };
    return;
  }
  tSemantica = setTimeout(async () => {
    const docs = E.chats.slice(0, 1500).map((c) => ({ id: c.id, version: String(c.modificado), texto: `${c.titulo}\n${nombreCarpeta(proyectoDe(c.cwd))}\n${(c.primero || '').slice(0, 600)}\n${(c.ultimo || '').slice(0, 600)}` }));
    try {
      const r = await invoke('buscar_semantico', { consulta: q, docs, modelo: pref('modeloEmbeddings', 'qwen3-embedding:0.6b'), url });
      E._semantica = { q, ids: r.filter(([, s]) => s >= pref('umbralSemantico', 0.45)).slice(0, 15).map(([id]) => id) };
    } catch (e) {
      const msg = String(e || '');

      E._semantica = /ollama no responde/i.test(msg)
        ? { q, ids: [] }
        : { q, ids: [], error: `Búsqueda semántica: ${msg.slice(0, 120)}` };
    }
    if ($('#buscar').value.trim() === q) pintarLateral();
  }, 450);
}

function cabProyecto(g, plano, cerrado, modoSeccion = 'otros') {
  const vivos = [...E.hilos.values()].filter((x) => !(typeof esHiloInternoDeFlujo === 'function' && esHiloInternoDeFlujo(x)) && proyectoDe(x.cwd) === g.ruta);
  const flCorriendo = (g.flujos || []).some((f) => typeof metricasFlujo === 'function' && metricasFlujo(f).corriendo > 0);
  const trabajando = flCorriendo || vivos.some((x) => x.estado === 'trabajando' || x.permisos.size);
  const totalItems = (g.chats?.length || 0) + (g.flujos?.length || 0);
  return `<div class="item proyecto${plano ? ' plano' : ''}${cerrado ? ' cerrado' : ''}" data-proyecto="${esc(g.ruta)}" data-sec-proy="${esc(modoSeccion)}" title="${esc(corta(g.ruta))}">
    ${plano ? '' : `<span class="chev">${IC.flecha}</span>`}
    <span class="pdot${trabajando ? ' vivo' : ''}" style="--p:${colorProyecto(g.ruta)}"></span>
    <span class="nombre">${esc(nombreCarpeta(g.ruta))}</span>
    ${esFavCarpeta(g.ruta) ? IC.estrellaLlena.replace('<svg', '<svg class="fav"') : ''}
    <span class="n">${totalItems || ''}</span>
    <span class="mas-chat-split">
      <button class="mas-chat" data-nuevo="${esc(g.ruta)}" title="Nuevo chat con proveedor predeterminado">${IC.mas}</button>
      <button class="mas-chat mas-chat-drop" data-nuevo-menu="${esc(g.ruta)}" title="Nuevo chat eligiendo otro proveedor o modelo">${IC.chevAbajo}</button>
    </span>
  </div>`;
}

const claseLuz = (x) => (
  x.permisos.size ? 'espera'
  : x.pausaCuota ? 'espera'
  : x.atencion?.tipo === 'error' ? 'error'
  : x.estado === 'trabajando' || x.estado === 'arrancando' ? 'trabajando'
  : x.atencion?.tipo === 'listo' ? 'listo-nuevo'
  : x.estado === 'activo' ? 'activo' : ''
);

function limpiarBuscadorLateral() {
  const b = $('#buscar');
  if (!b || !b.value) return false;
  clearTimeout(tSemantica);
  b.value = '';
  E._semantica = null;
  b.blur();
  pintarLateral();
  return true;
}

$('#navegacion').addEventListener('click', (e) => {
  const tgProy = e.target.closest('[data-toggle-proyectos]');
  if (tgProy) {
    E._seccionProyectosAbierta = !E._seccionProyectosAbierta;
    return pintarLateral();
  }
  const tgSub = e.target.closest('[data-toggle-subchats]');
  if (tgSub) {
    e.stopPropagation();
    const k = tgSub.dataset.toggleSubchats;
    const s = (E._subExpandidosChat ||= new Set());
    if (s.has(k)) s.delete(k); else s.add(k);
    return pintarLateral();
  }
  const subVivo = e.target.closest('[data-subhilo]');
  if (subVivo) {
    e.stopPropagation();
    const r = E.hilos.get(+subVivo.dataset.subhilo);
    limpiarBuscadorLateral();
    if (r && typeof seleccionarRamaEnTab === 'function') seleccionarRamaEnTab(r, r.id);
    return;
  }
  const flCard = e.target.closest('[data-abrir-flujo-lat]');
  if (flCard) {
    e.stopPropagation();
    const idFl = flCard.dataset.abrirFlujoLat;
    limpiarBuscadorLateral();
    if (typeof abrirVisorFlujo === 'function') abrirVisorFlujo(idFl);
    else irA('flujos', { flujo: idFl });
    return;
  }
  const limpiar = e.target.closest('[data-limpiar-atencion]');
  if (limpiar) {
    e.stopPropagation();
    for (const x of E.hilos.values()) if (x.atencion) x.atencion = null;
    pintarLateral(); pintarTiras();
    return;
  }
  const desc = e.target.closest('[data-descartar-atencion]');
  if (desc) {
    e.stopPropagation();
    const x = E.hilos.get(+desc.dataset.descartarAtencion);
    if (x) { x.atencion = null; pintarLateral(); pintarTiras(); }
    return;
  }
  if (e.target.closest('[data-permisos-sueltos]')) return consultarPermisosSueltos();
  const ba = e.target.closest('[data-atencion-hilo]');
  if (ba) {
    e.stopPropagation();
    return enfocarAtencionHilo(+ba.dataset.atencionHilo);
  }
  const nm = e.target.closest('[data-nuevo-menu]');
  if (nm) {
    e.stopPropagation();
    if (typeof abrirMenuNuevoChatConModelo === 'function') abrirMenuNuevoChatConModelo(e, nm.dataset.nuevoMenu);
    return;
  }
  const n = e.target.closest('[data-nuevo]');
  if (n) { e.stopPropagation(); limpiarBuscadorLateral(); return nuevoHilo(n.dataset.nuevo); }
  const rk = e.target.closest('[data-rama-fork]');
  if (rk) {
    e.stopPropagation();
    const idRk = rk.dataset.ramaFork;
    limpiarBuscadorLateral();
    if (typeof abrirRamaForkDesdeLateral === 'function') abrirRamaForkDesdeLateral(idRk);
    return;
  }
  const it = e.target.closest('.item');
  if (!it) return;
  if (it.dataset.chat) {
    const cid = it.dataset.chat;
    limpiarBuscadorLateral();
    const xv = hiloDeChat(cid);
    if (xv && (cid.startsWith('hilo:') || xv.minimizado)) return mostrarHilo(xv.id);
    const c = E.chatsPorId?.get(cid) || E.chats.find((c) => c.id === cid);
    if (c) abrirChat(c);
    else if (xv) mostrarHilo(xv.id);
    return;
  }
  if (it.dataset.explorar) { const r = it.dataset.explorar; limpiarBuscadorLateral(); return irExplorador(r); }
  if (it.dataset.carpeta) { const r = it.dataset.carpeta; limpiarBuscadorLateral(); return irExplorador(r); }
  if (it.dataset.masProyectos) { E._verTodosProyectos = true; return pintarLateral(); }
  if (it.dataset.proyecto) {
    const rutaProy = it.dataset.proyecto;
    const enActivos = it.dataset.secProy === 'activos';
    if (e.target.closest('.chev') || !it.classList.contains('plano')) {
      alternarProyecto(rutaProy, enActivos);
      return pintarLateral();
    }
    limpiarBuscadorLateral();
    return irExplorador(rutaProy);
  }
});
$('#navegacion').addEventListener('dblclick', (e) => {
  const it = e.target.closest('.item.proyecto');
  if (it) irExplorador(it.dataset.proyecto);
});
$('#navegacion').addEventListener('contextmenu', (e) => {
  const it = e.target.closest('.item');
  if (!it) return;
  if (it.dataset.flujoLat && typeof menuFlujoLateral === 'function') {
    const f = typeof flujoDe === 'function' ? flujoDe(it.dataset.flujoLat) : null;
    if (f) menuFlujoLateral(e, f);
    return;
  }
  if (it.dataset.subhilo) {
    e.preventDefault();
    const r = E.hilos.get(+it.dataset.subhilo);
    if (!r) return;
    const z = typeof zoomActual === 'function' ? zoomActual() : 1;
    abrirMenu(e.clientX / z, e.clientY / z, [
      { texto: 'Abrir subagente en su pestaña', icono: 'chat', accion: () => seleccionarRamaEnTab(r, r.id) },
      (E.visibles || []).length <= 1 && {
        texto: 'Ver lado a lado con Principal',
        icono: 'dividir',
        accion: () => {
          seleccionarRamaEnTab(r, r.id);
          if (typeof alternarDivisionRamas === 'function') alternarDivisionRamas(r, true);
        },
      },
      '-',
      { texto: 'Archivar subagente (⌘⇧T para reabrir)', icono: 'cerrar', accion: () => cerrarRamaEnTab(r.id) },
    ].filter(Boolean));
    return;
  }
  if (it.dataset.ramaFork) {
    e.preventDefault();
    const cid = it.dataset.ramaFork;
    const x = hiloDeChat(cid);
    const z = typeof zoomActual === 'function' ? zoomActual() : 1;
    abrirMenu(e.clientX / z, e.clientY / z, [
      { texto: 'Abrir rama en su pestaña', icono: 'chat', accion: () => abrirRamaForkDesdeLateral(cid) },
      x && '-',
      x && { texto: 'Eliminar rama Fork…', icono: 'basura', accion: () => cerrarRamaEnTab(x.id) },
    ].filter(Boolean));
    return;
  }
  if (it.dataset.chat) {
    const cid = it.dataset.chat;
    const xv = hiloDeChat(cid);
    const c = E.chatsPorId?.get(cid) || E.chats.find((c) => c.id === cid)
      || (xv ? { id: cid, cwd: xv.cwd, titulo: xv.titulo, proveedor: xv.proveedor, archivo: xv.archivo || '' } : null);
    if (c) menuChat(e, c);
  }
  else if (it.dataset.proyecto || it.dataset.carpeta) menuCarpeta(e, it.dataset.proyecto || it.dataset.carpeta);
});
let tBuscarInput = 0;
$('#buscar').addEventListener('input', () => {
  clearTimeout(tBuscarInput);
  tBuscarInput = setTimeout(() => { pintarLateral(); }, 95);
  buscarPorSignificado();
});
$('#buscar').addEventListener('keydown', (e) => {
  if (e.key === 'Escape') { clearTimeout(tBuscarInput); limpiarBuscadorLateral(); e.target.blur(); }
  if (e.key === 'Enter') {
    clearTimeout(tBuscarInput);
    pintarLateral();
    const p = $('#navegacion .chat-item, #navegacion .flujo-item');
    if (p) p.click();
  }
});
$('#pie-lateral').addEventListener('click', (e) => {
  const b = e.target.closest('[data-ir]');
  if (b) irA(b.dataset.ir);
});

setInterval(() => { if (!document.hidden && !$('#buscar').value.trim()) pintarLateral(); }, 60e3);
