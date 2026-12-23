/* Git Studio en el visor. */

const GS = {
  mensajes: new Map(),
  enmendar: false,
  abiertos: new Set(),
  ocupado: false,
};
const GS_MAX_LINEAS = 600;

const IC_GS = {
  mas: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" aria-hidden="true"><path d="M8 3.5v9M3.5 8h9"/></svg>',
  menos: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" aria-hidden="true"><path d="M3.5 8h9"/></svg>',
  subir: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M8 13V3.5M4.2 7.3 8 3.5l3.8 3.8"/></svg>',
  bajar: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M8 3v9.5M4.2 8.7 8 12.5l3.8-3.8"/></svg>',
  pr: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="4" cy="3.8" r="1.6"/><circle cx="4" cy="12.2" r="1.6"/><circle cx="12" cy="12.2" r="1.6"/><path d="M4 5.4v5.2M12 10.6V7.2c0-1.3-1-2.4-2.4-2.4H7.6M9.2 3 7.4 4.8l1.8 1.8"/></svg>',
};

function rutaDeGit(cruda) {
  let s = String(cruda).replace(/\t.*$/, '');
  if (s.startsWith('"') && s.endsWith('"')) {
    const bytes = [];
    const t = s.slice(1, -1);
    for (let i = 0; i < t.length; i++) {
      if (t[i] !== '\\') { bytes.push(...new TextEncoder().encode(t[i])); continue; }
      const oct = /^[0-7]{3}/.exec(t.slice(i + 1));
      if (oct) { bytes.push(parseInt(oct[0], 8)); i += 3; continue; }
      const c = t[++i];
      bytes.push({ n: 10, t: 9, r: 13 }[c] ?? c.charCodeAt(0));
    }
    s = new TextDecoder().decode(new Uint8Array(bytes));
  }
  return s;
}

