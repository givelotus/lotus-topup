#!/bin/sh
set -eu
if [ -z "${CHECKOUT_KEY:-}" ]; then
    umask 077
    if [ ! -s /state/checkout-key ]; then
        key_file="$(mktemp /state/.checkout-key.XXXXXX)"
        trap 'rm -f "$key_file"' EXIT
        openssl rand -hex 32 >"$key_file"
        if ! ln "$key_file" /state/checkout-key && [ ! -s /state/checkout-key ]; then
            exit 1
        fi
        rm -f "$key_file"
        trap - EXIT
    fi
    CHECKOUT_KEY="$(cat /state/checkout-key)"
    export CHECKOUT_KEY
fi
exec /usr/local/bin/lotus-topup
