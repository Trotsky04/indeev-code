/* Duplicar y bifurcar una conversación. */

async function mensajesDeChat(c) {
  const x = hiloDeChat(c.id);
  if (x && !x.porCargar) return x.mensajes.filter((m) => !m.efimero && ['usuario', 'asistente', 'herramienta', 'sistema'].includes(m.rol));
  const cid = typeof idCanonico === 'function' ? idCanonico(c.id) : c.id;
  if (c.conv || (typeof convDe === 'function' && convDe(cid)) || c.proveedor === 'gemini') {
    const ls = await invoke('diario_leer', { id: cid, max: 3000 }).catch(() => []);
    return ls.filter((m) => !m.efimero);
  }
  return c.proveedor === 'codex' ? invoke('codex_transcripcion', { id: c.id }) : invoke('transcripcion', { archivo: c.archivo });
}

async function elegirOpcionesCopia(c, titulo, esRama) {
  const disp = provDisponibles();
  if (!disp.length) return null;
  const info = await invoke('git_info', { cwd: c.cwd }).catch(() => ({ esGit: false }));
  const actual = disp.includes(c.proveedor) ? c.proveedor : disp[0];
  const slugSug = String(c.titulo || 'rama')
    .toLowerCase()
    .normalize('NFD').replace(/[\u0300-\u036f]/g, '')
    .replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '')
    .slice(0, 26) || 'rama';

  if (typeof abrirModal !== 'function') {
    const r = await dialogo({
      titulo,
      texto: 'Será un chat nuevo; el original queda igual.',
      botones: [{ texto: 'Cancelar', valor: null }, ...disp.map((k) => ({ texto: PROV[k].nombre, valor: k, clase: k === actual ? 'primario' : '' }))],
    });
    return r.boton ? { prov: r.boton, worktree: false, nombreRama: '', dividir: false } : null;
  }

  return new Promise((resolver) => {
    let resuelto = false;
    const estado = { prov: actual, worktree: false, dividir: false };
    const terminar = (val) => {
      if (resuelto) return;
      resuelto = true;
      cerrarModal();
      resolver(val);
    };
    const html = `<div class="dup-modal">
      <p class="ayuda" style="margin:0 0 12px">Se creará un chat independiente; el original no se modifica. Elige el proveedor y si deseas aislar su árbol de archivos.</p>
      <label class="dup-lbl">Proveedor para ${esRama ? 'la bifurcación' : 'la copia'}</label>
      <div class="aj-prov-opciones dup-provs">
        ${disp.map((k) => `<button type="button" class="aj-prov-op${k === actual ? ' on' : ''}" data-dup-prov="${k}">
          ${typeof badgeProv === 'function' ? badgeProv(k) : ''}
          <div class="aj-prov-op-txt">
            <b>${esc(PROV[k].nombre)}</b>
            <small>${k === c.proveedor ? 'Mismo proveedor' : 'Traspaso completo de contexto'}</small>
          </div>
        </button>`).join('')}
      </div>

      <div class="dup-opciones">
        <div class="aj-toggle-card dup-wt-card${!info?.esGit ? ' deshab' : ''}" data-dup-card="wt">
          <div>
            <b>${IC.rama} Aislar en git worktree</b>
            <small>${info?.esGit
              ? `Checkout limpio desde ${esc(info.rama || 'HEAD')} en ~/.indeev-code/worktrees para trabajar en paralelo sin pisar archivos`
              : 'No disponible: esta carpeta no es un repositorio Git'}</small>
          </div>
          <button type="button" class="interruptor-ui" data-dup-toggle="worktree" ${!info?.esGit ? 'disabled' : ''}></button>
        </div>
        <div class="dup-wt-extra oculto" id="dup-wt-extra">
          <label>Nombre de la rama aislada (<code>indeev/&lt;nombre&gt;</code>)
            <input class="campo" id="dup-wt-rama" value="${esc(slugSug)}-${esc(actual)}" spellcheck="false" placeholder="experimento-paralelo">
          </label>
        </div>

        <div class="aj-toggle-card" data-dup-card="div">
          <div>
            <b>${IC.dividir} Abrir lado a lado en vista dividida</b>
            <small>Muestra el chat original y la nueva rama juntos para compararlos en tiempo real</small>
          </div>
          <button type="button" class="interruptor-ui" data-dup-toggle="dividir"></button>
        </div>
      </div>

      <div class="d-botones" style="margin-top:16px">
        <button type="button" class="boton" data-dup-cancelar="1">Cancelar</button>
        <button type="button" class="boton primario" data-dup-ok="1">${esRama ? 'Crear bifurcación' : 'Duplicar chat'}</button>
      </div>
    </div>`;

    abrirModal(titulo, html, (d) => {
      const inpRama = d.querySelector('#dup-wt-rama');
      const cajaExtra = d.querySelector('#dup-wt-extra');
      const btnWt = d.querySelector('[data-dup-toggle="worktree"]');
      const btnDiv = d.querySelector('[data-dup-toggle="dividir"]');
      const sincronizar = () => {
        btnWt?.classList.toggle('on', estado.worktree);
        btnDiv?.classList.toggle('on', estado.dividir);
        cajaExtra?.classList.toggle('oculto', !estado.worktree);
      };
      d.addEventListener('click', (e) => {
        const pv = e.target.closest('[data-dup-prov]');
        if (pv) {
          const prevProv = estado.prov;
          estado.prov = pv.dataset.dupProv;
          d.querySelectorAll('[data-dup-prov]').forEach((b) => b.classList.toggle('on', b === pv));
          if (inpRama && inpRama.value.endsWith(`-${prevProv}`)) {
            inpRama.value = inpRama.value.slice(0, -prevProv.length) + estado.prov;
          }
          return;
        }
        const tg = e.target.closest('[data-dup-toggle]');
        if (tg && !tg.disabled) {
          const k = tg.dataset.dupToggle;
          estado[k] = !estado[k];
          if (k === 'worktree' && estado.worktree && !estado.dividir) estado.dividir = true;
          sincronizar();
          if (k === 'worktree' && estado.worktree) setTimeout(() => inpRama?.select(), 20);
          return;
        }
        if (e.target.closest('[data-dup-cancelar]')) return terminar(null);
        if (e.target.closest('[data-dup-ok]')) {
          return terminar({
            prov: estado.prov,
            worktree: estado.worktree,
            nombreRama: inpRama?.value?.trim() || '',
            dividir: estado.dividir,
          });
        }
      });
      d.addEventListener('keydown', (e) => {
        if (e.key === 'Enter' && !e.shiftKey) {
          e.preventDefault();
          d.querySelector('[data-dup-ok]')?.click();
        }
      });

      const obs = new MutationObserver(() => {
        if (!document.body.contains(d)) { obs.disconnect(); if (!resuelto) { resuelto = true; resolver(null); } }
      });
      obs.observe(document.body, { childList: true });
    });
  });
}

