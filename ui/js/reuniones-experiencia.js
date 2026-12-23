/* Reunión en vivo, reproducción y minuta. */

'use strict';

const escenaReunion = (creando, ficha) => creando ? 'hoja' : !ficha ? 'bienvenida' : ficha.estado === 'guardada' ? 'detalle' : 'en-vivo';
const textoReunion = (etiqueta, texto, clase) => {
  const nodo = document.createElement(etiqueta);
  nodo.textContent = texto;
  if (clase) nodo.className = clase;
  return nodo;
};
function iconoD6(nombre) {
  const nodo = document.createElement('span');
  nodo.setAttribute('aria-hidden', 'true');
  nodo.innerHTML = IC[nombre];
  return nodo;
}

function ejecutarAccionVoz(tipo, reintentar) {
  if (tipo === 'dueno') return volverACapturaVoz();
  if (tipo === 'permisos') return invoke('permisos_abrir_ajustes', { seccion: 'microfono' }).catch(() => {});
  if (tipo === 'seguridad') return irA('ajustes', { seccion: 'seguridad' });
  if (tipo === 'q5') fijarPref('motorVoz', 'q5');
  if (tipo === 'estado') return seguirVoz().then(() => REUNIONES.ficha && abrirReunion(REUNIONES.ficha.reunionId));
  if (tipo === 'lista') { REUNIONES.ficha = null; return cargarListaReuniones(); }
  if (tipo === 'guardar') return accionReunion('guardar', REUNIONES.ficha);
  return reintentar?.();
}

function editarChipsReunion(f, tecla, valor) {
  const nombre = valor.trim();
  if ((tecla === 'Enter' || tecla === ',') && nombre) {
    if (!f.participantes.includes(nombre)) f.participantes.push(nombre);
    return true;
  }
  if (tecla === 'Backspace' && !valor && f.participantes.length) {
    f.participantes.pop();
    return true;
  }
  return false;
}

const fechaReunion = (r) => r.actualizadaMs ?? r.creadaMs;
function grupoFechaReunion(ms, hoy = new Date()) {
  if (!Number.isFinite(ms)) return 'Anteriores';
  const dia = new Date(hoy.getFullYear(), hoy.getMonth(), hoy.getDate());
  if (ms >= +dia) return 'Hoy';
  dia.setDate(dia.getDate() - 1);
  if (ms >= +dia) return 'Ayer';
  dia.setDate(dia.getDate() - 5);
  return ms >= +dia ? 'Esta semana' : 'Anteriores';
}
const horaReunion = (ms) => new Date(ms).toLocaleTimeString('es-MX', { hour: '2-digit', minute: '2-digit', hourCycle: 'h23' });
function momentoReunion(ms) {
  if (!Number.isFinite(ms)) return '';
  const grupo = grupoFechaReunion(ms);
  if (grupo === 'Hoy' || grupo === 'Ayer') return horaReunion(ms);
  return new Date(ms).toLocaleDateString('es-MX', { day: 'numeric', month: 'short' });
}
function fechaLargaReunion(ms) {
  if (!Number.isFinite(ms)) return '';
  const fecha = new Date(ms).toLocaleDateString('es-MX', { weekday: 'long', day: 'numeric', month: 'long' });
  return fecha.charAt(0).toLocaleUpperCase('es-MX') + fecha.slice(1) + ', ' + horaReunion(ms);
}

function avatarReunion(nombre) {
  const avatar = textoReunion('span', Array.from(String(nombre).trim())[0]?.toLocaleUpperCase() || '', 'reunion-avatar');
  avatar.setAttribute('aria-hidden', 'true');
  return avatar;
}

function chipPersonaReunion(nombre, etiqueta = 'span') {
  const chip = textoReunion(etiqueta, '', 'reunion-chip');
  chip.append(avatarReunion(nombre), textoReunion('span', nombre));
  return chip;
}

function glifoEstadoReunion(estado) {
  const glifo = textoReunion('span', '', 'reunion-punto');
  glifo.setAttribute('role', 'img');
  glifo.setAttribute('aria-label', REUNION_ESTADOS[estado] || '');
  if (estado === 'grabando') {
    const eq = textoReunion('span', '', 'reunion-eq');
    eq.append(document.createElement('i'), document.createElement('i'), document.createElement('i'));
    glifo.append(eq);
  } else glifo.append(iconoD6({ pausada: 'pausa', interrumpida: 'alerta', guardada: 'reuniones' }[estado] || 'microfono'));
  return glifo;
}

const estadoVisibleReunion = (r) => vozActiva(sesionDeReunion(r.reunionId)) ? 'grabando' : r.estado;

function filaReunionD6(r, seleccionado) {
  const fila = textoReunion('div', '', 'reunion-fila');
  const estado = estadoVisibleReunion(r);
  fila.dataset.estado = estado;
  if (r.reunionId === seleccionado) fila.setAttribute('aria-current', 'true');
  const abrir = textoReunion('button', '', 'reunion-fila-abrir');
  abrir.type = 'button';
  const cuerpo = textoReunion('span', '', 'reunion-fila-cuerpo');
  cuerpo.append(textoReunion('strong', r.titulo || 'Sin título'));
  const pie = textoReunion('small', '', 'reunion-fila-meta');
  pie.append(chipProyectoReunion(r.destino, r.proyectoDisponible !== false));
  const momento = momentoReunion(fechaReunion(r));
  if (momento) pie.append(textoReunion('span', momento));
  if (r.duracionMs > 0) pie.append(textoReunion('span', formatoDuracionVoz(r.duracionMs)));
  cuerpo.append(pie);
  abrir.append(glifoEstadoReunion(estado), cuerpo);
  const mas = textoReunion('button', '', 'reunion-fila-mas');
  mas.type = 'button';
  mas.title = 'Más acciones';
  mas.setAttribute('aria-label', 'Más acciones de ' + (r.titulo || 'la reunión'));
  mas.setAttribute('aria-haspopup', 'true');
  mas.append(iconoD6('puntos'));
  mas.onclick = (e) => {
    e.stopPropagation();
    const caja = mas.getBoundingClientRect();
    menuReunion(r, caja.left, caja.bottom + 4, fila);
  };
  fila.append(abrir, mas);
  fila.onclick = () => abrirReunion(r.reunionId);
  fila.oncontextmenu = (e) => {
    e.preventDefault();
    menuReunion(r, e.clientX, e.clientY, fila);
  };
  return fila;
}

function tarjetaReunionD6(r) {
  const tarjeta = textoReunion('button', '', 'reunion-tarjeta');
  const estado = estadoVisibleReunion(r);
  tarjeta.type = 'button';
  const cab = textoReunion('span', '', 'reunion-tarjeta-cab');
  const insignia = textoReunion('span', REUNION_ESTADOS[estado] || '', 'reunion-insignia');
  insignia.dataset.estado = estado;
  const ms = fechaReunion(r);
  cab.append(insignia, textoReunion('small', Number.isFinite(ms) ? grupoFechaReunion(ms) === 'Hoy' ? 'Hoy, ' + horaReunion(ms) : momentoReunion(ms) : ''));
  const pie = textoReunion('span', '', 'reunion-tarjeta-pie');
  pie.append(chipProyectoReunion(r.destino, r.proyectoDisponible !== false));
  if (r.duracionMs > 0) pie.append(textoReunion('span', formatoDuracionVoz(r.duracionMs)));
  tarjeta.append(cab, textoReunion('strong', r.titulo || 'Sin título'), pie);
  tarjeta.onclick = () => abrirReunion(r.reunionId);
  tarjeta.oncontextmenu = (e) => {
    e.preventDefault();
    menuReunion(r, e.clientX, e.clientY, tarjeta);
  };
  return tarjeta;
}

function menuReunion(r, x, y, origen) {
  const zoom = zoomActual();
  const guardada = r.estado === 'guardada';
  const abierta = REUNIONES.ficha?.reunionId === r.reunionId;
  const abrir = () => abierta ? Promise.resolve() : abrirReunion(r.reunionId);
  const listo = () => REUNIONES.ficha?.reunionId === r.reunionId;
  const items = [];
  if (!abierta) items.push({ texto: 'Abrir', icono: 'reuniones', accion: abrir });
  items.push({ texto: 'Cambiar el título', icono: 'lapiz', accion: () => abrir().then(() => { if (listo()) $('#reunion-h2').select(); }) });
  if (guardada) {
    items.push({ texto: 'Generar minuta', icono: 'check', accion: () => abrir().then(() => { if (listo()) abrirDialogoReunion('minuta'); }) });
    items.push({ texto: 'Iniciar chat', icono: 'chat', accion: () => abrir().then(() => { if (listo()) abrirDialogoReunion('chat'); }) });
  }
  items.push('-', { texto: 'Eliminar reunión', icono: 'basura', accion: () => eliminarReunion(r) });
  abrirMenu(x / zoom, y / zoom, items);
  if (origen) {
    origen.dataset.menu = '';
    const menu = $('#menu');
    const soltar = () => {
      if (!menu.classList.contains('oculto')) return requestAnimationFrame(soltar);
      delete origen.dataset.menu;
    };
    requestAnimationFrame(soltar);
  }
}

