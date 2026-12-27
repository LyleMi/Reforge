#!/usr/bin/env bash
# Quote-aware extra-args & gate-rule parsing helpers for Unix Reforge GitHub Action.

EXTRA_ARGS_ARR=()

flush_extra_token() {
    if [ "$split_has_token" -eq 1 ]; then
        EXTRA_ARGS_ARR+=("$split_token")
        split_token=""
        split_has_token=0
    fi
}

consume_normal_char() {
    local input="$1" len="$2" ch="$3"
    case "$ch" in
        ' '|$'\t'|$'\n'|$'\r') flush_extra_token ;;
        "'") split_state="single"; split_has_token=1 ;;
        '"') split_state="double"; split_has_token=1 ;;
        '\')
            if [ $((split_idx + 1)) -lt "$len" ]; then
                split_idx=$((split_idx + 1))
                split_token+="${input:split_idx:1}"
            else
                split_token+='\'
            fi
            split_has_token=1
            ;;
        *) split_token+="$ch"; split_has_token=1 ;;
    esac
}

consume_single_char() {
    if [ "$1" = "'" ]; then
        split_state="normal"
    else
        split_token+="$1"
    fi
}

consume_double_char() {
    local input="$1" len="$2" ch="$3"
    if [ "$ch" = '"' ]; then
        split_state="normal"
        return
    fi
    if [ "$ch" = '\' ] && [ $((split_idx + 1)) -lt "$len" ]; then
        local next="${input:split_idx+1:1}"
        case "$next" in
            '"'|'\'|'$'|'`')
                split_idx=$((split_idx + 1))
                split_token+="$next"
                return
                ;;
        esac
    fi
    split_token+="$ch"
}

split_extra_args() {
    local input="$1" len="${#1}" ch
    split_idx=0
    split_state="normal"
    split_token=""
    split_has_token=0
    EXTRA_ARGS_ARR=()

    while [ "$split_idx" -lt "$len" ]; do
        ch="${input:split_idx:1}"
        case "$split_state" in
            normal) consume_normal_char "$input" "$len" "$ch" ;;
            single) consume_single_char "$ch" ;;
            double) consume_double_char "$input" "$len" "$ch" ;;
        esac
        split_idx=$((split_idx + 1))
    done

    [ "$split_state" = "normal" ] || die "Unterminated quote in extra-args"
    flush_extra_token
}

GATE_RULES_ARR=()
split_gate_rules() {
    local normalized old_ifs item
    normalized="$(printf '%s' "$1" | tr ',\t\r\n' '    ')"
    old_ifs="$IFS"
    GATE_RULES_ARR=()
    set -f
    IFS=' '
    for item in $normalized; do
        [ -n "$item" ] && GATE_RULES_ARR+=("$item")
    done
    IFS="$old_ifs"
    set +f
}

extra_args_has_flag() {
    local flag="$1" arg
    for arg in ${EXTRA_ARGS_ARR[@]+"${EXTRA_ARGS_ARR[@]}"}; do
        case "$arg" in
            "$flag"|"$flag"=*) return 0 ;;
        esac
    done
    return 1
}
