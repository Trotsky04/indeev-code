/* Recorrido de primera apertura y configuración inicial. */

const NIVELES_CONTROL_DELEGADO = [
  {
    id: 'supervisado',
    nombre: 'Supervisado',
    desc: 'Confirma antes de editar archivos o ejecutar comandos de terminal.',
    modo: 'default',
    sandbox: true,
    nonWorkspace: false,
    tag: 'Estricto',
  },
  {
    id: 'edicion',
    nombre: 'Edición directa',
    desc: 'Edita código con fluidez en el repositorio; consulta antes de usar terminal.',
    modo: 'acceptEdits',
    sandbox: false,
    nonWorkspace: false,
    tag: 'Equilibrado',
  },
  {
    id: 'autonomo_proyecto',
    nombre: 'Autónomo en proyecto',
    desc: 'Lectura, edición, pruebas y Git libres dentro de tu repositorio activo.',
    modo: 'auto',
    sandbox: false,
    nonWorkspace: false,
    tag: 'Recomendado',
  },
  {
    id: 'autonomo_total',
    nombre: 'Autónomo total',
    desc: 'Autoridad completa sobre herramientas locales y flujos multiproyecto.',
    modo: 'bypassPermissions',
    sandbox: false,
    nonWorkspace: true,
    tag: 'Sin pausas',
  },
];

async function aplicarNivelControlDelegado(idNivel) {
  const nv = NIVELES_CONTROL_DELEGADO.find((x) => x.id === idNivel) || NIVELES_CONTROL_DELEGADO[2];
  fijarPref('nivelControlDelegado', nv.id);
  fijarModoGlobal(nv.modo);
  fijarPref('sandboxDefecto', nv.sandbox);
  fijarPref('ocultarTemporales', true);
  if (nv.id === 'autonomo_total') fijarPref('autoFailoverCuota', true);

  const lista = flujos() || [];
  let hayNodos = false;
  for (const f of lista) {
    if (nv.id === 'supervisado' && f.sinPreguntar !== undefined) {
      delete f.sinPreguntar;
      hayNodos = true;
    }
    for (const n of f.nodos || []) {
      if (typeof esNodoDeterminista === 'function' && esNodoDeterminista(n)) continue;

      const sinTecho = n._techoBypass === false && nv.id !== 'autonomo_total';
      if (nv.id === 'autonomo_total') delete n._techoBypass;
      if (f.sinPreguntar === true && nv.id !== 'supervisado' && n.modo !== 'plan' && !sinTecho) {
        n.modo = MODO_SIN_PREGUNTAR;
      } else {
        n.modo = nv.modo;
      }
      hayNodos = true;
    }
  }
  if (hayNodos) fijarPref('flujos', lista);

  for (const x of E.hilos.values()) {
    if (x.esSalaHost || x.esSalaInvitado || x._forzarSinBypassHttp || x.consultaActiva?.forzarModoPlan) continue;
    const fHilo = x.flujo?.flujo && typeof flujoDe === 'function' ? flujoDe(x.flujo.flujo) : null;
    const sinTechoHilo = nv.id !== 'autonomo_total' && nodoSinTechoBypass(fHilo, x.flujo?.rol);
    const modoDest = (fHilo?.sinPreguntar === true && nv.id !== 'supervisado' && x.modo !== 'plan' && !sinTechoHilo) ? MODO_SIN_PREGUNTAR : nv.modo;
    x.modo = modoDest;
    fijarTechoEnNucleo(x);
    x.sandbox = nv.sandbox;
    if (x.ui?.modo) x.ui.modo.value = modoDest;
    if (x.estado !== 'inactivo') Promise.resolve(aplicarConfigEnVivo(x, { modo: modoDest })).catch(() => {});
    pintarEstado(x);
  }

  if (E.cuentaGemini?.harness === 'antigravity') {
    await invoke('agy_ajustes_guardar', {
      campos: {
        enableTerminalSandbox: nv.sandbox,
        allowNonWorkspaceAccess: nv.nonWorkspace,
      },
    }).catch(() => {});
  }
  return nv;
}

function estadoListoProveedor(k) {
  const e = E.proveedores || {};
  if (k === 'claude') {
    if (!e.claude?.instalado) return { estado: 'instalar', etiqueta: 'No instalado', cmd: 'npm i -g @anthropic-ai/claude-code' };
    if (!pref('provClaude', true)) return { estado: 'apagado', etiqueta: 'Sin vincular', sub: e.claude.version?.split('\n')[0] || 'CLI detectada' };
    return { estado: 'listo', etiqueta: 'Vinculado', sub: e.claude.version?.split('\n')[0] || 'CLI activa' };
  }
  if (k === 'codex') {
    if (!e.codex?.instalado) return { estado: 'instalar', etiqueta: 'No instalado', cmd: 'npm i -g @openai/codex' };
    if (!pref('provCodex', true)) return { estado: 'apagado', etiqueta: 'Sin vincular', sub: e.codex.version?.split('\n')[0] || 'CLI detectada' };
    return { estado: 'listo', etiqueta: 'Vinculado', sub: e.codex.version?.split('\n')[0] || 'CLI activa' };
  }
  if (k === 'gemini') {
    const c = E.cuentaGemini || {};
    const inst = c.harness === 'antigravity' || !!e.gemini?.instalado;
    if (!inst) return { estado: 'instalar', etiqueta: 'No instalado', cmd: 'npm i -g @google/gemini-cli' };
    if (!c.tipo) return { estado: 'entrar', etiqueta: 'Requiere acceso', sub: c.harness === 'antigravity' ? 'Antigravity detectado' : 'Gemini CLI detectado' };
    if (!pref('provGemini', true)) return { estado: 'apagado', etiqueta: 'Sin vincular', sub: c.correo || c.plan || 'Sesión local disponible' };
    return { estado: 'listo', etiqueta: 'Vinculado', sub: `${c.harness === 'antigravity' ? 'Antigravity' : 'Gemini'}${c.plan ? ` · ${c.plan}` : ''}` };
  }
  return { estado: 'instalar', etiqueta: 'No disponible' };
}

async function organizarEspacioConPrimerAgente(inventario, onDetalle) {
  const disp = typeof provDisponibles === 'function' ? provDisponibles() : [];
  const proyectosInv = Array.isArray(inventario?.proyectos) ? inventario.proyectos : [];

  const fallbackOrganizacion = () => {
    const top = proyectosInv.slice(0, 3).map((p) => p.ruta);
    const carpPrincipal = pref('carpetaInicio', '') || top[0] || `${E.home}/Documents`;
    return {
      carpetaPrincipal: carpPrincipal,
      favoritos: top,
      resumen: proyectosInv.length
        ? `${proyectosInv.length} repositorios indexados y ${top.length} proyectos fijados en Favoritos.`
        : 'Espacio inicial estructurado y limpio.',
      via: disp[0] ? (PROV[disp[0]]?.nombre || disp[0]) : 'Motor local',
    };
  };

  if (!disp.length || !proyectosInv.length) return fallbackOrganizacion();

  const primero = pref('primerAgenteVinculado', '');
  const mejor = (primero && disp.includes(primero))
    ? { prov: primero }
    : ((typeof elegirMejorProveedorPorCuota === 'function' && elegirMejorProveedorPorCuota(new Set())) || { prov: disp[0] });
  const prov = mejor.prov || disp[0];
  const nomProv = PROV[prov]?.nombre || prov;
  onDetalle?.(`${nomProv} analizando ${proyectosInv.length} repositorios para seleccionar tus proyectos clave…`);

  const x = crearHilo(E.home, null, prov);
  x.efimero = true;
  x.ocultoInterno = true;
  x.esNodoFlujo = true;
  x.ui?.raiz?.classList.add('oculto');
  x.titulo = '[Organizador automático de indeev-code]';
  x.modo = 'bypassPermissions';
  x.sandbox = false;
  if (typeof modeloEquivalenteParaGama === 'function') {
    const eq = modeloEquivalenteParaGama(prov, 'media');
    if (eq?.modelo) x.modelo = eq.modelo;
    if (eq?.esfuerzo) x.esfuerzo = eq.esfuerzo;
  }

  const limpiarHiloEfimero = async () => {
    const sid = x.sessionId;
    const arch = x.archivo;
    x.cerradas.add(x.gen);
    if (x.estado !== 'inactivo') await invoke('hilo_cerrar', { hilo: hiloIdDeMotor(x), conservarTerminales: false }).catch(() => {});
    if (typeof cerrarTerminalesDeHilo === 'function') await cerrarTerminalesDeHilo(hiloIdDeMotor(x));
    desmontarHiloCerrado(x);
    if (sid && typeof registrarSesionFlujoOculta === 'function') registrarSesionFlujoOculta(sid);
    if (arch || sid) invoke('a_papelera', { archivo: arch || `id:${sid}`, id: sid || '', proveedor: prov }).catch(() => {});
  };

  try {
    const gen = await invoke('hilo_iniciar', {
      hilo: hiloIdDeMotor(x),
      chatId: x.chatId,
      cwd: E.home,
      reanudar: null,
      bifurcar: false,
      modelo: x.modelo || null,
      modo: 'bypassPermissions',
      esfuerzo: x.esfuerzo || null,
      rapido: true,
      proveedor: prov,
      flujo: null,
      credencial: prov === 'claude' && pref('perfilClaude', 'suscripcion') === 'api' ? 'api:anthropic' : null,
      mcps: null,
      gestor: false,
      convId: null,
      proveedoresActivos: [nomProv],
      integracionesActivas: [],
      githubActivo: false,
      gitlabActivo: false,
      addDirs: null,
      agente: null,
      sandbox: false,
      rama: null,
    });
    x.gen = gen;
    x.estado = 'trabajando';

    const invCompacto = proyectosInv.slice(0, 25).map((p) => ({
      nombre: p.nombre,
      ruta: p.ruta,
      chats: p.conversaciones,
      stack: p.stack,
      fuentes: p.fuentes,
    }));

    const promptClaro = [
      'INSTRUCCIÓN DE SISTEMA AUTÓNOMA (SIN HERRAMIENTAS NI CONFIRMACIONES):',
      'Eres el organizador interno silencioso del arranque de indeev-code.',
      'REGLAS OBLIGATORIAS:',
      '1. PROHIBIDO invocar cualquier herramienta (NO uses Bash, Read, Glob, Grep, run_command, read_file, write_file, MCP ni subagentes).',
      '2. PROHIBIDO formular preguntas, pedir aclaraciones o solicitar permisos.',
      '3. Usa exclusivamente el JSON de inventario adjunto.',
      '4. Responde ÚNICAMENTE con un objeto JSON puro (sin bloques ``` ni texto adicional) con esta forma exacta:',
      '{"favoritos":["/ruta/absoluta/1","/ruta/absoluta/2","/ruta/absoluta/3"],"carpetaPrincipal":"/ruta/proyecto/principal","resumen":"Síntesis sobria de 12 palabras máximo en español"}',
      '- Elige en "favoritos" de 2 a 4 rutas exactas del inventario con mayor actividad e importancia técnica.',
      '- Elige en "carpetaPrincipal" la ruta exacta del proyecto favorito #1.',
      '',
      'INVENTARIO:',
      JSON.stringify(invCompacto),
    ].join('\n');

    const respuestaTexto = await new Promise((resolver) => {
      const timer = setTimeout(() => resolver(''), 20_000);
      alTerminarTurnoDe(x, (txt) => {
        clearTimeout(timer);
        resolver(txt || '');
      });
      invoke('hilo_enviar', {
        hilo: hiloIdDeMotor(x),
        texto: promptClaro,
        imagenes: [],
        modelo: x.modelo || null,
        esfuerzo: x.esfuerzo || null,
        modo: 'bypassPermissions',
        velocidad: null,
        addDirs: null,
      }).catch(() => {
        clearTimeout(timer);
        resolver('');
      });
    });

    await limpiarHiloEfimero();

    const matchJson = String(respuestaTexto || '').match(/\{[\s\S]*\}/);
    if (matchJson) {
      const parsed = JSON.parse(matchJson[0]);
      const rutasValidas = new Set(proyectosInv.map((p) => p.ruta));
      const favs = Array.isArray(parsed.favoritos)
        ? parsed.favoritos.filter((r) => typeof r === 'string' && rutasValidas.has(r)).slice(0, 4)
        : [];
      const listaFavs = favs.length ? favs : fallbackOrganizacion().favoritos;
      return {
        favoritos: listaFavs,
        carpetaPrincipal: listaFavs[0] || fallbackOrganizacion().carpetaPrincipal,
        resumen: typeof parsed.resumen === 'string' && parsed.resumen.trim()
          ? parsed.resumen.trim().slice(0, 180)
          : fallbackOrganizacion().resumen,
        via: nomProv,
      };
    }
  } catch (_) {
    await limpiarHiloEfimero();
  }
  return fallbackOrganizacion();
}

function sonarAcordeApertura() {
  try {
    if (typeof navigator !== 'undefined' && navigator.userActivation && !navigator.userActivation.hasBeenActive) {
      return;
    }
    const Ctx = window.AudioContext || window.webkitAudioContext;
    if (!Ctx) return;
    const ctx = new Ctx();
    if (ctx.state === 'suspended') {
      ctx.close().catch(() => {});
      return;
    }
    const t0 = ctx.currentTime;
    const lp = ctx.createBiquadFilter();
    lp.type = 'lowpass';
    lp.frequency.setValueAtTime(820, t0);
    lp.frequency.exponentialRampToValueAtTime(320, t0 + 2.8);

    const master = ctx.createGain();
    master.gain.setValueAtTime(0.0001, t0);
    master.gain.exponentialRampToValueAtTime(0.026, t0 + 0.28);
    master.gain.exponentialRampToValueAtTime(0.0001, t0 + 2.9);
    lp.connect(master);
    master.connect(ctx.destination);

    [[110.0, 0.0, 'sine', 0.42], [164.81, 0.07, 'triangle', 0.26], [246.94, 0.14, 'sine', 0.22], [277.18, 0.22, 'sine', 0.16]].forEach(([f, d, tipo, amp]) => {
      const osc = ctx.createOscillator();
      const g = ctx.createGain();
      osc.type = tipo;
      osc.frequency.setValueAtTime(f, t0 + d);
      g.gain.setValueAtTime(0.0001, t0 + d);
      g.gain.exponentialRampToValueAtTime(amp, t0 + d + 0.2);
      g.gain.exponentialRampToValueAtTime(0.0001, t0 + 2.85);
      osc.connect(g);
      g.connect(lp);
      osc.start(t0 + d);
      osc.stop(t0 + 2.95);
    });
    setTimeout(() => ctx.close().catch(() => {}), 3100);
  } catch (_) {}
}

