/* Skills globales y por proyecto. */

const SK = { lista: [], filtro: { prov: '', ambito: '', q: '' }, proyecto: null, registro: null, estado: 'inicial', error: null, avisoSync: null, ultimaSync: null };
const SK_PROVS = ['claude', 'codex', 'gemini'];
const SK_AMBITO = { global: 'Global', proyecto: 'De este proyecto', plugin: 'De un plugin' };
const SK_TIPO = { skill: 'Skill', comando: 'Comando' };

const MAX_GESTOR_SLIM_BYTES = 1638;

function tokensFrontmatterSkill(s) {
  const reg = (SK.registro?.skills || []).find((r) => String(r.nombre || r.slug || '').toLowerCase() === String(s.nombre || '').toLowerCase() && (!r.ambito || r.ambito === s.ambito));
  const medido = Number(reg?.tokensFrontmatter ?? reg?.tokensFrontmatterEstimados ?? s.tokensFrontmatter);
  if (Number.isFinite(medido) && medido > 0) return Math.round(medido);
  return Math.ceil(((s.nombre || '').length + (s.descripcion || '').length + 24) / 4);
}

function presupuestoSkills(filas) {
  const total = Number(SK.registro?.totalTokensFrontmatter ?? SK.registro?.tokensFrontmatterTotal);
  if (Number.isFinite(total) && total > 0) return Math.round(total);
  return filas.reduce((n, s) => n + tokensFrontmatterSkill(s), 0);
}

async function registrarSkillUniversal({ nombre, descripcion, cuerpo, ambito, cwd, excluirGit }) {
  const proveedores = ['claude', 'codex', 'gemini'];
  const r = await invoke('skill_registrar_cmd', {
    input: { nombre, descripcion, cuerpo, ambito, cwd: ambito === 'proyecto' ? cwd : null, proveedores, excluirGit: !!excluirGit, proyectosPermitidos: null },
  });
  return { ...r, total: r?.rutasEscritas?.length || proveedores.length };
}

function skMensajeError(err, respaldo) {
  const crudo = String(typeof err === 'string' ? err : err?.message || '').trim();
  const humano = !!crudo && crudo.length <= 180 && /^[A-ZÁÉÍÓÚÑ¿¡]/.test(crudo) && !/[{}[\]<>]|::|\bos error\b|\b[Ee]rror\b|\/[\w.-]+\//.test(crudo);
  return { texto: humano ? crudo : respaldo, detalle: humano ? '' : crudo.slice(0, 300) };
}

function skAvisarError(err, respaldo, reintentar = null) {
  const info = skMensajeError(err, respaldo);
  tostada(info.texto, 7000, reintentar ? { texto: 'Reintentar', fn: reintentar } : null);
}

function skBandaError(info, reintentar, tono = 'mal') {
  const banda = document.createElement('div');
  banda.className = 'sk-aviso';
  banda.dataset.tono = tono;
  if (info.detalle) banda.title = info.detalle;
  const glifo = document.createElement('span');
  glifo.setAttribute('aria-hidden', 'true');
  glifo.innerHTML = IC.alerta;
  const p = document.createElement('p');
  p.textContent = info.texto;
  banda.append(glifo, p);
  if (reintentar) {
    const b = document.createElement('button');
    b.type = 'button';
    b.className = 'boton';
    b.textContent = 'Reintentar';
    b.onclick = reintentar;
    banda.append(b);
  }
  return banda;
}

async function skConfirmar({ titulo, texto, accion }) {
  const d = $('#modal-velo .dialogo');
  const foco = document.activeElement;
  if (d) d._consultandoCierre = true;
  try {
    const r = await dialogo({ titulo, texto, respetarBotones: true, botones: [{ texto: accion, valor: 'si', clase: 'peligro' }, { texto: 'Cancelar', valor: null }] });
    return r?.boton === 'si';
  } finally {
    if (d) d._consultandoCierre = false;
    if (foco?.isConnected) foco.focus();
  }
}

const skNombreProv = (p) => PROV[p]?.nombre || p;
function skListaProvs(provs = SK_PROVS) {
  const n = provs.map(skNombreProv);
  return n.length > 1 ? `${n.slice(0, -1).join(', ')} y ${n[n.length - 1]}` : n[0] || '';
}
const skCarpeta = (s) => s.ruta?.split('/').slice(-2, -1)[0] || s.nombre;
const skClave = (s) => `${s.ambito}|${s.origen || ''}|${String(s.nombre || '').toLowerCase()}`;
const skHermanas = (s) => SK.lista.filter((o) => skClave(o) === skClave(s));
const skFaltan = (s) => SK_PROVS.filter((p) => !skHermanas(s).some((o) => o.proveedor === p));
const skEditable = (s) => s.tipo === 'skill' && s.ambito !== 'plugin';

function skSegmentado(opciones, actual, attr, etiqueta, extra = '') {
  return `<div class="segmentado" role="radiogroup" ${etiqueta}${extra}>${opciones.map(([k, t, titulo, apagado]) =>
    `<button type="button" role="radio" ${attr}="${esc(k)}" class="${actual === k ? 'on' : ''}" aria-checked="${actual === k}" tabindex="${actual === k ? 0 : -1}"${titulo ? ` title="${esc(titulo)}"` : ''}${apagado ? ' disabled' : ''}>${esc(t)}</button>`).join('')}</div>`;
}
function skMarcarRadio(grupo, elegido) {
  grupo.querySelectorAll('[role="radio"]').forEach((b) => {
    const on = b === elegido;
    b.classList.toggle('on', on);
    b.setAttribute('aria-checked', on);
    b.tabIndex = on ? 0 : -1;
  });
}

