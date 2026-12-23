/* Estado de la actualización firmada. */

const OTA = { estado: null, descartada: null, alTerminar: null, confirmando: false, instalando: false };

const CLIS_PROV = { estado: null };

function textoCli(c) {
  switch (c.fase) {
    case 'al_dia': return `Al día · ${c.instalada || 'versión sin dato'}`;
    case 'revisando': return 'Revisando…';
    case 'externo': return `${c.instalada || 'Instalado'} · lo actualiza otro gestor`;
    case 'no_instalado': return 'No instalado';
    case 'error': return `${c.instalada || 'Sin versión'} · ${c.error || 'no se pudo actualizar'}`;
    case 'roto': return c.error || `${c.nombre} no arranca: reinstálalo`;
    default: return 'Sin revisar todavía';
  }
}

function htmlClisProveedor() {
  const lista = CLIS_PROV.estado?.clis || [];
  const ocupado = !!CLIS_PROV.estado?.ocupado;
  const filas = lista.map((c) => {
    const luz = c.fase === 'al_dia' ? 'activo' : (c.fase === 'error' || c.fase === 'roto') ? 'espera' : c.fase === 'revisando' ? 'trabajando' : '';
    return `<div class="aj-doc-top"><span class="luz ${luz}"></span><b>${esc(c.nombre)}</b><small>${esc(textoCli(c))}</small></div>`;
  }).join('');
  return `<div class="aj-doc-card aj-clis" id="aj-clis">
      <div class="aj-doc-top"><b>Programas de los proveedores</b>
        <button type="button" class="boton" data-ota-aj="clis" ${ocupado ? 'disabled' : ''}>${typeof IC !== 'undefined' ? IC.recargar : ''}<span>Revisar ahora</span></button></div>
      <small class="aj-ota-meta">indeev mantiene al día Claude Code, Codex, Antigravity y Gemini CLI: instala la versión probada con esta app o la más nueva si arranca bien. Los chats abiertos no se interrumpen.</small>
      ${filas}
    </div>`;
}

async function revisarClisAhora() {
  try {
    CLIS_PROV.estado = await invoke('clis_actualizar');
  } catch (err) {
    avisoErrorOta('No se pudieron revisar los programas de los proveedores', err, 'Inténtalo de nuevo más tarde.');
  }
  refrescarSeccionOta();
}

function textoFaseOta(e) {
  if (!e) return 'Sin consultar todavía';
  switch (e.fase) {
    case 'desactivada': return 'Desactivada: esta compilación no tiene repositorio de actualizaciones';
    case 'sin_token': return 'Falta un token de GitHub con lectura del repositorio';
    case 'buscando': return 'Buscando versión nueva…';
    case 'al_dia': return `Al día · versión ${e.versionActual}`;
    case 'disponible': return `Versión ${e.versionNueva} disponible · se descargará en la próxima búsqueda`;
    case 'descargando': {
      const pct = e.total ? ` · ${Math.min(100, Math.round((e.descargado / e.total) * 100))} %` : '';
      return `Descargando la versión ${e.versionNueva}${pct}`;
    }
    case 'lista': return `Versión ${e.versionNueva} descargada y verificada`;
    case 'instalando': return `Instalando la versión ${e.versionNueva}…`;
    case 'error': return `No se pudo actualizar: ${e.error || 'error desconocido'}`;
    default: return 'Sin consultar todavía';
  }
}

function actualizarBotonOtaAjustes() {
  const boton = document.querySelector('[data-ota-aj="instalar"]');
  if (!boton) return;
  boton.disabled = OTA.instalando;
  boton.textContent = OTA.alTerminar ? 'Cancelar espera' : 'Reiniciar y actualizar';
}

