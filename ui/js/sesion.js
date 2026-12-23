/* Envío, turno y sesión. */

const ocupado = (x) => x.estado === 'trabajando' || x.estado === 'arrancando';
const estaMirandoHilo = (x) => !!(
  x && E.enfocada && !document.hidden && (
    (E.vista.tipo === 'hilos'
      && (E.visibles || []).includes(typeof idTabRaiz === 'function' ? idTabRaiz(x) : x.id)
      && (typeof hiloVisibleEnPane === 'function' ? hiloVisibleEnPane(x) : E.activo === x.id))
    || (E.vista.tipo === 'flujos' && typeof hiloEnVisorFlujo === 'function' && hiloEnVisorFlujo()?.id === x.id)
  )
);

function pintarBotonEnviar(x) {
  const u = x.ui, trabajando = ocupado(x), hayEntrada = u.texto.value.trim() || x.adjuntos.length ||
    (typeof hayDictadoParaEnviar === 'function' && hayDictadoParaEnviar(x));
  const encolar = trabajando && hayEntrada;

  const cargando = trabajando && !encolar && colaEnDaemon() && !puedeDetener(x);

  if (colaEnDaemon()) u.enviar.disabled = cargando || (!trabajando && !hayEntrada);
  u.enviar.classList.toggle('parar', trabajando && !encolar);
  u.enviar.classList.toggle('encolar', !!encolar);
  const nCola = (x.cola || []).filter((m) => m.modo === 'local').length;
  u.enviar.title = encolar && x._compactandoDesde
    ? 'Añadir a la cola mientras se compacta el contexto (↵)'
    : encolar
    ? `Apilar en cola (↵) · entrarán todos juntos · ⌃↵ inyectar al vuelo sin detener${nCola ? ` · ${nCola} en cola` : ''}`
    : cargando ? 'Detener estará disponible al terminar de cargar' : trabajando ? 'Detener (Esc · ⌘.)' : x.forkPendiente ? 'Reintentar el envío a la copia (↵)' : 'Enviar (↵)';
  const icono = trabajando && !encolar ? IC.parar : IC.enviar;
  if (u.enviar._icono !== icono) {
    u.enviar.innerHTML = icono;
    u.enviar._icono = icono;
  }
}
function sincronizarVigiliaSistema() {
  const activa = [...E.hilos.values()].some((h) => ocupado(h) || !!h.pausaCuota);
  if (E._vigiliaActiva === activa) return;
  E._vigiliaActiva = activa;
  invoke('vigilia_fijar', { activa }).catch(() => {});
}

function modeloAcpMasReciente(a, b) {
  if (!a) return b;
  if (!b) return a;
  const ca = a.compatibilidadAcp;
  const cb = b.compatibilidadAcp;
  const orden = (ca.generacionAcp ?? 0) - (cb.generacionAcp ?? 0)
    || (ca.revisionModelo ?? 0) - (cb.revisionModelo ?? 0);
  return orden >= 0 ? a : b;
}

function mismoMotorModeloAcp(a, b) {
  return !!a && !!b && a.hiloId === b.hiloId && a.gen === b.gen && a.pid === b.pid
    && a.proveedor === b.proveedor && a.sesionMotor === b.sesionMotor && a.chatId === b.chatId
    && a.convId === b.convId && a.compatibilidadAcp.generacionAcp === b.compatibilidadAcp.generacionAcp;
}

function sesionModeloAcp(x) {
  if (!esProvAcp(x.proveedor) || x.estado === 'inactivo' || x.forkPendiente) return null;
  const hilo = String(hiloIdDeMotor(x));
  const evento = x._modeloAcp;
  const vinculo = vinculoAlojado(hilo);
  if (!vinculo) {
    return evento && !evento.alojado && !x._sesionMotorAlojado && evento.hiloId === hilo
      && evento.proveedor === x.proveedor && evento.sesionMotor === x.sessionId
      && evento.gen === (x.gen === -1 ? x._genMotorLocal : x.gen) ? evento : null;
  }
  if (vinculo.x !== x || vinculo.forkPadre || vinculo.chatId !== x.chatId) return null;
  const motor = DAEMON_UI.motoresPorChatId.get(x.chatId);
  const vigente = (m) => m?.compatibilidadAcp && m.pid === DAEMON_UI.pid
    && motorAcpCoincide(m, vinculo, x.proveedor, DAEMON_UI.pid);
  return modeloAcpMasReciente(vigente(evento) ? evento : null, vigente(motor) ? motor : null);
}

function aplicarModeloEfectivoAcp(x, modelo) {
  x.modeloReal = modelo || '';
  x.modelo = x.modeloReal;
  if (x.arrancado) x.arrancado.modelo = x.modeloReal;
}

function conciliarModeloAcp(x) {
  const datos = sesionModeloAcp(x)?.compatibilidadAcp;
  if (datos && Object.hasOwn(datos, 'modeloActual')) aplicarModeloEfectivoAcp(x, datos.modeloActual);
}

function modeloRespuestaSesion(x) {
  if (!esProvAcp(x.proveedor)) return modeloActivoId(x);
  const datos = sesionModeloAcp(x)?.compatibilidadAcp;
  return datos && Object.hasOwn(datos, 'modeloActual') ? datos.modeloActual || '' : x.modeloReal || '';
}

function proyectarModeloAcp(x, payload) {
  const { ev, gen } = payload;
  const datos = ev.compatibilidadAcp;
  if (!Number.isSafeInteger(datos?.generacionAcp) || !Number.isSafeInteger(datos.revisionModelo)) return false;
  const inicio = ev.tipo === 'iniciado';
  if (inicio && datos.proveedor !== x.proveedor) return false;
  if (!inicio && x.estado === 'inactivo') return false;
  const hiloId = String(payload.hilo);
  const vinculo = payload.alojado ? vinculoAlojado(hiloId) : null;
  if (payload.alojado ? vinculo?.x !== x || vinculo.gen !== gen : datos.generacionAcp !== gen) return false;
  const sesionMotor = datos.sesionMotor;
  const esperada = inicio ? ev.session_id : vinculo?.sesionMotor || x.sessionId;
  if (!sesionMotor || sesionMotor !== esperada || (vinculo?.sesionMotor && vinculo.sesionMotor !== sesionMotor)) return false;
  const ficha = {
    hiloId, gen, sesionMotor, alojado: !!payload.alojado, proveedor: x.proveedor,
    pid: vinculo?.pid, chatId: vinculo?.chatId, convId: vinculo?.convId, compatibilidadAcp: datos,
  };
  const anterior = sesionModeloAcp(x);
  const nueva = modeloAcpMasReciente(ficha, anterior);
  if (nueva !== ficha) return false;
  x._modeloAcp = ficha;
  aplicarModeloEfectivoAcp(x, datos.modeloActual);
  return true;
}

function textoEstadoDeTurno(x) {
  const pend = x.permisos.size ? x.mensajes.filter((m) => m.rol === 'permiso' && !m.resuelto).map((m) => m.nombre) : [];
  const espera = pend.includes('AskUserQuestion') ? 'Espera tu respuesta' : pend.includes('ExitPlanMode') ? 'Espera que revises el plan' : 'Esperando tu permiso';
  const pVivo = x.mensajes.find((m) => m.rol === 'pensando');
  const recibiendo = x._recibiendoContexto || (x._pausaRelevoPendiente && x.estado !== 'inactivo');
  return recibiendo && !x.permisos.size ? 'Recibiendo contexto…'
    : x._compactandoDesde && !x.permisos.size
    ? (pVivo?.el?.isConnected && x.pegado ? '' : 'Compactando contexto…')
    : { inactivo: x.forkPendiente ? 'Copia pendiente de confirmación · pulsa Enviar para reintentar' : '', arrancando: 'Iniciando…', activo: '', trabajando: x.permisos.size ? espera : (pVivo?.verbo ? `${pVivo.verbo}…` : 'Trabajando…') }[x.estado] || '';
}

function pintarEstado(x) {
  sincronizarVigiliaSistema();
  if (esProvAcp(x?.proveedor)) conciliarModeloAcp(x);
  if (!x?.ui) return;
  const u = x.ui, trabajando = ocupado(x);
  if (u.proveedor) u.proveedor.disabled = trabajando;
  if (u.modelo && esProvAcp(x.proveedor)) pintarModelosAcp(x);
  pintarBotonEnviar(x);
  u.estado.textContent = textoEstadoDeTurno(x);
  u.estado.classList.toggle('espera', !!x.permisos.size);
  const vel = velocidadDe(x), vs = velocidadesDe(x);
  u.rapido.classList.toggle('on', !!vel);
  const etVel = vel ? (vs.find(([v]) => v === vel)?.[1] || 'Rápido').split(' (')[0] : 'Normal';
  u.rapido.innerHTML = `${IC.velocidad}<span>${esc(etVel)}</span>`;
  u.rapido.setAttribute('aria-label', `Velocidad de inferencia: ${etVel}`);
  u.rapido.title = vs.length ? `Velocidad de ${nombreProv(x)} (clic para cambiar): ${vs.map(([, t]) => t).join(' → ')}` : '';
  const pModo = u.modo?.closest('.pastilla');
  if (pModo) pModo.dataset.modo = x.modo || 'default';
  if (typeof pintarBannerSinPreguntar === 'function') pintarBannerSinPreguntar(x);
  if (u.autoCuota && typeof autoFailoverActivo === 'function') {
    const on = autoFailoverActivo(x);
    u.autoCuota.classList.toggle('oculto', !!(x.esSalaHost || x.esSalaInvitado || x.efimero));
    u.autoCuota.classList.toggle('on', on);
    u.autoCuota.innerHTML = `${IC.conmutar}<span>${on ? 'Auto-cuota' : 'Cuota fija'}</span>`;
    u.autoCuota.setAttribute('aria-pressed', String(on));
  }
  if (u.sesion) {
    const mcpsErr = Array.isArray(x.mcpEstado) ? x.mcpEstado.filter((s) => (s.estado || s.status) === 'failed').length : 0;
    const extras = (x.addDirs?.length || 0) + (x.agente ? 1 : 0) + (x.sandbox ? 1 : 0);
    u.sesion.classList.toggle('on', extras > 0 || mcpsErr > 0 || !u.popSesion?.classList.contains('oculto'));
    u.sesion.innerHTML = `${mcpsErr > 0 ? IC.alerta : IC.ajustes}<span>${extras > 0 ? `Sesión · ${extras}` : 'Sesión'}</span>`;
    u.sesion.setAttribute('aria-label', `Opciones de sesión${extras > 0 ? ` · ${extras} activas` : ''}${mcpsErr > 0 ? ` · ${mcpsErr} MCP con error` : ''}`);
  }
  if (!x.pausaCuota && u.aviso.dataset.tipoAviso !== 'contexto') u.aviso.classList.add('oculto');
  u.raiz.classList.toggle('trabajando', trabajando);
  if (typeof pintarBarraRamasGrupo === 'function') pintarBarraRamasGrupo(x);
  ajustarTexto(x);
}

async function aplicarConfigEnVivo(x, cambios = {}) {
  if (!x || x.estado === 'inactivo') return;
  const payload = { hilo: hiloIdDeMotor(x) };
  const modeloAcp = esProvAcp(x.proveedor) && 'modelo' in cambios;
  let enviar = false;
  if ('modelo' in cambios) {
    payload.modelo = cambios.modelo ?? '';
    if (modeloAcp) {
      if (x.modelo === payload.modelo) x.modelo = x.arrancado?.modelo ?? '';
    } else {
      x.arrancado.modelo = x.modelo;
    }
    enviar = true;
  }
  if ('esfuerzo' in cambios) { payload.esfuerzo = cambios.esfuerzo ?? ''; x.arrancado.esfuerzo = x.esfuerzo; enviar = true; }
  if ('modo' in cambios) { payload.modo = cambios.modo; x.modoTecho = x.modo; x.arrancado.modo = x.modo; enviar = true; }
  if ('rapido' in cambios) { payload.rapido = !!cambios.rapido; x.arrancado.rapido = !!x.rapido; enviar = true; }
  if (!enviar) return;
  if (modeloAcp) {
    const origen = sesionModeloAcp(x);
    return invoke('hilo_configurar', payload).then(() => true, (e) => {
      if (!origen || mismoMotorModeloAcp(origen, sesionModeloAcp(x))) tostada(motivoErrorAcp(e), 5000);
      return false;
    });
  }
  await invoke('hilo_configurar', payload).catch(() => {});
}

function marcarForkPendiente(x) {
  if (x.bifurcarDe && x.proveedor === 'gemini' && E.cuentaGemini?.harness === 'antigravity') x.forkPendiente = x.bifurcarDe;
}

async function arrancar(x, { enviarCopia, alReutilizar, envio, estricto = false } = {}) {
  marcarForkPendiente(x);
  const vinculoPrevio = x._sesionMotorAlojado;
  const motorVivo = reutilizarMotorDelChat(x);
  if (motorVivo) {
    await motorVivo;
    alReutilizar?.();
    return true;
  }
  const bifurcar = !!(x.forkPendiente || x.bifurcarDe);
  if (x.sessionId && !x.propio && x.proveedor === 'claude') {
    const vivo = await invoke('chat_vivo', { id: x.sessionId, archivo: x.archivo || '' }).catch((e) => {
      if (estricto) throw e;
      return null;
    });
    if (vivo) {
      if (estricto) throw new Error(vivo);
      const r = await dialogo({ titulo: 'Este chat está abierto en otro lado', texto: `${vivo}.\nDos sesiones escribiendo el mismo chat lo corrompen. Puedes continuar en una copia (bifurcación) con todo el contexto.`, botones: [{ texto: 'Cancelar', valor: null }, { texto: 'Continuar en una copia', valor: 1, clase: 'primario' }] });
      if (!r.boton || E.hilos.get(x.id) !== x) return false;
      const configuracionFork = { modo: x.modo, sandbox: x.sandbox, modelo: x.modelo, cwd: x.cwd };
      const copia = await duplicarChat(chatDeHilo(x), { prov: x.proveedor, sesionParaFork: x.sessionId, configuracionFork });
      if (copia) {
        if (enviarCopia) await enviarCopia(copia);
        else await arrancar(copia);
      }
      return false;
    }
  }
  const chatId = x.creadoPorRust || x.efimero ? undefined : x.chatId;
  x.estado = 'arrancando';
  if (chatId && !envio) {
    recordarIdentidadDelHistorial(x);
    volcarBorradorAhora(x);
    try {
      await guardar(true, { confirmar: true });
    } catch (e) {
      x.estado = 'inactivo';
      recordarPestanas(true);
      pintarEstado(x);
      if (estricto) throw e;
      tostada(`No se pudo guardar el chat. Vuelve a intentar el envío. ${e}`, 6000);
      return false;
    }
    if (E.hilos.get(x.id) !== x) return false;
  }
  if (typeof asegurarHiloEnNucleo === 'function') {
    await asegurarHiloEnNucleo(x);
    if (E.hilos.get(x.id) !== x) return false;
  }
  const motorConfirmado = reutilizarMotorDelChat(x, { vinculoPrevio });
  if (motorConfirmado) {
    await motorConfirmado;
    if (E.hilos.get(x.id) !== x) return false;
    alReutilizar?.();
    return true;
  }
  const hiloId = hiloIdDeMotor(x);
  const pendiente = x._sesionMotorAlojado;
  if (x.forkPendiente && pendiente && vinculoAlojado(pendiente.hiloId) === pendiente
    && (pendiente.chatId || pendiente.chatIdDelArranque) === x.chatId) {
    try {
      await invoke('hilo_cerrar', { hilo: hiloIdDeMotor(x), conservarTerminales: true });
      x.cerradas.add(pendiente.gen);
    } catch (e) {
      x.estado = 'inactivo';
      pintarEstado(x);
      if (estricto) throw e;
      tostada(`No se pudo preparar el reintento de la copia. ${e}`, 6000);
      return false;
    }
    if (E.hilos.get(x.id) !== x) return false;
  }
  if (x._sesionMotorAlojado) {
    desvincularMotor(x);
    x._hiloLocalNucleo = hiloId;
  }
  x.gen = -1;
  pintarEstado(x);
  if (x.esSalaHost && !x._precalentando && typeof sincronizarStreamSalaHost === 'function') {
    sincronizarStreamSalaHost(x, { ocupado: true, etapa: 'Iniciando sandbox aislado…' });
  }
  const ih = typeof integracionesParaHarness === 'function' ? integracionesParaHarness(x) : { githubActivo: true, gitlabActivo: true, lista: [] };
  const provsActivos = provDisponibles().map((k) => PROV[k]?.nombre || k);
  const configuracion = envio?.arranque || x;
  const defRol = x.flujo && typeof flujoDe === 'function' ? flujoDe(x.flujo.flujo) : null;
  const nodoRol = defRol?.nodos?.find(n => n.rol === x.flujo.rol);
  const rolInicio = nodoRol?.worktree && !nodoRol.chat ? { ...x.flujo, aislamiento: {
    worktree: true, cwd: nodoRol.cwd || defRol.cwd, _wtCwd: nodoRol._wtCwd,
    _wtRama: nodoRol._wtRama, _techoBypass: nodoRol._techoBypass,
  } } : x.flujo;
  const argsInicio = (idReanudar, conBifurcar) => ({
    hilo: hiloId, chatId, cwd: configuracion.cwd, reanudar: idReanudar, bifurcar: conBifurcar,
    modelo: configuracion.modelo || null, modo: configuracion.modo, esfuerzo: x.esfuerzo || null, rapido: !!x.rapido,
    proveedor: x.proveedor, flujo: rolInicio || null,
    credencial: x.proveedor === 'claude' && pref('perfilClaude', 'suscripcion') === 'api' ? 'api:anthropic' : null,
    mcps: mcpsParaChats(x), gestor: pref('gestorEnChats', true),
    convId: x.conv || null, proveedoresActivos: provsActivos,
    integracionesActivas: ih.lista, githubActivo: ih.githubActivo, gitlabActivo: ih.gitlabActivo,
    addDirs: x.esSalaHost ? null : (x.addDirs?.length ? x.addDirs : null),
    agente: x.esSalaHost ? null : (x.agente || null),
    sandbox: x.esSalaHost ? false : !!configuracion.sandbox,
    rama: x.esSalaHost ? null : (typeof rolRamaParaInicio === 'function' ? rolRamaParaInicio(x) : null),
    salaHost: x.esSalaHost && typeof rolSalaHostParaInicio === 'function' ? rolSalaHostParaInicio(x) : null,
  });
  const idObjetivo = x.forkPendiente || configuracion.bifurcarDe || x.sessionId || x.bifurcarDe || null;
  const iniciar = async (id, copia) => {
    const arranque = prepararArranqueAlojado(x, hiloId, chatId);
    const validarFork = copia && x.forkPendiente === id && !!id;
    let confirmacion, resolver, reloj;
    if (validarFork) {
      confirmacion = new Promise((r) => { resolver = r; });
      x._forkNativoPendiente = { resolver };
    }
    try {
      x.gen = await invoke('hilo_iniciar', argsInicio(id, copia));
      if (arranque) {
        arranque.gen = x.gen;
        if (completarArranqueAlojado(arranque)) {
          recibirEventoDeHilo({ payload: arranque.inicio });
          sincronizarMotorAlojado(x);
        }
      }
      if (validarFork && x.forkPendiente) {
        reloj = setTimeout(() => resolver(false), 5000);
        if (!(await confirmacion)) {
          x.cerradas.add(x.gen);
          await invoke('hilo_cerrar', { hilo: hiloIdDeMotor(x), conservarTerminales: true }).catch(() => {});
          throw new Error('Antigravity no confirmó una sesión nueva para la copia.');
        }
      }
      x._motorLanzado = true;
    } catch (e) {
      if (DAEMON_UI.arranques.get(hiloId) === arranque) DAEMON_UI.arranques.delete(hiloId);
      throw e;
    } finally {
      if (validarFork) {
        clearTimeout(reloj);
        x._forkNativoPendiente = null;
      }
    }
  };
  try {
    await iniciar(idObjetivo, bifurcar);
  } catch (e) {
    if (estricto) {
      if (E.hilos.get(x.id) === x) {
        x.estado = 'inactivo';
        pintarEstado(x);
      }
      throw e;
    }

    x.estado = 'inactivo';
    pintarEstado(x);
    tostada(String(e), 6000);
    if (x.esSalaHost && typeof sincronizarStreamSalaHost === 'function') {
      sincronizarStreamSalaHost(x, { ocupado: false, tipoFinal: 'sistema', textoFinal: 'El agente de la sala no pudo iniciar. Avisa al anfitrión.' });
    }
    return false;
  }
  x.propio = true;
  x.bifurcarDe = null;
  x.arrancado = { modelo: x.modelo, modo: x.modo, esfuerzo: x.esfuerzo, rapido: !!x.rapido };
  if (bifurcar && !x.mensajes.some((m) => m.rol === 'sistema' && /^Copia de/.test(m.texto || ''))) agregar(x, { rol: 'sistema', efimero: true, texto: 'Continuando en una copia del chat' });
  return true;
}

