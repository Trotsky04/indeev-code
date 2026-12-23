/* Lista y estado de reuniones. */

'use strict';

const REUNIONES = { elementos: [], buscar: '', cursor: null, listaId: 0, consulta: 0, ficha: null,
  creando: null, error: '', errorLista: '', cuadro: null, peticion: null, pagina: null };
const REUNION_LIMITE = 40;
const REUNION_ESTADOS = { borrador: 'Borrador', grabando: 'Grabando', pausada: 'Pausada', interrumpida: 'Interrumpida', guardada: 'Guardada' };
const reunionVisible = () => E.vista.tipo === 'reuniones';
const destinoReunion = (f) => f.destino?.tipo === 'proyecto'
  ? (f.proyectoDisponible === false ? 'Proyecto no disponible' : f.destino.ruta) : 'Mis notas';
const tramosOrdenados = (mapa) => [...mapa.values()].sort(ordenVoz);
const claveTramoVoz = (t) => JSON.stringify([t.sesionId, t.tramoId]);
const sesionDeReunion = (id) => mismoDestinoVoz(VOZ.sesion?.destino, { tipo: 'reunion', reunionId: id }) ? VOZ.sesion : null;

function mostrarReuniones(opciones) {
  if (!REUNIONES.iniciada) conectarReuniones();
  void cargarListaReuniones();
  if (opciones.reunionId) void abrirReunion(opciones.reunionId);
  if (opciones.nueva) nuevaReunion(opciones.ruta);
  void disponibilidadReuniones();
  programarPintadoReunion();
}

async function cargarListaReuniones({ mas = false } = {}) {
  if (mas && !REUNIONES.cursor) return;
  const id = ++REUNIONES.listaId;
  const { buscar, cursor } = REUNIONES;
  REUNIONES.errorLista = '';
  try {
    const pagina = await invoke('reunion_listar', { ...(buscar && { buscar }), ...(mas && { cursor }), limite: REUNION_LIMITE });
    if (id !== REUNIONES.listaId) return;
    REUNIONES.elementos = mas ? [...REUNIONES.elementos, ...(pagina?.items || [])] : (pagina?.items || []);
    REUNIONES.cursor = pagina?.cursor;
  } catch (e) { if (id === REUNIONES.listaId) REUNIONES.errorLista = errorVoz(e).texto; }
  programarPintadoReunion();
}

async function abrirReunion(reunionId) {
  cerrarAudioReunion();
  const consulta = ++REUNIONES.consulta;
  REUNIONES.creando = null;
  REUNIONES.error = '';
  REUNIONES.ficha = null;
  REUNIONES.pagina = { desde: 0, anteriores: [], tramos: new Map(), hayMas: false, ultima: 0, lectura: 0 };
  programarPintadoReunion();
  try {
    const ficha = await invoke('reunion_detalle', { reunionId });
    if (consulta !== REUNIONES.consulta || ficha?.reunionId !== reunionId) return;
    REUNIONES.ficha = ficha;
    REUNIONES.pestana = ficha.estado === 'guardada' ? 'minuta' : 'transcripcion';
    REUNIONES.minuta = null;
    REUNIONES.picos = null;
    if (ficha.estado === 'guardada') void leerMinutaReunion(ficha.reunionId);
    await cargarTramosReunion({ desde: 0 });
    const pagina = REUNIONES.pagina;
    if (consulta === REUNIONES.consulta && pagina && reunionVisible() && ficha.estado !== 'guardada') {
      pagina.navegando = true;
      try {
        while (REUNIONES.pagina === pagina && pagina.hayMas) {
          const anterior = pagina.ultima;
          await cargarTramosReunion();
          if (pagina.ultima <= anterior) break;
        }
      } finally {
        pagina.navegando = false;
        programarPintadoReunion();
      }
    }
    if (consulta !== REUNIONES.consulta) return;
    estadoCapturaReunion(sesionDeReunion(reunionId));
  } catch (e) { if (consulta === REUNIONES.consulta) REUNIONES.error = errorVoz(e).texto; }
  programarPintadoReunion();
}