async function duplicarChat(c, { hasta = null, prov = null, worktree = false, nombreRama = '', dividir = false, sesionParaFork = null, configuracionFork = null } = {}) {
  let usarWt = !!worktree;
  let ramaPedida = nombreRama;
  let abrirAlLado = !!dividir;
  if (!prov) {
    const op = await elegirOpcionesCopia(c, hasta == null ? `Duplicar «${c.titulo}»` : 'Bifurcar desde este mensaje', hasta != null);
    if (!op) return;
    prov = op.prov;
    usarWt = !!op.worktree;
    ramaPedida = op.nombreRama || '';
    abrirAlLado = !!op.dividir;
  }
  let ms;
  try { ms = await mensajesDeChat(c); } catch (e) { return tostada(`No pude leer el chat: ${e}`); }
  if (hasta != null) ms = ms.slice(0, hasta);

  let cwdDestino = configuracionFork?.cwd || c.cwd;
  let infoWt = null;
  if (usarWt) {
    try {
      infoWt = await llamar('worktree_crear', { cwd: c.cwd, nombre: ramaPedida || `${c.titulo}-${prov}` });
      cwdDestino = infoWt.cwd;
      (E._raices ||= {})[cwdDestino] = infoWt.raiz || c.cwd;
      if (typeof sincronizarColoresProyectos === 'function') sincronizarColoresProyectos();
    } catch (_) { return; }
  }

  const hiloOrig = hiloDeChat(c.id);
  const ficha = configuracionFork && { titulo: c.titulo, configuracionInicial: configuracionFork };
  const x = crearHilo(cwdDestino, ficha, prov);
  if (infoWt) x.gitInfo = infoWt;
  x.titulo = `${c.titulo} · ${usarWt ? `wt:${(infoWt?.rama || 'worktree').replace(/^indeev\//, '')}` : (hasta == null ? 'copia' : 'rama')}`.slice(0, 76);
  x.origen = { id: typeof idCanonico === 'function' ? idCanonico(c.id) : c.id, titulo: c.titulo, hastaSeq: hasta != null ? (ms[ms.length - 1]?.seq || hasta) : null };
  x.mensajes = ms.map((m) => ({ ...m, el: undefined, historia: true, _enDiario: false }));
  x.historial = ms.filter((m) => m.rol === 'usuario' && m.texto).map((m) => m.texto);

  const soportaFork = ['claude', 'codex'].includes(prov) || (prov === 'gemini' && E.cuentaGemini?.harness === 'antigravity');
  const idNativo = (typeof convDe === 'function' && convDe(c.id)?.sesiones?.[prov]?.id) || (!c.conv ? c.id : null);
  const nativa = sesionParaFork || (!usarWt && prov === c.proveedor && soportaFork && hasta == null && (c.provs?.length || 1) <= 1 ? idNativo : null);
  if (nativa) { x.bifurcarDe = nativa; x.propio = true; }
  else if (ms.length || usarWt) {
    const notaWt = usarWt ? ` Trabajas en un git worktree aislado (${cwdDestino}, rama ${infoWt?.rama || 'propia'}) para no pisar archivos del árbol principal.` : '';
    x.traspaso = ms.length
      ? textoTraspaso(ms, `[Contexto: este chat nuevo es una ${hasta == null ? 'copia' : 'rama'} de «${c.titulo}», trabajado con ${PROV[c.proveedor]?.nombre || c.proveedor}.${notaWt} Esta es la conversación${hasta == null ? '' : ' hasta el punto de la bifurcación'} (lo más reciente completo); continúa desde ahí sin repetir trabajo:]`, { convId: x.origen.id })
      : `[Contexto:${notaWt}]`;
  }
  if (abrirAlLado) {
    const baseVis = visibles();
    if (hiloOrig && !baseVis.includes(hiloOrig.id) && baseVis.length < MAX_PANELES) baseVis.push(hiloOrig.id);
    if (!baseVis.includes(x.id)) {
      if (baseVis.length >= MAX_PANELES) baseVis[baseVis.length - 1] = x.id;
      else baseVis.push(x.id);
    }
    E.visibles = baseVis;
    E.activo = x.id;
    irA('hilos');
  } else {
    mostrarHilo(x.id);
  }
  pintarCabeceraHilo(x);
  pintarMensajes(x);
  agregar(x, {
    rol: 'sistema',
    efimero: true,
    texto: `${hasta == null ? 'Copia' : 'Rama'} de «${c.titulo}» · sigue con ${PROV[prov].nombre}${usarWt ? ` · aislado en worktree (${infoWt?.rama || corta(cwdDestino)})` : (nativa ? ' (sesión nativa copiada)' : '')}`,
  });
  x.ui.texto.focus();
  return x;
}

function chatDeHilo(x) {
  const cid = x.conv || x.sessionId;
  return (cid && E.chats.find((c) => c.id === cid || c.id === x.sessionId)) || { id: cid, titulo: x.titulo, cwd: x.cwd, proveedor: x.proveedor, archivo: x.archivo, conv: !!x.conv };
}
document.addEventListener('contextmenu', (e) => {
  const el = e.target.closest('.hilo-pane .msg, .hilo-pane .herr');
  if (!el || window.getSelection()?.toString()) return;
  const pane = el.closest('.hilo-pane');
  const x = E.hilos.get(+pane.dataset.hilo);
  if (!x) return;
  const i = x.mensajes.findIndex((m) => m.el && (el === m.el || el.contains(m.el) || m.el.contains(el)));
  if (i < 0) return;
  e.preventDefault();
  abrirMenu(e.clientX / zoomActual(), e.clientY / zoomActual(), [
    { texto: 'Bifurcar desde aquí…', icono: 'chat', accion: () => duplicarChat(chatDeHilo(x), { hasta: i + 1 }) },
    { texto: 'Duplicar el chat completo…', icono: 'chat', accion: () => duplicarChat(chatDeHilo(x)) },
    { texto: 'Copiar texto', icono: 'lapiz', accion: () => navigator.clipboard.writeText(x.mensajes[i].texto || '').then(() => tostada('Copiado')) },
  ]);
});
