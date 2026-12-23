/* Bóveda, dispositivos y recuperación. */

const IC_AUTH = {
  escudo: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M8 1.8 2.8 4v4.1c0 3.4 2.2 5.5 5.2 6.4 3-.9 5.2-3 5.2-6.4V4L8 1.8Z"/><path d="m5.7 8.1 1.6 1.6 3.1-3.2"/></svg>',
  candado: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><rect x="3.2" y="7.2" width="9.6" height="6.8" rx="1.8"/><path d="M5.2 7.2V5.1a2.8 2.8 0 0 1 5.6 0v2.1"/></svg>',
  llave: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><circle cx="5.5" cy="8.5" r="2.8"/><path d="M8.1 7.5 13.5 3v2.4M11.4 4.8l1.6 1.5"/></svg>',
};

const AUTH_UI = {
  estado: null,
  daemon: null,
  ultimoInputTs: Date.now(),
  timerInactividad: 0,
  hidratadoCompleto: null,
  recargaSolicitada: false,
  ultimaCompactacion: '',
};

function activarFocusTrap(contenedor, alEscape = null) {
  if (!contenedor) return () => {};
  const selector = 'button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), summary, [tabindex]:not([tabindex="-1"])';
  const handler = (e) => {
    if (e.key === 'Escape' && typeof alEscape === 'function') {
      e.preventDefault();
      e.stopPropagation();
      alEscape();
      return;
    }
    if (e.key !== 'Tab') return;
    const nodos = [...contenedor.querySelectorAll(selector)].filter((el) =>
      el.offsetParent !== null && (el.matches('summary') || !el.closest('details:not([open])'))
    );

    if (contenedor.matches('.auth-dialogo, .vault-confirmacion')) {
      e.preventDefault();
      if (!nodos.length) return;
      const actual = nodos.indexOf(document.activeElement);
      const siguiente = actual < 0 ? 0 : actual + (e.shiftKey ? -1 : 1);
      nodos[(siguiente + nodos.length) % nodos.length].focus();
      return;
    }
    if (!nodos.length) return;
    const primero = nodos[0];
    const ultimo = nodos[nodos.length - 1];
    if (e.shiftKey && document.activeElement === primero) {
      e.preventDefault();
      ultimo.focus();
    } else if (!e.shiftKey && document.activeElement === ultimo) {
      e.preventDefault();
      primero.focus();
    }
  };
  contenedor.addEventListener('keydown', handler);
  return () => contenedor.removeEventListener('keydown', handler);
}

async function svgQrRecuperacion(codigoKit) {
  try {
    const svg = String((await invoke('auth_generar_qr_svg_cmd', { texto: codigoKit })) || '').trim();
    return /^<svg[\s>]/.test(svg) && !/<script|<foreignObject|\son\w+\s*=|javascript:/i.test(svg) ? svg : '';
  } catch {
    return '';
  }
}

const QR_NO_DISPONIBLE = '<p class="auth-kit-qr-falla">QR no disponible. Guarda el código en texto.</p>';

async function pintarQrKit(contenedor, codigoKit) {
  const caja = contenedor?.querySelector('.auth-kit-qr');
  if (!caja) return;
  const svg = await svgQrRecuperacion(codigoKit);
  caja.innerHTML = svg || QR_NO_DISPONIBLE;
}

function evaluarFortalezaClave(clave) {
  const s = String(clave || '');
  if (!s) return { nivel: 0, texto: 'Mínimo 8 caracteres', cls: '' };
  let pts = 0;
  if (s.length >= 8) pts++;
  if (s.length >= 12) pts++;
  if (/[A-Z]/.test(s) && /[a-z]/.test(s)) pts++;
  if (/\d/.test(s) || /[^A-Za-z0-9]/.test(s)) pts++;
  if (s.length < 8) return { nivel: 1, texto: `Faltan ${8 - s.length} caracteres`, cls: 'debil' };
  if (pts <= 2) return { nivel: 2, texto: 'Aceptable · Argon2id 64 MiB', cls: 'media' };
  if (pts === 3) return { nivel: 3, texto: 'Fuerte · Argon2id + AES-256-GCM', cls: 'fuerte' };
  return { nivel: 4, texto: 'Muy fuerte · Grado Bóveda PQ', cls: 'optima' };
}

async function guardarKitPdf(codigoKit) {
  try {
    if (await invoke('auth_guardar_kit_pdf_cmd', { codigoKit })) {
      tostada('PDF del kit guardado', 3600);
    }
  } catch (e) {
    tostada(String(e), 4800);
  }
}

function asegurarNodoPantallaBloqueo() {
  let el = document.getElementById('pantalla-bloqueo');
  if (el) return el;
  el = document.createElement('section');
  el.id = 'pantalla-bloqueo';
  el.className = 'auth-lock-overlay oculto';
  el.setAttribute('role', 'dialog');
  el.setAttribute('aria-modal', 'true');
  el.setAttribute('aria-label', 'Bóveda de indeev-code bloqueada');
  document.body.appendChild(el);
  return el;
}

const bovedaCorrupta = (st) => st?.motivoBloqueo === 'integridad_boveda_corrupta';
const bovedaDebeBloquear = (st) => !!(st?.bloqueada || bovedaCorrupta(st));

function inicializarEstadoAuthArranque(authEstado, hidratado = true) {
  const bloquear = bovedaDebeBloquear(authEstado);
  AUTH_UI.estado = authEstado || null;
  AUTH_UI.hidratadoCompleto = !!hidratado && !bloquear;

  if (bloquear) mostrarPantallaBloqueo(authEstado);
  else ocultarPantallaBloqueo();
  if (authEstado?.perfilPublico?.skin && typeof aplicarSkin === 'function') {
    aplicarSkin(authEstado.perfilPublico.skin);
  }
  configurarRelojAutoBloqueo();
  return bloquear;
}

function aislarContenidoSensible(bloqueado) {
  for (const sel of ['#lateral', '#principal', '#panel', '#visor', '#menu', '#velo']) {
    const nodo = document.querySelector(sel);
    if (nodo) nodo.inert = bloqueado;
  }
  if (!bloqueado) return;
  for (const x of E.hilos.values()) if (x.ventanaChat) acoplarChat(x, false);
  if (typeof cerrarAudioReunion === 'function') cerrarAudioReunion();
  if (typeof vaciarBandejaPermisos === 'function') vaciarBandejaPermisos();
  if (document.activeElement && !document.activeElement.closest?.('#pantalla-bloqueo, #dialogo.auth-recuperacion')) document.activeElement.blur?.();
  const panel = document.getElementById('panel');
  if (panel && (!panel.classList.contains('oculto') || (typeof VP !== 'undefined' && VP.html)) && typeof cerrarVista === 'function') cerrarVista();
  document.getElementById('visor-img')?.removeAttribute('src');
  ['visor', 'menu', 'velo', 'tostada'].forEach((id) => document.getElementById(id)?.classList.add('oculto'));
  document.getElementById('menu-select')?.remove();
  const entrada = document.getElementById('d-entrada');
  if (entrada) entrada.value = '';

  const dlg = document.getElementById('dialogo');
  if (dlg && !dlg.classList.contains('auth-dialogo')) {
    dlg.innerHTML = '';
    dlg.className = 'dialogo';
    document.getElementById('fondo-dialogo')?.classList.add('oculto');
  }
}

function configurarRelojAutoBloqueo() {
  clearInterval(AUTH_UI.timerInactividad);
  const mins = Number(AUTH_UI.estado?.autoBloqueoMin || 0);
  if (!mins || AUTH_UI.estado?.modoAuth !== 'protegido') return;
  AUTH_UI.timerInactividad = setInterval(() => {
    if (!AUTH_UI.estado || AUTH_UI.estado.bloqueada || AUTH_UI.estado.modoAuth !== 'protegido') return;
    const limiteMs = mins * 60 * 1000;
    if (Date.now() - AUTH_UI.ultimoInputTs >= limiteMs) {
      bloquearBovedaAhora();
    }
  }, 15000);
}

