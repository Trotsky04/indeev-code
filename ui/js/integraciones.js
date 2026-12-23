/* Credenciales y mensajería. */

const INT_DEF = {
  suiteNativaV1: true,
  credenciales: { activa: true },
  passwords: { activa: true, enChats: true },
  github: { activa: false, enChats: true, url: 'https://api.github.com' },
  gitlab: { activa: false, enChats: true, url: 'https://gitlab.com' },
  whatsapp: { activa: false, mcp: null, enChats: false },
  mcp: [],
};

function integ() {
  const g = pref('integraciones', {}) || {};
  const fusion = (k) => {
    const base = INT_DEF[k];
    const usr = g[k];
    if (!base || typeof base !== 'object' || Array.isArray(base)) return usr ?? base;
    const m = { ...base, ...(usr && typeof usr === 'object' ? usr : {}) };
    if (base.url && !String(m.url || '').trim()) m.url = base.url;
    return m;
  };
  return {
    ...INT_DEF,
    ...g,
    suiteNativaV1: true,
    credenciales: fusion('credenciales'),
    passwords: fusion('passwords'),
    github: fusion('github'),
    gitlab: fusion('gitlab'),
    whatsapp: fusion('whatsapp'),
    mcp: Array.isArray(g.mcp) ? g.mcp : INT_DEF.mcp,
  };
}
function fijarInteg(k, v) { fijarPref('integraciones', { ...integ(), suiteNativaV1: true, [k]: { ...integ()[k], ...v } }); }

function integracionesParaHarness(xOCwd = null) {
  const i = integ(), lista = [];
  const cwd = typeof xOCwd === 'string' ? xOCwd : String(xOCwd?.cwd || '');
  const esFlujo = !!(xOCwd && typeof xOCwd === 'object' && (xOCwd.esNodoFlujo || xOCwd.flujo));
  if (i.credenciales?.activa) lista.push('Llavero de credenciales');
  if (i.passwords?.activa !== false && i.passwords?.enChats !== false) lista.push('Vault Passwords (Llavero macOS)');
  if (whatsappSeMonta(i, esFlujo)) lista.push('WhatsApp (MCP)');
  for (const m of i.mcp || []) if (mcpSeMonta(m, cwd, esFlujo, xOCwd)) lista.push(`MCP ${m.nombre}`);
  return {
    githubActivo: !!(i.github?.activa && i.github?.enChats !== false),
    gitlabActivo: !!(i.gitlab?.activa && i.gitlab?.enChats !== false),
    lista,
  };
}

const MCPS_PESADOS_FUERA_DE_FLUJOS = new Set(['blenderwright', 'whatsapp', 'chrome-devtools', 'playwright']);

const mcpAcotado = (m) => m?.alcance === 'proyectos' || (m?.alcance !== 'global' && Array.isArray(m?.proyectos) && m.proyectos.length > 0);

function mcpAplicaEn(m, cwd) {
  if (!mcpAcotado(m)) return true;
  if (!cwd) return false;
  const raiz = typeof proyectoDe === 'function' ? proyectoDe(cwd) : cwd;
  return (m.proyectos || []).some((p) => p && (cwd === p || raiz === p || cwd.startsWith(`${p}/`)));
}

const whatsappSeMonta = (i, esFlujo) => !!(!esFlujo && i.whatsapp?.activa && i.whatsapp.enChats && i.whatsapp.mcp);
function mcpSeMonta(m, cwd, esFlujo, x) {
  if (!m?.enChats || !m.spec || !m.nombre || !mcpAplicaEn(m, cwd)) return false;
  if (m.spec.nativo === 'teams') {
    return !x?.esSalaHost && !x?.esSalaInvitado && !x?._forzarSinBypassHttp && !x?.efimero && (!esFlujo || m.enFlujos === true);
  }
  return !(esFlujo && !m.enFlujos && MCPS_PESADOS_FUERA_DE_FLUJOS.has(String(m.nombre).toLowerCase()));
}

function entradaMcpNueva({ nombre, spec, cwd = '' }) {
  const origen = String(cwd
    || (typeof hiloActual === 'function' && hiloActual()?.cwd)
    || (typeof X !== 'undefined' && X?.sel)
    || pref('carpetaInicio', '') || '');
  const casa = String(E.home || '').replace(/\/+$/, '');
  const ruta = origen.replace(/^~(?=\/|$)/, casa).replace(/(?<=.)\/+$/, '');
  const proy = ruta && ruta !== casa ? proyectoDe(ruta) : '';
  return { nombre, spec, enChats: true, alcance: 'proyectos', proyectos: proy && proy !== casa ? [proy] : [] };
}

function agregarTeams() {
  const i = integ();
  if (i.mcp.some((m) => m.nombre === 'teams' || m.spec?.nativo === 'teams')) return false;
  const alta = entradaMcpNueva({ nombre: 'teams', spec: { nativo: 'teams', escritura: false } });
  fijarPref('integraciones', { ...i, mcp: [...i.mcp, { ...alta, enChats: false, enFlujos: false }] });
  return true;
}

