# SPDX-License-Identifier: MIT
"""Finite inert Qt engine shared by archive and Git-update regressions.

No plugin Service, native process, display, user config, network or auth effects.
Only synthetic QtObjects stay alive to reproduce imported-JavaScript caching.
"""
from contextlib import contextmanager
import shutil
import subprocess
import time


@contextmanager
def warm_engine(base):
    probe, runtime, home = (base / name for name in ('warm-qt', 'warm-runtime', 'warm-home'))
    for path in (probe, runtime, home):
        path.mkdir(mode=0o700)
    (probe / 'shell.qml').write_text('''import QtQuick
import Quickshell
import Quickshell.Io
Scope {
  id: root
  property var retained: []
  IpcHandler {
    target: "warm"
    function ping(): string { return "ready" }
    function generation(url: string): string {
      var c = Qt.createComponent(url)
      if (c.status !== Component.Ready) return "component-error"
      var o = c.createObject(root)
      if (!o) return "object-error"
      root.retained.push(o)
      return o.generation
    }
  }
}
''')
    env = {'HOME': str(home), 'PATH': '/usr/bin:/bin',
           'XDG_RUNTIME_DIR': str(runtime), 'QT_QPA_PLATFORM': 'offscreen', 'LC_ALL': 'C.UTF-8'}
    qs = shutil.which('qs')
    child = subprocess.Popen([qs, '-p', str(probe), '--no-color'], env=env,
                             stdout=subprocess.PIPE, stderr=subprocess.STDOUT)

    def ipc(method, *args):
        result = subprocess.run([qs, 'ipc', '-n', '-p', str(probe), 'call', '--',
                                 'warm', method, *args], env=env,
                                capture_output=True, text=True, timeout=5)
        return result.returncode, result.stdout.strip()

    try:
        deadline = time.monotonic() + 10
        while ipc('ping') != (0, 'ready'):
            if child.poll() is not None or time.monotonic() >= deadline:
                raise AssertionError('isolated Qt engine did not become ready')
            time.sleep(0.05)
        yield lambda path: ipc('generation', path.as_uri())
    finally:
        child.terminate()  # The exact fixture child; never a config-wide kill.
        try:
            child.communicate(timeout=5)
        except subprocess.TimeoutExpired:
            child.kill()
            child.communicate(timeout=5)