async function cargarTramosReunion({ desde, atras = false } = {}) {
  const { ficha, pagina } = REUNIONES;
  if (!ficha || !pagina) return;
  const previa = pagina.desde;
  const cambiar = desde === undefined;
  if (cambiar && (atras ? !pagina.anteriores.length : !pagina.hayMas || pagina.ultima <= previa)) return;
  desde ??= atras ? pagina.anteriores.at(-1) : pagina.ultima;
  const lectura = ++pagina.lectura;
  try {
    const r = await invoke('reunion_tramos', { reunionId: ficha.reunionId, desde, limite: REUNION_LIMITE });
    if (!r || REUNIONES.pagina !== pagina || lectura !== pagina.lectura) return;
    const borde = r.tramos?.at(-1)?.orden ?? desde;
    const vivos = desde === previa && !r.hayMas ? tramosOrdenados(pagina.tramos).filter((t) => t.orden > borde) : [];
    pagina.tramos = new Map([...(r.tramos || []), ...vivos].slice(0, REUNION_LIMITE).map((t) => [claveTramoVoz(t), t]));
    pagina.ultima = tramosOrdenados(pagina.tramos).at(-1)?.orden ?? desde;
    pagina.hayMas = !!r.hayMas || (r.tramos?.length || 0) + vivos.length > REUNION_LIMITE;
    pagina.desde = desde;
    if (cambiar) { if (atras) pagina.anteriores.pop(); else pagina.anteriores.push(previa); }
  } catch (e) { if (REUNIONES.pagina === pagina) REUNIONES.error = errorVoz(e).texto; }
  programarPintadoReunion();
}

async function cargarTramosPreviosReunion() {
  const { ficha, pagina } = REUNIONES;
  if (!ficha || !pagina?.anteriores.length || pagina.navegando || pagina.cargandoPrevios) return;
  const desde = pagina.anteriores.at(-1), hasta = pagina.desde;
  pagina.cargandoPrevios = true;
  try {
    const r = await invoke('reunion_tramos', { reunionId: ficha.reunionId, desde, limite: REUNION_LIMITE });
    if (!r || REUNIONES.pagina !== pagina || pagina.desde !== hasta) return;
    pagina.anteponer = $('#reunion-transcripcion').scrollHeight;
    pagina.anteriores.pop();
    pagina.desde = desde;
    for (const t of r.tramos || []) if (t.orden <= hasta) pagina.tramos.set(claveTramoVoz(t), t);
    programarPintadoReunion();
  } catch (e) { if (REUNIONES.pagina === pagina) mostrarErrorReunion(e); }
  finally { pagina.cargandoPrevios = false; }
}

async function recuperarTramosReunion(reunionId, desde) {
  const { ficha, pagina } = REUNIONES;
  if (ficha?.reunionId !== reunionId || !pagina) return true;
  desde = Math.max(desde ?? pagina.ultima, pagina.desde);
  if (pagina.hayMas && desde > pagina.ultima) return true;
  const lectura = pagina.lectura;
  try {
    const r = await invoke('reunion_tramos', { reunionId, desde, limite: REUNION_LIMITE });
    if (!r || REUNIONES.pagina !== pagina) return false;
    if (pagina.lectura !== lectura) return true;
    for (const t of r.tramos || []) incorporarTramoReunion(pagina, t);
    pagina.hayMas ||= !!r.hayMas;
    return true;
  } catch (e) {
    if (REUNIONES.pagina === pagina) REUNIONES.error = errorVoz(e).texto;
    return false;
  }
}

function incorporarTramoReunion(pagina, t) {
  if (t.orden <= pagina.desde || (pagina.hayMas && t.orden > pagina.ultima)) return;
  const clave = claveTramoVoz(t);
  if (pagina.tramos.has(clave)) return;
  if (pagina.tramos.size >= REUNION_LIMITE && (!reunionVisible() || REUNIONES.ficha?.estado === 'guardada')) {
    pagina.hayMas = true;
    return;
  }
  pagina.tramos.set(clave, t);
  pagina.ultima = Math.max(pagina.ultima, t.orden);
}

function aplicarTramoReunion(ev) {
  const s = VOZ.sesion;
  const previo = s.provisionales.find((t) => t.tramoId === ev.tramoId);
  if (previo ? previo.revision >= ev.revision : ev.orden <= (s.ordenFinal || 0)) return;
  const pagina = REUNIONES.ficha?.reunionId === ev.destino.reunionId && REUNIONES.pagina;
  if (pagina?.tramos?.has(claveTramoVoz(ev))) return;
  s.provisionales = s.provisionales.filter((t) => t.tramoId !== ev.tramoId);
  if (!ev.final) s.provisionales.push(ev);
  else {
    s.ordenFinal = Math.max(s.ordenFinal || 0, ev.orden);
    if (pagina) incorporarTramoReunion(pagina, ev);
  }
}