const esComandoDeEnvio = (envio) => !envio.desdeLote && /^\s*\/[^\s/]+(?:\s|$)/u.test(envio.textoMotor);

function textoConTraspasoDeEnvio(envio, texto) {
  return expandirPegados(envio, envio.traspaso ? `${envio.traspaso}\n\n---\n\n${texto}` : texto);
}

function textoParaMotorDeEnvio(envio) {
  const texto = envio.textoMotorExpandido ?? textoConTraspasoDeEnvio(envio, envio.textoMotor || '');
  if (!envio.omitirTraspasoC12 || !envio.traspaso) return texto;
  const prefijo = expandirPegados(envio, `${envio.traspaso}\n\n---\n\n`);
  return texto.startsWith(prefijo) ? texto.slice(prefijo.length) : texto;
}

function errorTransporteC12(motivo) {
  if (/^C12_INCIERTO\b/.test(motivo)) return 'incierto';
  if (/^(?:C12_(?:INCOMPATIBLE|ESPACIO|INTEGRIDAD|TRANSPORTE)\b|Trama excede 4 MiB\b)/.test(motivo)) return 'sin-despacho';
  return null;
}

function capturarEnvio(x, lote, ahora) {
  const borrador = x.ui?.texto?.value || '';
  const textoRaw = lote ? lote.textoVisible : borrador.trim();
  const directivaMain = !!(x._instruccionDesdeMain || lote?.directivaMain);
  const textoVisible = x.esSalaHost && directivaMain && x._textoVisibleDirectiva ? x._textoVisibleDirectiva : textoRaw;
  const envio = {
    id: crypto.randomUUID(), textoVisible, textoMotor: lote ? lote.textoMotor : textoRaw,
    pegados: { ...x.pegados }, adjuntos: ((lote ? lote.adjuntos : x.adjuntos) || []).map((a) => ({ ...a })),
    borrador, revision: x._revisionRedactor || 0, desdeLote: !!lote, directivaMain, ahora,
    preguntaVisible: { texto: textoVisible, ts: Date.now() },
    arranque: { cwd: x.cwd, modelo: x.modelo, modo: x.modo, sandbox: x.sandbox, bifurcarDe: x.bifurcarDe || x.forkPendiente },
  };

  const resguardado = x._origenRelevo && DAEMON_UI.relevosPorChat;
  if (x.traspaso && !resguardado && !esComandoDeEnvio(envio)) {
    envio.traspaso = x.traspaso;
    envio.textoMotorExpandido = textoConTraspasoDeEnvio(envio, envio.textoMotor);
  }
  return envio;
}

function retirarBorradorDeEnvio(x, envio) {
  if (envio.redactorRetirado || envio._restauradoEnOtraVista || envio.desdeLote || x.ui.texto.value !== envio.borrador
    || (x._revisionRedactor || 0) !== envio.revision) return;
  envio.redactorRetirado = true;
  x.ui.texto.value = '';
  x.adjuntos = [];
  x.pegados = {};
  pintarAdjuntos(x);
  ajustarTexto(x);
  borrarBorrador(x);
}

async function actualizarEnvioPendiente(x, envio, estado, { conservarRedactor = false, motivo } = {}) {
  if (!x.enviosPendientes?.includes(envio)) return;
  if (estado == null) {
    if (!conservarRedactor) {
      retirarBorradorDeEnvio(x, envio);
      if (envio.traspaso && x.traspaso === envio.traspaso) {
        x.traspaso = null;
        if (x.conv && typeof registrarConversacion === 'function') registrarConversacion(x, { volcar: false });
      }
    }
    x.enviosPendientes = x.enviosPendientes.filter((e) => e !== envio);
  } else {
    envio.estado = estado;
    if (estado === 'pendiente' && motivo) envio.motivoPendiente = motivo;
    else delete envio.motivoPendiente;
  }
  guardarEnvioPendientePersistido(x, envio, { retirar: estado == null });

  if (!conservarRedactor) volcarBorradorAhora(x, { recordar: false });
  recordarPestanas(true);
  pintarCola(x);
  if (estado != null || !conservarRedactor) return void guardar(true);
  try {
    await guardar(true, { confirmar: true });
  } catch {
    tostada('No se pudo guardar el descarte. El aviso podría reaparecer al reabrir.', 6000);
  }
}

async function guardarEnvioAntesDeDespachar(x, envio) {
  marcarForkPendiente(x);
  if (!(x.enviosPendientes ||= []).includes(envio)) x.enviosPendientes.push(envio);
  envio.estado = 'sin_confirmar';
  delete envio.motivoPendiente;
  envio.canal ||= colaEnDaemon() && (ocupado(x) || x.colaPausada) ? 'cola' : 'directo';
  guardarEnvioPendientePersistido(x, envio);
  recordarIdentidadDelHistorial(x);
  volcarBorradorAhora(x, { recordar: false });
  recordarPestanas(true);
  pintarCola(x);
  try {
    await guardar(true, { confirmar: true });
    return E.hilos.get(x.id) === x;
  } catch (e) {
    await actualizarEnvioPendiente(x, envio, 'pendiente', { motivo:'guardado' });
    tostada(`No se pudo guardar el envío. Puedes reintentarlo. ${e}`, 6000);
    return false;
  }
}

async function enviar(x, { resultado, ahora = false, lote = null, envio = null, reintentarFork = false, desdeRedactor = false } = {}) {
  if (!x) return;
  if (x.esSalaHost && !x._envioDesdeInvitado && !x._instruccionDesdeMain && !lote) {
    tostada('Esta Sala Host es de sólo lectura · Pídele instrucciones desde el hilo Principal', 3000);
    return;
  }
  if (x.esSalaInvitado && typeof enviarMensajeSalaInvitado === 'function') {
    return enviarMensajeSalaInvitado(x, lote ? lote.textoMotor : null);
  }
  if (!envio && !lote && typeof hayDictadoParaEnviar === 'function') {
    if (x._envioDrenandoVoz) return;
    if (hayDictadoParaEnviar(x) && !(await prepararEnvioConDictado(x))) return;
  }

  const mensaje = envio || capturarEnvio(x, lote, ahora);
  const imagenes = imagenesParaMotor(mensaje.adjuntos);
  const imagenesVista = imagenesParaVista(mensaje.adjuntos);
  if (!mensaje.textoVisible && !imagenesVista.length) return;
  if (envioEnCurso(x, mensaje.id)) return;
  (x._enviosEnCurso ||= new Set()).add(mensaje.id);
  const acuses = colaEnDaemon() ? (x._acusesEnvio ||= new Set()) : null;
  const anteriores = acuses ? [...acuses] : [];
  let terminar;
  const acuse = acuses && new Promise((resolver) => { terminar = resolver; });
  if (acuse) acuses.add(acuse);

  if (!envio && !lote) retirarBorradorDeEnvio(x, mensaje);
  try {
    if (!envio && !lote && !ocupado(x) && !imagenes.length) {
      if (await ejecutarComandoFlujoLocal(x, mensaje.textoVisible)) return;
      const modeloAcp = esProvAcp(x.proveedor) && /^\/model(?:\s+([\s\S]*))?$/.exec(mensaje.textoVisible.trim());
      if (modeloAcp) {
        await cambiarModeloAcpRedactor(x, (modeloAcp[1] || '').trim());
        return;
      }
      if (await comandoLocal(x, mensaje.textoVisible, { conservarRedactor: true })) return;
    }
    if (mensaje.conciliacionC12 || mensaje.estado === 'conflicto' || (mensaje.estado === 'sin_confirmar' && mensaje.canal === 'directo')) {
      await revisarEnvioPendiente(x, mensaje);
      return;
    }
    const forzarCola = mensaje.canal === 'cola';
    const primerIntento = !mensaje.estado;
    const motivoAnterior = mensaje.motivoPendiente;
    if (!(await guardarEnvioAntesDeDespachar(x, mensaje))) return;

    if (anteriores.length) await Promise.all(anteriores);
    if (E.hilos.get(x.id) !== x || !x.enviosPendientes?.includes(mensaje)) return;
    if (hayEnvioC12Anterior(x, mensaje) || colaTieneRechazo(enColaDaemon(x))) {
      await actualizarEnvioPendiente(x, mensaje, 'pendiente', { motivo: primerIntento ? 'anterior' : motivoAnterior });
      tostada('El mensaje queda pendiente hasta que revises el envío anterior.', 4500);
      return;
    }
    if (colaEnDaemon()) {
      try {
        await invoke('daemon_preparar_envio_cmd');
      } catch (e) {
        const bloqueo = /^(DAEMON|AUTH)_LOCKED\b/.test(String(e?.message || e));
        await actualizarEnvioPendiente(x, mensaje, 'pendiente', { motivo:bloqueo ? 'bloqueo' : 'preparacion' });
        tostada('El mensaje sigue pendiente. ' + String(e?.message || e), 5000);
        return;
      }
      if (E.hilos.get(x.id) !== x || !x.enviosPendientes?.includes(mensaje)) return;
    }
    return await despacharEnvio(x, mensaje, imagenes, imagenesVista, { forzarCola, reintentarFork, primerIntento, desdeRedactor, resultado });
  } finally {
    x._enviosEnCurso.delete(mensaje.id);
    if (acuse) {
      acuses.delete(acuse);
      terminar();
    }

    for (const vista of E.hilos.values()) {
      if (vista.chatId === x.chatId && vista.enviosPendientes?.some(e => e.id === mensaje.id)) pintarActividadHilo(vista);
    }
  }
}

async function despacharEnvio(x, mensaje, imagenes, imagenesVista, { forzarCola, reintentarFork, primerIntento, desdeRedactor, resultado }) {
  const { textoVisible: texto, textoMotor, ahora, directivaMain: esDirectivaMain, preguntaVisible } = mensaje;
  while (x._sincronizarAlojado) await x._sincronizarAlojado.promesa;
  if (E.hilos.get(x.id) !== x) return;
  if (x._soloPrecalentado) {
    x._soloPrecalentado = false;
    if (x.estado === 'trabajando' && !x.textoEnTurno && !x.pensando) x.estado = 'activo';
  }
  if (x.estado === 'inactivo') {
    const motor = reutilizarMotorDelChat(x);
    if (motor) await motor;
  }
  const arrancarFork = reintentarFork && x.forkPendiente && x.estado === 'inactivo';
  if (x.forkPendiente && !arrancarFork && (ocupado(x) || (DAEMON_UI.contratoSesionMotor && x._sesionMotorAlojado))) {
    await actualizarEnvioPendiente(x, mensaje, 'esperando_hijo');
    return;
  }
  const enPausa = () => !mensaje.desdeLote && colaEnDaemon() && x.colaPausada && !x._retencionesCola;

  const continuar = desdeRedactor && enPausa();
  if (arrancarFork || (x.estado === 'inactivo' && (continuar || (!enPausa() && !forzarCola)))) {
    let reutilizado = false, transferido = false;
    const arrancado = await arrancar(x, {
      envio: mensaje,
      alReutilizar: () => { reutilizado = true; },
      enviarCopia: (copia) => {
        x.enviosPendientes = x.enviosPendientes.filter((e) => e !== mensaje);
        guardarEnvioPendientePersistido(x, mensaje, { retirar: true });
        transferido = true;
        pintarCola(x);
        const arranque = { modo: copia.modo, sandbox: copia.sandbox, modelo: copia.modelo, cwd: copia.cwd, bifurcarDe: copia.bifurcarDe };
        return enviar(copia, { envio: { ...mensaje, estado: undefined, canal: undefined, arranque } });
      },
    });
    if (!arrancado) {
      if (!transferido) await actualizarEnvioPendiente(x, mensaje, 'pendiente', { motivo:'arranque' });
      return;
    }
    forzarCola ||= enPausa() || (reutilizado && ocupado(x));
  } else {
    forzarCola ||= ocupado(x) || enPausa();
  }
  if (forzarCola) {
    if (colaEnDaemon()) {
      return encolarEnvioPendiente(x, mensaje, resultado, desdeRedactor && !x._retencionesCola);
    } else {
      retirarBorradorDeEnvio(x, mensaje);
      await encolar(x, textoParaMotorDeEnvio(mensaje), mensaje.adjuntos, ahora,
        { directivaMain: esDirectivaMain, textoVisible: texto, conservarRedactor: true });
      await actualizarEnvioPendiente(x, mensaje, null);
    }
    return;
  }

  let destino = await validarDestinoAlojado(x);
  if (!destino && DAEMON_UI.contratoSesionMotor && !x.forkPendiente) {
    await hidratarDaemon();
    destino = await validarDestinoAlojado(x);
  }
  if (!destino) {
    await actualizarEnvioPendiente(x, mensaje, 'pendiente', { motivo:'vinculo' });
    return;
  }
  cerrarPopoverSesion(x);
  retirarBorradorDeEnvio(x, mensaje);
  const historial = x.historial;
  const indiceHistorial = !mensaje.desdeLote && texto ? historial.push(texto) - 1 : -1;
  x.actividad = Date.now();
  if (x.atencion) x.atencion = null;
  if (x.titulo === 'Chat nuevo') {
    x.titulo = (texto || 'Imagen').split('\n')[0].slice(0, 70);
    x._tituloProvisional = x.titulo;
    pintarCabeceraHilo(x);
  }
  const estadoAntes = x.estado, genAntes = x.gen;

  const directoAlojado = colaEnDaemon();
  const preguntaLocal = agregar(x, { rol: 'usuario', efimero: true, envioId: mensaje.id, _envioDirecto: directoAlojado, ...preguntaVisible,
    ...(DAEMON_UI.entregaDurable && directoAlojado ? { _chatEnvio: x.chatId } : {}), imagenes: imagenesVista, directivaMain: esDirectivaMain || undefined });
  x.posHist = -1;
  x.texto = null; x.interrumpido = false; x.textoEnTurno = false; x.textoTurno = '';
  x.estado = 'trabajando';
  if (x.esSalaHost) x._salaSyncEmitido = true;
  if (typeof iniciarTelemetriaTurno === 'function') iniciarTelemetriaTurno(x, texto, mensaje.id);
  if (typeof notificarDialogoContexto === 'function') notificarDialogoContexto(x, texto);
  if (typeof registrarInicioTurnoNotif === 'function') registrarInicioTurnoNotif(x);
  invoke('daemon_comando_cmd', {
    comando: {
      accion: 'registrar_sesion',
      sesionId: hiloIdDeMotor(x),
      proveedor: String(x.proveedor || 'claude'),
      cwd: String(x.cwd || ''),
      titulo: String(x.titulo || 'Chat'),
      estado: 'trabajando',
    },
  }).catch(() => {});
  const esSlashEnvio = esComandoDeEnvio(mensaje);
  if (!esSlashEnvio) asegurarPensando(x);
  try { pintarEstado(x); pintarTiras(); pintarLateral(); } catch (errUi) { console.error('Error al repintar antes de enviar:', errUi); }
  abajo(x, true);
  let despachoIniciado = false;
  try {
    if (x.esSalaHost && esDirectivaMain && typeof sincronizarStreamSalaHost === 'function') {
      sincronizarStreamSalaHost(x, { ocupado: true, etapa: 'Redactando respuesta…' });
    }
    x.arrancado = { ...x.arrancado, modelo: x.modelo, modo: x.modo, esfuerzo: x.esfuerzo, rapido: !!x.rapido };
    let textoEnviado = textoParaMotorDeEnvio(mensaje);
    if (primerIntento && !esSlashEnvio && !x._relevoPendiente) {
      let motorEnriquecido = textoMotor;
      if (x.esRama && !x._rolRamaInyectado && typeof rolRamaParaInicio === 'function') {
        const rr = rolRamaParaInicio(x);
        if (rr?.sistema) {
          x._rolRamaInyectado = true;
          motorEnriquecido = `<branch_context>\n${rr.sistema}\n</branch_context>\n\n${motorEnriquecido}`;
        }
      }
      if (typeof enriquecerMensajeTurno1RepoMap === 'function') {
        motorEnriquecido = await enriquecerMensajeTurno1RepoMap(x, motorEnriquecido);
      }
      if (typeof enriquecerMensajeConMemoriaPush === 'function') {
        motorEnriquecido = await enriquecerMensajeConMemoriaPush(x, motorEnriquecido);
      }
      const enriquecido = textoConTraspasoDeEnvio(mensaje, motorEnriquecido);
      if (enriquecido !== textoEnviado) {
        textoEnviado = mensaje.textoMotorExpandido = enriquecido;
        guardarEnvioPendientePersistido(x, mensaje);
        await guardar(true, { confirmar: true });
      }
    }
    const acp = esProvAcp(x.proveedor);
    if (acp) conciliarModeloAcp(x);
    else if (x.modelo && x.modelo !== 'auto') x.modeloReal = x.modelo;
    const vigente = await validarDestinoAlojado(x);
    if (!vigente || vigente.hiloId !== destino.hiloId || vigente.vinculo?.gen !== destino.vinculo?.gen
      || vigente.vinculo?.chatId !== destino.vinculo?.chatId) throw new Error('VINCULO_CAMBIADO');
    if (resultado && colaEnDaemon()) resultado.acuseRol = referenciaEnvioRol(x, vigente, mensaje.id);
    if (preguntaLocal) delete preguntaLocal.efimero;
    despachoIniciado = true;
    const orden = invoke('hilo_enviar', {
      hilo: vigente.hiloId, id: mensaje.id, vinculo: vigente.vinculo,
      ...(desdeRedactor && !x._retencionesCola ? { desdeRedactor: true } : {}),
      texto: textoEnviado,
      preguntaVisible: colaEnDaemon() ? preguntaVisible : undefined,
      imagenes,
      modelo: acp ? null : x.modelo || null,
      esfuerzo: x.esfuerzo || null,
      modo: x.modo,
      velocidad: x.proveedor === 'codex' ? (x.velocidad || '') : null,
      addDirs: x.proveedor === 'codex' && x.addDirs ? x.addDirs : null,
    });
    if (preguntaLocal?._envioDirecto) x._admisionDirecta = { fila: preguntaLocal, orden };
    await orden;
    await actualizarEnvioPendiente(x, mensaje, null);
    if (x._pausaRelevoPendiente) await refrescarCola(x);
    return true;
  } catch (e) {
    const motivo = String(e?.message || e);

    if (!x.enviosPendientes?.includes(mensaje)) return;
    if (directoAlojado && preguntaLocal && !preguntaLocal._envioDirecto) {
      mensaje.conciliacionC12 = true;
      await actualizarEnvioPendiente(x, mensaje, 'sin_confirmar');
      return;
    }
    const transporte = errorTransporteC12(motivo);
    const cambio = motivo.startsWith('VINCULO_CAMBIADO');
    const bloqueo = /^(DAEMON|AUTH)_LOCKED\b/.test(motivo);
    const requiereReintento = cambio || bloqueo || !despachoIniciado;
    if ((requiereReintento || transporte === 'sin-despacho') && preguntaLocal
      && !preguntaLocal._enDiario && !x._loteDiario?.pendientes.includes(preguntaLocal)) {
      const indice = x.mensajes.indexOf(preguntaLocal);
      if (indice >= 0) {
        preguntaLocal.el?.remove();
        x.mensajes.splice(indice, 1);
        if (indiceHistorial >= 0 && historial === x.historial) historial.splice(indiceHistorial, 1);
      }
    }
    if (transporte) {
      const incierto = transporte === 'incierto';
      mensaje.errorColaC12 = motivo;
      if (incierto) mensaje.conciliacionC12 = true;
      if (E.hilos.get(x.id) === x && x.gen === genAntes && x.estado === 'trabajando') {
        x.estado = estadoAntes;
        quitarPensando(x);
        pintarEstado(x);
      }
      await actualizarEnvioPendiente(x, mensaje, incierto ? 'sin_confirmar' : 'pendiente');
      if (incierto) void hidratarDaemon().catch(() => {});
      tostada(motivo, 6000);
      return false;
    }
    await actualizarEnvioPendiente(x, mensaje, requiereReintento ? 'pendiente' : 'sin_confirmar',
      { motivo:cambio ? 'vinculo' : bloqueo ? 'bloqueo' : 'preparacion' });
    if (E.hilos.get(x.id) !== x || x.gen !== genAntes || x.estado !== 'trabajando') return;
    if (cambio) void hidratarDaemon();
    quitarPensando(x);
    tostada(bloqueo ? 'Sesión bloqueada. El mensaje sigue pendiente y puedes reintentarlo.' : String(e));
    x.estado = 'inactivo';
    pintarEstado(x);
    if (x.consultaActiva && typeof responderConsulta === 'function') {
      responderConsulta(x, `[Error al enviar] ${e}`);
    }
    if (typeof notificarFinTurnoRama === 'function') {
      notificarFinTurnoRama(x, `[Error al enviar] ${e}`);
    }
    if (x.esSalaHost && typeof sincronizarStreamSalaHost === 'function') {
      sincronizarStreamSalaHost(x, { ocupado: false, tipoFinal: 'sistema', textoFinal: 'El agente de la sala no pudo iniciar el turno. Avisa al anfitrión.' });
    }
  } finally {
    if (preguntaLocal && x._admisionDirecta?.fila === preguntaLocal) delete x._admisionDirecta;
  }
}

