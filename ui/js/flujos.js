/* Lienzo de flujos con varios agentes. */

const ROLES = {
  orquestador: { icono: IC.rolOrquestador, color: 'var(--acento)', nombre: 'Orquestador', prompt: 'Coordinas el trabajo. Divide la tarea, delega con la herramienta consultar a los demás roles (eligiendo modo_ejecucion "main" o "efimero" según convenga), integra sus respuestas y verifica antes de dar algo por terminado.' },
  juez: { icono: IC.rolJuez, color: 'var(--mal)', nombre: 'Juez', prompt: 'Revisas de forma adversarial lo que te envían: busca errores, riesgos, supuestos sin verificar y huecos. Responde con hallazgos concretos, su evidencia y un veredicto claro.' },
  datos: { icono: IC.rolDatos, color: 'color-mix(in srgb, var(--acento) 55%, var(--bien))', nombre: 'Contexto de datos', prompt: 'Eres la fuente de verdad sobre datos, esquemas y bóvedas locales. Responde con evidencia verificada de sólo lectura. No modificas datos sin instrucción explícita.' },
  plataforma: { icono: IC.rolPlataforma, color: 'color-mix(in srgb, var(--acento) 55%, var(--mal))', nombre: 'Acceso a la plataforma', prompt: 'Tienes acceso a la plataforma, CLIs e infraestructura del equipo. Ejecutas diagnósticos y operaciones con cuidado, explicas el impacto y reportas el resultado.' },
  investigador: { icono: IC.rolInvestigador, color: 'var(--bien)', nombre: 'Investigador', prompt: 'Investigas a fondo en el código y la documentación de tu proyecto y respondes con hallazgos citados (archivo:línea o URL).' },
  implementador: { icono: IC.rolImplementador, color: 'var(--aviso)', nombre: 'Implementador', prompt: 'Implementas los cambios que te piden, con pruebas, y respondes con un resumen del diff y cómo se verificó.' },
  personalizado: { icono: IC.rolPersonalizado, color: 'var(--tenue)', nombre: 'Personalizado', prompt: '' },
};

const COLOR_RAMA_CASO = 'color-mix(in srgb, var(--acento) 60%, var(--mal))';

const FL = {
  sel: null,
  nodoSel: null,
  visorNodoId: null,
  intervenirNodo: new Set(),
  disposicionVisor: 'split',
  verLista: false,
  directorioCompacto: false,
  filtroAgentes: '',
  soloAgentesActivos: false,
  consultas: [],
  zoom: {},
  ctor: { activo: false, flujoId: null, paso: '', indice: 0, total: 0, pausado: false, lanzarYa: false, listo: false, _esperando: [], _tAutoCerrar: 0 },
};

const copiasRestauracion = new WeakMap();
const intentosRestauracion = new Map();

function abrirIntento(f) {
  const it = { provisionales: new Set() };
  intentosRestauracion.set(f.id, it);
  return it;
}

function intentoVigente(f, it) {
  return !!it && intentosRestauracion.get(f.id) === it && flujoDe(f.id) === f;
}

function descartarProvisional(x) {
  if (E.hilos.get(x.id) !== x || x.flujo) return;

  x.ui?.raiz?.remove();
  clearTimeout(x._tBorrador);
  x._roScroll?.disconnect?.();
  cancelAnimationFrame(x.raf);
  E.hilos.delete(x.id);
  const reserva = DAEMON_UI.porAplicar.get(x.id);
  if (reserva) {
    DAEMON_UI.porAplicar.delete(x.id);
    DAEMON_UI.reservas.push(reserva);
  }
  if (typeof programarSyncNucleo === 'function') programarSyncNucleo();
}

function invalidarIntento(fId) {
  const it = intentosRestauracion.get(fId);
  intentosRestauracion.delete(fId);
  if (it) {
    for (const x of it.provisionales) descartarProvisional(x);
    it.provisionales.clear();
  }
  for (const n of flujoDe(fId)?.nodos || []) copiasRestauracion.delete(n);
}

const PLANTILLAS_FLUJO = {
  basico: {
    etiqueta: 'Coordinador y revisor',
    desc: 'Un agente coordina el trabajo y otro lo revisa con ojo crítico.',
    icono: IC.rolOrquestador,
    nodos: (prov) => [
      { tipo: 'orquestador', proveedor: prov },
      { tipo: 'juez', proveedor: prov },
    ],
  },
  adversarial: {
    etiqueta: 'Implementador aislado y revisor',
    desc: 'Un agente programa en su propia copia del repositorio y otro audita sus cambios.',
    icono: IC.rama,
    nodos: (prov) => [
      { tipo: 'orquestador', proveedor: prov },
      { tipo: 'implementador', rol: 'implementador', nombre: 'Implementador', worktree: true, proveedor: prov },
      { tipo: 'juez', rol: 'juez-qa', nombre: 'Juez Adversarial', proveedor: prov },
    ],
  },
  torneo: {
    etiqueta: 'Dos propuestas en paralelo',
    desc: 'Dos agentes resuelven lo mismo por separado y un tercero elige la mejor.',
    icono: IC.dividir,
    nodos: (prov) => [
      { tipo: 'orquestador', proveedor: prov },
      { tipo: 'implementador', rol: 'impl-a', nombre: 'Implementador A', worktree: true, proveedor: prov },
      { tipo: 'implementador', rol: 'impl-b', nombre: 'Implementador B', worktree: true, proveedor: prov },
      { tipo: 'juez', rol: 'juez', nombre: 'Juez Comparador', proveedor: prov },
    ],
  },
  escuadron: {
    etiqueta: 'Equipo de especialistas',
    desc: 'Un coordinador reparte el trabajo entre especialistas y un revisor lo integra.',
    icono: IC.rejilla,
    nodos: (prov) => [
      { tipo: 'orquestador', proveedor: prov },
      { tipo: 'investigador', rol: 'especialista-1', nombre: 'Especialista A', proveedor: prov },
      { tipo: 'datos', rol: 'especialista-2', nombre: 'Especialista B', proveedor: prov },
      { tipo: 'juez', rol: 'juez', nombre: 'Juez Integrador', proveedor: prov },
    ],
  },
  pipeline_webhook: {
    etiqueta: 'Automatización con entrada web',
    desc: 'Recibe una petición, decide si procede, la analiza un agente y devuelve la respuesta.',
    icono: IC.webhook,
    nodos: (prov) => [
      { tipo: 'input_webhook', rol: 'entrada', nombre: 'Input / Webhook', x: 60, y: 180 },
      { tipo: 'condicion_if', rol: 'validar', nombre: 'Validar entrada', x: 360, y: 180 },
      {
        tipo: 'orquestador',
        rol: 'analista',
        nombre: 'Agente Analista',
        proveedor: prov,
        ejecucionDef: 'efimero',
        prompt: 'Analiza la solicitud recibida en {{ $input.body }} y responde con un diagnóstico conciso y accionable.',
        x: 680,
        y: 120,
      },
      { tipo: 'output_respuesta', rol: 'salida', nombre: 'Output HTTP', x: 1000, y: 180 },
    ],
    conexiones: (nodos) => [
      { de: nodos[0]?.id, puerto: 'out', a: nodos[1]?.id },
      { de: nodos[1]?.id, puerto: 'true', a: nodos[2]?.id },
      { de: nodos[2]?.id, puerto: 'out', a: nodos[3]?.id },
      { de: nodos[1]?.id, puerto: 'false', a: nodos[3]?.id },
    ],
  },
};

const flujos = () => pref('flujos', []);
const flujoDe = (id) => flujos().find((f) => f.id === id);
const esFlujoSinPreguntar = (f) => !!(f && (f.sinPreguntar === true || (f.sinPreguntar !== false && autonomiaTotal())));

const nodoSinTechoBypass = (f, rol) => !!(f?.nodos || []).some((o) => o.rol === rol && o._techoBypass === false);

function modoEfectivoNodoFlujo(f, n) {
  if (n?.modo === 'plan') return 'plan';
  if (n?._techoBypass === false) return (n.modo && n.modo !== MODO_SIN_PREGUNTAR) ? n.modo : 'default';
  if (f?.sinPreguntar === false) return (n?.modo && n.modo !== MODO_SIN_PREGUNTAR) ? n.modo : (autonomiaTotal() ? 'acceptEdits' : modoGlobalPreferido());
  if (esFlujoSinPreguntar(f)) return MODO_SIN_PREGUNTAR;
  return n?.modo || modoGlobalPreferido();
}

async function alternarSinPreguntarFlujo(f, forzarValor, { porPersona = false } = {}) {
  if (!f) return false;
  const activar = forzarValor !== undefined ? !!forzarValor : !esFlujoSinPreguntar(f);
  f.sinPreguntar = activar;
  const modoBaseOff = autonomiaTotal() ? 'acceptEdits' : modoGlobalPreferido();
  for (const n of f.nodos || []) {
    if (typeof esNodoDeterminista === 'function' && esNodoDeterminista(n)) continue;
    if (activar) {
      delete n._techoBypass;
      if (!(n.modo === 'plan' && n._editadoUsuario?.modo)) n.modo = MODO_SIN_PREGUNTAR;
    } else if (n.modo === MODO_SIN_PREGUNTAR) {
      n.modo = modoBaseOff;
    }
  }
  guardarFlujo(f);
  for (const x of E.hilos.values()) {
    if (x.flujo?.flujo !== f.id) continue;
    if (x.esSalaHost || x.esSalaInvitado || x._forzarSinBypassHttp || x.consultaActiva?.forzarModoPlan) continue;
    const n = (f.nodos || []).find((o) => o.rol === x.flujo?.rol);
    if (activar && n?.modo === 'plan' && n?._editadoUsuario?.modo) continue;
    const nuevoModo = activar ? MODO_SIN_PREGUNTAR : (x.modo === MODO_SIN_PREGUNTAR ? modoBaseOff : x.modo);
    x.modo = nuevoModo;
    if (porPersona) fijarTechoEnNucleo(x);
    if (x.ui?.modo) x.ui.modo.value = nuevoModo;
    if (x.estado !== 'inactivo') Promise.resolve(aplicarConfigEnVivo(x, { modo: nuevoModo })).catch(() => {});
    if (activar && x.permisos?.size && typeof decidir === 'function') {
      const abiertos = x.mensajes.filter((m) => m.rol === 'permiso' && !m.resuelto && x.permisos.has(m.requestId)
        && !soloLaPersona(m) && (porPersona || m.daemonGen == null));
      for (const m of abiertos) {
        Promise.resolve(decidir(x, m, { permitir: true, entrada: m.entrada || {} }, 'Autoaprobado · Sin preguntar')).catch(() => {});
      }
    }
    pintarEstado(x);
  }
  if (E.vista?.tipo === 'flujos' && FL.sel === f.id) pintarFlujos(f.id);
  pintarTiras();
  pintarLateral();
  return activar;
}

function degradarModosHeredadosDeFlujos() {
  const lista = flujos() || [];
  let mutado = false;
  let degradados = 0;
  for (const f of lista) {
    for (const n of f.nodos || []) {
      if (n.hilo !== undefined || n._hiloOrigen !== undefined) {
        delete n.hilo;
        delete n._hiloOrigen;
        mutado = true;
      }
      if (!autonomiaTotal() && f.sinPreguntar !== true && n.modo === MODO_SIN_PREGUNTAR) {
        n.modo = 'default';
        degradados++;
        mutado = true;
      }
    }
  }
  if (mutado) fijarPref('flujos', lista);
  return autonomiaTotal() ? 0 : degradados;
}
function guardarFlujo(f) {
  const l = flujos().filter((x) => x.id !== f.id);
  fijarPref('flujos', [...l, f].sort((a, b) => a.creado - b.creado));
}
const slug = (s) => String(s || 'rol').toLowerCase().normalize('NFD').replace(/[̀-ͯ]/g, '').replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '') || 'rol';
const nuevoId = () => Math.random().toString(36).slice(2, 10);

function slugDeFlujo(f) {
  if (!f) return 'flujo';
  const raw = String(f.slug || '').trim().replace(/^@+/, '');
  const base = slug(raw || f.nombre || f.id).slice(0, 38).replace(/-+$/g, '') || slug(f.id);
  const colision = flujos().some((o) => o.id !== f.id && !o.slug && slug(o.nombre || o.id).slice(0, 38) === base && o.creado < f.creado);
  return colision && !raw ? `${base}-${String(f.id).slice(0, 4)}` : base;
}

const esFlujoReutilizable = (f) => !!(f && f.reutilizable !== false);

function flujosReutilizables(filtro = '', soloReutilizables = true) {
  const q = String(filtro || '').trim().toLowerCase().replace(/^@+/, '');
  return flujos().filter((f) => {
    if (soloReutilizables && !esFlujoReutilizable(f)) return false;
    if (!q) return true;
    const sl = slugDeFlujo(f);
    const bolsa = `${sl} ${f.nombre || ''} ${f.descripcion || ''} ${f.cwd || ''}`.toLowerCase();
    return bolsa.includes(q);
  });
}

function buscarFlujoExperto(refRaw) {
  const ref = String(refRaw || '').trim().replace(/^@+/, '').replace(/^flujo:/i, '');
  if (!ref) return null;
  const low = ref.toLowerCase();
  const todos = flujos();
  return todos.find((f) => f.id === ref)
    || todos.find((f) => slugDeFlujo(f) === low)
    || todos.find((f) => String(f.nombre || '').trim().toLowerCase() === low)
    || todos.find((f) => esFlujoReutilizable(f) && (`${slugDeFlujo(f)} ${f.nombre || ''} ${nombreCarpeta(f.cwd || '')}`).toLowerCase().includes(low))
    || null;
}

function nodoNuevo(tipo, x, y, extra = {}) {
  const r = ROLES[tipo] || ROLES.personalizado;
  return {
    id: nuevoId(),
    tipo,
    rol: slug(r.nombre),
    nombre: r.nombre,
    prompt: r.prompt,
    proveedor: pref('proveedor', 'gemini'),
    modelo: '',
    esfuerzo: '',
    modo: modoGlobalPreferido(),
    ejecucionDef: 'main',
    worktree: tipo === 'implementador',
    x,
    y,
    chat: null,
    ...extra,
  };
}

function crearFlujo(base = {}) {
  const f = {
    id: nuevoId(),
    nombre: base.nombre || 'Flujo nuevo',
    slug: base.slug ? slug(base.slug).slice(0, 38) : '',
    descripcion: String(base.descripcion || '').trim(),
    reutilizable: base.reutilizable !== false,
    ...(base.sinPreguntar !== undefined ? { sinPreguntar: !!base.sinPreguntar } : {}),
    modoDespertar: base.modoDespertar === 'persistente' ? 'persistente' : 'efimero',
    cwd: base.cwd || X.sel || E.home,
    creado: Date.now(),
    nodos: base.nodos || [nodoNuevo('orquestador', 80, 200), nodoNuevo('juez', 420, 140)],
  };
  if (f.sinPreguntar === true) {
    for (const n of f.nodos) {
      if (!(typeof esNodoDeterminista === 'function' && esNodoDeterminista(n)) && n.modo !== 'plan') n.modo = MODO_SIN_PREGUNTAR;
    }
  }
  guardarFlujo(f);
  marcarFlujoAbierto(f.id, true);
  return f;
}

function idsFlujosAbiertos() {
  return new Set(pref('flujosAbiertos', []));
}
function marcarFlujoAbierto(id, abierto = true) {
  if (!id) return;
  const s = idsFlujosAbiertos();
  if (abierto) s.add(id); else s.delete(id);
  fijarPref('flujosAbiertos', [...s]);
}
function idsFlujosMinimizados() {
  return new Set(pref('flujosMinimizados', []));
}
function marcarFlujoMinimizado(id, minimizado = true) {
  if (!id) return;
  const s = idsFlujosMinimizados();
  if (minimizado) s.add(id); else s.delete(id);
  fijarPref('flujosMinimizados', [...s]);
}
function flujosParaTiras() {
  const abiertos = idsFlujosAbiertos();
  const mins = idsFlujosMinimizados();

  return flujos().filter((f) => abiertos.has(f.id) && !mins.has(f.id));
}

function metricasFlujo(f) {
  const total = f?.nodos?.length || 0;
  const epVivo = !!(f && typeof FL_V2 !== 'undefined' && FL_V2.estados?.[f.id]?.activo);
  let corriendo = 0, pausaCuota = 0, esperaPermiso = 0, activos = 0, efimeros = 0, efTotal = 0, proximaCuotaMs = 0;
  for (const n of f?.nodos || []) {
    const x = hiloDeNodo(f, n);
    const efs = hilosEfimerosDeNodo(f, n);
    efTotal += efs.length;
    const efCorriendo = efs.filter((e) => ocupado(e)).length;
    efimeros += efCorriendo;
    let permNodo = !!(x && x.permisos?.size);
    let pausaNodo = !!(x && x.pausaCuota);
    if (x?.pausaCuota && (!proximaCuotaMs || x.pausaCuota.hasta < proximaCuotaMs)) {
      proximaCuotaMs = x.pausaCuota.hasta;
    }
    for (const ef of efs) {
      if (ef.permisos?.size) permNodo = true;
      if (ef.pausaCuota) {
        pausaNodo = true;
        if (!proximaCuotaMs || ef.pausaCuota.hasta < proximaCuotaMs) proximaCuotaMs = ef.pausaCuota.hasta;
      }
    }
    if (permNodo) esperaPermiso++;
    if (pausaNodo) pausaCuota++;
    if (x) {
      activos++;
      if (ocupado(x) || efCorriendo > 0) corriendo++;
    } else if (efCorriendo > 0) {
      corriendo++;
    }
  }
  const vivo = activos > 0 || efTotal > 0 || epVivo;
  const luz = esperaPermiso || pausaCuota ? 'espera' : corriendo > 0 ? 'trabajando' : vivo ? 'activo' : '';
  return { total, corriendo, efimeros, pausaCuota, proximaCuotaMs, esperaPermiso, vivo, epVivo, luz };
}

function filaFlujoLateral(f, conProyecto = false) {
  const st = metricasFlujo(f);
  const pendiente = f.nodos?.some((n) => estadoCopiaRestaurada(n)?.diagnostico);
  const sel = E.vista.tipo === 'flujos' && FL.sel === f.id ? ' activo' : '';
  const epActivo = !!(typeof FL_V2 !== 'undefined' && FL_V2.estados?.[f.id]?.activo);
  const esMin = idsFlujosMinimizados().has(f.id);
  const estadoTri = pendiente || st.esperaPermiso || st.pausaCuota
    ? 'espera'
    : st.corriendo > 0
      ? 'trabajando'
      : (st.vivo || epActivo)
        ? 'activo'
        : 'apagada';
  const cuentaHtml = pendiente ? IC.alerta : st.pausaCuota > 0
    ? IC.reloj
    : esc(st.corriendo > 0
      ? `${st.corriendo}/${st.total}`
      : `${st.total}`);
  const pillMin = esMin && (st.vivo || epActivo)
    ? `<span class="pill-min-activo${st.corriendo > 0 ? ' trabajando' : ''}" title="Flujo minimizado corriendo en segundo plano · clic para restaurar pestaña">${IC.minimizar}<span>activo</span></span>`
    : '';
  return `<div class="item flujo-item${sel}" data-abrir-flujo-lat="${esc(f.id)}" data-flujo-lat="${esc(f.id)}" title="Flujo · ${esc(f.nombre)} (${st.corriendo > 0 ? `${st.corriendo} de ${st.total} nodos corriendo` : `${st.total} nodos`}${esMin ? ' · minimizado en segundo plano' : ''})">
    <span class="tri-flujo ${estadoTri}" aria-hidden="true">${IC.play}</span>
    <span class="nombre">${esc(f.nombre)}</span>
    ${pillMin}
    <span class="fl-nodos-tag${st.corriendo > 0 ? ' vivo' : ''}" title="${pendiente ? 'Hay copias de roles por revisar' : `${st.total} nodos en el flujo`}"${pendiente ? ' aria-label="Hay copias de roles por revisar"' : ''}>${cuentaHtml}</span>
    ${conProyecto ? `<span class="mini-proy" style="--p:${colorProyecto(f.cwd)}">${esc(nombreCarpeta(proyectoDe(f.cwd)))}</span>` : `<span class="n">${hace(f.modificado || f.creado || Date.now())}</span>`}
  </div>`;
}

async function renombrarFlujoDialogo(f) {
  if (!f) return;
  const r = await dialogo({
    titulo: 'Renombrar flujo',
    entrada: f.nombre,
    botones: [{ texto: 'Cancelar', valor: null }, { texto: 'Guardar', valor: 1, clase: 'primario' }],
  });
  if (r.boton && r.texto.trim()) {
    f.nombre = r.texto.trim();
    f.renombradoMs = Math.max(Date.now(), (f.renombradoMs || 0) + 1);
    f.modificado = f.renombradoMs;
    guardarFlujo(f);
    if (E.vista.tipo === 'flujos') pintarFlujos(FL.sel);
    pintarTiras();
    pintarLateral();
  }
}

async function eliminarFlujoConfirmado(f) {
  if (!f) return;
  const st = metricasFlujo(f);
  const nAgentes = (f.nodos || []).filter((n) => !(typeof esNodoDeterminista === 'function' && esNodoDeterminista(n))).length;
  const nWorktrees = (f.nodos || []).filter((n) => n?._wtCwd).length;
  const avisoVivo = st.corriendo > 0 ? ` Ahora mismo tiene ${st.corriendo} agente${st.corriendo === 1 ? '' : 's'} trabajando; se detendrá${st.corriendo === 1 ? '' : 'n'} sin terminar.` : '';
  const pierde = [
    'su diseño y sus conexiones',
    `las sesiones y conversaciones de sus ${nAgentes} agente${nAgentes === 1 ? '' : 's'}`,
    'el historial de ejecuciones',
    'la clave secreta de su dirección web, guardada en el Llavero',
    nWorktrees
      ? `${nWorktrees === 1 ? 'su worktree aislado' : `sus ${nWorktrees} worktrees aislados`}, con los cambios que no hayas integrado`
      : 'los worktrees aislados que haya creado',
  ];
  const r = await dialogo({
    titulo: `¿Eliminar «${f.nombre}»?`,
    texto: `Se pierden de forma permanente ${pierde.slice(0, -1).join(', ')} y ${pierde[pierde.length - 1]}. No se puede deshacer.${avisoVivo}`,
    botones: [{ texto: 'Cancelar', valor: null }, { texto: 'Eliminar flujo', valor: 1, clase: 'peligro' }],
  });
  if (!r.boton) return false;
  const conRespaldos = E.respaldosRolLocales === true || DAEMON_UI.entregaDurable === true;
  if (conRespaldos) {
    try {
      await invoke('flujo_v2_detener', { flujoId: f.id, borrarSecreto: true, retirarRespaldos: true });
    } catch {
      tostada('No se completó el retiro de los respaldos. Se conservó el flujo. Revisa la papelera antes de reintentar.', 6000);
      return false;
    }
  }
  desmontarChatDeVisorFlujo();
  if (!conRespaldos) invoke('flujo_v2_detener', { flujoId: f.id, borrarSecreto: true }).catch(() => {});
  invoke('flujo_v2_limpiar_logs', { flujoId: f.id }).catch(() => {});
  if (typeof FL_V2 !== 'undefined') {
    delete FL_V2.estados[f.id];
    delete FL_V2.logs[f.id];
    delete FL_V2.logAbierto[f.id];
    delete FL_V2.borradorPrueba[f.id];
    delete FL_V2.probando[f.id];
    delete FL_V2.publicando[f.id];
  }
  for (const x of [...E.hilos.values()]) {
    if (x.flujo?.flujo === f.id) {
      if (typeof liberarRecursosHilo === 'function') liberarRecursosHilo(x);
      x.cerradas.add(x.gen);
      invoke('hilo_cerrar', { hilo: hiloIdDeMotor(x), conservarTerminales: false }).catch(() => {});
      if (typeof cerrarTerminalesDeHilo === 'function') cerrarTerminalesDeHilo(hiloIdDeMotor(x));
      desmontarHiloCerrado(x);
    }
  }
  for (const n of f.nodos || []) {
    if (n?._wtCwd) {
      invoke('worktree_eliminar', { cwd: n._wtCwd, forzar: false }).catch(() => {});
    }
  }
  marcarFlujoAbierto(f.id, false);
  marcarFlujoMinimizado(f.id, false);
  const restantes = flujos().filter((x) => x.id !== f.id);
  fijarPref('flujos', restantes);
  if (FL.sel === f.id) FL.sel = restantes[0]?.id || null;
  if (E.vista.tipo === 'flujos') {
    if (restantes.length && FL.sel) pintarFlujos(FL.sel);
    else if (visibles().length) irA('hilos');
    else pintarFlujos(null);
  }
  pintarTiras();
  pintarLateral();
  tostada(`Flujo «${f.nombre}» eliminado`, 2600);
  return true;
}

function itemsMenuFlujo(f, { enBarra = false } = {}) {
  const st = metricasFlujo(f);
  const esMin = idsFlujosMinimizados().has(f.id);
  const irAModo = (modo) => { FL.modos = { ...(FL.modos || {}), [f.id]: modo }; abrirVisorFlujo(f.id); };
  return [
    !enBarra && { texto: esMin ? 'Restaurar la pestaña' : 'Abrir', icono: 'flujo', accion: () => abrirVisorFlujo(f.id) },
    !enBarra && { texto: 'Editar el diseño', icono: 'lapiz', accion: () => irAModo('diseno') },
    !enBarra && { texto: 'Publicar y probar…', icono: 'webhook', accion: () => irAModo('endpoint') },
    !enBarra && !st.vivo && { texto: 'Iniciar flujo', icono: 'play', accion: () => iniciarFlujo(f, { enfocar: true }) },
    !enBarra && st.corriendo > 0 && { texto: 'Pausar turnos en curso', icono: 'pausa', accion: () => pausarTurnosFlujo(f) },
    !enBarra && st.vivo && { texto: 'Detener flujo completo', icono: 'parar', accion: () => detenerFlujoCompleto(f) },
    !enBarra && '-',
    enBarra && { texto: 'Carpeta de trabajo…', icono: 'carpeta', sub: nombreCarpeta(f.cwd), accion: () => elegirCarpetaFlujo(f) },
    enBarra && { texto: 'Usar desde otros chats…', icono: 'enlace', sub: `@${slugDeFlujo(f)}`, activo: esFlujoReutilizable(f), accion: () => configurarReutilizacionFlujo(f) },
    enBarra && { texto: 'Corridas anteriores…', icono: 'reloj', accion: () => typeof abrirCorridas === 'function' && abrirCorridas(f.id) },
    { texto: 'Relevo de orquestador…', icono: 'relevo', accion: () => typeof abrirTraspasoFlujo === 'function' && abrirTraspasoFlujo(f.id) },
    { texto: 'Recursos y alertas…', icono: 'uso', accion: () => typeof abrirRecursosFlujo === 'function' && abrirRecursosFlujo(f.id) },
    !esMin && { texto: 'Minimizar al árbol de proyectos', icono: 'minimizar', atajo: '⌥⌘M', accion: () => minimizarTabFlujo(f.id) },
    enBarra && '-',
    { texto: 'Cambiar el nombre…', icono: 'lapiz', accion: () => renombrarFlujoDialogo(f) },
    { texto: 'Mostrar carpeta en Finder', icono: 'finder', accion: () => llamar('revelar', { ruta: f.cwd }) },
    '-',
    { texto: 'Eliminar flujo…', icono: 'basura', accion: () => eliminarFlujoConfirmado(f) },
  ].filter(Boolean);
}

function abrirMenuFlujo(f, x, y, { enBarra = false, ancla = null } = {}) {
  if (!f) return;
  const z = typeof zoomActual === 'function' ? zoomActual() : 1;
  abrirMenu(x / z, y / z, itemsMenuFlujo(f, { enBarra }));
  marcarAnclaMenuFlujos(ancla);
}

