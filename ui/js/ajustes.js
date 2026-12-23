/* Ajustes de la aplicación. */

const SKINS = {
  prettycode: { nombre: 'PrettyCode', cat: 'terminal', etiqueta: 'Predeterminado', desc: 'Contraste sintáctico estilo Tokyo Night / Shiki',         tema: 'dark',  efecto: 'underWindowBackground', m: ['#15161e', '#1a1b26', '#2b2e42', '#7aa2f7'] },
  grafito:    { nombre: 'Grafito',    cat: 'clasico',  etiqueta: 'Clásico',       desc: 'Oscuro neutro y equilibrado con acento coral',             tema: 'dark',  efecto: 'underWindowBackground', m: ['#111113', '#17171a', '#2a2a2f', '#e0896a'] },
  salvia:     { nombre: 'Salvia',     cat: 'salud',    etiqueta: 'Salud visual',  desc: 'Baja luz azul: eucalipto orgánico y marfil descansado',    tema: 'dark',  efecto: 'underWindowBackground', m: ['#131815', '#181e1b', '#2a332e', '#7fb69e'] },
  bruma:      { nombre: 'Bruma',      cat: 'salud',    etiqueta: 'Bajo contraste', desc: 'Monocromo nórdico desaturado sin colores estridentes',    tema: 'dark',  efecto: 'underWindowBackground', m: ['#1b1e23', '#21252b', '#313640', '#88a6be'] },
  tinta:      { nombre: 'Tinta E-Ink', cat: 'salud',   etiqueta: 'Salud diurna',  desc: 'Papel electrónico mate sin reflejo ni blanco brillante',   tema: 'light', efecto: 'sidebar',               m: ['#e4e0d5', '#eeebe2', '#dfdbd0', '#4c6472'] },
  ambar:      { nombre: 'Ámbar CRT',  cat: 'terminal', etiqueta: 'Terminal mono', desc: 'Terminal cálida tipo Gruvbox/ámbar sin pico azul (mono)', tema: 'dark',  efecto: 'underWindowBackground', m: ['#12100e', '#181512', '#2d2722', '#e7a63a'] },
  fosforo:    { nombre: 'Fósforo',    cat: 'terminal', etiqueta: 'Terminal mono', desc: 'Terminal clásica negra con verde fósforo monoespaciada',   tema: 'dark',  efecto: 'underWindowBackground', m: ['#030503', '#050806', '#122017', '#4dff8f'] },
  medianoche: { nombre: 'Medianoche', cat: 'clasico',  etiqueta: 'Vidrio',        desc: 'Azul profundo translúcido con acento cian',                tema: 'dark',  efecto: 'hudWindow',             m: ['#0a101d', '#0d1424', '#1c2944', '#5cc8ff'] },
  aurora:     { nombre: 'Aurora',     cat: 'clasico',  etiqueta: 'Vidrio',        desc: 'Violeta translúcido sobre cristal de macOS',               tema: 'dark',  efecto: 'hudWindow',             m: ['#0f0b18', '#151020', '#2a2140', '#c792ff'] },
  papel:      { nombre: 'Papel',      cat: 'clasico',  etiqueta: 'Claro',         desc: 'Claro cálido editorial de alta legibilidad',               tema: 'light', efecto: 'sidebar',               m: ['#f1efea', '#fbfaf7', '#ebe9e3', '#c8643f'] },
  arena:      { nombre: 'Arena',      cat: 'salud',    etiqueta: 'Cálido suave',  desc: 'Crema solar cálida con acento terracota suave',            tema: 'light', efecto: 'sidebar',               m: ['#ede6da', '#f7f3ec', '#e9e1d3', '#b5562f'] },
  sistema:    { nombre: 'Sistema',    cat: 'clasico',  etiqueta: 'Auto macOS',    desc: 'Alterna automáticamente con el modo claro/oscuro de macOS', tema: null,   efecto: 'sidebar',               m: ['#1c1c1e', '#f4f4f6', '#8e8e93', '#d97757'] },
};

function aplicarSkin(id) {
  const s = SKINS[id] || SKINS.prettycode;
  document.documentElement.dataset.skin = SKINS[id] ? id : 'prettycode';
  const w = window.__TAURI__?.window?.getCurrentWindow?.();
  w?.setTheme?.(s.tema).catch(() => {});
  aplicarTranslucidez();
}
function aplicarTranslucidez() {
  const t = Math.max(0, Math.min(1, Number(pref('translucidez', 0.6)) ?? 0.6));
  const r = document.documentElement.style;

  r.setProperty('--fondo-a', `color-mix(in srgb, var(--fondo) ${Math.round(100 - t * 6)}%, transparent)`);
  r.setProperty('--lateral-a', `color-mix(in srgb, var(--lateral) ${Math.round(96 - t * 44)}%, transparent)`);
  const w = window.__TAURI__?.window?.getCurrentWindow?.();
  const s = SKINS[document.documentElement.dataset.skin] || SKINS.prettycode;
  if (t <= 0.02) {
    w?.clearEffects?.().catch(() => {});
  } else {
    w?.setEffects?.({ effects: [s.efecto], state: 'active' }).catch(() => {});
  }
}

const SECCIONES_BASE = [
  ['perfil', 'Perfil y espacio'],
  ['seguridad', 'Seguridad e identidad'],
  ['apariencia', 'Apariencia y temas'],
  ['notificaciones', 'Notificaciones'],
  ['proveedores', 'Proveedores IA'],
  ['integraciones', 'Integraciones y MCP'],
  ['uso', 'Uso y cuota'],
  ['atajos', 'Atajos de teclado'],
  ['actualizaciones', 'Actualizaciones'],
  ['acerca', 'Acerca de indeev-code'],
];

function obtenerSeccionesAjustes(seccionSolicitada = '') {
  if (pref('modoDev', false) || seccionSolicitada === 'labdev') {
    return [...SECCIONES_BASE, ['labdev', 'Lab Dev']];
  }
  return SECCIONES_BASE;
}

const interruptor = (clave, on, extra = '') => `<button type="button" class="interruptor-ui${on ? ' on' : ''}" role="switch" aria-checked="${!!on}" data-alternar="${clave}" ${extra}></button>`;
const ajuste = (titulo, sub, control) => `<div class="ajuste"><div class="a-txt"><b>${titulo}</b>${sub ? `<small>${sub}</small>` : ''}</div>${control}</div>`;
const tarjetaToggle = (titulo, sub, clave, on) => `<div class="aj-toggle-card"><div><b>${titulo}</b>${sub ? `<small>${sub}</small>` : ''}</div>${interruptor(clave, on, `aria-label="${String(titulo).replace(/<[^>]*>/g, '').replace(/"/g, '&quot;').trim()}"`)}</div>`;

const iconoSeccionAj = (k) => IC[({ seguridad: 'escudo', integraciones: 'enlace', actualizaciones: 'descargar' })[k] || k] || '';

function segmentadoAj(etiqueta, atributo, opciones, actual, extra = '') {
  const hayActual = opciones.some(([k]) => String(k) === String(actual));
  return `<div class="segmentado" role="radiogroup" data-aj-radios="1" aria-label="${esc(etiqueta)}"${extra ? ` ${extra}` : ''}>${opciones.map(([k, t, icono], i) => {
    const on = String(k) === String(actual);
    return `<button type="button" role="radio" aria-checked="${on}" tabindex="${on || (!hayActual && i === 0) ? 0 : -1}" ${atributo}="${esc(k)}" class="${on ? 'on' : ''}">${icono || ''}<span>${esc(t)}</span></button>`;
  }).join('')}</div>`;
}

function marcarSegmentadoAj(boton) {
  const grupo = boton?.closest?.('[role="radiogroup"]');
  if (!grupo) return;
  for (const b of grupo.querySelectorAll('[role="radio"]')) {
    const on = b === boton;
    b.classList.toggle('on', on);
    b.setAttribute('aria-checked', String(on));
    b.tabIndex = on ? 0 : -1;
  }
}