function skRadioTeclas(e) {
  if (!['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown', 'Home', 'End'].includes(e.key)) return;
  if (!e.target.matches?.('[role="radio"]')) return;
  const radios = [...e.target.closest('[role="radiogroup"]').querySelectorAll('[role="radio"]:not([disabled])')];
  if (radios.length < 2) return;
  e.preventDefault();
  const i = radios.indexOf(e.target);
  const sig = e.key === 'Home' ? 0 : e.key === 'End' ? radios.length - 1 : (i + (e.key === 'ArrowLeft' || e.key === 'ArrowUp' ? -1 : 1) + radios.length) % radios.length;
  radios[sig].focus();
  radios[sig].click();
}

function skMenu(x, y, items, origen = null, anclado = false) {
  const z = typeof zoomActual === 'function' ? zoomActual() : 1;
  const disparador = origen?.querySelector('[aria-haspopup]');
  const foco = anclado ? disparador : document.activeElement;
  abrirMenu(x / z, y / z, items.filter(Boolean), anclado ? origen : null);
  const m = $('#menu');
  if (anclado) {
    m.style.removeProperty('left');
    m.style.removeProperty('top');
  }
  m.querySelector('.m-item')?.focus({ preventScroll: anclado });
  m.onkeydown = (e) => {
    const its = [...m.querySelectorAll('.m-item')];
    const i = its.indexOf(document.activeElement);
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') { e.preventDefault(); its[(i + (e.key === 'ArrowDown' ? 1 : -1) + its.length) % its.length]?.focus(); }
    else if (e.key === 'Home' || e.key === 'End') { e.preventDefault(); its[e.key === 'Home' ? 0 : its.length - 1]?.focus(); }
    else if (e.key === 'Escape' || e.key === 'Tab') { e.preventDefault(); e.stopPropagation(); cerrarMenu(); }
  };
  if (origen) origen.dataset.menu = '';
  disparador?.setAttribute('aria-expanded', 'true');
  const soltar = () => {
    if (m.isConnected && !m.classList.contains('oculto')) return requestAnimationFrame(soltar);
    if (origen) delete origen.dataset.menu;
    disparador?.setAttribute('aria-expanded', 'false');
    if ((document.activeElement === document.body || m.contains(document.activeElement)) && foco?.isConnected) foco.focus();
  };
  requestAnimationFrame(soltar);
}

function htmlValidacionSkill(r) {
  if (!r) return '';
  const lista = (titulo, cls, l) => (l?.length ? `<b class="${cls}">${titulo}</b><ul>${l.map((t) => `<li>${esc(typeof t === 'string' ? t : t?.mensaje || t?.message || 'Hay un detalle que no se pudo describir.')}</li>`).join('')}</ul>` : '');
  const ok = !!(r.valido ?? r.valida);
  const peso = [
    r.tokensFrontmatter != null ? `ocupa siempre cerca de ${Math.round(r.tokensFrontmatter).toLocaleString('es-MX')} tokens` : '',
    r.tokensCuerpo != null ? `unos ${Math.round(r.tokensCuerpo).toLocaleString('es-MX')} más cuando se usa` : '',
  ].filter(Boolean).join(' y ');
  return `<div class="sk-validacion ${ok ? 'bien' : 'mal'}">
    <p>${ok ? IC.check : IC.alerta}<span><b>${ok ? 'La skill está bien armada' : 'La skill tiene problemas'}</b>${peso ? ` · ${peso}` : ''}</span></p>
    ${lista('Hay que corregir', 'mal', r.errores)}${lista('Conviene revisar', 'aviso', r.advertencias)}
  </div>`;
}

function proyectoParaSkills() {
  if (SK.proyecto !== null) return SK.proyecto;
  const x = E.activo != null && E.hilos.get(E.activo);
  return x ? proyectoDe(x.cwd) : X.sel ? proyectoDe(X.sel) : proyectos()[0]?.ruta || '';
}

function limpiarCuerpoSkill(texto) {
  let s = String(texto || '');
  const ini = s.indexOf('<!-- indeev-code:adaptacion:inicio -->');
  if (ini >= 0) {
    const fin = s.indexOf('<!-- indeev-code:adaptacion:fin -->', ini);
    s = fin >= 0 ? s.slice(0, ini) + s.slice(fin + '<!-- indeev-code:adaptacion:fin -->'.length) : s.slice(0, ini);
  }
  return s.replace(/^---[\s\S]*?\n---\s*/, '').trim();
}

function cargarSkills(proy) {
  if (SK._carga && SK._proyCarga === proy) return SK._carga;
  const turno = (SK._turno = (SK._turno || 0) + 1);
  SK._proyCarga = proy;
  SK._proy = proy;
  SK.estado = 'cargando';
  SK.error = null;
  SK.avisoSync = null;
  SK.ultimaSync = null;
  pintarMarcoSkills();
  const carga = (async () => {
    let sync = null, falloSync = null;

    try { sync = await invoke('skills_sincronizar', { cwd: proy || null }); } catch (err) { falloSync = err; }
    let lista = [], registro = null, fallo = null;
    try {
      [lista, registro] = await Promise.all([
        invoke('skills_listar', { cwd: proy || null }),
        Promise.resolve(invoke('skills_registro_estado_cmd', { cwd: proy || null })).catch(() => null),
      ]);
    } catch (err) { fallo = err; }
    if (turno !== SK._turno) return;
    SK._carga = null;
    SK._entrar = true;
    SK.ultimaSync = sync;
    if (fallo) {
      SK.lista = [];
      SK.estado = 'error';
      SK.error = skMensajeError(fallo, 'El núcleo no respondió al pedirle la lista. Puede estar reiniciándose.');
      return;
    }
    SK.lista = Array.isArray(lista) ? lista : [];
    SK.registro = registro;
    SK.estado = 'listo';
    SK.avisoSync = falloSync ? skMensajeError(falloSync, `No se pudieron poner al día las skills entre ${skListaProvs()}. Ves lo que había antes.`) : null;
  })();
  SK._carga = carga;
  return carga;
}