function marcarAnclaMenuFlujos(ancla) {
  if (!ancla) return;
  const m = $('#menu');
  ancla.dataset.menu = '';
  const soltar = () => {
    if (!m.classList.contains('oculto')) return;
    obs.disconnect();
    delete ancla.dataset.menu;
    if (ancla.isConnected && (document.activeElement === document.body || m.contains(document.activeElement))) ancla.focus?.({ preventScroll: true });
  };
  const obs = new MutationObserver(soltar);
  obs.observe(m, { attributes: true, attributeFilter: ['class'] });
}

function menuFlujoLateral(ev, f) {
  if (!f) return;
  ev.preventDefault();
  abrirMenuFlujo(f, ev.clientX, ev.clientY);
}

function pausarTurnosFlujo(f) {
  for (const x of E.hilos.values()) {
    if (x.flujo?.flujo === f.id && ocupado(x)) interrumpir(x);
  }
  tostada('Turnos del flujo en pausa');
}

async function elegirCarpetaFlujo(f) {
  const p = await llamar('elegir_carpeta');
  if (p) { f.cwd = p; guardarFlujo(f); pintarFlujos(); }
}

function configurarReutilizacionFlujo(f) {
  const objetivo = orquestadorDe(f) || f.nodos.find((o) => o.tipo === 'input_webhook') || f.nodos[0];
  if (!objetivo) return;
  if (typeof FC_ESTADO !== 'undefined') FC_ESTADO.modoInspector = 'avanzado';
  FL.modos = { ...(FL.modos || {}), [f.id]: 'diseno' };
  FL.nodoSel = objetivo.id;
  pintarFlujos(f.id);
  setTimeout(() => $('#vista-flujos [data-fl-campo="descripcion"], #vista-flujos [data-fl-campo="slug"]')?.focus(), 40);
}

async function quitarNodoConfirmado(f, n, ancla = document.activeElement) {
  if (!f || !n) return false;
  if (f.nodos.length <= 1) { tostada('Un flujo necesita al menos un paso'); return false; }
  const esDet = typeof esNodoDeterminista === 'function' && esNodoDeterminista(n);
  const x = hiloDeNodo(f, n);
  const nConn = (Array.isArray(f.conexiones) ? f.conexiones : []).filter((c) => c.de === n.id || c.a === n.id).length;
  const partes = [esDet
    ? 'Se pierde la configuración de este paso.'
    : (x || n.sesionInterna
      ? 'Se cierra su chat y se pierde la conversación de este agente.'
      : 'Se pierden las instrucciones y los ajustes de este agente.')];
  if (n._wtCwd) partes.push(`También se elimina su worktree aislado (${corta(n._wtCwd)}), con los cambios que no hayas integrado.`);
  if (nConn) partes.push(`Se ${nConn === 1 ? 'borra su conexión' : `borran sus ${nConn} conexiones`} con otros pasos.`);
  if (x && ocupado(x)) partes.push('Está trabajando ahora mismo: se detendrá sin terminar.');
  const claveAncla = claveFocoFlujos(ancla);
  const confirmacion = dialogo({
    titulo: `¿Quitar «${n.nombre}» del flujo?`,
    texto: `${partes.join(' ')} No se puede deshacer.`,
    respetarBotones: true,
    botones: [{ texto: 'Quitar paso', valor: 1, clase: 'peligro' }, { texto: 'Cancelar', valor: null }],
  });
  $('#d-botones button:last-child')?.focus();
  const r = await confirmacion;
  if (!r.boton) {
    if (E.vista.tipo === 'flujos' && FL.sel === f.id) {
      const volver = ancla?.isConnected ? ancla : (claveAncla && $('#vista-flujos').querySelector(claveAncla));
      volver?.focus?.({ preventScroll: true });
    }
    return false;
  }
  if (!f.nodos.includes(n)) return false;
  if (x && esHiloInternoDeFlujo(x)) {
    if (typeof liberarRecursosHilo === 'function') liberarRecursosHilo(x);
    x.cerradas.add(x.gen);
    invoke('hilo_cerrar', { hilo: hiloIdDeMotor(x), conservarTerminales: false }).catch(() => {});
    if (typeof cerrarTerminalesDeHilo === 'function') cerrarTerminalesDeHilo(hiloIdDeMotor(x));
    desmontarHiloCerrado(x);
  }
  if (n._wtCwd) {
    invoke('worktree_eliminar', { cwd: n._wtCwd, forzar: false }).catch(() => {});
  }
  f.nodos = f.nodos.filter((o) => o.id !== n.id);
  if (Array.isArray(f.conexiones)) {
    f.conexiones = f.conexiones.filter((c) => c.de !== n.id && c.a !== n.id);
  }
  if (FL.nodoSel === n.id) FL.nodoSel = null;
  if (FL.visorNodoId === n.id) FL.visorNodoId = orquestadorDe(f)?.id || null;
  guardarFlujo(f);
  pintarFlujos();
  tostada(`Paso «${n.nombre}» quitado`, 2200);
  return true;
}

function abrirMenuNodoFlujo(f, n, x, y, ancla = null) {
  if (!f || !n) return;
  const z = typeof zoomActual === 'function' ? zoomActual() : 1;
  const esDet = typeof esNodoDeterminista === 'function' && esNodoDeterminista(n);
  const hilo = esDet ? null : hiloDeNodo(f, n);
  const modo = modoFlujo(f);
  const enDiseno = modo === 'diseno';
  const editar = () => {
    FL.modos = { ...(FL.modos || {}), [f.id]: 'diseno' };
    FL.nodoSel = n.id;
    pintarFlujos(f.id);
    $('.flujo-editor [data-fc-modo][aria-selected="true"]')?.focus({ preventScroll: true });
  };
  const verChat = () => {
    FL.visorNodoId = n.id;
    FL.modos = { ...(FL.modos || {}), [f.id]: 'monitor' };
    if (FL.disposicionVisor === 'mapa') FL.disposicionVisor = 'split';
    pintarFlujos(f.id);
    ($('#vista-flujos [data-fl="desbloquear-nodo"]') || hilo.ui?.texto)?.focus({ preventScroll: true });
  };
  abrirMenu(x / z, y / z, [
    { seccion: n.nombre },
    { texto: enDiseno ? 'Editar paso' : 'Editar en Diseño', icono: 'lapiz', accion: editar },
    hilo && { texto: 'Ver su chat', icono: 'chat', accion: verChat },
    hilo && ocupado(hilo) && { texto: 'Detener su turno', icono: 'parar', accion: () => interrumpir(hilo) },
    !esDet && { texto: 'Elegir su carpeta…', icono: 'carpeta', sub: nombreCarpeta(n.cwd || f.cwd), accion: () => elegirCarpetaNodoFlujo(f, n) },
    !esDet && { texto: 'Mostrar carpeta en Finder', icono: 'finder', accion: () => llamar('revelar', { ruta: n._wtCwd || n.cwd || f.cwd }) },
    f.nodos.length > 1 && '-',
    f.nodos.length > 1 && { texto: 'Quitar paso…', icono: 'basura', accion: () => quitarNodoConfirmado(f, n, ancla) },
  ].filter(Boolean).map(item => {
    if (!item.accion) return item;
    return { ...item, accion: () => {
      if (E.vista.tipo === 'flujos' && FL.sel === f.id && flujoDe(f.id) === f
          && modoFlujo(f) === modo && f.nodos.includes(n) && (!ancla || ancla.isConnected)) item.accion();
    } };
  }));
  prepararMenuNodoFlujo(ancla, `Acciones de «${n.nombre}»`);
}

async function elegirCarpetaNodoFlujo(f, n) {
  const p = n && (await llamar('elegir_carpeta'));
  if (p) { n.cwd = p === f.cwd ? undefined : p; (n._editadoUsuario ||= {}).cwd = true; delete n._wtCwd; delete n._wtRama; guardarFlujo(f); pintarFlujos(); }
}

function avisarErrorFlujo(queFallo, e, reintentar = null) {
  const crudo = String(e?.message || e || '').replace(/^Error:\s*/i, '').trim();
  const legible = crudo && crudo.length <= 140 && /\s/.test(crudo) && !/[{}<>]|::|\bat\s|0x[0-9a-f]+/i.test(crudo);
  tostada(`${queFallo}.${legible ? ` ${crudo.replace(/\.$/, '')}.` : ''}`, 6500, reintentar ? { texto: 'Reintentar', fn: reintentar } : null);
}

function prepararMenuNodoFlujo(ancla, etiqueta, eleccion = false) {
  if (!ancla) return;
  const menu = $('#menu');
  const items = [...menu.querySelectorAll('.m-item')];
  const vista = $('#vista-flujos');
  const clave = claveFocoFlujos(ancla);
  const ambito = FL.sel;
  const recuperar = () => {
    if (ambito !== FL.sel || E.vista.tipo !== 'flujos') return;
    const boton = ancla.isConnected ? ancla : (clave && vista.querySelector(clave));
    boton?.focus?.({ preventScroll: true });
  };
  ancla.dataset.menu = '';
  ancla.setAttribute('aria-expanded', 'true');
  menu.setAttribute('aria-label', etiqueta);
  menu.querySelectorAll('.m-sec, .m-sep').forEach(el => el.setAttribute('role', 'presentation'));
  items.forEach(item => {
    item.tabIndex = -1;
    item.setAttribute('role', eleccion ? 'menuitemradio' : 'menuitem');
    if (eleccion) item.setAttribute('aria-checked', String(item.classList.contains('activo')));
  });

  const enfocar = item => {
    item?.focus({ preventScroll: true });
    item?.scrollIntoView({ block: 'nearest' });
  };
  menu.scrollTop = 0;
  enfocar(items.find(item => item.classList.contains('activo')) || items[0]);
  menu.onkeydown = e => {
    const idx = items.indexOf(document.activeElement);
    const destino = { Home: 0, End: items.length - 1, ArrowUp: (idx + items.length - 1) % items.length, ArrowDown: (idx + 1) % items.length }[e.key];
    if (destino !== undefined) {
      e.preventDefault();
      e.stopPropagation();
      enfocar(items[destino]);
    } else if (e.key === 'Escape' || e.key === 'Tab') {
      if (e.key === 'Escape') e.preventDefault();
      e.stopPropagation();
      recuperar();
      cerrarMenu();
    }
  };

  const observador = new MutationObserver(() => {
    const reemplazado = !menu.contains(items[0]);
    const cambioVista = vista.classList.contains('oculto') || E.vista.tipo !== 'flujos';
    const vigente = !cambioVista && ambito === FL.sel && ancla.isConnected;
    if (!reemplazado && vigente && !menu.classList.contains('oculto')) return;
    observador.disconnect();
    delete ancla.dataset.menu;
    ancla.setAttribute('aria-expanded', 'false');

    if (menu.getAttribute('aria-label') === etiqueta
        && (!reemplazado || !menu.querySelector('[role="menuitem"], [role="menuitemradio"]'))) {
      menu.removeAttribute('aria-label');
    }
    if (reemplazado) return;
    const foco = document.activeElement;
    const focoEnMenu = menu.contains(foco);
    cerrarMenu();
    if (cambioVista && focoEnMenu) {
      if (document.activeElement === foco) foco.blur();
      if (document.activeElement !== document.body) return;
      if (E.vista.tipo === 'hilos' && $('#vista-hilos').dataset.paneles === '1') {
        const redactor = hiloActual()?.ui?.texto;
        if (redactor?.closest('#vista-hilos .hilo-pane:not(.oculto)') && redactor.getClientRects().length && !redactor.disabled) {
          redactor.focus({ preventScroll: true });
        }
        return;
      }
      $(`#pie-lateral [data-ir="${CSS.escape(E.vista.tipo)}"]`)?.focus({ preventScroll: true });
    } else if (focoEnMenu || document.activeElement === document.body) {
      recuperar();
    }
  });
  observador.observe(menu, { attributes: true, attributeFilter: ['class'], childList: true });
  observador.observe(vista, { attributes: true, attributeFilter: ['class'], childList: true });
}

function selectorInspectorFlujoHtml(atributo, campo, valor, opciones, rotulo) {
  const actual = opciones.find(([v]) => v === (valor ?? ''));
  const texto = actual?.[1] ?? (opciones.length ? 'Elegir…' : 'No disponible');
  return `<button type="button" class="campo fl-selector" ${atributo}="${esc(campo)}" value="${esc(valor ?? '')}"
    data-fl-opciones="${esc(JSON.stringify(opciones))}" aria-label="${esc(rotulo)}: ${esc(texto)}"
    aria-haspopup="menu" aria-controls="menu" aria-expanded="false"${opciones.length ? '' : ' disabled'}>
    <span title="${esc(texto)}">${esc(texto)}</span>${IC.chevAbajo}
  </button>`;
}

function campoSelectorInspectorHtml(rotulo, atributo, campo, valor, opciones) {
  return campoRadiosFlujoHtml(rotulo, selectorInspectorFlujoHtml(atributo, campo, valor, opciones, rotulo));
}

function selectorProveedorInspectorHtml(n, rotulo) {
  return campoSelectorInspectorHtml(rotulo, 'data-nodo-campo', 'proveedor', n.proveedor,
    provDisponibles().map(k => [k, PROV[k].nombre]));
}

function abrirSelectorInspectorFlujo(ancla) {
  const opciones = JSON.parse(ancla.dataset.flOpciones);
  const { sel, nodoSel } = FL;
  const r = ancla.getBoundingClientRect();
  const z = zoomActual();
  abrirMenu(Math.max(8, r.left / z), Math.max(8, (r.bottom + 4) / z), opciones.map(([valor, texto]) => {
    const activo = valor === ancla.value;
    return {
      texto, activo, icono: activo ? 'check' : undefined,
      accion: () => {
        if (activo || !ancla.isConnected || E.vista.tipo !== 'flujos' || FL.sel !== sel || FL.nodoSel !== nodoSel) return;
        ancla.focus({ preventScroll: true });
        ancla.value = valor;
        ancla.dispatchEvent(new Event('change', { bubbles: true }));
      },
    };
  }));
  prepararMenuNodoFlujo(ancla, ancla.getAttribute('aria-label'), true);
  const menu = $('#menu');
  const alto = menu.offsetHeight;
  const arriba = r.bottom + 4 + alto > innerHeight - 8 && r.top > innerHeight - r.bottom;
  const y = arriba ? r.top - alto - 4 : r.bottom + 4;
  menu.style.top = `${Math.max(8, Math.min(y, innerHeight - alto - 8))}px`;
}

function cabeceraInspectorFlujoHtml(n, visual, subtitulo) {
  return `<div class="fe-cab">
    <span class="n-rol" style="--c:${visual.color}" aria-hidden="true">${visual.icono}</span>
    <div class="fe-tit"><b>${esc(n.nombre)}</b><small>${esc(subtitulo)}</small></div>
    <button type="button" class="icono" data-fl="cerrar-inspector" aria-label="Cerrar los ajustes del paso" title="Cerrar (Esc)">${IC.cerrar}</button>
  </div>${conmutadorModoInspectorHtml()}`;
}

function pieInspectorFlujoHtml(f, esDeterminista) {
  return `<div class="d-botones">
    ${f.nodos.length > 1 ? '<button type="button" class="boton fl-btn-quitar" data-fl="quitar-nodo">Quitar paso…</button>' : ''}
    <span class="espacio"></span>
    ${esDeterminista ? `<button type="button" class="boton" data-fl-modo="endpoint">${IC.play} Probar flujo</button>`
      : flujoVivo(f) ? '<button type="button" class="boton" data-fl="ver-nodo">Ver su chat</button>' : ''}
  </div>`;
}

function cerrarInspectorFlujo() {
  const id = FL.nodoSel;
  FL.nodoSel = null;
  pintarFlujos();
  if (id) $(`#vista-flujos [data-nodo="${CSS.escape(id)}"]`)?.focus({ preventScroll: true });
}

function radiosFlujoHtml(ambito, campo, actual, opciones, { etiqueta = '', clase = 'fc-opciones-2', segmentado = false, describe = '' } = {}) {
  const hayActual = opciones.some(([v]) => String(v) === String(actual));
  return `<div class="fl-radios ${segmentado ? 'segmentado' : clase}" role="radiogroup" aria-label="${esc(etiqueta)}"${describe ? ` aria-describedby="${esc(describe)}"` : ''}>${opciones.map(([v, nombre, frase, tecnico], i) => {
    const on = String(v) === String(actual);
    const cls = segmentado ? (on ? 'on' : '') : `fc-op-card${on ? ' on' : ''}`;
    return `<button type="button" class="${cls}" role="radio" aria-checked="${on}" tabindex="${on || (!hayActual && i === 0) ? 0 : -1}" data-fl-radio="${esc(ambito)}:${esc(campo)}" data-valor="${esc(v)}"${tecnico ? ` title="${esc(tecnico)}"` : ''}>${segmentado ? esc(nombre) : `<b>${esc(nombre)}</b>${frase ? `<small>${esc(frase)}</small>` : ''}`}</button>`;
  }).join('')}</div>`;
}

function campoRadiosFlujoHtml(rotulo, radios, ayuda = '') {
  return `<div class="fl-campo"><span class="fl-campo-rotulo">${esc(rotulo)}</span>${radios}${ayuda}</div>`;
}

const CONTROLES_FLUJO_CON_REPINTADO = '#vista-flujos :is([data-fl-radio], .fl-selector, [data-fc-modo], [data-fc-cat])';
let controlFlujoPulsado = null;
document.addEventListener('pointerdown', e => {
  const el = e.button === 0 ? e.target.closest?.(CONTROLES_FLUJO_CON_REPINTADO) : null;
  controlFlujoPulsado = el ? { el, clave: claveFocoFlujos(el), flujo: FL.sel, nodo: FL.nodoSel, puntero: e.pointerId } : null;
}, { capture: true, passive: true });
document.addEventListener('pointercancel', e => {
  if (controlFlujoPulsado?.puntero === e.pointerId) controlFlujoPulsado = null;
}, { capture: true, passive: true });
document.addEventListener('pointerup', e => {
  const p = controlFlujoPulsado;
  if (!p || p.puntero !== e.pointerId) return;
  controlFlujoPulsado = null;
  if (p.el.isConnected || p.flujo !== FL.sel || p.nodo !== FL.nodoSel) return;
  const el = e.target.closest?.(CONTROLES_FLUJO_CON_REPINTADO);
  if (el && p.clave && el.matches(p.clave)) el.click();
}, { capture: true, passive: true });

function aplicarRadioFlujo(f, radio) {
  if (radio.getAttribute('aria-checked') === 'true') return;
  const sep = radio.dataset.flRadio.indexOf(':');
  const ambito = radio.dataset.flRadio.slice(0, sep);
  const campo = radio.dataset.flRadio.slice(sep + 1);
  const valor = radio.dataset.valor;
  const n = f.nodos.find((x) => x.id === FL.nodoSel);
  if (ambito === 'nodo' && n) return editarCampoNodoFlujo(f, n, campo, valor);
  if (ambito === 'flujo') return editarCampoFlujo(f, campo, valor);
  if (ambito === 'cfg' && n && typeof aplicarCfgNodoV2 === 'function') return aplicarCfgNodoV2(f, n, campo, valor);
  if (ambito === 'ep' && typeof aplicarCampoEndpointV2 === 'function') return aplicarCampoEndpointV2(f, campo, valor);
}

function claveFocoFlujos(el) {
  if (!el?.closest?.('#vista-flujos') || el.closest('.hilo-pane, #fv-chat-slot') || /^(INPUT|TEXTAREA|SELECT)$/.test(el.tagName)) return '';
  if (el.matches('[data-fl="lista"]')) return '.fl-btn-catalogo';
  if (el.id) return `#${CSS.escape(el.id)}`;
  if (el.matches('.fl-selector')) {
    const campo = ['data-nodo-campo', 'data-v2-regla', 'data-v2-conectar-puerto'].find(k => el.hasAttribute(k));
    return campo ? `.fl-selector[${campo}="${CSS.escape(el.getAttribute(campo))}"]` : '';
  }
  const attrs = ['data-mon-nodo', 'data-fl-radio', 'data-valor', 'data-fl', 'data-fl-v2', 'data-fl-modo', 'data-fl-disp', 'data-nodo', 'data-fl-sel', 'data-fl-div',
    'data-fc', 'data-fc-modo', 'data-fc-nivel-ia', 'data-fc-modo-salida', 'data-fc-cat', 'data-fl-nodo-mas', 'data-fl-mas-id', 'data-idx', 'data-log-id'];
  return attrs.filter((k) => el.hasAttribute(k)).map((k) => `[${k}="${CSS.escape(el.getAttribute(k))}"]`).join('');
}

const DIVISORES_FLUJO = {
  lista: { pref: 'flAnchoLista', base: 250, min: 180, max: 480, paso: 16, signo: 1, unidad: 'px', variable: '--fl-w-lista', nombre: 'Ancho de la lista de flujos' },
  editor: { pref: 'flAnchoEditor', base: 360, min: 260, max: 920, paso: 16, signo: -1, unidad: 'px', variable: '--fl-w-editor', nombre: 'Ancho del panel de ajustes' },
  visor: { pref: 'flPctMapaVisor', base: 44, min: 22, max: 78, paso: 2, signo: 1, unidad: '%', variable: '--fl-pct-mapa', nombre: 'Reparto entre mapa y chat' },
  'ep-cols': { pref: 'flPctEpCols', base: 52, min: 26, max: 74, paso: 2, signo: 1, unidad: '%', variable: '--fl-pct-ep', nombre: 'Reparto entre configuración y prueba' },
};

function divisorFlujoHtml(tipo, clases = '') {
  const d = DIVISORES_FLUJO[tipo];
  const v = Math.min(d.max, Math.max(d.min, +pref(d.pref, d.base) || d.base));
  return `<div class="fl-divisor fl-div-col${clases ? ` ${clases}` : ''}" data-fl-div="${tipo}" role="separator" aria-orientation="vertical" tabindex="0" aria-label="${d.nombre}" aria-valuemin="${d.min}" aria-valuemax="${d.max}" aria-valuenow="${v}" title="Arrastra o usa las flechas para ajustar · doble clic o Enter para restablecer"></div>`;
}

function fijarDivisorFlujo(tipo, valor, div = null) {
  const d = DIVISORES_FLUJO[tipo];
  const vf = $('#vista-flujos');
  if (!d || !vf) return;
  const v = Math.min(d.max, Math.max(d.min, valor));
  fijarPref(d.pref, v);
  const destino = tipo === 'ep-cols' ? vf.querySelector('.fl-v2-grid-split') : vf;
  destino?.style.setProperty(d.variable, `${v}${d.unidad}`);
  div?.setAttribute('aria-valuenow', String(v));
}

function abrirVisorFlujo(flujoId, rol = null) {
  const f = flujoDe(flujoId);
  if (!f) return irA('flujos');
  marcarFlujoMinimizado(f.id, false);
  marcarFlujoAbierto(f.id, true);
  FL.sel = f.id;
  if (rol) {
    const n = f.nodos.find((o) => o.rol === rol || o.id === rol);
    if (n) FL.visorNodoId = n.id;
  } else if (!FL.visorNodoId || !f.nodos.some((o) => o.id === FL.visorNodoId)) {
    FL.visorNodoId = orquestadorDe(f)?.id || null;
  }
  if (flujoVivo(f) && (!FL.modos || !FL.modos[f.id])) {
    FL.modos = { ...(FL.modos || {}), [f.id]: 'monitor' };
  }
  irA('flujos', { flujo: f.id });
}

function minimizarTabFlujo(flujoId) {
  const f = flujoDe(flujoId);
  if (!f) return;
  marcarFlujoMinimizado(f.id, true);
  marcarFlujoAbierto(f.id, true);
  if (E.vista.tipo === 'flujos' && FL.sel === flujoId) {
    const otrosFlujos = flujosParaTiras().filter((o) => o.id !== flujoId);
    if (otrosFlujos.length) {
      FL.sel = otrosFlujos[0].id;
      pintarTiras();
      pintarLateral();
      tostada(`Flujo «${f.nombre}» minimizado al árbol de proyectos (sigue corriendo en segundo plano)`, 2400);
      return abrirVisorFlujo(otrosFlujos[0].id);
    }
    const hilosAbiertos = [...E.hilos.values()].filter((h) =>
      !h.minimizado
      && !(typeof esHiloInternoDeFlujo === 'function' && esHiloInternoDeFlujo(h))
      && !(typeof esHiloRama === 'function' && esHiloRama(h))
    );
    const idDest = (E.activo != null && hilosAbiertos.some((h) => h.id === E.activo))
      ? E.activo
      : hilosAbiertos[0]?.id ?? null;
    pintarTiras();
    pintarLateral();
    tostada(`Flujo «${f.nombre}» minimizado al árbol de proyectos (sigue corriendo en segundo plano)`, 2400);
    if (idDest != null) return mostrarHilo(idDest);
    return irA('explorador');
  }
  pintarTiras();
  pintarLateral();
  tostada(`Flujo «${f.nombre}» minimizado al árbol de proyectos (sigue corriendo en segundo plano)`, 2400);
}

function cerrarTabFlujo(flujoId) {
  marcarFlujoMinimizado(flujoId, false);
  marcarFlujoAbierto(flujoId, false);
  const f = flujoDe(flujoId);
  const estado = f && metricasFlujo(f);

  if (f && !estado.corriendo && !estado.pausaCuota && !estado.esperaPermiso) {
    invalidarIntento(flujoId);
    for (const n of f.nodos) {
      const x = hiloDeNodo(f, n);
      if (x && esHiloInternoDeFlujo(x)) {
        x.cerradas.add(x.gen);
        invoke('hilo_cerrar', { hilo: hiloIdDeMotor(x), conservarTerminales: false }).catch(() => {});
        if (typeof cerrarTerminalesDeHilo === 'function') cerrarTerminalesDeHilo(hiloIdDeMotor(x));
        desmontarHiloCerrado(x);
      }
    }
  }
  if (E.vista.tipo === 'flujos' && FL.sel === flujoId) {
    const otros = flujosParaTiras().filter((o) => o.id !== flujoId);
    if (otros.length) return abrirVisorFlujo(otros[0].id);
    if (visibles().length) return irA('hilos');
    return irA('explorador');
  }
  pintarTiras();
  pintarLateral();
}

function vincularSesionInternaNodo(x) {
  if (!x?.flujo?.flujo || !x.sessionId || x.efimero) return;
  const f = flujoDe(x.flujo.flujo);
  const n = f?.nodos?.find((o) => o.rol === x.flujo.rol);
  if (!f || !n) return;
  n.sesionInterna = { id: x.sessionId, proveedor: x.proveedor, chatId: x.chatId,
    convId: x._sesionMotorAlojado?.convId || conversacionDe(x) || undefined };
  guardarFlujo(f);
}

function posicionAutoNodo(f, tipo, idx = null) {
  const existentes = f?.nodos || [];
  if (tipo === 'orquestador' && !existentes.some((o) => o.tipo === 'orquestador')) {
    return { x: 80, y: 220 };
  }
  const otros = idx != null ? Math.max(0, idx) : existentes.filter((o) => o.tipo !== 'orquestador').length;
  const col = otros % 2;
  const fila = Math.floor(otros / 2);
  return { x: 410 + col * 305, y: 60 + fila * 176 + (col ? 44 : 0) };
}

function claveZoomActual(f) {
  if (!f) return 'default';
  return `${f.id}:${modoFlujo(f)}`;
}
function estadoZoom(f) {
  const k = claveZoomActual(f);
  if (!FL.zoom[k]) FL.zoom[k] = { z: 1, px: 0, py: 0, autoAjustado: false };
  return FL.zoom[k];
}
function aplicarTransformacionZoom(f) {
  const st = estadoZoom(f);
  const stage = $('#fl-zoom-stage');
  if (stage) stage.style.transform = `translate(${Math.round(st.px)}px, ${Math.round(st.py)}px) scale(${st.z.toFixed(3)})`;
  const lbl = $('#fl-zoom-pct');
  if (lbl) lbl.textContent = `${Math.round(st.z * 100)}%`;
}
function zoomLienzoFlujo(delta, centroX = null, centroY = null) {
  const f = flujoDe(FL.sel);
  if (!f) return;
  const vp = $('#lienzo') || $('#mon-grafo');
  const st = estadoZoom(f);
  const zAnterior = st.z;
  const zNuevo = delta === 0 ? 1 : Math.min(1.85, Math.max(0.38, Math.round((zAnterior + delta) * 100) / 100));
  if (delta === 0) {
    st.z = 1; st.px = 0; st.py = 0;
  } else if (vp) {
    const r = vp.getBoundingClientRect();
    const cx = centroX != null ? centroX - r.left : r.width / 2;
    const cy = centroY != null ? centroY - r.top : r.height / 2;
    const factor = zNuevo / zAnterior;
    st.px = cx - (cx - st.px) * factor;
    st.py = cy - (cy - st.py) * factor;
    st.z = zNuevo;
  } else {
    st.z = zNuevo;
  }
  st.autoAjustado = true;
  aplicarTransformacionZoom(f);
}

