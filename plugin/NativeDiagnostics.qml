// SPDX-License-Identifier: MIT
import QtQuick
import Quickshell.Io
import "NativeSnapshot.js" as NativeSnapshot

Item {
  id: diagnosticsMonitor
  visible: false

  required property string backendPath
  required property var nativeSnapshot
  required property bool nativeOwner
  required property bool diagnosticsPageVisible
  required property bool panelVisible
  required property bool nativeCanAct
  required property var plainText
  property int _advancedDiagnosticsGeneration: 0
  property bool _advancedDiagnosticsRefreshPending: false
  readonly property bool nativeTestRunning: nativeTestProcess !== null

  onNativeOwnerChanged: invalidateNativeDiagnosticsIdentity()
  onNativeSnapshotChanged: {
    invalidateNativeDiagnosticsIdentity()
    if (nativeTestFence && (!nativeSnapshot || nativeSnapshot.instanceId !== nativeTestFence.instanceId
        || nativeSnapshot.revision !== nativeTestFence.revision)) clearNativeTest()
  }
  onPanelVisibleChanged: if (!panelVisible) clearNativeTest()
  onDiagnosticsPageVisibleChanged: {
    _advancedDiagnosticsGeneration++
    _advancedDiagnosticsRefreshPending = false
    advancedDiagnosticsErrorCode = ""
    advancedDiagnosticsError = ""
    clearNativeDiagnosticsSample()
    if (diagnosticsPageVisible) refreshNativeDiagnostics()
  }

  readonly property bool advancedDiagnosticsLoading: _nativeDiagnosticsProcess !== null
  property var _nativeDiagnosticsProcess: null
  property int _nativeDiagnosticsRequestGeneration: -1
  property bool _nativeDiagnosticsOwner: false
  property string _nativeDiagnosticsInstance: ""
  property string advancedDiagnosticsErrorCode: ""
  property string advancedDiagnosticsError: ""
  property var loadedRules: []
  property int loadedRuleTotal: 0
  property bool loadedRulesTruncated: false
  property var loadedRuleProviders: []
  property int loadedRuleProviderTotal: 0
  property bool loadedRuleProvidersTruncated: false
  property double advancedDiagnosticsLoadedAt: 0

  function clearNativeDiagnosticsSample() {
    loadedRules = []; loadedRuleTotal = 0; loadedRulesTruncated = false
    loadedRuleProviders = []; loadedRuleProviderTotal = 0; loadedRuleProvidersTruncated = false
    advancedDiagnosticsLoadedAt = 0
  }

  function invalidateNativeDiagnosticsIdentity() {
    var owner = nativeOwner
    var instance = owner && nativeSnapshot ? nativeSnapshot.instanceId : ""
    if (_nativeDiagnosticsOwner === owner && _nativeDiagnosticsInstance === instance) return false
    _nativeDiagnosticsOwner = owner
    _nativeDiagnosticsInstance = instance
    _advancedDiagnosticsGeneration++
    _advancedDiagnosticsRefreshPending = false
    clearNativeDiagnosticsSample()
    advancedDiagnosticsErrorCode = ""
    advancedDiagnosticsError = ""
    // Local identity changes invalidate samples; ordinary revision updates do
    // not poll. This still does not authenticate the identity of a response.
    if (owner && instance !== "" && diagnosticsPageVisible) refreshNativeDiagnostics()
    return true
  }

  function refreshNativeDiagnostics() {
    if (!nativeOwner || !diagnosticsPageVisible) return false
    if (_nativeDiagnosticsProcess !== null) {
      if (_nativeDiagnosticsRequestGeneration !== _advancedDiagnosticsGeneration)
        _advancedDiagnosticsRefreshPending = true
      return false
    }
    // This is an independent sample, not a same-daemon/health assertion.
    advancedDiagnosticsErrorCode = ""
    advancedDiagnosticsError = ""
    _nativeDiagnosticsRequestGeneration = _advancedDiagnosticsGeneration
    _nativeDiagnosticsProcess = nativeDiagnosticsComponent.createObject(diagnosticsMonitor, {
      command:["bash", backendPath, "native-diagnostics-summary"],
      generation:_advancedDiagnosticsGeneration, instance:nativeSnapshot ? nativeSnapshot.instanceId : ""})
    if (!_nativeDiagnosticsProcess) {
      clearNativeDiagnosticsSample()
      advancedDiagnosticsErrorCode = "unavailable"
      advancedDiagnosticsError = "Diagnostic sample is unavailable"
      return false
    }
    _nativeDiagnosticsProcess.running = true
    return true
  }

  function finishNativeDiagnostics(generation, instance, code, output) {
    var stale = !nativeOwner || !diagnosticsPageVisible || generation !== _advancedDiagnosticsGeneration
      || !nativeSnapshot || instance !== nativeSnapshot.instanceId
    if (!stale) {
      var value = code === 0 ? NativeSnapshot.parseDiagnosticsSummary(output) : null
      if (!value) {
        clearNativeDiagnosticsSample()
        advancedDiagnosticsErrorCode = "unavailable"
        advancedDiagnosticsError = "Diagnostic sample is unavailable"
      } else {
        applyNativeDiagnostics(value)
      }
    }
    if (_advancedDiagnosticsRefreshPending && diagnosticsPageVisible) {
      _advancedDiagnosticsRefreshPending = false
      Qt.callLater(refreshNativeDiagnostics)
    }
  }

  function applyNativeDiagnostics(value) {
    // The closed native parser already validated every row and count. Keep
    // display sanitization at the existing boundary without re-parsing JSON.
    loadedRules = value.rules.items.map(function(rule) {
      return {type:plainText(rule.type, 80), payload:plainText(rule.payload, 512), target:rule.target}
    })
    loadedRuleTotal = value.rules.total
    loadedRulesTruncated = value.rules.truncated
    loadedRuleProviders = value.providers.items.map(function(provider) {
      return {name:plainText(provider.name, 160), behavior:plainText(provider.behavior, 80),
        updatedAt:plainText(provider.updatedAt, 80), ruleCount:provider.ruleCount, status:provider.status, refreshable:false}
    })
    loadedRuleProviderTotal = value.providers.total
    loadedRuleProvidersTruncated = value.providers.truncated
    advancedDiagnosticsLoadedAt = Date.now()
    advancedDiagnosticsErrorCode = ""
    advancedDiagnosticsError = ""
  }

  Component {
    id: nativeDiagnosticsComponent
    Process {
      id: sample
      property int generation
      property string instance
      stdout: StdioCollector { id: sampleOutput; waitForEnd: true }
      stderr: StdioCollector { waitForEnd: true }
      onExited: function(code) {
        diagnosticsMonitor._nativeDiagnosticsProcess = null
        try { diagnosticsMonitor.finishNativeDiagnostics(generation, instance, code, sampleOutput.text) }
        finally { sample.destroy() }
      }
    }
  }

  property var nativeTestResult: null
  property string nativeTestStatus: ""
  property var nativeTestProcess: null
  property var nativeTestFence: null
  property int nativeTestGeneration: 0
  function clearNativeTest() {
    nativeTestGeneration++
    nativeTestFence = null
    nativeTestResult = null
    nativeTestStatus = ""
  }
  function startNativeConnectionTest() {
    if (!nativeCanAct || !panelVisible || !nativeSnapshot || !nativeSnapshot.desired.connected || nativeTestProcess !== null) return false
    clearNativeTest()
    nativeTestStatus = "loading"
    nativeTestFence = {instanceId:nativeSnapshot.instanceId, revision:nativeSnapshot.revision, generation:nativeTestGeneration}
    nativeTestProcess = nativeConnectionTestComponent.createObject(diagnosticsMonitor, {context:nativeTestFence})
    if (!nativeTestProcess) { nativeTestStatus = "unavailable"; return false }
    nativeTestProcess.running = true
    return true
  }
  function finishNativeConnectionTest(context, code, raw) {
    if (context.generation !== nativeTestGeneration) return
    if (!panelVisible || !nativeCanAct || !nativeSnapshot
        || context.instanceId !== nativeSnapshot.instanceId || context.revision !== nativeSnapshot.revision) {
      nativeTestResult = null
      nativeTestStatus = "unavailable"
      return
    }
    nativeTestResult = code === 0 ? NativeSnapshot.connectionTest(raw, context) : null
    nativeTestStatus = nativeTestResult ? nativeTestResult.https ? "ok" : "failed" : "unavailable"
  }
  Component {
    id: nativeConnectionTestComponent
    Process {
      id: process
      property var context
      command: ["bash", diagnosticsMonitor.backendPath, "native-connection-test"]
      property Timer watchdog: Timer { interval: 10000; running: process.running; onTriggered: process.signal(9) }
      stdout: StdioCollector { id: output; waitForEnd: true }
      stderr: StdioCollector { waitForEnd: true }
      onExited: function(code) {
        diagnosticsMonitor.nativeTestProcess = null
        try { diagnosticsMonitor.finishNativeConnectionTest(context, code, output.text) } finally { process.destroy() }
      }
    }
  }
}
