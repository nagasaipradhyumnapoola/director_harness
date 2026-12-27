#!/usr/bin/env bash
# Builds the static Linux `octopus` that run_instances.py mounts into
# SWE-bench instance containers. Uses Docker, so it works from any host OS.
# Output: target/x86_64-unknown-linux-musl/release/octopus
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
docker run --rm \
  -v "$root":/src -w /src \
  -v octopus-cargo-registry:/usr/local/cargo/registry \
  rust:1.97.0 \
  bash -c 'apt-get update -qq && apt-get install -y -qq musl-tools >/dev/null &&
           rustup target add x86_64-unknown-linux-musl &&
           cargo build --release --locked --target x86_64-unknown-linux-musl -p octopus-cli'
ls -l "$root/target/x86_64-unknown-linux-musl/release/octopus"