function pintarAvisoOta() {
  const e = OTA.estado;
  let av = document.getElementById('aviso-ota');
  if (OTA.alTerminar && (e?.fase !== 'lista' || e.versionNueva !== OTA.alTerminar.version)) quitarEsperaOta();
  actualizarBotonOtaAjustes();
  const mostrar = e?.fase === 'lista' && OTA.descartada !== e.versionNueva;
  if (!mostrar) { av?.remove(); return; }
  if (!av) {
    av = document.createElement('div');
    av.id = 'aviso-ota';
    av.setAttribute('role', 'status');
    document.body.appendChild(av);
  }
  const focoEnAviso = av.contains(document.activeElement);
  if (OTA.instalando) {
    av.innerHTML = `<span class="ota-ic">${IC.descargar}</span><div class="ota-txt"><b>Guardando tu trabajo…</b></div>`;
    return;
  }
  if (OTA.alTerminar) {
    const n = agentesOcupados().length;
    const espera = n === 1 ? 'Se instalará al terminar el turno en curso.' : `Se instalará al terminar los ${n} turnos en curso.`;
    const detalle = av.querySelector('.ota-espera');
    if (detalle) {
      if (detalle.textContent !== espera) detalle.textContent = espera;
      return;
    }
    av.innerHTML = `<span class="ota-ic">${IC.descargar}</span>
      <div class="ota-txt"><b>Actualización ${esc(e.versionNueva || '')} en espera</b>
        <small class="ota-espera">${espera}</small></div>
      <div class="ota-acc"><button type="button" class="boton" data-ota="cancelar">Cancelar</button></div>`;
    const cancelar = av.querySelector('[data-ota="cancelar"]');
    cancelar.onclick = cancelarInstalarAlTerminar;
    if (focoEnAviso) cancelar.focus();
    return;
  }
  av.innerHTML = `<span class="ota-ic">${IC.descargar}</span>
    <div class="ota-txt"><b>Actualización lista · ${esc(e.versionNueva || '')}</b>
      <small>Se reinicia la app; tus pestañas, borradores y turnos se conservan.</small></div>
    <div class="ota-acc">
      <button type="button" class="boton primario" data-ota="instalar">Reiniciar y actualizar</button>
      <button type="button" class="boton" data-ota="luego">Más tarde</button>
    </div>`;
  const instalar = av.querySelector('[data-ota="instalar"]');
  instalar.onclick = () => instalarActualizacion(instalar);
  if (focoEnAviso) instalar.focus();
  av.querySelector('[data-ota="luego"]').onclick = () => { OTA.descartada = e.versionNueva; pintarAvisoOta(); };
}

function agentesOcupados() {
  if (typeof E === 'undefined' || !E.hilos || typeof ocupado !== 'function') return [];
  return [...E.hilos.values()].filter((x) => ocupado(x));
}

function quitarEsperaOta() {
  if (OTA.alTerminar) clearInterval(OTA.alTerminar.intervalo);
  OTA.alTerminar = null;
}

function cancelarInstalarAlTerminar() {
  quitarEsperaOta();
  pintarAvisoOta();
}

function instalarAlTerminar(version) {
  if (OTA.alTerminar) return;
  OTA.descartada = null;
  const intervalo = setInterval(() => {
    if (OTA.alTerminar?.intervalo !== intervalo) return;
    if (OTA.estado?.fase !== 'lista' || OTA.estado.versionNueva !== version) return cancelarInstalarAlTerminar();
    if (agentesOcupados().length) { pintarAvisoOta(); return; }
    quitarEsperaOta();
    instalarActualizacion();
  }, 5000);
  OTA.alTerminar = { intervalo, version };
  pintarAvisoOta();
}

