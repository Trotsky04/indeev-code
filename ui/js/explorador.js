/* Explorador de carpetas y chats por columnas. */

const X = { columnas: [], sel: null, sub: false, cache: new Map(), pintura: 0, creando: false };

function chatsDe(ruta, sub) {
  return E.chats.filter((c) => c.cwd === ruta || (sub && c.cwd.startsWith(ruta + '/')));
}
function cuentaBajo(ruta) {
  let n = 0;
  for (const c of E.chats) if (c.cwd === ruta || c.cwd.startsWith(ruta + '/')) n++;
  return n;
}

async function listado(ruta) {
  const cache = X.cache;
  if (cache.has(ruta)) return cache.get(ruta);
  const l = await invoke('listar_carpeta', { ruta }).catch(() => null);
  if (l) cache.set(ruta, l);
  return l;
}

async function irExplorador(ruta) {
  if (ruta) {
    X.cache = new Map();
    const base = ruta === E.home || ruta.startsWith(E.home + '/') ? E.home : '/';
    const partes = ruta.slice(base.length).split('/').filter(Boolean);
    X.columnas = [base];
    let acum = base;
    for (const p of partes) { acum = (acum === '/' ? '' : acum) + '/' + p; X.columnas.push(acum); }

    X.sel = ruta;
  }
  if (E.vista.tipo !== 'explorador') return irA('explorador');
  await pintarExplorador();
}

async function elegirCarpeta(ruta, nivel) {
  X.sel = ruta;
  X.columnas = X.columnas.slice(0, nivel + 1);
  await pintarExplorador();
  const cols = $('#vista-explorador .columnas');
  if (cols) cols.scrollLeft = cols.scrollWidth;
}

function lugares() {
  const base = [
    { n: 'Inicio', r: E.home }, { n: 'Escritorio', r: E.home + '/Desktop' },
    { n: 'Documentos', r: E.home + '/Documents' }, { n: 'Descargas', r: E.home + '/Downloads' },
  ];
  const favs = pref('favCarpetas', []).map((r) => ({ n: nombreCarpeta(r), r, fav: true }));
  const recientes = proyectos().slice(0, 6).map((g) => ({ n: nombreCarpeta(g.ruta), r: g.ruta, proy: true }));
  return { base, favs, recientes };
}

async function pintarExplorador() {
  const v = $('#vista-explorador');
  if (!X.columnas.length) { X.columnas = [E.home]; X.sel = X.sel || null; }
  const pintura = ++X.pintura;
  const listas = await Promise.all(X.columnas.map(listado));
  if (pintura !== X.pintura) return;
  const L = lugares();
  const filaL = (o) => `<div class="fila${X.sel === o.r ? ' sel' : ''}" data-ir-a="${esc(o.r)}" title="${esc(corta(o.r))}">
      ${o.proy ? `<span class="pdot" style="--p:${colorProyecto(o.r)}"></span>` : o.fav ? IC.estrellaLlena.replace('<svg', '<svg class="fav"') : IC.carpeta}
      <span class="nombre">${esc(o.n)}</span></div>`;
  const colLugares = `<div class="col col-lugares desplazable">
      <div class="seccion">Lugares</div>${L.base.map(filaL).join('')}
      ${L.favs.length ? `<div class="seccion">Favoritos</div>${L.favs.map(filaL).join('')}` : ''}
      ${L.recientes.length ? `<div class="seccion">Proyectos recientes</div>${L.recientes.map(filaL).join('')}` : ''}
    </div>`;
  const cols = listas.map((l, i) => {
    if (!l) return '';
    const elegido = X.columnas[i + 1] || X.sel;
    return `<div class="col desplazable" data-nivel="${i}">${l.carpetas.map((c) => {
      const n = cuentaBajo(c.ruta), et = etiquetaDe(c.ruta), esProy = E._proyectos?.includes(c.ruta);
      return `<div class="fila${elegido === c.ruta ? ' sel' : ''}" data-carpeta="${esc(c.ruta)}" data-nivel="${i}">
        ${esProy ? `<span class="pdot" style="--p:${colorProyecto(c.ruta)}"></span>` : IC.carpeta}
        <span class="nombre">${esc(c.nombre)}</span>
        ${et ? `<span class="etiqueta" style="--c:${ETIQUETAS[et]}"></span>` : ''}
        ${n ? `<span class="n">${n}</span>` : ''}<span class="chev">${IC.flecha}</span></div>`;
    }).join('') || '<div class="vacio-col">Sin subcarpetas</div>'}</div>`;
  }).join('');

  v.innerHTML = `<div class="explorador">
    <div class="columnas">${colLugares}${cols}</div>
    <div class="detalle desplazable">${detalleCarpeta()}</div>
  </div>`;
  const c = v.querySelector('.columnas');
  c.scrollLeft = c.scrollWidth;
}

