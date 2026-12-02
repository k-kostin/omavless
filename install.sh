#!/bin/bash
# SPDX-License-Identifier: MIT
# Copyright (c) 2026 OmaVLESS contributors
set -euo pipefail

# Native-only by default. Keep the old explicit spelling as a harmless alias
# for reviewed release wrappers and existing native update instructions.
case "$#:${1-}" in
  0:) ;;
  1:--native-only) ;;
  *) echo 'Usage: ./install.sh [--native-only]' >&2; exit 2 ;;
esac

require_native_owner() {
  local selected
  if ! command -v omavless >/dev/null 2>&1 \
      || ! selected=$(omavless plugin target </dev/null 2>/dev/null) \
      || [[ "$selected" != rust ]]; then
    echo 'Install the reviewed OmaVLESS native package and complete its activation first; see docs/user/NATIVE_INSTALL.md. Nothing was installed.' >&2
    exit 1
  fi
}
require_native_owner

plugin_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
[[ -d "$plugin_dir/tools" && ! -L "$plugin_dir/tools" &&
   -f "$plugin_dir/tools/uninstall.sh" && ! -L "$plugin_dir/tools/uninstall.sh" ]] || {
  echo 'The removal helper is missing or redirected. Download a complete OmaVLESS frontend; nothing was installed.' >&2
  exit 1
}
plugins_dir="$HOME/.config/omarchy/plugins"
target="$plugins_dir/kdk.omavless"
fresh_install=false
[[ -e "$target" ]] || fresh_install=true

LC_ALL=C.UTF-8 omarchy plugin validate "$plugin_dir"
mkdir -p "$plugins_dir"

# Build the complete tree away from the live plugin directory. Quickshell
# watches enabled local plugins recursively; copying these files directly into
# $target causes one hot reload per file and can race QML object destruction
# against creation. A hidden sibling is ignored by plugin discovery and can be
# moved into place in one operation, preserving the existing enabled state.
stage="$(mktemp -d "$plugins_dir/.kdk.omavless.install.XXXXXX")"
backup=""

cleanup() {
  [[ ! -d "$stage" ]] || rm -rf -- "$stage"
  if [[ -n "$backup" && -d "$backup" && ! -e "$target" ]]; then
    mv -- "$backup" "$target"
  fi
}
trap cleanup EXIT

cp -a \
  "$plugin_dir/backend.sh" \
  "$plugin_dir/manifest.json" \
  "$plugin_dir/preview.png" \
  "$plugin_dir/LICENSE" \
  "$plugin_dir/THIRD_PARTY_NOTICES.md" \
  "$plugin_dir/README.md" \
  "$plugin_dir/CHANGELOG.md" \
  "$stage/"
cp -a "$plugin_dir/plugin" "$stage/plugin"