const ESPERA_AUTO_VUELO_MS = 4000;

function consolidarLoteCola(items) {
  const adjuntos = items.flatMap((m) => m.adjuntos || []);
  const textosMotor = items.map((m) => String(m.texto || '').trim()).filter(Boolean);
  const textosVisibles = items.map((m) => String(m.textoVisible || m.texto || '').trim()).filter(Boolean);
  const textoVisible = textosVisibles.join('\n\n');
  const directivaMain = items.every((m) => !!m.directivaMain) && items.length > 0;
  let textoMotor = textosMotor.join('\n\n') || (adjuntos.length ? 'Mira las imágenes adjuntas' : '');
  if (textosMotor.length >= 2) {
    textoMotor = textosMotor.map((t, idx) => `${idx + 1}. ${t.replace(/^\//, '/\u2060')}`).join('\n\n');
  }
  return { textoVisible, textoMotor, adjuntos, cantidad: items.length, directivaMain };
}

function cancelarAutoVuelo(x) {
  if (x?._tVuelo) { clearTimeout(x._tVuelo); x._tVuelo = 0; }
}

function reprogramarAutoVuelo(x) {
  cancelarAutoVuelo(x);
  if (!x || pref('modoCola', 'lote') !== 'vuelo' || !ocupado(x)) return;
  if (colaEnDaemon()) {
    if (!admiteVuelo(x) || !x._turnoCola || x._inyectando || !enColaDaemon(x).length) return;
  } else if (!(x.cola || []).some((m) => m.modo === 'local')) return;
  x._tVuelo = setTimeout(() => {
    x._tVuelo = 0;
    if (!ocupado(x)) return;

    if (pref('modoCola', 'lote') !== 'vuelo') return;
    if (x.ui?.texto?.value.trim() || x.adjuntos?.length) return reprogramarAutoVuelo(x);
    return inyectarColaAlVuelo(x);
  }, ESPERA_AUTO_VUELO_MS);
}

const colaEnDaemon = () => typeof daemonPropietario === 'function' && daemonPropietario();

async function encolar(x, texto, adjuntos, ahora, meta = {}) {
  if (colaEnDaemon()) return encolarEnDaemon(x, texto, [...(adjuntos || [])], ahora, meta.textoVisible, meta);
  const m = {
    texto,
    textoVisible: meta.textoVisible || texto,
    directivaMain: !!meta.directivaMain,
    adjuntos: [...(adjuntos || [])],
    uuid: crypto.randomUUID(),
    modo: 'local',
    ts: Date.now(),
  };
  x.actividad = Date.now();
  (x.cola ||= []).push(m);
  if (!meta.conservarRedactor) { x.ui.texto.value = ''; x.adjuntos = []; pintarAdjuntos(x); borrarBorrador(x); }
  if (typeof guardarColaPersistida === 'function') guardarColaPersistida(x);
  if (texto) x.historial.push(texto);
  x.posHist = -1;
  pintarCola(x); pintarEstado(x);
  if (ahora) return inyectarColaAlVuelo(x);
  reprogramarAutoVuelo(x);
}

function sacarUltimoDeColaParaEditar(x, indiceExplicito = -1) {
  if (!x?.cola?.length) return false;
  if (colaEnDaemon()) {
    const m = indiceExplicito >= 0 ? x.cola[indiceExplicito] : enColaDaemon(x).at(-1);
    if (m?.modo !== 'daemon' || m.entregaIncierta) return false;
    retirarDeColaDaemon(x, m, true);
    return true;
  }
  let idx = indiceExplicito;
  if (idx < 0) {
    for (let k = x.cola.length - 1; k >= 0; k--) {
      if (x.cola[k].modo === 'local') { idx = k; break; }
    }
  }
  if (idx < 0 || x.cola[idx]?.modo !== 'local') return false;
  cancelarAutoVuelo(x);
  const [m] = x.cola.splice(idx, 1);
  const ta = x.ui.texto;
  const previo = ta.value;
  ta.value = [m.texto, previo].filter(Boolean).join(previo.trim() ? '\n' : '');
  const pos = (m.texto || '').length;
  ta.selectionStart = ta.selectionEnd = pos;
  if (m.adjuntos?.length) {
    x.adjuntos = [...(m.adjuntos || []), ...x.adjuntos];
    pintarAdjuntos(x);
  }
  pintarCola(x); pintarEstado(x); ajustarTexto(x);
  if (typeof volcarBorradorAhora === 'function') volcarBorradorAhora(x);
  if (typeof guardarColaPersistida === 'function') guardarColaPersistida(x);
  ta.focus();
  return true;
}

async function inyectarColaAlVuelo(x) {
  if (colaEnDaemon()) {
    if (x.ui.texto.value.trim() || x.adjuntos.length) return enviar(x, { ahora: true });
    return inyectarEnDaemon(x);
  }
  cancelarAutoVuelo(x);
  if (!x || !ocupado(x)) return enviarDeCola(x);

  const extraTxt = x.ui.texto.value.trim();
  if (extraTxt || x.adjuntos.length) {
    if (extraTxt) x.historial.push(extraTxt);
    (x.cola ||= []).push({ texto: extraTxt, adjuntos: [...x.adjuntos], uuid: crypto.randomUUID(), modo: 'local', ts: Date.now() });
    x.ui.texto.value = ''; x.adjuntos = []; pintarAdjuntos(x); borrarBorrador(x);
  }
  const locales = (x.cola || []).filter((m) => m.modo === 'local');
  if (!locales.length) return;
  const lote = consolidarLoteCola(locales);
  const uuid = crypto.randomUUID();
  const combinado = {
    texto: lote.textoVisible,
    textoMotor: lote.textoMotor,
    adjuntos: lote.adjuntos,
    cantidad: lote.cantidad,
    ts: Date.now(),
    uuid,
    modo: 'enviando',
    ahora: true,
  };
  x.cola = [...(x.cola || []).filter((m) => m.modo !== 'local'), combinado];
  if (typeof guardarColaPersistida === 'function') guardarColaPersistida(x);
  pintarCola(x); pintarEstado(x);
  try {
    const r = await invoke('hilo_encolar', {
      hilo: hiloIdDeMotor(x),
      texto: expandirPegados(x, combinado.textoMotor),
      preguntaVisible: { texto: combinado.texto, ts: combinado.ts },
      imagenes: imagenesParaMotor(combinado.adjuntos),
      uuid,
      ahora: true,
    });
    if (r === 'nativo') {
      if (x.proveedor === 'codex' || x.proveedor === 'gemini') {
        leido(x, uuid);
        asegurarPensando(x);
      } else {
        combinado.modo = 'nativo';
        pintarCola(x);
      }
      return;
    }

    combinado.modo = 'local';
    tostada('Este binario no soporta steering en vivo: el lote entrará junto al terminar el turno', 3200);
  } catch (e) {
    combinado.modo = 'local';
    tostada(String(e));
  }
  pintarCola(x); pintarEstado(x);
}

function leido(x, uuid) {
  const i = (x.cola || []).findIndex((m) => m.uuid === uuid);
  if (i < 0) return;
  const [m] = x.cola.splice(i, 1);
  if (typeof guardarColaPersistida === 'function') guardarColaPersistida(x);
  cerrarTexto(x);
  const intervencion = m.ahora === true;
  const imagenes = imagenesParaVista(m.adjuntos);
  const restaurada = intervencion && x.mensajes.find((fila) => fila._intervencionRestaurada && fila.ts === m.ts && fila.texto === m.texto);
  if (restaurada) {
    if (imagenes.length) {
      restaurada.imagenes = imagenes;
      delete restaurada.imagenes_omitidas;
      pintarMensajes(x);
    }
  } else {
    agregar(x, { rol: 'usuario', texto: m.texto, ts: m.ts, imagenes, intervencion: intervencion || undefined });
  }
  if (x.estado === 'activo') { x.estado = 'trabajando'; pintarEstado(x); pintarTiras(); pintarLateral(); }
  pintarCola(x); abajo(x, true);
}
async function segundoPlano(x) {
  try { await invoke('hilo_segundo_plano', { hilo: hiloIdDeMotor(x) }); tostada('Lo que estaba corriendo sigue en segundo plano', 2500); }
  catch (e) { tostada(String(e), 3500); }
}

async function enviarDeCola(x) {
  cancelarAutoVuelo(x);
  const locales = (x.cola || []).filter((m) => m.modo === 'local');
  if (!locales.length || ocupado(x)) return;
  x.cola = (x.cola || []).filter((m) => m.modo !== 'local');
  const lote = consolidarLoteCola(locales);
  const previo = x.ui.texto.value, adj = x.adjuntos;
  pintarCola(x);
  await enviar(x, { lote });

  if (typeof guardarColaPersistida === 'function') guardarColaPersistida(x);
  x.ui.texto.value = previo; x.adjuntos = adj; pintarAdjuntos(x); ajustarTexto(x);
  if (previo) guardarBorrador(x);
}

function devolverCola(x) {
  cancelarAutoVuelo(x);
  const loc = (x.cola || []).filter((m) => m.modo === 'local');
  if (!loc.length) return;
  const t = loc.map((m) => m.texto).filter(Boolean);
  x.adjuntos = [...loc.flatMap((m) => m.adjuntos || []), ...x.adjuntos];
  x.ui.texto.value = [...t, x.ui.texto.value].filter(Boolean).join('\n\n');
  x.cola = x.cola.filter((m) => m.modo !== 'local');
  if (typeof volcarBorradorAhora === 'function') volcarBorradorAhora(x);
  if (typeof guardarColaPersistida === 'function') guardarColaPersistida(x);
  pintarCola(x); pintarAdjuntos(x); ajustarTexto(x);
}

async function resolverPendiente(x, envio, reenviar) {
  const vigente = () => E.hilos.get(x.id) === x && x.enviosPendientes?.includes(envio) && !envioEnCurso(x, envio.id);
  if (!vigente()) return;
  if (envio.conciliacionC12 && reenviar) return;
  if (envio.conciliacionC12) {
    try { await revisarEnvioPendiente(x, envio); } catch { return tostada('No se pudo revisar la sesión. El mensaje sigue guardado.', 4500); }
    if (!vigente()) return;
  }
  if (reenviar) {
    if (envio.estado !== 'sin_confirmar' || envio.canal !== 'directo') return;
    try { await hidratarDaemon(); } catch { return tostada('No se pudo revisar la sesión. El mensaje sigue guardado.', 4500); }
    if (!vigente()) return;
  }
  const confirmar = await dialogo({
    titulo: reenviar ? '¿Reenviar el mensaje?' : '¿Descartar el pendiente?',
    texto: reenviar ? 'No se pudo confirmar la entrega anterior. Si el mensaje ya llegó, podría repetirse.'
      : 'Se quitará la copia pendiente y sus adjuntos. Esto no cancela una entrega que el motor ya haya recibido.',

    botones: [{ texto: reenviar ? 'Reenviar' : 'Descartar', valor: 1, clase: reenviar ? 'primario' : 'peligro' }, { texto: 'Cancelar', valor: null }],
    respetarBotones: true,
  });
  if (confirmar?.boton !== 1 || !vigente()) return;
  if (!reenviar) return actualizarEnvioPendiente(x, envio, null, { conservarRedactor: true });
  if (envio.estado !== 'sin_confirmar' || envio.canal !== 'directo') return;
  envio.estado = 'pendiente';
  return enviar(x, { envio, reintentarFork: true });
}

async function revisarEnvioPendiente(x, envio) {
  if (envio.conciliacionC12 && envio.canal === 'cola') {
    await refrescarCola(x);
    if (!x.enviosPendientes?.includes(envio)) return;
  }
  return hidratarDaemon();
}

async function accionEnvioPendiente(x, b) {
  const u = x.ui, acc = b.dataset.cola;
  const envio = x.enviosPendientes?.find((m) => m.id === b.dataset.envio);
  if (!envio || envioEnCurso(x, envio.id)) return;
  if (acc === 'revisar-envio') return revisarEnvioPendiente(x, envio);
  if (acc === 'descartar-envio' || acc === 'reenviar-envio') return resolverPendiente(x, envio, acc === 'reenviar-envio');
  if (acc === 'recuperar-envio') {
    if (envio.conciliacionC12) {
      const vigente = () => E.hilos.get(x.id) === x && x.enviosPendientes?.includes(envio) && !envioEnCurso(x, envio.id);
      try { await revisarEnvioPendiente(x, envio); } catch { return tostada('No se pudo revisar la sesión. El mensaje sigue guardado.', 4500); }
      if (!vigente()) return;
      const decision = await dialogo({
        titulo: '¿Recuperar el mensaje sin confirmar?',
        texto: 'Revisa el historial y la cola antes de volver a enviarlo. Recuperar sólo devuelve el texto y los adjuntos al redactor.',
        botones: [{ texto: 'Recuperar borrador', valor: 1, clase: 'primario' }, { texto: 'Cancelar', valor: null }],
        respetarBotones: true,
      });
      if (decision?.boton !== 1 || !vigente()) return;
    }
    if (u.texto.value || x.adjuntos.length) return tostada('El redactor ya contiene otro borrador.', 3500);
    if (envio.adjuntos?.length) {
      if (x._tBorrador) volcarBorradorAhora(x);
      if (!admiteAdjuntosDeBorrador(x) || E.datos.adjuntosRecuperadosPorChat?.[x.chatId]) return tostada('Revisa primero el borrador guardado.', 4500);
      try {
        await guardar(true, { confirmar: true });
      } catch {
        return tostada('No se pudo guardar. El envío sigue en pendientes.', 4500);
      }
      if (E.hilos.get(x.id) !== x || !x.enviosPendientes?.includes(envio) || envioEnCurso(x, envio.id)
        || u.texto.value || x.adjuntos.length || !admiteAdjuntosDeBorrador(x) || E.datos.adjuntosRecuperadosPorChat?.[x.chatId]) return;
      x._recuperacionC12 = envio.id;
    }
    u.texto.value = envio.textoVisible;
    x.adjuntos = [...(envio.adjuntos || [])];
    x.pegados = { ...envio.pegados };
    volcarBorradorAhora(x);
    pintarAdjuntos(x);
    ajustarTexto(x);
    return actualizarEnvioPendiente(x, envio, null, { conservarRedactor: true });
  }

  const desdeRedactor = acc === 'reintentar' && envio.estado === 'pendiente';
  return enviar(x, { envio, reintentarFork: true, desdeRedactor });
}

function enviosPorRevisar(x) {
  return (x.enviosPendientes || []).filter(m => !envioEnCurso(x, m.id));
}

