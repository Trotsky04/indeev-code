#!/bin/bash
# Descarga el modelo Whisper local, comprueba su huella y lo copia dentro de la aplicación.
# Uso: scripts/modelo-voz.sh /ruta/indeev-code.app
set -euo pipefail
APP="${1:?Uso: scripts/modelo-voz.sh /ruta/indeev-code.app}"
MODELO=ggml-large-v3-turbo-q5_0.bin
SHA=394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2
URL="https://huggingface.co/ggerganov/whisper.cpp/resolve/98aa99a0a9db05ae2342309f5096248665f7cba3/$MODELO"
CACHE="${INDEEV_CACHE_MODELOS:-$HOME/.cache/whisper.cpp}"
[[ -d "$APP/Contents" ]] || { echo "No encuentro la aplicación en $APP" >&2; exit 1; }
mkdir -p "$CACHE" "$APP/Contents/Resources/modelos"
[[ -f "$CACHE/$MODELO" ]] || curl -fL --proto '=https' --proto-redir '=https' -o "$CACHE/$MODELO.parcial" "$URL"
[[ -f "$CACHE/$MODELO.parcial" ]] && mv "$CACHE/$MODELO.parcial" "$CACHE/$MODELO"
echo "$SHA  $CACHE/$MODELO" | shasum -a 256 -c -
cp "$CACHE/$MODELO" "$APP/Contents/Resources/modelos/$MODELO"
cp "$(dirname "$0")/LICENCIAS-voz.txt" "$APP/Contents/Resources/modelos/"
echo "Modelo instalado en $APP. Vuelve a firmar la aplicación si la distribuyes."