# A successful rescan does not invalidate Qt's live imported-JavaScript cache.
# Deliver exactly one immutable URL namespace for the WHOLE QML/JS graph. The
# source tree remains canonical; generated Git/archive deliveries already carry
# the same projection. Keep fixed shell-helper paths under plugin/ (no symlinks).
ui_list="$stage/.qml-members"
ui_fingerprint() {
  local LC_ALL=C directory="$1" kind="${2:-canonical}" member relative mode hash unexpected
  [[ -d "$directory" && ! -L "$directory" ]] || return 1
  unexpected=$(find "$directory" \( -type l -o -name qmldir \) -print -quit) || return 1
  [[ -z "$unexpected" ]] || return 1
  if [[ "$kind" == generated ]]; then
    unexpected=$(find "$directory" ! -type d ! \( -type f \( -name '*.qml' -o -name '*.js' \) \) -print -quit) || return 1
    [[ -z "$unexpected" ]] || return 1
  fi
  (cd "$directory" && find . ! -type d \( -name '*.qml' -o -name '*.js' \) -print0 \
    | LC_ALL=C sort -z) > "$ui_list" || return 1
  [[ -s "$ui_list" ]] || return 1
  (
    while IFS= read -r -d '' member; do
      relative=${member#./}
      [[ "$relative" =~ ^[A-Za-z0-9_./-]+\.(qml|js)$ && "/$relative/" != */../* \
         && -f "$directory/$relative" && ! -L "$directory/$relative" ]] || exit 1
      mode=$(stat -c %a -- "$directory/$relative") || exit 1
      if (( (8#$mode & 0111) != 0 )); then mode=755; else mode=644; fi
      hash=$(sha256sum < "$directory/$relative") || exit 1
      printf '%s %s plugin/%s\n' "$mode" "${hash%% *}" "$relative"
    done < "$ui_list"
  ) | sha256sum
}
entry=$(jq -er '.entryPoints.barWidget' "$stage/manifest.json")
if [[ "$entry" == plugin/Panel.qml ]]; then
  # Direct full-source install, using the same digest framing as the exporter.
  ui_hash=$(ui_fingerprint "$stage/plugin")
  ui_namespace="qml-${ui_hash%% *}"
  mkdir -- "$stage/$ui_namespace"
  while IFS= read -r -d '' member; do
    relative=${member#./}
    mkdir -p -- "$stage/$ui_namespace/$(dirname -- "$relative")"
    mv -- "$stage/plugin/$relative" "$stage/$ui_namespace/$relative"
  done < "$ui_list"
  jq --arg entry "$ui_namespace/Panel.qml" '.entryPoints.barWidget = $entry' \
    "$stage/manifest.json" > "$stage/.manifest.json"
  chmod 644 -- "$stage/.manifest.json"
  mv -- "$stage/.manifest.json" "$stage/manifest.json"
elif [[ "$entry" =~ ^(qml-[0-9a-f]{64})/Panel\.qml$ ]]; then
  ui_namespace=${BASH_REMATCH[1]}
  cp -a -- "$plugin_dir/$ui_namespace" "$stage/$ui_namespace"
  ui_hash=$(ui_fingerprint "$stage/$ui_namespace" generated)
  [[ "$ui_namespace" == "qml-${ui_hash%% *}" ]] || exit 1
  [[ -z $(find "$stage/plugin" -type f \( -name '*.qml' -o -name '*.js' \) -print -quit) ]] || exit 1
else
  echo 'The frontend QML entry point is not supported. Nothing was installed.' >&2
  exit 1
fi
[[ -f "$stage/$ui_namespace/Panel.qml" && ! -L "$stage/$ui_namespace/Panel.qml" ]] || exit 1
rm -- "$ui_list"
mkdir -p "$stage/templates"
cp -a "$plugin_dir/templates/." "$stage/templates/"
mkdir -p "$stage/docs"
cp -a "$plugin_dir/docs/user" "$stage/docs/user"
# The full remover is a product helper, not the obsolete root uninstall.sh or
# the developer tools tree. Keep it available offline after either install route.
mkdir -p "$stage/tools"
cp -a "$plugin_dir/tools/uninstall.sh" "$stage/tools/uninstall.sh"
chmod 755 "$stage/backend.sh"
LC_ALL=C.UTF-8 omarchy plugin validate "$stage"

# Refuse a revoked owner before replacing the installed tree. This does not
# activate ownership; every later launcher invocation still checks canonically.
require_native_owner

if [[ -e "$target" ]]; then
  backup="${stage}.backup"
  mv -- "$target" "$backup"
fi
mv -- "$stage" "$target"

# Existing installs retain their enabled state and bar position. The shell's
# local-plugin watcher debounces the remove/add pair above into one hot reload;
# forcing rescan + enable + a full restart while that asynchronous reload is
# finalizing can crash Quickshell inside QQmlObjectCreator. A fresh install is
# enabled only after normal discovery has completed. Rescan is a fallback for
# shells whose watcher missed the new directory, never an update-time reload.
if [[ "$fresh_install" == true ]]; then
  discovered=false
  for _ in {1..30}; do
    if LC_ALL=C.UTF-8 omarchy plugin list --json 2>/dev/null | jq -e \
      'any(.[]; .id == "kdk.omavless")' >/dev/null; then
      discovered=true
      break
    fi
    sleep 0.1
  done

  if [[ "$discovered" == false ]]; then
    LC_ALL=C.UTF-8 omarchy-shell shell rescanPlugins
    for _ in {1..30}; do
      if LC_ALL=C.UTF-8 omarchy plugin list --json 2>/dev/null | jq -e \
        'any(.[]; .id == "kdk.omavless")' >/dev/null; then
        discovered=true
        break
      fi
      sleep 0.1
    done
  fi

  [[ "$discovered" == true ]] || {
    echo "OmaVLESS was copied but the running shell did not discover it." >&2
    exit 1
  }
  LC_ALL=C.UTF-8 omarchy plugin enable kdk.omavless right
fi

if [[ -n "$backup" && -d "$backup" ]]; then
  rm -rf -- "$backup"
  backup=""
fi
trap - EXIT

echo "OmaVLESS is installed or updated; no tunnel was started."


if ! command -v zenity >/dev/null 2>&1 \
    && ! command -v kdialog >/dev/null 2>&1 \
    && ! command -v yad >/dev/null 2>&1; then
  echo 'File import unavailable — file picker missing. Run “omarchy pkg add zenity”'
  echo "Clipboard import remains available; kdialog and yad are also supported."
fi