function montarParticulasAntigravedad(canvas, modoRef) {
  if (!canvas) return () => {};
  const ctx = canvas.getContext('2d');
  if (!ctx) return () => {};
  const reduceMotion = window.matchMedia?.('(prefers-reduced-motion: reduce)')?.matches;
  let raf = 0;
  let activo = true;
  let w = 0, h = 0, dpr = 1;
  let tAcum = 0;
  let tPrev = performance.now();

  let seed = 0x5f3759df;
  const rnd = () => {
    seed ^= seed << 13; seed ^= seed >>> 17; seed ^= seed << 5;
    return ((seed >>> 0) % 10000) / 10000;
  };

  const N = 54;
  const particulas = Array.from({ length: N }, (_, i) => {
    const plano = i < 9 ? 2 : (i < 31 ? 1 : 0);
    return {
      x: rnd() * 0.58,
      y: rnd(),
      z: plano,
      r: plano === 2 ? (3.0 + rnd() * 4.2) : plano === 1 ? (1.0 + rnd() * 1.45) : (0.5 + rnd() * 0.7),
      vy: plano === 2 ? (10 + rnd() * 8) : plano === 1 ? (16 + rnd() * 14) : (7 + rnd() * 9),
      ampX: plano === 2 ? (14 + rnd() * 18) : (7 + rnd() * 13),
      freq: 0.22 + rnd() * 0.5,
      fase: rnd() * Math.PI * 2,
      tono: rnd(),
    };
  });

  const redimensionar = () => {
    dpr = Math.min(window.devicePixelRatio || 1, 2);
    w = canvas.clientWidth || window.innerWidth;
    h = canvas.clientHeight || window.innerHeight;
    canvas.width = Math.round(w * dpr);
    canvas.height = Math.round(h * dpr);
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  };
  redimensionar();
  window.addEventListener('resize', redimensionar);

  const leerAcentoRgb = () => {
    const raw = getComputedStyle(document.documentElement).getPropertyValue('--acento').trim() || '#7aa2f7';
    if (raw.startsWith('#') && (raw.length === 7 || raw.length === 4)) {
      const hex = raw.length === 4 ? `#${raw[1]}${raw[1]}${raw[2]}${raw[2]}${raw[3]}${raw[3]}` : raw;
      return [parseInt(hex.slice(1, 3), 16), parseInt(hex.slice(3, 5), 16), parseInt(hex.slice(5, 7), 16)];
    }
    return [122, 162, 247];
  };

  const tick = (ahora) => {
    if (!activo) return;
    const dt = Math.min(0.05, Math.max(0, (ahora - tPrev) / 1000));
    tPrev = ahora;
    if (!reduceMotion) tAcum += dt;

    ctx.clearRect(0, 0, w, h);
    const [ar, ag, ab] = leerAcentoRgb();
    const esObertura = modoRef.fase === 'obertura';
    const multVel = modoRef.fase === 'ensamblaje' ? 1.35 : 1.0;

    const neb = ctx.createRadialGradient(w * (esObertura ? 0.5 : 0.20), h * (esObertura ? 0.55 : 0.86), 0, w * (esObertura ? 0.5 : 0.22), h * 0.82, Math.max(w, h) * 0.48);
    neb.addColorStop(0, `rgba(${ar}, ${ag}, ${ab}, ${esObertura ? '0.095' : '0.042'})`);
    neb.addColorStop(0.55, `rgba(${Math.max(0, ar - 30)}, ${Math.min(255, ag + 18)}, ${ab}, 0.012)`);
    neb.addColorStop(1, 'rgba(0, 0, 0, 0)');
    ctx.fillStyle = neb;
    ctx.fillRect(0, 0, w, h);

    for (let i = 0; i < N; i++) {
      const p = particulas[i];
      if (!reduceMotion && h > 0) {
        p.y -= (p.vy * multVel * dt) / h;
        if (p.y < -0.06) {
          p.y = 1.06;
          p.x = (esObertura ? 0.15 + rnd() * 0.70 : rnd() * 0.54);
        }
      }
      const xBase = (esObertura ? (0.18 + p.x * 1.05) : p.x) * w;
      const derivaX = Math.sin(tAcum * p.freq + p.fase) * p.ampX + Math.cos(tAcum * p.freq * 0.6 + p.fase) * (p.ampX * 0.4);
      const px = xBase + derivaX;
      const py = p.y * h;

      const envY = Math.sin(Math.max(0, Math.min(1, p.y)) * Math.PI);
      const resp = 0.72 + 0.28 * Math.sin(tAcum * (0.9 + p.freq) + p.fase);
      const cr = p.tono > 0.65 ? 230 : ar;
      const cg = p.tono > 0.65 ? 238 : ag;
      const cb = p.tono > 0.65 ? 255 : ab;

      if (p.z === 2) {
        const alpha = (esObertura ? 0.065 : 0.036) * envY * resp;
        if (alpha <= 0.002) continue;
        const g = ctx.createRadialGradient(px, py, 0, px, py, p.r * 3.2);
        g.addColorStop(0, `rgba(${cr}, ${cg}, ${cb}, ${alpha.toFixed(3)})`);
        g.addColorStop(0.45, `rgba(${cr}, ${cg}, ${cb}, ${(alpha * 0.32).toFixed(3)})`);
        g.addColorStop(1, 'rgba(0, 0, 0, 0)');
        ctx.fillStyle = g;
        ctx.beginPath();
        ctx.arc(px, py, p.r * 3.2, 0, Math.PI * 2);
        ctx.fill();
      } else {
        const baseAlpha = p.z === 1 ? (esObertura ? 0.26 : 0.155) : (esObertura ? 0.14 : 0.082);
        const alpha = baseAlpha * envY * resp;
        if (alpha <= 0.003) continue;
        if (p.z === 1) {
          const halo = ctx.createRadialGradient(px, py, 0, px, py, p.r * 3.1);
          halo.addColorStop(0, `rgba(${cr}, ${cg}, ${cb}, ${(alpha * 0.34).toFixed(3)})`);
          halo.addColorStop(1, 'rgba(0, 0, 0, 0)');
          ctx.fillStyle = halo;
          ctx.beginPath();
          ctx.arc(px, py, p.r * 3.1, 0, Math.PI * 2);
          ctx.fill();
        }
        ctx.fillStyle = `rgba(${cr}, ${cg}, ${cb}, ${alpha.toFixed(3)})`;
        ctx.beginPath();
        ctx.arc(px, py, p.r, 0, Math.PI * 2);
        ctx.fill();
      }
    }

    if (!reduceMotion) raf = requestAnimationFrame(tick);
  };

  raf = requestAnimationFrame(tick);
  return () => {
    activo = false;
    if (raf) cancelAnimationFrame(raf);
    window.removeEventListener('resize', redimensionar);
  };
}

function estiloCamaraFocal({ fx = 500, fy = 320, modo = 'zoom-in', s0 = 0.82, s1 = 1.24, ry0 = -8, ry1 = -3.5, rx0 = 3, rx1 = 1 }) {
  const dx = 500 - fx;
  const dy = 320 - fy;
  let tx0, ty0, tx1, ty1;
  if (modo === 'zoom-out') {
    tx0 = dx;
    ty0 = dy;
    tx1 = dx * (1 - s1);
    ty1 = dy * (1 - s1);
  } else if (modo === 'pan') {
    tx0 = dx * 0.35;
    ty0 = dy * 0.35;
    tx1 = dx;
    ty1 = dy;
  } else {
    tx0 = dx * (1 - s0);
    ty0 = dy * (1 - s0);
    tx1 = dx;
    ty1 = dy;
  }
  return [
    `--fx:${fx}px`,
    `--fy:${fy}px`,
    `--tx0:${tx0.toFixed(1)}px`,
    `--ty0:${ty0.toFixed(1)}px`,
    `--tx1:${tx1.toFixed(1)}px`,
    `--ty1:${ty1.toFixed(1)}px`,
    `--s0:${s0}`,
    `--s1:${s1}`,
    `--ry0:${ry0}deg`,
    `--ry1:${ry1}deg`,
    `--rx0:${rx0}deg`,
    `--rx1:${rx1}deg`,
  ].join(';');
}

