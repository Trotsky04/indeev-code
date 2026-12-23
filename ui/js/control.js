/* Control de la aplicación por agentes. */

const responderControl = (id, datos) => invoke('consulta_responder', { id, texto: JSON.stringify(datos) });

function resumenHilo(x, actual) {
  return {
    hilo: hiloIdDeMotor(x), titulo: x.titulo, proveedor: x.proveedor, cwd: x.cwd, proyecto: nombreCarpeta(proyectoDe(x.cwd)),
    conversacion: x.conv || undefined, sesion: x.sessionId, estado: x.estado, actual: x.id === actual || undefined,
    flujo: x.flujo ? { id: x.flujo.flujo, rol: x.flujo.rol } : undefined,
  };
}
async function controlarVentanaChat(origen, d) {
  exigirActorDeEscritura(origen, 'ventana_chat');
  const disponible = (x) => x && !esHiloInternoDeFlujo(x) && !x.esRama && !esHiloDeSala(x) && x.estado !== 'cerrado';
  const ramaDisponible = (x, main) => x?.esRama && x.estado !== 'cerrado' && !esHiloDeSala(x)
    && !esHiloInternoDeFlujo(x) && disponible(main) && x.padreHiloId === main.id && main.ramasIds?.includes(x.id);
  const enfocado = x => {
    const main = mainDeHilo(x);
    if (main.ventanaChat ? !main.ventanaChat.doc.hasFocus()
      : E.vista.tipo !== 'hilos' || E.activo !== main.id || !document.hasFocus()) return false;
    const vista = E.hilos.get(main.ramaVistaId);
    return (ramaDisponible(vista, main) ? vista : main) === x;
  };
  const estado = (x) => ({
    ...resumenHilo(x, origen.id), chat_id: x.chatId, minimizado: !!mainDeHilo(x).minimizado && !mainDeHilo(x).ventanaChat,
    desacoplado: !!mainDeHilo(x).ventanaChat, dividida: !!mainDeHilo(x).divRamas?.activa, enfocado: enfocado(x),
  });
  if (d.accion === 'listar') {
    const main = mainDeHilo(origen);
    const incluir = d.incluir_ramas === true && (origen === main || ramaDisponible(origen, main));
    const chats = [...E.hilos.values()].filter(disponible).map(x => {
      const ficha = estado(x);

      if (incluir && x === main) {
        ficha.ramas = (main.ramasIds || []).map(id => E.hilos.get(id))
          .filter(r => r?.chatId && ramaDisponible(r, main))
          .map(r => ({ chat_id: r.chatId, referencia: `#${r.ramaIndice}`, nombre: r.ramaNombre,
            modo: r.ramaModo, estado: r.estado, enfocado: enfocado(r) }));
      }
      return ficha;
    });
    return { chats };
  }
  if (origen.esRama && d.accion !== 'enfocar') throw new Error('Una rama sólo puede enfocar el grupo de su chat.');
  let x;
  if (d.accion === 'crear') {
    const cwd = await validarCarpetaControl(d.cwd ?? origen.cwd);
    if (!cwd) throw new Error('Indica un directorio de trabajo.');
    x = crearHilo(cwd);
    x.modo = modoSeguroDesdeControl(x.modo, origen);
    pintarMensajes(x);
  } else {
    if (!!d.chat_id === !!d.id) throw new Error('Indica un único chat_id de listar o id de chats_buscar.');
    x = d.chat_id ? pestanaConChatId(d.chat_id) : hiloDeChat(d.id);
    if (!x && d.accion === 'enfocar' && d.id) {
      const chat = E.chats.find((c) => c.id === d.id);
      if (!chat || chat.esRama || chat.esNodoFlujo || chat.efimero) throw new Error('Chat no disponible en el historial.');
      await abrirChat(chat);
      x = hiloDeChat(chat.id);
    }
  }

  const enfocarRama = d.accion === 'enfocar' && ramaDisponible(x, mainDeHilo(x));
  if (!disponible(x) && !enfocarRama) throw new Error('Se requiere una pestaña de chat disponible.');
  switch (d.accion) {
    case 'crear':
    case 'enfocar': {
      if (mainDeHilo(x).ventanaChat) {
        if (!x.esRama) seleccionarRamaEnTab(x, x.id);
        await mostrarHilo(x.id);
        break;
      }
      if (!x.esRama && x.ramaVistaId && hiloActivoEnTab(x) !== x) seleccionarRamaEnTab(x, x.id);
      else await mostrarHilo(x.id);
      if (!x.ventanaChat) {
        const w = window.__TAURI__.window?.getCurrentWindow?.();
        await w?.show();
        await w?.unminimize();
        await w?.setFocus();
      }
      break;
    }
    case 'minimizar':
      if (x.ventanaChat) await invoke('ventana_panel', { etiqueta: x.ventanaChat.etiqueta, accion: 'minimizar' });
      else minimizarHilo(x);
      break;
    case 'cerrar':
      if (x === origen || ocupado(x) || x.cargando || x.cola?.length || x.enviosPendientes?.length || x.permisos?.size || x.consultas?.length || x.gitInfo?.gestionado ||
          x.ui?.texto?.value || x.adjuntos?.length || ramasDeMain(x).length ||
          (typeof PTY !== 'undefined' && [...PTY.sesiones.values()].some((t) => t.hilo === String(hiloIdDeMotor(x))))) {
        throw new Error('Esta pestaña tiene trabajo asociado o es el chat solicitante. Puedes minimizarla.');
      }
      await cerrarHilo(x);
      return { chat_id: x.chatId, cerrado: !E.hilos.has(x.id) };
    case 'dividir':
    case 'reunir':
    case 'sumar': {
      if (x !== mainDeHilo(origen) || (origen !== x && !ramaDisponible(origen, x))
        || !x.ventanaChat?.marco || !x.ramasIds?.length
        || x.ramasIds.some(id => !ramaDisponible(E.hilos.get(id), x))) {
        throw new Error('Elige el principal de tu grupo separado con ramas disponibles.');
      }
      const sumar = d.accion === 'sumar';
      const dividir = d.accion !== 'reunir';
      if (sumar && (!x.divRamas?.activa || x.divRamas.ids.length >= Math.min(4, x.ramasIds.length + 1))) {
        throw new Error('Se requiere una división con espacio y una rama fuera de pantalla.');
      }
      if (sumar || dividir !== !!x.divRamas?.activa) alternarDivisionRamas(x, sumar ? 'sumar' : dividir);
      break;
    }
    case 'desacoplar': await desacoplarChat(x); break;
    case 'acoplar': acoplarChat(x); break;
    default: throw new Error('Acción de ventana desconocida.');
  }
  return estado(x);
}

function resumenFlujo(f) {
  return {
    id: f.id,
    slug: typeof slugDeFlujo === 'function' ? slugDeFlujo(f) : f.id,
    nombre: f.nombre,
    descripcion: f.descripcion || '',
    reutilizable: typeof esFlujoReutilizable === 'function' ? esFlujoReutilizable(f) : f.reutilizable !== false,
    sinPreguntar: esFlujoSinPreguntar(f),
    modoDespertar: f.modoDespertar === 'persistente' ? 'persistente' : 'efimero',
    cwd: f.cwd,
    vivo: flujoVivo(f),
    orquestadorAutorizado: typeof titularAutorizadoFlujoUi === 'function' ? (titularAutorizadoFlujoUi(f.id) || undefined) : undefined,
    pipelineV2: typeof esFlujoPipelineV2 === 'function' ? esFlujoPipelineV2(f) : false,
    endpointActivo: !!(typeof FL_V2 !== 'undefined' && FL_V2.estados?.[f.id]?.activo),
    constructorPausado: !!(FL.ctor?.activo && FL.ctor.flujoId === f.id && FL.ctor.pausado),
    conexiones: typeof conexionesValidasFlujo === 'function' ? conexionesValidasFlujo(f) : (f.conexiones || []),
    nodos: f.nodos.map((n) => {
      if (typeof esNodoDeterminista === 'function' && esNodoDeterminista(n)) {
        return {
          rol: n.rol, nombre: n.nombre, tipo: n.tipo, determinista: true,
          puertosSalida: typeof puertosSalidaNodo === 'function' ? puertosSalidaNodo(n) : ['out'],
          estado: 'determinista',
        };
      }
      const x = hiloDeNodo(f, n);
      return {
        rol: n.rol, nombre: n.nombre, tipo: n.tipo, cwd: n._wtCwd || n.cwd || f.cwd,
        worktree: !!(n.worktree && !n.chat), proveedor: n.proveedor,
        modelo: n.modelo || 'predeterminado', esfuerzo: n.esfuerzo || 'auto',
        chat: n.chat?.titulo || (x ? x.titulo : 'nuevo'), estado: x?.estado || 'sin abrir',
      };
    }),
  };
}

async function asegurarProveedoresDetectados() {
  if (!PROV.gemini.disponible && !PROV.codex.disponible && typeof detectarProveedores === 'function') {
    await detectarProveedores().catch(() => {});
  }
}

async function exigirProveedorAcp(proveedor) {
  const k = String(proveedor || '');
  if (!k.startsWith('acp:')) return;
  if (!PROV[k]?.disponible && typeof cargarAgentesAcp === 'function') await cargarAgentesAcp();
  if (!PROV[k]?.disponible) throw new Error(`El agente ACP «${k.slice(4)}» no está instalado o no está en uso (Ajustes › Proveedores).`);
}

