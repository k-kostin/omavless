#!/bin/bash
# SPDX-License-Identifier: MIT
set -euo pipefail
setup_entry_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)
source "$setup_entry_dir/setup-channel.sh"
# Only an acknowledgement of terminal closure. The panel still probes the
# installation independently, and never derives readiness from this directory.
case "${1:-}" in
  panel-launch|panel-run|panel-consume)
    runtime=/run/user/$UID
    [[ $UID != 0 && -d $runtime && ! -L $runtime && $(stat -c %u:%a "$runtime") == "$UID:700" ]] || exit 1
    if [[ $1 == panel-launch ]]; then
      [[ $# == 3 ]] || exit 2
      ticket=$(mktemp -d "$runtime/omavless-panel.XXXXXXXXXXXX")
      if ! omarchy launch terminal /bin/bash "$setup_entry_dir/setup-entry.sh" panel-run "${ticket##*.}" "$2" "$3" >/dev/null; then
        rmdir "$ticket" 2>/dev/null || :
        exit 1
      fi
      printf '%s\n' "${ticket##*.}"
      exit 0
    fi
    [[ ${2:-} =~ ^[a-zA-Z0-9]{12}$ ]] || exit 2
    ticket=$runtime/omavless-panel.$2
    [[ -d $ticket && ! -L $ticket && $(stat -c %u:%a "$ticket") == "$UID:700" ]] || exit 1
    if [[ $1 == panel-consume ]]; then
      [[ $# == 2 ]] || exit 2
      rmdir "$ticket/closed" && rmdir "$ticket" || exit 1
      exit 0
    fi
    [[ $# == 4 && -t 0 && -t 1 ]] || exit 2
    case "$3" in
      install|upgrade|update-pair|finish-selection|start-broker|restore-enrollment|resume-dns) ;;
      *) exit 2 ;;
    esac
    mkdir "$ticket/running"
    trap 'rmdir -- "$ticket/running" "$ticket" 2>/dev/null || :' EXIT
    /bin/bash "$setup_entry_dir/setup-entry.sh" "$3" "$4" || exit 1
    mv -T "$ticket/running" "$ticket/closed"
    trap - EXIT
    exit 0 ;;
esac
case "$(setup_channel)" in
  public) exec /bin/bash "$setup_entry_dir/setup-runtime.sh" "$@" ;;
  offline-candidate) exec /bin/bash "$setup_entry_dir/setup-offline-candidate.sh" "$@" ;;
  *) printf 'Setup channel is unavailable; no operation was submitted.\n' >&2; exit 2 ;;
esac