function crearTomasCinematograficas() {
  const icCl = typeof badgeProv === 'function' ? badgeProv('claude', 'mini') : '';
  const icCx = typeof badgeProv === 'function' ? badgeProv('codex', 'mini') : '';
  const icAg = typeof badgeProv === 'function' ? badgeProv('gemini', 'mini') : '';

  return [
    {
      id: 'arbol-carpetas',
      camStyle: estiloCamaraFocal({ fx: 160, fy: 255, modo: 'zoom-in', s0: 0.82, s1: 1.28, ry0: -8, ry1: -3, rx0: 2.5, rx1: 1 }),
      leyenda: 'Estructura unificada · Favoritos, chats, ramas y flujos conviviendo en el mismo árbol',
      html: `
        <div class="cine-ui">
          <aside class="cui-lat foco-lat">
            <div class="cui-sem"><i></i><i></i><i></i></div>
            <div class="cui-busq">${IC.buscar} Buscar chats y proyectos <kbd>⌘K</kbd></div>
            <div class="cui-nuevo"><span>+ Nuevo chat</span>${icCl}<em>${IC.chevAbajo}</em></div>

            <div class="cui-sec">Favoritos</div>
            <div class="cui-proy open"><span class="cui-chev">${IC.chevAbajo}</span><span class="cui-dot" style="background:#38bdf8"></span><b>tienda</b><span class="cui-star">${IC.estrellaLlena}</span><span class="cui-cnt">6</span></div>
            <div class="cui-grupo" style="--g:#38bdf8">
              <div class="cui-item flujo vivo"><span class="cui-tri">${IC.play}</span><span>Validación multi-servicio</span><span class="cui-t">vivo</span></div>
              <div class="cui-item act"><span class="cui-led ok"></span><span>Arquitectura SSO y pasarela</span>${icCl}<span class="cui-t">2m</span></div>
              <div class="cui-item fork"><span class="cui-fk">${IC.codoRama}${IC.rama}</span><span>Auditoría de tokens OAuth2</span>${icCx}</div>
              <div class="cui-item"><span class="cui-led off"></span><span>Migración de políticas RBAC</span>${icAg}<span class="cui-t">1h</span></div>
            </div>

            <div class="cui-proy open"><span class="cui-chev">${IC.chevAbajo}</span><span class="cui-dot" style="background:#a78bfa"></span><b>motor-recetas</b><span class="cui-star">${IC.estrellaLlena}</span><span class="cui-cnt">14</span></div>
            <div class="cui-grupo" style="--g:#a78bfa">
              <div class="cui-item flujo"><span class="cui-tri">${IC.play}</span><span>Pipeline regresión nocturna</span><span class="cui-t">4n</span></div>
              <div class="cui-item"><span class="cui-led run"></span><span>Optimización del reproductor</span>${icCx}<span class="cui-t">ahora</span></div>
            </div>

            <div class="cui-proy"><span class="cui-chev">${IC.chevDer}</span><span class="cui-dot" style="background:#34d399"></span><b>tienda-pagos</b><span class="cui-star">${IC.estrellaLlena}</span><span class="cui-cnt">4</span></div>
            <div class="cui-sec">Recientes</div>
            <div class="cui-proy"><span class="cui-chev">${IC.chevDer}</span><span class="cui-dot" style="background:#f472b6"></span><b>blog-personal</b><span class="cui-cnt">8</span></div>
          </aside>
          <section class="cui-main">
            <header class="cui-tabs">
              <div class="cui-tab on"><span class="cui-dot" style="background:#38bdf8"></span>Arquitectura SSO y pasarela ${icCl}</div>
              <div class="cui-tab"><span class="cui-dot" style="background:#a78bfa"></span>Optimización del reproductor ${icCx}</div>
            </header>
            <div class="cui-chat-body">
              <div class="cui-turn usr">Unifica la validación de sesión entre api-pasarela y api-mensajes respetando permisos heredados.</div>
              <div class="cui-turn ast">
                <div class="cui-aut">${icCl}<b>Claude</b><span>· Opus</span></div>
                <div class="cui-tools-pill">${IC.check} 6 archivos inspeccionados en <code>api-pasarela/src/auth</code></div>
                <p>Contrato compartido de sesión trazado y firmas Ed25519 verificadas en ambos servicios sin duplicar middleware.</p>
              </div>
            </div>
          </section>
        </div>`,
    },

    {
      id: 'flujo-validacion',
      camStyle: estiloCamaraFocal({ fx: 495, fy: 315, modo: 'zoom-in', s0: 0.80, s1: 0.98, ry0: -10, ry1: -4, rx0: 4.5, rx1: 1.8 }),
      leyenda: 'Flujos multi-agente · Validación de código conectada en paralelo sobre distintos directorios',
      html: `
        <div class="cine-ui flujo-full">
          <section class="cui-lienzo-flujo">
            <header class="cui-fl-cab">
              <div class="cui-fl-tit"><span class="cui-tri vivo">${IC.play}</span><b>Validación Cruzada &amp; Seguridad Multi-Repo</b><span class="cui-pill-run"><span class="cui-led run"></span> Ejecutando · 4 directorios</span></div>
              <div class="cui-fl-meta">Worktrees Git aislados · Veredicto automático</div>
            </header>
            <div class="cui-dag-stage">
              <svg class="cui-dag-cables" viewBox="0 0 920 470" fill="none">
                <path d="M235 235 C305 235, 305 95, 375 95" class="cui-cable on"/>
                <path d="M235 235 C305 235, 305 235, 375 235" class="cui-cable on"/>
                <path d="M235 235 C305 235, 305 375, 375 375" class="cui-cable on"/>
                <path d="M605 95 C665 95, 665 235, 715 235" class="cui-cable vivo"/>
                <path d="M605 235 C660 235, 660 235, 715 235" class="cui-cable vivo"/>
                <path d="M605 375 C665 375, 665 235, 715 235" class="cui-cable"/>
                <circle r="3.5" fill="var(--acento)"><animateMotion dur="2.1s" repeatCount="indefinite" path="M235 235 C305 235, 305 95, 375 95"/></circle>
                <circle r="3.5" fill="var(--bien)"><animateMotion dur="1.9s" repeatCount="indefinite" path="M605 95 C665 95, 665 235, 715 235"/></circle>
                <circle r="3.5" fill="var(--acento)"><animateMotion dur="2.4s" repeatCount="indefinite" path="M605 235 C660 235, 660 235, 715 235"/></circle>
              </svg>

              <div class="cui-fnodo n-orq" style="left:18px;top:180px">
                <div class="cfn-top"><span class="cfn-rol orq">ORQUESTADOR</span>${icCl}</div>
                <b>Contrato &amp; Plan de Cambio</b>
                <code>~/Proyectos/tienda</code>
                <div class="cfn-st ok">${IC.check} 3 subtareas despachadas</div>
              </div>

              <div class="cui-fnodo" style="left:355px;top:36px">
                <div class="cfn-top"><span class="cfn-rol imp">IMPLEMENTADOR</span>${icCx}</div>
                <b>Parche Auth + Worktree</b>
                <code>~/Proyectos/tienda-wt-auth</code>
                <div class="cfn-st ok">${IC.check} cargo test · 24 passed</div>
              </div>

              <div class="cui-fnodo activo" style="left:355px;top:180px">
                <div class="cfn-top"><span class="cfn-rol dat">DATOS &amp; ESQUEMA</span>${icCl}</div>
                <b>Migración &amp; esquema</b>
                <code>~/Proyectos/tienda-datos</code>
                <div class="cfn-st run">${IC.pensando} Validando índices read-only…</div>
              </div>

              <div class="cui-fnodo activo" style="left:355px;top:324px">
                <div class="cfn-top"><span class="cfn-rol inv">CONTRATOS API</span>${icAg}</div>
                <b>Compatibilidad SDK Clientes</b>
                <code>~/Proyectos/tienda-sdk</code>
                <div class="cfn-st ok">${IC.check} 0 rupturas de esquema</div>
              </div>

              <div class="cui-fnodo n-juez" style="left:692px;top:180px">
                <div class="cfn-top"><span class="cfn-rol juez">JUEZ DE CÓDIGO</span>${icCx}</div>
                <b>Auditoría Cruzada de Diffs</b>
                <code>git diff --stat (+142 -18)</code>
                <div class="cfn-st run">${IC.pensando} Sintetizando veredicto…</div>
              </div>
            </div>
          </section>
        </div>`,
    },

    {
      id: 'tabs-subagentes',
      camStyle: estiloCamaraFocal({ fx: 605, fy: 195, modo: 'zoom-in', s0: 0.82, s1: 1.24, ry0: -7, ry1: -3, rx0: 2.5, rx1: 1 }),
      leyenda: 'Pestañas y subagentes · Ramas paralelas operando dentro de tu misma pestaña activa',
      html: `
        <div class="cine-ui">
          <aside class="cui-lat">
            <div class="cui-sem"><i></i><i></i><i></i></div>
            <div class="cui-sec">En ejecución</div>
            <div class="cui-proy open"><span class="cui-chev">${IC.chevAbajo}</span><span class="cui-dot" style="background:#38bdf8"></span><b>tienda</b></div>
            <div class="cui-grupo" style="--g:#38bdf8">
              <div class="cui-item act"><span class="cui-led run"></span><span>Refactor motor notificaciones</span>${icAg}</div>
              <div class="cui-item fork"><span class="cui-fk">${IC.codoRama}${IC.rama}</span><span>#1 Fork · Permisos TCC macOS</span>${icCl}</div>
              <div class="cui-item fork"><span class="cui-fk">${IC.codoRama}${IC.rama}</span><span>#2 Benchmarks de memoria</span>${icCx}</div>
            </div>
          </aside>
          <section class="cui-main">
            <header class="cui-tabs foco-tabs">
              <div class="cui-tab on"><span class="cui-led run"></span>Refactor motor notificaciones ${icAg}</div>
              <div class="cui-tab"><span class="cui-led run"></span>API Pagos Stripe ${icCl}</div>
              <div class="cui-tab"><span class="cui-led ok"></span>Auditoría SQL ${icCx}</div>
              <div class="cui-tab-mas">+<span>${IC.chevAbajo}</span></div>
            </header>
            <div class="cui-subbar">
              <div class="csb-pill on"><span class="cui-led run"></span>Main · Orquestando ${icAg}</div>
              <div class="csb-pill fork"><span class="cui-led run"></span>${IC.rama} #1 Fork · TCC macOS ${icCl}</div>
              <div class="csb-pill"><span class="cui-led ok"></span>${IC.check} #2 Benchmarks ${icCx}</div>
              <div class="csb-pill add">+ Nueva rama</div>
            </div>
            <div class="cui-chat-body">
              <div class="cui-turn ast">
                <div class="cui-aut">${icAg}<b>Antigravity</b><span>· Hilo coordinador</span></div>
                <div class="cui-rama-card">
                  <div class="crc-top"><span>${IC.rama} Rama #1 · Claude Code</span><em>Ejecutando en paralelo…</em></div>
                  <p>Verificando delegado <code>UNUserNotificationCenterDelegate</code> con la app en primer plano.</p>
                </div>
                <div class="cui-rama-card ok">
                  <div class="crc-top"><span>${IC.check} Rama #2 · OpenAI Codex</span><em>Hallazgo integrado</em></div>
                  <p>Latencia de despacho reducida de 48 ms a 4.2 ms sin bloqueos sobre el hilo principal.</p>
                </div>
              </div>
            </div>
          </section>
        </div>`,
    },

    {
      id: 'cambio-inline',
      camStyle: estiloCamaraFocal({ fx: 430, fy: 455, modo: 'zoom-in', s0: 0.84, s1: 1.24, ry0: -8, ry1: -3.5, rx0: -1.5, rx1: -0.5 }),
      leyenda: 'Continuidad inline · Cambia de proveedor a mitad del chat sin perder el contexto compartido',
      html: `
        <div class="cine-ui">
          <section class="cui-main solo-main">
            <div class="cui-chat-body">
              <div class="cui-turn ast">
                <div class="cui-aut">${icCl}<b>Claude</b><span>· Opus</span></div>
                <p>El índice B-Tree en Rust quedó libre de condiciones de carrera. Puedes alternar a Codex aquí mismo para generar la suite de fuzzing.</p>
              </div>
              <div class="cui-traspaso-linea"><span>Diario híbrido continuo · Cero pérdida de memoria entre motores</span></div>
              <div class="cui-turn ast">
                <div class="cui-aut">${icCx}<b>Codex</b><span>· GPT-5.4</span></div>
                <div class="cui-tools-pill">${IC.check} Ejecutado <code>cargo test --release</code> · 38 pruebas en verde</div>
                <p>Batería de concurrencia validada directamente sobre la arquitectura propuesta por Claude.</p>
              </div>
            </div>
            <footer class="cui-composer foco-comp">
              <div class="cui-comp-input">Ahora construye la visualización interactiva del árbol en Canvas 2D…</div>
              <div class="cui-comp-bar">
                <div class="cui-prov-selector">
                  ${icAg}<b>Antigravity</b><span>· Pro</span><em>${IC.chevArriba}</em>
                  <div class="cui-prov-pop">
                    <div class="cpp-row">${icCl}<span>Claude Code</span><small>Opus</small></div>
                    <div class="cpp-row">${icCx}<span>OpenAI Codex</span><small>GPT-5.4</small></div>
                    <div class="cpp-row sel">${icAg}<span>Antigravity</span><small>Activo ${IC.check}</small></div>
                  </div>
                </div>
                <span class="cui-pill-ctrl">Autónomo en proyecto</span>
                <span class="cui-pill-ctrl bien">${IC.conmutar} Auto-cuota</span>
                <span class="cui-send">↑</span>
              </div>
            </footer>
          </section>
        </div>`,
    },

    {
      id: 'control-cuotas',
      camStyle: estiloCamaraFocal({ fx: 145, fy: 485, modo: 'zoom-out', s0: 1.34, s1: 0.84, ry0: -4, ry1: -8, rx0: -1, rx1: 2 }),
      leyenda: 'Monitor de cuotas · Telemetría en vivo de tus tres proveedores con relevo automático',
      html: `
        <div class="cine-ui">
          <aside class="cui-lat foco-cuota">
            <div class="cui-sem"><i></i><i></i><i></i></div>
            <div class="cui-sec">Favoritos</div>
            <div class="cui-proy"><span class="cui-chev">${IC.chevAbajo}</span><span class="cui-dot" style="background:#38bdf8"></span><b>tienda</b><span class="cui-star">${IC.estrellaLlena}</span></div>
            <div class="cui-proy"><span class="cui-chev">${IC.chevDer}</span><span class="cui-dot" style="background:#a78bfa"></span><b>motor-recetas</b><span class="cui-star">${IC.estrellaLlena}</span></div>
            <div class="cui-espacio-flex"></div>
            <div class="cui-cuota-panel">
              <div class="ccp-cab"><span>Cuota ventana 5 h</span><em class="ccp-auto">${IC.conmutar} Auto-cuota</em></div>
              <div class="ccp-fila">
                <div class="ccp-top">${icCl}<span>Claude</span><b>86%</b></div>
                <div class="ccp-bar"><i style="width:86%;background:#34d399"></i></div>
              </div>
              <div class="ccp-fila">
                <div class="ccp-top">${icCx}<span>Codex</span><b>94%</b></div>
                <div class="ccp-bar"><i style="width:94%;background:#38bdf8"></i></div>
              </div>
              <div class="ccp-fila alerta">
                <div class="ccp-top">${icAg}<span>Antigravity</span><b>12% · relevo</b></div>
                <div class="ccp-bar"><i style="width:12%;background:#f59e0b"></i></div>
              </div>
              <div class="ccp-nota">Traspaso limpio hacia Codex (94% libre)</div>
            </div>
          </aside>
          <section class="cui-main">
            <header class="cui-tabs">
              <div class="cui-tab on"><span class="cui-led ok"></span>Despliegue multi-región ${icCx}</div>
            </header>
            <div class="cui-chat-body">
              <div class="cui-handoff-banner">${IC.conmutar} Límite de cuota alcanzado en el motor anterior · Turno retomado automáticamente por Codex en gama equivalente</div>
              <div class="cui-turn ast">
                <div class="cui-aut">${icCx}<b>Codex</b><span>· GPT-5.4 · Relevo sin pausa</span></div>
                <div class="cui-tools-pill">${IC.check} Estado de migración hidratado desde el diario local</div>
                <p>Continuando desde el paso 3 de verificación de certificados TLS sin requerir intervención manual.</p>
              </div>
            </div>
          </section>
        </div>`,
    },

    {
      id: 'skills-central',
      camStyle: estiloCamaraFocal({ fx: 500, fy: 320, modo: 'zoom-in', s0: 0.82, s1: 1.06, ry0: -9, ry1: -4, rx0: 3.5, rx1: 1.5 }),
      leyenda: 'Skills centralizadas · Edita una sola vez y sincroniza con Claude, Codex y Antigravity',
      html: `
        <div class="cine-ui">
          <section class="cui-main solo-main">
            <header class="cui-sk-cab">
              <div><b>Catálogo Universal de Skills</b><small>Tropicalización automática · ~/.claude/skills · ~/.agents/skills · ~/.gemini/skills</small></div>
              <span class="cui-pill-run">${IC.check} 68 skills sincronizadas</span>
            </header>
            <div class="cui-sk-grid">
              ${[
                ['revisar-pr', 'Lee el diff, corre las pruebas y resume riesgos antes de integrar'],
                ['accesibilidad', 'Revisa foco, contraste y etiquetas en cada pantalla'],
                ['migraciones', 'Escribe y valida cambios de esquema con su reversa'],
                ['notas-version', 'Convierte commits en notas claras para quien usa el producto'],
                ['pruebas-e2e', 'Genera recorridos completos y captura los fallos'],
                ['rendimiento', 'Mide, compara y señala el cuello de botella real'],
              ].map(([nom, desc]) => `
                <div class="cui-sk-item">
                  <div class="csk-top">
                    <code>/${nom}</code>
                    <div class="csk-provs">${icCl}${icCx}${icAg}</div>
                  </div>
                  <p>${desc}</p>
                </div>
              `).join('')}
            </div>
          </section>
        </div>`,
    },

    {
      id: 'visor-integrado',
      camStyle: estiloCamaraFocal({ fx: 675, fy: 325, modo: 'zoom-in', s0: 0.80, s1: 1.16, ry0: -8, ry1: -3.5, rx0: 2.5, rx1: 1 }),
      leyenda: 'Visor lateral integrado · Previsualiza interfaces HTML, diagramas y código en vivo junto al hilo',
      html: `
        <div class="cine-ui visor-split">
          <section class="cui-main">
            <header class="cui-tabs">
              <div class="cui-tab on"><span class="cui-dot" style="background:#38bdf8"></span>Arquitectura topológica ${icCl}</div>
            </header>
            <div class="cui-chat-body">
              <div class="cui-turn usr">Genera el mapa interactivo de latencias entre pasarela y nodos worker.</div>
              <div class="cui-turn ast">
                <div class="cui-aut">${icCl}<b>Claude</b><span>· Opus</span></div>
                <div class="cui-tools-pill">${IC.check} Abierto en visor: <code>topologia-red.html</code></div>
                <p>Renderizado en el panel derecho con telemetría p95 por servicio.</p>
              </div>
            </div>
          </section>
          <aside class="cui-visor-panel">
            <header class="cvp-bar">
              <span>topologia-red.html</span>
              <div class="cvp-pills"><em>Vista viva</em><em>Código</em></div>
            </header>
            <div class="cvp-lienzo">
              <div class="cvp-metricas">
                <div><small>Gateway p95</small><b>11.4 ms</b></div>
                <div><small>Workers activos</small><b>16 / 16</b></div>
                <div><small>Throughput</small><b>4.8k req/s</b></div>
              </div>
              <div class="cvp-barras">
                <i style="height:42%"></i><i style="height:64%"></i><i style="height:58%"></i>
                <i style="height:86%"></i><i style="height:74%"></i><i style="height:92%"></i>
                <i style="height:68%"></i><i style="height:81%"></i>
              </div>
            </div>
          </aside>
        </div>`,
    },

    {
      id: 'git-diff-worktree',
      camStyle: estiloCamaraFocal({ fx: 530, fy: 320, modo: 'zoom-in', s0: 0.82, s1: 1.15, ry0: -7, ry1: -3, rx0: 3, rx1: 1 }),
      leyenda: 'Inspección Git y Worktrees (⌘⇧D) · Audita cada línea modificada antes de integrarla a tu rama',
      html: `
        <div class="cine-ui">
          <aside class="cui-lat">
            <div class="cui-sec">Archivos modificados · 4</div>
            <div class="cui-item act"><span class="cui-dot" style="background:#34d399"></span><span>src/motor/extras.rs</span><span class="cui-t">+48 -12</span></div>
            <div class="cui-item"><span class="cui-dot" style="background:#38bdf8"></span><span>src/motor/iterm.rs</span><span class="cui-t">+64 -4</span></div>
            <div class="cui-item"><span class="cui-dot" style="background:#a78bfa"></span><span>ui/js/nucleo.js</span><span class="cui-t">+30 -2</span></div>
          </aside>
          <section class="cui-main">
            <header class="cui-fl-cab">
              <div class="cui-fl-tit"><b>${IC.rama} worktree/keychain-partition</b><span class="cui-pill-run">+142 -18 · Limpio</span></div>
              <span class="cui-pill-ctrl bien">Fusionar en main</span>
            </header>
            <div class="cui-diff-box">
              <div class="cdb-ln ctx"><span>142</span><code>pub fn secreto_hay(clave: &amp;str) -&gt; bool {</code></div>
              <div class="cdb-ln del"><span>-143</span><code>  Entry::new(SERVICIO, clave).and_then(|e| e.get_password()).is_ok()</code></div>
              <div class="cdb-ln add"><span>+143</span><code>  // Verificación sólo de metadatos sin desencriptar payload ni disparar ACL</code></div>
              <div class="cdb-ln add"><span>+144</span><code>  Command::new("/usr/bin/security")</code></div>
              <div class="cdb-ln add"><span>+145</span><code>    .args(["find-generic-password", "-s", SERVICIO, "-a", clave])</code></div>
              <div class="cdb-ln add"><span>+146</span><code>    .status().map(|s| s.success()).unwrap_or(false)</code></div>
              <div class="cdb-ln ctx"><span>147</span><code>}</code></div>
            </div>
          </section>
        </div>`,
    },

    {
      id: 'direccion-vuelo',
      camStyle: estiloCamaraFocal({ fx: 515, fy: 350, modo: 'zoom-in', s0: 0.84, s1: 1.20, ry0: -8, ry1: -3.5, rx0: 2, rx1: 0.5 }),
      leyenda: 'Dirección al vuelo · Corrige el rumbo del agente en caliente o encola tareas sin detenerlo',
      html: `
        <div class="cine-ui">
          <section class="cui-main solo-main">
            <div class="cui-chat-body">
              <div class="cui-turn ast">
                <div class="cui-aut">${icCx}<b>Codex</b><span>· Ejecutando migración de transporte…</span></div>
                <div class="cui-tools-pill">${IC.pensando} Analizando <code>realtime/socket_pool.ts</code> (paso 2 de 5)</div>
              </div>
              <div class="cui-steer-card">
                <div class="csc-badge">${IC.rayo} Directriz inyectada en caliente</div>
                <p>«Mantén fallback HTTP long-polling para clientes detrás de proxies corporativos estrictos.»</p>
              </div>
              <div class="cui-turn ast">
                <div class="cui-aut">${icCx}<b>Codex</b><span>· Rumbo actualizado sin reiniciar el turno</span></div>
                <p>Recibido al vuelo: conservo el adaptador <code>LongPollTransport</code> y añado pruebas de conmutación automática.</p>
              </div>
              <div class="cui-cola-bar">
                <span>Cola en espera (1)</span>
                <b>Siguiente: Generar pruebas de carga para 2,000 conexiones concurrentes</b>
              </div>
            </div>
          </section>
        </div>`,
    },

    {
      id: 'buscador-semantico',
      camStyle: estiloCamaraFocal({ fx: 500, fy: 305, modo: 'zoom-in', s0: 0.84, s1: 1.20, ry0: -7, ry1: -2.5, rx0: 3, rx1: 1 }),
      leyenda: 'Memoria semántica (⌘K) · Encuentra decisiones técnicas por significado entre miles de conversaciones',
      html: `
        <div class="cine-ui">
          <section class="cui-main solo-main cui-cmdk-wrap">
            <div class="cui-cmdk-modal">
              <div class="cck-input">
                <span>${IC.buscar}</span>
                <b>rotación de llaves Ed25519 sin corte de sesión</b>
                <kbd>ESC</kbd>
              </div>
              <div class="cck-list">
                <div class="cck-row sel">
                  ${icCl}
                  <div class="cck-info">
                    <b>Arquitectura SSO y ventana dual de validación JWKS</b>
                    <small>tienda · «Aceptamos kid previo durante 15 min mientras propaga la nueva llave…»</small>
                  </div>
                  <span class="cck-score">98% semántico</span>
                </div>
                <div class="cck-row">
                  ${icCx}
                  <div class="cck-info">
                    <b>Rotación automática de credenciales</b>
                    <small>motor-recetas · Rotación sin cortes en la pasarela</small>
                  </div>
                  <span class="cck-score">91% semántico</span>
                </div>
                <div class="cck-row">
                  ${icAg}
                  <div class="cck-info">
                    <b>Flujo · Auditoría criptográfica trimestral</b>
                    <small>tienda-pagos · 4 agentes · Ejecutado hace 3 días</small>
                  </div>
                  <span class="cck-score">Flujo</span>
                </div>
              </div>
            </div>
          </section>
        </div>`,
    },

    {
      id: 'forjas-nativas',
      camStyle: estiloCamaraFocal({ fx: 510, fy: 310, modo: 'zoom-in', s0: 0.82, s1: 1.16, ry0: -8, ry1: -3.5, rx0: 2.5, rx1: 1 }),
      leyenda: 'GitHub y GitLab nativos · Estado de Pull Requests, pipelines CI y revisiones dentro del chat',
      html: `
        <div class="cine-ui">
          <section class="cui-main solo-main">
            <header class="cui-int-strip">
              <span class="cis-chip ok">GitHub · PR #184 Abierto</span>
              <span class="cis-chip ok">${IC.check} 6 / 6 Checks CI en verde</span>
              <span class="cis-chip ac">2 comentarios de revisión resueltos</span>
            </header>
            <div class="cui-chat-body">
              <div class="cui-int-card">
                <div class="cic-head"><span>PR #184 · Unificación de terminales multi-emulador</span><em>Listo para merge</em></div>
                <p>Rama <code>feat/universal-terminal</code> comparada contra <code>main</code> · Build macOS universal aprobado en 1m 42s.</p>
              </div>
              <div class="cui-turn ast">
                <div class="cui-aut">${icCl}<b>Claude</b><span>· Revisión sincronizada con GitHub</span></div>
                <div class="cui-tools-pill">${IC.check} Comentario en <code>iterm.rs:84</code> atendido y commit enviado</div>
                <p>Añadí escape seguro para rutas con espacios en Ghostty, WezTerm y Kitty; el pipeline ya reporta verde.</p>
              </div>
            </div>
          </section>
        </div>`,
    },

    {
      id: 'vault-local',
      camStyle: estiloCamaraFocal({ fx: 500, fy: 325, modo: 'zoom-in', s0: 0.83, s1: 1.18, ry0: -7.5, ry1: -3, rx0: 2.5, rx1: 1 }),
      leyenda: 'Vault AES-256 · Custodia en Llavero macOS sin exponer jamás secretos al contexto',
      html: `
        <div class="cine-ui">
          <section class="cui-main solo-main">
            <header class="cui-int-strip">
              <span class="cis-chip ok">Keychain macOS · Partición nativa</span>
              <span class="cis-chip ok">AES-256-GCM · Cero texto plano</span>
              <span class="cis-chip ac">Confirmación con Touch ID</span>
            </header>
            <div class="cui-chat-body">
              <div class="cui-int-card vault">
                <div class="cic-head"><span>Ficha de credencial · <code>prod/jwt_signing_ed25519</code></span><em>Valor oculto al LLM</em></div>
                <p>El agente opera mediante referencia simbólica autorizada sin leer ni registrar el valor crudo en transcripciones.</p>
              </div>
              <div class="cui-int-card">
                <div class="cic-head"><span>Copia directa al portapapeles</span><em>Sin pasar por el chat</em></div>
                <p>La persona confirma su identidad y el valor viaja del Llavero al portapapeles sin mostrarse.</p>
              </div>
            </div>
          </section>
        </div>`,
    },

    {
      id: 'vista-dividida',
      camStyle: estiloCamaraFocal({ fx: 500, fy: 320, modo: 'zoom-in', s0: 0.80, s1: 1.04, ry0: -9, ry1: -3.5, rx0: 3.5, rx1: 1.2 }),
      leyenda: 'Vista dividida (⌘\\) · Coordina múltiples conversaciones y repositorios lado a lado en vivo',
      html: `
        <div class="cine-ui split-doble">
          <section class="cui-pane">
            <header class="cui-tabs"><div class="cui-tab on"><span class="cui-led run"></span>Backend · Rust Core ${icCx}</div></header>
            <div class="cui-turn ast">
              <div class="cui-aut">${icCx}<b>Codex</b><span>· ~/Proyectos/tienda/api</span></div>
              <div class="cui-tools-pill">${IC.check} Endpoint <code>POST /v2/flujos</code> compilado</div>
              <p>Streaming SSE habilitado con latencia de primer byte de 6 ms y tipado compartido exportado.</p>
            </div>
          </section>
          <section class="cui-pane">
            <header class="cui-tabs"><div class="cui-tab on"><span class="cui-led run"></span>Frontend · Lienzo UI ${icCl}</div></header>
            <div class="cui-turn ast">
              <div class="cui-aut">${icCl}<b>Claude</b><span>· ~/Proyectos/tienda/web</span></div>
              <div class="cui-tools-pill">${IC.check} Consumiendo contrato recién generado</div>
              <p>Suscripción reactiva conectada al stream SSE y transiciones a 60 fps verificadas.</p>
            </div>
          </section>
        </div>`,
    },
  ];
}