async function pintarSkills() {
  const proy = proyectoParaSkills();
  if (!SK.lista.length || SK._proy !== proy || SK.estado !== 'listo') await cargarSkills(proy);
  pintarMarcoSkills();
}

function agruparSkills() {
  const filas = new Map();
  SK.lista.forEach((s, i) => {
    const k = skClave(s);
    const fila = filas.get(k) || { ...s, clave: k, provs: [] };
    fila.provs.push({ p: s.proveedor, i });
    filas.set(k, fila);
  });
  return [...filas.values()];
}

function htmlEstadoSkills({ tono = '', icono, titulo, texto, detalle = '', accion = null }) {
  return `<div class="sk-estado" data-tono="${tono}" role="${tono === 'error' ? 'alert' : 'status'}">
    <span class="sk-estado-glifo" aria-hidden="true">${IC[icono]}</span>
    <strong>${esc(titulo)}</strong><p>${esc(texto)}</p>
    ${accion ? `<button type="button" class="boton" data-sk="${accion[0]}"${detalle ? ` title="${esc(detalle)}"` : ''}>${accion[2] ? IC[accion[2]] : ''}${esc(accion[1])}</button>` : ''}
  </div>`;
}

function htmlFilaSkill(s, f) {
  const elegida = (f.prov && s.provs.find((x) => x.p === f.prov)) || s.provs[0];
  const tokens = tokensFrontmatterSkill(s).toLocaleString('es-MX');
  return `<div class="sk-item" data-skill="${elegida.i}" data-clave="${esc(s.clave)}" data-ambito="${esc(s.ambito)}">
    <button type="button" class="sk-item-abrir" title="${esc(s.nombre)}">
      <span class="sk-provs">${SK_PROVS.map((p) => { const esta = s.provs.some((x) => x.p === p); return badgeProv(p, `mini${esta ? '' : ' falta'}`, `title="${esc(skNombreProv(p))}${esta ? ' · lista para usarse' : ' · aún no adaptada'}"`); }).join('')}</span>
      <strong class="sk-item-nombre">${esc(s.nombre)}</strong>
      <span class="sk-desc">${esc(s.descripcion || 'Sin descripción')}</span>
      <span class="sk-item-meta">${s.tipo === 'comando' ? '<span class="chip acento">Comando</span>' : ''}${s.origen ? `<span class="chip sk-origen">${esc(s.origen)}</span>` : ''}<span class="sk-peso" title="Ocupa cerca de ${tokens} tokens de contexto en cada sesión, aunque no se use">≈ ${tokens}</span></span>
    </button>
    <button type="button" class="sk-item-mas" title="Más acciones" aria-label="Más acciones de ${esc(s.nombre)}" aria-haspopup="menu" aria-expanded="false">${IC.puntos}</button>
  </div>`;
}

function htmlCuerpoSkills() {
  if (SK.estado === 'cargando' || SK.estado === 'inicial') {
    return `<div class="sk-esq" role="status" aria-label="Leyendo tus skills">${[62, 44, 70, 52, 38].map((w) => `<div class="sk-esq-fila"><i class="sk-esq-a"></i><i class="sk-esq-b"></i><i class="sk-esq-c" style="--w:${w}%"></i></div>`).join('')}<p>Poniendo al día y leyendo tus skills…</p></div>`;
  }
  if (SK.estado === 'error') {
    return htmlEstadoSkills({ tono: 'error', icono: 'alerta', titulo: 'No se pudieron leer tus skills', texto: SK.error?.texto || '', detalle: SK.error?.detalle, accion: ['reintentar', 'Reintentar', 'recargar'] });
  }
  const proy = SK._proy, f = SK.filtro, q = plegar(f.q);
  const todas = agruparSkills();
  const filas = todas.filter((s) => (!f.prov || s.provs.some((x) => x.p === f.prov)) && (!q || plegar(`${s.nombre} ${s.descripcion} ${s.origen || ''}`).includes(q)));
  const aviso = SK.avisoSync
    ? `<div class="sk-aviso" data-tono="aviso"${SK.avisoSync.detalle ? ` title="${esc(SK.avisoSync.detalle)}"` : ''}><span aria-hidden="true">${IC.alerta}</span><p>${esc(SK.avisoSync.texto)}</p><button type="button" class="boton" data-sk="sincronizar">Reintentar</button></div>`
    : '';
  if (!todas.length) {
    return aviso + htmlEstadoSkills({ icono: 'skills', titulo: 'Todavía no tienes skills', texto: `Una skill le enseña a tus agentes cómo hacer una tarea. La escribes una vez y se adapta sola para ${skListaProvs()}.`, accion: ['nueva', 'Nueva skill', 'mas'] });
  }
  if (!filas.length) {
    const titulo = f.q.trim() ? `Ninguna skill coincide con «${f.q.trim()}»` : `No hay skills adaptadas para ${skNombreProv(f.prov)}`;
    return aviso + htmlEstadoSkills({ icono: 'buscar', titulo, texto: f.q.trim() && f.prov ? `La búsqueda sólo mira las de ${skNombreProv(f.prov)}.` : 'Prueba con otra palabra o quita el filtro.', accion: ['limpiar', 'Limpiar filtros'] });
  }
  const color = proy ? colorProyecto(proy) : 'var(--tenue)';
  const seccion = (amb, titulo, punto) => {
    const l = filas.filter((s) => s.ambito === amb).sort((a, b) => a.nombre.localeCompare(b.nombre));
    if (!l.length) {
      return amb === 'proyecto' && proy && !q && !f.prov
        ? `<section class="sk-sec" style="--p:${esc(color)}"><h2>${punto}${esc(titulo)}</h2><p class="sk-sec-vacia">Este proyecto aún no tiene skills propias. <button type="button" class="sk-enlace" data-sk="nueva">Crear la primera</button></p></section>`
        : '';
    }
    return `<section class="sk-sec" style="--p:${amb === 'proyecto' ? esc(color) : 'var(--muy-tenue)'}"><h2>${punto}${esc(titulo)}<span>${l.length}</span></h2>
      <div class="sk-lista">${l.map((s) => htmlFilaSkill(s, f)).join('')}</div></section>`;
  };
  return aviso
    + seccion('proyecto', proy ? nombreCarpeta(proy) : 'Proyecto', `<span class="pdot" style="--p:${esc(color)}"></span>`)
    + seccion('global', 'Globales', '')
    + seccion('plugin', 'De plugins', '');
}