function filasEnviosPendientes(x, envios = enviosPorRevisar(x)) {
  const motivos = { guardado:'falló el guardado', anterior:'revisa el envío anterior', bloqueo:'sesión bloqueada',
    preparacion:'falló la preparación', arranque:'no se inició el motor', vinculo:'cambió la sesión' };
  return envios.map((m) => {
    const estados = { conflicto: 'Revisar la cola', sin_confirmar: 'Entrega sin confirmar', esperando_hijo: 'Esperando la sesión de la copia' };
    const estado = m.estado === 'pendiente' && !m.errorColaC12
      ? 'Copia local · ' + (Object.hasOwn(motivos, m.motivoPendiente) ? motivos[m.motivoPendiente] : 'revisa el historial')
      : estados[m.estado] || 'Envío pendiente';
    const incierto = m.conciliacionC12 || (m.estado === 'sin_confirmar' && m.canal !== 'cola');
    const revisar = m.estado === 'conflicto' || incierto;
    const id = esc(m.id);
    return `<div class="cola-item cola-pendiente"><span class="cola-t desplazable" tabindex="0">${esc(m.textoVisible || 'Imagen')}</span><span class="cola-e">${esc(estado)}${m.errorColaC12 ? ` · ${esc(m.errorColaC12)}` : ''}</span>
      <button type="button" data-cola="${revisar ? 'revisar-envio' : 'reintentar'}" data-envio="${id}">${revisar ? 'Revisar' : 'Reintentar'}</button>
      ${incierto && !m.conciliacionC12 && m.canal === 'directo' ? `<button type="button" data-cola="reenviar-envio" data-envio="${id}">Reenviar</button>` : ''}
      <button type="button" data-cola="recuperar-envio" data-envio="${id}">Recuperar borrador</button>
      <button type="button" data-cola="descartar-envio" data-envio="${id}">Descartar</button></div>`;
  }).join('');
}

function pintarCola(x) {
  const u = x.ui;
  if (!u?.raiz || !u.adjuntos) return;
  let c = u.raiz.querySelector('.cola');
  if (!c) {
    c = document.createElement('div');
    c.className = 'cola';
    u.adjuntos.before(c);
    c.onclick = (e) => {
      const b = e.target.closest('[data-cola]'); if (!b) return;
      const acc = b.dataset.cola;
      if (acc === 'relevo') return resolverRelevoVisible(x);
      if (acc === 'vuelo') return inyectarColaAlVuelo(x);
      if (acc === 'modo') {
        const nuevo = pref('modoCola', 'lote') === 'vuelo' ? 'lote' : 'vuelo';
        fijarPref('modoCola', nuevo);
        for (const h of E.hilos.values()) { pintarCola(h); reprogramarAutoVuelo(h); }
        tostada(nuevo === 'vuelo' ? 'Modo al vuelo activo: los mensajes apilados entran juntos al turno tras 4 s sin teclear' : 'Modo en lote activo: los mensajes apilados entran todos juntos al terminar el turno', 3400);
        return;
      }
      const i = +b.dataset.i, m = x.cola[i];
      if (m?.modo === 'daemon') return acc === 'editar' ? sacarUltimoDeColaParaEditar(x, i) : retirarDeColaDaemon(x, m, false);
      if (!m || m.modo !== 'local') return;
      if (acc === 'editar') return sacarUltimoDeColaParaEditar(x, i);
      cancelarAutoVuelo(x);
      x.cola.splice(i, 1);
      if (typeof guardarColaPersistida === 'function') guardarColaPersistida(x);
      reprogramarAutoVuelo(x);
      pintarCola(x); pintarEstado(x);
    };
  }
  const l = x.cola || [];
  const rechazo = colaEnDaemon() && colaTieneRechazo(enColaDaemon(x));
  const pausada = colaEnDaemon() && x.colaPausada && (!x._retencionesCola || rechazo);
  if (typeof pintarActividadHilo === 'function') pintarActividadHilo(x);
  const recuperar = x._relevoRecuperable && !x._retencionesCola && !x._pausaRelevoPendiente
    && x._relevoRecuperable.chatId === x.chatId && x._relevoRecuperable.pid === DAEMON_UI.pid;
  c.classList.toggle('oculto', !l.length && !recuperar);
  if (!l.length && !recuperar) { c.innerHTML = ''; return; }
  const n = nombreProv(x);
  const autoVuelo = pref('modoCola', 'lote') === 'vuelo';
  const nLocal = l.filter((m) => m.modo === 'local').length;
  const daemon = colaEnDaemon();
  const vuelo = daemon && !rechazo && !pausada && admiteVuelo(x) && ocupado(x) && x._turnoCola && enColaDaemon(x).length;
  const resumenLote = l.some(m => m.entregaIncierta) ? 'Entrega sin confirmar'
    : recuperar ? 'Cambio de proveedor en pausa'
    : pausada && rechazo
    ? 'Cola en pausa por un envío rechazado'
    : pausada
    ? (l.length === 1 ? '1 mensaje pendiente' : `${l.length} mensajes pendientes`)
    : x._compactandoDesde
    ? `${l.length === 1 ? '1 mensaje en cola' : `${l.length} mensajes en cola`} · en espera hasta que termine la compactación`
    : x._inyectando ? 'Inyectando al vuelo…' : vuelo && autoVuelo
    ? `${l.length} en cola · se inyectan juntos tras 4 s sin escribir`
    : daemon
    ? `${l.length === 1 ? '1 mensaje en cola' : `${l.length} mensajes en cola`} · entran de uno en uno al terminar cada turno`
    : nLocal > 1
      ? `${nLocal} mensajes apilados · entrarán todos juntos`
      : (nLocal === 1 ? '1 mensaje en cola' : 'Inyectando en el turno activo…');
  const estado = (m) => m.errorEnvio ? esc(m.errorEnvio) : m.modo === 'daemon' && (x._compactandoDesde || pausada) ? '' : m.modo === 'daemon' ? (vuelo && autoVuelo ? 'al vuelo' : 'espera su turno') : m.modo === 'local'
    ? (autoVuelo ? 'entra al vuelo en 4 s' : 'en lote al terminar')
    : m.modo === 'enviando' ? 'inyectando al vuelo…' : `${n} lo integrará tras la herramienta actual`;
  c.innerHTML = `<div class="cola-cab">
      <span class="cola-resumen">${esc(resumenLote)}</span>
      ${recuperar ? '<button class="cola-ahora" type="button" data-cola="relevo">Liberar relevo</button>' : ''}
      ${daemon && !vuelo ? '' : `<button class="cola-modo${autoVuelo ? ' on' : ''}" type="button" data-cola="modo" title="Alternar entre enviar el lote al terminar el turno o inyectarlo automáticamente al vuelo tras 4 s sin teclear">${autoVuelo ? `${IC.rayo} Auto al vuelo (4 s)` : `${IC.reloj} Al terminar turno`}</button>`}
      ${(nLocal > 0 || vuelo) && !x._inyectando && ocupado(x) ? `<button class="cola-ahora" type="button" data-cola="vuelo" title="Fusionar e inyectar todos los mensajes apilados ahora mismo en el turno activo sin detener a ${esc(n)} (⌃↵)">${IC.rayo} Inyectar al vuelo (⌃↵)</button>` : ''}
    </div>`
    + l.map((m, i) => `<div class="cola-item ${m.modo}"><span class="cola-n">${i + 1}</span><span class="cola-t">${esc((m.textoVisible ?? m.texto) || 'Imagen')}${m.adjuntos?.length ? ` · ${m.adjuntos.length} imagen${m.adjuntos.length > 1 ? 'es' : ''}` : ''}</span><span class="cola-e">${estado(m)}</span>
      ${m.modo === 'local' || m.modo === 'daemon' ? `${m.entregaIncierta ? '' : `<button type="button" data-cola="editar" data-i="${i}" title="Sacar de la cola y editar (↑)">Editar</button>`}<button type="button" data-cola="quitar" data-i="${i}" title="Quitar de la cola">${IC.cerrar}</button>` : ''}</div>`).join('')
    + `<div class="cola-ayuda">${daemon && !vuelo ? '↵ añade a la cola · ↑ edita el último en cola' : '↵ apila juntos · ↑ edita el último en cola · ⌃↵ inyecta todo al vuelo sin detener'}${provDe(x) === PROV.claude ? ' · ⌃B segundo plano' : ''}</div>`;
}

async function ejecutarComandoFlujoLocal(x, texto) {
  const m = String(texto || '').match(/^\/flujos?(?:\s+([\s\S]*))?$/i);
  if (!m) return false;
  const resto = String(m[1] || '').trim();
  if (!resto) {
    const lista = typeof flujosReutilizables === 'function' ? flujosReutilizables('', true) : [];
    x.ui.texto.value = '';
    ajustarTexto(x);
    if (!lista.length) {
      agregar(x, { rol: 'sistema', efimero: true, texto: 'No hay flujos expertos reutilizables configurados todavía. Crea uno en la vista Flujos.' });
    } else {
      const lineas = lista.map((f) => {
        const sl = typeof slugDeFlujo === 'function' ? slugDeFlujo(f) : f.id;
        return `- \`/flujo @${sl} <pregunta>\` — **${f.nombre}** (${(f.nodos || []).length} roles · ${nombreCarpeta(f.cwd || '')})${f.descripcion ? `: ${f.descripcion}` : ''}`;
      }).join('\n');
      agregar(x, { rol: 'asistente', efimero: true, prov: x.proveedor, texto: `**Flujos expertos disponibles:**\n\n${lineas}` });
    }
    abajo(x, true);
    return true;
  }

  const mArg = resto.match(/^@?([^\s]+)(?:\s+([\s\S]*))?$/);
  const ref = mArg ? mArg[1] : '';
  const pregunta = mArg ? String(mArg[2] || '').trim() : '';
  if (!pregunta) {
    tostada(`Escribe tu pregunta después de /flujo @${ref.replace(/^@+/, '')}`, 2800);
    return true;
  }
  if (typeof consultarFlujoExperto !== 'function') return false;

  x.ui.texto.value = '';
  ajustarTexto(x);
  borrarBorrador(x);
  x.historial.push(texto);
  x.posHist = -1;
  x.actividad = Date.now();
  if (x.titulo === 'Chat nuevo') {
    x.titulo = `Flujo @${ref.replace(/^@+/, '')} · ${pregunta}`.slice(0, 70);
    x._tituloProvisional = x.titulo;
    pintarCabeceraHilo(x);
  }
  agregar(x, { rol: 'usuario', texto });
  const estadoPrevio = x.sessionId ? 'activo' : 'inactivo';
  x.interrumpido = false;
  x.estado = 'trabajando';
  asegurarPensando(x);
  pintarEstado(x);
  pintarTiras();
  pintarLateral();
  abajo(x, true);

  if (daemonPropietario()) {
    await preguntarAlFlujoPorTareas(x, ref, pregunta);
    return true;
  }
  try {
    const res = await consultarFlujoExperto({ flujoRef: ref, mensaje: pregunta, hiloOrigen: x });
    quitarPensando(x);
    x.estado = estadoPrevio;
    if (x.interrumpido) {
      x.interrumpido = false;
      agregar(x, { rol: 'sistema', efimero: true, texto: 'Consulta al flujo experto detenida.' });
    } else if (!res.ok) {
      agregar(x, { rol: 'sistema', efimero: true, mal: true, texto: `Flujo @${res.flujo.slug}: ${res.error || res.respuesta || 'no pudo completar la consulta'}` });
    } else {
      const cuerpoResp = `**[Flujo experto · ${res.flujo.nombre} (@${res.flujo.slug})]**\n\n${res.respuesta || '(sin respuesta)'}`;
      agregar(x, { rol: 'asistente', prov: x.proveedor, texto: cuerpoResp });
      const seg = res.duracionMs < 60000 ? `${(res.duracionMs / 1000).toFixed(1)} s` : `${Math.round(res.duracionMs / 60000)} min`;
      agregar(x, { rol: 'pie', texto: `${seg} · flujo @${res.flujo.slug} (${res.rolesConsultados.join(', ')})` });

      const seguroResp = typeof neutralizarSlash === 'function' ? neutralizarSlash(res.respuesta || '') : (res.respuesta || '');
      const bloqueCtx = `[Resultado reciente consultado por la persona al flujo experto «${res.flujo.nombre}» (@${res.flujo.slug}):]\nPregunta: ${ typeof neutralizarSlash === 'function' ? neutralizarSlash(pregunta) : pregunta }\nRespuesta:\n${seguroResp.slice(0, 12000)}`;
      x.traspaso = x.traspaso ? `${x.traspaso}\n\n${bloqueCtx}` : bloqueCtx;

      if (!esHiloInternoDeFlujo(x) && typeof registrarConversacion === 'function') {
        registrarConversacion(x, { forzar: true, volcar: true }).catch(() => {});
      }
    }
  } catch (err) {
    quitarPensando(x);
    x.estado = estadoPrevio;
    agregar(x, { rol: 'sistema', efimero: true, mal: true, texto: String(err?.message || err) });
  }
  pintarEstado(x);
  pintarTiras();
  pintarLateral();
  abajo(x, true);
  return true;
}

async function interrumpir(x) {
  if (colaEnDaemon()) return detenerEnNucleo(x);
  x.interrumpido = true;

  const sinTurnoPropio = !x.sessionId || x.estado === 'trabajando';
  const habiaConsultaLocal = cancelarConsultasLocales(x, '(consulta interrumpida por la persona)') > 0 && sinTurnoPropio;
  if (x.sessionId || !habiaConsultaLocal) {
    await invoke('hilo_interrumpir', { hilo: hiloIdDeMotor(x) }).catch((e) => { if (!habiaConsultaLocal) tostada(String(e)); });
    programarDetenerForzoso(x);
  }
}

const ESPERA_DETENER_MS = 4000;
function programarDetenerForzoso(x) {
  clearTimeout(x._tDetener);
  const gen = x.gen;
  x._tDetener = setTimeout(() => {
    x._tDetener = 0;
    if (!ocupado(x) || x.gen !== gen) return;
    x.cerradas.add(gen);
    invoke('hilo_cerrar', { hilo: hiloIdDeMotor(x), conservarTerminales: true }).catch(() => {});
    quitarPensando(x);
    x.estado = 'inactivo';
    if (x.cola?.length && typeof devolverCola === 'function') devolverCola(x);
    agregar(x, { rol: 'sistema', efimero: true, texto: 'El motor no confirmó «Detener»: se cerró su proceso. Escribe de nuevo para reanudar la sesión.' });
    pintarEstado(x); pintarTiras(); pintarLateral();
    relevarSiQuedoPendiente(x);
  }, ESPERA_DETENER_MS);
}

function flujoDeHilo(x) {
  const fid = x?.flujo?.flujo;
  return fid && typeof flujoDe === 'function' ? flujoDe(fid) : null;
}

function permisoAutoaprobable(x, ev) {
  if (!(x.esNodoFlujo || x.flujo)) return false;
  if (x.esSalaHost || x.esSalaInvitado || x._forzarSinBypassHttp) return false;
  if (x.modo === 'plan' || x.consultaActiva?.forzarModoPlan) return false;
  if (soloLaPersona(ev)) return false;
  const f = flujoDeHilo(x);
  if (f && f.sinPreguntar === false) return false;
  if (x.modo === MODO_SIN_PREGUNTAR) return true;
  if (nodoSinTechoBypass(f, x.flujo?.rol)) return false;
  return autonomiaTotal() || !!(f && f.sinPreguntar === true);
}

function soloLaPersona(p) {
  return p.soloPersona === true || p.interaccion === true
    || /^(AskUserQuestion|ExitPlanMode)$|elicit/i.test(p.nombre || '');
}

function esSalidaDePlan(x, ev) {
  if (x.proveedor === 'claude' || x.modo !== 'plan') return false;
  if (['Bash', 'Edit', 'Write', 'Read', 'Grep', 'WebFetch'].includes(ev.nombre) || ev.entrada?.command || ev.entrada?.file_path) return false;
  return /exit[\s_-]*plan|(switch|change)[\s_-]*mode|ready to (code|implement|proceed)|salir del (modo )?plan/i.test(`${ev.nombre} ${ev.descripcion || ''}`);
}

function pedirPermisoALaPersona(x, ev) {
  if (esSalidaDePlan(x, ev)) ev = { ...ev, nombre: 'ExitPlanMode', entrada: { ...ev.entrada, plan: ev.entrada?.plan || ev.descripcion || '' } };
  finalizarPensando(x);
  if (x._telTurno && !x.permisos.size) x._telTurno.desdePermiso = Date.now();
  x.permisos.add(ev.request_id);
  agregar(x, {
    rol: 'permiso', requestId: ev.request_id, nombre: ev.nombre, entrada: ev.entrada, descripcion: ev.descripcion, razon: ev.razon,
    interaccion: ev.interaccion, soloPersona: ev.soloPersona, sugerencias: ev.sugerencias, daemonGen: ev.daemonGen, genMotor: ev.genMotor,
    daemonHiloId: ev.daemonHiloId, daemonPid: ev.daemonPid,
  });
  notificar(x, ev.nombre === 'AskUserQuestion' || ev.nombre === 'Elicitacion' ? 'pregunta' : ev.nombre === 'ExitPlanMode' ? 'plan' : 'permiso', ev);
  pintarTiras();
}

const claveDelMotor = (gen, requestId) => `${gen}:${requestId}`;
const yaContestado = (x, gen, requestId) => !!x.permisosContestados?.has(claveDelMotor(gen, requestId));
const anotarContestado = (x, gen, requestId) => (x.permisosContestados ||= new Set()).add(claveDelMotor(gen, requestId));

function genDeTarjeta(x, m) {
  if (m.genMotor >= 0) return m.genMotor;
  return x.gen >= 0 ? x.gen : null;
}

function cerrarPermisoDelMotor(x, gen, requestId, etiqueta) {
  anotarContestado(x, gen, requestId);
  const suyas = x.mensajes.filter((m) => m.rol === 'permiso' && m.requestId === requestId && m.daemonGen == null);
  const m = suyas.find((o) => (genDeTarjeta(x, o) ?? gen) === gen);
  if (!m && suyas.length) return;
  x.permisos.delete(requestId);
  if (x._telTurno) medirEsperaPermisos(x);
  if (m && !m.resuelto) {
    m.resuelto = etiqueta;
    m.el?.classList.add('resuelto');
    const v = m.el?.querySelector('.veredicto');
    if (v) v.textContent = etiqueta;
  }
  pintarEstado(x); pintarTiras(); pintarLateral();
}

function soltarPermisosLocales(x) {
  x.permisos.clear();
  for (const m of x.mensajes || []) if (m.rol === 'permiso' && !m.resuelto && m.daemonGen != null) x.permisos.add(m.requestId);
}

async function decidir(x, m, decision, etiqueta) {
  let aceptada = true;
  try {
    if (m.daemonGen != null) await resolverPermisoEnDaemon(x, m, decision);
    else await invoke('hilo_permiso', { hilo: hiloIdDeMotor(x), requestId: m.requestId, decision });
  } catch (e) {
    aceptada = false;
    tostada(String(e));
    if (m.daemonGen != null) refrescarPermisos();
  }
  if (!aceptada) return false;
  m.resuelto = etiqueta;
  x.permisos.delete(m.requestId);
  if (x._telTurno) medirEsperaPermisos(x);
  if (m.daemonGen != null) olvidarPermiso(x, m);
  else anotarContestado(x, genDeTarjeta(x, m), m.requestId);
  if (m.el) { m.el.classList.add('resuelto'); const v = m.el.querySelector('.veredicto'); if (v) v.textContent = etiqueta; }
  try { pintarEstado(x); pintarTiras(); pintarLateral(); } catch (errUi) { console.error('Error al repintar tras decidir permiso:', errUi); }
  return true;
}

