/* Vista aislada de documentos HTML. */

const DISPOSITIVOS_VP = {
  auto: ['Auto'], escritorio: ['Escritorio', 1440, 900],
  tablet: ['Tablet', 1280, 800], movil: ['Móvil', 390, 844],
};

class Prototipo {
  constructor(raiz, archivo, url) {
    this.raiz = raiz;
    this.ruta = archivo.ruta;
    this.nombre = archivo.nombre;
    this.url = url;
    this.dispositivo = 'auto';
    this.presentacion = 'panel';
    this.zoom = 0;
    this.minimo = 0;
    this.casa = raiz.parentElement;
    const accion = (id, icono, titulo) => '<button type="button" data-pv="' + id + '" aria-label="' + titulo + '" title="' + titulo + '">' + IC[icono] + '</button>';
    const modos = Object.entries(DISPOSITIVOS_VP).map(([id,[nombre]]) =>
      '<button type="button" role="radio" data-equipo="' + id + '">' + nombre + '</button>').join('');
    raiz.innerHTML = '<div class="pv-barra">' +
      '<div class="pv-grupo" role="radiogroup" aria-label="Dispositivo">' + modos + '</div>' +
      '<div class="pv-grupo pv-medidas"><input aria-label="Ancho en píxeles" type="number" min="1" max="16384"><span>×</span><input aria-label="Alto en píxeles" type="number" min="1" max="16384"></div>' +
      '<div class="pv-grupo">' + accion('menos','menos','Reducir') + '<button type="button" data-pv="ajustar" title="Ajustar al espacio" aria-label="Ajustar al espacio"></button>' + accion('mas','mas','Ampliar') + '</div>' +
      '<div class="pv-grupo">' + accion('completa','encuadrar','Pantalla completa') + accion('ventana','abrir','Mover a otra ventana') +
      '<button class="oculto" data-pv="fuentes" type="button" title="Fuentes externas bloqueadas. Solicitar una copia local de Google Fonts">' + IC.descargar + ' Fuentes</button></div></div>' +
      '<div class="p-red-aviso desplazable oculto" role="alert"></div>' +
      '<div class="pv-area desplazable"><div class="pv-hoja"><iframe sandbox="allow-scripts allow-forms"></iframe></div></div>';
    this.marco = raiz.querySelector('iframe');
    this.marco.title = 'Vista previa de ' + this.nombre;
    this.area = raiz.querySelector('.pv-area');
    this.hoja = raiz.querySelector('.pv-hoja');
    this.campos = [...raiz.querySelectorAll('input')];
    this.equipos = [...raiz.querySelectorAll('[data-equipo]')];
    this.boton = id => raiz.querySelector('[data-pv="' + id + '"]');
    this.escuchar = e => {
      if (VP.html !== this || e.source !== this.marco.contentWindow) return;
      const m = e.data;
      if (m?.tipo !== 'indeev_vista_medida') return avisoDelVisor(e);
      if (this.dispositivo === 'auto' && !this.minimo && Number.isInteger(m.ancho)
          && m.viewport === this.ancho && m.ancho > m.viewport + 4) {
        this.minimo = Math.min(16384, Math.max(DISPOSITIVOS_VP.tablet[1], m.ancho));
        this.ajustar();
      }
      if (m.viewport === this.ancho) this.confirmar?.();
    };
    this.boton('completa').setAttribute('aria-pressed', 'false');
    this.observador = new ResizeObserver(() => {
      if (this.cuadro) return;
      this.cuadro = requestAnimationFrame(() => {
        this.cuadro = 0;
        if (VP.html === this) this.ajustar();
      });
    });
    this.observador.observe(this.area);
    window.addEventListener('message', this.escuchar);
    raiz.addEventListener('click', e => this.accion(e).catch(err => tostada(String(err))));
    raiz.addEventListener('keydown', e => {
      const pos = this.equipos.indexOf(e.target);
      if (pos !== -1 && ['ArrowRight','ArrowLeft','ArrowUp','ArrowDown'].includes(e.key)) {
        e.preventDefault();
        const inc = ['ArrowRight','ArrowDown'].includes(e.key) ? 1 : -1;
        const b = this.equipos[(pos + inc + this.equipos.length) % this.equipos.length];
        b.click(); b.focus();
      }
      if (e.key === 'Enter' && this.campos.includes(e.target)) e.target.blur();
    });
    for (const campo of this.campos) campo.addEventListener('change', () => {
      if (this.campos.every(c => c.value && c.validity.valid)) {
        this.elegir('personalizado', this.campos.map(c => c.valueAsNumber));
      } else {
        campo.value = campo === this.campos[0] ? this.ancho : this.alto;
      }
    });
    this.cargar();
  }

  cargar() {
    this.esperarMedida();
    this.minimo = 0;
    this.marco.src = this.url;
  }

  esperarMedida() {
    this.confirmar?.(false);
    this.lista = new Promise(resolve => {
      const plazo = setTimeout(() => this.confirmar?.(false), 5000);
      this.confirmar = (ok = true) => { clearTimeout(plazo); this.confirmar = null; resolve(ok); };
    });
  }

