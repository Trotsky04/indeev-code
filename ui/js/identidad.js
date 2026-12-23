/* Proyectos, favoritos, etiquetas y escala. */

const ETIQUETAS = {
  rojo: '#ff5f57', naranja: '#ff9f0a', amarillo: '#ffd60a', verde: '#30d158',
  turquesa: '#22d3ee', azul: '#0a84ff', indigo: '#6366f1', morado: '#bf5af2',
  rosa: '#f472b6', gris: '#98989d',
};

const PALETA_PROYECTOS = [
  '#34d399', '#60a5fa', '#f97316', '#c084fc', '#fbbf24', '#f43f5e', '#22d3ee', '#a3e635',
  '#f472b6', '#818cf8', '#fb923c', '#2dd4bf', '#e879f9', '#facc15', '#38bdf8', '#4ade80',
  '#f87171', '#a78bfa', '#d97706', '#06b6d4', '#84cc16', '#ec4899', '#6366f1', '#10b981',
  '#eab308', '#ef4444', '#14b8a6', '#d946ef', '#0ea5e9', '#65a30d', '#fb7185', '#8b5cf6',
];

function oklchAHex(L, C, Hdeg) {
  const h = (Hdeg * Math.PI) / 180;
  const a = C * Math.cos(h), b = C * Math.sin(h);
  const l_ = L + 0.3963377774 * a + 0.2158037573 * b;
  const m_ = L - 0.1055613458 * a - 0.0638541728 * b;
  const s_ = L - 0.0894841775 * a - 1.2914855480 * b;
  const l = l_ * l_ * l_, m = m_ * m_ * m_, s = s_ * s_ * s_;
  const lin = (x) => {
    const v = Math.max(0, Math.min(1, x));
    return v <= 0.0031308 ? 12.92 * v : 1.055 * Math.pow(v, 1 / 2.4) - 0.055;
  };
  const R = Math.round(lin(4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s) * 255);
  const G = Math.round(lin(-1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s) * 255);
  const B = Math.round(lin(-0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s) * 255);
  return '#' + [R, G, B].map((n) => n.toString(16).padStart(2, '0')).join('');
}

function colorOklchExtra(slot) {
  const anillosL = [0.73, 0.65, 0.79];
  const anillosC = [0.15, 0.135, 0.12];
  const k = slot - PALETA_PROYECTOS.length;
  return oklchAHex(anillosL[k % 3], anillosC[k % 3], (slot * 137.507764 + 19) % 360);
}

function hexARgb(hex) {
  const n = parseInt(String(hex).replace('#', ''), 16);
  return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
}
function distanciaColorMinima(hex, usados) {
  if (!usados.size) return 999;
  const [r1, g1, b1] = hexARgb(hex);
  let min = 999;
  for (const u of usados) {
    const [r2, g2, b2] = hexARgb(u);
    const d = Math.hypot(r1 - r2, g1 - g2, b1 - b2);
    if (d < min) min = d;
  }
  return min;
}

function cwdProyectoVisual(x) {
  if (!x) return '';
  if ((x.esSalaHost || x.esSalaInvitado || x.esRama) && typeof mainDeHilo === 'function') {
    const m = mainDeHilo(x);
    if (m && m !== x && m.cwd) return m.cwd;
  }
  return x.cwd || '';
}

function proyectoDe(cwd) {
  if (!cwd) return '';

  const r = E._raices?.[cwd];
  if (r) return r;
  pedirRaices([cwd]);
  return cwd;
}
let raicesPendientes = new Set(), loteRaices = null;

function pedirRaices(cwds) {
  E._raices ||= {};
  for (const c of cwds) if (c && !E._raices[c]) raicesPendientes.add(c);
  if (!raicesPendientes.size) return loteRaices || Promise.resolve();
  loteRaices ||= new Promise((ok) => setTimeout(async () => {
    const l = [...raicesPendientes]; raicesPendientes = new Set(); loteRaices = null;
    Object.assign(E._raices, await invoke('raices', { cwds: l }).catch(() => Object.fromEntries(l.map((c) => [c, c]))));
    sincronizarColoresProyectos();
    ok();
    pintarLateral(); pintarTiras();
    if (E.vista.tipo === 'explorador' && typeof pintarExplorador === 'function') pintarExplorador();
    for (const x of E.hilos.values()) pintarCabeceraHilo(x);
  }, 30));
  return loteRaices;
}

