#!/bin/sh
# Runs tests/client.c against the library: plainly, then with both under AddressSanitizer and
# ThreadSanitizer, which need a nightly toolchain with rust-src and Linux. On Linux and macOS.
#   ./check.sh [plain|address|thread]...      NIGHTLY=nightly-2026-10-11 names another
set -eu
cd "$(dirname "$0")"
target=$(rustc -vV | sed -n 's/^host: //p')
out=${CARGO_TARGET_DIR:-../target}
# Left behind in the system's temporary folder: a photo, its sidecar and a program, a megabyte or so.
work=$(mktemp -d)
for how in ${*:-plain address thread}; do
    mkdir "$work/$how"
    cargo run -q --example photo -- "$work/$how/photo.dng"
    want=$(cargo run -q --example parity -- "$work/$how/photo.dng")
    if [ "$how" = plain ]; then
        cargo build -q --release --target $target
        flags=
    else
        RUSTFLAGS="-Zsanitizer=$how" cargo "+${NIGHTLY:-nightly}" build -q --release -Zbuild-std --target $target
        flags="-fsanitize=$how"
    fi
    # shellcheck disable=SC2086
    cc -std=gnu11 -Wall -Wextra -Werror -g $flags tests/client.c "$out/$target/release/libfcs_raw_capi.a" \
        -lpthread -ldl -lm -o "$work/$how/client"
    echo "$how: $("$work/$how/client" "$work/$how/photo.dng" "$want")"
done