async function confirmarActualizacion(version, ocupados) {
  const n = ocupados.length;
  const respuesta = dialogo({
    titulo: 'Hay agentes trabajando',
    texto: n === 1 ? 'Actualizar ahora interrumpirá el turno en curso.' : `Actualizar ahora interrumpirá los ${n} turnos en curso.`,
    respetarBotones: true,
    botones: [
      { texto: 'Actualizar ya', valor: 'ya', clase: 'peligro' },
      { texto: 'Cancelar', valor: null },
      { texto: 'Actualizar cuando terminen', valor: 'esperar', clase: 'primario ota-esperar' },
    ],
  });
  const nombres = ocupados.slice(0, 6).map((x) => esc(x.titulo || x.proyecto || 'Chat'));
  if (n > 6) nombres.push(`Y ${n - 6} más`);
  $('#d-titulo').insertAdjacentHTML('afterbegin', `<span class="ota-ic">${IC.descargar}</span><small>Actualización ${esc(version)}</small>`);
  $('#d-texto').insertAdjacentHTML('beforeend', `<span class="ota-turnos">${nombres.map((nombre) => `<span>${nombre}</span>`).join('')}</span>`);

  $('#d-botones').querySelectorAll('button').forEach((el) => { el.tabIndex = 0; });
  const soltarFoco = activarFocusTrap($('#d-botones'));
  try {
    const r = await respuesta;
    return typeof r === 'string' ? r : r?.boton;
  } finally {
    soltarFoco();
  }
}

async function instalarActualizacion(origen) {
  const e = OTA.estado;
  if (e?.fase !== 'lista' || OTA.confirmando || OTA.instalando || OTA.alTerminar) return;
  const ocupados = agentesOcupados();
  let inmediata = false;
  if (ocupados.length) {
    OTA.confirmando = true;
    let decision;
    try {
      decision = await confirmarActualizacion(e.versionNueva, ocupados);
    } finally {
      OTA.confirmando = false;
      origen?.focus();
    }
    if (OTA.estado?.fase !== 'lista' || OTA.estado.versionNueva !== e.versionNueva) return;
    inmediata = decision === 'ya';
    if (decision === 'esperar') {
      if (agentesOcupados().length) return instalarAlTerminar(e.versionNueva);
    } else if (!inmediata) return;
  }
  OTA.instalando = true;
  pintarAvisoOta();
  try {
    if (typeof prepararReinicio === 'function') await prepararReinicio();
    if (OTA.estado?.fase !== 'lista' || OTA.estado.versionNueva !== e.versionNueva) {
      OTA.instalando = false;
      return pintarAvisoOta();
    }
    if (!inmediata && agentesOcupados().length) {
      OTA.instalando = false;
      return instalarAlTerminar(e.versionNueva);
    }
    const r = await invoke('actualizacion_instalar');
    OTA.instalando = !!r?.reiniciando;
    if (!OTA.instalando) pintarAvisoOta();
  } catch (err) {
    OTA.instalando = false;
    pintarAvisoOta();
    avisoErrorOta('No se pudo instalar la actualización', err, 'Tu trabajo quedó guardado y sigues en la versión actual. Inténtalo de nuevo desde Ajustes › Actualizaciones.');
  }
}

function avisoErrorOta(queFallo, err, queHacer, accion = null) {
  if (typeof avisoErrorAj === 'function') return avisoErrorAj(queFallo, err, queHacer, accion);
  tostada(`${queFallo}. ${queHacer}`, 7000, accion);
}

async function buscarActualizacionAhora() {
  try {
    OTA.estado = await invoke('actualizacion_buscar');
  } catch (err) {
    avisoErrorOta('No se pudo buscar actualizaciones', err, 'Comprueba tu conexión a internet.', { texto: 'Reintentar', fn: () => buscarActualizacionAhora() });
  }
  pintarAvisoOta();
  refrescarSeccionOta();
  return OTA.estado;
}

