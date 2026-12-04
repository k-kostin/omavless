#!/bin/bash
# Native, opt-in CI proof for the pinned DNS source pair.
# Fetching exact upstream commits is the caller's job. This script installs,
# enables, enrolls and connects nothing.
set -euo pipefail

[[ $# == 3 || $# == 4 ]] || exit 2
source_root=$(git rev-parse --show-toplevel)
mihomo_git=$1
sing_tun_git=$2
output=$3
flavor=${4:-experimental}
[[ $flavor == experimental || $flavor == release ]] || exit 2
[[ $mihomo_git == /* && $sing_tun_git == /* && $output == /* ]] || exit 2
[[ ! -e $output && ! -L $output ]] || exit 2
case $(uname -m) in
  x86_64|aarch64) architecture=$(uname -m) ;;
  *) exit 2 ;;
esac

go_bin=$(readlink -f "$(command -v go)")
[[ -f $go_bin && ! -L $go_bin ]]
command -v zstd >/dev/null

run_package_step() {
  local phase="$1" status=0
  shift
  "$@" || status=$?
  if [[ $flavor == release && $status != 0 ]]; then
    printf 'qualified_build_failed phase=%s exit=%s reason=child-nonzero\n' "$phase" "$status" >&2
  fi
  return "$status"
}

mkdir -m 700 "$output"
scratch=$(mktemp -d "$output/.hydrate.XXXXXXXX")
python3 - "$source_root" "$mihomo_git" "$sing_tun_git" "$scratch" "$flavor" <<'PY'
import subprocess
import sys
from pathlib import Path

root, mihomo, sing_tun, scratch = map(Path, sys.argv[1:5])
flavor = sys.argv[5]
sys.path.insert(0, str(root / "tests/dns_broker_host/package"))
import build_pair
import stage

# Hydrate the same exact sources and patches that the offline builder uses.
mihomo_pin, _, sing_tun_pin, _ = stage.pair_upstream(flavor)
build_pair.export_git(mihomo, mihomo_pin, scratch / "mihomo")
build_pair.export_git(sing_tun, sing_tun_pin, scratch / "sing-tun")
for name, directory in build_pair.pair_patch_plan(flavor):
    subprocess.run(["git", "apply", str(build_pair.PATCHES / name)],
                   cwd=scratch / directory, check=True)
PY
(
  cd "$scratch/mihomo"
  GOWORK=off "$go_bin" mod edit -replace=github.com/metacubex/sing-tun=../sing-tun
  GOWORK=off GOPROXY=https://proxy.golang.org GOSUMDB=sum.golang.org GOTOOLCHAIN=local "$go_bin" mod download
)
(
  cd "$source_root"
  cargo fetch --locked
)

python3 "$source_root/tests/dns_broker_host/package/build_pair.py" \
  --mihomo-git "$mihomo_git" --sing-tun-git "$sing_tun_git" \
  --go "$go_bin" --arch "$architecture" --flavor "$flavor" --output "$output/pair"
if [[ $flavor == release ]]; then
  stage_tool="$source_root/packaging/dns/stage.py"
  package_name=omavless-dns
else
  stage_tool="$source_root/tests/dns_broker_host/package/stage.py"
  package_name=omavless-dns-experimental
fi
run_package_step package-stage python3 "$stage_tool" \
  --pair "$output/pair" --revision "$(git -C "$source_root" rev-parse HEAD)" \
  --arch "$architecture" --output "$output/staged"
(
  cd "$output/staged"
  # Arch Linux ARM currently defaults to .pkg.tar.xz, while the reviewed
  # release download/assembler contract names .pkg.tar.zst on both arches.
  run_package_step package-build env PKGEXT=.pkg.tar.zst PKGDEST="$output/staged" makepkg --noconfirm
)
packages=("$output"/staged/"$package_name"-*.pkg.tar.zst)
[[ ${#packages[@]} == 1 && -f ${packages[0]} ]]
package_arch=$(bsdtar -xOf "${packages[0]}" .PKGINFO | sed -n 's/^arch = //p')
[[ $package_arch == "$architecture" ]]
package_identity=$(bsdtar -xOf "${packages[0]}" .PKGINFO | sed -n 's/^pkgname = //p')
[[ $package_identity == "$package_name" ]]
echo "Native $flavor DNS pair built and packaged for $architecture; nothing installed."