function estadoCapturaReunion(s) {
  if (!s || REUNIONES.ficha?.reunionId !== s.destino.reunionId || REUNIONES.ficha.estado === 'guardada') return;
  if (vozActiva(s)) REUNIONES.ficha.estado = 'grabando';
  else if (s.estado === 'interrumpida') {
    REUNIONES.ficha.estado = 'interrumpida';
    if (s.motivo) REUNIONES.ficha.motivo = s.motivo;
  }
  if (s.duracionMs != null) REUNIONES.ficha.duracionMs = s.duracionMs;
  if (!vozActiva(s) && !REUNIONES.peticion) {
    const ficha = REUNIONES.ficha;
    void invoke('reunion_detalle', { reunionId: ficha.reunionId }).then((nueva) => {
      if (nueva?.reunionId === ficha.reunionId && REUNIONES.ficha === ficha && !vozActiva(sesionDeReunion(ficha.reunionId))) {
        REUNIONES.ficha = nueva;
        programarPintadoReunion();
      }
    }).catch(() => {});
  }
}

async function crearReunion(titulo, participantes, destino, grabar = false) {
  titulo = titulo.trim();
  if (!titulo || REUNIONES.peticion) return;
  const formulario = REUNIONES.creando;
  REUNIONES.peticion = { accion: 'crear' };
  REUNIONES.error = '';
  programarPintadoReunion();
  try {
    const ficha = await invoke('reunion_crear', { titulo, participantes, destino });
    if (REUNIONES.creando === formulario && ficha?.reunionId) {
      if ($('#reunion-hoja').open) $('#reunion-hoja').close();
      await abrirReunion(ficha.reunionId);
      if (grabar && REUNIONES.ficha?.reunionId === ficha.reunionId) {
        REUNIONES.peticion = null;
        await accionReunion('reanudar', REUNIONES.ficha);
      }
    }
    void cargarListaReuniones();
  } catch (e) { REUNIONES.error = errorVoz(e).texto; }
  finally { REUNIONES.peticion = null; programarPintadoReunion(); }
}

async function accionReunion(accion, ficha) {
  if (!ficha?.reunionId || REUNIONES.peticion || VOZ.apertura) return;
  const { reunionId } = ficha;
  const sesion = sesionDeReunion(reunionId);
  if (accion === 'pausar' && !vozActiva(sesion)) return;
  REUNIONES.peticion = { accion, reunionId };
  REUNIONES.error = '';
  REUNIONES.ocupada = false;
  if (accion === 'reanudar') VOZ.apertura = true;
  programarPintadoReunion();
  const clave = JSON.stringify([reunionId, accion]);
  try {
    if (VOZ.lectura) await VOZ.lectura;
    await escucharVoz();
    let solicitud;
    if (accion === 'pausar') solicitud = { reunionId, sesionId: sesion.sesionId };
    else {
      const operaciones = E.datos.operacionesReunion ||= {};
      solicitud = operaciones[clave] ||= { reunionId, operacionId: crypto.randomUUID(), ...(accion === 'reanudar' && opcionesVoz()) };
      await guardar(true, { confirmar: true });
    }
    const r = accion === 'pausar' ? await invoke('reunion_pausar', { reunionId, sesionId: solicitud.sesionId }) :
      accion === 'reanudar' ? await invoke('reunion_reanudar', { ...solicitud }) : await invoke('reunion_guardar', { ...solicitud });
    if (!r || (accion === 'reanudar' ? !r.sesionId || !mismoDestinoVoz(r.destino, { tipo: 'reunion', reunionId })
      : r.reunionId !== reunionId)) throw new Error('Acuse de reunión incompatible');
    if (accion === 'reanudar') {
      await recuperarVoz(r);
      await ponerseAlDiaVoz();
      if (!vozActiva()) estadoCapturaReunion(VOZ.sesion);
      else if (REUNIONES.ficha?.reunionId === reunionId) REUNIONES.ficha.estado = 'grabando';
    } else {
      if (sesion && mismaSesionVoz(VOZ.sesion, sesion)) {
        await seguirVoz();
        if (mismaSesionVoz(VOZ.sesion, sesion)) {
          VOZ.sesion = { ...VOZ.sesion, estado: 'cerrada', provisionales: [] };
        }
      }
      if (REUNIONES.ficha?.reunionId === reunionId) {
        REUNIONES.ficha = { ...REUNIONES.ficha, ...r };
        if (accion === 'guardar') {
          const final = await invoke('reunion_detalle', { reunionId }).catch(() => null);
          if (REUNIONES.ficha?.reunionId === reunionId && final?.reunionId === reunionId &&
              final.estado === 'guardada' && (final.revision ?? r.revision) >= r.revision) REUNIONES.ficha = final;
        }
        await recuperarTramosReunion(reunionId);
        if (accion === 'guardar') {
          REUNIONES.pestana = 'minuta';
          void leerMinutaReunion(reunionId);
          if (reunionVisible()) abrirDialogoReunion('minuta');
        }
      }
    }
    if (accion !== 'pausar') {
      delete E.datos.operacionesReunion[clave];
      void guardar(true);
    }
    void cargarListaReuniones();
  } catch (e) {
    const { codigo, texto } = errorVoz(e);
    REUNIONES.error = texto;
    REUNIONES.errorAccion = errorVoz(e).accion;
    REUNIONES.ultimoIntento = () => accionReunion(accion, REUNIONES.ficha);
    if (codigo === 'MICRO_OCUPADO') { REUNIONES.ocupada = true; await seguirVoz(); }
    if (['CONFLICTO_ID', 'OPERACION_SUPERADA', 'MODELO_AUSENTE', 'IDIOMA_NO_ADMITIDO'].includes(codigo) && E.datos.operacionesReunion?.[clave]) {
      delete E.datos.operacionesReunion[clave];
      void guardar(true);
    }
  } finally {
    REUNIONES.peticion = null;
    if (accion === 'reanudar') VOZ.apertura = false;
    programarPintadoReunion();
  }
}