function confirmarReunion({ titulo, texto, accion, tono = '', icono = 'alerta' }) {
  const hoja = $('#reunion-confirmacion');
  if (hoja.open) hoja.close('no');
  $('#reunion-confirmacion-titulo').textContent = titulo;
  $('#reunion-confirmacion-texto').textContent = texto;
  $('#reunion-confirmacion-si').textContent = accion;
  $('#reunion-confirmacion-glifo').replaceChildren(iconoD6(icono));
  hoja.dataset.tono = tono;
  return new Promise((resolver) => {
    hoja.returnValue = 'no';
    hoja.onclose = () => resolver(hoja.returnValue === 'si');
    hoja.showModal();
    $('#reunion-confirmacion-no').focus();
  });
}

async function eliminarReunion(r) {
  const { reunionId } = r;
  if (!reunionId || REUNIONES.peticion) return;
  if (vozActiva(sesionDeReunion(reunionId))) {
    tostada('Pausa la grabación antes de eliminar la reunión.');
    return;
  }
  const acepta = await confirmarReunion({
    titulo: '¿Eliminar «' + (r.titulo || 'Sin título') + '»?',
    texto: 'Se borrarán la grabación, la transcripción y la minuta de este equipo. No se puede deshacer.',
    accion: 'Eliminar', tono: 'peligro', icono: 'basura',
  });
  if (!acepta) return;
  try {
    await invoke('reunion_eliminar', { reunionId });
    if (REUNIONES.ficha?.reunionId === reunionId) {
      cerrarAudioReunion();
      REUNIONES.consulta++;
      REUNIONES.ficha = REUNIONES.pagina = REUNIONES.minuta = null;
      REUNIONES.error = '';
    }
    REUNIONES.elementos = REUNIONES.elementos.filter((x) => x.reunionId !== reunionId);
    tostada('Reunión eliminada.');
    void cargarListaReuniones();
  } catch (e) {
    const { codigo, texto } = errorVoz(e);
    tostada(codigo === 'REUNION_EN_CURSO' ? 'Pausa la grabación antes de eliminar la reunión.' : texto);
  }
  programarPintadoReunion();
}

function pintarListaReunionesD6(lista, items, seleccion) {
  const grupos = new Map();
  for (const r of items) {
    const grupo = grupoFechaReunion(fechaReunion(r));
    if (!grupos.has(grupo)) grupos.set(grupo, []);
    grupos.get(grupo).push(r);
  }
  lista.replaceChildren(...[...grupos].flatMap(([grupo, reuniones]) => [
    textoReunion('h3', grupo, 'reunion-grupo'), ...reuniones.map((r) => filaReunionD6(r, seleccion)),
  ]));
  if (!items.length && !REUNIONES.buscar && !REUNIONES.errorLista) {
    const vacio = textoReunion('div', '', 'reunion-vacio-lateral');
    const b = textoReunion('button', 'Nueva reunión', 'boton');
    b.type = 'button'; b.onclick = () => nuevaReunion();
    vacio.append(iconoD6('microfono'), textoReunion('p', 'Tu próxima conversación empieza aquí.'), b);
    lista.append(vacio);
  }
  const recientes = $('#reunion-recientes');
  recientes.replaceChildren(...(items.length ? [textoReunion('h2', 'Recientes'), ...items.slice(0, 3).map(tarjetaReunionD6)] : []));
}

const MOTORES_REUNION = { auto: 'Automático', apple: 'Apple', q5: 'Whisper local' };
const ESTADOS_MOTOR_REUNION = {
  disponible: 'Disponible', modelo_ausente: 'Falta el modelo', idioma_no_admitido: 'Idioma no admitido', no_disponible: 'No disponible',
};

const DETALLE_MOTOR_REUNION = { auto: 'Elige el mejor disponible', apple: 'Dictado de macOS', q5: 'Whisper en este equipo' };

function chipProyectoReunion(destino, disponible = true) {
  const proyecto = destino?.tipo === 'proyecto';
  const nombre = proyecto ? disponible ? nombreCarpeta(destino.ruta) : 'Proyecto no disponible' : 'Mis notas';
  const chip = textoReunion('span', '', 'mini-proy');
  chip.title = nombre;
  if (proyecto) chip.style.setProperty('--p', colorProyecto(destino.ruta));
  else { chip.dataset.notas = ''; chip.append(iconoD6('reuniones')); }
  chip.append(textoReunion('span', nombre, 'reunion-proy-nombre'));
  return chip;
}

function motorEfectivoReunion() {
  const m = REUNIONES.motores;
  return m?.apple === 'disponible' ? 'apple' : m?.q5 === 'disponible' ? 'q5' : null;
}

function estadoMotorReunion(motor) {
  if (motor === 'auto') {
    if (!REUNIONES.motores) return 'Comprobando';
    const efectivo = motorEfectivoReunion();
    return efectivo ? 'Usará ' + MOTORES_REUNION[efectivo] : 'Ningún motor disponible';
  }
  return ESTADOS_MOTOR_REUNION[REUNIONES.motores?.[motor]] || 'Comprobando';
}
const codigoMotorReunion = (motor) => motor === 'auto'
  ? (REUNIONES.motores ? motorEfectivoReunion() ? 'disponible' : 'no_disponible' : '') : REUNIONES.motores?.[motor] || '';
const motivoMotorReunion = (motor) => {
  const estado = REUNIONES.motores?.[motor];
  return motor === 'apple' && estado === 'no_disponible' ? 'Requiere macOS 26 y un equipo compatible' :
    motor === 'q5' && estado === 'no_disponible' ? 'Whisper no está incluido en esta instalación' : estadoMotorReunion(motor);
};

function insigniaMotorReunion(motor) {
  const pastilla = textoReunion('span', '', 'reunion-motor');
  pastilla.dataset.estado = codigoMotorReunion(motor);
  pastilla.title = motivoMotorReunion(motor);
  pastilla.append(iconoD6('microfono'), textoReunion('strong', MOTORES_REUNION[motor]), textoReunion('span', estadoMotorReunion(motor)));
  return pastilla;
}

function elegirMotorReunion(motor) {
  fijarPref('motorVoz', motor);
  pintarMotorHojaReunion();
  programarPintadoReunion();
}

function pintarInsigniasMotores(r) {
  REUNIONES.motores = r;
  const apple = insigniaMotorReunion('apple');
  if (r.apple === 'modelo_ausente' && r.q5 === 'disponible') {
    const cambiar = textoReunion('button', 'Usar Whisper local');
    cambiar.type = 'button';
    cambiar.onclick = () => elegirMotorReunion('q5');
    apple.append(cambiar);
  }
  $('#reunion-disponibilidad').replaceChildren(apple, insigniaMotorReunion('q5'));
  pintarMotorHojaReunion();
}

function pintarMotorHojaReunion() {
  const elegido = opcionesVoz().motor;
  $('#reunion-motor-elegido').replaceChildren(...Object.keys(MOTORES_REUNION).map((motor) => {
    const codigo = codigoMotorReunion(motor);
    const b = textoReunion('button', '', 'reunion-opcion');
    b.type = 'button';
    b.setAttribute('role', 'radio');
    b.setAttribute('aria-checked', String(motor === elegido));
    b.disabled = !!codigo && codigo !== 'disponible' && motor !== elegido;
    b.title = motor === 'auto' ? DETALLE_MOTOR_REUNION.auto : DETALLE_MOTOR_REUNION[motor] + ' · ' + motivoMotorReunion(motor);
    const estado = textoReunion('small', estadoMotorReunion(motor), 'reunion-estado-motor');
    estado.dataset.estado = codigo;
    const texto = textoReunion('span', '', 'reunion-opcion-texto');
    texto.append(textoReunion('strong', MOTORES_REUNION[motor]), estado);
    b.append(texto);
    b.onclick = () => elegirMotorReunion(motor);
    return b;
  }));
}