function htmlResumenSkills() {
  const proy = SK._proy;
  const perfil = pref('modoGestorSkill', SK.registro?.modoGestorSkill || 'slim');
  const bytesCompacta = MAX_GESTOR_SLIM_BYTES.toLocaleString('es-MX').replaceAll(',', '\u00a0');
  const peso = SK.estado === 'listo' && SK.lista.length
    ? `Tus skills ocupan <b>≈ ${presupuestoSkills(agruparSkills()).toLocaleString('es-MX')} tokens</b> de contexto al empezar cada sesión${proy ? ` en ${esc(nombreCarpeta(proy))}` : ''}.`
    : 'Cada skill ocupa un poco de contexto al empezar una sesión.';
  return `<span>${peso}</span>
    <span class="sk-perfil"><span id="sk-perfil-r" title="La skill que enseña a tus agentes a manejar esta app">Skill «gestor»</span>
      ${skSegmentado([['slim', 'Compacta', `Ocupa menos contexto (hasta ${bytesCompacta} bytes)`], ['completo', 'Completa', 'Incluye todas las instrucciones']], perfil, 'data-sk-perfil', 'aria-labelledby="sk-perfil-r"')}
    </span>`;
}

function pintarMarcoSkills() {
  const v = $('#vista-skills');
  if (!v) return;
  const proy = SK._proy ?? proyectoParaSkills();
  const f = SK.filtro;
  let marco = v.querySelector('.sk');
  if (!marco || marco.dataset.proy !== proy) {
    const arriba = v.scrollTop;
    const color = proy ? colorProyecto(proy) : 'var(--tenue)';
    v.innerHTML = `<div class="pagina sk" data-proy="${esc(proy)}">
      <header class="sk-cab">
        <span class="sk-glifo" aria-hidden="true">${IC.skills}</span>
        <div class="sk-cab-texto"><h1>Skills</h1><p>Enséñales una tarea a tus agentes una sola vez. Cada skill se adapta sola para ${esc(skListaProvs())}, y si la editas en uno se actualiza en los demás.</p></div>
        <button type="button" class="boton" data-sk="sincronizar" title="Busca cambios hechos en cualquiera de los tres y los lleva a los demás">${IC.recargar}Sincronizar</button>
        <button type="button" class="boton primario" data-sk="nueva">${IC.mas}Nueva skill</button>
      </header>
      <div class="sk-resumen" data-sk-resumen></div>
      <div class="sk-barra">
        <button type="button" class="sk-proy-btn" data-sk="proyecto" style="--p:${esc(color)}" aria-haspopup="menu" aria-expanded="false" aria-label="Proyecto: ${esc(proy ? nombreCarpeta(proy) : 'sin proyecto')}. Cambiar de proyecto" title="Cambiar de proyecto"><span class="pdot" aria-hidden="true"></span><span class="sk-proy-nombre">${esc(proy ? nombreCarpeta(proy) : 'Sin proyecto')}</span>${IC.chevAbajo}</button>
        ${skSegmentado([['', 'Todas'], ...SK_PROVS.map((p) => [p, skNombreProv(p)])], f.prov, 'data-sk-prov', 'aria-label="Mostrar las skills de"')}
        <label class="sk-busca"><span aria-hidden="true">${IC.buscar}</span><input type="search" data-sk-q="1" placeholder="Buscar skills" aria-label="Buscar skills" autocomplete="off" spellcheck="false" value="${esc(f.q)}"></label>
      </div>
      <div class="sk-cuerpo" data-sk-cuerpo></div>
    </div>`;
    v.scrollTop = arriba;
    marco = v.querySelector('.sk');
    if (SK._enfocarProy) { SK._enfocarProy = false; marco.querySelector('[data-sk="proyecto"]')?.focus(); }
  }
  marco.querySelector('[data-sk-resumen]').innerHTML = htmlResumenSkills();
  const ocupado = SK.estado === 'cargando';
  const sinc = marco.querySelector('[data-sk="sincronizar"]');
  sinc.disabled = ocupado;
  sinc.setAttribute('aria-busy', ocupado);
  pintarListaSkills();
}

function pintarListaSkills() {
  const v = $('#vista-skills');
  const caja = v?.querySelector('[data-sk-cuerpo]');
  if (!caja) return;
  const arriba = v.scrollTop;
  const activo = document.activeElement;

  const enFila = caja.contains(activo) ? activo.closest('[data-clave]') : null;
  if (enFila) SK._focoFila = { clave: enFila.dataset.clave, mas: !!activo.classList?.contains('sk-item-mas') };
  const pendiente = SK._focoFila;
  const claveFoco = pendiente && (enFila || document.activeElement === document.body || !document.activeElement) ? pendiente.clave : null;
  const eraMas = !!pendiente?.mas;
  if (SK.estado !== 'cargando') SK._focoFila = null;
  caja.setAttribute('aria-busy', SK.estado === 'cargando');
  caja.toggleAttribute('data-entra', !!SK._entrar && SK.estado !== 'cargando');
  if (SK.estado !== 'cargando') SK._entrar = false;
  caja.innerHTML = htmlCuerpoSkills();
  v.scrollTop = arriba;
  if (claveFoco) [...caja.querySelectorAll('[data-clave]')].find((x) => x.dataset.clave === claveFoco)?.querySelector(eraMas ? '.sk-item-mas' : '.sk-item-abrir')?.focus();
}

