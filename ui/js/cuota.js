/* Cuota por proveedor. */

const CUOTA = { t: 0, tGemini: 0, cargando: false, actualizadoMs: 0, ts: {} };
const hoyClave = () => 'gc-consumo-' + new Date().toISOString().slice(0, 10);

function parsearFechaReinicioTexto(txt) {
  const s = String(txt || '').trim();
  if (!s) return 0;
  const iso = Date.parse(s);
  if (iso && iso > Date.now() - 60e3) return iso;

  const mHora = s.match(/(?:([A-Za-z]{3})\s+(\d{1,2})(?:,?\s+at)?\s+)?(\d{1,2})(?::(\d{2}))?\s*(am|pm)?/i);
  if (!mHora) return 0;
  const ahora = new Date();
  const d = new Date(ahora);
  const tieneFechaExplicita = !!(mHora[1] && mHora[2]);
  if (tieneFechaExplicita) {
    const meses = { jan: 0, feb: 1, mar: 2, apr: 3, may: 4, jun: 5, jul: 6, aug: 7, sep: 8, oct: 9, nov: 10, dec: 11 };
    const mes = meses[mHora[1].toLowerCase()];
    if (mes !== undefined) { d.setMonth(mes, +mHora[2]); }
  }
  let h = +mHora[3];
  const min = +(mHora[4] || 0);
  const ap = (mHora[5] || '').toLowerCase();
  if (ap === 'pm' && h < 12) h += 12;
  if (ap === 'am' && h === 12) h = 0;
  if (h > 23 || min > 59) return 0;
  d.setHours(h, min, 0, 0);
  if (tieneFechaExplicita) {
    if (d.getTime() < ahora.getTime() - 12 * 3600e3) d.setFullYear(d.getFullYear() + 1);
  } else if (d.getTime() <= ahora.getTime() + 15e3) {
    d.setDate(d.getDate() + 1);
  }
  return d.getTime();
}