function abrirMotoresReunion(boton) {
  const r = boton.getBoundingClientRect();
  const zoom = zoomActual();
  abrirMenu(r.left / zoom, r.top / zoom - 132, Object.keys(MOTORES_REUNION).map((motor) => ({
    texto: MOTORES_REUNION[motor], sub: estadoMotorReunion(motor), icono: 'microfono', activo: motor === opcionesVoz().motor,
    accion: () => { elegirMotorReunion(motor); boton.focus(); },
  })));
  const menu = $('#menu');
  menu.querySelector('button')?.focus();
  menu.onkeydown = (e) => {
    if (e.key !== 'Escape') return;
    e.preventDefault();
    e.stopPropagation();
    cerrarMenu();
    boton.focus();
  };
}

async function cerrarHojaReunion() {
  const f = REUNIONES.creando;
  if (!f || REUNIONES.peticion) return;
  const editada = f.archivo || f.participantes.length || $('#reunion-persona').value.trim() || $('#reunion-titulo').value.trim() ||
    f.destino !== f.destinoInicial;
  if (editada && !(await confirmarReunion({ titulo: '¿Descartar esta reunión?',
    texto: f.archivo ? 'El archivo no se transcribirá ni se guardará.' : 'Se perderán el título y los participantes que escribiste.', accion: 'Descartar', tono: 'peligro', icono: 'basura' }))) return;
  if (REUNIONES.creando !== f) return;
  REUNIONES.creando = null;
  $('#reunion-hoja').close();
  programarPintadoReunion();
}

function aplicarDestinoReunion(f, destino) {
  f.destino = destino;
  const proyecto = destino.tipo === 'proyecto';
  $('#reunion-destino').textContent = proyecto ? 'Se guardará en ' + destinoReunion(f) : '';
  $('#reunion-destino-proyecto').textContent = proyecto ? nombreCarpeta(destino.ruta) : 'Vincúlala a una carpeta';
  $('#reunion-notas').setAttribute('aria-pressed', String(!proyecto));
  $('#reunion-carpeta').setAttribute('aria-pressed', String(proyecto));
}

function seleccionarProyectoD6(ev, asignar) {
  const chat = ev.currentTarget.id === 'reunion-chat-proyecto';
  const panel = $(chat ? '#reunion-chat-elige-proyecto' : '#reunion-elige-proyecto');
  panel.hidden = !panel.hidden;
  if (panel.hidden) return;
  const elegir = (ruta) => { panel.hidden = true; if (ruta) asignar(ruta); };
  const botones = proyectos().slice(0, 12).map((p) => {
    const b = textoReunion('button', '', 'boton'); b.type = 'button';
    const punto = textoReunion('span', '', 'pdot');
    punto.style.setProperty('--p', colorProyecto(p.ruta));
    b.append(punto, document.createTextNode(nombreCarpeta(p.ruta)));
    b.title = nombreCarpeta(p.ruta);
    b.onclick = () => elegir(p.ruta);
    return b;
  });
  const otra = textoReunion('button', 'Elegir o crear carpeta…', 'boton');
  otra.type = 'button';
  otra.onclick = async () => { elegir(await invoke('elegir_carpeta').catch(() => null)); };
  panel.replaceChildren(...botones, otra);
  panel.querySelector('button')?.focus();
}

function pintarSugerenciaReunion({ nombre, frecuencia }, buscar) {
  const f = REUNIONES.creando;
  const nodo = textoReunion('button', '', 'reunion-sugerencia'); nodo.type = 'button';
  nodo.setAttribute('aria-pressed', String(!!f?.participantes.includes(nombre)));
  const etiqueta = textoReunion('span', '', 'reunion-sugerencia-nombre');
  const i = nombre.toLocaleLowerCase().indexOf(buscar.toLocaleLowerCase());
  if (i >= 0 && buscar) {
    etiqueta.append(document.createTextNode(nombre.slice(0, i)), textoReunion('strong', nombre.slice(i, i + buscar.length)),
      document.createTextNode(nombre.slice(i + buscar.length)));
  } else etiqueta.textContent = nombre;
  const veces = frecuencia === 1 ? '1 reunión' : Number.isFinite(frecuencia) ? frecuencia + ' reuniones' : '';
  const texto = textoReunion('span', '', 'reunion-sugerencia-texto');
  texto.append(etiqueta, textoReunion('small', veces));
  const marca = textoReunion('span', '', 'reunion-marca');
  marca.append(iconoD6('check'));
  nodo.append(avatarReunion(nombre), texto, marca);
  nodo.onclick = () => {
    const actual = REUNIONES.creando;
    if (!actual || REUNIONES.peticion) return;
    const lugar = actual.participantes.indexOf(nombre);
    if (lugar >= 0) actual.participantes.splice(lugar, 1);
    else actual.participantes.push(nombre);
    nodo.setAttribute('aria-pressed', String(lugar < 0));
    const entrada = $('#reunion-persona');
    if (entrada.value.trim()) { entrada.value = ''; void sugerirParticipantes(''); }
    pintarParticipantesReunion(actual);
  };
  return nodo;
}

function teclaReunion(e) {
  if (!reunionVisible() || !REUNIONES.ficha || REUNIONES.ficha.estado === 'guardada' || REUNIONES.creando ||
      e.defaultPrevented || e.isComposing ||
      e.target.closest?.('input, textarea, select, dialog, [contenteditable]:not([contenteditable="false"]), #menu')) return;
  const espacio = e.code === 'Space' && !e.altKey && !e.ctrlKey && !e.metaKey && !e.shiftKey;
  const guardar = e.metaKey && e.key?.toLowerCase() === 's';
  if (!espacio && !guardar) return;
  if (espacio && e.target.closest?.('#reunion-reintentar-titulo')) return;
  e.preventDefault();
  if (e.repeat) return;
  const s = sesionDeReunion(REUNIONES.ficha.reunionId);
  void accionReunion(guardar ? 'guardar' : vozActiva(s) ? 'pausar' : 'reanudar', REUNIONES.ficha);
}

async function refrescarCambioReunion({ reunionId, revision } = {}) {
  const f = REUNIONES.ficha;
  if (!reunionId || !Number.isFinite(revision)) return;
  if (f?.reunionId !== reunionId || revision > (f.revision || 0)) void cargarListaReuniones();
  if (f?.reunionId !== reunionId || revision <= (f.revision || 0)) return;
  const consulta = REUNIONES.consulta;
  const foto = await invoke('reunion_detalle', { reunionId }).catch(() => null);
  const vigente = REUNIONES.ficha;
  if (consulta !== REUNIONES.consulta || vigente?.reunionId !== reunionId || foto?.reunionId !== reunionId ||
      !Number.isFinite(foto.revision) || foto.revision < revision || foto.revision <= (vigente.revision || 0)) return;
  Object.assign(vigente, { titulo: foto.titulo, revision: foto.revision });
  programarPintadoReunion();
}

const renombresReunion = new Map();
let reunionDelCampoTitulo;
let editandoTituloReunion = false;

async function renombrarReunion(valor) {
  const f = REUNIONES.ficha, titulo = valor.trim();
  if (!f || !titulo) return;
  const { reunionId } = f;
  let renombre = renombresReunion.get(reunionId);
  if (!renombre) {
    if (titulo === f.titulo) return;
    renombre = { titulo, solicitud: null, guardando: false, error: '' };
    renombresReunion.set(reunionId, renombre);
  }
  renombre.titulo = titulo;
  if (renombre.guardando) return;
  renombre.guardando = true;
  renombre.error = '';
  programarPintadoReunion();
  try {
    do {
      if (renombre.solicitud?.titulo !== renombre.titulo) {
        renombre.solicitud = { reunionId, operacionId: crypto.randomUUID(), titulo: renombre.titulo };
      }
      const solicitud = renombre.solicitud;
      const r = await invoke('reunion_renombrar', {
        reunionId: solicitud.reunionId,
        operacionId: solicitud.operacionId,
        titulo: solicitud.titulo,
      });
      if (r?.reunionId !== reunionId || !Number.isFinite(r.revision) || r.titulo !== solicitud.titulo) {
        throw new Error('ESCRITURA');
      }
      const actual = REUNIONES.ficha;
      if (actual?.reunionId === reunionId && r.revision >= (actual.revision || 0)) {
        actual.titulo = r.titulo;
        actual.revision = r.revision;
      }
      void cargarListaReuniones();
    } while (renombre.titulo !== renombre.solicitud.titulo);
    renombresReunion.delete(reunionId);
  } catch (err) {
    const { texto, codigo } = errorVoz(err);
    renombre.error = codigo && codigo !== 'ESCRITURA' ? texto : 'No se pudo guardar el título.';
  } finally {
    renombre.guardando = false;
    programarPintadoReunion();
  }
}

