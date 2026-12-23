/* Acciones sobre texto seleccionado. */

const SEL_CHAT = {
  texto: '',
  hiloId: null,
  autor: '',
  tCheck: 0,
  arrastrando: false,
};

function asegurarBarraSeleccion() {
  let el = document.getElementById('barra-seleccion');
  if (el) return el;
  el = document.createElement('div');
  el.id = 'barra-seleccion';
  el.className = 'barra-seleccion oculto';
  el.setAttribute('role', 'toolbar');
  el.setAttribute('aria-label', 'Acciones sobre el texto seleccionado');
  el.innerHTML = `
    <button type="button" class="bs-btn" data-bs="copiar" title="Copiar selección">${IC.copiar}<span>Copiar</span></button>
    <span class="bs-sep"></span>
    <button type="button" class="bs-btn" data-bs="rama" title="Abrir en un subagente (rama) dentro de esta pestaña con la selección como contexto">${IC.rama}<span>Subagente</span></button>
    <button type="button" class="bs-btn" data-bs="nuevo" title="Abrir en un nuevo chat independiente con la selección como contexto">${IC.mas}<span>Nuevo chat</span></button>
    <button type="button" class="bs-btn" data-bs="citar" title="Citar este fragmento en el redactor actual">${IC.citar}<span>Citar</span></button>
  `;

  el.addEventListener('mousedown', (e) => {
    const btnAcc = e.target.closest('[data-bs]');
    if (!btnAcc) return;
    e.preventDefault();
    e.stopPropagation();
    ejecutarAccionSeleccion(btnAcc.dataset.bs, btnAcc);
  });
  document.body.appendChild(el);
  return el;
}

function ocultarBarraSeleccion() {
  const el = document.getElementById('barra-seleccion');
  if (el) el.classList.add('oculto');
  SEL_CHAT.texto = '';
  SEL_CHAT.hiloId = null;
  SEL_CHAT.autor = '';
}

function nodoElemento(n) {
  return n ? (n.nodeType === Node.ELEMENT_NODE ? n : n.parentElement) : null;
}

function evaluarSeleccionChat() {
  if (SEL_CHAT.arrastrando) return;
  const sel = window.getSelection();
  if (!sel || sel.isCollapsed || sel.rangeCount === 0) return ocultarBarraSeleccion();

  const raw = sel.toString();
  const limpio = String(raw || '').replace(/\u00a0/g, ' ').trim();
  if (limpio.length < 2) return ocultarBarraSeleccion();

  const aEl = nodoElemento(sel.anchorNode);
  const fEl = nodoElemento(sel.focusNode);
  if (!aEl || !fEl) return ocultarBarraSeleccion();
  if (aEl.closest('input, textarea, select, [contenteditable="true"]') || fEl.closest('input, textarea, select, [contenteditable="true"]')) {
    return ocultarBarraSeleccion();
  }

  const contA = aEl.closest('.hilo-pane .mensajes');
  const contF = fEl.closest('.hilo-pane .mensajes');
  if (!contA || contA !== contF) return ocultarBarraSeleccion();

  const pane = contA.closest('.hilo-pane');
  const x = pane ? E.hilos.get(+pane.dataset.hilo) : null;
  if (!x) return ocultarBarraSeleccion();

  const range = sel.getRangeAt(0);
  let rect = range.getBoundingClientRect();
  if ((!rect.width && !rect.height) && range.getClientRects().length) {
    rect = range.getClientRects()[0];
  }
  if (!rect || (!rect.width && !rect.height)) return ocultarBarraSeleccion();

  const contRect = contA.getBoundingClientRect();
  if (rect.bottom < contRect.top + 4 || rect.top > contRect.bottom - 4) {
    return ocultarBarraSeleccion();
  }

  const msgEl = aEl.closest('.msg');
  let autor = '';
  if (msgEl?.classList.contains('asistente')) {
    autor = msgEl.querySelector('.autor')?.textContent?.trim() || nombreProv(x);
  } else if (msgEl?.classList.contains('usuario')) {
    autor = 'Persona';
  }

  SEL_CHAT.texto = limpio;
  SEL_CHAT.hiloId = x.id;
  SEL_CHAT.autor = autor;

  const barra = asegurarBarraSeleccion();

  const btnRama = barra.querySelector('[data-bs="rama"]');
  if (btnRama) btnRama.classList.toggle('oculto', !!(x.flujo || esHiloInternoDeFlujo(x)));

  barra.classList.remove('oculto');
  const br = barra.getBoundingClientRect();
  const margen = 10;
  const cx = rect.left + rect.width / 2;
  let left = Math.round(cx - br.width / 2);
  left = Math.max(margen, Math.min(left, innerWidth - br.width - margen));

  let top = Math.round(rect.top - br.height - 8);
  if (top < Math.max(48, contRect.top + 4)) {
    top = Math.round(Math.min(innerHeight - br.height - margen, rect.bottom + 8));
  }
  barra.style.left = `${left}px`;
  barra.style.top = `${top}px`;
}