async function iniciarPrimeraInstalacion(promesaProvs) {
  return abrirBienvenida({ pasoInicial: 0, esInstalacionVirgen: true, conObertura: true, promesaProvs });
}

async function abrirBienvenida({ pasoInicial = 0, esInstalacionVirgen = false, conObertura = false, promesaProvs = null } = {}) {
  cerrarModal();
  $('#estudio-bienvenida')?.remove();

  if (typeof cargarTerminales === 'function' && !E.terminales?.length) {
    await cargarTerminales();
  }

  let paso = pasoInicial;
  let maxDesbloqueado = esInstalacionVirgen ? 0 : 2;
  let cajonProv = null;
  let cajonSis = null;
  const mensajeVerif = {};
  let pasoPintado = -1;
  const origen = document.querySelector('[data-accion-aj="abrir-bienvenida"]');
  let permisos = null;
  let barrido = null;
  let ensamblando = false;
  let ensamblajeListo = false;
  let resolverEntradaEspacio = null;
  let rafProgreso = 0;
  let timerCine = null;
  let tomaActual = 0;

  const tomas = crearTomasCinematograficas();
  const modoCanvas = { fase: conObertura ? 'obertura' : 'estudio' };

  const raiz = document.createElement('div');
  raiz.id = 'estudio-bienvenida';
  raiz.setAttribute('role', 'dialog');
  raiz.setAttribute('aria-modal', 'true');
  raiz.setAttribute('aria-label', 'Asistente de configuración');
  raiz.tabIndex = -1;
  raiz.innerHTML = `
    <div class="eb-arrastre-top" data-tauri-drag-region></div>
    <canvas class="eb-canvas" id="eb-lienzo-particulas" aria-hidden="true"></canvas>

    <div class="eb-cine-wrap" id="eb-cine-wrap">
      <div class="eb-cine-perspectiva" id="eb-cine-perspectiva" aria-hidden="true" inert>
        ${tomas.map((t, idx) => `
          <div class="eb-toma${idx === 0 ? ' activa' : ''}" data-toma-idx="${idx}" style="${t.camStyle}">
            ${t.html}
          </div>`).join('')}
      </div>
      <div class="eb-cine-vineta"></div>
      <div class="eb-cine-pie">
        <span class="eb-cine-contador" id="eb-cine-contador">01 / ${String(tomas.length).padStart(2, '0')}</span>
        <span class="eb-cine-leyenda" id="eb-cine-leyenda">${esc(tomas[0].leyenda)}</span>
        <div class="eb-cine-controles">
          <button type="button" class="eb-cine-flecha" data-eb-nav-cine="-1" aria-label="Escena anterior">‹</button>
          <div class="eb-cine-puntos" id="eb-cine-puntos">
            ${tomas.map((_, idx) => `<button type="button" class="eb-cine-punto${idx === 0 ? ' on' : ''}" data-eb-toma="${idx}" aria-label="Escena ${idx + 1}"></button>`).join('')}
          </div>
          <button type="button" class="eb-cine-flecha" data-eb-nav-cine="1" aria-label="Siguiente escena">›</button>
        </div>
      </div>
    </div>

    <div class="eb-columna-izq">
      <header class="eb-nav-pasos" id="eb-riel"></header>
      <main class="eb-panel-izq desplazable" id="eb-escenario"></main>
      <div class="eb-feedback ok eb-confirmacion" role="status"></div>
      <div class="eb-pie-acto"></div>
      <footer class="eb-firma-esquina">
        <div class="eb-logo-esquina">
          <svg viewBox="0 0 48 48" aria-hidden="true">
            <rect x="14" y="5" width="31" height="26" rx="5.5" fill="#5a7094" stroke="#0e1726" stroke-width="1.6"/>
            <rect x="9.5" y="10" width="31" height="26" rx="5.5" fill="#7f95b8" stroke="#0e1726" stroke-width="1.6"/>
            <rect x="5" y="15" width="31" height="26" rx="5.5" fill="#e6edf7" stroke="#0e1726" stroke-width="1.6"/>
            <path d="M11 23L16.2 28L11 33" fill="none" stroke="#059669" stroke-width="3.3" stroke-linecap="round" stroke-linejoin="round"/>
            <path d="M20.5 33H29" fill="none" stroke="#0891b2" stroke-width="3.3" stroke-linecap="round"/>
          </svg>
          <div class="eb-logo-txt">
            <span>indeev<b>-code</b></span>
            <small id="eb-firma-tema">PrettyCode · 60%</small>
          </div>
        </div>
        ${!esInstalacionVirgen ? '<button type="button" class="eb-salir-sutil" data-eb="cerrar-estudio">Cerrar</button>' : ''}
      </footer>
    </div>

    <div class="eb-capa-obertura oculto" id="eb-capa-obertura"></div>`;
  document.body.appendChild(raiz);

  const desmontarParticulas = montarParticulasAntigravedad(raiz.querySelector('#eb-lienzo-particulas'), modoCanvas);
  const escenario = raiz.querySelector('#eb-escenario');
  const riel = raiz.querySelector('#eb-riel');
  const pie = raiz.querySelector('.eb-pie-acto');
  const confirmacion = raiz.querySelector('.eb-confirmacion');
  const firmaTema = raiz.querySelector('#eb-firma-tema');
  const leyendaEl = raiz.querySelector('#eb-cine-leyenda');
  const contadorEl = raiz.querySelector('#eb-cine-contador');

  const activarToma = (idx) => {
    tomaActual = (idx + tomas.length) % tomas.length;
    raiz.querySelectorAll('.eb-toma').forEach((el, i) => {
      const activar = i === tomaActual;
      if (activar) {
        el.classList.remove('activa');
        void el.offsetWidth;
        el.classList.add('activa');
      } else {
        el.classList.remove('activa');
      }
    });
    raiz.querySelectorAll('.eb-cine-punto').forEach((b, i) => b.classList.toggle('on', i === tomaActual));
    if (contadorEl) {
      contadorEl.textContent = `${String(tomaActual + 1).padStart(2, '0')} / ${String(tomas.length).padStart(2, '0')}`;
    }
    if (leyendaEl) {
      leyendaEl.classList.add('cambiando');
      setTimeout(() => {
        leyendaEl.textContent = tomas[tomaActual].leyenda;
        leyendaEl.classList.remove('cambiando');
      }, 220);
    }
  };

  const iniciarCicloCine = (intervaloMs = 7800) => {
    if (timerCine) clearInterval(timerCine);
    timerCine = setInterval(() => activarToma(tomaActual + 1), intervaloMs);
  };

  const actualizarFirmaTema = () => {
    const sk = SKINS[pref('skin', 'prettycode')]?.nombre || 'PrettyCode';
    const tr = Math.round(pref('translucidez', 0.6) * 100);
    if (firmaTema) firmaTema.textContent = `${sk} · ${tr}%`;
  };
  actualizarFirmaTema();

  const destruirEstudio = async () => {
    if ($('#menu .eb-terminal')) {
      cerrarMenu();
      $('#menu').onclick = null;
      $('#menu').replaceChildren();
    }
    if (timerCine) { clearInterval(timerCine); timerCine = null; }
    if (rafProgreso) { cancelAnimationFrame(rafProgreso); rafProgreso = 0; }
    raiz.classList.add('eb-saliendo');
    if (document.body.classList.contains('en-onboarding-inicial')) {
      document.body.classList.add('revelando-espacio');
      document.body.classList.remove('en-onboarding-inicial');
      setTimeout(() => document.body.classList.remove('revelando-espacio'), 560);
    }
    await new Promise((r) => setTimeout(r, 440));
    desmontarParticulas();
    raiz.remove();
    if (!esInstalacionVirgen && origen?.isConnected) origen.focus();
  };

  raiz.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') {
      e.stopPropagation();
      if (ensamblando || e.isComposing || raiz.classList.contains('eb-saliendo')) return;
      const cerrar = escenario.querySelector('.eb-modulo.abierto [data-eb-cajon-prov], .eb-modulo.abierto [data-eb-cajon-sis]');
      if (cerrar) cerrar.click();
      else if (!esInstalacionVirgen) destruirEstudio();
    }
    if (e.key !== 'Tab') return;
    const controles = [...raiz.querySelectorAll('button:enabled, input:enabled')]
      .filter((el) => !el.closest('[inert]') && el.getClientRects().length);
    e.preventDefault();
    if (!controles.length) return;
    const i = controles.indexOf(document.activeElement);
    const siguiente = i < 0 ? (e.shiftKey ? -1 : 0) : i + (e.shiftKey ? -1 : 1);
    controles.at(siguiente % controles.length).focus();
  });
  raiz.focus({ preventScroll: true });

  if (conObertura) {
    const capaOb = raiz.querySelector('#eb-capa-obertura');
    raiz.classList.add('en-obertura');
    capaOb.classList.remove('oculto');
    const reduceMotion = window.matchMedia?.('(prefers-reduced-motion: reduce)')?.matches;
    capaOb.innerHTML = `
      <div class="eb-obertura" id="eb-obertura">
        <div class="eb-ob-simbolo">
          <svg viewBox="0 0 48 48" aria-hidden="true">
            <rect class="eb-ob-l1" x="14" y="5" width="31" height="26" rx="5.5" fill="#5a7094" stroke="#0e1726" stroke-width="1.5"/>
            <rect class="eb-ob-l2" x="9.5" y="10" width="31" height="26" rx="5.5" fill="#7f95b8" stroke="#0e1726" stroke-width="1.5"/>
            <rect class="eb-ob-l3" x="5" y="15" width="31" height="26" rx="5.5" fill="#e6edf7" stroke="#0e1726" stroke-width="1.5"/>
            <g fill="none" stroke-width="3.3" stroke-linecap="round" stroke-linejoin="round">
              <path class="eb-ob-trazo" d="M11 23L16.2 28L11 33" stroke="#059669" pathLength="1"/>
              <path class="eb-ob-cursor" d="M20.5 33H29" stroke="#0891b2"/>
            </g>
          </svg>
        </div>
        <h1 class="eb-ob-titulo">indeev<span>-code</span></h1>
        <p class="eb-ob-sub">Orquestación nativa para ingeniería con agentes.</p>
      </div>`;
    if (!reduceMotion) sonarAcordeApertura();
    await Promise.all([
      new Promise((r) => setTimeout(r, reduceMotion ? 700 : 2800)),
      promesaProvs ? Promise.race([promesaProvs, new Promise((r) => setTimeout(r, 1200))]) : Promise.resolve(),
    ]);
    capaOb.classList.add('saliendo');
    await new Promise((r) => setTimeout(r, reduceMotion ? 120 : 420));
    capaOb.remove();
    raiz.classList.remove('en-obertura');
    modoCanvas.fase = 'estudio';
  }

  iniciarCicloCine(7800);

  invoke('permisos_sistema_verificar', { solicitar: false }).then((p) => {
    permisos = p;
    if (paso === 0 && !ensamblando) pintar();
  }).catch(() => {});

  const proveedoresVinculadosMap = () => ({
    claude: !!E.proveedores?.claude?.instalado && (!!E.proveedores?.claude?.autenticado || !!pref('provClaude', false)) && !!pref('provClaude', !esInstalacionVirgen),
    codex: !!E.proveedores?.codex?.instalado && (!!E.proveedores?.codex?.autenticado || !!pref('provCodex', false)) && !!pref('provCodex', !esInstalacionVirgen),
    gemini: (E.cuentaGemini?.harness === 'antigravity' || !!E.proveedores?.gemini?.instalado) && !!E.cuentaGemini?.tipo && !!pref('provGemini', !esInstalacionVirgen),
  });

  const sistemasVinculadosMap = () => {
    const it = integ();
    return {
      github: !!it.github?.activa,
      gitlab: !!it.gitlab?.activa,
    };
  };

  const normalizarPermisosBienvenida = (raw) => {
    const p = raw && typeof raw === 'object' ? { ...raw } : {};
    if (Array.isArray(p.items)) {
      const map = Object.fromEntries(p.items.filter((i) => i?.id).map((i) => [i.id, i]));
      if (!p.carpetas && map.carpetas) p.carpetas = map.carpetas;
      if (!p.gestion_apps && (map.gestion_apps || map.apps)) p.gestion_apps = map.gestion_apps || map.apps;
      if (!p.automatizacion && map.automatizacion) p.automatizacion = map.automatizacion;
      if (!p.notificaciones && map.notificaciones) p.notificaciones = { ...map.notificaciones, concedido: !!(map.notificaciones.concedido ?? map.notificaciones.ok) };
      if (!p.segundo_plano && (map.segundo_plano || map.background)) p.segundo_plano = map.segundo_plano || map.background;
      if (!p.red && map.red) p.red = map.red;
      if (p.total_requeridos == null) p.total_requeridos = p.items.length;
      if (p.total_concedidos == null) p.total_concedidos = p.items.filter((i) => i?.ok || i?.concedido).length;
      if (p.todos_listos == null) p.todos_listos = p.total_requeridos > 0 && p.total_concedidos >= p.total_requeridos;
    }
    return p;
  };

  const permisosBaseListos = () => {
    if (!permisos) return false;
    const pn = normalizarPermisosBienvenida(permisos);
    return !!(pn.carpetas?.ok && pn.red?.ok !== false);
  };

  const htmlBotonTerminalSplit = (attrAccion, valorAttr, etiquetaBase) => {
    const nomTerm = typeof nombreTerminalActiva === 'function' ? nombreTerminalActiva() : 'Terminal';
    return `
      <span class="eb-term-split">
        <button type="button" class="eb-mini-btn eb-ts-main" ${attrAccion}="${esc(valorAttr)}">${esc(etiquetaBase)} <span>${esc(nomTerm)}</span></button>
        <button type="button" class="eb-mini-btn eb-ts-drop" data-eb="menu-terminal" aria-haspopup="menu" aria-controls="menu" title="Elegir terminal predeterminada">${IC.chevAbajo}</button>
      </span>`;
  };

  const confirmarVinculo = (tipo, clave, texto) => {
    const agente = tipo === 'prov';
    if (paso !== (agente ? 1 : 2) || (agente ? cajonProv : cajonSis) !== clave) return;
    delete mensajeVerif[`${tipo}:${clave}`];
    if (agente) cajonProv = null;
    else cajonSis = null;
    confirmacion.textContent = texto;
  };

  const pintarRiel = () => {
    const etapas = [
      ['01', 'Sistema'],
      ['02', 'Agentes'],
      ['03', 'Ecosistema'],
      ['04', 'Ensamblaje'],
    ];
    const idxAct = ensamblando ? 3 : paso;
    riel.innerHTML = etapas.map(([num, nom], idx) => {
      const estado = idx === idxAct ? 'activo' : idx < idxAct ? 'hecho' : 'pend';
      const habilitado = !ensamblando && idx <= maxDesbloqueado && idx < 3;
      return `
        <button type="button" class="eb-paso-chip ${estado}" ${idx === idxAct ? 'aria-current="step"' : ''} ${habilitado ? `data-eb-paso="${idx}"` : 'disabled'}>
          <span class="ebp-n">${estado === 'hecho' ? IC.check : num}</span>
          <span>${nom}</span>
        </button>`;
    }).join('<span class="eb-paso-sep"></span>');
  };

  const pintar = async (enfocar = '') => {
    if (ensamblando) return;
    const nuevoPaso = pasoPintado !== paso;
    if (nuevoPaso) {
      confirmacion.textContent = '';
      escenario.scrollTop = 0;
    }
    actualizarFirmaTema();
    pintarRiel();

    if (paso === 0) {
      if (!permisos) permisos = await invoke('permisos_sistema_verificar', { solicitar: false }).catch(() => ({}));
      if (paso !== 0 || ensamblando) return;
      permisos = normalizarPermisosBienvenida(permisos);
      const p = pref('perfil', {});
      const skActual = pref('skin', 'prettycode');
      const transActual = pref('translucidez', 0.6);
      const nivelActual = pref('nivelControlDelegado', 'autonomo_proyecto');
      const termAct = typeof idTerminalActiva === 'function' ? idTerminalActiva() : 'terminal';
      const termsDisp = E.terminales?.length ? E.terminales : [{ id: 'terminal', nombre: 'Terminal (macOS)' }];
      const okCarp = !!permisos?.carpetas?.ok;
      const okApps = !!permisos?.gestion_apps?.ok;
      const okAuto = !!permisos?.automatizacion?.ok;
      const okNotif = !!permisos?.notificaciones?.concedido;
      const okBg = !!permisos?.segundo_plano?.ok;
      const okRed = permisos?.red?.ok !== false;
      const todosOk = !!permisos?.todos_listos;
      const listoPaso1 = permisosBaseListos();

      const estadoPerm = (ok, denegado = false, seccion = '') => ok
        ? `<span class="eb-estado-p ok"><i></i>Listo</span>`
        : denegado
          ? `<button type="button" class="eb-mini-btn xs" data-eb-perm-ajustes="${esc(seccion)}">Ajustes…</button>`
          : `<span class="eb-estado-p pend"><i></i>Pendiente</span>`;

      escenario.innerHTML = `
        <div class="eb-contenido-izq">
          <div class="eb-encabezado">
            <h1>Entorno nativo y autoridad</h1>
            <p>Autoriza todo el paquete de permisos de macOS una sola vez para operar sin pausas ni funciones limitadas.</p>
          </div>

          <div class="eb-bloque">
            <div class="eb-bloque-cab">
              <span>Paquete completo de permisos (${permisos?.total_concedidos ?? 0}/${permisos?.total_requeridos ?? 6})</span>
              ${todosOk
                ? '<span class="eb-estado-p ok"><i></i>Paquete completo activo</span>'
                : '<button type="button" class="eb-link-accion" data-eb="solicitar-permisos">Autorizar todos ahora</button>'}
            </div>
            <div class="eb-permisos-grid">
              <div class="eb-perm-card">
                <div class="epc-top"><b>Carpetas</b>${estadoPerm(okCarp, permisos?.carpetas?.estado === 'denied', 'carpetas')}</div>
                <small>Documentos, Escritorio y Descargas</small>
              </div>
              <div class="eb-perm-card">
                <div class="epc-top"><b>Gestión de apps</b>${estadoPerm(okApps, permisos?.gestion_apps?.estado === 'denied', 'gestion_apps')}</div>
                <small>Auto-actualización en /Applications</small>
              </div>
              <div class="eb-perm-card">
                <div class="epc-top"><b>Automatización</b>${estadoPerm(okAuto, permisos?.automatizacion?.estado === 'denied', 'automatizacion')}</div>
                <small>Terminal, iTerm2 y Finder</small>
              </div>
              <div class="eb-perm-card">
                <div class="epc-top"><b>Notificaciones</b>${estadoPerm(okNotif, permisos?.notificaciones?.estado === 'denied', 'notificaciones')}</div>
                <small>Avisos al concluir turnos y flujos</small>
              </div>
              <div class="eb-perm-card">
                <div class="epc-top"><b>Segundo plano</b>${estadoPerm(okBg, permisos?.segundo_plano?.estado === 'denied', 'segundo_plano')}</div>
                <small>Motor indeev-coded y Llavero</small>
              </div>
              <div class="eb-perm-card">
                <div class="epc-top"><b>Puente y Touch ID</b>${estadoPerm(okRed, false, 'biometria')}</div>
                <small>Canal MCP local y biometría</small>
              </div>
            </div>
          </div>

          <div class="eb-bloque">
            <div class="eb-bloque-cab"><span>Autoridad delegada a tus LLMs</span></div>
            <div class="eb-selector-autoridad">
              ${NIVELES_CONTROL_DELEGADO.map((nv) => {
                const on = nv.id === nivelActual;
                return `<button type="button" class="eb-aut-fila${on ? ' on' : ''}" data-eb-nivel="${nv.id}">
                  <span class="eb-radio"><i></i></span>
                  <div class="eb-aut-txt">
                    <div class="eb-aut-top"><b>${esc(nv.nombre)}</b><span>${esc(nv.tag)}</span></div>
                    <small>${esc(nv.desc)}</small>
                  </div>
                </button>`;
              }).join('')}
            </div>
          </div>

          <div class="eb-bloque">
            <div class="eb-fila-identidad">
              <div class="eb-campo">
                <label for="eb-nombre">Tu nombre</label>
                <input class="campo" id="eb-nombre" value="${esc(p.nombre || '')}" placeholder="Cómo te saluda la app">
              </div>
              <div class="eb-campo">
                <label>Terminal predeterminada</label>
                <div class="eb-terms-pills">
                  ${termsDisp.map((t) => `<button type="button" class="eb-muestra-skin${t.id === termAct ? ' on' : ''}" data-eb-term="${esc(t.id)}">${esc(t.nombre.replace(/\s*\(macOS\)$/, ''))}</button>`).join('')}
                </div>
              </div>
            </div>

            <div class="eb-estetica-bar">
              <div class="eb-paletas">
                ${Object.entries(SKINS).slice(0, 5).map(([k, s]) => `
                  <button type="button" class="eb-muestra-skin${k === skActual ? ' on' : ''}" data-eb-skin="${k}">
                    <i style="background:${s.m[1]};box-shadow:inset 0 0 0 2px ${s.m[3]}"></i>
                    <span>${esc(s.nombre)}</span>
                  </button>`).join('')}
              </div>
              <div class="eb-slider-vidrio">
                <span>Vidrio <b id="eb-trans-lbl">${Math.round(transActual * 100)}%</b></span>
                <input type="range" id="eb-trans" min="0" max="1" step="0.05" value="${transActual}">
              </div>
            </div>
          </div>
        </div>`;
      pie.innerHTML = `
        <span class="eb-requisito">${permisos?.todos_listos ? 'Todos los permisos de macOS autorizados y listos.' : (listoPaso1 ? 'Acceso base listo · te recomendamos autorizar el paquete completo arriba.' : 'Pulsa «Autorizar todos ahora» para habilitar el paquete de permisos.')}</span>
        <button type="button" class="eb-cta" data-eb="avanzar-1" ${listoPaso1 ? '' : 'disabled'}>Continuar →</button>`;

      escenario.querySelector('#eb-nombre')?.addEventListener('input', (ev) => {
        fijarPref('perfil', { ...pref('perfil', {}), nombre: ev.target.value.trim() });
      });
      escenario.querySelector('#eb-trans')?.addEventListener('input', (ev) => {
        const v = +ev.target.value;
        fijarPref('translucidez', v);
        if (typeof aplicarTranslucidez === 'function') aplicarTranslucidez();
        const lb = escenario.querySelector('#eb-trans-lbl');
        if (lb) lb.textContent = `${Math.round(v * 100)}%`;
        actualizarFirmaTema();
      });
    } else if (paso === 1) {
      await detectarProveedores();
      const hayApiClaude = await invoke('secreto_hay', { clave: 'api:anthropic' }).catch(() => false);
      if (paso !== 1 || ensamblando) return;
      const vinc = proveedoresVinculadosMap();
      const nVinc = Object.values(vinc).filter(Boolean).length;
      const principal = pref('primerAgenteVinculado', '') || Object.keys(vinc).find((k) => vinc[k]) || '';

      const macTools = E.proveedores?.herramientasMac || {};
      const tieneNpm = macTools.npm !== false;
      const faltaClt = macTools.clt === false;
      const catalogoAgentes = [
        {
          k: 'claude',
          nom: 'Claude Code',
          desc: 'Arquitectura, razonamiento profundo y edición multiproyecto.',
          instalado: !!E.proveedores?.claude?.instalado,
          ver: E.proveedores?.claude?.version?.split('\n')[0] || '',
          cmdInst: tieneNpm ? 'npm i -g @anthropic-ai/claude-code' : 'curl -fsSL https://claude.ai/install.sh | bash',
          notaInst: tieneNpm ? '' : 'Instalador nativo oficial (no requiere Node.js ni npm).',
        },
        {
          k: 'codex',
          nom: 'OpenAI Codex',
          desc: 'Ejecución rápida en sandbox, pruebas y auditoría de diffs.',
          instalado: !!E.proveedores?.codex?.instalado,
          ver: E.proveedores?.codex?.version?.split('\n')[0] || '',
          cmdInst: tieneNpm ? 'npm i -g @openai/codex' : (macTools.brew ? 'brew install node && npm i -g @openai/codex' : 'npm i -g @openai/codex'),
          notaInst: tieneNpm ? '' : 'Requiere Node.js / npm (instala desde nodejs.org o Homebrew).',
        },
        {
          k: 'gemini',
          nom: E.cuentaGemini?.harness === 'antigravity' ? 'Google Antigravity' : 'Google Gemini',
          desc: 'Contexto extendido, investigación paralela y subagentes.',
          instalado: E.cuentaGemini?.harness === 'antigravity' || !!E.proveedores?.gemini?.instalado,
          ver: E.cuentaGemini?.correo || E.cuentaGemini?.plan || (E.cuentaGemini?.harness === 'antigravity' ? 'Antigravity CLI' : ''),
          cmdInst: tieneNpm ? 'npm i -g @google/gemini-cli' : (macTools.brew ? 'brew install node && npm i -g @google/gemini-cli' : 'npm i -g @google/gemini-cli'),
          notaInst: tieneNpm ? '' : 'Requiere Node.js / npm o Antigravity CLI en ~/.antigravity.',
        },
      ];

      escenario.innerHTML = `
        <div class="eb-contenido-izq">
          <div class="eb-encabezado">
            <h1>Vincula tus agentes de IA</h1>
            <p>Enlaza al menos un motor. El primero que vincules estructurará tus proyectos automáticamente en el último paso.</p>
          </div>
          ${faltaClt ? `
            <div class="eb-feedback err" style="margin-bottom:10px;display:flex;align-items:center;justify-content:space-between;gap:10px">
              <span><b>Xcode Command Line Tools no detectadas:</b> requeridas para Git y compiladores en un Mac nuevo.</span>
              <button type="button" class="eb-mini-btn primario" data-eb-copiar="xcode-select --install">Copiar comando</button>
            </div>
          ` : ''}

          <div class="eb-lista-modulos">
            ${catalogoAgentes.map((ag) => {
              const estaVinc = vinc[ag.k];
              const abierto = cajonProv === ag.k;
              const fb = mensajeVerif[`prov:${ag.k}`];
              const esGuia = principal === ag.k && estaVinc;
              return `
                <div class="eb-modulo ${estaVinc ? 'vinculado' : ''} ${abierto ? 'abierto' : ''}">
                  <div class="eb-mod-fila">
                    <div class="eb-mod-icono">${badgeProv(ag.k)}</div>
                    <div class="eb-mod-info">
                      <div class="eb-mod-tit">
                        <b>${esc(ag.nom)}</b>
                        ${estaVinc ? `<span class="eb-badge ok">Vinculado${esGuia ? ' · Guía' : ''}</span>` : `<span class="eb-badge">${ag.instalado ? 'Sin vincular' : 'No instalado'}</span>`}
                      </div>
                      <small>${esc(ag.desc)}</small>
                    </div>
                    <div class="eb-mod-acc">
                      ${estaVinc
                        ? `${!esGuia ? `<button type="button" class="eb-mini-btn" data-eb-guia="${ag.k}">Guía</button>` : ''}
                           <button type="button" class="eb-mini-btn sutil" data-eb-cajon-prov="${ag.k}">${abierto ? 'Cerrar' : 'Cuenta'}</button>
                           <button type="button" class="eb-mini-btn peligro" data-eb-desvincular-prov="${ag.k}">Quitar</button>`
                        : `<button type="button" class="eb-mini-btn primario" data-eb-cajon-prov="${ag.k}">${abierto ? 'Cerrar' : 'Vincular…'}</button>`}
                    </div>
                  </div>

                  ${abierto ? `
                    <div class="eb-cajon">
                      ${!ag.instalado ? `
                        <div class="eb-cajon-linea">
                          <code>${esc(ag.cmdInst)}</code>
                          <button type="button" class="eb-mini-btn" data-eb-copiar="${esc(ag.cmdInst)}">Copiar</button>
                          <button type="button" class="eb-mini-btn primario" data-eb="refrescar-provs">Detectar</button>
                        </div>
                        ${ag.notaInst ? `<small style="display:block;opacity:.72;margin-top:4px">${esc(ag.notaInst)}</small>` : ''}
                      ` : ''}

                      ${ag.k === 'claude' && ag.instalado ? `
                        <div class="eb-cajon-opciones">
                          <div class="eb-opcion-vinc">
                            <div><b>Suscripción OAuth</b><small>${ag.ver ? esc(ag.ver) : 'Inicia sesión o verifica tu CLI local.'}</small></div>
                            <div class="eb-par-btns">
                              ${htmlBotonTerminalSplit('data-eb-login-term', 'claude login', 'Autenticar en')}
                              <button type="button" class="eb-mini-btn primario" data-eb-verificar-prov="claude">Verificar y vincular</button>
                            </div>
                          </div>
                          <div class="eb-opcion-vinc">
                            <div><b>API Key Anthropic</b><small>${hayApiClaude ? 'Guardada en Llavero.' : 'Cifrada directo en Keychain.'}</small></div>
                            <div class="eb-input-accion">
                              <input type="password" class="campo" id="eb-inp-api-claude" placeholder="sk-ant-api03-…" autocomplete="off">
                              <button type="button" class="eb-mini-btn" data-eb-guardar-api="claude">Guardar</button>
                            </div>
                          </div>
                        </div>
                      ` : ''}

                      ${ag.k === 'codex' && ag.instalado ? `
                        <div class="eb-cajon-opciones">
                          <div class="eb-opcion-vinc">
                            <div><b>Cuenta OpenAI</b><small>${ag.ver ? esc(ag.ver) : 'Autentica en terminal o verifica el servidor local.'}</small></div>
                            <div class="eb-par-btns">
                              ${htmlBotonTerminalSplit('data-eb-login-term', 'codex login', 'Autenticar en')}
                              <button type="button" class="eb-mini-btn primario" data-eb-verificar-prov="codex">Verificar y vincular</button>
                            </div>
                          </div>
                        </div>
                      ` : ''}

                      ${ag.k === 'gemini' && ag.instalado ? `
                        <div class="eb-cajon-opciones">
                          <div class="eb-opcion-vinc">
                            <div><b>Cuenta Google</b><small>${E.cuentaGemini?.tipo ? `Sesión detectada${ag.ver ? ` · ${esc(ag.ver)}` : ''}` : 'Autoriza en tu navegador.'}</small></div>
                            <div class="eb-par-btns">
                              <button type="button" class="eb-mini-btn ${E.cuentaGemini?.tipo ? '' : 'primario'}" data-eb-oauth-google="1">${E.cuentaGemini?.tipo ? 'Cambiar cuenta' : 'Entrar con Google'}</button>
                              ${E.cuentaGemini?.tipo ? '<button type="button" class="eb-mini-btn primario" data-eb-verificar-prov="gemini">Verificar y vincular</button>' : ''}
                            </div>
                          </div>
                        </div>
                      ` : ''}

                      ${fb ? `<div class="eb-feedback ${fb.ok ? 'ok' : 'err'}">${esc(fb.txt)}</div>` : ''}
                    </div>
                  ` : ''}
                </div>`;
            }).join('')}
          </div>
        </div>`;
      pie.innerHTML = `
        <button type="button" class="eb-btn-sec" data-eb-paso="0">← Atrás</button>
        <span class="eb-requisito">${nVinc ? `${nVinc} motor${nVinc > 1 ? 'es' : ''} vinculado${nVinc > 1 ? 's' : ''}.` : 'Vincula al menos un agente.'}</span>
        <button type="button" class="eb-cta" data-eb="avanzar-2" ${nVinc > 0 ? '' : 'disabled'}>Continuar →</button>`;
    } else if (paso === 2) {
      const [fj, hGh, hGl] = await Promise.all([
        invoke('forjas_estado', { cwd: pref('carpetaInicio', '') || null, forzar: false }).catch(() => ({})),
        invoke('secreto_hay', { clave: 'int:github' }).catch(() => false),
        invoke('secreto_hay', { clave: 'int:gitlab' }).catch(() => false),
      ]);
      if (paso !== 2 || ensamblando) return;
      E.forjas = fj;
      const sis = sistemasVinculadosMap();
      const gh = fj?.github || {}, gl = fj?.gitlab || {};
      const itConf = integ();

      const sistemas = [
        {
          k: 'github',
          nom: 'GitHub',
          desc: 'Pull requests, revisiones e issues disponibles para tus agentes.',
          detalle: sis.github ? (gh.cuenta ? `@${gh.cuenta}` : (hGh ? 'Token PAT' : 'Vinculado')) : (gh.autenticado ? `@${gh.cuenta || 'gh'} detectado` : 'Sin vincular'),
        },
        {
          k: 'gitlab',
          nom: 'GitLab',
          desc: 'Merge requests, pipelines CI/CD e instancias corporativas.',
          detalle: sis.gitlab ? (gl.cuenta ? `@${gl.cuenta}` : (hGl ? 'Token activo' : 'Vinculado')) : 'Sin vincular',
        },
      ];

      escenario.innerHTML = `
        <div class="eb-contenido-izq">
          <div class="eb-encabezado">
            <h1>Forjas de código</h1>
            <p>Conecta tus repositorios remotos. Todas las llaves quedan cifradas en el Llavero.</p>
          </div>

          <div class="eb-lista-modulos">
            ${sistemas.map((s) => {
              const on = sis[s.k];
              const abierto = cajonSis === s.k;
              const fb = mensajeVerif[`sis:${s.k}`];
              return `
                <div class="eb-modulo ${on ? 'vinculado' : ''} ${abierto ? 'abierto' : ''}">
                  <div class="eb-mod-fila">
                    <div class="eb-mod-sigla">${s.nom.slice(0, 2).toUpperCase()}</div>
                    <div class="eb-mod-info">
                      <div class="eb-mod-tit">
                        <b>${esc(s.nom)}</b>
                        <span class="eb-badge ${on ? 'ok' : ''}">${esc(s.detalle)}</span>
                      </div>
                      <small>${esc(s.desc)}</small>
                    </div>
                    <div class="eb-mod-acc">
                      ${on
                        ? `<button type="button" class="eb-mini-btn sutil" data-eb-cajon-sis="${s.k}">${abierto ? 'Cerrar' : 'Editar'}</button>
                           <button type="button" class="eb-mini-btn peligro" data-eb-desvincular-sis="${s.k}">Quitar</button>`
                        : `<button type="button" class="eb-mini-btn primario" data-eb-cajon-sis="${s.k}">${abierto ? 'Cerrar' : 'Vincular…'}</button>`}
                    </div>
                  </div>

                  ${abierto ? `
                    <div class="eb-cajon">
                      ${s.k === 'github' ? `
                        <div class="eb-cajon-opciones">
                          <div class="eb-opcion-vinc">
                            <div><b>GitHub CLI</b><small>${gh.cli ? (gh.autenticado ? `Sesión @${esc(gh.cuenta || 'gh')} disponible.` : 'Autentica con OAuth.') : 'gh no instalado; usa un Token PAT.'}</small></div>
                            <div class="eb-par-btns">
                              ${gh.cli ? htmlBotonTerminalSplit('data-eb-forja-term', 'github', 'Autenticar en') : ''}
                              ${gh.cli ? '<button type="button" class="eb-mini-btn primario" data-eb-vinc-forja="github">Verificar gh</button>' : ''}
                            </div>
                          </div>
                          <div class="eb-opcion-vinc">
                            <div><b>Token PAT</b><small>Cifrado como <code>int:github</code>.</small></div>
                            <div class="eb-input-accion">
                              <input type="password" class="campo" id="eb-pat-github" placeholder="ghp_…" autocomplete="off">
                              <button type="button" class="eb-mini-btn" data-eb-pat="github">Guardar</button>
                            </div>
                          </div>
                        </div>
                      ` : ''}

                      ${s.k === 'gitlab' ? `
                        <div class="eb-cajon-opciones">
                          <div class="eb-opcion-vinc">
                            <div><b>Instancia GitLab</b><small>Nube o self-hosted.</small></div>
                            <div class="eb-input-accion">
                              <input class="campo" id="eb-url-gitlab" value="${esc(itConf.gitlab?.url || 'https://gitlab.com')}">
                              ${gl.cli ? htmlBotonTerminalSplit('data-eb-forja-term', 'gitlab', 'Abrir') : ''}
                              ${gl.cli ? '<button type="button" class="eb-mini-btn primario" data-eb-vinc-forja="gitlab">Verificar</button>' : ''}
                            </div>
                          </div>
                          <div class="eb-opcion-vinc">
                            <div><b>Token GitLab</b><small>Cifrado como <code>int:gitlab</code>.</small></div>
                            <div class="eb-input-accion">
                              <input type="password" class="campo" id="eb-pat-gitlab" placeholder="glpat-…" autocomplete="off">
                              <button type="button" class="eb-mini-btn" data-eb-pat="gitlab">Guardar</button>
                            </div>
                          </div>
                        </div>
                      ` : ''}

                      ${fb ? `<div class="eb-feedback ${fb.ok ? 'ok' : 'err'}">${esc(fb.txt)}</div>` : ''}
                    </div>
                  ` : ''}
                </div>`;
            }).join('')}
          </div>
        </div>`;
      pie.innerHTML = `
        <button type="button" class="eb-btn-sec" data-eb-paso="1">← Atrás</button>
        <button type="button" class="eb-link-accion" data-eb="restaurar-respaldo">Restaurar respaldo…</button>
        <button type="button" class="eb-cta" data-eb="iniciar-ensamblaje">${esInstalacionVirgen ? 'Construir mi espacio' : 'Actualizar integraciones'} →</button>`;
    }
    pasoPintado = paso;
    const control = enfocar && escenario.querySelector(enfocar);
    if (control) {
      control.focus({ preventScroll: true });
      control.closest('.eb-modulo')?.scrollIntoView({ block: 'nearest' });
    } else if (nuevoPaso || document.activeElement === document.body) {
      riel.querySelector('.activo')?.focus({ preventScroll: true });
    }
    escenario.querySelector('.eb-cajon .eb-feedback')?.scrollIntoView({ block: 'nearest' });
  };

  const ejecutarEnsamblaje = async () => {
    ensamblando = true;
    ensamblajeListo = false;
    confirmacion.textContent = '';
    escenario.scrollTop = 0;
    raiz.focus({ preventScroll: true });
    raiz.classList.add('en-ensamblaje');
    modoCanvas.fase = 'ensamblaje';
    pintarRiel();
    iniciarCicloCine(5400);

    let pctVisual = 0;
    let pctMeta = 8;
    const disp = provDisponibles();
    const primero = pref('primerAgenteVinculado', '');
    const llaveAgente = (primero && disp.includes(primero)) ? primero : (disp[0] || 'claude');
    const nomAgente = PROV[llaveAgente]?.nombre || 'Agente principal';

    const hitos = [
      { txt: esInstalacionVirgen ? 'Autoridad delegada y canales MCP locales' : 'Configuración del espacio', est: 'activo', det: '' },
      { txt: 'Unificación de historiales en 8 entornos de código', est: 'pend', det: '' },
      { txt: 'Sincronización de skills', est: 'pend', det: '' },
      { txt: esInstalacionVirgen ? `Selección de proyectos clave por ${nomAgente}` : 'Actualización del historial', est: 'pend', det: '' },
    ];

    escenario.innerHTML = `
      <div class="eb-contenido-izq eb-ensamblaje-izq">
        <div class="eb-medidor-cab">
          <div class="eb-num-grande"><span id="eb-pct-num">00</span><small>%</small></div>
          <div class="eb-fase-tit">
            <h2 id="eb-obs-titulo">Preparando tu espacio de trabajo…</h2>
            <p id="eb-obs-sub">Importando historiales e integraciones locales.</p>
          </div>
        </div>

        <div class="eb-pista-onda">
          <div class="eb-onda-relleno" id="eb-onda-relleno" style="width:2%">
            <span class="eb-onda-foton"></span>
          </div>
        </div>

        <div class="eb-hitos" id="eb-hitos"></div>
        <div class="eb-telemetria" id="eb-telemetria"></div>
      </div>`;
    pie.innerHTML = `
      <div class="eb-accion-final oculto" id="eb-accion-final">
        <button type="button" class="eb-cta" data-eb="entrar-espacio">${esInstalacionVirgen ? 'Entrar a mi espacio' : 'Volver a Ajustes'} →</button>
      </div>`;

    const elNum = escenario.querySelector('#eb-pct-num');
    const elBarra = escenario.querySelector('#eb-onda-relleno');
    const elTit = escenario.querySelector('#eb-obs-titulo');
    const elSub = escenario.querySelector('#eb-obs-sub');
    const elHitos = escenario.querySelector('#eb-hitos');
    const elTel = escenario.querySelector('#eb-telemetria');
    const elFin = pie.querySelector('#eb-accion-final');

    const pintarHitos = () => {
      if (!elHitos) return;
      elHitos.innerHTML = hitos.map((h) => `
        <div class="eb-hito ${h.est}">
          <span class="eb-hito-marca">${h.est === 'hecho' ? IC.check : ''}</span>
          <div class="eb-hito-cuerpo">
            <span>${esc(h.txt)}</span>
            ${h.det ? `<small>${esc(h.det)}</small>` : ''}
          </div>
        </div>`).join('');
    };
    pintarHitos();

    const registrarTelemetria = (linea) => {
      if (!elTel || !linea) return;
      const d = document.createElement('div');
      d.className = 'eb-tel-linea';
      d.textContent = linea;
      elTel.prepend(d);
      while (elTel.children.length > 4) elTel.lastChild.remove();
    };

    const animarProgreso = () => {
      const diff = pctMeta - pctVisual;
      pctVisual += diff * 0.065;
      if (Math.abs(diff) < 0.06) pctVisual = pctMeta;
      const entero = Math.min(100, Math.max(0, Math.round(pctVisual)));
      if (elNum) elNum.textContent = String(entero).padStart(2, '0');
      if (elBarra) elBarra.style.width = `${Math.max(2, pctVisual).toFixed(2)}%`;
      rafProgreso = requestAnimationFrame(animarProgreso);
    };
    rafProgreso = requestAnimationFrame(animarProgreso);

    try {
      pctMeta = 24;

      if (esInstalacionVirgen) {
        const nivel = pref('nivelControlDelegado', 'autonomo_proyecto');
        await aplicarNivelControlDelegado(nivel);
        hitos[0].det = NIVELES_CONTROL_DELEGADO.find(x => x.id === nivel)?.nombre || 'Autónomo';
      } else {
        hitos[0].det = 'Se conservan los permisos de chats y flujos';
      }
      hitos[0].est = 'hecho';
      hitos[1].est = 'activo';
      pintarHitos();
      registrarTelemetria(hitos[0].det);

      pctMeta = 54;
      if (elTit) elTit.textContent = 'Escaneando e importando harnesses…';
      barrido = await invoke('barrido_importacion', { proveedor: null }).catch(() => ({}));
      const ch = barrido?.chats || {}, eco = barrido?.ecosistema || {}, sk = barrido?.skills || {};
      const resumenFuentes = [
        ch.claude ? `Claude (${ch.claude})` : '',
        ch.codex ? `Codex (${ch.codex})` : '',
        ch.antigravity_total ? `Antigravity (${ch.antigravity_total})` : '',
        ch.opencode_total ? `OpenCode (${ch.opencode_total})` : '',
        ch.vscode_total ? `VS Code (${ch.vscode_total})` : '',
        eco.cursor?.proyectos ? `Cursor (${eco.cursor.proyectos})` : '',
      ].filter(Boolean).join(' · ');
      if (resumenFuentes) registrarTelemetria(resumenFuentes);

      const yaMcp = new Set((integ().mcp || []).map((m) => m.nombre));
      const actualesMcp = [...(integ().mcp || [])];
      for (const m of barrido?.mcps || []) {
        if (yaMcp.has(m.nombre)) continue;
        const spec = m.proveedor === 'claude' ? { origen: m.nombre } : (m.url ? { url: m.url } : { command: m.command, args: m.args || [] });
        actualesMcp.push(entradaMcpNueva({ nombre: m.nombre, spec }));
        yaMcp.add(m.nombre);
      }
      fijarPref('integraciones', { ...integ(), mcp: actualesMcp });

      const impRes = await invoke('importar_seleccion', {
        opciones: {
          soloNuevas: true,
          importarChatsAntigravity: true,
          importarOpenCode: true,
          importarVSCode: true,
          sincronizarSkills: true,
          sincronizarAgentes: true,
          instalarGestor: true,
          cwd: pref('carpetaInicio', '') || null,
        },
      });
      await new Promise((r) => setTimeout(r, 1800));

      hitos[1].est = 'hecho';
      hitos[1].det = resumenFuentes || `${impRes?.chatsImportados || 0} conversaciones unificadas`;
      hitos[2].est = 'activo';
      pintarHitos();

      pctMeta = 78;
      if (elTit) elTit.textContent = 'Sincronizando skills universales…';
      registrarTelemetria(`${sk.total_unicas || 0} skills · ${actualesMcp.length} servidores MCP enlazados`);

      hitos[2].est = 'hecho';
      hitos[2].det = `${sk.total_unicas || 0} skills activas`;
      hitos[3].est = 'activo';
      pintarHitos();

      pctMeta = 92;
      let proyectoInicial;
      let resumen = 'Tus pestañas y proyectos conservan su organización.';
      if (esInstalacionVirgen) {
        fijarPref('ocultarTemporales', true);
        fijarPref('seccionProyectosAbierta', false);
        const inv = await invoke('inventario_espacio_trabajo', { raiz: pref('carpetaInicio', '') || null }).catch(() => ({ proyectos: [] }));
        if (elTit) elTit.textContent = `${nomAgente} organizando tus proyectos…`;
        const plan = await organizarEspacioConPrimerAgente(inv, (det) => {
          if (elSub) elSub.textContent = det;
          registrarTelemetria(det);
        });

        const favsFinales = Array.isArray(plan.favoritos) && plan.favoritos.length
          ? [...new Set([...pref('favCarpetas', []), ...plan.favoritos])].slice(0, 4)
          : pref('favCarpetas', []);
        if (favsFinales.length) fijarPref('favCarpetas', favsFinales);

        const colPrevRaw = pref('colapsados', []);
        const colPrev = Array.isArray(colPrevRaw)
          ? colPrevRaw
          : (colPrevRaw && typeof colPrevRaw === 'object' ? Object.keys(colPrevRaw).filter((k) => colPrevRaw[k]) : []);
        const colSet = new Set(colPrev.filter((r) => typeof r === 'string' && r));
        for (const p of (inv?.proyectos || [])) {
          if (p.ruta && p.ruta !== favsFinales[0]) colSet.add(p.ruta);
        }
        if (favsFinales[0]) colSet.delete(favsFinales[0]);
        fijarPref('colapsados', [...colSet]);
        if (favsFinales[0]) {
          const expPrevRaw = pref('expandidos', []);
          const expPrev = Array.isArray(expPrevRaw)
            ? expPrevRaw
            : (expPrevRaw && typeof expPrevRaw === 'object' ? Object.keys(expPrevRaw).filter((k) => expPrevRaw[k]) : []);
          const expSet = new Set(expPrev.filter((r) => typeof r === 'string' && r));
          expSet.add(favsFinales[0]);
          fijarPref('expandidos', [...expSet]);
        }

        proyectoInicial = favsFinales[0] || plan.carpetaPrincipal || pref('carpetaInicio', '') || E.home;
        if (!pref('carpetaInicio', '')) fijarPref('carpetaInicio', proyectoInicial);
        if (!pref('proveedor', '') || !disp.includes(pref('proveedor', ''))) fijarPref('proveedor', llaveAgente);
        if (E.datos.skin === undefined) fijarPref('skin', 'prettycode');
        if (E.datos.translucidez === undefined) fijarPref('translucidez', 0.6);
        fijarPref('onboardingCompletado', true);
        resumen = plan.resumen || `Favoritos estructurados por ${plan.via}`;
        E.nuevoUsuario = false;
      }
      fijarPref('proveedoresBarridos', disp);

      await cargarConversaciones({ soloNuevas: true });
      SK.lista = [];
      await recargarChats();
      if (typeof sincronizarColoresProyectos === 'function') sincronizarColoresProyectos();
      if (typeof actualizarInsigniaNuevoChat === 'function') actualizarInsigniaNuevoChat();
      pintarLateral();

      hitos[3].est = 'hecho';
      hitos[3].det = resumen;
      pintarHitos();

      cancelAnimationFrame(rafProgreso);
      rafProgreso = 0;
      elNum.textContent = '100';
      elBarra.style.width = '100%';
      ensamblajeListo = true;
      if (elTit) elTit.textContent = 'Tu espacio está listo';
      if (elSub) elSub.textContent = resumen;
      elFin.classList.remove('oculto');
      if (document.activeElement === raiz) elFin.querySelector('button').focus();

      await new Promise((r) => {
        resolverEntradaEspacio = r;
        setTimeout(r, 4200);
      });

      if (esInstalacionVirgen && ![...E.hilos.values()].some(h => !h.efimero)) {
        nuevoHilo(proyectoInicial.replace(/^~/, E.home), { proveedor: llaveAgente });
      }
      pintarTiras();
      await destruirEstudio();
    } catch (err) {
      ensamblando = false;
      raiz.classList.remove('en-ensamblaje');
      modoCanvas.fase = 'estudio';
      if (rafProgreso) { cancelAnimationFrame(rafProgreso); rafProgreso = 0; }
      tostada(`No se completó el ensamblaje: ${err}`, 6000);
      paso = 2;
      pintar();
    }
  };

  raiz.onclick = async (e) => {
    const navCine = e.target.closest('[data-eb-nav-cine]');
    if (navCine) {
      activarToma(tomaActual + (+navCine.dataset.ebNavCine || 1));
      iniciarCicloCine(9000);
      return;
    }

    const pt = e.target.closest('[data-eb-toma]');
    if (pt) {
      activarToma(+pt.dataset.ebToma);
      iniciarCicloCine(9000);
      return;
    }

    if (e.target.closest('[data-eb="entrar-espacio"]') && ensamblajeListo) {
      resolverEntradaEspacio?.();
      return;
    }

    if (ensamblando) return;

    const selectorTerminal = e.target.closest('[data-eb="menu-terminal"]');
    if (selectorTerminal) {
      const nombre = selectorTerminal.closest('.eb-term-split').querySelector('.eb-ts-main span');
      abrirMenuTerminales(e, () => {
        nombre.textContent = nombreTerminalActiva();
        selectorTerminal.focus();
      });
      const opciones = [...document.querySelectorAll('#menu .m-item')];
      opciones.forEach((opcion, i) => {
        opcion.classList.add('eb-terminal');
        opcion.setAttribute('role', 'menuitem');
        opcion.onkeydown = (ev) => {
          if (!['Escape', 'Tab', 'ArrowDown', 'ArrowUp'].includes(ev.key)) return;
          ev.stopPropagation();
          ev.preventDefault();
          if (ev.key === 'Escape' || ev.key === 'Tab') {
            cerrarMenu();
            selectorTerminal.focus();
          } else {
            opciones.at((i + (ev.key === 'ArrowDown' ? 1 : -1)) % opciones.length).focus();
          }
        };
      });
      opciones[0]?.focus();
      return;
    }

    const termBtn = e.target.closest('[data-eb-term]');
    if (termBtn) {
      fijarPref('terminalPreferida', termBtn.dataset.ebTerm);
      return pintar();
    }

    const navPaso = e.target.closest('[data-eb-paso]');
    if (navPaso) {
      const dest = +navPaso.dataset.ebPaso;
      if (dest <= maxDesbloqueado) { paso = dest; pintar(); }
      return;
    }

    const skinBtn = e.target.closest('[data-eb-skin]');
    if (skinBtn) {
      fijarPref('skin', skinBtn.dataset.ebSkin);
      aplicarSkin(skinBtn.dataset.ebSkin);
      return pintar();
    }

    const nivBtn = e.target.closest('[data-eb-nivel]');
    if (nivBtn) {
      await aplicarNivelControlDelegado(nivBtn.dataset.ebNivel);
      return pintar();
    }

    const cpBtn = e.target.closest('[data-eb-copiar]');
    if (cpBtn) {
      navigator.clipboard?.writeText(cpBtn.dataset.ebCopiar);
      return tostada('Comando copiado');
    }

    const cjProv = e.target.closest('[data-eb-cajon-prov]');
    if (cjProv) {
      const k = cjProv.dataset.ebCajonProv;
      confirmacion.textContent = '';
      delete mensajeVerif[`prov:${k}`];
      cajonProv = cajonProv === k ? null : k;
      return pintar(`[data-eb-cajon-prov="${k}"]`);
    }

    const guiaBtn = e.target.closest('[data-eb-guia]');
    if (guiaBtn) {
      const k = guiaBtn.dataset.ebGuia;
      fijarPref('primerAgenteVinculado', k);
      fijarPref('proveedor', k);
      if (typeof actualizarInsigniaNuevoChat === 'function') actualizarInsigniaNuevoChat();
      return pintar();
    }

    const desvProv = e.target.closest('[data-eb-desvincular-prov]');
    if (desvProv) {
      const k = desvProv.dataset.ebDesvincularProv;
      const llavePref = k === 'claude' ? 'provClaude' : k === 'codex' ? 'provCodex' : 'provGemini';
      fijarPref(llavePref, false);
      if (k === 'claude' && pref('perfilClaude', 'suscripcion') === 'api') {
        await invoke('secreto_borrar', { clave: 'api:anthropic' }).catch(() => {});
        fijarPref('perfilClaude', 'suscripcion');
      }
      confirmacion.textContent = '';
      delete mensajeVerif[`prov:${k}`];
      await detectarProveedores();
      if (pref('primerAgenteVinculado', '') === k) {
        const rest = provDisponibles()[0] || '';
        fijarPref('primerAgenteVinculado', rest);
        if (rest) fijarPref('proveedor', rest);
      }
      return pintar();
    }

    const termLogin = e.target.closest('[data-eb-login-term]');
    if (termLogin) {
      const cmd = termLogin.dataset.ebLoginTerm;
      const prov = cmd.startsWith('codex') ? 'codex' : 'claude';
      const usada = await llamar('abrir_iterm', {
        cwd: E.home,
        id: null,
        archivo: null,
        proveedor: prov,
        terminal: idTerminalActiva(),
        comando: cmd,
      }).catch(() => null);
      if (usada) {
        mensajeVerif[`prov:${prov}`] = { ok: true, txt: `Completa «${cmd}» en ${usada} y pulsa «Verificar y vincular».` };
      }
      return pintar();
    }

    const verifProv = e.target.closest('[data-eb-verificar-prov]');
    if (verifProv) {
      const k = verifProv.dataset.ebVerificarProv;
      verifProv.disabled = true;
      verifProv.textContent = 'Verificando…';
      await detectarProveedores();
      if (k === 'claude') {
        if (!E.proveedores?.claude?.instalado) {
          mensajeVerif['prov:claude'] = { ok: false, txt: 'No se encontró Claude Code instalado.' };
        } else if (!E.proveedores?.claude?.autenticado) {
          mensajeVerif['prov:claude'] = { ok: false, txt: 'Inicia sesión con «claude login» primero o guarda una API key abajo.' };
        } else {
          fijarPref('provClaude', true);
          fijarPref('perfilClaude', 'suscripcion');
          if (!pref('primerAgenteVinculado', '')) { fijarPref('primerAgenteVinculado', 'claude'); fijarPref('proveedor', 'claude'); }
          await detectarProveedores();
          confirmarVinculo('prov', 'claude', `Claude Code verificado (${E.proveedores.claude.version?.split('\n')[0] || 'CLI autenticada'}).`);
        }
      } else if (k === 'codex') {
        if (!E.proveedores?.codex?.instalado) {
          mensajeVerif['prov:codex'] = { ok: false, txt: 'No se encontró Codex instalado.' };
        } else {
          const r = await invoke('codex_leer', { metodo: 'model/list', params: {} }).catch((err) => ({ _err: String(err) }));
          const ms = (r?.data || r?.models || []).filter((m) => !m.hidden);
          if (r?._err && !ms.length) {
            mensajeVerif['prov:codex'] = { ok: false, txt: `Inicia sesión con «codex login» primero: ${r._err}` };
          } else {
            fijarPref('provCodex', true);
            if (!pref('primerAgenteVinculado', '')) { fijarPref('primerAgenteVinculado', 'codex'); fijarPref('proveedor', 'codex'); }
            await detectarProveedores();
            confirmarVinculo('prov', 'codex', `Codex verificado · ${ms.length || 'múltiples'} modelos activos.`);
          }
        }
      } else if (k === 'gemini') {
        const c = await invoke('gemini_cuenta').catch(() => null);
        if (c) E.cuentaGemini = c;
        if (!E.cuentaGemini?.tipo) {
          mensajeVerif['prov:gemini'] = { ok: false, txt: 'Autoriza tu cuenta Google primero.' };
        } else {
          fijarPref('provGemini', true);
          if (!pref('primerAgenteVinculado', '')) { fijarPref('primerAgenteVinculado', 'gemini'); fijarPref('proveedor', 'gemini'); }
          await detectarProveedores();
          confirmarVinculo('prov', 'gemini', `Cuenta Google verificada${E.cuentaGemini.plan ? ` · ${E.cuentaGemini.plan}` : ''}.`);
        }
      }
      return pintar();
    }

    const apiBtn = e.target.closest('[data-eb-guardar-api]');
    if (apiBtn) {
      const val = escenario.querySelector('#eb-inp-api-claude')?.value?.trim() || '';
      if (!val) {
        mensajeVerif['prov:claude'] = { ok: false, txt: 'Introduce una API key válida.' };
        return pintar();
      }
      apiBtn.disabled = true;
      try {
        await invoke('secreto_guardar', { clave: 'api:anthropic', valor: val });
        fijarPref('perfilClaude', 'api');
        fijarPref('provClaude', true);
        if (!pref('primerAgenteVinculado', '')) { fijarPref('primerAgenteVinculado', 'claude'); fijarPref('proveedor', 'claude'); }
        await detectarProveedores();
        confirmarVinculo('prov', 'claude', 'API key cifrada en Llavero y motor vinculado.');
      } catch (err) {
        mensajeVerif['prov:claude'] = { ok: false, txt: String(err) };
      }
      return pintar();
    }

    const oauthGg = e.target.closest('[data-eb-oauth-google]');
    if (oauthGg) {
      oauthGg.disabled = true;
      oauthGg.textContent = 'Abriendo navegador…';
      if (E.cuentaGemini?.harness === 'antigravity' && typeof entrarAntigravity === 'function') await entrarAntigravity();
      else await invoke('gemini_entrar_google').catch((err) => { mensajeVerif['prov:gemini'] = { ok: false, txt: String(err) }; });
      const c = await invoke('gemini_cuenta').catch(() => null);
      if (c) E.cuentaGemini = c;
      if (E.cuentaGemini?.tipo) {
        fijarPref('provGemini', true);
        if (!pref('primerAgenteVinculado', '')) { fijarPref('primerAgenteVinculado', 'gemini'); fijarPref('proveedor', 'gemini'); }
        await detectarProveedores();
        confirmarVinculo('prov', 'gemini', 'Cuenta Google vinculada.');
      }
      return pintar();
    }

    const cjSis = e.target.closest('[data-eb-cajon-sis]');
    if (cjSis) {
      const k = cjSis.dataset.ebCajonSis;
      confirmacion.textContent = '';
      delete mensajeVerif[`sis:${k}`];
      cajonSis = cajonSis === k ? null : k;
      return pintar(`[data-eb-cajon-sis="${k}"]`);
    }

    const desvSis = e.target.closest('[data-eb-desvincular-sis]');
    if (desvSis) {
      const k = desvSis.dataset.ebDesvincularSis;
      fijarInteg(k, { activa: false });
      await invoke('secreto_borrar', { clave: `int:${k}` }).catch(() => {});
      confirmacion.textContent = '';
      delete mensajeVerif[`sis:${k}`];
      return pintar();
    }

    const fjTerm = e.target.closest('[data-eb-forja-term]');
    if (fjTerm) {
      const forja = fjTerm.dataset.ebForjaTerm;
      const hostGl = escenario.querySelector('#eb-url-gitlab')?.value?.trim() || null;
      if (forja === 'gitlab' && hostGl) fijarInteg('gitlab', { url: hostGl });
      const usada = await invoke('forja_login_terminal', {
        forja,
        host: forja === 'gitlab' ? hostGl : null,
        terminal: idTerminalActiva(),
      }).catch((err) => { tostada(String(err), 5000); return null; });
      if (usada) {
        mensajeVerif[`sis:${forja}`] = { ok: true, txt: `Completa el acceso en ${usada} y pulsa «Verificar».` };
      }
      return pintar();
    }

    const vincForja = e.target.closest('[data-eb-vinc-forja]');
    if (vincForja) {
      const forja = vincForja.dataset.ebVincForja;
      vincForja.disabled = true;
      vincForja.textContent = 'Verificando…';
      const hostGl = escenario.querySelector('#eb-url-gitlab')?.value?.trim() || 'https://gitlab.com';
      if (forja === 'gitlab') fijarInteg('gitlab', { url: hostGl });
      const fj = await invoke('forjas_estado', { cwd: pref('carpetaInicio', '') || null, forzar: true }).catch(() => ({}));
      const info = fj?.[forja] || {};
      if (info.autenticado) {
        fijarInteg(forja, { activa: true, enChats: true });
        confirmarVinculo('sis', forja, `${forja === 'github' ? 'GitHub' : 'GitLab'} · Vinculado como @${info.cuenta || forja}.`);
      } else {
        mensajeVerif[`sis:${forja}`] = { ok: false, txt: `No hay sesión activa en ${forja === 'github' ? 'gh' : 'glab'}.` };
      }
      return pintar();
    }

    const patBtn = e.target.closest('[data-eb-pat]');
    if (patBtn) {
      const forja = patBtn.dataset.ebPat;
      const val = escenario.querySelector(`#eb-pat-${forja}`)?.value?.trim() || '';
      if (!val) {
        mensajeVerif[`sis:${forja}`] = { ok: false, txt: 'Pega un token válido.' };
        return pintar();
      }
      const hostGl = escenario.querySelector('#eb-url-gitlab')?.value?.trim() || 'https://gitlab.com';
      try {
        await invoke('secreto_guardar', { clave: `int:${forja}`, valor: val });
        fijarInteg(forja, { activa: true, enChats: true, ...(forja === 'gitlab' ? { url: hostGl } : {}) });
        await invoke('forjas_estado', { cwd: null, forzar: true }).catch(() => {});
        confirmarVinculo('sis', forja, `${forja === 'github' ? 'GitHub' : 'GitLab'} · Token cifrado en Llavero y sistema vinculado.`);
      } catch (err) {
        mensajeVerif[`sis:${forja}`] = { ok: false, txt: String(err) };
      }
      return pintar();
    }

    const btnPermAj = e.target.closest('[data-eb-perm-ajustes]');
    if (btnPermAj) {
      await invoke('permisos_abrir_ajustes', { seccion: btnPermAj.dataset.ebPermAjustes }).catch(() => {});
      return;
    }

    const acc = e.target.closest('[data-eb]')?.dataset.eb;
    if (!acc) return;

    if (acc === 'cerrar-estudio' && !esInstalacionVirgen) return destruirEstudio();
    if (acc === 'solicitar-permisos') {
      if (typeof solicitarPaqueteCompletoPermisosMac === 'function') {
        permisos = await solicitarPaqueteCompletoPermisosMac(({ estado }) => {
          if (estado) { permisos = estado; pintar(); }
        });
      } else {
        permisos = await invoke('permisos_sistema_verificar', { solicitar: true, solo: null }).catch(() => permisos);
      }
      if (permisos?.denegados?.length) {
        const secDen = permisos.items?.find((i) => !i.concedido && i.estado === 'denied')?.seccion_ajustes || 'privacidad';
        await invoke('permisos_abrir_ajustes', { seccion: secDen }).catch(() => {});
      }
      return pintar();
    }
    if (acc === 'refrescar-provs') return pintar();
    if (acc === 'avanzar-1') {
      if (!permisosBaseListos()) return;
      const nom = escenario.querySelector('#eb-nombre')?.value?.trim() || '';
      if (nom) fijarPref('perfil', { ...pref('perfil', {}), nombre: nom });
      if (esInstalacionVirgen && !E._bovedaOnbMostrado && typeof abrirFlujoOnboardingBoveda === 'function') {
        E._bovedaOnbMostrado = true;
        await abrirFlujoOnboardingBoveda({ desdeOnboarding: true }).catch(() => {});
      }
      maxDesbloqueado = Math.max(maxDesbloqueado, 1);
      paso = 1;
      return pintar();
    }
    if (acc === 'avanzar-2') {
      if (!Object.values(proveedoresVinculadosMap()).some(Boolean)) return;
      maxDesbloqueado = Math.max(maxDesbloqueado, 2);
      paso = 2;
      return pintar();
    }
    if (acc === 'restaurar-respaldo') {
      const ok = await abrirSelectorRecuperarIndeev();
      if (ok) {
        E.nuevoUsuario = false;
        fijarPref('onboardingCompletado', true);
        await destruirEstudio();
      } else {
        pie.querySelector('[data-eb="restaurar-respaldo"]')?.focus();
      }
      return;
    }
    if (acc === 'iniciar-ensamblaje') {
      return ejecutarEnsamblaje();
    }
  };

  await pintar();
}

