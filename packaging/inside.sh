#!/bin/sh
# Runs in the build container. See build-all.sh.
set -u
ulimit -c 0 # crashes under emulation would leave large files in the project
[ $# -gt 0 ] || set -- x86_64 x86 aarch64 armv7 armv6 ppc64le ppc64 ppc
target() {
    case $1 in
        x86_64 | aarch64) echo "$1-unknown-linux-gnu" ;;
        x86) echo i686-unknown-linux-gnu ;;
        armv7) echo armv7-unknown-linux-gnueabihf ;;
        armv6) echo arm-unknown-linux-gnueabihf ;;
        ppc64le) echo powerpc64le-unknown-linux-gnu ;;
        ppc64) echo powerpc64-unknown-linux-gnu ;;
        ppc) echo powerpc-unknown-linux-gnu ;;
        *) echo "unknown architecture: $1" >&2; exit 1 ;;
    esac
}
mkdir -p dist
failed=""
for a in "$@"; do
    t=$(target "$a") || exit 1
    log=target/dist-build/$a.log
    mkdir -p target/dist-build
    # Leave a couple of cores for whoever is using this computer.
    # The 32-bit PowerPC emulator cannot run this one; see the Containerfile.
    skip=""; [ "$a" = ppc ] && skip="--skip songs_join"
    if nice cargo test --locked --release -j6 --target "$t" -- --include-ignored $skip > "$log" 2>&1 &&
        nice cargo build --locked --release -j6 --target "$t" >> "$log" 2>&1; then
        cp "target/dist-build/$t/release/hifitty" "dist/hifitty-$a"
        glibc=$(grep -aoE 'GLIBC_2\.[0-9]+' "dist/hifitty-$a" | sort -uV | tail -1)
        echo "$a: OK, $(grep -c '^test .* ok$' "$log") tests passed, needs ${glibc}"
    else
        echo "$a: FAILED"
        grep -nE '^error|panicked|FAILED|SIG|undefined|Illegal' -A6 "$log" | tail -25
        failed="$failed $a"
    fi
done
file dist/* | cut -c1-150
[ -z "$failed" ] || { echo "Failed:$failed"; exit 1; }