function metricasTurno(ev) {
  const tokensIn = Number(ev?.tokens_entrada || 0);
  const cacheRead = Number(ev?.cache_read_tokens || 0);
  const cacheWrite = Number(ev?.cache_write_tokens || 0);
  const tokensOut = Number(ev?.tokens_salida || 0);
  const uncachedIn = Math.max(0, tokensIn - cacheRead - cacheWrite);
  const tokEfectivos = Math.round(uncachedIn + 1.25 * Math.max(0, cacheWrite) + 0.10 * Math.max(0, cacheRead) + 5.0 * Math.max(0, tokensOut));
  const pctCache = tokensIn > 0 ? Math.round((Math.min(tokensIn, Math.max(0, cacheRead)) / tokensIn) * 1000) / 10 : 0;
  return { tokensIn, cacheRead, cacheWrite, tokensOut, uncachedIn, tokEfectivos, pctCache };
}

function pieTurno(ev, x) {
  const p = [];
  const k = (n) => (n >= 1000 ? `${(n / 1000).toFixed(n >= 100000 ? 0 : 1).replace(/\.0$/, '')}k` : String(n));
  const m = metricasTurno(ev);
  const hayTokens = m.tokensIn > 0 || m.tokensOut > 0;
  if (hayTokens) {
    const usados = Number(x?.contexto?.usados || 0);
    const ventana = Number(x?.contexto?.ventana || 0);
    if (ventana > 0) p.push(`Ventana ${k(usados)} / ${k(ventana)} (${Math.min(100, Math.round((usados / ventana) * 100))}%)`);
    else if (usados > 0) p.push(`Ventana ${k(usados)}`);
    else p.push(`Entrada ${k(m.tokensIn)}`);
    p.push(`${m.pctCache}% caché`);
    p.push(`${k(m.tokEfectivos)} tok ef.`);
  }
  if (ev.duracion_ms != null) p.push(ev.duracion_ms < 60000 ? `${(ev.duracion_ms / 1000).toFixed(1)} s` : `${Math.round(ev.duracion_ms / 60000)} min`);
  if (ev.costo) p.push(`US$${ev.costo.toFixed(ev.costo < 0.1 ? 3 : 2)}`);
  if (!p.length) return null;
  return { texto: p.join(' · '), desglose: hayTokens ? m : null };
}

function cerrarTexto(x, { descartarPensando = false } = {}) {
  cancelAnimationFrame(x.raf);
  x.raf = null;
  if (descartarPensando) quitarPensando(x); else finalizarPensando(x);
  if (x.texto?.el) {
    const el = x.texto.el;
    delete x.texto._sucio;
    el.classList.remove('cursor');
    cerrarMarkdown(el, x.texto.texto);
    medios(el);
  }
  x.texto = null;
}

const esDeltaDeTurnoAlojado = (ev) => ['texto_inicio', 'texto', 'pensando', 'herramienta', 'herramienta_progreso', 'resultado_herramienta'].includes(ev?.tipo);

function ultimoUsuarioDelHilo(x) {
  let i = x.mensajes.length - 1;
  while (i >= 0 && (x.mensajes[i].rol !== 'usuario' || x.mensajes[i].intervencion === true)) i--;
  return x.mensajes[i];
}

function coincideUsuarioDelTurno(usuario, mensaje, hasta) {
  const ts = typeof usuario?.ts === 'number' ? usuario.ts : Date.parse(usuario?.ts);
  if (typeof usuario?.texto !== 'string' || typeof mensaje.texto !== 'string' || !(ts >= mensaje.ts && ts <= hasta)) return false;
  const texto = mensaje.texto.trim();
  const textoMotor = typeof mensaje.textoMotor === 'string' ? mensaje.textoMotor.trim() : '';
  const textoUsuario = usuario.texto.trim();
  const tieneImagen = usuario.imagenes?.length > 0 || usuario.imagenes_omitidas > 0;
  const coincide = textoUsuario === texto || (textoMotor && textoUsuario === textoMotor);
  return coincide && (textoUsuario || tieneImagen);
}

function coincideIntervencionDelTurno(fila, entrada, turnoId, observado) {
  if (fila._intervencionRestaurada) {
    const { turno, indice } = fila._intervencionRestaurada;
    return turno === turnoId && indice === entrada.indice;
  }
  return coincideUsuarioDelTurno(fila, entrada, observado);
}

function parcialesDelHistorial(x, inicio, esIntervencion) {
  const parciales = [];
  for (let i = inicio + 1; i < x.mensajes.length; i++) {
    const m = x.mensajes[i];
    if (m.rol === 'usuario' && !esIntervencion(m)) break;
    if (m.rol === 'pie') return [];
    if (m.historia && (m.rol === 'asistente' || m.rol === 'herramienta')) parciales.push(m);
  }
  return parciales;
}

function textoParcialDelHistorial(mensajes) {
  return mensajes.filter((m) => m.rol === 'asistente' && m.historia).map((m) => m.texto || '').join('');
}

function coincidePrefijoTextoParcial(texto, mensajes) {
  const bloques = mensajes.filter((m) => m.rol === 'asistente' && m.historia)
    .map((m) => m.texto || '').filter(Boolean);
  if (!texto || !bloques.length) return false;
  let posiciones = new Set([0]);
  for (let i = 0; i < bloques.length; i++) {
    const bloque = bloques[i];
    const siguientes = new Set();
    for (const pos of posiciones) {
      for (const separador of i ? ['', '\n', '\n\n'] : ['']) {
        const inicio = pos + separador.length;
        if (texto.startsWith(separador, pos) && texto.startsWith(bloque, inicio)) siguientes.add(inicio + bloque.length);
      }
    }
    posiciones = siguientes;
    if (!posiciones.size) return false;
  }
  return true;
}

function hayContinuidadDelTurno(x, inicio, posibleIntervencion, turno) {
  const tramo = x.mensajes.slice(inicio + 1, posibleIntervencion);
  const herramientas = tramo.filter((m) => m.rol === 'herramienta');
  if (tramo.some((m) => m.rol === 'usuario' || m.rol === 'pie')) return false;
  if (herramientas.some((m) => !m.id || !turno.herramientas?.some((h) => h.id === m.id))) return false;

  if (herramientas.some((m) => m.historia && !x.mensajes.some((otra) => otra !== m && otra.historia && otra.rol === 'herramienta' && otra.id === m.id))) return true;
  const antes = textoParcialDelHistorial(tramo);
  const despuesMensajes = parcialesDelHistorial(x, posibleIntervencion, () => false);
  const despues = textoParcialDelHistorial(despuesMensajes);

  return antes && despues && coincidePrefijoTextoParcial(turno.texto, [...tramo, ...despuesMensajes])
    && !coincidePrefijoTextoParcial(turno.texto, despuesMensajes);
}

function anclarPreguntaDelTurnoAlojado(x, abierto, turno, intervenciones, observado, cerrando) {
  const pregunta = turno.pregunta;
  const v = x._sesionMotorAlojado;

  const turnoVivo = !cerrando && pregunta.turnoId && pregunta.turnoId === x.turnoMotor
    && v?.convId && pregunta.convId === v.convId && v.convId === x.conv
    && v.sesionMotorConocida && v.sesionMotor && (!x.sessionId || v.sesionMotor === x.sessionId)
    && vinculoAlojado(v.hiloId) === v;
  if ((DAEMON_UI.entregaDurable || turnoVivo) && pregunta.itemId && v?.gen === x.gen && v.chatId && v.chatId === x.chatId
    && v.proveedor === x.proveedor && !x.forkPendiente && !x._motorSinIdentidad
    && (!abierto.turnoId || abierto.turnoId === pregunta.turnoId)) {
    const id = pregunta.itemId;
    const propia = x.mensajes.findLast(m => m.rol === 'usuario' && (m.envioId === id || m._itemEnvio === id));
    if (propia) { abierto.usuario = propia; delete propia._envioDirecto; return; }

    if ((pregunta.turnoId === x.turnoMotor || (cerrando && x.turnoMotor == null))
      && typeof pregunta.texto === 'string'
      && !x.cargando && !x.porCargar && !x.mensajes.some(m => m.historia && m.rol === 'usuario'
        && m._anteriorATurno !== pregunta.turnoId && m.ts === pregunta.ts && m.texto === pregunta.texto)) {
      const pendiente = enColaDaemon(x).find(m => m.itemId === id || m.id === id);
      const imagenes = imagenesParaVista(pendiente?.adjuntos || []);
      const omitidas = Math.max(0, (pregunta.imagenes || 0) - imagenes.length);
      const fila = { rol:'usuario', texto:pregunta.texto, ts:pregunta.ts, envioId:id,
        ...(omitidas ? { imagenes_omitidas:omitidas } : DAEMON_UI.entregaDurable ? { _chatEnvio:x.chatId } : {}), imagenes };
      const i = x.mensajes.findIndex(m => abierto.mensajes.has(m) || m.rol === 'pensando');
      if (i < 0) agregar(x, fila);
      else { x.mensajes.splice(i, 0, fila); pintarMensajes(x); }
      abierto.usuario = fila;
      return;
    }
  }
  if (abierto.usuario && x.mensajes.includes(abierto.usuario) && (!abierto.usuario.historia || abierto.turnoId === pregunta.turnoId)) return;
  abierto.usuario = undefined;
  abierto.limiteHistorial = undefined;
  let antes = intervenciones.length;
  let ultimaPreguntaPosible = -1;
  let alternativa = -1;
  let alternativaSinConsumir = false;

  for (let i = x.mensajes.length - 1; i >= 0; i--) {
    const m = x.mensajes[i];
    if (m === x._usuarioCerradoAlojado || m.rol === 'pie' || (pregunta.turnoId && m._anteriorATurno === pregunta.turnoId)) break;
    if (m.rol !== 'usuario') continue;
    if (m.intervencion && !intervenciones.length) continue;
    const coincidePregunta = !m.intervencion && coincideUsuarioDelTurno(m, pregunta, abierto.observadoEn);
    let indice = antes - 1;
    while (indice >= 0 && !coincideIntervencionDelTurno(m, intervenciones[indice], pregunta.turnoId, observado)) indice--;
    if (coincidePregunta) {
      if (ultimaPreguntaPosible < 0) ultimaPreguntaPosible = i;
      else if (alternativa < 0) {
        alternativa = i;
        alternativaSinConsumir = indice < 0;
      }
    }
    if (indice >= 0) {
      antes = indice;
      continue;
    }
    break;
  }
  if (ultimaPreguntaPosible < 0) return;
  if (alternativa >= 0 && !(alternativaSinConsumir && hayContinuidadDelTurno(x, alternativa, ultimaPreguntaPosible, turno))) {
    abierto.limiteHistorial = x.mensajes[ultimaPreguntaPosible];
    return;
  }
  abierto.usuario = x.mensajes[alternativa >= 0 ? alternativa : ultimaPreguntaPosible];
  abierto.turnoId = pregunta.turnoId;
}

function reconciliarIntervencionesDelTurno(x, abierto, intervenciones, turnoId, observado, continuacion) {
  const filas = new Set();
  let insertadas = false;
  const inicio = continuacion ? x.mensajes.findLastIndex(m => m.rol === 'pie') : x.mensajes.indexOf(abierto.usuario);
  if (inicio < 0 && !continuacion) return { filas, insertadas };
  let cursor = inicio + 1;
  for (const entrada of intervenciones) {
    let siguiente = cursor;
    if (continuacion) {
      while (siguiente < x.mensajes.length) {
        const fila = x.mensajes[siguiente];
        const ts = typeof fila.ts === 'number' ? fila.ts : Date.parse(fila.ts);
        if (fila.rol === 'usuario' && ts === entrada.ts && coincideIntervencionDelTurno(fila, entrada, turnoId, observado)) break;
        siguiente++;
      }
      cursor = siguiente;
    } else {
      while (siguiente < x.mensajes.length && !['usuario', 'pie'].includes(x.mensajes[siguiente].rol)) siguiente++;
    }
    const m = x.mensajes[siguiente];
    if (m?.rol === 'usuario' && coincideIntervencionDelTurno(m, entrada, turnoId, observado)) {
      filas.add(m);
      cursor = siguiente + 1;
    } else {
      const fila = { rol: 'usuario', texto: entrada.texto, ts: entrada.ts, intervencion: true,
        _intervencionRestaurada: { turno: turnoId, indice: entrada.indice } };
      if (entrada.imagenes > 0) fila.imagenes_omitidas = entrada.imagenes;
      x.mensajes.splice(cursor++, 0, fila);
      filas.add(fila);
      insertadas = true;
    }
  }
  return { filas, insertadas };
}

function seguirTurnoAlojado(x, gen, seq, { observadoEn = Date.now(), sinAnclaLocal = false } = {}) {
  if (x._turnoAlojado?.gen !== gen) {
    const usuario = sinAnclaLocal ? undefined : ultimoUsuarioDelHilo(x);
    x._turnoAlojado = { gen, desdeSeq: seq, observadoEn, usuario, mensajes: new Set() };
  }
  return x._turnoAlojado;
}

function incluirParcialesDelHistorial(x, abierto, esIntervencion, turno) {
  const limite = abierto.usuario || abierto.limiteHistorial;
  if (!limite || limite === x._usuarioCerradoAlojado) return;
  const inicio = x.mensajes.indexOf(limite);
  if (inicio < 0) return;
  const parciales = parcialesDelHistorial(x, inicio, esIntervencion);
  if (abierto.usuario) {
    for (const m of parciales) abierto.mensajes.add(m);
    return;
  }

  const prefijo = coincidePrefijoTextoParcial(turno.texto, parciales);
  for (const m of parciales) {
    if (m.rol === 'asistente' ? prefijo : turno.herramientas?.some((h) => h.id === m.id)) abierto.mensajes.add(m);
  }
}

function pasosDeTurno(turno) {
  if (!Array.isArray(turno.orden) || !turno.orden.length) return null;
  const texto = turno.texto || '', herramientas = turno.herramientas || [];
  const pasos = [];
  let fin = 0, h = 0, i = 0;
  for (const paso of turno.orden) {
    if (Array.isArray(paso?.texto)) {
      const [desde, hasta] = paso.texto;
      if (!Number.isSafeInteger(desde) || !Number.isSafeInteger(hasta) || desde < fin || hasta <= desde
        || hasta > texto.length || desde - fin > (fin ? 2 : 0) || /[^\n]/.test(texto.slice(fin, desde))) return null;
      pasos.push({ texto: texto.slice(desde, hasta) });
      fin = hasta;
    } else if (paso?.herramienta === h && herramientas[h]) {
      pasos.push({ herramienta: herramientas[h++] });
    } else if (paso?.intervencion === i) {
      pasos.push({ intervencion: i++ });
    } else return null;
  }
  return fin === texto.length && h === herramientas.length && i === (turno.intervenciones?.length || 0) ? pasos : null;
}

function vistaDelTurnoCompleta(x, abierto, pasos, filas) {
  if (abierto.mensajes.size + filas.size !== pasos.length) return false;
  const visibles = x.mensajes.filter(m => abierto.mensajes.has(m) || filas.has(m));
  return visibles.length === pasos.length && pasos.every((paso, i) => {
    const m = visibles[i];
    if (paso.intervencion != null) return filas.has(m);
    if (paso.texto != null) return m.rol === 'asistente' && m.texto === paso.texto;
    const h = paso.herramienta, r = h.resultado;
    return m.rol === 'herramienta' && m.id === h.id && m.nombre === h.nombre && !!r
      && m.resultado === r.texto && !!m.error === !!r.error && m.imagenes_omitidas === r.imagenes_omitidas
      && JSON.stringify(m.entrada) === JSON.stringify(h.entrada)
      && JSON.stringify(m.detalle) === JSON.stringify(r.detalle)
      && JSON.stringify(m.imagenes) === JSON.stringify(r.imagenes);
  });
}

function proyectarTurnoAlojado(x, turno, seq, { cerrando = false } = {}) {
  const abierto = seguirTurnoAlojado(x, x.gen, seq, { sinAnclaLocal: true });
  const pregunta = turno.pregunta;
  const observado = Date.now();
  const identidad = x._sesionMotorAlojado;
  const convId = identidad?.gen === x.gen ? identidad.convId : conversacionDe(x) || '';
  const valida = pregunta?.turnoId && (pregunta.convId ?? '') === convId && pregunta.ts > 0 && pregunta.ts <= abierto.observadoEn;
  const intervenciones = valida ? (turno.intervenciones || [])
    .map(({ texto = '', imagenes, ...entrada }, indice) => ({ ...entrada, texto, imagenes: Number.isInteger(imagenes) ? imagenes : 0, indice }))
    .filter((i) => typeof i.texto === 'string' && i.ts >= pregunta.ts && i.ts <= observado) : [];
  const continuacion = valida && pregunta.continuacion === true;
  if (valida) {
    if (continuacion) {
      abierto.usuario = undefined;
      abierto.limiteHistorial = undefined;
    } else anclarPreguntaDelTurnoAlojado(x, abierto, turno, intervenciones, observado, cerrando);
    if (identidad?.gen === x.gen) abierto.turnoId = pregunta.turnoId;
  } else if (pregunta) {
    if (abierto.usuario?.historia) abierto.usuario = undefined;
    abierto.limiteHistorial = undefined;
  }
  const { filas, insertadas } = reconciliarIntervencionesDelTurno(x, abierto, intervenciones, pregunta?.turnoId, observado, continuacion);
  const esIntervencion = (m) => filas.has(m) || (m.intervencion === true && (!m.historia || turno.intervenciones == null));
  if (cerrando) incluirParcialesDelHistorial(x, abierto, esIntervencion, turno);
  const pasos = pasosDeTurno(turno);
  if (pasos && !insertadas && vistaDelTurnoCompleta(x, abierto, pasos, filas)) {
    if (cerrando) x.textoTurno = turno.texto || '';
    return;
  }
  cancelAnimationFrame(x.raf);
  x.raf = null;
  for (const m of abierto.mensajes) {
    cancelAnimationFrame(m._raf);
    m._raf = null;
    if (m._grupo) sacarDeGrupo(x, m);

    const fila = m.rol === 'asistente' && m.el?.closest?.('.msg.asistente');
    (fila || m.el)?.remove();
  }
  if (abierto.mensajes.size) x.mensajes = x.mensajes.filter((m) => !abierto.mensajes.has(m));
  abierto.mensajes.clear();
  x.texto = null;
  x.textoEnTurno = false;
  x.textoTurno = '';

  const ubicadas = new Map();
  if (pasos && filas.size) {
    let i = 0;
    for (const fila of filas) ubicadas.set(intervenciones[i++].indice, fila);
    x.mensajes = x.mensajes.filter(m => !filas.has(m));
  }
  if (insertadas || ubicadas.size) pintarMensajes(x);
  const proyectar = (ev) => recibirEventoDeHilo({ payload: { hilo: String(x.id), gen: x.gen, ev }, desdeInstantanea: true });
  const proyectarHerramienta = (herramienta) => {
    proyectar(herramienta);
    if (herramienta.resultado) proyectar(herramienta.resultado);
    else if (herramienta.progreso) {
      proyectar({ tipo: 'herramienta_progreso', id: herramienta.id, delta: herramienta.progreso });
    }
  };
  if (!pasos) {
    for (const h of turno.herramientas || []) proyectarHerramienta(h);
    if (turno.texto) proyectar({ tipo: 'texto', delta: turno.texto });
    return;
  }
  for (const paso of pasos) {
    if (x.texto) cerrarTexto(x);
    if (paso.herramienta) proyectarHerramienta(paso.herramienta);
    else if (paso.texto != null) proyectar({ tipo: 'texto', delta: paso.texto });
    else if (ubicadas.has(paso.intervencion)) agregar(x, ubicadas.get(paso.intervencion));
  }
  if (cerrando) x.textoTurno = turno.texto || '';
}

