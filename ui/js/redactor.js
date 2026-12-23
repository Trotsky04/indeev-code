/* Redactor de cada panel. */

const hiloActual = () => {
  if (E.vista.tipo === 'hilos' && E.activo != null) {
    const base = E.hilos.get(E.activo);
    return (typeof hiloActivoEnTab === 'function' && base ? hiloActivoEnTab(base) : base) || null;
  }
  if (E.vista.tipo === 'flujos' && typeof hiloEnVisorFlujo === 'function') return hiloEnVisorFlujo();
  return null;
};

function ajustarTexto(x) {
  if (!x?.ui) return;
  const t = x.ui.texto;

  if (!t.offsetParent) { t.style.height = ''; return; }
  const caja = x.ui.caja;
  const prevCajaH = caja ? caja.offsetHeight : 0;
  const prevH = t.offsetHeight;

  if (caja && prevCajaH > 0) caja.style.minHeight = `${prevCajaH}px`;
  t.style.height = 'auto';
  const minH = 28;
  const maxH = 240;
  const scrollH = t.scrollHeight;
  const nuevoH = Math.min(maxH, Math.max(scrollH, minH));
  t.style.height = `${nuevoH}px`;
  t.classList.toggle('largo', scrollH > maxH);
  if (caja) caja.style.minHeight = '';
  x.ui.enviar.disabled = !ocupado(x) && !t.value.trim() && !x.adjuntos.length;
  const nuevaCajaH = caja ? caja.offsetHeight : nuevoH;

  if (x.pegado && x.ui.mensajes && (nuevaCajaH !== prevCajaH || nuevoH !== prevH)) {
    x.scrollProgramado = performance.now() + 120;
    x.ui.mensajes.scrollTop = x.ui.mensajes.scrollHeight;
  }
}

const MODELOS = {
  claude: [['', 'Auto'], ['claude-fable-5-2', 'Claude Fable 5.2'], ['claude-opus-5-6', 'Claude Opus 5.6'], ['claude-sonnet-5-6', 'Claude Sonnet 5.6'], ['claude-haiku-5-5', 'Claude Haiku 5.5']],
  codex: [['', 'Auto']],
  gemini: [['', 'Auto · Gemini'], ['gemini-3.1-pro-preview', 'Gemini 3.1 Pro (preview)'], ['gemini-3-flash-preview', 'Gemini 3 Flash (preview)'], ['gemini-2.5-pro', 'Gemini 2.5 Pro'], ['gemini-2.5-flash', 'Gemini 2.5 Flash']],
};

const ALIAS_CLAUDE = { fable: 'claude-fable-5-2', opus: 'claude-opus-5-6', sonnet: 'claude-sonnet-5-6', haiku: 'claude-haiku-5-5' };

function aliasClaude(alias) {
  const fam = String(alias || '').toLowerCase();
  if (!Object.hasOwn(ALIAS_CLAUDE, fam)) return null;
  const cat = typeof E !== 'undefined' && Array.isArray(E.claudeModelos) ? E.claudeModelos : [];
  return cat.find((m) => m.alias === fam)?.id || ALIAS_CLAUDE[fam];
}

function nombreModeloClaude(id) {
  if (!id || String(id).startsWith('<')) return '';
  const limpio = String(aliasClaude(id) || id).replace(/\[[^\]]*\]/g, '').trim();
  const cap = (s) => s[0].toUpperCase() + s.slice(1).toLowerCase();
  let m = limpio.match(/(fable|opus|sonnet|haiku)[\s-]+(\d+)(?:[.-](\d+))?/i);
  if (m) {
    const fam = cap(m[1]), may = m[2], men = m[3];
    return men && men.length <= 2 ? `${fam} ${may}.${men}` : `${fam} ${may}`;
  }
  m = limpio.match(/claude[\s-]+(\d+)[.-](\d+)[\s-]+(fable|opus|sonnet|haiku)/i);
  if (m) return `${cap(m[3])} ${m[1]}.${m[2]}`;
  return limpio;
}

function etiquetaAuto(x) {
  if (String(x.proveedor).startsWith('acp:')) return `Auto · ${PROV[x.proveedor]?.nombre || x.proveedor.slice(4)}`;
  if (x.proveedor === 'codex') { const d = (E.codexModelos || []).find((m) => m.isDefault); return d?.displayName ? `Auto · ${d.displayName}` : 'Auto · Codex'; }
  if (x.proveedor === 'gemini') {
    if (E.cuentaGemini?.harness === 'antigravity') {
      const defId = E.geminiDefault || E.geminiModelos?.[0]?.id;
      const defNom = (E.geminiModelos || []).find((m) => m.id === defId)?.nombre || defId;
      return defNom ? `Auto · ${defNom}` : 'Auto · Antigravity';
    }
    return 'Auto · Gemini';
  }
  const n = nombreModeloClaude(E.claudeAjustes?.model || (!x.modelo && x.modeloReal));
  return n ? `Auto · ${n}` : 'Auto · Claude';
}
function catalogoModelosCompositor(x) {
  const auto = [{ id: '', nombre: etiquetaAuto(x) }];
  if (x.proveedor === 'claude' && E.claudeModelos?.length) {
    return [...auto, ...E.claudeModelos.filter((m) => !m.legado), ...E.claudeModelos.filter((m) => m.legado)];
  }
  const lista = MODELOS[x.proveedor] || (esProvAcp(x.proveedor) ? [] : MODELOS.claude);
  return [...auto, ...lista.filter(([id]) => id).map(([id, nombre]) => ({ id, nombre }))];
}

