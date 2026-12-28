#!/bin/sh
# Pack the last commit for the PKGBUILD next to this script.
set -eu
cd "$(dirname "$0")"
v=$(sed -n 's/^pkgver=//p' PKGBUILD)
git -C ../.. archive --format=tar.gz --prefix="hifitty-$v/" -o "$PWD/hifitty-$v.tar.gz" HEAD
