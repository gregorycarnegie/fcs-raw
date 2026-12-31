#!/bin/sh
# Builds dist/fcs_raw-*.tar.gz on Alpine Linux as pip does for a user, and tests what comes of it. Run by
# companions.yml in a container, as root, with the repository at /repository, which is not written to.
set -eu
apk add --no-cache build-base curl
curl -sSf https://sh.rustup.rs | sh -s -- -y -q --profile minimal --default-toolchain "$RUST_TOOLCHAIN"
export PATH="$HOME/.cargo/bin:$PATH" CARGO_TARGET_DIR=/tmp/target
pip install -v /repository/crates/fcs-raw-py/dist/fcs_raw-*.tar.gz
cd /repository/crates
cargo run -q --locked -p fcs-raw-capi --example photo -- /tmp/photo.dng
FCS_RAW_PARITY="$(cargo run -q --locked -p fcs-raw-capi --example parity -- /tmp/photo.dng)"
export FCS_RAW_PARITY FCS_RAW_PHOTO=/tmp/photo.dng
python -m unittest discover -s fcs-raw-py/tests -v