async function leerSkill(s) {
  const vista = await invoke('leer_archivo', { ruta: s.ruta });
  if (vista == null) throw new Error('');
  return vista.texto || '';
}

function usarSkill(s) {
  const d = $('#modal-velo .dialogo');
  if (d) d._focoAlCerrar = null;
  cerrarModal();
  alChat(s.tipo === 'comando' ? s.nombre + ' ' : `Usa la skill «${s.nombre}» para `);
}

async function editarSkill(s, texto = null, foco = null) {
  try {
    const contenido = texto ?? await leerSkill(s);
    const origen = foco || $('#modal-velo .dialogo')?._focoAlCerrar || document.activeElement;
    cerrarModal();
    editarSkillModal({ nombre: skCarpeta(s), etiqueta: s.nombre, descripcion: s.descripcion, cuerpo: limpiarCuerpoSkill(contenido), ambito: s.ambito, esEdicion: true }, origen);
  } catch (err) { skAvisarError(err, 'No se pudo abrir la skill para editarla.', () => editarSkill(s, null, foco)); }
}

async function adaptarSkill(s, texto = null) {
  const faltan = skFaltan(s);
  try {
    const contenido = texto ?? await leerSkill(s);
    await invoke('skill_crear', { nombre: skCarpeta(s), descripcion: s.descripcion, cuerpo: limpiarCuerpoSkill(contenido), proveedores: ['claude', 'codex', 'gemini'], cwd: s.ambito === 'proyecto' ? SK._proy : null });
    tostada(`«${s.nombre}» ya está adaptada para ${skListaProvs(faltan.length ? faltan : SK_PROVS)}`);
    cerrarModal(); SK.lista = []; pintarSkills();
  } catch (err) { skAvisarError(err, 'No se pudo adaptar la skill para los demás.', () => adaptarSkill(s)); }
}

async function vincularSkill(s, desvincular, excluirGit = true) {
  const proy = SK._proy, nombreProy = nombreCarpeta(proy);
  if (desvincular && !(await skConfirmar({
    titulo: `¿Desvincular «${s.nombre}» de ${nombreProy}?`,
    texto: `Se retirará el enlace a esta skill de las carpetas de ${skListaProvs()} dentro de ${nombreProy}. La skill global no se borra y puedes volver a vincularla cuando quieras.`,
    accion: 'Desvincular',
  }))) return;
  try {
    await invoke('skill_vincular_cmd', { nombre: skCarpeta(s), cwd: proy, proveedores: ['claude', 'codex', 'gemini'], excluirGit: !!excluirGit, desvincular: !!desvincular });
    tostada(desvincular ? `«${s.nombre}» ya no está vinculada a ${nombreProy}` : `«${s.nombre}» quedó vinculada a ${nombreProy}`, 3200);
    cerrarModal(); SK.lista = []; pintarSkills();
  } catch (err) { skAvisarError(err, desvincular ? 'No se pudo desvincular la skill.' : 'No se pudo vincular la skill.', () => vincularSkill(s, desvincular, excluirGit)); }
}

function itemsSistemaSkill(s, texto = null) {
  const faltan = s.tipo === 'skill' ? skFaltan(s) : [];
  return [
    { texto: 'Mostrar en Finder', icono: 'finder', accion: () => llamar('revelar', { ruta: s.ruta }) },
    { texto: 'Abrir en otro editor', icono: 'abrir', accion: () => llamar('abrir', { ruta: s.ruta }) },
    faltan.length && '-',
    faltan.length && { texto: `Adaptar para ${skListaProvs(faltan)}`, icono: 'conmutar', accion: () => adaptarSkill(s, texto) },
  ];
}

function menuSkill(s, x, y, fila) {
  const abrir = fila?.querySelector('.sk-item-abrir');
  skMenu(x, y, [
    { texto: 'Usar en el chat', icono: 'chat', accion: () => usarSkill(s) },
    { texto: 'Ver el contenido', icono: 'ojo', accion: () => detalleSkill(s, { origen: abrir }) },
    skEditable(s) && { texto: 'Editar…', icono: 'lapiz', accion: () => editarSkill(s, null, abrir) },
    s.tipo === 'skill' && { texto: 'Validar', icono: 'check', accion: () => detalleSkill(s, { origen: abrir, validar: true }) },
    '-',
    ...itemsSistemaSkill(s),
  ], fila);
}

function skVestirHoja(d, origen) {
  d.classList.add('sk-editor', 'sk-hoja');
  const pie = d.querySelector('.sk-editor-pie');
  if (pie) d.append(pie);
  d.setAttribute('aria-modal', 'true');
  d.setAttribute('aria-labelledby', 'sk-hoja-titulo');
  d.querySelector('h2').id = 'sk-hoja-titulo';
  const cerrar = d.querySelector('[data-m-cerrar]');
  cerrar.setAttribute('aria-label', 'Cerrar');
  cerrar.title = 'Cerrar (Esc)';

  d.querySelectorAll('button:not([role="radio"]), input[type="checkbox"]').forEach((el) => { el.tabIndex = 0; });
  if (typeof activarFocusTrap === 'function') activarFocusTrap(d);
  d.addEventListener('keydown', skRadioTeclas);
  d._focoAlCerrar = origen?.isConnected ? origen : null;
}

