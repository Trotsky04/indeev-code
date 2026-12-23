/* Pestañas, paneles y vista dividida. */

const VISTAS = ['explorador', 'hilos', 'ajustes', 'skills', 'flujos', 'reuniones'];

function irA(tipo, opciones = {}) {
  if (typeof ocultarBarraSeleccion === 'function') ocultarBarraSeleccion();
  if (tipo !== 'reuniones' && E.vista.tipo === 'reuniones') cerrarAudioReunion();
  E.vista = { tipo, ...opciones };
  for (const v of VISTAS) $('#vista-' + v).classList.toggle('oculto', v !== tipo);
  if (tipo !== 'hilos') $('#barra-ramas-global')?.classList.add('oculto');
  if (tipo === 'explorador') pintarExplorador();
  if (tipo === 'ajustes') pintarAjustes(opciones.seccion);
  if (tipo === 'skills') pintarSkills();
  if (tipo === 'flujos') pintarFlujos(opciones.flujo);
  $('#lateral-reuniones').hidden = tipo !== 'reuniones';
  $('#lateral').classList.toggle('en-reuniones', tipo === 'reuniones');
  if (tipo === 'reuniones') mostrarReuniones(opciones);
  if (tipo === 'hilos') colocarPaneles();
  document.querySelectorAll('#pie-lateral [data-ir]').forEach((b) => b.classList.toggle('on', b.dataset.ir === tipo));
  pintarTiras();
  if (tipo !== 'reuniones') pintarLateral();
}

function crearPane(x) {
  const raiz = $('#plantilla-hilo').content.firstElementChild.cloneNode(true);
  raiz.dataset.hilo = x.id;
  const q = (s) => raiz.querySelector(s);
  x.ui = {
    raiz, mensajes: q('.mensajes'), lateral: q('.h-lateral'), titulo: q('.h-titulo'), ruta: q('.h-ruta'),
    proyecto: q('.h-proyecto'), acciones: q('.h-acciones'), barraRamas: q('.barra-ramas'), texto: q('textarea'), adjuntos: q('.adjuntos'),
    sugerencias: q('.sugerencias'), modelo: q('.sel-modelo'), esfuerzo: q('.sel-esfuerzo'), rapido: q('.b-rapido'),
    modo: q('.sel-modo'), autoCuota: q('.b-autocuota'), sesion: q('.b-sesion'), popSesion: q('.popover-sesion'),
    proveedor: q('.sel-proveedor'), enviar: q('.enviar'), estado: q('.estado'), aviso: q('.aviso'), caja: q('.caja'),
    microfono: q('.b-microfono'), medidorVoz: q('.voz-medidor'), audioEstado: q('.voz-estado'), provisionalVoz: q('.voz-insercion'),
    volverVoz: q('.voz-volver'), q5Voz: q('.voz-q5'),
  };
  if (typeof conectarDictado === 'function') conectarDictado(x);
  if (x.ui.autoCuota) {
    x.ui.autoCuota.onclick = () => typeof alternarAutoFailoverCuota === 'function' && alternarAutoFailoverCuota(x);
  }
  raiz.style.setProperty('--p', colorProyecto(typeof cwdProyectoVisual === 'function' ? cwdProyectoVisual(x) : x.cwd));
  raiz.classList.add('oculto');
  $('#vista-hilos').appendChild(raiz);

  const m = x.ui.mensajes;
  x.ui.irAbajo = q('.ir-abajo');
  x._gestoUsuarioTs = 0;
  let ultimoScrollTop = 0;
  let ultimoScrollHeight = 0;
  const marcarGestoArriba = () => { x._gestoUsuarioTs = performance.now(); };
  m.addEventListener('wheel', (e) => {
    if (e.deltaY < 0) marcarGestoArriba();
  }, { passive: true });
  let touchY0 = null;
  m.addEventListener('touchstart', (e) => { touchY0 = e.touches?.[0]?.clientY ?? null; }, { passive: true });
  m.addEventListener('touchmove', (e) => {
    const y = e.touches?.[0]?.clientY;
    if (touchY0 != null && y != null && y - touchY0 > 4) marcarGestoArriba();
  }, { passive: true });
  m.addEventListener('keydown', (e) => { if (['ArrowUp', 'PageUp', 'Home'].includes(e.key)) marcarGestoArriba(); });
  m.addEventListener('pointerdown', (e) => { if (e.target === m && e.offsetX >= m.clientWidth - 18) marcarGestoArriba(); });
  m.addEventListener('scroll', () => {
    if (!m.offsetParent) return;
    if (performance.now() < (x.scrollProgramado || 0)) {
      ultimoScrollTop = m.scrollTop;
      ultimoScrollHeight = m.scrollHeight;
      return;
    }
    const subio = m.scrollTop < ultimoScrollTop - 0.5 && m.scrollHeight >= ultimoScrollHeight - 1;
    ultimoScrollTop = m.scrollTop;
    ultimoScrollHeight = m.scrollHeight;
    const dist = m.scrollHeight - m.scrollTop - m.clientHeight;
    const gestoReciente = subio || (performance.now() - (x._gestoUsuarioTs || 0) < 1400);
    if (gestoReciente && dist > 28) {
      if (x.pegado) {
        x.pegado = false;
        pintarIrAbajo(x);
      }
      return;
    }
    if (dist <= 28 && !subio) {
      if (!x.pegado) {
        x.pegado = true;
        x.ui.irAbajo.classList.remove('nuevo');
        pintarIrAbajo(x);
      }
    }
  }, { passive: true });
  conectarObservadorScroll(x);
  x.ui.irAbajo.onclick = () => abajo(x, true, true);
  raiz.addEventListener('mousedown', () => {
    const grupo = mainDeHilo(x);
    if (grupo?.ventanaChat?.marco) {
      grupo.ramaVistaId = x.id;
      x.atencion = null;
      pintarGrupoPanel(grupo);
      return;
    }
    const tabId = typeof idTabRaiz === 'function' ? idTabRaiz(x) : x.id;
    const mRaiz = typeof mainDeHilo === 'function' ? mainDeHilo(x) : x;
    const limpiar = !!x.atencion;
    if (x.atencion) x.atencion = null;
    const cambioSub = !!(mRaiz && mRaiz.ramaVistaId !== x.id && !x.flujo);
    if (cambioSub) {
      mRaiz.ramaVistaId = x.id;
      if (typeof pintarBarraRamasGrupo === 'function') pintarBarraRamasGrupo(mRaiz);
    }
    if (E.activo !== tabId || cambioSub) {
      E.activo = tabId;
      marcarFoco();
      pintarTiras();
      if (limpiar || cambioSub) pintarLateral();
    } else if (limpiar) {
      pintarLateral();
      pintarTiras();
    }
  });
  x.ui.acciones.addEventListener('click', (e) => accionCabecera(x, e.target.closest('[data-accion]')?.dataset.accion, e));
  conectarRedactor(x);
  restaurarBorrador(x);
  if (typeof restaurarDictadoEnPane === 'function') restaurarDictadoEnPane(x);
  pintarCabeceraHilo(x);
}

function conectarObservadorScroll(x) {
  if (!x?.ui?.mensajes || typeof ResizeObserver === 'undefined') return;
  x._roScroll?.disconnect?.();
  const m = x.ui.mensajes;
  x._roScroll = new ResizeObserver(() => {
    if (!x.pegado || !m.offsetParent) return;
    if (performance.now() - (x._gestoUsuarioTs || 0) < 1400) return;
    x.scrollProgramado = performance.now() + 90;
    m.scrollTop = m.scrollHeight;
  });
  x._roScroll.observe(m);
  if (x.dom) x._roScroll.observe(x.dom);
}