function confirmarForkAlojadoDesdeFoto(x, foto) {
  const padre = x.forkPendiente;
  const hijo = foto.sesionMotor;
  if (!padre || typeof hijo !== 'string' || !hijo || hijo === padre || foto.gen !== x._sesionMotorAlojado?.gen) return false;
  x.forkPendiente = null;
  x.bifurcarDe = null;
  x.sessionId = hijo;
  if (x.convRust === padre) x.convRust = null;
  x._convIdChat = hijo;
  recordarSesionNativaChat(x, hijo);
  recordarPestanas(true);
  x._forkNativoPendiente?.resolver(true);
  pintarCabeceraHilo(x);
  pintarEstado(x);
  return true;
}

function mostrarCompactacion(x, desde) {
  if (!desde && !x._compactandoDesde) return;
  x._compactandoDesde = desde || null;
  let p = x.mensajes.find(m => m.rol === 'pensando');
  if (desde) {
    x.estado = 'trabajando';
    if (!p) {
      p = asegurarPensando(x);
      if (p) p.soloCompactacion = true;
    }
    cancelarAutoVuelo(x);
    abajo(x);
  }
  if (p) {
    p.compactandoDesde = x._compactandoDesde;
    if (!desde && p.soloCompactacion && !p.pensamiento && !p.tokens) quitarPensando(x);
    else pintarNodoPensando(p);
  }
  pintarEstado(x);
  pintarCola(x);

  if (!desde && colaEnDaemon() && enColaDaemon(x).length) refrescarCola(x);
}