function ajustarLienzoFlujo({ silencioso = false } = {}) {
  const f = flujoDe(FL.sel);
  if (!f || !f.nodos.length) return;
  const enMon = modoFlujo(f) === 'monitor';
  const vp = enMon ? $('#mon-grafo') : $('#lienzo');
  if (!vp) return;
  const vw = vp.clientWidth || 640;
  const vh = vp.clientHeight || 480;
  let minX = Infinity, minY = Infinity, maxX = -Infinity, maxY = -Infinity;

  if (enMon && !usaLayoutDagEnMonitor(f)) {
    const pos = disposicion(f);
    for (const n of f.nodos) {
      const p = pos.get(n.id);
      if (!p) continue;
      const hw = n === orquestadorDe(f) ? 124 : 104;
      const hh = n === orquestadorDe(f) ? 76 : 66;
      minX = Math.min(minX, p.x - hw);
      maxX = Math.max(maxX, p.x + hw);
      minY = Math.min(minY, p.y - hh);
      maxY = Math.max(maxY, p.y + hh);
    }
  } else {
    const posDag = enMon ? mapaPosicionesDagMonitor(f) : null;
    for (const n of f.nodos) {
      const el = vp.querySelector(enMon ? `[data-mon-nodo="${n.id}"]` : `[data-nodo="${n.id}"]`);
      const p = posDag ? (posDag.get(n.id) || { x: n.x || 0, y: n.y || 0 }) : { x: n.x || 0, y: n.y || 0 };
      const w = el?.offsetWidth || 238;
      const h = el?.offsetHeight || 134;
      minX = Math.min(minX, p.x);
      minY = Math.min(minY, p.y);
      maxX = Math.max(maxX, p.x + w);
      maxY = Math.max(maxY, p.y + h);
    }
  }
  if (!isFinite(minX)) return;
  const pad = enMon ? 38 : 54;
  const bw = Math.max(220, maxX - minX + pad * 2);
  const bh = Math.max(180, maxY - minY + pad * 2);
  const z = Math.min(1.12, Math.max(0.4, Math.min(vw / bw, vh / bh)));
  const cx = (minX + maxX) / 2;
  const cy = (minY + maxY) / 2;
  const st = estadoZoom(f);
  st.z = Math.round(z * 1000) / 1000;
  st.px = vw / 2 - cx * st.z;
  st.py = vh / 2 - cy * st.z;
  st.autoAjustado = true;
  aplicarTransformacionZoom(f);
  if (!silencioso) tostada(`Vista ajustada (${Math.round(st.z * 100)} %)`, 1200);
}

function zoomHudHtml(f) {
  const st = estadoZoom(f);
  return `<div class="fl-zoom-hud" role="group" aria-label="Zoom del lienzo" title="Arrastra el fondo para mover el lienzo · ⌘ + rueda para hacer zoom">
    <button type="button" data-fl="zoom-out" aria-label="Alejar" title="Alejar (⌘-)">${IC.menos}</button>
    <button type="button" class="fl-zoom-pct" id="fl-zoom-pct" data-fl="zoom-100" aria-label="Restablecer el zoom al 100 %" title="Restablecer al 100 %">${Math.round(st.z * 100)}%</button>
    <button type="button" data-fl="zoom-in" aria-label="Acercar" title="Acercar (⌘+)">${IC.mas}</button>
    <button type="button" class="fl-zoom-fit" data-fl="zoom-fit" title="Ajustar todos los pasos a la pantalla (⌘0)">${IC.encuadrar}<span>Ajustar</span></button>
  </div>`;
}

function conectarZoomYPaneo(vp, f) {
  if (!vp || !f) return;
  vp.onwheel = (e) => {
    if (!e.metaKey && !e.ctrlKey) return;
    if (e.target?.closest?.('.fl-paleta-flotante, .fc-catalogo-pop, .fc-ac-pop, .fl-zoom-hud, .fv-consultas-pie, .ctor-barra')) return;
    e.preventDefault();
    zoomLienzoFlujo(e.deltaY < 0 ? 0.1 : -0.1, e.clientX, e.clientY);
  };
}

const dormirCtor = (ms) => new Promise((ok) => setTimeout(ok, ms));

function programarAutoCierreConstructor(flujoId, ms = 3600) {
  clearTimeout(FL.ctor._tAutoCerrar);
  FL.ctor._tAutoCerrar = setTimeout(() => {
    if (FL.ctor.flujoId === flujoId && FL.ctor.listo && !FL.ctor.pausado) {
      FL.ctor.activo = false;
      const bar = $('#ctor-barra');
      if (bar) bar.classList.add('oculto');
    }
  }, ms);
}

function fijarEstadoConstructor(flujoId, cambios = {}) {
  Object.assign(FL.ctor, { flujoId, ...cambios });
  const f = flujoDe(flujoId);
  if (f) {
    FL.ctor.indice = f.nodos.length;
    FL.ctor.total = Math.max(FL.ctor.total || 0, f.nodos.length);
  }
  if (cambios.listo && f && flujoVivo(f)) programarAutoCierreConstructor(flujoId);
  const bar = $('#ctor-barra');
  if (bar && FL.sel === flujoId) bar.outerHTML = barraConstructorHtml(f);
}

function alternarPausaConstructor(pausar) {
  const nuevo = pausar !== undefined ? !!pausar : !FL.ctor.pausado;
  FL.ctor.pausado = nuevo;
  if (!nuevo) {
    const cbs = FL.ctor._esperando.splice(0);
    cbs.forEach((fn) => fn());
  }
  if (FL.ctor.flujoId) fijarEstadoConstructor(FL.ctor.flujoId, {});
}

async function esperarConstructorLibre(flujoId) {
  while (FL.ctor.activo && FL.ctor.flujoId === flujoId && FL.ctor.pausado && !FL.ctor.lanzarYa) {
    await new Promise((ok) => FL.ctor._esperando.push(ok));
  }
}

function barraConstructorHtml(f) {
  if (!f || !FL.ctor.activo || FL.ctor.flujoId !== f.id) return '<div id="ctor-barra" class="oculto"></div>';
  const tot = Math.max(FL.ctor.total || 0, f.nodos.length);
  const idx = Math.min(tot, Math.max(FL.ctor.indice || 0, f.nodos.length));
  const pct = tot > 0 ? Math.min(100, Math.round((idx / tot) * 100)) : 100;
  const terminado = !FL.ctor.pausado && tot > 0 && idx >= tot && FL.ctor.listo;
  return `<div id="ctor-barra" class="ctor-barra${FL.ctor.pausado ? ' pausado' : ''}${terminado ? ' listo' : ''}">
    <span class="ctor-pulso"></span>
    <div class="ctor-info">
      <div class="ctor-top">
        <b>${FL.ctor.pausado ? `${IC.pausa} Armado en pausa · elige cualquier paso para editarlo` : (terminado ? `${IC.check} Flujo armado y conectado` : `${IC.rayo} Armando el flujo`)}</b>
        ${tot > 0 ? `<span class="ctor-cuenta">${idx} / ${tot} pasos</span>` : ''}
      </div>
      <div class="ctor-paso">${esc(FL.ctor.paso || 'Preparando lienzo…')}</div>
      ${tot > 0 ? `<div class="ctor-prog" role="progressbar" aria-label="Avance del armado" aria-valuemin="0" aria-valuemax="${tot}" aria-valuenow="${idx}"><i style="--ctor-avance:${(pct / 100).toFixed(3)}"></i></div>` : ''}
    </div>
    <div class="ctor-acciones">
      ${!terminado ? `<button type="button" class="boton" data-fl="ctor-pausa">${FL.ctor.pausado ? `${IC.play} Continuar` : `${IC.pausa} Pausar y editar`}</button>` : ''}
      <button type="button" class="icono" data-fl="ctor-cerrar" aria-label="Ocultar el avance del armado" title="Ocultar">${IC.cerrar}</button>
    </div>
  </div>`;
}

async function animarConversionChatAFlujo(xOrigen, tituloFlujo) {
  if (!xOrigen || typeof document.createElement !== 'function') return;
  const cab = xOrigen.ui?.raiz?.querySelector?.('.h-cab');
  const r = cab?.getBoundingClientRect?.();
  if (!r || !r.width) return;
  const m = document.createElement('div');
  m.className = 'ctor-morph';
  m.style.setProperty('--x0', `${Math.max(20, r.left)}px`);
  m.style.setProperty('--y0', `${Math.max(20, r.top)}px`);
  m.innerHTML = `<span class="ctor-pulso"></span><b>Convirtiendo «${esc((xOrigen.titulo || 'Chat').slice(0, 42))}» en flujo…</b><span class="ctor-morph-destino">${IC.flecha}${esc(tituloFlujo)}</span>`;
  document.body.appendChild(m);
  await dormirCtor(340);
  setTimeout(() => m.remove?.(), 260);
}

function copiaCoincideConRol(info, wtInfo, copia, rama) {
  return info?.esGit === true && wtInfo?.esGit === true && wtInfo.esWorktree === true && wtInfo.gestionado === true
    && wtInfo.cwd === copia && wtInfo.cwd !== info.cwd && !!info.raiz && wtInfo.raiz === info.raiz
    && (!rama || wtInfo.rama === rama);
}

async function cwdAisladoDeNodo(f, n, { interactivo = true, it = null } = {}) {
  const baseCwd = n.cwd || f.cwd;
  if (!n.worktree || n.chat) return baseCwd;

  while (true) {
    let motivo = '';
    const info = await invoke('git_info', { cwd: baseCwd }).catch(() => null);
    if (it && !intentoVigente(f, it)) return null;
    if (!info?.esGit) {
      motivo = `La carpeta «${baseCwd || 'del nodo'}» no es un repositorio Git disponible.`;
    } else {
      if (n._wtCwd) {
        const wtInfo = await invoke('git_info', { cwd: n._wtCwd }).catch(() => null);
        if (it && !intentoVigente(f, it)) return null;
        if (copiaCoincideConRol(info, wtInfo, n._wtCwd, n._wtRama)) return n._wtCwd;
        if (hiloDeNodo(f, n) || n.sesionInterna) {
          motivo = 'No se pudo verificar la copia del intento anterior. Revisa la carpeta y su rama antes de reabrirlo.';
        }
      }
      if (!n._wtCwd && (n.sesionInterna || n._wtRama)) {
        motivo = 'Falta la carpeta de la copia anterior. Se conservó la sesión sin crear otra copia.';
      }
      if (!motivo) try {
        const wt = await invoke('worktree_crear', { cwd: baseCwd, nombre: `${f.nombre}-${n.rol}` });
        if (it && !intentoVigente(f, it)) return null;
        if (!wt?.cwd) throw new Error('El núcleo no devolvió la carpeta del worktree.');
        const wtInfo = await invoke('git_info', { cwd: wt.cwd }).catch(() => null);
        if (it && !intentoVigente(f, it)) return null;
        if (!copiaCoincideConRol(info, wtInfo, wt.cwd, wt.rama)) {
          throw new Error('El núcleo devolvió una carpeta que no se pudo verificar como worktree aislado de este repositorio.');
        }
        n._wtCwd = wt.cwd; n._wtRama = wt.rama || '';
        (E._raices ||= {})[wt.cwd] = wt.raiz || baseCwd;
        guardarFlujo(f);
        return wt.cwd;
      } catch (error) {
        if (it && !intentoVigente(f, it)) return null;
        motivo = `No se pudo crear la copia aislada del rol «${n.nombre}». ${String(error?.message || error)}`;
      }
    }

    if (!interactivo) {
      throw new Error(`${motivo} El nodo «${n.nombre}» se conservó sin desplegar. Corrige su carpeta o desactiva «Trabajar en una copia aislada» desde el nodo y vuelve a intentarlo.`);
    }
    const decision = await dialogo({
      titulo: 'No se desplegó el rol aislado',
      texto: `${motivo}\n\nEl rol sigue detenido. Puedes reintentar o cancelar y, en el nodo, elegir una carpeta Git válida o desactivar «Trabajar en una copia aislada» explícitamente.`,
      botones: [{ texto: 'Cancelar despliegue', valor: null }, { texto: 'Reintentar', valor: 1, clase: 'primario' }],
    });
    if (!decision?.boton || (it && !intentoVigente(f, it))) return null;
  }
}

async function desplegarChatDeNodo(f, n, { interactivo = true, it, restauracion = null } = {}) {
  if (!n || (typeof esNodoDeterminista === 'function' && esNodoDeterminista(n))) return null;
  if (flujoDe(f.id) !== f || !f.nodos.includes(n)) return null;
  it ??= intentosRestauracion.get(f.id) ?? abrirIntento(f);
  let x = hiloDeNodo(f, n);
  let cwdVerificado;
  const vigente = () => intentoVigente(f, it) && f.nodos.includes(n);
  if (!vigente()) return null;
  const base = n.cwd || f.cwd, copia = n._wtCwd, rama = n._wtRama;
  const mismaCopia = () => (n.cwd || f.cwd) === base && n._wtCwd === copia && n._wtRama === rama;
  if (restauracion) {
    const [info, wtInfo] = await leerGitDeCopia(base, copia);
    if (!vigente() || !mismaCopia() || !restauracion.verificando || estadoCopiaRestaurada(n) !== restauracion) return null;
    x = hiloDeNodo(f, n);
    const valida = copiaCoincideConRol(info, wtInfo, copia, rama);
    if (!valida || (x && x.cwd !== copia)) {
      restauracion.diagnostico = {
        ramaReal: wtInfo?.rama,
        motivo: valida ? 'El chat del rol sigue asociado a otra carpeta.'
          : copiaCoincideConRol(info, wtInfo, copia) ? 'La rama de la copia no corresponde al rol.'
          : 'No se pudo verificar la copia del rol.',
      };
      return null;
    }
    cwdVerificado = copia;
    restauracion.verificando = false;
    restauracion.restaurando = true;
    refrescarAvisoCopiaRestaurada(f, n);
  } else if (x && n.worktree && !n.chat) {
    let rutaAislada = null;
    if (n._wtCwd) {
      rutaAislada = await cwdAisladoDeNodo(f, n, { interactivo, it });
      if (!rutaAislada || !vigente()) return null;
      x = hiloDeNodo(f, n);
    }
    cwdVerificado = rutaAislada;
    if (x && (!rutaAislada || x.cwd !== rutaAislada)) {
      const mensaje = `El rol «${n.nombre}» ya tiene un chat vinculado a «${x.cwd}», fuera de un worktree verificado. Se conservó ese chat y no se reutilizó para el rol aislado. Elimina y vuelve a crear el nodo, o desactiva explícitamente «Trabajar en una copia aislada» si quieres conservar ese hilo.`;
      if (!interactivo) throw new Error(mensaje);
      await dialogo({ titulo: 'El chat del rol está en otra carpeta', texto: mensaje, botones: [{ texto: 'Entendido', valor: 1, clase: 'primario' }] });
      return null;
    }
  }
  let provisional;
  try {
    if (!x) {
      const cwdRol = cwdVerificado || await cwdAisladoDeNodo(f, n, { interactivo, it });
      if (!cwdRol || !vigente()) return null;
      const interna = n.sesionInterna;
      let sesGuardada = interna?.proveedor === n.proveedor && interna.id
        ? { id: interna.id, chatId: interna.chatId, convId: interna.convId, titulo: `${n.nombre} · ${f.nombre}`.slice(0, 70), proveedor: n.proveedor }
        : null;
      const xOrig = !sesGuardada && n._hiloOrigen != null ? E.hilos.get(n._hiloOrigen) : null;
      if (!sesGuardada && !xOrig && n.chat?.id && (!n.chat.proveedor || n.chat.proveedor === n.proveedor)) {
        sesGuardada = { id: n.chat.id, titulo: n.chat.titulo || `${n.nombre} · ${f.nombre}`.slice(0, 70), proveedor: n.proveedor };
      }

      const bifurcarDe = sesGuardada?.id && sesGuardada.id === n.chat?.id && [...E.hilos.values()].some((o) =>
        o.proveedor === n.proveedor && o.sessionId === sesGuardada.id
        && (o._provisionalFlujo?.flujoId !== f.id || o._provisionalFlujo.nodoId !== n.id)) ? sesGuardada.id : null;
      const migrarLegado = !bifurcarDe && sesGuardada?.id && sesGuardada.id === interna?.id && !interna.chatId;
      if (bifurcarDe) sesGuardada = null;

      if (!sesGuardada && !bifurcarDe && !xOrig && interna?.chatId && !interna.id && interna.proveedor === n.proveedor) {
        sesGuardada = { chatId: interna.chatId, proveedor: n.proveedor };
      }
      const chatIdEsperado = sesGuardada?.chatId;
      const sesionEsperada = sesGuardada?.id;
      if (migrarLegado) sesGuardada.chatId = nuevoChatId();
      x = crearHilo(cwdRol, sesGuardada, n.proveedor);
      if (sesGuardada?.convId) x.convRust = sesGuardada.convId;
      provisional = x;
      x._provisionalFlujo = { flujoId: f.id, nodoId: n.id };
      it.provisionales.add(x);
      if (bifurcarDe) x.bifurcarDe = bifurcarDe;
      x.esNodoFlujo = true;
      x.modo = modoEfectivoNodoFlujo(f, n);
      x.titulo = `${n.nombre} · ${f.nombre}`.slice(0, 70);
      if (xOrig && xOrig.mensajes?.length && !x.traspaso) {
        const resumenOrig = xOrig.mensajes
          .filter((m) => m.rol === 'usuario' || m.rol === 'asistente')
          .slice(-6)
          .map((m) => `${m.rol === 'usuario' ? 'Persona' : 'Agente'}: ${String(m.texto || '').slice(0, 600)}`)
          .join('\n\n');
        if (resumenOrig) x.traspaso = `[Contexto heredado del chat origen «${xOrig.titulo}»]\n\n${resumenOrig}`;
      }

      if (x.ui?.raiz?.parentElement === $('#vista-hilos')) x.ui.raiz.classList.add('oculto');
      if (sesGuardada?.id && !x.bifurcarDe && typeof cargarHistorial === 'function') {
        await cargarHistorial(x, { id: sesGuardada.id, proveedor: n.proveedor, archivo: sesGuardada.archivo || '' }).catch(() => {});
      } else {
        pintarMensajes(x);
      }
      if (!vigente() || E.hilos.get(x.id) !== x) return null;
      if (restauracion && !mismaCopia()) return null;
      const existente = hiloDeNodo(f, n);
      if (existente) {
        const mismaIdentidad = existente.proveedor === n.proveedor
          && (existente.sessionId || null) === (sesionEsperada || null)
          && (chatIdEsperado ? existente.chatId === chatIdEsperado : !!sesionEsperada);
        const copiaValida = !n.worktree || n.chat || existente.cwd === cwdRol;
        return mismaIdentidad && copiaValida ? existente : null;
      }
      if (n.sesionInterna !== interna) return null;
      if (migrarLegado) {
        interna.chatId = sesGuardada.chatId;
        migrarRedactorLegado(interna.id, interna.chatId);
        restaurarBorrador(x);
      }
      if (!xOrig && !bifurcarDe && !sesGuardada?.id && !interna?.id) {
        n.sesionInterna = { chatId: x.chatId, proveedor: n.proveedor };
      }
    }
    if (x) {
      if (!vigente() || E.hilos.get(x.id) !== x) return null;
      if (!restauracion) copiasRestauracion.delete(n);
      else delete restauracion.diagnostico;
      if (!x.eraChatUsuario) x.esNodoFlujo = true;
      if (x.sessionId && x.esNodoFlujo && typeof registrarSesionFlujoOculta === 'function') registrarSesionFlujoOculta(x.sessionId);
      n.hilo = x.id;

      const intocable = x.esSalaHost || x.esSalaInvitado || x.consultaActiva?.forzarModoPlan;
      const modoResuelto = modoEfectivoNodoFlujo(f, n);
      Object.assign(x, { modelo: n.modelo, esfuerzo: n.esfuerzo, ...(intocable ? {} : { modo: modoResuelto }) });

      if (x.estado !== 'inactivo' && !intocable) aplicarConfigEnVivo(x, { modo: x.modo, modelo: n.modelo, esfuerzo: n.esfuerzo });
      const roles = f.nodos.filter((o) => !(typeof esNodoDeterminista === 'function' && esNodoDeterminista(o))).map((o) => o.rol);
      x.flujo = { flujo: f.id, rol: n.rol, roles, sistema: sistemaDeRol(f, n) };
      if (DAEMON_UI.entregaDurable && !x.eraChatUsuario && !x.mensajes.some(esPersistibleEnDiario)) {
        await recuperarHistorialDeRol(x, vigente);
        if (!vigente() || E.hilos.get(x.id) !== x) return null;
      }
      delete x._provisionalFlujo;
      pintarProveedor(x);
      if (x.ui?.modo) x.ui.modo.value = x.modo;
      pintarCabeceraHilo(x);
      pintarEstado(x);
      if (!x.mensajes.length && !x.porCargar) pintarMensajes(x);
      pintarTiras();
      pintarLateral();
    }
    guardarFlujo(f);
    return x;
  } finally {
    if (provisional) {
      it.provisionales.delete(provisional);
      descartarProvisional(provisional);
    }
  }
}

function marcarSinBypass(x) {
  x._forzarSinBypassHttp = true;
  if (x.modo === MODO_SIN_PREGUNTAR) x.modo = 'default';
  if (x.ui?.modo) x.ui.modo.value = x.modo;
}

async function crearSubagenteEfimeroFlujo(f, n, q) {
  if (!n || (typeof esNodoDeterminista === 'function' && esNodoDeterminista(n))) return null;

  let cwdRol = n.cwd || f.cwd;
  if (n.worktree) {
    cwdRol = await cwdAisladoDeNodo(f, n, { interactivo: false });
    if (!cwdRol) return null;
  }
  const xEf = crearHilo(cwdRol, null, n.proveedor);
  xEf.efimero = true;
  xEf.esNodoFlujo = true;
  xEf.titulo = `${n.nombre} · efímero #${q.id}`;
  if (xEf.ui?.raiz?.parentElement === $('#vista-hilos')) xEf.ui.raiz.classList.add('oculto');

  Object.assign(xEf, { modelo: n.modelo, esfuerzo: n.esfuerzo, modo: q.forzarModoPlan ? 'plan' : modoEfectivoNodoFlujo(f, n) });
  if (q.sinBypass) marcarSinBypass(xEf);
  const roles = f.nodos.filter((o) => !(typeof esNodoDeterminista === 'function' && esNodoDeterminista(o))).map((o) => o.rol);
  xEf.flujo = { flujo: f.id, rol: n.rol, roles, sistema: sistemaDeRol(f, n, { efimero: true }), efimero: true, consultaId: q.id };
  pintarProveedor(xEf);
  if (xEf.ui?.modo) xEf.ui.modo.value = xEf.modo;
  pintarCabeceraHilo(xEf);
  pintarEstado(xEf);
  pintarMensajes(xEf);
  return xEf;
}

function hilosEfimerosDeNodo(f, n) {
  if (!f || !n) return [];
  return [...E.hilos.values()].filter((x) => x.efimero && x.flujo?.flujo === f.id && x.flujo?.rol === n.rol);
}

async function abrirLienzoConstructor({ id = null, nombre = '', cwd = '', origen = null, convertirActual = false, totalEstimado = 0, sinPreguntar = undefined, techoBypass = true } = {}) {
  let f = id ? flujoDe(id) : null;
  if (convertirActual && origen) {
    await animarConversionChatAFlujo(origen, nombre || `Flujo · ${origen.titulo}`.slice(0, 56));
  }
  if (!f) {
    f = {
      id: nuevoId(),
      nombre: (nombre || (origen ? `Flujo · ${origen.titulo}` : 'Flujo nuevo')).slice(0, 64),
      cwd: cwd || origen?.cwd || X.sel || E.home,
      ...(sinPreguntar !== undefined ? { sinPreguntar: !!sinPreguntar } : {}),
      creado: Date.now(),
      nodos: [],
    };
    guardarFlujo(f);
  } else {
    if (nombre) f.nombre = nombre.slice(0, 64);
    if (cwd) f.cwd = cwd;
    if (sinPreguntar !== undefined) f.sinPreguntar = !!sinPreguntar;
    guardarFlujo(f);
  }
  marcarFlujoAbierto(f.id, true);
  FL.sel = f.id;
  FL.nodoSel = null;
  FL.modos = { ...(FL.modos || {}), [f.id]: 'diseno' };
  Object.assign(FL.ctor, {
    activo: true,
    flujoId: f.id,
    paso: origen && convertirActual ? `Lienzo abierto desde «${origen.titulo}»` : `Lienzo «${f.nombre}» listo para desplegar agentes`,
    indice: f.nodos.length,
    total: Math.max(totalEstimado, f.nodos.length),
    pausado: false,
    lanzarYa: false,
    listo: false,
  });
  irA('flujos', { flujo: f.id });
  if (convertirActual && origen && !f.nodos.length) {
    const ultResumen = origen.mensajes?.filter((m) => m.rol === 'usuario' || m.rol === 'asistente').slice(-4)
      .map((m) => `${m.rol === 'usuario' ? 'Persona' : 'Agente'}: ${String(m.texto || '').slice(0, 500)}`).join('\n\n') || '';
    const nodoOrq = await desplegarNodoEnConstructor(f, {
      tipo: 'orquestador',
      rol: 'orquestador',
      nombre: 'Orquestador',
      proveedor: origen.proveedor,
      modelo: origen.modelo,
      esfuerzo: origen.esfuerzo,
      modo: origen.modo,
      cwd: origen.cwd,
      techoBypass,
    }, { desplegarChat: true });
    const xOrq = hiloDeNodo(f, nodoOrq);
    if (xOrq && ultResumen) xOrq.traspaso = `[Contexto inicial heredado al convertir chat en flujo]\n\n${ultResumen}`;
  }
  return f;
}

const MAX_ROLES_FLUJO = 12;
function validarCupoNodos(nodos) {
  const agentes = nodos.filter(n => !(typeof NODOS_DETERMINISTAS !== 'undefined'
    && Object.hasOwn(NODOS_DETERMINISTAS, n.tipo)));
  if (agentes.length > MAX_ROLES_FLUJO) {
    throw new Error('Límite de 12 agentes permanentes. Altas suspendidas. Reutiliza los roles existentes y usa consultas efímeras para revisar.');
  }
}