async function accionCabecera(x, a, e) {
  if (!a) return;
  if (a === 'h-mover') return opcionDesacoplar(x)?.accion();
  if (a === 'h-mas') return abrirMenuMasHilo(x, e);
  if (a === 'h-rama-nueva') return typeof abrirModalNuevaRama === 'function' ? abrirModalNuevaRama(x) : null;
  if (a === 'h-rama-restaurar') return typeof restaurarRamaCerrada === 'function' ? restaurarRamaCerrada(x) : null;
  if (a === 'h-volver-main') {
    const m = typeof mainDeHilo === 'function' ? mainDeHilo(x) : null;
    if (m && (E.visibles || []).length <= 1 && typeof panelesRamasEnPantalla === 'function' && panelesRamasEnPantalla(m).length > 1 && typeof alternarDivisionRamas === 'function') {
      alternarDivisionRamas(m, false);
    }
    return typeof seleccionarRamaEnTab === 'function' ? seleccionarRamaEnTab(x, m?.id) : null;
  }
  if (a === 'h-ascender-rama') return typeof ascenderRamaAMain === 'function' ? ascenderRamaAMain(x) : null;
  if (a === 'h-int') return menuIntegraciones(e);
  if (a === 'h-minimizar') return minimizarHilo(x);
  if (a === 'h-cerrar') return cerrarHilo(x, { desdeCabecera: true });
  if (a === 'h-quitar') return quitarDeLaVista(typeof idTabRaiz === 'function' ? idTabRaiz(x) : x.id);
  if (a === 'h-quitar-rama') return typeof alternarPinRamaEnDivision === 'function' ? alternarPinRamaEnDivision(x, x.id) : null;
  if (a === 'h-sub') return alternarSubagentes(x);
  if (a === 'h-ctx') return typeof menuContextoHilo === 'function' ? menuContextoHilo(x, e) : (typeof alternarPopoverSesion === 'function' ? alternarPopoverSesion(x) : null);
  if (a === 'h-memoria') return typeof abrirModalMemoriaProyecto === 'function' ? abrirModalMemoriaProyecto(x, 'memorias') : null;
  if (a === 'h-diff') return typeof abrirDiffGit === 'function' ? abrirDiffGit(x.cwd, x) : null;
  if (a === 'h-worktree') return typeof menuWorktreeHilo === 'function' ? menuWorktreeHilo(x, e) : null;
  if (a === 'h-archivos') {
    const rutas = [...(x.archivosTocados || [])];
    if (!rutas.length) return;
    const r = e.target.closest('button').getBoundingClientRect();
    return abrirMenu(Math.max(8, r.left - 120), r.bottom + 6, rutas.map((ruta) => ({
      texto: corta(ruta),
      icono: 'ojo',
      accion: () => abrirVista(ruta.startsWith('/') || ruta.startsWith('~/') ? ruta.replace(/^~/, E.home) : `${x.cwd}/${ruta}`),
    })));
  }
  if (a === 'h-flujo') return x.flujo ? irA('flujos', { flujo: x.flujo.flujo }) : convertirAFlujo(x);
  if (a === 'h-iterm') {
    const nomTerm = nombreTerminalActiva();
    const esHibrida = x.conv && Object.keys(x.sesiones || {}).length > 1;
    if (esHibrida || x.estado !== 'inactivo') {
      const aviso = [
        esHibrida ? `Esta conversación combina varios proveedores: lo que avances en ${nomTerm} sobre la sesión nativa no quedará en el diario unificado.` : '',
        x.estado !== 'inactivo' ? `Para continuar en ${nomTerm} hay que cerrar primero la sesión activa en la app.` : '',
      ].filter(Boolean).join('\n\n');
      const r = await dialogo({ titulo: `Llevar a ${nomTerm}`, texto: aviso, botones: [{ texto: 'Cancelar', valor: null }, { texto: x.estado !== 'inactivo' ? `Cerrar y abrir en ${nomTerm}` : `Abrir en ${nomTerm}`, valor: 1, clase: 'primario' }] });
      if (!r.boton) return;
      if (x.estado !== 'inactivo') {
        x.cerradas.add(x.gen);

        await llamar('hilo_cerrar', { hilo: hiloIdDeMotor(x), conservarTerminales: true });
        x.estado = 'inactivo'; x.propio = false; pintarEstado(x); pintarLateral();
        await new Promise((r) => setTimeout(r, 400));
      }
    }
    const idNativo = x.sesiones?.[x.proveedor]?.id || x.sessionId;
    const usada = await llamar('abrir_iterm', { cwd: x.cwd, id: idNativo, archivo: x.archivo, proveedor: x.proveedor });
    tostada(`Abierto en ${usada || nomTerm} (${nombreProv(x)})`);
  }
}

function participantesPanel(m) {
  return [m, ...ramasDeMain(m).filter(r => !r.esSalaHost && !r.esSalaInvitado && !r.flujo && !r.efimero)];
}

function montarGrupoPanel(m, v) {
  const doc = v.doc;
  const barra = v.barra = doc.createElement('nav');
  barra.className = 'grupo-chat';
  barra.setAttribute('aria-label', 'Conversaciones de esta ventana');
  const pista = v.pista = doc.createElement('div');
  pista.className = 'grupo-pista desplazable';
  barra.appendChild(pista);
  const crear = (nombre, icono, accion) => {
    const b = doc.createElement('button');
    b.className = 'boton';
    b.type = 'button';
    b.innerHTML = IC[icono] + ' ' + esc(nombre);
    b.onclick = accion;
    barra.appendChild(b);
    return b;
  };
  const nueva = async modo => {
    if (v.creando || m.ventanaChat !== v) return;
    v.creando = true;
    try { await crearRamaEnHilo(m, { modo }); }
    catch (e) { tostada(String(e)); }
    finally { v.creando = false; }
  };
  crear('En blanco', 'nodoBlanco', () => nueva('blanco'));
  crear('Con contexto', 'rama', () => nueva('fork'));
  v.dividir = crear('Dividir', 'dividir', e => alternarDivisionRamas(m, e.shiftKey && m.divRamas?.activa ? 'sumar' : null));
  v.boton = crear('Volver a Indeev', 'volver', () => acoplarChat(m));
  doc.body.appendChild(barra);
  const marco = v.marco = doc.createElement('section');
  marco.id = 'vista-hilos';
  doc.body.appendChild(marco);
  conectarEnlacesPanel(doc, m);
  pintarGrupoPanel(m, true);
}

function pintarTextoPendienteDelPanel(h) {
  const m = h.texto;
  if (!m?._sucio || !m.el) return;
  m._sucio = false;
  if (typeof pintarMarkdownStreaming === 'function') pintarMarkdownStreaming(m.el, m.texto);
  else m.el.innerHTML = md(m.texto);
  m.el.classList.add('cursor');
}

function restaurarScrollPanel(h) {
  if (h._scrollPanel == null || !h.ui.mensajes.offsetParent) return;
  h.scrollProgramado = performance.now() + 90;
  h.ui.mensajes.scrollTop = h.pegado ? h.ui.mensajes.scrollHeight : h._scrollPanel;
  delete h._scrollPanel;
}

function pintarGrupoPanel(m, enfocar = false) {
  const v = m.ventanaChat;
  if (!v?.marco) return;
  const todos = participantesPanel(m);
  const activo = hiloActivoEnTab(m);
  if (!todos.includes(activo)) return acoplarChat(m);
  const paneles = panelesRamasEnPantalla(m);
  if (paneles.some(h => !todos.includes(h))) return acoplarChat(m);
  const vista = paneles.length > 1 ? paneles : [activo];
  const cfg = vista.length > 1 ? resolverConfigDivisionActiva('ramas', vista.length, m) : null;
  const marco = v.marco;
  marco.classList.toggle('dividida', !!cfg);
  marco.dataset.paneles = vista.length;
  marco.style.gridTemplateColumns = cfg ? cfg.cols.map(c => c + 'fr').join(' ') : '';
  marco.style.gridTemplateRows = cfg ? cfg.rows.map(r => r + 'fr').join(' ') : '';
  v.dividir.disabled = todos.length < 2;
  v.dividir.title = todos.length < 2 ? 'Crea una rama para dividir la vista' : 'Mayúsculas y clic para sumar una rama';
  if (v.dividida !== !!cfg) {
    v.dividida = !!cfg;
    v.dividir.innerHTML = cfg ? IC.volver + ' Reunir' : IC.dividir + ' Dividir';
  }
  const claves = new Set(todos.map(h => String(h.id)));
  for (const boton of [...v.pista.children]) if (!claves.has(boton.dataset.panel)) boton.remove();
  for (const h of todos) {
    const { raiz, mensajes } = h.ui;
    const pos = vista.indexOf(h);
    if (pos >= 0 && h.porCargar) cargarHistorial(h, h.porCargar);
    if ((raiz.parentElement !== marco || pos < 0) && mensajes.offsetParent) h._scrollPanel = mensajes.scrollTop;
    if (raiz.parentElement !== marco) marco.appendChild(raiz);
    raiz.classList.toggle('oculto', pos < 0);
    raiz.classList.toggle('enfocado', h === activo);
    raiz.style.order = pos;
    raiz.style.gridArea = pos >= 0 && cfg ? cfg.preset.areas[pos] : '';
    if (pos >= 0) {
      pintarTextoPendienteDelPanel(h);
      restaurarScrollPanel(h);
    }
    let b = v.pista.querySelector('[data-panel="' + h.id + '"]');
    if (!b) {
      b = v.doc.createElement('button');
      b.className = 'rama-pill';
      b.dataset.panel = h.id;
      b.type = 'button';
      b.onclick = e => seleccionarRamaEnTab(m, h.id, { sumar:e.shiftKey });
      v.pista.appendChild(b);
    }
    const nombre = h === m ? 'Principal' : h.ramaNombre;
    if (b.textContent !== nombre) b.textContent = nombre;
    b.title = h.titulo;
    b.classList.toggle('on', h === activo);
    b.setAttribute('aria-pressed', String(h === activo));
  }
  if (enfocar) {
    activo.ui.texto.focus({ preventScroll:true });
    ajustarTexto(activo);
  }
}

function opcionDesacoplar(x) {
  if (x.esRama && !x.esSalaHost && !x.esSalaInvitado) {
    const m = mainDeHilo(x);
    return m && m !== x && m.ramasIds?.includes(x.id) ? opcionDesacoplar(m) : null;
  }
  if (x.esRama || x.flujo || x.efimero || x.esSalaHost || x.esSalaInvitado || x.ventanaChat) return null;
  return { texto: 'Mover a otra ventana', icono: 'abrir', accion: () => desacoplarChat(x).catch((e) => tostada(String(e))) };
}

function acoplarChat(x, enfocar = true, cerrar = true) {
  const v = x.ventanaChat;
  if (!v) return;
  delete x.ventanaChat;
  v.observador?.disconnect();
  const todos = participantesPanel(x);
  for (const h of todos) {
    const { raiz, mensajes } = h.ui;
    if (mensajes.offsetParent) h._scrollPanel = mensajes.scrollTop;
    raiz.classList.add('oculto');
    $('#vista-hilos').appendChild(raiz);
  }
  v.barra?.remove();
  v.marco?.remove();
  if (cerrar) invoke('ventana_panel', { etiqueta: v.etiqueta, accion: 'cerrar' }).catch(() => {});
  if (enfocar) {
    mostrarHilo(x.id);
    hiloActivoEnTab(x).ui.texto.focus({ preventScroll:true });
    window.__TAURI__.window?.getCurrentWindow?.()?.setFocus().catch(() => {});
  }
}