['mousemove', 'keydown', 'mousedown', 'touchstart'].forEach((evNom) => {
  window.addEventListener(evNom, () => { AUTH_UI.ultimoInputTs = Date.now(); }, { passive: true });
});

async function bloquearBovedaAhora() {
  if (AUTH_UI.estado?.modoAuth !== 'protegido') {
    return abrirFlujoOnboardingBoveda({ desdeAtajo: true });
  }

  AUTH_UI.estado = { ...AUTH_UI.estado, bloqueada: true };
  mostrarPantallaBloqueo(AUTH_UI.estado);
  try {
    const st = await invoke('auth_bloquear_cmd');
    AUTH_UI.estado = st;
    mostrarPantallaBloqueo(st);
  } catch (e) {
    const real = await invoke('auth_estado_cmd').catch(() => null);
    if (real?.bloqueada) return mostrarPantallaBloqueo(real);

    const err = document.getElementById('auth-lock-err');
    if (err) {
      err.textContent = `El núcleo no confirmó el bloqueo: ${e}`;
      err.classList.remove('oculto');
    }
  }
}

function mostrarPantallaBloqueo(estado) {
  AUTH_UI.estado = estado || AUTH_UI.estado;
  const st = AUTH_UI.estado || {};
  const el = asegurarNodoPantallaBloqueo();
  document.body.classList.add('boveda-bloqueada');
  if (typeof cerrarPopoverSaludContexto === 'function') cerrarPopoverSaludContexto();
  aislarContenidoSensible(true);

  const firma = JSON.stringify([st.motivoBloqueo || null, !!st.touchIdActivo, !!st.touchIdDisponible, !!st.ticket90dVigente, st.ticketDiasRestantes ?? null, st.politicaDaemon || null, st.perfilPublico?.nombre || null]);
  if (!el.classList.contains('oculto') && el.dataset.firma === firma) return;
  el.dataset.firma = firma;
  el.classList.remove('oculto');

  const alDesbloquearExitoso = async (nuevoEstado) => {
    AUTH_UI.estado = nuevoEstado;
    if (bovedaDebeBloquear(nuevoEstado)) return mostrarPantallaBloqueo(nuevoEstado);
    if (reanudarTrasDesbloqueo()) return;
    if (E.vista?.tipo === 'ajustes' && E._seccionAjustes === 'seguridad') {
      pintarAjustes('seguridad');
    }
    if (typeof seguirVoz === 'function') void seguirVoz();
    if (E.vista?.tipo === 'reuniones' && typeof mostrarReuniones === 'function') {
      mostrarReuniones({ reunionId: REUNIONES.ficha?.reunionId });
    }
  };

  if (bovedaCorrupta(st)) return pintarBovedaCorrupta(el, st, alDesbloquearExitoso);

  const puedeTouchId = !!(st.touchIdActivo && st.touchIdDisponible && st.ticket90dVigente);
  const etDaemon = st.politicaDaemon === 'cierre_hermetico'
    ? 'Cierre Hermético activo · procesos pausados'
    : 'Continuidad Segura activa · tareas previas protegidas en segundo plano';

  el.innerHTML = `
    <div class="auth-lock-card">
      <div class="auth-lock-icono">${IC_AUTH.escudo}</div>
      <div class="auth-lock-tit">
        <span class="auth-lock-kicker">Bóveda Criptográfica Local</span>
        <h2>${esc(st.perfilPublico?.nombre || 'indeev-code')}</h2>
        <p>${esc(etDaemon)}</p>
      </div>

      ${puedeTouchId ? `
        <button type="button" class="boton primario auth-btn-touchid" id="auth-lock-bio">
          ${IC.huella}
          <span>Desbloquear con Touch ID</span>
          <small>${st.ticketDiasRestantes}d restantes</small>
        </button>
        <div class="auth-sep-o"><span>o usa tu contraseña maestra</span></div>
      ` : (!st.ticket90dVigente && st.touchIdActivo ? `
        <div class="auth-aviso-ticket">Ingresa tu Contraseña Maestra una vez para renovar tu sesión de hardware por otros 90 días.</div>
      ` : '')}

      <form class="auth-lock-form" id="auth-lock-form">
        <label class="oculto-sr" for="auth-lock-pass">Contraseña maestra</label>
        <input id="auth-lock-pass" type="password" autocomplete="current-password" placeholder="Contraseña maestra…" required>
        <button type="submit" class="boton${puedeTouchId ? '' : ' primario'}">Desbloquear</button>
      </form>

      <div class="auth-lock-err oculto" id="auth-lock-err" role="alert"></div>

      <div class="auth-lock-pie">
        <button type="button" class="auth-link-btn" id="auth-lock-rec">¿Olvidaste tu contraseña o cambiaste de Mac? Usar Kit de Recuperación</button>
      </div>
    </div>
  `;

  if (el._limpiarTrap) el._limpiarTrap();
  el._limpiarTrap = activarFocusTrap(el);

  const mostrarErr = (msg) => {
    const errEl = el.querySelector('#auth-lock-err');
    if (!errEl) return;
    errEl.textContent = msg;
    errEl.classList.toggle('oculto', !msg);
  };

  el.querySelector('#auth-lock-bio')?.addEventListener('click', async (ev) => {
    const b = ev.currentTarget;
    b.disabled = true;
    mostrarErr('');
    try {
      const nuevo = await invoke('auth_desbloquear_biometria_cmd', { motivo: 'Desbloquear tu espacio en indeev-code' });
      await alDesbloquearExitoso(nuevo);
    } catch (err) {
      mostrarErr(String(err));
      b.disabled = false;
      el.querySelector('#auth-lock-pass')?.focus();
    }
  });

  el.querySelector('#auth-lock-form')?.addEventListener('submit', async (ev) => {
    ev.preventDefault();
    const inp = el.querySelector('#auth-lock-pass');
    const clave = inp?.value || '';
    if (!clave) return;
    inp.disabled = true;
    mostrarErr('');
    try {
      const nuevo = await invoke('auth_desbloquear_clave_cmd', { clave });
      inp.value = '';
      await alDesbloquearExitoso(nuevo);
    } catch (err) {
      inp.disabled = false;
      inp.select();
      mostrarErr(String(err));
    }
  });

  el.querySelector('#auth-lock-rec')?.addEventListener('click', (ev) => {
    abrirModalRecuperacionBoveda(alDesbloquearExitoso, ev.currentTarget);
  });

  requestAnimationFrame(() => {
    const foco = el.querySelector('#auth-lock-bio') || el.querySelector('#auth-lock-pass');
    foco?.focus();
  });
}