async function nuevaCarpetaExplorador(padre) {
  if (!padre || X.creando) return;
  X.creando = true;
  let nombre = '';
  let error = '';
  try {
    for (;;) {
      const r = await dialogo({
        titulo: 'Nueva carpeta',
        texto: [`Ubicación: ${padre}`, error].filter(Boolean).join(' · '),
        entrada: nombre,
        respetarBotones: true,
        botones: [{ texto: 'Cancelar', valor: null }, { texto: 'Crear', valor: true, clase: 'primario' }],
      });
      if (!r.boton) return;
      nombre = r.texto;
      let carpeta;
      try {
        carpeta = await invoke('crear_carpeta', { padre, nombre });
      } catch (e) {
        error = String(e);
        continue;
      }
      await irExplorador(carpeta.ruta);
      return;
    }
  } finally {
    X.creando = false;
  }
}

function detalleCarpeta() {
  const r = X.sel;
  if (!r) {
    return `<div class="vacio"><b>Elige una carpeta</b>Navega como en Finder y abre o crea el chat que necesitas.<br><br>
      <button class="boton" data-accion="x-elegir">Elegir carpeta con Finder…</button></div>`;
  }
  const lista = chatsDe(r, X.sub);
  const fav = esFavCarpeta(r), et = etiquetaDe(r);
  return `<header class="d-cab">
      <span class="pdot grande" style="--p:${colorProyecto(r)}"></span>
      <div class="d-tit"><h2>${esc(nombreCarpeta(r))}</h2><div class="ruta">${esc(corta(r))}</div></div>
      ${btn(fav ? 'estrellaLlena' : 'estrella', fav ? 'Quitar de favoritos' : 'Favorito', 'x-fav', fav ? 'on' : '')}
      <button class="icono" data-accion="x-color" title="Color">${et ? `<span class="etiqueta grande" style="--c:${ETIQUETAS[et]}"></span>` : '<span class="etiqueta grande vacia"></span>'}</button>
      ${btn('terminal', `Nuevo chat en ${nombreTerminalActiva()}`, 'x-iterm')}${btn('carpeta', 'Mostrar en Finder', 'x-finder')}
      <button class="boton" data-accion="x-diff" title="Ver git diff global de esta carpeta en el visor lateral (⌘⇧D)">Diff</button>
      <button type="button" class="boton" data-accion="x-reunion">Nueva reunión aquí</button>
      <button class="boton" data-accion="x-worktree" title="Crear un chat nuevo aislado en su propio git worktree">${IC.rama} Worktree</button>
      <button class="boton" data-accion="x-carpeta-nueva">${IC.carpeta} Nueva carpeta</button>
      <div class="split-boton-primario">
        <button class="boton primario split-main" data-accion="x-nuevo" title="Nuevo chat aquí con el proveedor predeterminado">${IC.mas} Nuevo chat aquí ${typeof badgeProv === 'function' ? badgeProv(PROV[pref('proveedor', 'claude')]?.disponible ? pref('proveedor', 'claude') : (provDisponibles()[0] || 'claude'), 'micro') : ''}</button>
        <button class="boton primario split-drop" data-accion="x-nuevo-menu" title="Elegir otro proveedor o modelo para este chat">${IC.chevAbajo}</button>
      </div>
    </header>
    <div class="d-barra"><label class="check"><input type="checkbox" data-accion="x-sub" ${X.sub ? 'checked' : ''}> Incluir subcarpetas</label><span class="espacio"></span><span class="n">${lista.length} chat${lista.length === 1 ? '' : 's'}</span></div>
    <div class="d-lista">${lista.length ? lista.slice(0, 400).map((c) => {
      const x = hiloDeChat(c.id), ce = etiquetaDe(c.id);
      return `<div class="chat" data-id="${esc(c.id)}">
        ${x ? `<span class="luz ${claseLuz(x)}"></span>` : ''}
        <div class="cuerpo"><div class="t">${esFavChat(c.id) ? IC.estrellaLlena.replace('<svg', '<svg class="fav"') : ''}${esc(c.titulo)}${ce ? ` <span class="etiqueta" style="--c:${ETIQUETAS[ce]}"></span>` : ''}</div>
        <div class="s">${c.cwd !== r ? `<span class="donde">${esc(c.cwd.slice(r.length + 1))} · </span>` : ''}${esc((c.ultimo || c.primero || '').split('\n')[0].slice(0, 180))}</div></div>
        <span class="cuando">${hace(c.modificado)}</span>
        <span class="mini">${btn('terminal', `Continuar en ${nombreTerminalActiva()}`, 'iterm')}${btn('lapiz', 'Renombrar', 'renombrar')}${btn('basura', 'Mover a la papelera', 'papelera')}</span>
      </div>`;
    }).join('') : '<div class="vacio"><b>Sin chats en esta carpeta</b>Empieza uno con «Nuevo chat aquí» (⌘N).</div>'}</div>`;
}

