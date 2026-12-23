/* Subagentes y tareas en segundo plano. */

function subDe(x, padre) {
  let s = x.subagentes.get(padre);
  if (!s) {
    s = { id: padre, descripcion: 'Subagente', clase: null, estado: 'corriendo', mensajes: [], pasos: 0, inicio: Date.now(), dom: null, texto: null, pegado: true };
    x.subagentes.set(padre, s);
  }
  return s;
}

function nuevoSubagente(x, ev) {
  const s = subDe(x, ev.id);
  s.descripcion = ev.entrada?.description || s.descripcion;
  s.clase = ev.entrada?.subagent_type || s.clase;
  pintarCabeceraHilo(x);
  if (x.ui.lateral.classList.contains('oculto') === false) pintarSubagentes(x);
}

function registrarSub(x, padre, ev) {
  const s = subDe(x, padre);
  if (ev.tipo === 'pensando') {
    if (ev.delta) {
      s.pensamiento = ((s.pensamiento || '') + ev.delta).slice(-1200);
      const sus = typeof resumenSusurro === 'function' ? resumenSusurro(s.pensamiento, 1) : '';
      if (sus) s.progreso = sus;
    }
    pintarPestanasSub(x);
    return;
  }
  if (ev.tipo === 'texto_inicio') {
    if (s.texto) cerrarTexto(s);
    const m = { rol: 'asistente', prov: x.proveedor, modelo: s.clase || modeloActivoId(x), texto: '' };
    s.texto = m;
    s.mensajes.push(m);
    if (s.dom) {
      s.dom.appendChild(nodo(x, m));
      m.el?.classList.add('cursor');
      if (s.pegado !== false && s.dom.parentElement) s.dom.parentElement.scrollTop = s.dom.parentElement.scrollHeight;
    }
    return;
  }
  if (ev.tipo === 'texto') {
    if (!s.texto) {
      s.texto = { rol: 'asistente', prov: x.proveedor, modelo: s.clase || modeloActivoId(x), texto: '' };
      s.mensajes.push(s.texto);
      if (s.dom) s.dom.appendChild(nodo(x, s.texto));
    }
    s.texto.texto += ev.delta || '';
    if (s.texto.el && s.raf == null) {
      const m = s.texto;
      s.raf = requestAnimationFrame(() => {
        s.raf = null;
        if (!m.el || s.texto !== m) return;
        pintarMarkdownStreaming(m.el, m.texto);
        m.el.classList.add('cursor');
        if (s.pegado !== false && s.dom?.parentElement) s.dom.parentElement.scrollTop = s.dom.parentElement.scrollHeight;
      });
    }
    return;
  }
  const m = (() => {
    switch (ev.tipo) {
      case 'mensaje_completo':
        if (ev.rol === 'asistente' && s.texto) {
          cerrarTexto(s);
          return null;
        }
        return { rol: ev.rol, prov: x.proveedor, modelo: s.clase || modeloActivoId(x), texto: ev.texto };
      case 'herramienta': {
        if (s.texto) cerrarTexto(s);
        const ya = ev.id && s.mensajes.find((h) => h.rol === 'herramienta' && h.id === ev.id);
        if (ya) {
          ya.nombre = ev.nombre || ya.nombre;
          ya.entrada = ev.entrada;
          if (ya.el) ya.el.replaceWith(nodo(x, ya));
          return null;
        }
        s.pasos++;
        return { rol: 'herramienta', id: ev.id, nombre: ev.nombre, entrada: ev.entrada, resultado: null };
      }
      case 'resultado_herramienta': {
        const h = s.mensajes.find((m) => m.rol === 'herramienta' && m.id === ev.id);
        if (h) {
          Object.assign(h, { resultado: ev.texto, error: ev.error, detalle: ev.detalle, imagenes: ev.imagenes, imagenes_omitidas: ev.imagenes_omitidas });
          if (h.el) { const viejo = h.el; viejo.replaceWith(nodo(x, h)); }
        }
        return null;
      }
      default: return null;
    }
  })();
  if (m) {
    s.mensajes.push(m);
    if (s.dom) {
      s.dom.appendChild(nodo(x, m));
      if (s.pegado !== false && s.dom.parentElement) s.dom.parentElement.scrollTop = s.dom.parentElement.scrollHeight;
    }
  }

  const linea = x.mensajes.find((mm) => mm.rol === 'herramienta' && mm.id === padre);
  if (linea && ev.tipo === 'herramienta') {
    (linea.subpasos ||= []).push({ nombre: ev.nombre, resumen: resumen(ev.nombre, ev.entrada) });
    if (linea.el) { const viejo = linea.el, abierta = viejo.classList.contains('abierta'); const n = nodo(x, linea); if (abierta) n.classList.add('abierta'); viejo.replaceWith(n); }
  }
  pintarPestanasSub(x);
}

