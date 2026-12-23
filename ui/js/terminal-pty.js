/* Terminal integrada. */

const PTY_MAX_LINEAS = 5000;
const PTY_MAX_SECUENCIA = 4096;
const PTY_MAX_DESCARTE = 1 << 20;
const PTY_MAX_PENDIENTE = 128 * 1024;
const PTY_MARCA_TRUNCADO = '\r\n[… salida truncada …]\r\n';

class PantallaPty {
  constructor(cols = 100, filas = 30, maxLineas = PTY_MAX_LINEAS) {
    this.cols = cols;
    this.filas = filas;
    this.maxLineas = maxLineas;
    this.serie = 0;
    this.generacion = 0;
    this.estado = 'texto';
    this.sec = '';
    this.largo = 0;
    this.estilo = null;
    this.alternativa = null;
    this.bracketedPaste = false;
    this.cursorVisible = true;
    this.reiniciarBufer();
  }

  nuevaLinea() {
    return { id: ++this.serie, car: [], est: [], sucia: true };
  }

  reiniciarBufer() {
    this.lineas = [this.nuevaLinea()];
    this.base = 0;
    this.y = 0;
    this.x = 0;
  }

  redimensionar(cols, filas) {
    this.cols = Math.max(2, cols | 0);
    this.filas = Math.max(1, filas | 0);
    this.y = Math.min(this.y, this.filas - 1);
    this.x = Math.min(this.x, this.cols - 1);
  }

  lineaActual() {
    while (this.lineas.length <= this.base + this.y) this.lineas.push(this.nuevaLinea());
    return this.lineas[this.base + this.y];
  }

  avanzarLinea() {
    if (this.y < this.filas - 1) this.y++;
    else this.base++;
    this.lineaActual();
    const sobran = this.lineas.length - this.maxLineas;
    if (sobran > 0) {
      this.lineas.splice(0, sobran);
      this.base = Math.max(0, this.base - sobran);
    }
  }

  poner(c) {
    if (this.x >= this.cols) {
      this.x = 0;
      this.avanzarLinea();
    }
    const l = this.lineaActual();
    while (l.car.length < this.x) {
      l.car.push(' ');
      l.est.push(null);
    }
    l.car[this.x] = c;
    l.est[this.x] = this.estilo;
    l.sucia = true;
    this.x++;
  }

  escribir(datos) {
    for (const c of String(datos ?? '')) this.consumir(c);
  }

  consumir(c) {
    const cod = c.codePointAt(0);
    if (this.estado !== 'texto' && (cod === 0x18 || cod === 0x1a)) { this.estado = 'texto'; return; }
    switch (this.estado) {
      case 'texto': return this.enTexto(c, cod);
      case 'escape': return this.enEscape(c);
      case 'juego': this.estado = 'texto'; return;
      case 'csi': return this.enCsi(c, cod);
      case 'cadena': return this.enCadena(c, cod);
      case 'cadena-esc':

        this.estado = 'texto';
        if (c !== '\\') { this.estado = 'escape'; this.enEscape(c); }
        return;
      default: this.estado = 'texto';
    }
  }

  enTexto(c, cod) {
    if (cod === 0x1b) { this.estado = 'escape'; return; }
    if (c === '\r') { this.x = 0; return; }
    if (c === '\n' || cod === 0x0b || cod === 0x0c) { this.x = 0; this.avanzarLinea(); return; }
    if (c === '\b') { this.x = Math.max(0, Math.min(this.x, this.cols) - 1); return; }
    if (c === '\t') {
      const meta = Math.min(this.cols - 1, (Math.floor(this.x / 8) + 1) * 8);
      while (this.x < meta) this.poner(' ');
      return;
    }
    if (cod < 0x20 || (cod >= 0x7f && cod <= 0x9f)) return;
    this.poner(c);
  }

  enEscape(c) {
    this.sec = '';
    this.largo = 0;
    if (c === '[') this.estado = 'csi';

    else if (c === ']' || c === 'P' || c === 'X' || c === '^' || c === '_') this.estado = 'cadena';
    else if (c === '(' || c === ')' || c === '*' || c === '+' || c === '#' || c === '%') this.estado = 'juego';
    else {
      this.estado = 'texto';
      if (c === 'c') {
        this.estilo = null;
        this.bracketedPaste = false;
        this.cursorVisible = true;
        this.reiniciarBufer();
        this.generacion++;
      }
    }
  }

  enCadena(c, cod) {
    if (cod === 0x07 || cod === 0x9c) { this.estado = 'texto'; return; }
    if (cod === 0x1b) { this.estado = 'cadena-esc'; return; }
    this.largo++;

    if ((this.largo > PTY_MAX_SECUENCIA && (c === '\n' || c === '\r')) || this.largo > PTY_MAX_DESCARTE) {
      this.estado = 'texto';
      this.enTexto(c, cod);
    }
  }

