/* Agentes ACP dentro de la interfaz. */

const RE_ID_ACP = /^[a-z0-9_-]{2,32}$/;
const ACP_PRESETS_BASE = [
  { id: 'opencode', nombre: 'OpenCode', comando: 'opencode' },
  { id: 'goose', nombre: 'Goose', comando: 'goose' },
  { id: 'cline', nombre: 'Cline', comando: 'cline' },
  { id: 'aider-acp', nombre: 'Aider (ACP)', comando: 'aider-acp' },
  { id: 'qwen-code', nombre: 'Qwen Code', comando: 'qwen' },
  { id: 'kimi', nombre: 'Kimi CLI', comando: 'kimi' },
];
const svgAcp = (id, trazos) => `<svg class="prov-svg prov-svg-acp" data-acp="${id}" viewBox="0 0 24 24" preserveAspectRatio="xMidYMid meet" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${trazos}</svg>`;

const LOGO_ACP = svgAcp('generico', '<path d="M9 4.2v4M15 4.2v4M6.8 8.2h10.4v3.4a5.2 5.2 0 0 1-10.4 0ZM12 16.8v3"/>');
const LOGOS_ACP = Object.freeze({
  opencode: svgAcp('opencode', '<path d="M8.8 7 4.2 12l4.6 5M15.2 7l4.6 5-4.6 5"/>'),
  goose: svgAcp('goose', '<path d="M9.5 19.5h5a4.7 4.7 0 0 0 0-9.4h-3V7.3a2.8 2.8 0 0 0-5.6 0L3.8 9h2.1v6a4.5 4.5 0 0 0 3.6 4.5Z"/>'),
  cline: svgAcp('cline', '<rect x="4.8" y="8.2" width="14.4" height="11.3" rx="4.5"/><path d="M12 8.2V4.5M9.5 12.8v2.4M14.5 12.8v2.4"/>'),
  'aider-acp': svgAcp('aider-acp', '<path d="M5 19.5 11.2 4.5h1.6L19 19.5M7.8 13.6h8.4"/>'),
  'qwen-code': svgAcp('qwen-code', '<path d="m12 3.8 7.1 4.1v8.2L12 20.2l-7.1-4.1V7.9ZM13 13l4 4"/>'),
  kimi: svgAcp('kimi', '<path d="M19.2 14.8A7.8 7.8 0 1 1 9.2 4.8a6.4 6.4 0 0 0 10 10Z"/>'),
});
const logoAcp = (k) => {
  const id = String(k || '').replace(/^acp:/, '');
  return Object.hasOwn(LOGOS_ACP, id) ? LOGOS_ACP[id] : LOGO_ACP;
};
const ACP = { resultados: new Map(), cargado: false, pedida: 0, aplicada: 0 };

const esProvAcp = (k) => String(k || '').startsWith('acp:');
function motorAcpCoincide(motor, vinculo, proveedor, pid) {
  return !!motor && !!vinculo?.chatId && !!vinculo.sesionMotor && vinculo.pid === pid
    && String(motor.hiloId) === vinculo.hiloId && motor.gen === vinculo.gen && motor.proveedor === proveedor
    && motor.chatId === vinculo.chatId && motor.convId === vinculo.convId && motor.sesionMotor === vinculo.sesionMotor;
}

function modelosAcpAnunciados(motor) {
  const datos = motor?.compatibilidadAcp;
  return datos?.cambioModelo === true && Array.isArray(datos.modelos) ? datos.modelos : [];
}

async function exigirModeloAcp(x, destino, pedido) {
  if (!esProvAcp(destino.proveedor) || !String(pedido.modelo || '').trim()) return;
  if (!destino.modelo) throw new Error('ACP usa Auto al abrir una sesión. Para cambiar el modelo activo indica uno anunciado por el agente.');
  if (!x || x.proveedor !== destino.proveedor || !daemonPropietario()) {
    throw new Error('Abre primero una sesión alojada del agente ACP para conocer los modelos que ofrece.');
  }
  const hilo = String(hiloIdDeMotor(x));
  const vinculo = vinculoAlojado(hilo);
  if (!vinculo || vinculo.x !== x) throw new Error('El chat ACP todavía no tiene un motor confirmado.');
  const esperado = { ...vinculo };
  const foto = await invoke('daemon_hidratar_gui', { desdeSeqs: seqsConocidos() });
  const motor = (foto?.motoresAlojados || []).find((m) =>
    motorAcpCoincide(m, esperado, destino.proveedor, foto.daemonPid));
  if (!foto?.daemonPropietario || vinculoAlojado(hilo) !== vinculo
      || !motorAcpCoincide(motor, vinculo, x.proveedor, foto.daemonPid)) {
    throw new Error('La sesión del agente ACP cambió. Vuelve a comprobar sus modelos.');
  }
  if (!modelosAcpAnunciados(motor).includes(destino.modelo)) {
    throw new Error('El modelo solicitado no fue anunciado por esta sesión ACP.');
  }
  return hilo;
}