function conectarExperienciaReunion() {
  for (const nodo of document.querySelectorAll('[data-r-icono]')) nodo.replaceChildren(iconoD6(nodo.dataset.rIcono));
  $('#reunion-pausar').replaceChildren(iconoD6('pausa'));

  $('#reunion-losa-onda').replaceChildren(...[.3, .55, .8, .45, .95, .6, .35, .7, 1, .5, .75, .4, .85, .55, .3, .65, .9, .45, .6, .35].map((a, i) => {
    const barra = document.createElement('i');
    barra.style.setProperty('--a', String(a * .45));
    barra.style.setProperty('--b', String(a));
    barra.style.setProperty('--d', -(i * 137 % 1900) + 'ms');
    return barra;
  }));
  $('#reunion-hoja-cerrar').onclick = cerrarHojaReunion;
  $('#reunion-mas').onclick = (e) => {
    const f = REUNIONES.ficha, caja = e.currentTarget.getBoundingClientRect();
    if (f) menuReunion(f, caja.left, caja.bottom + 4);
  };
  $('#reunion-detalle').oncontextmenu = (e) => {
    if (!REUNIONES.ficha || e.target.closest('input, textarea, #reunion-transcripcion, #reunion-minuta')) return;
    e.preventDefault();
    menuReunion(REUNIONES.ficha, e.clientX, e.clientY);
  };
  $('#reunion-reproducir').onclick = alternarAudioReunion;
  const tabs = $('#reunion-pestanas');
  tabs.onclick = (e) => {
    const tab = e.target.closest('[data-reunion-tab]')?.dataset.reunionTab;
    if (tab) seleccionarPestanaReunion(tab);
  };
  $('#vista-reuniones').addEventListener('keydown', teclaReunion);
  const transcripcion = $('#reunion-transcripcion');
  transcripcion.addEventListener('scroll', () => {
    const queda = transcripcion.scrollHeight - transcripcion.clientHeight - transcripcion.scrollTop;
    $('#reunion-al-final').hidden = queda < 25;
    if (transcripcion.scrollTop < 56 && REUNIONES.ficha?.estado !== 'guardada') void cargarTramosPreviosReunion();
  }, { passive: true });
  $('#reunion-al-final').onclick = () => { transcripcion.scrollTop = transcripcion.scrollHeight; };
  $('#reunion-motores-control').onclick = (e) => abrirMotoresReunion(e.currentTarget);
  $('#reunion-continuar-aviso').onclick = () => accionReunion('reanudar', REUNIONES.ficha);
  $('#reunion-ajustes-micro').onclick = () => ejecutarAccionVoz('permisos');
  $('#reunion-generar').onclick = () => abrirDialogoReunion('minuta');
  $('#reunion-iniciar-chat').onclick = () => abrirDialogoReunion('chat');
  $('#reunion-cancelar-minuta').onclick = () => {
    const id = REUNIONES.ficha?.reunionId;
    if (id) void invoke('reunion_minuta_cancelar', { reunionId: id }).catch((e) => mostrarErrorReunion(e));
  };
  $('#reunion-posicion').onchange = (e) => saltarAudioReunion(Number(e.target.value));
  $('#reunion-velocidad').onclick = (e) => {
    const b = e.target.closest('[data-velocidad]');
    if (!b) return;
    REUNIONES.velocidad = Number(b.dataset.velocidad);
    $('#reunion-audio-player').playbackRate = REUNIONES.velocidad;
    for (const opcion of b.parentElement.children) opcion.setAttribute('aria-pressed', String(opcion === b));
  };
  const campo = $('#reunion-h2');
  const estadoTitulo = textoReunion('span', '');
  estadoTitulo.id = 'reunion-estado-titulo';
  estadoTitulo.setAttribute('role', 'status');
  const reintentarTitulo = textoReunion('button', 'Reintentar', 'boton');
  reintentarTitulo.id = 'reunion-reintentar-titulo';
  reintentarTitulo.type = 'button';
  reintentarTitulo.hidden = true;
  reintentarTitulo.onclick = () => {
    if (REUNIONES.ficha?.reunionId !== reunionDelCampoTitulo) return;
    const renombre = renombresReunion.get(reunionDelCampoTitulo);
    if (!renombre?.error) return;
    campo.focus();
    void renombrarReunion(renombre.titulo);
  };
  const accionesTitulo = textoReunion('div', '', 'reunion-acciones');
  accionesTitulo.append(estadoTitulo, reintentarTitulo);
  $('#reunion-metadatos').append(accionesTitulo);
  campo.setAttribute('aria-describedby', estadoTitulo.id);
  $('#reunion-editar-titulo').onclick = () => campo.select();
  campo.oninput = () => { editandoTituloReunion = true; };
  campo.onchange = (e) => {
    const f = REUNIONES.ficha;
    if (!f || f.reunionId !== reunionDelCampoTitulo) return;
    editandoTituloReunion = false;
    if (!e.target.value.trim()) e.target.value = renombresReunion.get(f.reunionId)?.titulo ?? f.titulo ?? '';
    else void renombrarReunion(e.target.value);
  };
  campo.onkeydown = (e) => {
    if (e.key !== 'Enter' || e.isComposing) return;
    e.preventDefault();
    e.target.blur();
  };
  listen('reunion_cambio', ({ payload }) => refrescarCambioReunion(payload)).catch(() => {});
  conectarDialogoReunion();
  listen('reunion_minuta_progreso', ({ payload }) => {
    if (payload?.reunionId !== REUNIONES.ficha?.reunionId) return;
    REUNIONES.minuta = { ...REUNIONES.minuta, ...payload };
    programarPintadoReunion();
  }).catch(() => {});
}

function mostrarErrorReunion(e) {
  const error = errorVoz(e);
  REUNIONES.error = error.texto;
  REUNIONES.errorAccion = error.accion;
  programarPintadoReunion();
}

function seleccionarPestanaReunion(tab) {
  REUNIONES.pestana = tab;
  if (tab === 'audio') void leerPicosReunion(REUNIONES.ficha?.reunionId);
  if (tab !== 'audio') cerrarAudioReunion();
  programarPintadoReunion();
}

function controlTramoReunion(t) {
  if (!t.final || !Number.isFinite(t.inicioMs) || t.inicioMs < 0) return null;
  const b = textoReunion('button', '', 'reunion-salto-tramo');
  b.type = 'button';
  b.title = 'Saltar a ' + formatoDuracionVoz(t.inicioMs);
  b.onclick = () => { seleccionarPestanaReunion('audio'); void saltarAudioReunion(t.inicioMs); };
  return b;
}

function pintarTranscripcionD6(contenedor, tramos) {
  const scroll = contenedor.scrollTop;
  const pegado = contenedor.scrollHeight - contenedor.clientHeight - scroll < 25;
  const guardada = REUNIONES.ficha?.estado === 'guardada';
  const anteriores = new Map([...contenedor.children].map((n) => [n._clave, n]));
  const nodos = tramos.sort(ordenVoz).map((t) => {
    const clave = claveTramoVoz(t), existente = anteriores.get(clave);
    if (existente?._revision === t.revision && existente._final === t.final &&
        existente._inicioMs === t.inicioMs && existente._guardada === guardada) return existente;
    const p = existente || textoReunion('p', '', t.final ? 'ms-entra' : '');
    p._clave = clave;
    p._revision = t.revision;
    p._final = t.final;
    p._inicioMs = t.inicioMs;
    p._guardada = guardada;
    p.classList.toggle('reunion-provisional', !t.final);
    const saltar = guardada && REUNIONES.ficha.audio?.fragmentos && controlTramoReunion(t);
    const texto = textoReunion('span', '');
    pintarTextoVoz(texto, t.texto || '', t.menciones);
    const conTiempo = t.final && Number.isFinite(t.inicioMs) && t.inicioMs >= 0;
    const marca = conTiempo ? textoReunion('span', formatoDuracionVoz(t.inicioMs), 'reunion-marca-tiempo') : null;
    if (saltar) {
      saltar.append(marca, texto);
      p.replaceChildren(saltar);
    } else p.replaceChildren(...(marca ? [marca, texto] : [texto]));
    return p;
  });
  if (!nodos.length) {
    const vacio = anteriores.get('vacio') || textoReunion('div', '', 'reunion-sin-tramos');
    vacio._clave = 'vacio';
    vacio.textContent = guardada ? 'Esta reunión no tiene transcripción.' : 'Lo que se diga aparecerá aquí, tramo a tramo.';
    nodos.push(vacio);
  }
  contenedor.replaceChildren(...nodos);
  if (REUNIONES.pagina?.anteponer) {
    contenedor.scrollTop = scroll + contenedor.scrollHeight - REUNIONES.pagina.anteponer;
    REUNIONES.pagina.anteponer = null;
  } else contenedor.scrollTop = pegado ? contenedor.scrollHeight : scroll;
}

