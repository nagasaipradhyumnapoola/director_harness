#!/usr/bin/env bash
# Builds the static Linux `director` that run_instances.py mounts into
# SWE-bench instance containers. Uses Docker, so it works from any host OS.
# Output: target/x86_64-unknown-linux-musl/release/director
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
docker run --rm \
  -v "$root":/src -w /src \
  -v director-cargo-registry:/usr/local/cargo/registry \
  rust:1.97.0 \
  bash -c 'apt-get update -qq && apt-get install -y -qq musl-tools >/dev/null &&
           rustup target add x86_64-unknown-linux-musl &&
           cargo build --release --locked --target x86_64-unknown-linux-musl -p director-cli'
ls -l "$root/target/x86_64-unknown-linux-musl/release/director"