function pintarBovedaCorrupta(el, st, alDesbloquear) {
  const detalle = st.diagnostico || st.detalleBloqueo || st.motivoDetalle || '';
  el.innerHTML = `
    <div class="auth-lock-card auth-lock-corrupta">
      <div class="auth-lock-icono mal">${IC_DEV.alerta}</div>
      <div class="auth-lock-tit">
        <span class="auth-lock-kicker">Bóveda bloqueada por integridad</span>
        <h2>No se puede verificar tu bóveda</h2>
        <p>El archivo <code>boveda_meta.json</code> está dañado o fue modificado. indeev-code no abre nada hasta recuperarla.</p>
      </div>
      <dl class="auth-diag">
        <div><dt>Diagnóstico</dt><dd><code>integridad_boveda_corrupta</code></dd></div>
        ${detalle ? `<div><dt>Detalle</dt><dd>${esc(String(detalle))}</dd></div>` : ''}
        <div><dt>Tus datos</dt><dd>Siguen en disco; no se ha borrado ni sobrescrito nada.</dd></div>
      </dl>
      <button type="button" class="boton primario auth-btn-touchid" id="auth-lock-rec">${IC_AUTH.llave}<span>Recuperar con mi Kit de Recuperación</span></button>
      <button type="button" class="boton" id="auth-lock-reintentar">Volver a comprobar</button>
      <div class="auth-lock-err oculto" id="auth-lock-err" role="alert"></div>
    </div>`;
  if (el._limpiarTrap) el._limpiarTrap();
  el._limpiarTrap = activarFocusTrap(el);
  el.querySelector('#auth-lock-rec').addEventListener('click', (ev) => {
    abrirModalRecuperacionBoveda(alDesbloquear, ev.currentTarget);
  });
  el.querySelector('#auth-lock-reintentar').addEventListener('click', async (ev) => {
    const boton = ev.currentTarget;
    const err = el.querySelector('#auth-lock-err');
    boton.disabled = true;
    try {
      const nuevo = await invoke('auth_estado_cmd');
      if (!bovedaDebeBloquear(nuevo)) return alDesbloquear(nuevo);
      if (!bovedaCorrupta(nuevo)) return mostrarPantallaBloqueo(nuevo);
      err.textContent = 'La verificación sigue fallando. Usa tu Kit de Recuperación.';
    } catch (e) {
      err.textContent = String(e);
    }
    err.classList.remove('oculto');
    boton.disabled = false;
  });
  el.querySelector('#auth-lock-rec').focus();
}

function reanudarTrasDesbloqueo() {
  if (AUTH_UI.hidratadoCompleto === false) {
    if (!AUTH_UI.recargaSolicitada && AUTH_UI.estado?.bloqueada === false) {
      AUTH_UI.recargaSolicitada = true;
      location.reload();
    }
    return true;
  }
  ocultarPantallaBloqueo();
  return false;
}

function ocultarPantallaBloqueo() {
  const el = document.getElementById('pantalla-bloqueo');
  if (el) {
    if (el._limpiarTrap) { el._limpiarTrap(); el._limpiarTrap = null; }
    el.classList.add('oculto');
    el.innerHTML = '';
    delete el.dataset.firma;
  }
  const estabaBloqueada = document.body.classList.contains('boveda-bloqueada');
  document.body.classList.remove('boveda-bloqueada');
  aislarContenidoSensible(false);
  if (estabaBloqueada && typeof rehidratarTerminalesTrasDesbloqueo === 'function') rehidratarTerminalesTrasDesbloqueo();
  if (estabaBloqueada && typeof cargarColasPersistidas === 'function') cargarColasPersistidas().then((ok) => ok && volcarColas());
  if (estabaBloqueada && typeof hidratarDaemon === 'function') hidratarDaemon();
}