function hashTono(s) {
  let h = 2166136261;
  for (let i = 0; i < s.length; i++) { h ^= s.charCodeAt(i); h = Math.imul(h, 16777619); }
  return Math.abs(h);
}

function elegirColorLibrePara(ruta, usados) {
  const n = PALETA_PROYECTOS.length;
  const semilla = hashTono(ruta) % n;
  for (let k = 0; k < n; k++) {
    const cand = PALETA_PROYECTOS[(semilla + k) % n].toLowerCase();
    if (!usados.has(cand) && distanciaColorMinima(cand, usados) >= 24) return cand;
  }
  for (let k = 0; k < n; k++) {
    const cand = PALETA_PROYECTOS[(semilla + k) % n].toLowerCase();
    if (!usados.has(cand)) return cand;
  }
  for (let extra = n; extra < n + 400; extra++) {
    const cand = colorOklchExtra(extra).toLowerCase();
    if (!usados.has(cand) && distanciaColorMinima(cand, usados) >= 20) return cand;
  }
  for (let extra = n; ; extra++) {
    const cand = colorOklchExtra(extra).toLowerCase();
    if (!usados.has(cand)) return cand;
  }
}

function sincronizarColoresProyectos() {
  const conocidos = new Set();
  const guardadosPrev = pref('coloresProyecto', {}) || {};
  for (const k of Object.keys(guardadosPrev)) if (k) conocidos.add(E._raices?.[k] || k);
  for (const c of E.chats || []) if (c?.cwd && !(typeof esWorkspaceDeSala === 'function' && esWorkspaceDeSala(c.cwd))) conocidos.add(proyectoDe(c.cwd));
  for (const x of E.hilos.values()) {
    const cv = cwdProyectoVisual(x);
    if (cv && !(typeof esWorkspaceDeSala === 'function' && esWorkspaceDeSala(cv))) conocidos.add(proyectoDe(cv));
  }
  for (const f of pref('favCarpetas', [])) if (f) conocidos.add(proyectoDe(f));

  const mapa = new Map();
  const usados = new Set();
  const et = { ...pref('etiquetas', {}) };
  let cambioEt = false;

  for (const p of conocidos) {
    const colNombre = et[p];
    const hex = colNombre && ETIQUETAS[colNombre]?.toLowerCase();
    if (!hex) continue;
    if (!usados.has(hex)) {
      mapa.set(p, hex);
      usados.add(hex);
    } else {
      delete et[p];
      cambioEt = true;
    }
  }
  if (cambioEt) fijarPref('etiquetas', et);

  const nuevosGuardados = {};
  let cambioGuardados = false;
  for (const [rutaRaw, hexRaw] of Object.entries(guardadosPrev)) {
    const p = E._raices?.[rutaRaw] || rutaRaw;
    if (p !== rutaRaw) cambioGuardados = true;
    if (mapa.has(p)) continue;
    const hex = String(hexRaw || '').toLowerCase();
    if (/^#[0-9a-f]{6}$/.test(hex) && !usados.has(hex) && distanciaColorMinima(hex, usados) >= 18) {
      mapa.set(p, hex);
      usados.add(hex);
      if (E._raices?.[p]) nuevosGuardados[p] = hex;
    } else {
      cambioGuardados = true;
    }
  }

  const ordenados = [...conocidos].filter((p) => p && !mapa.has(p)).sort();
  for (const p of ordenados) {
    const hex = elegirColorLibrePara(p, usados);
    mapa.set(p, hex);
    usados.add(hex);
    if (E._raices?.[p]) {
      if (guardadosPrev[p] !== hex) cambioGuardados = true;
      nuevosGuardados[p] = hex;
    }
  }

  if (cambioGuardados || Object.keys(nuevosGuardados).length !== Object.keys(guardadosPrev).length) {
    fijarPref('coloresProyecto', nuevosGuardados);
  }
  E._mapaColoresProy = mapa;
  E._coloresUsadosProy = usados;
  return mapa;
}

