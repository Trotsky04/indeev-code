function mensajeSalaApagada(estado) {
  return `Esta sala compartida está apagada o expiró (HTTP ${estado}).`;
}

async function cargarMotorPqWasm(url, integrity) {
  const solicitud = new Request(url, { integrity, mode: 'same-origin', redirect: 'error' });
  if (!/^sha384-[A-Za-z0-9+/]{64}$/.test(integrity) || solicitud.integrity !== integrity) {
    throw new Error('Verificación de integridad WASM no disponible');
  }
  let motor;
  const imports = {
    indeev: {
      aleatorio: (ptr, len) => {
        try {
          crypto.getRandomValues(new Uint8Array(motor.memory.buffer, ptr, len));
          return 1;
        } catch (_) {
          return 0;
        }
      },
    },
  };
  try {
    const respuesta = await fetch(solicitud);
    if (!respuesta.ok) throw new Error();
    const { instance } = await WebAssembly.instantiate(await respuesta.arrayBuffer(), imports);
    motor = instance.exports;
  } catch (_) {
    const estado = await fetch(url, { mode: 'same-origin', redirect: 'error', cache: 'no-store' })
      .then((respuesta) => {
        if (respuesta.body) respuesta.body.cancel().catch(() => {});
        return respuesta.status;
      }, () => null);
    if (estado === 409) throw new Error(mensajeSalaApagada(estado));
    throw new Error('No se pudo cargar y verificar el módulo criptográfico de sala');
  }

  return (hostEk, hostXpk) => {
    const ekLen = 1184, xLen = 32, ctLen = 1088, ssLen = 32;
    if (hostEk.length !== ekLen || hostXpk.length !== xLen) {
      throw new Error('Longitud inválida de llave pública híbrida');
    }
    const vista = () => new Uint8Array(
      motor.memory.buffer, motor.buffer_pq(), ekLen + xLen
    );
    const entrada = vista();
    entrada.set(hostEk);
    entrada.set(hostXpk, ekLen);
    try {
      const estado = motor.intercambio_pq();
      if (estado === 1) throw new Error('Llave ML-KEM-768 inválida');
      if (estado === 2) throw new Error('Punto X25519 de bajo orden rechazado');
      if (estado !== 0) throw new Error('Intercambio híbrido no disponible');
      const salida = vista();
      const pkFin = ctLen + xLen;
      return {
        kemCt: salida.slice(0, ctLen),
        cPk: salida.slice(ctLen, pkFin),
        ssMlkem: salida.slice(pkFin, pkFin + ssLen),
        ssX25519: salida.slice(pkFin + ssLen, pkFin + 2 * ssLen),
      };
    } finally {
      vista().fill(0);
    }
  };
}