function nuevaReunion(ruta) {
  cerrarAudioReunion();
  REUNIONES.consulta++;
  REUNIONES.error = '';
  REUNIONES.creando = { destino: ruta ? { tipo: 'proyecto', ruta } : { tipo: 'mis_notas' }, participantes: [] };
  $('#reunion-form').reset();
  const f = REUNIONES.creando;
  const sugerido = new Intl.DateTimeFormat('es-MX', { weekday:'long', day:'numeric', hour:'2-digit', minute:'2-digit' }).format(new Date());
  f.tituloInicial = 'Reunión del ' + sugerido;
  f.destinoInicial = f.destino;
  $('#reunion-titulo').placeholder = f.tituloInicial;
  $('#reunion-personas').replaceChildren();
  $('#reunion-personas').hidden = true;
  pintarParticipantesReunion(f);
  pintarMotorHojaReunion();
  pintarModoHojaReunion();
  $('#reunion-elige-proyecto').hidden = true;
  aplicarDestinoReunion(f, f.destino);
  const hoja = $('#reunion-hoja');
  if (!hoja.open) hoja.showModal();
  programarPintadoReunion();
  requestAnimationFrame(() => $('#reunion-titulo').focus());
  void sugerirParticipantes('');
}

let idSugerenciasReunion = 0;
async function sugerirParticipantes(buscar) {
  const id = ++idSugerenciasReunion;
  const r = await invoke('reunion_participantes', { buscar, limite: 12 }).catch(() => null);
  if (id !== idSugerenciasReunion || !REUNIONES.creando) return;
  const menu = $('#reunion-personas');
  const opciones = (r?.items || []).slice(0, 8);
  menu.replaceChildren(...opciones.map((persona) => pintarSugerenciaReunion(persona, buscar)));
  menu.hidden = !opciones.length;
}

function agregarParticipanteReunion() {
  const entrada = $('#reunion-persona'), nombre = entrada.value.trim();
  const f = REUNIONES.creando;
  if (!nombre || !f || REUNIONES.peticion) return;
  editarChipsReunion(f, 'Enter', nombre);
  entrada.value = '';
  entrada.focus();
  pintarParticipantesReunion(f);
}