function avisoAltaMcp(m) {
  return m.proyectos.length
    ? `«${m.nombre}» agregado sólo para ${nombreCarpeta(m.proyectos[0])}`
    : `«${m.nombre}» agregado sin proyecto: márcalo en «Alcance» para que arranque`;
}

function fijarAlcanceMcp(n, cambios) {
  const l = [...(integ().mcp || [])];
  if (!l[n]) return;
  l[n] = { ...l[n], ...cambios };
  fijarPref('integraciones', { ...integ(), mcp: l });
}

function htmlAlcanceMcp(m, n) {
  const acotado = mcpAcotado(m);
  const marcados = new Set(m.proyectos || []);
  const disponibles = [...new Set([...marcados, ...(typeof proyectos === 'function' ? proyectos() || [] : []).map((g) => g.ruta)])].filter(Boolean).slice(0, 40);
  const opcion = (valor, texto, activa) => `<button type="button" role="radio" aria-checked="${activa}" tabindex="${activa ? 0 : -1}" class="${activa ? 'on' : ''}" data-mcp-alcance="${valor}">${texto}</button>`;
  return `<div class="mcp-alcance" data-mcp-n="${n}">
    <div class="mcp-alcance-cab"><span id="mcp-alcance-${n}">Disponible en</span>
      <div class="segmentado" role="radiogroup" aria-labelledby="mcp-alcance-${n}">
        ${opcion('global', 'Todos los proyectos', !acotado)}${opcion('proyectos', 'Sólo los que elija', acotado)}
      </div>
    </div>
    ${acotado ? `<div class="mcp-proyectos" role="group" aria-label="Proyectos donde arranca ${esc(m.nombre)}">
      ${disponibles.map((p) => `<button type="button" class="mcp-proy${marcados.has(p) ? ' on' : ''}" aria-pressed="${marcados.has(p)}" title="${esc(p)}" data-mcp-proyecto="${esc(p)}">${marcados.has(p) ? IC.check : ''}<span>${esc(nombreCarpeta(p))}</span></button>`).join('')}
      ${disponibles.length ? '' : '<small class="ayuda">Aún no hay proyectos abiertos. Abre uno y vuelve aquí para elegirlo.</small>'}
      ${marcados.size || !disponibles.length ? '' : '<small class="ayuda">Elige al menos un proyecto; mientras tanto no arranca en ningún chat.</small>'}
    </div>` : ''}
  </div>`;
}

function aplicarAlcanceMcp(caja, boton) {
  const n = +caja.dataset.mcpN;
  const m = integ().mcp?.[n];
  if (!m) return;
  let foco;
  if (boton.dataset.mcpAlcance) {
    const valor = boton.dataset.mcpAlcance;
    if ((valor === 'proyectos') === mcpAcotado(m)) return;
    fijarAlcanceMcp(n, { alcance: valor, ...(valor === 'global' ? { proyectos: [] } : {}) });
    foco = `[data-mcp-alcance="${valor}"]`;
  } else if (boton.dataset.mcpProyecto) {
    const ruta = boton.dataset.mcpProyecto;
    const set = new Set(m.proyectos || []);
    if (set.has(ruta)) set.delete(ruta);
    else set.add(ruta);
    fijarAlcanceMcp(n, { alcance: 'proyectos', proyectos: [...set] });
    foco = ruta;
  } else return;
  const padre = caja.parentElement;
  caja.outerHTML = htmlAlcanceMcp(integ().mcp[n], n);

  const nueva = padre?.querySelector(`.mcp-alcance[data-mcp-n="${n}"]`);
  const destino = boton.dataset.mcpAlcance ? nueva?.querySelector(foco) : [...(nueva?.querySelectorAll('[data-mcp-proyecto]') || [])].find((b) => b.dataset.mcpProyecto === foco);
  destino?.focus({ preventScroll: true });
}

$('#vista-ajustes')?.addEventListener('click', (e) => {
  const boton = e.target.closest?.('.mcp-alcance [data-mcp-alcance], .mcp-alcance [data-mcp-proyecto]');
  if (boton) aplicarAlcanceMcp(boton.closest('.mcp-alcance'), boton);
});

$('#vista-ajustes')?.addEventListener('keydown', (e) => {
  const boton = e.target.closest?.('.mcp-alcance [data-mcp-alcance]');
  if (!boton || !['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown'].includes(e.key)) return;
  e.preventDefault();
  const otro = [...boton.parentElement.querySelectorAll('[data-mcp-alcance]')].find((b) => b !== boton);
  if (otro) aplicarAlcanceMcp(boton.closest('.mcp-alcance'), otro);
});

function mcpsParaChats(x = null) {
  const i = integ(), o = {};
  const esFlujo = !!(x?.esNodoFlujo || x?.flujo);
  const cwd = String(x?.cwd || '');
  if (whatsappSeMonta(i, esFlujo)) o.whatsapp = i.whatsapp.mcp;
  for (const m of i.mcp || []) {
    if (!mcpSeMonta(m, cwd, esFlujo, x)) continue;

    const spec = m.spec.nativo === 'teams' ? { ...m.spec, enFlujos: m.enFlujos === true } : m.spec;
    o[m.nombre] = mcpAcotado(m) ? { ...spec, proyectosPermitidos: m.proyectos } : spec;
  }
  return Object.keys(o).length ? o : null;
}

