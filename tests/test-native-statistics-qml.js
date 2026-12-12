// SPDX-License-Identifier: MIT
// Offscreen QML integration with a synthetic backend and an isolated HOME.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const {spawnSync} = require('node:child_process');

const shell = '/usr/share/omarchy/shell';
const imports = ['Commons', 'Ui', 'services'];
const runner = (process.env.PATH || '').split(path.delimiter).flatMap(dir =>
  ['qs', 'quickshell'].map(name => path.resolve(dir, name))).find(file => {
  try { fs.accessSync(file, fs.constants.X_OK); return fs.statSync(file).isFile(); }
  catch (_) { return false; }
});
if (!runner || !imports.every(name => fs.existsSync(path.join(shell, name)))) {
  console.log('SKIP native statistics QML (Quickshell or Omarchy imports unavailable)');
  process.exit(0);
}

const plugin = path.resolve(__dirname, '../plugin');
const service = fs.readFileSync(path.join(plugin, 'Service.qml'), 'utf8');
const panel = fs.readFileSync(path.join(plugin, 'Panel.qml'), 'utf8');
function instance(source, name, indent) {
  const marker = ' '.repeat(indent);
  const from = source.indexOf('\n' + marker + name + ' {');
  const to = source.indexOf('\n' + marker + '}', from) + marker.length + 2;
  assert(from >= 0 && to > from, name);
  return source.slice(from, to).replace(name + ' {', 'Product.' + name + ' {');
}
const visibility = panel.split('\n').find(line => line.trim().startsWith('nativeStatisticsVisible: '));
assert(visibility);