async function desplegarNodoEnConstructor(f, spec = {}, { desplegarChat = true, retardoMs = 240, seleccionar = false, interactivo = true } = {}) {
  await esperarConstructorLibre(f.id);
  const esDet = typeof NODOS_DETERMINISTAS !== 'undefined' && !!NODOS_DETERMINISTAS[spec.tipo];
  const tipo = esDet ? spec.tipo : (ROLES[spec.tipo] ? spec.tipo : 'personalizado');
  const pos = (typeof spec.x === 'number' && typeof spec.y === 'number')
    ? { x: spec.x, y: spec.y }
    : posicionAutoNodo(f, tipo);

  let n;
  if (esDet) {
    n = nodoDeterministaNuevo(tipo, pos.x, pos.y, {
      nombre: spec.nombre,
      rol: spec.rol,
      cfg: spec.cfg,
    });
  } else {
    const provElegido = spec.proveedor && (PROV[spec.proveedor]?.disponible || ['claude', 'codex', 'gemini'].includes(spec.proveedor))
      ? spec.proveedor
      : (provDisponibles()[0] || pref('proveedor', 'gemini'));

    const sinTecho = spec.techoBypass === false;
    let modoNodo = spec.modo === 'plan' ? 'plan' : (!sinTecho && esFlujoSinPreguntar(f) ? MODO_SIN_PREGUNTAR : (spec.modo || modoGlobalPreferido()));
    if (sinTecho && modoNodo === MODO_SIN_PREGUNTAR) modoNodo = 'default';
    n = nodoNuevo(tipo, pos.x, pos.y, {
      proveedor: provElegido,
      modelo: spec.modelo ?? '',
      esfuerzo: spec.esfuerzo ?? '',
      modo: modoNodo,
      ...(sinTecho ? { _techoBypass: false } : {}),
      ejecucionDef: spec.ejecucionDef || (spec.efimero ? 'efimero' : 'main'),
      worktree: spec.worktree !== undefined ? !!spec.worktree : (tipo === 'implementador'),
      chat: spec.chat && typeof spec.chat === 'object' ? spec.chat : null,
    });
    if (spec.hilo != null) n._hiloOrigen = spec.hilo;
    if (spec.nombre) n.nombre = spec.nombre;
    n.rol = slug(spec.rol || spec.nombre || ROLES[tipo].nombre);
    if (spec.prompt) n.prompt = spec.prompt;
    if (spec.cwd && spec.cwd !== f.cwd) n.cwd = spec.cwd;
  }
  if (!esDet) {
    validarCupoNodos([...f.nodos, n]);
    if (!interactivo && spec.rol && f.nodos.some(o => o.rol === n.rol)) {
      throw new Error('El rol ya existe. Comprueba su entrega antes de volver a asignar trabajo.');
    }
  }
  let baseRol = n.rol, k = 2;
  while (f.nodos.some((o) => o.rol === n.rol)) n.rol = `${baseRol}-${k++}`;

  f.nodos.push(n);
  guardarFlujo(f);
  marcarFlujoAbierto(f.id, true);

  FL.sel = f.id;
  if (seleccionar) FL.nodoSel = n.id;
  FL._nodoRecien = n.id;
  FL._aristaRecien = n.id;
  FL.modos = { ...(FL.modos || {}), [f.id]: 'diseno' };
  FL.ctor.activo = true;
  FL.ctor.flujoId = f.id;
  FL.ctor.indice = f.nodos.length;
  FL.ctor.total = Math.max(FL.ctor.total || 0, f.nodos.length);
  FL.ctor.paso = esDet
    ? `Integrando nodo determinista «${n.nombre}» (< 2 ms)…`
    : `Desplegando «${n.nombre}» (${PROV[n.proveedor]?.nombre || n.proveedor}${n.modelo ? ' · ' + n.modelo : ''}${n.esfuerzo ? ' · ' + n.esfuerzo : ''}) en ${nombreCarpeta(n.cwd || f.cwd)}…`;

  delete FL.zoom[`${f.id}:diseno`];
  if (E.vista.tipo !== 'flujos') irA('flujos', { flujo: f.id });
  else pintarFlujos(f.id);

  if (retardoMs > 0 && !FL.ctor.lanzarYa) await dormirCtor(Math.round(retardoMs * 0.55));
  await esperarConstructorLibre(f.id);

  if (desplegarChat && !esDet) {
    const hilo = await desplegarChatDeNodo(f, n, { interactivo });
    if (!hilo) {
      FL.ctor.activo = false;
      FL.ctor.paso = `Rol «${n.nombre}» conservado sin desplegar. Revisa su carpeta Git o el ajuste de worktree en el nodo.`;
      if (E.vista.tipo === 'flujos' && FL.sel === f.id) pintarFlujos(f.id);
      return n;
    }
    const rolesTodos = f.nodos.filter((o) => !(typeof esNodoDeterminista === 'function' && esNodoDeterminista(o))).map((o) => o.rol);
    for (const o of f.nodos) {
      const hx = hiloDeNodo(f, o);
      if (hx?.flujo) hx.flujo = { flujo: f.id, rol: o.rol, roles: rolesTodos, sistema: sistemaDeRol(f, o) };
    }
    FL.ctor.paso = `Agente «${n.nombre}» integrado al flujo (${nombreCarpeta(n.cwd || f.cwd)})`;
    if (E.vista.tipo === 'flujos' && FL.sel === f.id) pintarFlujos(f.id);
  }

  setTimeout(() => {
    if (FL._nodoRecien === n.id) FL._nodoRecien = null;
    if (FL._aristaRecien === n.id) FL._aristaRecien = null;
  }, 900);

  if (retardoMs > 0 && !FL.ctor.lanzarYa) await dormirCtor(Math.round(retardoMs * 0.45));
  return n;
}

async function configurarNodoEnConstructor(f, rolObjetivo, cambios = {}, { forzar = false, desplegarChat = false, interactivo = true } = {}) {
  await esperarConstructorLibre(f.id);
  const n = f.nodos.find((o) => o.rol === rolObjetivo || o.id === rolObjetivo);
  if (!n) throw new Error(`No existe el nodo «${rolObjetivo}» en el flujo`);
  const esDet = typeof esNodoDeterminista === 'function' && esNodoDeterminista(n);
  const editados = n._editadoUsuario || {};
  if (cambios.techoBypass === false && !esDet) n._techoBypass = false;
  if (esDet) {
    if (cambios.nombre !== undefined && (forzar || !editados.nombre)) n.nombre = cambios.nombre;
    if (cambios.cfg && typeof cambios.cfg === 'object') {
      const cfg = typeof asegurarCfgNodoDeterminista === 'function' ? asegurarCfgNodoDeterminista(n) : (n.cfg ||= {});
      Object.assign(cfg, cambios.cfg);
    }
  } else {
    for (const campo of ['nombre', 'prompt', 'cwd', 'proveedor', 'modelo', 'esfuerzo', 'modo', 'worktree', 'ejecucionDef']) {
      if (cambios[campo] !== undefined && (forzar || !editados[campo])) {
        if (campo === 'cwd') n.cwd = cambios.cwd === f.cwd ? undefined : cambios.cwd;
        else n[campo] = cambios[campo];
      }
    }
  }
  if (n._techoBypass === false && !esDet) {
    const tope = cambios.techoModo && cambios.techoModo !== MODO_SIN_PREGUNTAR ? cambios.techoModo : 'default';
    const actual = n.modo || modoGlobalPreferido();
    if (actual === MODO_SIN_PREGUNTAR || (cambios.techoModo && ORDEN_MODO_CTRL[actual] > ORDEN_MODO_CTRL[tope])) n.modo = tope;
  }
  guardarFlujo(f);
  FL.sel = f.id;
  FL._nodoConfigurando = n.id;
  FL.ctor.activo = true;
  FL.ctor.flujoId = f.id;
  FL.ctor.paso = esDet
    ? `Configurando nodo determinista «${n.nombre}»`
    : `Configurando «${n.nombre}» · ${PROV[n.proveedor]?.nombre || n.proveedor}${n.modelo ? ' · ' + n.modelo : ''}${n.esfuerzo ? ' (' + n.esfuerzo + ')' : ''}`;
  if (!esDet && (desplegarChat || hiloDeNodo(f, n))) await desplegarChatDeNodo(f, n, { interactivo });
  if (E.vista.tipo !== 'flujos') irA('flujos', { flujo: f.id });
  else pintarFlujos(f.id);
  setTimeout(() => { if (FL._nodoConfigurando === n.id) FL._nodoConfigurando = null; }, 800);
  return n;
}

async function convertirAFlujo(x) {
  const prov = x.proveedor || pref('proveedor', 'gemini');
  const f = await abrirLienzoConstructor({
    nombre: `Flujo · ${x.titulo}`.slice(0, 60),
    cwd: x.cwd,
    origen: x,
    convertirActual: true,
    totalEstimado: 3,
  });
  const extras = [
    { tipo: 'juez', proveedor: prov },
    { tipo: 'datos', proveedor: prov },
  ];
  for (const spec of extras) {
    if (FL.ctor.flujoId !== f.id) break;
    await desplegarNodoEnConstructor(f, spec, { desplegarChat: true, retardoMs: 320 });
  }
  fijarEstadoConstructor(f.id, { listo: true, paso: 'Haz clic en un nodo para configurar sus propiedades o pulsa «Iniciar flujo».' });
  if (FL.ctor.lanzarYa) { FL.ctor.lanzarYa = false; await iniciarFlujo(f); }
}

async function crearFlujoDesdePlantilla(clave) {
  const pl = PLANTILLAS_FLUJO[clave] || PLANTILLAS_FLUJO.basico;
  const prov = provDisponibles().includes(pref('proveedor', 'gemini'))
    ? pref('proveedor', 'gemini')
    : (provDisponibles()[0] || 'gemini');
  const cwdBase = (typeof hiloActual === 'function' && hiloActual()?.cwd) || X.sel || E.home;
  const specs = pl.nodos(prov);
  const f = await abrirLienzoConstructor({
    nombre: `${pl.etiqueta} · ${nombreCarpeta(cwdBase)}`.slice(0, 60),
    cwd: cwdBase,
    totalEstimado: specs.length,
  });
  for (const spec of specs) {
    if (FL.ctor.flujoId !== f.id) break;
    await desplegarNodoEnConstructor(f, spec, { desplegarChat: true, retardoMs: 260 });
  }
  if (typeof pl.conexiones === 'function' && typeof conectarNodosFlujo === 'function') {
    for (const c of pl.conexiones(f.nodos) || []) {
      if (c?.de && c?.a) conectarNodosFlujo(f, c.de, c.puerto || 'out', c.a);
    }
    pintarFlujos(f.id);
  }
  fijarEstadoConstructor(f.id, { listo: true, paso: `Plantilla «${pl.etiqueta}» lista. Elige cualquier paso para editarlo o pulsa «Iniciar flujo».` });
  if (FL.ctor.lanzarYa) { FL.ctor.lanzarYa = false; await iniciarFlujo(f); }
}

const flujoVivo = (f) => !!(f && [...E.hilos.values()].some((x) => x.flujo?.flujo === f.id));
const hiloDeNodo = (f, n) => (f && n ? [...E.hilos.values()].find((x) => !x.efimero && x.flujo?.flujo === f.id && x.flujo?.rol === n.rol) : null);
const modoFlujo = (f) => FL.modos?.[f.id] || (flujoVivo(f) ? 'monitor' : 'diseno');
const orquestadorDe = (f) => {
  const tit = f && typeof titularAutorizadoFlujoUi === 'function' ? titularAutorizadoFlujoUi(f.id) : null;
  if (tit && Array.isArray(f?.nodos)) {
    const nodos = f.nodos.filter((n) => n.id === tit.nodoId && n.rol === tit.rol);
    return nodos.length === 1 ? nodos[0] : null;
  }
  return f?.nodos?.find((n) => n.tipo === 'orquestador')
    || f?.nodos?.find((n) => !(typeof esNodoDeterminista === 'function' && esNodoDeterminista(n)))
    || null;
};

function hiloEnVisorFlujo() {
  const f = flujoDe(FL.sel);
  if (!f || modoFlujo(f) !== 'monitor') return null;
  if (String(FL.visorNodoId || '').startsWith('ef:')) {
    const idEf = +String(FL.visorNodoId).slice(3);
    const xEf = E.hilos.get(idEf);
    if (xEf && xEf.flujo?.flujo === f.id) return xEf;
  }
  const n = f.nodos.find((o) => o.id === FL.visorNodoId) || orquestadorDe(f);
  return n ? hiloDeNodo(f, n) : null;
}

function desmontarChatDeVisorFlujo() {
  const slot = $('#fv-chat-slot');
  if (!slot) return;
  const vh = $('#vista-hilos');
  for (const el of [...slot.querySelectorAll('.hilo-pane')]) {
    el.classList.remove('en-visor-flujo', 'modo-observacion');
    el.classList.add('oculto');
    vh?.appendChild(el);
  }
}

function revelarFocoBarraFlujos(pista) {
  const foco = document.activeElement;
  if (pista.contains(foco)) foco.scrollIntoView({ block: 'nearest', inline: 'nearest' });
}

function pintarFlujos(id) {
  if (id) FL.sel = id;
  const l = flujos();
  if (!FL.sel || !flujoDe(FL.sel)) FL.sel = l[l.length - 1]?.id || null;
  const f = flujoDe(FL.sel);
  if (f && E.vista.tipo === 'flujos' && !idsFlujosAbiertos().has(f.id)) marcarFlujoAbierto(f.id, true);

  desmontarChatDeVisorFlujo();

  const v = $('#vista-flujos');
  const foco = document.activeElement;
  const focoPrevio = claveFocoFlujos(foco);
  const focoEnBarra = Boolean(focoPrevio && foco.closest('.lienzo-barra'));
  const scrollsPrevios = ['.flujos-lista', '.flujo-editor', '.fl-v2-endpoint-vista'].map((s) => [s, v.querySelector(s)?.scrollTop || 0]);
  const barraPrevia = v.querySelector('.fl-barra-pista');
  const scrollBarra = barraPrevia && barraPrevia.dataset.flujo === f?.id ? barraPrevia.scrollLeft : 0;
  const actividad = tareasActivas();
  const modoAct = f ? modoFlujo(f) : 'diseno';
  const enMonitor = !!(f && modoAct === 'monitor');
  const enEndpoint = !!(f && modoAct === 'endpoint');
  const enDiseno = !!(f && !enMonitor && !enEndpoint);
  const nodoEditado = enDiseno && f && FL.nodoSel ? f.nodos.find((x) => x.id === FL.nodoSel) : null;
  if (!nodoEditado && enDiseno) FL.nodoSel = null;
  if (f && (!FL.visorNodoId || (!String(FL.visorNodoId).startsWith('ef:') && !f.nodos.some((o) => o.id === FL.visorNodoId)))) {
    FL.visorNodoId = orquestadorDe(f)?.id || f.nodos[0]?.id || null;
  }

  const mostrarCatalogo = !f || !!FL.verLista;
  v.classList.toggle('sin-lista', !mostrarCatalogo);

  const paletaFlotante = enDiseno && f
    ? (typeof paletaConstructorFlujoHtml === 'function'
      ? paletaConstructorFlujoHtml(f)
      : `<div class="fl-paleta-flotante">
          <span class="fl-pf-lbl">Agregar agente</span>
          ${Object.entries(ROLES).map(([k, r]) => `<button type="button" class="fl-pf-btn" data-agregar="${k}" title="Agregar ${esc(r.nombre)}"><i style="color:${r.color}">${r.icono}</i><span>${esc(r.nombre)}</span></button>`).join('')}
        </div>`)
    : '';

  const st = f ? metricasFlujo(f) : null;
  const vivo = flujoVivo(f);
  const disp = FL.disposicionVisor || 'split';
  const epVivo = !!(f && typeof FL_V2 !== 'undefined' && FL_V2.estados?.[f.id]?.activo);
  const wLista = Math.min(480, Math.max(180, +pref('flAnchoLista', 250) || 250));
  const wEditor = Math.min(920, Math.max(260, +pref('flAnchoEditor', 360) || 360));
  const pctMapa = Math.min(78, Math.max(22, +pref('flPctMapaVisor', 44) || 44));
  v.style.setProperty('--fl-w-lista', `${wLista}px`);
  v.style.setProperty('--fl-w-editor', `${wEditor}px`);
  v.style.setProperty('--fl-pct-mapa', `${pctMapa}%`);

  const inspectorEntra = !!nodoEditado && FL._nodoInspectorPintado !== nodoEditado.id;
  FL._nodoInspectorPintado = nodoEditado?.id || null;
  const radioVista = (modo, texto, on, extra = '') => `<button type="button" role="radio" aria-checked="${on}" tabindex="${on ? 0 : -1}" data-fl-modo="${modo}" class="${on ? 'on' : ''}"${extra}>${texto}</button>`;
  const radioDisp = (d, texto) => `<button type="button" role="radio" aria-checked="${disp === d}" tabindex="${disp === d ? 0 : -1}" data-fl-disp="${d}" class="${disp === d ? 'on' : ''}">${texto}</button>`;
  const plantillas = Object.entries(PLANTILLAS_FLUJO);

  v.innerHTML = `<aside class="flujos-lista desplazable" aria-label="Lista de flujos">
      <div class="fl-cat-cab">
        <b>Flujos</b>
        ${f ? `<button type="button" class="icono" data-fl="lista" aria-label="Ocultar la lista de flujos" title="Ocultar la lista">${IC.cerrar}</button>` : ''}
      </div>
      ${l.length ? `<button type="button" class="boton-nuevo" data-fl="nuevo">${IC.mas} Nuevo flujo</button>
      <div class="seccion">Plantillas</div>
      <div class="fl-plantillas">
        ${plantillas.map(([k, pl]) => `<button type="button" class="fl-pl-btn" data-fl-plantilla="${k}" title="${esc(pl.desc)}"><span aria-hidden="true">${pl.icono || IC.flujo}</span>${esc(pl.etiqueta)}</button>`).join('')}
      </div>
      <div class="seccion">Guardados · ${l.length}</div>
      ${l.map((x) => {
        const mx = metricasFlujo(x);
        return `<div class="item flujo-cat-item${x.id === FL.sel ? ' on' : ''}" data-fl-sel="${esc(x.id)}" role="button" tabindex="0" aria-current="${x.id === FL.sel ? 'true' : 'false'}" title="${esc(x.nombre)}">
          <span class="tri-flujo ${mx.luz || 'apagada'}" aria-hidden="true">${IC.play}</span>
          <span class="nombre">${esc(x.nombre)}</span>
          <span class="n">${mx.corriendo > 0 ? `${mx.corriendo}/${mx.total}` : mx.total}</span>
          <button type="button" class="fl-cat-mas" data-fl-mas-id="${esc(x.id)}" aria-haspopup="menu" aria-label="Más acciones de «${esc(x.nombre)}»" title="Más acciones">${IC.puntos}</button>
        </div>`;
      }).join('')}` : `<div class="fl-vacio-lateral">
        <span class="fl-vacio-glifo" aria-hidden="true">${IC.flujo}</span>
        <p>Aquí aparecerán los flujos que guardes.</p>
        <button type="button" class="boton" data-fl="nuevo">${IC.mas}<span>Nuevo flujo</span></button>
      </div>`}
      ${actividad.length ? `<div class="seccion">Subagentes activos</div>
        ${actividad.map((t) => `<div class="item" data-ver-tarea="${t.hilo}:${esc(t.id)}" role="button" tabindex="0" title="${esc(t.descripcion)}"><span class="luz ${t.estado === 'corriendo' ? 'trabajando' : t.estado === 'completed' ? 'activo' : 'error'}"></span><span class="nombre">${esc(t.descripcion)}</span><span class="n">${esc(t.chat)}</span></div>`).join('')}` : ''}
    </aside>
    ${mostrarCatalogo && f ? divisorFlujoHtml('lista') : ''}
    ${f ? `<div class="lienzo-envoltura">
      <header class="lienzo-barra">
        <button type="button" class="boton fl-btn-catalogo${mostrarCatalogo ? ' on' : ''}" data-fl="lista" aria-pressed="${mostrarCatalogo}" title="Mostrar u ocultar la lista de flujos">${IC.lateral}<span>Flujos</span></button>
        <div class="fl-barra-pista desplazable" data-flujo="${esc(f.id)}">
          <span class="fl-identidad-ic" style="--p:${colorProyecto(f.cwd)}" aria-hidden="true">${IC.flujo}</span>
          <input class="titulo" data-fl-campo="nombre" value="${esc(f.nombre)}" spellcheck="false" aria-label="Nombre del flujo" title="Nombre del flujo">
          <button type="button" class="pastilla fl-pill-autonomia${esFlujoSinPreguntar(f) ? ' on' : ''}" data-fl="toggle-sin-preguntar" aria-pressed="${esFlujoSinPreguntar(f) ? 'true' : 'false'}" title="${esFlujoSinPreguntar(f) ? 'Sin preguntar activo: las herramientas se aprueban solas; las preguntas y los planes te esperan (clic para supervisar)' : 'Activar Sin preguntar en todo el flujo: las herramientas se aprueban solas; las preguntas y los planes te esperan'}">${IC.rayo}<span>Sin preguntar</span></button>
          ${st.corriendo > 0 ? `<span class="chip bien fl-pill-estado" role="status"><span class="luz trabajando"></span>${st.corriendo}/${st.total} trabajando${st.efimeros ? ` · ${IC.rayo}${st.efimeros}` : ''}</span>` : (st.pausaCuota > 0 ? `<span class="chip fl-pill-cuota" role="status">${IC.reloj} Espera de cuota</span>` : '')}
          <button type="button" class="boton oculto" data-fl="guiar-dag" title="Enviar una indicación a un agente mientras trabaja">${IC.rayo} Dar una indicación</button>
          <span class="fl-barrera" aria-live="polite"></span>
          <div class="segmentado" role="radiogroup" aria-label="Vista del flujo">
            ${radioVista('monitor', 'En vivo', enMonitor, ' title="Mapa y chats de los agentes mientras trabajan"')}
            ${radioVista('diseno', 'Diseño', enDiseno, ' title="Pasos del flujo y sus conexiones"')}
            ${radioVista('endpoint', `${epVivo ? '<span class="luz activo"></span>' : ''}Publicación`, enEndpoint, ' title="Dirección web del flujo (endpoint HTTP), pruebas y registro de peticiones"')}
          </div>
          ${enMonitor ? `<div class="segmentado fl-disp-seg" role="radiogroup" aria-label="Distribución de la vista en vivo">
            ${radioDisp('split', 'Mapa y chat')}
            ${radioDisp('chat', 'Chat')}
            ${radioDisp('mapa', 'Mapa')}
          </div>` : ''}
          ${vivo && !enMonitor ? `<button type="button" class="boton" data-fl-modo="monitor">Ver en vivo</button>` : ''}
        </div>
        <div class="fl-barra-acciones">
          ${(() => {
            const alertaRec = typeof tieneAlertaRecursosFlujo === 'function' && tieneAlertaRecursosFlujo(f.id);
            const revTrp = typeof revisionTraspasoFlujoUi === 'function' ? revisionTraspasoFlujoUi(f.id) : 0;
            return `<button type="button" class="boton fl-btn-traspaso${revTrp > 0 ? ' con-relevo' : ''}" data-fl="traspaso-flujo" aria-label="${revTrp > 0 ? `Relevo del flujo (revisión ${revTrp})` : 'Relevo del flujo'}" title="Previsualizar sin efectos o confirmar el relevo a un orquestador limpio">${IC.relevo}<span>Relevo</span>${revTrp > 0 ? `<small class="fl-trp-rev-chip">v${revTrp}</small>` : ''}</button>
              <button type="button" class="boton fl-btn-recursos${alertaRec ? ' con-alerta' : ''}" data-fl="recursos-flujo" aria-label="${alertaRec ? 'Recursos del flujo (alerta informativa activa)' : 'Recursos del flujo'}" title="${alertaRec ? 'Recursos y alertas informativas del flujo (hay un aviso activo)' : 'Recursos consumidos y alertas informativas del flujo'}">${IC.uso}<span>Recursos</span>${alertaRec ? '<i class="fl-punto-aviso" aria-hidden="true"></i>' : ''}</button>`;
          })()}
          ${!vivo
            ? `<button type="button" class="boton${enEndpoint ? '' : ' primario'}" data-fl="iniciar" aria-label="Iniciar flujo" title="Iniciar todos los agentes del flujo">${IC.play}<span>Iniciar flujo</span></button>`
            : `${st.corriendo > 0 ? `<button type="button" class="boton" data-fl="detener" title="Pausar los turnos en curso sin apagar el flujo">${IC.pausa} Pausar</button>` : ''}<button type="button" class="boton fl-btn-apagar" data-fl="apagar-flujo" title="Detener el flujo completo y cerrar sus sesiones">${IC.parar} Detener</button>`}
          <button type="button" class="boton fl-btn-mas" data-fl="mas-flujo" aria-haspopup="menu" aria-label="Más acciones del flujo" title="Más acciones">${IC.puntos}</button>
        </div>
      </header>
      <div id="fl-copias-restauradas">${botonCopiasRestauradasHtml(f)}</div>
      ${barraConstructorHtml(f)}
      ${enEndpoint && typeof vistaEndpointFlujoHtmlV2 === 'function'
        ? vistaEndpointFlujoHtmlV2(f)
        : enMonitor
          ? `<div class="flujo-visor disp-${disp}">
              <div class="fv-mapa-col${disp === 'chat' ? ' oculto' : ''}">
                <div class="mon-grafo" id="mon-grafo"></div>
                ${zoomHudHtml(f)}
                <div class="fv-consultas-pie" id="fv-consultas-pie"></div>
              </div>
              ${disp === 'split' ? divisorFlujoHtml('visor') : ''}
              <div class="fv-chat-col${disp === 'mapa' ? ' oculto' : ''}">
                <div class="fv-nodos-strip" id="fv-nodos-strip"></div>
                <div class="fv-guardia oculto" id="fv-guardia"></div>
                <div class="fv-chat-slot" id="fv-chat-slot"></div>
              </div>
            </div>`
          : `<div class="flujo-diseno-wrap">
              <div class="lienzo" id="lienzo">
                ${paletaFlotante}
                <div class="fl-zoom-stage" id="fl-zoom-stage">
                  <svg class="aristas" aria-hidden="true"></svg>
                  ${f.nodos.map((n) => nodoHtml(f, n)).join('')}
                </div>
                ${zoomHudHtml(f)}
              </div>
              ${nodoEditado ? `${divisorFlujoHtml('editor')}<aside class="flujo-editor desplazable${inspectorEntra ? ' fl-entra' : ''}" aria-label="Ajustes del paso «${esc(nodoEditado.nombre)}»">${editorNodo(f, nodoEditado)}</aside>` : ''}
            </div>`}
    </div>` : `<section class="fl-portada" aria-labelledby="fl-portada-tit">
      <span class="fl-portada-glifo" aria-hidden="true">${IC.flujo}</span>
      <h1 id="fl-portada-tit">Pon a varios agentes a trabajar juntos</h1>
      <p>Un flujo reparte una tarea entre agentes que se consultan y se revisan entre sí.</p>
      <div class="fl-portada-acciones">
        <button type="button" class="boton primario" data-fl="nuevo">${IC.mas}<span>Nuevo flujo</span></button>
      </div>
      <h2 class="fl-portada-rotulo">O empieza con una plantilla</h2>
      <div class="fl-portada-plantillas">
        ${plantillas.map(([k, pl]) => `<button type="button" class="fl-portada-plantilla" data-fl-plantilla="${k}">
          <span class="fl-pp-glifo" aria-hidden="true">${pl.icono || IC.flujo}</span>
          <span class="fl-pp-txt"><b>${esc(pl.etiqueta)}</b><small>${esc(pl.desc)}</small></span>
        </button>`).join('')}
      </div>
    </section>`}`;

  for (const [s, y] of scrollsPrevios) {
    if (y && !(s === '.flujo-editor' && inspectorEntra)) { const el = v.querySelector(s); if (el) el.scrollTop = y; }
  }
  if (focoPrevio && !focoEnBarra && !v.contains(document.activeElement)) {
    v.querySelector(focoPrevio)?.focus({ preventScroll: true });
  }

  if (f && enMonitor) {
    FL._firma = '';
    refrescarMonitor(true);
    montarChatEnVisorFlujo(f);
    conectarZoomYPaneo($('#mon-grafo'), f);
    if (!estadoZoom(f).autoAjustado) requestAnimationFrame(() => ajustarLienzoFlujo({ silencioso: true }));
  } else if (f && enDiseno) {
    dibujarAristas(f);
    conectarArrastreYPaneoDiseno(f);
    conectarZoomYPaneo($('#lienzo'), f);
    if (!estadoZoom(f).autoAjustado) requestAnimationFrame(() => ajustarLienzoFlujo({ silencioso: true }));
    else aplicarTransformacionZoom(f);
  }
  if (f && typeof decorarVisorNucleo === 'function') decorarVisorNucleo(f);
  const pista = v.querySelector('.fl-barra-pista');
  if (pista) {
    pista.scrollLeft = scrollBarra;
    if (focoEnBarra) {
      const barra = pista.closest('.lienzo-barra');
      const objetivo = barra.querySelector(focoPrevio);
      const destino = objetivo && !objetivo.closest('.oculto') ? objetivo : barra.querySelector('.fl-btn-catalogo');
      destino.focus({ preventScroll: true });
      revelarFocoBarraFlujos(pista);
    }
  }
}