async function abrirFlujoOnboardingBoveda(opciones = {}) {
  const st = await invoke('auth_estado_cmd').catch(() => AUTH_UI.estado || {});
  AUTH_UI.estado = st;

  const f = $('#fondo-dialogo');
  const d = $('#dialogo');
  d.className = 'dialogo rm-dialogo auth-dialogo';
  d.setAttribute('role', 'dialog');
  d.setAttribute('aria-modal', 'true');
  d.setAttribute('aria-labelledby', 'auth-onb-titulo');

  let touchId = st.touchIdDisponible !== false;
  let polSesion = st.politicaSesion || 'blindado';
  let polDaemon = st.politicaDaemon || 'continuidad_segura';
  let kitEmitido = null;
  let kitCopiado = false;
  let simulacroTxt = '';
  let simulacroOk = false;

  return new Promise((resolver) => {
    let limpiarTrap = null;
    let enviando = false;
    const limpiarClaves = () => {
      d.querySelectorAll('#auth-c1, #auth-c2').forEach((campo) => { campo.value = ''; });
    };
    const cerrar = (resultado) => {
      if (limpiarTrap) limpiarTrap();
      limpiarClaves();
      f.classList.add('oculto');
      d.removeAttribute('aria-labelledby');
      d.className = 'dialogo';
      d.innerHTML = '';
      f.onclick = null;
      resolver(resultado);
    };

    const diferirSilencioso = async () => {
      if (enviando) return;
      enviando = true;
      limpiarClaves();
      for (const control of d.querySelectorAll('button, input')) control.disabled = true;
      await invoke('auth_actualizar_prefs_cmd', {
        politicaSesion: null,
        politicaDaemon: null,
        autoBloqueoMin: null,
        touchIdActivo: null,
        migracionOfrecida: true,
        perfilNombre: pref('perfil', {})?.nombre || null,
        perfilSkin: pref('skin', 'prettycode') || null,
      }).catch(() => {});
      tostada('Bóveda local en modo silencioso (Llavero de macOS) · puedes activar contraseña y Touch ID cuando quieras en Ajustes › Seguridad', 3800);
      cerrar({ modo: 'silencioso' });
    };

    const pintar = () => {
      if (kitEmitido) {
        d.innerHTML = `
          <div class="rm-cab">
            <div class="rm-cab-tit">
              <h3 id="auth-onb-titulo">Guarda tu Kit de Recuperación de 256 bits</h3>
              <p>Es tu llave soberana anti-bloqueo: permite recuperar el acceso si olvidas tu contraseña o migras a otro Mac.</p>
            </div>
          </div>
          <div class="rm-cuerpo">
            <div class="auth-kit-box">
              <div class="auth-kit-qr" role="img" aria-label="Código QR del Kit de Recuperación"></div>
              <div class="auth-kit-der">
                <span class="auth-kit-lbl">Código único con verificación SHA-256</span>
                <code class="auth-kit-code" id="auth-kit-texto">${esc(kitEmitido)}</code>
                <div class="auth-kit-btns">
                  <button type="button" class="boton" id="auth-kit-copiar">${IC.copiar}<span>${kitCopiado ? 'Copiado al portapapeles' : 'Copiar código'}</span></button>
                  <button type="button" class="boton" id="auth-kit-pdf">${IC.imprimir}<span>Guardar PDF</span></button>
                </div>
              </div>
            </div>

            <div class="rm-campo">
              <label for="auth-sim-in">Verificación rápida opcional (pega tu código para confirmar que funciona)</label>
              <div class="ctx-mem-toolbar">
                <input id="auth-sim-in" type="text" placeholder="INDV-XXXXX-..." value="${esc(simulacroTxt)}">
                <button type="button" class="boton" id="auth-sim-btn">Verificar Kit</button>
              </div>
              ${simulacroOk ? `<small class="auth-ok-txt">Kit verificado criptográficamente al 100 %.</small>` : ''}
            </div>
          </div>
          <div class="rm-pie">
            <button type="button" class="boton primario" id="auth-kit-listo">${IC.check}<span>Ya guardé mi Kit de Recuperación · Continuar</span></button>
          </div>
        `;
        if (limpiarTrap) limpiarTrap();
        limpiarTrap = activarFocusTrap(d);
        pintarQrKit(d, kitEmitido);
        d.querySelector('#auth-kit-copiar').focus();

        d.querySelector('#auth-kit-copiar')?.addEventListener('click', async () => {
          await navigator.clipboard?.writeText(kitEmitido).catch(() => {});
          kitCopiado = true;
          pintar();
        });
        d.querySelector('#auth-kit-pdf')?.addEventListener('click', () => {
          guardarKitPdf(kitEmitido);
        });
        d.querySelector('#auth-sim-btn')?.addEventListener('click', async () => {
          simulacroTxt = d.querySelector('#auth-sim-in')?.value?.trim() || '';
          try {
            await invoke('auth_verificar_kit_cmd', { codigoKit: simulacroTxt });
            simulacroOk = true;
            AUTH_UI.estado = await invoke('auth_estado_cmd').catch(() => AUTH_UI.estado);
            pintar();
          } catch (e) {
            tostada(String(e));
          }
        });
        d.querySelector('#auth-kit-listo')?.addEventListener('click', () => {
          cerrar({ modo: 'protegido', estado: AUTH_UI.estado });
        });
        return;
      }

      d.innerHTML = `
        <div class="rm-cab">
          <div class="rm-cab-tit">
            <h3 id="auth-onb-titulo">Protege tu bóveda</h3>
            <p>Crea una contraseña para proteger tus sesiones, secretos y memoria. Puedes activar la protección más tarde en Ajustes › Seguridad.</p>
          </div>
          <button type="button" class="icono rm-cerrar" data-auth-onb="diferir" aria-label="Activar más tarde">${IC.cerrar}</button>
        </div>

        <div class="rm-cuerpo">
          <div class="rm-grid-2">
            <div class="rm-campo">
              <label for="auth-c1">Contraseña maestra</label>
              <input id="auth-c1" aria-describedby="auth-fortaleza" type="password" autocomplete="new-password" placeholder="Mínimo 8 caracteres…">
              <small id="auth-fortaleza" class="auth-fort-lbl">Usa al menos 8 caracteres.</small>
            </div>
            <div class="rm-campo">
              <label for="auth-c2">Confirma la contraseña maestra</label>
              <input id="auth-c2" type="password" autocomplete="new-password" placeholder="Repite la contraseña…">
            </div>
          </div>

          <p id="auth-onb-error" class="auth-lock-err oculto" role="alert"></p>

          <div class="rm-campo" role="group" aria-labelledby="auth-onb-sesion">
            <label id="auth-onb-sesion">¿Cómo quieres abrir la bóveda en este Mac?</label>
            <div class="rm-grid-2">
              <button type="button" class="rm-card-opcion${polSesion === 'blindado' ? ' activo' : ''}" data-auth-pol="blindado" aria-pressed="${polSesion === 'blindado'}">
                <div class="rm-card-top">${IC.huella}<b>Confirmar al abrir (recomendado)</b></div>
                <small>Usa tu contraseña maestra. Si activas la confirmación con macOS, también puedes usarla hasta por 90 días.</small>
              </button>
              <button type="button" class="rm-card-opcion${polSesion === 'comodo' ? ' activo' : ''}" data-auth-pol="comodo" aria-pressed="${polSesion === 'comodo'}">
                <div class="rm-card-top">${IC_AUTH.llave}<b>Abrir automáticamente</b></div>
                <small>Abre la bóveda al iniciar la app mientras siga vigente el acceso de este Mac, hasta 90 días. Si vence, te pide la contraseña maestra.</small>
              </button>
            </div>
          </div>

          <div class="rm-campo" role="group" aria-labelledby="auth-onb-daemon">
            <label id="auth-onb-daemon">¿Qué pasa con tus tareas al bloquear (⌘⇧L)?</label>
            <div class="rm-grid-2">
              <button type="button" class="rm-card-opcion${polDaemon === 'continuidad_segura' ? ' activo' : ''}" data-auth-dae="continuidad_segura" aria-pressed="${polDaemon === 'continuidad_segura'}">
                <div class="rm-card-top">${IC.daemon}<b>Dejar que terminen</b></div>
                <small>Las tareas ya aprobadas pueden terminar. Podrás iniciar otras al desbloquear.</small>
              </button>
              <button type="button" class="rm-card-opcion${polDaemon === 'cierre_hermetico' ? ' activo' : ''}" data-auth-dae="cierre_hermetico" aria-pressed="${polDaemon === 'cierre_hermetico'}">
                <div class="rm-card-top">${IC_AUTH.candado}<b>Detenerlas al bloquear</b></div>
                <small>Detiene las tareas en curso y quita de la memoria las llaves de la bóveda.</small>
              </button>
            </div>
          </div>

          <label class="rm-check">
            <input type="checkbox" id="auth-chk-bio" ${touchId ? 'checked' : ''} ${st.touchIdDisponible === false ? 'disabled' : ''}>
            <span>Permitir que macOS confirme tu identidad con Touch ID o con la contraseña de este Mac si macOS la ofrece${st.biometriaDetalle ? ` (${esc(st.biometriaDetalle)})` : ''}</span>
          </label>
        </div>

        <div class="rm-pie">
          <button type="button" class="boton" data-auth-onb="diferir">Activar más tarde</button>
          <button type="button" class="boton primario" id="auth-btn-activar">${IC_AUTH.escudo}<span>Activar y crear el kit de recuperación</span></button>
        </div>
      `;

      if (limpiarTrap) limpiarTrap();
      limpiarTrap = activarFocusTrap(d, diferirSilencioso);

      const in1 = d.querySelector('#auth-c1');
      const in2 = d.querySelector('#auth-c2');
      const error = d.querySelector('#auth-onb-error');
      const limpiarError = () => {
        error.textContent = '';
        error.classList.add('oculto');
        for (const campo of [in1, in2]) campo.removeAttribute('aria-invalid');
      };
      const marcarError = (campo, mensaje) => {
        limpiarError();
        campo.setAttribute('aria-invalid', 'true');
        error.classList.remove('oculto');
        error.textContent = mensaje;
        campo.focus();
      };
      for (const campo of [in1, in2]) campo.addEventListener('input', limpiarError);
      const lblF = d.querySelector('#auth-fortaleza');
      in1?.addEventListener('input', () => {
        const fz = evaluarFortalezaClave(in1.value);
        if (lblF) {
          lblF.textContent = fz.texto;
          lblF.className = `auth-fort-lbl ${fz.cls}`;
        }
      });

      const vincularPolitica = (atributo, elegir) => {
        const tarjetas = d.querySelectorAll(`[${atributo}]`);
        for (const tarjeta of tarjetas) {
          tarjeta.onclick = () => {
            elegir(tarjeta.getAttribute(atributo));
            for (const opcion of tarjetas) {
              opcion.classList.toggle('activo', opcion === tarjeta);
              opcion.setAttribute('aria-pressed', String(opcion === tarjeta));
            }
          };
        }
      };
      vincularPolitica('data-auth-pol', (valor) => { polSesion = valor; });
      vincularPolitica('data-auth-dae', (valor) => { polDaemon = valor; });
      d.querySelector('#auth-chk-bio')?.addEventListener('change', (e) => {
        touchId = e.target.checked;
      });
      d.querySelectorAll('[data-auth-onb="diferir"]').forEach((b) => {
        b.onclick = diferirSilencioso;
      });
      d.querySelector('#auth-btn-activar')?.addEventListener('click', async (ev) => {
        if (enviando) return;
        const c1 = in1.value;
        if (c1.length < 8) return marcarError(in1, 'La contraseña maestra debe tener al menos 8 caracteres.');
        if (c1 !== in2.value) return marcarError(in2, 'Las contraseñas no coinciden.');
        limpiarError();
        enviando = true;
        const btn = ev.currentTarget;
        const controles = d.querySelectorAll('button:not(:disabled), input:not(:disabled)');
        for (const control of controles) control.disabled = true;
        d.setAttribute('tabindex', '-1');
        d.focus();
        try {
          await invoke('auth_actualizar_prefs_cmd', {
            politicaSesion: polSesion,
            politicaDaemon: polDaemon,
            autoBloqueoMin: null,
            touchIdActivo: touchId,
            migracionOfrecida: true,
            perfilNombre: pref('perfil', {})?.nombre || null,
            perfilSkin: pref('skin', 'prettycode') || null,
          }).catch(() => {});
          const res = await invoke('auth_activar_proteccion_cmd', {
            claveMaestra: c1,
            activarTouchId: touchId,
            politicaSesion: polSesion,
            politicaDaemon: polDaemon,
          });
          AUTH_UI.estado = res.estado;
          configurarRelojAutoBloqueo();
          kitEmitido = res.kitRecuperacion;
          d.removeAttribute('tabindex');
          limpiarClaves();
          pintar();
        } catch (e) {
          enviando = false;
          d.removeAttribute('tabindex');
          for (const control of controles) control.disabled = false;
          btn.focus();
          error.classList.remove('oculto');
          error.textContent = String(e);
          error.scrollIntoView({ block: 'nearest' });
        }
      });
      in1?.focus();
    };

    f.classList.remove('oculto');
    f.onclick = (e) => { if (e.target === f && !kitEmitido) diferirSilencioso(); };
    pintar();
  });
}