function recibirEventoDeHilo({ payload, desdeInstantanea = false, desdeReproduccion = false }) {
  const x = desdeInstantanea ? E.hilos.get(+payload.hilo)
    : payload.alojado ? pestanaDeEventoAlojado(payload) : pestanaDeMotorLocal(payload.hilo);
  if (!x) return;
  if (payload.alojado && x._sincronizarAlojado && !desdeReproduccion) {
    x._sincronizarAlojado.eventos.push({ ...payload, observadoEn: Date.now(), sinAnclaLocal: x.cargando || !!x.porCargar });
    return;
  }
  if (payload.alojado && payload.seq <= (x._seqAlojado ?? 0)) return;
  if (payload.seq && typeof anotarSeqDaemon === 'function') anotarSeqDaemon(String(payload.hilo), payload.seq);
  if (x.cerradas.has(payload.gen)) return;
  if (x.gen !== -1 && payload.gen !== x.gen) return;
  const ev = payload.ev;
  if (x.forkPendiente && ev.tipo !== 'iniciado' && ev.tipo !== 'terminado') return;
  let turnoAlojado = desdeInstantanea ? x._turnoAlojado : null;
  if (payload.alojado) {
    if (x.gen === -1) x.gen = payload.gen;
    if (ev.tipo === 'turno') {
      const compactacion = ev.compactacionManual || payload.turno?.compactacionManual;
      if (compactacion) {
        if (x.turnoMotor && x.turnoMotor !== compactacion) return;
        x._seqAlojado = payload.seq;
        x._seqCierreAlojado = payload.seq;
        x.turnoMotor = null;
        x.estado = 'activo';
        if (ev.ok === false && !x.interrumpido && ev.error && ev.error !== 'Detenido') {
          agregar(x, { rol: 'sistema', efimero: true, mal: true, texto: ev.error });
        }
        x.interrumpido = false;
        x._turnoAlojado = null;
        mostrarCompactacion(x, null);
        quitarPensando(x);
        pintarEstado(x); pintarTiras(); pintarLateral();
        return;
      }
      let abierto = x._turnoAlojado;
      if (payload.seq <= (x._seqCierreAlojado ?? 0)) return;

      if (!abierto && x.estado === 'trabajando') {
        const v = x._sesionMotorAlojado;
        if (!v || v.gen !== payload.gen || !x.chatId || v.chatId !== x.chatId || v.proveedor !== x.proveedor) return;
        if (!desdeReproduccion) return sincronizarMotorAlojado(x, { releer: true });
        const p = payload.turno?.pregunta;
        if (!p?.turnoId || (p.convId ?? '') !== v.convId || (x.turnoMotor && p.turnoId !== x.turnoMotor)) return;
        const usuario = ultimoUsuarioDelHilo(x);
        const operacion = usuario?._itemEnvio || usuario?.envioId;
        if (p.itemId && operacion && p.itemId !== operacion) return;
        if (!x.turnoMotor && (!p.itemId || p.itemId !== operacion || usuario.historia || usuario === x._usuarioCerradoAlojado)) return;
        abierto = seguirTurnoAlojado(x, payload.gen, x._seqAlojado ?? 0);
        abierto.turnoId = p.turnoId;
      }
      if (abierto?.gen !== payload.gen || payload.seq <= abierto.desdeSeq) return;

      if (!payload.turno) {
        if (!desdeReproduccion) return sincronizarMotorAlojado(x);
        return;
      }
      const identidad = x._sesionMotorAlojado;
      const pregunta = payload.turno.pregunta;
      if (identidad && pregunta && (identidad.gen !== payload.gen || (pregunta.convId ?? '') !== identidad.convId
        || (abierto.turnoId && pregunta.turnoId !== abierto.turnoId))) return;
      proyectarTurnoAlojado(x, payload.turno, payload.seq, { cerrando: true });
      x._seqCierreAlojado = payload.seq;
      x._usuarioCerradoAlojado = abierto.usuario;
      x._turnoAlojado = null;
    } else if (esDeltaDeTurnoAlojado(ev) || (ev.tipo === 'compactando' && ev.activo && !ev.compactacionManual)) {
      turnoAlojado = seguirTurnoAlojado(x, payload.gen, payload.seq, payload);
    } else if (ev.tipo === 'terminado') {
      x._turnoAlojado = null;
    }
    x._seqAlojado = payload.seq;
  }
  if (!['iniciado', 'comandos', 'terminado'].includes(ev.tipo)) {
    const antes = x.actividad || 0;
    x.actividad = Date.now();

    if (Date.now() - antes > INACTIVO_MS) pintarLateral();
  }
  if (x.estado === 'activo' && ['texto_inicio', 'herramienta', 'pensando'].includes(ev.tipo)) {
    x.estado = 'trabajando'; x.textoTurno = ''; pintarTiras(); pintarLateral();
  }
  switch (ev.tipo) {
    case 'leido':
      leido(x, ev.uuid);
      break;
    case 'iniciado': {
      if (esProvAcp(x.proveedor) && !payload.alojado && ev.compatibilidadAcp
          && payload.gen < (x._genMotorLocal ?? 0)) break;
      const esperandoFork = x.forkPendiente;
      if (esperandoFork) {
        if (payload.alojado && DAEMON_UI.contratoSesionMotor) break;
        const hijo = typeof ev.session_id === 'string' && !!ev.session_id && ev.session_id !== esperandoFork;
        x._forkNativoPendiente?.resolver(hijo);
        if (!hijo) break;
        x.forkPendiente = null;
        x.bifurcarDe = null;
        if (x._sesionMotorAlojado?.convId === esperandoFork) x._sesionMotorAlojado.convId = ev.session_id;
        if (x.convRust === esperandoFork) x.convRust = null;
        x._convIdChat = ev.session_id;
        if (!x._forkNativoPendiente) x.estado = 'activo';
      }
      if (ev.cwd && ev.cwd !== x.cwd) { x.cwd = ev.cwd; pintarCabeceraHilo(x); }
      if (!payload.alojado) x._genMotorLocal = payload.gen;
      if (payload.alojado && ev.session_id && !x._convIdChat && !conversacionDe(x)) x._convIdChat = ev.session_id;
      if (ev.session_id && ev.session_id !== x.sessionId) {
        x.sessionId = ev.session_id;
        if (x.esRama) guardarSesionDeRama(x);
        if (typeof esHiloInternoDeFlujo === 'function' && esHiloInternoDeFlujo(x)) {
          registrarSesionFlujoOculta(ev.session_id);
          if (!x.efimero && typeof vincularSesionInternaNodo === 'function') vincularSesionInternaNodo(x);
        }
        pintarCabeceraHilo(x);
        pintarProveedor(x);
      }
      if (ev.session_id) {
        recordarIdentidadDelHistorial(x);
        recordarSesionNativaChat(x, ev.session_id);
      }
      if (esProvAcp(x.proveedor) && ev.compatibilidadAcp) {
        if (proyectarModeloAcp(x, payload) && x.modeloReal && typeof actualizarAutoresHilo === 'function') actualizarAutoresHilo(x);
      } else if (ev.modelo && !String(ev.modelo).startsWith('<')) {
        x.modeloReal = ev.modelo;
        if (typeof actualizarAutoresHilo === 'function') actualizarAutoresHilo(x);
      }
      if (x.estado === 'arrancando') {
        x.estado = (x._precalentando || x._soloPrecalentado) ? 'activo' : 'trabajando';
      }
      if (x._soloPrecalentado && !x._precalentando) x._soloPrecalentado = false;
      if (!esHiloInternoDeFlujo(x) && typeof registrarConversacion === 'function' && (x.proveedor === 'gemini' || x.conv || x.origen)) {
        registrarConversacion(x, { forzar: x.proveedor === 'gemini' || !!x.origen, volcar: true }).then(() => recargarChats({ soloLocal: true }));
      }
      if (esperandoFork) {
        recordarPestanas(true);
        pintarEstado(x);
      }

      const v = x._sesionMotorAlojado;
      if (payload.alojado && ev.session_id && v?.sesionMotorConocida && !v.sesionMotor && !desdeReproduccion) {
        void hidratarDaemon();
      } else if (payload.alojado && v && x.turnoPorCargar && !x._sincronizarAlojado) sincronizarMotorAlojado(x);
      break;
    }
    case 'modelo':
      if (esProvAcp(x.proveedor) && ev.compatibilidadAcp) {
        if (proyectarModeloAcp(x, payload)) {
          if (typeof actualizarAutoresHilo === 'function') actualizarAutoresHilo(x);
          pintarTiras();
        }
      } else if (ev.modelo && !String(ev.modelo).startsWith('<')) {
        x.modeloReal = ev.modelo;
        if (typeof actualizarAutoresHilo === 'function') actualizarAutoresHilo(x);
        pintarTiras();
      }
      break;
    case 'pensando':
      asegurarPensando(x, { tokens: ev.tokens, delta: ev.delta });
      if (x.esSalaHost && !x.textoTurno && typeof sincronizarStreamSalaHost === 'function') {
        sincronizarStreamSalaHost(x, { ocupado: true, etapa: 'Razonando en el sandbox…' });
      }
      break;
    case 'plan':
      actualizarPlanHilo(x, ev.pasos);
      break;
    case 'titulo':
      if (ev.titulo && (x.titulo === 'Chat nuevo' || x.titulo === x._tituloProvisional)) {
        x.titulo = ev.titulo;
        x._tituloProvisional = null;
        pintarCabeceraHilo(x);
        pintarTiras();
        if (x.conv && typeof registrarConversacion === 'function') registrarConversacion(x, { volcar: false });
      }
      break;
    case 'comandos':
      if (x.proveedor === 'gemini') E.comandosGemini = ev.lista; else registrarComandos(ev.lista);
      break;
    case 'modo':
      if (ev.modo) {
        const recortado = aplicarModoDeAgente(x, ev.modo);
        x.arrancado.modo = x.modo;
        if (x.ui?.modo) x.ui.modo.value = x.modo;

        if (recortado && x._modoRechazado !== ev.modo) {
          x._modoRechazado = ev.modo;
          invoke('hilo_configurar', { hilo: hiloIdDeMotor(x), modo: x.modo })?.catch?.(() => {});
          agregar(x, { rol: 'sistema', efimero: true, texto: 'El agente intentó ampliar sus propios permisos; se mantiene el modo que elegiste.' });
        }
        pintarEstado(x);
      }
      break;
    case 'mcp_estado':
      x.mcpEstado = ev.servidores || [];
      pintarEstado(x);
      if (x.ui?.popSesion && !x.ui.popSesion.classList.contains('oculto')) pintarPopoverSesion(x);
      break;
    case 'contexto':
      if (ev.ventana > 0) {
        x.contexto = { usados: ev.usados || 0, ventana: ev.ventana };
        pintarCabeceraHilo(x);
        evaluarSugerenciaContexto(x);
        if (typeof refrescarSaludContextoHilo === 'function') refrescarSaludContextoHilo(x);
      }
      break;
    case 'compactando':
      if (ev.compactacionManual) x.turnoMotor = ev.compactacionManual;
      mostrarCompactacion(x, ev.activo ? (ev.desde || x._compactandoDesde || Date.now()) : null);
      break;
    case 'compactado': {
      mostrarCompactacion(x, null);
      const antesComp = ev.antes ?? 0;
      if (ev.despues && x.contexto?.ventana) x.contexto = { usados: ev.despues, ventana: x.contexto.ventana };
      if (x._memoriasInyectadas) x._memoriasInyectadas.clear();
      x._avisoCtxMostrado = false;
      cerrarBannerContexto(x);
      pintarCabeceraHilo(x);
      const msgComp = agregar(x, { rol: 'compactado', efimero: true, antes: ev.antes, despues: ev.despues });
      if (typeof registrarCompactacionTelemetria === 'function') {
        registrarCompactacionTelemetria(x, x, {
          tipo: 'nativo',
          historico: desdeReproduccion,
          tokensAntes: antesComp,
          tokensDespues: ev.despues || 0,
          latenciaMs: ev.latencia_ms ?? null,
          turnoClave: payload.turnoId || (!desdeReproduccion && x.estado === 'trabajando' ? (x.turnoMotor || x._telTurno?.turnoClave || null) : null),
          eventoClave: payload.eventoId ? `${payload.hilo}:${payload.gen}:${payload.eventoId}` : null,
          mensajeCompactado: msgComp,
        }).catch(() => {});
      }
      break;
    }
    case 'aviso':
      if (ev.texto) agregar(x, { rol: 'sistema', efimero: true, mal: ev.nivel === 'error' || ev.nivel === 'warn', texto: ev.texto });
      break;
    case 'sub':
      registrarSub(x, ev.padre, ev.ev);
      break;
    case 'tarea':
      registrarTarea(x, ev);
      break;
    case 'mensaje_completo':
      break;
    case 'texto_inicio':
      cerrarTexto(x);
      x.texto = agregar(x, { rol: 'asistente', texto: '', prov: x.proveedor, modelo: modeloRespuestaSesion(x) });
      turnoAlojado?.mensajes.add(x.texto);
      x.texto.el?.classList.add('cursor');
      x.textoEnTurno = true;
      break;
    case 'texto': {
      const anterior = x.texto;
      if (ev.delta && !desdeReproduccion && !desdeInstantanea && x._telTurno && x._telTurno.textoVisibleMs == null) {
        x._telTurno.textoVisibleMs = Math.max(0, Date.now() - x._telTurno.tsInicio);
      }
      if (!x.texto || (turnoAlojado && !turnoAlojado.mensajes.has(x.texto))) {
        cerrarTexto(x);
        x.texto = agregar(x, { rol: 'asistente', texto: '', prov: x.proveedor, modelo: modeloRespuestaSesion(x) });
        turnoAlojado?.mensajes.add(x.texto);
        x.textoEnTurno = true;
      }
      x.texto.texto += ev.delta;
      x.textoTurno = (x.textoTurno || '') + ev.delta;
      if (x.esSalaHost && typeof sincronizarStreamSalaHost === 'function') {
        sincronizarStreamSalaHost(x, { ocupado: true, parcial: x.textoTurno });
      }
      if (x.texto.el && x.raf == null) {
        const m = x.texto;
        m._sucio = true;
        x.raf = requestAnimationFrame(() => {
          x.raf = null;
          if (x.texto !== m || !m.el || !m._sucio || !x.ui?.raiz?.offsetParent) return;
          m._sucio = false;
          pintarMarkdownStreaming(m.el, m.texto);
          m.el.classList.add('cursor');
          abajo(x);
        });
      }

      if (anterior === x.texto) return;
      break;
    }
    case 'herramienta': {
      if (!desdeInstantanea) {
        cerrarTexto(x);
        if (!turnoAlojado && typeof programarVolcadoIncremental === 'function') programarVolcadoIncremental(x);
        x.textoTurno = '';
      }
      if (x.esSalaHost && typeof sincronizarStreamSalaHost === 'function') {
        const nomH = String(ev.nombre || '');
        const etHerr = nomH.includes('consultar_main')
          ? 'Consultando con el hilo Principal…'
          : nomH.includes('entregar_hallazgo')
            ? 'Entregando resumen al hilo Principal…'
            : nomH.includes('leer_aporte')
              ? 'Leyendo documento en el sandbox…'
              : nomH.includes('listar_aportes')
                ? 'Revisando archivos del sandbox…'
                : 'Inspeccionando datos en el sandbox…';
        sincronizarStreamSalaHost(x, { ocupado: true, etapa: etHerr });
      }
      if (HERR_PLAN.has(ev.nombre)) {
        const pasos = pasosDeEntradaPlan(ev.entrada);
        if (pasos.length) { actualizarPlanHilo(x, pasos); abajo(x); }
        break;
      }
      if (!desdeReproduccion && !desdeInstantanea && typeof registrarHerramientaTelemetria === 'function') registrarHerramientaTelemetria(x, ev.nombre, ev.entrada);
      if (!desdeInstantanea && typeof notificarHerramientaContexto === 'function') notificarHerramientaContexto(x, ev.nombre, ev.entrada);
      const ya = ev.id && x.mensajes.find((m) => m.rol === 'herramienta' && m.id === ev.id && (!turnoAlojado || turnoAlojado.mensajes.has(m)));
      if (ya) {
        ya.nombre = ev.nombre || ya.nombre;
        ya.entrada = ev.entrada;
        delete ya.preparandoBytes;
        delete ya.vistaParcial;
        if (ya.el) {
          const viejo = ya.el, abierta = viejo.classList.contains('abierta');
          const n = nodo(x, ya);
          n.classList.add('sin-anim-entrada');
          if (abierta) n.classList.add('abierta');
          viejo.replaceWith(n);
        }
        if (ya._grupo) {
          if (!esHerramientaExploracion(ya)) sacarDeGrupo(x, ya);
          else actualizarCabeceraGrupo(ya._grupo);
        }
        if ((ev.nombre === 'Task' || ev.nombre === 'Agent') && !ev.entrada?.__preparando && !ya._subCreado) {
          ya._subCreado = true;
          nuevoSubagente(x, ev);
        }
      } else {
        const esSub = (ev.nombre === 'Task' || ev.nombre === 'Agent') && !ev.entrada?.__preparando;
        const m = agregar(x, { rol: 'herramienta', prov: x.proveedor, id: ev.id, nombre: ev.nombre, entrada: ev.entrada, resultado: null, inicio: Date.now(), _subCreado: esSub });
        turnoAlojado?.mensajes.add(m);
        if (esSub) nuevoSubagente(x, ev);
      }
      if (['Write', 'Edit', 'Bash', 'write_file', 'edit_file', 'run_command', 'apply_patch'].includes(ev.nombre)) x._tocoArchivos = true;
      if (['Write', 'Edit', 'MultiEdit', 'NotebookEdit', 'write_file', 'edit_file'].includes(ev.nombre)) {
        const rf = ev.entrada?.file_path || ev.entrada?.notebook_path || ev.entrada?.Path;
        if (rf && typeof rf === 'string') {
          x.archivosTocados ||= new Set();
          const antesN = x.archivosTocados.size;
          x.archivosTocados.add(rf);
          if (x.archivosTocados.size !== antesN) pintarCabeceraHilo(x);
        }
      }
      asegurarRelojVivo();
      break;
    }
    case 'herramienta_progreso': {
      const m = ev.id && x.mensajes.find((h) => h.rol === 'herramienta' && h.id === ev.id && h.resultado == null && (!turnoAlojado || turnoAlojado.mensajes.has(h)));
      if (!m) break;
      if (ev.bytes != null) {
        m.preparandoBytes = ev.bytes;
        if (ev.delta) m.vistaParcial = ev.delta;
      } else if (ev.delta) {
        m.salidaViva = ((m.salidaViva || '') + (m.salidaViva ? '\n' : '') + ev.delta).slice(-800);
      }
      if (m.el) {
        cancelAnimationFrame(m._raf);
        m._raf = requestAnimationFrame(() => {
          if (!m.el || m.resultado != null) return;
          if (pintarProgresoHerramienta(m)) abajo(x);
          if (m.entrada?.__preparando && m._grupo) actualizarCabeceraGrupo(m._grupo);
        });
      }
      break;
    }
    case 'resultado_herramienta': {
      if (!desdeReproduccion && !desdeInstantanea && typeof registrarResultadoHerramientaTelemetria === 'function') registrarResultadoHerramientaTelemetria(x, !!ev.error);
      if (!desdeInstantanea && typeof notificarResultadoContexto === 'function') notificarResultadoContexto(x, ev.texto, !!ev.error);
      const m = x.mensajes.find((m) => m.rol === 'herramienta' && m.id === ev.id && (!turnoAlojado || turnoAlojado.mensajes.has(m)));
      if (m) {
        cancelAnimationFrame(m._raf);
        m._raf = null;
        delete m.preparandoBytes;
        delete m.vistaParcial;
        delete m.salidaViva;
        Object.assign(m, { resultado: ev.texto, error: ev.error, detalle: ev.detalle, imagenes: ev.imagenes, imagenes_omitidas: ev.imagenes_omitidas });
        if (m.el) {
          const viejo = m.el, abierta = viejo.classList.contains('abierta');
          const n = nodo(x, m);
          n.classList.add('sin-anim-entrada');
          if (abierta) n.classList.add('abierta');
          viejo.replaceWith(n);
        }
        if (m._grupo) {
          if (!esHerramientaExploracion(m)) sacarDeGrupo(x, m);
          else actualizarCabeceraGrupo(m._grupo);
        }
        abajo(x);
      }
      terminarSubagente(x, ev);
      if (!turnoAlojado && !desdeInstantanea && typeof programarVolcadoIncremental === 'function') programarVolcadoIncremental(x);

      if (!desdeInstantanea && x.estado === 'trabajando' && !x.permisos.size && !x.mensajes.some((h) => h.rol === 'herramienta' && h.resultado == null)) {
        asegurarPensando(x);
      }
      break;
    }
    case 'permiso': {
      if (yaContestado(x, payload.gen, ev.request_id)) break;

      if (ev.autoaprobado) { anotarContestado(x, payload.gen, ev.request_id); break; }
      if (x.esSalaHost && typeof evaluarPermisoSandboxSalaHost === 'function' && evaluarPermisoSandboxSalaHost(x, ev)) {
        break;
      }
      const solicitud = { ...ev, genMotor: payload.gen };

      if (!(typeof DAEMON_UI !== 'undefined' && DAEMON_UI.activo) && permisoAutoaprobable(x, ev)) {
        invoke('hilo_permiso', { hilo: hiloIdDeMotor(x), requestId: ev.request_id, decision: { permitir: true, entrada: ev.entrada || {} } })
          .catch(() => pedirPermisoALaPersona(x, solicitud));
        break;
      }
      pedirPermisoALaPersona(x, solicitud);
      break;
    }
    case 'permiso_autoaprobado':
    case 'permiso_cancelado':
      cerrarPermisoDelMotor(x, payload.gen, ev.request_id, ev.tipo === 'permiso_autoaprobado' ? 'Aprobado automáticamente' : 'Cancelado');
      break;
    case 'reintento':
      if (!desdeReproduccion && x._telTurno) x._telTurno.reintentos += 1;
      agregar(x, { rol: 'sistema', texto: `La API no respondió; reintentando${ev.intento ? ` (intento ${ev.intento})` : ''}…` });
      break;
    case 'turno':
      mostrarCompactacion(x, null);
      cerrarTexto(x);
      if (x.controles > 0) {
        x.controles--;
        if (ev.texto) agregar(x, { rol: 'sistema', texto: ev.texto.replace(/\s+/g, ' ').slice(0, 160) });
        break;
      }

      for (const m of x.mensajes) if (m.rol === 'permiso' && !m.resuelto && m.daemonGen == null && x.permisos.has(m.requestId)) { m.resuelto = 'Cerrado al terminar el turno'; m.el?.classList.add('resuelto'); }
      soltarPermisosLocales(x);
      x.estado = 'activo';

      if (ev.ok && ev.texto && !x.textoEnTurno) agregar(x, { rol: 'asistente', prov: x.proveedor, modelo: modeloRespuestaSesion(x), texto: ev.texto });
      const respuestaFinal = x.textoTurno || ev.texto || '';
      const detenido = x.interrumpido && !x.adelantar;
      const turnoRelevo = payload.turno?.pregunta?.turnoId ?? x._telTurno?.turnoClave ?? null;

      if (typeof emitirTelemetriaFinTurno === 'function') {
        emitirTelemetriaFinTurno(x, ev, payload.turno?.pregunta?.turnoId || payload.turnoId || null);
      }

      if (!ev.ok && !x.interrumpido && !hayCambioPedido(x) && !colaEnDaemon() && typeof intentarActivarPausaPorCuota === 'function') {
        x.interrumpido = false; x.textoEnTurno = false; x.textoTurno = '';
        registrarConsumo(x, ev);

        const errorCuota = x.proveedor === 'claude' ? ev.error_cuota ?? ev.error : ev.error;
        intentarActivarPausaPorCuota(x, errorCuota || '', ev.error_estructurado || ev.errorEstructurado || null).then((enPausa) => {
          if (enPausa) {
            if (x.esSalaHost && typeof sincronizarStreamSalaHost === 'function') {
              sincronizarStreamSalaHost(x, { ocupado: false, tipoFinal: 'sistema', textoFinal: 'El subagente entró en pausa temporal por límite de cuota.' });
            }
            return;
          }
          agregar(x, { rol: 'sistema', efimero: true, mal: true, texto: ev.error || 'El turno terminó con error' });
          if (!estaMirandoHilo(x)) x.atencion = { tipo: 'error', ts: Date.now(), resumen: String(ev.error || 'El turno terminó con error').replace(/\s+/g, ' ').trim().slice(0, 110) };
          notificar(x, 'error', ev);
          responderConsulta(x, `(${ev.error || 'el turno falló'})`);
          if (typeof notificarFinTurnoRama === 'function') notificarFinTurnoRama(x, `(${ev.error || 'el turno falló'})`);
          if (x.esSalaHost && typeof sincronizarStreamSalaHost === 'function') {
            sincronizarStreamSalaHost(x, { ocupado: false, tipoFinal: 'sistema', textoFinal: ev.error || 'El turno se detuvo por límite de cuota.' });
          }
          if (x.cola?.some((m) => m.modo === 'local')) devolverCola(x);
          pintarEstado(x); pintarLateral(); pintarTiras();
        });
        break;
      }
      if (x.pausaCuota) { x.pausaCuota = null; if (typeof pintarBannerCuota === 'function') pintarBannerCuota(x); if (typeof persistirPausasCuota === 'function') persistirPausasCuota(); }
      if (!ev.ok) agregar(x, x.interrumpido ? { rol: 'sistema', efimero: true, texto: 'Detenido' } : { rol: 'sistema', efimero: true, mal: true, texto: ev.error || 'El turno terminó con error' });
      else { const p = pieTurno(ev, x); if (p) agregar(x, { rol: 'pie', texto: p.texto, desglose: p.desglose }); }
      if (!x.interrumpido && !x.efimero && !estaMirandoHilo(x)) {
        const resTxt = respuestaFinal.replace(/\s+/g, ' ').trim().slice(0, 110);
        x.atencion = ev.ok
          ? (esHiloInternoDeFlujo(x) ? null : { tipo: 'listo', ts: Date.now(), resumen: resTxt || 'Turno completado' })
          : { tipo: 'error', ts: Date.now(), resumen: String(ev.error || 'El turno terminó con error').replace(/\s+/g, ' ').trim().slice(0, 110) };
      }
      if (!x.interrumpido && !esHiloInternoDeFlujo(x)) notificar(x, ev.ok ? 'terminado' : 'error', ev);
      x.interrumpido = false; x.textoEnTurno = false;
      registrarConsumo(x, ev);
      if (typeof notificarDialogoContexto === 'function' && respuestaFinal) notificarDialogoContexto(x, respuestaFinal);
      if (typeof refrescarSaludContextoHilo === 'function') refrescarSaludContextoHilo(x);
      responderConsulta(x, ev.ok ? respuestaFinal : `(${ev.error || 'el turno falló'})`);
      if (typeof notificarFinTurnoRama === 'function') notificarFinTurnoRama(x, ev.ok ? respuestaFinal : `(${ev.error || 'el turno falló'})`);
      if (x.esSalaHost && typeof sincronizarStreamSalaHost === 'function') {
        sincronizarStreamSalaHost(x, {
          ocupado: false,
          tipoFinal: ev.ok ? 'asistente' : 'sistema',
          textoFinal: ev.ok ? respuestaFinal : (ev.error || 'El turno terminó con error'),
        });
      }
      x.textoTurno = '';
      if (typeof refrescarGitHilo === 'function') refrescarGitHilo(x);
      if (typeof refrescarDiffSiAbierto === 'function') refrescarDiffSiAbierto(x.cwd);
      if (x._tocoArchivos) {
        x._tocoArchivos = false;
        invoke('skills_sincronizar', { cwd: x.cwd || null }).then(() => { SK.lista = []; }).catch(() => {});
      }
      if (x.flujoPendiente) {
        x.flujoPendiente = false;
        x.cerradas.add(x.gen);
        invoke('hilo_cerrar', { hilo: hiloIdDeMotor(x), conservarTerminales: true }).catch(() => {});
        x.estado = 'inactivo';
        agregar(x, { rol: 'sistema', efimero: true, texto: `Conectado al flujo como «${x.flujo?.rol}»: desde tu siguiente mensaje puede consultar a los demás roles` });
      }
      const trasDiario = (!esHiloInternoDeFlujo(x) && typeof registrarConversacion === 'function')
        ? registrarConversacion(x, { forzar: x.proveedor === 'gemini' || !!x.conv || !!x._relevoPendiente || DAEMON_UI.entregaDurable === true, volcar: true })
        : respaldoDeRol(x) ? volcarDiario(x) : Promise.resolve();
      const specRelevo = x._relevoPendiente;
      if (specRelevo) delete x._relevoPendiente;
      const specCambioModelo = x._cambioModeloPendiente;
      if (specCambioModelo) delete x._cambioModeloPendiente;
      if (ev.relevoCuota && ev.relevoCuota === payload.turno?.pregunta?.turnoId && payload.alojado
          && !ev.ok && !detenido && !desdeInstantanea && !specRelevo && !specCambioModelo && autoFailoverActivo(x)) {
        const convId = payload.turno.pregunta.convId;
        trasDiario.then(() => relevoCuotaAlojado(x, ev.relevoCuota, payload.gen, convId))
          .catch(() => tostada('Revisa el guardado del turno antes de cambiar de proveedor.', 4400));
      }
      trasDiario.finally(async () => {
        if (specRelevo && ev.ok && respuestaFinal.trim()) {
          await finalizarRelevoLimpio(x, { ...specRelevo, turnoClave: turnoRelevo }, respuestaFinal.trim())
            .catch((e) => tostada(`No se pudo hacer el relevo limpio: ${e?.message || e}`, 5000));
        }
        if (specCambioModelo && typeof ejecutarCambioModeloDiferido === 'function') {
          await ejecutarCambioModeloDiferido(x, specCambioModelo);
        }
        if (!esHiloInternoDeFlujo(x)) recargarChats();
        x.adelantar = false;
        if (x.cola?.some((m) => m.modo === 'local')) {
          if (detenido || !ev.ok) devolverCola(x);
          else setTimeout(() => enviarDeCola(x), 80);
        }
      });

      if (x.estado === 'activo' && x.cola?.some((m) => m.modo === 'nativo')) x.estado = 'trabajando';
      break;
    case 'terminado': {
      mostrarCompactacion(x, null);
      if (payload.alojado && DAEMON_UI.motoresPorChatId.get(x.chatId)?.gen === payload.gen) DAEMON_UI.motoresPorChatId.delete(x.chatId);
      cerrarTexto(x, { descartarPensando: true });
      clearTimeout(x._tVolcadoVivo);
      if (!x.efimero && !esHiloInternoDeFlujo(x) && typeof volcarDiario === 'function' && x.conv) {
        volcarDiario(x, { incluirParciales: true });
      }
      soltarPermisosLocales(x); x.controles = 0;
      const estabaOcupado = ocupado(x);
      x.estado = 'inactivo';
      if (esProvAcp(x.proveedor)) {
        delete x._modeloAcp;
        x.modeloReal = '';
      }
      if ((estabaOcupado || ev.detalle) && !x.interrumpido && !hayCambioPedido(x) && !colaEnDaemon() && typeof intentarActivarPausaPorCuota === 'function' && (esErrorDeCuota(ev.detalle || '', x.proveedor) || (typeof eventoCrudoCuotaReciente === 'function' && eventoCrudoCuotaReciente(x.proveedor)))) {
        intentarActivarPausaPorCuota(x, ev.detalle || 'Límite de cuota alcanzado').then((enPausa) => {
          if (enPausa) {
            if (x.esSalaHost && estabaOcupado && typeof sincronizarStreamSalaHost === 'function') {
              sincronizarStreamSalaHost(x, { ocupado: false, tipoFinal: 'sistema', textoFinal: 'El subagente entró en pausa temporal por límite de cuota.' });
            }
            return;
          }
          if (x.cola?.length) devolverCola(x);
          relevarSiQuedoPendiente(x);
          responderConsulta(x, '(la sesión del chat consultado terminó por cuota sin reemplazo disponible)');
          if (typeof notificarFinTurnoRama === 'function') notificarFinTurnoRama(x, '(la sesión de la rama terminó por cuota)');
          if (x.esSalaHost && estabaOcupado && typeof sincronizarStreamSalaHost === 'function') {
            sincronizarStreamSalaHost(x, { ocupado: false, tipoFinal: 'sistema', textoFinal: 'La sesión se detuvo por límite de cuota.' });
          }
          pintarEstado(x); pintarLateral(); pintarTiras();
        });
        break;
      }
      if (estabaOcupado || ev.detalle) {
        if (!x.efimero && !estaMirandoHilo(x)) {
          x.atencion = {
            tipo: 'error',
            ts: Date.now(),
            resumen: String(ev.detalle || 'La sesión terminó inesperadamente').replace(/\s+/g, ' ').trim().slice(0, 110),
          };
        }
        agregar(x, { rol: 'sistema', mal: true, texto: 'La sesión terminó inesperadamente' + (ev.detalle ? `: ${ev.detalle.split('\n').slice(-3).join(' ')}` : '') + '. Escribe de nuevo para reanudarla.' });
        if (!esHiloInternoDeFlujo(x)) notificar(x, 'error', ev);
      }
      if (x.cola?.length) devolverCola(x);
      relevarSiQuedoPendiente(x);
      responderConsulta(x, '(la sesión del chat consultado terminó)');
      if (typeof notificarFinTurnoRama === 'function') notificarFinTurnoRama(x, '(la sesión de la rama terminó)');
      if (x.esSalaHost && estabaOcupado && typeof sincronizarStreamSalaHost === 'function') {
        sincronizarStreamSalaHost(x, { ocupado: false, tipoFinal: 'sistema', textoFinal: 'La sesión del subagente finalizó.' });
      }
      break;
    }
  }
  pintarEstado(x);
  if (['iniciado', 'turno', 'terminado', 'permiso', 'permiso_cancelado'].includes(ev.tipo)) { pintarLateral(); pintarTiras(); }
}
listen('hilo', recibirEventoDeHilo);

function cerrarBannerContexto(x) {
  const av = x?.ui?.aviso;
  if (!av || av.dataset.tipoAviso !== 'contexto') return;
  av.classList.add('oculto');
  av.innerHTML = '';
  delete av.dataset.tipoAviso;
}