const cambiosModeloAcpRedactor = new WeakMap();
const opcionesModeloAcpPintadas = new WeakMap();

function pintarModelosAcp(x) {
  const selector = x.ui.modelo;
  const motor = sesionModeloAcp(x);
  const editable = !x.esSalaHost && !x.esSalaInvitado && !x._forzarSinBypassHttp;
  const modelos = editable ? modelosAcpAnunciados(motor) : [];
  const actual = motor && (Object.hasOwn(motor.compatibilidadAcp, 'modeloActual')
    ? motor.compatibilidadAcp.modeloActual : x.modeloReal);
  const enCurso = mismoMotorModeloAcp(cambiosModeloAcpRedactor.get(x)?.motor, motor);
  const anunciado = modelos.includes(actual);
  const etiqueta = actual || etiquetaAuto(x);
  const anterior = opcionesModeloAcpPintadas.get(selector);
  if (!selector.dataset.acp || anterior?.motor !== motor || anterior?.etiqueta !== etiqueta || anterior?.editable !== editable) {
    selector.innerHTML = (anunciado ? '' : `<option value="" disabled>${esc(etiqueta)}</option>`)
      + modelos.map((m) => `<option value="${esc(m)}">${esc(m)}</option>`).join('');
    opcionesModeloAcpPintadas.set(selector, { motor, etiqueta, editable });
  }
  if (!selector.dataset.acp) selector.dataset.acp = '1';
  const valor = anunciado ? actual : '';
  const desactivado = enCurso || modelos.length === 0;
  const titulo = enCurso ? 'Solicitando cambio de modelo…'
    : modelos.length ? 'Modelos anunciados por esta sesión'
    : motor?.compatibilidadAcp.cambioModelo === false ? 'Esta sesión ACP no admite el cambio de modelo'
    : 'Cambio de modelo sin confirmar para esta sesión';
  if (selector.value !== valor) selector.value = valor;
  if (selector.disabled !== desactivado) selector.disabled = desactivado;
  if (selector.title !== titulo) selector.title = titulo;
}

async function cambiarModeloAcpRedactor(x, modelo) {
  let cambio;
  try {
    if (x.esSalaHost || x.esSalaInvitado || x._forzarSinBypassHttp) return;
    const motor = sesionModeloAcp(x);
    if (!modelosAcpAnunciados(motor).includes(modelo)) {
      if (!modelo || /^(auto|default|predeterminado)$/i.test(modelo)) {
        if (x.estado === 'inactivo') x.modelo = '';
        else tostada('ACP usa Auto al abrir una sesión.', 4000);
      } else {
        tostada('El modelo solicitado no fue anunciado por esta sesión ACP.', 4000);
      }
      return;
    }
    if (mismoMotorModeloAcp(cambiosModeloAcpRedactor.get(x)?.motor, motor)) return;
    const proveedor = x.proveedor;
    const vinculo = vinculoAlojado(motor.hiloId);
    cambio = { motor };
    cambiosModeloAcpRedactor.set(x, cambio);
    pintarModelosAcp(x);
    if (vinculo) await exigirModeloAcp(x, { proveedor, modelo }, { modelo });
    if (!mismoMotorModeloAcp(motor, sesionModeloAcp(x))) return;
    const admitido = await aplicarConfigEnVivo(x, { modelo });
    if (admitido && vinculo && mismoMotorModeloAcp(motor, sesionModeloAcp(x))) {
      tostada('Cambio de modelo ACP solicitado.', 2800);
    }
  } catch (e) {
    tostada(motivoErrorAcp(e), 5000);
  } finally {
    if (cambio && cambiosModeloAcpRedactor.get(x) === cambio) cambiosModeloAcpRedactor.delete(x);
    if (x.ui?.modelo && esProvAcp(x.proveedor)) pintarModelosAcp(x);
  }
}

function pintarModelos(x) {
  if (esProvAcp(x.proveedor)) {
    pintarModelosAcp(x);
    return;
  }
  if (x.ui.modelo.dataset.acp) {
    delete x.ui.modelo.dataset.acp;
    x.ui.modelo.disabled = false;
    x.ui.modelo.title = '';
  }

  const aliasVisible = x.proveedor === 'claude' ? aliasClaude(x.modelo) : null;
  const aliasConfirmado = Array.isArray(E.claudeModelos) && E.claudeModelos.some((m) => m.alias);
  if (aliasVisible && aliasConfirmado) x.modelo = aliasVisible;
  const valor = aliasVisible && !aliasConfirmado ? aliasVisible : x.modelo;
  const modelos = catalogoModelosCompositor(x);
  const opt = (m) => `<option value="${esc(m.id)}">${esc(m.nombre)}</option>`;
  const legados = modelos.filter((m) => m.legado);
  const existe = modelos.some((m) => m.id === valor);
  const anterior = x.proveedor === 'codex' && x.modelo && !existe;
  x.ui.modelo.innerHTML = modelos.filter((m) => !m.legado).map(opt).join('')
    + (legados.length ? `<optgroup label="Modelos anteriores">${legados.map(opt).join('')}</optgroup>` : '')
    + (anterior ? `<option value="${esc(x.modelo)}" disabled>${esc(x.modelo)} · fuera del catálogo</option>` : '');
  x.ui.modelo.value = existe || anterior ? valor : '';
}

