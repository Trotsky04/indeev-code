/* Estado compartido, iconografía y utilidades. */

'use strict';

const _tauriInvokeRaw = window.__TAURI__.core.invoke;
async function invoke(cmd, args) {
  try {
    return await _tauriInvokeRaw(cmd, args);
  } catch (err) {
    const msg = String(err || '');
    if (
      msg.startsWith('AUTH_STEPUP_REQUIRED')
      && cmd !== 'auth_stepup_cmd'
      && typeof solicitarStepUpAuth === 'function'
    ) {
      const ok = await solicitarStepUpAuth('Confirma tu identidad (Touch ID o contraseña) para completar esta operación');
      if (ok) return _tauriInvokeRaw(cmd, args);
    }
    throw err;
  }
}
const { listen } = window.__TAURI__.event;

const comandoAusente = (e) => /command \S+ not found/i.test(String(e?.message || e));
const $ = (s) => document.querySelector(s);

const E = {
  home: '',
  datos: { fijadas: [], modelo: null, modo: null },
  chats: [],

  vista: { tipo: 'explorador' },
  hilos: new Map(),
  activo: null,
  visibles: [],
  enfocada: false,
  _cierresRecientes: [],
};

const pref = (k, def) => (E.datos[k] === undefined ? def : E.datos[k]);
function fijarPref(k, v) { E.datos[k] = v; guardar(); }

const MODO_SIN_PREGUNTAR = 'bypassPermissions';
let modoEfimeroSesion = null;
const autonomiaTotal = () => pref('nivelControlDelegado') === 'autonomo_total';
const degradarModoPersistido = (modo) => (modo === MODO_SIN_PREGUNTAR && !autonomiaTotal() ? 'default' : (modo || 'default'));
const modoGlobalPreferido = () => (autonomiaTotal() ? MODO_SIN_PREGUNTAR : (modoEfimeroSesion || degradarModoPersistido(pref('modo', 'default'))));
function fijarModoGlobal(modo) {
  modoEfimeroSesion = modo === MODO_SIN_PREGUNTAR ? modo : null;
  fijarPref('modo', degradarModoPersistido(modo));
}

const RANGO_MODO = Object.freeze({ plan: 0, default: 1, acceptEdits: 2, auto: 3, dontAsk: 4, bypassPermissions: 5 });
function clamplearModoAlTecho(pedido, techo) {
  const t = Object.hasOwn(RANGO_MODO, techo) ? techo : 'default';
  const p = Object.hasOwn(RANGO_MODO, pedido) ? pedido : 'plan';
  return RANGO_MODO[p] <= RANGO_MODO[t] ? p : t;
}

function vigilarModoDeHilo(x) {
  let actual = x.modo;
  x.modoTecho = x.modo;
  Object.defineProperty(x, 'modo', {
    enumerable: true,
    configurable: true,
    get: () => actual,
    set: (v) => { actual = v; x.modoTecho = v; },
  });
  Object.defineProperty(x, '_modoDelAgente', { value: (v) => { actual = v; } });
  return x;
}

function fijarModoPorPersona(x, modo) {
  x.modo = modo;
  x.modoTecho = modo;
  if (x.arrancado) x.arrancado.modo = modo;
  fijarTechoEnNucleo(x);
}

let colaTechoNucleo = Promise.resolve();
function fijarTechoEnNucleo(x) {
  const hiloId = hiloIdDeMotor(x);
  const vinculo = x._sesionMotorAlojado;

  const modoTecho = typeof modosParaDaemon === 'function' ? modosParaDaemon(x).modoTecho : (x.modoTecho ?? x.modo);
  colaTechoNucleo = colaTechoNucleo.then(async () => {
    if (typeof sincronizarEspacioConDaemon === 'function') await sincronizarEspacioConDaemon();
    if (hiloIdDeMotor(x) !== hiloId || x._sesionMotorAlojado !== vinculo
      || (vinculo && vinculoAlojado(hiloId) !== vinculo)) return;
    const r = await invoke('daemon_fijar_modo_techo', { hiloId, modoTecho });
    if (vinculo && r?.daemonSincronizado === false) throw new Error('Modo pendiente de confirmación');
    if (vinculo && x._sesionMotorAlojado === vinculo && x.permisos?.size && modoTecho === 'bypassPermissions') {
      tostada('Resuelve el permiso que ya está abierto. El nuevo modo se aplica a las siguientes solicitudes.', 5500);
    }
  }).catch((e) => {
    console.warn('techo de modo en el núcleo:', e);
    if (vinculo && x._sesionMotorAlojado === vinculo) tostada('El motor no confirmó el cambio de permisos. Vuelve a elegir el modo.', 5500);
  });
}

function aplicarModoDeAgente(x, pedido) {
  if (!Object.hasOwn(RANGO_MODO, pedido)) return false;
  const techo = x.modoTecho ?? x.modo;
  const aplicado = clamplearModoAlTecho(pedido, techo);
  if (x._modoDelAgente) x._modoDelAgente(aplicado);
  else x.modo = aplicado;
  x.modoTecho = techo;
  return aplicado !== pedido;
}

let idHilo = 0;

const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
const nombreCarpeta = (p) => (p === E.home ? 'Inicio' : p.split('/').filter(Boolean).pop() || '/');
const corta = (p) => (p && E.home && p.startsWith(E.home) ? '~' + p.slice(E.home.length) : p);

function hace(ms) {
  const s = (Date.now() - ms) / 1000;
  if (s < 60) return 'ahora';
  if (s < 3600) return `${Math.floor(s / 60)} min`;
  if (s < 86400) return `${Math.floor(s / 3600)} h`;
  if (s < 86400 * 7) return `${Math.floor(s / 86400)} d`;
  return new Date(ms).toLocaleDateString('es-MX', { day: 'numeric', month: 'short' });
}

function tostada(msg, ms = 3200, accion = null, { avisoGuardado = false } = {}) {
  const caja = $('#tostada');
  const clase = avisoGuardado ? 'tostada-guardado' : 'tostada-contenido';
  let t = caja.querySelector(`.${clase}`);
  if (!t) {
    t = document.createElement('div');
    t.className = `${clase} oculto`;
    if (avisoGuardado) t.setAttribute('role', 'alert');
    else t.style.cssText = 'display:inline-flex;align-items:center;gap:inherit;max-width:100%';
    caja.style.flexDirection = 'column';
    if (avisoGuardado) caja.append(t);
    else caja.prepend(t);
  }
  const ocultar = () => {
    t.classList.add('oculto');
    if (!caja.querySelector(':scope > :not(.oculto)')) caja.classList.add('oculto');
  };
  if (accion && typeof accion.fn === 'function') {
    t.innerHTML = `<span class="tostada-txt">${esc(msg)}</span><button type="button" class="tostada-btn">${esc(accion.texto || 'Deshacer')}</button>`;
    const btnAcc = t.querySelector('.tostada-btn');
    if (btnAcc) {
      btnAcc.onclick = (ev) => {
        ev.stopPropagation();
        clearTimeout(t.tOcultar);
        ocultar();
        Promise.resolve(accion.fn()).catch((err) => tostada(String(err), 4500));
      };
    }
  } else if (!avisoGuardado || t.classList.contains('oculto')) {
    t.textContent = msg;
  }
  t.classList.remove('oculto');
  caja.classList.remove('oculto');
  clearTimeout(t.tOcultar);
  t.tOcultar = setTimeout(ocultar, ms);
}

function registrarCierreReciente(entrada) {
  if (!entrada || !entrada.tipo) return;
  const pila = (E._cierresRecientes ||= []);
  const clave = entrada.tipo === 'rama' ? `rama:${entrada.ramaConv}` : `chat:${entrada.chat?.id}`;
  const filtrada = pila.filter((it) => {
    const k = it.tipo === 'rama' ? `rama:${it.ramaConv}` : `chat:${it.chat?.id}`;
    return k !== clave;
  });
  filtrada.push({ ...entrada, ts: Date.now() });
  E._cierresRecientes = filtrada.slice(-25);
}