listen('panel-cerrado', ({ payload }) => {
  const x = [...E.hilos.values()].find((h) => h.ventanaChat?.etiqueta === payload);
  if (x) acoplarChat(x, true, false);
});

async function desacoplarChat(x) {
  if (x.ventanaChat) return invoke('ventana_panel', { etiqueta: x.ventanaChat.etiqueta, accion: 'enfocar' });
  if (x.esRama || !opcionDesacoplar(x) || participantesPanel(x).length !== 1 + ramasDeMain(x).filter(r => !r.efimero).length) {
    throw new Error('Sólo puedes mover grupos de chat sin salas ni roles internos.');
  }
  const etiqueta = 'chat-' + crypto.randomUUID().replaceAll('-', '');
  const w = window.open('about:blank#' + etiqueta, '_blank', 'width=980,height=760');
  if (!w) throw new Error('No se pudo abrir la ventana. El chat sigue en Indeev.');
  const v = { etiqueta, doc: w.document };
  Object.defineProperty(x, 'ventanaChat', { value: v, configurable: true });
  try {
    const inicio = performance.now();
    while (x.ventanaChat === v) {
      await new Promise((resolve) => setTimeout(resolve, 25));
      if (w.closed || performance.now() - inicio > 4000) throw new Error('La ventana no terminó de abrirse.');
      const url = w.document.URL;
      if (w.document.readyState === 'complete' &&
          (url === 'about:blank#' + etiqueta || url === 'about:blank%23' + etiqueta)) break;
    }
    if (x.ventanaChat !== v) return;
    const doc = v.doc = w.document;
    doc.title = 'indeev-code';
    doc.documentElement.lang = document.documentElement.lang;
    doc.body.className = 'ventana-chat';
    const tema = () => {
      doc.documentElement.dataset.skin = document.documentElement.dataset.skin;
      doc.documentElement.style.cssText = document.documentElement.style.cssText;
    };
    tema();
    v.observador = new MutationObserver(tema);
    v.observador.observe(document.documentElement, { attributes: true, attributeFilter: ['data-skin', 'style'] });
    await Promise.all([...document.querySelectorAll('link[rel="stylesheet"]')].map((origen) =>
      new Promise((resolve, reject) => {
        const link = doc.createElement('link');
        const fallo = () => reject(new Error('No se pudo cargar el estilo de la ventana.'));
        const limite = setTimeout(fallo, 5000);
        link.rel = 'stylesheet';
        link.href = origen.href;
        link.onload = () => { clearTimeout(limite); resolve(); };
        link.onerror = () => { clearTimeout(limite); fallo(); };
        doc.head.appendChild(link);
      })));
    if (x.ventanaChat !== v) return;
    if (w.closed || w.document !== doc || !E.hilos.has(x.id)) throw new Error('Se cerró la ventana.');
    if (x.porCargar) cargarHistorial(x, x.porCargar);
    montarGrupoPanel(x, v);
    minimizarHilo(x);
  } catch (e) {
    if (x.ventanaChat === v) acoplarChat(x);
    throw e;
  }
}

function abrirMenuMasHilo(x, e) {
  if (!x) return;
  const mRaiz = typeof mainDeHilo === 'function' ? mainDeHilo(x) : x;
  const nCerradas = mRaiz && typeof ramasCerradasDeMain === 'function' ? ramasCerradasDeMain(mRaiz).length : 0;
  const items = [];
  const mover = opcionDesacoplar(x);
  if (mover) items.push(mover);
  if (!x.esRama && !x.flujo && !x.efimero) {
    items.push({
      texto: 'Nuevo subagente o Sala Compartida…',
      icono: 'rama',
      accion: () => typeof abrirModalNuevaRama === 'function' && abrirModalNuevaRama(x),
    });
  } else if (x.esRama) {
    items.push({
      texto: 'Volver al hilo Principal',
      icono: 'volver',
      accion: () => accionCabecera(x, 'h-volver-main', e),
    });
    if (!x.esSalaHost && !x.esSalaInvitado) {
      items.push({
        texto: 'Ascender a hilo Principal',
        icono: 'ascender',
        accion: () => typeof ascenderRamaAMain === 'function' && ascenderRamaAMain(x),
      });
    }
  }
  if (nCerradas > 0) {
    items.push({
      texto: `Reabrir subagente cerrado (${nCerradas})`,
      icono: 'recargar',
      atajo: '⌘⇧T',
      accion: () => typeof restaurarRamaCerrada === 'function' && restaurarRamaCerrada(mRaiz),
    });
  }
  if (!x.esSalaHost && !x.esSalaInvitado && !x.flujo && !x.efimero && typeof abrirModalMemoriaProyecto === 'function') {
    items.push({
      texto: 'Memoria y Mapa AST del proyecto',
      icono: 'archivo',
      accion: () => abrirModalMemoriaProyecto(x, 'memorias'),
    });
  }
  if (x.archivosTocados?.size > 0) {
    const rutas = [...x.archivosTocados];
    items.push({
      texto: `Archivos modificados (${rutas.length})`,
      icono: 'lapiz',
      accion: () => {
        const ruta0 = rutas[rutas.length - 1];
        abrirVista(ruta0.startsWith('/') || ruta0.startsWith('~/') ? ruta0.replace(/^~/, E.home) : `${x.cwd}/${ruta0}`);
      },
    });
  }
  if (x.gitInfo?.esGit && !x.esSalaHost && !x.esSalaInvitado && typeof abrirDiffGit === 'function') {
    items.push({
      texto: `Cambios Git del repositorio${x.gitInfo.cambios ? ` (± ${x.gitInfo.cambios})` : ''}`,
      icono: 'codigo',
      atajo: '⌘⇧D',
      accion: () => abrirDiffGit(x.cwd, x),
    });
  }
  items.push({
    texto: 'Integraciones y Llavero',
    icono: 'enlace',
    atajo: '⌘⇧I',
    accion: () => menuIntegraciones(e),
  });
  if (x.sessionId && provDe(x).iterm && !x.esRama) {
    items.push({
      texto: `Continuar en ${nombreTerminalActiva()}`,
      icono: 'terminal',
      accion: () => accionCabecera(x, 'h-iterm', e),
    });
  }
  if (!x.esRama) {
    items.push({
      texto: x.flujo ? `Abrir en editor de Flujo (${x.flujo.rol})` : 'Convertir chat a Flujo',
      icono: 'flujo',
      accion: () => accionCabecera(x, 'h-flujo', e),
    });
  }
  items.push('-');
  if (!x.flujo) {
    items.push({
      texto: 'Minimizar al árbol de proyectos',
      icono: 'minimizar',
      atajo: '⌥⌘M',
      accion: () => minimizarHilo(x),
    });
  }
  items.push({
    texto: x.esRama ? 'Archivar este subagente' : 'Cerrar pestaña',
    icono: 'cerrar',
    atajo: x.esRama ? '' : '⌘W',
    accion: () => cerrarHilo(x, { desdeCabecera: true }),
  });

  const anchor = e?.target?.closest?.('button');
  const z = typeof zoomActual === 'function' ? zoomActual() : 1;
  if (anchor) {
    const r = anchor.getBoundingClientRect();
    abrirMenu(Math.max(10, (r.right - 245) / z), (r.bottom + 6) / z, items);
  } else {
    abrirMenu((e?.clientX || 300) / z, (e?.clientY || 60) / z, items);
  }
}

const MAX_PANELES = 4;

const PRESETS_DIVISION = {
  'cols-2': {
    n: 2, etiqueta: 'Columnas 50 / 50',
    cols: [50, 50], rows: [100],
    areas: ['1 / 1 / 2 / 2', '1 / 2 / 2 / 3'],
    divisores: (c) => [{ eje: 'col', idx: 0, pos: c[0] }],
  },
  'foco-izq-2': {
    n: 2, etiqueta: 'Principal amplio (64 / 36)',
    cols: [64, 36], rows: [100],
    areas: ['1 / 1 / 2 / 2', '1 / 2 / 2 / 3'],
    divisores: (c) => [{ eje: 'col', idx: 0, pos: c[0] }],
  },
  'filas-2': {
    n: 2, etiqueta: 'Arriba / Abajo',
    cols: [100], rows: [50, 50],
    areas: ['1 / 1 / 2 / 2', '2 / 1 / 3 / 2'],
    divisores: (_, r) => [{ eje: 'fila', idx: 0, pos: r[0] }],
  },
  'foco-izq-3': {
    n: 3, etiqueta: 'Principal izq. + 2 apilados',
    cols: [54, 46], rows: [50, 50],
    areas: ['1 / 1 / 3 / 2', '1 / 2 / 2 / 3', '2 / 2 / 3 / 3'],
    divisores: (c, r) => [
      { eje: 'col', idx: 0, pos: c[0] },
      { eje: 'fila', idx: 0, pos: r[0], desdeX: c[0], hastaX: 100 },
    ],
  },
  'cols-3': {
    n: 3, etiqueta: '3 Columnas',
    cols: [33.33, 33.33, 33.34], rows: [100],
    areas: ['1 / 1 / 2 / 2', '1 / 2 / 2 / 3', '1 / 3 / 2 / 4'],
    divisores: (c) => [
      { eje: 'col', idx: 0, pos: c[0] },
      { eje: 'col', idx: 1, pos: c[0] + c[1] },
    ],
  },
  'foco-arr-3': {
    n: 3, etiqueta: 'Principal arriba + 2 abajo',
    cols: [50, 50], rows: [52, 48],
    areas: ['1 / 1 / 2 / 3', '2 / 1 / 3 / 2', '2 / 2 / 3 / 3'],
    divisores: (c, r) => [
      { eje: 'fila', idx: 0, pos: r[0] },
      { eje: 'col', idx: 0, pos: c[0], desdeY: r[0], hastaY: 100 },
    ],
  },
  'rejilla-4': {
    n: 4, etiqueta: 'Cuadrícula 2 × 2',
    cols: [50, 50], rows: [50, 50],
    areas: ['1 / 1 / 2 / 2', '1 / 2 / 2 / 3', '2 / 1 / 3 / 2', '2 / 2 / 3 / 3'],
    divisores: (c, r) => [
      { eje: 'col', idx: 0, pos: c[0] },
      { eje: 'fila', idx: 0, pos: r[0] },
    ],
  },
  'foco-izq-4': {
    n: 4, etiqueta: 'Principal izq. + 3 apilados',
    cols: [50, 50], rows: [33.33, 33.33, 33.34],
    areas: ['1 / 1 / 4 / 2', '1 / 2 / 2 / 3', '2 / 2 / 3 / 3', '3 / 2 / 4 / 3'],
    divisores: (c, r) => [
      { eje: 'col', idx: 0, pos: c[0] },
      { eje: 'fila', idx: 0, pos: r[0], desdeX: c[0], hastaX: 100 },
      { eje: 'fila', idx: 1, pos: r[0] + r[1], desdeX: c[0], hastaX: 100 },
    ],
  },
  'cols-4': {
    n: 4, etiqueta: '4 Columnas',
    cols: [25, 25, 25, 25], rows: [100],
    areas: ['1 / 1 / 2 / 2', '1 / 2 / 2 / 3', '1 / 3 / 2 / 4', '1 / 4 / 2 / 5'],
    divisores: (c) => [
      { eje: 'col', idx: 0, pos: c[0] },
      { eje: 'col', idx: 1, pos: c[0] + c[1] },
      { eje: 'col', idx: 2, pos: c[0] + c[1] + c[2] },
    ],
  },
};