function evaluarSugerenciaContexto(x) {
  if (!x?.ui?.aviso || !x.contexto?.ventana || x.pausaCuota || x.efimero || x.flujo) return;
  const pct = Math.min(100, Math.round((x.contexto.usados / x.contexto.ventana) * 100));
  if (pct < 82) {
    if (pct < 70) cerrarBannerContexto(x);
    return;
  }
  if (x._avisoCtxMostrado) return;
  x._avisoCtxMostrado = true;
  const av = x.ui.aviso;
  if (av.dataset.tipoAviso === 'cuota') return;
  const k = (n) => (n >= 1000 ? `${Math.round(n / 1000)}k` : String(n));
  av.dataset.tipoAviso = 'contexto';
  av.classList.remove('oculto');
  av.innerHTML = `<div class="cuota-pausa-banner ctx-sugerencia-banner">
    <span class="cp-ic">${IC.compactar}</span>
    <div class="cp-txt">
      <b>Ventana de contexto al ${pct}% (${k(x.contexto.usados)} / ${k(x.contexto.ventana)} tokens)</b>
      <small>Compacta la sesión nativa o solicita al LLM una síntesis para continuar en limpio sin degradar su precisión.</small>
    </div>
    <div class="cp-acc">
      <button type="button" class="boton primario" data-ctx-acc="relevo">${IC.relevo} Relevo limpio</button>
      ${!x.esRama ? `<button type="button" class="boton" data-ctx-acc="rama">${IC.rama} En rama</button>` : ''}
      <button type="button" class="boton" data-ctx-acc="compactar">Compactar</button>
      <button type="button" class="icono" data-ctx-acc="cerrar" title="Ocultar aviso">${IC.cerrar}</button>
    </div>
  </div>`;
  av.onclick = (ev) => {
    const acc = ev.target.closest('[data-ctx-acc]')?.dataset.ctxAcc;
    if (!acc) return;
    if (acc === 'cerrar') return cerrarBannerContexto(x);
    if (acc === 'compactar') { cerrarBannerContexto(x); return compactarContextoNativo(x); }
    if (acc === 'relevo') return relevoLimpioPorLlm(x, { modo: 'mismo' });
    if (acc === 'rama') return relevoLimpioPorLlm(x, { modo: 'rama' });
  };
}

async function compactarContextoNativo(x) {
  if (!x) return;
  cerrarPopoverSesion(x);
  cerrarBannerContexto(x);
  if (ocupado(x)) return tostada('Espera a que termine el turno actual antes de compactar');
  if (x.proveedor === 'gemini') {
    x.ui.texto.value = '/compact';
    return enviar(x);
  }
  if (x.estado === 'inactivo' && !(await arrancar(x))) return;
  await invoke('hilo_accion', { hilo: hiloIdDeMotor(x), accion: 'compactar' })
    .catch((er) => tostada(String(er)));
}

async function relevoLimpioPorLlm(x, { modo = 'mismo', proveedorDestino = null } = {}) {
  if (!x) return;
  if (typeof abrirModalRelevoHibrido === 'function') {
    return abrirModalRelevoHibrido(x, { modo, proveedorDestino });
  }
  cerrarPopoverSesion(x);
  cerrarBannerContexto(x);
  if (ocupado(x)) return tostada('Espera a que concluya el turno en curso para sintetizar el relevo');
  if (!x.mensajes.some((m) => !m.efimero && (m.rol === 'usuario' || m.rol === 'asistente'))) {
    return tostada('Aún no hay conversación para sintetizar');
  }
  x._relevoPendiente = {
    modo: modo === 'rama' && !x.esRama ? 'rama' : 'mismo',
    antesTokens: x.contexto?.usados || null,
  };
  const promptSintesis = '[Síntesis de relevo en limpio solicitada por la persona]\n'
    + 'Redacta un resumen de relevo técnico, ejecutivo y denso, en Markdown (máx. 320 palabras, sin saludos ni relleno) para continuar esta tarea en una sesión fresca con 0% de degradación:\n'
    + '1. **Objetivo activo y alcance**\n'
    + '2. **Decisiones cerradas e invariantes**\n'
    + '3. **Archivos modificados y estado de pruebas**\n'
    + '4. **Siguiente paso inmediato**';

  const borradorTexto = x.ui?.texto ? x.ui.texto.value : '';
  const borradorAdj = Array.isArray(x.adjuntos) ? [...x.adjuntos] : [];
  x.adjuntos = [];
  x.ui.texto.value = promptSintesis;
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
}

async function finalizarRelevoLimpio(x, spec, sintesis) {
  if (spec?.snapshotDeterminista && typeof ensamblarCapsulaHibrida === 'function' && typeof aplicarRotacionHibridaEnDestino === 'function') {
    const capsula = ensamblarCapsulaHibrida(x, spec.snapshotDeterminista, sintesis, spec.proveedorDestino || x.proveedor);
    return aplicarRotacionHibridaEnDestino(x, spec, capsula, `${spec.snapshotDeterminista.markdown || ''}\n### B. Síntesis Semántica Verificada\n${sintesis}`);
  }
  const notaHist = x.conv
    ? `El historial íntegro anterior sigue disponible bajo demanda con \`mcp__gestor__historial\` (id: \`${x.conv}\`).`
    : 'El historial visual permanece intacto arriba.';
  const traspasoFresco = `[Relevo limpio sintetizado por el agente anterior en este mismo repositorio]\n`
    + `${notaHist}\n`
    + `Toma como punto de partida exacto la siguiente síntesis verificada y continúa sin repetir trabajo ya completado:\n\n`
    + sintesis;

  if (spec.modo === 'rama' && !x.esRama && typeof crearRamaEnHilo === 'function') {
    const r = await crearRamaEnHilo(x, {
      nombre: 'Relevo limpio',
      modo: 'blanco',
      proveedor: x.proveedor,
      modelo: x.modelo,
      esfuerzo: x.esfuerzo,
      enfocar: true,
    });
    r.traspaso = traspasoFresco;
    const msgCompR = agregar(r, { rol: 'compactado', texto: 'Rama iniciada en limpio con síntesis del hilo principal' });
    agregar(r, { rol: 'asistente', prov: x.proveedor, modelo: modeloActivoId(x), texto: sintesis });
    if (typeof registrarCompactacionTelemetria === 'function') {
      registrarCompactacionTelemetria(x, r, {
        tipo: 'relevo_hibrido',
        tokensAntes: spec.antesTokens || 0,
        tokensDespues: Math.round((traspasoFresco.length || 0) / 4),
        latenciaMs: typeof latenciaSintesisRelevo === 'function' ? latenciaSintesisRelevo(spec) : null,
        turnoClave: spec.turnoClave ?? null,
        mensajeCompactado: msgCompR,
      }).catch(() => {});
    }
    if (r.conv && typeof volcarDiario === 'function') await volcarDiario(r, { todo: true }).catch(() => {});
    tostada('Relevo limpio listo en nueva rama · usa «Ascender» cuando quieras promoverla a principal', 4200);
    return;
  }

  await actualizarContextoResguardado(x, traspasoFresco, x.proveedor, async () => {
    if (x._origenRelevo && DAEMON_UI.relevosPorChat) {
      await rotarSesionDeContexto(x, x.proveedor);
      return;
    }
    x.cerradas.add(x.gen);
    await invoke('hilo_cerrar', { hilo: hiloIdDeMotor(x), conservarTerminales: true }).catch(() => {});
    x.estado = 'inactivo';
    x.sessionId = null;
    x.bifurcarDe = null;
    if (x.sesiones) delete x.sesiones[x.proveedor];
    if (x.conv && typeof CONV !== 'undefined' && CONV.datos?.convs?.[x.conv]?.sesiones) {
      delete CONV.datos.convs[x.conv].sesiones[x.proveedor];
      if (typeof guardarConversaciones === 'function') guardarConversaciones();
    }
    x.contexto = null;
    x._avisoCtxMostrado = false;
    cerrarBannerContexto(x);
    pintarCabeceraHilo(x);
    pintarEstado(x);
  });
  const etAntes = spec.antesTokens ? ` desde ${Math.round(spec.antesTokens / 1000)}k tokens` : '';
  const msgCompX = agregar(x, { rol: 'compactado', texto: `Sesión renovada en limpio${etAntes} · diario íntegro preservado` });
  if (typeof registrarCompactacionTelemetria === 'function') {
    registrarCompactacionTelemetria(x, x, {
      tipo: 'relevo_hibrido',
      tokensAntes: spec.antesTokens || 0,
      tokensDespues: Math.round((traspasoFresco.length || 0) / 4),
      latenciaMs: typeof latenciaSintesisRelevo === 'function' ? latenciaSintesisRelevo(spec) : null,
      turnoClave: spec.turnoClave ?? null,
      mensajeCompactado: msgCompX,
    }).catch(() => {});
  }
  tostada('Sesión renovada en limpio con síntesis del LLM', 3600);
}
listen('codex_cuota', ({ payload }) => {
  if (typeof CUOTA !== 'undefined' && typeof parsearCuotaCodex === 'function') {
    const q = parsearCuotaCodex({ rateLimits: payload?.rateLimits || payload });
    if (q) { CUOTA.codex = q; if (typeof pintarCuota === 'function') pintarCuota(); }
  }
});
listen('claude_cuota_evento', ({ payload }) => {
  const info = payload?.rate_limit_info;
  if (info?.status === 'rejected' && typeof anotarRechazoCuota === 'function') anotarRechazoCuota('claude', payload);
  if (info && (info.status === 'rejected' || info.utilization >= 0.85) && typeof actualizarCuota === 'function') {
    actualizarCuota(true);
  }
});

function cerrarPopoverSesion(x) {
  if (!x?.ui?.popSesion) return;
  x.ui.popSesion.classList.add('oculto');
  pintarEstado(x);
}

async function alternarPopoverSesion(x) {
  if (x?.esSalaHost || x?.esSalaInvitado) return;
  const pop = x?.ui?.popSesion;
  if (!pop) return;
  if (!pop.classList.contains('oculto')) return cerrarPopoverSesion(x);
  pop.classList.remove('oculto');
  pintarEstado(x);
  await pintarPopoverSesion(x);
}

async function pintarPopoverSesion(x) {
  const pop = x?.ui?.popSesion;
  if (!pop) return;
  const [agsDisco, mcpCodex] = await Promise.all([
    invoke('agentes_listar', { cwd: x.cwd }).catch(() => []),
    x.proveedor === 'codex' && PROV.codex.disponible
      ? invoke('codex_leer', { metodo: 'mcpServerStatus/list', params: {} }).catch(() => null)
      : Promise.resolve(null),
  ]);
  const dirs = x.addDirs || [];
  const permiteAgente = x.proveedor === 'claude' || x.proveedor === 'gemini';
  const permiteSandbox = x.proveedor === 'gemini';

  const mapaAg = new Map();
  for (const a of agsDisco || []) {
    if (a?.slug && (a.proveedor === x.proveedor || a.ambito === 'proyecto')) mapaAg.set(a.slug, a.nombre || a.slug);
  }
  if (x.proveedor === 'claude' && Array.isArray(E.claudeAgentes)) {
    for (const a of E.claudeAgentes) {
      const id = a?.name || a?.id;
      if (id && !mapaAg.has(id)) mapaAg.set(id, id);
    }
  }

  let mcpsVista = [];
  if (x.proveedor === 'claude' && Array.isArray(x.mcpEstado) && x.mcpEstado.length) {
    mcpsVista = x.mcpEstado.map((s) => {
      const raw = String(s.estado || s.status || '').toLowerCase();
      const est = raw === 'connected' ? 'ok' : (raw === 'failed' || raw === 'error' ? 'err' : '');
      return { nombre: s.nombre || s.name || 'mcp', estado: est, error: s.error || '' };
    });
  } else if (x.proveedor === 'codex' && Array.isArray(mcpCodex?.data)) {
    mcpsVista = mcpCodex.data.map((s) => {
      const err = s.error || (s.authStatus === 'required' ? 'Requiere autenticación OAuth' : '');
      const ok = !err && (s.authStatus === 'unsupported' || s.authStatus === 'authenticated' || s.tools);
      return { nombre: s.name || 'mcp', estado: err ? 'err' : (ok ? 'ok' : ''), error: err };
    });
  } else {
    const cfg = Object.keys(typeof mcpsParaChats === 'function' ? (mcpsParaChats(x) || {}) : {});
    if (pref('gestorEnChats', true)) cfg.unshift('gestor');
    mcpsVista = cfg.map((n) => ({ nombre: n, estado: x.estado !== 'inactivo' ? 'ok' : '', error: '' }));
  }
  const mcpsFallidos = mcpsVista.filter((s) => s.estado === 'err');

  const viva = x.estado !== 'inactivo';
  const notaReinicio = viva && x.proveedor !== 'codex'
    ? '<small class="ayuda">En sesiones activas, carpetas adicionales y agente aplican al reconectar el proceso del hilo.</small>'
    : '';

  pop.innerHTML = `<div class="ps-cab"><span>Sesión · ${esc(nombreProv(x))}</span><button class="icono" data-ps="cerrar" title="Cerrar">${IC.cerrar}</button></div>
    <div class="ps-sec">
      <label>Carpetas adicionales en contexto (${dirs.length})</label>
      <div class="ps-chips">
        ${dirs.map((d, i) => `<span class="ps-dir" title="${esc(d)}">${esc(corta(d))}<button type="button" data-ps-quitar-dir="${i}" aria-label="Quitar carpeta ${esc(corta(d))}" title="Quitar">×</button></span>`).join('')}
        <button class="boton" data-ps="agregar-dir">+ Agregar carpeta…</button>
      </div>
    </div>
    ${permiteAgente ? `<div class="ps-sec">
      <label>Agente especializado (--agent)</label>
      <select class="campo" data-ps-agente="1">
        <option value="">Agente principal predeterminado</option>
        ${[...mapaAg.entries()].map(([id, nom]) => `<option value="${esc(id)}" ${x.agente === id ? 'selected' : ''}>${esc(nom)}</option>`).join('')}
      </select>
    </div>` : ''}
    ${permiteSandbox ? `<div class="ps-fila">
      <div><b>Sandbox de terminal</b><br><small class="ayuda">Aísla comandos de shell en Seatbelt de macOS (--sandbox)</small></div>
      <button class="interruptor-ui${x.sandbox ? ' on' : ''}" data-ps="sandbox"></button>
    </div>` : ''}
    ${mcpsVista.length ? `<div class="ps-sec">
      <div class="ps-sec-top">
        <label>Servidores MCP en este hilo (${mcpsVista.filter((s) => s.estado === 'ok').length}/${mcpsVista.length})</label>
        <button type="button" class="ps-link-btn" data-ps="reconectar" title="Recicla el subproceso del hilo preservando su sesión y vuelve a conectar los servidores MCP">${IC.recargar} Reconectar sesión</button>
      </div>
      <div class="ps-chips">${mcpsVista.map((s) => `<span class="ps-mcp ${s.estado}" title="${esc(s.error ? `${s.nombre}: ${s.error}` : s.nombre)}"><span class="luz"></span>${esc(s.nombre)}</span>`).join('')}</div>
      ${mcpsFallidos.length ? `<div class="ps-mcp-errores">${mcpsFallidos.map((s) => `<div class="ps-mcp-err-item">${IC.alerta}<span><b>${esc(s.nombre)}:</b> ${esc(s.error || 'Falló la conexión MCP al iniciar el proceso')}</span></div>`).join('')}</div>` : ''}
    </div>` : ''}
    ${notaReinicio}
    <div class="ps-acciones">
      ${viva && x.proveedor !== 'codex' && (dirs.length || x.agente || x.sandbox) ? `<button class="boton" data-ps="reconectar">${IC.recargar} Aplicar reconectando</button>` : ''}
      ${(viva || x.sessionId) ? `<button class="boton" data-ps="compactar">${IC.compactar} Compactar</button>` : ''}
      ${x.mensajes.some((m) => !m.efimero && (m.rol === 'usuario' || m.rol === 'asistente')) ? `<button class="boton" data-ps="relevo">${IC.relevo} Relevo limpio</button>` : ''}
      ${(viva || x.sessionId) && x.proveedor !== 'gemini' ? '<button class="boton" data-ps="revisar">Revisar (/review)</button>' : ''}
      ${viva && x.proveedor === 'codex' && x.mensajes.some((m) => m.rol === 'usuario') ? '<button class="boton" data-ps="revertir">Revertir turno</button>' : ''}
    </div>`;

  pop.querySelector('[data-ps-agente]')?.addEventListener('change', (ev) => {
    x.agente = ev.target.value || null;
    pintarEstado(x);
    pintarPopoverSesion(x);
  });
  pop.onclick = async (ev) => {
    const qd = ev.target.closest('[data-ps-quitar-dir]');
    if (qd) {
      x.addDirs.splice(+qd.dataset.psQuitarDir, 1);
      pintarEstado(x);
      return pintarPopoverSesion(x);
    }
    const a = ev.target.closest('[data-ps]')?.dataset.ps;
    if (!a) return;
    if (a === 'cerrar') return cerrarPopoverSesion(x);
    if (a === 'agregar-dir') {
      const r = await llamar('elegir_carpeta');
      if (r && r !== x.cwd && !(x.addDirs ||= []).includes(r)) x.addDirs.push(r);
      pintarEstado(x);
      return pintarPopoverSesion(x);
    }
    if (a === 'sandbox') {
      x.sandbox = !x.sandbox;
      pintarEstado(x);
      return pintarPopoverSesion(x);
    }
    if (a === 'reconectar' || a === 'recargar') {
      if (ocupado(x)) return tostada('Detén o espera a que concluya el turno activo antes de reconectar');
      const btnRec = ev.target.closest('[data-ps]');
      if (btnRec) btnRec.disabled = true;
      x.cerradas.add(x.gen);
      await invoke('hilo_cerrar', { hilo: hiloIdDeMotor(x), conservarTerminales: true }).catch(() => {});
      if (x.proveedor === 'codex' && mcpsFallidos.length) {
        await invoke('codex_reiniciar').catch(() => {});
      }
      x.estado = 'inactivo';
      x.mcpEstado = [];
      const ok = await arrancar(x);
      pintarEstado(x);
      await pintarPopoverSesion(x);
      tostada(ok ? 'Sesión y servidores MCP reconectados en caliente' : 'No fue posible reconectar la sesión', 3000);
      return;
    }
    if (a === 'compactar') {
      return compactarContextoNativo(x);
    }
    if (a === 'relevo') {
      return relevoLimpioPorLlm(x, { modo: 'mismo' });
    }
    if (a === 'revisar') {
      cerrarPopoverSesion(x);
      if (x.estado === 'inactivo' && !(await arrancar(x))) return;
      x.estado = 'trabajando'; asegurarPensando(x); pintarEstado(x);
      await invoke('hilo_accion', { hilo: hiloIdDeMotor(x), accion: 'revisar' }).catch((er) => { quitarPensando(x); x.estado = 'activo'; pintarEstado(x); tostada(String(er)); });
      return;
    }
    if (a === 'revertir') {
      cerrarPopoverSesion(x);
      const r = await dialogo({ titulo: '¿Revertir el último turno en Codex?', texto: 'Deshace el último turno de la conversación en la sesión nativa de Codex.', botones: [{ texto: 'Cancelar', valor: null }, { texto: 'Revertir turno', valor: 1, clase: 'peligro' }] });
      if (!r.boton) return;
      await invoke('hilo_accion', { hilo: hiloIdDeMotor(x), accion: 'revertir', turnos: 1 })
        .then(() => { agregar(x, { rol: 'sistema', efimero: true, texto: 'Último turno revertido en Codex.' }); })
        .catch((er) => tostada(String(er)));
    }
  };
}

document.addEventListener('mousedown', (e) => {
  if (e.target.closest?.('.popover-sesion, .b-sesion')) return;
  for (const x of E.hilos.values()) {
    if (x.ui?.popSesion && !x.ui.popSesion.classList.contains('oculto')) cerrarPopoverSesion(x);
  }
}, true);