function colorProyecto(cwd) {
  if (!cwd) return PALETA_PROYECTOS[0];
  const p = proyectoDe(cwd);
  if (!E._mapaColoresProy) sincronizarColoresProyectos();
  const ya = E._mapaColoresProy.get(p);
  if (ya) return ya;
  const usados = E._coloresUsadosProy || (E._coloresUsadosProy = new Set());
  const etNombre = pref('etiquetas', {})[p];
  const etHex = etNombre && ETIQUETAS[etNombre]?.toLowerCase();
  const hex = (etHex && !usados.has(etHex)) ? etHex : elegirColorLibrePara(p, usados);
  E._mapaColoresProy.set(p, hex);
  usados.add(hex);
  if (E._raices?.[p]) {
    fijarPref('coloresProyecto', { ...(pref('coloresProyecto', {}) || {}), [p]: hex });
  }
  return hex;
}
const etiquetaDe = (clave) => pref('etiquetas', {})[clave] || null;
function ponerEtiqueta(clave, color) {
  const et = { ...pref('etiquetas', {}) };
  const esCarpeta = typeof clave === 'string' && clave.startsWith('/');
  const claveCanonica = esCarpeta ? proyectoDe(clave) : clave;
  if (color) {
    if (esCarpeta) {
      for (const [k, v] of Object.entries(et)) {
        if (k.startsWith('/') && proyectoDe(k) !== claveCanonica && v === color) {
          delete et[k];
          tostada(`Color único asignado a ${nombreCarpeta(claveCanonica)} · se reasignó otro color a ${nombreCarpeta(k)}`, 3200);
        }
      }
    }
    et[claveCanonica] = color;
  } else {
    delete et[clave];
    delete et[claveCanonica];
  }
  fijarPref('etiquetas', et);
  if (esCarpeta) {
    sincronizarColoresProyectos();
    for (const x of E.hilos.values()) pintarCabeceraHilo(x);
  }
}

const esFavChat = (id) => pref('favChats', []).includes(id);
const esFavCarpeta = (p) => {
  if (!p) return false;
  const rp = proyectoDe(p);
  return pref('favCarpetas', []).some((x) => x === p || proyectoDe(x) === rp);
};
function alternarFav(tipo, clave) {
  const k = tipo === 'chat' ? 'favChats' : 'favCarpetas';
  const l = pref(k, []);
  if (tipo === 'chat') {
    fijarPref(k, l.includes(clave) ? l.filter((x) => x !== clave) : [...l, clave]);
  } else {
    const rc = proyectoDe(clave);
    const existe = l.some((x) => x === clave || proyectoDe(x) === rc);
    fijarPref(k, existe ? l.filter((x) => x !== clave && proyectoDe(x) !== rc) : [...l, rc || clave]);
  }
  pintarLateral();
  if (E.vista.tipo === 'explorador') pintarExplorador();
}