function leerOpcionesFormularioImportacion(contenedor, barrido) {
  return {
    impAgy: !!contenedor.querySelector('#imp-agy')?.checked,
    impOc: contenedor.querySelector('#imp-opencode') ? !!contenedor.querySelector('#imp-opencode').checked : false,
    impVsc: contenedor.querySelector('#imp-vscode') ? !!contenedor.querySelector('#imp-vscode').checked : false,
    impSk: !!contenedor.querySelector('#imp-skills')?.checked,
    impAg: contenedor.querySelector('#imp-agentes') ? !!contenedor.querySelector('#imp-agentes').checked : !!contenedor.querySelector('#imp-skills')?.checked,
    impGs: !!contenedor.querySelector('#imp-gestor')?.checked,
    mcpsSel: [...contenedor.querySelectorAll('[data-imp-mcp]:checked')].map((el) => (barrido?.mcps || [])[+el.dataset.impMcp]).filter(Boolean),
  };
}

async function ejecutarImportacionDesdeFormulario(contenedor, barrido) {
  const op = contenedor._opcionesPreleidas || leerOpcionesFormularioImportacion(contenedor, barrido);
  delete contenedor._opcionesPreleidas;

  if (op.mcpsSel.length) {
    const actuales = [...(integ().mcp || [])];
    const nombres = new Set(actuales.map((m) => m.nombre));
    for (const m of op.mcpsSel) {
      if (nombres.has(m.nombre)) continue;
      const spec = m.proveedor === 'claude' ? { origen: m.nombre } : (m.url ? { url: m.url } : { command: m.command, args: m.args || [] });
      actuales.push(entradaMcpNueva({ nombre: m.nombre, spec }));
    }
    fijarPref('integraciones', { ...integ(), mcp: actuales });
  }

  return invoke('importar_seleccion', {
    opciones: {
      importarChatsAntigravity: op.impAgy,
      importarOpenCode: op.impOc,
      importarVSCode: op.impVsc,
      sincronizarSkills: op.impSk,
      sincronizarAgentes: op.impAg,
      instalarGestor: op.impGs,
      cwd: pref('carpetaInicio', '') || null,
    },
  }).catch((e) => { tostada(String(e), 5000); return null; });
}