  elegir(id, medidas) {
    this.dispositivo = id;
    this.medidas = medidas || DISPOSITIVOS_VP[id].slice(1);
    this.minimo = this.zoom = 0;
    this.area.scrollTo(0, 0);
    this.ajustar();
  }

  ajustar() {
    const w = this.area.clientWidth, h = this.area.clientHeight;
    if (!w || !h) return;
    const [ancho, alto] = this.medidas || [];
    this.ancho = ancho || Math.max(this.minimo, w);
    this.alto = alto || (this.minimo > w ? Math.round(this.ancho * 10 / 16) : h);
    this.escala = this.zoom ? this.zoom / 100 : Math.min(1, w / this.ancho, h / this.alto);
    const f = this.marco.style;
    f.width = this.ancho + 'px';
    f.height = this.alto + 'px';
    f.transform = 'scale(' + this.escala + ')';
    this.hoja.style.width = Math.round(this.ancho * this.escala) + 'px';
    this.hoja.style.height = Math.round(this.alto * this.escala) + 'px';
    this.campos.forEach((c, i) => {
      if (c !== c.ownerDocument.activeElement) c.value = i ? this.alto : this.ancho;
    });
    this.equipos.forEach(b => {
      const on = b.dataset.equipo === this.dispositivo;
      b.setAttribute('aria-checked', String(on));
      b.tabIndex = on || (this.dispositivo === 'personalizado' && b === this.equipos[0]) ? 0 : -1;
    });
    this.boton('ajustar').textContent = Math.round(this.escala * 100) + '%';
    this.boton('ajustar').setAttribute('aria-pressed', String(!this.zoom));
  }

  cambiarZoom(paso) {
    this.zoom = paso ? Math.min(300, Math.max(10, Math.round((this.escala + paso) * 100))) : 0;
    this.ajustar();
  }

  async configurar(d) {
    if (this.raiz.classList.contains('oculto')) this.casa.querySelector('[data-modo="md"]').click();
    if (d.dispositivo) this.elegir(d.dispositivo);
    if (d.ancho && d.alto) this.elegir('personalizado', [d.ancho, d.alto]);
    if (d.zoom != null) this.zoom = d.zoom;
    this.ajustar();
    const fuentes = await invoke('vista_previa_fuentes', { url:this.url, guardar:false });
    if (VP.html !== this) return;
    this.pendientes = fuentes.pendientes;
    this.boton('fuentes').classList.toggle('oculto', !this.pendientes.length);
    if (d.fuentes === 'solicitar' && this.pendientes.length) await this.guardarFuentes();
    if (VP.html !== this) return;
    if (d.presentacion) await this.presentar(d.presentacion);
    const medidaRecibida = await this.lista;
    if (VP.html !== this) return;
    return { dispositivo:this.dispositivo, ancho:this.ancho, alto:this.alto,
      zoom:Math.round(this.escala * 100), ajuste:!this.zoom, presentacion:this.presentacion,
      fuentesPendientes:this.pendientes.length, medidaRecibida };
  }

  async guardarFuentes() {
    const b = this.boton('fuentes');
    if (b.disabled || !this.pendientes?.length) return;
    if (this.presentacion === 'completa') await this.presentar('ventana');
    if (this.ventana) await window.__TAURI__.window.getCurrentWindow().setFocus();
    const { boton } = await dialogo({
      titulo:'Guardar fuentes de Google',
      texto:'Indeev solicitará estas familias a Google Fonts y guardará una copia local. La vista se recargará. El HTML seguirá sin acceso a la red.\n\n' +
        this.pendientes.map(s => s.split('?')[1]).join('\n'),
      respetarBotones:true,
      botones:[{texto:'Guardar fuentes', valor:'guardar', clase:'primario'}, {texto:'Cancelar', valor:'cancelar'}],
    });
    if (boton !== 'guardar' || VP.html !== this) return;
    b.disabled = true;
    b.textContent = 'Descargando…';
    try {
      await invoke('vista_previa_fuentes', { url:this.url, guardar:true });
      if (VP.html !== this) return;
      this.pendientes = [];
      b.classList.add('oculto');
      VP.redBloqueada.intentos.clear();
      this.raiz.querySelector('.p-red-aviso').classList.add('oculto');
      this.cargar();
    } finally {
      b.disabled = false;
      b.innerHTML = IC.descargar + ' Fuentes';
    }
  }

  async accion(e) {
    const b = e.target.closest('button');
    if (!b || VP.html !== this) return;
    if (b.dataset.equipo) return this.elegir(b.dataset.equipo);
    switch (b.dataset.pv) {
      case 'menos': return this.cambiarZoom(-0.1);
      case 'mas': return this.cambiarZoom(0.1);
      case 'ajustar': return this.cambiarZoom(0);
      case 'ventana': return this.presentar(this.ventana ? 'panel' : 'ventana');
      case 'completa': return this.presentar(this.presentacion === 'completa' ? 'ventana' : 'completa');
      case 'fuentes': return this.guardarFuentes();
    }
    if (this.ventana && b.dataset.accion === 'p-red-externo') llamar('abrir', { ruta:this.ruta });
    if (this.ventana && b.dataset.accion === 'p-red-ocultar') {
      VP.redBloqueada.oculto = true;
      this.raiz.querySelector('.p-red-aviso').classList.add('oculto');
    }
  }