function detalleErrorAj(err) {
  const s = String(err?.message ?? err ?? '').replace(/^(?:Error|Uncaught|núcleo)\s*:\s*/i, '').trim();

  if (err instanceof TypeError || err instanceof ReferenceError || err instanceof RangeError || err instanceof SyntaxError) return '';
  if (/Cannot read prop|is not a function|is not defined|undefined is not|null is not/i.test(s)) return '';
  if (!s || s.length > 160 || /[{}<>]|\bat\s+\S+:\d+|^[\w.:-]+$|^\[object |^Command \S+ not found/i.test(s)) return '';
  return s.replace(/[.\s]+$/, '');
}

function avisoErrorAj(queFallo, err, queHacer = 'Inténtalo de nuevo.', accion = null) {
  const det = detalleErrorAj(err);
  tostada(`${queFallo}${det ? `: ${det}` : ''}. ${queHacer}`, 7000, accion);
}

const CONSECUENCIA_SECRETO_AJ = {
  'api:anthropic': 'Los chats de Claude en modo API key dejarán de responder hasta que guardes otra.',
  'int:github': 'Los agentes dejarán de recibir tu token de GitHub; la sesión de gh no se toca.',
  'int:gitlab': 'Los agentes dejarán de recibir tu token de GitLab; la sesión de glab no se toca.',
};

async function borrarSecretoAj(clave, nombre = '') {
  const r = await dialogo({
    titulo: '¿Borrar esta credencial del Llavero?',
    texto: `Se borrará «${nombre || clave}» del Llavero de macOS. ${CONSECUENCIA_SECRETO_AJ[clave] || 'Lo que dependa de ella dejará de funcionar hasta que la guardes de nuevo.'} No se puede deshacer: tendrás que volver a pegarla.`,
    botones: [{ texto: 'Borrar credencial', valor: 'si', clase: 'peligro' }, { texto: 'Cancelar', valor: null }],
  });
  if (r.boton !== 'si') return false;
  E._mutProvGen = (E._mutProvGen || 0) + 1;
  try {
    await invoke('secreto_borrar', { clave });
  } catch (err) {
    avisoErrorAj('No se pudo borrar la credencial', err, 'Sigue guardada. Desbloquea el Llavero de macOS e inténtalo de nuevo.');
    return false;
  }
  if (clave === 'api:anthropic') {
    E._hayApiAnthropicCache = false;
    if (typeof guardarCacheEstado === 'function') guardarCacheEstado();
  }
  tostada('Credencial borrada del Llavero');
  return true;
}

async function quitarMcpAj(n) {
  const m = (integ().mcp || [])[n];
  if (!m) return;
  const r = await dialogo({
    titulo: `¿Quitar el servidor MCP «${m.nombre}»?`,
    texto: m.spec?.nativo === 'teams'
      ? 'Se quitará el acceso rápido y la configuración para chats nuevos. Para borrar también la sesión local de Microsoft, cancela y pulsa «Cerrar sesión» primero.'
      : 'Dejará de estar disponible en la app y de inyectarse en los chats nuevos, y se pierde su alcance por proyecto. La configuración original de tus CLIs no se toca.',
    botones: [{ texto: 'Quitar servidor', valor: 'si', clase: 'peligro' }, { texto: 'Cancelar', valor: null }],
  });
  if (r.boton !== 'si') return;
  const lista = [...(integ().mcp || [])];
  const i = lista.findIndex((x) => x.nombre === m.nombre);
  if (i < 0) return;
  const [quitado] = lista.splice(i, 1);
  fijarPref('integraciones', { ...integ(), mcp: lista });
  const repintar = () => { if (E._seccionAjustes === 'integraciones' && E.vista?.tipo === 'ajustes') pintarAjustes('integraciones'); };
  repintar();
  tostada(`Servidor «${quitado.nombre}» quitado`, 7000, {
    texto: 'Deshacer',
    fn: () => {
      const actual = [...(integ().mcp || [])];
      if (actual.some((x) => x.nombre === quitado.nombre)) return;
      actual.splice(Math.min(i, actual.length), 0, quitado);
      fijarPref('integraciones', { ...integ(), mcp: actual });
      repintar();
    },
  });
}

function menuFilaAj(fila, x, y) {
  if (!fila) return;
  const tipo = fila.dataset.ajFila;
  let items = [];
  if (tipo === 'mcp') {
    const n = Number(fila.dataset.n);
    const m = (integ().mcp || [])[n];
    if (!m) return;
    const orden = m.spec?.url || [m.spec?.command, ...(m.spec?.args || [])].filter(Boolean).join(' ') || m.nombre;
    items = [
      { texto: 'Probar herramientas', icono: 'play', accion: () => abrirMcp(m.nombre, m.spec) },
      {
        texto: m.enChats ? 'Dejar de usar en chats' : 'Usar en chats',
        icono: 'chat',
        accion: () => {
          const l = [...(integ().mcp || [])];
          if (!l[n]) return;
          l[n].enChats = !m.enChats;
          fijarPref('integraciones', { ...integ(), mcp: l });
          pintarAjustes('integraciones');
        },
      },
      { texto: 'Copiar la orden', icono: 'copiar', accion: () => navigator.clipboard.writeText(orden).then(() => tostada('Orden copiada', 1800)).catch(() => tostada('No se pudo copiar. Selecciona el texto de la fila y cópialo a mano.', 5000)) },
      '-',
      { texto: 'Quitar servidor…', icono: 'basura', accion: () => quitarMcpAj(n) },
    ];
  } else if (tipo === 'acp' && typeof itemsMenuAcp === 'function') {
    items = itemsMenuAcp(fila.dataset.acpId);
  } else if (tipo === 'acp-secreto' && typeof itemsMenuSecretoAcp === 'function') {
    items = itemsMenuSecretoAcp(fila);
  }
  items = (items || []).filter(Boolean);
  if (!items.length) return;
  fila.dataset.menu = '';
  const soltar = () => {
    delete fila.dataset.menu;
    document.removeEventListener('mousedown', soltar, true);
    document.removeEventListener('keydown', soltar, true);
  };
  setTimeout(() => {
    document.addEventListener('mousedown', soltar, true);
    document.addEventListener('keydown', soltar, true);
  }, 0);
  abrirMenu(x, y, items);
}

function subtituloSeccion(k) {
  if (k === 'perfil') return pref('perfil', {})?.nombre || nombreCarpeta(pref('carpetaInicio', '') || E.home || '~');
  if (k === 'seguridad') {
    const st = typeof AUTH_UI !== 'undefined' ? AUTH_UI.estado : null;
    return st?.modoAuth === 'protegido' ? 'Contraseña y Touch ID' : 'Llavero de este Mac';
  }
  if (k === 'apariencia') return SKINS[pref('skin', 'prettycode')]?.nombre || 'PrettyCode';
  if (k === 'notificaciones') {
    const p = notifPref();
    return !p.terminados && !p.sonido ? 'Concentración' : p.umbralSeg === 0 ? 'Tiempo real' : `Equilibrado · ${p.umbralSeg}s`;
  }
  if (k === 'proveedores') {
    const n = provDisponibles().length;
    return `${n} activo${n === 1 ? '' : 's'}`;
  }
  if (k === 'integraciones') {
    const nMcp = (integ().mcp || []).length;
    return `Git · Llavero${nMcp ? ` · ${nMcp} MCP` : ''}`;
  }
  if (k === 'uso') {
    const h = consumoHoy();
    return `${h.turnos} turno${h.turnos === 1 ? '' : 's'} hoy`;
  }
  if (k === 'atajos') {
    const n = gruposAtajosAj().reduce((t, [, lista]) => t + lista.length, 0);
    return `${n} atajos`;
  }
  if (k === 'actualizaciones') {
    const e = typeof OTA !== 'undefined' ? OTA.estado : null;
    return e?.fase === 'lista' ? `Versión ${e.versionNueva} lista` : `Versión ${e?.versionActual || 'instalada'}`;
  }
  if (k === 'acerca') return `Versión ${(typeof OTA !== 'undefined' && OTA.estado?.versionActual) || 'instalada'}`;
  if (k === 'labdev') return 'Telemetría local';
  return '';
}

const MAPA_BUSQUEDA_AJ = [
  ['perfil', 'nombre rol equipo avatar carpeta inicio workspace predeterminado datos llavero bienvenida importar colores proyectos modo desarrollador lab dev telemetria'],
  ['seguridad', 'seguridad identidad boveda contraseña maestra touch id biometria argon2id ml-kem post cuantica kit recuperacion 90 dias bloquear daemon continuidad segura'],
  ['apariencia', 'skin tema apariencia salvia bruma tinta prettycode ambar fosforo grafito papel arena medianoche aurora contraste salud visual translucidez escala fuente letra ritmo razonamiento cola lote vuelo'],
  ['notificaciones', 'notificaciones avisos sonido dock errores permisos umbral concentracion silencio macos'],
  ['proveedores', 'proveedores claude codex antigravity gemini google api key suscripcion sandbox seatbelt workspace creditos g1 remote control gestor skill acp agentes universales opencode goose cline aider qwen kimi'],
  ['integraciones', 'integraciones github gitlab gh glab forjas token credenciales passwords vault secretos whatsapp microsoft teams graph mcp servidores herramientas stdio http'],
  ['uso', 'uso cuota consumo tokens costo plan limites semanal ventanas creditos historial 7 dias'],
  ['atajos', 'atajos teclado cmd comando dividir lateral buscar cola flecha arriba segundo plano zoom'],
  ['acerca', 'acerca de version numero desarrollador autor creditos linkedin contacto reseña'],
  ['labdev', 'lab dev recursos almacenamiento telemetria sqlite wal context rot prompt cache amnesia relevo repomap memoria replay offline anomalias jsonl'],
];

const htmlNavAj = (secciones, s) => secciones.map(([k, t]) => `<button type="button" data-sec="${k}" class="aj-nav-btn${k === s ? ' on' : ''}"${k === s ? ' aria-current="page"' : ''}>
          <span class="aj-nav-ic">${iconoSeccionAj(k)}</span>
          <span class="aj-nav-txt"><b>${esc(t)}</b><small>${esc(subtituloSeccion(k))}</small></span>
        </button>`).join('');

function actualizarNavAj(v, secciones, s) {
  const nav = v.querySelector('.aj-nav');
  if (!nav) return;
  const botones = [...nav.querySelectorAll('[data-sec]')];
  if (botones.length !== secciones.length || botones.some((b, i) => b.dataset.sec !== secciones[i][0])) {
    nav.innerHTML = htmlNavAj(secciones, s);
    return;
  }
  for (const b of botones) {
    const on = b.dataset.sec === s;
    b.classList.toggle('on', on);
    if (on) b.setAttribute('aria-current', 'page'); else b.removeAttribute('aria-current');
    const sub = b.querySelector('small');
    const txt = subtituloSeccion(b.dataset.sec);
    if (sub && sub.textContent !== txt) sub.textContent = txt;
  }
}

function focoEquivalenteAj(raiz) {
  try {
    const el = document.activeElement;
    if (!el || el === raiz || !raiz?.contains?.(el)) return null;
    let sel = '';
    if (el.id) sel = `[id="${el.id}"]`;
    else {
      const d = [...(el.attributes || [])].find((a) => a.name.startsWith('data-'));
      if (d) sel = `${el.tagName.toLowerCase()}[${d.name}="${String(d.value).replace(/["\\]/g, '\\$&')}"]`;
    }
    if (!sel) return null;
    let seleccion = null;
    try { if (typeof el.selectionStart === 'number') seleccion = [el.selectionStart, el.selectionEnd]; } catch {  }
    return { sel, idx: Math.max(0, [...raiz.querySelectorAll(sel)].indexOf(el)), seleccion };
  } catch { return null; }
}

function devolverFocoAj(raiz, foco) {
  if (!foco) return;
  try {
    const act = document.activeElement;
    if (act && act !== document.body && act.isConnected) return;
    const el = raiz.querySelectorAll(foco.sel)[foco.idx] || raiz.querySelector(foco.sel);
    if (!el || el.disabled) return;
    el.focus({ preventScroll: true });
    if (foco.seleccion && el.setSelectionRange) el.setSelectionRange(foco.seleccion[0], foco.seleccion[1]);
  } catch {  }
}

const htmlEsqueletoAj = () => `<section class="aj-panel aj-esqueleto" aria-busy="true" aria-label="Cargando sección">
    <span class="aj-esq-linea" style="--w:38%"></span><span class="aj-esq-linea" style="--w:72%"></span>
    <div class="aj-grid3"><span class="aj-esq-caja"></span><span class="aj-esq-caja"></span><span class="aj-esq-caja"></span></div>
  </section>`;

async function pintarAjustes(seccion) {
  const s = seccion || E._seccionAjustes || 'perfil';
  E._seccionAjustes = s;
  const gen = (E._genAjustes = (E._genAjustes || 0) + 1);
  const q = E._filtroAjustes || '';
  const secciones = obtenerSeccionesAjustes(s);
  const v = $('#vista-ajustes');
  const foco = focoEquivalenteAj(v);
  let c = v.querySelector?.('#aj-cuerpo') || null;
  if (c) {
    actualizarNavAj(v, secciones, s);
  } else {
    v.innerHTML = `<div class="aj-pagina">
    <header class="aj-top">
      <div class="aj-top-tit">
        <h1>Ajustes</h1>
        <p>Configura tu espacio, la apariencia, los proveedores de IA y las integraciones de este Mac.</p>
      </div>
      <label class="aj-buscador" title="Filtrar o saltar a cualquier sección">
        ${IC.buscar}
        <input id="aj-buscar" value="${esc(q)}" placeholder="Buscar ajuste (p. ej. tema, sandbox, MCP, cuota…)" spellcheck="false" aria-label="Buscar en Ajustes">
      </label>
    </header>
    <div class="aj-layout">
      <nav class="aj-nav" aria-label="Secciones de ajustes">
        ${htmlNavAj(secciones, s)}
      </nav>
      <div class="aj-cuerpo" id="aj-cuerpo"></div>
    </div>
  </div>`;
    c = $('#aj-cuerpo');
  }

  const cambio = !(c.dataset.sec === s && !c.dataset.cargando);
  let tEsqueleto = 0;
  if (cambio) {
    c.dataset.cargando = '1';
    if (!c.firstElementChild) c.innerHTML = htmlEsqueletoAj();
    else tEsqueleto = setTimeout(() => {
      if (gen !== E._genAjustes || !c.isConnected) return;
      c.innerHTML = htmlEsqueletoAj();
      v.scrollTop = 0;
    }, 140);
  }
  const terminar = () => {
    v.scrollTop = cambio ? 0 : scPrevio;
    devolverFocoAj(v, foco);
  };
  let scPrevio = 0;
  try {
    const html = await (AJ[s] || AJ.perfil)();
    clearTimeout(tEsqueleto);
    if (gen !== E._genAjustes || !c.isConnected) return;
    scPrevio = v.scrollTop;
    c.classList.toggle('aj-entra', cambio);
    c.innerHTML = html;
    c.dataset.sec = s;
    delete c.dataset.cargando;
    AJ_MONTAR[s]?.(c);
    terminar();
    if (cambio) {
      clearTimeout(E._tEntraAj);
      E._tEntraAj = setTimeout(() => c.classList.remove('aj-entra'), 460);
    }
  } catch (err) {
    clearTimeout(tEsqueleto);
    if (gen !== E._genAjustes || !c.isConnected) return;
    const det = detalleErrorAj(err);
    c.classList.remove('aj-entra');
    c.dataset.sec = '';
    delete c.dataset.cargando;
    c.innerHTML = `<section class="aj-panel aj-estado" role="alert">
      <span class="aj-estado-glifo">${IC.alerta}</span>
      <div class="aj-estado-txt"><h2>No se pudo cargar esta sección</h2><p>${esc(det || 'El núcleo no respondió')}. Tu configuración no cambió.</p></div>
      <button type="button" class="boton primario" data-accion-aj="reintentar-seccion">${IC.recargar} Reintentar</button>
    </section>`;
    terminar();
  }
  const inp = $('#aj-buscar');
  if (inp && E._focoBuscarAj) {
    E._focoBuscarAj = false;
    inp.focus();
    inp.selectionStart = inp.selectionEnd = inp.value.length;
  }
}

function tarjetaGemini(e, agyAj = null, agyRem = null, conPrimaria = true) {
  const prim = conPrimaria ? ' primario' : '';
  const c0 = E.cuentaGemini || {};
  if (c0.harness === 'antigravity') {
    const plan = E.geminiPlan || c0.plan;
    const modelos = E.geminiModelos || c0.modelos || [];
    const cuota = typeof parsearCuotaAntigravity === 'function' ? parsearCuotaAntigravity(c0) : null;
    const aj = agyAj || {};
    const remActivo = !!agyRem?.activo;
    const estadoChip = c0.google
      ? `<span class="chip bien">Google conectado${plan ? ` · ${esc(plan)}` : ''}</span>${modelos.length ? `<span class="chip">${modelos.length} modelos</span>` : ''}`
      : c0.verificar
        ? '<span class="chip mal">Falta verificar cuenta</span>'
        : '<span class="chip">Sin sesión</span>';

    return `<div class="aj-pm-cab">
        ${typeof badgeProv === 'function' ? badgeProv('gemini') : '<span class="skill-prov prov-gemini">G</span>'}
        <div class="aj-pm-tit">
          <h3>Google Antigravity <span class="chip bien">CLI · agy acp</span> ${estadoChip}</h3>
          <small>Conexión oficial con mensajes al vuelo, subagentes e imágenes para Google AI Pro y Ultra.</small>
        </div>
        <div class="secreto-fila">
          ${c0.verificar ? `<button type="button" class="boton${prim}" data-gemini-verificar="1">Verificar en Google</button>` : ''}
          <button type="button" class="boton${c0.google || c0.verificar ? '' : prim}" data-gemini-entrar="1">${c0.google ? 'Cambiar cuenta' : 'Entrar con Google'}</button>
          ${c0.google ? '<button type="button" class="boton" data-gemini-actualizar="1">Actualizar catálogo</button>' : ''}
          <button type="button" class="boton" data-prov-iterm="gemini" title="Abrir agy en ${esc(nombreTerminalActiva())}">${esc(nombreTerminalActiva())}</button>
          <button type="button" class="boton" data-barrido-prov="gemini">Importar…</button>
        </div>
      </div>
      ${cuota?.ventanas?.length ? `<div class="aj-cuotas-grid">${cuota.ventanas.map((w) => `<div class="aj-cuota-box">${barra(w.nombre, w, w.nombre)}</div>`).join('')}</div>` : ''}
      ${modelos.length ? `<div class="ps-chips">${modelos.slice(0, 8).map((m) => `<span class="chip">${esc(m.nombre || m.id)}</span>`).join('')}${modelos.length > 8 ? `<span class="chip">y ${modelos.length - 8} más</span>` : ''}</div>` : ''}
      ${c0.tipo ? `<div class="aj-pm-toggles">
        ${tarjetaToggle('Habilitado en indeev-code', 'Disponible en selector de chats y flujos', 'provGemini', pref('provGemini', true))}
        ${tarjetaToggle('Sandbox de terminal (Seatbelt)', 'Aísla comandos de shell en macOS por defecto', 'agy:enableTerminalSandbox', !!aj.enableTerminalSandbox)}
        ${tarjetaToggle('Acceso fuera del workspace', 'Permite operar en carpetas externas sin bloqueo', 'agy:allowNonWorkspaceAccess', !!aj.allowNonWorkspaceAccess)}
        ${tarjetaToggle('Créditos Google AI (G1)', 'Continúa con créditos G1 al agotar la ventana del plan', 'agy:useG1Credits', !!aj.useG1Credits)}
      </div>
      <div class="aj-ruta-caja">
        <div class="aj-ruta-info">
          <span class="luz${remActivo ? ' activo' : ''}"></span>
          <div class="aj-ruta-txt">
            <b>Antigravity Remote Control · ${remActivo ? 'Activo' : 'Detenido'}</b>
            <code>Controla sesiones locales desde antigravity.google/remote</code>
          </div>
        </div>
        <button type="button" class="boton" data-agy-remoto="${remActivo ? 'stop' : 'start'}">${remActivo ? 'Detener demonio' : 'Iniciar Remote Control'}</button>
      </div>` : ''}`;
  }
  const inst = !!e.gemini?.instalado;
  const c = E.cuentaGemini || {};
  return `<div class="aj-pm-cab">
      ${typeof badgeProv === 'function' ? badgeProv('gemini') : '<span class="skill-prov prov-gemini">G</span>'}
      <div class="aj-pm-tit">
        <h3>Google Gemini CLI ${inst ? '<span class="chip bien">Instalado</span>' : '<span class="chip mal">No instalado</span>'}</h3>
        <small>${inst ? 'Compatible con API key de Gemini o licencia Code Assist Enterprise.' : 'Instala Antigravity CLI (agy) o @google/gemini-cli para activar modelos de Google.'}</small>
      </div>
      ${inst ? `<div class="secreto-fila"><button type="button" class="boton${c.google ? '' : prim}" data-gemini-entrar="1">${c.google ? 'Cambiar cuenta' : 'Entrar con Google'}</button><button type="button" class="boton" data-barrido-prov="gemini">Importar…</button></div>` : ''}
    </div>
    ${inst && c.tipo ? `<div class="aj-pm-toggles">${tarjetaToggle('Habilitado en indeev-code', 'Disponible en chats nuevos y conversaciones híbridas', 'provGemini', pref('provGemini', true))}</div>` : ''}`;
}

function htmlPanelDoctorEntorno(e, hayApi, diag, cargando = false) {
  const modo = pref('perfilClaude', 'suscripcion');
  const esAgy = E.cuentaGemini?.harness === 'antigravity';
  const cxM = diag?.codexMotor || {};
  const hm = diag?.proveedores?.herramientasMac || e?.herramientasMac || {};
  const puenteOk = diag ? !!diag.puenteMcp?.vivo : true;
  const llaveroOk = diag?.llavero?.ok !== false;
  const fjGh = diag?.forjas?.github || E.forjas?.github || {};
  const fjGl = diag?.forjas?.gitlab || E.forjas?.gitlab || {};

  const filaSalud = (luz, titulo, detalle, accionHtml = '') => `<div class="aj-doc-card">
    <div class="aj-doc-top">
      <span class="luz ${luz}"></span>
      <b>${esc(titulo)}</b>
      ${accionHtml}
    </div>
    <small>${detalle}</small>
  </div>`;

  const clOk = e?.claude?.instalado && (e?.claude?.autenticado || (modo === 'api' && hayApi));
  const cxOk = e?.codex?.instalado && (diag ? cxM.vivo : PROV.codex.disponible);
  const agOk = (esAgy || e?.gemini?.instalado) && (e?.gemini?.autenticado || E.cuentaGemini?.google || E.cuentaGemini?.tipo);
  const tsRef = E._tsSaludMotor || E._tsProveedores || 0;
  const selloCache = tsRef
    ? `<span class="chip" title="Se muestra la última lectura y se vuelve a comprobar en segundo plano">${IC.reloj} ${cargando ? 'Revalidando…' : `Actualizado ${esc(hace(tsRef))}`}</span>`
    : (cargando ? `<span class="chip">${IC.reloj} Comprobando…</span>` : '');

  return `<section class="aj-panel aj-doctor-panel" id="aj-doctor-slot">
    <div class="aj-panel-cab">
      <div>
        <h2>${IC.salud} Salud del entorno ${selloCache}</h2>
        <p>Comprueba que cada proveedor, el puente con los agentes y el Llavero de macOS responden.</p>
      </div>
      <div class="secreto-fila">
        ${e?.codex?.instalado ? `<button type="button" class="boton" data-accion-aj="reiniciar-codex" title="Reinicia el motor de Codex sin cerrar la app">${IC.recargar} Reiniciar motor de Codex</button>` : ''}
        <button type="button" class="boton primario" data-accion-aj="diagnosticar-entorno">${IC.pulso} ${cargando ? 'Comprobando…' : 'Diagnosticar ahora'}</button>
      </div>
    </div>
    <div class="aj-doctor-grid">
      ${filaSalud(
        clOk ? 'activo' : (e?.claude?.instalado ? 'espera' : ''),
        'Claude Code CLI',
        !e?.claude?.instalado
          ? 'No está instalado'
          : (clOk ? `Autenticado (${modo === 'api' ? 'API Key' : 'OAuth'}) · listo` : 'Instalado · falta iniciar sesión'),
        e?.claude?.instalado && !clOk ? `<button type="button" class="ps-link-btn" data-prov-iterm="claude">Autenticar</button>` : ''
      )}
      ${filaSalud(
        cargando && !diag ? 'trabajando' : (cxOk ? 'activo' : (e?.codex?.instalado ? 'error' : '')),
        'Motor de Codex',
        !e?.codex?.instalado
          ? 'No está instalado'
          : (!diag && cargando
            ? 'Midiendo respuesta…'
            : (cxM.vivo
              ? `Responde en ${cxM.latenciaMs ?? 0} ms${cxM.autenticado === false ? ' · falta iniciar sesión con codex login' : ''}`
              : esc(cxM.error || 'Proceso en reposo o sin respuesta'))),
        e?.codex?.instalado ? `<button type="button" class="ps-link-btn" data-accion-aj="reiniciar-codex">Reciclar</button>` : ''
      )}
      ${filaSalud(
        agOk ? 'activo' : (e?.gemini?.instalado ? 'espera' : ''),
        esAgy ? 'Antigravity ACP' : 'Gemini CLI',
        !(esAgy || e?.gemini?.instalado)
          ? 'No está instalado'
          : (agOk ? esc(E.cuentaGemini?.cuenta || E.cuentaGemini?.plan ? `Sesión activa · ${E.cuentaGemini.cuenta || E.cuentaGemini.plan}` : 'Sesión Google verificada y activa') : 'Instalado · requiere iniciar sesión'),
        (esAgy || e?.gemini?.instalado) && !agOk ? `<button type="button" class="ps-link-btn" data-prov-iterm="gemini">Autenticar</button>` : ''
      )}
      ${filaSalud(
        puenteOk ? 'activo' : 'error',
        'Puente con los agentes y Llavero',
        `${diag?.puenteMcp?.vivo ? 'Puente activo' : (cargando && !diag ? 'Comprobando el puente…' : 'El puente no responde')} · ${llaveroOk ? 'Llavero accesible' : 'Llavero bloqueado'}`
      )}
    </div>
    <div class="aj-doc-chips">
      ${[
        ['Xcode CLT', hm.clt !== false],
        ['Git', hm.git !== false],
        ['Node.js', hm.node !== false],
        ['GitHub CLI', hm.gh ? (fjGh.autenticado ? 'autenticado' : 'instalado') : !!fjGh.instalado],
        ['GitLab CLI', hm.glab ? (fjGl.autenticado ? 'autenticado' : 'instalado') : !!fjGl.instalado],
        ['Ollama local', !!hm.ollama],
      ].map(([nom, val]) => `<span class="aj-doc-chip ${val ? 'ok' : 'faltante'}">${val ? IC.check : IC.alerta}<span>${esc(nom)}${typeof val === 'string' ? ` · ${esc(val)}` : ''}</span></span>`).join('')}
    </div>
  </section>`;
}

function gruposAtajosAj() {
  return [
    ['Navegación y paneles', [
      [['⌘', 'N'], 'Nuevo chat en el proyecto actual', 'Crea un hilo limpio en la carpeta activa', 'nuevo'],
      [['⌘', 'K'], 'Buscar chats y proyectos', 'Búsqueda instantánea + semántica local', 'buscar'],
      [['⌘', 'R'], 'Recargar la lista de chats', 'Actualiza los chats y el árbol de proyectos', null],
      [['⌘', 'B'], 'Mostrar u ocultar barra lateral', 'Maximiza el espacio de lectura', 'lateral'],
      [['⌘', 'J'], 'Mostrar u ocultar la terminal integrada', 'Abre o esconde el panel de terminal', null],
      [['⌘', 'E'], 'Abrir explorador de carpetas', 'Navegador en columnas estilo Finder', 'explorador'],
      [['⌘', '1–9'], 'Saltar a la pestaña 1…9', 'Cambio directo por orden de pestaña', null],
      [['⌘', '⇧', '['], 'Pestaña anterior / siguiente (con ])', 'Recorre tus chats abiertos', null],
      [['⌥', '⌘', '['], 'Ir a la rama anterior', 'Recorre el chat principal y sus ramas en la misma pestaña', null],
      [['⌥', '⌘', ']'], 'Ir a la rama siguiente', 'Recorre el chat principal y sus ramas en la misma pestaña', null],
      [['⌥', '⌘', 'M'], 'Minimizar el chat o flujo activo', 'Lo mueve al árbol de proyectos y deja su trabajo en marcha', null],
      [['⌘', '⇧', 'T'], 'Recuperar la última pestaña o rama cerrada', 'Reabre lo último que cerraste', null],
      [['⌘', '\\'], 'Vista dividida (hasta 4 chats)', 'Compara o coordina agentes lado a lado', 'dividir'],
      [['⌘', '⇧', '\\'], 'Volver a un solo panel', 'Cierra la división sin cerrar los chats', null],
      [['⌘', '⇧', 'U'], 'Ir al siguiente chat que requiere atención', 'Salta directo a permisos detenidos, errores o turnos recién terminados', 'atencion'],
    ]],
    ['Redactor, cola en lote e inyección al vuelo', [
      [['↵'], 'Enviar o apilar en lote', 'Si el agente trabaja, apila tus mensajes para enviarlos todos juntos', null],
      [['⌃', '↵'], 'Inyectar lote al vuelo sin detener', 'Fusiona los mensajes en cola y los mete al turno vivo (Claude, Codex y Antigravity)', null],
      [['↑'], 'Editar último mensaje en cola / Historial', 'Recupera el último mensaje apilado; si la cola está vacía, recorre prompts previos', null],
      [['⌃', 'B'], 'Pasar espera a segundo plano', 'Libera el turno principal mientras comandos/subagentes siguen (Claude)', null],
      [['Esc'], 'Detener turno en curso (también ⌘.)', 'Devuelve los mensajes en cola al redactor sin perderlos', null],
      [['@'], 'Mencionar archivos del proyecto', 'Autocompletado difuso de rutas reales', null],
      [['/'], 'Comandos slash del proveedor', 'Menú contextual de comandos nativos y locales', null],
      [['⌥', 'Espacio'], 'Iniciar o detener el dictado', 'Dicta al borrador desde el redactor de un chat editable fuera de las salas compartidas', null],
    ]],
    ['Visor, Git, escala y bóveda', [
      [['⌘', '⇧', 'D'], 'Cambios Git del repositorio (git diff)', 'Abre o actualiza la pestaña global de diff en el visor lateral', 'diff'],
      [['⌘', '⇧', 'I'], 'Llavero e integraciones rápidas', 'Captura secretos seguros, GitHub/GitLab y MCP', 'integraciones'],
      [['⌘', '⇧', 'L'], 'Bloquear la bóveda', 'En modo protegido, bloquea la ventana. En modo silencioso, abre la configuración de la bóveda', null],
      [['⌘', '+'], 'Aumentar escala (o zoom sobre el visor)', '⌘- reduce · ⌘0 restablece al 100 %', null],
      [['⌥', '⌘', '+'], 'Escala independiente en vista dividida', '⌥⌘- reduce el texto de paneles múltiples', null],
      [['⌘', 'W'], 'Cerrar visor lateral o pestaña activa', 'El botón rojo de la ventana la oculta y deja los turnos en marcha', null],
      [['⌘', 'Q'], 'Salir de indeev-code', 'Si hay trabajo en marcha, puede pedir confirmación. Cuando se puede conservar, ofrece «Salir y conservar» y «Apagar todo y salir»', null],
      [['⌘', ','], 'Abrir Ajustes', 'Salta directamente a esta vista', null],
      [['⌘', '⇧', '⌥', 'D'], 'Abrir Lab Dev (telemetría local)', 'Activa y abre el laboratorio de métricas y trazas de tus sesiones', 'labdev'],
    ]],
  ];
}

const AJ = {
  async perfil() {
    const p = pref('perfil', {});
    const ini = (p.nombre || 'IC').trim().split(/\s+/).map((x) => x[0]).join('').slice(0, 2).toUpperCase() || 'IC';
    const carpRaw = pref('carpetaInicio', '');
    const carpEfectiva = (carpRaw ? carpRaw.replace(/^~/, E.home) : E.home) || E.home;
    const provDef = pref('proveedor', 'claude');
    const [secretos, permisosMac] = await Promise.all([
      invoke('secretos_nombres').catch(() => []),
      typeof consultarPaquetePermisosMac === 'function' ? consultarPaquetePermisosMac({ solicitar: false }) : Promise.resolve(null),
    ]);
    const proysRecientes = (typeof proyectos === 'function' ? proyectos() : []).slice(0, 6);
    const favs = pref('favCarpetas', []).slice(0, 4);
    const sugeridas = [...new Set([E.home + '/Documents', ...favs, ...proysRecientes.map((g) => g.ruta)].filter(Boolean))].slice(0, 7);
    const nProys = E._mapaColoresProy?.size || proysRecientes.length;
    const coloresUsados = E._mapaColoresProy ? [...E._mapaColoresProy.values()] : [];
    const colisiones = coloresUsados.length - new Set(coloresUsados).size;

    return `<section class="aj-panel">
        <div class="aj-perfil-hero">
          <div class="aj-avatar" id="aj-avatar-vivo">${esc(ini)}</div>
          <div style="flex:1;min-width:200px">
            <h2 style="font-size:17px;margin:0" id="aj-nombre-vivo">${esc(p.nombre || 'Tu espacio en indeev-code')}</h2>
            <p class="ayuda" style="margin:2px 0 0" id="aj-rol-vivo">${esc(p.rol || 'Preferencias locales en este Mac · Nada sale de él')}</p>
          </div>
          <div style="display:flex;gap:8px;flex-wrap:wrap;align-items:center">
            <button type="button" class="boton" data-accion-aj="exportar-respaldo" title="Exporta estructura, flujos, favoritos, colores, ajustes, conversaciones y skills a un archivo .indeev.tar.gz">Exportar respaldo…</button>
            <button type="button" class="boton" data-accion-aj="restaurar-respaldo" title="Recupera flujos, estructura de carpetas y ajustes desde otro indeev-code">Recuperar instalación…</button>
            <button type="button" class="boton primario" data-accion-aj="abrir-bienvenida">Asistente de configuración e importación…</button>
          </div>
        </div>
        <div class="aj-grid2">
          <div class="aj-campo-grupo">
            <label for="aj-inp-nombre">Tu nombre</label>
            <input class="campo" id="aj-inp-nombre" data-perfil="nombre" value="${esc(p.nombre || '')}" placeholder="Cómo te saluda la aplicación">
          </div>
          <div class="aj-campo-grupo">
            <label for="aj-inp-rol">Rol, área o equipo</label>
            <input class="campo" id="aj-inp-rol" data-perfil="rol" value="${esc(p.rol || '')}" placeholder="p. ej. Arquitectura & Plataforma">
          </div>
        </div>
      </section>

      <section class="aj-panel">
        <div class="aj-panel-cab">
          <div>
            <h2>Carpeta predeterminada de trabajo</h2>
            <p>Dónde abre el explorador al iniciar y dónde nacen los chats nuevos cuando no tienes un proyecto enfocado.</p>
          </div>
        </div>
        <div class="aj-ruta-caja">
          <div class="aj-ruta-info">
            <span class="pdot grande" style="--p:${colorProyecto(carpEfectiva)}"></span>
            <div class="aj-ruta-txt">
              <b>${esc(nombreCarpeta(carpEfectiva))}</b>
              <code>${esc(corta(carpEfectiva))}${!carpRaw ? ' (Inicio predeterminado)' : ''}</code>
            </div>
          </div>
          <div class="secreto-fila">
            <button type="button" class="boton primario" data-accion-aj="elegir-carpeta-inicio">${IC.carpeta} Elegir con Finder…</button>
            <button type="button" class="boton" data-accion-aj="revelar-carpeta-inicio" title="Mostrar en Finder">Mostrar</button>
            ${carpRaw ? '<button type="button" class="boton" data-accion-aj="reset-carpeta-inicio">Restablecer</button>' : ''}
          </div>
        </div>
        ${sugeridas.length ? `<div class="aj-chips-rapidos">
          ${sugeridas.map((r) => `<button type="button" class="aj-chip-btn${r === carpEfectiva ? ' on' : ''}" aria-pressed="${r === carpEfectiva}" data-fijar-carpeta="${esc(r)}" title="${esc(corta(r))}"><span class="pdot" style="--p:${colorProyecto(r)}"></span>${esc(nombreCarpeta(r))}</button>`).join('')}
        </div>` : ''}
      </section>

      <section class="aj-panel">
        <div class="aj-panel-cab">
          <div>
            <h2>Terminal predeterminada</h2>
            <p>Elige en qué terminal instalada en tu Mac continuar sesiones CLI o autenticar cuentas OAuth.</p>
          </div>
        </div>
        <div class="aj-chips-rapidos">
          ${(E.terminales?.length ? E.terminales : [{ id: 'terminal', nombre: 'Terminal (macOS)' }]).map((t) => `<button type="button" class="aj-chip-btn${t.id === idTerminalActiva() ? ' on' : ''}" aria-pressed="${t.id === idTerminalActiva()}" data-fijar-terminal="${esc(t.id)}">${IC.terminal} ${esc(t.nombre)}</button>`).join('')}
        </div>
      </section>

      <section class="aj-panel">
        <div class="aj-panel-cab">
          <div>
            <h2>Proveedor predeterminado para chats nuevos (⌘N)</h2>
            <p>Puedes cambiar de proveedor a mitad de cualquier conversación conservando todo el contexto.</p>
          </div>
        </div>
        <div class="aj-prov-opciones">
          ${['claude', 'codex', 'gemini'].map((k) => {
            const disp = PROV[k]?.disponible;
            const on = provDef === k;
            const mod = k === 'claude' ? (nombreModeloClaude(E.claudeAjustes?.model) || 'Auto · Claude Code')
              : k === 'codex' ? ((E.codexModelos || []).find((m) => m.isDefault)?.displayName || 'Auto · Codex')
              : (nombreModelo('gemini', E.geminiDefault) || 'Auto · Suscripción');
            return `<button type="button" class="aj-prov-op${on ? ' on' : ''}" aria-pressed="${on}" data-pref-prov-card="${k}" ${disp ? '' : 'disabled'}>
              ${typeof badgeProv === 'function' ? badgeProv(k) : ''}
              <div class="aj-prov-op-txt">
                <b>${esc(PROV[k].nombre)}</b>
                <small>${esc(disp ? mod : 'Configúralo en Proveedores IA')}</small>
              </div>
              ${on ? '<span class="chip acento">Activo</span>' : ''}
            </button>`;
          }).join('')}
        </div>
      </section>

      <section class="aj-panel">
        <div class="aj-panel-cab">
          <div>
            <h2>Datos en este Mac</h2>
            <p>Todo se almacena localmente en tu Mac; las credenciales viven cifradas en el Llavero de macOS.</p>
          </div>
        </div>
        <div class="aj-grid3" style="margin-bottom:14px">
          <div class="aj-kpi"><span>Conversaciones indexadas</span><strong>${(E.chats || []).length.toLocaleString('es-MX')}</strong><small>De todos tus proveedores</small></div>
          <div class="aj-kpi"><span>Proyectos con color único</span><strong>${nProys}</strong><small>${!coloresUsados.length ? 'Se asignan al abrir cada proyecto' : colisiones ? `${colisiones} ${colisiones === 1 ? 'color repetido' : 'colores repetidos'}` : 'Ningún color repetido'}</small></div>
          <div class="aj-kpi"><span>Credenciales en el Llavero</span><strong>${(secretos || []).length}</strong><small>Cifrados por macOS</small></div>
        </div>
        <div class="secreto-fila" style="margin-bottom:12px">
          <button type="button" class="boton" data-accion-aj="sincronizar-skills">Sincronizar skills ahora</button>
          <button type="button" class="boton" data-accion-aj="reasignar-colores">Recalcular colores de proyectos</button>
          <button type="button" class="boton" data-accion-aj="revelar-soporte">Abrir carpeta de datos en Finder</button>
        </div>
        ${tarjetaToggle('Modo desarrollador (Lab Dev · ⌘⇧⌥D)', 'Muestra la sección Lab Dev con métricas y trazas de tus sesiones. Todo se queda en este Mac.', 'modoDev', !!pref('modoDev', false))}
      </section>
      ${typeof renderPanelPermisosMacAjustes === 'function' ? renderPanelPermisosMacAjustes(permisosMac) : ''}`;
  },

  apariencia() {
    const actual = pref('skin', 'prettycode');
    const cat = E._catSkin || 'todos';
    const escala = pref('escala', 1);
    const trans = pref('translucidez', 0.6);
    const fluidez = fluidezDe();
    const anchoChat = pref('anchoChat', 'amplio');
    const modoCola = pref('modoCola', 'lote');
    const cats = [
      ['todos', `Todos (${Object.keys(SKINS).length})`],
      ['salud', 'Salud visual'],
      ['terminal', 'Terminal'],
      ['clasico', 'Clásicos y vidrio'],
    ];
    const entradas = Object.entries(SKINS).filter(([, s]) => cat === 'todos' || s.cat === cat);

    return `<section class="aj-panel">
        <div class="aj-panel-cab">
          <div>
            <h2>Temas visuales y salud ocular</h2>
            <p>Temas de baja luz azul y bajo contraste para descansar la vista, además de los clásicos y los de terminal.</p>
          </div>
          ${segmentadoAj('Categoría de temas', 'data-cat-skin', cats, cat)}
        </div>
        <div class="aj-skins-grid">
          ${entradas.map(([k, s]) => `<button type="button" class="aj-skin-card${k === actual ? ' on' : ''}" aria-pressed="${k === actual}" data-skin="${k}" style="--m-lat:${s.m[0]};--m-fon:${s.m[1]};--m-sup:${s.m[2]};--m-ac:${s.m[3]}">
            <div class="aj-skin-mock">
              <div class="aj-skin-lat">
                <div class="aj-skin-dot"><i></i><b></b></div>
                <div class="aj-skin-dot"><i></i><b></b></div>
                <div class="aj-skin-dot"><i></i><b></b></div>
              </div>
              <div class="aj-skin-main">
                <div class="aj-skin-b1"></div>
                <div class="aj-skin-b2"></div>
                <div class="aj-skin-diff"><span></span><span></span></div>
              </div>
            </div>
            <div class="aj-skin-info">
              <div class="aj-skin-info-top"><b>${esc(s.nombre)}</b><span class="aj-skin-tag">${esc(s.etiqueta)}</span></div>
              <small>${esc(s.desc)}</small>
            </div>
          </button>`).join('')}
        </div>
      </section>

      <section class="aj-panel">
        <div class="aj-panel-cab">
          <div>
            <h2>Tipografía, cristal y laboratorio en vivo</h2>
            <p>Ajusta escala, translucidez y ritmo de conversación comprobando el contraste en tiempo real.</p>
          </div>
        </div>
        <div class="aj-grid2">
          <div style="display:flex;flex-direction:column;gap:14px">
            <div class="aj-campo-grupo">
              <div class="aj-rango-cab">
                <label for="aj-rango-escala">Escala del texto</label>
                <output class="aj-rango-valor" id="v-escala" for="aj-rango-escala">${Math.round(escala * 100)} %</output>
              </div>
              <input type="range" class="aj-rango" id="aj-rango-escala" min="0.8" max="1.5" step="0.02" value="${escala}" data-rango="escala" style="--aj-v:${Math.round(((escala - 0.8) / 0.7) * 100)}%" aria-describedby="aj-escala-nota">
              <small class="aj-rango-nota" id="aj-escala-nota">Automática para esta pantalla: ${Math.round(escalaAuto() * 100)} %</small>
              <div class="aj-chips-rapidos" role="group" aria-label="Escalas frecuentes">
                ${[0.9, 1, 1.1, 1.2, 1.35].map((v) => `<button type="button" class="aj-chip-btn${Math.abs(escala - v) < 0.015 ? ' on' : ''}" aria-pressed="${Math.abs(escala - v) < 0.015}" data-escala-rapida="${v}">${Math.round(v * 100)} %</button>`).join('')}
              </div>
            </div>
            <div class="aj-campo-grupo">
              <div class="aj-rango-cab">
                <label for="aj-rango-trans">Translucidez sobre el escritorio</label>
                <output class="aj-rango-valor" id="v-trans" for="aj-rango-trans">${Math.round(trans * 100)} %</output>
              </div>
              <input type="range" class="aj-rango" id="aj-rango-trans" min="0" max="1" step="0.05" value="${trans}" data-rango="translucidez" style="--aj-v:${Math.round(trans * 100)}%">
            </div>
            <div class="aj-campo-grupo">
              <span class="aj-rotulo">Ritmo y razonamiento en vivo</span>
              ${segmentadoAj('Ritmo y razonamiento en vivo', 'data-fluidez', [['compacto', 'Compacto'], ['fluido', 'Fluido'], ['detallado', 'Detallado']], fluidez)}
            </div>
            <div class="aj-campo-grupo">
              <span class="aj-rotulo">Ancho del área de lectura y escritura</span>
              ${segmentadoAj('Ancho del área de lectura y escritura', 'data-ancho-chat', [['normal', 'Estándar'], ['amplio', 'Amplio (recomendado)'], ['completo', 'Ancho total']], anchoChat)}
            </div>
            <div class="aj-campo-grupo">
              <span class="aj-rotulo">Al apilar mensajes mientras el agente responde</span>
              ${segmentadoAj('Al apilar mensajes mientras el agente responde', 'data-modo-cola', [['lote', 'Entrar juntos al terminar', IC.reloj], ['vuelo', 'Inyectar juntos al vuelo (4 s)', IC.rayo]], modoCola === 'vuelo' ? 'vuelo' : 'lote')}
            </div>
          </div>

          <div class="aj-lab">
            <div class="aj-lab-cab"><span>Vista previa del tema activo (${esc(SKINS[actual]?.nombre || actual)})</span><span>Contraste real</span></div>
            <div style="display:flex;align-items:center;gap:7px;font-size:12px">
              ${typeof badgeProv === 'function' ? badgeProv('gemini', 'mini') : ''}
              <b style="color:var(--tenue)">Antigravity</b><span style="color:var(--muy-tenue)">·</span><span style="color:var(--texto)">Carbon</span>
            </div>
            ${fluidez !== 'compacto' ? `<div style="padding-left:10px;border-left:2px solid var(--acento);font-size:12px;color:var(--tenue);font-style:italic">Verificando invariantes del motor y contraste sintáctico del diff…</div>` : ''}
            <div style="font-size:13px;color:var(--texto)">Los bloques de código y parches mantienen legibilidad descansada:</div>
            <div class="aj-lab-diff">
              <div class="r">- const color = \`hsl(\${hashTono(p)} 62% 58%)\`;</div>
              <div class="s">+ const color = elegirColorLibrePara(proyecto, usados);</div>
            </div>
          </div>
        </div>
      </section>

      <section class="aj-panel">
        <div class="aj-panel-cab"><div><h2>Barra lateral y búsqueda</h2></div></div>
        <div class="aj-pm-toggles">
          ${tarjetaToggle('Medidor de cuota en barra lateral', 'Muestra barras compactas de uso por proveedor activo', 'mostrarCuota', pref('mostrarCuota', true))}
          ${tarjetaToggle('Ocultar carpetas temporales', 'Filtra sesiones de pruebas en /tmp y /private/var/folders', 'ocultarTemporales', pref('ocultarTemporales', true))}
          ${tarjetaToggle('Búsqueda semántica local (Ollama)', `Encuentra chats por idea con ${pref('modeloEmbeddings', 'qwen3-embedding:0.6b')} sin salir de tu Mac`, 'busquedaSemantica', pref('busquedaSemantica', true))}
        </div>
      </section>`;
  },

  async notificaciones() {
    const p = notifPref();
    const est = typeof consultarPermisoNotificaciones === 'function'
      ? await consultarPermisoNotificaciones(false)
      : { concedido: false, estado: 'desconocido' };
    const perfil = !p.terminados && !p.sonido ? 'foco' : p.umbralSeg === 0 ? 'todo' : 'equilibrado';
    const umbrales = [[0, 'Siempre (0 s)'], [10, '10 s'], [20, '20 s'], [45, '45 s'], [120, '2 min']];
    const chipPermiso = est?.concedido
      ? `<span class="chip bien">Autorizadas en macOS${est.alertaActiva === false ? ' · Banners desactivados en Ajustes' : ''}</span>`
      : est?.estado === 'denied'
        ? '<span class="chip mal">Bloqueadas en Ajustes del Sistema de macOS</span>'
        : '<span class="chip acento">Listas para autorizar al primer envío</span>';

    return `<section class="aj-panel">
        <div class="aj-panel-cab">
          <div>
            <h2>Perfiles de atención ${chipPermiso}</h2>
            <p>indeev-code usa el Centro de Notificaciones de macOS, agrupa las tareas simultáneas y te lleva al chat al hacer clic en el aviso.</p>
          </div>
          <div class="secreto-fila">
            <button type="button" class="boton" data-accion-aj="abrir-notif-macos">Ajustes de macOS…</button>
          </div>
        </div>
        <div class="aj-prov-opciones" style="margin-bottom:16px">
          ${[
            ['foco', 'Concentración profunda', 'Sólo avisa si un agente se detiene esperando tu permiso o respuesta'],
            ['equilibrado', 'Equilibrado · Recomendado', 'Permisos, errores y turnos largos (>20 s) cuando miras otra cosa'],
            ['todo', 'Tiempo real con sonido', 'Notifica inmediatamente cada turno terminado, permiso o error'],
          ].map(([k, tit, sub]) => `<button type="button" class="aj-prov-op${perfil === k ? ' on' : ''}" aria-pressed="${perfil === k}" data-notif-preset="${k}">
            <div class="aj-prov-op-txt"><b>${esc(tit)}</b><small style="white-space:normal">${esc(sub)}</small></div>
          </button>`).join('')}
        </div>

        <div class="aj-pm-toggles" style="margin-bottom:16px">
          ${tarjetaToggle('Permisos, preguntas y planes', 'Rebota el ícono del Dock cuando un agente espera decisión', 'n:permisos', p.permisos)}
          ${tarjetaToggle('Turnos completados', `Avisa al terminar tareas que superen el umbral (${p.umbralSeg} s)`, 'n:terminados', p.terminados)}
          ${tarjetaToggle('Errores e interrupciones', 'Avisa si una sesión cae o la API devuelve error', 'n:errores', p.errores)}
          ${tarjetaToggle('Sonido nativo macOS (Glass)', 'Acompaña las notificaciones del sistema con audio sutil', 'n:sonido', p.sonido)}
          ${tarjetaToggle('Aviso discreto con la app al frente', 'Muestra tostada interna en vez de banner de macOS cuando tienes foco', 'n:soloSinFoco', p.soloSinFoco)}
        </div>

        <div class="aj-ruta-caja">
          <div class="aj-ruta-info">
            <div class="aj-ruta-txt">
              <b>Umbral mínimo de duración para avisar «Terminó»</b>
              <code>Evita ruido en respuestas rápidas de pocos segundos</code>
            </div>
          </div>
          <div class="aj-chips-rapidos" style="margin:0">
            ${umbrales.map(([seg, et]) => `<button type="button" class="aj-chip-btn${p.umbralSeg === seg ? ' on' : ''}" aria-pressed="${p.umbralSeg === seg}" data-notif-umbral="${seg}">${esc(et)}</button>`).join('')}
          </div>
        </div>

        <div class="secreto-fila" style="margin-top:14px">
          <button type="button" class="boton primario" data-accion-aj="probar-notif">Probar notificación de macOS</button>
          <button type="button" class="boton" data-accion-aj="probar-tostada">Probar aviso interno</button>
        </div>
      </section>`;
  },

  proveedores() {
    const e = E.proveedores || {};
    const hayApi = !!E._hayApiAnthropicCache;
    const agyAj = E._agyAjustesCache || null;
    const gestorCliOk = !!E.gestorCli;
    const est = (p) => (p?.instalado ? `<span class="chip bien">Instalado${p.version ? ' · ' + esc(p.version.split('\n')[0].slice(0, 36)) : ''}</span>` : '<span class="chip mal">No instalado</span>');
    const modo = pref('perfilClaude', 'suscripcion');
    const qClaude = CUOTA.claude;
    const qCodex = CUOTA.codex;
    const necesitaRevalidar = !E.proveedores || !E._ultimoDiagMotor || (Date.now() - (E._tsSaludMotor || 0) > 60e3);
    const panelDoctor = htmlPanelDoctorEntorno(e, hayApi, E._ultimoDiagMotor || null, necesitaRevalidar);

    return panelDoctor + `<section class="aj-panel">
        <div class="aj-panel-cab">
          <div>
            <h2>Proveedores conectados</h2>
            <p title="Claude stream-json, Codex app-server y Antigravity ACP">Cada proveedor se conecta con su herramienta oficial, sin intermediarios.</p>
          </div>
        </div>

        <div class="aj-prov-lista">
          <div class="aj-prov-master">
            <div class="aj-pm-cab">
              ${typeof badgeProv === 'function' ? badgeProv('claude') : ''}
              <div class="aj-pm-tit">
                <h3>Claude Code ${est(e.claude)}</h3>
                <small>Cambia permisos, modelo y esfuerzo sin reiniciar el chat; subagentes en vivo.</small>
              </div>
              <div class="secreto-fila">
                ${segmentadoAj('Cómo se conecta Claude Code', 'data-perfil-claude', [['suscripcion', 'Suscripción'], ['api', 'API key']], modo === 'api' ? 'api' : 'suscripcion')}
                ${e.claude?.instalado ? `<button type="button" class="boton" data-prov-iterm="claude">${esc(nombreTerminalActiva())}</button><button type="button" class="boton" data-barrido-prov="claude">Importar…</button>` : ''}
              </div>
            </div>
            ${modo === 'api' ? `<div class="aj-ruta-caja">
              <div class="aj-ruta-info"><div class="aj-ruta-txt"><b>Credencial ANTHROPIC_API_KEY</b><code>${hayApi ? 'Guardada cifrada en el Llavero de macOS' : 'Sin llave guardada todavía'}</code></div></div>
              <div class="secreto-fila">
                <button type="button" class="boton${hayApi ? '' : ' primario'}" data-secreto="api:anthropic" data-titulo="API key de Anthropic">${hayApi ? 'Reemplazar llave' : 'Guardar API key'}</button>
                ${hayApi ? '<button type="button" class="boton" data-borrar-secreto="api:anthropic" data-nombre="API key de Anthropic">Eliminar…</button>' : ''}
              </div>
            </div>` : ''}
            ${e.claude?.instalado ? `<div class="aj-pm-toggles">${tarjetaToggle('Habilitado en indeev-code', 'Disponible para nuevos chats, hilos híbridos y flujos', 'provClaude', pref('provClaude', true))}</div>` : ''}
            ${qClaude?.ventanas?.length ? `<div class="aj-cuotas-grid">${qClaude.ventanas.map((w) => `<div class="aj-cuota-box">${barra(w.nombre, w, w.nombre)}</div>`).join('')}</div>` : ''}
          </div>

          <div class="aj-prov-master">
            <div class="aj-pm-cab">
              ${typeof badgeProv === 'function' ? badgeProv('codex') : ''}
              <div class="aj-pm-tit">
                <h3>OpenAI Codex ${est(e.codex)}</h3>
                <small>Mensajes al vuelo, sandbox ajustable, revisión de código, compactación e imágenes.</small>
              </div>
              ${e.codex?.instalado ? `<div class="secreto-fila"><button type="button" class="boton" data-prov-iterm="codex">${esc(nombreTerminalActiva())}</button><button type="button" class="boton" data-barrido-prov="codex">Importar…</button></div>` : ''}
            </div>
            ${e.codex?.instalado
              ? `<div class="aj-pm-toggles">${tarjetaToggle('Habilitado en indeev-code', 'Muestra chats, modelos, historial y cuota de Codex', 'provCodex', pref('provCodex', true))}</div>`
                + (qCodex?.ventanas?.length ? `<div class="aj-cuotas-grid">${qCodex.ventanas.map((w) => `<div class="aj-cuota-box">${barra(w.nombre, w, w.nombre)}</div>`).join('')}</div>` : '')
              : '<p class="ayuda" style="margin:0">Instálalo con <code>npm i -g @openai/codex</code> e inicia sesión con <code>codex login</code>.</p>'}
          </div>

          <div class="aj-prov-master">
            ${tarjetaGemini(e, agyAj, E._agyRemCache || null, !(modo === 'api' && !hayApi))}
          </div>
        </div>
      </section>

      ${typeof htmlPanelAcp === 'function' ? htmlPanelAcp() : ''}

      <section class="aj-panel">
        <div class="aj-panel-cab">
          <div>
            <h2>Puente «gestor» · Control de la app desde los agentes</h2>
            <p>Permite que cualquier agente abra vistas previas en el visor lateral, consulte el historial y coordine flujos entre proveedores.</p>
          </div>
          <span class="chip ${gestorCliOk ? 'bien' : ''}" title="~/.local/bin/gestor">${gestorCliOk ? 'Comando gestor instalado' : 'Comando gestor sin instalar'}</span>
        </div>
        <div class="aj-pm-toggles" style="margin-bottom:12px">
          ${tarjetaToggle('Inyectar servidor MCP «gestor» en cada chat', 'Habilita mcp__gestor__ver, historial, estado y flujos automáticamente', 'gestorEnChats', pref('gestorEnChats', true))}
        </div>
        <div class="secreto-fila">
          <button type="button" class="boton primario" data-accion-aj="skill-gestor">${gestorCliOk ? 'Actualizar skill y binario gestor' : 'Instalar skill y comando gestor'}</button>
        </div>
      </section>`;
  },

  async integraciones() {
    const i = integ();
    const tok = async (k) => invoke('secreto_hay', { clave: k }).catch(() => false);
    const [tgh, tgl, fj, secretos, vaultEst] = await Promise.all([
      tok('int:github'), tok('int:gitlab'),
      invoke('forjas_estado', { cwd: null, forzar: false }).catch(() => ({})),
      invoke('secretos_nombres').catch(() => []),
      invoke('vault_operar', { accion: 'estado', nombre: null }).catch(() => ({ disponible: false, total: 0 })),
    ]);
    E.forjas = fj;
    const gh = fj?.github || {}, gl = fj?.gitlab || {};
    const mcps = i.mcp || [];
    const nTeams = mcps.findIndex((m) => m.spec?.nativo === 'teams');
    const teams = mcps[nTeams];
    const otros = mcps.length - (teams ? 1 : 0);
    const nVault = vaultEst?.total ?? (secretos || []).length;

    return `<section class="aj-panel">
        <div class="aj-panel-cab">
          <div>
            <h2>Forjas de código (GitHub y GitLab)</h2>
            <p>Los agentes reciben contexto automático cuando tu forja ya está autenticada para operar PRs, MRs, issues y CI sin pedirte tokens.</p>
          </div>
        </div>
        <div class="aj-grid2">
          <div class="aj-prov-master">
            <div class="aj-pm-cab">
              <span class="aj-nav-ic">${IC.enlace}</span>
              <div class="aj-pm-tit">
                <h3>GitHub ${gh.autenticado ? `<span class="chip bien">@${esc(gh.cuenta || 'conectado')}</span>` : '<span class="chip">Sin sesión</span>'} ${gh.cli ? '<span class="chip">gh CLI</span>' : ''}</h3>
                <small>Integración con gh CLI y Personal Access Token opcional en Keychain.</small>
              </div>
            </div>
            <div class="aj-pm-toggles">
              ${tarjetaToggle('Integración activa', 'Habilita el panel rápido de PRs e issues', 'i:github', i.github?.activa !== false)}
              ${tarjetaToggle('Inyectar en chats', 'Informa sesión activa y exporta GH_TOKEN si hay token', 'i:github.enChats', i.github?.enChats !== false)}
            </div>
            <div class="aj-campo-grupo">
              <label>Endpoint API / GitHub Enterprise</label>
              <input class="campo" data-int="github.url" value="${esc(i.github?.url || 'https://api.github.com')}" placeholder="https://api.github.com">
            </div>
            <div class="secreto-fila">
              ${gh.cli ? `<button type="button" class="boton" data-forja-login="github">Autenticar gh en ${esc(nombreTerminalActiva())}</button>` : ''}
              <button type="button" class="boton" data-secreto="int:github" data-titulo="Personal Access Token de GitHub">${tgh ? 'Reemplazar token' : 'Guardar token'}</button>
              ${tgh ? '<button type="button" class="boton" data-borrar-secreto="int:github" data-nombre="Token de GitHub">Quitar token…</button>' : ''}
              <button type="button" class="boton" data-forja-abrir="github">Abrir panel</button>
            </div>
          </div>

          <div class="aj-prov-master">
            <div class="aj-pm-cab">
              <span class="aj-nav-ic">${IC.enlace}</span>
              <div class="aj-pm-tit">
                <h3>GitLab ${gl.autenticado ? `<span class="chip bien">@${esc(gl.cuenta || 'conectado')}</span>` : '<span class="chip">Sin sesión</span>'} ${gl.cli ? '<span class="chip">glab CLI</span>' : ''}</h3>
                <small>Soporta gitlab.com e instancias self-hosted corporativas.</small>
              </div>
            </div>
            <div class="aj-pm-toggles">
              ${tarjetaToggle('Integración activa', 'Habilita el panel de MRs y pipelines', 'i:gitlab', i.gitlab?.activa !== false)}
              ${tarjetaToggle('Inyectar en chats', 'Informa sesión activa y exporta GITLAB_TOKEN', 'i:gitlab.enChats', i.gitlab?.enChats !== false)}
            </div>
            <div class="aj-campo-grupo">
              <label>URL de instancia GitLab</label>
              <input class="campo" data-int="gitlab.url" value="${esc(i.gitlab?.url || 'https://gitlab.com')}" placeholder="https://gitlab.com">
            </div>
            <div class="secreto-fila">
              ${gl.cli ? `<button type="button" class="boton" data-forja-login="gitlab">Autenticar glab en ${esc(nombreTerminalActiva())}</button>` : ''}
              <button type="button" class="boton" data-secreto="int:gitlab" data-titulo="Personal Access Token de GitLab">${tgl ? 'Reemplazar token' : 'Guardar token'}</button>
              ${tgl ? '<button type="button" class="boton" data-borrar-secreto="int:gitlab" data-nombre="Token de GitLab">Quitar token…</button>' : ''}
              <button type="button" class="boton" data-forja-abrir="gitlab">Abrir panel</button>
            </div>
          </div>
        </div>
      </section>

      <section class="aj-panel">
        <div class="aj-panel-cab">
          <div>
            <h2>Bóveda y mensajería (⌘⇧I)</h2>
            <p>Integraciones propias que nunca muestran un secreto en texto plano dentro del chat.</p>
          </div>
        </div>
        <div class="aj-grid2">
          <div class="aj-prov-master">
            <div class="aj-pm-cab">
              <span class="aj-nav-ic">${IC.llave}</span>
              <div class="aj-pm-tit">
                <h3>Vault Passwords ${vaultEst?.inicializado ? `<span class="chip bien">${nVault} ${nVault === 1 ? 'secreto cifrado' : 'secretos cifrados'}</span>` : '<span class="chip">Por inicializar</span>'}</h3>
                <small title="AES-256 con llave maestra en el Llavero de macOS">Bóveda local cifrada y llavero rápido; al chat sólo llega la ficha, nunca el secreto.</small>
              </div>
            </div>
            <div class="aj-pm-toggles">
              ${tarjetaToggle('Vault Passwords activo en ⌘⇧I', 'Explora fichas, copia directo a pbcopy o captura secretos ocultos', 'i:passwords', i.passwords?.activa !== false)}
              ${tarjetaToggle('Inyectar contexto en chats', 'Informa a los agentes que usen el Vault sin pedir contraseñas en el chat', 'i:passwords.enChats', i.passwords?.enChats !== false)}
              ${tarjetaToggle('Llavero rápido (Keychain directo)', 'Opción rápida adicional en ⌘⇧I', 'i:credenciales', i.credenciales.activa)}
            </div>
            <div class="secreto-fila">
              <button type="button" class="boton primario" data-accion-aj="abrir-vault">Abrir Vault…</button>
              <button type="button" class="boton" data-accion-aj="capturar-vault">${IC.mas} Capturar secreto…</button>
            </div>
          </div>

          <div class="aj-prov-master">
            <div class="aj-pm-cab">
              <span class="aj-nav-ic">${IC.chat}</span>
              <div class="aj-pm-tit"><h3>WhatsApp MCP</h3><small>Lectura y envío con confirmación humana mediante tu bridge MCP local.</small></div>
            </div>
            <div class="aj-pm-toggles">
              ${tarjetaToggle('Activa en ⌘⇧I', 'Panel rápido de mensajes', 'i:whatsapp', i.whatsapp.activa)}
              ${tarjetaToggle('Inyectar en chats nuevos', 'Apágalo si ya lo tienes declarado globalmente', 'i:whatsapp.enChats', i.whatsapp.enChats)}
            </div>
            <div class="aj-campo-grupo"><span class="aj-rotulo" id="aj-wa-rotulo">Servidor MCP vinculado</span><div class="aj-chips-rapidos" role="radiogroup" data-aj-radios="1" aria-labelledby="aj-wa-rotulo" data-wa-mcp="1"><span class="aj-chip-nota" role="status">Detectando servidores…</span></div></div>
            <div class="secreto-fila"><button type="button" class="boton" data-accion-aj="probar-wa">Probar conexión</button></div>
          </div>

          <div class="aj-prov-master">
            <div class="aj-pm-cab">
              <span class="aj-nav-ic">${IC.chat}</span>
              <div class="aj-pm-tit"><h3>Microsoft Teams</h3>
                <small>Chats, canales y búsqueda con @floriscornel/teams-mcp. Requiere Node.js y npx.</small>
              </div>
            </div>
            ${teams ? `
              <div class="secreto-fila">
                <button type="button" class="boton" data-accion-aj="teams-iniciar">Iniciar sesión…</button>
                <button type="button" class="boton" data-abrir-mcp="${nTeams}">Probar herramientas</button>
                <button type="button" class="boton" data-accion-aj="teams-cerrar">Cerrar sesión…</button>
              </div>
              <div class="aj-pm-toggles">
                ${tarjetaToggle('Permitir escritura en Teams', 'Permite enviar, editar y borrar mensajes. Vuelve a iniciar sesión si cambias el permiso.', 'teams:escritura', teams.spec.escritura === true)}
                ${tarjetaToggle('Usar Teams en chats nuevos', 'Sólo en los proyectos que elijas abajo.', 'mcp:' + nTeams, teams.enChats)}
                ${tarjetaToggle('Incluir roles de flujo', 'Requiere Teams activo en chats y respeta el mismo alcance.', 'teams:flujos', teams.enFlujos)}
              </div>
              ${htmlAlcanceMcp(teams, nTeams)}
              <div class="secreto-fila"><button type="button" class="boton" data-quitar-mcp="${nTeams}">Quitar Teams…</button></div>
            ` : mcps.some((m) => m.nombre === 'teams')
              ? '<small>Ya hay un servidor llamado «teams». Quita esa entrada si quieres usar el conector nativo.</small>'
              : '<div class="secreto-fila"><button type="button" class="boton" data-accion-aj="teams-agregar">Agregar Teams a ⌘⇧I</button></div>'}
          </div>
        </div>
      </section>

      <section class="aj-panel">
        <div class="aj-panel-cab">
          <div>
            <h2>Servidores MCP (${otros})</h2>
            <p>Prueba cualquier servidor MCP desde la app o actívalo en los chats de tus proveedores.</p>
          </div>
          <div class="secreto-fila">
            <button type="button" class="boton" data-accion-aj="mcp-detectar">Detectar de Claude / Codex / Antigravity…</button>
            <button type="button" class="boton primario" data-accion-aj="mcp-nuevo">${IC.mas} Agregar servidor MCP</button>
          </div>
        </div>
        <div class="aj-mcp-lista">
          ${otros ? mcps.map((m, n) => {
            if (n === nTeams) return '';
            const tipo = m.spec?.url ? 'HTTP' : 'STDIO';
            const detalle = m.spec?.origen ? `~/.claude.json (${m.spec.origen})` : (m.spec?.url || [m.spec?.command, ...(m.spec?.args || [])].filter(Boolean).join(' '));
            return `<div class="aj-mcp-fila" data-aj-fila="mcp" data-n="${n}">
              <span class="luz${m.enChats ? ' activo' : ''}" title="${m.enChats ? 'Se inyecta en los chats' : 'Sólo disponible desde la app'}"></span>
              <div class="aj-mcp-info">
                <b>${esc(m.nombre)} <span class="chip">${tipo}</span></b>
                <code>${esc(detalle || 'Configurado')}</code>
              </div>
              <label class="aj-mcp-chats">En chats ${interruptor('mcp:' + n, m.enChats, `aria-label="${esc(`Usar ${m.nombre} en los chats`)}"`)}</label>
              <button type="button" class="boton" data-abrir-mcp="${n}">Probar herramientas</button>
              <button type="button" class="icono aj-fila-mas" data-aj-mas="1" aria-haspopup="menu" title="Más acciones" aria-label="${esc(`Más acciones de ${m.nombre}`)}">${IC.puntos}</button>
              ${typeof htmlAlcanceMcp === 'function' ? htmlAlcanceMcp(m, n) : ''}
            </div>`;
          }).join('') : `<div class="aj-vacio">
            <span class="aj-vacio-glifo">${IC.enlace}</span>
            <div class="aj-vacio-txt"><b>Aún no hay servidores MCP</b><small>Trae los que ya usas en Claude, Codex o Antigravity, o agrega uno nuevo.</small></div>
          </div>`}
        </div>
      </section>`;
  },

  async uso() {
    await actualizarCuota(Date.now() - CUOTA.t > 60e3);
    const h = consumoHoy();
    const dias = [];
    let maxTok = 1;
    for (let d = 6; d >= 0; d--) {
      const fecha = new Date(Date.now() - d * 86400e3);
      const clave = 'gc-consumo-' + fecha.toISOString().slice(0, 10);
      let reg = { entrada: 0, salida: 0, turnos: 0, costo: 0 };
      try { reg = JSON.parse(localStorage.getItem(clave)) || reg; } catch (_) {}
      const tot = (reg.entrada || 0) + (reg.salida || 0);
      if (tot > maxTok) maxTok = tot;
      dias.push({
        etiqueta: d === 0 ? 'Hoy' : fecha.toLocaleDateString('es-MX', { weekday: 'short' }),
        hoy: d === 0,
        tot,
        turnos: reg.turnos || 0,
      });
    }

    const tarjetasProv = Object.entries(PROV).filter(([, p]) => p.disponible).map(([k, p]) => {
      const q = CUOTA[k];
      const tsP = CUOTA.ts?.[k] || CUOTA.actualizadoMs || 0;
      const fmtRest = typeof textoReinicioVentana === 'function'
        ? (w) => textoReinicioVentana(w)
        : (w) => (w.reinicia ? `Renueva: ${w.reinicia}` : '');
      return `<div class="aj-prov-master">
        <div class="aj-pm-cab">
          ${typeof badgeProv === 'function' ? badgeProv(k) : ''}
          <div class="aj-pm-tit">
            <h3>${esc(p.nombre)} ${q?.plan ? `<span class="chip acento">${esc(q.plan)}</span>` : ''} ${tsP ? `<span class="chip">${IC.reloj} ${esc(hace(tsP))}</span>` : ''}</h3>
            <small>${q?.creditos ? `Créditos: ${esc(q.creditos)}` : 'Límites que informa el propio proveedor'}</small>
          </div>
        </div>
        ${q?.ventanas?.length
          ? `<div class="aj-cuotas-grid">${q.ventanas.map((w) => {
              const libre = Math.max(0, 100 - Math.min(100, Math.round(w.pct || 0)));
              const txtR = fmtRest(w);
              return `<div class="aj-cuota-box">${barra(w.nombre, w, w.nombre)}<small class="aj-cuota-pie"><span><b>${libre} %</b> restante</span><span>${esc(txtR)}</span></small></div>`;
            }).join('')}</div>`
          : '<small class="ayuda" style="margin:0">Sin datos de cuota reportados en este momento.</small>'}
      </div>`;
    }).join('');

    return `<section class="aj-panel">
        <div class="aj-panel-cab">
          <div>
            <h2>Actividad local y consumo de hoy</h2>
            <p>Métricas medidas directamente en tus sesiones de indeev-code sin consumir cuota adicional al consultar.</p>
          </div>
          <div class="secreto-fila">
            ${PROV.claude.disponible ? '<button type="button" class="boton" data-accion-aj="creditos">Créditos de Claude…</button>' : ''}
            <button type="button" class="boton primario" data-accion-aj="cuota">Actualizar cuotas ahora</button>
          </div>
        </div>

        <div class="aj-grid3" style="margin-bottom:16px">
          <div class="aj-kpi"><span>Turnos completados hoy</span><strong>${h.turnos}</strong><small>En todos los proveedores</small></div>
          <div class="aj-kpi"><span>Tokens procesados hoy</span><strong>${(h.entrada + h.salida).toLocaleString('es-MX')}</strong><small>${(h.entrada || 0).toLocaleString('es-MX')} entrada · ${(h.salida || 0).toLocaleString('es-MX')} salida</small></div>
          <div class="aj-kpi"><span>Equivalente API estimado</span><strong>US$${(h.costo || 0).toFixed(2)}</strong><small>Reportado en turnos con tarifa API</small></div>
        </div>

        <div class="aj-ruta-caja" style="flex-direction:column;align-items:stretch">
          <div class="aj-7dias-cab"><b>Actividad de los últimos 7 días</b><span>Máximo: ${maxTok > 1 ? maxTok.toLocaleString('es-MX') : 0} tokens</span></div>
          <div class="aj-7dias">
            ${dias.map((d) => `<div class="aj-dia${d.hoy ? ' hoy' : ''}" title="${esc(d.etiqueta)}: ${d.turnos} turnos · ${d.tot.toLocaleString('es-MX')} tokens">
              <div class="aj-dia-bar" style="height:${Math.max(6, Math.round((d.tot / maxTok) * 100))}%"></div>
              <small>${esc(d.etiqueta)}</small>
            </div>`).join('')}
          </div>
        </div>
      </section>

      <section class="aj-panel">
        <div class="aj-panel-cab"><div><h2>Ventanas de cuota por proveedor</h2></div></div>
        <div class="aj-prov-lista">${tarjetasProv || '<p class="ayuda">Activa al menos un proveedor para consultar su cuota.</p>'}</div>
      </section>`;
  },

  async actualizaciones() {
    if (typeof OTA !== 'undefined' && !OTA.estado) {
      try { OTA.estado = await invoke('actualizacion_estado'); } catch {}
    }
    return typeof htmlSeccionOta === 'function' ? htmlSeccionOta() : '';
  },
  async acerca() {
    if (typeof OTA !== 'undefined' && !OTA.estado) {
      try { OTA.estado = await invoke('actualizacion_estado'); } catch {}
    }
    const version = (typeof OTA !== 'undefined' && OTA.estado?.versionActual) || '';
    return `<section class="aj-panel aj-acerca">
      <div class="aj-panel-cab"><div><h2>indeev-code</h2><p class="ayuda" style="margin:2px 0 0">Gestor de agentes de IA para macOS</p></div></div>
      <div class="aj-doc-card">
        <div class="aj-doc-top"><b>Versión ${esc(version || 'instalada')}</b></div>
        <small>Las actualizaciones se revisan en la sección Actualizaciones.</small>
      </div>
    </section>
    <section class="aj-panel aj-acerca">
      <div class="aj-panel-cab"><div><h2>${esc(ACERCA_AUTOR.nombre)}</h2><p class="ayuda" style="margin:2px 0 0">${esc(ACERCA_AUTOR.rol)}</p></div></div>
      <p class="aj-acerca-resena">${esc(ACERCA_AUTOR.resena)}</p>
      <div class="ota-acc">
        <button type="button" class="boton" data-aj-url="${esc(ACERCA_AUTOR.linkedin)}">LinkedIn</button>
      </div>
    </section>`;
  },
  atajos() {
    const filtro = (E._filtroAtajos || '').toLowerCase().trim();
    const grupos = gruposAtajosAj();

    const htmlGrupos = grupos.map(([titulo, lista]) => {
      const visibles = filtro
        ? lista.filter(([ks, t, sub]) => `${ks.join('')} ${t} ${sub}`.toLowerCase().includes(filtro))
        : lista;
      if (!visibles.length) return '';
      return `<section class="aj-panel">
        <div class="aj-panel-cab"><h2>${esc(titulo)}</h2></div>
        <div class="aj-atajos-grid">
          ${visibles.map(([ks, tit, sub, acc]) => `<div class="aj-atajo-item">
            <div class="aj-atajo-txt"><b>${esc(tit)}</b><small>${esc(sub)}</small></div>
            <div class="aj-teclas">
              ${ks.map((k) => `<kbd class="aj-kbd">${esc(k)}</kbd>`).join('')}
              ${acc ? `<button type="button" class="boton aj-atajo-probar" data-atajo-probar="${acc}" aria-label="${esc(`Probar: ${tit}`)}">Probar</button>` : ''}
            </div>
          </div>`).join('')}
        </div>
      </section>`;
    }).filter(Boolean).join('');

    return htmlGrupos || `<section class="aj-panel"><div class="aj-vacio"><span class="aj-vacio-glifo">${IC.buscar}</span><div class="aj-vacio-txt"><b>Ningún atajo coincide con «${esc(filtro)}»</b><small>Prueba con otra palabra o borra la búsqueda para verlos todos.</small></div></div></section>`;
  },

  async labdev() {
    if (typeof renderSeccionLabDev === 'function') return renderSeccionLabDev();
    return '<section class="aj-panel"><p class="ayuda" style="margin:0">Módulo Lab Dev no disponible.</p></section>';
  },
  async seguridad() {
    if (typeof pintarAjustesSeguridad === 'function') return pintarAjustesSeguridad();
    return '<section class="aj-panel"><p class="ayuda" style="margin:0">Módulo de seguridad no disponible.</p></section>';
  },
};

const AJ_MONTAR = {
  actualizaciones(c) {
    if (typeof montarSeccionOta === 'function') montarSeccionOta(c);
  },
  labdev(c) {
    if (typeof montarEventosLabDev === 'function') montarEventosLabDev(c);
  },
  seguridad(c) {
    if (typeof montarAjustesSeguridad === 'function') montarAjustesSeguridad(c);
  },
  async proveedores(c) {
    if (typeof montarPanelAcp === 'function') montarPanelAcp(c);
    const mutGen = E._mutProvGen || 0;
    const firmaPrev = JSON.stringify({
      p: E.proveedores || null,
      g: E.cuentaGemini?.google || E.cuentaGemini?.tipo || null,
      api: !!E._hayApiAnthropicCache,
      aj: E._agyAjustesCache || null,
      rem: !!E._agyRemCache?.activo,
      qc: CUOTA.claude?.ventanas || null,
      qx: CUOTA.codex?.ventanas || null,
      qg: CUOTA.gemini?.ventanas || null,
    });
    const esAgy0 = E.cuentaGemini?.harness === 'antigravity';
    const provVencido = !E.proveedores || (Date.now() - (E._tsProveedores || 0) > 90e3);

    const [hayApi, agyAj, diag, agyRem] = await Promise.all([
      invoke('secreto_hay', { clave: 'api:anthropic' }).catch(() => !!E._hayApiAnthropicCache),
      esAgy0 ? invoke('agy_ajustes_leer').catch(() => E._agyAjustesCache || null) : Promise.resolve(E._agyAjustesCache || null),
      invoke('motor_diagnosticar', { ligero: true }).catch(() => null),
      esAgy0 && E.cuentaGemini?.google ? invoke('agy_remoto', { accion: 'status' }).catch(() => E._agyRemCache || null) : Promise.resolve(E._agyRemCache || null),
      provVencido ? detectarProveedores().catch(() => null) : Promise.resolve(null),
    ]);

    if ((E._mutProvGen || 0) !== mutGen) return;

    E._hayApiAnthropicCache = !!hayApi;
    if (agyAj) E._agyAjustesCache = agyAj;
    if (agyRem) E._agyRemCache = agyRem;
    if (diag) {
      E._ultimoDiagMotor = diag;
      E._tsSaludMotor = Date.now();
      if (diag.proveedores) { E.proveedores = diag.proveedores; E._tsProveedores = E._tsProveedores || Date.now(); }
      if (diag.forjas) E.forjas = diag.forjas;
    }
    if (typeof actualizarCuota === 'function' && (!CUOTA.actualizadoMs || Date.now() - CUOTA.actualizadoMs > 120e3)) {
      actualizarCuota(false).catch(() => {});
    }
    if (typeof guardarCacheEstado === 'function') guardarCacheEstado();

    if (!c.isConnected || E._seccionAjustes !== 'proveedores') return;
    if (document.activeElement && c.contains(document.activeElement) && ['INPUT', 'TEXTAREA', 'SELECT'].includes(document.activeElement.tagName)) {
      const slot = c.querySelector('#aj-doctor-slot');
      if (slot && diag) slot.outerHTML = htmlPanelDoctorEntorno(E.proveedores || {}, !!E._hayApiAnthropicCache, diag, false);
      return;
    }

    const firmaNueva = JSON.stringify({
      p: E.proveedores || null,
      g: E.cuentaGemini?.google || E.cuentaGemini?.tipo || null,
      api: !!E._hayApiAnthropicCache,
      aj: E._agyAjustesCache || null,
      rem: !!E._agyRemCache?.activo,
      qc: CUOTA.claude?.ventanas || null,
      qx: CUOTA.codex?.ventanas || null,
      qg: CUOTA.gemini?.ventanas || null,
    });
    if (firmaNueva !== firmaPrev) {
      const vista = $('#vista-ajustes');
      const sc = vista ? vista.scrollTop : 0;
      c.innerHTML = AJ.proveedores();
      if (vista) vista.scrollTop = sc;
    } else {
      const slot = c.querySelector('#aj-doctor-slot');
      if (slot) slot.outerHTML = htmlPanelDoctorEntorno(E.proveedores || {}, !!E._hayApiAnthropicCache, E._ultimoDiagMotor || null, false);
    }
  },
  async integraciones(c) {
    const caja = c.querySelector('[data-wa-mcp]');
    if (!caja) return;
    const detRaw = await invoke('mcp_detectar').catch(() => []);
    if (!caja.isConnected) return;
    const det = Array.isArray(detRaw) ? detRaw : [];
    const mcpWa = integ().whatsapp.mcp || null;
    let actual = mcpWa?.origen || '';
    if (!mcpWa && det.some((m) => /whats/i.test(m.nombre))) {
      actual = det.find((m) => /whats/i.test(m.nombre)).nombre;
      fijarInteg('whatsapp', { mcp: { origen: actual } });
    }
    const propio = !actual && !!mcpWa?.command;
    const marcado = propio ? '__propio' : actual;
    const opciones = [['', 'Sin vincular'], ...det.map((m) => [m.nombre, m.nombre]), ['__propio', propio ? `Comando: ${mcpWa.command}` : 'Comando personalizado…']];
    caja.innerHTML = opciones.map(([v, t]) => {
      const on = v === marcado;
      return `<button type="button" role="radio" aria-checked="${on}" tabindex="${on ? 0 : -1}" class="aj-chip-btn${on ? ' on' : ''}" data-wa-origen="${esc(v)}">${esc(t)}</button>`;
    }).join('');
  },
};

$('#vista-ajustes').addEventListener('click', async (e) => {
  const raizAj = $('#vista-ajustes');
  const t = e.target;

  const dentro = (sel) => {
    const el = t.closest?.(sel);
    return el && raizAj.contains(el) ? el : null;
  };

  const sec = dentro('.aj-nav-btn[data-sec]');
  if (sec) return pintarAjustes(sec.dataset.sec);

  const mas = dentro('[data-aj-mas]');
  if (mas) {
    const r = mas.getBoundingClientRect();
    return menuFilaAj(mas.closest('[data-aj-fila]'), Math.max(8, r.right - 220), r.bottom + 4);
  }

  const wa = dentro('[data-wa-origen]');
  if (wa) {
    const origen = wa.dataset.waOrigen;
    if (origen === '__propio') {
      const r = await dialogo({ titulo: 'Servidor MCP de WhatsApp', texto: 'Comando y argumentos (separados por espacios)', entrada: '', botones: [{ texto: 'Cancelar', valor: null }, { texto: 'Guardar', valor: 1, clase: 'primario' }] });
      if (r.boton && r.texto.trim()) { const [command, ...args] = r.texto.trim().split(/\s+/); fijarInteg('whatsapp', { mcp: { command, args } }); }
      return pintarAjustes('integraciones');
    }
    fijarInteg('whatsapp', { mcp: origen ? { origen } : null });
    return marcarSegmentadoAj(wa);
  }

  const ajUrl = dentro('[data-aj-url]');
  if (ajUrl) return llamar('abrir_url', { url: ajUrl.dataset.ajUrl });

  const catSk = dentro('[data-cat-skin]');
  if (catSk) { E._catSkin = catSk.dataset.catSkin; return pintarAjustes('apariencia'); }

  const sk = dentro('.aj-skins-grid [data-skin]');
  if (sk) { fijarPref('skin', sk.dataset.skin); aplicarSkin(sk.dataset.skin); return pintarAjustes('apariencia'); }

  const escRap = dentro('[data-escala-rapida]');
  if (escRap) {
    fijarPref('escala', +escRap.dataset.escalaRapida);
    aplicarEscala();
    return pintarAjustes('apariencia');
  }

  const flz = dentro('[data-fluidez]');
  if (flz) {
    if (flz.dataset.fluidez === fluidezDe()) return;
    fijarPref('fluidezChat', flz.dataset.fluidez);
    for (const x of E.hilos.values()) repintarFluidez(x);
    return pintarAjustes('apariencia');
  }

  const ach = dentro('[data-ancho-chat]');
  if (ach) {
    fijarPref('anchoChat', ach.dataset.anchoChat);
    if (typeof aplicarEscala === 'function') aplicarEscala();
    return pintarAjustes('apariencia');
  }

  const mc = dentro('[data-modo-cola]');
  if (mc) {
    fijarPref('modoCola', mc.dataset.modoCola);
    for (const x of E.hilos.values()) {
      pintarCola(x);
      reprogramarAutoVuelo(x);
    }
    return pintarAjustes('apariencia');
  }

  const pvCard = dentro('[data-pref-prov-card]');
  if (pvCard && !pvCard.disabled) {
    fijarPref('proveedor', pvCard.dataset.prefProvCard);
    if (typeof actualizarInsigniaNuevoChat === 'function') actualizarInsigniaNuevoChat();
    tostada(`Proveedor para chats nuevos: ${PROV[pvCard.dataset.prefProvCard]?.nombre}`, 2200);
    return pintarAjustes('perfil');
  }

  const fc = dentro('[data-fijar-carpeta]');
  if (fc) {
    fijarPref('carpetaInicio', fc.dataset.fijarCarpeta);
    tostada(`Carpeta predeterminada: ${corta(fc.dataset.fijarCarpeta)}`, 2200);
    return pintarAjustes('perfil');
  }

  const np = dentro('[data-notif-preset]');
  if (np) {
    const modo = np.dataset.notifPreset;
    const base = notifPref();
    const nuevo = modo === 'foco'
      ? { ...base, permisos: true, terminados: false, errores: true, sonido: false }
      : modo === 'todo'
        ? { ...base, permisos: true, terminados: true, errores: true, sonido: true, umbralSeg: 0 }
        : { ...base, permisos: true, terminados: true, errores: true, sonido: true, soloSinFoco: true, umbralSeg: 20 };
    fijarPref('notificaciones', nuevo);
    return pintarAjustes('notificaciones');
  }

  const nu = dentro('[data-notif-umbral]');
  if (nu) {
    fijarPref('notificaciones', { ...notifPref(), umbralSeg: +nu.dataset.notifUmbral });
    return pintarAjustes('notificaciones');
  }

  const ft = dentro('[data-fijar-terminal]');
  if (ft) {
    fijarPref('terminalPreferida', ft.dataset.fijarTerminal);
    tostada(`Terminal predeterminada: ${nombreTerminalActiva()}`);
    return pintarAjustes('perfil');
  }
  const pit = dentro('[data-prov-iterm]');
  if (pit) {
    const nom = await llamar('abrir_iterm', { cwd: pref('carpetaInicio', '') || E.home, id: null, archivo: null, proveedor: pit.dataset.provIterm }).catch(() => null);
    return nom && tostada(`Abierto en ${nom}`);
  }

  const ap = dentro('[data-atajo-probar]');
  if (ap) {
    const acc = ap.dataset.atajoProbar;
    if (acc === 'nuevo') return $('#nuevo').click();
    if (acc === 'buscar') { $('#buscar').focus(); return $('#buscar').select(); }
    if (acc === 'lateral') return alternarLateral();
    if (acc === 'explorador') return irExplorador(X.sel || null);
    if (acc === 'dividir') return alternarDivision(false);
    if (acc === 'integraciones') return menuIntegraciones(e);
    if (acc === 'atencion') return typeof irSiguienteAtencion === 'function' ? irSiguienteAtencion() : null;
    if (acc === 'labdev') return typeof alternarModoDevAtajo === 'function' ? alternarModoDevAtajo() : null;
    if (acc === 'diff') {
      const cwdGit = (typeof hiloActual === 'function' && hiloActual()?.cwd) || X?.sel || (pref('carpetaInicio', '') || '').replace(/^~/, E.home);
      return cwdGit && typeof abrirDiffGit === 'function' ? abrirDiffGit(cwdGit, typeof hiloActual === 'function' ? hiloActual() : null) : tostada('Abre un proyecto o chat Git primero');
    }
  }

  const pc = dentro('[data-perfil-claude]');
  if (pc) { fijarPref('perfilClaude', pc.dataset.perfilClaude); return pintarAjustes('proveedores'); }

  const cardAlt = dentro('.aj-toggle-card');
  const alt = dentro('[data-alternar]') || cardAlt?.querySelector('[data-alternar]:not(:disabled)');
  if (alt) {
    const k = alt.dataset.alternar, on = !alt.classList.contains('on');
    alt.classList.toggle('on', on);
    alt.setAttribute('aria-checked', String(on));
    if (k.startsWith('n:')) fijarPref('notificaciones', { ...pref('notificaciones', {}), [k.slice(2)]: on });
    else if (k.startsWith('devf:')) {
      const nombre = k.slice(5);
      if (typeof esFlagNucleo === 'function' && esFlagNucleo(nombre)) {
        const confirmacion = fijarFlagsNucleo({ [nombre]: on });
        tostada(`${FLAGS_NUCLEO.find(([f]) => f === nombre)[1]}: ${on ? 'activado' : 'desactivado'}`, 1600);
        await confirmacion;
        return pintarAjustes('labdev');
      }
      const baseFlags = typeof obtenerDevFlags === 'function' ? obtenerDevFlags() : {};
      fijarPref('devFlags', { ...baseFlags, [nombre]: on });
      tostada(`Experimento ${nombre}: ${on ? 'activado' : 'desactivado'}`, 1600);
    }
    else if (k === 'modoDev') {
      fijarPref('modoDev', on);
      tostada(on ? 'Modo desarrollador activado: ya puedes abrir Lab Dev' : 'Modo desarrollador desactivado', 2200);
      return pintarAjustes(on ? 'labdev' : 'perfil');
    }
    else if (k.startsWith('i:')) { const [a, b] = k.slice(2).split('.'); fijarInteg(a, { [b || 'activa']: on }); }
    else if (k.startsWith('teams:')) {
      const n = integ().mcp.findIndex((m) => m.spec?.nativo === 'teams');
      if (n < 0) return pintarAjustes('integraciones');
      if (k === 'teams:escritura') {
        fijarAlcanceMcp(n, { spec: { nativo: 'teams', escritura: on } });
        tostada('Vuelve a iniciar sesión en Teams y reconecta los chats abiertos para aplicar el cambio.', 6000);
      } else fijarAlcanceMcp(n, { enFlujos: on });
    }
    else if (k.startsWith('mcp:')) { const l = [...(integ().mcp || [])]; l[+k.slice(4)].enChats = on; fijarPref('integraciones', { ...integ(), mcp: l }); }
    else if (k.startsWith('agy:')) {
      E._mutProvGen = (E._mutProvGen || 0) + 1;
      E._agyAjustesCache = { ...(E._agyAjustesCache || {}), [k.slice(4)]: on };
      if (typeof guardarCacheEstado === 'function') guardarCacheEstado();
      await invoke('agy_ajustes_guardar', { campos: { [k.slice(4)]: on } })
        .then((res) => {
          if (res && typeof res === 'object') E._agyAjustesCache = res;
          if (typeof guardarCacheEstado === 'function') guardarCacheEstado();
          tostada('Guardado en los ajustes de Antigravity', 2200);
        })
        .catch((err) => {
          E._agyAjustesCache = { ...(E._agyAjustesCache || {}), [k.slice(4)]: !on };
          alt.classList.toggle('on', !on);
          alt.setAttribute('aria-checked', String(!on));
          avisoErrorAj('No se pudo guardar el ajuste de Antigravity', err, 'Se dejó como estaba. Comprueba que Antigravity está instalado e inténtalo de nuevo.');
        });
    } else {
      if (k === 'provClaude' || k === 'provCodex' || k === 'provGemini') E._mutProvGen = (E._mutProvGen || 0) + 1;
      fijarPref(k, on);
      if (k === 'mostrarCuota') pintarCuota();
      if (k === 'ocultarTemporales') recargarChats();
      if (k === 'provClaude') {
        await detectarProveedores(); recargarChats(); pintarCuota();
        if (on && typeof barridoAlIntegrarProveedor === 'function') barridoAlIntegrarProveedor('claude');
        pintarAjustes('proveedores');
      }
      if (k === 'provCodex') {
        await detectarProveedores(); codexCache.t = 0; recargarChats(); pintarCuota();
        if (on && typeof barridoAlIntegrarProveedor === 'function') barridoAlIntegrarProveedor('codex');
        pintarAjustes('proveedores');
      }
      if (k === 'provGemini') {
        await detectarProveedores(); for (const x of E.hilos.values()) pintarProveedor(x); pintarCuota();
        if (on && typeof barridoAlIntegrarProveedor === 'function') barridoAlIntegrarProveedor('gemini');
        pintarAjustes('proveedores');
      }
    }
    return;
  }

  const bp = dentro('[data-barrido-prov]');
  if (bp) return barridoAlIntegrarProveedor(bp.dataset.barridoProv, { silenciosoSiVacio: false });

  const ar = dentro('[data-agy-remoto]');
  if (ar) {
    ar.disabled = true;
    E._mutProvGen = (E._mutProvGen || 0) + 1;
    const acc = ar.dataset.agyRemoto;
    await invoke('agy_remoto', { accion: acc })
      .then((r) => {
        E._agyRemCache = r && typeof r === 'object' ? r : { activo: acc === 'start' };
        if (typeof guardarCacheEstado === 'function') guardarCacheEstado();
        tostada(r?.detalle || (acc === 'start' ? 'Remote Control iniciado' : 'Remote Control detenido'), 4000);
      })
      .catch((err) => avisoErrorAj(acc === 'start' ? 'No se pudo iniciar Remote Control' : 'No se pudo detener Remote Control', err, 'Comprueba tu sesión de Google en Antigravity e inténtalo de nuevo.'));
    return pintarAjustes('proveedores');
  }

  const fl = dentro('[data-forja-login]');
  if (fl) {
    const fj = fl.dataset.forjaLogin;
    const host = integ()[fj]?.url || null;
    await invoke('forja_login_terminal', { forja: fj, host, terminal: idTerminalActiva() }).then((nom) => tostada(`Completa la autenticación en ${nom || nombreTerminalActiva()} y vuelve a esta pestaña`)).catch((err) => avisoErrorAj(`No se pudo abrir ${nombreTerminalActiva()} para autenticar`, err, 'Elige otra terminal en Perfil y espacio o ejecuta el inicio de sesión a mano.'));
    return;
  }
  const fa = dentro('[data-forja-abrir]');
  if (fa) return abrirForja(fa.dataset.forjaAbrir);

  if (dentro('[data-gemini-verificar]')) { await verificarAntigravity(); return pintarAjustes('proveedores'); }
  const ga = dentro('[data-gemini-actualizar]');
  if (ga) {
    ga.disabled = true; ga.textContent = 'Actualizando…';
    await refrescarAntigravity();
    const n = (E.geminiModelos || []).length;
    tostada(n ? `Antigravity actualizado · ${n} modelos disponibles` : 'Antigravity actualizado', 3500);
    return pintarAjustes('proveedores');
  }
  const ge = dentro('[data-gemini-entrar]');
  if (ge) {
    ge.disabled = true; ge.textContent = 'Esperando a Google…';
    tostada('Se abrió Google en tu navegador: inicia sesión con la cuenta de tu suscripción', 6000);
    if (E.cuentaGemini?.harness === 'antigravity') {
      await entrarAntigravity(); ge.disabled = false;
      if (E.cuentaGemini?.google && typeof barridoAlIntegrarProveedor === 'function') barridoAlIntegrarProveedor('gemini');
      return pintarAjustes('proveedores');
    }
    try {
      const r = await invoke('gemini_entrar_google');
      if (r?.pendiente) {
        tostada(`Termina el inicio de sesión en ${nombreTerminalActiva()}`, 8000);
        for (let i = 0; i < 200; i++) {
          await new Promise((ok) => setTimeout(ok, 3000));
          const c = await invoke('gemini_cuenta').catch(() => null);
          if (c?.google) break;
        }
      }
      await detectarProveedores();
      for (const x of E.hilos.values()) pintarProveedor(x);
      tostada(E.cuentaGemini?.google ? `${PROV.gemini.nombre} conectado` : 'Aún no hay sesión de Google', 4000);
      if (E.cuentaGemini?.google && typeof barridoAlIntegrarProveedor === 'function') barridoAlIntegrarProveedor('gemini');
    } catch (err) { avisoErrorAj('No se pudo iniciar sesión con Google', err, 'Pulsa «Entrar con Google» otra vez o inicia sesión desde la terminal.'); }
    return pintarAjustes('proveedores');
  }

  const s = dentro('[data-secreto]');
  if (s) {
    const r = await dialogo({ titulo: s.dataset.titulo, texto: 'Se guarda cifrado en el Llavero de macOS. Nunca se muestra en texto plano.', entrada: '', secreto: true, botones: [{ texto: 'Cancelar', valor: null }, { texto: 'Guardar en el Llavero', valor: 1, clase: 'primario' }] });
    if (r.boton && r.texto.trim()) {
      E._mutProvGen = (E._mutProvGen || 0) + 1;
      await invoke('secreto_guardar', { clave: s.dataset.secreto, valor: r.texto.trim() }).then(() => {
        if (s.dataset.secreto === 'api:anthropic') {
          E._hayApiAnthropicCache = true;
          if (typeof guardarCacheEstado === 'function') guardarCacheEstado();
        }
        tostada('Guardado en el Llavero');
      }).catch((x) => avisoErrorAj('No se pudo guardar en el Llavero', x, 'Desbloquea el Llavero de macOS e inténtalo de nuevo.'));
      if (s.dataset.secreto === 'int:github' || s.dataset.secreto === 'int:gitlab') await invoke('forjas_estado', { cwd: null, forzar: true }).catch(() => {});
      if (s.dataset.secreto === 'api:anthropic' && typeof barridoAlIntegrarProveedor === 'function') barridoAlIntegrarProveedor('claude');
    }
    return pintarAjustes();
  }
  const bs = dentro('[data-borrar-secreto]');
  if (bs) {
    if (await borrarSecretoAj(bs.dataset.borrarSecreto, bs.dataset.nombre || '')) return pintarAjustes();
    return;
  }

  const am = dentro('[data-abrir-mcp]');
  if (am) { const m = integ().mcp[+am.dataset.abrirMcp]; return abrirMcp(m.nombre, m.spec); }
  const qm = dentro('[data-quitar-mcp]');
  if (qm) return quitarMcpAj(+qm.dataset.quitarMcp);

  if (dentro('[data-pmac-aj-modal]')) {
    if (typeof abrirModalPaquetePermisosMac === 'function') {
      await abrirModalPaquetePermisosMac({ motivo: 'ajustes', alCerrar: () => pintarAjustes('perfil') });
    }
    return;
  }
  if (dentro('[data-pmac-aj-todos]')) {
    if (typeof solicitarPaqueteCompletoPermisosMac === 'function') {
      await solicitarPaqueteCompletoPermisosMac();
      pintarAjustes('perfil');
    }
    return;
  }
  const pmacUno = dentro('[data-pmac-uno]');
  if (pmacUno) {
    if (typeof consultarPaquetePermisosMac === 'function') {
      await consultarPaquetePermisosMac({ solicitar: true, solo: pmacUno.dataset.pmacUno });
      pintarAjustes('perfil');
    }
    return;
  }
  const pmacAj = dentro('[data-pmac-ajustes]');
  if (pmacAj) {
    if (typeof abrirAjustesPermisoMac === 'function') await abrirAjustesPermisoMac(pmacAj.dataset.pmacAjustes);
    return;
  }

  const a = dentro('[data-accion-aj]')?.dataset.accionAj;
  if (!a) return;
  if (a === 'reintentar-seccion') return pintarAjustes();
  if (a === 'elegir-carpeta-inicio') {
    const r = await llamar('elegir_carpeta');
    if (r) { fijarPref('carpetaInicio', r); tostada(`Carpeta predeterminada: ${corta(r)}`); pintarAjustes('perfil'); }
  }
  if (a === 'revelar-carpeta-inicio') {
    const r = (pref('carpetaInicio', '') || E.home).replace(/^~/, E.home);
    llamar('revelar', { ruta: r });
  }
  if (a === 'reset-carpeta-inicio') {
    fijarPref('carpetaInicio', '');
    pintarAjustes('perfil');
  }
  if (a === 'sincronizar-skills') {
    const r = await invoke('skills_sincronizar', { cwd: null }).catch((err) => ({ err }));
    if (r?.err) return avisoErrorAj('No se pudieron sincronizar las skills', r.err, 'Inténtalo de nuevo en unos segundos.');
    SK.lista = [];
    tostada(`Skills sincronizadas · ${r?.creadas || 0} nuevas, ${r?.actualizadas || 0} actualizadas`, 3500);
  }
  if (a === 'reasignar-colores') {
    const previa = { ...pref('coloresProyecto', {}) };
    const aplicar = (colores) => {
      fijarPref('coloresProyecto', colores);
      if (typeof sincronizarColoresProyectos === 'function') sincronizarColoresProyectos();
      pintarLateral(); pintarTiras();
      for (const x of E.hilos.values()) pintarCabeceraHilo(x);
      if (E._seccionAjustes === 'perfil' && E.vista?.tipo === 'ajustes') pintarAjustes('perfil');
    };
    aplicar({});
    const n = E._mapaColoresProy?.size || 0;
    tostada(`Colores recalculados en ${n} ${n === 1 ? 'proyecto' : 'proyectos'}`, 7000, { texto: 'Deshacer', fn: () => aplicar(previa) });
  }
  if (a === 'revelar-soporte') {
    llamar('revelar', { ruta: `${E.home}/Library/Application Support/indeev-code` });
  }
  if (a === 'probar-tostada') tostada('Así lucen los avisos discretos cuando indeev-code está al frente', 3200);
  if (a === 'abrir-notif-macos') {
    await invoke('notificaciones_abrir_ajustes').catch((err) => avisoErrorAj('No se pudieron abrir los Ajustes de macOS', err, 'Ábrelos a mano en Ajustes del Sistema › Notificaciones.'));
    return;
  }
  if (a === 'probar-notif') {
    try {
      const ok = await permisoNotificar();
      if (!ok) {
        tostada('Activa las notificaciones de indeev-code en Ajustes del Sistema › Notificaciones', 6000);
        await invoke('notificaciones_abrir_ajustes').catch(() => {});
        return pintarAjustes('notificaciones');
      }
      const res = await enviarNotificacionMac({
        titulo: 'indeev-code',
        subtitulo: 'Notificación nativa activa',
        cuerpo: 'Los avisos de turnos completados, permisos y errores llegarán aquí. Haz clic para volver al chat.',
        sonido: notifPref().sonido ? 'Glass' : null,
      });
      tostada(res?.alertaEnSistema === false
        ? 'Enviada al Centro de Notificaciones (activa el estilo «Tiras/Banners» en Ajustes de macOS para verla flotando)'
        : 'Notificación enviada a macOS', 3600);
      return pintarAjustes('notificaciones');
    } catch (err) {
      avisoErrorAj('No se pudo enviar la notificación de prueba', err, 'Revisa el permiso en Ajustes del Sistema › Notificaciones.', { texto: 'Abrir ajustes', fn: () => invoke('notificaciones_abrir_ajustes') });
      return pintarAjustes('notificaciones');
    }
  }
  if (a === 'creditos') abrirCreditos();
  if (a === 'diagnosticar-entorno') {
    const slot = $('#aj-doctor-slot');
    if (slot) slot.outerHTML = htmlPanelDoctorEntorno(E.proveedores || {}, !!E._hayApiAnthropicCache, E._ultimoDiagMotor, true);
    const [diag] = await Promise.all([
      invoke('motor_diagnosticar', { ligero: false }).catch(() => null),
      detectarProveedores().catch(() => null),
    ]);
    if (diag) {
      E._ultimoDiagMotor = diag;
      E._tsSaludMotor = Date.now();
      if (diag.proveedores) E.proveedores = diag.proveedores;
      if (diag.forjas) E.forjas = diag.forjas;
      if (typeof guardarCacheEstado === 'function') guardarCacheEstado();
    }
    tostada(diag ? 'Diagnóstico del entorno completado' : 'El núcleo no respondió al diagnóstico. Inténtalo de nuevo.', diag ? 2200 : 5000);
    return pintarAjustes('proveedores');
  }
  if (a === 'reiniciar-codex') {
    try {
      const r = await invoke('codex_reiniciar');
      void refrescarModelosCodex({ motorReiniciado: true });
      tostada(`Motor de Codex reiniciado (${r?.latenciaMs ?? 0} ms)`, 3400);
    } catch (err) {
      avisoErrorAj('No se pudo reiniciar el motor de Codex', err, 'Comprueba que Codex está instalado y con sesión iniciada.');
    }
    return pintarAjustes('proveedores');
  }
  if (a === 'skill-gestor') {
    try {
      const h = await invoke('instalar_skill_gestor', { proveedores: ['claude', 'codex', 'gemini'] });
      E.gestorCli = true;
      tostada(`Puente gestor actualizado en ${Math.max(1, h.length - 1)} proveedores`, 4000);
      pintarAjustes('proveedores');
    } catch (err) { avisoErrorAj('No se pudo instalar el puente gestor', err, 'Comprueba que puedes escribir en ~/.local/bin e inténtalo de nuevo.'); }
  }
  if (a === 'cuota') { CUOTA.tGemini = 0; await actualizarCuota(true); pintarAjustes('uso'); }
  if (a === 'abrir-bienvenida') return abrirBienvenida();
  if (a === 'exportar-respaldo') return exportarRespaldoIndeev();
  if (a === 'restaurar-respaldo') {
    const ok = await abrirSelectorRecuperarIndeev();
    if (ok) pintarAjustes('perfil');
    return;
  }
  if (a === 'abrir-vault') return abrirVaultPasswords();
  if (a === 'capturar-vault') {
    await capturarSecreto({ titulo: 'Capturar secreto en Vault Passwords' });
    return pintarAjustes('integraciones');
  }
  if (a === 'probar-wa') abrirWhatsApp();
  if (a === 'teams-agregar') {
    if (agregarTeams()) tostada('Teams agregado a ⌘⇧I. Inicia sesión para conectarlo.', 4500);
    return pintarAjustes('integraciones');
  }
  if (a === 'teams-iniciar' || a === 'teams-cerrar') {
    const teams = integ().mcp.find((m) => m.spec?.nativo === 'teams');
    if (!teams) return;
    const cerrar = a === 'teams-cerrar';
    if (cerrar && (await dialogo({
      titulo: '¿Cerrar la sesión de Teams?',
      texto: 'Se borrará la sesión local del conector. Reconecta los chats abiertos para que dejen de usarla.',
      botones: [{ texto: 'Cancelar', valor: null }, { texto: 'Cerrar sesión', valor: 'si', clase: 'peligro' }],
    })).boton !== 'si') return;
    const boton = dentro('[data-accion-aj]');
    boton.disabled = true;
    try {
      const terminal = await invoke('teams_sesion_terminal', { cerrar, escritura: teams.spec.escritura === true, terminal: idTerminalActiva() });
      tostada(cerrar ? `Comprueba el cierre en ${terminal}.` : `Completa el acceso a Microsoft en ${terminal}. Luego prueba auth_status.`, 6000);
    } catch (err) { avisoErrorAj('No se pudo abrir la sesión de Teams', err, 'Comprueba Node.js, npx y la terminal elegida.'); }
    finally { boton.disabled = false; }
    return;
  }
  if (a === 'mcp-detectar') {
    const det = await invoke('mcp_detectar_todos').catch(() => []);
    const ya = new Set((integ().mcp || []).map((m) => m.nombre));
    const libres = det.filter((m) => !ya.has(m.nombre) && (m.command || m.url));
    if (!libres.length) return tostada('Todos los servidores MCP detectados ya están integrados');
    abrirMenu(Math.max(12, e.clientX - 180), e.clientY + 8, libres.map((m) => ({
      texto: `${m.nombre} · ${PROV[m.proveedor]?.nombre || m.proveedor}`,
      icono: 'skills',
      accion: () => {
        const spec = m.proveedor === 'claude' ? { origen: m.nombre } : (m.url ? { url: m.url } : { command: m.command, args: m.args || [] });
        const alta = entradaMcpNueva({ nombre: m.nombre, spec });
        fijarPref('integraciones', { ...integ(), mcp: [...(integ().mcp || []), alta] });
        tostada(avisoAltaMcp(alta), 5000);
        pintarAjustes('integraciones');
      },
    })));
  }
  if (a === 'mcp-nuevo') {
    const r = await dialogo({ titulo: 'Agregar servidor MCP', texto: 'Formato:  nombre · comando y argumentos (o URL https://…)\nEjemplo:  postgres · npx -y @modelcontextprotocol/server-postgres', entrada: '', botones: [{ texto: 'Cancelar', valor: null }, { texto: 'Agregar servidor', valor: 1, clase: 'primario' }] });
    const m = r.boton && r.texto.match(/^\s*([\w.-]+)\s*·\s*(.+)$/);
    if (!m) return r.boton && tostada('Usa el formato: nombre · comando argumentos');
    if (integ().mcp.some((s) => s.nombre === m[1] && s.spec?.nativo === 'teams')) return tostada('Elige otro nombre. «teams» ya identifica el conector nativo.');
    const rhs = m[2].trim();
    const spec = /^https?:\/\//i.test(rhs) ? { url: rhs } : (() => { const [command, ...args] = rhs.split(/\s+/); return { command, args }; })();
    const alta = entradaMcpNueva({ nombre: m[1], spec });
    fijarPref('integraciones', { ...integ(), mcp: [...(integ().mcp || []), alta] });
    tostada(avisoAltaMcp(alta), 5000);
    pintarAjustes('integraciones');
  }
});

$('#vista-ajustes').addEventListener('change', (e) => {
  const t = e.target;
  if (t.dataset.perfil) {
    fijarPref('perfil', { ...pref('perfil', {}), [t.dataset.perfil]: t.value.trim() });
    tostada('Perfil actualizado', 1600);
    return;
  }
  if (t.dataset.int) { const [a, b] = t.dataset.int.split('.'); fijarInteg(a, { [b]: t.value.trim() }); tostada('Guardado', 1400); }
});

$('#vista-ajustes').addEventListener('input', (e) => {
  const t = e.target;
  if (t.id === 'aj-buscar') {
    const q = t.value;
    E._filtroAjustes = q;
    const ql = q.toLowerCase().trim();
    if (!ql) {
      if (E._filtroAtajos) { E._filtroAtajos = ''; if (E._seccionAjustes === 'atajos') { E._focoBuscarAj = true; pintarAjustes('atajos'); } }
      return;
    }
    if (E._seccionAjustes === 'atajos') {
      E._filtroAtajos = ql;
      E._focoBuscarAj = true;
      pintarAjustes('atajos');
      return;
    }
    const mejor = MAPA_BUSQUEDA_AJ.find(([sec, kws]) => sec !== E._seccionAjustes && kws.includes(ql))
      || MAPA_BUSQUEDA_AJ.find(([, kws]) => kws.split(' ').some((w) => w.startsWith(ql)));
    if (mejor && mejor[0] !== E._seccionAjustes) {
      if (mejor[0] === 'atajos') E._filtroAtajos = ql;
      E._focoBuscarAj = true;
      pintarAjustes(mejor[0]);
    }
    return;
  }
  if (t.dataset.perfil) {
    const p = { ...pref('perfil', {}), [t.dataset.perfil]: t.value.trim() };
    fijarPref('perfil', p);
    const av = $('#aj-avatar-vivo'), nv = $('#aj-nombre-vivo'), rv = $('#aj-rol-vivo');
    if (av) av.textContent = (p.nombre || 'IC').trim().split(/\s+/).map((x) => x[0]).join('').slice(0, 2).toUpperCase() || 'IC';
    if (nv) nv.textContent = p.nombre || 'Tu espacio en indeev-code';
    if (rv) rv.textContent = p.rol || 'Preferencias locales en este Mac · Nada sale de él';
    return;
  }
  const r = t.dataset.rango;
  if (r === 'escala') {
    fijarPref('escala', +t.value);
    const ve = $('#v-escala'); if (ve) ve.textContent = `${Math.round(t.value * 100)} %`;
    t.style.setProperty('--aj-v', `${Math.round(((t.value - 0.8) / 0.7) * 100)}%`);
    clearTimeout(E._tEsc); E._tEsc = setTimeout(aplicarEscala, 100);
  }
  if (r === 'translucidez') {
    fijarPref('translucidez', +t.value);
    const vt = $('#v-trans'); if (vt) vt.textContent = `${Math.round(t.value * 100)} %`;
    t.style.setProperty('--aj-v', `${Math.round(t.value * 100)}%`);
    aplicarTranslucidez();
  }
});

$('#vista-ajustes').addEventListener('contextmenu', (e) => {
  const fila = e.target.closest?.('[data-aj-fila]');
  if (!fila || e.target.closest('input, textarea')) return;
  e.preventDefault();
  const z = typeof zoomActual === 'function' ? zoomActual() : 1;
  menuFilaAj(fila, e.clientX / z, e.clientY / z);
});

$('#vista-ajustes').addEventListener('keydown', (e) => {
  if (!['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown', 'Home', 'End'].includes(e.key)) return;
  if (e.defaultPrevented || e.metaKey || e.ctrlKey || e.altKey) return;
  const actual = e.target.closest?.('[role="radio"]');
  const grupo = actual?.closest('[role="radiogroup"][data-aj-radios]');
  if (!grupo) return;
  const lista = [...grupo.querySelectorAll('[role="radio"]:not(:disabled)')];
  const i = lista.indexOf(actual);
  if (i < 0 || lista.length < 2) return;
  const sig = e.key === 'Home' ? lista[0]
    : e.key === 'End' ? lista[lista.length - 1]
    : lista[(i + (e.key === 'ArrowLeft' || e.key === 'ArrowUp' ? -1 : 1) + lista.length) % lista.length];
  e.preventDefault();
  sig.focus();
  sig.click();
});