function htmlSeccionOta() {
  const e = OTA.estado;
  const notas = e?.notas ? `<div class="aj-doc-card"><div class="aj-doc-top"><b>Novedades de ${esc(e.versionNueva || '')}</b></div><small class="ota-notas">${esc(e.notas)}</small></div>` : '';
  const sinToken = e?.fase === 'sin_token'
    ? `<p class="ayuda">Guarda en el llavero (<kbd>⌘⇧I</kbd>) un token de GitHub con lectura del repositorio con el nombre <code>ota_github_token</code> (también vale como credencial rápida en Integraciones) o inicia sesión con <code>gh auth login</code>.</p>`
    : '';
  const ghAmplio = e?.origenToken === 'gh'
    ? `<p class="ayuda">Se está usando la sesión de <code>gh</code>, que tiene permisos amplios sobre tu cuenta. Es más seguro guardar en el llavero (<kbd>⌘⇧I</kbd>) un token <i>fine-grained</i> de sólo lectura de este repositorio como <code>ota_github_token</code>.</p>`
    : '';
  const ultimo = e?.ultimoChequeoMs ? new Date(e.ultimoChequeoMs).toLocaleString('es-MX', { dateStyle: 'medium', timeStyle: 'short' }) : 'nunca';

  const luz = !e ? '' : (e.fase === 'al_dia' || e.fase === 'lista') ? 'activo' : (e.fase === 'error' || e.fase === 'sin_token') ? 'espera' : (e.fase === 'buscando' || e.fase === 'descargando' || e.fase === 'instalando') ? 'trabajando' : '';
  return `<section class="aj-panel aj-ota">
    <div class="aj-panel-cab">
      <div>
        <h2>Actualizaciones</h2>
        <p>La app busca versiones nuevas al abrirse y cada 30 minutos, las descarga sola y verifica su firma. Sólo se instala cuando tú lo decides.</p>
      </div>
      <div class="ota-acc">
        <button type="button" class="boton" data-ota-aj="buscar">${typeof IC !== 'undefined' ? IC.recargar : ''}<span>Buscar ahora</span></button>
        ${e?.fase === 'lista' ? '<button type="button" class="boton primario" data-ota-aj="instalar">Reiniciar y actualizar</button>' : ''}
      </div>
    </div>
    <div class="aj-doc-card">
      <div class="aj-doc-top"><span class="luz ${luz}"></span><span class="ota-ic">${IC.descargar}</span><b id="ota-fase" role="status">${esc(textoFaseOta(e))}</b></div>
      <small class="aj-ota-meta">Versión instalada: ${esc(e?.versionActual || 'sin dato')} · Última búsqueda: <span id="ota-ultimo">${esc(ultimo)}</span></small>
    </div>
    ${sinToken}${ghAmplio}${notas}
    ${htmlClisProveedor()}
  </section>`;
}

function montarSeccionOta(c) {
  c.querySelector('[data-ota-aj="buscar"]')?.addEventListener('click', async (ev) => {
    const boton = ev.currentTarget;
    boton.disabled = true;
    await buscarActualizacionAhora();
    if (boton.isConnected) boton.disabled = false;
  });
  c.querySelector('[data-ota-aj="clis"]')?.addEventListener('click', (ev) => {
    ev.currentTarget.disabled = true;
    revisarClisAhora();
  });
  actualizarBotonOtaAjustes();
  c.querySelector('[data-ota-aj="instalar"]')?.addEventListener('click', (ev) => {
    if (OTA.alTerminar) cancelarInstalarAlTerminar();
    else instalarActualizacion(ev.currentTarget);
  });
}

function refrescarSeccionOta() {
  if (E._seccionAjustes !== 'actualizaciones') return;
  const c = document.getElementById('aj-cuerpo');
  if (!c?.isConnected || !c.querySelector('#ota-fase')) return;
  c.innerHTML = htmlSeccionOta();
  montarSeccionOta(c);
}

listen('actualizacion', ({ payload }) => {
  OTA.estado = payload;
  pintarAvisoOta();
  refrescarSeccionOta();
});

listen('clis', ({ payload }) => {
  CLIS_PROV.estado = payload;
  refrescarSeccionOta();
});

listen('clis-actualizado', ({ payload }) => {
  if (!payload?.nombre || !payload?.a) return;
  const cuando = payload.id === 'codex' ? 'Se usará cuando su motor vuelva a arrancar.' : 'Los chats nuevos ya lo usan.';
  tostada(`${payload.nombre} se actualizó a ${payload.a}. ${cuando}`, 6000);
});

async function iniciarOta() {
  try { CLIS_PROV.estado = await invoke('clis_estado'); } catch {}
  try { OTA.estado = await invoke('actualizacion_estado'); } catch { return; }
  pintarAvisoOta();
}