async function validarCarpetaControl(ruta) {
  if (!ruta) return;
  const norm = ruta.startsWith('~/') ? E.home + ruta.slice(1) : ruta;
  const ok = await invoke('listar_carpeta', { ruta: norm }).then(() => true).catch(() => false);
  if (!ok) throw new Error(`No existe la carpeta ${ruta}`);
  return norm;
}

const ORDEN_MODO_CTRL = { plan: 0, default: 1, acceptEdits: 2, auto: 3, dontAsk: 4, bypassPermissions: 5 };
const MODOS_POR_NIVEL = ['plan', 'default', 'acceptEdits', 'auto', 'dontAsk', 'bypassPermissions'];

function modoSeguroDesdeControl(modoPedido, origen) {
  if (esHiloDeSala(origen) || origen?.consultaActiva?.forzarModoPlan) return 'plan';
  const base = origen ? origen.modo : modoGlobalPreferido();
  let techo = Object.hasOwn(ORDEN_MODO_CTRL, base) ? ORDEN_MODO_CTRL[base] : ORDEN_MODO_CTRL.default;
  if (origen?._forzarSinBypassHttp) techo = Math.min(techo, ORDEN_MODO_CTRL.default);
  if (!Object.hasOwn(ORDEN_MODO_CTRL, modoPedido)) return MODOS_POR_NIVEL[techo];
  return ORDEN_MODO_CTRL[modoPedido] <= techo ? modoPedido : MODOS_POR_NIVEL[techo];
}

const techoBypassDeOrigen = (origen) => modoSeguroDesdeControl(MODO_SIN_PREGUNTAR, origen) === MODO_SIN_PREGUNTAR;

function exigirPermisoCodigoDesdeControl(tipo, cambios, origen) {
  const tocaCodigo = tipo === 'codigo_python'
    || tipo === 'codigo_rust'
    || tipo === 'verificar_proyecto'
    || (cambios?.cfg && typeof cambios.cfg === 'object' && cambios.cfg.codigo !== undefined)
    || cambios?.codigo !== undefined;
  if (!tocaCodigo) return;
  if (modoSeguroDesdeControl('bypassPermissions', origen) !== 'bypassPermissions') {
    throw new Error('[Seguridad] Un agente sin modo bypassPermissions (p. ej. en modo plan o supervisado) no puede crear ni editar nodos de código nativo o verificación de proyecto.');
  }
}

function resolverSpecChatNodo(specChat, origen) {
  if (specChat === 'actual') {
    if (!origen) throw new Error('«chat: actual» sólo funciona desde un chat abierto en la app');
    return {
      proveedor: origen.proveedor,
      modelo: origen.modelo,
      esfuerzo: origen.esfuerzo,
      modo: origen.modo,
      cwd: origen.cwd,
      chat: origen.sessionId ? { id: origen.sessionId, proveedor: origen.proveedor, titulo: origen.titulo } : null,
      hilo: origen.id,
    };
  }
  if (specChat) {
    const c = E.chats.find((c) => c.id === specChat);
    if (!c) throw new Error(`No encontré el chat ${specChat}`);
    return { chat: { id: c.id, proveedor: c.proveedor, titulo: c.titulo }, proveedor: c.proveedor, cwd: c.cwd };
  }
  return {};
}

async function flujoDesdeAgente(d, hiloOrigen) {
  await asegurarProveedoresDetectados();
  const origen = hiloOrigen != null ? pestanaDeMotor(hiloOrigen) : null;
  const nodosIn = Array.isArray(d.nodos) ? d.nodos : [];
  if (!nodosIn.length) throw new Error('El flujo necesita al menos un nodo');
  validarCupoNodos(nodosIn);
  for (const n of nodosIn) await exigirProveedorAcp(n.proveedor);
  const baseRaw = d.cwd || origen?.cwd || nodosIn.find((n) => n.cwd)?.cwd;
  if (!baseRaw) throw new Error('Falta la carpeta del flujo (cwd)');
  const base = await validarCarpetaControl(baseRaw);
  for (const r of new Set(nodosIn.map((n) => n.cwd).filter(Boolean))) await validarCarpetaControl(r);

  let sinPreguntarCtrl;
  if (typeof d.sin_preguntar === 'boolean') {
    if (d.sin_preguntar && modoSeguroDesdeControl('bypassPermissions', origen) !== 'bypassPermissions') {
      throw new Error('[Seguridad] Activar sin_preguntar en un flujo por MCP requiere techo bypassPermissions.');
    }
    sinPreguntarCtrl = d.sin_preguntar;
  }

  const usaActualComoPrimero = nodosIn[0]?.chat === 'actual' && origen;
  const techoBypass = techoBypassDeOrigen(origen);
  const f = await abrirLienzoConstructor({
    nombre: d.nombre || `Flujo · ${origen?.titulo || nombreCarpeta(base)}`.slice(0, 60),
    cwd: base,
    origen: usaActualComoPrimero ? origen : null,
    convertirActual: false,
    totalEstimado: nodosIn.length,
    sinPreguntar: sinPreguntarCtrl,
    techoBypass,
  });
  if (usaActualComoPrimero) await animarConversionChatAFlujo(origen, f.nombre);

  for (const n of nodosIn) {
    exigirPermisoCodigoDesdeControl(n.tipo, n, origen);
    const extraChat = resolverSpecChatNodo(n.chat, origen);
    const cwdNorm = n.cwd ? await validarCarpetaControl(n.cwd) : extraChat.cwd;
    await desplegarNodoEnConstructor(f, {
      ...n,
      ...extraChat,
      proveedor: n.proveedor || extraChat.proveedor,
      modelo: n.modelo ?? extraChat.modelo,
      esfuerzo: n.esfuerzo ?? extraChat.esfuerzo,
      modo: modoSeguroDesdeControl(n.modo || extraChat.modo, origen),
      techoBypass: techoBypass ? undefined : false,
      cwd: cwdNorm,
    }, { desplegarChat: n.desplegar_chat !== false, retardoMs: 280 });
  }
  if (d.slug) f.slug = slug(d.slug).slice(0, 38);
  if (typeof d.descripcion === 'string') f.descripcion = d.descripcion.trim().slice(0, 240);
  if (typeof d.reutilizable === 'boolean') f.reutilizable = d.reutilizable;
  if (d.modo_despertar) f.modoDespertar = d.modo_despertar === 'persistente' ? 'persistente' : 'efimero';
  if (Array.isArray(d.conexiones) && typeof conectarNodosFlujo === 'function') {
    const porClave = (ref) => f.nodos.find((o) => o.id === ref || o.rol === ref);
    for (const c of d.conexiones) {
      const nDe = porClave(c?.de);
      const nA = porClave(c?.a);
      if (nDe && nA) conectarNodosFlujo(f, nDe.id, c.puerto || 'out', nA.id);
    }
  }
  guardarFlujo(f);
  fijarEstadoConstructor(f.id, { listo: true, paso: `${f.nodos.length} agentes desplegados en el flujo «${f.nombre}»` });
  return f;
}

const ACCIONES_VEDADAS_A_WEBHOOK = new Set([
  'enviar', 'ventana_chat', 'abrir_chat', 'crear_flujo', 'abrir_lienzo_flujo', 'agregar_nodo_flujo', 'configurar_nodo_flujo', 'iniciar_flujo',
  'rama_crear', 'rama_solicitar', 'crear_sala_compartida', 'gestionar_sala_compartida', 'gestionar_publicacion_flujo', 'responder_permiso', 'preparar_reinicio',
  'git_stage', 'git_commit', 'git_push', 'git_crear_pr',
  'terminal_abrir', 'terminal_enviar', 'terminal_capturar', 'terminal_cerrar',
  'agentes_acp_registrar', 'agentes_acp_probar', 'registrar_skill', 'vincular_skill_proyecto',
  'encolar_pasante', 'recursos_flujo', 'alertas_flujo', 'traspaso_flujo',
  'reanudar_corrida_flujo', 'validar_flujo_grafo',
]);

const esHiloDeSala = (x) => !!(x?.esSalaHost || x?.esSalaInvitado);

function auditarPermisoMcp(d, { permitir, actorHilo, resultado }) {
  invoke('bitacora_auditar_permiso_mcp', {
    hilo: String(d.hilo || ''),
    requestId: String(d.request_id || ''),
    nombre: 'permiso',
    permitir,
    actorHilo: actorHilo ? String(actorHilo) : null,
    resultado,
  }).catch(() => {});
}

function prohibirEnSala(origen, accion) {
  if (esHiloDeSala(origen)) throw new Error(`[Seguridad] Un chat de Sala Compartida no puede ejecutar «${accion}».`);
}

function prohibirSoloLectura(origen, accion) {
  prohibirEnSala(origen, accion);
  if (origen?.modo === 'plan' || origen?.consultaActiva?.forzarModoPlan) {
    throw new Error(`[Seguridad] «${accion}» no está permitido en modo plan (sólo lectura).`);
  }
  if (origen?._forzarSinBypassHttp) throw new Error(`[Seguridad] Una ejecución disparada por webhook no puede ejecutar «${accion}».`);
}