async function barridoAlIntegrarProveedor(prov, { silenciosoSiVacio = true } = {}) {
  const b = await invoke('barrido_importacion', { proveedor: prov }).catch(() => null);
  if (!b) return;
  const yaMcp = new Set((integ().mcp || []).map((m) => m.nombre));
  const mcpsNuevos = (b.mcps || []).filter((m) => !yaMcp.has(m.nombre));
  const agyNuevos = prov === 'gemini' ? (b.chats?.antigravity_nuevos || []).length : 0;
  const nChatsNativos = prov === 'claude' ? (b.chats?.claude || 0) : prov === 'codex' ? (b.chats?.codex || 0) : 0;
  const nSkills = b.skills?.[prov] || 0;
  const nAgentes = (b.agentes || []).length;

  const marcados = new Set(pref('proveedoresBarridos', []));
  marcados.add(prov);
  fijarPref('proveedoresBarridos', [...marcados]);

  const hayCosas = agyNuevos > 0 || nSkills > 0 || nAgentes > 0 || mcpsNuevos.length > 0 || (!silenciosoSiVacio && nChatsNativos > 0);
  if (!hayCosas) {
    if (!silenciosoSiVacio) tostada(`No encontré elementos pendientes por importar de ${PROV[prov]?.nombre || prov}`);
    return;
  }

  const nom = PROV[prov]?.nombre || prov;
  const d = abrirModal(`Importar desde ${nom}`, `
    <p class="ayuda">Hice un barrido de <b>${esc(nom)}</b> en tu Mac. Elige qué quieres incorporar y sincronizar con el resto de proveedores:</p>
    <div class="wz-lista-imp">
      ${nChatsNativos ? `<label class="wz-check"><input type="checkbox" checked disabled><div><b>${nChatsNativos} chats de ${esc(nom)}</b><small>Ya visibles automáticamente en tu barra lateral.</small></div></label>` : ''}
      ${prov === 'gemini' && agyNuevos ? `<label class="wz-check"><input type="checkbox" id="imp-agy" checked><div><b>${agyNuevos} conversaciones de Antigravity</b><small>Importarlas al diario unificado para abrirlas y continuarlas aquí.</small></div></label>` : ''}
      ${nSkills ? `<label class="wz-check"><input type="checkbox" id="imp-skills" checked><div><b>${nSkills} skills de ${esc(nom)}</b><small>Tropicalizarlas y sincronizarlas automáticamente con los demás proveedores.</small></div></label>` : ''}
      ${nAgentes ? `<label class="wz-check"><input type="checkbox" id="imp-agentes" checked><div><b>${nAgentes} agentes personalizados</b><small>Disponibilizarlos en los demás proveedores.</small></div></label>` : ''}
      <label class="wz-check"><input type="checkbox" id="imp-gestor" checked><div><b>Instalar skill de control de indeev-code en ${esc(nom)}</b><small>Habilita el visor integrado, ramas on-demand y flujos para este proveedor.</small></div></label>
      ${mcpsNuevos.length ? `<div class="wz-sub"><b>Servidores MCP detectados en ${esc(nom)}</b>${mcpsNuevos.map((m, i) => `<label class="wz-check mini"><input type="checkbox" data-imp-mcp="${i}" checked><div><b>${esc(m.nombre)}</b><small>${esc(m.command || m.url || '')}</small></div></label>`).join('')}</div>` : ''}
    </div>
    <div class="d-botones"><button type="button" class="boton" data-m-cerrar2="1">Ahora no</button><button type="button" class="boton primario" id="b-imp-ok">Importar selección</button></div>`, (el) => {
    el.querySelector('[data-m-cerrar2]').onclick = cerrarModal;
    el.querySelector('#b-imp-ok').onclick = async (ev) => {
      ev.target.disabled = true; ev.target.textContent = 'Importando…';
      await ejecutarImportacionDesdeFormulario(el, { ...b, mcps: mcpsNuevos });
      cerrarModal();
      await cargarConversaciones();
      SK.lista = [];
      await recargarChats();
      tostada(`Elementos de ${nom} importados y sincronizados`);
    };
  });
  return d;
}