function construirPaqueteSeleccion(xOrigen, fragmento, autor) {
  const recorte = fragmento.length > 16000 ? fragmento.slice(0, 16000) + '\n…(fragmento truncado a 16 000 caracteres)' : fragmento;
  const seguro = typeof neutralizarSlash === 'function' ? neutralizarSlash(recorte) : recorte;
  const corridasBt = seguro.match(/`+/g) || [];
  const maxBt = corridasBt.reduce((max, r) => Math.max(max, r.length), 2);
  const cerca = '`'.repeat(maxBt + 1);
  const fuente = `«${xOrigen.titulo || 'Conversación'}»${autor ? ` (${autor})` : ''}`;
  const primeraLinea = fragmento.split('\n').map((l) => l.trim()).find(Boolean) || 'Selección';
  const tituloSugerido = primeraLinea.replace(/^[#>*`\-\s]+/, '').slice(0, 44) || 'Análisis de selección';
  const traspaso = `[Contexto seleccionado por la persona desde ${fuente} en ${corta(xOrigen.cwd || '')}. Tómalo como referencia directa para resolver la instrucción que viene a continuación:]\n\n${cerca}\n${seguro}\n${cerca}`;
  return { recorte, traspaso, fuente, tituloSugerido };
}

async function copiarTextoSeleccion(texto) {
  try {
    await navigator.clipboard.writeText(texto);
    return true;
  } catch (_) {
    try {
      document.execCommand('copy');
      return true;
    } catch {
      return false;
    }
  }
}

async function ejecutarAccionSeleccion(accion, btnEl) {
  const texto = SEL_CHAT.texto;
  const x = SEL_CHAT.hiloId != null ? E.hilos.get(SEL_CHAT.hiloId) : null;
  const autor = SEL_CHAT.autor;
  if (!texto || !x) return ocultarBarraSeleccion();

  if (accion === 'copiar') {
    const ok = await copiarTextoSeleccion(texto);
    if (ok && btnEl) {
      const prev = btnEl.innerHTML;
      btnEl.innerHTML = `${IC.check}<span>Copiado</span>`;
      setTimeout(() => {
        if (btnEl.isConnected) btnEl.innerHTML = prev;
        ocultarBarraSeleccion();
      }, 420);
      try { window.getSelection()?.removeAllRanges(); } catch (_) {}
      return;
    }
    tostada(ok ? 'Selección copiada' : 'No se pudo copiar al portapapeles', 1800);
    return ocultarBarraSeleccion();
  }

  const pkg = construirPaqueteSeleccion(x, texto, autor);
  try { window.getSelection()?.removeAllRanges(); } catch (_) {}
  ocultarBarraSeleccion();

  if (accion === 'citar') {
    let destinoCita = x;

    if (x.flujo?.flujo && x.ui?.raiz?.classList?.contains('modo-observacion') && typeof flujoDe === 'function') {
      const f = flujoDe(x.flujo.flujo);
      const orq = f && typeof orquestadorDe === 'function' ? orquestadorDe(f) : null;
      const xOrq = f && orq && typeof hiloDeNodo === 'function' ? hiloDeNodo(f, orq) : null;
      if (xOrq && f) {
        destinoCita = xOrq;
        FL.visorNodoId = orq.id;
        if (typeof refrescarMonitor === 'function') refrescarMonitor(true);
        if (typeof montarChatEnVisorFlujo === 'function') montarChatEnVisorFlujo(f);
      }
    }
    const cita = pkg.recorte
      .split('\n')
      .slice(0, 40)
      .map((l) => `> ${l}`)
      .join('\n') + (pkg.recorte.split('\n').length > 40 ? '\n> …' : '');
    const ta = destinoCita.ui?.texto;
    if (!ta) return;
    const prev = ta.value.trim();
    ta.value = prev ? `${ta.value.replace(/\s*$/, '')}\n\n${cita}\n\n` : `${cita}\n\n`;
    ajustarTexto(destinoCita);
    guardarBorrador(destinoCita);
    ta.focus();
    ta.selectionStart = ta.selectionEnd = ta.value.length;
    return;
  }

  if (accion === 'rama') {
    const destinoMain = x.esRama && typeof mainDeHilo === 'function' ? mainDeHilo(x) : x;
    if (!destinoMain || typeof crearRamaEnHilo !== 'function') return;
    try {
      const r = await crearRamaEnHilo(destinoMain, {
        nombre: pkg.tituloSugerido,
        modo: 'blanco',
        proveedor: x.proveedor,
        modelo: x.modelo,
        esfuerzo: x.esfuerzo,
        enfocar: true,
      });
      if (r) {
        r.traspaso = pkg.traspaso;
        agregar(r, {
          rol: 'contexto',
          efimero: true,
          origen: x.titulo || 'Hilo principal',
          fragmento: pkg.recorte,
        });
        r.ui?.texto?.focus();
      }
    } catch (err) {
      tostada(String(err), 4200);
    }
    return;
  }

  if (accion === 'nuevo') {
    const cwdDestino = (x.flujo && x.gitInfo?.esWorktree && x.gitInfo.raiz) ? x.gitInfo.raiz : x.cwd;
    const nuevo = nuevoHilo(cwdDestino, {
      proveedor: x.proveedor,
      modelo: x.modelo,
      esfuerzo: x.esfuerzo,
    });
    if (nuevo) {
      nuevo.titulo = `Selección · ${pkg.tituloSugerido}`.slice(0, 70);
      nuevo.traspaso = pkg.traspaso;
      pintarCabeceraHilo(nuevo);
      pintarTiras();
      agregar(nuevo, {
        rol: 'contexto',
        efimero: true,
        origen: x.titulo || nombreCarpeta(x.cwd),
        fragmento: pkg.recorte,
      });
      nuevo.ui?.texto?.focus();
    }
  }
}

document.addEventListener('mousedown', (e) => {
  if (e.target.closest('#barra-seleccion')) return;
  if (e.button === 0) SEL_CHAT.arrastrando = true;
});
document.addEventListener('mouseup', () => {
  SEL_CHAT.arrastrando = false;
  clearTimeout(SEL_CHAT.tCheck);
  SEL_CHAT.tCheck = setTimeout(evaluarSeleccionChat, 25);
});
document.addEventListener('dragstart', () => {
  SEL_CHAT.arrastrando = false;
});
document.addEventListener('dragend', () => {
  SEL_CHAT.arrastrando = false;
  clearTimeout(SEL_CHAT.tCheck);
  SEL_CHAT.tCheck = setTimeout(evaluarSeleccionChat, 35);
});
addEventListener('blur', () => {
  SEL_CHAT.arrastrando = false;
  ocultarBarraSeleccion();
});
document.addEventListener('keyup', (e) => {
  if (e.key === 'Escape') return ocultarBarraSeleccion();
  if (e.shiftKey || ['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown'].includes(e.key)) {
    clearTimeout(SEL_CHAT.tCheck);
    SEL_CHAT.tCheck = setTimeout(evaluarSeleccionChat, 35);
  }
});
document.addEventListener('selectionchange', () => {
  if (SEL_CHAT.arrastrando) return;
  clearTimeout(SEL_CHAT.tCheck);
  SEL_CHAT.tCheck = setTimeout(evaluarSeleccionChat, 55);
});
document.addEventListener('scroll', (e) => {
  if (!document.getElementById('barra-seleccion')?.classList.contains('oculto')) {
    if (e.target?.classList?.contains('mensajes')) ocultarBarraSeleccion();
  }
}, { capture: true, passive: true });
addEventListener('resize', ocultarBarraSeleccion);
