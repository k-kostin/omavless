// SPDX-License-Identifier: MIT
import QtQuick
import Quickshell.Io
import "NativeSnapshot.js" as NativeSnapshot

// Recorded statistics have an independent read and mutation slot. They never
// occupy the VPN operation slot or gate Disconnect or Full Quit.
Item {
  id: statistics
  visible: false

  required property string backendPath
  required property bool active
  required property bool factsCurrent
  required property var owner
  required property bool mutationAllowed
  required property var nextOperationSerial

  property var _fact: null
  property var _pending: null
  property string _error: ""
  property var _read: null
  property int _generation: 0

  readonly property string error: _error
  readonly property bool reading: _read !== null
  readonly property bool saving: _pending !== null
  readonly property bool eligible: active && factsCurrent && owner !== null
  readonly property bool canCheck: eligible && _read === null && _pending === null
  readonly property var currentFact: currentValue()
  readonly property bool canSave: admissionFact() !== null

  function currentValue() {
    return factsCurrent && owner !== null && _fact !== null && _fact.available
      && _fact.instanceId === owner.instanceId && _fact.ownerRevision === owner.revision ? _fact : null
  }

  function admissionFact() {
    return eligible && mutationAllowed && _pending === null && _error !== "stats.unconfirmed"
      ? currentValue() : null
  }

  function contextCurrent(context) {
    return !!(context && factsCurrent && owner !== null
      && context.instanceId === owner.instanceId && context.revision === owner.revision)
  }

  onEligibleChanged: {
    _generation++
    _fact = null
    if (_read !== null) _read.running = false
    if (eligible) read(false)
  }

  function read(acknowledge) {
    if (!eligible || _read !== null || _pending !== null) return false
    var context = {generation:_generation, instanceId:owner.instanceId,
      revision:owner.revision, acknowledge:!!acknowledge}
    _read = statisticsProcess.createObject(statistics, {context:context,
      command:["bash", backendPath, "native-statistics-get"]})
    if (!_read) { _fact = null; return false }
    _read.running = true
    return true
  }

  function requestChange(action, target) {
    var fact = admissionFact()
    if (!fact || ["on", "off", "reset"].indexOf(action) < 0 || !target
        || target.instanceId !== fact.instanceId || target.revision !== fact.revision || target.since !== fact.since
        || (action === "reset" && fact.since <= 0)) return false
    var operation = "qml-stats-" + Date.now().toString(36) + "-" + nextOperationSerial().toString(36)
    var context = {instanceId:owner.instanceId, revision:owner.revision, operationId:operation,
      action:action, statisticsRevision:target.revision, enabled:fact.enabled}
    var command = ["bash", backendPath, action === "reset" ? "native-statistics-reset" : "native-statistics-configure",
      context.instanceId, String(context.revision), String(context.statisticsRevision), operation]
    if (action !== "reset") command.push(action)
    var process = statisticsProcess.createObject(statistics, {context:context, mutation:true, command:command})
    if (!process) { _error = "stats.unavailable"; return false }
    _generation++
    if (_read !== null) _read.running = false
    _error = ""
    _pending = process
    process.running = true
    return true
  }

  function mutationMatches(value, context) {
    if (!value || !value.available) return false
    if (context.action === "reset")
      return value.revision === context.statisticsRevision + 1 && value.enabled === context.enabled
        && value.since > 0 && value.received === "0" && value.sent === "0" && !value.partial
    var enabled = context.action === "on"
    return ["on", "off"].indexOf(context.action) >= 0 && value.enabled === enabled
      && value.revision === context.statisticsRevision + (context.enabled === enabled ? 0 : 1)
  }

  function finish(process, code, output) {
    if (process.mutation) {
      if (_pending !== process) return false
      _pending = null
      var parsed = code === 0 && contextCurrent(process.context) ? NativeSnapshot.parseStatistics(output, process.context) : null
      if (mutationMatches(parsed, process.context) && (!_fact || !_fact.available || _fact.instanceId !== parsed.instanceId || parsed.revision >= _fact.revision)) {
        _fact = parsed
        _error = ""
        return true
      }
      _fact = null
      _error = NativeSnapshot.statisticsError(output)
      return false
    }
    if (_read !== process) return false
    _read = null
    var context = process.context
    if (context.generation !== _generation || !eligible || !contextCurrent(context)) return false
    var value = code === 0 ? NativeSnapshot.parseStatistics(output, context) : null
    if (value && value.available && _fact && _fact.available && _fact.instanceId === value.instanceId && value.revision < _fact.revision) return false
    _fact = value
    if (value && value.available && (context.acknowledge || _error !== "stats.unconfirmed")) _error = ""
    return !!value
  }

  Component {
    id: statisticsProcess
    Process {
      id: process
      property var context
      property bool mutation: false
      stdout: StdioCollector { id: output; waitForEnd: true }
      stderr: StdioCollector { waitForEnd: true }
      property Timer watchdog: Timer {
        interval: 6000
        running: process.running
        onTriggered: process.running = false
      }
      onExited: function(code) {
        try { statistics.finish(process, code, output.text) } finally { process.destroy() }
      }
    }
  }

  Timer {
    interval: 2000
    repeat: true
    running: statistics.eligible
    onTriggered: statistics.read(false)
  }
}