const MAX_LADO = 2000, MAX_B64 = 3_600_000;
const EXT_IMAGEN = /\.(png|jpe?g|gif|webp|heic|avif|bmp)$/i;

function prepararImagen(mime, datos, conservarOriginal = false) {
  return new Promise((ok) => {
    const img = new Image();
    img.onload = () => {
      const lado = Math.max(img.naturalWidth, img.naturalHeight);
      const tiposApi = ['image/png', 'image/jpeg', 'image/gif', 'image/webp'];
      if (tiposApi.includes(mime) && (conservarOriginal || (lado <= MAX_LADO && datos.length <= MAX_B64))) return ok({ mime, datos });
      const f = Math.min(1, MAX_LADO / lado);
      const c = document.createElement('canvas');
      c.width = Math.round(img.naturalWidth * f); c.height = Math.round(img.naturalHeight * f);
      c.getContext('2d').drawImage(img, 0, 0, c.width, c.height);
      let q = 0.9, url = c.toDataURL('image/jpeg', q);
      while (url.length > MAX_B64 && q > 0.4) { q -= 0.1; url = c.toDataURL('image/jpeg', q); }
      ok({ mime: 'image/jpeg', datos: url.split(',')[1] });
    };
    img.onerror = () => ok(null);
    img.src = `data:${mime};base64,${datos}`;
  });
}

function siguienteEtiqueta(x, base) {
  const n = x.adjuntos.reduce((m, a) => {
    const k = (a.etiqueta || '').match(new RegExp(`^${base} (\\d+)$`));
    return k ? Math.max(m, +k[1]) : m;
  }, 0);
  return `${base} ${n + 1}`;
}

async function adjuntar(x, mime, datos, nombre, { ruta = null } = {}) {
  const paraMotor = !ruta && !x.esSalaHost && !x.esSalaInvitado
    && (['codex', 'claude', 'gemini'].includes(x.proveedor) || String(x.proveedor).startsWith('acp:'));
  const i = await prepararImagen(mime, datos, paraMotor);
  if (!i) return tostada(`No pude leer la imagen ${nombre || ''}`);
  const etiqueta = siguienteEtiqueta(x, 'Imagen');
  x.adjuntos.push({ ...i, nombre, tipo: 'imagen', etiqueta, ...(ruta ? { ruta, soloVista: true } : {}) });
  insertarEnTexto(x, `[${etiqueta}]` + (ruta ? ` ${mencion(relativa(x, ruta))}` : ' '));
  pintarAdjuntos(x); ajustarTexto(x); guardarBorrador(x);
}

function adjuntarArchivo(x, ruta, nombre) {
  const etiqueta = siguienteEtiqueta(x, 'Archivo');
  x.adjuntos.push({ tipo: 'archivo', nombre: nombre || ruta.split('/').pop(), ruta, etiqueta });
  insertarEnTexto(x, `[${etiqueta}] ${mencion(relativa(x, ruta))}`);
  pintarAdjuntos(x); ajustarTexto(x); guardarBorrador(x);
}

function imagenesParaMotor(adjs) {
  return (adjs || []).filter((a) => a.datos && !a.soloVista).map(({ mime, datos }) => ({ mime, datos }));
}

function imagenesParaVista(adjs) {
  return (adjs || []).filter((a) => a.datos).map(({ mime, datos }) => ({ mime, datos }));
}
function quitarAdjunto(x, i) {
  const [a] = x.adjuntos.splice(i, 1);
  if (a?.etiqueta) {
    const ta = x.ui.texto, token = `[${a.etiqueta}]`;
    const conRuta = a.ruta ? `${token} ${mencion(relativa(x, a.ruta))}` : null;
    if (conRuta && ta.value.includes(conRuta)) ta.value = ta.value.replace(conRuta, '');
    else ta.value = ta.value.replace(`${token} `, '').replace(token, '');
  }
  if (a) guardarBorrador(x);
  pintarAdjuntos(x); ajustarTexto(x);
}
function pintarAdjuntos(x) {
  const c = x.ui.adjuntos;
  c.classList.toggle('oculto', !x.adjuntos.length);
  c.innerHTML = x.adjuntos.map((a, i) => {
    const titulo = esc([a.etiqueta, a.nombre, a.ruta].filter(Boolean).join(' · '));
    const vista = a.tipo === 'archivo'
      ? `<div class="adjunto-archivo" title="${titulo}">${IC.archivo}<span>${esc(a.nombre || '')}</span></div>`
      : `<img class="miniatura" src="${urlImagen(a)}" title="${titulo}" alt="">`;
    const chip = a.etiqueta ? `<span class="adjunto-etiqueta">${esc(a.etiqueta)}</span>` : '';
    return `<div class="adjunto">${vista}${chip}<button type="button" data-quitar="${i}" aria-label="Quitar ${esc(a.etiqueta || a.nombre || `adjunto ${i + 1}`)}" title="Quitar">×</button></div>`;
  }).join('');
}