function registrarTarea(x, ev) {
  const id = ev.tool_use_id || [...x.subagentes.values()].find((s) => s.taskId === ev.task_id)?.id;
  if (!id) return;
  const s = subDe(x, id);
  s.taskId = ev.task_id;
  const corriendo = ['corriendo', 'running', 'in_progress', 'started'].includes(ev.estado);
  if (ev.descripcion && corriendo && !s.descripcionFija) s.progreso = ev.descripcion;
  if (ev.resumen) s.resumen = ev.resumen;
  if (ev.clase) s.clase = ev.clase;
  s.segundoPlano = ev.segundo_plano || s.segundoPlano;
  s.estado = corriendo ? 'corriendo' : ev.estado;
  if (s.estado !== 'corriendo') {
    s.fin ||= Date.now();
    if (s.texto) cerrarTexto(s);
  }
  pintarPestanasSub(x);
  pintarCabeceraHilo(x);
}

function terminarSubagente(x, ev) {
  const s = x.subagentes.get(ev.id);
  if (!s) return;
  s.estado = ev.error ? 'failed' : 'completed';
  s.fin ||= Date.now();
  if (s.texto) cerrarTexto(s);
  s.resultado = ev.texto;
  pintarPestanasSub(x);
}

function alternarSubagentes(x, abrirId) {
  const lat = x.ui.lateral;
  const abrir = abrirId || lat.classList.contains('oculto');
  lat.classList.toggle('oculto', !abrir);
  x.ui.raiz.classList.toggle('con-lateral', abrir);
  if (abrir) { x.subSel = abrirId || x.subSel || [...x.subagentes.keys()].pop(); pintarSubagentes(x); }
}

const ESTADO_SUB = { corriendo: 'Trabajando', completed: 'Terminó', failed: 'Falló', killed: 'Detenido', stopped: 'Detenido' };
function pintarPestanasSub(x) {
  const t = x.ui.lateral.querySelector('.sub-tiras');
  if (!t) return;
  const htmlSub = [...x.subagentes.values()].map((s) => `<button class="sub-tira${s.id === x.subSel ? ' on' : ''}" data-sub-sel="${esc(s.id)}" title="${esc(s.descripcion)}">
      <span class="luz ${s.estado === 'corriendo' ? 'trabajando' : s.estado === 'completed' ? 'activo' : 'error'}"></span>
      <span class="nombre">${esc(s.descripcion)}</span><span class="n">${s.pasos}</span></button>`).join('');
  if (typeof reconciliarPistaHorizontal === 'function') {
    reconciliarPistaHorizontal(t, htmlSub);
  } else {
    const sl = t.scrollLeft;
    t.innerHTML = htmlSub;
    t.scrollLeft = sl;
  }
  const s = x.subagentes.get(x.subSel);
  const cab = x.ui.lateral.querySelector('.sub-estado');
  if (s && cab) {
    const seg = Math.round(((s.fin || Date.now()) - s.inicio) / 1000);
    const durTxt = s.hidratado ? (s.modelo ? ` · ${s.modelo}` : '') : ` · ${seg} s`;
    const btnDetener = s.estado === 'corriendo' && s.taskId && x.proveedor === 'claude'
      ? `<button class="sub-detener" data-sub-detener="${esc(s.id)}" title="Detener este subagente sin interrumpir el turno principal">Detener</button>`
      : '';
    cab.innerHTML = `<div><b>${esc(s.descripcion)}</b><br><span>${esc(s.clase || 'subagente')}${s.segundoPlano ? ' · en segundo plano' : ''} · ${ESTADO_SUB[s.estado] || s.estado} · ${s.pasos} paso${s.pasos === 1 ? '' : 's'}${esc(durTxt)}</span>${s.progreso && s.estado === 'corriendo' ? `<br><small>${esc(s.progreso)}</small>` : ''}</div>${btnDetener}`;
  }
}