function presetsParaN(n) {
  return Object.entries(PRESETS_DIVISION)
    .filter(([, p]) => p.n === n)
    .map(([id, p]) => ({ id, ...p }));
}

function iconoPresetDivision(id) {
  const figuras = {
    'cols-2': '<rect x="2.6" y="3.1" width="5.1" height="9.8" rx="1" fill="currentColor" fill-opacity=".22" stroke="none"/><path d="M8 2.5v11"/>',
    'foco-izq-2': '<rect x="2.6" y="3.1" width="7.2" height="9.8" rx="1" fill="currentColor" fill-opacity=".26" stroke="none"/><path d="M10.1 2.5v11"/>',
    'filas-2': '<rect x="2.6" y="3.1" width="10.8" height="4.6" rx="1" fill="currentColor" fill-opacity=".22" stroke="none"/><path d="M2 8h12"/>',
    'foco-izq-3': '<rect x="2.6" y="3.1" width="5.8" height="9.8" rx="1" fill="currentColor" fill-opacity=".26" stroke="none"/><path d="M8.7 2.5v11M8.7 8H14"/>',
    'cols-3': '<rect x="2.6" y="3.1" width="3.2" height="9.8" rx=".8" fill="currentColor" fill-opacity=".22" stroke="none"/><path d="M6 2.5v11M10 2.5v11"/>',
    'foco-arr-3': '<rect x="2.6" y="3.1" width="10.8" height="4.8" rx="1" fill="currentColor" fill-opacity=".26" stroke="none"/><path d="M2 8.2h12M8 8.2v5.3"/>',
    'rejilla-4': '<rect x="2.6" y="3.1" width="5.1" height="4.6" rx=".9" fill="currentColor" fill-opacity=".22" stroke="none"/><path d="M8 2.5v11M2 8h12"/>',
    'foco-izq-4': '<rect x="2.6" y="3.1" width="5.5" height="9.8" rx="1" fill="currentColor" fill-opacity=".26" stroke="none"/><path d="M8.4 2.5v11M8.4 6.2H14M8.4 9.8H14"/>',
    'cols-4': '<rect x="2.6" y="3.1" width="2.2" height="9.8" rx=".6" fill="currentColor" fill-opacity=".22" stroke="none"/><path d="M5 2.5v11M8 2.5v11M11 2.5v11"/>',
  }[id] || '<path d="M8 2.5v11"/>';
  return `<svg class="ic-v ic-preset-div" width="15" height="15" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.35"><rect x="2" y="2.5" width="12" height="11" rx="1.8"/>${figuras}</svg>`;
}

function normalizarPesosPista(arr, def) {
  if (!Array.isArray(arr) || arr.length !== def.length) return [...def];
  const nums = arr.map((v, i) => {
    const n = Number(v);
    return isFinite(n) && n >= 8 ? n : def[i];
  });
  const s = nums.reduce((a, b) => a + b, 0);
  if (s <= 0) return [...def];
  return nums.map((v) => Math.round((v / s) * 10000) / 100);
}

function resolverConfigDivisionActiva(modo, n, mainRamas = null) {
  const defPorN = { 2: 'cols-2', 3: 'foco-izq-3', 4: 'rejilla-4' };
  const guardadosMap = modo === 'ramas'
    ? (mainRamas?.divRamas?.presetPorN || {})
    : (pref('divChatsPreset', {}) || {});
  const cand = guardadosMap[n] || defPorN[n];
  const presetId = PRESETS_DIVISION[cand]?.n === n ? cand : defPorN[n];
  const preset = PRESETS_DIVISION[presetId];
  const pesosMap = modo === 'ramas'
    ? (mainRamas?.divRamas?.pesos || {})
    : (pref('divChatsPesos', {}) || {});
  const guardado = pesosMap[presetId] || {};
  const cols = normalizarPesosPista(guardado.cols, preset.cols);
  const rows = normalizarPesosPista(guardado.rows, preset.rows);
  return { presetId, preset, cols, rows };
}

function guardarPesosDivisionActiva(modo, presetId, cols, rows, mainRamas = null) {
  if (modo === 'ramas' && mainRamas) {
    const st = (mainRamas.divRamas ||= { activa: true, ids: [], presetPorN: {}, pesos: {} });
    (st.pesos ||= {})[presetId] = { cols, rows };
    if (typeof persistirMetadatosRamas === 'function') persistirMetadatosRamas(mainRamas);
    return;
  }
  const mapa = { ...(pref('divChatsPesos', {}) || {}) };
  mapa[presetId] = { cols, rows };
  fijarPref('divChatsPesos', mapa);
}

function fijarPresetDivisionChats(n, presetId) {
  if (!PRESETS_DIVISION[presetId] || PRESETS_DIVISION[presetId].n !== n) return;
  const mapa = { ...(pref('divChatsPreset', {}) || {}), [n]: presetId };
  fijarPref('divChatsPreset', mapa);
  colocarPaneles();
}

function restablecerPesosDivisionChats(presetId) {
  const mapa = { ...(pref('divChatsPesos', {}) || {}) };
  delete mapa[presetId];
  fijarPref('divChatsPesos', mapa);
  colocarPaneles();
}

function sincronizarDivisoresVistaHilos(vh, modo, cfg, mainRamas) {
  const existentes = [...vh.querySelectorAll(':scope > .vh-divisor')];
  if (!cfg) {
    for (const el of existentes) el.remove();
    return;
  }
  const divs = cfg.preset.divisores(cfg.cols, cfg.rows) || [];
  while (existentes.length > divs.length) {
    existentes.pop().remove();
  }
  for (let i = 0; i < divs.length; i++) {
    const d = divs[i];
    let el = existentes[i];
    if (!el) {
      el = document.createElement('div');
      vh.appendChild(el);
    }
    const activo = el.classList.contains('activo');
    el.className = `vh-divisor vh-div-${d.eje}${activo ? ' activo' : ''}`;
    el.dataset.vhEje = d.eje;
    el.dataset.vhIdx = String(d.idx);
    el.dataset.vhModo = modo;
    el.dataset.vhPreset = cfg.presetId;
    if (mainRamas) el.dataset.vhMain = String(mainRamas.id);
    else delete el.dataset.vhMain;
    el.title = 'Arrastra para ajustar el tamaño · doble clic para restablecer';
    if (d.eje === 'col') {
      el.style.left = `calc(${d.pos}% - 4px)`;
      el.style.top = `${d.desdeY ?? 0}%`;
      el.style.height = `${(d.hastaY ?? 100) - (d.desdeY ?? 0)}%`;
      el.style.width = '';
    } else {
      el.style.top = `calc(${d.pos}% - 4px)`;
      el.style.left = `${d.desdeX ?? 0}%`;
      el.style.width = `${(d.hastaX ?? 100) - (d.desdeX ?? 0)}%`;
      el.style.height = '';
    }
  }
}

function visibles() {
  const esOcultoDeTab = (h) => !h
    || h.minimizado
    || (typeof esHiloInternoDeFlujo === 'function' && esHiloInternoDeFlujo(h))
    || (typeof esHiloRama === 'function' && esHiloRama(h));
  E.visibles = (E.visibles || []).filter((id) => !esOcultoDeTab(E.hilos.get(id)));
  const act = E.activo != null ? E.hilos.get(E.activo) : null;
  if (act && typeof esHiloRama === 'function' && esHiloRama(act)) {
    E.activo = idTabRaiz(act);
  }
  const act2 = E.activo != null ? E.hilos.get(E.activo) : null;
  if (act2 && esOcultoDeTab(act2)) {
    E.activo = E.visibles[0] ?? null;
  } else if (act2 && !E.visibles.includes(E.activo)) {
    E.visibles = [...E.visibles.slice(0, MAX_PANELES - 1), E.activo];
  }
  return E.visibles;
}

