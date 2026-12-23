/* Transcripción de archivos de audio. */

const AUDIO_TRABAJOS = new Map();
let audioEscucha = null;

function escucharProgresoAudio() {
  audioEscucha ||= listen('audio_transcripcion_progreso', ({ payload }) => {
    AUDIO_TRABAJOS.get(payload?.trabajoId)?.(Number(payload.hechoMs) || 0, Number(payload.totalMs) || 0);
  }).catch(() => { audioEscucha = null; });
  return audioEscucha;
}

const nombreDeAudio = (ruta) => String(ruta || '').split('/').pop() || 'Audio';
const tituloDeAudio = (ruta) => nombreDeAudio(ruta).replace(/\.[^.]+$/, '').replace(/[_-]+/g, ' ').trim() || 'Audio';

function duracionAudio(ms) {
  const s = Math.max(0, Math.round(ms / 1000));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const resto = String(s % 60).padStart(2, '0');
  return h ? `${h}:${String(m).padStart(2, '0')}:${resto}` : `${m}:${resto}`;
}

async function transcribirArchivoAudio(trabajoId, ruta, idioma, alAvanzar, ambito = null) {
  await escucharProgresoAudio();
  AUDIO_TRABAJOS.set(trabajoId, alAvanzar);
  try {
    return { trabajoId, ...(await invoke('audio_transcribir', { trabajoId, ruta, idioma: idioma || null, ambito })) };
  } finally { AUDIO_TRABAJOS.delete(trabajoId); }
}

const cancelarTranscripcionAudio = (trabajoId) =>
  trabajoId && void invoke('audio_transcripcion_cancelar', { trabajoId }).catch(() => {});

const guardarTranscripcionAudio = (trabajoId, titulo, participantes, destino) =>
  invoke('audio_transcripcion_guardar', { trabajoId, titulo, participantes, destino });

function pintarModoHojaReunion() {
  const f = REUNIONES.creando;
  const audio = !!f?.archivo;
  $('#reunion-campo-archivo').hidden = !audio;
  $('#reunion-campo-motor').hidden = audio;
  $('#reunion-enviar-grabar').hidden = audio;
  $('#reunion-enviar-borrador').hidden = audio;
  $('#reunion-enviar-audio').hidden = !audio;
  $('#reunion-hoja-glifo').replaceChildren(iconoD6(audio ? 'audio' : 'microfono'));
  $('#reunion-hoja-titulo').textContent = audio ? 'Transcribir un audio' : 'Nueva reunión';
  $('#reunion-hoja-detalle').textContent = audio
    ? 'El archivo se transcribe en este equipo y queda guardado como reunión.'
    : 'Se graba y se transcribe en este equipo.';
  $('#reunion-archivo-nombre').textContent = audio ? nombreDeAudio(f.archivo) : '';
  $('#reunion-archivo-nombre').title = audio ? nombreDeAudio(f.archivo) : '';
  if (audio) {
    f.tituloInicial = tituloDeAudio(f.archivo);
    $('#reunion-titulo').placeholder = f.tituloInicial;
  }
  pintarImporteReunion(null);
}

function pintarImporteReunion(avance) {
  const hoja = $('#reunion-hoja');
  hoja.toggleAttribute('data-importando', !!avance);
  $('#reunion-importe').hidden = !avance;
  if (!avance) return;
  const { hechoMs = 0, totalMs = 0, guardando = false } = avance;
  $('#reunion-importe-titulo').textContent = guardando ? 'Guardando la reunión' : 'Transcribiendo en este equipo';
  $('#reunion-importe-detalle').textContent = guardando ? 'Cifrando el audio y la transcripción.'
    : totalMs ? `${duracionAudio(hechoMs)} de ${duracionAudio(totalMs)}` : 'Leyendo el archivo.';
  const barra = $('#reunion-importe-barra');
  if (totalMs && !guardando) barra.value = Math.min(1, hechoMs / totalMs); else barra.removeAttribute('value');
  $('#reunion-importe-cancelar').hidden = guardando;
}

async function elegirAudioReunion(ruta) {
  if (REUNIONES.peticion) return;
  const archivo = await invoke('elegir_audio').catch(() => null);
  if (!archivo) return;
  if (!REUNIONES.creando || !$('#reunion-hoja').open) nuevaReunion(ruta);
  const f = REUNIONES.creando;
  if (!f) return;
  f.archivo = archivo;
  pintarModoHojaReunion();
}

