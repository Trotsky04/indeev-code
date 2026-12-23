/* Marca animada. */

(() => {
  const svg = document.querySelector('.marca .marca-nombre');
  const t = svg?.querySelector('.marca-code');
  if (!t) return;
  const FINAL = '-code', DIG = '0123456789';
  const quieto = matchMedia('(prefers-reduced-motion: reduce)').matches;

  const ajustar = () => { try { const antes = t.textContent; t.textContent = FINAL; const b = t.getBBox(); t.textContent = antes; svg.setAttribute('viewBox', `0 0 ${Math.ceil(b.x + b.width + 6)} 77`); } catch {} };
  let corriendo = false;
  function armar(retraso = 0) {
    if (quieto || corriendo) { t.textContent = FINAL; return; }
    corriendo = true;
    const inicio = performance.now() + retraso;

    const fijo = [0, 520, 700, 860, 1020];
    const paso = (ahora) => {
      const dt = ahora - inicio;
      let s = '';
      for (let i = 0; i < FINAL.length; i++) s += dt >= fijo[i] ? FINAL[i] : DIG[(Math.random() * 10) | 0];
      t.textContent = s;
      if (dt < fijo[fijo.length - 1]) requestAnimationFrame(paso);
      else { t.textContent = FINAL; corriendo = false; }
    };
    requestAnimationFrame(paso);
  }
  t.textContent = '-' + '0000';
  (document.fonts?.load('500 80px "Outfit Marca"') || Promise.resolve()).catch(() => {}).then(() => { ajustar(); armar(650); });
  setInterval(() => { if (!document.hidden) armar(); }, 10 * 60 * 1000);
})();