function claveElementoPista(el) {
  if (!el || el.nodeType !== 1) return null;
  if (el.dataset.tira != null) return `tira:${el.dataset.tira}`;
  if (el.dataset.tiraFlujo != null) return `flujo:${el.dataset.tiraFlujo}`;
  if (el.dataset.ramaVer != null) return `rama:${el.dataset.ramaVer}`;
  if (el.dataset.subSel != null) return `sub:${el.dataset.subSel}`;
  if (el.dataset.pulsoId != null) return `pulso:${el.dataset.pulsoId}`;
  if (el.dataset.visorNodo != null) return `vnodo:${el.dataset.visorNodo}`;
  if (el.classList.contains('tira-nueva-split')) return 'accion:tira-nueva-split';
  return null;
}

function sincronizarAtributosElemento(destino, origen) {
  const quitar = [];
  for (let i = 0; i < destino.attributes.length; i++) {
    const nom = destino.attributes[i].name;
    if (!origen.hasAttribute(nom)) quitar.push(nom);
  }
  for (const nom of quitar) destino.removeAttribute(nom);
  for (let i = 0; i < origen.attributes.length; i++) {
    const at = origen.attributes[i];
    if (destino.getAttribute(at.name) !== at.value) destino.setAttribute(at.name, at.value);
  }
}

function reconciliarPistaHorizontal(pista, htmlNuevo, scrollExplicito = null) {
  if (!pista) return false;
  const tieneScrollExplicito = typeof scrollExplicito === 'number' && !Number.isNaN(scrollExplicito);
  const slObjetivo = tieneScrollExplicito ? scrollExplicito : pista.scrollLeft;
  if (pista._htmlPrevio === htmlNuevo) {
    if (tieneScrollExplicito && Math.abs(pista.scrollLeft - slObjetivo) > 0.5) {
      pista.scrollLeft = slObjetivo;
    }
    return false;
  }
  pista._htmlPrevio = htmlNuevo;

  const tpl = document.createElement('template');
  tpl.innerHTML = htmlNuevo;
  const nuevos = [...tpl.content.children];

  const existentes = new Map();
  let anonIdx = 0;
  for (const ch of [...pista.children]) {
    const k = claveElementoPista(ch) || `anon:${ch.tagName}:${anonIdx++}`;
    existentes.set(k, ch);
  }

  let nuevoAnonIdx = 0;
  nuevos.forEach((nuevo, idx) => {
    const k = claveElementoPista(nuevo) || `anon:${nuevo.tagName}:${nuevoAnonIdx++}`;
    const viejo = existentes.get(k);
    if (viejo) {
      existentes.delete(k);
      if (pista.children[idx] !== viejo) {
        pista.insertBefore(viejo, pista.children[idx] || null);
      }
      sincronizarAtributosElemento(viejo, nuevo);
      if (viejo.innerHTML !== nuevo.innerHTML) {
        viejo.innerHTML = nuevo.innerHTML;
      }
    } else {
      pista.insertBefore(nuevo, pista.children[idx] || null);
    }
  });

  for (const sobrante of existentes.values()) {
    sobrante.remove();
  }

  if (Math.abs(pista.scrollLeft - slObjetivo) > 0.5) {
    pista.scrollLeft = slObjetivo;
  }
  return true;
}

const RUEDAS_VINCULADAS = new WeakSet();
function vincularRuedaHorizontal(el) {
  if (!el?.addEventListener || RUEDAS_VINCULADAS.has(el)) return;
  RUEDAS_VINCULADAS.add(el);
  el.addEventListener('wheel', (e) => {
    if (e.defaultPrevented) return;

    const pista = e.target?.closest?.('.br-pista') || el;
    if (pista.scrollWidth <= pista.clientWidth + 1) return;
    if (e.deltaX === 0 && e.deltaY !== 0) {
      e.preventDefault();
      pista.scrollLeft += e.deltaY;
    }
  }, { passive: false });
}
vincularRuedaHorizontal($('#tiras'));
vincularRuedaHorizontal($('#barra-ramas-global'));

async function restaurarUltimoCierreReciente() {
  const pila = (E._cierresRecientes ||= []);
  while (pila.length) {
    const it = pila.pop();
    if (it.tipo === 'rama' && typeof restaurarRamaCerrada === 'function') {
      let m = (it.mainHiloId != null && E.hilos.get(it.mainHiloId))
        || (it.mainConv && typeof hiloDeChat === 'function' ? hiloDeChat(it.mainConv) : null);
      if (!m && it.mainConv && typeof abrirChat === 'function') {
        const cPadre = E.chats.find((c) => c.id === it.mainConv)
          || (typeof CONV !== 'undefined' && CONV.datos.convs?.[it.mainConv]
            ? { id: it.mainConv, conv: true, cwd: CONV.datos.convs[it.mainConv].cwd, titulo: CONV.datos.convs[it.mainConv].titulo || 'Chat' }
            : null);
        if (cPadre) {
          await abrirChat(cPadre);
          m = typeof hiloDeChat === 'function' ? hiloDeChat(it.mainConv) : null;
        }
      }
      if (m && (await restaurarRamaCerrada(m, it.ramaConv))) return true;
    } else if (it.tipo === 'chat' && it.chat?.id && typeof abrirChat === 'function') {
      const ya = typeof hiloDeChat === 'function' ? hiloDeChat(it.chat.id) : null;
      if (ya) {
        if (typeof mostrarHilo === 'function') mostrarHilo(ya.id);
        continue;
      }
      await abrirChat(it.chat);
      tostada(`Pestaña «${(it.chat.titulo || 'Chat').slice(0, 42)}» restaurada`, 2600);
      return true;
    }
  }
  const act = typeof hiloActual === 'function' ? hiloActual() : null;
  if (act && typeof restaurarRamaCerrada === 'function') {
    return !!(await restaurarRamaCerrada(act));
  }
  return false;
}

async function llamar(cmd, args) {
  try { return await invoke(cmd, args); }
  catch (e) { tostada(String(e), 5000); throw e; }
}

function dialogo({ titulo, texto = '', entrada = null, campos = null, botones, secreto = false, respetarBotones = false }) {
  return new Promise((ok) => {
    $('#d-titulo').textContent = titulo;
    $('#d-texto').textContent = texto;
    const inp = $('#d-entrada');
    const usaCampos = Array.isArray(campos) && campos.length > 0;
    inp.classList.toggle('oculto', usaCampos || entrada === null);
    inp.value = usaCampos ? '' : (entrada ?? '');
    inp.type = secreto ? 'password' : 'text';
    inp.autocomplete = 'off';

    const caja = $('#d-botones');
    caja.innerHTML = '';
    let extraWrap = $('#velo .d-campos-extra');
    if (extraWrap) extraWrap.remove();
    extraWrap = null;

    if (usaCampos) {
      extraWrap = document.createElement('div');
      extraWrap.className = 'd-campos-extra';
      for (const c of campos) {
        const fila = document.createElement('label');
        fila.className = 'd-campo-fila';
        const span = document.createElement('span');
        span.textContent = c.etiqueta || c.id;
        const campoIn = document.createElement('input');
        campoIn.dataset.campoId = c.id;
        campoIn.type = c.tipo || 'text';
        campoIn.placeholder = c.placeholder || '';
        campoIn.value = c.valor ?? '';
        campoIn.spellcheck = false;
        campoIn.autocomplete = 'off';
        fila.append(span, campoIn);
        extraWrap.appendChild(fila);
      }
      caja.before(extraWrap);
    }

    const cerrar = (v) => {
      const valoresCampos = {};
      if (extraWrap) {
        extraWrap.querySelectorAll('input[data-campo-id]').forEach((el) => {
          valoresCampos[el.dataset.campoId] = el.value;
        });
        extraWrap.remove();
      }
      $('#velo').classList.add('oculto');
      document.removeEventListener('keydown', teclas, true);
      const valTexto = inp.value;
      inp.value = '';
      ok({ boton: v, texto: valTexto, campos: valoresCampos });
    };
    botones.forEach((b) => {
      const el = document.createElement('button');
      el.className = 'boton' + (b.clase ? ' ' + b.clase : '');
      el.textContent = b.texto;
      el.onclick = () => cerrar(b.valor);
      caja.appendChild(el);
    });
    const teclas = (e) => {
      if (e.key !== 'Escape' && e.key !== 'Enter') return;
      if (respetarBotones) {
        e.stopPropagation();
        if (e.isComposing || (e.key === 'Enter' && e.target.closest?.('button'))) return;
      }
      e.preventDefault();
      cerrar(e.key === 'Escape' ? null : botones[botones.length - 1].valor);
    };
    document.addEventListener('keydown', teclas, true);
    $('#velo').classList.remove('oculto');
    setTimeout(() => {
      if (usaCampos && extraWrap) extraWrap.querySelector('input')?.focus();
      else if (entrada !== null) {
        if (respetarBotones) inp.focus();
        inp.select();
      }
      else caja.lastChild?.focus();
    }, 30);
  });
}