function abrirModalRecuperacionBoveda(alRecuperar = null, origen = document.activeElement) {
  const f = $('#fondo-dialogo');
  const d = $('#dialogo');
  const cortina = $('#pantalla-bloqueo');
  if (cortina) cortina.inert = true;
  d.className = 'dialogo rm-dialogo auth-dialogo auth-recuperacion';
  d.setAttribute('role', 'dialog');
  d.setAttribute('aria-modal', 'true');
  d.setAttribute('aria-labelledby', 'auth-rec-titulo');

  let nuevoKitEmitido = null;
  let limpiarTrap = null;
  let enviando = false;

  const limpiarCampos = () => {
    d.querySelectorAll('#rec-kit, #rec-pass1, #rec-pass2, #rec-reset-txt').forEach((campo) => { campo.value = ''; });
  };
  const cerrar = (devolverFoco = false) => {
    if (limpiarTrap) limpiarTrap();
    limpiarCampos();
    f.classList.add('oculto');
    d.className = 'dialogo';
    d.removeAttribute('aria-labelledby');
    d.innerHTML = '';
    f.onclick = null;
    if (cortina) cortina.inert = false;
    if (devolverFoco) (origen?.isConnected ? origen : cortina?.querySelector('#auth-lock-rec'))?.focus();
  };
  const cancelar = () => {
    if (!enviando && !nuevoKitEmitido) cerrar(true);
  };

  const pintar = () => {
    if (nuevoKitEmitido) {
      d.innerHTML = `
        <div class="rm-cab">
          <div class="rm-cab-tit">
            <h3 id="auth-rec-titulo">Bóveda recuperada · Nuevo Kit emitido</h3>
            <p>Tu Kit anterior quedó invalidado por seguridad. Guarda este nuevo Kit de Recuperación.</p>
          </div>
        </div>
        <div class="rm-cuerpo">
          <div class="auth-kit-box">
            <div class="auth-kit-qr" role="img" aria-label="Código QR del Kit de Recuperación"></div>
            <div class="auth-kit-der">
              <code class="auth-kit-code">${esc(nuevoKitEmitido)}</code>
              <div class="auth-kit-btns">
                <button type="button" class="boton" id="rec-copiar-kit">${IC.copiar}<span>Copiar nuevo Kit</span></button>
                <button type="button" class="boton" id="rec-pdf-kit">${IC.imprimir}<span>Guardar PDF</span></button>
              </div>
            </div>
          </div>
        </div>
        <div class="rm-pie">
          <button type="button" class="boton primario" id="rec-fin">${IC.check}<span>Entrar a indeev-code</span></button>
        </div>
      `;
      pintarQrKit(d, nuevoKitEmitido);
      d.querySelector('#rec-copiar-kit').focus();
      d.querySelector('#rec-copiar-kit')?.addEventListener('click', () => {
        navigator.clipboard?.writeText(nuevoKitEmitido).catch(() => {});
        tostada('Nuevo Kit copiado');
      });
      d.querySelector('#rec-pdf-kit')?.addEventListener('click', () => {
        guardarKitPdf(nuevoKitEmitido);
      });
      d.querySelector('#rec-fin')?.addEventListener('click', () => {
        cerrar();
        if (typeof alRecuperar === 'function') alRecuperar(AUTH_UI.estado);
      });
      return;
    }

    d.innerHTML = `
      <div class="rm-cab">
        <div class="rm-cab-tit">
          <h3 id="auth-rec-titulo">Recuperación Guiada de Bóveda</h3>
          <p>Usa tu Kit de Recuperación de 256 bits para establecer una nueva Contraseña Maestra sin perder un solo dato.</p>
        </div>
        <button type="button" class="icono rm-cerrar" id="rec-cerrar" aria-label="Cerrar">${IC.cerrar}</button>
      </div>
      <div class="rm-cuerpo">
        <div class="auth-tip-box">
          <b>Consejo rápido:</b> Si tu sesión de 90 días con Touch ID sigue vigente en este Mac, puedes desbloquear con Touch ID en la pantalla anterior y cambiar tu contraseña en <i>Ajustes › Seguridad</i> sin necesitar la clave olvidada.
        </div>

        <div class="rm-campo">
          <label for="rec-kit">Código del Kit de Recuperación (11 bloques tras INDV-)</label>
          <input id="rec-kit" type="text" autocomplete="off" placeholder="INDV-XXXXX-XXXXX-..." spellcheck="false">
        </div>
        <div class="rm-grid-2">
          <div class="rm-campo">
            <label for="rec-pass1">Nueva Contraseña Maestra</label>
            <input id="rec-pass1" type="password" autocomplete="new-password" placeholder="Mínimo 8 caracteres…">
          </div>
          <div class="rm-campo">
            <label for="rec-pass2">Confirmar nueva contraseña</label>
            <input id="rec-pass2" type="password" autocomplete="new-password" placeholder="Repite la contraseña…">
          </div>
        </div>

        <details class="rm-avanzado">
          <summary>Último recurso · No tengo ni contraseña, ni Touch ID, ni Kit de Recuperación</summary>
          <div class="auth-reset-zona">
            <p>Puedes archivar la bóveda bloqueada en <code>boveda-bloqueada-&lt;fecha&gt;/</code> e iniciar una bóveda limpia. Tus repositorios Git y código fuente no se tocan.</p>
            <div class="ctx-mem-toolbar">
              <input id="rec-reset-txt" type="text" placeholder="Escribe RESTABLECER para confirmar">
              <button type="button" class="boton peligro" id="rec-reset-btn">Restablecer bóveda local</button>
            </div>
          </div>
        </details>
      </div>
      <div class="rm-pie">
        <button type="button" class="boton" id="rec-cancel">Cancelar</button>
        <button type="button" class="boton primario" id="rec-ejecutar">${IC_AUTH.llave}<span>Recuperar bóveda y renovar Kit</span></button>
      </div>
    `;

    if (limpiarTrap) limpiarTrap();
    limpiarTrap = activarFocusTrap(d, cancelar);

    d.querySelector('#rec-cerrar').addEventListener('click', cancelar);
    d.querySelector('#rec-cancel').addEventListener('click', cancelar);
    d.querySelector('#rec-kit').focus();
    d.querySelector('#rec-ejecutar')?.addEventListener('click', async (ev) => {
      if (enviando) return;
      const kit = d.querySelector('#rec-kit')?.value?.trim() || '';
      const p1 = d.querySelector('#rec-pass1')?.value || '';
      const p2 = d.querySelector('#rec-pass2')?.value || '';
      if (!kit) return tostada('Ingresa tu código del Kit de Recuperación');
      if (p1.length < 8) return tostada('La nueva contraseña debe tener al menos 8 caracteres');
      if (p1 !== p2) return tostada('Las contraseñas no coinciden');
      const btn = ev.currentTarget;
      enviando = true;
      btn.disabled = true;
      d.querySelector('#rec-kit').focus();
      try {
        const res = await invoke('auth_recuperar_kit_cmd', { codigoKit: kit, nuevaClave: p1 });
        AUTH_UI.estado = res.estado;
        nuevoKitEmitido = res.kitRecuperacion;
        limpiarCampos();
        pintar();
      } catch (e) {
        enviando = false;
        btn.disabled = false;
        btn.focus();
        tostada(String(e), 4800);
      }
    });

    d.querySelector('#rec-reset-btn')?.addEventListener('click', async () => {
      if (enviando) return;
      enviando = true;
      const conf = d.querySelector('#rec-reset-txt')?.value?.trim() || '';
      try {
        const r = await invoke('auth_restablecer_boveda_cmd', { confirmacion: conf });
        AUTH_UI.estado = r.estado;
        cerrar();
        tostada('Bóveda anterior archivada · iniciando bóveda limpia', 4000);
        if (typeof alRecuperar === 'function') alRecuperar(r.estado);
      } catch (e) {
        enviando = false;
        tostada(String(e));
      }
    });
  };

  f.classList.remove('oculto');
  f.onclick = (e) => { if (e.target === f) cancelar(); };
  pintar();
}