function pintarParticipantesReunion(f) {
  $('#reunion-participantes').replaceChildren(...f.participantes.map((nombre, i) => {
    const b = chipPersonaReunion(nombre, 'button');
    b.type = 'button';
    b.append(iconoD6('cerrar'));
    b.title = 'Quitar a ' + nombre;
    b.setAttribute('aria-label', 'Quitar participante ' + nombre);
    b.onclick = () => { f.participantes.splice(i, 1); pintarParticipantesReunion(f); $('#reunion-persona').focus(); };
    return b;
  }));
  const n = f.participantes.length;
  $('#reunion-cuenta-personas').textContent = n ? n + (n === 1 ? ' persona' : ' personas') : '';
  for (const opcion of $('#reunion-personas').children) {
    const nombre = opcion.querySelector('.reunion-sugerencia-nombre')?.textContent;
    opcion.setAttribute('aria-pressed', String(f.participantes.includes(nombre)));
  }
}

function conectarReuniones() {
  REUNIONES.iniciada = true;
  $('#reuniones-nueva').onclick = () => nuevaReunion();
  $('#reuniones-mas').onclick = () => cargarListaReuniones({ mas: true });
  $('#reunion-atras').onclick = cerrarHojaReunion;
  $('#reunion-portada-nueva').onclick = () => nuevaReunion();
  conectarAudioReunion();
  const hoja = $('#reunion-hoja');
  hoja.oncancel = (e) => { e.preventDefault(); cerrarHojaReunion(); };
  hoja.onclick = (e) => { if (e.target === hoja) cerrarHojaReunion(); };
  conectarExperienciaReunion();
  $('#reunion-anterior').onclick = () => cargarTramosReunion({ atras: true });
  $('#reunion-siguiente').onclick = () => cargarTramosReunion();
  $('#reunion-reanudar').onclick = () => accionReunion('reanudar', REUNIONES.ficha);
  $('#reunion-pausar').onclick = () => accionReunion('pausar', REUNIONES.ficha);
  $('#reunion-guardar').onclick = () => accionReunion('guardar', REUNIONES.ficha);
  $('#reunion-reproducir').onclick = () => reproducirAudioReunion(REUNIONES.ficha);
  $('#reunion-volver-captura').onclick = volverACapturaVoz;
  $('#reunion-notas').onclick = () => {
    if (REUNIONES.creando) aplicarDestinoReunion(REUNIONES.creando, { tipo: 'mis_notas' });
  };
  $('#reunion-carpeta').onclick = (ev) => {
    const f = REUNIONES.creando;
    if (f) void seleccionarProyectoD6(ev, (ruta) => {
      if (REUNIONES.creando === f) aplicarDestinoReunion(f, { tipo: 'proyecto', ruta });
    });
  };
  $('#reuniones-buscar').onkeydown = (e) => {
    if (e.key === 'Escape') {
      e.stopPropagation();
      e.target.value = '';
      e.target.oninput(e);
    }
  };
  let tBuscar, tPersona;
  $('#reuniones-buscar').oninput = (e) => {
    clearTimeout(tBuscar);
    REUNIONES.buscar = e.target.value.trim();
    REUNIONES.listaId++;
    REUNIONES.cursor = null;
    tBuscar = setTimeout(cargarListaReuniones, 180);
  };
  $('#reunion-persona').oninput = (e) => {
    clearTimeout(tPersona);
    const buscar = e.target.value.trim();
    tPersona = setTimeout(() => sugerirParticipantes(buscar), 160);
  };
  $('#reunion-persona').onkeydown = (e) => {
    const f = REUNIONES.creando;
    if (!f || e.isComposing) return;
    const habia = !!e.target.value.trim();
    if (!editarChipsReunion(f, e.key, e.target.value)) {
      if (e.key === 'Enter') e.preventDefault();
      return;
    }
    e.preventDefault();
    e.target.value = '';
    if (habia) void sugerirParticipantes('');
    pintarParticipantesReunion(f);
  };
  $('#reunion-form').onsubmit = (e) => {
    e.preventDefault();
    const f = REUNIONES.creando;
    const nombre = $('#reunion-persona').value.trim();
    if (!f) return;
    const titulo = $('#reunion-titulo').value.trim() || f.tituloInicial;
    const participantes = [...f.participantes, ...(nombre ? [nombre] : [])];

    if (f.archivo) void importarAudioReunion(f, titulo, participantes);
    else void crearReunion(titulo, participantes, f.destino, e.submitter?.value === 'grabar');
  };
}

function programarPintadoReunion() {
  if (!reunionVisible() || REUNIONES.cuadro !== null) return;
  REUNIONES.cuadro = requestAnimationFrame(() => {
    REUNIONES.cuadro = null;
    if (reunionVisible()) pintarReuniones();
  });
}