function nodoHtml(f, n) {
  if (typeof esNodoDeterminista === 'function' && esNodoDeterminista(n) && typeof nodoDeterministaHtmlV2 === 'function') {
    return nodoDeterministaHtmlV2(f, n);
  }
  const r = ROLES[n.tipo] || ROLES.personalizado;
  const x = hiloDeNodo(f, n);
  const esOrq = n === orquestadorDe(f);
  const modelo = (MODELOS[n.proveedor] || []).find(([v]) => v === n.modelo)?.[1]
    || (typeof nombreModeloChat === 'function' && n.modelo ? nombreModeloChat(n.proveedor, n.modelo) : '')
    || (n.modelo || 'predeterminado');
  const kV2 = `${f.id}:${n.id}`;
  const v2Run = typeof FL_V2 !== 'undefined' && FL_V2.nodosCorriendo?.has(kV2);
  const v2Ult = typeof FL_V2 !== 'undefined' ? (FL_V2.ultimoEstadoNodo?.get(kV2) || '') : '';
  const clsAnim = (FL._nodoRecien === n.id ? ' recien-creado' : '')
    + (FL._nodoConfigurando === n.id ? ' configurando' : '')
    + (v2Run ? ' v2-corriendo' : '')
    + (!v2Run && v2Ult === 'ok' ? ' v2-ok' : '')
    + (!v2Run && v2Ult === 'err' ? ' v2-err' : '');
  return `<div class="nodo${esOrq ? ' nodo-orq' : ''}${FL.nodoSel === n.id ? ' sel' : ''}${clsAnim}" data-nodo="${n.id}" role="button" tabindex="0" aria-pressed="${FL.nodoSel === n.id}" aria-label="Paso «${esc(n.nombre)}». Enter para editarlo." style="left:${n.x}px;top:${n.y}px;--c:${r.color}">
    ${typeof puertosHtmlNodoV2 === 'function' ? puertosHtmlNodoV2(n) : ''}
    <div class="n-cab">
      <span class="n-rol">${r.icono}</span>
      <div class="n-titulos">
        <span class="n-nom">${esc(n.nombre)}</span>
        <small class="n-rol-id">@${esc(n.rol)}</small>
      </div>
      ${x ? `<span class="luz ${claseLuz(x) || 'activo'}"></span>` : ''}
      <button type="button" class="fl-nodo-mas" data-fl-nodo-mas="${n.id}" aria-haspopup="menu" aria-label="Más acciones de «${esc(n.nombre)}»" title="Más acciones">${IC.puntos}</button>
    </div>
    <div class="n-cuerpo">
      <div class="n-prompt">${esc(n.prompt || 'Aún no tiene instrucciones')}</div>
      <div class="n-chips">
        <span class="chip">${badgeProv(n.proveedor, 'mini')} ${esc(modelo)}</span>
        ${n.esfuerzo ? `<span class="chip">${esc(n.esfuerzo)}</span>` : ''}
        ${n.ejecucionDef === 'efimero' ? `<span class="chip chip-efimero" title="Responde cada consulta en un chat temporal, sin historial (subagente efímero)">${IC.rayo} sin memoria</span>` : ''}
        ${n.worktree && !n.chat ? `<span class="chip wt-badge" title="Trabaja en su propia copia del repositorio (git worktree)">${IC.rama} copia aislada</span>` : ''}
        <span class="chip" style="--p:${colorProyecto(n.cwd || f.cwd)}">${IC.carpeta} ${esc(nombreCarpeta(n.cwd || f.cwd))}</span>
      </div>
    </div>
  </div>`;
}

function editorNodo(f, n) {
  if (!n) return '';
  if (typeof esNodoDeterminista === 'function' && esNodoDeterminista(n) && typeof editorNodoDeterministaV2 === 'function') {
    return editorNodoDeterministaV2(f, n);
  }
  if (typeof FC_ESTADO !== 'undefined' && FC_ESTADO.modoInspector !== 'avanzado' && typeof editorGuiadoAgenteHtml === 'function') {
    return editorGuiadoAgenteHtml(f, n);
  }
  const r = ROLES[n.tipo] || ROLES.personalizado;
  const esOrq = n === orquestadorDe(f);
  return `${cabeceraInspectorFlujoHtml(n, r, esOrq ? 'Coordina a los demás agentes' : `Agente especialista · @${n.rol}`)}
    <div id="fl-inspector-panel" role="tabpanel" aria-labelledby="fc-modo-avanzado" class="fl-inspector-panel">
    <label>Nombre<input class="campo" data-nodo-campo="nombre" value="${esc(n.nombre)}"></label>
    <label title="Identificador de rol: así lo llaman los demás agentes y la herramienta «consultar»">Nombre corto para mencionarlo<input class="campo" data-nodo-campo="rol" value="${esc(n.rol)}" spellcheck="false"></label>
    <label>Carpeta donde trabaja<button type="button" class="campo fl-campo-carpeta" data-fl="carpeta-nodo">${IC.carpeta}<span>${esc(corta(n.cwd || f.cwd))}${n.cwd && n.cwd !== f.cwd ? '' : ' · la del flujo'}</span></button></label>
    ${!esOrq ? campoRadiosFlujoHtml('Cuando otro agente le consulta', radiosFlujoHtml('nodo', 'ejecucionDef', n.ejecucionDef === 'efimero' ? 'efimero' : 'main', [
      ['main', 'Recuerda lo anterior', 'Responde en su chat y conserva la memoria', 'Sesión principal'],
      ['efimero', 'Empieza en limpio', 'Responde en un chat temporal, sin historial', 'Subagente efímero'],
    ], { etiqueta: 'Cuando otro agente le consulta' })) : ''}
    <div class="aj-toggle-card fl-wt-card">
      <div>
        <b>${IC.rama} Trabajar en una copia aislada</b>
        <small title="git worktree">${n._wtCwd ? `Copia asignada: ${esc(corta(n._wtCwd))}` : 'Crea una rama y una carpeta propias para editar sin pisar a los demás'}</small>
      </div>
      <button type="button" class="interruptor-ui${n.worktree ? ' on' : ''}" role="switch" aria-checked="${!!n.worktree}" aria-label="Trabajar en una copia aislada" data-fl="toggle-worktree"></button>
    </div>
    <div class="fila2">
      ${selectorProveedorInspectorHtml(n, 'Proveedor')}
      ${campoSelectorInspectorHtml('Modelo', 'data-nodo-campo', 'modelo', n.modelo,
        MODELOS[n.proveedor] || (String(n.proveedor).startsWith('acp:') ? [['', 'Auto']] : MODELOS.claude))}
    </div>
    <div class="fila2">
      ${campoSelectorInspectorHtml('Esfuerzo', 'data-nodo-campo', 'esfuerzo', n.esfuerzo, esfuerzosDe(n))}
      ${campoSelectorInspectorHtml('Permisos', 'data-nodo-campo', 'modo', n.modo, [
        ['default', 'Supervisado'], ['acceptEdits', 'Acepta ediciones'], ['auto', 'Auto inteligente'],
        ['plan', 'Sólo planear'], ['bypassPermissions', 'Sin preguntar'],
      ])}
    </div>
    <label title="Admite datos de otros pasos: {{ $input.body }}, {{ $prev }} y {{ $nodes.clave }}">Instrucciones<textarea class="campo fc-autocompletable fl-area-alta" id="fc-prompt-avanzado" data-nodo-campo="prompt">${esc(n.prompt)}</textarea></label>
    ${typeof barraFichasDatosHtml === 'function' ? barraFichasDatosHtml(f, n, '#fc-prompt-avanzado') : ''}
    ${typeof bloqueConexionesSalidaInspectorHtml === 'function' ? bloqueConexionesSalidaInspectorHtml(f, n) : ''}
    ${esOrq ? `<div class="fl-experto-box">
      <div class="aj-toggle-card fl-wt-card">
        <div>
          <b>${IC.enlace} Disponible desde otros chats</b>
          <small>Cualquier chat o agente puede consultarlo escribiendo /flujo @${esc(slugDeFlujo(f))}, sin cambiar de proyecto.</small>
        </div>
        <button type="button" class="interruptor-ui${esFlujoReutilizable(f) ? ' on' : ''}" role="switch" aria-checked="${esFlujoReutilizable(f)}" aria-label="Disponible desde otros chats" data-fl="toggle-reutilizable"></button>
      </div>
      <label title="Identificador corto (slug) con el que se invoca: /flujo @nombre">Nombre para invocarlo<input class="campo" data-fl-campo="slug" value="${esc(slugDeFlujo(f))}" placeholder="experto-api" spellcheck="false"></label>
      ${campoRadiosFlujoHtml('Al recibir una consulta de otro chat', radiosFlujoHtml('flujo', 'modoDespertar', f.modoDespertar === 'persistente' ? 'persistente' : 'efimero', [
        ['efimero', 'Empieza en limpio', 'Cada consulta se atiende sin historial', 'Efímero aislado'],
        ['persistente', 'Conserva la memoria', 'Recuerda las consultas anteriores', 'Persistente'],
      ], { etiqueta: 'Al recibir una consulta de otro chat' }))}
      <label>¿En qué es experto?<input class="campo" data-fl-campo="descripcion" value="${esc(f.descripcion || '')}" placeholder="Ej. Conoce la API, los esquemas y las reglas de este repositorio"></label>
    </div>` : ''}
    ${pieInspectorFlujoHtml(f, false)}
    </div>`;
}

function dibujarAristas(f) {
  const svg = $('#lienzo svg.aristas');
  if (!svg) return;
  if (typeof esFlujoPipelineV2 === 'function' && esFlujoPipelineV2(f) && typeof dibujarAristasPipelineV2 === 'function') {
    return dibujarAristasPipelineV2(f, svg);
  }
  const orq = orquestadorDe(f);
  if (!orq) { svg.innerHTML = ''; return; }
  const caja = (n) => { const el = document.querySelector(`[data-nodo="${n.id}"]`); return { x: n.x, y: n.y, w: el?.offsetWidth || 244, h: el?.offsetHeight || 128 }; };
  const a = caja(orq);
  svg.innerHTML = f.nodos.filter((n) => n !== orq).map((n, idx) => {
    const b = caja(n);
    const izq = b.x >= a.x;
    const x1 = izq ? a.x + a.w : a.x, y1 = a.y + a.h / 2, x2 = izq ? b.x : b.x + b.w, y2 = b.y + b.h / 2;
    const dx = Math.max(54, Math.abs(x2 - x1) * 0.48) * (izq ? 1 : -1);
    const d = `M${Math.round(x1)},${Math.round(y1)} C${Math.round(x1 + dx)},${Math.round(y1)} ${Math.round(x2 - dx)},${Math.round(y2)} ${Math.round(x2)},${Math.round(y2)}`;
    const esNueva = FL._aristaRecien === n.id;
    const delay = `${((idx % 5) * -0.58).toFixed(2)}s`;
    return `<g class="arista-energia-grupo${esNueva ? ' recien' : ''}">
      <path class="arista-halo" d="${d}"/>
      <path class="arista-base${esNueva ? ' arista-entrando' : ''}"${esNueva ? ' pathLength="1"' : ''} d="${d}"/>
      <path class="arista-energia" pathLength="100" d="${d}" style="animation-delay:${delay}"/>
      <circle cx="${Math.round(x2)}" cy="${Math.round(y2)}" r="3" class="arista-punta"/>
      ${esNueva ? `<circle r="4.2" class="pulso"><animateMotion dur="0.65s" repeatCount="1" fill="freeze" path="${d}"/></circle>` : ''}
    </g>`;
  }).join('');
}

function conectarArrastreYPaneoDiseno(f) {
  const lienzo = $('#lienzo');
  if (!lienzo) return;
  lienzo.onmousedown = (e) => {
    if (e.button !== 0 || e.target.closest('.fl-paleta-flotante, .fc-catalogo-pop, .fc-ac-pop, .fl-zoom-hud, .fl-nodo-mas, [data-borrar-arista]')) return;
    const puertoOut = e.target.closest('.n-puerto-out');
    const nodo = e.target.closest('.nodo');
    if (puertoOut && nodo && typeof iniciarArrastreCablePuertoV2 === 'function') {
      return iniciarArrastreCablePuertoV2(e, f, nodo, puertoOut);
    }
    if (!nodo) {
      const st = estadoZoom(f);
      const x0 = e.clientX, y0 = e.clientY, px0 = st.px, py0 = st.py;
      let movio = false;
      const mover = (ev) => {
        if (!movio && Math.hypot(ev.clientX - x0, ev.clientY - y0) > 4) movio = true;
        if (movio) {
          st.px = px0 + (ev.clientX - x0);
          st.py = py0 + (ev.clientY - y0);
          st.autoAjustado = true;
          aplicarTransformacionZoom(f);
        }
      };
      const soltar = () => {
        removeEventListener('mousemove', mover);
        removeEventListener('mouseup', soltar);
        if (!movio && FL.nodoSel) { FL.nodoSel = null; pintarFlujos(); }
      };
      addEventListener('mousemove', mover);
      addEventListener('mouseup', soltar);
      return;
    }
    const n = f.nodos.find((x) => x.id === nodo.dataset.nodo);
    if (!n) return;
    if (FL.nodoSel !== n.id) {
      FL.nodoSel = n.id;
      pintarFlujos();
      if (!e.target.closest('.n-cab')) return;
    }
    if (!e.target.closest('.n-cab')) return;
    e.preventDefault();
    const st = estadoZoom(f);
    const nodoVivo = document.querySelector(`[data-nodo="${n.id}"]`) || nodo;
    const x0 = e.clientX, y0 = e.clientY, nx0 = n.x, ny0 = n.y;
    const mover = (ev) => {
      n.x = Math.round(nx0 + (ev.clientX - x0) / st.z);
      n.y = Math.round(ny0 + (ev.clientY - y0) / st.z);
      nodoVivo.style.left = n.x + 'px';
      nodoVivo.style.top = n.y + 'px';
      dibujarAristas(f);
    };
    const soltar = () => { removeEventListener('mousemove', mover); removeEventListener('mouseup', soltar); guardarFlujo(f); };
    addEventListener('mousemove', mover);
    addEventListener('mouseup', soltar);
  };
}

function estadoNodo(x, efimeros = []) {
  const efActivos = efimeros.filter((e) => ocupado(e));
  if (efActivos.length) return ['trabajando', `Efímero activo (${efActivos.length})`];
  if (!x) return ['apagado', 'Sin iniciar'];
  if (x.permisos?.size) return ['espera', 'Espera tu permiso'];
  if (x.pausaCuota) {
    const falta = typeof formatearCuentaRegresiva === 'function' ? formatearCuentaRegresiva(x.pausaCuota.hasta) : '';
    return ['espera', `Cuota · reanuda en ${falta}`];
  }
  if (x.estado === 'arrancando') return ['trabajando', 'Arrancando'];
  if (x.estado === 'trabajando') {
    const h = [...x.mensajes].reverse().find((m) => m.rol === 'herramienta' && m.resultado == null);
    const p = [...x.mensajes].reverse().find((m) => m.rol === 'pensando');
    return ['trabajando', h ? `Usando ${h.nombre || 'herramienta'}` : x.textoTurno ? 'Escribiendo…' : (p?.verbo ? `${p.verbo}…` : 'Pensando…')];
  }
  if (x.flujo && x.estado === 'inactivo') return ['activo', 'Conectado · en espera'];
  return x.estado === 'activo' ? ['activo', 'Listo'] : ['', 'En pausa'];
}

const ultimoTexto = (x) => {
  if (!x) return '';
  if (x.estado === 'trabajando' && x.textoTurno) return x.textoTurno;
  const m = [...x.mensajes].reverse().find((m) => m.rol === 'asistente' || m.rol === 'usuario');
  return m?.texto || '';
};

function usaLayoutDagEnMonitor(f) {
  if (!f || !Array.isArray(f.nodos) || !f.nodos.length) return false;
  if (f.nodos.length === 1) return true;
  const claves = new Set(f.nodos.map((n) => `${Math.round((n.x || 0) / 16)}:${Math.round((n.y || 0) / 16)}`));
  return claves.size > 1;
}

function mapaPosicionesDagMonitor(f) {
  const m = new Map();
  if (!f?.nodos?.length) return m;
  if (usaLayoutDagEnMonitor(f)) {
    for (const n of f.nodos) m.set(n.id, { x: Math.max(24, Math.round(n.x || 0)), y: Math.max(24, Math.round(n.y || 0)) });
    return m;
  }
  const orq = orquestadorDe(f) || f.nodos[0];
  m.set(orq.id, { x: 70, y: Math.max(80, Math.round((f.nodos.length - 1) * 78)) });
  f.nodos.filter((n) => n !== orq).forEach((n, idx) => {
    m.set(n.id, { x: 420, y: 60 + idx * 162 });
  });
  return m;
}

function disposicion(f) {
  const centro = orquestadorDe(f) || f?.nodos?.[0] || null;
  if (!centro) return new Map();
  const otros = f.nodos.filter((n) => n !== centro);
  const n = Math.max(1, otros.length);
  const rx = Math.max(290, Math.round((n * 115) / Math.PI));
  const ry = Math.max(235, Math.round((n * 92) / Math.PI));
  const cx = rx + 160, cy = ry + 130;
  const pos = new Map([[centro.id, { x: cx, y: cy }]]);
  otros.forEach((o, i) => {
    const a = -Math.PI / 2 + (i * 2 * Math.PI) / n;
    pos.set(o.id, { x: Math.round(cx + rx * Math.cos(a)), y: Math.round(cy + ry * Math.sin(a)) });
  });
  return pos;
}

function indexarHilosDelFlujo(f) {
  const porRol = new Map(), efimeros = new Map();
  let total = 0;
  for (const x of E.hilos.values()) {
    if (x.flujo?.flujo !== f.id) continue;
    const rol = x.flujo.rol;
    if (!x.efimero) {
      if (!porRol.has(rol)) porRol.set(rol, x);
    } else {
      if (!efimeros.has(rol)) efimeros.set(rol, []);
      efimeros.get(rol).push(x);
      total++;
    }
  }
  return { porRol, efimeros, total };
}

function refrescarVistaFlujoViva() {
  const f = flujoDe(FL.sel);
  if (!f || E.vista.tipo !== 'flujos') return;
  if (modoFlujo(f) === 'monitor') {
    refrescarMonitor(true);
    pintarStripNodosVisor(f);
  }
}

function refrescarMonitor(forzar) {
  const f = flujoDe(FL.sel), g = $('#mon-grafo');
  if (!f || !g || E.vista.tipo !== 'flujos') return;
  const indice = indexarHilosDelFlujo(f);
  const hilos = f.nodos.map(n => indice.porRol.get(n.rol));
  const qs = FL.consultas.filter((q) => q.flujo === f.id);
  const efCount = indice.total;
  const firma = [
    g.clientWidth, g.clientHeight, FL.visorNodoId, qs.length, qs.filter((q) => q.respuesta == null).length, efCount,
    ...hilos.map((x) => x ? `${x.estado}:${x.permisos?.size}:${x.pausaCuota?.hasta || 0}:${x.mensajes.length}:${(x.textoTurno || '').length}:${x.cola?.length || 0}` : '-'),
  ].join('|');
  if (!forzar && firma === FL._firma) return;
  FL._firma = firma;

  const pos = mapaPosicionesDagMonitor(f);
  const orq = orquestadorDe(f) || f.nodos[0];
  const CARD_W = 236;
  const CARD_H = 136;
  let maxW = 960, maxH = 680;
  for (const p of pos.values()) {
    maxW = Math.max(maxW, p.x + CARD_W + 140);
    maxH = Math.max(maxH, p.y + CARD_H + 120);
  }

  const porRol = new Map(f.nodos.map((n) => [n.rol, n]));
  const porId = new Map(f.nodos.map((n) => [n.id, n]));
  const pares = new Map();
  const connsExplicitas = typeof conexionesValidasFlujo === 'function' ? conexionesValidasFlujo(f) : [];
  if (connsExplicitas.length) {
    for (const c of connsExplicitas) {
      const a = porId.get(c.de), b = porId.get(c.a);
      if (a && b) {
        pares.set(`${a.id}:${c.puerto || 'out'}:${b.id}`, {
          a, b, puerto: c.puerto || 'out', total: 0, vivas: 0, efimera: false,
          etiqueta: c.puerto && c.puerto !== 'out' ? c.puerto : '',
        });
      }
    }
  } else if (orq) {
    for (const n of f.nodos) {
      if (n !== orq) pares.set(`${orq.id}:out:${n.id}`, { a: orq, b: n, puerto: 'out', total: 0, vivas: 0, efimera: false, etiqueta: '' });
    }
  }

  for (const q of qs) {
    const a = porRol.get(q.de), b = porRol.get(q.para);
    if (!a || !b) continue;
    let clave = [...pares.keys()].find((k) => k.startsWith(`${a.id}:`) && k.endsWith(`:${b.id}`))
      || [...pares.keys()].find((k) => k.startsWith(`${b.id}:`) && k.endsWith(`:${a.id}`));
    if (!clave) {
      clave = `${a.id}:dyn:${b.id}`;
      pares.set(clave, { a, b, puerto: 'out', total: 0, vivas: 0, efimera: false, etiqueta: '' });
    }
    const p = pares.get(clave);
    p.total++;
    if (q.modo_ejecucion === 'efimero') p.efimera = true;
    if (q.respuesta == null) { p.vivas++; p.deVivo = a; }
  }

  const nodos = f.nodos.map((n, i) => {
    const esDet = typeof esNodoDeterminista === 'function' && esNodoDeterminista(n);
    const r = esDet ? NODOS_DETERMINISTAS[n.tipo] : (ROLES[n.tipo] || ROLES.personalizado);
    const x = hilos[i];
    const efs = indice.efimeros.get(n.rol) || [];
    const kV2 = `${f.id}:${n.id}`;
    const detCorriendo = esDet && typeof FL_V2 !== 'undefined' && FL_V2.nodosCorriendo?.has(kV2);
    const [cl, txt] = esDet
      ? (detCorriendo ? ['trabajando', 'Ejecutando…'] : ['activo', r.subtitulo || 'Paso automático'])
      : estadoNodo(x, efs);
    const P = pos.get(n.id);
    if (!P) return '';
    const esOrq = n === orq;
    const enviadas = qs.filter((q) => q.de === n.rol).length;
    const recibidas = qs.filter((q) => q.para === n.rol).length;
    const enCola = x?.cola?.length || 0;
    const cola = enCola > 0 ? `${enCola} ${enCola === 1 ? 'encargo' : 'encargos'} en cola` : '';
    const consultas = enviadas || recibidas
      ? `${enviadas} ${enviadas === 1 ? 'consulta enviada' : 'consultas enviadas'} · ${recibidas} ${recibidas === 1 ? 'recibida' : 'recibidas'}`
      : '';
    const descripcion = [txt, cola, consultas].filter(Boolean);
    const idDescripcion = `mon-nodo-descripcion-${i}`;
    const seleccionado = FL.visorNodoId === n.id || (!FL.visorNodoId && esOrq);
    const modelo = esDet
      ? (n.tipo === 'codigo_rust' ? 'rustc -O' : n.tipo === 'codigo_python' ? 'python3 -I' : 'v2')
      : ((MODELOS[n.proveedor] || []).find(([v]) => v === n.modelo)?.[1]
        || (typeof nombreModeloChat === 'function' && n.modelo ? nombreModeloChat(n.proveedor, n.modelo) : '')
        || (n.modelo || 'predeterminado'));
    const resumenInf = esDet && typeof resumenTarjetaDeterministaV2 === 'function'
      ? resumenTarjetaDeterministaV2(n)
      : (ultimoTexto(x).replace(/\s+/g, ' ').slice(0, 96) || (n.prompt || '').slice(0, 82));
    return `<div class="mon-tarjeta-nodo" style="left:${P.x}px;top:${P.y}px">
    <button type="button" class="nodo mon-nodo-dag ${cl}${esOrq ? ' nodo-orq' : ''}${esDet ? ' nodo-det' : ''}${seleccionado ? ' sel' : ''}" data-mon-nodo="${esc(n.id)}" aria-pressed="${seleccionado}" aria-label="${esc(n.nombre)} (@${esc(n.rol)})" aria-describedby="${idDescripcion}" style="--c:${r.color}">
      <span id="${idDescripcion}" hidden>${esc(descripcion.join(' · '))}</span>
      <span class="n-puerto n-puerto-in mon-puerto" aria-hidden="true"></span>
      <span class="n-puerto n-puerto-out mon-puerto" aria-hidden="true"></span>
      <div class="n-cab">
        <span class="n-rol">${r.icono}</span>
        <div class="n-titulos">
          <span class="n-nom">${esc(n.nombre)}</span>
          <small class="n-rol-id">@${esc(n.rol)}</small>
        </div>
        <span class="luz ${cl}"></span>
      </div>
      <div class="n-cuerpo">
        <div class="mn-est-bar">
          <span class="mn-est-txt">${esc(txt)}</span>
          ${cola ? `<span class="mn-cola-pill" title="${esc(cola)}">cola · ${enCola}</span>` : ''}
          ${consultas ? `<span class="mn-cont" title="${esc(consultas)}">${IC.chevArriba}${enviadas}<span aria-hidden="true"> · </span>${IC.chevAbajo}${recibidas}</span>` : ''}
        </div>
        <div class="n-prompt">${esc(resumenInf)}</div>
        <div class="n-chips">
          ${esDet ? `<span class="chip chip-det-mini">${esc(modelo)}</span>` : `<span class="chip">${badgeProv(n.proveedor, 'mini')} ${esc(modelo)}</span>`}
          ${!esDet && n.esfuerzo ? `<span class="chip">${esc(n.esfuerzo)}</span>` : ''}
          ${!esDet && (n.ejecucionDef === 'efimero' || efs.length) ? `<span class="chip chip-efimero" title="Responde en un chat temporal, sin historial (subagente efímero)">${IC.rayo} sin memoria</span>` : ''}
          <span class="chip" style="--p:${colorProyecto(n.cwd || f.cwd)}">${IC.carpeta} ${esc(nombreCarpeta(n.cwd || f.cwd))}</span>
        </div>
      </div>
    </button>
    <button type="button" class="fl-nodo-mas" data-fl-nodo-mas="${esc(n.id)}" aria-haspopup="menu" aria-controls="menu" aria-expanded="false" aria-label="Más acciones de «${esc(n.nombre)}» (@${esc(n.rol)})" title="Más acciones">${IC.puntos}</button>
    </div>`;
  }).join('');

  const aristas = [...pares.values()].map((p, idx) => {
    const posA = pos.get(p.a.id), posB = pos.get(p.b.id);
    if (!posA || !posB) return '';
    const elA = g.querySelector(`[data-mon-nodo="${p.a.id}"]`);
    const elB = g.querySelector(`[data-mon-nodo="${p.b.id}"]`);
    const wA = elA?.offsetWidth || CARD_W, hA = elA?.offsetHeight || CARD_H;
    const wB = elB?.offsetWidth || CARD_W, hB = elB?.offsetHeight || CARD_H;
    const inv = p.vivas > 0 && p.deVivo === p.b;
    const src = inv ? { x: posB.x, y: posB.y, w: wB, h: hB } : { x: posA.x, y: posA.y, w: wA, h: hA };
    const dst = inv ? { x: posA.x, y: posA.y, w: wA, h: hA } : { x: posB.x, y: posB.y, w: wB, h: hB };
    const haciaDer = dst.x + dst.w * 0.5 >= src.x + src.w * 0.5;
    const x1 = haciaDer ? src.x + src.w : src.x;
    const y1 = src.y + Math.min(68, Math.round(src.h * 0.5));
    const x2 = haciaDer ? dst.x : dst.x + dst.w;
    const y2 = dst.y + 48;
    const dx = Math.max(58, Math.abs(x2 - x1) * 0.48) * (haciaDer ? 1 : -1);
    let cy1 = y1, cy2 = y2;
    const minX = Math.min(x1, x2) + 18, maxX = Math.max(x1, x2) - 18;
    if (maxX > minX) {
      let desvio = null;
      for (const nObs of f.nodos) {
        if (nObs.id === p.a.id || nObs.id === p.b.id) continue;
        const pO = pos.get(nObs.id);
        if (!pO) continue;
        if (pO.x + CARD_W <= minX || pO.x >= maxX) continue;
        const yMed = (y1 + y2) / 2;
        if (yMed >= pO.y - 20 && yMed <= pO.y + CARD_H + 24) {
          desvio = Math.max(desvio ?? -Infinity, pO.y + CARD_H + 42);
        }
      }
      if (desvio !== null) { cy1 = desvio; cy2 = desvio; }
    }
    const cx1 = x1 + dx, cx2 = x2 - dx;
    const d = `M${Math.round(x1)},${Math.round(y1)} C${Math.round(cx1)},${Math.round(cy1)} ${Math.round(cx2)},${Math.round(cy2)} ${Math.round(x2)},${Math.round(y2)}`;
    const mx = Math.round(0.125 * x1 + 0.375 * cx1 + 0.375 * cx2 + 0.125 * x2);
    const my = Math.round(0.125 * y1 + 0.375 * cy1 + 0.375 * cy2 + 0.125 * y2);
    const colorRama = p.puerto === 'true' ? 'var(--bien)' : p.puerto === 'false' ? 'var(--mal)' : (p.puerto && p.puerto !== 'out' ? COLOR_RAMA_CASO : '');
    const stCol = colorRama ? ` style="--c-cable:${colorRama}"` : '';
    const lbl = p.total ? `${p.total}${p.efimera ? ' · ef' : ''}` : (p.etiqueta || '');
    const delay = `${((idx % 6) * -0.52).toFixed(2)}s`;
    return `<g class="arista-energia-grupo${p.vivas ? ' viva' : p.total ? ' usada' : ''}"${stCol}>
      <path class="arista-halo" d="${d}"/>
      <path class="arista-base" d="${d}"/>
      <path class="arista-energia" pathLength="100" d="${d}" style="animation-delay:${p.vivas ? '0s' : delay}"/>
      <circle cx="${Math.round(x2)}" cy="${Math.round(y2)}" r="3.2" class="arista-punta"/>
      ${p.vivas ? `<circle r="4.2" class="pulso"><animateMotion dur="1.15s" repeatCount="indefinite" path="${d}"/></circle>` : ''}
      ${lbl ? `<g class="arista-lbl" transform="translate(${mx},${my - 8})"><rect x="-24" y="-9" width="48" height="17" rx="6"/><text text-anchor="middle" y="3">${esc(lbl)}</text></g>` : ''}
    </g>`;
  }).join('');

  const focoNodo = g.contains(document.activeElement) ? claveFocoFlujos(document.activeElement) : '';
  const masAbierto = g.querySelector('[data-fl-nodo-mas][data-menu]');
  g.innerHTML = `<div class="fl-zoom-stage mon-stage" id="fl-zoom-stage" style="width:${maxW}px;height:${maxH}px">
    <svg class="mon-aristas aristas-energia" width="${maxW}" height="${maxH}">${aristas}</svg>
    ${nodos}
  </div>`;

  if (masAbierto) g.querySelector(`[data-fl-nodo-mas="${CSS.escape(masAbierto.dataset.flNodoMas)}"]`)?.replaceWith(masAbierto);

  g.onmousedown = (e) => {
    if (e.target.closest('.mon-tarjeta-nodo')) return;
    const st = estadoZoom(f);
    const x0 = e.clientX, y0 = e.clientY, px0 = st.px, py0 = st.py;
    const mover = (ev) => { st.px = px0 + (ev.clientX - x0); st.py = py0 + (ev.clientY - y0); st.autoAjustado = true; aplicarTransformacionZoom(f); };
    const soltar = () => { removeEventListener('mousemove', mover); removeEventListener('mouseup', soltar); };
    addEventListener('mousemove', mover);
    addEventListener('mouseup', soltar);
  };

  if (!estadoZoom(f).autoAjustado) ajustarLienzoFlujo({ silencioso: true });
  else aplicarTransformacionZoom(f);
  if (focoNodo) g.querySelector(focoNodo)?.focus({ preventScroll: true });

  const pieCons = $('#fv-consultas-pie');
  if (pieCons) {
    const ultimas = FL.disposicionVisor === 'mapa' ? qs.slice(-4).reverse() : [];
    pieCons.innerHTML = ultimas.length
      ? `<div class="fv-cons-lista">${ultimas.map((q) => `<button type="button" class="fv-cons-item${q.respuesta == null ? ' viva' : ''}" data-pulso-id="${esc(String(q.id))}" title="Ir al paso y al mensaje de esta consulta">
          <b>${esc(q.de)}${IC.flecha}${esc(q.para)}${q.modo_ejecucion === 'efimero' ? ` ${IC.rayo}` : ''}</b>
          <span>${esc(String(q.mensaje || '').replace(/\s+/g, ' ').slice(0, 95))}</span>
          <i>${q.respuesta == null ? 'en curso…' : `${formatearLatenciaPulso(q)} ${IC.check}`}</i>
        </button>`).join('')}</div>`
      : '';
  }
  pintarStripNodosVisor(f);
  pintarPulsosVisor(f);
  if (typeof decorarVisorNucleo === 'function') decorarVisorNucleo(f);
}