function abrirMenu(x, y, items, dialogo = null) {
  const m = $('#menu');
  const padre = m._padre ||= m.parentElement;
  const destino = dialogo || padre;
  if (m.parentElement !== destino) destino.append(m);
  m.onkeydown = null;
  m.innerHTML = items.map((it, i) => {
    if (it === '-') return '<div class="m-sep"></div>';
    if (it.seccion) return `<div class="m-sec">${esc(it.seccion)}</div>`;
    if (it.colores) {
      return `<div class="m-colores">${Object.entries(ETIQUETAS).map(([n, c]) =>
        `<button class="m-color${it.actual === n ? ' on' : ''}" data-color="${n}" style="--c:${c}" title="${n}"></button>`).join('')}
        <button class="m-color sin${!it.actual ? ' on' : ''}" data-color="" title="Sin color"></button></div>`;
    }
    const icHtml = it.svg || (it.icono ? (IC[it.icono] || '') : '');
    return `<button class="m-item${it.activo ? ' activo' : ''}" data-i="${i}" title="${esc(it.texto)}">${icHtml}<span>${esc(it.texto)}</span>${it.sub ? `<small class="m-sub">${esc(it.sub)}</small>` : ''}${it.atajo ? `<kbd>${it.atajo}</kbd>` : ''}</button>`;
  }).join('');
  m.classList.remove('oculto');
  const r = m.getBoundingClientRect();
  m.style.left = Math.min(x, innerWidth / zoomActual() - r.width - 8) + 'px';
  m.style.top = Math.min(y, innerHeight / zoomActual() - r.height - 8) + 'px';
  m.onclick = (e) => {
    const c = e.target.closest('[data-color]');
    if (c) { const it = items.find((i) => i.colores); it.alElegir(c.dataset.color || null); return cerrarMenu(); }
    const b = e.target.closest('[data-i]');
    if (b) { cerrarMenu(); items[+b.dataset.i].accion(); }
  };
}
function cerrarMenu() { $('#menu').classList.add('oculto'); }
document.addEventListener('mousedown', (e) => { if (!e.target.closest('#menu')) cerrarMenu(); }, true);

function menuChat(ev, c) {
  ev.preventDefault();
  const esSintetico = String(c.id).startsWith('hilo:');
  const xAb = typeof hiloDeChat === 'function' ? hiloDeChat(c.id) : null;
  const xRaiz = xAb && typeof mainDeHilo === 'function' ? mainDeHilo(xAb) : xAb;
  abrirMenu(ev.clientX / zoomActual(), ev.clientY / zoomActual(), [
    !esSintetico && { texto: esFavChat(c.id) ? 'Quitar de favoritos' : 'Agregar a favoritos', icono: 'estrella', accion: () => alternarFav('chat', c.id) },
    !esSintetico && { colores: true, actual: etiquetaDe(c.id), alElegir: (col) => { ponerEtiqueta(c.id, col); pintarLateral(); if (E.vista.tipo === 'explorador') pintarExplorador(); pintarTiras(); } },
    !esSintetico && '-',
    xRaiz?.minimizado
      ? { texto: 'Restaurar pestaña activa', icono: 'chat', accion: () => mostrarHilo(xRaiz.id) }
      : { texto: 'Abrir', icono: 'chat', accion: () => xRaiz ? mostrarHilo(xRaiz.id) : abrirChat(c) },
    xRaiz && !xRaiz.minimizado && { texto: 'Minimizar al árbol de proyectos', icono: 'minimizar', atajo: '⌥⌘M', accion: () => typeof minimizarHilo === 'function' && minimizarHilo(xRaiz) },
    xRaiz?.minimizado && { texto: 'Cerrar sesión activa', icono: 'cerrar', accion: () => cerrarHilo(xRaiz) },
    {
      texto: 'Abrir al lado',
      icono: 'dividir',
      accion: async () => {
        const vis = visibles();
        const tabActual = xRaiz || xAb;
        if (tabActual && !tabActual.minimizado && vis.includes(tabActual.id)) {
          E.activo = tabActual.id;
          return irA('hilos');
        }
        if (vis.length >= MAX_PANELES) {
          return tostada('Máximo 4 paneles en pantalla dividida');
        }
        if (xRaiz) {
          xRaiz.minimizado = false;
        } else if (!esSintetico) {
          await abrirChat(c);
        }
        const x = xRaiz || (typeof mainDeHilo === 'function' ? mainDeHilo(hiloDeChat(c.id)) : hiloDeChat(c.id));
        const vis2 = visibles();
        if (x && !vis2.includes(x.id) && vis2.length < MAX_PANELES) {
          E.visibles = [...vis2, x.id];
          E.activo = x.id;
          irA('hilos');
        } else if (x) {
          mostrarHilo(x.id);
        }
      },
    },
    !esSintetico && { texto: 'Duplicar / Bifurcar chat…', icono: 'chat', accion: () => duplicarChat(c) },
    ...((esSintetico || PROV[c.proveedor]?.iterm === false) ? [] : [{
      texto: `Continuar en ${nombreTerminalActiva()} (${PROV[c.proveedor]?.nombre || 'CLI'})`, icono: 'terminal',
      accion: async () => {
        const nomT = nombreTerminalActiva();
        if (c.conv && (c.provs?.length || 0) > 1) {
          const r = await dialogo({ titulo: 'Conversación híbrida', texto: `Esta conversación combina varios proveedores. Si avanzas la sesión nativa en ${nomT}, esos turnos externos no quedarán registrados en el diario unificado.`, botones: [{ texto: 'Cancelar', valor: null }, { texto: `Abrir en ${nomT} de todos modos`, valor: 1, clase: 'primario' }] });
          if (!r.boton) return;
        }
        const prov = c.proveedor || 'claude';
        const idNativo = convDe(c.id)?.sesiones?.[prov]?.id || c.id;
        llamar('abrir_iterm', { cwd: c.cwd, id: idNativo, archivo: c.archivo, proveedor: prov }).then((nom) => tostada(`Abierto en ${nom || nomT}`));
      },
    }]),
    esSintetico && xRaiz
      ? {
          texto: 'Renombrar…',
          icono: 'lapiz',
          accion: async () => {
            const r = await dialogo({ titulo: 'Renombrar chat', entrada: xRaiz.titulo, botones: [{ texto: 'Cancelar', valor: null }, { texto: 'Guardar', valor: 1, clase: 'primario' }] });
            if (r.boton && r.texto.trim()) {
              xRaiz.titulo = r.texto.trim();
              pintarCabeceraHilo(xRaiz);
              pintarTiras();
              pintarLateral();
              recordarPestanas();
            }
          },
        }
      : (!esSintetico && { texto: 'Renombrar…', icono: 'lapiz', accion: () => renombrarChat(c) }),
    { texto: 'Mostrar carpeta en Finder', icono: 'carpeta', accion: () => llamar('revelar', { ruta: c.cwd }) },
    !esSintetico && '-',
    !esSintetico && { texto: 'Mover a la papelera…', icono: 'basura', accion: () => papeleraChat(c) },
  ].filter(Boolean));
}

