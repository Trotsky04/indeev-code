/* Permisos de macOS. */

const ICONO_PERMISO_MAC = {
  carpetas: 'carpeta',
  gestion_apps: 'explorar',
  automatizacion: 'terminal',
  notificaciones: 'pulso',
  segundo_plano: 'escudo',
  red_y_biometria: 'llave',
};

let _modalPermisosMacAbierto = false;
let _ejecutandoLotePermisos = false;

async function consultarPaquetePermisosMac({ solicitar = false, solo = null } = {}) {
  const est = await invoke('permisos_sistema_verificar', {
    solicitar: !!solicitar,
    solo: solo || null,
  }).catch(() => null);
  if (est) E.permisosMac = est;
  return est || E.permisosMac || null;
}

async function abrirAjustesPermisoMac(seccion) {
  await invoke('permisos_abrir_ajustes', { seccion: seccion || 'privacidad' }).catch(() => {});
}

async function solicitarPaqueteCompletoPermisosMac(onProgreso = null) {
  if (_ejecutandoLotePermisos) return E.permisosMac;
  _ejecutandoLotePermisos = true;
  try {
    let actual = await consultarPaquetePermisosMac({ solicitar: false });
    const items = Array.isArray(actual?.items) ? actual.items : [];
    const pendientes = items.filter((it) => !it.concedido);
    if (!pendientes.length) {
      onProgreso?.({ fase: 'completo', estado: actual, activoId: null });
      return actual;
    }
    for (const it of pendientes) {
      onProgreso?.({ fase: 'solicitando', estado: actual, activoId: it.id, titulo: it.titulo });
      actual = await consultarPaquetePermisosMac({ solicitar: true, solo: it.id }) || actual;
      onProgreso?.({ fase: 'actualizado', estado: actual, activoId: it.id });
    }
    onProgreso?.({ fase: 'completo', estado: actual, activoId: null });
    return actual;
  } finally {
    _ejecutandoLotePermisos = false;
  }
}

function htmlFilasPermisosMac(est, activoId = null) {
  const items = Array.isArray(est?.items) ? est.items : [];
  return items.map((it) => {
    const ic = IC[ICONO_PERMISO_MAC[it.id] || 'escudo'] || IC.escudo;
    const enCurso = activoId === it.id;
    const ok = !!it.concedido;
    const denegado = !ok && it.estado === 'denied';
    let accionDerecha = '';
    if (enCurso) {
      accionDerecha = `<span class="pmac-badge activo">${IC.pensando}<span>Autorizando…</span></span>`;
    } else if (ok) {
      accionDerecha = `<span class="pmac-badge ok">${IC.check}<span>Autorizado</span></span>`;
    } else if (denegado) {
      accionDerecha = `<button type="button" class="boton pmac-btn-sec" data-pmac-ajustes="${esc(it.seccion_ajustes)}" data-pmac-id="${esc(it.id)}">Abrir en Ajustes…</button>`;
    } else {
      accionDerecha = `<button type="button" class="boton pmac-btn-sec" data-pmac-uno="${esc(it.id)}">Autorizar</button>`;
    }
    return `<div class="pmac-fila${ok ? ' ok' : ''}${denegado ? ' denegado' : ''}${enCurso ? ' en-curso' : ''}">
      <span class="pmac-ic">${ic}</span>
      <div class="pmac-txt">
        <b>${esc(it.titulo)}</b>
        <small>${esc(it.descripcion)}</small>
      </div>
      <div class="pmac-der">${accionDerecha}</div>
    </div>`;
  }).join('');
}