async function importarAudioReunion(f, titulo, participantes) {
  if (REUNIONES.peticion || !f?.archivo) return;
  const peticion = REUNIONES.peticion = { accion: 'audio', trabajoId: crypto.randomUUID() };
  REUNIONES.error = '';
  pintarImporteReunion({});
  programarPintadoReunion();
  let trabajoId = null;
  try {
    const hecho = await transcribirArchivoAudio(peticion.trabajoId, f.archivo, null, (hechoMs, totalMs) => {
      if (REUNIONES.peticion === peticion) pintarImporteReunion({ hechoMs, totalMs });
    });
    trabajoId = hecho.trabajoId;
    pintarImporteReunion({ guardando: true });
    const ficha = await guardarTranscripcionAudio(trabajoId, titulo, participantes, f.destino);
    trabajoId = null;
    if (REUNIONES.creando === f) {
      REUNIONES.creando = null;
      if ($('#reunion-hoja').open) $('#reunion-hoja').close();
      if (ficha?.reunionId) await abrirReunion(ficha.reunionId);
    }
    void cargarListaReuniones();
  } catch (e) {
    const { codigo, texto } = errorVoz(e);
    REUNIONES.error = codigo === 'TRANSCRIPCION_CANCELADA' ? '' : codigo ? texto : 'No se pudo transcribir el archivo.';
    if (trabajoId) void invoke('audio_transcripcion_descartar', { trabajoId }).catch(() => {});
  } finally {
    REUNIONES.peticion = null;
    pintarImporteReunion(null);
    programarPintadoReunion();
  }
}

function conectarAudioReunion() {
  $('#reuniones-audio').onclick = () => void elegirAudioReunion();
  $('#reunion-portada-audio').onclick = () => void elegirAudioReunion();
  $('#reunion-archivo-cambiar').onclick = () => void elegirAudioReunion();
  $('#reunion-importe-cancelar').onclick = () => cancelarTranscripcionAudio(REUNIONES.peticion?.trabajoId);
}

const AUDIO_CHAT_TEXTOS = {
  permiso: 'Pide transcribir este archivo',
  denegada: 'No se permitió transcribirlo',
  transcribiendo: 'Transcribiendo en este equipo',
  pregunta: 'Transcripción lista',
  guardando: 'Guardando la reunión',
  guardada: 'Guardada como reunión',
  descartada: 'No se guardó como reunión',
  cancelada: 'Transcripción cancelada',
  error: 'No se pudo transcribir',
};

function botonAudioChat(texto, clase, accion) {
  const b = document.createElement('button');
  b.type = 'button';
  b.className = 'boton' + (clase ? ' ' + clase : '');
  b.textContent = texto;
  b.onclick = accion;
  return b;
}

function pintarTarjetaAudioChat(x, d, m) {
  d.className = 'audio-chat';
  d.dataset.estado = m.estado;
  d.setAttribute('role', 'group');
  d.setAttribute('aria-label', 'Transcripción de audio');
  const glifo = document.createElement('span');
  glifo.className = 'audio-chat-glifo';
  glifo.append(iconoD6(m.estado === 'error' ? 'alerta' : 'audio'));
  const titulo = document.createElement('strong');
  titulo.textContent = m.nombre;
  const detalle = document.createElement('small');
  const tiempo = m.estado === 'transcribiendo'
    ? (m.totalMs ? `${duracionAudio(m.hechoMs || 0)} de ${duracionAudio(m.totalMs)}` : 'Leyendo el archivo')
    : m.duracionMs ? duracionAudio(m.duracionMs) : '';
  detalle.textContent = [m.estado === 'error' && m.error ? m.error : AUDIO_CHAT_TEXTOS[m.estado], tiempo].filter(Boolean).join(' · ');
  const textos = document.createElement('div');
  textos.append(titulo, detalle);
  const cab = document.createElement('div');
  cab.className = 'audio-chat-cab';
  cab.append(glifo, textos);
  const nodos = [cab];
  if (m.estado === 'transcribiendo') {
    const barra = document.createElement('progress');
    barra.max = 1;
    barra.setAttribute('aria-label', 'Progreso de la transcripción');
    if (m.totalMs) barra.value = Math.min(1, (m.hechoMs || 0) / m.totalMs);
    const acciones = document.createElement('div');
    acciones.className = 'audio-chat-acciones';
    acciones.append(botonAudioChat('Cancelar', 'audio-chat-no', () => cancelarTranscripcionAudio(m.trabajoId)));
    nodos.push(barra, acciones);
  } else if (m.estado === 'permiso') {
    const pregunta = document.createElement('p');
    pregunta.className = 'audio-chat-pregunta';
    pregunta.textContent = `${nombreProv(x)} quiere transcribir un archivo que está fuera de la carpeta de este chat. El texto resultante se le entregará.`;
    const ruta = document.createElement('code');
    ruta.className = 'audio-chat-ruta';
    ruta.textContent = m.ruta;
    const acciones = document.createElement('div');
    acciones.className = 'audio-chat-acciones';
    acciones.append(
      botonAudioChat('Transcribir', 'primario', () => m.decidir?.(true)),
      botonAudioChat('No permitir', 'audio-chat-no', () => m.decidir?.(false)));
    nodos.push(pregunta, ruta, acciones);
  } else if (m.estado === 'pregunta' || m.estado === 'guardando') {
    const pregunta = document.createElement('p');
    pregunta.className = 'audio-chat-pregunta';
    pregunta.textContent = m.aviso || '¿Quieres guardarla como una reunión? Se conservan el audio y la transcripción, cifrados en este equipo.';
    const acciones = document.createElement('div');
    acciones.className = 'audio-chat-acciones';
    const proyecto = x.cwd ? proyectoDe(x.cwd) : '';
    if (proyecto) acciones.append(botonAudioChat('Guardar en este proyecto', 'primario', () => void guardarAudioChat(x, m, { tipo: 'proyecto', ruta: proyecto })));
    acciones.append(
      botonAudioChat('Guardar en Mis notas', proyecto ? '' : 'primario', () => void guardarAudioChat(x, m, { tipo: 'mis_notas' })),
      botonAudioChat('No guardar', 'audio-chat-no', () => descartarAudioChat(x, m)));
    if (m.estado === 'guardando') for (const b of acciones.children) b.disabled = true;
    nodos.push(pregunta, acciones);
  } else if (m.estado === 'guardada' && m.reunionId) {
    const acciones = document.createElement('div');
    acciones.className = 'audio-chat-acciones';
    acciones.append(botonAudioChat('Abrir reunión', '', () => irA('reuniones', { reunionId: m.reunionId })));
    nodos.push(acciones);
  }
  d.replaceChildren(...nodos);
}