function revisarProveedoresRecienIntegrados() {
  if (!pref('onboardingCompletado', false)) return;
  const vistos = new Set(pref('proveedoresBarridos', []));
  for (const k of provDisponibles()) {
    if (!vistos.has(k)) {
      barridoAlIntegrarProveedor(k, { silenciosoSiVacio: true });
      break;
    }
  }
}

async function recargarEstadoTrasRestaurar() {
  const i = await llamar('inicio').catch(() => null);
  if (i?.datos) {
    E.datos = Object.assign({}, i.datos);
    aplicarSkin(pref('skin', 'prettycode'));
    aplicarEscala();
  }
  if (i?.conversaciones && typeof hidratarConversaciones === 'function') {
    hidratarConversaciones(i.conversaciones);
  } else if (typeof cargarConversaciones === 'function') {
    await cargarConversaciones();
  }
  SK.lista = [];
  if (typeof actualizarInsigniaNuevoChat === 'function') actualizarInsigniaNuevoChat();
  await recargarChats();
  if (typeof pintarTiras === 'function') pintarTiras();
  if (typeof pintarFlujos === 'function') pintarFlujos();
}

async function exportarRespaldoIndeev() {
  try {
    tostada('Empaquetando estructura, flujos, configuraciones y skills…', 2600);
    const r = await invoke('respaldo_exportar', { destino: null });
    const c = r?.conteos || {};
    tostada(`Respaldo guardado en ${corta(r.ruta)} (${c.flujos || 0} flujos · ${c.favoritos || 0} favoritos · ${c.conversaciones || 0} convs · ${c.skills || 0} skills)`, 6000);
    return r;
  } catch (err) {
    tostada(`No se pudo exportar el respaldo: ${err}`, 6000);
    return null;
  }
}