function abrirModal(titulo, html, alMontar, ancho = 'ancho') {
  cerrarModal();
  const v = document.createElement('div');
  v.id = 'modal-velo';
  v.innerHTML = `<div class="dialogo ${ancho}" role="dialog"><div class="m-cab"><h2>${esc(titulo)}</h2><button class="icono" data-m-cerrar="1">${IC.cerrar}</button></div><div class="m-cuerpo desplazable">${html}</div></div>`;
  document.body.appendChild(v);
  v.addEventListener('mousedown', (e) => { if (e.target === v) intentarCerrarModal(); });
  v.querySelector('[data-m-cerrar]').onclick = intentarCerrarModal;
  const d = v.querySelector('.dialogo');
  alMontar?.(d);
  setTimeout(() => d.querySelector('input:not([type=checkbox]), textarea, select')?.focus(), 30);
  return d;
}

function intentarCerrarModal() {
  const v = $('#modal-velo');
  if (!v || v.querySelector('.wz-bloqueado')) return;
  const d = v.querySelector('.dialogo');
  if (typeof d?._antesDeCerrar !== 'function') return cerrarModal();
  if (d._consultandoCierre) return;
  d._consultandoCierre = true;
  Promise.resolve().then(() => d._antesDeCerrar()).then(
    (puede) => { d._consultandoCierre = false; if (puede && d.isConnected) cerrarModal(); },
    () => { d._consultandoCierre = false; },
  );
}
function cerrarModal() {
  const v = $('#modal-velo');
  if (!v) return;

  const m = v.querySelector?.('#menu');
  if (m) { m.classList.add('oculto'); (m._padre || document.body).append(m); }
  const foco = v.querySelector?.('.dialogo')?._focoAlCerrar;
  v.remove();
  if (foco?.isConnected) foco.focus();
}
document.addEventListener('keydown', (e) => {
  if (e.key === 'Escape' && $('#modal-velo') && !$('#velo.vault-confirmacion')) {
    const m = $('#modal-velo #menu');
    if (m && !m.classList.contains('oculto')) { m.classList.add('oculto'); return; }
    if ($('#modal-velo .dialogo')?._consultandoCierre) return;
    e.stopPropagation();
    intentarCerrarModal();
  }
}, true);
const valor = (d, sel) => d.querySelector(sel)?.value?.trim() ?? '';

function alChat(texto) {
  const x = hiloActual() || (E.activo != null && E.hilos.get(E.activo));
  if (!x) { navigator.clipboard?.writeText(texto); return tostada('Copiado al portapapeles'); }
  insertarEnTexto(x, texto);
}

function capturarCredencial() {
  abrirModal('Guardar una credencial', `
    <p class="ayuda">El valor va directo al llavero de macOS. En el chat sólo queda la ficha: nombre, tipo y cómo usarla sin verla.</p>
    <label>Nombre</label><input class="campo" id="c-nombre" placeholder="p. ej. token-api-pruebas" spellcheck="false">
    <div class="fila2"><div><label>Tipo</label><select class="campo" id="c-tipo"><option>Token</option><option>API key</option><option>Contraseña</option><option>Llave SSH</option><option>Cadena de conexión</option><option>Otro</option></select></div>
    <div><label>Entorno</label><select class="campo" id="c-entorno"><option>Desarrollo</option><option>Pruebas</option><option>Producción</option><option>Personal</option></select></div></div>
    <label>Valor</label><input class="campo" id="c-valor" type="password" autocomplete="off" spellcheck="false">
    <div class="d-botones"><button class="boton" data-m-cerrar2="1">Cancelar</button><button class="boton primario" id="c-ok">Guardar en el llavero</button></div>`, (d) => {
    d.querySelector('[data-m-cerrar2]').onclick = cerrarModal;
    d.querySelector('#c-ok').onclick = async () => {
      const nombre = valor(d, '#c-nombre').replace(/[^\w.@-]+/g, '-');
      const v = d.querySelector('#c-valor').value;
      if (!nombre || !v) return tostada('Falta el nombre o el valor');
      try {
        const leer = await invoke('secreto_guardar', { clave: `cred:${nombre}`, valor: v });
        d.querySelector('#c-valor').value = '';
        cerrarModal();
        alChat(`Guardé la credencial «${nombre}» (${valor(d, '#c-tipo')}, ${valor(d, '#c-entorno')}) en el llavero de macOS. Para usarla sin mostrarla: \`${leer}\``);
        tostada('Credencial guardada en el llavero');
      } catch (e) { tostada(String(e), 6000); }
    };
  });
}