async function solicitarStepUpAuth(motivo = 'Confirmar operación sensible en indeev-code') {
  const st = await invoke('auth_estado_cmd').catch(() => AUTH_UI.estado || {});
  AUTH_UI.estado = st;
  if (st.modoAuth !== 'protegido' || st.stepupActivo) return true;

  const f = $('#fondo-dialogo');
  const d = $('#dialogo');
  d.className = 'dialogo rm-dialogo auth-stepup-dialogo';
  d.setAttribute('role', 'dialog');
  d.setAttribute('aria-modal', 'true');

  const puedeBio = !!(st.touchIdActivo && st.touchIdDisponible && st.ticket90dVigente);

  return new Promise((resolver) => {
    let limpiarTrap = null;
    const cerrar = (ok) => {
      if (limpiarTrap) limpiarTrap();
      f.classList.add('oculto');
      d.className = 'dialogo';
      d.innerHTML = '';
      f.onclick = null;
      resolver(!!ok);
    };

    d.innerHTML = `
      <div class="rm-cab">
        <div class="rm-cab-tit">
          <h3>Confirmar Identidad (60 s)</h3>
          <p>${esc(motivo)}</p>
        </div>
        <button type="button" class="icono rm-cerrar" id="su-cerrar" aria-label="Cancelar">${IC.cerrar}</button>
      </div>
      <div class="rm-cuerpo">
        ${puedeBio ? `
          <button type="button" class="boton primario auth-btn-touchid" id="su-bio">
            ${IC.huella}<span>Autorizar con Touch ID</span>
          </button>
        ` : ''}
        <form class="auth-lock-form" id="su-form">
          <input id="su-pass" type="password" placeholder="O ingresa tu contraseña maestra…" autocomplete="current-password">
          <button type="submit" class="boton${puedeBio ? '' : ' primario'}">Verificar</button>
        </form>
      </div>
    `;

    limpiarTrap = activarFocusTrap(d, () => cerrar(false));
    d.querySelector('#su-cerrar')?.addEventListener('click', () => cerrar(false));
    d.querySelector('#su-bio')?.addEventListener('click', async (ev) => {
      ev.currentTarget.disabled = true;
      try {
        AUTH_UI.estado = await invoke('auth_stepup_cmd', { metodo: 'biometria', clave: null, motivo });
        cerrar(true);
      } catch (e) {
        ev.currentTarget.disabled = false;
        tostada(String(e));
      }
    });
    d.querySelector('#su-form')?.addEventListener('submit', async (ev) => {
      ev.preventDefault();
      const clave = d.querySelector('#su-pass')?.value || '';
      if (!clave) return;
      try {
        AUTH_UI.estado = await invoke('auth_stepup_cmd', { metodo: 'clave', clave, motivo });
        cerrar(true);
      } catch (e) {
        tostada(String(e));
      }
    });

    f.classList.remove('oculto');
    f.onclick = (e) => { if (e.target === f) cerrar(false); };
    requestAnimationFrame(() => {
      (d.querySelector('#su-bio') || d.querySelector('#su-pass'))?.focus();
    });
  });
}

function htmlCifradoReposo(c) {
  const cab = (chip) => `<div class="cif-cab"><div><h3>Cifrado en disco</h3><p>Lo que hay guardado ahora mismo en este Mac, comprobado por la app.</p></div>${chip}</div>`;
  if (!c) {
    return `<div class="aj-subbloque cif-tarjeta">${cab('<span class="chip">Sin lectura</span>')}<p class="ayuda">No se pudo leer el estado del cifrado. Vuelve a abrir esta sección para comprobarlo de nuevo.</p></div>`;
  }
  const badge = (ok, si, no) => `<span class="cif-badge ${ok ? 'ok' : 'no'}">${ok ? IC.check : IC.alerta}<span>${ok ? si : no}</span></span>`;
  const total = Number(c.diariosTotales || 0);
  const cifrados = Number(c.diariosCifrados || 0);
  const bytes = Number(c.bytesDiariosTotal || 0);
  const tam = bytes >= 1048576 ? `${(bytes / 1048576).toFixed(1)} MB` : `${Math.ceil(bytes / 1024)} KB`;
  const fila = (nombre, sub, estado, tecnico) => `<li title="${esc(tecnico)}"><div><b>${nombre}</b><small>${sub}</small></div>${estado}</li>`;
  return `<div class="aj-subbloque cif-tarjeta">
    ${cab(c.activo
      ? `<span class="chip bien" title="${esc(c.algoritmo || 'AES-256-GCM')}">Activo</span>`
      : '<span class="chip">Inactivo · requiere contraseña maestra</span>')}
    <ul class="cif-lista">
      ${fila('Lista de conversaciones', 'Títulos y proyectos de tus chats', badge(!!c.conversacionesCifrado, 'Cifrado', 'Sin cifrar'), 'conversaciones.json')}
      ${fila('Arranque rápido', 'Lo que se muestra al abrir la app', badge(!!c.vistaRapidaCifrada, 'Cifrado', 'Sin cifrar'), 'vista_rapida.json')}
      ${fila('Historial de los chats', `${tam} en disco`, badge(total > 0 ? cifrados >= total : !!c.activo, `${cifrados} de ${total} cifrados`, `${cifrados} de ${total} cifrados`), 'diarios/*.jsonl · cifrado AEAD línea por línea')}
      ${fila('Acceso a los archivos', 'Sólo tu usuario de macOS puede leerlos', badge(!!c.permisos0600Verificados, 'Comprobado', 'Revisar'), 'Carpetas 0700 y archivos 0600')}
    </ul>
    <div class="cif-pie">
      <button type="button" class="boton" data-seg-acc="compactar-diarios" title="Quita líneas redundantes del historial y lo vuelve a cifrar">${IC.compactar}<span>Compactar y volver a cifrar</span></button>
      <span class="cif-resultado" role="status">${esc(AUTH_UI.ultimaCompactacion || '')}</span>
    </div>
  </div>`;
}

function resumirCompactacion(r) {
  const n = (v) => Number(v || 0);
  const bytes = n(r?.bytesAhorrados);
  const lineas = Math.max(0, n(r?.lineasAntes) - n(r?.lineasDespues));
  const tam = bytes >= 1048576 ? `${(bytes / 1048576).toFixed(1)} MB` : `${Math.round(bytes / 1024)} KB`;
  const partes = [
    `${tam} liberados`,
    `${lineas.toLocaleString('es-MX')} líneas redundantes compactadas`,
    `${n(r?.diariosProcesados)} diarios revisados (${n(r?.diariosCifradosAead)} cifrados)`,
  ];
  if (n(r?.diariosConError)) partes.push(`${n(r.diariosConError)} con error, sin cambios`);
  return partes.join(' · ');
}