function minimizarHilo(x) {
  const m = typeof mainDeHilo === 'function' ? mainDeHilo(x) : x;
  if (!m || (typeof esHiloInternoDeFlujo === 'function' && esHiloInternoDeFlujo(m))) return;
  m.minimizado = true;
  E.visibles = (E.visibles || []).filter((id) => id !== m.id);
  const rutaProy = proyectoDe(m.cwd);
  if (rutaProy && typeof expandirProyectoSesion === 'function') {
    expandirProyectoSesion(rutaProy);
  }
  const abiertosBarra = [...E.hilos.values()].filter((h) =>
    !h.minimizado
    && !(typeof esHiloInternoDeFlujo === 'function' && esHiloInternoDeFlujo(h))
    && !(typeof esHiloRama === 'function' && esHiloRama(h))
  );
  if (E.activo === m.id) {
    const enSplit = (E.visibles || []).find((id) => { const h = E.hilos.get(id); return h && !h.minimizado; });
    const antOk = E._anterior != null && abiertosBarra.some((h) => h.id === E._anterior) ? E._anterior : null;
    E.activo = enSplit ?? antOk ?? abiertosBarra[abiertosBarra.length - 1]?.id ?? null;
    if (E.activo != null && !(E.visibles || []).includes(E.activo)) E.visibles = [E.activo];
  }
  if (E.vista.tipo === 'hilos') {
    if (E.activo != null) {
      colocarPaneles();
    } else {
      const fls = typeof flujosParaTiras === 'function' ? flujosParaTiras() : [];
      if (fls.length && typeof abrirVisorFlujo === 'function') {
        pintarTiras(); pintarLateral(); recordarPestanas();
        if (!m.ventanaChat) tostada(`«${m.titulo}» minimizado al árbol de proyectos (sigue activo)`, 2200);
        return abrirVisorFlujo(fls[0].id);
      }
      pintarTiras(); pintarLateral(); recordarPestanas();
      if (!m.ventanaChat) tostada(`«${m.titulo}» minimizado al árbol de proyectos (sigue activo)`, 2200);
      return irA('explorador');
    }
  }
  pintarTiras();
  pintarLateral();
  recordarPestanas();
  if (!m.ventanaChat) tostada(`«${m.titulo}» minimizado al árbol de proyectos (sigue activo)`, 2200);
}

function mostrarHilo(id) {
  if (typeof ocultarBarraSeleccion === 'function') ocultarBarraSeleccion();
  const x = E.hilos.get(id);
  if (!x) return;
  const raiz = typeof mainDeHilo === 'function' ? mainDeHilo(x) : x;
  if (raiz?.ventanaChat) {
    if (raiz !== x) seleccionarRamaEnTab(raiz, x.id);
    if (!raiz.ventanaChat) return;
    return invoke('ventana_panel', { etiqueta: raiz.ventanaChat.etiqueta, accion: 'enfocar' })
      .catch(() => acoplarChat(raiz));
  }
  if (raiz?.minimizado) raiz.minimizado = false;
  if (x.atencion) x.atencion = null;
  if (x.porCargar) cargarHistorial(x, x.porCargar);
  if (typeof esHiloInternoDeFlujo === 'function' && esHiloInternoDeFlujo(x) && x.flujo?.flujo) {
    if (typeof abrirVisorFlujo === 'function') return abrirVisorFlujo(x.flujo.flujo, x.flujo.rol);
    return irA('flujos', { flujo: x.flujo.flujo });
  }
  if (typeof esHiloRama === 'function' && esHiloRama(x)) {
    return seleccionarRamaEnTab(x, x.id);
  }
  if (typeof hidratarRamasDeMain === 'function') hidratarRamasDeMain(x);
  const v = visibles();
  if (!v.includes(id)) {
    const i = v.indexOf(E.activo);
    if (i >= 0) v[i] = id; else E.visibles = [id];
  }
  E.activo = id;
  const vivo = typeof hiloActivoEnTab === 'function' ? hiloActivoEnTab(x) : x;
  if (vivo.porCargar) cargarHistorial(vivo, vivo.porCargar);
  irA('hilos');
  programarVisibilidadPestanas(true);
  pintarEstado(vivo);
  if (typeof pintarBarraRamasGrupo === 'function') pintarBarraRamasGrupo(x);
  if (typeof refrescarGitHilo === 'function') refrescarGitHilo(vivo);
  setTimeout(() => { ajustarTexto(vivo); vivo.ui.texto.focus(); }, 0);
}

function colocarPaneles() {
  const v = visibles();
  const vh = $('#vista-hilos');
  const panesMostrados = new Map();
  let modoDiv = 'unico';
  let mainUnico = null;

  if (v.length > 1) {
    modoDiv = 'chats';
    v.forEach((tabId, idx) => {
      const main = E.hilos.get(tabId);
      if (main?.porCargar) cargarHistorial(main, main.porCargar);
      const efectivo = (typeof hiloActivoEnTab === 'function' ? hiloActivoEnTab(main) : main) || main;
      if (efectivo) {
        if (efectivo.porCargar) cargarHistorial(efectivo, efectivo.porCargar);
        if (!efectivo.gitInfo && typeof refrescarGitHilo === 'function') refrescarGitHilo(efectivo);
        panesMostrados.set(efectivo.id, idx);
      }
    });
  } else if (v.length === 1) {
    mainUnico = E.hilos.get(v[0]);
    const subPanes = (mainUnico && typeof panelesRamasEnPantalla === 'function')
      ? panelesRamasEnPantalla(mainUnico)
      : [];
    if (subPanes.length > 1) {
      modoDiv = 'ramas';
      subPanes.slice(0, MAX_PANELES).forEach((h, idx) => {
        if (h.porCargar) cargarHistorial(h, h.porCargar);
        if (!h.gitInfo && typeof refrescarGitHilo === 'function') refrescarGitHilo(h);
        panesMostrados.set(h.id, idx);
      });
    } else if (mainUnico) {
      if (mainUnico.porCargar) cargarHistorial(mainUnico, mainUnico.porCargar);
      const efectivo = (typeof hiloActivoEnTab === 'function' ? hiloActivoEnTab(mainUnico) : mainUnico) || mainUnico;
      if (efectivo) {
        if (efectivo.porCargar) cargarHistorial(efectivo, efectivo.porCargar);
        if (!efectivo.gitInfo && typeof refrescarGitHilo === 'function') refrescarGitHilo(efectivo);
        panesMostrados.set(efectivo.id, 0);
      }
    }
  }

  const n = panesMostrados.size;
  const cfg = n > 1 ? resolverConfigDivisionActiva(modoDiv, n, mainUnico) : null;
  E._modoDivision = modoDiv;
  E._panesEnPantalla = new Set(panesMostrados.keys());

  for (const x of E.hilos.values()) {
    if (typeof esHiloInternoDeFlujo === 'function' && esHiloInternoDeFlujo(x)) {
      if (x.ui.raiz.parentElement === vh) x.ui.raiz.classList.add('oculto');
      continue;
    }
    if (mainDeHilo(x)?.ventanaChat?.marco) continue;
    if (x.ui.raiz.parentElement !== vh) vh.appendChild(x.ui.raiz);
    const orden = panesMostrados.has(x.id) ? panesMostrados.get(x.id) : -1;
    x.ui.raiz.classList.toggle('oculto', orden < 0);
    if (orden >= 0) {
      x.ui.raiz.style.order = orden;
      x.ui.raiz.style.gridArea = cfg ? (cfg.preset.areas[orden] || '') : '';
    } else {
      x.ui.raiz.style.gridArea = '';
    }
  }

  vh.classList.toggle('dividida', n > 1);
  vh.dataset.paneles = n;
  vh.dataset.modoDiv = modoDiv;
  if (cfg) {
    vh.dataset.preset = cfg.presetId;
    vh.style.gridTemplateColumns = cfg.cols.map((c) => `${c}fr`).join(' ');
    vh.style.gridTemplateRows = cfg.rows.map((r) => `${r}fr`).join(' ');
  } else {
    delete vh.dataset.preset;
    vh.style.gridTemplateColumns = '';
    vh.style.gridTemplateRows = '';
  }
  sincronizarDivisoresVistaHilos(vh, modoDiv, cfg, mainUnico);

  const base = [1, 1, 0.94, 0.88, 0.84][n] || 1;
  vh.style.setProperty('--zoom-panel', (base * pref('escalaDivision', 1)).toFixed(3));
  $('#tam-division').classList.toggle('oculto', n < 2);
  marcarFoco();
  for (const [hiloId] of panesMostrados) {
    const y = E.hilos.get(hiloId);
    if (!y) continue;
    if (y.ui?.mensajes && (!y.dom || y.ui.mensajes.firstChild !== y.dom || !y.dom.firstChild)) {
      pintarMensajes(y);
    }
    pintarTextoPendienteDelPanel(y);
    pintarCabeceraHilo(y);
    if (typeof pintarBarraRamasGrupo === 'function') pintarBarraRamasGrupo(y);
    restaurarScrollPanel(y);
    if (y.pegado) abajo(y);
  }
  if (n === 0) {
    $('#barra-ramas-global')?.classList.add('oculto');
  }
  recordarPestanas();
}

function marcarFoco() {
  const modo = E._modoDivision || 'unico';
  const totalPanes = E._panesEnPantalla?.size || (E.visibles || []).length;
  for (const x of E.hilos.values()) {
    const tabId = typeof idTabRaiz === 'function' ? idTabRaiz(x) : x.id;
    let enfocado = false;
    if (totalPanes > 1) {
      if (modo === 'ramas') {
        const m = typeof mainDeHilo === 'function' ? mainDeHilo(x) : x;
        const focoSub = typeof hiloActivoEnTab === 'function' ? hiloActivoEnTab(m) : m;
        enfocado = tabId === E.activo && focoSub?.id === x.id;
      } else {
        enfocado = tabId === E.activo;
      }
    }
    if (!mainDeHilo(x)?.ventanaChat?.marco) x.ui.raiz.classList.toggle('enfocado', enfocado);
  }
}