const fixture = fs.mkdtempSync(path.join(os.tmpdir(), 'omavless-statistics-qml-'));
try {
  const dirs = {};
  for (const name of ['home', 'cache', 'config', 'runtime', 'data', 'state', 'tmp']) {
    dirs[name] = path.join(fixture, name);
    fs.mkdirSync(dirs[name], {mode:0o700});
  }
  for (const name of imports) fs.symlinkSync(path.join(shell, name), path.join(fixture, name), 'dir');
  fs.symlinkSync(plugin, path.join(fixture, 'product'), 'dir');

  const backend = path.join(fixture, 'backend.sh');
  const trace = path.join(fixture, 'trace');
  const frame = {
    api:'omavless.control', version:1, id:'statistics', ok:true, revision:7,
    result:{schemaVersion:1, scope:'private_recorded_tun_bytes', availability:'recorded',
      instanceId:'runtime', enabled:true, periodStartedAtUtc:100,
      receivedBytes:'10', sentBytes:'20', partial:false, controlRevision:2}
  };
  fs.writeFileSync(backend, `case "$1" in
native-statistics-get)
    [ "$#" = 1 ] || exit 99
    printf '%s\\n' get >> "$OMAVLESS_STATISTICS_TRACE"
    printf '%s\\n' '${JSON.stringify(frame)}'
    ;;
native-statistics-reset)
    [ "$#" = 5 ] && [ "$2" = runtime ] && [ "$3" = 7 ] && [ "$4" = 2 ] || exit 99
    printf '%s\\t%s\\t%s\\t%s\\t%s\\n' reset "$2" "$3" "$4" "$5" >> "$OMAVLESS_STATISTICS_TRACE"
    exit 2
    ;;
*) exit 99 ;;
esac
`, {mode:0o600});

  const config = path.join(fixture, 'shell.qml');
  fs.writeFileSync(config, `import QtQuick
import QtQuick.Layouts
import Quickshell
import "product" as Product
import "product/NativePresentation.js" as NativePresentation

ShellRoot {
  id: root
  property var vless: root
  property string backendPath: ${JSON.stringify(backend)}
  property int _nativeOperationSerial: 0
  property bool opened: false
  property string page: "settings"
  property string uiLocale: "en"
  property string fontFamily: "sans-serif"
  property color foreground: "white"
  property color dim: "gray"
  property color urgent: "red"
  property bool nativeOwner: true
  property bool nativeFactsCurrent: true
  property bool nativeCanAct: true
  property bool nativeSnapshotFailed: false
  property bool nativeActionRunning: false
  property bool nativeOutcomeUnknown: false
  property bool nativeBatchBusy: false
  property bool nativeQuitting: false
  property var nativePending: null
  property var nativeSnapshot: ({instanceId:"runtime", revision:7, lastKnownActual:"disconnected",
    desired:{connected:false, generation:0, mode:"rule"}})
  property var nativeObservation: ({instanceId:"runtime", revision:7, lastKnownActual:"disconnected",
    availability:"observed", desired:{connected:false, generation:0, mode:"rule"},
    facts:{ownedCoreRunning:false, visibleMihomoCount:0, visibleTunCount:0, managedTunCount:0}})
  property bool ${visibility.trim()}
  readonly property alias nativeStatistics: statistics
  ${instance(service, 'NativeStatistics', 2)}

  FloatingWindow {
    width: 460
    height: 600
    visible: true
    ${instance(panel, 'RecordedTrafficSettings', 10)}
  }

  property int phase: 0
  property double openedAt: 0
  function fail(message) {
    console.error("OMAVLESS_STATISTICS_QML_FAIL " + message)
    Qt.quit()
  }
  function openSettings() {
    openedAt = Date.now()
    opened = true
  }
  Component.onCompleted: {
    openSettings()
    Qt.callLater(function() {
      if (!statistics.reading && !statistics.currentFact) fail("read did not start on entry")
    })
  }
  Timer {
    interval: 20
    repeat: true
    running: true
    onTriggered: {
      if (root.phase === 0 && statistics.currentFact) {
        if (Date.now() - root.openedAt >= 1750) { root.fail("first fact waited for polling"); return }
        recordedTrafficSetting.reviewReset()
        if (!recordedTrafficSetting.resetCurrent) { root.fail("valid reset review hidden"); return }
        root.phase = 1
        root.opened = false
      } else if (root.phase === 1 && !statistics.eligible && !statistics.currentFact) {
        if (recordedTrafficSetting.resetCurrent || statistics.canSave) { root.fail("closed view still admits reset"); return }
        root.phase = 2
        root.openSettings()
      } else if (root.phase === 2 && statistics.currentFact) {
        if (recordedTrafficSetting.resetCurrent || recordedTrafficSetting.focusTargets.length !== 3) {
          root.fail("stale review returned"); return
        }
        recordedTrafficSetting.confirmReset()
        if (statistics.saving || root._nativeOperationSerial !== 0) { root.fail("stale review dispatched"); return }
        recordedTrafficSetting.reviewReset()
        recordedTrafficSetting.confirmReset()
        if (!statistics.saving || root._nativeOperationSerial !== 1) { root.fail("explicit reset missing"); return }
        root.phase = 3
      } else if (root.phase === 3 && !statistics.saving && statistics.error === "stats.unconfirmed" && statistics.currentFact) {
        if (statistics.canSave || root._nativeOperationSerial !== 1) { root.fail("passive read cleared Unknown"); return }
        root.phase = 4
        recordedTrafficSetting.checkRequested()
      } else if (root.phase === 4 && statistics.currentFact && statistics.error === "") {
        if (!statistics.canSave || root._nativeOperationSerial !== 1) { root.fail("explicit Check did not settle"); return }
        console.log("OMAVLESS_STATISTICS_QML_PASS")
        Qt.quit()
      }
    }
  }
  Timer { interval: 8500; running: true; onTriggered: root.fail("fixture timeout in phase " + root.phase) }
}
`, {mode:0o600});

  const executed = spawnSync(runner, ['-p', config, '--no-color'], {
    encoding:'utf8', timeout:11000, stdio:['ignore','pipe','pipe'],
    env:{PATH:'/usr/bin:/bin', HOME:dirs.home, XDG_CACHE_HOME:dirs.cache, XDG_CONFIG_HOME:dirs.config,
      XDG_DATA_HOME:dirs.data, XDG_STATE_HOME:dirs.state, XDG_RUNTIME_DIR:dirs.runtime, TMPDIR:dirs.tmp,
      QT_QPA_PLATFORM:'offscreen', QML_DISABLE_DISK_CACHE:'1',
      DBUS_SESSION_BUS_ADDRESS:'disabled:', DBUS_SYSTEM_BUS_ADDRESS:'disabled:',
      OMAVLESS_STATISTICS_TRACE:trace}
  });
  const output = (executed.stdout || '') + (executed.stderr || '');
  assert.ifError(executed.error);
  assert.equal(executed.status, 0, output);
  assert.match(output, /OMAVLESS_STATISTICS_QML_PASS/);
  assert.doesNotMatch(output, /OMAVLESS_STATISTICS_QML_FAIL|TypeError|ReferenceError|Unable to load|failed to load/i);
  const events = fs.readFileSync(trace, 'utf8').trim().split('\n');
  assert.equal(events.filter(event => event.startsWith('reset\t')).length, 1);
  assert.match(events.find(event => event.startsWith('reset\t')), /^reset\truntime\t7\t2\tqml-stats-[a-z0-9]+-[a-z0-9]+$/);
  assert(events.filter(event => event === 'get').length >= 4);
  console.log('native statistics QML: immediate read, fresh review, one reset, Unknown and explicit Check passed');
} finally {
  fs.rmSync(fixture, {recursive:true, force:true});
}