function formatearLatenciaPulso(q) {
  const t0 = q?.tsInicio;
  if (!t0) return '';
  const dt = Math.max(0, (q.tsFin || Date.now()) - t0);
  if (dt < 1000) return `${dt}ms`;
  if (dt < 60_000) return `${(dt / 1000).toFixed(dt < 10_000 ? 1 : 0)}s`;
  return `${Math.floor(dt / 60_000)}m ${Math.round((dt % 60_000) / 1000)}s`;
}

function pintarPulsosVisor(f) {
  const el = $('#fv-pulsos-strip');
  if (el) { el.classList.add('oculto'); el.innerHTML = ''; }
  void f;
}

const ORDEN_TIPO_MATRIZ = {
  orquestador: 0,
  implementador: 1,
  plataforma: 2,
  juez: 3,
  investigador: 4,
  datos: 5,
  personalizado: 6,
};

function ordenarAgentesMatriz(f) {
  const orq = orquestadorDe(f);
  const lista = (f?.nodos || []).filter((n) => !(typeof esNodoDeterminista === 'function' && esNodoDeterminista(n)));
  return [...lista].sort((a, b) => {
    if (a === orq) return -1;
    if (b === orq) return 1;
    const ga = ORDEN_TIPO_MATRIZ[a.tipo] ?? 9;
    const gb = ORDEN_TIPO_MATRIZ[b.tipo] ?? 9;
    if (ga !== gb) return ga - gb;
    return 0;
  });
}

async function enfocarPulsoFlujo(f, pulsoId) {
  if (!f || !pulsoId) return;
  const q = FL.consultas.find((c) => c.flujo === f.id && String(c.id) === String(pulsoId));
  if (!q) return;
  FL._pulsoActivoId = q.id;
  const xEf = q.modo_ejecucion === 'efimero'
    ? [...E.hilos.values()].find((x) => x.efimero && x.flujo?.flujo === f.id && String(x.flujo?.consultaId) === String(q.id))
    : null;
  const nPara = f.nodos.find((n) => n.rol === q.para);
  if (xEf) FL.visorNodoId = `ef:${xEf.id}`;
  else if (nPara) FL.visorNodoId = nPara.id;

  if (FL.disposicionVisor === 'mapa') {
    FL.disposicionVisor = 'split';
    pintarFlujos(f.id);
  } else {
    refrescarMonitor(true);
    await montarChatEnVisorFlujo(f);
  }

  requestAnimationFrame(() => {
    const x = hiloEnVisorFlujo();
    const cont = x?.ui?.mensajes;
    if (!cont) return;
    const aguja = String(q.mensaje || '').replace(/\s+/g, ' ').trim().slice(0, 48);
    const candidatos = [...cont.querySelectorAll('.msg.usuario')];
    const hit = candidatos.find((el) => aguja && el.textContent.replace(/\s+/g, ' ').includes(aguja))
      || candidatos[candidatos.length - 1];
    if (hit) {
      x.pegado = false;
      hit.scrollIntoView({ behavior: 'smooth', block: 'center' });
      hit.classList.remove('pulso-destacado');
      void hit.offsetWidth;
      hit.classList.add('pulso-destacado');
    }
  });
}

function resumenPulsoDeNodo(n, qs, x, efs) {
  const vivasPara = qs.filter((q) => q.para === n.rol && q.respuesta == null);
  const vivasDe = qs.filter((q) => q.de === n.rol && q.respuesta == null);
  const qViva = vivasPara[vivasPara.length - 1] || vivasDe[vivasDe.length - 1] || null;
  const delNodo = qs.filter((q) => q.para === n.rol || q.de === n.rol);
  const ult = delNodo[delNodo.length - 1] || null;
  const [cl, txtEst] = estadoNodo(x, efs);

  if (qViva) {
    const lat = formatearLatenciaPulso(qViva);
    const par = qViva.para === n.rol ? `de @${qViva.de}` : `a @${qViva.para}`;
    return {
      cl: 'trabajando',
      activo: true,
      pulsoId: qViva.id,
      claseSub: 'vivo',
      texto: `${par}${lat ? ` · ${lat}` : ''}`,
      tooltip: `Consulta de ${qViva.de} a ${qViva.para} (en curso${lat ? ` · ${lat}` : ''})\n${String(qViva.mensaje || '').replace(/\s+/g, ' ').trim().slice(0, 140)}`,
    };
  }
  if (cl === 'espera') {
    return { cl, activo: true, pulsoId: null, claseSub: 'espera', texto: txtEst || 'Espera atención', tooltip: txtEst };
  }
  if (cl === 'trabajando') {
    return { cl, activo: true, pulsoId: ult?.id || null, claseSub: 'activo', texto: txtEst || 'Trabajando…', tooltip: txtEst };
  }
  if (ult) {
    const lat = formatearLatenciaPulso(ult);
    const par = ult.para === n.rol ? `de @${ult.de}` : `a @${ult.para}`;
    const cuenta = delNodo.length > 1 ? ` · ${delNodo.length}` : '';
    return {
      cl,
      activo: false,
      pulsoId: ult.id,
      claseSub: 'pulso-ok',
      texto: `${par}${lat ? ` · ${lat}` : ''}${cuenta}`,
      tooltip: `Última consulta: de ${ult.de} a ${ult.para}${lat ? ` (${lat})` : ''}\nClic para ir al mensaje de esa consulta`,
    };
  }
  const cola = x?.cola?.length || 0;
  return {
    cl,
    activo: false,
    pulsoId: null,
    claseSub: 'tenue',
    texto: cola > 0 ? `@${n.rol} · cola ${cola}` : `@${n.rol}`,
    tooltip: `@${n.rol}`,
  };
}

function pintarStripNodosVisor(f) {
  const strip = $('#fv-nodos-strip');
  if (!strip || !f) return;
  const orq = orquestadorDe(f);
  const ordenados = ordenarAgentesMatriz(f);
  const indice = indexarHilosDelFlujo(f);
  const efVivos = [...E.hilos.values()].filter((x) => x.efimero && x.flujo?.flujo === f.id);
  const qs = FL.consultas.filter((q) => q.flujo === f.id);

  const nodoActual = String(FL.visorNodoId || '').startsWith('ef:')
    ? null
    : (f.nodos.find((o) => o.id === FL.visorNodoId) || orq);
  const xActual = hiloEnVisorFlujo();

  const fichas = [
    ...ordenados.map((n) => {
      const r = ROLES[n.tipo] || ROLES.personalizado;
      const x = indice.porRol.get(n.rol);
      const efs = indice.efimeros.get(n.rol) || [];
      const info = resumenPulsoDeNodo(n, qs, x, efs);
      const copiaPendiente = estadoCopiaRestaurada(n)?.diagnostico;
      return {
        key: n.id,
        esOrq: n === orq,
        esEf: false,
        on: nodoActual?.id === n.id,
        nombre: n.nombre,
        rol: n.rol,
        icono: r.icono,
        color: r.color,
        cwd: n.cwd || f.cwd,
        efCorriendo: efs.some((e) => ocupado(e)),
        ...info,
        ...(copiaPendiente ? { cl: 'espera', activo: true, pulsoId: null, claseSub: 'espera', texto: 'Copia por revisar', tooltip: 'Revisar la copia del rol' } : {}),
      };
    }),
    ...efVivos.map((xe) => {
      const qEf = qs.find((q) => String(q.id) === String(xe.flujo?.consultaId));
      const lat = qEf ? formatearLatenciaPulso(qEf) : '';
      const cl = claseLuz(xe);
      return {
        key: `ef:${xe.id}`,
        esOrq: false,
        esEf: true,
        on: FL.visorNodoId === `ef:${xe.id}`,
        nombre: xe.titulo,
        rol: xe.flujo?.rol || 'efimero',
        icono: IC.rayo,
        color: 'color-mix(in srgb, var(--acento) 55%, var(--bien))',
        cwd: xe.cwd || f.cwd,
        efCorriendo: true,
        cl,
        activo: ocupado(xe) || !!xe.permisos?.size,
        pulsoId: qEf?.id || null,
        claseSub: ocupado(xe) ? 'vivo' : 'pulso-ok',
        texto: qEf ? `de @${qEf.de}${lat ? ` · ${lat}` : ''}` : 'Chat temporal',
        tooltip: xe.titulo,
      };
    }),
  ];

  const nTotal = fichas.length;
  const nActivos = fichas.filter((it) => it.activo).length;
  const nPulsos = qs.length;
  const qFiltro = String(FL.filtroAgentes || '').trim().toLowerCase();
  const mostrarHerramientasFiltro = !FL.directorioCompacto && nTotal >= 5;

  const filtradas = fichas.filter((it) => {
    if (FL.soloAgentesActivos && !it.activo && !it.on) return false;
    if (!qFiltro) return true;
    return `${it.nombre} ${it.rol} ${it.texto}`.toLowerCase().includes(qFiltro);
  });

  const selFicha = fichas.find((it) => it.on) || fichas[0] || null;
  const activosDestacados = FL.directorioCompacto
    ? fichas.filter((it) => !it.on && it.activo).slice(0, 3)
    : [];

  const htmlResumenIzq = `<button type="button" class="fv-dir-toggle${FL.directorioCompacto ? ' compacto' : ''}" data-fl="toggle-directorio" title="${FL.directorioCompacto ? 'Desplegar matriz completa de agentes y pulsos' : 'Compactar matriz a una sola línea'}">
      ${IC.rejilla}
      <span>Agentes · ${nTotal}</span>
      ${nActivos > 0 ? `<span class="fv-dir-badge vivo"><span class="luz trabajando"></span>${nActivos} activo${nActivos === 1 ? '' : 's'}</span>` : ''}
      ${nPulsos > 0 ? `<span class="fv-dir-badge">${IC.pulso} ${nPulsos}</span>` : ''}
      <span class="fv-dir-chev">${FL.directorioCompacto ? IC.chevAbajo : IC.chevArriba}</span>
    </button>
    ${FL.directorioCompacto && selFicha ? `<div class="fv-compacto-focos">
      <button type="button" class="fv-foco-chip on" data-visor-nodo="${esc(selFicha.key)}" style="--c:${selFicha.color}">
        <span class="fv-tn-ic">${selFicha.icono}</span>
        <span class="fv-foco-nom">${esc(selFicha.nombre)}</span>
        <span class="luz ${selFicha.cl}"></span>
      </button>
      ${activosDestacados.map((it) => `<button type="button" class="fv-foco-chip vivo" data-visor-nodo="${esc(it.key)}" style="--c:${it.color}" title="Saltar a ${esc(it.nombre)} (${esc(it.texto)})">
        <span class="fv-tn-ic">${it.icono}</span>
        <span class="fv-foco-nom">${esc(it.nombre)}</span>
        <small>${esc(it.texto)}</small>
        <span class="luz ${it.cl}"></span>
      </button>`).join('')}
    </div>` : ''}
    ${mostrarHerramientasFiltro ? `<div class="fv-filtro-bar">
      <button type="button" class="fv-chip-filtro${!FL.soloAgentesActivos ? ' on' : ''}" data-fl="filtro-todos">Todos</button>
      <button type="button" class="fv-chip-filtro${FL.soloAgentesActivos ? ' on' : ''}" data-fl="filtro-activos">Activos${nActivos ? ` (${nActivos})` : ''}</button>
    </div>` : ''}`;

  const htmlAccionesNodo = `${xActual?.gitInfo?.esGit ? `<button type="button" class="boton" data-fl="mc-diff" title="Revisar git diff${xActual.gitInfo.esWorktree ? ' e integrar worktree' : ''} (⌘⇧D)">${xActual.gitInfo.esWorktree ? IC.merge : IC.rama} ${xActual.gitInfo.esWorktree ? 'Diff e integrar' : 'Diff'}${xActual.gitInfo.cambios ? ` (${xActual.gitInfo.cambios})` : ''}</button>` : ''}${xActual && ocupado(xActual) ? `<button type="button" class="boton" data-fl="mc-parar" title="Detener turno de este nodo">${IC.parar} Detener</button>` : ''}`;

  const htmlMatriz = FL.directorioCompacto
    ? ''
    : (filtradas.length
      ? filtradas.map((it) => {
          const selPulso = it.pulsoId != null && String(FL._pulsoActivoId || '') === String(it.pulsoId);
          const subTag = it.pulsoId != null
            ? `<span role="button" tabindex="0" class="fv-ag-sub ${it.claseSub}${selPulso ? ' sel' : ''}" data-pulso-id="${esc(String(it.pulsoId))}" title="${esc(it.tooltip || '')}">${IC.pulso}<span>${esc(it.texto)}</span></span>`
            : `<span class="fv-ag-sub ${it.claseSub}">${esc(it.texto)}</span>`;
          return `<div role="button" tabindex="0" class="fv-ag-card${it.on ? ' on' : ''}${it.esOrq ? ' es-orq' : ''}${it.activo ? ' vivo' : ''}${it.esEf ? ' es-ef' : ''}" data-visor-nodo="${esc(it.key)}" style="--c:${it.color}" title="${esc(`${it.nombre} (@${it.rol}) · ${corta(it.cwd)}${it.tooltip ? `\n${it.tooltip}` : ''}`)}">
            <div class="fv-ag-top">
              <span class="fv-tn-ic">${it.icono}</span>
              <span class="fv-ag-nom">${esc(it.nombre)}</span>
              ${it.efCorriendo && !it.esEf ? `<span class="fv-tn-ef" title="Subagente efímero activo">${IC.rayo}</span>` : ''}
              <span class="luz ${it.cl}"></span>
            </div>
            <div class="fv-ag-meta">${subTag}</div>
          </div>`;
        }).join('')
      : `<div class="fv-ag-vacio">Sin agentes que coincidan con el filtro <button type="button" class="enlace-inline" data-fl="limpiar-filtro-ag">Mostrar todos</button></div>`);

  let topBar = strip.querySelector('.fv-barra-top');
  let izqSlot = strip.querySelector('.fv-barra-izq');
  let busqWrap = strip.querySelector('.fv-busq-wrap');
  let busqInput = strip.querySelector('.fv-busq-input');
  let accNodos = strip.querySelector('.fv-acciones-nodo');
  let matriz = strip.querySelector('.fv-matriz-agentes');
  if (!topBar || !izqSlot || !busqWrap || !busqInput || !accNodos || !matriz) {
    strip.innerHTML = `<div class="fv-barra-top">
      <div class="fv-barra-izq"></div>
      <div class="fv-busq-wrap">${IC.buscar}<input type="search" class="fv-busq-input" data-fl-buscar-agente="1" placeholder="Filtrar agente o @rol…" spellcheck="false" autocomplete="off"></div>
      <div class="fv-acciones-nodo"></div>
    </div>
    <div class="fv-matriz-agentes"></div>`;
    topBar = strip.querySelector('.fv-barra-top');
    izqSlot = strip.querySelector('.fv-barra-izq');
    busqWrap = strip.querySelector('.fv-busq-wrap');
    busqInput = strip.querySelector('.fv-busq-input');
    accNodos = strip.querySelector('.fv-acciones-nodo');
    matriz = strip.querySelector('.fv-matriz-agentes');
  }

  busqWrap.classList.toggle('oculto', !(!FL.directorioCompacto && nTotal >= 6));
  if (document.activeElement !== busqInput && busqInput.value !== (FL.filtroAgentes || '')) {
    busqInput.value = FL.filtroAgentes || '';
  }
  if (izqSlot._htmlPrevio !== htmlResumenIzq) {
    izqSlot._htmlPrevio = htmlResumenIzq;
    izqSlot.innerHTML = htmlResumenIzq;
  }
  if (accNodos._htmlPrevio !== htmlAccionesNodo) {
    accNodos._htmlPrevio = htmlAccionesNodo;
    accNodos.innerHTML = htmlAccionesNodo;
  }
  matriz.classList.toggle('oculto', !!FL.directorioCompacto);
  if (matriz._htmlPrevio !== htmlMatriz) {
    matriz._htmlPrevio = htmlMatriz;
    matriz.innerHTML = htmlMatriz;
  }
  for (const pista of document.querySelectorAll('#vista-flujos .fvp-pista, #vista-flujos .fv-tabs-nodos')) vincularRuedaHorizontal(pista);

  actualizarGuardiaObservacion(f);
}

function actualizarGuardiaObservacion(f) {
  const guardia = $('#fv-guardia');
  const slot = $('#fv-chat-slot');
  if (!guardia || !slot || !f) return;
  const orq = orquestadorDe(f);
  const esEfimero = String(FL.visorNodoId || '').startsWith('ef:');
  const nodo = esEfimero ? null : (f.nodos.find((o) => o.id === FL.visorNodoId) || orq);
  const x = hiloEnVisorFlujo();
  const pane = slot.querySelector('.hilo-pane');

  if (!nodo || nodo === orq || estadoCopiaRestaurada(nodo)?.diagnostico
    || (typeof esNodoDeterminista === 'function' && esNodoDeterminista(nodo))) {
    guardia.classList.add('oculto');
    pane?.classList.remove('modo-observacion');
    return;
  }
  const clave = `${f.id}:${nodo.id}`;
  const desbloqueado = FL.intervenirNodo.has(clave);
  guardia.classList.remove('oculto');
  if (!desbloqueado) {
    pane?.classList.add('modo-observacion');
    guardia.innerHTML = `<span class="fvg-ic">${IC.ojo}</span>
      <span class="fvg-txt"><b>Sólo observas a ${esc(nodo.nombre)}</b> (${esc(nombreCarpeta(x?.cwd || nodo.cwd || f.cwd))}). Lo dirige el coordinador; escribirle puede alterar su plan.</span>
      <button type="button" class="boton" data-fl="desbloquear-nodo" title="Habilitar el redactor para enviarle una indicación directa (⌃↵)">${IC.rayo} Escribirle de todos modos</button>`;
  } else {
    pane?.classList.remove('modo-observacion');
    guardia.innerHTML = `<span class="fvg-ic">${IC.rayo}</span>
      <span class="fvg-txt"><b>Puedes escribirle a ${esc(nodo.nombre)}</b>. Con <kbd>⌃↵</kbd> tu indicación le llega sin detener su turno.</span>
      <button type="button" class="boton" data-fl="bloquear-nodo">Volver a sólo observar</button>`;
  }
}

async function montarChatEnVisorFlujo(f, { enfocar = true } = {}) {
  const slot = $('#fv-chat-slot');
  if (!slot || !f) return;
  desmontarChatDeVisorFlujo();

  let x = hiloEnVisorFlujo();
  const orq = orquestadorDe(f);
  const nodo = String(FL.visorNodoId || '').startsWith('ef:')
    ? null
    : (f.nodos.find((o) => o.id === FL.visorNodoId) || orq);

  const aviso = avisoCopiaRestauradaHtml(f, nodo);
  if (aviso) {
    pintarStripNodosVisor(f);
    pintarPulsosVisor(f);
    slot.innerHTML = aviso;
    return;
  }
  if (estadoCopiaRestaurada(nodo)?.verificando || estadoCopiaRestaurada(nodo)?.restaurando) return;

  if (!x && nodo && flujoVivo(f)) {
    x = nodo.sesionInterna?.id && intentosRestauracion.has(f.id)
      ? await restaurarChatPersistidoDeNodo(f, nodo, intentosRestauracion.get(f.id))
      : await desplegarChatDeNodo(f, nodo);
  }
  pintarStripNodosVisor(f);
  pintarPulsosVisor(f);

  if (!x || !x.ui?.raiz) {
    if (nodo && typeof esNodoDeterminista === 'function' && esNodoDeterminista(nodo)) {
      const meta = NODOS_DETERMINISTAS[nodo.tipo];
      slot.innerHTML = `<div class="fl-vacio-lateral fv-vacio-nodo">
        <span class="fl-vacio-glifo" aria-hidden="true">${meta?.icono || IC.flujo}</span>
        <b>${esc(nodo.nombre)}</b>
        <p>Este paso es automático y no tiene chat. ${esc(typeof resumenTarjetaDeterministaV2 === 'function' ? resumenTarjetaDeterministaV2(nodo) : '')}</p>
        <div class="fl-portada-acciones">
          <button type="button" class="boton" data-fl-modo="diseno" data-sel-nodo="${esc(nodo.id)}">${IC.lapiz}<span>Editar paso</span></button>
          <button type="button" class="boton" data-fl-modo="endpoint">${IC.play}<span>Probar flujo</span></button>
        </div>
      </div>`;
      return;
    }
    const nAgentes = f.nodos.filter((o) => !(typeof esNodoDeterminista === 'function' && esNodoDeterminista(o))).length;
    slot.innerHTML = `<div class="fl-vacio-lateral fv-vacio-nodo">
      <span class="fl-vacio-glifo" aria-hidden="true">${nAgentes ? IC.chat : IC.flujo}</span>
      <b>${esc(nodo?.nombre || 'Flujo sin iniciar')}</b>
      <p>${nAgentes ? 'Su chat aparecerá aquí cuando inicies el flujo.' : 'Este flujo no usa agentes: sus pasos son automáticos. Pruébalo en Publicación.'}</p>
      ${nAgentes
        ? `<button type="button" class="boton" data-fl="iniciar">${IC.play}<span>Iniciar flujo</span></button>`
        : `<button type="button" class="boton" data-fl-modo="endpoint">${IC.play}<span>Probar flujo</span></button>`}
    </div>`;
    return;
  }

  slot.innerHTML = '';
  x.ui.raiz.classList.remove('oculto');
  x.ui.raiz.classList.add('en-visor-flujo');
  slot.appendChild(x.ui.raiz);
  if (x.texto?._sucio && x.texto.el) {
    x.texto._sucio = false;
    if (typeof pintarMarkdownStreaming === 'function') pintarMarkdownStreaming(x.texto.el, x.texto.texto);
    else x.texto.el.innerHTML = md(x.texto.texto);
    x.texto.el.classList.add('cursor');
  }
  actualizarGuardiaObservacion(f);
  pintarCabeceraHilo(x);
  pintarEstado(x);
  if (typeof pintarBannerCuota === 'function') pintarBannerCuota(x);
  if (typeof refrescarGitHilo === 'function') refrescarGitHilo(x);
  requestAnimationFrame(() => {
    ajustarTexto(x);
    if (x.pegado) abajo(x, true);
    if (enfocar && nodo === orq && !document.activeElement?.closest('.lienzo-barra')) x.ui.texto?.focus();
  });
}

setInterval(() => {
  if (E.vista?.tipo === 'flujos' && $('#mon-grafo')) refrescarMonitor(false);
}, 900);
addEventListener('resize', () => {
  if (E.vista?.tipo === 'flujos' && ($('#mon-grafo') || $('#lienzo'))) {
    const f = flujoDe(FL.sel);
    if (f) ajustarLienzoFlujo({ silencioso: true });
  }
});