const formatoDuracionVoz = (ms = 0) => {
  const s = Math.floor(ms / 1000);
  return Math.floor(s / 60) + ':' + String(s % 60).padStart(2, '0');
};

function pintarReuniones() {
  const { creando, ficha, peticion, pagina, elementos } = REUNIONES;
  const lista = $('#reuniones-lista');
  const seleccion = ficha?.reunionId;

  if (lista._items !== elementos || lista._seleccion !== seleccion) {
    pintarListaReunionesD6(lista, elementos, seleccion);
    lista._items = elementos;
    lista._seleccion = seleccion;
  }
  $('#reuniones-vacia').textContent = REUNIONES.errorLista || (!elementos.length && REUNIONES.buscar ? 'No hay reuniones que coincidan.' : '');
  $('#reuniones-mas').hidden = !REUNIONES.cursor;
  const permiso = ficha && ficha.estado !== 'guardada' && REUNIONES.errorAccion?.tipo === 'permisos';
  const error = creando || permiso ? '' : REUNIONES.error;
  $('#reunion-error').textContent = error;
  $('#reunion-hoja-error').textContent = creando ? REUNIONES.error : '';
  $('#vista-reuniones').dataset.escena = escenaReunion(creando, ficha);
  $('#reunion-form fieldset').disabled = peticion?.accion === 'crear';
  $('#reunion-detalle').hidden = !!creando || !ficha;
  $('#reunion-sin-seleccion').hidden = !!creando || !!ficha;
  const bAccion = $('#reunion-volver-captura');
  bAccion.hidden = !error || !REUNIONES.errorAccion;
  if (!bAccion.hidden) {
    bAccion.textContent = REUNIONES.errorAccion.texto;
    bAccion.onclick = () => ejecutarAccionVoz(REUNIONES.errorAccion.tipo, REUNIONES.ultimoIntento);
  }
  if (creando) {
    if ($('#reunion-participantes')._form !== creando) {
      pintarParticipantesReunion(creando);
      $('#reunion-participantes')._form = creando;
    }
    return;
  }
  if (!ficha) return;
  const s = sesionDeReunion(ficha.reunionId), activa = vozActiva(s);
  if (document.activeElement !== $('#reunion-h2')) $('#reunion-h2').value = ficha.titulo || 'Sin título';
  pintarDetalleD6(ficha, s);
  const nombres = $('#reunion-nombres');
  if (nombres._participantes !== ficha.participantes) {
    nombres._participantes = ficha.participantes;
    nombres.replaceChildren(...(ficha.participantes || []).map((n) => chipPersonaReunion(n)));
  }
  $('#reunion-estado').textContent = (activa ? VOZ_ESTADOS[s.estado] : REUNION_ESTADOS[ficha.estado]) || '';
  $('#reunion-tiempo').textContent = formatoDuracionVoz(ficha.duracionMs ?? s?.duracionMs);
  $('#reunion-audio').textContent = !ficha.audio?.fragmentos ? 'Esta reunión no tiene audio guardado.' :
    ficha.audio.estado === 'parcial' ? 'Audio parcial: las zonas rayadas no se grabaron.' : 'Haz clic en la onda para saltar a ese momento.';
  $('#reunion-reproducir').hidden = !ficha.audio?.fragmentos;
  pintarBotonAudioReunion();

  const reanudar = $('#reunion-reanudar'), pausar = $('#reunion-pausar'), guardar = $('#reunion-guardar');
  if (reanudar.dataset.estado !== ficha.estado) {
    reanudar.dataset.estado = ficha.estado;
    const grabar = ficha.estado === 'borrador';
    reanudar.setAttribute('aria-label', grabar ? 'Grabar' : 'Continuar');
    reanudar.title = grabar ? 'Grabar (Espacio)' : 'Continuar (Espacio)';
    reanudar.replaceChildren(iconoD6(grabar ? 'microfono' : 'play'));
  }
  reanudar.hidden = activa || ficha.estado === 'guardada';
  pausar.hidden = !activa;
  guardar.hidden = ficha.estado === 'guardada';
  reanudar.disabled = pausar.disabled = guardar.disabled = !!peticion;
  $('#reunion-anterior').disabled = !pagina?.anteriores.length;
  $('#reunion-siguiente').disabled = !pagina?.hayMas;
  const transcripcion = $('#reunion-transcripcion');
  const tramos = pagina ? tramosOrdenados(pagina.tramos) : [];
  if (!pagina?.hayMas && activa) tramos.push(...s.provisionales.filter((t) => !pagina?.tramos.has(claveTramoVoz(t))));
  const version = JSON.stringify([ficha.reunionId, ficha.estado === 'guardada', tramos.map((t) => [t.sesionId, t.tramoId, t.revision, t.final, t.inicioMs])]);
  if (transcripcion._version !== version) {
    pintarTranscripcionD6(transcripcion, tramos);
    transcripcion._version = version;
  }
}

