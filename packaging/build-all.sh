#!/bin/sh
# Build and test hifitty for every supported architecture. Results go to dist/.
# Needs podman (or docker: ENGINE=docker) and an internet connection.
#   build-all.sh             everything
#   build-all.sh ppc armv6   only these
set -eu
cd "$(dirname "$0")/.."
engine=${ENGINE:-podman}
$engine build -t hifitty-build -f packaging/Containerfile packaging
exec $engine run --rm --security-opt label=disable -v "$PWD:/src" \
    -v plextui-cargo:/usr/local/cargo/registry hifitty-build sh packaging/inside.sh "$@"