function exigirActorDeEscritura(origen, accion, { bypass = false } = {}) {
  if (!origen || origen.estado === 'cerrado') {
    throw new Error(`[Seguridad] «${accion}» requiere un chat con identidad verificada y techo suficiente; una petición anónima no puede ejecutarlo.`);
  }
  prohibirSoloLectura(origen, accion);
  if (bypass && origen.modo !== MODO_SIN_PREGUNTAR) {
    throw new Error(`[Seguridad] «${accion}» requiere que el chat que lo pide esté en modo bypassPermissions.`);
  }
  return origen;
}

async function carpetaDeControl(d, origen, accion) {
  const cruda = d.cwd || origen?.cwd || hiloActual()?.cwd;
  if (!cruda) throw new Error(`Falta la carpeta (cwd) para «${accion}».`);
  return d.cwd ? validarCarpetaControl(String(d.cwd)) : cruda;
}

async function terminalPropia(d, actor) {
  const sesionId = String(d.sesion_id || d.sesionId || '');
  if (!sesionId) throw new Error('Falta sesion_id.');
  const lista = await invoke('pty_listar');
  const s = (Array.isArray(lista) ? lista : lista?.sesiones || []).find((o) => String(o.sesionId) === sesionId);
  if (!s) throw new Error(`No existe la terminal ${sesionId}.`);
  if (String(s.hilo ?? '') !== hiloIdDeMotor(actor)) throw new Error('[Seguridad] Esa terminal no la abrió este chat.');
  return sesionId;
}

const PROVS_SKILL = ['claude', 'codex', 'gemini'];

function rutaNormalizada(ruta) {
  const casa = String(E.home || '').replace(/\/+$/, '');
  const partes = [];
  for (const p of String(ruta || '').trim().replace(/^(~|\$HOME|\$\{HOME\})(?=\/|$)/, casa).split('/')) {
    if (!p || p === '.') continue;
    if (p === '..') partes.pop();
    else partes.push(p);
  }
  return `/${partes.join('/')}`;
}

const ALIAS_DE_VOLUMEN = [/^\/\.nofollow(?=\/)/, /^\/system\/volumes\/data(?=\/)/, /^\/volumes\/[^/]+(?:\/system\/volumes\/data)?(?=\/users\/)/];

function rutaSinAlias(ruta) {
  let r = rutaNormalizada(ruta).toLowerCase();
  let previa;
  do {
    previa = r;
    for (const alias of ALIAS_DE_VOLUMEN) r = r.replace(alias, '');
  } while (r !== previa);
  return r;
}

function esCarpetaPersonal(ruta) {
  const r = rutaSinAlias(ruta);
  const casa = rutaSinAlias(E.home);

  return r === '/' || r === casa || casa.startsWith(`${r}/`) || /^\/users\/[^/]+$/.test(r)
    || rutaSinAlias(`${r}/.claude/skills`) === `${casa}/.claude/skills`;
}

async function exigirCarpetaDeProyecto(cwd) {
  const raices = await Promise.resolve(invoke('raices', { cwds: [cwd] })).catch(() => null);
  if (esCarpetaPersonal(cwd) || (raices?.[cwd] && esCarpetaPersonal(raices[cwd]))) {
    throw new Error('[Seguridad] No se puede registrar una skill de ámbito «proyecto» sobre la carpeta personal; usa ámbito «global» con bypassPermissions.');
  }
  return cwd;
}

function archivoObjetivoDeStage(d) {
  const lista = Array.isArray(d.archivos) ? d.archivos.map(String) : [];
  const objetivo = d.archivo ? String(d.archivo) : lista.length === 1 ? lista[0] : null;
  if (!d.parche) return objetivo;
  const parche = String(d.parche);
  const cabeceras = parche.match(/^diff --git /gm)?.length || 0;
  const destinos = parche.match(/^--- [^\n]*\n\+\+\+ /gm)?.length || 0;
  if (!objetivo || d.todo === true || lista.length > 1 || (lista.length === 1 && lista[0] !== objetivo) || cabeceras > 1 || destinos > 1) {
    throw new Error('[Seguridad] Un parche exige exactamente un archivo objetivo (`archivo` o `archivos` con un solo elemento) y no puede tocar otros.');
  }
  return objetivo;
}

function flujoDeControl(d) {
  const ref = String(d.flujo_id ?? d.flujoId ?? '').trim();
  if (!ref) throw new Error('Falta flujo_id.');
  const sl = ref.replace(/^@/, '').toLowerCase();
  const f = flujoDe(ref) || flujos().find((o) => slugDeFlujo(o) === sl || String(o.nombre || '').toLowerCase() === sl);
  if (!f) throw new Error(`No encontré el flujo «${ref}».`);
  return f;
}

async function accionOla3(accion, d, origen) {
  prohibirEnSala(origen, accion);
  switch (accion) {
    case 'daemon_estado':
      return invoke('daemon_estado_cmd');
    case 'encolar_pasante': {
      const actor = exigirActorDeEscritura(origen, accion);
      const f = flujoDeControl(d);
      const rol = String(d.rol || '').trim();
      const mensaje = String(d.mensaje || '').trim();
      if (!rol || !mensaje) throw new Error('Faltan rol y mensaje.');
      if (!f.nodos?.some((n) => n.rol === rol)) throw new Error(`El flujo «${f.nombre}» no tiene el rol «${rol}».`);
      return invoke('flujo_v2_encolar_pasante', { flujoId: f.id, rol, mensaje, etiqueta: String(d.etiqueta || actor.titulo || 'chat').slice(0, 64) });
    }
    case 'estado_cola_flujo':
      return invoke('flujo_v2_estado_cola', { flujoId: flujoDeControl(d).id, rol: d.rol ? String(d.rol) : null });
    case 'esperar_pasantes': {
      const timeout = Number(d.timeout_ms ?? d.timeoutMs);
      return invoke('flujo_v2_esperar_pasantes', {
        flujoId: flujoDeControl(d).id,
        roles: Array.isArray(d.roles) && d.roles.length ? d.roles.map(String) : null,
        timeoutMs: timeout > 0 ? Math.round(timeout) : null,
      });
    }
    case 'corridas_flujo': {
      const corridaId = d.corrida_id ?? d.corridaId;
      const limite = Number(d.limite);
      return invoke('flujo_v2_corridas_listar', {
        flujoId: flujoDeControl(d).id,
        corridaId: corridaId ? String(corridaId) : null,
        limite: limite > 0 ? Math.min(100, Math.round(limite)) : null,
      });
    }
    default:
      throw new Error(`Acción desconocida: ${accion}`);
  }
}