  enCsi(c, cod) {
    if (cod >= 0x40 && cod <= 0x7e) {
      this.estado = 'texto';
      this.ejecutarCsi(c, this.sec);
      return;
    }
    if (cod === 0x1b) { this.estado = 'escape'; return; }
    if (cod < 0x20) { this.enTexto(c, cod); return; }
    this.sec += c;
    if (this.sec.length >= PTY_MAX_SECUENCIA) { this.estado = 'texto'; this.sec = ''; }
  }

  ejecutarCsi(final, cuerpo) {
    if (cuerpo.startsWith('?')) {
      if (final === 'h' || final === 'l') {
        for (const modo of cuerpo.slice(1).split(';')) this.modoPrivado(Number(modo), final === 'h');
      }
      return;
    }
    if (/^[<=>]/.test(cuerpo)) return;
    if (final === 'm') return this.sgr(cuerpo);
    const [a, b] = cuerpo.split(';').map((n) => parseInt(n, 10));
    const n = Math.max(1, Math.min(9999, a || 1));
    if (final === 'A') this.y = Math.max(0, this.y - n);
    else if (final === 'B') this.y = Math.min(this.filas - 1, this.y + n);
    else if (final === 'C') this.x = Math.min(this.cols - 1, this.x + n);
    else if (final === 'D') this.x = Math.max(0, Math.min(this.x, this.cols) - n);
    else if (final === 'G') this.x = Math.min(this.cols - 1, n - 1);
    else if (final === 'd') this.y = Math.min(this.filas - 1, n - 1);
    else if (final === 'H' || final === 'f') {
      this.y = Math.min(this.filas - 1, n - 1);
      this.x = Math.min(this.cols - 1, Math.max(1, b || 1) - 1);
    } else if (final === 'K') this.borrarLinea(a || 0);
    else if (final === 'J') this.borrarPantalla(a || 0);
    else if (final === 'P') {
      const l = this.lineaActual();
      l.car.splice(this.x, n);
      l.est.splice(this.x, n);
      l.sucia = true;
    }
  }

  modoPrivado(modo, activar) {
    if (modo === 1049 || modo === 1047 || modo === 47) this.pantallaAlternativa(activar);
    else if (modo === 2004) this.bracketedPaste = activar;
    else if (modo === 25) this.cursorVisible = activar;
  }