const VOZ_REDUCIDA = matchMedia('(prefers-reduced-motion: reduce)');

const VIS_REUNION = { id: null, niveles: [], suave: 0, ultimo: 0, cuadro: null, brillo: -1, colores: null, piel: '' };
const VIS_PASO_MS = 64, VIS_MAX = 160;
const VIS_FANTASMA = Array.from({ length: VIS_MAX }, (_, i) => .16 + .14 * Math.abs(Math.sin(i * .61) * Math.sin(i * .23 + 1.3)));

function coloresVisReunion(canvas) {
  const piel = document.documentElement.dataset.skin + '|' + matchMedia('(prefers-color-scheme: dark)').matches;
  if (VIS_REUNION.colores && VIS_REUNION.piel === piel) return VIS_REUNION.colores;
  const estilos = getComputedStyle(canvas);
  VIS_REUNION.piel = piel;
  return (VIS_REUNION.colores = Object.fromEntries(['acento', 'aviso', 'tenue'].map((n) => [n, estilos.getPropertyValue('--' + n).trim()])));
}

function prepararLienzoReunion(canvas) {
  const w = canvas.clientWidth, h = canvas.clientHeight;
  if (!w || !h) return null;
  const escala = Math.min(2, window.devicePixelRatio || 1);
  if (canvas.width !== Math.round(w * escala) || canvas.height !== Math.round(h * escala)) {
    canvas.width = Math.round(w * escala); canvas.height = Math.round(h * escala);
  }
  const ctx = canvas.getContext('2d');
  if (!ctx) return null;
  ctx.setTransform(escala, 0, 0, escala, 0, 0);
  ctx.clearRect(0, 0, w, h);
  return { ctx, w, h };
}

function capsulaReunion(ctx, x, y, ancho, alto) {
  if (ctx.roundRect) { ctx.beginPath(); ctx.roundRect(x, y, ancho, alto, ancho / 2); ctx.fill(); }
  else ctx.fillRect(x, y, ancho, alto);
}

function dibujarNivelReunion(s, estado) {
  const canvas = $('#reunion-visualizador');
  const lienzo = prepararLienzoReunion(canvas);
  if (!lienzo) return;
  const { ctx, w, h } = lienzo;
  const V = VIS_REUNION, id = REUNIONES.ficha?.reunionId;
  if (V.id !== id) { V.id = id; V.niveles = []; V.suave = 0; V.ultimo = 0; }
  const vivo = vozActiva(s) && s.estado !== 'cerrando' && s.estado !== 'preparando';
  const reducido = VOZ_REDUCIDA.matches;
  const ahora = performance.now();
  if (vivo) {
    const objetivo = s.nivel ?? .14 + .07 * Math.sin(ahora / 540);
    V.suave += (Math.pow(objetivo, .72) - V.suave) * (reducido ? 1 : .2);
    if (!V.ultimo || ahora - V.ultimo > VIS_PASO_MS * 12) V.ultimo = ahora - VIS_PASO_MS;
    while (ahora - V.ultimo >= VIS_PASO_MS) {
      V.niveles.push(Math.min(1, V.suave * (.7 + .3 * Math.random())));
      V.ultimo += VIS_PASO_MS;
    }
    if (V.niveles.length > VIS_MAX) V.niveles.splice(0, V.niveles.length - VIS_MAX);
  } else V.suave *= .6;
  const colores = coloresVisReunion(canvas);
  const estela = V.niveles.length > 6 && estado !== 'borrador';
  ctx.fillStyle = vivo ? colores[s.estado === 'recuperando' ? 'aviso' : 'acento'] : colores.tenue;
  const paso = 6, ancho = 3, centro = w / 2, borde = centro - 16;
  const fase = vivo && !reducido ? Math.min(1, (ahora - V.ultimo) / VIS_PASO_MS) : 0;
  const opaco = vivo ? 1 : estela ? .55 : .4;
  for (let k = 0; (k + fase) * paso < borde; k++) {
    const dato = V.niveles[V.niveles.length - 1 - k];
    if (vivo ? dato == null : estela && dato == null) continue;
    const nivel = vivo || estela ? dato : VIS_FANTASMA[k % VIS_MAX];
    const lejos = (k + fase) * paso / borde;
    const forma = Math.pow(Math.cos(lejos * Math.PI / 2), 1.4);
    const alto = Math.max(3, h * .72 * nivel * (.3 + .7 * forma));
    ctx.globalAlpha = opaco * (.16 + .84 * forma);
    for (const lado of k || fase ? [-1, 1] : [1]) capsulaReunion(ctx, centro + lado * (k + fase) * paso - ancho / 2, (h - alto) / 2, ancho, alto);
  }
  if (vivo) {
    ctx.globalAlpha = 1;
    const alto = Math.max(4, h * .72 * V.suave);
    capsulaReunion(ctx, centro - ancho / 2, (h - alto) / 2, ancho, alto);
  }
  ctx.globalAlpha = 1;
  const brillo = Math.round((vivo ? V.suave : 0) * 50) / 50;
  if (brillo !== V.brillo) { V.brillo = brillo; $('#reunion-escenario').style.setProperty('--nivel', String(brillo)); }
  if (vivo && !reducido && V.cuadro == null) {
    V.cuadro = requestAnimationFrame(() => {
      V.cuadro = null;
      const sesion = sesionDeReunion(REUNIONES.ficha?.reunionId);
      if (reunionVisible() && sesion && REUNIONES.ficha.estado !== 'guardada') dibujarNivelReunion(sesion, REUNIONES.ficha.estado);
    });
  }
}

function pintarDetalleD6(f, s) {
  const guardada = f.estado === 'guardada';
  const activa = vozActiva(s);
  const campo = $('#reunion-h2');
  const renombre = renombresReunion.get(f.reunionId);
  if (reunionDelCampoTitulo !== f.reunionId || document.activeElement !== campo) editandoTituloReunion = false;
  if (!editandoTituloReunion) {
    const titulo = renombre?.titulo ?? (f.titulo || 'Sin título');
    if (campo.value !== titulo) campo.value = titulo;
  }
  reunionDelCampoTitulo = f.reunionId;
  const estadoTitulo = $('#reunion-estado-titulo');
  const textoEstado = renombre?.guardando ? 'Guardando título…' : renombre?.error || '';
  if (estadoTitulo.textContent !== textoEstado) estadoTitulo.textContent = textoEstado;
  $('#reunion-reintentar-titulo').hidden = !renombre?.error;
  $('#reunion-fecha').textContent = fechaLargaReunion(f.creadaMs);
  const ubicacion = $('#reunion-ubicacion');
  const claveDestino = JSON.stringify([f.destino, f.proyectoDisponible]);
  if (ubicacion._destino !== claveDestino) {
    ubicacion._destino = claveDestino;
    ubicacion.replaceChildren(chipProyectoReunion(f.destino, f.proyectoDisponible !== false));
  }
  $('#reunion-pestanas').hidden = !guardada;
  $('.reunion-cab-acciones').hidden = !guardada;
  $('.reunion-reloj').hidden = guardada;
  $('#reunion-paginacion').hidden = !guardada;
  const duracion = $('#reunion-duracion-detalle');
  duracion.hidden = !guardada;
  duracion.textContent = formatoDuracionVoz(f.duracionMs ?? s?.duracionMs) + ' de grabación';
  const interrumpida = !activa && f.estado === 'interrumpida';
  $('#reunion-interrupcion').hidden = !interrumpida;
  const motivo = f.motivo || s?.motivo;
  $('#reunion-motivo-fin').textContent = !interrumpida ? '' : motivo
    ? errorVoz({ codigo: motivo }).texto : 'Puedes continuar desde el último tramo guardado.';
  $('#reunion-continuar-aviso').disabled = !!REUNIONES.peticion;
  $('#reunion-permiso').hidden = guardada || REUNIONES.errorAccion?.tipo !== 'permisos' || !REUNIONES.error;
  const tab = guardada ? REUNIONES.pestana || 'minuta' : 'transcripcion';
  for (const nombre of ['minuta','transcripcion','audio']) {
    $('#reunion-panel-' + nombre).hidden = tab !== nombre;
    $('#reunion-pestanas [data-reunion-tab="' + nombre + '"]').setAttribute('aria-pressed', String(tab === nombre));
  }
  $('#reunion-escenario').hidden = guardada;
  $('#vista-reuniones').dataset.captura = s?.estado || f.estado;
  $('.reunion-controles').hidden = guardada;
  const motor = s?.motor || opcionesVoz().motor;
  $('#reunion-motores-control').textContent = MOTORES_REUNION[motor] || MOTORES_REUNION.auto;
  $('#reunion-pista').textContent = guardada || activa ? '' : f.estado === 'borrador' ? 'Pulsa Espacio para empezar a grabar' :
    f.estado === 'pausada' ? 'En pausa · Espacio para continuar' : '';
  if (guardada) {
    pintarMinutaD6();
    const conAudio = !!f.audio?.fragmentos;
    $('.reunion-reproductor').hidden = !conAudio;
    $('.reunion-velocidad').hidden = !conAudio;
    if (tab === 'audio' && REUNIONES.picos && $('#reunion-picos')._pintado !== REUNIONES.picos) requestAnimationFrame(actualizarPosicionReunion);
  } else dibujarNivelReunion(s, f.estado);
}

