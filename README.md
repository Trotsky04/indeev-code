<p align="center"><img src="docs/marca/icono.png" width="112" alt=""></p>
<h1 align="center">indeev-code</h1>
<p align="center"><b>Claude Code, OpenAI Codex, Gemini y cualquier agente ACP en una sola conversación.</b><br>
Aplicación nativa de macOS. Un ejecutable en Rust. Cero dependencias npm.</p>

![Cuatro agentes trabajando a la vez en indeev-code](docs/capturas/paneles.png)

Otras herramientas te dan un chat. indeev-code es la sala de control: varios agentes de programación en el mismo diario, los mismos flujos, los mismos permisos y la misma bóveda, todo en tu equipo.

## Lo que hace

| | |
|---|---|
| **Una conversación, todos los modelos** | Cambia de proveedor a media charla. El que llega recibe lo que le falta del diario, puede consultar lo anterior y sigue donde iba el otro. |
| **Flujos de agentes** | Dibuja un grafo: uno planea, ocho trabajan en paralelo, otro revisa. Combina agentes con nodos If, Switch, Python y Rust, y publícalo como webhook autenticado. |
| **Siguen sin ventana** | El daemon `indeev-coded` aloja agentes, terminales y flujos. Cierras la ventana y siguen trabajando; al volver, te reenganchas. |
| **Los agentes manejan la app** | 94 herramientas MCP para abrir chats, crear flujos, operar Git, usar terminales o consultar memoria. Ningún agente puede darse permisos por su cuenta. |
| **Bóveda cifrada** | Argon2id y AES-256-GCM para diarios, transcripciones y audio. Confirmación de identidad para lo sensible y kit de recuperación. |
| **Salas compartidas** | Invita a alguien a un chat con cifrado de extremo a extremo e intercambio híbrido poscuántico: ML-KEM-768 + X25519. |
| **Voz y reuniones locales** | Dictado, grabación y transcripción sin que el audio salga de tu Mac. La minuta la redacta el agente que elijas, a partir del texto. |
| **Contexto con precisión** | Repo Map con tree-sitter y PageRank, memoria de proyecto por texto y vectores, y consumo de tokens por turno. |
| **Un escritorio completo** | Hasta cuatro paneles, 16 terminales, Git Studio, visor de archivos y vistas previas aisladas, búsqueda global y 12 temas. |

<table>
  <tr>
    <td width="50%"><img src="docs/capturas/flujo.png" alt="Lienzo de un flujo de agentes"></td>
    <td width="50%"><img src="docs/capturas/reuniones.png" alt="Reunión transcrita con su minuta"></td>
  </tr>
  <tr><td align="center">Flujos</td><td align="center">Reuniones</td></tr>
</table>

## Cómo encaja

```mermaid
flowchart LR
  ventana["Ventana<br/>WebKit"] <--> nucleo["Núcleo en Rust<br/>y daemon"]
  subgraph agentes["Tus agentes"]
    claude["Claude Code"]
    codex["OpenAI Codex"]
    gemini["Gemini / Antigravity"]
    acp["Cualquier agente ACP"]
  end
  nucleo <--> agentes
  agentes -. "MCP · 94 herramientas" .-> nucleo
  nucleo --> flujos["Flujos"]
  nucleo --> terminales["Terminales y Git"]
  nucleo --> salas["Salas cifradas"]
  nucleo --> voz["Voz local"]
  nucleo --> boveda[("Bóveda")]
```

El mismo binario cumple todos los papeles:

| Invocación | Qué es |
|---|---|
| `indeev-code` | La aplicación de escritorio |
| `indeev-code --daemon` | El proceso que aloja agentes, terminales y flujos |
| `indeev-code --mcp-gestor` | El servidor MCP con el que los agentes operan la app |
| `gestor …` | La línea de comandos, con resultados en JSON |

### Proveedores

| Agente | Integración |
|---|---|
| Claude Code | Nativa, `stream-json` |
| OpenAI Codex | Nativa, `codex app-server` |
| Google Antigravity / Gemini | Nativa, Agent Client Protocol |
| OpenCode, Goose, Cline, Aider, Qwen Code, Kimi | Incluidos como preajuste ACP |
| Otro agente ACP | Se registra con su comando |

Cada agente trabaja con tu propia cuenta y habla directo con su proveedor: no hay un servidor de indeev-code en medio. La app también mantiene al día los programas de Claude Code, Codex, Antigravity y Gemini, si su instalación lo permite.

## Compilar

**Requisitos:** macOS 13 o superior en Apple Silicon, Rust estable, CMake, las Command Line Tools de Xcode y al menos un agente instalado (`claude`, `codex`, `agy` o `gemini`).

