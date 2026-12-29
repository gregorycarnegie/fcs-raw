#!/bin/sh
# Packs the library for one system as target/package/fcs-raw-capi-<version>-<name>.zip, and then builds
# render.c with nothing but what is in there, as README.md says to. Needs clang and Python,
# or others that CC and PYTHON name.
#   ./package.sh linux-x64
set -eu
cd "$(dirname "$0")"
python=${PYTHON:-python}
cc=${CC:-clang}
out=${CARGO_TARGET_DIR:-../target}
version=$(cargo pkgid)
name=fcs-raw-capi-${version##*[@#]}-$1
folder=$out/package/$name

cargo build -q --locked --release
rm -rf "$folder" "$folder.zip"
mkdir -p "$folder/include" "$folder/lib"
case $(uname -s) in
MINGW* | MSYS*) libraries="fcs_raw_capi.dll fcs_raw_capi.dll.lib fcs_raw_capi.lib" ;;
Darwin) libraries="libfcs_raw_capi.dylib libfcs_raw_capi.a" ;;
*) libraries="libfcs_raw_capi.so libfcs_raw_capi.a" ;;
esac
for library in $libraries; do cp "$out/release/$library" "$folder/lib"; done
cp include/fcs_raw.h "$folder/include"
cp README.md render.c ../../LICENSE-MIT ../../LICENSE-APACHE "$folder"
"$python" ../notices.py fcs-raw-capi "$folder/LICENSE-THIRD-PARTY.txt"

cargo run -q --locked --example photo -- "$out/package/photo.dng"
cd "$folder"
flags="-std=c11 -Wall -Wextra -Werror -Iinclude render.c"
case $(uname -s) in
MINGW* | MSYS*)
    flags="$flags -D_CRT_SECURE_NO_WARNINGS"
    # shellcheck disable=SC2086
    "$cc" $flags lib/fcs_raw_capi.dll.lib -o ../shared.exe
    # Clang asks the linker for the static C runtime as well as the DLL's, and they don't mix.
    # shellcheck disable=SC2086
    "$cc" $flags -fms-runtime-lib=dll -Wl,-nodefaultlib:libcmt lib/fcs_raw_capi.lib \
        -lkernel32 -lntdll -luserenv -lws2_32 -ldbghelp -lsynchronization -o ../static.exe
    PATH="$PWD/lib:$PATH"
    ;;
*)
    # shellcheck disable=SC2086
    "$cc" $flags -Llib -lfcs_raw_capi -Wl,-rpath,"$PWD/lib" -o ../shared.exe
    # shellcheck disable=SC2086
    "$cc" $flags lib/libfcs_raw_capi.a -lpthread -ldl -lm -o ../static.exe
    ;;
esac
cd ..
./shared.exe photo.dng shared.ppm
./static.exe photo.dng static.ppm
cmp shared.ppm static.ppm
"$python" -m zipfile -c "$name.zip" "$name"
ls -l "$name.zip"