function menuCarpeta(ev, ruta) {
  ev.preventDefault();
  abrirMenu(ev.clientX / zoomActual(), ev.clientY / zoomActual(), [
    { texto: esFavCarpeta(ruta) ? 'Quitar de favoritos' : 'Agregar a favoritos', icono: 'estrella', accion: () => alternarFav('carpeta', ruta) },
    { colores: true, actual: etiquetaDe(ruta), alElegir: (col) => { ponerEtiqueta(ruta, col); pintarLateral(); if (E.vista.tipo === 'explorador') pintarExplorador(); pintarTiras(); } },
    '-',
    { texto: 'Nuevo chat aquí', icono: 'mas', atajo: '⌘N', accion: () => nuevoHilo(ruta) },
    { texto: 'Nuevo chat con otro modelo…', icono: 'chat', accion: () => typeof abrirMenuNuevoChatConModelo === 'function' && abrirMenuNuevoChatConModelo(ev, ruta) },
    { texto: 'Nuevo chat aislado en worktree…', icono: 'flujo', accion: () => typeof nuevoHiloWorktree === 'function' && nuevoHiloWorktree(ruta) },
    { texto: 'Ver cambios Git (git diff)', icono: 'ojo', atajo: '⌘⇧D', accion: () => typeof abrirDiffGit === 'function' && abrirDiffGit(ruta, null) },
    { texto: 'Nueva carpeta…', icono: 'carpeta', accion: () => nuevaCarpetaExplorador(ruta) },
    { texto: 'Explorar', icono: 'explorar', accion: () => irExplorador(ruta) },
    { texto: `Nuevo chat en ${nombreTerminalActiva()}`, icono: 'terminal', accion: () => llamar('abrir_iterm', { cwd: ruta, id: null, archivo: null, proveedor: pref('proveedor', 'claude') }).then((nom) => tostada(`Abierto en ${nom || nombreTerminalActiva()}`)) },
    { texto: 'Elegir terminal predeterminada…', icono: 'terminal', accion: () => abrirMenuTerminales(ev) },
    { texto: 'Mostrar en Finder', icono: 'carpeta', accion: () => llamar('revelar', { ruta }) },
  ]);
}