async function confirmarYRestaurarIndeev(ruta) {
  if (!ruta) return false;
  let info;
  try {
    info = await invoke('respaldo_inspeccionar', { ruta });
  } catch (err) {
    tostada(String(err), 6000);
    return false;
  }
  const c = info?.conteos || {};
  const nombresFlujos = (c.nombresFlujos || []).length ? `\n• Flujos: ${(c.nombresFlujos || []).join(', ')}` : '';
  const notaHome = info.homeOrigen && info.homeOrigen !== E.home
    ? `\n• Rutas adaptadas automáticamente desde ${info.homeOrigen} → ${E.home}`
    : '';
  const resp = await dialogo({
    titulo: 'Recuperar instalación de indeev-code',
    texto: `Origen: ${corta(info.ruta)}\n• ${c.flujos || 0} flujos, ${c.favoritos || 0} carpetas favoritas, ${c.coloresProyecto || 0} colores de proyecto\n• ${c.conversaciones || 0} conversaciones híbridas (${c.diarios || 0} diarios) y ${c.skills || 0} skills${nombresFlujos}${notaHome}\n\n¿Cómo deseas aplicar esta estructura?`,
    botones: [
      { texto: 'Cancelar', valor: null },
      { texto: 'Reemplazar actual', valor: 'reemplazar' },
      { texto: 'Combinar sin perder nada', valor: 'combinar', clase: 'primario' },
    ],
  });
  if (!resp?.boton) return false;
  try {
    const r = await invoke('respaldo_restaurar', { ruta, reemplazar: resp.boton === 'reemplazar' });
    await recargarEstadoTrasRestaurar();
    tostada(`Estructura recuperada: ${r.flujosRestaurados || 0} flujos, ${r.favoritosRestaurados || 0} favoritos y ${r.conversacionesRestauradas || 0} conversaciones`, 6000);
    return true;
  } catch (err) {
    tostada(`Error al restaurar: ${err}`, 6000);
    return false;
  }
}

async function abrirSelectorRecuperarIndeev() {
  const detectados = await invoke('barrido_importacion', { proveedor: null })
    .then((b) => b?.respaldos_indeev || [])
    .catch(() => []);
  const textoDet = detectados.length
    ? `Encontré ${detectados.length} respaldo(s) en este Mac (${corta(detectados[0].ruta)}). Puedes elegir un paquete .indeev.tar.gz o apuntar directo a la carpeta Application Support/indeev-code de otro disco o Time Machine.`
    : 'Elige un paquete .indeev.tar.gz exportado desde otro indeev-code, o selecciona la carpeta Application Support/indeev-code de otro Mac / Time Machine.';
  const botones = [
    { texto: 'Cancelar', valor: null },
    { texto: 'Carpeta indeev-code…', valor: 'carpeta' },
    { texto: 'Archivo .indeev.tar.gz…', valor: 'archivo', clase: 'primario' },
  ];
  if (detectados.length) {
    botones.splice(1, 0, { texto: `Usar ${detectados[0].etiqueta}`, valor: 'detectado' });
  }
  const sel = await dialogo({
    titulo: 'Recuperar estructura y flujos de otro indeev-code',
    texto: textoDet,
    botones,
  });
  if (!sel?.boton) return false;
  let ruta = null;
  if (sel.boton === 'detectado') ruta = detectados[0]?.ruta;
  else if (sel.boton === 'archivo') ruta = await llamar('elegir_archivo');
  else if (sel.boton === 'carpeta') ruta = await llamar('elegir_carpeta');
  if (!ruta) return false;
  return confirmarYRestaurarIndeev(ruta);
}