async function detalleSkill(s, opciones = {}) {
  if (!s) return;
  const hermanas = skHermanas(s);
  let provVista = s.proveedor, actual = s, texto = null, turno = 0;
  const d = abrirModal(s.nombre, '<div class="sk-detalle" data-sk-detalle></div><div class="d-botones sk-editor-pie" data-sk-pie></div>', (dlg) => skVestirHoja(dlg, opciones.origen || document.activeElement));
  const cuerpo = d.querySelector('[data-sk-detalle]');
  const pie = d.querySelector('[data-sk-pie]');

  const validar = async () => {
    const caja = cuerpo.querySelector('[data-sk-resultado]');
    if (!caja) return;
    caja.innerHTML = `<p class="sk-progreso"><span class="ic-spin-pulse" aria-hidden="true">${IC.recargar}</span>Revisando la skill…</p>`;
    try {
      const r = await invoke('skill_validar_cmd', { rutaONombre: actual.ruta, cwd: SK._proy || null });
      if (!caja.isConnected) return;
      caja.innerHTML = htmlValidacionSkill(r);
    } catch (err) {
      if (!caja.isConnected) return;
      caja.replaceChildren(skBandaError(skMensajeError(err, 'No se pudo revisar la skill.'), validar));
    }
    caja.scrollIntoView?.({ block: 'nearest' });
  };

  const pintar = async (enfocar = null) => {
    actual = hermanas.find((h) => h.proveedor === provVista) || s;
    const mio = ++turno;
    texto = null;
    const enProyecto = actual.tipo === 'skill' && actual.ambito === 'global' && SK._proy;
    cuerpo.innerHTML = `
      <div class="sk-detalle-cab">
        ${hermanas.length > 1
          ? skSegmentado(hermanas.map((h) => [h.proveedor, skNombreProv(h.proveedor)]), actual.proveedor, 'data-skv', 'aria-label="Versión que se muestra"')
          : `<span class="chip sk-chip-prov">${badgeProv(actual.proveedor, 'mini')}${esc(skNombreProv(actual.proveedor))}</span>`}
        <span class="chip">${esc(SK_AMBITO[actual.ambito] || actual.ambito)}</span><span class="chip">${esc(SK_TIPO[actual.tipo] || actual.tipo)}</span>${actual.origen ? `<span class="chip">${esc(actual.origen)}</span>` : ''}
      </div>
      <p class="sk-detalle-desc">${esc(actual.descripcion || 'Sin descripción')}</p>
      <div data-sk-contenido><div class="sk-esq" role="status" aria-label="Leyendo la skill">${[88, 72, 80].map((w) => `<div class="sk-esq-fila"><i class="sk-esq-c" style="--w:${w}%"></i></div>`).join('')}</div></div>
      <div data-sk-resultado role="status" aria-live="polite"></div>
      ${enProyecto ? `<section class="sk-en-proyecto" style="--p:${esc(colorProyecto(SK._proy))}">
        <h3><span class="pdot" aria-hidden="true"></span>En ${esc(nombreCarpeta(SK._proy))}</h3>
        <p>Vincúlala para que esta skill global también esté a la mano dentro del proyecto.</p>
        <label class="sk-casilla" title="Se anota en .git/info/exclude, que no se comparte con nadie"><input type="checkbox" tabindex="0" data-sk-excluir checked> No incluirla en los cambios de Git de este equipo</label>
      </section>` : ''}`;

    const menu = pie.querySelector('#menu');
    if (menu) {
      cerrarMenu();
      d.append(menu);
    }
    pie.innerHTML = `
      ${enProyecto ? `<div class="sk-en-proyecto-acciones">
        <button type="button" class="boton" tabindex="0" data-skd="vincular">Vincular al proyecto</button>
        <button type="button" class="sk-enlace" tabindex="0" data-skd="desvincular">Desvincular…</button>
      </div>` : ''}
      <div class="sk-mas-ancla">
        <button type="button" class="boton sk-mas" tabindex="0" data-skd="mas" aria-haspopup="menu" aria-expanded="false">${IC.puntos}Más</button>
      </div>
      ${actual.tipo === 'skill' ? '<button type="button" class="boton" tabindex="0" data-skd="validar">Validar</button>' : ''}
      ${skEditable(actual) ? '<button type="button" class="boton" tabindex="0" data-skd="editar">Editar…</button>' : ''}
      <button type="button" class="boton primario" tabindex="0" data-skd="usar">Usar en el chat</button>`;
    if (enfocar) d.querySelector(enfocar)?.focus();
    const zona = cuerpo.querySelector('[data-sk-contenido]');
    try {
      const leido = await leerSkill(actual);
      if (mio !== turno || !d.isConnected) return;
      texto = leido;
      const pre = document.createElement('pre');
      pre.textContent = texto.slice(0, 60000);
      zona.replaceChildren(pre);
    } catch (err) {
      if (mio !== turno || !d.isConnected) return;
      texto = null;
      zona.replaceChildren(skBandaError(skMensajeError(err, 'No se pudo leer el archivo de esta skill. Puede que lo hayan movido o borrado.'), () => pintar()));
    }
  };

  d.onclick = (e) => {
    const sv = e.target.closest('[data-skv]');
    if (sv) { if (sv.dataset.skv !== provVista) { provVista = sv.dataset.skv; pintar('[role="radio"][aria-checked="true"]'); } return; }
    const boton = e.target.closest('[data-skd]');
    const a = boton?.dataset.skd;
    if (a === 'usar') usarSkill(actual);
    else if (a === 'validar') validar();
    else if (a === 'editar') editarSkill(actual, texto);
    else if (a === 'vincular' || a === 'desvincular') vincularSkill(actual, a === 'desvincular', !!cuerpo.querySelector('[data-sk-excluir]')?.checked);
    else if (a === 'mas') {
      skMenu(0, 0, itemsSistemaSkill(actual, texto), boton.parentElement, true);
    }
  };

  const lectura = pintar('[data-skd="usar"]');
  if (opciones.validar && s.tipo === 'skill') lectura.then(() => { if (d.isConnected) validar(); });
  await lectura;
}

