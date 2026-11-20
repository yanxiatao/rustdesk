#!/usr/bin/env bash
features=flutter,hwcodec
if [[ "${RUSTDESK_PERSONAL_BUILD:-0}" == 1 ]]; then
    features+=,personal
fi
cargo ndk --platform 21 --target aarch64-linux-android build --locked --release --features "$features"
