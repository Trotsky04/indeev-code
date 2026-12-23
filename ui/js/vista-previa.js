/* Visor de archivos y cambios. */

const VP = {
  modo: 'archivo',
  ultimoArchivo: null,
  ultimoNombre: '',
  cwdGit: null,
  infoGit: null,
  datosDiff: null,
  worktrees: [],
  filtro: 'todos',
  buscar: '',
  contraidos: new Set(),
};

function asegurarTabsVisor() {
  const panel = $('#panel');
  if (!panel) return null;
  let bar = $('#p-tabs');
  if (!bar && typeof document.createElement === 'function') {
    bar = document.createElement('div');
    bar.id = 'p-tabs';
    bar.className = 'p-tabs oculto';
    const cab = panel.querySelector('.p-cab');
    if (cab?.after) cab.after(bar);
    else panel.appendChild?.(bar);
  }
  return bar;
}

function pintarTabsVisor() {
  const bar = asegurarTabsVisor();
  if (!bar) return;
  const hayGit = !!(VP.infoGit?.esGit || VP.datosDiff?.esGit);
  const hayArch = !!VP.ultimoArchivo;
  if (!hayGit && VP.modo === 'archivo') {
    bar.classList.add('oculto');
    bar.innerHTML = '';
    return;
  }
  const nCambios = VP.modo === 'diff' && VP.datosDiff
    ? (VP.datosDiff.archivos?.length || 0)
    : (VP.infoGit?.cambios || 0);
  const rama = (VP.modo === 'diff' ? VP.datosDiff?.rama : VP.infoGit?.rama) || 'HEAD';
  bar.classList.remove('oculto');
  bar.innerHTML = `
    ${hayArch ? `<button type="button" class="p-tab${VP.modo === 'archivo' ? ' on' : ''}" data-accion="p-tab-archivo" title="${esc(corta(VP.ultimoArchivo))}">
      ${IC.ojo}<span>${esc(VP.ultimoNombre || 'Archivo')}</span>
    </button>` : ''}
    ${hayGit ? `<button type="button" class="p-tab${VP.modo === 'diff' ? ' on' : ''}" data-accion="p-tab-diff" title="Ver git diff completo del repositorio (⌘⇧D)">
      <span class="wt-marca">${IC.rama}</span><span>Cambios Git</span>
      <span class="p-tab-rama">${esc(String(rama).replace(/^indeev\//, ''))}</span>
      <span class="p-tab-cuenta${nCambios > 0 ? ' activo' : ''}">${nCambios}</span>
    </button>` : ''}`;
}

async function sincronizarGitVisor(cwdCand) {
  if (!cwdCand) return;
  const info = await invoke('git_info', { cwd: cwdCand }).catch(() => null);
  if (info?.esGit) {
    VP.cwdGit = info.cwd || cwdCand;
    VP.infoGit = info;
  } else if (VP.modo === 'archivo') {
    VP.infoGit = null;
  }
  pintarTabsVisor();
}

function normalizarRutaYLineaVisor(rutaRaw, cwdBase = '') {
  let s = String(rutaRaw || '').trim();
  if (!s) return { ruta: '', linea: null };
  if (/^file:\/\//i.test(s)) {
    try { s = decodeURIComponent(s.replace(/^file:\/\//i, '')); } catch (_) { s = s.replace(/^file:\/\//i, ''); }
  }
  let linea = null;
  const mHash = s.match(/#L(\d+)(?:-L?\d+)?$/i);
  if (mHash) {
    linea = +mHash[1];
    s = s.slice(0, -mHash[0].length);
  } else {
    const mCol = s.match(/:(\d+)(?::\d+)?$/);
    if (mCol) {
      linea = +mCol[1];
      s = s.slice(0, -mCol[0].length);
    }
  }
  if (s.startsWith('~/') && E?.home) s = E.home + s.slice(1);
  else if (!s.startsWith('/')) {
    const base = cwdBase
      || (typeof hiloActual === 'function' && hiloActual()?.cwd)
      || (typeof X !== 'undefined' && X?.sel)
      || E?.home
      || '';
    if (base) s = `${base.replace(/\/+$/, '')}/${s.replace(/^\.\/+/, '')}`;
  }
  return { ruta: s, linea };
}

async function abrirVista(rutaRaw, cwdBase = '', opciones = null) {
  const { ruta, linea } = normalizarRutaYLineaVisor(rutaRaw, cwdBase);
  if (!ruta) return;
  const panel = $('#panel'), cuerpo = $('#p-cuerpo');
  const seq = (VP._seqVista = (VP._seqVista || 0) + 1);
  let v;
  try { v = await invoke('leer_archivo', { ruta }); }
  catch (e) { if (opciones) throw e; return tostada(String(e)); }
  if (VP._seqVista !== seq) return;
  if (VP.html) VP.html.cerrar();
  if (v.tipo === 'carpeta') { panel.classList.add('oculto'); return llamar('revelar', { ruta: v.ruta }); }
  VP.modo = 'archivo';
  VP.ultimoArchivo = v.ruta;
  VP.ultimoNombre = v.nombre;
  $('#p-nombre').textContent = v.nombre;
  $('#p-ruta').textContent = corta(v.ruta);
  $('#p-acciones').innerHTML = `<div class="p-zoom" title="Tamaño de la vista (⌘+ / ⌘- con el cursor sobre el visor)"><button data-accion="p-zoom-" title="Reducir">-</button><span id="p-zoom-v">100%</span><button data-accion="p-zoom+" title="Ampliar">+</button></div>`
    + btn('dividir', 'Ancho del visor', 'p-ancho') + `<button class="p-con" data-accion="p-con" title="Abrir con otra app">Abrir con…</button>`
    + `<button class="p-cerrar" data-accion="p-cerrar" title="Cerrar (Esc · ⌘W)">${IC.cerrar}<span>Cerrar</span></button>`;
  panel.dataset.archivo = v.ruta;
  delete panel.dataset.diffCwd;
  const dirArchivo = v.ruta.includes('/') ? v.ruta.slice(0, v.ruta.lastIndexOf('/')) : '';
  const cwdCand = dirArchivo || (typeof hiloActual === 'function' && hiloActual()?.cwd) || (typeof X !== 'undefined' && X?.sel) || '';
  sincronizarGitVisor(cwdCand);
  const tam = v.tamano > 1048576 ? `${(v.tamano / 1048576).toFixed(1)} MB` : `${Math.ceil(v.tamano / 1024)} KB`;
  cuerpo.classList.remove('modo-html-iframe');
  if (v.tipo === 'imagen' && v.datos && /^image\/[a-z0-9.+-]+$/i.test(v.mime || '')) cuerpo.innerHTML = `<img class="miniatura-grande" src="data:${v.mime};base64,${v.datos}" alt="">`;
  else if (v.tipo === 'pdf' && v.datos) {
    cuerpo.classList.add('modo-html-iframe');
    cuerpo.innerHTML = `<div class="p-html-frame"><iframe src="data:application/pdf;base64,${v.datos}"></iframe></div>`;
  }
  else if (v.tipo === 'video') cuerpo.innerHTML = `<video src="${esc(urlLocal(v.ruta))}" controls autoplay playsinline></video><div class="veredicto">${esc(tam)}</div>`;
  else if (v.tipo === 'audio') cuerpo.innerHTML = `<div class="reproductor-audio"><div class="disco">${IC.audio}</div><b>${esc(v.nombre)}</b><audio src="${esc(urlLocal(v.ruta))}" controls autoplay></audio><span class="veredicto">${esc(tam)}</span></div>`;
  else if (v.tipo === 'texto' && /\.html?$/i.test(v.nombre)) {
    cuerpo._textoCodigo = v.texto;
    const codigo = vistaCodigo(v.texto, 1, 4000).html;
    let urlHtml = '';
    try { urlHtml = await invoke('vista_previa_autorizar', { ruta: v.ruta }); }
    catch (err) { if (opciones) throw err; tostada(String(err)); }
    if (VP._seqVista !== seq || document.body.classList.contains('boveda-bloqueada')) {
      if (urlHtml) invoke('vista_previa_revocar', { url: urlHtml }).catch(() => {});
      return;
    }
    if (urlHtml && /^preview:\/\//i.test(urlHtml)) {
      cuerpo.classList.add('modo-html-iframe');
      cuerpo.innerHTML = '<div class="p-html-barra"><div class="alternar"><button class="on" data-modo="md">Vista</button><button data-modo="codigo">Código</button></div><span class="p-confina" title="La vista corre aislada, sin acceso a la aplicación">' + IC.escudo + '<span>Red externa bloqueada</span></span></div><div class="p-md pv"></div><div class="p-cod oculto">' + codigo + '</div>';
      VP.redBloqueada = { ruta: v.ruta, intentos: new Map(), oculto: false };
      VP.html = new Prototipo(cuerpo.querySelector('.pv'), v, urlHtml);
      alternarVista(cuerpo, true);
    } else {
      cuerpo.innerHTML = codigo;
    }
  }
  else if (v.tipo === 'texto') {
    cuerpo._textoCodigo = v.texto;
    const esMd = /\.(md|markdown|mdx)$/i.test(v.nombre);
    const aviso = v.truncado ? `<div class="veredicto">Mostrando el primer MB de ${tam}.</div>` : '';
    const codigo = vistaCodigo(v.texto, 1, 4000).html;
    cuerpo.innerHTML = esMd
      ? `<div class="alternar"><button class="on" data-modo="md">Vista</button><button data-modo="codigo">Código</button></div>${aviso}<div class="md p-md">${md(v.texto)}</div><div class="p-cod oculto">${codigo}</div>`
      : aviso + codigo;
    alternarVista(cuerpo, false);
    if (linea && linea > 0) {
      if (esMd) {
        const btnCod = cuerpo.querySelector('[data-modo="codigo"]');
        btnCod?.click?.();
      }
      requestAnimationFrame(() => {
        const filas = cuerpo.querySelectorAll('.codigo tr');
        const filaObj = filas[Math.min(filas.length - 1, Math.max(0, linea - 1))];
        if (filaObj) {
          filaObj.scrollIntoView({ block: 'center' });
          filaObj.classList.add('s');
          setTimeout(() => filaObj.classList.remove('s'), 1600);
        }
      });
    }
  } else {
    cuerpo.innerHTML = `<div class="p-aviso">${v.mime === 'application/pdf' || v.tipo === 'imagen' ? `Archivo grande (${tam}).` : `Este tipo de archivo no se puede mostrar aquí (${tam}).`}<br><button class="boton primario" data-accion="p-ql">Ver con Quick Look</button></div>`;
  }
  cuerpo.scrollTop = 0;
  aplicarZoomVisor();
  aplicarAnchoSidebarVisor();
  panel.classList.remove('oculto');
  document.body.classList.add('con-panel');
  if (VP.html) return VP.html.configurar(opciones || {});
  return { abierto: v.ruta };
}

function avisoDelVisor(e) {
  const datos = e.data;
  if (!datos || datos.tipo !== 'indeev_preview_red_bloqueada') return;

  const marco = VP.html?.marco;
  if (!marco || e.source !== marco.contentWindow || !VP.redBloqueada) return;
  const objetivo = String(datos.objetivo || 'recurso externo').slice(0, 300);
  const directiva = String(datos.directiva || 'connect-src').slice(0, 60);
  if (VP.redBloqueada.intentos.size >= 50 && !VP.redBloqueada.intentos.has(objetivo)) return;
  if (VP.redBloqueada.intentos.has(objetivo)) return;
  VP.redBloqueada.intentos.set(objetivo, directiva);
  pintarAvisoRedBloqueada();
}

function pintarAvisoRedBloqueada() {
  const caja = VP.html?.raiz.querySelector('.p-red-aviso');
  const estado = VP.redBloqueada;
  if (!caja || !estado || estado.oculto || !estado.intentos.size) return;
  const lista = [...estado.intentos].slice(-3);
  const resto = estado.intentos.size - lista.length;
  caja.classList.remove('oculto');
  caja.innerHTML = `
    <span class="p-red-ic">${IC.alerta}</span>
    <div class="p-red-txt">
      <b>Esta página intentó conectarse a la red y se bloqueó</b>
      <ul>${lista.map(([objetivo, directiva]) => `<li><code title="${esc(objetivo)}">${esc(objetivo)}</code><small>${esc(directiva)}</small></li>`).join('')}</ul>
      ${resto > 0 ? `<small>y ${resto} intento${resto === 1 ? '' : 's'} más</small>` : ''}
      <div class="p-red-btns">
        <button type="button" class="boton" data-accion="p-red-externo" title="Abre el archivo en tu navegador, fuera del aislamiento: hazlo sólo si confías en él">${IC.abrir}<span>Abrir en navegador externo</span></button>
        <button type="button" class="boton" data-accion="p-red-ocultar">Ocultar</button>
      </div>
    </div>`;
}

const urlLocal = (ruta) => window.__TAURI__.core.convertFileSrc(ruta);
function alternarVista(cuerpo, esHtmlFrame = false) {
  cuerpo.querySelector('.alternar')?.addEventListener('click', (e) => {
    const b = e.target.closest('[data-modo]'); if (!b) return;
    cuerpo.querySelectorAll('.alternar button').forEach((x) => x.classList.toggle('on', x === b));
    cuerpo.querySelector('.p-md').classList.toggle('oculto', b.dataset.modo !== 'md');
    cuerpo.querySelector('.p-cod').classList.toggle('oculto', b.dataset.modo !== 'codigo');
    if (esHtmlFrame) cuerpo.classList.toggle('modo-html-iframe', b.dataset.modo === 'md');
  });
}
function cerrarVista() {
  if (VP.html) VP.html.cerrar();
  VP._seqVista = (VP._seqVista || 0) + 1;
  const c = $('#p-cuerpo');
  c.querySelectorAll('video, audio').forEach((m) => m.pause());
  c.classList.remove('modo-html-iframe');
  $('#panel').classList.add('oculto');
  c.innerHTML = '';
  VP.redBloqueada = null;
  document.body.classList.remove('con-panel');
}
$('#panel').addEventListener('click', (e) => {
  const masParche = e.target.closest('[data-mas-parche]');
  if (masParche) {
    const card = masParche.closest('.gd-card');
    const rutaRel = card?.querySelector('[data-gd-toggle]')?.dataset.gdToggle;
    const arch = VP.datosDiff?.archivos?.find((x) => x.ruta === rutaRel);
    if (arch?.parche?.length) {
      const wrap = masParche.closest('.codigo');
      if (wrap) wrap.outerHTML = vistaParche(arch.parche, +masParche.dataset.masParche || 600);
    }
    return;
  }
  const mas = e.target.closest('[data-mas]');
  if (mas) {
    const cuerpo = $('#p-cuerpo');
    if (cuerpo?._textoCodigo != null) {
      const cod = mas.closest('.codigo');
      if (cod) cod.outerHTML = vistaCodigo(cuerpo._textoCodigo, 1, Infinity).html;
    }
    return;
  }
  const a = e.target.closest('[data-accion]')?.dataset.accion;
  const ruta = $('#panel').dataset.archivo;
  if (a === 'p-cerrar') return cerrarVista();
  if (a === 'p-red-externo' && VP.redBloqueada) return llamar('abrir', { ruta: VP.redBloqueada.ruta });
  if (a === 'p-red-ocultar') {
    if (VP.redBloqueada) VP.redBloqueada.oculto = true;
    return document.querySelector('#p-cuerpo .p-red-aviso')?.classList.add('oculto');
  }
  if (a === 'p-tab-archivo' && VP.ultimoArchivo) return abrirVista(VP.ultimoArchivo);
  if (a === 'p-tab-diff' && VP.cwdGit) return abrirDiffGit(VP.cwdGit);
  if (a === 'p-diff-refrescar' && VP.cwdGit) return abrirDiffGit(VP.cwdGit, null, { silencioso: true, conservarScroll: true });
  if (a === 'p-diff-finder' && VP.cwdGit) return llamar('revelar', { ruta: VP.cwdGit });
  if (a === 'p-wt-integrar') return integrarWorktreeDesdeVisor();
  if (a === 'p-wt-rebase') return pedirRebaseWorktreeAlAgente();

  const verRaiz = e.target.closest('[data-gd-ver-raiz]');
  if (verRaiz) return abrirDiffGit(verRaiz.dataset.gdVerRaiz);
  if (a === 'p-ql') llamar('quick_look', { ruta });
  if (a === 'p-abrir') llamar('abrir', { ruta });
  if (a === 'p-zoom-') zoomVisor(-0.1, true);
  if (a === 'p-zoom+') zoomVisor(0.1, true);
  if (a === 'p-ancho') {
    const actual = Number(pref('anchoVisor', 38)) || 38;
    const sig = actual < 33 ? 38 : (actual < 50 ? 54 : 28);
    fijarPref('anchoVisor', sig);
    aplicarAnchoSidebarVisor(sig);
  }
  if (a === 'p-con') abrirCon(e, ruta);
  if (a === 'p-finder') llamar('revelar', { ruta });

  const gdAbrir = e.target.closest('[data-gd-abrir]');
  if (gdAbrir) return abrirVista(gdAbrir.dataset.gdAbrir);

  const gdCitar = e.target.closest('[data-gd-citar]');
  if (gdCitar) {
    const ref = `@${gdCitar.dataset.gdCitar} `;
    if (typeof alChat === 'function') alChat(ref);
    return;
  }

  const gdFil = e.target.closest('[data-gd-filtro]');
  if (gdFil) {
    VP.filtro = gdFil.dataset.gdFiltro;
    pintarCuerpoDiffGit();
    return;
  }

  const gdPlegarTodo = e.target.closest('[data-gd-plegar-todo]');
  if (gdPlegarTodo) {
    const todos = VP.datosDiff?.archivos || [];
    if (VP.contraidos.size >= todos.length) VP.contraidos.clear();
    else for (const ar of todos) VP.contraidos.add(ar.ruta);
    pintarCuerpoDiffGit();
    return;
  }

  const gdCab = e.target.closest('[data-gd-toggle]');
  if (gdCab && !e.target.closest('button')) {
    const r = gdCab.dataset.gdToggle;
    if (VP.contraidos.has(r)) VP.contraidos.delete(r); else VP.contraidos.add(r);
    const card = gdCab.closest('.gd-card');
    if (card) card.classList.toggle('plegada', VP.contraidos.has(r));
    return;
  }
});

$('#panel').addEventListener('input', (e) => {
  if (e.target.matches?.('[data-gd-buscar]')) {
    VP.buscar = e.target.value;
    pintarListaArchivosDiff();
  }
});

$('#panel').addEventListener('change', (e) => {
  if (e.target.matches?.('[data-gd-wt]')) {
    const nuevoCwd = e.target.value;
    if (nuevoCwd) abrirDiffGit(nuevoCwd);
  }
});

async function abrirDiffGit(cwd, hilo = null, { silencioso = false, conservarScroll = false } = {}) {
  if (!cwd) return;
  const seq = (VP._seqVista = (VP._seqVista || 0) + 1);
  const panel = $('#panel'), cuerpo = $('#p-cuerpo');
  const scrollPrev = conservarScroll ? cuerpo.scrollTop : 0;
  let d, wts, studio;
  try {
    [d, wts, studio] = await Promise.all([
      invoke('git_estado_diff', { cwd }),
      invoke('worktree_listar', { cwd }).catch(() => []),
      invoke('git_studio_estado', { cwd }).catch(() => null),
    ]);
  } catch (err) {
    if (!silencioso) tostada(String(err));
    return;
  }
  if (VP._seqVista !== seq) return;
  if (!d?.esGit) {
    if (!silencioso) tostada('Esta carpeta no es un repositorio Git');
    return;
  }
  const preWt = d.esWorktree
    ? await invoke('worktree_prechequeo_merge', { cwd: d.cwd }).catch(() => null)
    : null;
  if (VP._seqVista !== seq) return;
  if (VP.cwdGit !== d.cwd) {
    VP.filtro = 'todos';
    VP.buscar = '';
    VP.contraidos.clear();
  }
  if (VP.html) VP.html.cerrar();
  VP.modo = 'diff';
  VP.cwdGit = d.cwd;
  VP.datosDiff = d;
  VP.studio = studio?.esGit ? studio : null;
  VP.prechequeoWt = preWt;
  VP.worktrees = Array.isArray(wts) ? wts : [];
  VP.infoGit = {
    esGit: true,
    cwd: d.cwd,
    raiz: d.raiz,
    rama: d.rama,
    esWorktree: d.esWorktree,
    gestionado: d.gestionado,
    cambios: (d.archivos || []).length,
  };

  for (const x of E.hilos.values()) {
    if (x.cwd === d.cwd || (x.gitInfo?.cwd && x.gitInfo.cwd === d.cwd)) {
      const antes = x.gitInfo?.cambios;
      x.gitInfo = { ...(x.gitInfo || {}), ...VP.infoGit };
      if (antes !== VP.infoGit.cambios) pintarCabeceraHilo(x);
    }
  }
  if (hilo && hilo.cwd === d.cwd) pintarCabeceraHilo(hilo);

  const proyNombre = nombreCarpeta(d.raiz || d.cwd);
  $('#p-nombre').textContent = `Cambios Git · ${proyNombre}`;
  $('#p-ruta').textContent = `${d.rama || 'HEAD'}${d.esWorktree ? ' · worktree aislado' : ''} · ${corta(d.cwd)}`;
  $('#p-acciones').innerHTML = `<div class="p-zoom" title="Tamaño de la vista (⌘+ / ⌘- con el cursor sobre el visor)"><button data-accion="p-zoom-" title="Reducir">-</button><span id="p-zoom-v">100%</span><button data-accion="p-zoom+" title="Ampliar">+</button></div>`
    + `<button class="p-con" data-accion="p-diff-refrescar" title="Volver a leer git status y git diff">${IC.recargar} Actualizar</button>`
    + btn('dividir', 'Ancho del visor', 'p-ancho')
    + btn('carpeta', 'Mostrar en Finder', 'p-diff-finder')
    + `<button class="p-cerrar" data-accion="p-cerrar" title="Cerrar (Esc · ⌘W)">${IC.cerrar}<span>Cerrar</span></button>`;
  panel.dataset.diffCwd = d.cwd;
  pintarTabsVisor();
  pintarCuerpoDiffGit();
  cuerpo.scrollTop = scrollPrev;
  aplicarZoomVisor();
  aplicarAnchoSidebarVisor();
  panel.classList.remove('oculto');
  document.body.classList.add('con-panel');
}

function refrescarDiffSiAbierto(cwd) {
  const panel = $('#panel');
  if (!panel || panel.classList.contains('oculto') || VP.modo !== 'diff' || !VP.cwdGit) return;
  if (!cwd || cwd === VP.cwdGit || cwd.startsWith(VP.cwdGit + '/') || VP.cwdGit.startsWith(cwd + '/')) {
    abrirDiffGit(VP.cwdGit, null, { silencioso: true, conservarScroll: true });
  }
}

function filtrarArchivosDiff(archivos) {
  const q = (VP.buscar || '').trim().toLowerCase();
  return (archivos || []).filter((a) => {
    if (VP.filtro === 'modificados' && !['M', 'R', 'D'].includes(a.estado)) return false;
    if (VP.filtro === 'nuevos' && !['?', 'A'].includes(a.estado)) return false;
    if (VP.filtro === 'staged' && !a.staged) return false;
    if (q && !String(a.ruta || '').toLowerCase().includes(q)) return false;
    return true;
  });
}

function tarjetaArchivoDiffHtml(a) {
  const plegada = VP.contraidos.has(a.ruta);
  const idxSlash = a.ruta.lastIndexOf('/');
  const dir = idxSlash >= 0 ? a.ruta.slice(0, idxSlash + 1) : '';
  const nom = idxSlash >= 0 ? a.ruta.slice(idxSlash + 1) : a.ruta;
  const mapaEst = {
    M: ['mod', 'M', 'Modificado'],
    A: ['add', 'A', 'Añadido'],
    '?': ['new', '+', 'Nuevo sin seguimiento'],
    D: ['del', 'D', 'Eliminado'],
    R: ['ren', 'R', 'Renombrado'],
  };
  const [clsEst, sigEst, titEst] = mapaEst[a.estado] || ['mod', a.estado || 'M', 'Modificado'];
  let cuerpo = '';
  if (a.binario) {
    cuerpo = `<div class="gd-nota">Archivo binario modificado · <button type="button" class="boton" data-gd-abrir="${esc(a.absoluta)}">Abrir archivo</button></div>`;
  } else if (Array.isArray(a.parche) && a.parche.length) {
    cuerpo = vistaParche(a.parche);
  } else {
    cuerpo = `<div class="gd-nota">${a.estado === '?' ? 'Archivo nuevo (vista previa omitida por tamaño > 80 KB)' : 'Sin diferencias de líneas de texto (modo o metadatos)'}</div>`;
  }
  return `<article class="gd-card${plegada ? ' plegada' : ''}">
    <header class="gd-cab" data-gd-toggle="${esc(a.ruta)}">
      <span class="gd-chev">${IC.flecha}</span>
      <span class="gd-est ${clsEst}" title="${esc(titEst)}">${esc(sigEst)}</span>
      <span class="gd-ruta" title="${esc(a.ruta)}">${dir ? `<span class="gd-dir">${esc(dir)}</span>` : ''}<b>${esc(nom)}</b></span>
      ${a.staged ? '<span class="gd-staged" title="Incluido en el índice (staged)">staged</span>' : ''}
      <span class="gd-stats">
        ${a.mas ? `<span class="mas">+${a.mas}</span>` : ''}
        ${a.menos ? `<span class="menos">-${a.menos}</span>` : ''}
      </span>
      <span class="gd-acc">
        <button type="button" class="gd-btn" data-gd-citar="${esc(a.ruta)}" title="Mencionar @${esc(a.ruta)} en el chat activo">@ Citar</button>
        ${a.estado !== 'D' ? `<button type="button" class="gd-btn" data-gd-abrir="${esc(a.absoluta)}" title="Abrir archivo completo en el visor">Abrir</button>` : ''}
      </span>
    </header>
    <div class="gd-cuerpo">${cuerpo}</div>
  </article>`;
}

function htmlListaArchivosDiff() {
  if (!VP.datosDiff) return '';
  const visibles = filtrarArchivosDiff(VP.datosDiff.archivos || []);
  return visibles.length
    ? visibles.map(tarjetaArchivoDiffHtml).join('')
    : '<div class="gd-vacio"><p>Ningún archivo coincide con el filtro actual.</p></div>';
}

function pintarListaArchivosDiff() {
  const cont = $('#gd-lista');
  if (cont) cont.innerHTML = htmlListaArchivosDiff();
}

function htmlBarraIntegracionWorktree(d, pre) {
  if (!d?.esWorktree || !pre?.ok) return '';
  const base = esc(pre.ramaBase || 'main');
  const tieneTrabajo = (pre.adelante || 0) > 0 || (pre.cambiosWorktree || 0) > 0;
  if (pre.conflicto) {
    const colisiones = (pre.archivosConflicto || []).slice(0, 3).map((f) => `<code>${esc(f)}</code>`).join(', ');
    return `<div class="gd-wt-bar alerta">
      <span class="gd-wt-ic">${IC.alerta}</span>
      <div class="gd-wt-txt">
        <b>Colisión detectada contra <code>${base}</code></b>
        <small>${colisiones ? `Archivos en conflicto: ${colisiones}. ` : ''}Sincroniza el worktree mediante rebase antes de integrar al árbol principal.</small>
      </div>
      <div class="gd-wt-acc">
        <button type="button" class="boton primario" data-accion="p-wt-rebase">${IC.relevo} Pedir rebase al agente</button>
      </div>
    </div>`;
  }
  if (!pre.baseLimpia) {
    return `<div class="gd-wt-bar aviso">
      <span class="gd-wt-ic">${IC.alerta}</span>
      <div class="gd-wt-txt">
        <b>El árbol principal (<code>${base}</code>) tiene ${pre.cambiosBase} cambio${pre.cambiosBase === 1 ? '' : 's'} sin confirmar</b>
        <small>Confirma o limpia el árbol principal primero para garantizar una integración atómica sin sobrescribir ediciones locales.</small>
      </div>
      <div class="gd-wt-acc">
        <button type="button" class="boton" data-gd-ver-raiz="${esc(pre.raiz)}">Ver cambios en ${base}</button>
      </div>
    </div>`;
  }
  if (!tieneTrabajo) {
    return `<div class="gd-wt-bar neutro">
      <span class="gd-wt-ic">${IC.check}</span>
      <div class="gd-wt-txt">
        <b>Sincronizado con <code>${base}</code>${pre.atras > 0 ? ` · ${pre.atras} commit${pre.atras === 1 ? '' : 's'} detrás` : ''}</b>
        <small>Aún no hay commits ni cambios locales nuevos en este worktree para integrar.</small>
      </div>
      ${pre.atras > 0 ? `<div class="gd-wt-acc"><button type="button" class="boton" data-accion="p-wt-rebase">${IC.recargar} Actualizar contra ${base}</button></div>` : ''}
    </div>`;
  }
  const detalles = [
    pre.adelante > 0 ? `+${pre.adelante} commit${pre.adelante === 1 ? '' : 's'}` : '',
    pre.cambiosWorktree > 0 ? `${pre.cambiosWorktree} archivo${pre.cambiosWorktree === 1 ? '' : 's'} por confirmar` : '',
    pre.atras > 0 ? `${pre.atras} detrás de ${pre.ramaBase}` : 'sin conflictos',
  ].filter(Boolean).join(' · ');
  return `<div class="gd-wt-bar listo">
    <span class="gd-wt-ic">${IC.merge}</span>
    <div class="gd-wt-txt">
      <b>Prechequeo limpio para integrar en <code>${base}</code></b>
      <small>${esc(detalles)}</small>
    </div>
    <div class="gd-wt-acc">
      ${pre.atras > 0 ? `<button type="button" class="boton" data-accion="p-wt-rebase" title="Pedir al agente que haga rebase contra ${base} antes del merge">Rebase primero</button>` : ''}
      <button type="button" class="boton primario" data-accion="p-wt-integrar">${IC.merge} Integrar en ${base}…</button>
    </div>
  </div>`;
}

async function integrarWorktreeDesdeVisor() {
  const d = VP.datosDiff;
  const pre = VP.prechequeoWt;
  if (!d?.esWorktree) return;
  const ramaCorta = String(d.rama || 'worktree').replace(/^indeev\//, '');
  const necesitaCommit = (d.archivos || []).length > 0;
  const r = await dialogo({
    titulo: `Integrar «${d.rama}» en «${pre?.ramaBase || 'main'}»`,
    texto: necesitaCommit
      ? `Se confirmarán los ${(d.archivos || []).length} archivo(s) pendientes del worktree con este mensaje de commit y se fusionarán en «${corta(d.raiz)}».`
      : `Se fusionarán los commits de «${d.rama}» directamente en «${corta(d.raiz)}» (${pre?.ramaBase || 'main'}).`,
    entrada: necesitaCommit ? `feat: integrar ${ramaCorta}` : null,
    botones: [{ texto: 'Cancelar', valor: null }, { texto: `Integrar en ${pre?.ramaBase || 'main'}`, valor: 1, clase: 'primario' }],
  });
  if (!r.boton) return;
  try {
    const res = await llamar('worktree_integrar', { cwd: d.cwd, mensaje: necesitaCommit ? (r.texto.trim() || null) : null });
    for (const x of E.hilos.values()) {
      if (x.cwd === d.cwd || x.cwd === res.destino || x.gitInfo?.raiz === res.destino) {
        if (typeof refrescarGitHilo === 'function') refrescarGitHilo(x);
      }
    }
    tostada(`Rama ${res.rama} integrada limpiamente en ${pre?.ramaBase || nombreCarpeta(res.destino)}`, 4000);
    await abrirDiffGit(d.cwd, null, { silencioso: true });
  } catch (_) {}
}

async function pedirRebaseWorktreeAlAgente() {
  const d = VP.datosDiff;
  const pre = VP.prechequeoWt;
  if (!d?.esWorktree) return;
  const base = pre?.ramaBase || 'main';
  const archivos = (pre?.archivosConflicto || []).slice(0, 6);
  const notaConflicto = archivos.length
    ? ` Presta especial atención a las colisiones detectadas en: ${archivos.join(', ')}.`
    : '';
  const instruccion = `Sincroniza este git worktree (${d.rama}) haciendo rebase contra la rama base «${base}» (\`git rebase ${base}\`), resuelve cualquier conflicto conservando la intención de ambos cambios y ejecuta las pruebas del proyecto para verificar que todo compile limpio.${notaConflicto}`;

  let x = [...E.hilos.values()].find((h) => !h.efimero && (h.cwd === d.cwd || h.gitInfo?.cwd === d.cwd));
  if (!x && typeof nuevoHilo === 'function') {
    x = nuevoHilo(d.cwd);
  }
  if (!x) return;
  if (x.flujo?.flujo && typeof abrirVisorFlujo === 'function') {
    abrirVisorFlujo(x.flujo.flujo, x.flujo.rol);
  } else if (typeof mostrarHilo === 'function') {
    const tabId = typeof idTabRaiz === 'function' ? idTabRaiz(x) : x.id;
    mostrarHilo(tabId);
    if (x.esRama && typeof seleccionarRamaEnTab === 'function') seleccionarRamaEnTab(x, x.id);
  }
  if (x.ui?.texto) {
    x.ui.texto.value = instruccion;
    x.ui.texto.dispatchEvent(new Event('input'));
    if (!ocupado(x) && typeof enviar === 'function') {
      await enviar(x);
    } else {
      x.ui.texto.focus();
      tostada('Instrucción de rebase lista en el redactor del worktree', 3200);
    }
  }
}

function pintarCuerpoDiffGit() {
  const cuerpo = $('#p-cuerpo');
  const d = VP.datosDiff;
  if (!cuerpo || !d) return;
  cuerpo.classList.remove('modo-html-iframe');
  const archs = d.archivos || [];
  const col = colorProyecto(d.raiz || d.cwd);
  const nMod = archs.filter((a) => ['M', 'R', 'D'].includes(a.estado)).length;
  const nNue = archs.filter((a) => ['?', 'A'].includes(a.estado)).length;
  const nStg = archs.filter((a) => a.staged).length;
  const todosPlegados = archs.length > 0 && VP.contraidos.size >= archs.length;

  const selectorWt = VP.worktrees.length > 1
    ? `<select class="campo gd-wt-sel" data-gd-wt="1" title="Cambiar entre árbol principal y worktrees activos de este repositorio">
        ${VP.worktrees.map((w) => `<option value="${esc(w.cwd)}" ${w.cwd === d.cwd ? 'selected' : ''}>${w.esPrincipal ? 'Árbol principal' : 'Worktree'} · ${esc(w.rama || nombreCarpeta(w.cwd))}</option>`).join('')}
      </select>`
    : '';
  const barraWt = htmlBarraIntegracionWorktree(d, VP.prechequeoWt);

  if (VP.studio) {
    const campo = cuerpo.querySelector('.gs-mensaje');
    const sel = campo && document.activeElement === campo ? [campo.selectionStart, campo.selectionEnd] : null;
    cuerpo.innerHTML = `<div class="gd-wrap">${selectorWt ? `<div class="gs-wt">${selectorWt}</div>` : ''}${barraWt}${htmlGitStudio(VP.studio, archs)}</div>`;
    if (sel) {
      const nuevo = cuerpo.querySelector('.gs-mensaje');
      nuevo?.focus();
      nuevo?.setSelectionRange(...sel);
    }
    return;
  }

  if (!archs.length) {
    cuerpo.innerHTML = `<div class="gd-wrap">
      <div class="gd-hero" style="--p:${col}">
        <span class="pdot grande" style="--p:${col}"></span>
        <div class="gd-hero-txt">
          <b>${esc(nombreCarpeta(d.raiz || d.cwd))}</b>
          <span><span class="chip wt-badge">${IC.rama} ${esc(d.rama || 'HEAD')}</span>${d.esWorktree ? ' <span class="chip">worktree aislado</span>' : ''}</span>
        </div>
        ${selectorWt}
      </div>
      ${barraWt}
      <div class="gd-limpio">
        <div class="gd-limpio-ic">${IC.check}</div>
        <b>Árbol de trabajo limpio</b>
        <p>No hay cambios pendientes ni archivos sin seguimiento en <code>${esc(corta(d.cwd))}</code>.</p>
        <div class="secreto-fila" style="justify-content:center;margin-top:10px">
          <button type="button" class="boton" data-accion="p-diff-refrescar">${IC.recargar} Comprobar de nuevo</button>
          <button type="button" class="boton" data-accion="p-diff-finder">Mostrar en Finder</button>
        </div>
      </div>
    </div>`;
    return;
  }

  const totalMas = Number(d.totalMas ?? archs.reduce((s, a) => s + Number(a.mas ?? a.additions ?? 0), 0)) || 0;
  const totalMenos = Number(d.totalMenos ?? archs.reduce((s, a) => s + Number(a.menos ?? a.deletions ?? 0), 0)) || 0;
  cuerpo.innerHTML = `<div class="gd-wrap">
    <div class="gd-hero" style="--p:${col}">
      <span class="pdot grande" style="--p:${col}"></span>
      <div class="gd-hero-txt">
        <b>${esc(nombreCarpeta(d.raiz || d.cwd))}</b>
        <div class="gd-hero-meta">
          <span class="chip wt-badge">${IC.rama} ${esc(d.rama || 'HEAD')}</span>
          ${d.esWorktree ? '<span class="chip">worktree aislado</span>' : ''}
          <span>${archs.length} archivo${archs.length === 1 ? '' : 's'}</span>
          <span class="mas">+${totalMas}</span>
          <span class="menos">-${totalMenos}</span>
        </div>
      </div>
      ${selectorWt}
    </div>
    ${barraWt}

    <div class="gd-barra">
      <div class="gd-filtros">
        ${[
          ['todos', `Todos · ${archs.length}`],
          nMod ? ['modificados', `Modificados · ${nMod}`] : null,
          nNue ? ['nuevos', `Nuevos · ${nNue}`] : null,
          nStg ? ['staged', `Staged · ${nStg}`] : null,
        ].filter(Boolean).map(([k, et]) => `<button type="button" class="aj-chip-btn${VP.filtro === k ? ' on' : ''}" data-gd-filtro="${k}">${esc(et)}</button>`).join('')}
      </div>
      ${archs.length >= 3 ? `<input class="campo gd-buscar" data-gd-buscar="1" value="${esc(VP.buscar)}" placeholder="Filtrar archivo…" spellcheck="false">` : ''}
      <button type="button" class="gd-btn" data-gd-plegar-todo="1">${todosPlegados ? 'Expandir todo' : 'Contraer todo'}</button>
    </div>

    <div class="gd-lista" id="gd-lista">${htmlListaArchivosDiff()}</div>
  </div>`;
}

function aplicarZoomVisor() {
  const z = pref('zoomVisor', 1), c = $('#p-cuerpo');
  c.style.setProperty('--zv', z);
  c.querySelectorAll('iframe').forEach((f) => {
    if (f === VP.html?.marco) return;
    f.style.transform = `scale(${z})`;
    f.style.width = `${100 / z}%`;
    f.style.height = f.closest('.p-html-frame') ? `${100 / z}%` : `calc((100vh - 116px) / ${z})`;
  });
  const v = $('#p-zoom-v'); if (v) v.textContent = `${Math.round(z * 100)}%`;
}

function zoomVisor(paso, forzar) {
  if ($('#panel').classList.contains('oculto') || (!forzar && !E._sobreVisor)) return false;
  if (VP.html && !VP.html.raiz.classList.contains('oculto')) {
    VP.html.cambiarZoom(paso);
    return true;
  }
  const z = paso === 0 ? 1 : Math.min(3, Math.max(0.3, Math.round((pref('zoomVisor', 1) + paso) * 10) / 10));
  fijarPref('zoomVisor', z);
  aplicarZoomVisor();
  return true;
}
$('#panel').addEventListener('mouseenter', () => { E._sobreVisor = true; });
$('#panel').addEventListener('mouseleave', () => { E._sobreVisor = false; });

function limitesPxSidebarVisor() {
  const lat = $('#lateral');
  const wLat = (lat && !document.body.classList.contains('sin-lateral') && lat.offsetParent !== null) ? lat.offsetWidth : 0;
  const minPx = 250;
  const maxPx = Math.max(minPx, (window.innerWidth || 1200) - wLat - 300);
  return { minPx, maxPx };
}

function aplicarAnchoSidebarVisor(pctOverride = null) {
  const panel = $('#panel');
  if (!panel) return;
  const pct = Math.min(78, Math.max(18, Number(pctOverride ?? pref('anchoVisor', 38)) || 38));
  const { minPx, maxPx } = limitesPxSidebarVisor();
  const px = Math.round(Math.min(maxPx, Math.max(minPx, (pct / 100) * (window.innerWidth || 1200))));
  document.documentElement.style.setProperty('--ancho-visor', `${px}px`);
  panel.style.setProperty('--ancho-visor', `${px}px`);
}

window.addEventListener('resize', () => {
  const panel = $('#panel');
  if (panel && !panel.classList.contains('oculto')) aplicarAnchoSidebarVisor();
});

(() => {
  const panel = $('#panel');
  const asa = document.createElement('div');
  asa.className = 'p-asa';
  asa.title = 'Arrastra para ajustar el ancho · doble clic para restablecer';
  panel.prepend(asa);
  asa.addEventListener('mousedown', (e) => {
    if (e.button !== 0) return;
    e.preventDefault();
    asa.classList.add('activo');
    document.body.classList.add('arrastrando');
    let ultimoPct = null;
    const mover = (ev) => {
      const { minPx, maxPx } = limitesPxSidebarVisor();
      const wWin = window.innerWidth || 1200;
      const px = Math.round(Math.min(maxPx, Math.max(minPx, wWin - ev.clientX)));
      document.documentElement.style.setProperty('--ancho-visor', `${px}px`);
      panel.style.setProperty('--ancho-visor', `${px}px`);
      ultimoPct = Math.round((px / wWin) * 1000) / 10;
    };
    const soltar = () => {
      removeEventListener('mousemove', mover);
      removeEventListener('mouseup', soltar);
      removeEventListener('blur', soltar);
      asa.classList.remove('activo');
      document.body.classList.remove('arrastrando');
      if (ultimoPct != null) fijarPref('anchoVisor', ultimoPct);
    };
    addEventListener('mousemove', mover);
    addEventListener('mouseup', soltar);
    addEventListener('blur', soltar, { once: true });
  });
  asa.addEventListener('dblclick', () => {
    fijarPref('anchoVisor', 38);
    aplicarAnchoSidebarVisor(38);
    tostada('Ancho del visor restablecido', 1300);
  });
})();

async function abrirCon(e, ruta) {
  const r = e.target.closest('button')?.getBoundingClientRect() || { left: 200, bottom: 48 };
  const apps = await invoke('apps_para', { ruta }).catch(() => []);
  abrirMenu(Math.max(8, r.left - 120), r.bottom + 6, [
    { texto: 'App predeterminada', icono: 'abrir', accion: () => llamar('abrir', { ruta }) },
    ...apps.map((a) => ({ texto: a, icono: 'abrir', accion: () => llamar('abrir_con', { ruta, app: a }) })),
    '-',
    { texto: 'Quick Look', icono: 'ojo', accion: () => llamar('quick_look', { ruta }) },
    { texto: 'Mostrar en Finder', icono: 'carpeta', accion: () => llamar('revelar', { ruta }) },
  ]);
}
