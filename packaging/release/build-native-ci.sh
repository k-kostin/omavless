#!/bin/bash
# SPDX-License-Identifier: MIT
# Build-only CI: no installed host, private fixture, release token or publishing.
set -euo pipefail
architecture=$(uname -m)
[[ $EUID -ne 0 && ( $architecture == x86_64 || $architecture == aarch64 ) ]] || exit 2
checkout=$(git rev-parse --show-toplevel)
runtime_source=$(git -C "$checkout" rev-parse HEAD)
[[ $runtime_source =~ ^[0-9a-f]{40}$ ]] || exit 2
[[ -z $(git -C "$checkout" status --porcelain) ]] || exit 2
build_root=$(mktemp -d /home/packagebuilder/omavless-build.XXXXXX)
artifacts=/home/packagebuilder/omavless-artifacts
[[ ! -e $artifacts ]] || exit 2
mkdir -m 700 "$artifacts"
git worktree add --detach "$build_root/source" "$runtime_source"
cd "$build_root/source"
[[ $(git rev-parse HEAD) == "$runtime_source" ]] || exit 2
[[ -z $(git status --porcelain) ]] || exit 2
product_version=$(python3 -c 'import tomllib; print(tomllib.load(open("Cargo.toml", "rb"))["workspace"]["package"]["version"])')
IFS=$'\t' read -r version_mode arch_version < <(bash packaging/release/version-mode.sh "$product_version")
assembly_flags=()
[[ $version_mode != stable ]] || assembly_flags=(--stable)
client_features=$(bash packaging/release/client-features.sh "$product_version")
client_build_flags=()
[[ -z $client_features ]] || client_build_flags=(--features "$client_features")
export CARGO_TARGET_DIR="$build_root/target"
rustup toolchain install 1.98.0 --profile minimal --component clippy,rustfmt
{
  printf 'runtimeSourceCommit=%s\n' "$runtime_source"
  printf 'builderSourceCommit=%s\n' "$(git -C "$checkout" rev-parse HEAD)"
  printf 'clientFeatures=%s\n' "${client_features:-default}"
  uname -m
  rustc -Vv
  cargo -V
  pacman -Q glibc gcc binutils rustup
} > "$artifacts/build-provenance.txt"
cargo build --release --locked -p omavless-runtime --bin omavless "${client_build_flags[@]}" 2>&1 | tee "$artifacts/build.log"
# Inspect the actual release binary's Cargo dependencies, not cfg(test).
if [[ $product_version == 0.9.9 ]]; then
  python3 -I -B packaging/release/check-runtime-inputs.py "$CARGO_TARGET_DIR/release/omavless.d"
fi
"$CARGO_TARGET_DIR/release/omavless" --help > "$artifacts/cli-help.txt"
[[ $("$CARGO_TARGET_DIR/release/omavless" tui --available) == omavless.tui.v1 ]]
readelf -h "$CARGO_TARGET_DIR/release/omavless" > "$artifacts/elf-header.txt"
mkdir -m 700 "$build_root/assembled"
python3 packaging/release/build-candidate.py "$build_root/assembled" \
  "$CARGO_TARGET_DIR/release/omavless" "$runtime_source" "${assembly_flags[@]}"
package="omavless-$arch_version-1-$architecture.pkg.tar.zst"
# Inspector runs on the native architecture; no installation or activation.
python3 - "$build_root/assembled/$package" "$runtime_source" "$arch_version" <<'PY'
import importlib.util
import pathlib
import sys
spec = importlib.util.spec_from_file_location('inspection', 'tests/installed_native_package.py')
inspection = importlib.util.module_from_spec(spec)
spec.loader.exec_module(inspection)
info = inspection.inspect_archive(pathlib.Path(sys.argv[1]))
assert info['source'] == sys.argv[2]
assert info['version'] == sys.argv[3] + '-1'
print('Native package inspection PASS; installed host acceptance NOT RUN')
PY
cp --reflink=never --sparse=never "$build_root/assembled/$package" "$artifacts/$package"
cp --reflink=never --sparse=never "$build_root/assembled/release-candidate.json" "$artifacts/runtime-build.json"
bsdtar -tf "$artifacts/$package" > "$artifacts/package-files.txt"
bsdtar -xOf "$artifacts/$package" .PKGINFO > "$artifacts/package-info.txt"
cd "$artifacts"
sha256sum "$package" build-provenance.txt build.log cli-help.txt elf-header.txt \
  runtime-build.json package-files.txt package-info.txt > SHA256SUMS
sha256sum --check SHA256SUMS