  saltar(texto) {
    this.estado = 'texto';
    this.sec = '';
    this.estilo = null;
    for (const [, modo, f] of texto.matchAll(/\x1b\[\?(2004|1049|1047|47|25)([hl])/g)) this.modoPrivado(Number(modo), f === 'h');
  }

  borrarLinea(modo) {
    const l = this.lineaActual();
    if (modo === 0) {
      l.car.length = Math.min(l.car.length, this.x);
      l.est.length = l.car.length;
    } else if (modo === 1) {
      for (let i = 0; i <= this.x && i < l.car.length; i++) { l.car[i] = ' '; l.est[i] = null; }
    } else {
      l.car.length = 0;
      l.est.length = 0;
    }
    l.sucia = true;
  }

  borrarPantalla(modo) {
    this.lineaActual();
    const vaciar = (desde, hasta) => {
      for (let i = desde; i < hasta && i < this.lineas.length; i++) {
        const l = this.lineas[i];
        l.car.length = 0;
        l.est.length = 0;
        l.sucia = true;
      }
    };
    if (modo === 0) {
      this.borrarLinea(0);
      vaciar(this.base + this.y + 1, this.lineas.length);
    } else if (modo === 1) {
      vaciar(this.base, this.base + this.y);
      this.borrarLinea(1);
    } else if (modo === 2) vaciar(this.base, this.lineas.length);
    else if (modo === 3 && this.base > 0) {
      this.lineas.splice(0, this.base);
      this.base = 0;
    }
  }

  pantallaAlternativa(entrar) {
    if (entrar && !this.alternativa) {
      this.alternativa = { lineas: this.lineas, base: this.base, y: this.y, x: this.x };
      this.reiniciarBufer();
      this.generacion++;
    } else if (!entrar && this.alternativa) {
      Object.assign(this, this.alternativa);
      this.alternativa = null;
      for (const l of this.lineas) l.sucia = true;
      this.generacion++;
    }
  }

  sgr(cuerpo) {
    const p = cuerpo.split(/[;:]/).slice(0, 32).map((n) => (n === '' ? 0 : parseInt(n, 10)));
    const e = { ...(this.estilo || {}) };
    const canal = (v) => Math.max(0, Math.min(255, v | 0));
    for (let i = 0; i < p.length; i++) {
      const n = p[i];
      if (n === 0) for (const k of Object.keys(e)) delete e[k];
      else if (n === 1) e.negrita = true;
      else if (n === 2) e.tenue = true;
      else if (n === 3) e.cursiva = true;
      else if (n === 4) e.subrayado = true;
      else if (n === 7) e.inverso = true;
      else if (n === 22) { delete e.negrita; delete e.tenue; }
      else if (n === 23) delete e.cursiva;
      else if (n === 24) delete e.subrayado;
      else if (n === 27) delete e.inverso;
      else if (n >= 30 && n <= 37) e.fg = n - 30;
      else if (n >= 90 && n <= 97) e.fg = n - 90 + 8;
      else if (n >= 40 && n <= 47) e.bg = n - 40;
      else if (n >= 100 && n <= 107) e.bg = n - 100 + 8;
      else if (n === 39) delete e.fg;
      else if (n === 49) delete e.bg;
      else if (n === 38 || n === 48) {
        const k = n === 38 ? 'fg' : 'bg';
        if (p[i + 1] === 5 && Number.isFinite(p[i + 2])) { e[k] = canal(p[i + 2]); i += 2; }
        else if (p[i + 1] === 2 && Number.isFinite(p[i + 4])) {
          e[k] = [canal(p[i + 2]), canal(p[i + 3]), canal(p[i + 4])];
          i += 4;
        }
      }
    }
    this.estilo = Object.keys(e).length ? Object.freeze(e) : null;
  }

  textoDeLinea(l) {
    return l.car.join('').replace(/\s+$/, '');
  }

  texto(ultimas = 0) {
    const todas = this.lineas.map((l) => this.textoDeLinea(l));
    while (todas.length && !todas[todas.length - 1]) todas.pop();
    return (ultimas > 0 ? todas.slice(-ultimas) : todas).join('\n');
  }
}

function colorPty(v) {
  if (Array.isArray(v)) return `rgb(${v[0]}, ${v[1]}, ${v[2]})`;
  if (!Number.isInteger(v)) return '';
  if (v < 16) return `var(--ansi-${v})`;
  if (v < 232) {
    const n = v - 16;
    const c = (i) => (i ? 55 + i * 40 : 0);
    return `rgb(${c(Math.floor(n / 36))}, ${c(Math.floor(n / 6) % 6)}, ${c(n % 6)})`;
  }
  const g = 8 + (v - 232) * 10;
  return `rgb(${g}, ${g}, ${g})`;
}

function tramosPty(linea) {
  const out = [];
  for (let i = 0; i < linea.car.length; i++) {
    const ult = out[out.length - 1];
    if (ult && ult.estilo === linea.est[i]) ult.texto += linea.car[i];
    else out.push({ texto: linea.car[i], estilo: linea.est[i] });
  }
  return out;
}

function pintarLineaPty(el, linea, doc = document, cursor = -1) {
  el.textContent = '';
  const escribir = (texto, estilo) => {
    if (!texto) return;
    if (!estilo) {
      el.appendChild(doc.createTextNode(texto));
      return;
    }
    const span = doc.createElement('span');
    let fg = colorPty(estilo.fg);
    let bg = colorPty(estilo.bg);
    if (estilo.inverso) [fg, bg] = [bg || 'var(--terminal)', fg || 'var(--terminal-texto)'];
    if (fg) span.style.color = fg;
    if (bg) span.style.backgroundColor = bg;
    span.className = ['negrita', 'tenue', 'cursiva', 'subrayado'].filter((k) => estilo[k]).map((k) => `pty-${k}`).join(' ');
    span.textContent = texto;
    el.appendChild(span);
  };
  const ponerCursor = (c) => {
    const span = doc.createElement('span');
    span.className = 'pty-cursor';
    span.textContent = c || ' ';
    el.appendChild(span);
  };
  let col = 0;
  for (const { texto, estilo } of tramosPty(linea)) {
    const celdas = linea.car.slice(col, col + [...texto].length);
    const k = cursor - col;
    if (k >= 0 && k < celdas.length) {
      escribir(celdas.slice(0, k).join(''), estilo);
      ponerCursor(celdas[k]);
      escribir(celdas.slice(k + 1).join(''), estilo);
    } else escribir(texto, estilo);
    col += celdas.length;
  }
  if (cursor >= col) {
    escribir(' '.repeat(cursor - col), null);
    ponerCursor(' ');
  }
}

function textoPegadoPty(texto, bracketed) {
  let t = String(texto ?? '').replace(/\r?\n/g, '\r');
  let previo;
  do {
    previo = t;
    t = t.replace(/(\x1b\[|\x9b)20[01]~/g, '');
  } while (t !== previo);
  t = t.replace(/[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f]/g, '').replace(/\n/g, '\r');
  return t && bracketed ? `\x1b[200~${t}\x1b[201~` : t;
}

async function pegarEnPty(s, crudo) {
  vaciarColaPty(s);
  const protegido = s.pantalla.bracketedPaste;
  const texto = textoPegadoPty(crudo, protegido);
  if (!texto) return false;
  if (!protegido && texto.includes('\r')) {
    const r = await dialogo({
      titulo: 'Pegar varias líneas',
      texto: 'Esta terminal no tiene pegado protegido (?2004h): el texto contiene varias líneas que podrían ejecutarse al instante. ¿Pegar de todos modos?',
      botones: [{ texto: 'Pegar de todos modos', valor: 1, clase: 'peligro' }, { texto: 'Cancelar', valor: null }],
    });
    if (r.boton !== 1) return false;
  }
  escribirEnPty(s, texto);
  return true;
}

const PTY = {
  sesiones: new Map(),
  activa: null,
  segunda: null,
  abierto: false,
  cuadro: 0,
  lote: 0,
};

const IC_PTY = {
  dividir: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round" aria-hidden="true"><rect x="1.75" y="2.75" width="12.5" height="10.5" rx="2"/><path d="M8 2.75v10.5"/></svg>',
  mas: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" aria-hidden="true"><path d="M8 3.5v9M3.5 8h9"/></svg>',
  copiar: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round" aria-hidden="true"><rect x="5.25" y="5.25" width="8" height="8.5" rx="1.5"/><path d="M10.75 5.25V3.7c0-.8-.65-1.45-1.45-1.45H4.2c-.8 0-1.45.65-1.45 1.45v5.6c0 .8.65 1.45 1.45 1.45h1.05"/></svg>',
  bajar: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m4 6 4 4 4-4"/></svg>',
  basura: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" aria-hidden="true"><path d="M2.5 4.5h11M6 4.5V3h4v1.5M4 4.5l.7 9h6.6l.7-9"/></svg>',
};

function cajonPty() {
  let caja = document.getElementById('cajon-pty');
  if (caja?.dataset?.listo) return caja;
  caja = document.createElement('section');
  caja.id = 'cajon-pty';
  caja.className = 'oculto';
  caja.dataset.listo = '1';
  caja.setAttribute('aria-label', 'Terminal integrada');
  caja.innerHTML = `
    <div class="pty-asa" role="separator" aria-orientation="horizontal" tabindex="0" aria-label="Cambiar la altura de la terminal (flechas arriba y abajo)"></div>
    <header class="pty-barra">
      <div class="pty-tabs" role="tablist" aria-label="Sesiones de terminal"></div>
      <button type="button" class="icono" data-pty="nueva" aria-label="Nueva terminal en la carpeta activa" title="Nueva terminal">${IC_PTY.mas}</button>
      <span class="pty-espacio"></span>
      <input type="search" class="campo pty-buscar" placeholder="Buscar" aria-label="Buscar en la salida de la terminal" spellcheck="false">
      <button type="button" class="icono" data-pty="dividir" aria-label="Dividir en dos paneles" aria-pressed="false" title="Dividir">${IC_PTY.dividir}</button>
      <button type="button" class="icono" data-pty="copiar" aria-label="Copiar la salida sin códigos de color" title="Copiar limpio">${IC_PTY.copiar}</button>
      <button type="button" class="icono" data-pty="terminar" aria-label="Cerrar la sesión activa" title="Cerrar sesión">${IC_PTY.basura}</button>
      <button type="button" class="icono" data-pty="ocultar" aria-label="Ocultar la terminal" title="Ocultar (⌘J)">${IC_PTY.bajar}</button>
    </header>
    <div class="pty-paneles"></div>
    <div class="pty-anuncio solo-lector" role="log" aria-live="polite" aria-atomic="false"></div>`;
  document.getElementById('principal').appendChild(caja);
  caja.addEventListener('click', alPulsarPty);
  caja.querySelector('.pty-buscar').addEventListener('input', () => buscarEnPty(0));
  caja.querySelector('.pty-buscar').addEventListener('keydown', (e) => {
    if (e.key === 'Enter') { e.preventDefault(); buscarEnPty(e.shiftKey ? -1 : 1); }
    if (e.key === 'Escape') { e.stopPropagation(); e.target.value = ''; buscarEnPty(0); sesionPty()?.teclado?.focus(); }
  });
  caja.querySelector('.pty-tabs').addEventListener('keydown', (e) => {
    if (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight') return;
    e.preventDefault();
    const ids = [...PTY.sesiones.keys()];
    const i = ids.indexOf(PTY.activa);
    activarSesionPty(ids[(i + (e.key === 'ArrowRight' ? 1 : -1) + ids.length) % ids.length]);
    caja.querySelector('.pty-tab[aria-selected="true"]')?.focus();
  });
  prepararAsaPty(caja);
  aplicarAltoPty(caja);
  return caja;
}

function aplicarAltoPty(caja, alto = pref('altoTerminal', 260)) {
  const tope = Math.max(140, Math.round((window.innerHeight || 700) * 0.62));
  const h = Math.max(140, Math.min(tope, Math.round(alto)));
  caja.style.setProperty('--pty-alto', `${h}px`);
  return h;
}

function prepararAsaPty(caja) {
  const asa = caja.querySelector('.pty-asa');
  asa.addEventListener('keydown', (e) => {
    if (e.key !== 'ArrowUp' && e.key !== 'ArrowDown') return;
    e.preventDefault();
    fijarPref('altoTerminal', aplicarAltoPty(caja, caja.offsetHeight + (e.key === 'ArrowUp' ? 24 : -24)));
  });
  asa.addEventListener('pointerdown', (e) => {
    e.preventDefault();
    const y0 = e.clientY;
    const h0 = caja.offsetHeight;
    const mover = (ev) => aplicarAltoPty(caja, h0 + (y0 - ev.clientY));
    const soltar = () => {
      document.removeEventListener('pointermove', mover);
      document.removeEventListener('pointerup', soltar);
      fijarPref('altoTerminal', caja.offsetHeight);
    };
    document.addEventListener('pointermove', mover);
    document.addEventListener('pointerup', soltar);
  });
}

const sesionPty = (id = PTY.activa) => PTY.sesiones.get(id) || null;
const carpetaParaTerminal = () => hiloActual()?.cwd || (typeof X !== 'undefined' && X.sel) || E.home;

function registrarSesionPty(info) {
  const id = String(info.sesionId);
  let s = PTY.sesiones.get(id);
  if (!s) {
    s = {
      id,
      titulo: info.titulo || nombreCarpeta(info.cwd || E.home),
      cwd: info.cwd || '',
      vivo: info.vivo !== false,
      codigo: null,
      pantalla: new PantallaPty(info.cols || 100, info.rows || 30),
      hilo: null,
      cola: [],
      pendiente: 0,
      ultimoSeq: 0,
      recapturando: false,
      recortada: false,
      eventosDuranteCaptura: [],
      el: null,
      nodos: new Map(),
      generacion: 0,
    };
    PTY.sesiones.set(id, s);
  }

  if (info.hilo != null && info.hilo !== '') s.hilo = String(info.hilo);
  PTY.activa ||= id;
  return s;
}

async function nuevaTerminal({ cwd = carpetaParaTerminal(), comando = null, args = null, titulo = null, hilo = null, enfocar = true, origen = 'ui', cols = 100, rows = 24 } = {}) {
  const r = await invoke('pty_abrir', { opciones: { cwd, cols, rows, comando, args, hilo }, origen });
  const s = registrarSesionPty({ ...r, hilo: hilo ?? r.hilo, titulo: titulo || r.titulo });
  if (titulo) s.titulo = titulo;
  if (enfocar) {
    PTY.activa = s.id;
    mostrarTerminal();
  } else if (PTY.abierto) pintarPty();
  return r;
}

function mostrarTerminal() {
  const caja = cajonPty();
  PTY.abierto = true;
  caja.classList.remove('oculto');
  $('#b-terminal')?.setAttribute('aria-pressed', 'true');
  pintarPty();
  sesionPty()?.teclado?.focus();
}

function ocultarTerminal() {
  PTY.abierto = false;
  document.getElementById('cajon-pty')?.classList.add('oculto');
  $('#b-terminal')?.setAttribute('aria-pressed', 'false');
  hiloActual()?.ui?.texto?.focus();
}

async function alternarTerminal() {
  if (PTY.abierto) return ocultarTerminal();
  if (!PTY.sesiones.size) {
    const vivas = await invoke('pty_listar').catch(() => null);
    for (const info of (Array.isArray(vivas) ? vivas : vivas?.sesiones) || []) {
      await rehidratarTerminalPty(registrarSesionPty(info));
    }
  }
  if (PTY.sesiones.size) return mostrarTerminal();
  try {
    await nuevaTerminal();
  } catch (e) {
    tostada(`No se pudo abrir la terminal: ${e}`, 5000);
  }
}

async function cerrarSesionPty(id, { avisarNucleo = true } = {}) {
  const s = sesionPty(id);
  if (!s) return;
  if (avisarNucleo) await invoke('pty_cerrar', { sesionId: s.id }).catch((e) => tostada(String(e)));
  s.observador?.disconnect();
  s.el?.remove();
  PTY.sesiones.delete(s.id);
  if (PTY.segunda === s.id) PTY.segunda = null;
  if (PTY.activa === s.id) PTY.activa = [...PTY.sesiones.keys()].pop() || null;
  if (PTY.activa === PTY.segunda) PTY.segunda = null;
  if (!PTY.sesiones.size) ocultarTerminal();
  else if (PTY.abierto) pintarPty();
}

async function cerrarTerminalesDeHilo(hiloId) {
  const suyas = [...PTY.sesiones.values()].filter((s) => s.hilo === String(hiloId));
  for (const s of suyas) {
    await invoke('pty_cerrar', { sesionId: s.id }).catch(() => {});
    await cerrarSesionPty(s.id, { avisarNucleo: false });
  }
  return suyas.length;
}

async function rehidratarTerminalPty(s) {
  if (s.recapturando) return false;
  s.recapturando = true;
  s.eventosDuranteCaptura = [];
  const cap = await invoke('pty_capturar', { sesionId: s.id, desdeSeq: s.ultimoSeq || 0, limpiarAnsi: false }).catch(() => null);
  const fin = Number(cap?.seqFin);
  let nuevo = false;
  if (fin > s.ultimoSeq) {
    const hueco = cap.truncado || Number(cap.seqInicio) > s.ultimoSeq;
    if (hueco) {
      vaciarColaPty(s);
      s.pantalla.saltar('');
    }
    encolarSalidaPty(s, `${hueco ? PTY_MARCA_TRUNCADO : ''}${cap.texto || ''}`);
    s.ultimoSeq = fin;
    nuevo = true;
  }
  if (typeof cap?.vivo === 'boolean') s.vivo = cap.vivo;
  s.recapturando = false;
  for (const ev of s.eventosDuranteCaptura.splice(0)) nuevo = recibirSalidaPty(s, ev) || nuevo;
  vaciarColaPty(s);
  return nuevo;
}

async function rehidratarTerminalesTrasDesbloqueo() {
  const cambios = await Promise.all([...PTY.sesiones.values()].map((s) => rehidratarTerminalPty(s)));
  if (PTY.abierto && cambios.some(Boolean)) pintarPty();
  return cambios.filter(Boolean).length;
}

function activarSesionPty(id) {
  if (!PTY.sesiones.has(id)) return;
  if (PTY.segunda === id) PTY.segunda = PTY.activa;
  PTY.activa = id;
  pintarPty();
}

async function dividirPty() {
  if (PTY.segunda) {
    PTY.segunda = null;
    return pintarPty();
  }
  let otra = [...PTY.sesiones.keys()].find((id) => id !== PTY.activa);
  if (!otra) {
    const r = await nuevaTerminal({ enfocar: false }).catch((e) => { tostada(String(e)); return null; });
    otra = r && String(r.sesionId);
  }
  PTY.segunda = otra || null;
  pintarPty();
}

async function alPulsarPty(e) {
  const cierre = e.target.closest('[data-pty-cerrar]');
  if (cierre) return cerrarSesionPty(cierre.dataset.ptyCerrar);
  const tab = e.target.closest('[data-pty-tab]');
  if (tab) {
    activarSesionPty(tab.dataset.ptyTab);
    return sesionPty()?.teclado?.focus();
  }
  const accion = e.target.closest('[data-pty]')?.dataset.pty;
  if (accion === 'nueva') return nuevaTerminal().catch((err) => tostada(String(err)));
  if (accion === 'dividir') return dividirPty();
  if (accion === 'terminar') return cerrarSesionPty(PTY.activa);
  if (accion === 'ocultar') return ocultarTerminal();
  if (accion === 'copiar') {
    const s = sesionPty();
    if (!s) return;
    vaciarColaPty(s);
    await navigator.clipboard.writeText(s.pantalla.texto()).then(() => tostada('Salida copiada sin códigos de color', 2000)).catch(() => tostada('No se pudo copiar'));
  }
}

function teclaAPty(e) {
  if (e.metaKey) return null;
  const especiales = {
    Enter: '\r', Backspace: '\x7f', Tab: e.shiftKey ? '\x1b[Z' : '\t', Escape: '\x1b',
    ArrowUp: '\x1b[A', ArrowDown: '\x1b[B', ArrowRight: '\x1b[C', ArrowLeft: '\x1b[D',
    Home: '\x1b[H', End: '\x1b[F', Delete: '\x1b[3~', PageUp: '\x1b[5~', PageDown: '\x1b[6~',
  };
  if (especiales[e.key]) return especiales[e.key];
  if (e.ctrlKey && !e.altKey && /^[a-z]$/i.test(e.key)) return String.fromCharCode(e.key.toUpperCase().charCodeAt(0) - 64);
  return null;
}

const escribirEnPty = (s, datos) => {
  if (!s.vivo || !datos) return;
  invoke('pty_escribir', { sesionId: s.id, datos }).catch((e) => tostada(String(e)));
};

function crearPanelPty(s) {
  const el = document.createElement('div');
  el.className = 'pty-panel';
  el.id = `pty-panel-${s.id}`;
  el.setAttribute('role', 'tabpanel');
  const salida = document.createElement('div');
  salida.className = 'pty-salida';
  const teclado = document.createElement('textarea');
  teclado.className = 'pty-teclado';
  teclado.setAttribute('aria-label', `Entrada de la terminal ${s.titulo}. Pulsa Comando J para salir.`);
  teclado.setAttribute('autocapitalize', 'off');
  teclado.spellcheck = false;
  teclado.rows = 1;
  const pie = document.createElement('div');
  pie.className = 'pty-fin oculto';
  el.append(salida, teclado, pie);
  teclado.addEventListener('keydown', (e) => {
    const bytes = teclaAPty(e);
    if (bytes === null) return;
    e.preventDefault();
    e.stopPropagation();
    escribirEnPty(s, bytes);
  });
  teclado.addEventListener('input', (e) => {
    if (e.isComposing) return;
    const valor = teclado.value;
    teclado.value = '';

    if (valor.length > 1 && /[\x00-\x1f\x7f-\x9f]/.test(valor)) pegarEnPty(s, valor);
    else escribirEnPty(s, valor);
  });
  teclado.addEventListener('compositionend', () => {
    escribirEnPty(s, teclado.value);
    teclado.value = '';
  });
  teclado.addEventListener('paste', (e) => {
    e.preventDefault();
    pegarEnPty(s, e.clipboardData?.getData('text') || '');
  });
  el.addEventListener('mouseup', () => {
    if (!String(window.getSelection?.() || '')) teclado.focus({ preventScroll: true });
  });
  el.addEventListener('focusin', () => {
    if (PTY.activa !== s.id && PTY.segunda === s.id) {
      PTY.segunda = PTY.activa;
      PTY.activa = s.id;
      pintarTabsPty();
    }
  });
  Object.assign(s, { el, salida, teclado, pie, nodos: new Map(), generacion: -1 });
  if (typeof ResizeObserver === 'function') {
    s.observador = new ResizeObserver(() => ajustarTamanoPty(s));
    s.observador.observe(salida);
  }
}

function ajustarTamanoPty(s) {
  clearTimeout(s.tTamano);
  s.tTamano = setTimeout(() => {
    const { salida } = s;
    if (!salida?.clientWidth || !salida.clientHeight) return;
    const regla = document.createElement('span');
    regla.className = 'pty-regla';
    regla.textContent = 'M'.repeat(20);
    salida.appendChild(regla);
    const caja = regla.getBoundingClientRect();
    regla.remove();
    if (!caja.width || !caja.height) return;
    const cols = Math.max(20, Math.floor((salida.clientWidth - 16) / (caja.width / 20)));
    const rows = Math.max(4, Math.floor((salida.clientHeight - 8) / caja.height));
    if (cols === s.pantalla.cols && rows === s.pantalla.filas) return;
    s.pantalla.redimensionar(cols, rows);
    if (s.vivo) invoke('pty_redimensionar', { sesionId: s.id, cols, rows }).catch(() => {});
  }, 90);
}

function pintarTabsPty() {
  const lista = document.querySelector('#cajon-pty .pty-tabs');
  if (!lista) return;
  lista.innerHTML = [...PTY.sesiones.values()].map((s) => `
    <span class="pty-tab-grupo${s.id === PTY.activa ? ' on' : ''}">
      <button type="button" role="tab" class="pty-tab${s.vivo ? '' : ' terminada'}" data-pty-tab="${esc(s.id)}" aria-selected="${s.id === PTY.activa}" aria-controls="pty-panel-${esc(s.id)}" tabindex="${s.id === PTY.activa ? 0 : -1}" title="${esc(corta(s.cwd))}">${esc(s.titulo)}</button>
      <button type="button" class="pty-x" data-pty-cerrar="${esc(s.id)}" aria-label="Cerrar la terminal ${esc(s.titulo)}">${IC.cerrar}</button>
    </span>`).join('');
  document.querySelector('#cajon-pty [data-pty="dividir"]')?.setAttribute('aria-pressed', String(!!PTY.segunda));
}

function pintarPty() {
  const paneles = document.querySelector('#cajon-pty .pty-paneles');
  if (!paneles) return;
  pintarTabsPty();
  const visibles = [PTY.activa, PTY.segunda].filter(Boolean);
  paneles.classList.toggle('dividido', visibles.length > 1);
  for (const s of PTY.sesiones.values()) {
    if (!s.el) crearPanelPty(s);
    if (s.el.parentNode !== paneles) paneles.appendChild(s.el);
    const ver = visibles.includes(s.id);
    s.el.classList.toggle('oculto', !ver);
    if (ver) {
      pintarSalidaPty(s);
      ajustarTamanoPty(s);
    }
  }
}

function pintarSalidaPty(s) {
  const { salida, pantalla } = s;
  if (!salida) return;
  const abajo = salida.scrollHeight - salida.scrollTop - salida.clientHeight < 24;
  if (s.generacion !== pantalla.generacion) {
    salida.textContent = '';
    s.nodos.clear();
    s.generacion = pantalla.generacion;
  }
  const primera = pantalla.lineas[0]?.id ?? 0;
  for (const [id, nodo] of s.nodos) {
    if (id >= primera) break;
    nodo.remove();
    s.nodos.delete(id);
  }
  const conCursor = s.vivo && pantalla.cursorVisible ? pantalla.lineaActual() : null;
  const columna = Math.min(pantalla.x, pantalla.cols - 1);
  if (s.cursorLinea && (s.cursorLinea !== conCursor || s.cursorColumna !== columna)) s.cursorLinea.sucia = true;
  if (conCursor && (s.cursorLinea !== conCursor || s.cursorColumna !== columna)) conCursor.sucia = true;
  s.cursorLinea = conCursor;
  s.cursorColumna = columna;
  for (const l of pantalla.lineas) {
    let nodo = s.nodos.get(l.id);
    if (!nodo) {
      nodo = document.createElement('div');
      nodo.className = 'pty-linea';
      s.nodos.set(l.id, nodo);
      salida.appendChild(nodo);
      l.sucia = true;
    }
    if (l.sucia) {
      pintarLineaPty(nodo, l, document, l === conCursor ? columna : -1);
      l.sucia = false;
    }
  }
  s.pie.classList.toggle('oculto', s.vivo);
  if (!s.vivo) s.pie.textContent = `Proceso terminado${s.codigo == null ? '' : ` con código ${s.codigo}`}`;
  if (abajo) salida.scrollTop = salida.scrollHeight;
}

function programarPintadoPty() {
  if (PTY.cuadro || !PTY.abierto) return;
  const pedir = typeof requestAnimationFrame === 'function' ? requestAnimationFrame : (f) => setTimeout(f, 16);
  PTY.cuadro = pedir(() => {
    PTY.cuadro = 0;
    for (const id of [PTY.activa, PTY.segunda]) {
      const s = id && sesionPty(id);
      if (s) pintarSalidaPty(s);
    }
  });
}

function anunciarSalidaPty(s) {
  if (!PTY.abierto || s.id !== PTY.activa || PTY.tAnuncio) return;
  PTY.tAnuncio = setTimeout(() => {
    PTY.tAnuncio = 0;
    const zona = document.querySelector('#cajon-pty .pty-anuncio');
    if (zona) zona.textContent = (sesionPty()?.pantalla.texto(3) || '').slice(-300);
  }, 1500);
}

function buscarEnPty(paso) {
  const s = sesionPty();
  if (!s?.salida) return;
  const q = (document.querySelector('#cajon-pty .pty-buscar')?.value || '').toLowerCase();
  const aciertos = [];
  for (const nodo of s.nodos.values()) {
    const si = !!q && nodo.textContent.toLowerCase().includes(q);
    nodo.classList.toggle('hallada', si);
    nodo.classList.remove('actual');
    if (si) aciertos.push(nodo);
  }
  if (!aciertos.length) return;
  s.hallazgo = paso ? ((s.hallazgo ?? 0) - paso + aciertos.length) % aciertos.length : aciertos.length - 1;
  const el = aciertos[Math.min(s.hallazgo, aciertos.length - 1)];
  el.classList.add('actual');
  el.scrollIntoView({ block: 'nearest' });
}

function recortarColaPty(s) {
  let sobra = s.pendiente - PTY_MAX_PENDIENTE;
  const tirado = [];
  while (s.cola.length > 1 && s.cola[0].length <= sobra) {
    const trozo = s.cola.shift();
    tirado.push(trozo);
    sobra -= trozo.length;
    s.pendiente -= trozo.length;
  }
  const cabeza = s.cola[0];
  let corte = cabeza.indexOf('\n', sobra);
  if (corte >= 0) corte += 1;
  else {
    corte = cabeza.indexOf('\x1b', sobra);
    if (corte < 0) corte = sobra;
  }
  tirado.push(cabeza.slice(0, corte));
  s.cola[0] = cabeza.slice(corte);
  s.pendiente -= corte;
  s.recortada = true;
  s.pantalla.saltar(tirado.join(''));
}

function vaciarColaPty(s) {
  if (!s.cola.length) return false;
  const datos = (s.recortada ? PTY_MARCA_TRUNCADO : '') + s.cola.join('');
  s.recortada = false;
  s.cola = [];
  s.pendiente = 0;
  s.pantalla.escribir(datos);
  return true;
}

function vaciarColasPty() {
  PTY.lote = 0;
  for (const s of PTY.sesiones.values()) if (vaciarColaPty(s)) anunciarSalidaPty(s);
  programarPintadoPty();
}

function encolarSalidaPty(s, datos) {
  if (!datos) return;
  s.cola.push(datos);
  s.pendiente += datos.length;
  if (s.pendiente > PTY_MAX_PENDIENTE) recortarColaPty(s);

  PTY.lote ||= setTimeout(vaciarColasPty, 16);
}

function colaDeBytes(texto, n) {
  const bytes = new TextEncoder().encode(texto);
  return n >= bytes.length ? texto : new TextDecoder().decode(bytes.subarray(bytes.length - n));
}

function recibirSalidaPty(s, ev) {
  let datos = String(ev.datos ?? '');
  const fin = Number(ev.seqFin ?? ev.seq);
  if (Number.isFinite(fin)) {
    if (fin <= s.ultimoSeq) return false;
    if (Number(ev.seqInicio) < s.ultimoSeq) datos = colaDeBytes(datos, fin - s.ultimoSeq);
    s.ultimoSeq = fin;
  }
  if (ev.truncado) {
    vaciarColaPty(s);
    s.pantalla.saltar('');
    datos = PTY_MARCA_TRUNCADO + datos;
  }
  encolarSalidaPty(s, datos);
  return true;
}

listen('pty_salida', ({ payload }) => {
  if (!payload?.sesionId) return;
  const s = sesionPty(String(payload.sesionId)) || registrarSesionPty({ sesionId: payload.sesionId, titulo: 'Terminal' });
  if (s.recapturando) s.eventosDuranteCaptura.push(payload);
  else recibirSalidaPty(s, payload);
});

listen('pty_estado', ({ payload }) => {
  const s = payload && sesionPty(String(payload.sesionId));
  if (!s) return;
  s.vivo = !!payload.vivo;
  s.codigo = payload.codigoSalida ?? null;
  if (PTY.abierto) {
    pintarTabsPty();
    programarPintadoPty();
  }
});

$('#b-terminal')?.addEventListener('click', () => alternarTerminal());