```bash
git clone https://github.com/Trotsky04/indeev-code.git
cd indeev-code
cargo install tauri-cli --version "^2"

cargo tauri build --features voz-q5 --bundles app
scripts/modelo-voz.sh src-tauri/target/release/bundle/macos/indeev-code.app
open src-tauri/target/release/bundle/macos/indeev-code.app
```

`modelo-voz.sh` descarga el modelo de Whisper, comprueba su huella y lo copia dentro de la aplicación. En macOS 26 o superior puedes omitirlo y usar el motor de voz de Apple, si tu idioma está instalado.

### Pruebas

```bash
for f in ui/js/*.js; do node --check "$f"; done
cargo test --manifest-path src-tauri/Cargo.toml --lib
```

Incluyen los vectores ACVP de NIST para ML-KEM-768, comprobados en el código nativo y en el módulo WebAssembly de las salas. Necesitan Node.js.

## Atajos

| Atajo | Acción |
|---|---|
| `⌘N` / `⌘K` | Nuevo chat / buscar |
| `⌘\` | Dividir la pantalla |
| `⌘⇧D` | Git Studio |
| `⌘J` | Terminal integrada |
| `⌘E` | Explorador de carpetas |
| `⌘⇧U` | Ir al siguiente chat que requiere atención |
| `⌘⇧L` | Bloquear la bóveda |
| `⌥Espacio` | Dictar |
| `⌘,` | Ajustes |

## Desde la terminal

```bash
gestor estado                                   # qué está abierto y trabajando
gestor abrir ~/proyecto --proveedor codex       # chat nuevo en una carpeta
gestor flujos                                   # tus flujos guardados
gestor ver informe.html                         # abre el archivo en el visor
gestor ayuda
```

La referencia completa está en la [skill de control](skill/gestor-de-chats/SKILL.md), y hay ocho [patrones de flujos](docs/patrones-flujos.md) documentados.

## Seguridad y límites

- Con la bóveda bloqueada, los comandos de la interfaz se niegan por defecto. Pasan sólo los de la pantalla de bloqueo y, si activas la continuidad, los que guardan una conversación en curso.
- Leer un repositorio ajeno desde Git Studio no ejecuta sus hooks ni sus filtros.
- Un agente registrado por otro agente no corre hasta que lo confirmas.
- El cifrado en reposo se activa al proteger la bóveda. Sin esa protección, los archivos quedan con permisos exclusivos de tu usuario, pero sin cifrar.
- Los agentes ACP adicionales corren con los permisos de tu usuario, sin aislamiento. Registra sólo los que conozcas.
- La grabación de reuniones y los webhooks necesitan la aplicación abierta. La voz captura sólo el micrófono y no distingue quién habla.
- Hoy funciona únicamente en macOS con Apple Silicon. La compilación local no está notarizada por Apple.

¿Encontraste una vulnerabilidad? Repórtala en privado desde la pestaña **Security** del repositorio.

## Estructura

```text
src-tauri/src/          núcleo en Rust: motores, daemon, flujos, bóveda, salas, voz y MCP
src-tauri/voz-nativa/   captura y transcripción nativas (Swift y C)
src-tauri/sala-pq-wasm/ cliente poscuántico de las salas en el navegador
ui/                     interfaz en HTML, CSS y JavaScript, sin empaquetador
skill/                  skill que enseña a los agentes a operar la app
```

## English

**indeev-code** is a native macOS app that puts Claude Code, OpenAI Codex, Gemini and any ACP agent in a single conversation. Switch models mid-chat without starting over, run agent graphs in parallel, close the window while they keep working, and let agents drive the app through 94 MCP tools without ever granting themselves permissions. Encrypted vault, post-quantum shared rooms, on-device transcription. One Rust binary, zero npm dependencies. The interface is in Spanish.

## Autoría y licencia

Creado por **Darig Samuel Rosales** · [LinkedIn](https://www.linkedin.com/in/darig-rosales) · [Instagram](https://www.instagram.com/darig.rosales)

© 2026 Darig Samuel Rosales. Todos los derechos reservados. El código se publica para que puedas leerlo, estudiarlo y compilarlo para uso personal. Para cualquier otro uso, escríbeme.

La tipografía Outfit se distribuye con licencia [SIL OFL](ui/fuentes/Outfit-OFL.txt). Las licencias de la voz local están en [LICENCIAS-voz.txt](scripts/LICENCIAS-voz.txt). Cada dependencia de Rust conserva la suya.

Claude y Claude Code son marcas de Anthropic; Codex, de OpenAI; Gemini y Antigravity, de Google. Este proyecto es independiente y no está afiliado a ninguna de ellas.