function hayDivisionInternaActiva() {
  if ((E.visibles || []).length > 1 || E.activo == null) return false;
  const m = E.hilos.get(E.activo);
  return !!(m && typeof panelesRamasEnPantalla === 'function' && panelesRamasEnPantalla(m).length > 1);
}

function alternarDivision(volverAUno) {
  const v = visibles();
  if (hayDivisionInternaActiva() && volverAUno) {
    const m = E.hilos.get(E.activo);
    if (m && typeof alternarDivisionRamas === 'function') alternarDivisionRamas(m, false);
    return;
  }
  if (volverAUno || v.length >= MAX_PANELES) { E.visibles = E.activo != null ? [E.activo] : []; return irA('hilos'); }
  const libres = [...E.hilos.keys()].filter((id) => {
    const h = E.hilos.get(id);
    return h
      && !h.minimizado
      && !(typeof esHiloInternoDeFlujo === 'function' && esHiloInternoDeFlujo(h))
      && !(typeof esHiloRama === 'function' && esHiloRama(h))
      && !v.includes(id);
  });
  if (!libres.length) return tostada(v.length > 1 ? 'Ya están a la vista todos tus chats abiertos' : 'Abre otro chat para verlos lado a lado');
  const sig = E._anterior && libres.includes(E._anterior) ? E._anterior : libres[libres.length - 1];
  E.visibles = [...v, sig];
  irA('hilos');
}

function abrirMenuDivisionChats(ev) {
  const v = visibles();
  const abiertos = [...E.hilos.values()].filter((h) =>
    !h.minimizado
    && !(typeof esHiloInternoDeFlujo === 'function' && esHiloInternoDeFlujo(h))
    && !(typeof esHiloRama === 'function' && esHiloRama(h))
  );
  const items = [];
  const mActivo = E.activo != null ? E.hilos.get(E.activo) : null;
  const ramasActivas = (v.length <= 1 && mActivo && typeof ramasDeMain === 'function') ? ramasDeMain(mActivo) : [];
  const enSplitRamas = hayDivisionInternaActiva();
  if (enSplitRamas && mActivo) {
    const subVisibles = panelesRamasEnPantalla(mActivo);
    const idsSub = new Set(subVisibles.map((p) => p.id));
    const nSub = subVisibles.length;
    const cfgSub = resolverConfigDivisionActiva('ramas', nSub, mActivo);
    items.push({ seccion: 'Distribución de subagentes' });
    for (const pr of presetsParaN(nSub)) {
      const esAct = pr.id === cfgSub.presetId;
      items.push({
        texto: pr.etiqueta,
        sub: esAct ? 'Actual' : '',
        activo: esAct,
        svg: iconoPresetDivision(pr.id),
        accion: () => typeof fijarPresetDivisionRamas === 'function' && fijarPresetDivisionRamas(mActivo, pr.id),
      });
    }
    items.push('-', { seccion: 'Subagentes en vista' });
    for (const sub of [mActivo, ...ramasActivas]) {
      const enPan = idsSub.has(sub.id);
      const nomSub = sub.esRama ? `#${sub.ramaIndice} ${sub.ramaNombre}` : `Principal · ${mActivo.titulo.slice(0, 28)}`;
      items.push({
        texto: nomSub,
        sub: enPan ? 'Visible' : 'Sumar',
        activo: enPan,
        icono: enPan ? 'check' : 'mas',
        accion: () => typeof alternarPinRamaEnDivision === 'function' && alternarPinRamaEnDivision(mActivo, sub.id),
      });
    }
    items.push(
      '-',
      { texto: 'Volver a 1 solo panel', atajo: '⌘⇧\\', icono: 'cerrar', accion: () => typeof alternarDivisionRamas === 'function' && alternarDivisionRamas(mActivo, false) },
      '-',
    );
  } else if (ramasActivas.length > 0 && mActivo) {
    items.push({ seccion: 'Dividir con subagente' });
    for (const pr of presetsParaN(2)) {
      items.push({
        texto: pr.etiqueta,
        svg: iconoPresetDivision(pr.id),
        accion: () => {
          const st = (mActivo.divRamas ||= { activa: false, ids: [], presetPorN: {}, pesos: {} });
          (st.presetPorN ||= {})[2] = pr.id;
          if (typeof alternarDivisionRamas === 'function') alternarDivisionRamas(mActivo, true);
        },
      });
    }
    items.push('-');
  }
  if (v.length > 1) {
    const cfg = resolverConfigDivisionActiva('chats', v.length, null);
    items.push({ seccion: `Distribución (${v.length} paneles)` });
    for (const pr of presetsParaN(v.length)) {
      const esAct = pr.id === cfg.presetId;
      items.push({
        texto: pr.etiqueta,
        sub: esAct ? 'Actual' : '',
        activo: esAct,
        svg: iconoPresetDivision(pr.id),
        accion: () => fijarPresetDivisionChats(v.length, pr.id),
      });
    }
    items.push(
      { texto: 'Restablecer proporciones', icono: 'recargar', accion: () => restablecerPesosDivisionChats(cfg.presetId) },
      '-',
    );
  } else if (abiertos.length > 1) {
    items.push({ seccion: 'Elegir distribución' });
    for (const pr of presetsParaN(Math.min(MAX_PANELES, Math.max(2, Math.min(2, abiertos.length))))) {
      items.push({
        texto: pr.etiqueta,
        svg: iconoPresetDivision(pr.id),
        accion: () => {
          const mapa = { ...(pref('divChatsPreset', {}) || {}), 2: pr.id };
          fijarPref('divChatsPreset', mapa);
          alternarDivision(false);
        },
      });
    }
    items.push('-');
  }

  if (abiertos.length) items.push({ seccion: 'Chats abiertos' });
  for (const h of abiertos.slice(0, 12)) {
    const enVista = v.includes(h.id);
    items.push({
      texto: h.titulo.slice(0, 42),
      sub: nombreCarpeta(proyectoDe(h.cwd)),
      activo: enVista,
      icono: enVista ? 'check' : 'mas',
      accion: () => {
        if (enVista) {
          if (v.length > 1) quitarDeLaVista(h.id);
        } else if (v.length < MAX_PANELES) {
          E.visibles = [...v, h.id];
          E.activo = h.id;
          irA('hilos');
        } else {
          tostada('Máximo 4 paneles en pantalla dividida');
        }
      },
    });
  }
  if (v.length > 1) {
    items.push('-', { texto: 'Volver a 1 solo chat (⌘⇧\\)', icono: 'cerrar', accion: () => alternarDivision(true) });
  }
  if (!items.length) return tostada('Abre al menos dos chats para dividir la pantalla');
  const btnAnchor = ev?.target?.closest?.('button') || $('#dividir-menu') || $('#dividir');
  const z = typeof zoomActual === 'function' ? zoomActual() : 1;
  const r = btnAnchor ? btnAnchor.getBoundingClientRect() : { right: 600, bottom: 44 };
  abrirMenu(Math.max(12, (r.right - 250) / z), (r.bottom + 6) / z, items);
}

function quitarDeLaVista(id) {
  E.visibles = visibles().filter((x) => x !== id);
  if (E.activo === id) E.activo = E.visibles[0] ?? null;
  irA('hilos');
}
function cambiarEscalaDivision(paso) {
  const v = paso === 0 ? 1 : Math.min(1.4, Math.max(0.6, Math.round((pref('escalaDivision', 1) + paso) * 100) / 100));
  fijarPref('escalaDivision', v);
  colocarPaneles();
  tostada(`Tamaño en la vista dividida: ${Math.round(v * 100)} %`, 1200);
}

const pistaPestanas = $('#tiras');
let cuadroPestanas = 0;
let revelarActiva = false;

function programarVisibilidadPestanas(revelar = false) {
  revelarActiva ||= revelar;
  if (cuadroPestanas) return;
  cuadroPestanas = requestAnimationFrame(() => {
    cuadroPestanas = 0;
    const t = pistaPestanas;
    const activa = revelarActiva ? t.querySelector('.tira.activa') : null;
    const ancho = t.clientWidth;
    if (activa && ancho) {
      const inicio = activa.offsetLeft;
      const fin = inicio + activa.offsetWidth;
      const scroll = t.scrollLeft;
      if (inicio < scroll || activa.offsetWidth > ancho) t.scrollLeft = inicio;
      else if (fin > scroll + ancho) t.scrollLeft = fin - ancho;
    }
    revelarActiva = false;
    t.classList.toggle('pestanas-hay-izquierda', t.scrollLeft > 1);
    t.classList.toggle('pestanas-hay-derecha', t.scrollLeft + ancho < t.scrollWidth - 1);
  });
}

pistaPestanas.addEventListener('scroll', () => programarVisibilidadPestanas(), { passive: true });
new ResizeObserver(() => programarVisibilidadPestanas(true)).observe(pistaPestanas);

const botonNuevaPestana = $('[data-tira="nuevo"]');
const botonModeloPestana = $('[data-tira="nuevo-menu"]');
botonNuevaPestana.innerHTML = IC.mas;
botonModeloPestana.innerHTML = IC.chevAbajo;
botonNuevaPestana.addEventListener('click', () => $('#nuevo').click());
botonModeloPestana.addEventListener('click', (e) => {
  if (typeof abrirMenuNuevoChatConModelo === 'function') abrirMenuNuevoChatConModelo(e);
});