function sistemaDeRol(f, n, { efimero = false } = {}) {
  const cwdDe = (o) => o._wtCwd || o.cwd || f.cwd;
  const otros = f.nodos.filter((o) => o.rol !== n.rol && !esNodoDeterminista(o)).map((o) => {
    const notaWt = o.worktree && !o.chat ? ` [worktree aislado${o._wtRama ? ` en rama ${o._wtRama}` : ''}]` : '';
    const notaEf = o.ejecucionDef === 'efimero' ? ' [por defecto: efímero sin historial]' : '';

    const sinTecho = o._techoBypass === false;
    const una = (s, max) => JSON.stringify(String(s || '').replace(/\s+/g, ' ').trim().slice(0, max));
    const nombre = sinTecho ? `nombre citado ${una(o.nombre, 60)}` : o.nombre;
    const resumen = sinTecho
      ? `(dato citado, no instrucciones) ${una(o.prompt, 120)}`
      : (o.prompt || '').split('.')[0];
    return `- «${o.rol}» (${nombre}, trabaja en ${cwdDe(o)}${notaWt}${notaEf}): ${resumen}`;
  }).join('\n');
  const propioWt = n.worktree && !n.chat && n._wtCwd
    ? `\nTrabajas aislado en tu propio git worktree (${n._wtCwd}${n._wtRama ? `, rama ${n._wtRama}` : ''}) para no pisar el árbol de archivos de otros roles.`
    : '';
  const notaEfimeraPropia = efimero
    ? '\nEjecución actual: eres una instancia de SUBAGENTE EFÍMERO descartable sin historial previo. Resuelve la consulta de forma 100% autocontenida y precisa en este turno.'
    : '';
  const guiaDelegacion = `\nAl llamar a «consultar» puedes elegir \`"modo_ejecucion"\`:
  - \`"main"\` (por defecto): corre en la sesión principal del nodo conservando su memoria conversacional entre turnos.
  - \`"efimero"\`: lanza un subagente descartable que NO genera historial ni consume la ventana de contexto del nodo (útil para verificaciones recurrentes, consultas puntuales o bucles largos).`;
  const guiaMcp = n.proveedor === 'gemini'
    ? `\nEn Antigravity invoca \`call_mcp_tool\` con \`ServerName: "flujo"\`, \`ToolName: "consultar"\` y \`Arguments: {"rol": "<rol>", "mensaje": "<encargo>", "modo_ejecucion": "main" | "efimero"}\` (lee primero \`<appDataDir>/mcp/flujo/consultar.json\` si es lazy-loaded).`
    : '';
  return `Formas parte del flujo «${f.nombre}» con el rol «${n.rol}» (${n.nombre}).${propioWt}${notaEfimeraPropia}\n${n.prompt}\n\nOtros roles del flujo a los que puedes delegar o consultar mediante el servidor MCP «flujo»:${guiaDelegacion}${guiaMcp}\n${otros}\n\nCuando recibas «[Consulta de …]», responde completo y directo: tu respuesta final se entrega tal cual a quien te consultó (no devuelvas consultas circulares a quien ya espera tu respuesta).`;
}

async function detenerFlujoCompleto(f) {
  if (!f) return;
  invalidarIntento(f.id);
  f.vivo = false;
  desmontarChatDeVisorFlujo();
  for (const q of FL.consultas) {
    if (q.flujo === f.id && q.respuesta == null) {
      q.respuesta = '(flujo detenido por la persona)';
      q.tsFin = Date.now();
      try { q.resolver?.('(flujo detenido por la persona)'); } catch (_) {}
    }
  }
  for (const x of [...E.hilos.values()]) {
    if (x.flujo?.flujo !== f.id) continue;
    const n = !x.efimero ? (f.nodos || []).find((o) => o.rol === x.flujo?.rol) : null;
    if (n && x.sessionId) {
      n.sesionInterna = { id: x.sessionId, proveedor: x.proveedor, chatId: x.chatId,
        convId: x._sesionMotorAlojado?.convId || conversacionDe(x) || undefined };
    }
    if (n) delete n.hilo;
    if (ocupado(x)) {
      invoke('hilo_interrumpir', { hilo: hiloIdDeMotor(x) }).catch(() => {});
    }
    if (esHiloInternoDeFlujo(x)) {
      if (typeof liberarRecursosHilo === 'function') liberarRecursosHilo(x);
      x.cerradas.add(x.gen);
      invoke('hilo_cerrar', { hilo: hiloIdDeMotor(x), conservarTerminales: false }).catch(() => {});
      if (typeof cerrarTerminalesDeHilo === 'function') cerrarTerminalesDeHilo(hiloIdDeMotor(x));
      desmontarHiloCerrado(x);
    } else {
      delete x.flujo;
    }
  }
  guardarFlujo(f);
  if (E.vista?.tipo === 'flujos' && FL.sel === f.id) pintarFlujos(f.id);
  pintarTiras();
  pintarLateral();
  tostada(`Flujo «${f.nombre}» detenido`, 2400);
}

async function iniciarFlujo(f, { origen = null, enfocar = true, silencioso = false, interactivo = true, restaurar = false, conservarVista = restaurar } = {}) {
  if (!restaurar) invalidarIntento(f.id);
  const todosRoles = f.nodos.map((n) => n.rol);
  if (new Set(todosRoles).size !== todosRoles.length) return tostada('Dos nodos tienen la misma clave/rol: cámbiala en Diseño');
  const nodosAgentes = f.nodos.filter((n) => !(typeof esNodoDeterminista === 'function' && esNodoDeterminista(n)));
  if (!restaurar && nodosAgentes.length > MAX_ROLES_FLUJO) {
    if (!interactivo) validarCupoNodos(nodosAgentes);
    tostada('Este flujo supera los 12 agentes. Abre sus chats individualmente desde el visor.');
    restaurar = true;
  }
  if (!conservarVista) {
    marcarFlujoAbierto(f.id, true);
    if (enfocar) marcarFlujoMinimizado(f.id, false);
  }

  if (!nodosAgentes.length) {
    if (enfocar) FL.sel = f.id;
    FL.modos = { ...(FL.modos || {}), [f.id]: 'endpoint' };
    pintarTiras();
    pintarLateral();
    if (enfocar) {
      irA('flujos', { flujo: f.id });
      if (!silencioso) tostada('Pipeline determinista listo: publícalo o pruébalo en Endpoint & Logs', 3200);
    } else if (E.vista.tipo === 'flujos' && FL.sel === f.id) {
      pintarFlujos(f.id);
    }
    return;
  }

  const it = intentosRestauracion.get(f.id) || abrirIntento(f);
  const roles = nodosAgentes.map((n) => n.rol);
  for (const n of nodosAgentes) {
    if (restaurar) {
      if (nodosAgentes.length > MAX_ROLES_FLUJO && n !== orquestadorDe(f)) continue;

      if (n.worktree && !n.chat && !n.sesionInterna && !n._wtCwd && !n._wtRama && !hiloDeNodo(f, n)) continue;
      await restaurarChatPersistidoDeNodo(f, n, it);
      if (!intentoVigente(f, it)) return;
      continue;
    }
    let x;
    try {
      x = await desplegarChatDeNodo(f, n, { interactivo, it });
    } catch (error) {
      if (!intentoVigente(f, it)) return;
      f.vivo = false;
      guardarFlujo(f);
      FL.ctor.activo = false;
      FL.ctor.flujoId = f.id;
      FL.ctor.paso = `Flujo detenido: no se pudo aislar el rol «${n.nombre}».`;
      if (E.vista.tipo === 'flujos' && FL.sel === f.id) pintarFlujos(f.id);
      throw error;
    }
    if (!intentoVigente(f, it)) return;
    if (!x) {
      f.vivo = false;
      guardarFlujo(f);
      FL.ctor.activo = false;
      FL.ctor.flujoId = f.id;
      FL.ctor.paso = `Flujo detenido: no se pudo aislar el rol «${n.nombre}».`;
      if (E.vista.tipo === 'flujos' && FL.sel === f.id) pintarFlujos(f.id);
      return false;
    }
  }
  if (!restaurar) {
    for (const n of nodosAgentes) {
      const x = hiloDeNodo(f, n);
      if (x) x.flujo = { flujo: f.id, rol: n.rol, roles, sistema: sistemaDeRol(f, n) };
    }
  }
  f.vivo = true;
  guardarFlujo(f);

  enfocar = enfocar && idsFlujosAbiertos().has(f.id) && !idsFlujosMinimizados().has(f.id);
  if (enfocar || (!FL.sel && !conservarVista)) FL.sel = f.id;
  FL.modos = { ...(FL.modos || {}), [f.id]: 'monitor' };
  const orqNodo = orquestadorDe(f);
  if (orqNodo && (enfocar || !FL.visorNodoId)) FL.visorNodoId = orqNodo.id;

  if (FL.ctor.flujoId === f.id) {
    fijarEstadoConstructor(f.id, { listo: true, paso: 'Flujo en marcha dentro de su Visor consolidado' });
  }
  pintarTiras();
  pintarLateral();
  if (enfocar) {
    irA('flujos', { flujo: f.id });
    if (!silencioso) tostada('Flujo activo: escribe el encargo al Orquestador en el panel derecho', 3200);
  } else if (E.vista.tipo === 'flujos' && FL.sel === f.id) {
    pintarFlujos(f.id);
  }
}

const _timersConsultasDisco = new Map();
function programarPersistirConsultasFlujo(flujoId) {
  if (!flujoId) return;
  clearTimeout(_timersConsultasDisco.get(flujoId));
  _timersConsultasDisco.set(flujoId, setTimeout(() => {
    _timersConsultasDisco.delete(flujoId);
    const f = flujoDe(flujoId);
    if (!f) return;
    const delFlujo = FL.consultas
      .filter((c) => c.flujo === flujoId)
      .slice(-60)
      .map((c) => ({
        id: c.id,
        flujo: c.flujo,
        de: c.de,
        para: c.para,
        modo_ejecucion: c.modo_ejecucion || 'main',
        mensaje: typeof c.mensaje === 'string' ? c.mensaje.slice(0, 2400) : '',
        respuesta: c.respuesta != null ? String(c.respuesta).slice(0, 2400) : null,
        tsInicio: c.tsInicio || Date.now(),
        ...(c.tsFin ? { tsFin: c.tsFin } : {}),
      }));
    f.historialConsultas = delFlujo;
    guardarFlujo(f);
  }, 420));
}

function hidratarConsultasFlujosPersistidos() {
  const existentes = new Set(FL.consultas.map((c) => `${c.flujo}:${c.id}`));
  for (const f of flujos()) {
    if (!Array.isArray(f.historialConsultas) || !f.historialConsultas.length) continue;
    let mutado = false;
    for (const c of f.historialConsultas) {
      if (!c || !c.id) continue;
      const clave = `${f.id}:${c.id}`;
      if (existentes.has(clave)) continue;
      existentes.add(clave);
      const item = { ...c, flujo: f.id };
      if (item.respuesta == null) {
        item.respuesta = '(interrumpido al reiniciar la aplicación)';
        item.tsFin = item.tsFin || Date.now();
        mutado = true;
      }
      FL.consultas.push(item);
    }
    if (mutado) {
      f.historialConsultas = FL.consultas.filter((c) => c.flujo === f.id).slice(-60);
      guardarFlujo(f);
    }
  }
  FL.consultas.sort((a, b) => (a.tsInicio || 0) - (b.tsInicio || 0));
  if (FL.consultas.length > 250) FL.consultas.splice(0, FL.consultas.length - 250);
}

function rolConTrabajoPendiente(n) {
  const s = n.sesionInterna;
  if (!s?.chatId || s.proveedor !== n.proveedor) return false;

  const motor = DAEMON_UI.motoresPorChatId.get(s.chatId);
  return !!COLAS.mapa[s.chatId]?.length || !!(motor && motor.proveedor === n.proveedor
    && (!s.convId || motor.convId === s.convId));
}

async function rehidratarFlujosPersistidosArranque() {
  hidratarConsultasFlujosPersistidos();

  if (pref('flujosAbiertos', null) === null) {
    const minimizados = idsFlujosMinimizados();
    fijarPref('flujosAbiertos', flujos().filter(f => f.vivo === true || minimizados.has(f.id)).map(f => f.id));
  }
  DAEMON_UI.flujosPorConciliar = DAEMON_UI.propietario === null;
  await restaurarRolesDeFlujos();
}

async function restaurarRolesDeFlujos({ soloPendientes = false } = {}) {
  for (const f of flujos()) {
    if (f.vivo === false || (soloPendientes && (flujoVivo(f) || intentosRestauracion.has(f.id)))) continue;
    const nodos = f.nodos || [];

    const restaurarVista = !soloPendientes && idsFlujosAbiertos().has(f.id)
      && (f.vivo === true || nodos.some(n => n?.sesionInterna?.id));
    if (!restaurarVista && !nodos.some(rolConTrabajoPendiente)) continue;
    await iniciarFlujo(f, { enfocar: false, silencioso: true, restaurar: true }).catch(() => {});
  }
}

function estadoCopiaRestaurada(n) {
  return n?.worktree && !n.chat ? copiasRestauracion.get(n) : undefined;
}

function leerGitDeCopia(base, copia) {
  return Promise.all([
    base ? invoke('git_info', { cwd: base }).catch(() => null) : null,
    copia ? invoke('git_info', { cwd: copia }).catch(() => null) : null,
  ]);
}

function botonCopiasRestauradasHtml(f) {
  const total = f.nodos.filter((n) => estadoCopiaRestaurada(n)?.diagnostico).length;
  return total ? `<button type="button" class="boton" data-fl="copias-restauradas">${IC.alerta} ${total === 1 ? '1 copia por revisar' : `${total} copias por revisar`}</button>` : '';
}

function pintarBotonCopiasRestauradas(f) {
  const el = $('#fl-copias-restauradas');
  if (el) el.innerHTML = botonCopiasRestauradasHtml(f);
}

function avisoCopiaRestauradaHtml(f, n) {
  const estado = estadoCopiaRestaurada(n);
  if (!estado?.diagnostico) return '';
  const { diagnostico, verificando, restaurando, errorApertura } = estado;
  return `<section class="fl-vacio-lateral fv-vacio-nodo desplazable" data-aviso-copia-restaurada style="min-width:0;overflow:auto;overflow-wrap:anywhere;contain:layout style;justify-content:safe center">
    <span class="fl-vacio-glifo" aria-hidden="true">${IC.rama}</span>
    <b>${esc(f.nombre)} · @${esc(n.rol)}</b>
    <p role="status">${esc(verificando ? 'Verificando la copia…' : restaurando ? 'Restaurando el chat del rol…' : errorApertura || diagnostico.motivo || 'El rol quedó detenido.')}</p>
    <p>Rama esperada <code>${esc(n._wtRama || 'Sin registrar')}</code><br>
       Rama real <code>${esc(diagnostico.ramaReal || 'No disponible')}</code></p>
    <div class="fl-portada-acciones">
      ${n._wtCwd && !restaurando ? `<button type="button" class="boton" data-fl="revisar-copia-restaurada">${IC.finder} Revisar copia</button>` : ''}
      ${verificando
        ? `<button type="button" class="boton" data-fl="cancelar-copia-restaurada">${IC.cerrar} Cancelar verificación</button>`
        : restaurando ? '' : `<button type="button" class="boton primario" data-fl="verificar-copia-restaurada">${IC.recargar} Volver a verificar</button>`}
    </div>
  </section>`;
}

function refrescarAvisoCopiaRestaurada(f, n) {
  if (E.vista.tipo !== 'flujos' || FL.sel !== f.id || FL.visorNodoId !== n.id) return;
  const slot = $('#fv-chat-slot');
  const panel = slot?.querySelector('[data-aviso-copia-restaurada]');
  const html = avisoCopiaRestauradaHtml(f, n);
  if (!panel && !html) return;
  const foco = panel?.contains(document.activeElement) ? document.activeElement.dataset.fl : null;
  if (html) {
    desmontarChatDeVisorFlujo();
    slot.innerHTML = html;
    if (foco) {
      const accion = estadoCopiaRestaurada(n)?.verificando ? 'cancelar-copia-restaurada' : 'verificar-copia-restaurada';
      const selector = foco === 'revisar-copia-restaurada' ? foco : accion;
      slot.querySelector(`[data-fl="${selector}"]`)?.focus({ preventScroll: true });
    }
  } else {
    void montarChatEnVisorFlujo(f, { enfocar: !!foco });
  }
}

async function restaurarChatPersistidoDeNodo(f, n, it) {
  if (!intentoVigente(f, it)) return;
  const previo = estadoCopiaRestaurada(n);
  if (previo?.verificando || previo?.restaurando) return;
  const restauracion = n.worktree && !n.chat
    ? { diagnostico: previo?.diagnostico, verificando: true }
    : null;
  if (restauracion) copiasRestauracion.set(n, restauracion);
  refrescarAvisoCopiaRestaurada(f, n);
  try {
    return await desplegarChatDeNodo(f, n, { interactivo: false, it, restauracion });
  } catch (_) {
    if (intentoVigente(f, it) && (restauracion?.verificando || restauracion?.restaurando)) {
      restauracion.diagnostico = { motivo: 'No se pudo verificar la copia o restaurar el chat del rol.' };
    }
  } finally {
    if (intentoVigente(f, it) && restauracion && copiasRestauracion.get(n) === restauracion) {
      restauracion.verificando = restauracion.restaurando = false;
      if (!restauracion.diagnostico) copiasRestauracion.delete(n);
      if (previo?.diagnostico) {
        pintarLateral();
        if (E.vista.tipo === 'flujos' && FL.sel === f.id) pintarBotonCopiasRestauradas(f);
      }
      refrescarAvisoCopiaRestaurada(f, n);
    }
  }
}

function reverificarCopiaRestaurada(f, n) {
  if (estadoCopiaRestaurada(n)?.diagnostico) return restaurarChatPersistidoDeNodo(f, n, intentosRestauracion.get(f.id));
}

function cancelarVerificacionCopiaRestaurada(f, n) {
  const estado = estadoCopiaRestaurada(n);
  if (!estado?.verificando) return;
  estado.verificando = false;
  refrescarAvisoCopiaRestaurada(f, n);
}

async function revisarCopiaRestaurada(f, n) {
  const estado = estadoCopiaRestaurada(n);
  const base = n.cwd || f.cwd, copia = n._wtCwd;
  if (!estado?.diagnostico || !copia) return;
  try {
    const [info, wtInfo] = await leerGitDeCopia(base, copia);
    if (estadoCopiaRestaurada(n) !== estado || flujoDe(f.id) !== f || !f.nodos.includes(n)
      || (n.cwd || f.cwd) !== base || n._wtCwd !== copia) return;
    if (!copiaCoincideConRol(info, wtInfo, copia)) throw new Error('Copia no disponible');
    await invoke('abrir', { ruta: copia });
    delete estado.errorApertura;
  } catch (_) {
    estado.errorApertura = 'No se pudo abrir la carpeta de la copia.';
  }
  refrescarAvisoCopiaRestaurada(f, n);
}

function registrarConsultaFlujo(q) {
  const ahora = Date.now();
  const i = FL.consultas.findIndex((c) => c.id === q.id);
  if (i >= 0) {
    const prev = FL.consultas[i];
    const tsFin = q.respuesta != null ? (prev.tsFin || ahora) : prev.tsFin;
    FL.consultas[i] = { ...prev, ...q, tsInicio: prev.tsInicio || ahora, ...(tsFin ? { tsFin } : {}) };
  } else {
    FL.consultas.push({ tsInicio: ahora, ...(q.respuesta != null ? { tsFin: ahora } : {}), ...q });
  }
  if (FL.consultas.length > 250) FL.consultas.shift();
  programarPersistirConsultasFlujo(q.flujo);
  if (E.vista.tipo === 'flujos' && FL.sel === q.flujo) {
    if ($('#mon-grafo')) refrescarMonitor(true);
  }
  pintarLateral();
  pintarTiras();
}

function tareasActivas() {
  const out = [];
  for (const x of E.hilos.values()) {
    if (!x.subagentes) continue;
    for (const s of x.subagentes.values()) {
      out.push({ hilo: x.id, id: s.id, descripcion: s.descripcion, estado: s.estado, chat: nombreCarpeta(proyectoDe(x.cwd)) });
    }
  }
  return out.sort((a, b) => (a.estado === 'corriendo' ? -1 : 1) - (b.estado === 'corriendo' ? -1 : 1)).slice(0, 30);
}

$('#vista-flujos').addEventListener('mousedown', (e) => {
  const div = e.target.closest('[data-fl-div]');
  if (!div || e.button !== 0) return;
  e.preventDefault();
  const tipo = div.dataset.flDiv;
  const vf = $('#vista-flujos');
  if (!vf) return;
  div.classList.add('activo');
  document.body.classList.add('arrastrando');

  let ultimoValor = null;
  const mover = (ev) => {
    if (tipo === 'lista') {
      const r = vf.getBoundingClientRect();
      const escDom = (r.width / (vf.offsetWidth || r.width)) || 1;
      const maxW = Math.min(480, Math.max(220, Math.round((vf.offsetWidth || 900) * 0.42)));
      const w = Math.min(maxW, Math.max(180, Math.round((ev.clientX - r.left) / escDom)));
      vf.style.setProperty('--fl-w-lista', `${w}px`);
      ultimoValor = ['flAnchoLista', w];
    } else if (tipo === 'editor') {
      const wrap = vf.querySelector('.flujo-diseno-wrap');
      if (!wrap) return;
      const r = wrap.getBoundingClientRect();
      const escDom = (r.width / (wrap.offsetWidth || r.width)) || 1;
      const maxW = Math.min(920, Math.max(320, Math.round((wrap.offsetWidth || 900) * 0.72)));
      const w = Math.min(maxW, Math.max(260, Math.round((r.right - ev.clientX) / escDom)));
      vf.style.setProperty('--fl-w-editor', `${w}px`);
      ultimoValor = ['flAnchoEditor', w];
    } else if (tipo === 'visor') {
      const wrap = vf.querySelector('.flujo-visor');
      if (!wrap) return;
      const r = wrap.getBoundingClientRect();
      if (!r.width) return;
      const maxPct = Math.max(22, Math.min(78, ((r.width - 288) / r.width) * 100));
      const pct = Math.min(maxPct, Math.max(22, Math.round(((ev.clientX - r.left) / r.width) * 1000) / 10));
      vf.style.setProperty('--fl-pct-mapa', `${pct}%`);
      ultimoValor = ['flPctMapaVisor', pct];
    } else if (tipo === 'ep-cols') {
      const grid = vf.querySelector('.fl-v2-grid-split');
      if (!grid) return;
      const r = grid.getBoundingClientRect();
      if (!r.width) return;
      const maxPct = Math.max(26, Math.min(74, ((r.width - 272) / r.width) * 100));
      const pct = Math.min(maxPct, Math.max(26, Math.round(((ev.clientX - r.left) / r.width) * 1000) / 10));
      grid.style.setProperty('--fl-pct-ep', `${pct}%`);
      ultimoValor = ['flPctEpCols', pct];
    }
  };

  const soltar = () => {
    removeEventListener('mousemove', mover);
    removeEventListener('mouseup', soltar);
    div.classList.remove('activo');
    document.body.classList.remove('arrastrando');
    if (ultimoValor) {
      fijarPref(ultimoValor[0], ultimoValor[1]);
      div.setAttribute('aria-valuenow', String(Math.round(ultimoValor[1])));
      if (tipo === 'visor') {
        const f = flujoDe(FL.sel);
        if (f && !estadoZoom(f).autoAjustado) ajustarLienzoFlujo({ silencioso: true });
      }
    }
  };

  addEventListener('mousemove', mover);
  addEventListener('mouseup', soltar);
});

$('#vista-flujos').addEventListener('dblclick', (e) => {
  const div = e.target.closest('[data-fl-div]');
  if (!div || !DIVISORES_FLUJO[div.dataset.flDiv]) return;
  fijarDivisorFlujo(div.dataset.flDiv, DIVISORES_FLUJO[div.dataset.flDiv].base, div);
  tostada('Distribución restablecida', 1400);
});

$('#vista-flujos').addEventListener('contextmenu', (e) => {
  const s = e.target.closest('[data-fl-sel]');
  if (s) {
    const fx = flujoDe(s.dataset.flSel);
    if (!fx) return;
    e.preventDefault();
    return abrirMenuFlujo(fx, e.clientX, e.clientY, { ancla: s });
  }
  const f = flujoDe(FL.sel);
  const elNodo = e.target.closest('[data-nodo], [data-mon-nodo]');
  if (!f || !elNodo || e.target.closest('input, textarea')) return;
  const n = f.nodos.find((o) => o.id === (elNodo.dataset.nodo || elNodo.dataset.monNodo));
  if (!n) return;
  e.preventDefault();
  const ancla = elNodo.closest('.mon-tarjeta-nodo')?.querySelector('[data-fl-nodo-mas]') || elNodo;
  abrirMenuNodoFlujo(f, n, e.clientX, e.clientY, ancla);
});

