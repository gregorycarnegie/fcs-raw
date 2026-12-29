# fcs-raw-capi

The C interface of [fcs-raw](https://github.com/gregorycarnegie/fcs-raw): decodes, edits, reads and exports
camera RAW files. The [releases](https://github.com/gregorycarnegie/fcs-raw/releases) called
`companions-v…` have it built for Windows, Linux (glibc 2.35 or later) and macOS, x86-64 and ARM64: the header
in `include`, a shared and a static library in `lib`, and a program to try, `render.c`. From that folder:

```sh
# Linux and macOS, with the shared library, then with the static one
cc render.c -Iinclude -Llib -lfcs_raw_capi -Wl,-rpath,"$PWD/lib" -o render
cc render.c -Iinclude lib/libfcs_raw_capi.a -lpthread -ldl -lm -o render
```

```bat
rem Windows: fcs_raw_capi.dll has to be beside render.exe, or on the PATH. The second needs no DLL
cl /MD render.c /Iinclude lib\fcs_raw_capi.dll.lib
cl /MD render.c /Iinclude lib\fcs_raw_capi.lib kernel32.lib ntdll.lib userenv.lib ws2_32.lib dbghelp.lib synchronization.lib
```

To build it yourself, with Rust: `cargo build --release` here makes both libraries in `../target/release`.
A program you pass on must carry the three `LICENSE` files' texts, as the library is in it or beside it.

[Who owns what, errors and versions](https://github.com/gregorycarnegie/fcs-raw/blob/main/docs/BINDINGS.md#c).
[tests/client.c](https://github.com/gregorycarnegie/fcs-raw/blob/main/crates/fcs-raw-capi/tests/client.c) uses every function; `check.sh` runs it under sanitizers.

MIT OR Apache-2.0.