async function accionOla2(accion, d, origen) {
  switch (accion) {
    case 'git_estado': {
      prohibirEnSala(origen, accion);
      return invoke('git_studio_estado', { cwd: await carpetaDeControl(d, origen, accion) });
    }
    case 'git_stage': {
      const actor = exigirActorDeEscritura(origen, accion);
      const archivoObjetivo = archivoObjetivoDeStage(d);
      return invoke('git_studio_stage', {
        cwd: await carpetaDeControl(d, actor, accion),

        archivos: d.parche ? [] : Array.isArray(d.archivos) ? d.archivos.map(String) : d.archivo ? [String(d.archivo)] : [],
        parche: d.parche ? String(d.parche) : null,
        unstage: d.unstage === true,
        todo: d.todo === true,
        archivoObjetivo,
        sinHooks: actor.modo !== MODO_SIN_PREGUNTAR,
      });
    }
    case 'git_commit': {
      const actor = exigirActorDeEscritura(origen, accion, { bypass: d.enmendar === true });
      const mensaje = String(d.mensaje || '').trim();
      if (!mensaje) throw new Error('Falta el mensaje del commit.');
      return invoke('git_studio_commit', {
        cwd: await carpetaDeControl(d, actor, accion),
        mensaje,
        enmendar: d.enmendar === true,

        sinHooks: actor.modo !== MODO_SIN_PREGUNTAR,
      });
    }
    case 'git_push': {
      const actor = exigirActorDeEscritura(origen, accion, { bypass: true });
      return invoke('git_studio_push', {
        cwd: await carpetaDeControl(d, actor, accion),
        remoto: d.remoto || null,
        rama: d.rama || null,
        setUpstream: (d.set_upstream ?? d.setUpstream) === true,
        origen: 'mcp',
        sinHooks: actor.modo !== MODO_SIN_PREGUNTAR,
      });
    }
    case 'git_crear_pr': {
      const soloPrevisualizar = (d.solo_previsualizar ?? d.soloPrevisualizar) === true;
      if (soloPrevisualizar) prohibirSoloLectura(origen, accion);
      else exigirActorDeEscritura(origen, accion, { bypass: true });
      return invoke('git_studio_crear_pr', {
        cwd: await carpetaDeControl(d, origen, accion),
        titulo: d.titulo || null,
        cuerpo: d.cuerpo || null,
        base: d.base || null,
        borrador: d.borrador === true,
        soloPrevisualizar,
        origen: 'mcp',
      });
    }
    case 'indice_traspaso': {
      prohibirEnSala(origen, accion);
      const nombrado = d.hilo != null ? pestanaDeMotor(d.hilo) : null;
      const convId = d.conv_id || d.convId || (nombrado && !esHiloDeSala(nombrado) ? nombrado.conv : null) || origen?.conv || hiloActual()?.conv;
      if (!convId) throw new Error('Indica conv_id: no hay una conversación registrada.');
      return invoke('contexto_indice_traspaso', { convId: String(convId) });
    }
    case 'cuotas_estado': {
      prohibirEnSala(origen, accion);
      await Promise.all(Object.keys(PROV).map((k) => registrarSnapshotCuota(k, CUOTA[k])));
      const est = await sincronizarCuotasNucleo({ refrescar: d.refrescar === true });
      if (!est) throw new Error('El núcleo no devolvió el estado de cuotas.');
      return d.proveedor ? { ...est, proveedores: (est.proveedores || []).filter((p) => p.proveedor === d.proveedor) } : est;
    }
    case 'agentes_acp_listar': {
      prohibirEnSala(origen, accion);
      const agentes = await cargarAgentesAcp();
      if (!agentes) throw new Error('No se pudo consultar el catálogo ACP.');
      return {
        agentes: agentes.map(({ env, ...a }) => ({ ...a, proveedor: `acp:${a.id}`, enUso: !!PROV[`acp:${a.id}`]?.disponible })),
      };
    }
    case 'agentes_acp_probar': {
      exigirActorDeEscritura(origen, accion, { bypass: true });
      const id = String(d.id || '').replace(/^acp:/, '');
      if (!id) throw new Error('Falta el id del agente.');
      const r = await invoke('acp_probar', { id, cwd: d.cwd ? await validarCarpetaControl(String(d.cwd)) : origen.cwd || null });
      await refrescarProveedoresAcp();
      return r;
    }
    case 'terminal_abrir': {
      const actor = exigirActorDeEscritura(origen, accion, { bypass: true });
      return nuevaTerminal({
        cwd: await carpetaDeControl(d, actor, accion),
        comando: d.comando ? String(d.comando) : null,
        args: Array.isArray(d.args) ? d.args.map(String) : null,
        titulo: String(d.titulo || `Agente · ${actor.titulo || actor.id}`).slice(0, 48),
        hilo: hiloIdDeMotor(actor),
        enfocar: false,
        origen: 'mcp',
        cols: Math.max(2, Math.min(500, Number(d.cols) || 100)),
        rows: Math.max(2, Math.min(500, Number(d.rows) || 24)),
      });
    }
    case 'terminal_enviar': {
      const actor = exigirActorDeEscritura(origen, accion, { bypass: true });
      const sesionId = await terminalPropia(d, actor);
      const datos = String(d.datos ?? d.texto ?? d.entrada ?? '') + (d.enter === true ? '\r' : '');
      if (!datos) throw new Error('Falta el texto a enviar.');
      return invoke('pty_escribir', { sesionId, datos, origen: 'mcp' });
    }
    case 'terminal_capturar': {
      const actor = exigirActorDeEscritura(origen, accion, { bypass: true });
      const sesionId = await terminalPropia(d, actor);
      return invoke('pty_capturar', {
        sesionId,
        ultimasLineas: Number(d.ultimas_lineas ?? d.ultimasLineas ?? 200),
        limpiarAnsi: (d.limpiar_ansi ?? d.limpiarAnsi) !== false,
      });
    }
    case 'terminal_cerrar': {
      const actor = exigirActorDeEscritura(origen, accion, { bypass: true });
      const sesionId = await terminalPropia(d, actor);
      const r = await invoke('pty_cerrar', { sesionId, origen: 'mcp' });
      await cerrarSesionPty(sesionId, { avisarNucleo: false });
      return r || { ok: true, sesionId };
    }
    case 'registrar_skill': {
      const ambito = d.ambito === 'global' ? 'global' : 'proyecto';

      const actor = exigirActorDeEscritura(origen, accion, { bypass: ambito === 'global' });
      const permitidos = d.proyectos_permitidos ?? d.proyectosPermitidos;
      const r = await invoke('skill_registrar_cmd', {
        input: {
          nombre: String(d.nombre || ''), descripcion: String(d.descripcion || ''), cuerpo: String(d.cuerpo || ''), ambito,
          cwd: ambito === 'proyecto' ? await exigirCarpetaDeProyecto(await carpetaDeControl(d, actor, accion)) : null,

          proyectosPermitidos: Array.isArray(permitidos) ? permitidos.map(String) : null,
          proveedores: Array.isArray(d.proveedores) && d.proveedores.length ? d.proveedores.map(String) : PROVS_SKILL,
          excluirGit: (d.excluir_git ?? d.excluirGit) === true,
        },
      });
      SK.lista = [];
      return r;
    }
    case 'vincular_skill_proyecto': {
      const actor = exigirActorDeEscritura(origen, accion);
      const r = await invoke('skill_vincular_cmd', {
        nombre: String(d.nombre || ''),
        cwd: await exigirCarpetaDeProyecto(await carpetaDeControl(d, actor, accion)),
        proveedores: Array.isArray(d.proveedores) && d.proveedores.length ? d.proveedores.map(String) : PROVS_SKILL,
        excluirGit: (d.excluir_git ?? d.excluirGit) === true,
        desvincular: d.desvincular === true,
      });
      SK.lista = [];
      return r;
    }
    case 'validar_skill': {
      prohibirEnSala(origen, accion);
      const rutaONombre = String(d.ruta_o_nombre || d.ruta || d.nombre || '');
      if (!rutaONombre) throw new Error('Indica la ruta o el nombre de la skill.');
      return invoke('skill_validar_cmd', { rutaONombre, cwd: d.cwd || origen?.cwd || hiloActual()?.cwd || null });
    }
    default:
      throw new Error(`Acción desconocida: ${accion}`);
  }
}

const ACCIONES_DEL_NUCLEO = new Set(['rama_crear', 'rama_solicitar', 'consultar_flujo', 'recursos_flujo', 'alertas_flujo', 'traspaso_flujo', 'reanudar_corrida_flujo', 'validar_flujo_grafo',
  'encolar_pasante', 'estado_cola_flujo', 'esperar_pasantes']);