function pintarSubagentes(x) {
  const lat = x.ui.lateral;
  if (!x.subagentes.size) {
    lat.innerHTML = `<div class="sub-cab"><b>Subagentes</b><button class="icono" data-sub-cerrar="1" title="Cerrar">${IC.cerrar}</button></div><div class="vacio">Cuando ${esc(nombreProv(x))} delegue trabajo a un subagente, aquí verás su progreso en vivo.</div>`;
    return;
  }
  lat.innerHTML = `<div class="sub-cab"><div class="sub-tiras"></div><button class="icono" data-sub-cerrar="1" title="Cerrar">${IC.cerrar}</button></div>
    <div class="sub-estado"></div><div class="desplazable sub-cuerpo"><div class="carril sub-carril"></div></div>`;
  vincularRuedaHorizontal(lat.querySelector('.sub-tiras'));
  const s = x.subagentes.get(x.subSel) || [...x.subagentes.values()].pop();
  x.subSel = s.id;
  for (const o of x.subagentes.values()) o.dom = null;
  s.dom = lat.querySelector('.sub-carril');
  for (const m of s.mensajes) s.dom.appendChild(nodo(x, m));
  if ((s.resultado || s.resumen) && s.estado !== 'corriendo') s.dom.insertAdjacentHTML('beforeend', `<div class="sistema">${s.resumen ? esc(s.resumen) : 'Resultado entregado al chat principal'}</div>`);
  pintarPestanasSub(x);
  const c = lat.querySelector('.sub-cuerpo');
  if (c) {
    c.addEventListener('scroll', () => {
      s.pegado = (c.scrollHeight - c.scrollTop - c.clientHeight) <= 32;
    }, { passive: true });
    if (s.estado === 'corriendo' && s.pegado !== false) c.scrollTop = c.scrollHeight;
  }
}

document.addEventListener('click', async (e) => {
  const pane = e.target.closest('.hilo-pane');
  if (!pane) return;
  const x = E.hilos.get(+pane.dataset.hilo);
  if (!x) return;
  const ver = e.target.closest('[data-ver-sub]');
  if (ver) { e.stopPropagation(); return alternarSubagentes(x, ver.dataset.verSub); }
  const sel = e.target.closest('[data-sub-sel]');
  if (sel) { x.subSel = sel.dataset.subSel; return pintarSubagentes(x); }
  const det = e.target.closest('[data-sub-detener]');
  if (det) {
    const s = x.subagentes.get(det.dataset.subDetener);
    if (s?.taskId) {
      try {
        await detenerSubagente(x, s.taskId);
      } catch (er) {
        tostada(String(er));
        return;
      }
      s.estado = 'stopped';
      s.fin = Date.now();
      pintarPestanasSub(x);
    }
    return;
  }
  if (e.target.closest('[data-sub-cerrar]')) {
    x.ui.lateral.classList.add('oculto');
    x.ui.raiz.classList.remove('con-lateral');
  }
});
setInterval(() => {
  for (const x of E.hilos.values()) {
    if (!x.ui.lateral.classList.contains('oculto') && [...x.subagentes.values()].some((s) => s.estado === 'corriendo')) {
      pintarPestanasSub(x);
    }
  }
}, 1000);
