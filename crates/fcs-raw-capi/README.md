# fcs-raw-capi

The C interface of [fcs-raw](https://github.com/gregorycarnegie/fcs-raw): decodes, edits, reads and exports
camera RAW files. `cargo build --release` makes a shared and a static library; the header is
[include/fcs_raw.h](include/fcs_raw.h).

[Who owns what, errors and versions](https://github.com/gregorycarnegie/fcs-raw/blob/main/docs/BINDINGS.md#c).
[tests/client.c](tests/client.c) uses every function; `check.sh` runs it under sanitizers.

MIT OR Apache-2.0.