const textoMcp = (r) => (r?.content || []).map((c) => c.text || (c.type === 'image' ? '[imagen]' : JSON.stringify(c))).join('\n') || JSON.stringify(r, null, 2);
function formularioEsquema(esq) {
  const props = esq?.properties || {}, req = esq?.required || [];
  return Object.entries(props).map(([k, p]) => {
    const tipo = p.type === 'boolean' ? 'checkbox' : p.type === 'integer' || p.type === 'number' ? 'number' : 'text';
    const campo = p.enum ? `<select class="campo" data-arg="${esc(k)}" data-tipo="texto">${p.enum.map((v) => `<option>${esc(v)}</option>`).join('')}</select>`
      : tipo === 'checkbox' ? `<input type="checkbox" data-arg="${esc(k)}" data-tipo="bool">`
      : `<input class="campo" type="${tipo}" data-arg="${esc(k)}" data-tipo="${tipo === 'number' ? 'num' : p.type === 'array' || p.type === 'object' ? 'json' : 'texto'}" placeholder="${esc(p.description || '')}">`;
    return `<label>${esc(k)}${req.includes(k) ? ' *' : ''}</label>${campo}`;
  }).join('') || '<p class="ayuda">Esta herramienta no pide datos.</p>';
}
function leerFormulario(d) {
  const o = {};
  d.querySelectorAll('[data-arg]').forEach((el) => {
    const k = el.dataset.arg, t = el.dataset.tipo;
    if (t === 'bool') { if (el.checked) o[k] = true; return; }
    const v = el.value.trim();
    if (!v) return;
    o[k] = t === 'num' ? Number(v) : t === 'json' ? (() => { try { return JSON.parse(v); } catch (_) { return v; } })() : v;
  });
  return o;
}
async function abrirMcp(nombre, spec, rapido) {
  if (spec?.nativo === 'teams') {
    nombre = 'Microsoft Teams';
    rapido = 'auth_status';
  }
  const d = abrirModal(nombre, '<div class="vacio cargando"><b>Conectando…</b></div>');
  const cuerpo = d.querySelector('.m-cuerpo');
  let herramientas = [];
  try { herramientas = (await invoke('mcp_llamar', { spec, herramienta: null, argumentos: null })).tools || []; }
  catch (e) { cuerpo.innerHTML = `<div class="vacio"><b>No se pudo conectar</b>${esc(String(e))}</div>`; return; }
  const pintar = (t) => {
    const h = herramientas.find((x) => x.name === t) || herramientas[0];
    cuerpo.innerHTML = `<div class="mcp-herr"><select class="campo" id="m-herr">${herramientas.map((x) => `<option ${x.name === h?.name ? 'selected' : ''}>${esc(x.name)}</option>`).join('')}</select>
      <p class="ayuda">${esc(h?.description || '')}</p>${formularioEsquema(h?.inputSchema)}
      <div class="d-botones"><button class="boton" id="m-chat" disabled>Llevar al chat</button><button class="boton primario" id="m-run">Ejecutar</button></div>
      <pre class="resultado-mcp oculto" id="m-res"></pre></div>`;
    cuerpo.querySelector('#m-herr').onchange = (e) => pintar(e.target.value);
    cuerpo.querySelector('#m-run').onclick = async (e) => {
      e.target.disabled = true;
      const res = cuerpo.querySelector('#m-res');
      try {
        const r = await invoke('mcp_llamar', { spec, herramienta: h.name, argumentos: leerFormulario(cuerpo) });
        res.textContent = textoMcp(r);
      } catch (err) { res.textContent = String(err); }
      res.classList.remove('oculto');
      cuerpo.querySelector('#m-chat').disabled = false;
      cuerpo.querySelector('#m-chat').onclick = () => { alChat('```\n' + res.textContent.slice(0, 8000) + '\n```'); cerrarModal(); };
      e.target.disabled = false;
    };
  };
  pintar(rapido);
}
function abrirWhatsApp() {
  const w = integ().whatsapp;
  if (!w.activa || !w.mcp) return irA('ajustes', { seccion: 'integraciones' }), tostada('Configura WhatsApp primero');
  abrirMcp('WhatsApp', w.mcp, 'list_chats');
}