async function disponibilidadReuniones() {
  const { idioma, motor } = opcionesVoz();
  const r = await invoke('voz_disponibilidad', { idioma }).catch(() => null);
  if (!r || !reunionVisible() || opcionesVoz().motor !== motor) return;
  pintarInsigniasMotores(r);
}

function cerrarAudioReunion() {
  REUNIONES.salto = null;
  const audio = REUNIONES.audio;
  REUNIONES.audio = null;
  if (!audio) return;
  audio.nodo.onended = audio.nodo.onloadedmetadata = audio.nodo.ontimeupdate = audio.nodo.onplay = audio.nodo.onpause = null;
  audio.nodo.pause();
  audio.nodo.removeAttribute('src');
  audio.nodo.load();
  if (audio.url) URL.revokeObjectURL(audio.url);
  if (reunionVisible()) { pintarBotonAudioReunion(); actualizarPosicionReunion(); }
}

function wavDeFragmento(pcm) {
  const cabecera = new DataView(new ArrayBuffer(44));
  cabecera.setUint32(0, 0x52494646);
  cabecera.setUint32(4, 36 + pcm.byteLength, true);
  cabecera.setUint32(8, 0x57415645);
  cabecera.setUint32(12, 0x666d7420);
  cabecera.setUint32(16, 16, true);
  cabecera.setUint16(20, 1, true);
  cabecera.setUint16(22, 1, true);
  cabecera.setUint32(24, 16000, true);
  cabecera.setUint32(28, 32000, true);
  cabecera.setUint16(32, 2, true);
  cabecera.setUint16(34, 16, true);
  cabecera.setUint32(36, 0x64617461);
  cabecera.setUint32(40, pcm.byteLength, true);
  return new Blob([cabecera, pcm], { type: 'audio/wav' });
}

function reproducirAudioReunion(ficha, { indice = 0, offsetMs = 0, inicioMs = 0 } = {}) {
  if (!ficha?.audio?.fragmentos) return;
  cerrarAudioReunion();
  REUNIONES.error = '';
  const audio = { nodo: $('#reunion-audio-player'), ficha, url: null, inicioMs, duracionMs: 0 };
  REUNIONES.audio = audio;
  return reproducirFragmentoReunion(audio, indice, offsetMs);
}

async function reproducirFragmentoReunion(audio, indice, offsetMs = 0) {
  const { nodo, ficha } = audio;
  try {
    const datos = await invoke('reunion_audio_leer', { reunionId: ficha.reunionId, indice });
    if (REUNIONES.audio !== audio) return;
    const pcm = datos instanceof ArrayBuffer ? datos : ArrayBuffer.isView(datos) ? datos : null;
    if (!pcm?.byteLength || pcm.byteLength % 2 !== 0) throw new Error('PCM inválido');
    if (audio.url) URL.revokeObjectURL(audio.url);
    audio.url = URL.createObjectURL(wavDeFragmento(pcm));
    audio.duracionMs = pcm.byteLength / 32;
    nodo.src = audio.url;
    nodo.onloadedmetadata = () => { if (offsetMs) nodo.currentTime = offsetMs / 1000; actualizarPosicionReunion(); };
    nodo.ontimeupdate = actualizarPosicionReunion;
    nodo.playbackRate = REUNIONES.velocidad || 1;
    nodo.onplay = nodo.onpause = pintarBotonAudioReunion;
    nodo.onended = indice + 1 < ficha.audio.fragmentos ? () => { audio.inicioMs += audio.duracionMs; return reproducirFragmentoReunion(audio, indice + 1); }
      : () => { if (REUNIONES.audio === audio) cerrarAudioReunion(); };
    await nodo.play();
  } catch (e) {
    if (REUNIONES.audio !== audio) return;
    if (e?.name === 'NotAllowedError') return pintarBotonAudioReunion();
    cerrarAudioReunion();
    REUNIONES.error = 'No se pudo reproducir el fragmento de audio.';
    programarPintadoReunion();
  }
}