function editarSkillModal(inicial = null, origen = document.activeElement) {
  const proy = SK._proy;
  const ed = !!inicial?.esEdicion;
  let amb = inicial?.ambito || (proy ? 'proyecto' : 'global');
  const dondes = [['global', 'Todos mis proyectos', '', ed]];
  if (proy) dondes.push(['proyecto', `Sólo ${nombreCarpeta(proy)}`, '', ed]);
  abrirModal(ed ? `Editar «${inicial.etiqueta || inicial.nombre}»` : 'Nueva skill', `
    <p class="ayuda">Escríbela una vez: se guarda adaptada al formato de <b>Claude Code</b>, <b>Codex</b> y <b>${esc(PROV.gemini.nombre)}</b>.</p>
    <label for="s-nombre">Nombre</label><input class="campo" id="s-nombre" value="${esc(inicial?.nombre || '')}" ${ed ? 'readonly' : ''} placeholder="revisar-cambios" spellcheck="false" autocomplete="off" aria-describedby="s-nombre-nota">
    <p class="sk-nota" id="s-nombre-nota">${ed ? 'El nombre no se puede cambiar después de crearla.' : 'Minúsculas, números y guiones.'}</p>
    <label for="s-desc">Cuándo usarla</label><textarea class="campo sk-area-corta" id="s-desc" placeholder="Qué hace y en qué casos deben recurrir a ella tus agentes.">${esc(inicial?.descripcion || '')}</textarea>
    <label for="s-cuerpo">Instrucciones</label><textarea class="campo sk-area-larga" id="s-cuerpo" placeholder="# Pasos&#10;1. …">${esc(inicial?.cuerpo || '')}</textarea>
    <div class="fila2">
      <div><span class="sk-rotulo-campo">Se adapta para</span><div class="sk-provs-linea">${SK_PROVS.map((p) => `<span>${badgeProv(p, 'mini')}${esc(skNombreProv(p))}</span>`).join('')}</div></div>
      <div><span class="sk-rotulo-campo" id="s-amb-r">Dónde estará disponible</span>${skSegmentado(dondes, amb, 'data-a', 'aria-labelledby="s-amb-r"', ' id="s-amb"')}</div>
    </div>
    <label class="sk-excluir${amb === 'proyecto' ? '' : ' oculto'}" title="Se anota en .git/info/exclude, que no se comparte con nadie"><input type="checkbox" id="s-excluir"> No incluirla en los cambios de Git de este equipo</label>
    <div data-sk-error role="alert"></div>
    <div class="d-botones sk-editor-pie"><button type="button" class="boton" data-m-cerrar2="1">Cancelar</button><button type="button" class="boton primario" id="s-ok">${ed ? 'Guardar y actualizar todas' : 'Crear skill'}</button></div>`, (d) => {
    skVestirHoja(d, origen);
    if (ed) setTimeout(() => d.querySelector('#s-desc')?.focus(), 40);
    const foto = () => [valor(d, '#s-nombre'), valor(d, '#s-desc'), d.querySelector('#s-cuerpo').value, amb, !!d.querySelector('#s-excluir')?.checked].join('\u0000');
    const alAbrir = foto();

    d._antesDeCerrar = async () => {
      if (foto() === alAbrir) return true;
      return skConfirmar({
        titulo: ed ? '¿Descartar los cambios?' : '¿Descartar esta skill?',
        texto: ed ? `Se perderá lo que cambiaste en «${inicial.etiqueta || inicial.nombre}». La skill guardada queda como estaba.` : 'Se perderán el nombre, la descripción y las instrucciones que escribiste. Todavía no se ha guardado nada.',
        accion: 'Descartar',
      });
    };
    d.querySelector('[data-m-cerrar2]').onclick = intentarCerrarModal;
    d.querySelector('#s-amb').onclick = (e) => {
      const b = e.target.closest('[data-a]');
      if (ed || !b) return;
      amb = b.dataset.a;
      skMarcarRadio(d.querySelector('#s-amb'), b);
      d.querySelector('.sk-excluir')?.classList.toggle('oculto', amb !== 'proyecto');
    };
    if (!ed) d.querySelector('#s-nombre').oninput = (e) => { e.target.value = e.target.value.toLowerCase().replace(/[^a-z0-9_-]+/g, '-'); };
    const ok = d.querySelector('#s-ok');
    ok.onclick = async () => {
      const nombre = valor(d, '#s-nombre');
      const yaExiste = !ed && SK.lista.some((o) => o.tipo === 'skill' && o.ambito === amb && skCarpeta(o) === nombre);
      if (ed || yaExiste) {
        const donde = amb === 'proyecto' ? `dentro de ${nombreCarpeta(proy)}` : 'en tu carpeta personal de cada uno';
        const acepta = await skConfirmar({
          titulo: ed ? `¿Actualizar «${inicial.etiqueta || nombre}» en los tres?` : `Ya existe una skill «${nombre}». ¿Reemplazarla?`,
          texto: `Se sobrescribirán las copias de esta skill para ${skListaProvs()} ${donde} con lo que escribiste aquí. Los cambios hechos a mano en cualquiera de esas copias se pierden.`,
          accion: 'Sobrescribir',
        });
        if (!acepta) return;
      }
      const error = d.querySelector('[data-sk-error]');
      error.replaceChildren();
      ok.disabled = true;
      ok.setAttribute('aria-busy', 'true');
      try {
        const r = await registrarSkillUniversal({
          nombre,
          descripcion: valor(d, '#s-desc'),
          cuerpo: d.querySelector('#s-cuerpo').value,
          ambito: amb,
          cwd: proy,
          excluirGit: amb === 'proyecto' && !!d.querySelector('#s-excluir')?.checked,
        });
        tostada(`«${nombre}» quedó guardada y adaptada en ${r.total} lugares${r.excluidoGit ? ', fuera de los cambios de Git' : ''}`);
        cerrarModal(); SK.lista = []; pintarSkills();
      } catch (e) {
        ok.disabled = false;
        ok.removeAttribute('aria-busy');
        error.replaceChildren(skBandaError(skMensajeError(e, 'No se pudo guardar la skill. Lo que escribiste sigue aquí.'), null));
        error.scrollIntoView?.({ block: 'nearest' });
      }
    };
  });
}