function parsearUsoClaude(t) {
  const ventanas = [];
  for (const m of String(t || '').matchAll(/^Current ([^:]+):\s*(\d+)% used(?:\s*·\s*resets ([^\n(]+))?/gm)) {
    const nombre = m[1].replace(/^week \(all models\)$/i, 'Semana').replace(/^week \((.+)\)$/i, '$1').replace(/^session$/i, 'Sesión').replace(/^week$/i, 'Semana');
    const reiniciaTxt = (m[3] || '').trim();
    ventanas.push({ nombre, pct: +m[2], reinicia: reiniciaTxt, reiniciaMs: parsearFechaReinicioTexto(reiniciaTxt) });
  }
  if (!ventanas.length) return null;
  const api = /API|pay.as.you.go|Console/i.test(t) && !/subscription/i.test(t);
  return { ventanas, plan: api ? 'API' : 'Suscripción' };
}

function parsearCuotaCodex(r) {
  const l = r?.rateLimits || {};
  const v = [];
  const nom = (w) => (w.windowDurationMins >= 10000 ? 'Semana' : w.windowDurationMins >= 300 ? `${Math.round(w.windowDurationMins / 60)} h` : `${w.windowDurationMins} min`);
  const fecha = (s) => (s ? new Date(s * 1000).toLocaleString('es-MX', { weekday: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' }) : '');
  const bolsas = Object.entries(r?.rateLimitsByLimitId || {});
  if (!bolsas.some(([id]) => id === (l.limitId || 'codex'))) bolsas.unshift([l.limitId || 'codex', l]);
  for (const [limite, bolsa] of bolsas) {
    for (const w of [bolsa?.primary, bolsa?.secondary]) {
      if (!Number.isFinite(w?.usedPercent)) continue;
      const prefijo = limite === 'codex' ? '' : (bolsa.limitName || limite) + ' · ';
      v.push({ nombre:prefijo + nom(w), limite, modelo:bolsa.normalModelSlug, usoReal:w.usedPercent,
        pct:Math.round(w.usedPercent), reinicia:fecha(w.resetsAt), reiniciaMs:w.resetsAt ? w.resetsAt * 1000 : 0 });
    }
  }
  if (!v.length) return null;
  const c = l.credits;
  return { ventanas: v, ordinario:r?.ordinaryUsageAllowed, plan: l.planType || '', creditos: c ? (c.unlimited ? 'ilimitados' : c.hasCredits ? `saldo ${c.balance}` : 'sin créditos') : null };
}

function textoCuotaCodex(r) {
  const q = parsearCuotaCodex(r);
  if (!q) return 'Sin datos de cuota disponibles.';
  return `**Codex** · plan ${q.plan || '—'}\n\n` + q.ventanas.map((w) => `- ${w.nombre}: **${w.pct}%** usado (${Math.max(0, 100 - w.pct)}% restante)${w.reinicia ? ` · se renueva ${w.reinicia}` : ''}`).join('\n') + (q.creditos ? `\n- Créditos: ${q.creditos}` : '');
}

function parsearCuotaAntigravity(cuenta) {
  if (!cuenta || cuenta.harness !== 'antigravity' || (!cuenta.google && !cuenta.tipo)) return null;
  const fecha = (iso) => {
    const ms = Date.parse(iso || '');
    if (!ms || ms <= 0) return '';
    return new Date(ms).toLocaleString('es-MX', { weekday: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' });
  };
  const nombreGrupo = (g) => String(g || '').replace(/\s+models$/i, '').replace(/Claude and GPT/i, 'Claude/GPT').trim();
  const nombreVentana = (w, fallback) => ({ weekly: 'semana', '5h': '5 h' }[w] || w || fallback || '');
  const ventanas = [];
  const grupos = cuenta.cuota?.groups;
  if (Array.isArray(grupos) && grupos.length) {
    for (const g of grupos) {
      const gn = nombreGrupo(g.name);
      for (const b of g.buckets || []) {
        const frac = typeof b.remaining_fraction === 'number' ? b.remaining_fraction : (typeof b.remainingFraction === 'number' ? b.remainingFraction : null);
        if (frac === null) continue;
        const usado = Math.max(0, Math.min(100, Math.round((1 - frac) * 100)));
        const vn = nombreVentana(b.window, b.name);
        const rawIso = b.reset_time || b.resetTime || '';
        const msReset = Date.parse(rawIso) || 0;
        ventanas.push({ usoReal:(1 - frac) * 100, nombre: gn && vn ? `${gn} · ${vn}` : gn || vn || 'Uso', pct: usado, reinicia: fecha(rawIso), reiniciaMs: msReset });
      }
    }
  }
  if (!ventanas.length && cuenta.uso) {
    for (const l of String(cuenta.uso).split('\n')) {
      const p = l.trim().split(/\t+|\s{2,}/).map((s) => s.trim()).filter(Boolean);
      if (p.length < 2) continue;
      const idxPct = p.findIndex((col) => /(\d+(?:\.\d+)?)%/.test(col));
      if (idxPct < 0) continue;
      const m = p[idxPct].match(/(\d+(?:\.\d+)?)%/);
      const val = parseFloat(m[1]);

      const usado = /used|usado/i.test(p[idxPct]) ? Math.round(val) : Math.round(100 - val);
      const vn = idxPct > 1 ? (/weekly/i.test(p[1]) ? 'semana' : /five hour|5h/i.test(p[1]) ? '5 h' : p[1]) : '';
      const rawCol = p[idxPct + 1] || '';
      ventanas.push({
        nombre: vn ? `${nombreGrupo(p[0])} · ${vn}` : nombreGrupo(p[0]),
        pct: Math.max(0, Math.min(100, usado)),
        reinicia: fecha(rawCol),
        reiniciaMs: Date.parse(rawCol) || parsearFechaReinicioTexto(rawCol),
      });
    }
  }
  if (!ventanas.length) return null;
  return { ventanas, plan: E.geminiPlan || cuenta.plan || 'Suscripción' };
}

const CUOTA_EVENTO_VIGENCIA_MS = 30 * 60_000;

async function clasificarCuota(proveedor, eventoJson, textoFallback) {
  try {
    const c = await invoke('cuota_clasificar_evento', {
      proveedor,
      evento: eventoJson ?? null,
      texto: String(textoFallback || '').slice(0, 4000) || null,
    });
    return c && typeof c === 'object' && typeof c.esCuota === 'boolean' ? c : null;
  } catch {
    return null;
  }
}

function textoFuenteCuota(fuente) {
  if (fuente === 'protocolo') return 'Protocolo';
  if (fuente === 'regex' || fuente === 'heuristica') return 'Heurística';
  return '';
}

const MAX_ESPERA_CUOTA_MS = 30 * 86400e3;

const reinicioPlausible = (ms) => Number.isFinite(ms) && ms > Date.now() && ms - Date.now() <= MAX_ESPERA_CUOTA_MS;

function msReinicioDeclarado(c) {
  const u = Number(c?.resetUnix || c?.resetAtUnix || c?.resetUnixProximo || 0);
  if (Number.isFinite(u) && u > 0) return u * 1000;
  const t = Date.parse(c?.resetIso || c?.resetIsoProximo || '');
  return Number.isFinite(t) ? t : 0;
}

function msReinicioCuota(c) {
  const ms = msReinicioDeclarado(c);
  return reinicioPlausible(ms) ? ms : 0;
}

function horaExactaReinicio(ms) {
  if (!ms) return '';
  const d = new Date(ms);
  const lejos = Math.abs(ms - Date.now()) > 20 * 3600e3;
  return d.toLocaleString('es-MX', lejos
    ? { weekday: 'short', day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' }
    : { hour: '2-digit', minute: '2-digit' });
}

function detallesCuota(c) {
  const partes = [];
  const motivo = c?.motivoHumano || '';
  if (motivo) partes.push({ k: 'motivo', t: motivo });
  if (c?.pctRestante != null && Number.isFinite(Number(c.pctRestante))) partes.push({ k: 'restante', t: `${Math.round(Number(c.pctRestante))}% restante` });
  const ms = msReinicioCuota(c);
  if (ms) partes.push({ k: 'reinicio', t: `Reinicia ${horaExactaReinicio(ms)}` });
  const fuente = textoFuenteCuota(c?.fuente);
  if (fuente) partes.push({ k: 'fuente', t: `Fuente: ${fuente}` });
  return partes;
}

function registrarEventoCuota(prov, c, crudo = null) {
  if (!prov || !c?.esCuota) return;
  (CUOTA.eventos ||= {})[prov] = { ...c, ts: Date.now(), crudo: crudo || CUOTA.eventos?.[prov]?.crudo || null };
  repintarPopoverCuotaSiAbierto();
}

function eventoCuotaVigente(prov) {
  const ev = CUOTA.eventos?.[prov];
  if (!ev) return null;
  const declarado = msReinicioDeclarado(ev);
  const vencido = declarado && declarado <= Date.now();
  if (vencido || (!msReinicioCuota(ev) && Date.now() - ev.ts > CUOTA_EVENTO_VIGENCIA_MS)) {
    delete CUOTA.eventos[prov];
    return null;
  }
  return ev;
}

function eventoCrudoCuotaReciente(prov) {
  const r = CUOTA.rechazos?.[prov];
  return r && Date.now() - r.ts < 2 * 60_000 ? r.crudo : null;
}

function anotarRechazoCuota(prov, crudo) {
  (CUOTA.rechazos ||= {})[prov] = { crudo, ts: Date.now() };
  clasificarCuota(prov, crudo, '').then((c) => registrarEventoCuota(prov, c, crudo));
}

function registrarSnapshotCuota(prov, q) {
  if (!q?.ventanas?.length) return Promise.resolve();
  return Promise.resolve(invoke('cuota_registrar_snapshot', {
    proveedor: prov,
    snapshot: {
      plan: q.plan || null, ordinario:q.ordinario,
      fuente: 'ui',
      ventanas: q.ventanas.map((w) => ({
        nombre: w.nombre,
        pctUsado: Math.max(0, Math.min(100, w.usoReal ?? w.pct ?? 0)), limite:w.limite, modelo:w.modelo,
        resetUnix: reinicioPlausible(w.reiniciaMs) ? Math.floor(w.reiniciaMs / 1000) : null,
        resetTexto: w.reinicia || null,
      })),
    },
  })).catch(() => {});
}

async function sincronizarCuotasNucleo({ refrescar = false } = {}) {
  let est = null;
  try { est = await invoke('cuotas_estado_cmd', { refrescar }); } catch { return null; }
  for (const f of est?.proveedores || []) {
    if (!f?.bloqueadoPorCuota || eventoCuotaVigente(f.proveedor)) continue;
    registrarEventoCuota(f.proveedor, {
      esCuota: true,
      fuente: f.fuente,
      pctRestante: f.pctRestanteMin,
      resetUnix: f.resetUnixProximo,
      resetIso: f.resetIsoProximo,
      motivoHumano: 'Cuota agotada',
    });
  }
  return est;
}

function snapshotCuotasCache() {
  const limpiarQ = (q) => (q && Array.isArray(q.ventanas) && q.ventanas.length
    ? {
        plan: q.plan || '',
        creditos: q.creditos || null,
        ventanas: q.ventanas.map((w) => ({
          nombre: w.nombre,
          pct: Math.max(0, Math.min(100, Math.round(w.pct || 0))),
          reinicia: w.reinicia || '',
          reiniciaMs: w.reiniciaMs || 0,
        })),
      }
    : null);
  return {
    actualizadoMs: CUOTA.actualizadoMs || 0,
    ts: { ...(CUOTA.ts || {}) },
    claude: limpiarQ(CUOTA.claude),
    codex: limpiarQ(CUOTA.codex),
    gemini: limpiarQ(CUOTA.gemini),
  };
}

function hidratarCuotasDesdeCache(c) {
  if (!c || typeof c !== 'object') return;
  for (const k of ['claude', 'codex', 'gemini']) {
    if (c[k] && Array.isArray(c[k].ventanas) && c[k].ventanas.length) {
      CUOTA[k] = c[k];
    }
  }
  if (c.ts && typeof c.ts === 'object') CUOTA.ts = { ...CUOTA.ts, ...c.ts };
  if (c.actualizadoMs) {
    CUOTA.actualizadoMs = c.actualizadoMs;

    if (Date.now() - c.actualizadoMs < 90e3 && !cuotaTieneVentanaVencida()) {
      CUOTA.t = c.actualizadoMs;
    }
  }
}

function cuotaTieneVentanaVencida() {
  const ahora = Date.now();
  for (const k of ['claude', 'codex', 'gemini']) {
    const p = typeof PROV !== 'undefined' ? PROV[k] : null;
    if (!p?.disponible || (p.prefCuota && !pref(p.prefCuota, true))) continue;
    const q = CUOTA[k];
    if (!q?.ventanas) continue;
    if (q.ventanas.some((w) => w.reiniciaMs > 0 && ahora >= w.reiniciaMs)) return true;
  }
  return false;
}

function textoCuentaRegresivaMs(msObjetivo) {
  if (!msObjetivo || msObjetivo <= 0 || msObjetivo - Date.now() > MAX_ESPERA_CUOTA_MS) return '';
  const diff = msObjetivo - Date.now();
  if (diff <= 0) return 'reiniciando…';
  const mins = Math.max(1, Math.round(diff / 60e3));
  if (mins < 60) return `en ${mins} min`;
  const h = Math.floor(mins / 60);
  const m = mins % 60;
  if (h < 24) return m > 0 ? `en ${h} h ${m} min` : `en ${h} h`;
  const d = Math.floor(h / 24);
  const hr = h % 24;
  return hr > 0 ? `en ${d} d ${hr} h` : `en ${d} d`;
}

function textoReinicioVentana(w) {
  if (!w) return '';
  const cd = textoCuentaRegresivaMs(w.reiniciaMs);
  if (cd && w.reinicia) return `Reinicia ${cd} (${w.reinicia})`;
  if (cd) return `Reinicia ${cd}`;
  if (w.reinicia) return `Renueva: ${w.reinicia}`;
  return '';
}

async function refrescarAntigravity({ sinRepintar = false } = {}) {
  CUOTA.tGemini = Date.now();
  const c = await invoke('gemini_cuenta').catch(() => null);
  if (!c) return null;
  E.cuentaGemini = c;
  const agy = c.harness === 'antigravity';
  PROV.gemini.nombre = agy ? 'Antigravity' : 'Gemini';
  PROV.gemini.iterm = agy || !!E.proveedores?.gemini?.instalado;
  PROV.gemini.disponible = (agy || !!E.proveedores?.gemini?.instalado) && !!c.tipo && pref('provGemini', true);
  if (agy) aplicarCatalogoGemini(c);
  const nuevaQ = PROV.gemini.disponible ? parsearCuotaAntigravity(c) : null;
  if (!PROV.gemini.disponible) {
    CUOTA.gemini = null;
  } else if (nuevaQ) {
    CUOTA.gemini = nuevaQ;
    CUOTA.ts.gemini = Date.now();
    CUOTA.actualizadoMs = Date.now();
    if (typeof guardarCacheEstado === 'function') guardarCacheEstado();
  }
  if (!sinRepintar) pintarCuota();
  return c;
}

async function actualizarCuota(forzar) {
  const vencida = cuotaTieneVentanaVencida();
  const ttl = vencida ? 30e3 : 2 * 60e3;
  if (CUOTA.cargando || (!forzar && Date.now() - CUOTA.t < ttl)) return pintarCuota();
  CUOTA.cargando = true;
  CUOTA.t = Date.now();
  pintarCuota();
  repintarPopoverCuotaSiAbierto();

  let cambio = false;
  const tareas = [];
  for (const [k, p] of Object.entries(PROV)) {
    if (!p.disponible || (p.prefCuota && !pref(p.prefCuota, true)) || typeof p.leerCuota !== 'function') {
      if (!p.disponible && CUOTA[k]) { CUOTA[k] = null; cambio = true; }
      continue;
    }
    tareas.push(
      p.leerCuota()
        .then(async (q) => {
          if (q && Array.isArray(q.ventanas) && q.ventanas.length) {
            CUOTA[k] = q;
            CUOTA.ts[k] = Date.now();
            CUOTA.actualizadoMs = Date.now();
            cambio = true;
            await registrarSnapshotCuota(k, q);
          }
          pintarCuota();
          repintarPopoverCuotaSiAbierto();
        })
        .catch(() => {})
    );
  }
  await Promise.all(tareas);
  CUOTA.cargando = false;
  if (cambio && typeof guardarCacheEstado === 'function') guardarCacheEstado();
  pintarCuota();
  repintarPopoverCuotaSiAbierto();
}

function barra(nombre, w, titulo) {
  const pct = Math.max(0, Math.min(100, Math.round(w.pct || 0)));
  const cls = pct >= 95 ? 'lleno' : pct >= 75 ? 'alto' : '';
  return `<div class="c-fila" title="${esc(titulo)}${w.reinicia ? ' · se renueva ' + esc(w.reinicia) : ''}"><span class="c-nom">${esc(nombre)}</span><span class="c-barra"><i class="${cls}" style="width:${pct}%"></i></span><span class="c-pct">${pct}%</span></div>`;
}

function pintarCuota() {
  const c = $('#cuota');
  if (!c) return;
  c.removeAttribute('title');
  if (!pref('mostrarCuota', true)) {
    c.innerHTML = '';
    cerrarPopoverCuota();
    return;
  }
  const items = [];
  for (const [k, p] of Object.entries(PROV)) {
    if (!p.disponible || (p.prefCuota && !pref(p.prefCuota, true))) continue;
    const q = CUOTA[k];
    const w = q?.ventanas?.[0];
    if (!w) continue;
    const pct = Math.max(0, Math.min(100, Math.round(w.pct || 0)));
    const cls = pct >= 95 ? 'lleno' : pct >= 75 ? 'alto' : '';
    items.push(`<div class="cm" data-prov="${esc(k)}"><span class="cm-n">${esc(p.nombre)}</span><span class="cm-b"><i class="${cls}" style="width:${pct}%"></i></span><span class="cm-p">${pct}%</span></div>`);
  }
  c.innerHTML = items.length ? `<div class="cuota-min">${items.join('')}</div>` : (CUOTA.cargando ? '<div class="cuota-min cargando">…</div>' : '');
}

function consumoHoy() {
  try { return JSON.parse(localStorage.getItem(hoyClave())) || { entrada: 0, salida: 0, costo: 0, turnos: 0 }; } catch (_) { return { entrada: 0, salida: 0, costo: 0, turnos: 0 }; }
}
function registrarConsumo(x, ev) {
  const h = consumoHoy();
  h.entrada += ev.tokens_entrada || 0; h.salida += ev.tokens_salida || 0; h.costo += ev.costo || 0; h.turnos++;
  localStorage.setItem(hoyClave(), JSON.stringify(h));
  if (Date.now() - CUOTA.t > 3 * 60e3) actualizarCuota(true); else { pintarCuota(); repintarPopoverCuotaSiAbierto(); }
}

const POP_CUOTA = { tEntrar: 0, tSalir: 0, abierto: false };

function asegurarElementoPopoverCuota() {
  let el = document.getElementById('popover-cuota');
  if (el) return el;
  el = document.createElement('div');
  el.id = 'popover-cuota';
  el.className = 'popover-cuota oculto';
  el.setAttribute('role', 'region');
  el.setAttribute('aria-label', 'Detalle de uso y cuotas');
  el.addEventListener('mouseenter', () => {
    clearTimeout(POP_CUOTA.tSalir);
  });
  el.addEventListener('mouseleave', () => {
    programarCierrePopoverCuota();
  });
  el.addEventListener('click', async (e) => {
    const acc = e.target.closest('[data-pc-acc]')?.dataset.pcAcc;
    if (!acc) return;
    e.stopPropagation();
    if (acc === 'refrescar') {
      CUOTA.tGemini = 0;
      await actualizarCuota(true);
    } else if (acc === 'uso') {
      cerrarPopoverCuota();
      if (typeof irA === 'function') irA('ajustes', { seccion: 'uso' });
    } else if (acc === 'creditos') {
      abrirCreditos();
    }
  });
  document.body.appendChild(el);
  return el;
}

function htmlInteriorPopoverCuota() {
  const bloques = [];
  for (const [k, p] of Object.entries(PROV)) {
    if (!p.disponible || (p.prefCuota && !pref(p.prefCuota, true))) continue;
    const bloqueo = eventoCuotaVigente(k);
    const q = CUOTA[k] || (bloqueo ? { ventanas: [] } : null);
    if (!q || (!q.ventanas?.length && !bloqueo)) continue;
    const tsP = CUOTA.ts?.[k] || CUOTA.actualizadoMs || 0;
    const badge = typeof badgeProv === 'function' ? badgeProv(k, 'mini') : '';
    const filas = q.ventanas.map((w) => {
      const usado = Math.max(0, Math.min(100, Math.round(w.pct || 0)));
      const libre = Math.max(0, 100 - usado);
      const cls = usado >= 95 ? 'lleno' : usado >= 75 ? 'alto' : '';
      const txtReset = textoReinicioVentana(w);
      return `<div class="pc-win">
        <div class="pc-win-top">
          <span class="pc-win-nom">${esc(w.nombre)}</span>
          <span class="pc-win-nums"><b>${usado}%</b> usado <span class="pc-sep">·</span> <em class="pc-libre ${cls}">${libre}% libre</em></span>
        </div>
        <div class="pc-barra"><i class="${cls}" style="width:${usado}%"></i></div>
        ${txtReset ? `<div class="pc-reset">${IC.reloj}<span>${esc(txtReset)}</span></div>` : ''}
      </div>`;
    }).join('');

    bloques.push(`<div class="pc-prov">
      <div class="pc-prov-cab">
        <span class="pc-prov-id">${badge}<b>${esc(p.nombre)}</b></span>
        <span class="pc-prov-meta">
          ${q.plan ? `<span class="chip">${esc(q.plan)}</span>` : ''}
          ${tsP ? `<small class="pc-edad">${esc(hace(tsP))}</small>` : ''}
        </span>
      </div>
      ${bloqueo ? `<div class="pc-bloqueo">${IC.alerta}<span>${detallesCuota(bloqueo).map((d) => `<em class="cq-${d.k}">${esc(d.t)}</em>`).join('') || '<em>Cuota agotada</em>'}</span></div>` : ''}
      <div class="pc-wins">${filas}</div>
      ${q.creditos ? `<div class="pc-cred">Créditos: <b>${esc(q.creditos)}</b></div>` : ''}
      ${k === 'claude' ? `<div class="pc-cred"><button type="button" class="pc-link" data-pc-acc="creditos">${IC.abrir} Administrar créditos extra</button></div>` : ''}
    </div>`);
  }

  const h = consumoHoy();
  const tokHoy = (h.entrada || 0) + (h.salida || 0);
  const tsGlobal = CUOTA.actualizadoMs || 0;
  const estadoTxt = CUOTA.cargando
    ? 'Actualizando…'
    : (tsGlobal ? `Actualizado ${hace(tsGlobal)}` : 'En caché');

  return `<div class="pc-cab">
      <div class="pc-cab-tit">
        <b>Cuotas y consumo</b>
        <small>${esc(estadoTxt)}</small>
      </div>
      <div class="pc-cab-acc">
        <button type="button" class="pc-btn${CUOTA.cargando ? ' girando' : ''}" data-pc-acc="refrescar" title="Actualizar cuotas ahora">${IC.recargar}</button>
        <button type="button" class="pc-btn" data-pc-acc="uso" title="Abrir Uso y cuota en Ajustes">${IC.ajustes}</button>
      </div>
    </div>
    <div class="pc-cuerpo desplazable">
      ${bloques.join('') || '<div class="pc-vacio">Consultando ventanas de cuota…</div>'}
    </div>
    <div class="pc-pie">
      <span>Hoy local: <b>${h.turnos}</b> turno${h.turnos === 1 ? '' : 's'} · <b>${tokHoy.toLocaleString('es-MX')}</b> tok${h.costo ? ` · US$${h.costo.toFixed(2)}` : ''}</span>
    </div>`;
}

function posicionarPopoverCuota() {
  const el = document.getElementById('popover-cuota');
  const ancla = $('#cuota');
  if (!el || !ancla || el.classList.contains('oculto')) return;
  const r = ancla.getBoundingClientRect();
  if (!r.width && !r.height) return cerrarPopoverCuota();
  const pr = el.getBoundingClientRect();
  const margen = 10;

  let left = r.right + 10;
  let top = r.bottom - pr.height;
  if (left + pr.width > innerWidth - margen) {
    left = Math.max(margen, r.left);
    top = r.top - pr.height - 8;
  }
  top = Math.max(margen, Math.min(top, innerHeight - pr.height - margen));
  left = Math.max(margen, Math.min(left, innerWidth - pr.width - margen));
  el.style.left = `${Math.round(left)}px`;
  el.style.top = `${Math.round(top)}px`;
}

function abrirPopoverCuota() {
  const ancla = $('#cuota');
  if (!ancla || !ancla.innerHTML.trim() || !pref('mostrarCuota', true)) return;
  const el = asegurarElementoPopoverCuota();
  el.innerHTML = htmlInteriorPopoverCuota();
  el.classList.remove('oculto');
  POP_CUOTA.abierto = true;
  posicionarPopoverCuota();

  sincronizarCuotasNucleo().catch(() => {});

  if (!CUOTA.cargando && (cuotaTieneVentanaVencida() || Date.now() - (CUOTA.actualizadoMs || 0) > 3 * 60e3)) {
    actualizarCuota(false).catch(() => {});
  }
}

function repintarPopoverCuotaSiAbierto() {
  if (!POP_CUOTA.abierto) return;
  const el = document.getElementById('popover-cuota');
  if (!el || el.classList.contains('oculto')) { POP_CUOTA.abierto = false; return; }
  const sc = el.querySelector('.pc-cuerpo')?.scrollTop || 0;
  el.innerHTML = htmlInteriorPopoverCuota();
  const cuerpo = el.querySelector('.pc-cuerpo');
  if (cuerpo) cuerpo.scrollTop = sc;
  posicionarPopoverCuota();
}

function cerrarPopoverCuota() {
  clearTimeout(POP_CUOTA.tEntrar);
  clearTimeout(POP_CUOTA.tSalir);
  POP_CUOTA.abierto = false;
  const el = document.getElementById('popover-cuota');
  if (el) el.classList.add('oculto');
}

function programarCierrePopoverCuota() {
  clearTimeout(POP_CUOTA.tEntrar);
  clearTimeout(POP_CUOTA.tSalir);
  POP_CUOTA.tSalir = setTimeout(() => {
    cerrarPopoverCuota();
  }, 190);
}

async function detalleCuota() {
  await actualizarCuota(Date.now() - CUOTA.t > 60e3);
  const partes = [];
  for (const [k, p] of Object.entries(PROV)) {
    const q = p.disponible && CUOTA[k];
    if (!q) continue;
    partes.push(`${p.nombre}${q.plan ? ' · ' + q.plan : ''}\n` + q.ventanas.map((w) => `  ${w.nombre}: ${w.pct}% usado (${Math.max(0, 100 - w.pct)}% libre)${w.reinicia ? ' · se renueva ' + w.reinicia : ''}`).join('\n') + (q.creditos ? `\n  Créditos: ${q.creditos}` : ''));
  }
  const h = consumoHoy();
  partes.push(`Hoy en esta app: ${h.turnos} turnos · ${(h.entrada + h.salida).toLocaleString('es-MX')} tokens${h.costo ? ` · US$${h.costo.toFixed(2)} (equivalente API)` : ''}`);
  const r = await dialogo({ titulo: 'Uso y cuota', texto: partes.join('\n\n') || 'Sin datos de uso todavía.', botones: [{ texto: 'Cerrar', valor: null }, ...(PROV.claude.disponible ? [{ texto: 'Créditos de Claude…', valor: 'creditos' }] : []), { texto: 'Actualizar', valor: 'act', clase: 'primario' }] });
  if (r.boton === 'creditos') abrirCreditos();
  if (r.boton === 'act') { CUOTA.tGemini = 0; await actualizarCuota(true); detalleCuota(); }
}

function abrirCreditos() {
  llamar('abrir_url', { url: pref('urlCreditos', 'https://claude.ai/settings/usage') });
  tostada('Activa o desactiva el uso de créditos en la página de tu cuenta', 4000);
}

$('#cuota').addEventListener('mouseenter', () => {
  clearTimeout(POP_CUOTA.tSalir);
  clearTimeout(POP_CUOTA.tEntrar);
  if (POP_CUOTA.abierto) return repintarPopoverCuotaSiAbierto();
  POP_CUOTA.tEntrar = setTimeout(abrirPopoverCuota, 125);
});
$('#cuota').addEventListener('mouseleave', () => {
  programarCierrePopoverCuota();
});
$('#cuota').addEventListener('click', (e) => {
  const b = e.target.closest('[data-cuota]');
  if (b?.dataset.cuota === 'creditos') return abrirCreditos();
  cerrarPopoverCuota();
  if (typeof irA === 'function') irA('ajustes', { seccion: 'uso' });
  else detalleCuota();
});
document.addEventListener('keydown', (e) => {
  if (e.key === 'Escape' && POP_CUOTA.abierto) cerrarPopoverCuota();
});
addEventListener('resize', () => {
  if (POP_CUOTA.abierto) posicionarPopoverCuota();
});
setInterval(() => actualizarCuota(false), 10 * 60e3);