listen('control', async ({ payload: p }) => {
  const hiloVerificadoId = p.hiloVerificado === true && p.hilo != null && p.hilo !== '' ? String(p.hilo) : null;
  const d = p.datos || {};
  try {
    const origen = hiloVerificadoId != null ? pestanaDeMotor(hiloVerificadoId) || null : null;

    const origenOEnfocado = () => (hiloVerificadoId != null ? origen : hiloActual());

    const webhookAnonimo = !origen && [...E.hilos.values()].some((x) => x._forzarSinBypassHttp && x.estado !== 'cerrado');
    if (ACCIONES_VEDADAS_A_WEBHOOK.has(p.accion) && (origen?._forzarSinBypassHttp || webhookAnonimo)) {
      if (p.accion === 'responder_permiso') {
        auditarPermisoMcp(d, { permitir: d.permitir === true, actorHilo: hiloVerificadoId, resultado: 'rechazado_techo_insuficiente' });
      }
      throw new Error('[Seguridad] Una ejecución disparada por webhook no puede dar órdenes a otros agentes, cambiar flujos ni aprobar permisos.');
    }
    if (daemonPropietario() && ACCIONES_DEL_NUCLEO.has(p.accion)) throw new Error(`«${p.accion}» lo resuelve el núcleo, no la ventana.`);
    let r;
    switch (p.accion) {
      case 'estado':
        r = { actual: hiloVerificadoId, chats: [...E.hilos.values()].map((x) => resumenHilo(x, origen?.id)), flujos: flujos().map(resumenFlujo) };
        break;
      case 'proyectos': {
        const q = String(d.filtro || '').toLowerCase().trim();
        const favs = pref('favCarpetas', []).map((ruta) => ({ ruta, chats: 0, ultimo: 0 }));
        const todos = [...proyectos(), ...favs.filter((f) => !proyectos().some((g) => g.ruta === f.ruta))];
        r = { proyectos: todos.filter((g) => !q || g.ruta.toLowerCase().includes(q)).slice(0, 25).map((g) => ({ nombre: nombreCarpeta(g.ruta), ruta: g.ruta, chats: g.chats.length ?? g.chats, ultimo: g.ultimo ? new Date(g.ultimo).toISOString() : null })) };
        break;
      }
      case 'roles':
        r = { roles: Object.entries(ROLES).map(([tipo, x]) => ({ tipo, nombre: x.nombre, prompt: x.prompt })) };
        break;
      case 'flujos':
        r = { flujos: flujos().map(resumenFlujo) };
        break;
      case 'listar_flujos': {
        const soloReut = d.solo_reutilizables !== false;
        const lista = typeof flujosReutilizables === 'function'
          ? flujosReutilizables(d.filtro || '', soloReut)
          : flujos();
        r = {
          total: lista.length,
          flujos: lista.map((fx) => ({
            id: fx.id,
            slug: typeof slugDeFlujo === 'function' ? slugDeFlujo(fx) : fx.id,
            invocacion: `@${typeof slugDeFlujo === 'function' ? slugDeFlujo(fx) : fx.id}`,
            nombre: fx.nombre,
            descripcion: fx.descripcion || '',
            reutilizable: typeof esFlujoReutilizable === 'function' ? esFlujoReutilizable(fx) : true,
            sinPreguntar: esFlujoSinPreguntar(fx),
            modoDespertar: fx.modoDespertar === 'persistente' ? 'persistente' : 'efimero',
            cwd: fx.cwd,
            proyecto: nombreCarpeta(fx.cwd),
            vivo: flujoVivo(fx),
            roles: (fx.nodos || []).map((n) => ({ rol: n.rol, tipo: n.tipo, nombre: n.nombre, cwd: n.cwd || fx.cwd })),
          })),
        };
        break;
      }
      case 'consultar_flujo': {
        if (typeof consultarFlujoExperto !== 'function') throw new Error('Motor de flujos expertos no disponible');
        r = await consultarFlujoExperto({
          flujoRef: d.flujo,
          mensaje: d.mensaje,
          modo: d.modo || null,
          hiloOrigen: hiloVerificadoId != null ? +hiloVerificadoId : null,
          sinBypass: webhookAnonimo,
          interactivo: false,
        });
        break;
      }
      case 'abrir_lienzo_flujo': {
        await asegurarProveedoresDetectados();
        const enfocado = origenOEnfocado();
        const cwdNorm = d.cwd ? await validarCarpetaControl(d.cwd) : (enfocado?.cwd || X.sel || E.home);

        const techoLienzo = techoBypassDeOrigen(origen);
        const cwdLienzo = d.id && flujoDe(d.id) && !techoLienzo ? '' : cwdNorm;
        let sinPreguntarLienzo;
        if (typeof d.sin_preguntar === 'boolean') {
          if (d.sin_preguntar && modoSeguroDesdeControl('bypassPermissions', origen) !== 'bypassPermissions') {
            throw new Error('[Seguridad] Activar sin_preguntar en un flujo por MCP requiere techo bypassPermissions.');
          }
          sinPreguntarLienzo = d.sin_preguntar;
        }
        const f = await abrirLienzoConstructor({
          id: d.id || null,
          nombre: d.nombre || '',
          cwd: cwdLienzo,
          origen: enfocado,
          convertirActual: !!d.convertir_actual,
          sinPreguntar: sinPreguntarLienzo,
          techoBypass: techoLienzo,
        });
        window.__TAURI__.window?.getCurrentWindow?.().setFocus().catch(() => {});
        r = resumenFlujo(flujoDe(f.id));
        break;
      }
      case 'agregar_nodo_flujo': {
        await asegurarProveedoresDetectados();
        const f = flujoDe(d.flujo);
        if (!f) throw new Error(`No existe el flujo ${d.flujo}`);
        await exigirProveedorAcp(d.proveedor);
        exigirPermisoCodigoDesdeControl(d.tipo, d, origen);
        const extraChat = resolverSpecChatNodo(d.chat, origen);
        const cwdNorm = d.cwd ? await validarCarpetaControl(d.cwd) : extraChat.cwd;
        const nodo = await desplegarNodoEnConstructor(f, {
          ...d,
          ...extraChat,
          proveedor: d.proveedor || extraChat.proveedor,
          modelo: d.modelo ?? extraChat.modelo,
          esfuerzo: d.esfuerzo ?? extraChat.esfuerzo,
          modo: modoSeguroDesdeControl(d.modo || extraChat.modo, origen),
          techoBypass: techoBypassDeOrigen(origen) ? undefined : false,
          cwd: cwdNorm,
        }, { desplegarChat: d.desplegar_chat !== false, retardoMs: 260, interactivo: false });
        r = { flujo: f.id, nodo: resumenFlujo(flujoDe(f.id)).nodos.find((o) => o.rol === nodo.rol), totalNodos: f.nodos.length };
        break;
      }
      case 'configurar_nodo_flujo': {
        await asegurarProveedoresDetectados();
        const f = flujoDe(d.flujo);
        if (!f) throw new Error(`No existe el flujo ${d.flujo}`);
        await exigirProveedorAcp(d.proveedor);
        const nExistente = f.nodos.find((o) => o.rol === d.rol || o.id === d.rol);
        exigirPermisoCodigoDesdeControl(nExistente?.tipo || d.tipo, d, origen);
        const cwdNorm = d.cwd ? await validarCarpetaControl(d.cwd) : undefined;
        const sinTecho = !techoBypassDeOrigen(origen);
        if (sinTecho && nExistente && !esNodoDeterminista(nExistente) && modoEfectivoNodoFlujo(f, nExistente) === MODO_SIN_PREGUNTAR) {
          throw new Error('[Seguridad] Un agente sin techo bypassPermissions no puede reconfigurar un nodo en «Sin preguntar»: la persona debe hacerlo desde la interfaz.');
        }
        const parcheCtrl = { ...d, cwd: cwdNorm, techoBypass: sinTecho ? false : undefined, techoModo: sinTecho ? modoSeguroDesdeControl(MODO_SIN_PREGUNTAR, origen) : undefined };
        if (d.modo) parcheCtrl.modo = modoSeguroDesdeControl(d.modo, origen);
        const nodo = await configurarNodoEnConstructor(f, d.rol, parcheCtrl, { forzar: !!d.forzar, desplegarChat: !!d.desplegar_chat, interactivo: false });
        r = { flujo: f.id, nodo: resumenFlujo(flujoDe(f.id)).nodos.find((o) => o.rol === nodo.rol) };
        break;
      }
      case 'crear_flujo': {
        const f = await flujoDesdeAgente(d, hiloVerificadoId);
        FL.sel = f.id;
        if (d.iniciar) {
          await esperarConstructorLibre(f.id);
          FL.modos = { ...(FL.modos || {}), [f.id]: 'monitor' };
          await iniciarFlujo(f, { origen: hiloVerificadoId != null ? +hiloVerificadoId : null, enfocar: false, interactivo: false });
          pintarFlujos(f.id);
        }
        tostada(`Flujo «${f.nombre}» creado${d.iniciar ? ' e iniciado' : ''}`, 3500);
        r = resumenFlujo(flujoDe(f.id));
        break;
      }
      case 'iniciar_flujo': {
        await asegurarProveedoresDetectados();
        const f = flujoDe(d.id);
        if (!f) throw new Error(`No existe el flujo ${d.id}`);
        if (typeof d.sin_preguntar === 'boolean') {
          if (d.sin_preguntar && modoSeguroDesdeControl('bypassPermissions', origen) !== 'bypassPermissions') {
            throw new Error('[Seguridad] Activar sin_preguntar en un flujo por MCP requiere techo bypassPermissions.');
          }
          await alternarSinPreguntarFlujo(f, d.sin_preguntar);
        }
        await esperarConstructorLibre(f.id);
        if (d.monitor !== false) FL.modos = { ...(FL.modos || {}), [f.id]: 'monitor' };
        await iniciarFlujo(f, { origen: hiloVerificadoId != null ? +hiloVerificadoId : null, enfocar: false, interactivo: false });
        fijarEstadoConstructor(f.id, { listo: true, paso: `Flujo «${f.nombre}» en marcha` });
        if (d.monitor !== false) irA('flujos', { flujo: f.id });
        r = resumenFlujo(f);
        break;
      }
      case 'ver_flujo': {
        const f = flujoDe(d.id);
        if (!f) throw new Error(`No existe el flujo ${d.id}`);
        r = { ...resumenFlujo(f), consultas: FL.consultas.filter((q) => q.flujo === f.id).slice(-20) };
        break;
      }
      case 'enviar': {
        const f = flujoDe(d.id);
        const n = f?.nodos.find((n) => n.rol === d.rol || n.id === d.rol);
        const tieneSelectorIntento = Object.hasOwn(d, 'corrida_id')
          || Object.hasOwn(d, 'corridaId')
          || Object.hasOwn(d, 'intento');
        if (tieneSelectorIntento) {
          if (!origen || esHiloDeSala(origen)) throw new Error('Se requiere un chat verificado para intervenir.');
          prohibirSoloLectura(origen, 'enviar_a_rol');
          const corridaSel = String(d.corrida_id ?? d.corridaId ?? '').trim();
          if (!corridaSel) throw new Error('corrida_id es obligatorio y no puede estar vacío al intervenir un intento temporal.');
          if (d.intento !== undefined && d.intento !== null) {
            const intNum = Number(d.intento);
            if (!Number.isInteger(intNum) || intNum < 1) throw new Error('intento debe ser un entero >= 1.');
          }
          if (!f || !n || d.al_vuelo === false) throw new Error('Selecciona un rol activo para intervenir al vuelo.');
          const destinos = await destinosGuiaDag(f.id);
          const enCorrida = destinos.filter((o) => o.corridaId === corridaSel && (o.nodoId === n.id || o.rol === d.rol));
          const intReq = (d.intento !== undefined && d.intento !== null) ? Number(d.intento) : null;
          let destino = null;
          if (intReq != null) {
            destino = enCorrida.find((o) => Number(o.intento) === intReq) || null;
          } else if (enCorrida.length > 1) {
            throw new Error('INTENTO_TEMPORAL_AMBIGUO: hay más de un nodo activo con ese rol en la corrida; indica intento.');
          } else {
            destino = enCorrida[0] || null;
          }
          if (!destino) throw new Error('INTENTO_TEMPORAL_EXPIRADO: la ejecución o el intento solicitado ya no está activo.');
          r = await guiarIntentoDag(destino, String(d.mensaje || ''));
          break;
        }
        let x = f && n && hiloDeNodo(f, n);
        if (f && n && (!x || (n.worktree && !n.chat))) x = await desplegarChatDeNodo(f, n, { interactivo: false });
        if (!x) throw new Error('Ese rol no tiene un chat abierto: inicia el flujo primero');
        if (hiloVerificadoId === hiloIdDeMotor(x)) throw new Error('No puedes enviarte un mensaje a ti mismo');
        if (x.pausaCuota) { x.pausaCuota = null; if (typeof pintarBannerCuota === 'function') pintarBannerCuota(x); }

        if (colaEnDaemon() && DAEMON_UI.contratoVinculos && x.esNodoFlujo && !x.efimero
          && x.estado !== 'arrancando' && !x._sesionMotorAlojado && !x._enviosEnCurso?.size
          && !DAEMON_UI.arranques.has(hiloIdDeMotor(x)) && !flujoPendienteDe(x)) {
          x.estado = 'inactivo';
        }
        if (colaEnDaemon() && !ocupado(x)) {
          await asegurarHiloEnNucleo(x);
          await refrescarCola(x);
          if (E.hilos.get(x.id) !== x || hiloVerificadoId === hiloIdDeMotor(x)) throw new Error('Cambió el destino del rol.');
        }
        if (colaEnDaemon() && (colaTieneRechazo(enColaDaemon(x)) || x.enviosPendientes?.some(envioC12DetieneCola))) {
          throw new Error('El rol tiene un envío anterior pendiente de revisión. No se agregó otro mensaje.');
        }
        const resultado = {};
        if (ocupado(x) || (colaEnDaemon() && x.colaPausada)) {
          const ok = await encolar(x, String(d.mensaje || ''), [], d.al_vuelo !== false, { resultado, conservarRedactor: true });
          if (ok === false) throw new Error('El rol no confirmó el mensaje.');
          r = { enviado: true, encolado: !resultado.alVuelo, alVuelo: !!resultado.alVuelo, rol: d.rol, chat: x.titulo };
          if (colaEnDaemon() && !resultado.alVuelo) r._acuseRol = resultado.acuseRol || {};
          break;
        }
        const texto = String(d.mensaje || '').trim();
        const envio = capturarEnvio(x, { textoVisible: texto, textoMotor: texto, adjuntos: [] }, false);
        envio.borrador = null;
        envio.desdeLote = false;
        if (!(await enviar(x, { envio, resultado }))) throw new Error('El rol no confirmó el mensaje. Revisa el chat antes de reintentar.');
        r = { enviado: true, rol: d.rol, chat: x.titulo };
        if (colaEnDaemon()) r._acuseRol = resultado.acuseRol || {};
        break;
      }
      case 'password': {
        await window.__TAURI__.window?.getCurrentWindow?.().setFocus().catch(() => {});
        r = await capturarSecreto(d || {});
        break;
      }
      case 'preparar_reinicio': {
        r = await prepararReinicio();
        break;
      }
      case 'ventana_chat':
        r = await controlarVentanaChat(origen, d);
        break;
      case 'abrir_chat': {
        const ok = await invoke('listar_carpeta', { ruta: d.cwd }).then(() => true).catch(() => false);
        if (!ok) throw new Error(`No existe la carpeta ${d.cwd}`);
        await exigirProveedorAcp(d.proveedor);
        const x = crearHilo(d.cwd, null, PROV[d.proveedor]?.disponible ? d.proveedor : undefined);
        x.modo = modoSeguroDesdeControl(x.modo, origen);
        pintarMensajes(x);
        if (d.mensaje) { x.ui.texto.value = d.mensaje; await enviar(x); }
        pintarTiras();
        tostada(`Chat abierto en ${nombreCarpeta(d.cwd)}`);
        r = resumenHilo(x);
        break;
      }
      case 'ver': {
        const esHtml = /\.html?$/i.test(String(d.ruta || '').split(/[#?:]/)[0]);
        const ajustar = ['dispositivo','ancho','alto','zoom','presentacion','fuentes'].some(k => d[k] != null);
        if (ajustar && (!hiloVerificadoId || !esHtml)) throw new Error('Se requiere un hilo identificado y una ruta HTML.');
        const vista = ajustar && VP.html?.ruta === d.ruta
          ? await VP.html.configurar(d) : await abrirVista(d.ruta, '', esHtml ? d : null);
        if (esHtml && !vista?.dispositivo) throw new Error('No se pudo abrir la vista HTML solicitada.');
        if (!vista?.presentacion || vista.presentacion === 'panel') window.__TAURI__.window?.getCurrentWindow?.().setFocus().catch(() => {});
        r = {
          abierto: d.ruta, ...(esHtml ? { vista } : {}),
          confinamiento: esHtml
            ? { nivel: 'preview_aislado', protocolo: 'preview://', redExterna: 'bloqueada', csp: "connect-src 'none'", sandbox: 'allow-scripts allow-forms' }
            : { nivel: 'visor_nativo', redExterna: 'no_aplica' },
          firmaCloudflared: { ...(await estadoFirmaCloudflared()), teamIdEsperado: TEAM_ID_CLOUDFLARE },
        };
        break;
      }
      case 'rama_listar': {
        const enfocado = origenOEnfocado();
        if (!enfocado) throw new Error('No se encontró el hilo actual');
        r = resumenEstadoGrupoRamas(enfocado);
        break;
      }
      case 'rama_leer': {
        const enfocado = origenOEnfocado();
        if (!enfocado) throw new Error('No se encontró el hilo actual');
        r = leerMensajesDeMiembroRama(enfocado, d.destino, d.ultimos);
        break;
      }
      case 'rama_crear': {
        await asegurarProveedoresDetectados();
        const enfocado = origenOEnfocado();
        if (!enfocado) throw new Error('No se encontró el hilo actual');
        if (enfocado.esRama) throw new Error('Las ramas no pueden crear sub-ramas; sólo el hilo principal (main) puede crear ramas.');
        const msgIni = String(d.mensaje || '').trim();
        const esperar = d.esperar !== false && !!msgIni;
        const rama = await crearRamaEnHilo(enfocado, {
          permisos: d.permisos,
          nombre: d.nombre || '',
          modo: d.modo === 'fork' ? 'fork' : 'blanco',
          proveedor: d.proveedor || '',
          modelo: d.modelo || '',
          esfuerzo: d.esfuerzo || '',
          mensaje: '',
          enfocar: false,
        });
        if (msgIni) {
          const res = await solicitarTrabajoEntreRamas(enfocado, {
            destino: `#${rama.ramaIndice}`,
            mensaje: msgIni,
            esperar,
          });
          r = { creada: `#${rama.ramaIndice}`, nombre: rama.ramaNombre, modo: rama.ramaModo, proveedor: rama.proveedor, ...res };
        } else {
          r = { creada: `#${rama.ramaIndice}`, nombre: rama.ramaNombre, modo: rama.ramaModo, proveedor: rama.proveedor };
        }
        break;
      }
      case 'rama_solicitar': {
        await asegurarProveedoresDetectados();
        const enfocado = origenOEnfocado();
        if (!enfocado) throw new Error('No se encontró el hilo actual');
        r = await solicitarTrabajoEntreRamas(enfocado, {
          destino: d.destino,
          mensaje: d.mensaje,
          esperar: d.esperar !== false,
        });
        break;
      }
      case 'sala_consultar_main': {
        if (typeof manejarConsultaMainDesdeSala !== 'function') throw new Error('Motor de salas compartidas no disponible');
        r = await manejarConsultaMainDesdeSala(origen, d);
        break;
      }
      case 'sala_entregar_hallazgo': {
        if (typeof manejarEntregaHallazgoSala !== 'function') throw new Error('Motor de salas compartidas no disponible');
        r = await manejarEntregaHallazgoSala(origen, d);
        break;
      }
      case 'gestionar_publicacion_flujo': {
        const f = flujoDe(d.flujo);
        if (!origen || esHiloDeSala(origen) || !f?.cwd || f.cwd !== origen.cwd || f.id !== d.flujo) {
          throw new Error('Se requiere un chat identificado en el mismo proyecto del flujo.');
        }
        if (d.accion !== 'estado' && !techoBypassDeOrigen(origen)) throw new Error('Sin permiso para cambiar la publicación.');
        if (d.accion === 'apagar') {
          await detenerEndpointFlujoV2(f, { silencioso: true });
          const baja = FL_V2.detenciones.get(f.id);
          if (baja?.pendiente || baja?.incierta || baja?.sinGuardar) throw new Error('No se confirmó la detención.');
        } else if (d.accion === 'plazo') {
          if (!PLAZOS_PUBLICACION.has(d.plazo)) throw new Error('Plazo de publicación no válido.');
          const previo = await refrescarEstadoEndpointFlujoV2(f, { reRender: false });
          if (!previo || FL_V2.publicando[f.id]) throw new Error('Revisa el estado de la publicación.');
          await aplicarCampoEndpointV2(f, 'plazo', d.plazo);
          await guardar(true, { confirmar: true });
        } else if (d.accion !== 'estado') throw new Error('Acción de publicación desconocida.');
        const estado = await refrescarEstadoEndpointFlujoV2(f, { reRender: false });
        if (!estado || (d.accion === 'apagar' && estado.activo)) throw new Error('No se confirmó el estado del webhook.');
        r = { flujo: f.id, activo: estado.activo, plazo: f.endpoint?.plazo || '1h', vence_ms: estado.vence_ms ?? null };
        break;
      }
      case 'crear_sala_compartida': {
        await asegurarProveedoresDetectados();
        const enfocado = origenOEnfocado();
        if (typeof crearSalaCompartidaDesdeControl !== 'function') throw new Error('Motor de salas compartidas no disponible');
        r = await crearSalaCompartidaDesdeControl(enfocado, d || {});
        break;
      }
      case 'gestionar_sala_compartida': {
        const enfocado = origenOEnfocado();
        if (typeof gestionarSalaCompartidaDesdeControl !== 'function') throw new Error('Motor de salas compartidas no disponible');
        r = await gestionarSalaCompartidaDesdeControl(enfocado, d || {});
        break;
      }
      case 'mapa_repo': {
        const enfocado = origenOEnfocado();
        const cwdObjetivo = d.cwd ? await validarCarpetaControl(d.cwd) : (enfocado?.cwd || X.sel || E.home);
        if (!cwdObjetivo) throw new Error('Falta la carpeta del proyecto (cwd) para generar el Mapa AST');
        const params = typeof obtenerDevParams === 'function' ? obtenerDevParams() : {};
        r = await invoke('repomap_generar', {
          solicitud: {
            cwd: cwdObjetivo,
            enfoque: d.enfoque || null,
            archivosFoco: Array.isArray(d.archivos_foco) ? d.archivos_foco : [],
            archivosSesion: [...(enfocado?.archivosTocados || [])],
            maxTokens: Number(d.max_tokens || params.repoMapMaxTokens || 1500),
          },
        });
        break;
      }
      case 'memoria_buscar': {
        const enfocado = origenOEnfocado();
        const proy = d.proyecto ? (d.proyecto === '*' ? '*' : await validarCarpetaControl(d.proyecto)) : (enfocado?.cwd || '*');
        const params = typeof obtenerDevParams === 'function' ? obtenerDevParams() : {};
        if (d.modo === 'push') {
          r = await invoke('memoria_preparar_push_cmd', {
            proyecto: proy,
            prompt: String(d.consulta || '').slice(0, 1200),
            umbralPush: Number(params.memoriaUmbralPush ?? 0.78),
            maxTokens: Number(params.memoriaMaxTokens ?? 800),
            pesoBm25: Number(params.pesoBm25 ?? 0.45),
            pesoVector: Number(params.pesoVector ?? 0.55),
            decayDias: Number(params.decayDias ?? 45),
          });
          break;
        }
        r = await invoke('memoria_buscar_cmd', {
          solicitud: {
            proyecto: proy,
            consulta: String(d.consulta || ''),
            limite: Number(d.limite || 8),
            incluirObsoletas: !!d.incluir_obsoletas,
            pesoBm25: Number(params.pesoBm25 ?? 0.45),
            pesoVector: Number(params.pesoVector ?? 0.55),
            decayDias: Number(params.decayDias ?? 45),
            modoTelemetria: 'pull',
          },
        });
        break;
      }
      case 'memoria_guardar': {
        const enfocado = origenOEnfocado();
        const proy = d.proyecto ? (d.proyecto === '*' ? '*' : await validarCarpetaControl(d.proyecto)) : (enfocado?.cwd || '*');
        r = await invoke('memoria_guardar_cmd', {
          entrada: {
            proyecto: proy,
            capa: d.capa || 'decision',
            titulo: String(d.titulo || ''),
            contenido: String(d.contenido || ''),
            tags: Array.isArray(d.tags) ? d.tags : [],
            archivosVinculados: Array.isArray(d.archivos_vinculados) ? d.archivos_vinculados : [...(enfocado?.archivosTocados || [])].slice(0, 6),
            convId: enfocado?.conv || null,
            reemplazaA: d.reemplaza_a || null,
          },
        });
        break;
      }
      case 'memoria_timeline': {
        const enfocado = origenOEnfocado();
        const proy = d.proyecto ? (d.proyecto === '*' ? '*' : await validarCarpetaControl(d.proyecto)) : (enfocado?.cwd || '*');
        r = await invoke('memoria_timeline_cmd', {
          proyecto: proy,
          limite: Number(d.limite || 30),
          incluirObsoletas: !!d.incluir_obsoletas,
        });
        break;
      }
      case 'historial': {
        const enfocado = origenOEnfocado();
        const cid = d.id ? idCanonico(d.id) : (enfocado?.conv || (enfocado?.sessionId && idCanonico(enfocado.sessionId)));
        if (cid && convDe(cid)) {
          const propio = enfocado?.conv === cid;
          const chatIdLectura = (propio ? enfocado.chatId : convDe(cid)?.chatId) || null;
          if (propio && d.corte == null) await volcarDiario(enfocado);
          r = await invoke('diario_consultar', {
            id: cid, chatIdLectura, corte: d.corte ?? null,
            desde: d.desde ?? null, limite: d.limite ?? 40, buscar: d.buscar ?? null,
          });
          if (chatIdLectura && (propio ? enfocado.conv !== cid || enfocado.chatId !== chatIdLectura : convDe(cid)?.chatId !== chatIdLectura)) {
            throw new Error('Cambió el chat de la consulta. Vuelve a abrir su historial.');
          }
          if (d.corte != null && d.corte !== 'nuevo' && r?.corte !== d.corte) {
            throw new Error('Cambió el historial. Solicita un corte nuevo.');
          }
        } else if (d.corte != null && d.corte !== 'nuevo') {
          throw new Error('El diario ya no está disponible. Vuelve a abrir el historial.');
        } else if (enfocado && (!d.id || cid === enfocado.conv || (enfocado.sessionId && cid === idCanonico(enfocado.sessionId)))) {
          const lim = Math.max(1, Math.min(200, +(d.limite || 40)));
          const q = String(d.buscar || '').trim().toLowerCase();
          const desde = Math.max(1, +(d.desde || 1));
          const todos = enfocado.mensajes
            .filter((m) => !m.efimero && ['usuario', 'asistente', 'herramienta'].includes(m.rol))
            .map((m, i) => ({ seq: m.seq || (i + 1), rol: m.rol, prov: m.prov || enfocado.proveedor, texto: m.texto, nombre: m.nombre, resultado: m.resultado }));
          const filt = todos.filter((m) => m.seq >= desde && (!q || `${m.texto || ''} ${m.nombre || ''}`.toLowerCase().includes(q)));
          r = { id: cid || String(enfocado.id), total: todos.length, devueltos: Math.min(lim, filt.length), mensajes: filt.slice(0, lim) };
        } else {
          throw new Error(d.id ? 'No hay diario disponible para la conversación solicitada.' : 'Indica el id de la conversación a consultar');
        }
        break;
      }
      case 'telemetria_replay_offline': {
        const params = typeof obtenerDevParams === 'function' ? obtenerDevParams() : {};
        const e = d.parametros || d;
        r = await invoke('telemetria_replay_offline', {
          parametros: {
            umbralPush: Number(e.umbralPush ?? e.umbral_push ?? params.memoriaUmbralPush),
            pesoBm25: Number(e.pesoBm25 ?? e.peso_bm25 ?? params.pesoBm25),
            pesoVector: Number(e.pesoVector ?? e.peso_vector ?? params.pesoVector),
            decayDias: Number(e.decayDias ?? e.decay_dias ?? params.decayDias),
            maxTokens: Math.round(Number(e.maxTokens ?? e.max_tokens ?? params.memoriaMaxTokens)),
            rotAlertaPct: Number(e.rotAlertaPct ?? e.rot_alerta_pct ?? params.rotAlertaPct),
            rotPesoStale: Number(e.rotPesoStale ?? e.rot_peso_stale ?? params.rotPesoStaleReads),
            rotPesoRuido: Number(e.rotPesoRuido ?? e.rot_peso_ruido ?? params.rotPesoOutputsViejos),
          },
        });
        break;
      }
      case 'telemetria_benchmark_flags': {
        r = await invoke('telemetria_benchmark_flags', {
          dias: Number(d.dias ?? 7),
          proyecto: d.proyecto ? await validarCarpetaControl(d.proyecto) : null,
        });
        break;
      }
      case 'bitacora_consultar': {
        const e = d.filtro && typeof d.filtro === 'object' ? d.filtro : d;
        r = await invoke('bitacora_consultar', {
          filtro: {
            tabla: e.tabla || null,
            nivel: e.nivel || null,
            buscar: e.buscar || null,
            desdeMs: e.desdeMs ?? e.desde_ms ?? null,
            limite: Number(e.limite || 100),
          },
        });
        break;
      }
      case 'git_estado':
      case 'git_stage':
      case 'git_commit':
      case 'git_push':
      case 'git_crear_pr':
      case 'indice_traspaso':
      case 'cuotas_estado':
      case 'agentes_acp_listar':
      case 'agentes_acp_probar':
      case 'terminal_abrir':
      case 'terminal_enviar':
      case 'terminal_capturar':
      case 'terminal_cerrar':
      case 'registrar_skill':
      case 'vincular_skill_proyecto':
      case 'validar_skill':
        r = await accionOla2(p.accion, d, origen);
        break;
      case 'daemon_estado':
      case 'encolar_pasante':
      case 'estado_cola_flujo':
      case 'esperar_pasantes':
      case 'corridas_flujo':
        r = await accionOla3(p.accion, d, origen);
        break;
      case 'permisos_pendientes':
      case 'responder_permiso':

        throw new Error('[Seguridad] Los permisos por MCP/CLI los atiende el daemon: requiere un chat con identidad verificada y «daemonPropietario» activo.');
      case 'cambiar_modelo': {
        if (esHiloDeSala(origen) || origen?._forzarSinBypassHttp) {
          throw new Error('[Seguridad] Un hilo de Sala o ejecución de Webhook no puede cambiar proveedores ni modelos.');
        }
        await asegurarProveedoresDetectados();
        const provNorm = typeof normalizarAliasProveedorControl === 'function' ? normalizarAliasProveedorControl(d.proveedor) : (d.proveedor || '');
        if (provNorm) await exigirProveedorAcp(provNorm);
        if (!String(d.proveedor || '').trim() && !String(d.modelo || '').trim() && !String(d.esfuerzo || '').trim()) {
          throw new Error('Indica al menos `proveedor`, `modelo` o `esfuerzo` para realizar el cambio.');
        }

        if (d.flujo) {
          if (origen && !techoBypassDeOrigen(origen) && origen.flujo?.flujo !== d.flujo) {
            throw new Error('[Seguridad] Cambiar el proveedor o modelo de un flujo externo exige techo bypassPermissions o la CLI de la persona.');
          }
          const f = (typeof buscarFlujoExperto === 'function' && buscarFlujoExperto(d.flujo)) || flujoDe(d.flujo);
          if (!f) throw new Error(`No existe el flujo «${d.flujo}».`);
          const filtroProv = d.desde_proveedor && typeof normalizarAliasProveedorControl === 'function'
            ? normalizarAliasProveedorControl(d.desde_proveedor)
            : '';
          const rolObj = String(d.rol || '').trim();
          const candidatos = (f.nodos || []).filter((n) => {
            if (typeof esNodoDeterminista === 'function' && esNodoDeterminista(n)) return false;
            if (rolObj && rolObj !== '*' && n.rol !== rolObj && n.id !== rolObj) return false;
            if (filtroProv && n.proveedor !== filtroProv) return false;
            return true;
          });
          if (!candidatos.length) {
            throw new Error(`No hay nodos de agente en «${f.nombre}» que coincidan con ${rolObj || filtroProv || 'el criterio indicado'}.`);
          }
          const destinos = candidatos.map((n) => resolverDestinoModeloControl(
            { proveedor: d.proveedor, modelo: d.modelo, esfuerzo: d.esfuerzo },
            n.proveedor || 'claude',
            n.modelo || '',
          ));
          if (String(d.modelo || '').trim() && destinos.some((dest) => esProvAcp(dest.proveedor))) {
            throw new Error('Para cambiar un modelo ACP, dirige la petición al chat alojado del rol.');
          }
          const cambiados = [];
          for (const [i, n] of candidatos.entries()) {
            const dest = destinos[i];
            const xPrev = hiloDeNodo(f, n);
            let traspasoPrev = null;
            if (xPrev && dest.proveedor !== n.proveedor && xPrev.mensajes?.length) {
              const extracto = xPrev.mensajes
                .filter((m) => !m.efimero && (m.rol === 'usuario' || m.rol === 'asistente'))
                .slice(-8)
                .map((m) => `${m.rol === 'usuario' ? 'Encargo' : 'Respuesta'}: ${String(m.texto || '').slice(0, 800)}`)
                .join('\n\n');
              if (extracto) {
                traspasoPrev = `[Contexto previo del rol «${n.rol}» antes de cambiar de ${PROV[n.proveedor]?.nombre || n.proveedor} a ${PROV[dest.proveedor]?.nombre || dest.proveedor}]\n\n${extracto}`;
              }
            }
            const provAntes = n.proveedor;
            if (dest.proveedor !== n.proveedor) {
              if (xPrev && esHiloInternoDeFlujo(xPrev)) {
                if (ocupado(xPrev)) invoke('hilo_interrumpir', { hilo: hiloIdDeMotor(xPrev) }).catch(() => {});
                if (typeof liberarRecursosHilo === 'function') liberarRecursosHilo(xPrev);
                xPrev.cerradas.add(xPrev.gen);
                invoke('hilo_cerrar', { hilo: hiloIdDeMotor(xPrev), conservarTerminales: true }).catch(() => {});
                desmontarHiloCerrado(xPrev);
              }
              n.proveedor = dest.proveedor;
              delete n.sesionInterna;
              delete n.hilo;
              n.modelo = dest.modelo !== null ? dest.modelo : '';
            } else if (dest.modelo !== null) {
              n.modelo = dest.modelo;
            }
            if (dest.esfuerzo !== null) n.esfuerzo = dest.esfuerzo;
            if (flujoVivo(f) || f.vivo) {
              const xNuevo = await desplegarChatDeNodo(f, n);
              if (xNuevo && traspasoPrev && !xNuevo.traspaso) xNuevo.traspaso = traspasoPrev;
              if (xNuevo && provAntes === n.proveedor && xNuevo.estado !== 'inactivo' && typeof aplicarConfigEnVivo === 'function') {
                aplicarConfigEnVivo(xNuevo, { modelo: n.modelo, esfuerzo: n.esfuerzo });
              }
            }
            cambiados.push({ rol: n.rol, proveedorAnterior: provAntes, proveedor: n.proveedor, modelo: n.modelo || 'auto', esfuerzo: n.esfuerzo || 'auto' });
          }
          guardarFlujo(f);
          if (E.vista?.tipo === 'flujos' && FL.sel === f.id) pintarFlujos(f.id);
          pintarTiras();
          pintarLateral();
          tostada(`Flujo «${f.nombre}»: ${cambiados.length} nodo${cambiados.length === 1 ? '' : 's'} actualizado${cambiados.length === 1 ? '' : 's'}`, 2800);
          r = { ok: true, flujo: f.id, nombre: f.nombre, nodosActualizados: cambiados };
          break;
        }

        let xDest = null;
        const hRef = String(d.hilo || '').trim();
        if (!hRef || hRef === 'actual') {
          xDest = origen || hiloActual() || (E.activo != null ? E.hilos.get(E.activo) : null);
        } else if (hRef.startsWith('#') && origen && typeof resolverDestinoRama === 'function') {
          xDest = resolverDestinoRama(origen, hRef);
        } else {
          xDest = (!isNaN(+hRef) && pestanaDeMotor(hRef))
            || [...E.hilos.values()].find((h) => h.conv === hRef || h.sessionId === hRef)
            || null;
        }
        if (!xDest) throw new Error(`No encontré el chat destino «${hRef || 'actual'}».`);
        if (esHiloDeSala(xDest)) throw new Error('[Seguridad] No se puede cambiar el proveedor de una Sala Compartida.');
        if (origen && xDest.id !== origen.id && !techoBypassDeOrigen(origen)) {
          const mismoGrupo = typeof mainDeHilo === 'function' && !origen.esRama && mainDeHilo(xDest)?.id === origen.id;
          if (!mismoGrupo) {
            throw new Error('[Seguridad] Un agente sin techo bypassPermissions sólo puede cambiar su propio modelo o el de sus ramas directas.');
          }
        }
        const dest = resolverDestinoModeloControl(
          { proveedor: d.proveedor, modelo: d.modelo, esfuerzo: d.esfuerzo },
          xDest.proveedor,
          xDest.modelo || '',
        );
        await exigirModeloAcp(xDest, dest, d);
        const specCambio = {
          proveedor: dest.proveedor,
          modelo: dest.modelo,
          esfuerzo: dest.esfuerzo,
          continuarMensaje: d.continuar_mensaje || '',
        };

        const modeloAcp = esProvAcp(dest.proveedor) && !!dest.modelo;
        if ((ocupado(xDest) || modeloAcp) && daemonPropietario() && dest.proveedor === xDest.proveedor) {
          const duranteTurno = ocupado(xDest);
          delete xDest._cambioModeloPendiente;
          await soltarColaDelRelevo(xDest);
          r = await programarModeloEnDaemon(xDest, specCambio);
          if (modeloAcp) r = { ...r, estado: 'pendiente', programadoAlCerrarTurno: duranteTurno };
        } else if (ocupado(xDest)) {
          if (daemonPropietario()) {
            const aplicado = await relevarAlCerrarTurno(xDest, specCambio);
            if (aplicado) { r = aplicado; break; }
          } else {
            xDest._cambioModeloPendiente = specCambio;
          }
          tostada(`Cambio programado al cerrar turno → ${PROV[dest.proveedor]?.nombre || dest.proveedor}${dest.modelo ? ` · ${nombreModelo(dest.proveedor, dest.modelo) || dest.modelo}` : ''}`, 2800);
          r = {
            ok: true,
            programadoAlCerrarTurno: true,
            hilo: hiloIdDeMotor(xDest),
            proveedorActual: xDest.proveedor,
            proveedorDestino: dest.proveedor,
            modeloDestino: dest.modelo ?? (xDest.modelo || 'auto'),
            esfuerzoDestino: dest.esfuerzo ?? (xDest.esfuerzo || 'auto'),
          };
        } else {
          r = await aplicarCambioModeloEnHilo(xDest, specCambio);
        }
        break;
      }
      case 'transcribir_audio': {
        if (!origen) throw new Error('transcribir_audio exige un chat identificado.');
        if (origen.esSalaHost || origen.esSalaInvitado || origen._forzarSinBypassHttp) throw new Error('[Seguridad] transcribir_audio no está disponible en salas ni en corridas HTTP.');
        r = await transcribirAudioParaChat(origen, d);
        break;
      }
      default:
        throw new Error(`Acción desconocida: ${p.accion}`);
    }
    responderControl(p.id, r);
  } catch (e) {
    responderControl(p.id, { error: String(e.message || e) });
  }
});