async function pintarAjustesSeguridad() {
  const [st, dae, diario] = await Promise.all([
    invoke('auth_estado_cmd').catch(() => AUTH_UI.estado || {}),
    invoke('daemon_estado_cmd').catch(() => ({ ok: false })),
    invoke('diario_estado').catch(() => null),
  ]);
  AUTH_UI.estado = st;
  AUTH_UI.daemon = dae;

  const protegida = st.modoAuth === 'protegido';
  const seg = (etiqueta, campo, opciones, actual) => (typeof segmentadoAj === 'function'
    ? segmentadoAj(etiqueta, 'data-seg-valor', opciones, actual, `data-seg-pref="${campo}"`)
    : '');
  const fila = (titulo, sub, control, tecnico = '') => `<div class="ajuste"${tecnico ? ` title="${esc(tecnico)}"` : ''}>
            <div class="a-txt"><b>${titulo}</b><small>${sub}</small></div>
            ${control}
          </div>`;
  const sesiones = Number(dae?.sesionesActivas || 0);

  return `
    <section class="aj-panel" id="aj-seguridad-root">
      <div class="aj-panel-cab">
        <div>
          <h2>Seguridad e identidad</h2>
          <p title="Argon2id, ML-KEM-768, Touch ID con sesión de 90 días y kit de 256 bits">Protege tus chats y credenciales con una contraseña maestra, Touch ID y un kit de recuperación. Tus agentes pueden seguir trabajando en segundo plano.</p>
        </div>
        ${protegida ? `<div class="aj-cab-acciones">
          <button type="button" class="boton" data-seg-acc="bloquear">${IC.candado}<span>Bloquear ahora</span><kbd class="aj-kbd-linea">⌘⇧L</kbd></button>
        </div>` : ''}
      </div>

      <div class="aj-grid3 aj-seg-kpis">
        <div class="aj-kpi" title="${protegida ? 'Bóveda poscuántica: la llave de datos vive sólo en memoria protegida (mlock + Zeroize)' : 'Desbloqueo automático con el Llavero de macOS'}">
          <span>Protección</span>
          <strong>${protegida ? 'Con contraseña' : 'Automática'}</strong>
          <small>${protegida ? 'Las llaves sólo viven en memoria protegida' : 'Se abre sola con el Llavero de este Mac'}</small>
        </div>
        <div class="aj-kpi" title="Sesión de hardware de 90 días">
          <span>Touch ID</span>
          <strong>${protegida && st.ticket90dVigente ? `${esc(st.ticketDiasRestantes)} días` : 'Inactivo'}</strong>
          <small>${esc(st.biometriaDetalle || 'Touch ID de este Mac')}</small>
        </div>
        <div class="aj-kpi" title="Código de 256 bits con suma de verificación SHA-256">
          <span>Kit de recuperación</span>
          <strong>${protegida ? (st.kitVerificado ? 'Verificado' : 'Sin verificar') : 'No hace falta'}</strong>
          <small>${protegida ? (st.kitVerificado ? 'Ya comprobaste que abre tu bóveda' : 'Pruébalo para confirmar que funciona') : 'Se crea al activar la contraseña'}</small>
        </div>
        <div class="aj-kpi" title="${dae?.ok ? `indeev-coded · PID ${esc(dae.pid)} · socket Unix 0600` : 'indeev-coded'}">
          <span>Segundo plano</span>
          <strong>${dae?.ok ? 'Activo' : 'Sin respuesta'}</strong>
          <small>${dae?.ok ? `${sesiones} ${sesiones === 1 ? 'sesión activa' : 'sesiones activas'}` : 'Revisa «Procesos en segundo plano», más abajo'}</small>
        </div>
      </div>

      ${htmlCifradoReposo(st.cifradoReposo)}

      ${protegida ? `
        <div class="aj-subbloque">
          <h3>Sesión y bloqueo</h3>
          ${fila('Al abrir la app', '<i>Pedir Touch ID</i> exige un toque al abrir o al volver de reposo; <i>Entrar directo</i> no pregunta mientras la sesión de 90 días siga vigente en este Mac.',
            seg('Al abrir la app', 'politicaSesion', [['blindado', 'Pedir Touch ID'], ['comodo', 'Entrar directo']], st.politicaSesion), 'Modos «Blindado» y «Cómodo» de la sesión de hardware de 90 días')}
          ${fila('Al bloquear, los agentes en marcha', '<i>Terminan su turno</i> sin aceptar órdenes nuevas; <i>Se detienen</i> al instante y se borran las llaves de la memoria.',
            seg('Al bloquear, los agentes en marcha', 'politicaDaemon', [['continuidad_segura', 'Terminan su turno'], ['cierre_hermetico', 'Se detienen']], st.politicaDaemon), 'Políticas «Continuidad segura» y «Cierre hermético» del daemon')}
          ${fila('Bloqueo por inactividad', 'Además del bloqueo automático al cerrar la tapa o dormir el Mac.',
            seg('Bloqueo por inactividad', 'autoBloqueoMin', [[0, 'Manual'], [15, '15 min'], [30, '30 min'], [60, '60 min']], Number(st.autoBloqueoMin || 0)))}
          <div class="aj-toggle-card" id="seg-tarjeta-bio">
            <div><b>Desbloquear con Touch ID</b><small>${esc(st.biometriaDetalle || 'Touch ID en este Mac')}</small></div>
            <button type="button" class="interruptor-ui${st.touchIdActivo ? ' on' : ''}" id="seg-toggle-bio" role="switch" aria-checked="${!!st.touchIdActivo}" aria-label="Desbloquear con Touch ID"></button>
          </div>
        </div>

        <div class="aj-subbloque">
          <h3>Contraseña y kit de recuperación</h3>
          ${fila('Cambiar la contraseña maestra', 'Con la sesión abierta (por ejemplo con Touch ID) puedes cambiarla aunque hayas olvidado la anterior.',
            `<button type="button" class="boton" data-seg-acc="cambiar-clave">${IC.llave}<span>Cambiar contraseña…</span></button>`)}
          ${fila('Probar mi kit de recuperación', 'Comprueba, sin cambiar nada, que el código que guardaste sigue abriendo tu bóveda.',
            `<button type="button" class="boton" data-seg-acc="simulacro-kit">${IC.check}<span>Probar mi kit…</span></button>`, 'Simulacro sobre la ranura 3 de la bóveda')}
          ${fila('Guardar otra copia en PDF', 'Usa el código que ya tienes para crear otra copia, sin reemplazar tu kit.',
            `<button type="button" class="boton" data-seg-acc="exportar-kit">${IC.imprimir}<span>Guardar mi kit en PDF…</span></button>`)}
          ${fila('Emitir un kit nuevo', 'El kit actual deja de servir y se genera otro, con código QR y PDF para imprimir.',
            `<button type="button" class="boton" data-seg-acc="rotar-kit">${IC.recargar}<span>Emitir kit nuevo…</span></button>`, 'Rotación del kit de 256 bits')}
        </div>
      ` : `
        <div class="aj-subbloque aj-seg-invita">
          <span class="aj-vacio-glifo">${IC.escudo}</span>
          <div class="aj-vacio-txt">
            <b>Añade una contraseña maestra cuando quieras</b>
            <small>Hoy tu bóveda se abre sola con el Llavero de este Mac. Al activarla sumas contraseña, Touch ID y bloqueo inmediato con <kbd class="aj-kbd-linea">⌘⇧L</kbd>, sin perder chats ni volver a cifrar nada.</small>
          </div>
          <button type="button" class="boton primario" data-seg-acc="activar">${IC.escudo}<span>Activar contraseña y Touch ID…</span></button>
        </div>
      `}
      ${typeof ajustesDaemonHtml === 'function' ? ajustesDaemonHtml(dae, diario ?? dae?.diario) : ''}
    </section>
  `;
}