  async presentar(modo) {
    if (this.abriendo) throw new Error('La ventana todavía está abriendo.');
    if (modo === 'panel') return this.acoplar();
    if (!this.ventana) {
      this.abriendo = true;
      const etiqueta = 'visor-' + new URL(this.url).pathname.split('/')[1];
      const w = window.open('about:blank#' + etiqueta, '_blank', 'width=1120,height=800');
      try {
        if (!w) throw new Error('No se pudo abrir la ventana del visor.');
        const inicio = performance.now();
        do {
          await new Promise(resolve => setTimeout(resolve, 25));
          if (w.closed || VP.html !== this || performance.now() - inicio > 4000) throw new Error('La ventana del visor no está disponible.');
        } while (w.document.readyState !== 'complete' || !['about:blank#','about:blank%23'].some(s => w.document.URL === s + etiqueta));
        const doc = w.document;
        doc.title = this.nombre;
        doc.documentElement.lang = 'es';
        doc.body.className = 'pv-ventana';
        await Promise.all([...document.querySelectorAll('link[rel="stylesheet"]')].map(origen => new Promise((resolve, reject) => {
          const link = doc.createElement('link');
          const fallo = () => reject(new Error('No se pudo cargar el estilo del visor.'));
          const timer = setTimeout(fallo, 5000);
          link.rel = 'stylesheet';
          link.href = origen.href;
          link.onload = () => { clearTimeout(timer); resolve(); };
          link.onerror = () => { clearTimeout(timer); fallo(); };
          doc.head.append(link);
        })));
        if (VP.html !== this || w.closed) throw new Error('La vista cambió.');
        const tema = () => {
          doc.documentElement.dataset.skin = document.documentElement.dataset.skin;
          doc.documentElement.style.cssText = document.documentElement.style.cssText;
        };
        tema();
        this.tema = new MutationObserver(tema);
        this.tema.observe(document.documentElement, { attributes:true, attributeFilter:['style','data-skin'] });
        this.ventana = { w, etiqueta };
        this.presentacion = 'ventana';
        w.addEventListener('message', this.escuchar);
        doc.addEventListener('keydown', e => {
          if (e.key === 'Escape') this.presentar(this.presentacion === 'completa' ? 'ventana' : 'panel').catch(err => tostada(String(err)));
          if (e.metaKey && ['+','=','-','0'].includes(e.key)) {
            e.preventDefault();
            this.cambiarZoom(e.key === '0' ? 0 : e.key === '-' ? -0.1 : 0.1);
          }
        });
        this.mover(doc.body, true);
      } catch (err) {
        if (this.ventana) this.acoplar();
        else w?.close();
        throw err;
      } finally { this.abriendo = false; }
    }
    const etiqueta = this.ventana.etiqueta;
    await invoke('ventana_panel', { etiqueta, accion:'enfocar' });
    if (modo !== this.presentacion) {
      await invoke('ventana_panel', { etiqueta, accion:modo === 'completa' ? 'completa' : 'normal' });
      this.presentacion = modo;
      this.boton('completa').setAttribute('aria-pressed', String(modo === 'completa'));
    }
  }

  mover(destino, separada) {
    this.observador.disconnect();
    this.esperarMedida();
    destino.append(this.raiz);
    this.observador.observe(this.area);
    const boton = this.boton('ventana');
    boton.innerHTML = separada ? IC.volver : IC.abrir;
    boton.title = separada ? 'Volver al panel' : 'Mover a otra ventana';
    boton.setAttribute('aria-label', boton.title);
    this.boton('completa').setAttribute('aria-pressed', 'false');
    $('#panel').classList.toggle('oculto', separada);
    document.body.classList.toggle('con-panel', !separada);
    this.ajustar();
  }

  soltarVentana(cerrar) {
    const v = this.ventana;
    this.ventana = null;
    this.tema?.disconnect();
    if (v && !v.w.closed) {
      v.w.removeEventListener('message', this.escuchar);
      if (cerrar) invoke('ventana_panel', { etiqueta:v.etiqueta, accion:'cerrar' }).catch(() => v.w.close());
    }
  }

  acoplar(cerrar = true) {
    if (!this.ventana) return;
    this.presentacion = 'panel';
    this.mover(this.casa, false);
    this.soltarVentana(cerrar);
  }

  cerrar() {
    VP.html = null;
    VP.redBloqueada = null;
    this.confirmar?.(false);
    cancelAnimationFrame(this.cuadro);
    this.observador.disconnect();
    window.removeEventListener('message', this.escuchar);
    this.marco.remove();
    this.soltarVentana(true);
    invoke('vista_previa_revocar', { url:this.url }).catch(() => {});
  }
}

listen('panel-cerrado', ({ payload }) => {
  if (VP.html?.ventana?.etiqueta === payload) VP.html.acoplar(false);
});