async function abrirForja(forja, queInicial = 'prs') {
  const nom = forja === 'github' ? 'GitHub' : 'GitLab';
  const conf = integ()[forja] || {};
  if (!conf.activa) return irA('ajustes', { seccion: 'integraciones' }), tostada(`Activa ${nom} en Ajustes › Integraciones`);
  const x = hiloActual() || (E.activo != null && E.hilos.get(E.activo));
  const cwd = x?.cwd || X?.sel || pref('carpetaInicio', '') || E.home;
  let que = queInicial;
  const d = abrirModal(`${nom} · ${nombreCarpeta(proyectoDe(cwd))}`, '<div class="vacio cargando"><b>Consultando repositorio…</b></div>');
  const cuerpo = d.querySelector('.m-cuerpo');

  const pintar = async () => {
    cuerpo.innerHTML = '<div class="vacio cargando"><b>Cargando…</b></div>';
    try {
      const est = await invoke('forjas_estado', { cwd, forzar: false });
      const info = est?.[forja] || {};
      if (!info.autenticado) {
        cuerpo.innerHTML = `<div class="vacio"><b>${nom} aún no está autenticado</b>Conéctalo con su CLI oficial o guarda un token en el llavero.<br><br>
          <button class="boton primario" id="fj-ir-aj">Configurar ${nom}…</button></div>`;
        cuerpo.querySelector('#fj-ir-aj').onclick = () => { cerrarModal(); irA('ajustes', { seccion: 'integraciones' }); };
        return;
      }
      const r = await invoke('forja_consultar', { forja, cwd, que, baseUrl: conf.url || null });
      const items = Array.isArray(r.items) ? r.items : [];
      const etqPr = forja === 'github' ? 'Pull Requests' : 'Merge Requests';
      cuerpo.innerHTML = `<div class="sk-barra" style="margin-bottom:10px">
          <div class="segmentado">
            <button data-fj-q="prs" class="${que === 'prs' ? 'on' : ''}">${etqPr}</button>
            <button data-fj-q="issues" class="${que === 'issues' ? 'on' : ''}">Issues</button>
            <button data-fj-q="checks" class="${que === 'checks' ? 'on' : ''}">CI / Checks</button>
          </div>
          <span class="espacio"></span>
          ${r.repo ? `<span class="chip bien">${esc(r.repo)}</span>` : ''}
        </div>
        <div class="lista-int">${items.length ? items.map((it, idx) => {
          const num = it.number ?? it.iid ?? it.databaseId ?? it.id ?? '';
          const tit = it.title || it.displayTitle || `Pipeline #${num}`;
          const sub = [it.headRefName || it.source_branch || it.headBranch, it.state || it.status, it.conclusion, it.author?.login || it.author?.username].filter(Boolean).join(' · ');
          return `<div class="fila-int" style="display:flex;align-items:center;gap:8px">
            <div style="flex:1;min-width:0"><b>#${esc(num)} ${esc(tit)}</b><br><span>${esc(sub)}</span></div>
            ${it.url || it.web_url || it.html_url ? `<button class="boton" data-fj-url="${esc(it.url || it.web_url || it.html_url)}">Abrir</button>` : ''}
            <button class="boton primario" data-fj-chat="${idx}">Al chat</button>
          </div>`;
        }).join('') : `<div class="vacio"><b>Sin elementos abiertos</b>No hay ${que === 'issues' ? 'issues' : que === 'checks' ? 'corridas recientes' : etqPr.toLowerCase()} en este repositorio.</div>`}</div>`;
      cuerpo.onclick = (e) => {
        const tq = e.target.closest('[data-fj-q]');
        if (tq) { que = tq.dataset.fjQ; return pintar(); }
        const u = e.target.closest('[data-fj-url]');
        if (u) return llamar('abrir_url', { url: u.dataset.fjUrl });
        const ch = e.target.closest('[data-fj-chat]');
        if (ch) {
          const it = items[+ch.dataset.fjChat];
          const num = it.number ?? it.iid ?? it.databaseId ?? it.id ?? '';
          const tit = it.title || it.displayTitle || `Pipeline #${num}`;
          const link = it.url || it.web_url || it.html_url || '';
          alChat(`Revisa en ${nom} (${r.repo || 'este repo'}) #${num} «${tit}»${link ? ` (${link})` : ''}: `);
          cerrarModal();
        }
      };
    } catch (err) {
      cuerpo.innerHTML = `<div class="vacio"><b>No se pudo consultar ${nom}</b>${esc(String(err))}<br><br><button class="boton" id="fj-aj2">Revisar ajustes</button></div>`;
      cuerpo.querySelector('#fj-aj2').onclick = () => { cerrarModal(); irA('ajustes', { seccion: 'integraciones' }); };
    }
  };
  await pintar();
}