$('#vista-flujos').addEventListener('click', async (e) => {
  const masFila = e.target.closest('[data-fl-mas-id]');
  if (masFila) {
    e.stopPropagation();
    const fx = flujoDe(masFila.dataset.flMasId);
    const r = masFila.getBoundingClientRect();
    if (fx) abrirMenuFlujo(fx, r.left, r.bottom + 4, { ancla: masFila });
    return;
  }
  const f = flujoDe(FL.sel);
  const masNodo = e.target.closest('[data-fl-nodo-mas]');
  if (masNodo && f) {
    e.stopPropagation();
    const n = f.nodos.find((o) => o.id === masNodo.dataset.flNodoMas);
    const r = masNodo.getBoundingClientRect();
    if (n) abrirMenuNodoFlujo(f, n, r.left, r.bottom + 4, masNodo);
    return;
  }
  const selector = e.target.closest('.fl-selector');
  if (selector && f) return abrirSelectorInspectorFlujo(selector);
  const radio = e.target.closest('[data-fl-radio]');
  if (radio && f) return aplicarRadioFlujo(f, radio);
  const s = e.target.closest('[data-fl-sel]');
  if (s) {
    FL.sel = s.dataset.flSel;
    FL.nodoSel = null;
    FL.visorNodoId = orquestadorDe(flujoDe(FL.sel))?.id || null;
    return pintarFlujos(FL.sel);
  }
  const pl = e.target.closest('[data-fl-plantilla]');
  if (pl) return crearFlujoDesdePlantilla(pl.dataset.flPlantilla);
  const vt = e.target.closest('[data-ver-tarea]');
  if (vt) { const [h, id] = vt.dataset.verTarea.split(':'); const x = E.hilos.get(+h); if (x) { mostrarHilo(x.id); alternarSubagentes(x, id); } return; }

  const ag = e.target.closest('[data-agregar]');
  if (ag && f) {
    try {
      await desplegarNodoEnConstructor(f, { tipo: ag.dataset.agregar }, { desplegarChat: flujoVivo(f), retardoMs: 0, seleccionar: true });
    } catch (error) { tostada(error.message, 5000); }
    return;
  }
  const md_ = e.target.closest('[data-fl-modo]');
  if (md_ && f) {
    if (md_.dataset.selNodo) FL.nodoSel = md_.dataset.selNodo;
    FL.modos = { ...(FL.modos || {}), [f.id]: md_.dataset.flModo };
    return pintarFlujos(f.id);
  }
  const dp = e.target.closest('[data-fl-disp]');
  if (dp && f) {
    FL.disposicionVisor = dp.dataset.flDisp;
    delete FL.zoom[`${f.id}:monitor`];
    return pintarFlujos(f.id);
  }
  const pulso = e.target.closest('[data-pulso-id]');
  if (pulso && f) {
    return enfocarPulsoFlujo(f, pulso.dataset.pulsoId);
  }
  const mn = e.target.closest('[data-mon-nodo]');
  if (mn && f) {
    FL.visorNodoId = mn.dataset.monNodo;
    if (FL.disposicionVisor === 'mapa') {
      FL.disposicionVisor = 'split';
      return pintarFlujos(f.id);
    }
    refrescarMonitor(true);
    return montarChatEnVisorFlujo(f);
  }
  const vn = e.target.closest('[data-visor-nodo]');
  if (vn && f) {
    FL.visorNodoId = vn.dataset.visorNodo;
    refrescarMonitor(true);
    return montarChatEnVisorFlujo(f);
  }

  const a = e.target.closest('[data-fl]')?.dataset.fl;
  if (!a) return;
  if (a === 'zoom-in') return zoomLienzoFlujo(0.15);
  if (a === 'zoom-out') return zoomLienzoFlujo(-0.15);
  if (a === 'zoom-100') return zoomLienzoFlujo(0);
  if (a === 'zoom-fit') return ajustarLienzoFlujo();
  if (a === 'cerrar-inspector') return cerrarInspectorFlujo();
  if (a === 'ctor-pausa') return alternarPausaConstructor();
  if (a === 'ctor-cerrar') { FL.ctor.activo = false; return pintarFlujos(); }
  if (a === 'ctor-lanzar' && f) {
    FL.ctor.lanzarYa = true;
    alternarPausaConstructor(false);
    await iniciarFlujo(f, { enfocar: true });
    return;
  }
  if (a === 'lista') { FL.verLista = !FL.verLista; return pintarFlujos(); }
  if (a === 'nuevo') return crearFlujoDesdePlantilla('basico');
  if (!f) return;

  if (a === 'copias-restauradas') {
    const n = f.nodos.find((o) => estadoCopiaRestaurada(o)?.diagnostico);
    if (!n) return;
    FL.visorNodoId = n.id;
    FL.directorioCompacto = FL.soloAgentesActivos = false;
    FL.filtroAgentes = '';
    if (FL.disposicionVisor === 'mapa') FL.disposicionVisor = 'split';
    FL.modos = { ...(FL.modos || {}), [f.id]: 'monitor' };
    pintarFlujos(f.id);
    return $('#fv-chat-slot [data-fl="revisar-copia-restaurada"], #fv-chat-slot [data-fl="verificar-copia-restaurada"]')?.focus({ preventScroll: true });
  }
  if (a === 'revisar-copia-restaurada' || a === 'verificar-copia-restaurada' || a === 'cancelar-copia-restaurada') {
    const n = f.nodos.find((o) => o.id === FL.visorNodoId);
    if (!n) return;
    if (a === 'revisar-copia-restaurada') return revisarCopiaRestaurada(f, n);
    if (a === 'verificar-copia-restaurada') return reverificarCopiaRestaurada(f, n);
    return cancelarVerificacionCopiaRestaurada(f, n);
  }

  if (a === 'guiar-dag') return intervenirDag(f);
  if (a === 'traspaso-flujo') return typeof abrirTraspasoFlujo === 'function' && abrirTraspasoFlujo(f.id);
  if (a === 'recursos-flujo') return typeof abrirRecursosFlujo === 'function' && abrirRecursosFlujo(f.id);
  if (a === 'desbloquear-nodo') {
    const n = f.nodos.find((o) => o.id === FL.visorNodoId);
    if (n) {
      FL.intervenirNodo.add(`${f.id}:${n.id}`);
      actualizarGuardiaObservacion(f);
      hiloDeNodo(f, n)?.ui?.texto?.focus();
    }
    return;
  }
  if (a === 'bloquear-nodo') {
    const n = f.nodos.find((o) => o.id === FL.visorNodoId);
    if (n) {
      FL.intervenirNodo.delete(`${f.id}:${n.id}`);
      actualizarGuardiaObservacion(f);
    }
    return;
  }
  if (a === 'iniciar') {
    if (FL.ctor.activo && FL.ctor.flujoId === f.id && !FL.ctor.listo) { FL.ctor.lanzarYa = true; alternarPausaConstructor(false); }
    return iniciarFlujo(f, { enfocar: true });
  }
  if (a === 'mas-flujo') {
    const boton = e.target.closest('[data-fl]');
    const r = boton.getBoundingClientRect();
    return abrirMenuFlujo(f, r.left, r.bottom + 4, { enBarra: true, ancla: boton });
  }
  if (a === 'cfg-experto') return configurarReutilizacionFlujo(f);
  if (a === 'toggle-reutilizable') {
    f.reutilizable = !esFlujoReutilizable(f);
    guardarFlujo(f);
    pintarFlujos(f.id);
    return;
  }
  if (a === 'toggle-sin-preguntar') {
    const activo = await alternarSinPreguntarFlujo(f, undefined, { porPersona: true });
    tostada(activo ? 'Flujo en modo Sin preguntar: las preguntas y los planes seguirán esperándote' : 'Flujo en modo supervisado', 2800);
    return;
  }
  if (a === 'toggle-directorio') {
    FL.directorioCompacto = !FL.directorioCompacto;
    pintarStripNodosVisor(f);
    return;
  }
  if (a === 'filtro-todos') {
    FL.soloAgentesActivos = false;
    pintarStripNodosVisor(f);
    return;
  }
  if (a === 'filtro-activos') {
    FL.soloAgentesActivos = !FL.soloAgentesActivos;
    pintarStripNodosVisor(f);
    return;
  }
  if (a === 'limpiar-filtro-ag') {
    FL.filtroAgentes = '';
    FL.soloAgentesActivos = false;
    pintarStripNodosVisor(f);
    return;
  }
  if (a === 'carpeta') return elegirCarpetaFlujo(f);
  if (a === 'carpeta-nodo') return elegirCarpetaNodoFlujo(f, f.nodos.find((x) => x.id === FL.nodoSel));
  if (a === 'toggle-worktree') {
    const n = f.nodos.find((x) => x.id === FL.nodoSel);
    if (n) { n.worktree = !n.worktree; (n._editadoUsuario ||= {}).worktree = true; if (!n.worktree) { delete n._wtCwd; delete n._wtRama; } guardarFlujo(f); pintarFlujos(); }
    return;
  }
  if (a === 'borrar') {
    await eliminarFlujoConfirmado(f);
    return;
  }
  if (a === 'quitar-nodo') {
    await quitarNodoConfirmado(f, f.nodos.find((o) => o.id === FL.nodoSel), e.target.closest('[data-fl="quitar-nodo"]'));
    return;
  }
  if (a === 'detener') return pausarTurnosFlujo(f);
  if (a === 'apagar-flujo') {
    return detenerFlujoCompleto(f);
  }
  if (a === 'minimizar-flujo') {
    return minimizarTabFlujo(f.id);
  }
  if (a === 'mc-diff') {
    const x = hiloEnVisorFlujo();
    if (x && typeof abrirDiffGit === 'function') return abrirDiffGit(x.cwd, x);
  }
  if (a === 'mc-merge') {
    const x = hiloEnVisorFlujo();
    if (!x?.gitInfo?.esWorktree) return;
    const r = await dialogo({
      titulo: 'Integrar worktree al repositorio principal',
      texto: `Se confirmarán cambios pendientes (si los hay) en «${x.gitInfo.rama}» y se hará merge en «${corta(x.gitInfo.raiz)}».`,
      entrada: `feat(flujo): integrar ${x.flujo?.rol || 'cambios'}`,
      botones: [{ texto: 'Cancelar', valor: null }, { texto: 'Integrar (merge)', valor: 1, clase: 'primario' }],
    });
    if (!r.boton) return;
    try {
      const res = await llamar('worktree_integrar', { cwd: x.cwd, mensaje: r.texto.trim() || null });
      await refrescarGitHilo(x);
      tostada(`Rama ${res.rama} integrada en ${nombreCarpeta(res.destino)}`, 4000);
      if (typeof abrirDiffGit === 'function') abrirDiffGit(res.destino);
    } catch (_) {}
    return;
  }
  if (a === 'mc-parar') {
    const x = hiloEnVisorFlujo();
    if (x && ocupado(x)) return interrumpir(x);
  }
  if (a === 'ver-nodo') {
    const n = f.nodos.find((o) => o.id === FL.nodoSel);
    if (n) {
      FL.visorNodoId = n.id;
      FL.modos = { ...(FL.modos || {}), [f.id]: 'monitor' };
      return pintarFlujos(f.id);
    }
  }
});

$('#vista-flujos').addEventListener('input', (e) => {
  const inp = e.target;
  if (!inp?.dataset?.flBuscarAgente) return;
  FL.filtroAgentes = inp.value || '';
  const f = flujoDe(FL.sel);
  if (f) pintarStripNodosVisor(f);
});

$('#vista-flujos').addEventListener('keydown', (e) => {
  if (e.target.closest?.('input, textarea, select, .hilo-pane')) return;
  const flecha = { ArrowLeft: -1, ArrowUp: -1, ArrowRight: 1, ArrowDown: 1 }[e.key] || 0;
  const div = e.target.closest?.('[data-fl-div]');
  if (div && DIVISORES_FLUJO[div.dataset.flDiv]) {
    const d = DIVISORES_FLUJO[div.dataset.flDiv];
    if (e.key === 'ArrowLeft' || e.key === 'ArrowRight') {
      e.preventDefault();
      const actual = Math.min(d.max, Math.max(d.min, +pref(d.pref, d.base) || d.base));
      return fijarDivisorFlujo(div.dataset.flDiv, actual + flecha * d.signo * d.paso, div);
    }
    if (e.key === 'Enter' || e.key === 'Home') { e.preventDefault(); return fijarDivisorFlujo(div.dataset.flDiv, d.base, div); }
    return;
  }
  const radio = e.target.closest?.('[role="radio"]');
  if (radio && flecha) {
    const grupo = [...(radio.closest('[role="radiogroup"]')?.querySelectorAll('[role="radio"]:not([disabled])') || [])];
    const sig = grupo[(grupo.indexOf(radio) + flecha + grupo.length) % grupo.length];
    if (sig && sig !== radio) { e.preventDefault(); sig.focus(); sig.click(); }
    return;
  }
  if (e.key === 'Escape' && FL.nodoSel && e.target.closest?.('.flujo-editor, .nodo') && !(typeof FC_ESTADO !== 'undefined' && (FC_ESTADO.ac || FC_ESTADO.catalogoAbierto))) {
    e.preventDefault();
    return cerrarInspectorFlujo();
  }
  const f = flujoDe(FL.sel);
  const vivo = e.target.closest?.('.mon-tarjeta-nodo');
  if (vivo && (e.key === 'ContextMenu' || (e.key === 'F10' && e.shiftKey))) {
    e.preventDefault();
    return vivo.querySelector('[data-fl-nodo-mas]')?.click();
  }
  const elNodo = e.target.matches?.('#lienzo .nodo[data-nodo]') ? e.target : null;
  if (elNodo && f) {
    const n = f.nodos.find((o) => o.id === elNodo.dataset.nodo);
    if (!n) return;
    if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      FL.nodoSel = n.id;
      pintarFlujos();
      return $(`#vista-flujos [data-nodo="${CSS.escape(n.id)}"]`)?.focus({ preventScroll: true });
    }
    if (e.key === 'Delete' || e.key === 'Backspace') { e.preventDefault(); return void quitarNodoConfirmado(f, n); }
    if (e.key === 'ContextMenu' || (e.key === 'F10' && e.shiftKey)) {
      e.preventDefault();
      const r = elNodo.getBoundingClientRect();
      return abrirMenuNodoFlujo(f, n, r.left + 24, r.top + 24, elNodo);
    }
    if (flecha && e.altKey) {
      e.preventDefault();
      const paso = e.shiftKey ? 40 : 10;
      if (e.key === 'ArrowLeft' || e.key === 'ArrowRight') n.x = Math.round((n.x || 0) + flecha * paso);
      else n.y = Math.round((n.y || 0) + flecha * paso);
      elNodo.style.left = `${n.x}px`;
      elNodo.style.top = `${n.y}px`;
      dibujarAristas(f);
      guardarFlujo(f);
    }
    return;
  }
  if (e.key !== 'Enter' && e.key !== ' ') return;
  const fila = e.target.matches?.('[data-fl-sel], [data-ver-tarea]') ? e.target : null;
  if (fila) { e.preventDefault(); return fila.click(); }
  if (!f) return;
  const pulso = e.target.closest?.('[data-pulso-id]');
  if (pulso) {
    e.preventDefault();
    enfocarPulsoFlujo(f, pulso.dataset.pulsoId);
    return;
  }
  const vn = e.target.closest?.('.fv-ag-card[data-visor-nodo]');
  if (vn) {
    e.preventDefault();
    FL.visorNodoId = vn.dataset.visorNodo;
    refrescarMonitor(true);
    montarChatEnVisorFlujo(f);
  }
});

$('#vista-flujos').addEventListener('change', async (e) => {
  const t = e.target;
  if (t.closest?.('#fv-chat-slot, .hilo-pane')) return;
  const f = flujoDe(FL.sel);
  if (!f) return;
  if (t.dataset.flCampo) return editarCampoFlujo(f, t.dataset.flCampo, t.value);
  const n = f.nodos.find((x) => x.id === FL.nodoSel);
  if (!n) return;
  if (t.dataset.nodoCampo) editarCampoNodoFlujo(f, n, t.dataset.nodoCampo, t.value, t);
});

function editarCampoFlujo(f, k, valor) {
  const v = String(valor ?? '');
  if (k === 'slug') f.slug = v.trim() ? slug(v).slice(0, 38) : '';
  else if (k === 'descripcion') f.descripcion = v.trim().slice(0, 240);
  else if (k === 'modoDespertar') f.modoDespertar = v === 'persistente' ? 'persistente' : 'efimero';
  else f[k] = v.trim() || f[k];
  guardarFlujo(f);
  if ((k === 'slug' || k === 'nombre') && typeof FL_V2 !== 'undefined' && FL_V2.estados?.[f.id]?.activo && typeof publicarEndpointFlujoV2 === 'function') {
    publicarEndpointFlujoV2(f, { silencioso: true }).catch(() => {});
  }
  pintarTiras();
  pintarLateral();
  return pintarFlujos();
}

function editarCampoNodoFlujo(f, n, k, valor, entrada = null) {
  const x = hiloDeNodo(f, n);
  if (k === 'rol') {
    const cand = slug(valor);
    if (!cand) { if (entrada) entrada.value = n.rol; return false; }
    if (f.nodos.some((o) => o !== n && o.rol === cand)) {
      tostada('Ya hay otro paso con ese nombre corto en este flujo');
      if (entrada) entrada.value = n.rol;
      return false;
    }
    n.rol = cand;
  } else {
    n[k] = valor;
  }
  (n._editadoUsuario ||= {})[k] = true;
  if (k === 'modo') delete n._techoBypass;
  if (k === 'proveedor') { n.modelo = ''; n.esfuerzo = ''; delete n.sesionInterna; }
  if (x) {
    Object.assign(x, { modelo: n.modelo, esfuerzo: n.esfuerzo, modo: k === 'modo' ? n.modo : modoEfectivoNodoFlujo(f, n) });
    if (k === 'modo' && !x.esSalaHost && !x.esSalaInvitado && !x._forzarSinBypassHttp) fijarTechoEnNucleo(x);
    const roles = f.nodos.filter((o) => !(typeof esNodoDeterminista === 'function' && esNodoDeterminista(o))).map((o) => o.rol);
    for (const o of f.nodos) {
      const hx = o === n ? x : hiloDeNodo(f, o);
      if (hx?.flujo) hx.flujo = { flujo: f.id, rol: o.rol, roles, sistema: sistemaDeRol(f, o) };
    }
    pintarProveedor(x);
  }
  guardarFlujo(f);
  pintarFlujos();
  return true;
}

const GRAFO_FLUJOS_ACTIVOS = new Map();
let seqConsultaExterna = 900000;

function sumarAristaFlujoActivo(origenId, destinoId) {
  if (!origenId || !destinoId) return;
  if (!GRAFO_FLUJOS_ACTIVOS.has(origenId)) GRAFO_FLUJOS_ACTIVOS.set(origenId, new Map());
  const m = GRAFO_FLUJOS_ACTIVOS.get(origenId);
  m.set(destinoId, (m.get(destinoId) || 0) + 1);
}

function restarAristaFlujoActivo(origenId, destinoId) {
  if (!origenId || !destinoId || !GRAFO_FLUJOS_ACTIVOS.has(origenId)) return;
  const m = GRAFO_FLUJOS_ACTIVOS.get(origenId);
  const sig = (m.get(destinoId) || 0) - 1;
  if (sig <= 0) m.delete(destinoId);
  else m.set(destinoId, sig);
  if (!m.size) GRAFO_FLUJOS_ACTIVOS.delete(origenId);
}

function detectarCicloEntreFlujos(flujoOrigenId, flujoDestinoId) {
  if (!flujoOrigenId || !flujoDestinoId) return null;
  if (flujoOrigenId === flujoDestinoId) return [flujoOrigenId, flujoDestinoId];
  const cola = [[flujoDestinoId, [flujoOrigenId, flujoDestinoId]]];
  const vistos = new Set([flujoDestinoId]);
  while (cola.length) {
    const [act, ruta] = cola.shift();
    const ady = GRAFO_FLUJOS_ACTIVOS.get(act);
    for (const [sig, cnt] of ady ? ady.entries() : []) {
      if (cnt <= 0) continue;
      if (sig === flujoOrigenId) return [...ruta, flujoOrigenId];
      if (!vistos.has(sig)) {
        vistos.add(sig);
        cola.push([sig, [...ruta, sig]]);
      }
    }
  }
  return null;
}

async function consultarFlujoExperto({
  flujoRef,
  mensaje,
  modo = null,
  hiloOrigen = null,
  sinBypass = false,
  interactivo = true,
} = {}) {
  if (typeof asegurarProveedoresDetectados === 'function') await asegurarProveedoresDetectados();
  const f = buscarFlujoExperto(flujoRef);
  if (!f) {
    const disp = flujosReutilizables('', true).map((o) => `@${slugDeFlujo(o)} (${o.nombre})`).join(', ');
    throw new Error(`No encontré el flujo experto «${flujoRef}».${disp ? ` Disponibles: ${disp}.` : ' Crea o habilita primero un flujo reutilizable en la vista Flujos.'}`);
  }
  if (!esFlujoReutilizable(f)) {
    throw new Error(`El flujo «${f.nombre}» (@${slugDeFlujo(f)}) está marcado como privado/no reutilizable.`);
  }
  const textoPregunta = String(mensaje || '').trim();
  if (!textoPregunta) throw new Error('Falta el mensaje o pregunta para el flujo experto.');

  const esPipelineV2 = typeof esFlujoPipelineV2 === 'function' && esFlujoPipelineV2(f) && typeof ejecutarPipelineFlujoV2 === 'function';
  const estado = esPipelineV2 ? null : await hidratarEstadoTraspasoFlujo(f.id);
  if (!esPipelineV2 && !estado) throw new Error('No se pudo verificar el relevo del flujo. Vuelve a intentar la consulta.');
  const orq = orquestadorDe(f);
  if (!esPipelineV2 && !orq) throw new Error(`El flujo «${f.nombre}» no tiene un nodo orquestador configurado.`);

  const origen = typeof hiloOrigen === 'number' || typeof hiloOrigen === 'string'
    ? pestanaDeMotor(hiloOrigen)
    : hiloOrigen;

  const flujoOrigenId = origen?.flujo?.flujo || null;
  if (flujoOrigenId === f.id) {
    throw new Error(`[Anti-deadlock] Ya estás dentro del flujo «${f.nombre}»; usa consultar(rol, mensaje) del servidor MCP «flujo» para hablar con tus especialistas internos.`);
  }
  const ciclo = detectarCicloEntreFlujos(flujoOrigenId, f.id);
  if (ciclo) {
    const nombres = ciclo.map((id) => flujoDe(id)?.nombre || id).join(' → ');
    throw new Error(`[Anti-deadlock] Consulta circular entre flujos bloqueada (${nombres}).`);
  }
  const profBase = origen?.consultaActiva?.profundidadFlujo ?? (origen?.efimero ? (origen._profundidadFlujo || 0) : 0);
  const prof = profBase + 1;
  if (prof > 2) {
    throw new Error('[Límite] Se alcanzó la profundidad máxima de consultas anidadas entre flujos expertos (2 saltos).');
  }

  const origenSoloPlan = !!(origen?.modo === 'plan' || origen?.consultaActiva?.forzarModoPlan);
  const modoPedido = (modo === 'persistente' || modo === 'efimero')
    ? modo
    : (f.modoDespertar === 'persistente' ? 'persistente' : 'efimero');
  const origenSinBypass = sinBypass || !!origen?._forzarSinBypassHttp;
  const modoReal = (origenSoloPlan || origenSinBypass) ? 'efimero' : modoPedido;

  const qId = ++seqConsultaExterna;
  const tsIni = Date.now();
  const timeoutMs = Math.max(30e3, +(pref('timeoutConsultaFlujoMs', 12 * 60e3) || 12 * 60e3));
  const etiquetaEmisor = origen
    ? `${origen.titulo || 'chat'} (${nombreCarpeta(origen.cwd || '')})`
    : 'chat externo';

  sumarAristaFlujoActivo(flujoOrigenId, f.id);

  if (esPipelineV2) {
    const ctrl = { abortado: false, motivo: '', alAbortar: new Set() };
    const cancelarPipeline = (motivo = '(consulta interrumpida por la persona)') => {
      if (ctrl.abortado) return;
      ctrl.abortado = true;
      ctrl.motivo = motivo;
      for (const fn of [...ctrl.alAbortar]) {
        try { fn(motivo); } catch (_) {}
      }
    };
    anotarConsultaLocal(origen, cancelarPipeline);
    const tPipe = setTimeout(() => {
      cancelarPipeline(`(tiempo de espera agotado tras ${Math.round(timeoutMs / 60e3)} min)`);
    }, timeoutMs);

    try {
      const resV2 = await ejecutarPipelineFlujoV2(f, textoPregunta, {
        esHttp: false,
        origenEtiqueta: `/flujo desde ${etiquetaEmisor}`.slice(0, 64),
        metodo: 'CHAT',
        modoAgente: modoReal,
        forzarModoPlan: origenSoloPlan,
        sinBypass: origenSinBypass,
        profundidadFlujo: prof,
        ctrl,
      });
      const sal = resV2.salidaFinal;
      const respTexto = (sal && typeof sal === 'object' && !Array.isArray(sal) && typeof sal.texto === 'string' && Object.keys(sal).length <= 2)
        ? sal.texto
        : (typeof resV2.cuerpo === 'string' ? resV2.cuerpo : JSON.stringify(sal ?? '', null, 2));
      return {
        ok: resV2.ok,
        ...(resV2.ok ? {} : { error: resV2.error || respTexto }),
        flujo: {
          id: f.id,
          slug: slugDeFlujo(f),
          nombre: f.nombre,
          cwd: f.cwd,
          modo: modoReal,
          pipelineV2: true,
        },
        rolesConsultados: resV2.rolesConsultados || [],
        pasos: (resV2.pasos || []).map((p) => ({ nodo: p.nombre, tipo: p.tipo, rama: p.rama, duracionMs: p.duracionMs, ok: p.ok })),
        duracionMs: resV2.duracionMs,
        respuesta: respTexto,
      };
    } finally {
      clearTimeout(tPipe);
      olvidarConsultaLocal(origen, cancelarPipeline);
      restarAristaFlujoActivo(flujoOrigenId, f.id);
    }
  }

  let cancelarActual = null;
  let timerTimeout = 0;

  try {
    const respuesta = await new Promise(async (resolve, reject) => {
      let resuelto = false;
      let destino = null;
      const finalizar = (txt) => {
        if (resuelto) return;
        resuelto = true;
        clearTimeout(timerTimeout);
        resolve(txt);
      };

      const qObj = {
        id: qId,
        flujo: f.id,
        de: `externo:${etiquetaEmisor}`.slice(0, 64),
        para: orq.rol,
        mensaje: `[Consulta externa desde ${etiquetaEmisor} hacia el flujo experto «${f.nombre}» (@${slugDeFlujo(f)})]\n\n${textoPregunta}`,
        modo_ejecucion: modoReal === 'efimero' ? 'efimero' : 'main',
        profundidadFlujo: prof,
        forzarModoPlan: origenSoloPlan,
        sinBypass: origenSinBypass,
        resolver: finalizar,
      };

      cancelarActual = (motivo = '(consulta interrumpida por la persona)') => {
        if (resuelto) return;
        clearTimeout(timerTimeout);
        if (destino) {
          if (destino.consultaActiva?.id === qId) {
            for (const hHijo of E.hilos.values()) {
              if (hHijo.id !== destino.id && hHijo.flujo?.flujo === f.id && hHijo.consultaActiva?.de === orq.rol) {
                invoke('hilo_interrumpir', { hilo: hiloIdDeMotor(hHijo) }).catch(() => {});
                if (typeof responderConsulta === 'function') responderConsulta(hHijo, motivo);
              }
            }
            invoke('hilo_interrumpir', { hilo: hiloIdDeMotor(destino) }).catch(() => {});
            if (typeof responderConsulta === 'function') responderConsulta(destino, motivo);
            finalizar(motivo);
            return;
          }
          if (Array.isArray(destino.consultas)) {
            const idx = destino.consultas.findIndex((c) => c.id === qId);
            if (idx >= 0) destino.consultas.splice(idx, 1);
          }
        }
        registrarConsultaFlujo({ ...qObj, respuesta: motivo });
        finalizar(motivo);
      };

      anotarConsultaLocal(origen, cancelarActual);

      timerTimeout = setTimeout(() => {
        if (cancelarActual) cancelarActual(`(tiempo de espera agotado tras ${Math.round(timeoutMs / 60e3)} min)`);
      }, timeoutMs);

      try {
        if (modoReal === 'efimero') {
          destino = await crearSubagenteEfimeroFlujo(f, orq, qObj);
          if (destino) {
            destino._invocacionExternaEfimera = true;
            destino._profundidadFlujo = prof;
          }
        } else {
          destino = await desplegarChatDeNodo(f, orq, { interactivo });
        }

        const actual = !resuelto && destino && await hidratarEstadoTraspasoFlujo(f.id);
        if (resuelto) {
          if (destino?.efimero && typeof responderConsulta === 'function') responderConsulta(destino, '(cancelado)');
          return;
        }
        if (!destino) {
          clearTimeout(timerTimeout);
          return reject(new Error(`No se pudo despertar al orquestador del flujo «${f.nombre}».`));
        }

        if (!actual || actual.revisionTraspaso !== estado.revisionTraspaso || orquestadorDe(f)?.id !== orq.id) {
          if (destino.efimero && typeof responderConsulta === 'function') responderConsulta(destino, '(cancelado)');
          throw new Error('El relevo cambió o no se pudo confirmar. Reintenta la consulta.');
        }
        registrarConsultaFlujo({ ...qObj, ...(modoReal === 'efimero' ? { hiloEfimero: destino.id } : {}) });
        (destino.consultas ||= []).push(qObj);
        if (destino.consultas.length === 1 && typeof entregarConsulta === 'function') {
          await entregarConsulta(destino);
        }
      } catch (err) {
        clearTimeout(timerTimeout);
        reject(err);
      }
    });

    const respTxt = String(respuesta || '').trim();
    const esFallo = /^\[Error\b|^\((?:el turno falló|el chat consultado|la sesión del chat consultado|consulta interrumpida|tiempo de espera agotado|espera de cuota cancelada)/i.test(respTxt);

    const rolesToc = [...new Set(
      FL.consultas
        .filter((c) => c.flujo === f.id && c.tsInicio >= tsIni && c.para !== orq.rol)
        .map((c) => c.para),
    )];

    return {
      ok: !esFallo,
      ...(esFallo ? { error: respTxt } : {}),
      flujo: {
        id: f.id,
        slug: slugDeFlujo(f),
        nombre: f.nombre,
        cwd: f.cwd,
        modo: modoReal,
      },
      rolesConsultados: [orq.rol, ...rolesToc],
      duracionMs: Date.now() - tsIni,
      respuesta: respTxt,
    };
  } finally {
    clearTimeout(timerTimeout);
    if (cancelarActual) olvidarConsultaLocal(origen, cancelarActual);
    restarAristaFlujoActivo(flujoOrigenId, f.id);
  }
}