function pintarTiras() {
  const t = pistaPestanas;
  if (t.querySelector('.tira.arrastrando')) {
    E._pintarTirasPendiente = true;
    return;
  }
  E._pintarTirasPendiente = false;
  const anterior = t.querySelector('.tira.activa');
  const cantidadAnterior = t.childElementCount;

  const tabActivo = typeof idTabRaiz === 'function' ? idTabRaiz(E.hilos.get(E.activo)) : E.activo;
  const enHilos = E.vista.tipo === 'hilos';
  const enFlujos = E.vista.tipo === 'flujos';
  const inicioActiva = !enHilos && !enFlujos;
  const inicio = `<button class="tira inicio${inicioActiva ? ' on activa' : ''}" data-tira="inicio" style="--p:var(--acento)" title="Explorar (⌘E)">${IC[E.vista.tipo === 'ajustes' ? 'ajustes' : E.vista.tipo === 'skills' ? 'skills' : 'explorar']}</button>`;

  const svgFlujoAnim = `<svg class="ic-flujo-anim" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round"><path class="fl-ln fl-ln-1" d="M5.2 7.3 10.8 4.2"/><path class="fl-ln fl-ln-2" d="M5.2 8.7 10.8 11.8"/><circle class="fl-nd fl-nd-0" cx="3.5" cy="8" r="1.8"/><circle class="fl-nd fl-nd-1" cx="12.5" cy="3.5" r="1.75"/><circle class="fl-nd fl-nd-2" cx="12.5" cy="12.5" r="1.75"/></svg>`;
  const tabsFlujos = (typeof flujosParaTiras === 'function' ? flujosParaTiras() : []).map((f) => {
    const st = typeof metricasFlujo === 'function' ? metricasFlujo(f) : { corriendo: 0, total: f.nodos.length, pausaCuota: 0, esperaPermiso: 0, vivo: false, luz: '' };
    const epActivo = !!(typeof FL_V2 !== 'undefined' && FL_V2.estados?.[f.id]?.activo);
    const activoFl = enFlujos && typeof FL !== 'undefined' && FL.sel === f.id;
    const estadoAnim = st.corriendo > 0 ? ' flujo-corriendo' : ((st.vivo || epActivo) ? ' flujo-vivo' : '');
    const pillHtml = st.pausaCuota > 0
      ? `${IC.reloj}<span>cuota</span>`
      : st.corriendo > 0
        ? esc(`${st.corriendo}/${st.total}`)
        : esc(`${st.total}`);
    return `<div class="tira flujo-tira${activoFl ? ' on activa' : ''}${estadoAnim}${st.esperaPermiso ? ' pendiente' : ''}" data-tira-flujo="${esc(f.id)}" style="--p:${colorProyecto(f.cwd)}" title="Flujo · ${esc(f.nombre)} (${st.corriendo} de ${st.total} nodos corriendo${epActivo ? ' · Endpoint HTTP activo' : ''})">
      <span class="t-flujo-ic">${svgFlujoAnim}</span>
      <span class="t-tit">${esc(f.nombre)}</span>
      <span class="t-flujo-pill${st.corriendo > 0 ? ' vivo' : ''}">${pillHtml}</span>
      <span class="luz ${st.luz}"></span>
      <button class="t-min" data-minimizar-flujo="${esc(f.id)}" title="Minimizar flujo al árbol de proyectos sin detenerlo (⌥⌘M)">${IC.minimizar}</button>
      <button class="t-cerrar" data-cerrar-flujo="${esc(f.id)}" title="Cerrar pestaña del flujo">${IC.cerrar}</button>
    </div>`;
  }).join('');

  const hilosUsuario = [...E.hilos.values()].filter((x) =>
    !x.minimizado
    && !(typeof esHiloInternoDeFlujo === 'function' && esHiloInternoDeFlujo(x))
    && !(typeof esHiloRama === 'function' && esHiloRama(x))
  );
  const tiras = hilosUsuario.map((x, i) => {
    const on = enHilos && (E.visibles || []).includes(x.id);
    const et = x.sessionId && etiquetaDe(x.sessionId);
    const wt = x.gitInfo?.esWorktree;
    const ramas = typeof ramasDeMain === 'function' ? ramasDeMain(x) : [];
    const activoSub = typeof hiloActivoEnTab === 'function' ? hiloActivoEnTab(x) : x;
    const luzGrupo = typeof claseLuzGrupoTab === 'function' ? claseLuzGrupoTab(x) : claseLuz(x);
    const pendGrupo = [x, ...ramas].some((h) => h.atencion || h.permisos?.size);
    return `<div class="tira${on ? ' on' : ''}${tabActivo === x.id && enHilos ? ' activa' : ''}${pendGrupo ? ' pendiente' : ''}" data-tira="${x.id}" style="--p:${colorProyecto(x.cwd)}" title="${esc(nombreCarpeta(proyectoDe(x.cwd)))}${wt ? ` (wt:${esc(x.gitInfo.rama || 'worktree')})` : ''} · ${esc(x.titulo)}${ramas.length ? ` (${ramas.length} rama${ramas.length > 1 ? 's' : ''})` : ''} · ${esc(provDe(activoSub).nombre)}${i < 9 ? `  (⌘${i + 1})` : ''}">
      ${insigniaAgente(agenteDe(null, activoSub))}
      <span class="t-proy">${esc(nombreCarpeta(proyectoDe(x.cwd)))}</span>
      ${wt ? `<span class="wt-marca" title="Aislado en git worktree">${IC.rama}</span>` : ''}
      <span class="t-tit">${esc(x.titulo)}</span>
      ${ramas.length ? `<span class="t-ramas-pill" title="${ramas.length} subagente${ramas.length > 1 ? 's' : ''} / rama${ramas.length > 1 ? 's' : ''} en esta pestaña">${IC.rama}${ramas.length}</span>` : ''}
      ${et ? `<span class="etiqueta" style="--c:${ETIQUETAS[et]}"></span>` : ''}
      <span class="luz ${luzGrupo}"></span>
      <button class="t-min" data-minimizar="${x.id}" title="Minimizar al árbol de proyectos sin cerrar proceso (⌥⌘M)">${IC.minimizar}</button>
      <button class="t-cerrar" data-cerrar="${x.id}" title="Cerrar (⌘W)">${IC.cerrar}</button>
    </div>`;
  }).join('');
  const htmlTiras = inicio + tabsFlujos + tiras;
  if (typeof reconciliarPistaHorizontal === 'function') {
    reconciliarPistaHorizontal(t, htmlTiras);
  } else {
    const sl = t.scrollLeft;
    t.innerHTML = htmlTiras;
    t.scrollLeft = sl;
  }
  const splitGlobal = (E.visibles || []).length > 1;
  const splitSub = hayDivisionInternaActiva();
  const tieneRamasActivas = tabActivo != null && typeof ramasDeMain === 'function' && ramasDeMain(E.hilos.get(tabActivo)).length > 0;
  $('#dividir').innerHTML = IC.dividir;
  $('#dividir').classList.toggle('on', splitGlobal || splitSub);
  $('#dividir').title = splitSub
    ? 'Salir de vista dividida de subagentes (⌘⇧\\)'
    : (splitGlobal ? 'Volver a un solo chat (⌘⇧\\) · ⇧-clic agrega otro panel' : 'Ver otro chat al lado (⌘\\) · hasta 4');
  const btnDivMenu = $('#dividir-menu');
  if (btnDivMenu) {
    btnDivMenu.innerHTML = IC.chevAbajo;
    btnDivMenu.classList.toggle('on', splitGlobal || splitSub);
    btnDivMenu.classList.toggle('oculto', hilosUsuario.length < 2 && !splitGlobal && !splitSub && !tieneRamasActivas);
  }
  programarVisibilidadPestanas(cantidadAnterior !== t.childElementCount || anterior !== t.querySelector('.tira.activa'));
  recordarPestanas();

  const pendientes = [...E.hilos.values()].reduce((n, x) => n + x.permisos.size + (x.atencion?.tipo === 'error' ? 1 : 0), 0);
  const wActual = window.__TAURI__?.window?.getCurrentWindow?.();
  const fnBadge = wActual?.setBadgeCount?.bind(wActual) || window.__TAURI__?.app?.setBadgeCount;
  if (typeof fnBadge === 'function') Promise.resolve(fnBadge(pendientes || undefined)).catch(() => {});
}