function montarAjustesSeguridad(raiz) {
  if (!raiz) return;
  if (typeof montarAjustesDaemon === 'function') montarAjustesDaemon(raiz);
  const fallo = (que, e, hacer = 'No cambió nada. Inténtalo de nuevo.') => (typeof avisoErrorAj === 'function'
    ? avisoErrorAj(que, e, hacer)
    : tostada(`${que}. ${hacer}`, 6000));
  const guardarPrefs = async (campos) => {
    try {
      AUTH_UI.estado = await invoke('auth_actualizar_prefs_cmd', {
        politicaSesion: campos.politicaSesion ?? null,
        politicaDaemon: campos.politicaDaemon ?? null,
        autoBloqueoMin: campos.autoBloqueoMin ?? null,
        touchIdActivo: campos.touchIdActivo ?? null,
        migracionOfrecida: null,
        perfilNombre: pref('perfil', {})?.nombre || null,
        perfilSkin: pref('skin', 'prettycode') || null,
      });
      configurarRelojAutoBloqueo();
      pintarAjustes('seguridad');
    } catch (e) {
      fallo('No se pudo guardar el ajuste de seguridad', e, 'Se dejó como estaba. Inténtalo de nuevo.');
      pintarAjustes('seguridad');
    }
  };

  raiz.querySelectorAll('[data-seg-pref] [data-seg-valor]').forEach((b) => {
    b.onclick = () => {
      const campo = b.closest('[data-seg-pref]').dataset.segPref;
      const valor = b.dataset.segValor;
      guardarPrefs({ [campo]: campo === 'autoBloqueoMin' ? Number(valor) : valor });
    };
  });
  const alternarBio = () => guardarPrefs({ touchIdActivo: !AUTH_UI.estado?.touchIdActivo });
  raiz.querySelector('#seg-tarjeta-bio')?.addEventListener('click', alternarBio);

  raiz.querySelectorAll('[data-seg-acc]').forEach((b) => {
    b.onclick = async () => {
      const acc = b.dataset.segAcc;
      if (acc === 'activar') {
        await abrirFlujoOnboardingBoveda({ desdeAjustes: true });
        return pintarAjustes('seguridad');
      }
      if (acc === 'bloquear') {
        return bloquearBovedaAhora();
      }
      if (acc === 'compactar-diarios') {
        const etiqueta = b.querySelector('span');
        b.disabled = true;
        if (etiqueta) etiqueta.textContent = 'Compactando…';
        try {
          const res = await invoke('auth_compactar_diarios_cmd');
          AUTH_UI.ultimaCompactacion = resumirCompactacion(res);
          tostada(AUTH_UI.ultimaCompactacion, 4200);
          return pintarAjustes('seguridad');
        } catch (e) {
          b.disabled = false;
          if (etiqueta) etiqueta.textContent = 'Compactar y volver a cifrar';
          return fallo('No se pudieron compactar los diarios', e, 'Tus diarios siguen intactos. Inténtalo de nuevo.');
        }
      }
      if (acc === 'cambiar-clave') {
        const ok = await solicitarStepUpAuth('Autoriza el cambio de Contraseña Maestra');
        if (!ok) return;
        const r = await dialogo({
          titulo: 'Cambiar la contraseña maestra',
          texto: 'Escribe tu nueva contraseña maestra (mínimo 8 caracteres). Tu sesión de Touch ID y tu kit de recuperación seguirán funcionando.',
          campos: [
            { id: 'c1', etiqueta: 'Nueva contraseña maestra', tipo: 'password', placeholder: 'Mínimo 8 caracteres…' },
            { id: 'c2', etiqueta: 'Confirmar nueva contraseña', tipo: 'password', placeholder: 'Repite la contraseña…' },
          ],
          botones: [{ texto: 'Cancelar', valor: null }, { texto: 'Guardar nueva contraseña', valor: 1, clase: 'primario' }],
        });
        if (!r.boton) return;
        if ((r.campos.c1 || '').length < 8) return tostada('Debe tener al menos 8 caracteres');
        if (r.campos.c1 !== r.campos.c2) return tostada('Las contraseñas no coinciden');
        try {
          AUTH_UI.estado = await invoke('auth_cambiar_clave_cmd', { nuevaClave: r.campos.c1 });
          tostada('Contraseña maestra actualizada');
          pintarAjustes('seguridad');
        } catch (e) {
          fallo('No se pudo cambiar la contraseña maestra', e, 'Sigue valiendo la anterior. Inténtalo de nuevo.');
        }
      }
      if (acc === 'simulacro-kit') {
        const r = await dialogo({
          titulo: 'Probar mi kit de recuperación',
          texto: 'Pega tu código INDV-XXXXX-… para comprobar, sin cambiar nada, que sigue abriendo tu bóveda.',
          campos: [{ id: 'kit', etiqueta: 'Código del Kit', placeholder: 'INDV-XXXXX-...' }],
          botones: [{ texto: 'Cancelar', valor: null }, { texto: 'Verificar', valor: 1, clase: 'primario' }],
        });
        if (!r.boton) return;
        try {
          const res = await invoke('auth_verificar_kit_cmd', { codigoKit: r.campos.kit || '' });
          tostada(res.mensaje || 'Tu kit funciona: abre tu bóveda', 3600);
          pintarAjustes('seguridad');
        } catch (e) {
          fallo('Ese código no abrió tu bóveda', e, 'Revisa que lo copiaste completo; si no lo encuentras, emite un kit nuevo.');
        }
      }
      if (acc === 'exportar-kit') {
        const r = await dialogo({
          titulo: 'Guardar mi Kit en PDF',
          texto: 'Introduce el código de tu respaldo. Esta copia usa tu kit actual.',
          campos: [{ id: 'kit', etiqueta: 'Código del Kit', tipo: 'password', placeholder: 'INDV-XXXXX-...' }],
          botones: [{ texto: 'Cancelar', valor: null }, { texto: 'Elegir dónde guardar', valor: 1, clase: 'primario' }],
        });
        if (r.boton && r.campos.kit.trim()) await guardarKitPdf(r.campos.kit);
      }
      if (acc === 'rotar-kit') {
        const previo = await dialogo({
          titulo: '¿Emitir un kit de recuperación nuevo?',
          texto: 'Tu kit actual dejará de servir en cuanto se emita el nuevo: el código y los PDF que guardaste ya no abrirán tu bóveda. Tendrás que guardar el kit nuevo antes de cerrar la ventana.',
          botones: [{ texto: 'Emitir kit nuevo', valor: 'si', clase: 'peligro' }, { texto: 'Cancelar', valor: null }],
        });
        if (previo.boton !== 'si') return;
        const ok = await solicitarStepUpAuth('Autoriza la rotación del Kit de Recuperación');
        if (!ok) return;
        try {
          const nuevo = await invoke('auth_rotar_kit_cmd');
          for (;;) {
            const r = await dialogo({
              titulo: 'Guarda tu nuevo Kit de Recuperación',
              texto: `Tu kit anterior quedó invalidado. Guarda este código en un lugar seguro:\n\n${nuevo}`,
              botones: [
                { texto: 'Copiar código', valor: 'copiar' },
                { texto: 'Guardar PDF', valor: 'pdf' },
                { texto: 'Listo', valor: 'listo', clase: 'primario' },
              ],
            });
            $('#d-texto').textContent = '';
            if (r.boton === 'pdf') {
              await guardarKitPdf(nuevo);
            } else if (r.boton === 'copiar') {
              await navigator.clipboard.writeText(nuevo);
              tostada('Código copiado', 3600);
            } else {
              break;
            }
          }
          pintarAjustes('seguridad');
        } catch (e) {
          fallo('No se pudo emitir el kit nuevo', e, 'Tu kit actual sigue siendo válido. Inténtalo de nuevo.');
        }
      }
    };
  });
}

listen('auth_estado_cambiado', ({ payload }) => {
  if (!payload) return;
  AUTH_UI.estado = payload;
  if (bovedaDebeBloquear(payload)) {
    mostrarPantallaBloqueo(payload);
  } else {
    reanudarTrasDesbloqueo();
  }
});

listen('abrir_ajustes_seguridad', () => {
  if (AUTH_UI.estado?.bloqueada || document.body.classList.contains('boveda-bloqueada')) return;
  E._seccionAjustes = 'seguridad';
  if (E.vista?.tipo === 'ajustes') pintarAjustes('seguridad');
  else irA('ajustes', { seccion: 'seguridad' });
});