async function renombrarChat(c) {
  const esUnificada = !!(c.conv || (typeof convDe === 'function' && convDe(c.id)));
  const r = await dialogo({ titulo: 'Renombrar chat', entrada: c.titulo, botones: [{ texto: 'Cancelar', valor: null }, { texto: 'Guardar', valor: 1, clase: 'primario' }] });
  if (r.boton && r.texto.trim()) {
    const nombre = r.texto.trim();
    if (esUnificada) await renombrarConversacion(c, nombre);
    else await llamar('renombrar', { archivo: c.archivo || '', id: c.id, nombre, proveedor: c.proveedor || 'claude' });
    if (c.proveedor === 'codex') codexCache.t = 0;
    const x = hiloDeChat(c.id);
    if (x) { x.titulo = nombre; pintarCabeceraHilo(x); pintarTiras(); }
    recargarChats({ soloLocal: c.proveedor !== 'codex' });
  }
}
async function papeleraChat(c) {
  const esUnificada = !!(c.conv || (typeof convDe === 'function' && convDe(c.id)));
  const x = hiloDeChat(c.id);
  if (x) { tostada('Cierra primero la pestaña del chat antes de moverlo a la papelera'); return; }
  const esCodexNativo = c.proveedor === 'codex' && !esUnificada && !c.archivo;
  const r = await dialogo({
    titulo: esCodexNativo ? '¿Archivar chat de Codex?' : '¿Mover a la papelera?',
    texto: esCodexNativo ? `«${c.titulo}»\nSe archivará en Codex y dejará de aparecer en tu lista.` : `«${c.titulo}»\nSe puede recuperar desde la Papelera de macOS.`,
    botones: [{ texto: 'Cancelar', valor: null }, { texto: esCodexNativo ? 'Archivar' : 'Mover a la papelera', valor: 1, clase: 'peligro' }],
  });
  if (r.boton) {
    const movido = esUnificada ? await papeleraConversacion(c)
      : await moverHistorialAPapelera('a_papelera', { archivo: c.archivo || '', id: c.id, proveedor: c.proveedor || 'claude' });
    if (!movido) return;
    if (c.proveedor === 'codex') codexCache.t = 0;
    tostada(esCodexNativo ? 'Chat archivado en Codex' : 'Movido a la papelera');
    recargarChats({ soloLocal: c.proveedor !== 'codex' });
  }
}

function escalaAuto() {
  const w = window.screen?.width || 1440;
  if (w <= 1440) return 1;
  if (w <= 1728) return 1.06;
  if (w <= 1920) return 1.12;
  if (w <= 2560) return 1.24;
  return 1.34;
}

const zoomActual = () => 1;
let zoomAplicado = 0;

function aplicarEscala() {
  const z = Math.round(escalaAuto() * pref('escala', 1) * 100) / 100;
  if (z !== zoomAplicado) {
    zoomAplicado = z;
    window.__TAURI__.webview?.getCurrentWebview?.().setZoom(z).catch(() => {});
  }
  document.documentElement.dataset.ancho = innerWidth > 1500 ? 'amplio' : innerWidth > 1100 ? 'medio' : 'compacto';
  document.documentElement.dataset.anchoChat = pref('anchoChat', 'amplio');
}
function cambiarEscala(paso) {
  const v = paso === 0 ? 1 : Math.min(1.6, Math.max(0.75, Math.round((pref('escala', 1) + paso) * 100) / 100));
  fijarPref('escala', v);
  aplicarEscala();
  tostada(`Tamaño ${Math.round(v * 100)} %`, 1200);
}
addEventListener('resize', aplicarEscala);