function repintarAudioChat(x, m, cambios) {
  Object.assign(m, cambios);
  if (m.el?.isConnected) pintarTarjetaAudioChat(x, m.el, m);
}

async function guardarAudioChat(x, m, destino) {
  if (m.estado !== 'pregunta') return;
  repintarAudioChat(x, m, { estado: 'guardando', aviso: '' });
  try {
    const ficha = await guardarTranscripcionAudio(m.trabajoId, tituloDeAudio(m.nombre), [], destino);
    repintarAudioChat(x, m, { estado: 'guardada', reunionId: ficha?.reunionId || null });
    if (REUNIONES.iniciada) void cargarListaReuniones();
  } catch (e) {
    const { codigo, texto } = errorVoz(e);
    if (codigo === 'TRANSCRIPCION_NO_DISPONIBLE') repintarAudioChat(x, m, { estado: 'error', error: texto });
    else repintarAudioChat(x, m, { estado: 'pregunta', aviso: (codigo ? texto : 'No se pudo guardar la reunión.') + ' Puedes intentarlo de nuevo.' });
  }
}

function descartarAudioChat(x, m) {
  if (m.estado !== 'pregunta') return;
  void invoke('audio_transcripcion_descartar', { trabajoId: m.trabajoId }).catch(() => {});
  repintarAudioChat(x, m, { estado: 'descartada' });
}

async function transcribirAudioParaChat(x, datos) {
  const ruta = String(datos?.ruta || '').trim();
  if (!ruta) throw new Error('transcribir_audio requiere la ruta absoluta del archivo.');
  const m = { rol: 'audio', efimero: true, nombre: nombreDeAudio(ruta), ruta, trabajoId: crypto.randomUUID(),
    estado: 'transcribiendo', hechoMs: 0, totalMs: 0 };
  agregar(x, m);
  const alAvanzar = (hechoMs, totalMs) => repintarAudioChat(x, m, { hechoMs, totalMs });
  const intentar = (ambito) => transcribirArchivoAudio(m.trabajoId, ruta, datos?.idioma, alAvanzar, ambito);
  try {
    const r = await (x.cwd ? intentar(x.cwd) : Promise.reject({ codigo: 'AUDIO_FUERA_DE_AMBITO' })).catch(async (e) => {
      if (errorVoz(e).codigo !== 'AUDIO_FUERA_DE_AMBITO') throw e;
      const permitido = await new Promise((decidir) => repintarAudioChat(x, m, { estado: 'permiso', decidir }));
      m.decidir = null;
      if (!permitido) throw { codigo: 'AUDIO_DENEGADO' };
      repintarAudioChat(x, m, { estado: 'transcribiendo', hechoMs: 0, totalMs: 0 });
      return intentar(null);
    });
    repintarAudioChat(x, m, { estado: 'pregunta', duracionMs: r.duracionMs });
    return {
      texto: r.texto, tramos: r.tramos, duracionMs: r.duracionMs, motor: r.motor, guardado: 'pendiente',
      nota: 'La persona ve en el chat una tarjeta que le pregunta si guarda esta transcripción como reunión. No lo decidas por ella ni vuelvas a transcribir el archivo.',
    };
  } catch (e) {
    const { codigo, texto } = errorVoz(e);
    if (codigo === 'AUDIO_DENEGADO') {
      repintarAudioChat(x, m, { estado: 'denegada' });
      throw new Error('La persona no permitió transcribir ese archivo. No lo intentes por otra vía.');
    }
    const cancelada = codigo === 'TRANSCRIPCION_CANCELADA';
    repintarAudioChat(x, m, cancelada ? { estado: 'cancelada' } : { estado: 'error', error: codigo ? texto : 'No se pudo transcribir el archivo.' });
    throw new Error(cancelada ? 'La persona canceló la transcripción.' : `${codigo || 'AUDIO_ILEGIBLE'}: ${codigo ? texto : 'No se pudo transcribir el archivo.'}`);
  }
}
