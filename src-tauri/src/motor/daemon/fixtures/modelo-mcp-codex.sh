#!/bin/sh
base=${0%/*}
turno=0

while IFS= read -r linea; do
    case "$linea" in
        *'"id":'*) id=${linea#*'"id":'}; id=${id%%,*} ;;
        *) continue ;;
    esac
    case "$linea" in
        *'"method":"initialize"'*)
            printf '{"id":%s,"result":{}}\n' "$id" ;;
        *'"method":"thread/start"'*|*'"method":"thread/resume"'*|*'"method":"thread/fork"'*)
            printf '{"id":%s,"result":{"thread":{"id":"sesion-codex-prueba"},"model":"gpt-inicial"}}\n' "$id" ;;
        *'"method":"model/list"'*)
            printf '%s\n' model/list >> "$base/catalogo.log"
            if [ -f "$base/retener-catalogo" ]; then
                : > "$base/catalogo-iniciado"
                while [ -f "$base/retener-catalogo" ]; do sleep 0.01; done
            fi
            printf '{"id":%s,"result":{"data":[{"model":"gpt-inicial","supportedReasoningEfforts":[{"reasoningEffort":"low"},{"reasoningEffort":"high"}],"defaultReasoningEffort":"low"},{"model":"gpt-destino","supportedReasoningEfforts":[{"reasoningEffort":"high"},{"reasoningEffort":"low"}],"defaultReasoningEffort":"high"},{"model":"gpt-oculto","hidden":true}]}}\n' "$id" ;;
        *'"method":"turn/start"'*)
            turno=$((turno + 1))
            printf '%s\n' "$linea" >> "$base/turnos.jsonl"
            printf '{"id":%s,"result":{"turn":{"id":"nativo-%s"}}}\n' "$id" "$turno" ;;
        *)
            printf '{"id":%s,"result":{}}\n' "$id" ;;
    esac
done