async function leerPicosReunion(reunionId) {
  if (!reunionId || REUNIONES.picos?.reunionId === reunionId) return;
  try {
    const datos = await invoke('reunion_audio_picos', { reunionId, columnas: 320 });
    if (REUNIONES.ficha?.reunionId !== reunionId || !Array.isArray(datos?.picos)) return;
    REUNIONES.picos = { ...datos, reunionId };
    requestAnimationFrame(actualizarPosicionReunion);
  } catch (e) { mostrarErrorReunion(e); }
}

function posicionAudioReunion() {
  const a = REUNIONES.audio;
  return a ? (a.inicioMs || 0) + a.nodo.currentTime * 1000 : REUNIONES.posicion || 0;
}

function pintarPicosReunion() {
  const datos = REUNIONES.picos;
  const canvas = $('#reunion-picos');
  if (!datos || REUNIONES.pestana !== 'audio') return;
  const lienzo = prepararLienzoReunion(canvas);
  if (!lienzo) return;
  canvas._pintado = datos;
  const { ctx, w, h } = lienzo;
  const colores = coloresVisReunion(canvas);
  const total = datos.duracionMs || 1, paso = 4, ancho = 2.5, barras = Math.max(1, Math.floor(w / paso));
  const cabezal = Math.min(1, posicionAudioReunion() / total) * w;
  const huecos = (datos.huecos || []).map((hueco) => [hueco.desdeMs * w / total, hueco.hastaMs * w / total]);
  for (let i = 0; i < barras; i++) {
    const x = i * paso;
    if (huecos.some(([a, b]) => x >= a && x < b)) continue;
    const desde = Math.floor(i * datos.picos.length / barras), hasta = Math.max(desde + 1, Math.floor((i + 1) * datos.picos.length / barras));
    let pico = 0;
    for (let j = desde; j < hasta; j++) pico = Math.max(pico, datos.picos[j] || 0);
    const alto = Math.max(3, pico / 255 * h * .86);
    const oido = x + ancho <= cabezal;
    ctx.fillStyle = oido ? colores.acento : colores.tenue;
    ctx.globalAlpha = oido ? 1 : .5;
    capsulaReunion(ctx, x, (h - alto) / 2, ancho, alto);
  }
  ctx.globalAlpha = .8;
  ctx.strokeStyle = colores.aviso;
  for (const [desde, hasta] of huecos) {
    const largo = Math.max(3, hasta - desde);
    ctx.save(); ctx.beginPath(); ctx.rect(desde, 0, largo, h); ctx.clip(); ctx.beginPath();
    for (let i = desde - h; i < desde + largo; i += 7) { ctx.moveTo(i, h); ctx.lineTo(i + h, 0); }
    ctx.stroke(); ctx.restore();
  }
  if (REUNIONES.audio || cabezal > 0) {
    ctx.globalAlpha = 1;
    ctx.fillStyle = colores.acento;
    ctx.fillRect(Math.min(w - 2, Math.max(0, cabezal - 1)), 0, 2, h);
  }
  ctx.globalAlpha = 1;
  $('#reunion-posicion').max = String(datos.duracionMs || 0);
}

function actualizarPosicionReunion() {
  const posicion = posicionAudioReunion();
  $('#reunion-posicion').value = String(posicion);
  $('#reunion-posicion-tiempo').textContent = formatoDuracionVoz(posicion) + ' / ' + formatoDuracionVoz(REUNIONES.picos?.duracionMs || 0);
  pintarPicosReunion();
}

function pintarBotonAudioReunion() {
  const sonando = !!REUNIONES.audio && !REUNIONES.audio.nodo.paused;
  const boton = $('#reunion-reproducir');
  if (boton._sonando === sonando) return;
  boton._sonando = sonando;
  boton.replaceChildren(iconoD6(sonando ? 'pausa' : 'play'));
  boton.setAttribute('aria-label', sonando ? 'Pausar audio' : 'Reproducir audio');
  boton.title = sonando ? 'Pausar audio' : 'Reproducir audio';
}

function alternarAudioReunion() {
  const a = REUNIONES.audio;
  if (!a) return reproducirAudioReunion(REUNIONES.ficha);
  if (a.nodo.paused) void a.nodo.play().catch(() => {});
  else a.nodo.pause();
}

async function saltarAudioReunion(ms) {
  const f = REUNIONES.ficha;
  if (!f?.audio?.fragmentos || !Number.isFinite(ms)) return;
  const salto = REUNIONES.salto = {};
  if (REUNIONES.picos?.huecos?.some((h) => ms >= h.desdeMs && ms < h.hastaMs)) {
    mostrarErrorReunion({ codigo: 'AUDIO_INCOMPLETO' });
    return;
  }
  const a = REUNIONES.audio;
  if (a && ms >= a.inicioMs && ms < a.inicioMs + a.duracionMs) {
    a.nodo.currentTime = (ms - a.inicioMs) / 1000;
    actualizarPosicionReunion();
    return;
  }
  try {
    const ref = await invoke('reunion_audio_ubicar', { reunionId: f.reunionId, tiempoMs: Math.round(ms) });
    if (REUNIONES.salto === salto && REUNIONES.ficha === f && ref) await reproducirAudioReunion(f, ref);
  } catch (e) { if (REUNIONES.salto === salto) mostrarErrorReunion(e); }
}

async function leerMinutaReunion(reunionId) {
  try {
    const r = await invoke('reunion_minuta_leer', { reunionId });
    if (REUNIONES.ficha?.reunionId === reunionId && r) REUNIONES.minuta = r;
  } catch (e) { if (REUNIONES.ficha?.reunionId === reunionId) mostrarErrorReunion(e); }
  programarPintadoReunion();
}

const MOTIVOS_MINUTA = {
  MOTOR_NO_DISPONIBLE: 'El proveedor o modelo seleccionado no está disponible. Elige otro e inténtalo de nuevo.',
  MINUTA_PROVEEDOR: 'El proveedor seleccionado no está disponible. Comprueba su configuración o elige otro.',
  MINUTA_ADAPTADOR: 'Este proveedor no puede generar una minuta con las herramientas desactivadas.',
  MINUTA_RESPUESTA: 'El modelo no devolvió una minuta válida. Puedes reintentar con otro modelo.',
  MINUTA_CANCELADA: 'Puedes volver a generar la minuta cuando quieras.',
  TRANSCRIPCION_VACIA: 'La reunión aún no tiene tramos de transcripción confirmados.',
};

function seccionMinuta(icono, titulo, cuenta, contenido) {
  const bloque = textoReunion('section', '', 'reunion-seccion');
  const h = textoReunion('h3', '');
  h.append(iconoD6(icono), titulo);
  if (cuenta != null) h.append(textoReunion('small', String(cuenta)));
  bloque.append(h, contenido);
  return bloque;
}

