#!/usr/bin/env bash
# Builds the static Linux `octopus` that run_instances.py mounts into
# SWE-bench instance containers. Uses Docker, so it works from any host OS.
# Output: target/x86_64-unknown-linux-musl/release/octopus
#
# On an ARM computer, such as a Mac with Apple silicon, the compiler runs as
# an ARM program and makes one for x86-64: emulated, rustc crashes.
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
arch="$(docker version --format '{{.Server.Arch}}')"
docker run --rm -i --platform "linux/$arch" \
  -v "$root":/src -w /src \
  -v octopus-cargo-registry:/usr/local/cargo/registry \
  -e CARGO_TARGET_DIR=/src/target/linux \
  rust:1.97.0 bash -s <<'BUILD'
set -euo pipefail
t=x86_64-unknown-linux-musl
if [ "$(uname -m)" = x86_64 ]; then
  apt-get update -qq && apt-get install -y -qq musl-tools >/dev/null
else
  dpkg --add-architecture amd64
  apt-get update -qq && apt-get install -y -qq gcc-x86-64-linux-gnu g++-x86-64-linux-gnu musl-dev:amd64 >/dev/null
  # What Debian's musl-gcc is: the ordinary compiler with musl's headers and libraries.
  specs=/usr/lib/x86_64-linux-musl/musl-gcc.specs
  test -f "$specs"
  printf '#!/bin/sh\nexec x86_64-linux-gnu-gcc "$@" -specs %s\n' "$specs" > /usr/local/bin/x86_64-linux-musl-gcc
  chmod +x /usr/local/bin/x86_64-linux-musl-gcc
  export CC_x86_64_unknown_linux_musl=x86_64-linux-musl-gcc AR_x86_64_unknown_linux_musl=x86_64-linux-gnu-ar
  export CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER=x86_64-linux-musl-gcc
fi
rustup target add $t
# Without the keychain, as CI and the releases build it.
cargo build --release --locked --target $t -p octopus-cli --no-default-features
mkdir -p target/$t/release
cp "$CARGO_TARGET_DIR/$t/release/octopus" target/$t/release/octopus
BUILD
ls -l "$root/target/x86_64-unknown-linux-musl/release/octopus"