const RE_RUTA_ARCHIVO_INLINE = /^(?:(?:~|\/(?:Users|private|tmp|Applications|opt|etc|var|Volumes))\/[^\s<>"'\u0000]+|(?:[A-Za-z0-9_.-]+\/)+[A-Za-z0-9_.-]+\.[A-Za-z0-9]{1,8}|[A-Za-z0-9_-]+\.(?:rs|js|mjs|cjs|ts|tsx|jsx|css|html|md|json|toml|yaml|yml|py|sh|sql|svg))(?:(?:#L\d+(?:-L?\d+)?)|(?::\d+(?::\d+)?))?$/;

function analizarBloquesStreaming(texto, alCerrarCodigo) {
  let enCerca = false;
  let marcadorCerca = '';
  let inicioCerca = 0;
  let inicioCodigo = 0;
  let ultimoCorteCerrado = 0, codigoCerrado = false;
  const n = texto.length;
  let pos = 0;
  while (pos < n) {
    const nl = texto.indexOf('\n', pos);
    const fin = nl === -1 ? n : nl;
    const linea = texto.slice(pos, fin).trimStart();
    if (!enCerca) {
      const m = linea.match(/^(`{3,}|~{3,})/);
      if (m && !(m[1][0] === '`' && linea.slice(m[1].length).includes('`'))) {
        enCerca = true;
        marcadorCerca = m[1];
        inicioCerca = pos;
        inicioCodigo = nl === -1 ? n : nl + 1;
      } else if (nl !== -1 && texto[nl + 1] === '\n') {
        ultimoCorteCerrado = nl + 2;
      }
    } else if (linea.startsWith(marcadorCerca) && /^(`+|~+)\s*$/.test(linea)) {
      alCerrarCodigo?.(inicioCerca, inicioCodigo, pos, fin);
      enCerca = false;
      marcadorCerca = '';

      if (nl !== -1) {
        codigoCerrado = true;
        ultimoCorteCerrado = nl + 1;
      }
    }
    if (nl === -1) break;
    pos = nl + 1;
  }
  return { corteCerrado: ultimoCorteCerrado, codigoCerrado, enCerca, inicioCerca, inicioCodigo };
}

function md(src, copiarCodigo = false) {
  const bloques = [];
  const guardarToken = (html) => {
    bloques.push(html);
    return `\u0000${bloques.length - 1}\u0000`;
  };

  let s = String(src).replace(/\u0000/g, '').replace(/\r\n?/g, '\n');
  if (s.includes('```') || s.includes('~~~')) {
    let desde = 0, marcado = '';
    const codigo = (inicio, cuerpo, fin, siguiente) => {
      const c = esc(s.slice(cuerpo, fin).replace(/\r?\n$/, ''));
      marcado += s.slice(desde, inicio) + guardarToken(copiarCodigo
        ? `<div class="md-bloque-codigo"><button type="button" class="md-copiar-codigo" data-copiar-codigo>Copiar código</button><pre><code>${c}</code></pre></div>`
        : `<pre><code>${c}</code></pre>`);
      desde = siguiente;
    };
    const info = analizarBloquesStreaming(s, codigo);
    if (info.enCerca && info.inicioCodigo < s.length) codigo(info.inicioCerca, info.inicioCodigo, s.length, s.length);
    s = marcado + s.slice(desde);
  }
  s = esc(s);
  const expandirTokens = (txt) => txt.replace(/\u0000(\d+)\u0000/g, (_, idx) => bloques[+idx] ?? '');

  const etiquetasRuta = [];
  const etiqueta = txt => txt.replace(/\u0000(\d+)\u0000/g, (token, k) => etiquetasRuta[k] ?? token);
  const codigoEnLinea = (t) => t.replace(/`([^`\n]+)`/g, (_, c) => {
      const limpio = c.trim();
      if (RE_RUTA_ARCHIVO_INLINE.test(limpio) && !/^https?:\/\//i.test(limpio)) {
        etiquetasRuta[bloques.length] = `<code>${c}</code>`;
        return guardarToken(`<code><a class="ruta-link" data-ruta="${limpio}">${c}</a></code>`);
      }
      return guardarToken(`<code>${c}</code>`);
    });
  const enLinea = (t) => {
    let r = codigoEnLinea(t);

    r = r
      .replace(/\[([^\]\n]+)\]\(((?:https?|file):\/\/(?:[^\s()<>"'\u0000]|\([^\s()<>"'\u0000]*\))+)\)/g, (_, txt, url) =>
        guardarToken(url.startsWith('file://')
          ? `<a class="ruta-link" data-ruta="${url}">${etiqueta(txt)}</a>`
          : `<a href="${url}">${etiqueta(txt)}</a>`)
      )
      .replace(/\[([^\]\n]+)\]\(((?:~\/|\/(?:Users|private|tmp|Applications|Volumes)\/|(?:[A-Za-z0-9_.-]+\/)+[A-Za-z0-9_.-]+\.[A-Za-z0-9]{1,8})[^\s)<>"'\u0000]*)\)/g, (_, txt, ruta) =>
        guardarToken(`<a class="ruta-link" data-ruta="${ruta}">${etiqueta(txt)}</a>`)
      );

    r = r
      .replace(/(^|[\s(])((?:~|\/(?:Users|private|tmp|Volumes))\/[^\s<>"')\u0000]+\.[A-Za-z0-9]{1,8}(?::\d+|#L\d+(?:-L?\d+)?)?)(?=[\s).,;:]|$)/g, (_, pre, ruta) =>
        `${pre}${guardarToken(`<a class="ruta-link" data-ruta="${ruta}">${ruta}</a>`)}`
      )
      .replace(/(^|[\s(])((?:src-tauri|ui|scripts|docs|src|app|packages|tests)\/[A-Za-z0-9_./-]+\.[A-Za-z0-9]{1,8}(?::\d+|#L\d+(?:-L?\d+)?)?)(?=[\s).,;:]|$)/g, (_, pre, ruta) =>
        `${pre}${guardarToken(`<a class="ruta-link" data-ruta="${ruta}">${ruta}</a>`)}`
      )
      .replace(/(^|[\s(])(https?:\/\/(?:[^\s<()"'\u0000]|\([^\s<()"'\u0000]*\))+)/g, (_, pre, url) => {
        const destino = url.replace(/[.,:!?]+$/, '');
        return pre + guardarToken(`<a href="${destino}">${destino}</a>`) + url.slice(destino.length);
      });

    r = r
      .replace(/\*\*([^*\n]+)\*\*/g, '<b>$1</b>')
      .replace(/(^|[^*])\*([^*\n]+)\*/g, '$1<i>$2</i>');
    return expandirTokens(r);
  };
  const out = [];
  let lista = null;
  const cerrarLista = () => { if (lista) { out.push(`</${lista}>`); lista = null; } };
  const lineas = s.split('\n');
  for (let i = 0; i < lineas.length; i++) {
    const l = lineas[i];
    let m;
    if ((m = l.match(/^\u0000(\d+)\u0000$/))) { cerrarLista(); out.push(bloques[+m[1]]); continue; }
    if ((m = l.match(/^(#{1,4})\s+(.*)/))) { cerrarLista(); out.push(`<h${m[1].length}>${enLinea(m[2])}</h${m[1].length}>`); continue; }
    if ((m = l.match(/^\s*[-*]\s+(.*)/))) { if (lista !== 'ul') { cerrarLista(); out.push('<ul>'); lista = 'ul'; } out.push(`<li>${enLinea(m[1])}</li>`); continue; }
    if ((m = l.match(/^\s*\d+[.)]\s+(.*)/))) { if (lista !== 'ol') { cerrarLista(); out.push('<ol>'); lista = 'ol'; } out.push(`<li>${enLinea(m[1])}</li>`); continue; }
    if ((m = l.match(/^&gt;\s?(.*)/))) { cerrarLista(); out.push(`<blockquote>${enLinea(m[1])}</blockquote>`); continue; }
    if (/^\|.*\|\s*$/.test(l)) {
      cerrarLista();
      const filas = [];
      while (i < lineas.length && /^\|.*\|\s*$/.test(lineas[i])) filas.push(lineas[i++]);
      i--;
      const celdas = (f) => codigoEnLinea(f.trim().slice(1, -1)).replace(/\\\|/g, () => guardarToken('|'))
        .split('|').map((c) => c.trim());
      const cuerpo = filas.filter((f) => !/^\|[\s:|-]+\|\s*$/.test(f));
      out.push('<table>' + cuerpo.map((f, k) => '<tr>' + celdas(f).map((c) => (k === 0 ? `<th>${enLinea(c)}</th>` : `<td>${enLinea(c)}</td>`)).join('') + '</tr>').join('') + '</table>');
      continue;
    }
    if (!l.trim()) { cerrarLista(); out.push(''); continue; }
    cerrarLista();
    out.push(`<p>${enLinea(l)}</p>`);
  }
  cerrarLista();
  return out.join('\n').replace(/\u0000(\d+)\u0000/g, (_, k) => bloques[+k]);
}

const IC = {
  carpeta: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4"><path d="M1.75 4c0-.7.5-1.25 1.2-1.25h3.1l1.5 1.5h5.5c.7 0 1.2.55 1.2 1.25v6.75c0 .7-.5 1.25-1.2 1.25H2.95c-.7 0-1.2-.55-1.2-1.25z"/></svg>',
  archivo: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><path d="M3.5 2.2h6l3 3v8.6a1 1 0 0 1-1 1h-8a1 1 0 0 1-1-1V3.2a1 1 0 0 1 1-1Z"/><path d="M9.5 2.2v3h3"/><path d="M5.4 8.2h5.2M5.4 10.8h3.6"/></svg>',
  pin: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"><path d="m8 1.8 1.9 3.9 4.3.6-3.1 3 .7 4.3L8 11.6l-3.8 2 .7-4.3-3.1-3 4.3-.6z"/></svg>',
  terminal: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><rect x="1.75" y="2.75" width="12.5" height="10.5" rx="2"/><path d="m4.5 6.5 2 1.5-2 1.5M8 10h3.5"/></svg>',
  finder: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4"><path d="M2 4.5h12M5 2.5h6M3 4.5v8c0 .6.4 1 1 1h8c.6 0 1-.4 1-1v-8"/></svg>',
  lapiz: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"><path d="M10.5 2.5 13.5 5.5 5.5 13.5H2.5V10.5z"/></svg>',
  basura: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"><path d="M2.5 4.5h11M6 4.5V3h4v1.5M4 4.5l.7 9h6.6l.7-9"/></svg>',
  cerrar: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"><path d="m4 4 8 8M12 4l-8 8"/></svg>',
  chat: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"><path d="M2.5 3.5c0-.6.4-1 1-1h9c.6 0 1 .4 1 1v6c0 .6-.4 1-1 1H6.5l-3 2.5v-2.5h0c-.6 0-1-.4-1-1z"/></svg>',
  ojo: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4"><path d="M1.5 8s2.4-4.5 6.5-4.5S14.5 8 14.5 8 12.1 12.5 8 12.5 1.5 8 1.5 8z"/><circle cx="8" cy="8" r="2"/></svg>',
  abrir: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><path d="M9 2.5h4.5V7M13.5 2.5 7.5 8.5M12 9.5v3.5c0 .3-.2.5-.5.5h-9a.5.5 0 0 1-.5-.5v-9c0-.3.2-.5.5-.5H6"/></svg>',
  todo: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"><path d="M3 4h10M3 8h10M3 12h6"/></svg>',
};
Object.assign(IC, {
  estrella: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"><path d="m8 1.8 1.9 3.9 4.3.6-3.1 3 .7 4.3L8 11.6l-3.8 2 .7-4.3-3.1-3 4.3-.6z"/></svg>',
  estrellaLlena: '<svg viewBox="0 0 16 16" fill="currentColor"><path d="m8 1.8 1.9 3.9 4.3.6-3.1 3 .7 4.3L8 11.6l-3.8 2 .7-4.3-3.1-3 4.3-.6z"/></svg>',
  explorar: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><path d="M7.2 12.5H2.8c-.65 0-1.15-.5-1.15-1.15V3.9c0-.65.5-1.15 1.15-1.15h2.9l1.35 1.4h5.15c.65 0 1.15.5 1.15 1.15v2.3"/><circle cx="11.1" cy="10.9" r="2.35"/><path d="m12.85 12.65 1.65 1.65"/></svg>',
  ajustes: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4"><circle cx="8" cy="8" r="2.2"/><path d="M8 1.5v2M8 12.5v2M1.5 8h2M12.5 8h2M3.4 3.4l1.4 1.4M11.2 11.2l1.4 1.4M3.4 12.6l1.4-1.4M11.2 4.8l1.4-1.4" stroke-linecap="round"/></svg>',
  skills: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"><path d="M8 1.75 13.75 5v6L8 14.25 2.25 11V5z"/><path d="M8 8v6.25M8 8l5.75-3M8 8 2.25 5"/></svg>',
  flujo: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4"><circle cx="3.5" cy="8" r="1.75"/><circle cx="12.5" cy="3.5" r="1.75"/><circle cx="12.5" cy="12.5" r="1.75"/><path d="M5.2 7.3 10.8 4.2M5.2 8.7l5.6 3.1"/></svg>',
  reunionEscena: '<svg viewBox="0 0 360 260" fill="none" aria-hidden="true"><g class="reunion-losas" stroke="currentColor" stroke-width="1.5"><path d="M77 149 180 88 287 148 184 211z"/><path d="M77 132 180 71 287 131 184 194z" fill="var(--superficie)"/><path d="M77 114 180 53 287 113 184 176z" fill="var(--fondo-a)"/><path class="reunion-trazo" d="m108 119 32-19 11 8 16-32 14 56 18-33 14 9 16-10 22 15" pathLength="1" stroke="var(--acento)" stroke-width="4" stroke-linecap="round" stroke-linejoin="round"/><path d="M77 114v35m107 27v35m103-98v35" opacity=".4"/></g></svg>',
  reuniones: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"><rect x="2.5" y="2.5" width="11" height="11" rx="2"/><path d="M5 6h6M5 8.5h6M5 11h3"/></svg>',
  microfono: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"><rect x="6" y="2" width="4" height="7" rx="2"/><path d="M4 7.5a4 4 0 0 0 8 0M8 11.5V14M6 14h4"/></svg>',
  dividir: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4"><rect x="1.75" y="2.75" width="12.5" height="10.5" rx="2"/><path d="M8 2.75v10.5"/></svg>',
  mas: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"><path d="M8 3.5v9M3.5 8h9"/></svg>',
  flecha: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="m6 4 4 4-4 4"/></svg>',
  enviar: '<svg viewBox="0 0 16 16" fill="currentColor"><path d="M8 2.5 13 7.6l-1.1 1.1L8.8 5.6V13.5H7.2V5.6L4.1 8.7 3 7.6z"/></svg>',
  parar: '<svg viewBox="0 0 16 16" fill="currentColor"><rect x="4.5" y="4.5" width="7" height="7" rx="1.5"/></svg>',
  llave: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"><circle cx="5.5" cy="10.5" r="3"/><path d="m7.6 8.4 5.9-5.9M11.5 4.5l1.8 1.8M9.8 6.2l1.4 1.4"/></svg>',
  enlace: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"><path d="M6.8 9.2a2.8 2.8 0 0 0 4 0l2.2-2.2a2.8 2.8 0 0 0-4-4l-1 1"/><path d="M9.2 6.8a2.8 2.8 0 0 0-4 0L3 9a2.8 2.8 0 0 0 4 4l1-1"/></svg>',
  lateral: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4"><rect x="1.75" y="2.75" width="12.5" height="10.5" rx="2"/><path d="M6 2.75v10.5"/></svg>',
  subagente: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4"><rect x="2" y="2.5" width="12" height="11" rx="2"/><path d="M9.5 2.5v11"/></svg>',
  check: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round"><path d="m3.2 8.4 3.1 3.1 6.5-6.8"/></svg>',
  rayo: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"><path d="M9.2 1.8 3.6 9h4.1l-.9 5.2L12.4 7H8.3z"/></svg>',
  reloj: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><circle cx="8" cy="8" r="5.75"/><path d="M8 4.8V8l2.3 1.5"/></svg>',
  rama: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"><circle cx="4.5" cy="3.8" r="1.7"/><circle cx="4.5" cy="12.2" r="1.7"/><circle cx="11.5" cy="5.2" r="1.7"/><path d="M4.5 5.5v5M11.5 6.9c0 2.4-2 3.1-7 3.1"/></svg>',
  merge: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"><circle cx="4.5" cy="3.8" r="1.7"/><circle cx="4.5" cy="12.2" r="1.7"/><circle cx="11.5" cy="10.8" r="1.7"/><path d="M4.5 5.5v5M4.5 5.8c0 2.5 2.4 3.4 5.3 4.3"/></svg>',
  ascender: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M8 12.8V3.6M4.3 7.2 8 3.5l3.7 3.7"/><path d="M3.5 14h9" opacity=".55"/></svg>',
  compactar: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"><path d="M3 8h10M8 2.2v3.6M5.8 3.9 8 6l2.2-2.1M8 13.8v-3.6M5.8 12.1 8 10l2.2 2.1"/></svg>',
  relevo: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"><path d="M2.8 5.5h8.7M9.2 3.2l2.5 2.3-2.5 2.3M13.2 10.5H4.5M6.8 8.2l-2.5 2.3 2.5 2.3"/></svg>',
  conmutar: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"><path d="M3 5.5h9.5M10 3l2.7 2.5L10 8M13 10.5H3.5M6 8l-2.7 2.5L6 13"/></svg>',
  recargar: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"><path d="M13.2 8a5.2 5.2 0 1 1-1.4-3.6"/><path d="M13.2 2.5v2.6h-2.6"/></svg>',
  esfuerzo: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"><circle cx="8" cy="8" r="5.5" opacity=".38"/><path d="M8 2.5A5.5 5.5 0 0 1 13.5 8"/><circle cx="8" cy="8" r="1.4" fill="currentColor" stroke="none"/></svg>',
  velocidad: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"><path d="M9 2.2 4.2 8.6h3.7l-.9 5.2 4.8-6.4H8.1z"/></svg>',
  pausa: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"><path d="M5.6 3.8v8.4M10.4 3.8v8.4"/></svg>',
  play: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="currentColor"><path d="M4.6 3.3c0-.5.55-.82.98-.56l7.1 4.46c.42.26.42.86 0 1.12l-7.1 4.46c-.43.26-.98-.06-.98-.56z"/></svg>',
  pulso: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"><path d="M1.8 8h2.6l1.7-4.2 3.1 8.4 1.9-4.2h3.1"/></svg>',
  alerta: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"><path d="M8 2.4 14 13H2z"/><path d="M8 6.4v3.1M8 11.4h.01"/></svg>',
  bandera: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"><path d="M3.5 13.8V2.6M3.5 3h8.2l-1.9 2.7L11.7 8.4H3.5"/></svg>',
  audio: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"><path d="M6 12.2V4.3l6.5-1.5v7.9"/><circle cx="4.3" cy="12.2" r="1.7"/><circle cx="10.8" cy="10.7" r="1.7"/></svg>',
  buscar: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round"><circle cx="7" cy="7" r="4.3"/><path d="m10.3 10.3 3.2 3.2"/></svg>',
  chevAbajo: '<svg class="ic-v" width="12" height="12" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round"><path d="m4.2 6.2 3.8 3.8 3.8-3.8"/></svg>',
  chevArriba: '<svg class="ic-v" width="12" height="12" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round"><path d="m4.2 9.8 3.8-3.8 3.8 3.8"/></svg>',
  chevDer: '<svg class="ic-v" width="12" height="12" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round"><path d="m6.2 4.2 3.8 3.8-3.8 3.8"/></svg>',
  encuadrar: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"><path d="M2.5 5.5v-3h3M10.5 2.5h3v3M13.5 10.5v3h-3M5.5 13.5h-3v-3"/><circle cx="8" cy="8" r="1.6"/></svg>',
  nodoBlanco: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.45"><circle cx="8" cy="8" r="4.8"/><circle cx="8" cy="8" r="1.5" fill="currentColor" stroke="none"/></svg>',
  codoRama: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"><path d="M4.5 2.5v6.5c0 1.1.9 2 2 2h6"/><path d="m10.2 8.7 2.4 2.3-2.4 2.3"/></svg>',
  pasoActivo: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.45"><circle cx="8" cy="8" r="5.2" opacity=".45"/><circle cx="8" cy="8" r="2.3" fill="currentColor" stroke="none"/></svg>',
  pasoPend: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4"><circle cx="8" cy="8" r="4.8" opacity=".55"/></svg>',
  pensando: '<svg class="ic-v ic-spin-pulse" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round"><circle cx="8" cy="8" r="5.2" opacity=".28"/><path d="M8 2.8A5.2 5.2 0 0 1 13.2 8"/><circle cx="8" cy="8" r="1.6" fill="currentColor" stroke="none"/></svg>',
  salud: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"><circle cx="8" cy="8" r="5.75"/><path d="M4.5 8h1.6l1.1-2.3 1.7 4.6 1.1-2.3h1.5"/></svg>',
  rolOrquestador: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4"><circle cx="8" cy="8" r="5.5"/><circle cx="8" cy="8" r="2.1"/><path d="M8 2.5v2M8 11.5v2M2.5 8h2M11.5 8h2" stroke-linecap="round"/></svg>',
  rolJuez: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><path d="M8 2.5v11M4.5 13.5h7M3.2 5l9.6-1.2"/><path d="m3.2 5-1.7 4h3.4zM12.8 3.8l-1.7 4h3.4z"/></svg>',
  rolDatos: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4"><ellipse cx="8" cy="4" rx="5" ry="1.9"/><path d="M3 4v4c0 1.05 2.24 1.9 5 1.9s5-.85 5-1.9V4"/><path d="M3 8v4c0 1.05 2.24 1.9 5 1.9s5-.85 5-1.9V8"/></svg>',
  rolPlataforma: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"><rect x="2.2" y="2.8" width="11.6" height="4.2" rx="1.2"/><rect x="2.2" y="9" width="11.6" height="4.2" rx="1.2"/><circle cx="4.6" cy="4.9" r=".7" fill="currentColor" stroke="none"/><circle cx="4.6" cy="11.1" r=".7" fill="currentColor" stroke="none"/></svg>',
  rolInvestigador: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round"><circle cx="7" cy="7" r="4.3"/><path d="m10.3 10.3 3.2 3.2"/></svg>',
  rolImplementador: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"><path d="m5.2 5-3 3 3 3M10.8 5l3 3-3 3M9.1 3.5 6.9 12.5"/></svg>',
  rolPersonalizado: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"><path d="M8 2.2 13.8 8 8 13.8 2.2 8z"/><circle cx="8" cy="8" r="1.4" fill="currentColor" stroke="none"/></svg>',
  copiar: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"><rect x="5.2" y="5.2" width="8.3" height="8.3" rx="1.6"/><path d="M3.6 10.8H3a1.5 1.5 0 0 1-1.5-1.5V3A1.5 1.5 0 0 1 3 1.5h6.3A1.5 1.5 0 0 1 10.8 3v.6" stroke-linecap="round"/></svg>',
  citar: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"><path d="M3.2 4.5h9.6M3.2 8h6.8M3.2 11.5h5.2"/><path d="M1.6 3.8v8.4" stroke-width="1.8"/></svg>',
  webhook: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"><circle cx="8" cy="4" r="2"/><circle cx="4" cy="11.5" r="2"/><circle cx="12" cy="11.5" r="2"/><path d="M8 6v2.2L5.6 10.2M8 8.2l2.4 2"/></svg>',
  condicion: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"><path d="M8 2 14 8 8 14 2 8Z"/><path d="M5.6 8h4.8M8.6 6.2 10.4 8l-1.8 1.8"/></svg>',
  codigo: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"><path d="m5.2 4.8-3.2 3.2 3.2 3.2M10.8 4.8 14 8l-3.2 3.2M9.2 3.2 6.8 12.8"/></svg>',
  salidaHttp: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"><path d="M6.5 3H3.5A1.5 1.5 0 0 0 2 4.5v7A1.5 1.5 0 0 0 3.5 13h3"/><path d="M6.5 8h7.5M11 5l3 3-3 3"/></svg>',
  candado: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"><rect x="3.2" y="7.2" width="9.6" height="6.5" rx="1.6"/><path d="M5.2 7.2V5a2.8 2.8 0 0 1 5.6 0v2.2"/></svg>',
  minimizar: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round"><path d="M3.5 8.5h9"/></svg>',
  rejilla: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4"><rect x="2" y="2.5" width="12" height="11" rx="2"/><path d="M8 2.5v11M2 8h12"/></svg>',
  escudo: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"><path d="M8 1.8 13.4 4v3.8c0 3.4-2.2 5.5-5.4 6.5C4.8 13.3 2.6 11.2 2.6 7.8V4z"/><path d="m5.8 8.1 1.5 1.5 3-3.2"/></svg>',
  compartir: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="3.5" r="1.8"/><circle cx="4" cy="8" r="1.8"/><circle cx="12" cy="12.5" r="1.8"/><path d="M5.6 7.1 10.4 4.4M5.6 8.9l4.8 2.7"/></svg>',
  adjuntar: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"><path d="m8.8 4.4-4.5 4.5a1.8 1.8 0 0 0 2.5 2.5l5-5a3.1 3.1 0 0 0-4.4-4.4l-5 5a4.4 4.4 0 0 0 6.2 6.2l4-4"/></svg>',
  puntos: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="currentColor"><circle cx="3.5" cy="8" r="1.2"/><circle cx="8" cy="8" r="1.2"/><circle cx="12.5" cy="8" r="1.2"/></svg>',
  volver: '<svg class="ic-v" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M12.5 8H3.8M7.2 4.5 3.6 8l3.6 3.5"/></svg>',
  acerca: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="8" cy="8" r="5.8"/><path d="M8 7.2v3.6"/><path d="M8 5.1h.01"/></svg>',
  perfil: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="8" cy="5.2" r="2.7"/><path d="M2.8 13.8c.7-2.5 2.7-3.8 5.2-3.8s4.5 1.3 5.2 3.8"/></svg>',
  apariencia: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="8" cy="8" r="5.8"/><path d="M8 2.2v11.6"/></svg>',
  notificaciones: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M4.2 6.5a3.8 3.8 0 1 1 7.6 0c0 2.6.9 3.8 1.4 4.5H2.8c.5-.7 1.4-1.9 1.4-4.5Z"/><path d="M6.5 13a1.7 1.7 0 0 0 3 0"/></svg>',
  proveedores: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="2.2" y="2.5" width="11.6" height="4.4" rx="1.4"/><rect x="2.2" y="9.1" width="11.6" height="4.4" rx="1.4"/><circle cx="4.6" cy="4.7" r=".7" fill="currentColor"/><circle cx="4.6" cy="11.3" r=".7" fill="currentColor"/></svg>',
  uso: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3 13V8.5M8 13V3.5M13 13V6"/></svg>',
  atajos: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="1.6" y="3.2" width="12.8" height="9.6" rx="2"/><path d="M4.2 6.2h1.2M7.4 6.2h1.2M10.6 6.2h1.2M4.5 9.8h7"/></svg>',
  labdev: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M6 2.2h4M6.8 2.2v3.4L3.1 12a1.4 1.4 0 0 0 1.2 2.1h7.4a1.4 1.4 0 0 0 1.2-2.1L9.2 5.6V2.2"/><path d="M4.6 10.2h6.8"/></svg>',
  descargar: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M8 2.2v8"/><path d="m4.8 7.2 3.2 3.2 3.2-3.2"/><path d="M2.8 11.6v1.2c0 .6.5 1 1 1h8.4c.5 0 1-.4 1-1v-1.2"/></svg>',
  imprimir: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M4.6 5.2V2.4h6.8v2.8"/><rect x="2.4" y="5.2" width="11.2" height="5.8" rx="1.4"/><path d="M4.6 9.4h6.8v4.2H4.6z"/></svg>',
  huella: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M5.1 3.5A4.8 4.8 0 0 1 12.6 7v1.8"/><path d="M3.4 6.2a4.8 4.8 0 0 1 1.2-2.2"/><path d="M5.4 8.2V7.2a2.6 2.6 0 0 1 5.2 0v2.4c0 1.4-.4 2.7-1.1 3.8"/><path d="M8 7.4v2.5c0 1.5-.5 2.9-1.4 4"/><path d="M3.4 8.8c0 1.7-.4 3.1-1.1 4.2"/></svg>',
  daemon: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="2.2" y="2.6" width="11.6" height="4.4" rx="1.3"/><rect x="2.2" y="9" width="11.6" height="4.4" rx="1.3"/><circle cx="4.6" cy="4.8" r=".7" fill="currentColor"/><circle cx="4.6" cy="11.2" r=".7" fill="currentColor"/><path d="M8.2 4.8h3.4M8.2 11.2h3.4"/></svg>',
  menos: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3.5 8h9"/></svg>',
});
const btn = (icono, titulo, accion, extra = '') => `<button class="icono ${extra}" title="${esc(titulo)}" data-accion="${accion}">${IC[icono]}</button>`;

function datosParaDisco() {
  if (!Array.isArray(E.datos?.flujos)) return E.datos;
  return {
    ...E.datos,
    flujos: E.datos.flujos.map((f) => ({
      ...f,
      nodos: Array.isArray(f?.nodos) ? f.nodos.map(({ hilo, _hiloOrigen, ...resto }) => resto) : [],
    })),
  };
}
let tGuardarDatos = 0;
let escrituraDatosPendiente = null;

async function escribirDatosEnOrden() {
  const foto = datosParaDisco();
  const anterior = escrituraDatosPendiente;

  const datos = anterior ? JSON.parse(JSON.stringify(foto)) : foto;
  const enviar = () => invoke('guardar_datos', { datos });
  const escritura = anterior ? anterior.then(enviar) : Promise.resolve(enviar());
  const fin = escritura.then(liberar, liberar);
  escrituraDatosPendiente = fin;
  return escritura;

  function liberar() {
    if (escrituraDatosPendiente === fin) escrituraDatosPendiente = null;
  }
}

function avisarFalloGuardarDatos() {
  tostada('No se pudieron guardar los cambios.', 5000, null, { avisoGuardado: true });
}

function guardar(inmediato = false, { confirmar = false } = {}) {
  clearTimeout(tGuardarDatos);
  if (E.preferenciasPendientes) {
    if (confirmar) return Promise.reject(new Error('Aún no se han cargado las preferencias.'));
    return inmediato ? Promise.resolve(false) : undefined;
  }
  if (typeof programarSyncNucleo === 'function') programarSyncNucleo();
  if (inmediato) {
    const escritura = escribirDatosEnOrden();
    return confirmar ? escritura : escritura.catch(avisarFalloGuardarDatos);
  }
  tGuardarDatos = setTimeout(() => {
    if (E.preferenciasPendientes) return;
    escribirDatosEnOrden().catch(avisarFalloGuardarDatos);
  }, 80);
}

let codexCache = { t: 0, chats: [], promesa: null };
let tVistaRapida = 0;
const esTemporal = (p) => /^\/(private\/)?(tmp|var\/folders)(\/|$)|\/\.indeev-code\/(tmp|onboarding-sandbox)(\/|$)|\/Library\/Caches(\/|$)|\/\.cache(\/|$)/i.test(p || '');
const esChatProcesoInterno = (c) => {
  if (!c) return false;
  if (c.ocultoInterno || c.efimero) return true;
  const t = String(c.titulo || c.primero || '');
  return /^\[Organizador automático de indeev-code\]|^\[Subagente interno indeev-code\]|^\[Consulta de «.+» en el flujo\b/i.test(t);
};

function guardarVistaRapida() {
  clearTimeout(tVistaRapida);
  tVistaRapida = setTimeout(() => {
    invoke('vista_rapida_guardar', {
      datos: {
        chats: E.chats.slice(0, 350).map((c) => ({
          id: c.id, conv: c.conv || undefined, archivo: c.archivo || '', cwd: c.cwd,
          titulo: c.titulo, proveedor: c.proveedor, provs: c.provs, modelo: c.modelo,
          primero: (c.primero || '').slice(0, 200), ultimo: (c.ultimo || '').slice(0, 200),
          modificado: c.modificado,
        })),
        raices: E._raices || {},
      },
    }).catch(() => {});
  }, 800);
}

let tCacheEstado = 0;
function guardarCacheEstado(inmediato = false) {
  if (E.nuevoUsuario && !pref('onboardingCompletado', false)) return;
  clearTimeout(tCacheEstado);
  const enviarCache = () => {
    const cg = E.cuentaGemini;
    const cuentaGeminiLimpia = cg && typeof cg === 'object'
      ? {
          harness: cg.harness || null,
          tipo: cg.tipo || null,
          google: !!cg.google,
          plan: cg.plan || null,
          default: cg.default || null,
        }
      : null;
    const dm = E._ultimoDiagMotor;
    const diagLimpio = dm && typeof dm === 'object'
      ? {
          codexMotor: dm.codexMotor || null,
          puenteMcp: dm.puenteMcp || null,
          llavero: dm.llavero || null,
          proveedores: dm.proveedores || null,
          forjas: dm.forjas
            ? {
                github: dm.forjas.github ? { instalado: !!dm.forjas.github.instalado, autenticado: !!dm.forjas.github.autenticado, cli: !!dm.forjas.github.cli } : null,
                gitlab: dm.forjas.gitlab ? { instalado: !!dm.forjas.gitlab.instalado, autenticado: !!dm.forjas.gitlab.autenticado, cli: !!dm.forjas.gitlab.cli } : null,
              }
            : null,
        }
      : null;
    const payload = {
      version: 1,
      tsProveedores: E._tsProveedores || 0,
      proveedores: E.proveedores || null,
      cuentaGemini: cuentaGeminiLimpia,
      claudeModelos: Array.isArray(E.claudeModelos) ? E.claudeModelos : null,
      codexModelos: Array.isArray(E.codexModelos) ? E.codexModelos : null,
      geminiModelos: Array.isArray(E.geminiModelos) ? E.geminiModelos : null,
      geminiPlan: E.geminiPlan || null,
      geminiDefault: E.geminiDefault || null,
      hayApiAnthropic: !!E._hayApiAnthropicCache,
      agyAjustes: E._agyAjustesCache || null,
      agyRem: E._agyRemCache ? { activo: !!E._agyRemCache.activo } : null,
      diagMotor: diagLimpio,
      tsSalud: E._tsSaludMotor || 0,
      cuotas: typeof snapshotCuotasCache === 'function' ? snapshotCuotasCache() : null,
    };
    invoke('cache_estado_guardar', { datos: payload }).catch(() => {});
  };
  if (inmediato) return enviarCache();
  tCacheEstado = setTimeout(enviarCache, 420);
}

function hidratarCacheEstado(c) {
  if (!c || typeof c !== 'object') return;
  if (c.tsProveedores) E._tsProveedores = c.tsProveedores;
  if (c.proveedores && typeof c.proveedores === 'object') E.proveedores = c.proveedores;
  if (c.cuentaGemini && typeof c.cuentaGemini === 'object') E.cuentaGemini = c.cuentaGemini;
  if (c.claudeCuenta) E.claudeCuenta = c.claudeCuenta;
  if (c.geminiPlan) E.geminiPlan = c.geminiPlan;
  if (c.geminiDefault) E.geminiDefault = c.geminiDefault;
  if (typeof c.hayApiAnthropic === 'boolean') E._hayApiAnthropicCache = c.hayApiAnthropic;
  if (c.agyAjustes && typeof c.agyAjustes === 'object') E._agyAjustesCache = c.agyAjustes;
  if (c.agyRem && typeof c.agyRem === 'object') E._agyRemCache = c.agyRem;
  if (c.diagMotor && typeof c.diagMotor === 'object') E._ultimoDiagMotor = c.diagMotor;
  if (c.tsSalud) E._tsSaludMotor = c.tsSalud;

  if (typeof PROV !== 'undefined') {
    if (E.proveedores) {
      PROV.claude.disponible = !!E.proveedores.claude?.instalado && pref('provClaude', true);
      PROV.codex.disponible = !!E.proveedores.codex?.instalado && pref('provCodex', true);
    }
    const agy = E.cuentaGemini?.harness === 'antigravity';
    PROV.gemini.nombre = agy ? 'Antigravity' : 'Gemini';
    PROV.gemini.iterm = agy || !!E.proveedores?.gemini?.instalado;
    PROV.gemini.disponible = (agy || !!E.proveedores?.gemini?.instalado) && !!E.cuentaGemini?.tipo && pref('provGemini', true);
  }
  if (typeof MODELOS !== 'undefined') {
    if (Array.isArray(c.claudeModelos) && c.claudeModelos.length) {
      E.claudeModelos = c.claudeModelos;
      MODELOS.claude = [['', 'Auto'], ...c.claudeModelos.map((m) => [m.id, m.nombre])];
    }
    if (Array.isArray(c.codexModelos) && c.codexModelos.length) {
      E.codexModelos = c.codexModelos;
      MODELOS.codex = [['', 'Auto'], ...c.codexModelos.map((m) => [m.model || m.id, m.displayName || m.model || m.id])];
    }
    if (Array.isArray(c.geminiModelos) && c.geminiModelos.length) {
      E.geminiModelos = c.geminiModelos;
      MODELOS.gemini = [['', 'Auto'], ...c.geminiModelos.map((m) => [m.id, m.nombre || m.id])];
    }
  }
  if (c.cuotas && typeof hidratarCuotasDesdeCache === 'function') {
    hidratarCuotasDesdeCache(c.cuotas);
  }
}

const esHiloInternoDeFlujo = (x) => !!(x && (x.esNodoFlujo || x.efimero || (x.flujo && !x.eraChatUsuario)));

function registrarSesionFlujoOculta(id) {
  if (!id) return;
  const set = new Set(pref('sesionesFlujoOcultas', []));
  if (set.has(id)) return;
  set.add(id);
  fijarPref('sesionesFlujoOcultas', [...set].slice(-500));
}

function idsOcultosDeFlujos() {
  const ocultos = new Set(pref('sesionesFlujoOcultas', []));
  for (const f of pref('flujos', []) || []) {
    for (const n of f.nodos || []) {
      if (n.sesionInterna?.id) ocultos.add(n.sesionInterna.id);
      if (n.convInterna) ocultos.add(n.convInterna);
    }
  }
  for (const x of E.hilos.values()) {
    if (esHiloInternoDeFlujo(x)) {
      if (x.sessionId) ocultos.add(x.sessionId);
      if (x.conv) ocultos.add(x.conv);
    }
  }
  return ocultos;
}

function esChatDerivadoDeFlujo(c, ocultos) {
  if (!c) return false;
  if (c.ocultoFlujo) return true;
  if (ocultos && (ocultos.has(c.id) || (c.conv && ocultos.has(c.conv)))) return true;
  const fls = pref('flujos', []) || [];
  if (c.titulo && fls.some((f) => f?.nombre && c.titulo.endsWith(` · ${f.nombre}`))) return true;
  return false;
}

function normBusquedaChat(s) {
  return String(s || '').toLowerCase().normalize('NFD').replace(/[\u0300-\u036f]/g, '');
}

function esWorkspaceDeSala(cwd) {
  return typeof cwd === 'string' && /\/indeev-code\/salas\/sala_[a-f0-9]+\/workspace\/?$/i.test(cwd);
}

function aplicarListaChats(crudos) {
  const ocultos = idsOcultosDeFlujos();
  const limpios = (crudos || []).filter((c) => !esChatDerivadoDeFlujo(c, ocultos) && !esWorkspaceDeSala(c?.cwd));
  const fusionados = typeof fusionarConversaciones === 'function' ? fusionarConversaciones(limpios, ocultos) : limpios;
  E.chats = fusionados
    .filter((c) => !esChatDerivadoDeFlujo(c, ocultos))
    .filter((c) => !esWorkspaceDeSala(c?.cwd))
    .filter((c) => !esChatProcesoInterno(c))
    .filter((c) => !pref('ocultarTemporales', true) || !esTemporal(c.cwd))
    .sort((a, b) => b.modificado - a.modificado);
  const mapa = new Map();
  for (const c of E.chats) {
    mapa.set(c.id, c);
    c._busqueda = normBusquedaChat(`${c.titulo || ''} ${c.primero || ''} ${c.ultimo || ''} ${nombreCarpeta(proyectoDe(c.cwd))}`);
  }
  E.chatsPorId = mapa;
  for (const x of E.hilos.values()) {
    const cid = x.conv || x.sessionId;
    const c = cid && (mapa.get(cid) || (x.sessionId && mapa.get(x.sessionId)));
    if (c && c.archivo) {
      const noTeniaArchivo = !x.archivo;
      x.archivo = c.archivo;
      if (x.porCargar && typeof x.porCargar === 'object' && !x.porCargar.archivo) {
        x.porCargar.archivo = c.archivo;
      } else if (noTeniaArchivo && !x.conv && !x.porCargar && !x.cargando && !ocupado(x) && x.mensajes.length === 0 && typeof cargarHistorial === 'function') {
        cargarHistorial(x, { ...c, id: x.sessionId || c.id, proveedor: x.proveedor || c.proveedor });
      }
    }
  }
  const faltanRaices = [...new Set(E.chats.map((c) => c.cwd).filter((c) => c && !E._raices?.[c]))];
  if (faltanRaices.length) pedirRaices(faltanRaices);
  pintarLateral();
  if (E.vista.tipo === 'explorador') pintarExplorador();
  guardarVistaRapida();
}

async function recargarChats({ soloLocal = false } = {}) {
  const claudeRaw = await llamar('listar_chats').catch(() => []);
  const claude = Array.isArray(claudeRaw) ? claudeRaw : [];
  E._ultimosClaude = claude;
  const armar = () => [
    ...(E._ultimosClaude || []).map((c) => ({ ...c, proveedor: 'claude' })),
    ...(PROV.codex.disponible ? codexCache.chats : []),
  ];

  aplicarListaChats(armar());

  if (!soloLocal && PROV.codex.disponible && Date.now() - codexCache.t > 20000 && !codexCache.promesa) {
    codexCache.promesa = invoke('codex_chats')
      .then((cs) => {
        codexCache.t = Date.now();
        codexCache.chats = Array.isArray(cs) ? cs : codexCache.chats;
        aplicarListaChats(armar());
      })
      .catch(() => {})
      .finally(() => { codexCache.promesa = null; });
  }
}

function carpetasConChats() {
  const m = new Map();
  for (const c of E.chats) {
    const x = m.get(c.cwd) || { cwd: c.cwd, n: 0, ultimo: 0 };
    x.n++; x.ultimo = Math.max(x.ultimo, c.modificado);
    m.set(c.cwd, x);
  }
  return [...m.values()].sort((a, b) => b.ultimo - a.ultimo);
}

async function cargarTerminales() {
  try {
    const r = await invoke('terminales_detectar');
    E.terminales = Array.isArray(r?.instaladas) ? r.instaladas : [];
    E.terminalSugerida = r?.predeterminada || 'terminal';
    if (!pref('terminalPreferida', '') && E.terminalSugerida) {
      E.datos.terminalPreferida = E.terminalSugerida;
    }
  } catch (_) {
    E.terminales = [{ id: 'terminal', nombre: 'Terminal (macOS)' }];
    E.terminalSugerida = 'terminal';
  }
  return E.terminales;
}

function idTerminalActiva() {
  const lista = E.terminales || [];
  const prefId = pref('terminalPreferida', '') || E.terminalSugerida || 'terminal';
  if (lista.some((t) => t.id === prefId)) return prefId;
  return lista[0]?.id || 'terminal';
}

function nombreTerminalActiva() {
  const id = idTerminalActiva();
  const hit = (E.terminales || []).find((t) => t.id === id);
  if (hit?.nombre) return hit.nombre.replace(/\s*\(macOS\)$/, '');
  return id === 'iterm' ? 'iTerm2' : 'Terminal';
}

function abrirMenuTerminales(ev, alElegir = null) {
  const lista = E.terminales?.length ? E.terminales : [{ id: 'terminal', nombre: 'Terminal (macOS)' }];
  const act = idTerminalActiva();
  const items = lista.map((t) => ({
    texto: t.nombre,
    icono: t.id === act ? 'check' : 'terminal',
    accion: () => {
      fijarPref('terminalPreferida', t.id);
      tostada(`Terminal predeterminada: ${t.nombre}`, 2200);
      if (typeof alElegir === 'function') alElegir(t);
    },
  }));
  const anchor = ev?.target?.closest?.('button, .item');
  const z = typeof zoomActual === 'function' ? zoomActual() : 1;
  if (anchor) {
    const r = anchor.getBoundingClientRect();
    abrirMenu(Math.max(8, r.left / z), (r.bottom + 5) / z, items);
  } else {
    abrirMenu((ev?.clientX || 120) / z, (ev?.clientY || 80) / z, items);
  }
}

addEventListener('keydown', (e) => { if (e.key === 'Tab') document.documentElement.dataset.teclado = '1'; }, true);
addEventListener('pointerdown', () => { delete document.documentElement.dataset.teclado; }, true);
{
  const dlg = document.getElementById('dialogo');

  if (dlg) {
    new MutationObserver(() => {
      const ref = dlg.getAttribute('aria-labelledby');
      if (ref && !document.getElementById(ref)) dlg.removeAttribute('aria-labelledby');
      const titulo = dlg.querySelector('h1, h2, h3')?.textContent?.trim().replace(/\s+/g, ' ');
      dlg.setAttribute('aria-label', titulo || 'Cuadro de diálogo');
    }).observe(dlg, { childList: true, subtree: true });
  }
}