function vinetaMinuta(icono) {
  const v = textoReunion('span', '', 'reunion-vineta');
  if (icono) v.append(iconoD6(icono));
  v.setAttribute('aria-hidden', 'true');
  return v;
}

function textoPlanoMinuta(f, m) {
  const lineas = ['# ' + (f?.titulo || 'Reunión'), '', '## Resumen', m.resumen || '', '', '## Decisiones'];
  lineas.push(...((m.decisiones || []).length ? m.decisiones.map((d) => '- ' + d) : ['Sin decisiones registradas.']), '', '## Tareas');
  lineas.push(...((m.tareas || []).length ? m.tareas.map((t) => '- [ ] ' + (t.texto || '') +
    (t.responsable ? ' · ' + t.responsable : '') + (t.fecha ? ' · ' + t.fecha : '')) : ['Sin tareas registradas.']));
  return lineas.join('\n');
}

function documentoMinuta(data) {
  const m = data.minuta;
  const doc = textoReunion('div', '', 'reunion-documento-minuta');
  doc.append(seccionMinuta('reuniones', 'Resumen', null, textoReunion('p', m.resumen || '')));
  const decisiones = document.createElement('ul');
  for (const d of m.decisiones || []) {
    const fila = textoReunion('li', '');
    fila.append(vinetaMinuta('check'), textoReunion('div', d));
    decisiones.append(fila);
  }
  doc.append(seccionMinuta('bandera', 'Decisiones', (m.decisiones || []).length, (m.decisiones || []).length
    ? decisiones : textoReunion('p', 'No se registraron decisiones.', 'reunion-sin-datos')));
  const tareas = textoReunion('ul', '', 'reunion-tareas-minuta');
  for (const t of m.tareas || []) {
    const fila = textoReunion('li', '');
    const texto = textoReunion('div', t.texto || '');
    const chips = textoReunion('div', '', 'reunion-tarea-meta');
    if (t.responsable) chips.append(chipPersonaReunion(t.responsable));
    for (const [valor, vacio] of [[t.responsable ? '' : 'Sin responsable', true], [t.fecha || 'Sin fecha', !t.fecha]]) {
      if (!valor) continue;
      const chip = textoReunion('span', valor, 'reunion-chip');
      chip.dataset.plano = '';
      if (vacio) chip.dataset.vacio = '';
      chips.append(chip);
    }
    if (t.incierta) texto.append(marcaInciertaMinuta());
    fila.append(vinetaMinuta(), texto, chips);
    tareas.append(fila);
  }
  doc.append(seccionMinuta('todo', 'Tareas', (m.tareas || []).length, (m.tareas || []).length
    ? tareas : textoReunion('p', 'No se registraron tareas.', 'reunion-sin-datos')));
  if (m.atribucionesInciertas?.length) {
    const fuentes = document.createElement('ul');
    for (const f of m.atribucionesInciertas) {
      const fila = textoReunion('li', '');
      fila.append(vinetaMinuta('alerta'), textoReunion('div', f));
      fuentes.append(fila);
    }
    doc.append(seccionMinuta('alerta', marcaInciertaMinuta(), m.atribucionesInciertas.length, fuentes));
  }
  const pie = textoReunion('div', '', 'reunion-pie-minuta');
  const origen = data.proveedor ? 'Generada con ' + (PROV[data.proveedor]?.nombre || data.proveedor) +
    (data.modelo ? ' · ' + data.modelo : '') : '';
  const copiar = textoReunion('button', '', 'boton');
  copiar.type = 'button';
  copiar.append(iconoD6('copiar'), 'Copiar minuta');
  copiar.onclick = () => navigator.clipboard.writeText(textoPlanoMinuta(REUNIONES.ficha, m))
    .then(() => tostada('Minuta copiada.'), () => tostada('No se pudo copiar la minuta.'));
  pie.append(textoReunion('span', origen), copiar);
  doc.append(pie);
  return doc;
}

function pintarMinutaD6() {
  const data = REUNIONES.minuta;
  const nodo = $('#reunion-minuta');
  if (nodo._pintada && nodo._datos === data) return;
  nodo._pintada = true;
  nodo._datos = data;
  const estado = data?.estado || 'pendiente';
  const m = data?.minuta, generando = estado === 'generando';
  const fallida = estado === 'fallida' || estado === 'cancelada';
  const partes = [];
  if (generando) {
    const tarjeta = textoReunion('div', '', 'reunion-generando');
    const barra = textoReunion('div', '', 'reunion-esqueleto');
    const p = document.createElement('progress');
    if (Number.isFinite(data.total) && data.total > 0) { p.max = data.total; p.value = data.hechos || 0; }
    p.setAttribute('aria-label', 'Progreso de la minuta');
    barra.setAttribute('aria-hidden', 'true');
    barra.append(document.createElement('i'), document.createElement('i'), document.createElement('i'));
    tarjeta.append(textoReunion('h3', ({ leyendo: 'Preparando la transcripción', sintetizando: 'Redactando la minuta',
      guardando: 'Guardando la minuta' })[data.fase] || 'Generando minuta'), p, barra);
    partes.push(tarjeta);
  } else if (fallida) {
    const tarjeta = textoReunion('div', '', 'reunion-falla-minuta');
    const cuerpo = textoReunion('div', '');
    cuerpo.append(textoReunion('h3', estado === 'cancelada' ? 'Generación cancelada' : 'No pudimos generar la minuta'),
      textoReunion('p', MOTIVOS_MINUTA[data.motivo] || 'No se pudo completar la minuta. Revisa el proveedor o el modelo seleccionado.'));
    const reintentar = textoReunion('button', 'Reintentar', 'boton');
    reintentar.type = 'button';
    reintentar.onclick = () => abrirDialogoReunion('minuta');
    tarjeta.append(iconoD6('alerta'), cuerpo, reintentar);
    partes.push(tarjeta);
  } else if (!m) {
    const vacio = textoReunion('div', '', 'reunion-estado-minuta');
    const glifo = textoReunion('span', '', 'reunion-hoja-glifo');
    glifo.append(iconoD6('check'));
    const generar = textoReunion('button', 'Generar minuta', 'boton primario');
    generar.type = 'button';
    generar.onclick = () => abrirDialogoReunion('minuta');
    vacio.append(glifo, textoReunion('h3', 'Aún no hay minuta'),
      textoReunion('p', 'La transcripción está guardada. Conviértela en un resumen con decisiones y tareas cuando la necesites.'), generar);
    partes.push(vacio);
  }
  if (m) {
    if (fallida || generando) partes.push(textoReunion('h3', 'Versión anterior', 'reunion-version-minuta'));
    partes.push(documentoMinuta(data));
  }
  nodo.replaceChildren(...partes);
  $('#reunion-generar').textContent = m ? 'Regenerar' : 'Generar minuta';
  $('#reunion-generar').hidden = generando || fallida || !m;
  $('#reunion-cancelar-minuta').hidden = !generando;
  const chat = $('#reunion-iniciar-chat');
  chat.disabled = generando;
  chat.title = generando ? 'Espera a la minuta' : '';
  $('#reunion-iniciar-accion').title = chat.title;
  chat.classList.toggle('primario', !!m);
}

function marcaInciertaMinuta() {
  const marca = textoReunion('span', '', 'reunion-atribucion');
  marca.append(iconoD6('alerta'), document.createTextNode('Atribución incierta'));
  return marca;
}

function opcionesCatalogoD6(proveedor) {
  return catalogoModelosCompositor({ proveedor, modelo: '' }).map(({ id, nombre, legado }) => [id, nombre, legado]);
}

const MOTIVO_ADAPTADOR_MINUTA = 'Este proveedor externo no garantiza la ejecución sin herramientas.';
const proveedorMinuta = (p) => ['claude', 'codex', 'gemini'].includes(p);

function opcionD6(id, texto) {
  const opcion = textoReunion('option', texto);
  opcion.value = id;
  return opcion;
}