$('#vista-explorador').addEventListener('click', async (e) => {
  const a = e.target.closest('[data-accion]')?.dataset.accion;
  const r = X.sel;
  if (a === 'x-elegir') { const p = await llamar('elegir_carpeta'); if (p) irExplorador(p); return; }
  if (a === 'x-carpeta-nueva') return nuevaCarpetaExplorador(r);
  if (a === 'x-nuevo') return nuevoHilo(r);
  if (a === 'x-reunion' && r) return irA('reuniones', { nueva: true, ruta: r });
  if (a === 'x-nuevo-menu') return typeof abrirMenuNuevoChatConModelo === 'function' ? abrirMenuNuevoChatConModelo(e, r) : null;
  if (a === 'x-worktree') return typeof nuevoHiloWorktree === 'function' ? nuevoHiloWorktree(r) : null;
  if (a === 'x-diff') return typeof abrirDiffGit === 'function' ? abrirDiffGit(r, null) : null;
  if (a === 'x-iterm') return llamar('abrir_iterm', { cwd: r, id: null, archivo: null, proveedor: pref('proveedor', 'claude') }).then((nom) => tostada(`Abierto en ${nom || nombreTerminalActiva()}`));
  if (a === 'x-finder') return llamar('revelar', { ruta: r });
  if (a === 'x-fav') return alternarFav('carpeta', r);
  if (a === 'x-color') {
    const z = typeof zoomActual === 'function' ? zoomActual() : 1;
    return abrirMenu(e.clientX / z, e.clientY / z, [{ colores: true, actual: etiquetaDe(r), alElegir: (c) => { ponerEtiqueta(r, c); pintarExplorador(); pintarLateral(); pintarTiras(); } }]);
  }
  if (a === 'x-sub') { X.sub = e.target.checked; return pintarExplorador(); }
  const fila = e.target.closest('.fila');
  if (fila?.dataset.irA) return irExplorador(fila.dataset.irA);
  if (fila?.dataset.carpeta) {
    const nivel = +fila.dataset.nivel;
    X.columnas = X.columnas.slice(0, nivel + 1);
    X.columnas.push(fila.dataset.carpeta);
    X.sel = fila.dataset.carpeta;
    await pintarExplorador();
    return;
  }
  const ch = e.target.closest('.chat');
  if (ch) {
    const c = E.chats.find((c) => c.id === ch.dataset.id);
    if (!c) return;
    if (a === 'iterm') {
      const prov = c.proveedor || 'claude';
      const idNativo = (typeof convDe === 'function' && convDe(c.id)?.sesiones?.[prov]?.id) || c.id;
      return llamar('abrir_iterm', { cwd: c.cwd, id: idNativo, archivo: c.archivo, proveedor: prov }).then((nom) => tostada(`Abierto en ${nom || nombreTerminalActiva()}`));
    }
    if (a === 'renombrar') return renombrarChat(c);
    if (a === 'papelera') return papeleraChat(c);
    abrirChat(c);
  }
});
$('#vista-explorador').addEventListener('dblclick', (e) => {
  const fila = e.target.closest('.fila[data-carpeta]');
  if (fila) nuevoHilo(fila.dataset.carpeta);
});
$('#vista-explorador').addEventListener('contextmenu', (e) => {
  const fila = e.target.closest('.fila');
  if (fila) return menuCarpeta(e, fila.dataset.carpeta || fila.dataset.irA);
  const ch = e.target.closest('.chat');
  if (ch) { const c = E.chats.find((c) => c.id === ch.dataset.id); if (c) menuChat(e, c); }
});

document.addEventListener('keydown', (e) => {
  if (E.vista.tipo !== 'explorador' || e.target.closest('input, textarea, select') || e.metaKey) return;
  if ($('#modal-velo') || !$('#velo')?.classList.contains('oculto') || $('#estudio-bienvenida')) return;
  if (!['ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight', 'Enter'].includes(e.key)) return;
  if (e.key === 'Enter' && e.target.closest('[data-accion="x-carpeta-nueva"]')) return;
  e.preventDefault();
  if (e.key === 'Enter') { if (X.sel) nuevoHilo(X.sel); return; }
  const n = X.columnas.length;
  if (e.key === 'ArrowLeft') {
    if (n > 1) { X.columnas.pop(); X.sel = X.columnas[X.columnas.length - 1]; pintarExplorador(); }
    return;
  }
  if (e.key === 'ArrowRight') {
    const f = document.querySelector(`#vista-explorador .col[data-nivel="${n - 1}"] .fila`);
    if (f) { X.columnas.push(f.dataset.carpeta); X.sel = f.dataset.carpeta; pintarExplorador(); }
    return;
  }

  const col = document.querySelector(`#vista-explorador .col[data-nivel="${n - 2}"]`);
  if (!col) return;
  const filas = [...col.querySelectorAll('.fila')];
  const i = filas.findIndex((f) => f.dataset.carpeta === X.sel);
  const sig = filas[Math.max(0, Math.min(filas.length - 1, i + (e.key === 'ArrowDown' ? 1 : -1)))];
  if (sig && sig.dataset.carpeta !== X.sel) { X.columnas[n - 1] = sig.dataset.carpeta; X.sel = sig.dataset.carpeta; pintarExplorador(); }
});
