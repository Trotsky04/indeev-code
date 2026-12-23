import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { once } from 'node:events';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';

const modulo = new URL('../../src-tauri/sala-pq-wasm/', import.meta.url);
const leer = (ruta, encoding) => readFile(new URL(ruta, modulo), encoding);
const [wasm, sri, cliente, vector] = await Promise.all([
  leer('sala-pq.wasm'),
  leer('sala-pq.sri', 'utf8').then((pin) => pin.trim()),
  leer('cliente.js', 'utf8'),
  leer('tests/acvp-mlkem768.json', 'utf8').then(JSON.parse),
]);
assert.equal(sri, 'sha384-' + createHash('sha384').update(wasm).digest('base64'));

const url = (bytes) => 'data:application/wasm;base64,' + bytes.toString('base64');
const hex = (texto) => Buffer.from(texto, 'hex');
const comoHex = (bytes) => Buffer.from(bytes).toString('hex');

const aliceSk = hex('77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a');
const alicePk = '8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a';
const bobPk = hex('de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f');
const secretoRFC = '4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742';
let entropia = [];
const cryptoPrueba = {
  getRandomValues(destino) {
    const siguiente = entropia.shift();
    if (!siguiente || destino.length !== siguiente.length) throw new Error('Entropía agotada');
    destino.set(siguiente);
    return destino;
  },
};
let instancias = 0;
let motorWasm;
const wasmPrueba = {
  async instantiate(...args) {
    instancias += 1;
    const resultado = await WebAssembly.instantiate(...args);
    motorWasm = resultado.instance.exports;
    return resultado;
  },
};
const cargar = Function('crypto', 'WebAssembly', cliente + '\nreturn cargarMotorPqWasm;')(
  cryptoPrueba, wasmPrueba
);

const alterado = Buffer.from(wasm);
alterado[alterado.length - 1] ^= 1;
await assert.rejects(cargar(url(alterado), sri), /verificar/);
await assert.rejects(cargar(url(wasm), ''), /integridad/);
assert.equal(instancias, 0);

const cerrada = createServer((_, respuesta) => {
  respuesta.writeHead(409);
  respuesta.end('{"error":"closed"}');
});
cerrada.listen(0, '127.0.0.1');
try {
  await once(cerrada, 'listening');
  const origen = 'http://127.0.0.1:' + cerrada.address().port;
  await assert.rejects(cargar(origen + '/sala-pq.wasm', sri), /apagada o expiró \(HTTP 409\)/);
  assert.equal(instancias, 0);
} finally {
  cerrada.close();
}

const motor = await cargar(url(wasm), sri);
assert.equal(instancias, 1);
const comprobarBorrado = () => {
  const intercambio = new Uint8Array(motorWasm.memory.buffer, motorWasm.buffer_pq(), 1216);
  assert.ok(intercambio.every((byte) => byte === 0));
};

const ek = hex(vector.ek);
assert.throws(() => motor(ek.subarray(1), bobPk), /Longitud/);
const ekAlterada = Buffer.from(ek);
ekAlterada[0] = 0xff;
ekAlterada[1] |= 0x0f;
assert.throws(() => motor(ekAlterada, bobPk), /ML-KEM-768 inválida/);
entropia = [aliceSk];
assert.throws(() => motor(ek, Buffer.alloc(32)), /bajo orden/);
assert.throws(() => motor(ek, bobPk), /no disponible/);
entropia = [aliceSk];
assert.throws(() => motor(ek, bobPk), /no disponible/);
assert.equal(entropia.length, 0);
comprobarBorrado();

entropia = [aliceSk, hex(vector.m)];
const salida = motor(ek, bobPk);
assert.equal(entropia.length, 0);
assert.equal(comoHex(salida.cPk), alicePk);
assert.equal(comoHex(salida.ssX25519), secretoRFC);
assert.equal(comoHex(salida.kemCt), vector.c.toLowerCase());
assert.equal(comoHex(salida.ssMlkem), vector.k.toLowerCase());
comprobarBorrado();
salida.ssMlkem.fill(0);
salida.ssX25519.fill(0);
console.log('ACVP ML-KEM-768, RFC 7748, SRI y rechazos WASM');
