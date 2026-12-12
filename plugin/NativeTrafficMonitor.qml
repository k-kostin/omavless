// SPDX-License-Identifier: MIT
import QtQuick
import Quickshell.Io
import "NativeSnapshot.js" as NativeSnapshot

Item {
  id: trafficMonitor
  visible: false

  required property string backendPath
  required property var nativeSnapshot
  required property bool nativeOwner
  required property bool nativeTrafficMonitoring
  required property bool nativeFactsCurrent
  required property bool nativePending
  required property var fmtRate
  required property var fmtSize
  readonly property int historyMaxPoints: 30

  onNativeSnapshotChanged: if (_nativeTrafficFence && !nativeTrafficCurrent(_nativeTrafficFence)) clearNativeTraffic()
  property var nativeTrafficSample: null
  property var nativeRxHistory: []
  property var nativeTxHistory: []
  property var _nativeTrafficRead: null
  property var _nativeTrafficFence: null
  property int _nativeTrafficGeneration: 0
  property double _nativeTrafficReceivedAt: 0
  property double _nativeTrafficClock: Date.now()
  readonly property bool nativeTrafficEligible: nativeOwner && nativeTrafficMonitoring && nativeFactsCurrent
    && nativeSnapshot !== null && nativeSnapshot.desired.connected && nativeSnapshot.lastKnownActual === "connected" && !nativePending
  readonly property bool nativeTrafficFresh: nativeTrafficEligible && nativeTrafficSample !== null
    && _nativeTrafficClock >= _nativeTrafficReceivedAt && _nativeTrafficClock - _nativeTrafficReceivedAt <= 10000
  onNativeTrafficEligibleChanged: {
    clearNativeTraffic()
    if (nativeTrafficEligible) sampleNativeTraffic()
    else if (_nativeTrafficRead !== null) _nativeTrafficRead.running = false
  }

  function clearNativeTraffic() {
    _nativeTrafficGeneration++
    nativeTrafficSample = null; nativeRxHistory = []; nativeTxHistory = []
    _nativeTrafficFence = null; _nativeTrafficReceivedAt = 0
  }

  function nativeTrafficCurrent(context) {
    return !!(context && nativeTrafficEligible && nativeSnapshot !== null && context.generation === _nativeTrafficGeneration
      && context.instanceId === nativeSnapshot.instanceId && context.revision === nativeSnapshot.revision)
  }

  function sampleNativeTraffic() {
    _nativeTrafficClock = Date.now()
    if (!nativeTrafficFresh && nativeTrafficSample !== null) clearNativeTraffic()
    if (!nativeTrafficEligible || !nativeSnapshot || _nativeTrafficRead !== null) return false
    var context = {generation:_nativeTrafficGeneration, instanceId:nativeSnapshot.instanceId, revision:nativeSnapshot.revision}
    _nativeTrafficRead = nativeTrafficComponent.createObject(trafficMonitor, {context:context, command:["bash", backendPath, "native-traffic"]})
    if (!_nativeTrafficRead) { clearNativeTraffic(); return false }
    _nativeTrafficRead.running = true
    return true
  }

  function finishNativeTraffic(context, code, output) {
    if (!nativeTrafficCurrent(context)) return
    var parsed = code === 0 ? NativeSnapshot.parseTraffic(output, context) : null
    if (!parsed || !parsed.available) { clearNativeTraffic(); return }
    var next = NativeSnapshot.trafficDelta(parsed, nativeTrafficSample)
    if (!next.rated) { nativeRxHistory = []; nativeTxHistory = [] }
    else {
      var rx = nativeRxHistory.slice(), tx = nativeTxHistory.slice()
      rx.push(next.rxRate); tx.push(next.txRate)
      while (rx.length > historyMaxPoints) rx.shift()
      while (tx.length > historyMaxPoints) tx.shift()
      nativeRxHistory = rx; nativeTxHistory = tx
    }
    nativeTrafficSample = next; _nativeTrafficFence = context
    _nativeTrafficReceivedAt = Date.now(); _nativeTrafficClock = _nativeTrafficReceivedAt
  }

  function nativeTrafficValue(key, rate) {
    if (!nativeTrafficFresh || (rate && !nativeTrafficSample.rated)) return "--"
    return rate ? fmtRate(nativeTrafficSample[key]) : fmtSize(nativeTrafficSample[key])
  }

  Timer {
    interval: 2000
    repeat: true
    running: trafficMonitor.nativeTrafficEligible
    onTriggered: trafficMonitor.sampleNativeTraffic()
  }
  Component {
    id: nativeTrafficComponent
    Process {
      id: process
      property var context
      stdout: StdioCollector { id: output; waitForEnd: true }
      stderr: StdioCollector { waitForEnd: true }
      property Timer watchdog: Timer { interval: 6000; running: process.running; onTriggered: process.running = false }
      onExited: function(code) {
        trafficMonitor._nativeTrafficRead = null
        try { trafficMonitor.finishNativeTraffic(context, code, output.text) } finally { process.destroy() }
      }
    }
  }
}