const PEGADO_MIN_CARACTERES = 1000, PEGADO_MIN_LINEAS = 15;
const RE_PEGADO = /\[Texto pegado #(\d+)[^\]\n]*\]/g;
function esPegadoGrande(t) {
  return !!t && (t.length > PEGADO_MIN_CARACTERES || t.split('\n').length >= PEGADO_MIN_LINEAS);
}
function etiquetaPegado(n, t) {
  const lineas = t.split('\n').length, fmt = (v) => v.toLocaleString('es-MX');
  return `[Texto pegado #${n} · ${fmt(lineas)} línea${lineas === 1 ? '' : 's'} · ${fmt(t.length)} caracteres]`;
}
function compactarPegado(x, t) {
  const p = (x.pegados ||= {});
  const n = Math.max(0, ...Object.keys(p).map(Number)) + 1;
  p[n] = t;
  insertarEnTexto(x, etiquetaPegado(n, t));
  guardarPegados(x);
  guardarBorrador(x);
}
function expandirPegados(x, t) {
  if (!t || !x?.pegados) return t;
  return String(t).replace(RE_PEGADO, (m, n) => (x.pegados[n] ?? m));
}

function guardarPegados(x) {
  if (typeof claveBorrador !== 'function') return;
  const clave = claveBorrador(x), todos = { ...pref('pegados', {}) };
  const usados = {};
  for (const [, n] of (x.ui?.texto?.value || '').matchAll(RE_PEGADO)) if (x.pegados?.[n] != null) usados[n] = x.pegados[n];
  if (!clave || (!Object.hasOwn(todos, clave) && !Object.keys(usados).length)) return;
  if (Object.keys(usados).length) todos[clave] = usados; else delete todos[clave];
  fijarPref('pegados', todos);
}
function restaurarPegados(x) {
  if (typeof claveBorrador !== 'function') return;
  const guardados = pref('pegados', {})[claveBorrador(x)];
  if (guardados) x.pegados = { ...guardados, ...(x.pegados || {}) };
}

function insertarEnTexto(x, t) {
  const ta = x.ui.texto;
  const ini = ta.selectionStart, fin = ta.selectionEnd;
  const antes = ta.value.slice(0, ini);
  const sep = antes && !/\s$/.test(antes) ? ' ' : '';
  ta.value = antes + sep + t + ta.value.slice(fin);
  ta.selectionStart = ta.selectionEnd = ini + sep.length + t.length;
  ajustarTexto(x); ta.focus();
}
const relativa = (x, p) => (p.startsWith(x.cwd + '/') ? p.slice(x.cwd.length + 1) : p);
const mencion = (r) => '@' + (/\s/.test(r) ? `"${r}"` : r) + ' ';

async function recibirRutas(x, rutas) {
  const preparados = await invoke('adjuntos_preparar', { rutas }).catch(() =>
    rutas.map((r) => ({ ruta: r, original: r, nombre: r.split('/').pop(), efimera: false, imagen: EXT_IMAGEN.test(r), carpeta: false })));
  for (const p of preparados) {
    if (p.carpeta) { insertarEnTexto(x, mencion(relativa(x, p.ruta))); continue; }
    if (p.imagen) {
      try {
        const v = await invoke('leer_archivo', { ruta: p.original });
        if (v.tipo === 'imagen' && v.datos) { await adjuntar(x, v.mime, v.datos, v.nombre, { ruta: p.efimera ? null : p.ruta }); continue; }
      } catch (_) {  }
    }
    adjuntarArchivo(x, p.ruta, p.nombre);
  }
}

const COMANDOS_BASE = [
  { name: 'flujo', description: 'Despertar y consultar a un flujo experto reutilizable desde este chat', argumentHint: '@<flujo> <pregunta>' },
  { name: 'compact', description: 'Resume la conversación para liberar contexto' },
  { name: 'context', description: 'Cuánto contexto lleva usado este chat' },
  { name: 'usage', description: 'Uso de tu plan y qué lo está consumiendo' },
  { name: 'usage-credits', description: 'Activar o configurar créditos de uso' },
  { name: 'model', description: 'Cambiar el modelo de este chat', argumentHint: '<modelo>' },
  { name: 'effort', description: 'Cambiar el esfuerzo de razonamiento', argumentHint: '<low|medium|high|xhigh|max|auto>' },
  { name: 'fast', description: 'Modo rápido (Opus 5.5)', argumentHint: '[on|off]' },
];
E.comandos = new Map(COMANDOS_BASE.map((c) => [c.name, c]));
try { for (const c of JSON.parse(localStorage.getItem('gc-comandos') || '[]')) E.comandos.set(c.name, { ...E.comandos.get(c.name), ...c }); } catch (_) {}
function registrarComandos(lista) {
  for (const c of lista || []) {
    if (!c?.name) continue;
    const previo = E.comandos.get(c.name);
    E.comandos.set(c.name, { name: c.name, description: c.description || previo?.description || '', argumentHint: c.argumentHint || previo?.argumentHint });
  }
  localStorage.setItem('gc-comandos', JSON.stringify([...E.comandos.values()]));
}

function cerrarSugerencias(x) {
  if (!x) return;
  x.pedidoSug = (x.pedidoSug || 0) + 1;
  x.sug = null;
  x.ui.sugerencias.classList.add('oculto');
}
function pintarSugerencias(x) {
  const S = x.sug, c = x.ui.sugerencias;
  if (!S || !S.items.length) return cerrarSugerencias(x);
  c.classList.remove('oculto');
  c.innerHTML = S.items.map((it, i) => {
    if (S.tipo === '@') {
      return `<div class="sug${i === S.sel ? ' on' : ''}" data-i="${i}"><span class="k">${esc(it.relativa)}${it.carpeta ? '<span class="dir">/</span>' : ''}</span></div>`;
    }
    if (S.tipo === 'flujo' || S.tipo === '@flujo') {
      if (it.vacio) {
        return `<div class="sug${i === S.sel ? ' on' : ''}" data-i="${i}"><span class="k sug-fl-k">${IC.flujo}<span>Ir a Flujos…</span></span><span class="d">${esc(it.description)}</span></div>`;
      }
      const prefijo = S.tipo === '@flujo' ? `@flujo:${it.slug}` : `/flujo @${it.slug}`;
      return `<div class="sug sug-flujo${i === S.sel ? ' on' : ''}" data-i="${i}"><span class="k sug-fl-k">${IC.flujo}<span>${esc(prefijo)}</span></span><span class="d"><b>${esc(it.nombre)}</b> · ${it.roles} rol${it.roles === 1 ? '' : 'es'} (${esc(it.proyecto)})${it.description ? ` — ${esc(it.description)}` : ''}</span></div>`;
    }
    return `<div class="sug${i === S.sel ? ' on' : ''}" data-i="${i}"><span class="k">/${esc(it.name)}${it.argumentHint ? ` <span class="dir">${esc(it.argumentHint)}</span>` : ''}</span><span class="d">${esc(it.description || '')}</span></div>`;
  }).join('');
  c.querySelector('.on')?.scrollIntoView({ block: 'nearest' });
}
async function revisarSugerencias(x) {
  const pedido = (x.pedidoSug = (x.pedidoSug || 0) + 1);
  const ta = x.ui.texto;
  const antes = ta.value.slice(0, ta.selectionStart);
  let m;
  if ((m = antes.match(/^\/flujos?(?:\s+@?([^\s@]*))$/i)) || /^\/flujos$/i.test(antes)) {
    const filtro = (m && m[1]) ? m[1] : '';
    const lista = typeof flujosReutilizables === 'function' ? flujosReutilizables(filtro, true) : [];
    const items = lista.length
      ? lista.slice(0, 25).map((f) => ({
          slug: typeof slugDeFlujo === 'function' ? slugDeFlujo(f) : f.id,
          nombre: f.nombre,
          roles: (f.nodos || []).length,
          proyecto: nombreCarpeta(f.cwd || ''),
          description: f.descripcion || '',
        }))
      : (!filtro ? [{ vacio: true, description: 'Aún no hay flujos expertos configurados; haz clic para crear uno.' }] : []);
    x.sug = { tipo: 'flujo', items, sel: 0, desde: 0 };
    return pintarSugerencias(x);
  }
  if ((m = antes.match(/(^|\s)@flujos?:([^\s@]*)$/i))) {
    const filtro = m[2] || '';
    const desde = m.index + m[1].length;
    const lista = typeof flujosReutilizables === 'function' ? flujosReutilizables(filtro, true) : [];
    const items = lista.length
      ? lista.slice(0, 25).map((f) => ({
          slug: typeof slugDeFlujo === 'function' ? slugDeFlujo(f) : f.id,
          nombre: f.nombre,
          roles: (f.nodos || []).length,
          proyecto: nombreCarpeta(f.cwd || ''),
          description: f.descripcion || '',
        }))
      : (!filtro ? [{ vacio: true, description: 'Aún no hay flujos expertos configurados; haz clic para crear uno.' }] : []);
    x.sug = { tipo: '@flujo', items, sel: 0, desde };
    return pintarSugerencias(x);
  }
  if ((m = antes.match(/^\/([\w:.-]*)$/))) {
    const q = m[1].toLowerCase();
    const items = provDe(x).comandos()
      .filter((c) => c.name.toLowerCase().includes(q))
      .sort((a, b) => (b.name.toLowerCase().startsWith(q) - a.name.toLowerCase().startsWith(q)) || a.name.localeCompare(b.name))
      .slice(0, 40);
    x.sug = { tipo: '/', items, sel: 0, desde: 0 };
    return pintarSugerencias(x);
  }
  if ((m = antes.match(/(^|\s)@([^\s@]*)$/))) {
    const desde = antes.length - m[2].length - 1;
    const items = await invoke('listar_archivos', { cwd: x.cwd, consulta: m[2] }).catch(() => []);
    if (pedido !== x.pedidoSug) return;
    x.sug = { tipo: '@', items, sel: 0, desde };
    return pintarSugerencias(x);
  }
  cerrarSugerencias(x);
}
function elegirSugerencia(x, i) {
  const S = x.sug, it = S?.items[i], ta = x.ui.texto;
  if (!it) return;
  if ((S.tipo === 'flujo' || S.tipo === '@flujo') && it.vacio) {
    cerrarSugerencias(x);
    if (typeof irA === 'function') irA('flujos');
    return;
  }
  const fin = ta.selectionStart;
  if (S.tipo === '/' && it.name === 'flujo') {
    ta.value = '/flujo ' + ta.value.slice(fin);
    ta.selectionStart = ta.selectionEnd = 7;
    ajustarTexto(x);
    ta.focus();
    return revisarSugerencias(x);
  }
  const nuevo = S.tipo === '@'
    ? mencion(it.relativa + (it.carpeta ? '/' : ''))
    : S.tipo === 'flujo'
      ? `/flujo @${it.slug} `
      : S.tipo === '@flujo'
        ? `@flujo:${it.slug} `
        : `/${it.name} `;
  ta.value = ta.value.slice(0, S.desde) + nuevo + ta.value.slice(fin);
  ta.selectionStart = ta.selectionEnd = S.desde + nuevo.length;
  cerrarSugerencias(x); ajustarTexto(x); ta.focus();
}

function pintarBannerSinPreguntar(x) {
  const franja = x?.ui?.raiz?.querySelector('.banner-modo');
  if (!franja) return;
  const mostrar = x.modo === MODO_SIN_PREGUNTAR && !autonomiaTotal() && !(x.esNodoFlujo || x.flujo);
  franja.classList.toggle('oculto', !mostrar);
  if (!mostrar) return;
  const texto = franja.querySelector('.bm-txt');
  if (texto && franja.dataset.nivel !== 'efimero') {
    franja.dataset.nivel = 'efimero';
    texto.innerHTML = '<b>Modo Sin preguntar activo</b> · Sesión efímera (se restablece al cerrar indeev-code)';
  }
}

function volverASupervisado(x) {
  if (!x) return;
  const eraTotal = autonomiaTotal();
  fijarModoPorPersona(x, 'default');
  fijarModoGlobal('default');

  if (eraTotal) aplicarNivelControlDelegado('supervisado');
  if (x.ui?.modo) x.ui.modo.value = 'default';
  if (typeof aplicarConfigEnVivo === 'function') aplicarConfigEnVivo(x, { modo: 'default' });
  pintarEstado(x);
  x.ui?.texto?.focus();
  tostada('Modo Supervisado restablecido: el agente vuelve a pedir permiso', 2600);
}

function conectarRedactor(x) {
  const u = x.ui;
  pintarProveedor(x);
  u.modo.value = x.modo;
  u.raiz.querySelector('.bm-volver')?.addEventListener('click', () => volverASupervisado(x));
  pintarBannerSinPreguntar(x);

  u.proveedor.addEventListener('change', () => cambiarProveedor(x, u.proveedor.value).catch(() => pintarProveedor(x)));
  u.enviar.innerHTML = IC.enviar;
  u.adjuntos.addEventListener('click', (e) => {
    const q = e.target.closest('[data-quitar]');
    if (q) quitarAdjunto(x, +q.dataset.quitar);
  });
  u.sugerencias.addEventListener('mousedown', (e) => {
    const s = e.target.closest('.sug');
    if (s) { e.preventDefault(); elegirSugerencia(x, +s.dataset.i); }
  });
  let t = 0;
  u.texto.addEventListener('input', () => {
    guardarBorrador(x);
    u.enviar.disabled = !ocupado(x) && !u.texto.value.trim() && !x.adjuntos.length;
    if (x._rafAltura == null) {
      x._rafAltura = requestAnimationFrame(() => {
        x._rafAltura = null;
        if (x.ui === u && u.texto.isConnected) ajustarTexto(x);
      });
    }
    if (ocupado(x)) {
      pintarBotonEnviar(x);
      if (typeof reprogramarAutoVuelo === 'function') reprogramarAutoVuelo(x);
    }
    clearTimeout(t); t = setTimeout(() => revisarSugerencias(x), 90);
  });
  u.texto.addEventListener('blur', () => setTimeout(() => cerrarSugerencias(x), 150));
  u.texto.addEventListener('focus', () => { if (E.activo !== x.id) { E.activo = x.id; marcarFoco(); pintarTiras(); } });
  u.texto.addEventListener('paste', (e) => pegar(x, e));
  u.texto.addEventListener('keydown', (e) => teclaRedactor(x, e));
  u.enviar.addEventListener('click', () => {
    if (u.enviar.classList.contains('parar')) return interrumpir(x);
    return enviar(x, { desdeRedactor: true });
  });
  u.rapido.addEventListener('click', () => {
    const vs = velocidadesDe(x), i = vs.findIndex(([v]) => v === velocidadDe(x));
    if (vs.length < 2) return;
    const [v, t] = vs[(i + 1) % vs.length];
    if (x.proveedor === 'claude') {
      x.rapido = v === 'fast';
      if (typeof aplicarConfigEnVivo === 'function') aplicarConfigEnVivo(x, { rapido: x.rapido });
    } else {
      x.velocidad = v;
    }
    pintarEstado(x);
    tostada(`${nombreProv(x)}: ${t}${x.proveedor === 'claude' && x.estado !== 'inactivo' ? ' (activo al instante)' : ' · desde tu siguiente mensaje'}.`, 3000);
  });
  u.sesion?.addEventListener('click', (e) => {
    e.stopPropagation();
    if (typeof alternarPopoverSesion === 'function') alternarPopoverSesion(x);
  });
  for (const [k, el] of [['modelo', u.modelo], ['esfuerzo', u.esfuerzo], ['modo', u.modo]]) {
    el.addEventListener('change', () => {
      if (k === 'modelo' && esProvAcp(x.proveedor)) return cambiarModeloAcpRedactor(x, el.value);
      if (k === 'modo') fijarModoPorPersona(x, el.value);
      else x[k] = el.value;

      if (k === 'modo') fijarModoGlobal(el.value);
      else { fijarPref(`${k}:${x.proveedor}`, el.value); ((x.ajustesProv ||= {})[x.proveedor] ||= {})[k] = el.value; }
      if (k === 'modelo') {
        pintarProveedor(x);
        pintarTiras();
        if (typeof actualizarAutoresHilo === 'function') actualizarAutoresHilo(x);
      }
      if (typeof aplicarConfigEnVivo === 'function') aplicarConfigEnVivo(x, { [k]: x[k] });
      pintarEstado(x);
    });
  }
}

async function pegar(x, e) {
  const dt = e.clipboardData;
  const hayArchivos = [...(dt?.items || [])].some((i) => i.kind === 'file') || [...(dt?.types || [])].includes('Files');
  if (!hayArchivos) {
    const t = dt?.getData('text/plain') || '';

    if (!x.esSalaInvitado && esPegadoGrande(t)) { e.preventDefault(); compactarPegado(x, t); }
    return;
  }
  e.preventDefault();

  const pp = (await invoke('portapapeles').catch(() => null)) || { rutas: [], png: null };
  if (pp.rutas.length) return recibirRutas(x, pp.rutas);
  if (pp.png) return adjuntar(x, 'image/png', pp.png, 'Imagen pegada');

  for (const it of dt.items) {
    const f = it.kind === 'file' && it.getAsFile();
    if (!f) continue;
    const b64 = await new Promise((ok) => {
      const r = new FileReader();
      r.onload = () => ok(String(r.result).split(',')[1]);
      r.onerror = r.onabort = () => ok(null);
      r.readAsDataURL(f);
    });
    if (!b64) { tostada(`No pude leer ${f.name || 'el archivo'}`, 4000); continue; }
    if (f.type.startsWith('image/')) { await adjuntar(x, f.type, b64, f.name); continue; }
    try {
      const ruta = await invoke('adjunto_guardar', { nombre: f.name || 'archivo', datos: b64 });
      adjuntarArchivo(x, ruta, f.name);
    } catch (err) { tostada(String(err?.message || err), 4000); }
  }
}

function teclaRedactor(x, e) {
  if (typeof atajoDictado === 'function' && atajoDictado(x, e)) return;
  const ta = e.target, S = x.sug;
  if (S) {
    if (e.key === 'ArrowDown') { e.preventDefault(); S.sel = (S.sel + 1) % S.items.length; return pintarSugerencias(x); }
    if (e.key === 'ArrowUp') { e.preventDefault(); S.sel = (S.sel - 1 + S.items.length) % S.items.length; return pintarSugerencias(x); }
    if (e.key === 'Enter' || e.key === 'Tab') { e.preventDefault(); return elegirSugerencia(x, S.sel); }
    if (e.key === 'Escape') { e.preventDefault(); return cerrarSugerencias(x); }
  }

  const alInicio = ta.selectionStart === 0 && ta.selectionEnd === 0;
  if (e.key === 'ArrowUp' && !e.shiftKey && (alInicio || !ta.value.trim()) && x.posHist < 0 && x.cola?.some((m) => m.modo === 'local' || m.modo === 'daemon')) {
    e.preventDefault();
    if (typeof sacarUltimoDeColaParaEditar === 'function') sacarUltimoDeColaParaEditar(x);
    return;
  }
  if ((e.key === 'ArrowUp' || e.key === 'ArrowDown') && !e.shiftKey && x.historial.length) {
    if ((e.key === 'ArrowUp' && (alInicio || !ta.value)) || (x.posHist >= 0 && e.key === 'ArrowDown')) {
      e.preventDefault();
      if (e.key === 'ArrowUp') x.posHist = x.posHist < 0 ? x.historial.length - 1 : Math.max(0, x.posHist - 1);
      else x.posHist = x.posHist + 1 >= x.historial.length ? -1 : x.posHist + 1;
      ta.value = x.posHist < 0 ? '' : x.historial[x.posHist];
      ta.selectionStart = ta.selectionEnd = 0;
      return ajustarTexto(x);
    }
  }
  if (e.key === 'Escape' && ocupado(x)) { e.preventDefault(); return interrumpir(x); }
  if (e.key === 'Enter' && e.ctrlKey && !e.isComposing) {
    e.preventDefault();
    if (typeof hayDictadoParaEnviar === 'function' && hayDictadoParaEnviar(x)) return enviar(x, { ahora: true, desdeRedactor: true });
    if (ocupado(x) && !ta.value.trim() && !x.adjuntos.length) {
      return (x.cola || []).some((m) => m.modo === 'local' || m.modo === 'daemon') ? inyectarColaAlVuelo(x) : segundoPlano(x);
    }
    return enviar(x, { ahora: true, desdeRedactor: true });
  }
  if (e.ctrlKey && !e.metaKey && e.code === 'KeyB' && ocupado(x)) { e.preventDefault(); return segundoPlano(x); }
  if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) { e.preventDefault(); return enviar(x, { desdeRedactor: true }); }
}