async function abrirVaultPasswords() {
  if (integ().passwords?.activa === false) return irA('ajustes', { seccion: 'integraciones' }), tostada('Activa Vault Passwords primero');
  const d = abrirModal('Vault Passwords · AES-256 + Keychain', '<div class="vacio cargando"><b>Leyendo bóveda cifrada…</b></div>');
  d.classList.add('vault-passwords');
  const cuerpo = d.querySelector('.m-cuerpo');
  const pintar = async (fichaSel = null) => {
    try {
      const est = await invoke('vault_operar', { accion: 'listar', nombre: null });
      if (!est.disponible) {
        cuerpo.innerHTML = `<div class="vacio"><b>Motor de Vault no encontrado</b>El Llavero de macOS no respondió.</div>`;
        return;
      }
      if (!est.inicializado) {
        cuerpo.innerHTML = `<div class="vacio"><b>Vault aún sin inicializar</b>Crea una llave maestra AES-256 en el Llavero de macOS y el contenedor cifrado local.<br><br><button class="boton primario" id="vp-init">Inicializar Vault AES-256</button></div>`;
        cuerpo.querySelector('#vp-init').onclick = async (ev) => {
          ev.target.disabled = true;
          await invoke('vault_operar', { accion: 'init', nombre: null }).then(() => tostada('Vault inicializado')).catch((e) => tostada(String(e), 6000));
          pintar();
        };
        return;
      }
      const items = Array.isArray(est.secretos) ? est.secretos : (Array.isArray(est.nombres) ? est.nombres : []);
      const shQ = (s) => `'${String(s || '').replace(/'/g, `'\\''`)}'`;
      const cmdLeerVault = (nom) => `security find-generic-password -s local.gestor-de-chats -a ${shQ('vault:' + nom)} -w`;
      cuerpo.innerHTML = `<div class="sk-barra" style="margin-bottom:10px">
          <span class="chip bien">AES-256 · ${items.length} secreto${items.length === 1 ? '' : 's'}</span>
          <span class="ayuda" style="margin:0">Los valores jamás pasan por el chat ni por el DOM.</span>
          <span class="espacio"></span>
          <button class="boton primario" id="vp-nuevo">+ Capturar secreto…</button>
        </div>
        ${fichaSel ? `<div class="resultado" style="margin-top:0">
          <b>Ficha segura · ${esc(fichaSel.nombre || '')}</b>
          <small>${[fichaSel.tipo, fichaSel.entorno, fichaSel.usuario, fichaSel.url, fichaSel.longitud != null ? `${fichaSel.longitud} chars` : '', fichaSel.actualizado ? `act. ${String(fichaSel.actualizado).slice(0, 10)}` : ''].filter(Boolean).map(esc).join(' · ') || 'Sin metadatos adicionales'}</small>
          ${fichaSel.nota ? `<small>${esc(fichaSel.nota)}</small>` : ''}
          <code>${esc(cmdLeerVault(fichaSel.nombre || ''))}</code>
        </div>` : ''}
        <div class="lista-int">${items.length ? items.map((s) => {
          const nom = typeof s === 'string' ? s : (s.nombre || s.name || '');
          const meta = typeof s === 'object' ? [s.tipo, s.entorno, s.usuario, s.url].filter(Boolean).join(' · ') : '';
          return `<div class="fila-int" style="display:flex;align-items:center;gap:8px">
            <div style="flex:1;min-width:0"><b>${esc(nom)}</b>${meta ? `<br><span>${esc(meta)}</span>` : ''}</div>
            <button class="boton" data-vp-info="${esc(nom)}" title="Ver metadatos sin revelar el secreto">Ficha</button>
            <button class="boton" data-vp-copy="${esc(nom)}" title="Copiar directo al portapapeles desde Rust">Copiar</button>
            <button class="boton primario" data-vp-chat="${esc(nom)}" title="Insertar referencia segura en el chat">Al chat</button>
            <button class="icono" data-vp-rm="${esc(nom)}" aria-label="Eliminar «${esc(nom)}» del Vault" title="Eliminar del Vault">${IC.basura}</button>
          </div>`;
        }).join('') : '<div class="vacio"><b>Sin secretos en el Vault</b>Pulsa «+ Capturar secreto…» para guardar una contraseña o token sin exponerlo.</div>'}</div>`;
      cuerpo.querySelector('#vp-nuevo').onclick = async () => {
        cerrarModal();
        const f = await capturarSecreto({ titulo: 'Capturar secreto en Vault Passwords' });
        if (f?.guardado !== false && f?.nombre) {
          alChat(`Secreto guardado en Vault local: \`${f.nombre}\` (${[f.tipo, f.entorno].filter(Boolean).join(', ') || 'vault'}). Léelo sin imprimirlo con \`${cmdLeerVault(f.nombre)}\``);
        }
      };
      cuerpo.onclick = async (ev) => {
        const bi = ev.target.closest('[data-vp-info]');
        if (bi) {
          const r = await invoke('vault_operar', { accion: 'info', nombre: bi.dataset.vpInfo }).catch((e) => ({ err: e }));
          if (r?.err) return tostada(String(r.err), 5000);
          const ficha = r.ficha && typeof r.ficha === 'object' ? r.ficha : { nombre: bi.dataset.vpInfo, nota: typeof r.ficha === 'string' ? r.ficha : '' };
          return pintar(ficha);
        }
        const bc = ev.target.closest('[data-vp-copy]');
        if (bc) {
          await invoke('vault_operar', { accion: 'copiar', nombre: bc.dataset.vpCopy })
            .then(() => tostada(`«${bc.dataset.vpCopy}» copiado al portapapeles sin exponerlo`))
            .catch((e) => tostada(String(e), 5000));
          return;
        }
        const bch = ev.target.closest('[data-vp-chat]');
        if (bch) {
          const n = bch.dataset.vpChat;
          alChat(`Usa el secreto \`${n}\` del Vault local sin imprimir su valor: \`${cmdLeerVault(n)}\``);
          cerrarModal();
          return;
        }
        const brm = ev.target.closest('[data-vp-rm]');
        if (brm) {
          const n = brm.dataset.vpRm;

          const velo = $('#velo');
          const respuesta = dialogo({
            titulo: `¿Eliminar «${n}» del Vault?`,
            texto: 'El secreto se eliminará del Vault cifrado. Esta acción es permanente.',
            botones: [
              { texto: 'Eliminar', valor: 'eliminar', clase: 'peligro' },
              { texto: 'Cancelar', valor: null },
            ],
            respetarBotones: true,
          });
          velo.classList.add('vault-confirmacion');
          const limpiarTrap = activarFocusTrap(velo);
          velo.querySelector('#d-botones button:last-child').focus();
          const r = await respuesta;
          limpiarTrap();
          velo.classList.remove('vault-confirmacion');
          if (r.boton !== 'eliminar') {
            brm.focus();
            return;
          }
          await invoke('vault_operar', { accion: 'borrar', nombre: n }).then(() => tostada(`Eliminado: ${n}`)).catch((e) => tostada(String(e), 5000));
          pintar();
        }
      };
    } catch (err) {
      cuerpo.innerHTML = `<div class="vacio"><b>Error al abrir Vault Passwords</b>${esc(String(err))}</div>`;
    }
  };
  await pintar();
}