function abrirDialogoReunion(tipo) {
  const f = REUNIONES.ficha;
  if (!f) return;
  const chat = tipo === 'chat', proyecto = f.destino?.tipo === 'proyecto' && f.proyectoDisponible !== false ? f.destino.ruta : '';
  const proveedores = provDisponibles();
  const habilitado = chat ? proveedores.length > 0 : proveedores.some(proveedorMinuta);
  REUNIONES.dialogo = { tipo, reunionId: f.reunionId, proyecto, operacionId: crypto.randomUUID() };
  $('#reunion-dialogo-glifo').replaceChildren(iconoD6(chat ? 'chat' : 'check'));
  $('#reunion-dialogo-titulo').textContent = chat ? 'Iniciar chat' : 'Generar minuta';
  $('#reunion-dialogo-datos').textContent = chat ? 'Abre un chat con los materiales de la reunión. Tú decides cuándo enviarlos.' :
    'Resumen, decisiones y tareas a partir de la transcripción.';
  $('#reunion-dialogo-error').textContent = habilitado ? '' :
    proveedores.length ? MOTIVO_ADAPTADOR_MINUTA : 'Conecta un proveedor en Ajustes.';
  $('#reunion-dialogo-confirmar').textContent = chat ? 'Abrir chat' : 'Generar minuta';
  $('#reunion-dialogo-confirmar').disabled = !habilitado;
  $('#reunion-chat-campo-proyecto').hidden = !chat;
  $('#reunion-chat-campo-adjuntos').hidden = !chat;
  $('#reunion-comparte').hidden = chat;
  $('#reunion-chat-elige-proyecto').hidden = true;
  pintarProyectoChatReunion(proyecto);
  const fuentes = [['Transcripción', 'reuniones', f.transcripcionBytes]];
  if (REUNIONES.minuta?.minuta) fuentes.push(['Minuta', 'check', REUNIONES.minuta.bytes]);
  if (f.audio?.fragmentos) fuentes.push([f.audio.estado === 'parcial' ? 'Audio parcial' : 'Audio', 'audio',
    f.audio.duracionMs * 32 + 44]);
  $('#reunion-chat-adjuntos').replaceChildren(...fuentes.map(([nombre, icono, bytes]) => {
    const fila = textoReunion('p', '', 'reunion-adjunto');
    fila.append(iconoD6(icono), document.createTextNode(nombre));
    if (Number.isFinite(bytes)) fila.append(textoReunion('small', (bytes / 1024).toLocaleString('es',{maximumFractionDigits:1}) + ' KB'));
    return fila;
  }));
  const selector = $('#reunion-proveedor');
  selector.replaceChildren(...proveedores.map((p) => {
    const limitada = !chat && !proveedorMinuta(p);
    const opcion = opcionD6(p, PROV[p].nombre + (limitada ? ' · Sin minuta' : ''));
    opcion.disabled = limitada;
    if (limitada) opcion.title = MOTIVO_ADAPTADOR_MINUTA;
    return opcion;
  }));
  const primero = proveedores.find((p) => chat || proveedorMinuta(p));
  if (primero) selector.value = primero;
  selector.onchange?.();
  if (!$('#reunion-dialogo').open) $('#reunion-dialogo').showModal();
}

function pintarProyectoChatReunion(ruta) {
  const boton = $('#reunion-chat-proyecto');
  const nombre = ruta ? chipProyectoReunion({ tipo: 'proyecto', ruta }) : document.createTextNode('Elegir proyecto…');
  boton.replaceChildren(iconoD6('carpeta'), nombre, iconoD6('flecha'));
}

function pintarSelectorReunion(campo) {
  const sel = $('#reunion-' + campo), lista = $('#reunion-lista-' + campo);
  const proveedor = campo === 'proveedor';
  const boton = (o) => {
    const b = textoReunion('button', '', proveedor ? 'reunion-opcion' : 'reunion-modelo');
    const [nombre, nota] = String(o.textContent).split(' · Sin minuta');
    b.type = 'button';
    b.setAttribute('role', 'radio');
    b.setAttribute('aria-checked', String(o.value === sel.value));
    b.disabled = !!o.disabled;
    if (o.title) b.title = o.title;
    if (proveedor) {
      const texto = textoReunion('span', '', 'reunion-opcion-texto');
      texto.append(textoReunion('strong', nombre), textoReunion('small', nota === undefined ? modelosDeProveedorReunion(o.value) : 'Sin minuta'));
      b.append(texto);
    } else {
      const marca = textoReunion('span', '', 'reunion-marca');
      marca.append(iconoD6('check'));
      b.append(textoReunion('span', nombre), marca);
    }
    b.onclick = () => {
      if (sel.value === o.value) return;
      sel.value = o.value;
      sel.onchange?.();
    };
    return b;
  };
  const nodos = [];
  for (const hijo of sel.children || []) {
    if (hijo.tagName === 'OPTGROUP') nodos.push(textoReunion('div', hijo.label, 'reunion-modelos-grupo'), ...[...hijo.children].map(boton));
    else nodos.push(boton(hijo));
  }
  lista.replaceChildren(...nodos);
}

function modelosDeProveedorReunion(proveedor) {
  const n = opcionesCatalogoD6(proveedor).length - 1;
  return n > 0 ? n + (n === 1 ? ' modelo' : ' modelos') : 'Modelo automático';
}

function conectarDialogoReunion() {
  const dialogo = $('#reunion-dialogo');
  $('#reunion-dialogo-cerrar').onclick = () => dialogo.close();
  $('#reunion-dialogo-x').onclick = () => dialogo.close();
  dialogo.onclick = (e) => { if (e.target === dialogo) dialogo.close(); };
  $('#reunion-modelo').onchange = () => pintarSelectorReunion('modelo');
  $('#reunion-proveedor').onchange = () => {
    const p = $('#reunion-proveedor').value;
    const modelos = opcionesCatalogoD6(p);
    const anteriores = document.createElement('optgroup');
    anteriores.label = 'Modelos anteriores';
    anteriores.append(...modelos.filter(([, , legado]) => legado).map(([id, nombre]) => opcionD6(id, nombre)));
    const actuales = modelos.filter(([, , legado]) => !legado).map(([id, nombre]) => opcionD6(id, nombre));
    if (anteriores.children.length) actuales.push(anteriores);
    $('#reunion-modelo').replaceChildren(...actuales);
    pintarSelectorReunion('proveedor');
    pintarSelectorReunion('modelo');
  };
  $('#reunion-chat-proyecto').onclick = (ev) => seleccionarProyectoD6(ev, (ruta) => {
    if (!REUNIONES.dialogo) return;
    REUNIONES.dialogo.proyecto = ruta; pintarProyectoChatReunion(ruta);
    $('#reunion-dialogo-error').textContent = '';
  });
  $('#reunion-dialogo-form').onsubmit = async (ev) => {
    ev.preventDefault();
    const d = REUNIONES.dialogo;
    if (!d || d.pendiente) return;
    const proveedor = $('#reunion-proveedor').value, modelo = $('#reunion-modelo').value;
    const error = $('#reunion-dialogo-error');
    if (!proveedor || d.tipo === 'minuta' && !proveedorMinuta(proveedor)) return;
    if (d.tipo === 'chat' && !d.proyecto) { error.textContent = 'Elige un proyecto para abrir el chat.'; return; }
    d.pendiente = true;
    $('#reunion-dialogo-confirmar').disabled = true;
    try {
      if (d.tipo === 'minuta') {
        dialogo.close();
        REUNIONES.pestana = 'minuta';
        REUNIONES.minuta = { ...REUNIONES.minuta, estado: 'generando', fase: 'leyendo' };
        programarPintadoReunion();
        await invoke('reunion_minuta_generar', { reunionId: d.reunionId, operacionId: d.operacionId, proveedor, modelo });
        await leerMinutaReunion(d.reunionId);
      } else {
        const r = await invoke('reunion_iniciar_chat', { reunionId: d.reunionId, proyecto: d.proyecto, proveedor, modelo });
        if (REUNIONES.dialogo !== d || !dialogo.open) return;
        if (!r?.proyecto || !Array.isArray(r.adjuntos)) throw new Error('MINUTA_RESPUESTA');
        const x = nuevoHilo(r.proyecto, { proveedor: r.proveedor, modelo: r.modelo, chatId: r.chatId });
        for (const a of r.adjuntos) adjuntarArchivo(x, a.ruta, a.nombre);
        volcarBorradorAhora(x);
        x.ui.texto.focus();
        dialogo.close();
      }
    } catch (e) {
      if (d.tipo === 'minuta' && REUNIONES.ficha?.reunionId === d.reunionId) {
        REUNIONES.minuta = { ...REUNIONES.minuta, estado: 'fallida', motivo: errorVoz(e).codigo };
        programarPintadoReunion();
      } else error.textContent = errorVoz(e).texto;
    } finally {
      d.pendiente = false;
      if (REUNIONES.dialogo === d) $('#reunion-dialogo-confirmar').disabled = false;
    }
  };
}