(async () => {
  const wv = window.__TAURI__.webview?.getCurrentWebview?.();
  if (!wv) return;
  await wv.onDragDropEvent(async ({ payload }) => {
    const capa = $('#soltar');
    if (payload.type === 'enter' || payload.type === 'over') { capa.classList.remove('oculto'); return; }
    capa.classList.add('oculto');
    if (payload.type !== 'drop' || !payload.paths?.length) return;

    const bajo = payload.position && document.elementFromPoint(payload.position.x / devicePixelRatio, payload.position.y / devicePixelRatio)?.closest('.hilo-pane');
    const x = (bajo && E.hilos.get(+bajo.dataset.hilo)) || hiloActual();
    if (x) return recibirRutas(x, payload.paths);

    const p = payload.paths[0];
    const v = await invoke('leer_archivo', { ruta: p }).catch(() => null);
    if (v?.tipo === 'carpeta') irExplorador(p); else abrirVista(p);
  });
})();

function abrirMenuSelect(sel, boton = null, refrescar = true) {
  cerrarMenuSelect();

  const rp = boton?.getBoundingClientRect() || sel.closest('.pastilla')?.getBoundingClientRect() || sel.getBoundingClientRect();
  const rc = sel.closest('.caja')?.getBoundingClientRect() || rp;
  const r = { left: rp.left, top: rc.top, bottom: rp.bottom };
  const m = document.createElement('div');
  m.id = 'menu-select';
  const items = [];
  for (const el of sel.children) {
    if (el.tagName === 'OPTGROUP') {
      items.push(`<div class="ms-grupo">${esc(el.label)}</div>`);
      for (const o of el.children) items.push(opcion(o));
    } else items.push(opcion(el));
  }
  function opcion(o) { return `<button class="ms-op${o.value === sel.value ? ' on' : ''}" data-v="${esc(o.value)}"${o.title ? ` title="${esc(o.title)}"` : ''}${o.disabled ? ' disabled' : ''}><span class="ms-check">${o.value === sel.value ? IC.check : ''}</span>${esc(o.textContent)}</button>`; }
  m.innerHTML = items.join('');
  (boton?.closest('dialog') || document.body).appendChild(m);
  if (boton) boton.setAttribute('aria-expanded', 'true');

  const alto = Math.min(m.scrollHeight, innerHeight * 0.75);
  const arriba = r.top - 8 >= alto || r.top > innerHeight / 2;
  m.style.left = `${Math.max(8, Math.min(r.left, innerWidth - m.offsetWidth - 8))}px`;
  if (arriba) m.style.bottom = `${innerHeight - r.top + 6}px`; else m.style.top = `${r.bottom + 6}px`;
  m.style.maxHeight = `${(arriba ? r.top : innerHeight - r.bottom) - 16}px`;
  m.onclick = (e) => {
    const b = e.target.closest('.ms-op'); if (!b || b.disabled) return;
    if (sel.value !== b.dataset.v) { sel.value = b.dataset.v; sel.dispatchEvent(new Event('change', { bubbles: true })); }
    cerrarMenuSelect(); (boton || sel).focus?.();
  };
  m._sel = sel;
  m._boton = boton;
  const inicial = m.querySelector('.ms-op.on') || m.querySelector('.ms-op:not([disabled])');
  if (inicial) { inicial.classList.add('foco'); inicial.scrollIntoView({ block: 'nearest' }); }
  const hilo = refrescar && sel.classList.contains('sel-modelo')
    ? [...E.hilos.values()].find((h) => h.ui?.modelo === sel) : null;
  if (hilo?.proveedor === 'codex') {
    void refrescarModelosCodex().then((cambio) => {
      if (cambio && m.isConnected && sel.isConnected && hilo.proveedor === 'codex') {
        const enfoque = m.querySelector('.foco')?.dataset.v;
        abrirMenuSelect(sel, boton, false);
        const menu = document.getElementById('menu-select');
        const opcion = [...menu.querySelectorAll('.ms-op:not([disabled])')].find((b) => b.dataset.v === enfoque);
        if (opcion) {
          menu.querySelector('.foco')?.classList.remove('foco');
          opcion.classList.add('foco');
          opcion.scrollIntoView({ block: 'nearest' });
        }
      }
    });
  }
}
function cerrarMenuSelect() {
  const m = document.getElementById('menu-select');
  m?._boton?.setAttribute('aria-expanded', 'false');
  m?.remove();
}
document.addEventListener('mousedown', (e) => {
  const pastilla = e.target.closest?.('.pastilla');
  const sel = e.target.closest?.('.pastilla select, .controles select') || pastilla?.querySelector?.('select');
  if (sel) {
    if (sel.disabled) {
      if (pastilla?.classList.contains('pill-prov')) {
        e.preventDefault();
        tostada('Espera a que concluya el turno activo para cambiar de proveedor (o pídele en el chat «cambia a Claude»)', 3200);
      }
      return;
    }
    e.preventDefault();
    return document.getElementById('menu-select') ? cerrarMenuSelect() : abrirMenuSelect(sel);
  }
  if (!e.target.closest?.('#menu-select')) cerrarMenuSelect();
}, true);
document.addEventListener('keydown', (e) => {
  const m = document.getElementById('menu-select');
  if (!m) {
    const sel = e.target.closest?.('.sel-modelo');
    if (sel && !sel.disabled && ['Enter', ' ', 'ArrowDown', 'ArrowUp'].includes(e.key)
        && [...E.hilos.values()].some((h) => h.proveedor === 'codex' && h.ui?.modelo === sel)) {
      e.preventDefault();
      e.stopPropagation();
      abrirMenuSelect(sel);
    }
    return;
  }
  if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); cerrarMenuSelect(); m._boton?.focus(); return; }
  const ops = [...m.querySelectorAll('.ms-op:not([disabled])')];
  if (!ops.length) return;
  const idx = Math.max(0, ops.findIndex((o) => o.classList.contains('foco')));
  if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
    e.preventDefault(); e.stopPropagation();
    ops.forEach((o) => o.classList.remove('foco'));
    const sig = ops[(idx + (e.key === 'ArrowDown' ? 1 : ops.length - 1)) % ops.length];
    sig.classList.add('foco');
    sig.scrollIntoView({ block: 'nearest' });
  } else if (e.key === 'Enter' || e.key === ' ') {
    e.preventDefault(); e.stopPropagation();
    ops[idx]?.click();
  }
}, true);
