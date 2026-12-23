/* Captura de credenciales fuera del chat. */

const TIPOS_SECRETO = [['password', 'Contraseña'], ['api-key', 'API key'], ['token', 'Token'], ['cadena-conexion', 'Cadena de conexión'], ['llave-ssh', 'Llave SSH'], ['otro', 'Otro']];
const ENTORNOS_SECRETO = [['produccion', 'Producción'], ['dev', 'Desarrollo'], ['lab', 'Laboratorio'], ['personal', 'Personal']];
const normalizarNombre = (s) => String(s || '').normalize('NFD').replace(/[̀-ͯ]/g, '').toUpperCase().replace(/[^A-Z0-9]+/g, '_').replace(/^_|_$/g, '');

function pedirSecreto({ titulo = 'Guardar credencial', texto = '', soloValor = false, etiqueta = 'Valor', nombre = '', tipo = '', entorno = '', usuario = '', url = '', nota = '', existentes = [] } = {}) {
  return new Promise((ok) => {
    let hecho = false;
    const fin = (v) => { if (hecho) return; hecho = true; cerrarModal(); ok(v); };
    const chips = (k, lista, sel) => `<div class="sec-chips" data-grupo="${k}">${lista.map(([v, t]) => `<button type="button" class="chip-sel${v === sel ? ' on' : ''}" data-v="${v}">${t}</button>`).join('')}</div>`;
    const d = abrirModal(titulo, `<form class="secreto-form" autocomplete="off">
        ${texto ? `<p class="ayuda">${esc(texto)}</p>` : ''}
        ${soloValor ? '' : `<label>Nombre<input class="campo" name="nombre" value="${esc(nombre)}" placeholder="SERVICIO_ENTORNO_QUE" spellcheck="false"><small class="sec-aviso oculto">Ya existe: se va a reemplazar</small></label>`}
        <label>${esc(etiqueta)}<div class="sec-valor"><input class="campo" name="valor" type="password" spellcheck="false" autocomplete="off" placeholder="Pega aquí"><button type="button" class="icono" data-ver="1" title="Mostrar u ocultar">${IC.ojo}</button></div></label>
        ${soloValor ? '' : `<label>Tipo${chips('tipo', TIPOS_SECRETO, tipo || 'password')}</label>
        <label>Entorno${chips('entorno', ENTORNOS_SECRETO, entorno || 'personal')}</label>
        <details${usuario || url || nota ? ' open' : ''}><summary>Más datos (opcional)</summary>
          <label>Usuario o cuenta<input class="campo" name="usuario" value="${esc(usuario)}"></label>
          <label>Servicio o URL<input class="campo" name="url" value="${esc(url)}"></label>
          <label>Para qué es<input class="campo" name="nota" value="${esc(nota)}"></label>
        </details>`}
        <p class="ayuda sec-pie">${soloValor ? 'No se guarda: se entrega directo a la herramienta que lo pidió.' : 'Se cifra en tu vault local. Ni el chat ni los agentes ven el valor: sólo su ficha.'}</p>
        <div class="d-botones"><button type="button" class="boton" data-cancelar="1">Cancelar</button><button type="submit" class="boton primario">${soloValor ? 'Continuar' : 'Guardar'}</button></div>
      </form>`, null, 'mediano');
    const f = d.querySelector('form');
    const val = f.querySelector('[name=valor]');
    setTimeout(() => (soloValor || nombre ? val : f.querySelector('[name=nombre]')).focus(), 40);
    f.querySelector('[data-ver]').onclick = () => { val.type = val.type === 'password' ? 'text' : 'password'; val.focus(); };
    f.querySelectorAll('.sec-chips').forEach((g) => g.addEventListener('click', (e) => {
      const b = e.target.closest('[data-v]'); if (!b) return;
      g.querySelectorAll('.chip-sel').forEach((x) => x.classList.toggle('on', x === b));
    }));
    const nom = f.querySelector('[name=nombre]');
    const revisar = () => f.querySelector('.sec-aviso')?.classList.toggle('oculto', !existentes.includes(normalizarNombre(nom.value)));
    nom?.addEventListener('input', revisar); if (nom) revisar();
    f.querySelector('[data-cancelar]').onclick = () => fin(null);
    d.closest('#modal-velo').querySelector('[data-m-cerrar]').onclick = () => fin(null);
    d.addEventListener('keydown', (e) => { if (e.key === 'Escape') { e.preventDefault(); fin(null); } });
    f.onsubmit = (e) => {
      e.preventDefault();
      const v = val.value;
      if (!v.trim()) return val.focus();
      if (soloValor) { val.value = ''; return fin({ valor: v }); }
      const n = normalizarNombre(nom.value);
      if (!n) return nom.focus();
      const sel = (k) => f.querySelector(`[data-grupo=${k}] .on`)?.dataset.v || '';
      const campos = { nombre: n, valor: v, tipo: sel('tipo'), entorno: sel('entorno'),
        usuario: f.querySelector('[name=usuario]').value.trim(), url: f.querySelector('[name=url]').value.trim(), nota: f.querySelector('[name=nota]').value.trim() };
      val.value = '';
      fin(campos);
    };
  });
}

async function capturarSecreto(pre = {}) {
  const existentes = await invoke('secretos_nombres').catch(() => []);
  const c = await pedirSecreto({ ...pre, nombre: normalizarNombre(pre.nombre || ''), existentes });
  if (!c) return { guardado: false, motivo: 'cancelado por la persona' };
  try {
    const ficha = await invoke('secreto_capturado', { campos: c });
    tostada(`Guardado: ${ficha.nombre || c.nombre}`, 3000);
    return ficha;
  } catch (e) { tostada(String(e), 6000); return { guardado: false, motivo: String(e) }; }
}

async function verificarAntigravity() {
  const url = E.cuentaGemini?.verificar;
  if (url) await invoke('abrir', { ruta: url }).catch(() => {});
  tostada('Tu sesión de Google ya está iniciada; Google pide verificar la cuenta para habilitar Antigravity. Termina la verificación en el navegador.', 9000);
  for (let i = 0; i < 120; i++) {
    await new Promise((ok) => setTimeout(ok, 5000));
    const c = await invoke('gemini_cuenta').catch(() => null);
    if (c?.google) { E.geminiPlan = null; E.geminiDefault = null; E.cuentaGemini = c; await detectarProveedores(); for (const x of E.hilos.values()) pintarProveedor(x); tostada('Antigravity listo con tu cuenta de Google', 4000); return true; }
  }
  return false;
}

async function entrarAntigravity() {
  let url;
  try { url = await invoke('agy_login_iniciar'); } catch (e) { tostada(String(e), 6000); return false; }
  await invoke('abrir', { ruta: url }).catch(() => {});
  const r = await pedirSecreto({
    titulo: 'Entrar con Google · Antigravity', soloValor: true, etiqueta: 'Código de autorización',
    texto: 'Se abrió la página de Google en tu navegador. Entra con la cuenta de tu suscripción y, al terminar, Google te muestra un <b>código de autorización</b> (o te deja en una página de antigravity.google). Pega aquí el código o la URL completa de esa página.',
  });
  if (!r) return false;
  try {
    E.geminiPlan = null; E.geminiDefault = null;
    E.cuentaGemini = await invoke('agy_login_codigo', { codigo: r.valor });
    if (E.cuentaGemini?.verificar) return verificarAntigravity();
    await detectarProveedores();
    for (const x of E.hilos.values()) pintarProveedor(x);
    tostada('Antigravity conectado con tu cuenta de Google', 4000);
    return true;
  } catch (e) { tostada(String(e), 8000); return false; }
}