const nombreSeguroAcp = (s, id) => String(s || id).replace(/[<>"'&`\u0000-\u001f]/g, '').trim().slice(0, 60) || id;
const colorSeguroAcp = (c) => (/^#(?:[0-9a-f]{3}|[0-9a-f]{6})$/i.test(String(c || '')) ? c : 'var(--acento)');

function agenteAcpActivo(a) {
  if (a.pendienteConfirmacion || a.activo === false || a.instalado === false) return false;
  return pref(`provAcp:${a.id}`, !a.preset) !== false;
}

function aplicarAgentesAcp(lista) {
  const agentes = (Array.isArray(lista) ? lista : []).filter((a) => a && RE_ID_ACP.test(a.id));
  E.agentesAcp = agentes;
  const vigentes = new Set(agentes.map((a) => `acp:${a.id}`));
  for (const k of Object.keys(PROV)) {
    if (!esProvAcp(k) || vigentes.has(k)) continue;

    if ([...E.hilos.values()].some((x) => x.proveedor === k)) PROV[k].disponible = false;
    else delete PROV[k];
  }
  for (const a of agentes) {
    const k = `acp:${a.id}`;
    const nombre = nombreSeguroAcp(a.nombre, a.id);
    PROV[k] = {
      nombre,
      color: colorSeguroAcp(a.color),
      letra: 'P',
      acp: true,
      disponible: agenteAcpActivo(a),
      controlesEnVivo: false,
      rapido: false,
      iterm: false,
      guinos: [`${nombre} trabajando`, 'Conversando por ACP'],
      esfuerzos: [['', 'Esfuerzo · del agente']],
      comandos: () => [{ name: 'flujo', description: 'Consultar a un flujo experto reutilizable desde este chat', argumentHint: '@<flujo> <pregunta>' }],
    };
    if (typeof MODELOS !== 'undefined') {
      const extra = (Array.isArray(a.modelos) ? a.modelos : []).slice(0, 40)
        .map((m) => (typeof m === 'string' ? [m, m] : [m?.id, m?.nombre || m?.id]))
        .filter(([id]) => id);
      MODELOS[k] = [['', 'Auto'], ...extra];
    }
  }
}

async function cargarAgentesAcp() {
  const peticion = ++ACP.pedida;
  let r = null;
  try { r = await invoke('acp_listar'); } catch { return null; }
  if (!Array.isArray(r?.agentes)) return null;

  if (peticion < ACP.aplicada) return E.agentesAcp;
  ACP.aplicada = peticion;
  const ids = new Set(r.agentes.map((a) => a?.id));
  const presets = (Array.isArray(r.presets) ? r.presets : []).filter((p) => p && !ids.has(p.id)).map((p) => ({ ...p, preset: true }));
  ACP.cargado = true;
  aplicarAgentesAcp([...r.agentes, ...presets]);
  return E.agentesAcp;
}

async function refrescarProveedoresAcp() {
  await cargarAgentesAcp();
  for (const x of E.hilos.values()) pintarProveedor(x);
  if (typeof actualizarInsigniaNuevoChat === 'function') actualizarInsigniaNuevoChat();
  repintarPanelAcp();
}

function activarAgenteAcp(id, activo) {
  fijarPref(`provAcp:${id}`, !!activo);
  const a = (E.agentesAcp || []).find((o) => o.id === id);
  if (a && PROV[`acp:${id}`]) PROV[`acp:${id}`].disponible = agenteAcpActivo(a);
  for (const x of E.hilos.values()) pintarProveedor(x);
  if (typeof actualizarInsigniaNuevoChat === 'function') actualizarInsigniaNuevoChat();
  repintarPanelAcp();
}

function htmlResultadoAcp(r) {
  if (!r) return '';
  if (r.probando) return '<p class="acp-res">Probando conexión…</p>';
  if (!r.ok) return `<p class="acp-res mal">${IC.alerta}<span>${esc(r.detalle || 'No se pudo conectar')}. Comprueba en tu terminal que la orden arranca y vuelve a probar.</span></p>`;
  return `<p class="acp-res bien">${IC.check}<span>Última prueba completada en <b>${Math.round(r.latenciaMs || 0)} ms</b></span></p>`;
}

function htmlCompatibilidadAcp(c = null) {
  const estado = (soporte) => soporte === true ? 'Disponible' : soporte === false ? 'Sin soporte' : 'Sin confirmar';
  const agente = [c?.agente, c?.version].filter(Boolean).join(' ');
  const datos = [
    ['Reanudación', c?.reanudacion],
    ['Intervención', c?.intervencion],
    ['Cambio de modelo', c?.cambioModelo],
    ['Modos de permiso del agente', c?.modosPermiso],
  ];
  return `<div class="ayuda">${c?.protocolo ? `<p>Última negociación · ${agente ? `${esc(agente)} · ` : ''}ACP ${esc(c.protocolo)}</p>` : ''}
    <ul>${datos.map(([nombre, soporte]) => `<li>${nombre} · ${estado(soporte)}</li>`).join('')}</ul>
  </div>`;
}

function parteOrdenAcp(valor) {
  const s = String(valor ?? '');
  if (/^[\w@%+=:,./-]+$/.test(s)) return s;
  return JSON.stringify(s).replace(/(?! )[\p{C}\p{Z}]/gu, (c) => `\\u${c.codePointAt(0).toString(16).padStart(4, '0')}`);
}

function htmlTarjetaAcp(a, primaria = false) {
  const nombre = nombreSeguroAcp(a.nombre, a.id);
  const args = a.argsPorDefecto || a.args || [];
  const secretos = Object.entries(a.envLlavero || {});
  const instalado = a.instalado !== false;
  const activo = instalado && agenteAcpActivo(a);
  const pendiente = !!a.pendienteConfirmacion;
  const variables = a.envClaves || [];
  const prueba = ACP.resultados.get(a.id);
  const resultado = prueba?.registradoEn === (a.registradoEn ?? null) ? prueba : null;
  return `<article class="acp-tarjeta${activo ? ' activa' : ''}${pendiente ? ' pendiente' : ''}" data-acp-id="${esc(a.id)}" data-aj-fila="acp">
    <div class="acp-cab">
      ${badgeProv(`acp:${a.id}`)}
      <div class="acp-tit"><b>${esc(nombre)}</b><code>${esc([a.comando, ...args].map(parteOrdenAcp).join(' '))}</code></div>
      ${pendiente
        ? '<span class="chip aviso">Pendiente de confirmar</span>'
        : `<span class="chip ${instalado ? (activo ? 'bien' : '') : 'mal'}">${instalado ? (activo ? 'En uso' : 'Instalado') : 'No instalado'}</span>`}
      <button type="button" class="icono aj-fila-mas" data-aj-mas="1" aria-haspopup="menu" title="Más acciones" aria-label="${esc(`Más acciones de ${nombre}`)}">${IC.puntos}</button>
    </div>
    ${pendiente ? `<p class="acp-res acp-aviso">${IC.alerta}<span>Lo registró un agente por MCP: al confirmarlo, esta orden podrá ejecutarse en tu equipo. Revisa la orden completa${variables.length ? ` y sus variables de entorno (<code>${variables.map(esc).join('</code>, <code>')}</code>)` : ''} antes de confirmar.</span></p>` : ''}
    ${secretos.length ? `<ul class="acp-secretos">${secretos.map(([env, clave]) => `<li data-aj-fila="acp-secreto" data-clave="${esc(clave)}" data-env="${esc(env)}">
        <span><code>${esc(env)}</code><small data-acp-secreto="${esc(clave)}">Llavero: ${esc(clave)}</small></span>
        <button type="button" class="boton" data-secreto="${esc(clave)}" data-titulo="${esc(`${env} para ${nombre}`)}" aria-label="${esc(`Guardar ${env} en el Llavero`)}">Llavero…</button>
        <button type="button" class="icono aj-fila-mas" data-aj-mas="1" aria-haspopup="menu" title="Más acciones" aria-label="${esc(`Más acciones de ${env}`)}">${IC.puntos}</button>
      </li>`).join('')}</ul>` : ''}
    ${instalado ? '' : `<p class="ayuda">Instala <code>${esc(a.comando)}</code> y pulsa «Comprobar de nuevo».</p>`}
    <div class="acp-acc">
      ${pendiente
        ? `<button type="button" class="boton${primaria ? ' primario' : ''}" data-acp-act="confirmar" data-acp-registrado="${esc(a.registradoEn)}">${IC.check} Confirmar</button>`
        : instalado
          ? `<button type="button" class="boton" data-acp-act="activar" data-valor="${activo ? '0' : '1'}">${activo ? 'Dejar de usar' : 'Usar en chats'}</button>
             <button type="button" class="boton" data-acp-act="probar">Probar conexión</button>`
          : '<button type="button" class="boton" data-acp-act="recargar">Comprobar de nuevo</button>'}
      ${a.preset ? '' : '<button type="button" class="boton" data-acp-act="eliminar">Eliminar…</button>'}
    </div>
    <div data-acp-res role="status" aria-live="polite">${htmlResultadoAcp(resultado?.ok && !a.compatibilidadAcp?.protocolo ? null : resultado)}
      ${pendiente ? '' : htmlCompatibilidadAcp(a.compatibilidadAcp)}
    </div>
  </article>`;
}

function htmlInteriorPanelAcp() {
  const lista = E.agentesAcp?.length ? E.agentesAcp : ACP_PRESETS_BASE.map((p) => ({ ...p, preset: true, instalado: false }));
  const activos = lista.filter((a) => a.instalado !== false && agenteAcpActivo(a)).length;
  const primerPendiente = lista.find((a) => a.pendienteConfirmacion)?.id ?? null;
  return `<div class="aj-panel-cab">
      <div>
        <h2>Agentes universales ACP</h2>
        <p title="Agent Client Protocol">Cualquier agente compatible con el protocolo ACP aparece en el selector de chats y en los pasos de un flujo.</p>
      </div>
      <span class="chip">${activos} en uso</span>
    </div>
    <div class="acp-rejilla">${lista.map((a) => htmlTarjetaAcp(a, a.id === primerPendiente)).join('')}</div>
    <details class="acp-nuevo"${ACP.formAbierto ? ' open' : ''}>
      <summary>Registrar un agente propio</summary>
      <form class="acp-form" novalidate>
        <label class="ol2-campo">Identificador<input class="campo" name="id" required maxlength="32" placeholder="mi-agente" autocomplete="off" spellcheck="false"></label>
        <label class="ol2-campo">Nombre<input class="campo" name="nombre" maxlength="60" placeholder="Mi agente"></label>
        <label class="ol2-campo">Comando<input class="campo" name="comando" required placeholder="mi-agente" autocomplete="off" spellcheck="false"></label>
        <label class="ol2-campo">Argumentos (uno por línea)<textarea class="campo" name="args" rows="2" placeholder="--acp" spellcheck="false"></textarea></label>
        <label class="ol2-campo acp-ancho">Variables sensibles, una por línea: <code>VARIABLE=nombre-en-llavero</code>
          <textarea class="campo" name="envLlavero" rows="2" placeholder="OPENAI_API_KEY=acp-mi-agente-openai" spellcheck="false"></textarea>
          <small class="ayuda">Aquí sólo va el nombre de la entrada. El valor se guarda después con «Llavero…»; nunca se escribe en un archivo.</small>
        </label>
        <p class="acp-error acp-ancho" role="alert"></p>
        <div class="acp-acc acp-ancho"><button type="submit" class="boton${primerPendiente === null ? ' primario' : ''}">Registrar agente</button></div>
      </form>
    </details>`;
}

function htmlPanelAcp() {
  return `<section class="aj-panel acp-panel">${htmlInteriorPanelAcp()}</section>`;
}

function repintarPanelAcp() {
  const panel = $('#vista-ajustes')?.querySelector?.('.acp-panel');
  if (!panel) return;
  const campos = [...(panel.querySelectorAll('.acp-form [name]') || [])].map((el) => [el.name, el.value]);
  panel.innerHTML = htmlInteriorPanelAcp();
  for (const [n, v] of campos) {
    const el = panel.querySelector(`.acp-form [name="${n}"]`);
    if (el) el.value = v;
  }
  marcarSecretosAcp(panel);
}

function marcarSecretosAcp(raiz) {
  for (const el of raiz.querySelectorAll?.('[data-acp-secreto]') || []) {
    const clave = el.dataset.acpSecreto;
    Promise.resolve(invoke('secreto_hay', { clave }))
      .then((hay) => { el.textContent = `Llavero: ${clave} · ${hay ? 'guardada' : 'sin valor'}`; el.classList.toggle('falta', !hay); })
      .catch(() => {});
  }
}

async function montarPanelAcp(c) {
  const panel = c?.querySelector?.('.acp-panel');
  if (!panel) return;
  marcarSecretosAcp(panel);
  const antes = JSON.stringify(E.agentesAcp || null);
  await cargarAgentesAcp();
  if (panel.isConnected && JSON.stringify(E.agentesAcp || null) !== antes) repintarPanelAcp();
}

function leerEnvLlaveroAcp(texto) {
  const env = {};
  for (const linea of String(texto || '').split('\n').map((l) => l.trim()).filter(Boolean)) {
    const m = linea.match(/^([A-Za-z_][A-Za-z0-9_]{0,63})\s*=\s*([A-Za-z0-9_.:/-]{1,128})$/);
    if (!m || /^(sk-|ghp_|gho_|glpat-|xox[abp]-|eyJ|AIza)/.test(m[2])) {
      throw new Error('Cada línea debe ser VARIABLE=nombre-en-llavero. No pegues aquí el valor de la llave.');
    }
    env[m[1]] = m[2];
  }
  return env;
}

function agenteDesdeFormularioAcp(campos) {
  const id = String(campos.id || '').trim();
  const comando = String(campos.comando || '').trim();
  if (!RE_ID_ACP.test(id)) throw new Error('El identificador usa de 2 a 32 letras minúsculas, números, guion o guion bajo.');
  if (!comando) throw new Error('Escribe el comando que inicia el agente.');
  return {
    id,
    nombre: String(campos.nombre || '').trim() || id,
    comando,
    args: String(campos.args || '').split('\n').map((l) => l.trim()).filter(Boolean),
    envLlavero: leerEnvLlaveroAcp(campos.envLlavero),
  };
}

async function probarAgenteAcpUI(id) {
  const registradoEn = (E.agentesAcp || []).find((a) => a.id === id)?.registradoEn ?? null;
  const peticion = { registradoEn, probando: true };
  ACP.resultados.set(id, peticion);
  repintarPanelAcp();
  const x = typeof hiloActual === 'function' ? hiloActual() : null;
  const r = await Promise.resolve(invoke('acp_probar', { id, cwd: x?.cwd || null })).catch((e) => ({ ok: false, detalle: motivoErrorAcp(e) || 'El agente no respondió' }));
  await cargarAgentesAcp();
  if (ACP.resultados.get(id) === peticion) {
    const actual = (E.agentesAcp || []).find((a) => a.id === id);
    if (actual && (actual.registradoEn ?? null) === registradoEn && (!r?.ok || (r.registradoEn ?? null) === registradoEn)) {
      ACP.resultados.set(id, { registradoEn, ok: r?.ok, latenciaMs: r?.latenciaMs, detalle: r?.detalle || 'El agente no respondió' });
    } else {
      ACP.resultados.delete(id);
    }
  }
  repintarPanelAcp();
  return r;
}

async function confirmarAgenteAcpUI(id, registradoEn) {
  try {
    await invoke('acp_confirmar', { id, registradoEn });
    tostada('Agente confirmado');
  } catch (e) { avisoErrorAcp('No se pudo confirmar el agente', e, 'Revisa la tarjeta: puede que lo hayan vuelto a registrar. Confirma la versión que ves ahora.'); }
  await refrescarProveedoresAcp();
}

async function eliminarAgenteAcpUI(id) {
  const r = await dialogo({
    titulo: `¿Eliminar el agente «${id}»?`,
    texto: 'Se quitará del catálogo y dejará de ofrecerse en chats y flujos; los chats que ya lo usan no podrán continuar con él. Sus entradas del Llavero no se borran.',
    botones: [{ texto: 'Eliminar', valor: 'si', clase: 'peligro' }, { texto: 'Cancelar', valor: null }],
  });
  if (r.boton !== 'si') return;
  try {
    await invoke('acp_eliminar', { id });
    ACP.resultados.delete(id);
    await refrescarProveedoresAcp();
    tostada('Agente eliminado');
  } catch (e) { avisoErrorAcp('No se pudo eliminar el agente', e, 'Sigue en el catálogo. Inténtalo de nuevo.'); }
}

function motivoErrorAcp(e) {
  if (typeof detalleErrorAj === 'function') return detalleErrorAj(e);
  return String(e?.message || e || '').replace(/^Error:\s*/, '').slice(0, 160);
}

function avisoErrorAcp(queFallo, e, queHacer) {
  if (typeof avisoErrorAj === 'function') return avisoErrorAj(queFallo, e, queHacer);
  tostada(`${queFallo}. ${queHacer}`, 7000);
}

function itemsMenuAcp(id) {
  const a = (E.agentesAcp || []).find((o) => o.id === id);
  if (!a) return [];
  const instalado = a.instalado !== false;
  const pendiente = !!a.pendienteConfirmacion;
  const activo = instalado && agenteAcpActivo(a);
  const orden = [a.comando, ...(a.argsPorDefecto || a.args || [])].map(parteOrdenAcp).join(' ');
  return [
    instalado && !pendiente && { texto: activo ? 'Dejar de usar en chats' : 'Usar en chats', icono: 'chat', accion: () => activarAgenteAcp(id, !activo) },
    instalado && !pendiente && { texto: 'Probar conexión', icono: 'pulso', accion: () => probarAgenteAcpUI(id) },
    !instalado && { texto: 'Comprobar de nuevo', icono: 'recargar', accion: () => refrescarProveedoresAcp() },
    { texto: 'Copiar la orden', icono: 'copiar', accion: () => navigator.clipboard.writeText(orden).then(() => tostada('Orden copiada', 1800)).catch(() => tostada('No se pudo copiar. Selecciona la orden y cópiala a mano.', 5000)) },
    !a.preset && '-',
    !a.preset && { texto: 'Eliminar…', icono: 'basura', accion: () => eliminarAgenteAcpUI(id) },
  ];
}

function itemsMenuSecretoAcp(fila) {
  const clave = fila?.dataset?.clave;
  if (!clave) return [];
  const env = fila.dataset.env || clave;
  return [
    { texto: 'Guardar valor en el Llavero…', icono: 'llave', accion: () => fila.querySelector('[data-secreto]')?.click() },
    '-',
    {
      texto: 'Borrar del Llavero…',
      icono: 'basura',
      accion: async () => {
        if (typeof borrarSecretoAj !== 'function') return;
        if (await borrarSecretoAj(clave, env)) repintarPanelAcp();
      },
    },
  ];
}

listen('acp_agentes_cambiados', () => refrescarProveedoresAcp());

$('#vista-ajustes')?.addEventListener('click', (e) => {
  const b = e.target.closest?.('[data-acp-act]');
  if (!b) return;
  const id = b.closest('[data-acp-id]')?.dataset.acpId;
  const acc = b.dataset.acpAct;
  if (acc === 'activar') activarAgenteAcp(id, b.dataset.valor === '1');
  else if (acc === 'probar') probarAgenteAcpUI(id);
  else if (acc === 'confirmar') confirmarAgenteAcpUI(id, Number(b.dataset.acpRegistrado));
  else if (acc === 'eliminar') eliminarAgenteAcpUI(id);
  else if (acc === 'recargar') refrescarProveedoresAcp();
});

$('#vista-ajustes')?.addEventListener('toggle', (e) => {
  if (e.target.classList?.contains('acp-nuevo')) ACP.formAbierto = e.target.open;
}, true);

$('#vista-ajustes')?.addEventListener('submit', async (e) => {
  const f = e.target.closest?.('.acp-form');
  if (!f) return;
  e.preventDefault();
  const error = f.querySelector('.acp-error');
  try {
    const agente = agenteDesdeFormularioAcp(Object.fromEntries(new FormData(f)));
    error.textContent = '';
    await invoke('acp_registrar', { agente });
    f.reset();
    ACP.formAbierto = false;
    await refrescarProveedoresAcp();
    tostada(`Agente «${agente.nombre}» registrado`);
  } catch (err) {
    error.textContent = `${motivoErrorAcp(err) || 'No se pudo registrar el agente'}. Revisa los campos e inténtalo de nuevo.`;
  }
});