function menuIntegraciones(ev) {
  const i = integ();
  const items = [];
  if (i.passwords?.activa !== false) items.push({ texto: 'Vault Passwords (AES-256)…', icono: 'llave', accion: abrirVaultPasswords });
  if (i.credenciales.activa) items.push({ texto: 'Guardar credencial rápida (Keychain)…', icono: 'llave', accion: capturarCredencial });
  if (i.github?.activa) items.push({ texto: 'GitHub (PRs, issues, CI)…', icono: 'enlace', accion: () => abrirForja('github') });
  if (i.gitlab?.activa) items.push({ texto: 'GitLab (MRs, issues, CI)…', icono: 'enlace', accion: () => abrirForja('gitlab') });
  if (i.whatsapp.activa) items.push({ texto: 'WhatsApp…', icono: 'chat', accion: abrirWhatsApp });
  for (const m of i.mcp || []) {
    const teams = m.spec?.nativo === 'teams';
    items.push({ texto: teams ? 'Microsoft Teams…' : `${m.nombre}…`, icono: teams ? 'chat' : 'skills', accion: () => abrirMcp(m.nombre, m.spec) });
  }
  if (items.length) items.push('-');
  items.push({ texto: 'Configurar integraciones…', icono: 'ajustes', accion: () => irA('ajustes', { seccion: 'integraciones' }) });
  const r = ev?.target?.getBoundingClientRect?.() || { left: innerWidth / 2 - 110, bottom: 120 };
  abrirMenu(r.left - 150, r.bottom + 6, items);
}
document.addEventListener('keydown', (e) => { if (e.metaKey && e.shiftKey && e.code === 'KeyI') { e.preventDefault(); menuIntegraciones(); } });

function detectarCicloConsulta(flujoId, deRol, paraRol) {
  if (!deRol || !paraRol) return null;
  if (deRol === paraRol) return [deRol, paraRol];
  const grafo = new Map();
  const arista = (a, b) => {
    if (!a || !b) return;
    if (!grafo.has(a)) grafo.set(a, new Set());
    grafo.get(a).add(b);
  };
  for (const c of (typeof FL !== 'undefined' && FL.consultas) || []) {
    if (c.flujo === flujoId && c.respuesta == null && !c.ciclo) arista(c.de, c.para);
  }
  for (const x of E.hilos.values()) {
    if (x.flujo?.flujo !== flujoId) continue;
    if (x.consultaActiva) arista(x.consultaActiva.de, x.flujo.rol);
    for (const q of x.consultas || []) arista(q.de, x.flujo.rol);
  }

  const cola = [[paraRol, [deRol, paraRol]]];
  const vistos = new Set([paraRol]);
  while (cola.length) {
    const [act, ruta] = cola.shift();
    for (const sig of grafo.get(act) || []) {
      if (sig === deRol) return [...ruta, deRol];
      if (!vistos.has(sig)) {
        vistos.add(sig);
        cola.push([sig, [...ruta, sig]]);
      }
    }
  }
  return null;
}