$('#tiras').addEventListener('click', (e) => {
  const mf = e.target.closest('[data-minimizar-flujo]');
  if (mf) { e.stopPropagation(); if (typeof minimizarTabFlujo === 'function') minimizarTabFlujo(mf.dataset.minimizarFlujo); return; }
  const cf = e.target.closest('[data-cerrar-flujo]');
  if (cf) { e.stopPropagation(); if (typeof cerrarTabFlujo === 'function') cerrarTabFlujo(cf.dataset.cerrarFlujo); return; }
  const tf = e.target.closest('[data-tira-flujo]');
  if (tf) { if (typeof abrirVisorFlujo === 'function') abrirVisorFlujo(tf.dataset.tiraFlujo); return; }
  const mn = e.target.closest('[data-minimizar]');
  if (mn) { e.stopPropagation(); const x = E.hilos.get(+mn.dataset.minimizar); if (x) minimizarHilo(x); return; }
  const c = e.target.closest('[data-cerrar]');
  if (c) { const x = E.hilos.get(+c.dataset.cerrar); if (x) cerrarHilo(x); return; }
  const t = e.target.closest('[data-tira]');
  if (!t) return;
  if (t.dataset.tira === 'inicio') return irA('explorador');
  const id = +t.dataset.tira;

  if (E.vista.tipo === 'hilos' && (E.visibles || []).length > 1 && E.visibles.includes(id)) {
    const h = E.hilos.get(id);
    if (h?.atencion) h.atencion = null;
    E.activo = id; marcarFoco(); pintarTiras(); pintarLateral(); h?.ui.texto.focus(); return;
  }
  if (E.activo !== id) E._anterior = E.activo;
  mostrarHilo(id);
});
$('#tiras').addEventListener('auxclick', (e) => {
  const t = e.target.closest('[data-tira]');
  if (e.button === 1 && t && E.hilos.has(+t.dataset.tira)) cerrarHilo(E.hilos.get(+t.dataset.tira));
});
$('#tiras').addEventListener('contextmenu', (e) => {
  const tf = e.target.closest('[data-tira-flujo]');
  if (tf && typeof flujoDe === 'function' && typeof menuFlujoLateral === 'function') {
    const fx = flujoDe(tf.dataset.tiraFlujo);
    if (fx) return menuFlujoLateral(e, fx);
  }
  const t = e.target.closest('[data-tira]');
  const x = t && E.hilos.get(+t.dataset.tira);
  if (!x) return;
  e.preventDefault();
  const items = [
    !(E.visibles || []).includes(x.id) && (E.visibles || []).length < MAX_PANELES && { texto: 'Abrir al lado', icono: 'dividir', accion: () => { E.visibles = [...visibles(), x.id]; E.activo = x.id; irA('hilos'); } },
    (E.visibles || []).length > 1 && E.visibles.includes(x.id) && { texto: 'Quitar de la vista', icono: 'cerrar', accion: () => quitarDeLaVista(x.id) },
    opcionDesacoplar(x),
    { texto: 'Minimizar al árbol de proyectos', icono: 'minimizar', atajo: '⌥⌘M', accion: () => minimizarHilo(x) },
    { texto: 'Duplicar / Bifurcar chat…', icono: 'chat', accion: () => duplicarChat(chatDeHilo(x)) },
    { texto: 'Cerrar el chat', icono: 'cerrar', atajo: '⌘W', accion: () => cerrarHilo(x) },
  ].filter(Boolean);
  const c = (x.conv && E.chats.find((c) => c.id === x.conv)) || (x.sessionId && E.chats.find((c) => c.id === x.sessionId));
  if (c) items.push('-', { texto: 'Más opciones del chat…', icono: 'chat', accion: () => menuChat(e, c) });
  abrirMenu(e.clientX, e.clientY, items);
});

$('#dividir').addEventListener('click', (e) => {
  if (hayDivisionInternaActiva()) {
    const m = E.hilos.get(E.activo);
    if (m && typeof alternarDivisionRamas === 'function') {
      return alternarDivisionRamas(m, e.shiftKey ? 'sumar' : false);
    }
  }
  alternarDivision(!e.shiftKey && visibles().length > 1);
});
$('#dividir-menu')?.addEventListener('click', (e) => abrirMenuDivisionChats(e));
$('#tam-division').addEventListener('click', (e) => { const b = e.target.closest('[data-tam]'); if (b) cambiarEscalaDivision(+b.dataset.tam); });

$('#vista-hilos').addEventListener('mousedown', (e) => {
  const div = e.target.closest('.vh-divisor');
  if (!div || e.button !== 0) return;
  e.preventDefault();
  const vh = $('#vista-hilos');
  const eje = div.dataset.vhEje;
  const idx = +div.dataset.vhIdx;
  const modo = div.dataset.vhModo || 'chats';
  const mainRamas = div.dataset.vhMain ? E.hilos.get(+div.dataset.vhMain) : null;
  const n = +(vh.dataset.paneles || 2);
  const cfg = resolverConfigDivisionActiva(modo, n, mainRamas);
  const cols = [...cfg.cols];
  const rows = [...cfg.rows];
  let movido = false;
  div.classList.add('activo');
  document.body.classList.add(eje === 'fila' ? 'arrastrando-fila' : 'arrastrando');

  const mover = (ev) => {
    const r = vh.getBoundingClientRect();
    if (!r.width || !r.height) return;
    const lista = eje === 'col' ? cols : rows;
    if (idx < 0 || idx + 1 >= lista.length) return;
    movido = true;
    const pctCursor = eje === 'col'
      ? ((ev.clientX - r.left) / r.width) * 100
      : ((ev.clientY - r.top) / r.height) * 100;
    const previoAcum = lista.slice(0, idx).reduce((a, b) => a + b, 0);
    const parTotal = lista[idx] + lista[idx + 1];
    const minTrack = Math.max(8, Math.min(15, parTotal * 0.35));
    const nuevoA = Math.min(parTotal - minTrack, Math.max(minTrack, Math.round((pctCursor - previoAcum) * 100) / 100));
    lista[idx] = nuevoA;
    lista[idx + 1] = Math.round((parTotal - nuevoA) * 100) / 100;
    vh.style.gridTemplateColumns = cols.map((c) => `${c}fr`).join(' ');
    vh.style.gridTemplateRows = rows.map((rw) => `${rw}fr`).join(' ');
    sincronizarDivisoresVistaHilos(vh, modo, { ...cfg, cols, rows }, mainRamas);
  };

  const soltar = () => {
    removeEventListener('mousemove', mover);
    removeEventListener('mouseup', soltar);
    removeEventListener('blur', soltar);
    div.classList.remove('activo');
    document.body.classList.remove('arrastrando', 'arrastrando-fila');
    if (movido) {
      guardarPesosDivisionActiva(modo, cfg.presetId, cols, rows, mainRamas);
      colocarPaneles();
    }
  };

  addEventListener('mousemove', mover);
  addEventListener('mouseup', soltar);
  addEventListener('blur', soltar, { once: true });
});

$('#vista-hilos').addEventListener('dblclick', (e) => {
  const div = e.target.closest('.vh-divisor');
  if (!div) return;
  const modo = div.dataset.vhModo || 'chats';
  const presetId = div.dataset.vhPreset;
  const mainRamas = div.dataset.vhMain ? E.hilos.get(+div.dataset.vhMain) : null;
  if (modo === 'ramas' && mainRamas?.divRamas?.pesos) {
    delete mainRamas.divRamas.pesos[presetId];
    if (typeof persistirMetadatosRamas === 'function') persistirMetadatosRamas(mainRamas);
    colocarPaneles();
  } else if (presetId) {
    restablecerPesosDivisionChats(presetId);
  }
  tostada('Proporciones restablecidas', 1300);
});
$('#nuevo').addEventListener('click', () => {
  const x = E.activo != null && E.hilos.get(E.activo);
  if (E.vista.tipo === 'hilos' && x) return nuevoHilo(x.cwd);
  if (E.vista.tipo === 'explorador' && X.sel) return nuevoHilo(X.sel);
  const ini = pref('carpetaInicio', '');
  if (ini) return nuevoHilo(ini.replace(/^~/, E.home));
  return elegirYNuevo();
});
$('#nuevo-elegir')?.addEventListener('click', (e) => {
  if (typeof abrirMenuNuevoChatConModelo === 'function') abrirMenuNuevoChatConModelo(e);
});

function moverPestana(id, antesDe) {
  const lista = [...E.hilos.entries()];
  const i = lista.findIndex(([k]) => k === id);
  if (i < 0) return;
  const [par] = lista.splice(i, 1);
  const j = antesDe == null ? lista.length : lista.findIndex(([k]) => k === antesDe);
  lista.splice(j < 0 ? lista.length : j, 0, par);
  E.hilos = new Map(lista);
  pintarTiras();
  programarVisibilidadPestanas(true);
}
$('#tiras').addEventListener('mousedown', (e) => {
  const t = e.target.closest('.tira[data-tira]');
  if (!t || e.button !== 0 || e.target.closest('[data-cerrar], [data-minimizar], [data-cerrar-flujo], [data-minimizar-flujo]') || isNaN(+t.dataset.tira)) return;
  const id = +t.dataset.tira, x0 = e.clientX;
  let arrastrando = false, fantasma = null, destino = null;
  const tiras = () => [...$('#tiras').querySelectorAll('.tira[data-tira]')].filter((el) => !isNaN(+el.dataset.tira));
  const mover = (ev) => {
    if (!arrastrando) {
      if (Math.abs(ev.clientX - x0) < 6) return;
      arrastrando = true;
      t.classList.add('arrastrando');
      fantasma = t.cloneNode(true); fantasma.classList.add('tira-fantasma');
      fantasma.style.width = `${t.offsetWidth}px`;
      document.body.appendChild(fantasma);
    }
    const r = t.getBoundingClientRect();
    fantasma.style.left = `${ev.clientX - (x0 - r.left)}px`; fantasma.style.top = `${r.top}px`;

    destino = null;
    for (const el of tiras()) {
      el.classList.remove('soltar-antes');
      const b = el.getBoundingClientRect();
      if (destino == null && el !== t && ev.clientX < b.left + b.width / 2) { destino = +el.dataset.tira; el.classList.add('soltar-antes'); }
    }
    $('#tiras').classList.toggle('soltar-final', destino == null);
  };
  const soltar = () => {
    removeEventListener('mousemove', mover); removeEventListener('mouseup', soltar);
    if (!arrastrando) {
      if (E._pintarTirasPendiente) pintarTiras();
      return;
    }
    fantasma?.remove(); t.classList.remove('arrastrando'); $('#tiras').classList.remove('soltar-final');
    tiras().forEach((el) => el.classList.remove('soltar-antes'));
    if (destino !== id) moverPestana(id, destino);
    else if (E._pintarTirasPendiente) pintarTiras();

    const anular = (ev) => { ev.stopPropagation(); ev.preventDefault(); };
    addEventListener('click', anular, { capture: true, once: true });
    setTimeout(() => removeEventListener('click', anular, true), 50);
  };
  addEventListener('mousemove', mover); addEventListener('mouseup', soltar);
});