async function abrirModalPaquetePermisosMac({ motivo = 'manual', alCerrar = null } = {}) {
  if (_modalPermisosMacAbierto) return;
  if (document.body.classList.contains('boveda-bloqueada')) return;
  const fondo = $('#fondo-dialogo');
  const dlg = $('#dialogo');
  if (!fondo || !dlg || !fondo.classList.contains('oculto')) return;

  let est = await consultarPaquetePermisosMac({ solicitar: false });
  if (!est) return;
  if (motivo === 'arranque' && est.todos_listos) return;

  _modalPermisosMacAbierto = true;
  let activoId = null;
  let seccionAbiertaEnAjustes = null;

  const cerrar = () => {
    _modalPermisosMacAbierto = false;
    window.removeEventListener('focus', alVolverDeAjustesSistema);
    dlg.classList.remove('rm-dialogo', 'pmac-dialogo');
    fondo.classList.add('oculto');
    dlg.innerHTML = '';
    if (typeof alCerrar === 'function') alCerrar(est);
  };

  const pintarModal = () => {
    const okN = est?.total_concedidos ?? 0;
    const totN = est?.total_requeridos ?? 6;
    const completo = !!est?.todos_listos;
    const hayDenegados = Array.isArray(est?.denegados) && est.denegados.length > 0;
    const firmaEstable = !!est?.firma?.estable;

    dlg.className = 'dialogo rm-dialogo pmac-dialogo';
    dlg.setAttribute('role', 'dialog');
    dlg.setAttribute('aria-modal', 'true');
    dlg.setAttribute('aria-labelledby', 'pmac-titulo-modal');
    dlg.innerHTML = `
      <header class="rm-cab">
        <div class="rm-cab-tit">
          <div class="pmac-tit-fila">
            <h3 id="pmac-titulo-modal">${completo ? 'Permisos de macOS completos' : 'Completar permisos de macOS'}</h3>
            <span class="pmac-contador${completo ? ' ok' : ''}">${okN} de ${totN} activos</span>
            ${firmaEstable ? `<span class="pmac-firma-tag" title="Firmado con ${esc(est.firma?.detalle || 'certificado persistente')}: macOS recordará tus permisos entre actualizaciones">${IC.escudo}<span>Firma persistente</span></span>` : ''}
          </div>
          <p>${motivo === 'arranque'
            ? 'Detectamos permisos pendientes en esta instalación. Autorizarlos todos ahora en un solo paso evita interrupciones y funciones limitadas.'
            : 'Gestiona en un solo lugar todos los accesos del sistema que indeev-code utiliza para operar sin pausas.'}</p>
        </div>
        <button type="button" class="icono rm-cerrar" data-pmac-cerrar="1" title="Cerrar (Esc)">${IC.cerrar}</button>
      </header>
      <div class="rm-cuerpo pmac-cuerpo">
        <div class="pmac-lista">
          ${htmlFilasPermisosMac(est, activoId)}
        </div>
        ${hayDenegados && !completo ? `<div class="pmac-nota-ajustes">${IC.alerta}<span>Uno o más permisos están desactivados en macOS. Pulsa <b>Abrir en Ajustes…</b>, actívalo y vuelve a esta ventana: se detectará automáticamente.</span></div>` : ''}
      </div>
      <footer class="rm-pie pmac-pie">
        <button type="button" class="boton" data-pmac-posponer="1">${completo ? 'Cerrar' : 'Recordarme después'}</button>
        ${completo
          ? `<button type="button" class="boton primario" data-pmac-listo="1">${IC.check}<span>Todo listo · Continuar</span></button>`
          : `<button type="button" class="boton primario" data-pmac-autorizar-todo="1" ${_ejecutandoLotePermisos ? 'disabled' : ''}>${_ejecutandoLotePermisos ? 'Solicitando permisos…' : 'Autorizar todos los pendientes'}</button>`}
      </footer>`;
  };

  async function alVolverDeAjustesSistema() {
    if (!_modalPermisosMacAbierto || _ejecutandoLotePermisos) return;
    const soloRevalidar = seccionAbiertaEnAjustes;
    seccionAbiertaEnAjustes = null;
    est = await consultarPaquetePermisosMac({
      solicitar: !!soloRevalidar,
      solo: soloRevalidar || null,
    }) || est;
    if (_modalPermisosMacAbierto) pintarModal();
  }

  window.addEventListener('focus', alVolverDeAjustesSistema);
  fondo.classList.remove('oculto');
  pintarModal();

  dlg.onclick = async (e) => {
    if (e.target.closest('[data-pmac-cerrar]') || e.target.closest('[data-pmac-listo]')) {
      return cerrar();
    }
    if (e.target.closest('[data-pmac-posponer]')) {
      E._permisosPosponerSesion = true;
      return cerrar();
    }
    const btnAj = e.target.closest('[data-pmac-ajustes]');
    if (btnAj) {
      seccionAbiertaEnAjustes = btnAj.dataset.pmacId || null;
      await abrirAjustesPermisoMac(btnAj.dataset.pmacAjustes);
      return;
    }
    const btnUno = e.target.closest('[data-pmac-uno]');
    if (btnUno && !_ejecutandoLotePermisos) {
      activoId = btnUno.dataset.pmacUno;
      pintarModal();
      est = await consultarPaquetePermisosMac({ solicitar: true, solo: activoId }) || est;
      activoId = null;
      pintarModal();
      return;
    }
    if (e.target.closest('[data-pmac-autorizar-todo]') && !_ejecutandoLotePermisos) {
      await solicitarPaqueteCompletoPermisosMac(({ estado, activoId: act }) => {
        if (estado) est = estado;
        activoId = act;
        if (_modalPermisosMacAbierto) pintarModal();
      });
      activoId = null;
      if (_modalPermisosMacAbierto) pintarModal();
      if (est?.todos_listos) {
        tostada('Todos los permisos de macOS quedaron autorizados', 2800);
      } else if (est?.denegados?.length) {
        await abrirAjustesPermisoMac(
          est.items?.find((i) => !i.concedido && i.estado === 'denied')?.seccion_ajustes || 'privacidad',
        );
      }
    }
  };
}