function parsearDiffUnificado(texto) {
  const archivos = [];
  let actual = null;
  let bloque = null;
  const lineas = String(texto || '').split('\n');
  if (lineas[lineas.length - 1] === '') lineas.pop();
  for (const l of lineas) {
    if (l.startsWith('diff --git ')) {
      const m = /^diff --git (?:"?a\/.*?"?) ("?b\/.*)$/.exec(l);
      actual = { ruta: m ? rutaDeGit(m[1]).replace(/^b\//, '') : '', cabecera: [l], bloques: [], binario: false };
      archivos.push(actual);
      bloque = null;
    } else if (!actual) continue;
    else if (l.startsWith('@@')) {
      bloque = { encabezado: l, lineas: [] };
      actual.bloques.push(bloque);
    } else if (bloque) bloque.lineas.push(l);
    else {
      actual.cabecera.push(l);
      if (l.startsWith('+++ ') && !l.includes('/dev/null')) actual.ruta = rutaDeGit(l.slice(4)).replace(/^b\//, '');
      else if (l.startsWith('rename to ')) actual.ruta = rutaDeGit(l.slice(10));
      else if (l.startsWith('Binary files ') || l === 'GIT binary patch') actual.binario = true;
    }
  }
  return archivos;
}

function parcheDeBloque(archivo, i) {
  const b = archivo.bloques[i];
  return [...archivo.cabecera, b.encabezado, ...b.lineas].join('\n') + '\n';
}

function filasDeBloque(bloque, tope) {
  const m = /^@@ -(\d+)(?:,\d+)? \+(\d+)/.exec(bloque.encabezado);
  let a = m ? +m[1] : 1;
  let b = m ? +m[2] : 1;
  return bloque.lineas.slice(0, tope).map((l) => {
    const t = esc(l.slice(1));
    if (l[0] === '\\') return '<tr class="h"><td class="n"></td><td>sin salto de línea al final</td></tr>';
    if (l[0] === '+') return `<tr class="s"><td class="n">${b++}</td><td>+ ${t}</td></tr>`;
    if (l[0] === '-') return `<tr class="r"><td class="n">${a++}</td><td>− ${t}</td></tr>`;
    a++;
    return `<tr><td class="n">${b++}</td><td>  ${t}</td></tr>`;
  }).join('');
}

function conflictosGit(est) {
  if (Array.isArray(est.conflictos)) return est.conflictos.length;
  const marcados = (est.archivos || []).filter((a) => a.conflicto).length;
  return Number(est.conflictos) > 1 ? Number(est.conflictos) : marcados || (est.conflictos ? 1 : 0);
}

function cuerpoDiffGs(a, lado, diff, previa) {
  const d = diff.find((o) => o.ruta === a.ruta);
  if (d?.binario) return '<div class="gd-nota">Archivo binario: se prepara o descarta completo.</div>';
  if (d?.bloques.length) {
    const porBloque = !/^(new file mode|deleted file mode|rename from|rename to|copy from|copy to) /m.test([].concat(d.cabecera).join('\n'));
    let quedan = GS_MAX_LINEAS;
    const bloques = d.bloques.map((b, i) => {
      if (quedan <= 0) return '';
      const filas = filasDeBloque(b, quedan);
      quedan -= b.lineas.length;
      const accion = lado === 'staged' ? 'Quitar bloque' : 'Preparar bloque';
      return `<div class="gs-bloque">
        <div class="gs-bloque-cab">
          <code>${esc(b.encabezado)}</code>
          ${porBloque ? `<button type="button" class="gd-btn" data-gs="bloque" data-gs-lado="${lado}" data-gs-ruta="${esc(a.ruta)}" data-gs-i="${i}" aria-label="${accion} ${i + 1} de ${esc(a.ruta)}">${lado === 'staged' ? IC_GS.menos : IC_GS.mas}<span>${accion}</span></button>` : ''}
        </div>
        <div class="codigo"><table>${filas}</table></div>
      </div>`;
    }).join('');
    return bloques + (quedan < 0 ? '<div class="gd-nota">Diff recortado. Abre el archivo para verlo completo.</div>' : '');
  }
  const p = previa.find((o) => o.ruta === a.ruta);
  if (p?.parche?.length) return vistaParche(p.parche, 200);
  return '<div class="gd-nota">Sin diferencias de texto que mostrar.</div>';
}

function filaGs(a, lado, diff, previa) {
  const clave = `${lado}:${a.ruta}`;
  const abierto = GS.abiertos.has(clave);
  const letra = a.conflicto ? '!' : String((lado === 'staged' ? a.indexStatus : (a.untracked ? '?' : a.worktreeStatus)) || 'M').trim() || 'M';
  const cls = { A: 'add', '?': 'new', D: 'del', R: 'ren', '!': 'del' }[letra] || 'mod';
  const corte = a.ruta.lastIndexOf('/') + 1;
  const accion = (id, etiqueta, icono, extra = '') => `<button type="button" class="icono gs-acc ${extra}" data-gs="${id}" data-gs-ruta="${esc(a.ruta)}" aria-label="${etiqueta} ${esc(a.ruta)}" title="${etiqueta}">${icono}</button>`;
  return `<li class="gs-archivo${a.conflicto ? ' conflicto' : ''}">
    <div class="gs-fila">
      <button type="button" class="gs-nombre" data-gs="ver" data-gs-lado="${lado}" data-gs-ruta="${esc(a.ruta)}" aria-expanded="${abierto}">
        <span class="gd-est ${cls}">${esc(letra)}</span>
        <span class="gs-ruta" title="${esc(a.rutaAnterior ? `${a.rutaAnterior} → ${a.ruta}` : a.ruta)}"><span class="gd-dir">${esc(a.ruta.slice(0, corte))}</span><b>${esc(a.ruta.slice(corte))}</b></span>
      </button>
      ${lado === 'staged'
        ? accion('quitar', 'Quitar de preparados', IC_GS.menos)
        : accion('descartar', 'Descartar cambios de', IC.basura, 'peligro') + accion('preparar', 'Preparar', IC_GS.mas)}
    </div>
    ${abierto ? `<div class="gs-diff">${cuerpoDiffGs(a, lado, diff, previa)}</div>` : ''}
  </li>`;
}

function seccionGs(titulo, lado, lista, diff, previa) {
  const todo = lado === 'staged'
    ? { id: 'quitar-todo', texto: 'Quitar todo', icono: IC_GS.menos }
    : { id: 'preparar-todo', texto: 'Preparar todo', icono: IC_GS.mas };
  return `<section class="gs-seccion" aria-label="${titulo}">
    <header><h4>${titulo} <span class="gs-cuenta">${lista.length}</span></h4>
      ${lista.length ? `<button type="button" class="gd-btn" data-gs="${todo.id}">${todo.icono}<span>${todo.texto}</span></button>` : ''}
    </header>
    ${lista.length
      ? `<ul>${lista.map((a) => filaGs(a, lado, diff, previa)).join('')}</ul>`
      : `<p class="gs-nada">${lado === 'staged' ? 'Nada preparado todavía.' : 'No quedan cambios sin preparar.'}</p>`}
  </section>`;
}

function contadorCommit(mensaje) {
  const titulo = mensaje.split('\n')[0].length;
  return mensaje ? `Título ${titulo}/72` : '';
}

function htmlGitStudio(est, previa = []) {
  const archivos = est.archivos || [];
  const preparados = archivos.filter((a) => a.staged);
  const pendientes = archivos.filter((a) => a.unstaged || a.untracked || a.conflicto);
  const conflictos = conflictosGit(est);
  const mensaje = GS.mensajes.get(est.raiz) || '';
  const puede = preparados.length > 0 && !!mensaje.trim() && !GS.ocupado;
  return `<div class="gs">
    <div class="gs-rama">
      <span class="gs-rama-nom">${IC.rama}<b>${esc(est.rama || 'HEAD')}</b></span>
      <span class="gs-upstream">${esc(est.upstream || 'sin rama remota')}</span>
      ${est.ahead ? `<span class="gs-badge adelante" title="${+est.ahead} commits por publicar">${IC_GS.subir}${+est.ahead}</span>` : ''}
      ${est.behind ? `<span class="gs-badge atras" title="${+est.behind} commits por traer">${IC_GS.bajar}${+est.behind}</span>` : ''}
      <span class="gs-esp"></span>
      <button type="button" class="boton" data-gs="refrescar">${IC.recargar}<span>Refrescar</span></button>
      <button type="button" class="boton" data-gs="push" ${GS.ocupado ? 'disabled' : ''}>${IC_GS.subir}<span>Push</span></button>
      <button type="button" class="boton" data-gs="pr">${IC_GS.pr}<span>Crear PR / MR</span></button>
    </div>
    ${conflictos ? `<div class="gs-conflicto" role="alert">${IC.alerta}<span><b>${conflictos} archivo${conflictos === 1 ? '' : 's'} en conflicto.</b> Resuélvelo y prepáralo antes de confirmar.</span></div>` : ''}
    ${est.limpio && !archivos.length ? `<p class="gs-nada gs-limpio">${IC.check} Árbol de trabajo limpio.</p>` : `
      ${seccionGs('Preparados', 'staged', preparados, parsearDiffUnificado(est.diffStaged), previa)}
      ${seccionGs('Cambios sin preparar', 'unstaged', pendientes, parsearDiffUnificado(est.diffUnstaged), previa)}
      <div class="gs-commit">
        <textarea class="campo gs-mensaje" rows="3" placeholder="Mensaje del commit" aria-label="Mensaje del commit" spellcheck="true">${esc(mensaje)}</textarea>
        <div class="gs-commit-pie">
          <label class="gs-check"><input type="checkbox" class="gs-enmendar" ${GS.enmendar ? 'checked' : ''}> Enmendar último commit</label>
          <span class="gs-contador" aria-live="polite">${contadorCommit(mensaje)}</span>
          <span class="gs-esp"></span>
          <button type="button" class="boton primario" data-gs="confirmar" ${puede ? '' : 'disabled'}>${IC.check}<span>Confirmar cambios</span></button>
        </div>
      </div>`}
  </div>`;
}

const refrescarGitStudio = () => abrirDiffGit(VP.cwdGit, null, { silencioso: true, conservarScroll: true });

async function ejecutarGit(cmd, args, exito) {
  if (GS.ocupado) return null;
  GS.ocupado = true;
  let r = null;
  try {
    r = await invoke(cmd, args);
    if (exito) tostada(exito, 2600);
  } catch (e) {
    tostada(String(e), 7000);
  } finally {
    GS.ocupado = false;
  }
  await refrescarGitStudio();
  return r;
}

async function descartarArchivoGit(cwd, archivo) {
  const r = await dialogo({
    titulo: 'Descartar cambios',
    texto: archivo.untracked
      ? `«${archivo.ruta}» no está en Git: se moverá a la Papelera.`
      : `Se descartarán los cambios locales (preparados y sin preparar) de «${archivo.ruta}», volviendo a HEAD. No se puede deshacer.`,
    botones: [{ texto: 'Descartar', valor: 1, clase: 'peligro' }, { texto: 'Cancelar', valor: null }],
  });
  if (r.boton !== 1) return null;
  return ejecutarGit('git_studio_discard', { cwd, archivos: [archivo.ruta], incluirNoRastreados: !!archivo.untracked, confirmado: true }, 'Cambios descartados');
}

async function accionGitStudio(el) {
  const est = VP.studio;
  if (!est) return;
  const cwd = VP.cwdGit;
  const { gs: accion, gsRuta: ruta, gsLado: lado } = el.dataset;
  const mover = (extra) => ejecutarGit('git_studio_stage', { cwd, archivos: null, parche: null, unstage: false, todo: false, ...extra });
  if (accion === 'ver') {
    const clave = `${lado}:${ruta}`;
    if (!GS.abiertos.delete(clave)) GS.abiertos.add(clave);
    return pintarCuerpoDiffGit();
  }
  if (accion === 'refrescar') return refrescarGitStudio();
  if (accion === 'preparar') return mover({ archivos: [ruta] });
  if (accion === 'quitar') return mover({ archivos: [ruta], unstage: true });
  if (accion === 'preparar-todo') return mover({ todo: true });
  if (accion === 'quitar-todo') return mover({ todo: true, unstage: true });
  if (accion === 'bloque') {
    const diff = parsearDiffUnificado(lado === 'staged' ? est.diffStaged : est.diffUnstaged);
    const archivo = diff.find((o) => o.ruta === ruta);
    if (!archivo) return tostada('Ese bloque ya cambió; actualiza la vista');
    return mover({ parche: parcheDeBloque(archivo, +el.dataset.gsI), archivoObjetivo: ruta, unstage: lado === 'staged' });
  }
  if (accion === 'descartar') {
    const archivo = (est.archivos || []).find((a) => a.ruta === ruta);
    return archivo ? descartarArchivoGit(cwd, archivo) : null;
  }
  if (accion === 'confirmar') {
    const mensaje = (GS.mensajes.get(est.raiz) || '').trim();
    if (!mensaje || !(est.archivos || []).some((a) => a.staged)) return;
    const r = await ejecutarGit('git_studio_commit', { cwd, mensaje, enmendar: GS.enmendar }, GS.enmendar ? 'Último commit enmendado' : 'Commit creado');
    if (r !== null) {
      GS.mensajes.delete(est.raiz);
      GS.enmendar = false;
      pintarCuerpoDiffGit();
    }
    return;
  }
  if (accion === 'push') return ejecutarGit('git_studio_push', { cwd, remoto: null, rama: null, setUpstream: !est.upstream }, 'Cambios publicados');
  if (accion === 'pr') return abrirModalPr(cwd, est);
}

function abrirModalPr(cwd, est) {
  const f = $('#fondo-dialogo');
  const d = $('#dialogo');
  const snap = est.snapshotPr || {};
  d.className = 'dialogo rm-dialogo ol2-modal';
  d.setAttribute('aria-label', 'Crear PR o MR');
  d.innerHTML = `
    <div class="ol2-cab">
      <div><h3>Crear PR / MR</h3><p>Desde <code>${esc(est.rama || 'HEAD')}</code></p></div>
      <button type="button" class="icono rm-cerrar" data-pr="cerrar" aria-label="Cerrar">${IC.cerrar}</button>
    </div>
    <div class="ol2-cuerpo">
      <label class="ol2-campo"><span>Título</span><input class="campo" data-pr-campo="titulo" value="${esc(snap.tituloSugerido || '')}" spellcheck="true"></label>
      <label class="ol2-campo"><span>Descripción</span><textarea class="campo" data-pr-campo="cuerpo" rows="9">${esc(snap.cuerpoSugerido || '')}</textarea></label>
      <label class="ol2-campo"><span>Rama base</span><input class="campo" data-pr-campo="base" placeholder="main" spellcheck="false"></label>
      <label class="gs-check"><input type="checkbox" data-pr-campo="borrador"> Crear como borrador</label>
    </div>
    <div class="rm-pie">
      <button type="button" class="boton" data-pr="cerrar">Cancelar</button>
      <button type="button" class="boton primario" data-pr="crear">${IC_GS.pr}<span>Crear</span></button>
    </div>`;
  const campo = (n) => d.querySelector(`[data-pr-campo="${n}"]`);
  const crear = d.querySelector('[data-pr="crear"]');
  const validar = () => { crear.disabled = !campo('titulo').value.trim(); };
  const tocados = new Set();
  const cerrar = () => {
    f.classList.add('oculto');
    d.className = 'dialogo';
    d.innerHTML = '';
    d.oninput = d.onclick = null;
  };
  d.oninput = (e) => { tocados.add(e.target.dataset.prCampo); validar(); };
  d.onclick = async (e) => {
    const a = e.target.closest('[data-pr]')?.dataset.pr;
    if (a === 'cerrar') return cerrar();
    if (a !== 'crear') return;
    crear.disabled = true;
    try {
      const r = await invoke('git_studio_crear_pr', {
        cwd, titulo: campo('titulo').value.trim(), cuerpo: campo('cuerpo').value,
        base: campo('base').value.trim() || null, borrador: campo('borrador').checked, soloPrevisualizar: false,
      });
      cerrar();
      const url = /^https:\/\//.test(r?.url || '') ? r.url : null;
      tostada(url ? 'PR creado' : 'Solicitud enviada', 6000, url ? { texto: 'Abrir', fn: () => llamar('abrir_url', { url }) } : null);
    } catch (err) {
      tostada(String(err), 8000);
      validar();
    }
  };
  f.classList.remove('oculto');
  validar();
  campo('titulo').focus();

  invoke('git_studio_crear_pr', { cwd, titulo: null, cuerpo: null, base: null, borrador: false, soloPrevisualizar: true })
    .then((p) => {
      if (!p || !d.classList.contains('ol2-modal')) return;
      for (const n of ['titulo', 'cuerpo', 'base']) {
        if (p[n] && !tocados.has(n) && campo(n) && !campo(n).value) campo(n).value = p[n];
      }
      validar();
    })
    .catch(() => {});
}

$('#panel')?.addEventListener('click', (e) => {
  const el = e.target.closest?.('[data-gs]');
  if (el && !el.disabled) accionGitStudio(el);
});
$('#panel')?.addEventListener('input', (e) => {
  if (!e.target.matches?.('.gs-mensaje') || !VP.studio) return;
  GS.mensajes.set(VP.studio.raiz, e.target.value);
  const caja = e.target.closest('.gs-commit');
  caja.querySelector('.gs-contador').textContent = contadorCommit(e.target.value);
  caja.querySelector('[data-gs="confirmar"]').disabled = !e.target.value.trim() || !VP.studio.archivos?.some((a) => a.staged);
});
$('#panel')?.addEventListener('change', (e) => {
  if (e.target.matches?.('.gs-enmendar')) GS.enmendar = e.target.checked;
});