listen('consulta', async ({ payload: q }) => {
  const ciclo = detectarCicloConsulta(q.flujo, q.de, q.para);
  if (ciclo) {
    const msgCiclo = `[Anti-deadlock] Consulta circular bloqueada (${ciclo.join(' → ')}): «${q.para}» ya está esperando directa o indirectamente una respuesta tuya. Responde tu consulta pendiente con la evidencia que ya tienes antes de volver a consultar.`;
    registrarConsultaFlujo({ ...q, respuesta: msgCiclo, ciclo: true });
    return invoke('consulta_responder', { id: q.id, texto: msgCiclo });
  }

  const f = typeof flujoDe === 'function' ? flujoDe(q.flujo) : null;
  const n = f?.nodos?.find((o) => o.rol === q.para && !(typeof esNodoDeterminista === 'function' && esNodoDeterminista(o))) || null;
  const emisorHilo = [...E.hilos.values()].find(
    (h) => h.flujo?.flujo === q.flujo && h.flujo?.rol === q.de && (h.consultaActiva || h.efimero),
  );
  const profHeredada = emisorHilo?.consultaActiva?.profundidadFlujo ?? (emisorHilo?.efimero ? (emisorHilo._profundidadFlujo || 0) : 0);
  const forzarPlan = !!(emisorHilo?.modo === 'plan' || emisorHilo?.consultaActiva?.forzarModoPlan);

  const sinBypass = [...E.hilos.values()].some(
    (h) => h.flujo?.flujo === q.flujo && h.flujo?.rol === q.de && h._forzarSinBypassHttp && (h.consultaActiva || h.efimero),
  );
  const emisorEfimero = emisorHilo?.efimero && emisorHilo?._invocacionExternaEfimera ? emisorHilo : null;
  const destinoYaVivo = f && n && typeof hiloDeNodo === 'function' ? hiloDeNodo(f, n) : null;
  const modoPedido = (forzarPlan || sinBypass)
    ? 'efimero'
    : (q.modo_ejecucion || n?.ejecucionDef || (emisorEfimero && !destinoYaVivo ? 'efimero' : 'main'));

  if (modoPedido === 'efimero' && f && n && typeof crearSubagenteEfimeroFlujo === 'function') {
    const xEf = await crearSubagenteEfimeroFlujo(f, n, { ...q, sinBypass, forzarModoPlan: forzarPlan });
    if (xEf) {
      if (emisorEfimero) xEf._invocacionExternaEfimera = true;
      if (profHeredada > 0) xEf._profundidadFlujo = profHeredada;
      const qEf = {
        ...q,
        modo_ejecucion: 'efimero',
        hiloEfimero: xEf.id,
        profundidadFlujo: profHeredada,
        forzarModoPlan: forzarPlan,
        sinBypass,
      };
      registrarConsultaFlujo(qEf);
      xEf.consultas = [qEf];
      return entregarConsulta(xEf);
    }
  }

  if (sinBypass) {
    return invoke('consulta_responder', { id: q.id, texto: `[Seguridad] No se pudo crear un subagente aislado para «${q.para}»; una ejecución de webhook no puede usar su chat persistente.` });
  }
  let destino = [...E.hilos.values()].find((x) => !x.efimero && x.flujo?.flujo === q.flujo && x.flujo?.rol === q.para);

  if (!destino && f && n && typeof desplegarChatDeNodo === 'function') {
    destino = await desplegarChatDeNodo(f, n);
  }
  if (!destino) {
    const rolesDisp = (f?.nodos || [])
      .filter((o) => !(typeof esNodoDeterminista === 'function' && esNodoDeterminista(o)))
      .map((o) => o.rol);
    return invoke('consulta_responder', {
      id: q.id,
      texto: `No existe el rol «${q.para}» en este flujo.${rolesDisp.length ? ` Roles disponibles: ${rolesDisp.join(', ')}.` : ''}`,
    });
  }
  const qNorm = {
    ...q,
    modo_ejecucion: 'main',
    profundidadFlujo: profHeredada,
    forzarModoPlan: forzarPlan,
  };
  registrarConsultaFlujo(qNorm);
  (destino.consultas ||= []).push(qNorm);
  if (destino.consultas.length === 1) entregarConsulta(destino);
});

async function entregarConsulta(x) {
  const q = x.consultas?.[0];
  if (!q) return;
  if (ocupado(x) || x.pausaCuota) return;
  x.consultaActiva = q;

  if (q.forzarModoPlan && typeof sincronizarEspacioConDaemon === 'function') sincronizarEspacioConDaemon();

  const borradorTexto = x.ui?.texto ? x.ui.texto.value : '';
  const borradorAdj = Array.isArray(x.adjuntos) ? [...x.adjuntos] : [];
  x.adjuntos = [];
  const etiquetaModo = q.modo_ejecucion === 'efimero' ? ' · subagente efímero sin historial' : '';
  x.ui.texto.value = `[Consulta de «${q.de}» en el flujo${etiquetaModo}]\n\n${q.mensaje}`;
  try {
    await enviar(x);
  } finally {
    if (x.ui?.texto) {
      x.ui.texto.value = borradorTexto;
      x.adjuntos = borradorAdj;
      if (typeof pintarAdjuntos === 'function') pintarAdjuntos(x);
      x.ui.texto.dispatchEvent(new Event('input'));
    }
  }
  if (!ocupado(x) && !x.pausaCuota && x.consultaActiva === q) {
    responderConsulta(x, '[Error] No fue posible iniciar el turno del rol consultado.');
  }
}

function responderConsulta(x, texto) {
  const q = x.consultaActiva;
  if (q) {
    x.consultaActiva = null;
    if (Array.isArray(x.consultas)) {
      const idx = x.consultas.indexOf(q);
      if (idx >= 0) x.consultas.splice(idx, 1);
      else if (x.consultas[0]?.id === q.id) x.consultas.shift();
    }
    if (typeof q.resolver === 'function') {
      q.resolver(texto || '(sin respuesta)');
    } else {
      invoke('consulta_responder', { id: q.id, texto: texto || '(sin respuesta)' });
    }
    registrarConsultaFlujo({ ...q, respuesta: texto });
  }

  if (x?.efimero) {
    const sid = x.sessionId;
    const arch = x.archivo;
    const prov = x.proveedor;
    if (sid && typeof registrarSesionFlujoOculta === 'function') registrarSesionFlujoOculta(sid);
    x.cerradas.add(x.gen);
    if (typeof cerrarTerminalesDeHilo === 'function') cerrarTerminalesDeHilo(hiloIdDeMotor(x));
    invoke('hilo_cerrar', { hilo: hiloIdDeMotor(x), conservarTerminales: false }).catch(() => {}).finally(() => {
      if (arch || sid) {
        invoke('a_papelera', { archivo: arch || `id:${sid}`, id: sid || '', proveedor: prov }).catch(() => {});
      }
    });
    setTimeout(() => {
      desmontarHiloCerrado(x);
      if (E.vista.tipo === 'flujos' && typeof refrescarVistaFlujoViva === 'function') refrescarVistaFlujoViva();
    }, 1200);
    return;
  }
  if (x?.consultas?.length) setTimeout(() => entregarConsulta(x), 100);
}