function nuevaSkill(origen = document.activeElement) { editarSkillModal(null, origen); }

function menuProyectoSkills(boton) {
  const proy = SK._proy || '';
  const lista = [...new Set([proy, ...(proyectos() || []).map((g) => g.ruta).slice(0, 30)].filter(Boolean))];
  const elegir = (p) => { if (p === proy) return; SK.proyecto = p; SK.lista = []; SK._enfocarProy = true; pintarSkills(); };
  const r = boton.getBoundingClientRect();
  skMenu(r.left, r.bottom + 4, [
    { seccion: 'Ver las skills de' },
    ...lista.map((p) => ({ texto: nombreCarpeta(p), svg: `<i class="pdot" style="--p:${esc(colorProyecto(p))}"></i>`, activo: p === proy, accion: () => elegir(p) })),
    lista.length && '-',
    { texto: 'Sin proyecto: sólo las globales', icono: 'carpeta', activo: !proy, accion: () => elegir('') },
  ], boton.parentElement);
}

async function sincronizarSkills() {
  SK.lista = [];
  await pintarSkills();
  const r = SK.ultimaSync;
  if (SK.estado !== 'listo' || SK.avisoSync || !r) return;
  const creadas = r.creadas || 0, actualizadas = r.actualizadas || 0;
  tostada(creadas || actualizadas ? `Skills al día: ${creadas} adaptadas y ${actualizadas} actualizadas` : 'Tus skills ya estaban al día');
}

$('#vista-skills').addEventListener('click', async (e) => {
  const fp = e.target.closest('[data-sk-prov]');
  if (fp) {
    if (SK.filtro.prov === fp.dataset.skProv) return;
    SK.filtro.prov = fp.dataset.skProv;
    skMarcarRadio(fp.parentElement, fp);
    return pintarListaSkills();
  }
  const boton = e.target.closest('[data-sk]');
  const a = boton?.dataset.sk;
  if (a === 'sincronizar' || a === 'recargar' || a === 'reintentar') return sincronizarSkills();
  if (a === 'nueva') return nuevaSkill($('#vista-skills [data-sk="nueva"]'));
  if (a === 'proyecto') return menuProyectoSkills(boton);
  if (a === 'limpiar') {
    SK.filtro.prov = ''; SK.filtro.q = '';
    const q = $('#vista-skills [data-sk-q]');
    if (q) q.value = '';
    const todas = $('#vista-skills [data-sk-prov=""]');
    if (todas) skMarcarRadio(todas.parentElement, todas);
    pintarListaSkills();
    return q?.focus();
  }
  const perfilB = e.target.closest('[data-sk-perfil]');
  if (perfilB) {
    const perfil = perfilB.dataset.skPerfil;
    if (perfilB.getAttribute('aria-checked') === 'true') return;
    E.datos.modoGestorSkill = perfil;
    try {
      await guardar(true);
      await invoke('instalar_skill_gestor', { proveedores: ['claude', 'codex', 'gemini'] });
      tostada(perfil === 'slim' ? 'Skill «gestor» compacta instalada' : 'Skill «gestor» completa instalada', 3200);
    } catch (err) { skAvisarError(err, 'No se pudo cambiar la skill «gestor».', () => perfilB.isConnected && perfilB.click()); }
    const resumen = $('#vista-skills [data-sk-resumen]');
    if (resumen) {
      const conFoco = resumen.contains(document.activeElement);
      resumen.innerHTML = htmlResumenSkills();
      if (conFoco) resumen.querySelector('[role="radio"][aria-checked="true"]')?.focus();
    }
    return;
  }
  const fila = e.target.closest('.sk-item');
  if (!fila) return;
  const s = SK.lista[+fila.dataset.skill];
  if (!s) return;
  const mas = e.target.closest('.sk-item-mas');
  if (mas) { const r = mas.getBoundingClientRect(); return menuSkill(s, r.left, r.bottom + 4, fila); }
  if (e.target.closest('.sk-item-abrir')) detalleSkill(s, { origen: fila.querySelector('.sk-item-abrir') });
});
$('#vista-skills').addEventListener('contextmenu', (e) => {
  const fila = e.target.closest('.sk-item');
  const s = fila && SK.lista[+fila.dataset.skill];
  if (!s) return;
  e.preventDefault();
  menuSkill(s, e.clientX, e.clientY, fila);
});
$('#vista-skills').addEventListener('keydown', (e) => {
  skRadioTeclas(e);
  if (e.key === 'Escape' && e.target.dataset?.skQ && e.target.value) {
    e.stopPropagation();
    e.target.value = '';
    SK.filtro.q = '';
    pintarListaSkills();
  }
});
$('#vista-skills').addEventListener('input', (e) => {
  if (!e.target.dataset.skQ) return;
  SK.filtro.q = e.target.value;
  clearTimeout(SK._t);
  SK._t = setTimeout(pintarListaSkills, 120);
});