async function verificarPermisosPendientesArranque() {
  if (E._permisosPosponerSesion || document.body.classList.contains('en-onboarding-inicial')) return;
  if (document.body.classList.contains('boveda-bloqueada')) return;
  const est = await consultarPaquetePermisosMac({ solicitar: false });
  if (!est || est.todos_listos) return;
  const faltanCriticos = (est.items || []).some((it) => it.critico && !it.concedido);
  if (!faltanCriticos) return;
  await abrirModalPaquetePermisosMac({ motivo: 'arranque' });
}

function renderPanelPermisosMacAjustes(est) {
  const datos = est || E.permisosMac;
  const okN = datos?.total_concedidos ?? 0;
  const totN = datos?.total_requeridos ?? 6;
  const completo = !!datos?.todos_listos;
  const chip = !datos
    ? '<span class="chip">Verificando…</span>'
    : completo
      ? `<span class="chip bien">${okN}/${totN} autorizados</span>`
      : `<span class="chip acento">${okN}/${totN} activos · ${totN - okN} pendiente${totN - okN === 1 ? '' : 's'}</span>`;

  return `<section class="aj-panel" id="aj-panel-permisos-mac">
    <div class="aj-panel-cab">
      <div>
        <h2>Permisos nativos de macOS ${chip}</h2>
        <p>Autoriza de una sola vez carpetas, gestión de apps, terminal, notificaciones, segundo plano y llavero para evitar avisos aislados o funciones limitadas.${datos?.firma?.detalle ? ` Firma activa: <code>${esc(datos.firma.detalle)}</code>.` : ''}</p>
      </div>
      <div class="secreto-fila">
        ${!completo ? `<button type="button" class="boton primario" data-pmac-aj-todos="1">Autorizar pendientes</button>` : ''}
        <button type="button" class="boton" data-pmac-aj-modal="1">Centro de permisos…</button>
      </div>
    </div>
    ${datos ? `<div class="pmac-lista compacta">${htmlFilasPermisosMac(datos, null)}</div>` : ''}
  </section>`;
}
