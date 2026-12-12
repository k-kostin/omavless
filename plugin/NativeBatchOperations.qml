// SPDX-License-Identifier: MIT
import QtQuick
import Quickshell.Io
import "NativeSnapshot.js" as NativeSnapshot

Item {
  id: root
  required property string backendPath
  required property bool nativeOwner
  required property bool nativeCanAct
  required property bool nativeFactsCurrent
  required property bool nativeOutcomeUnknown
  required property var nativeSnapshot
  required property var nextSerial
  signal settled(bool refreshDiagnostics)

  // Expose display facts and ordinary actions without the job receipt,
  // instance/revision/operation IDs, retry data or Process handles.
  readonly property QtObject ui: QtObject {
    readonly property bool canStart: root.canStartBatch()
    readonly property bool blocksRemoval: root.nativeBatchBusy || root.nativeBatchUnknown || root.nativeBatchRequestRunning
    readonly property var progress: {
      var job = root.nativeBatchJob
      if (!job) return null
      return {kind:job.kind, state:root.nativeBatchUnknown ? "unknown" : job.state,
        completed:job.completed, total:job.total,
        summary:root.nativeBatchUnknown ? undefined : job.importSummary,
        reasons:root.nativeBatchUnknown ? undefined : job.importReasons,
        errorKey:root.nativeBatchErrorCode || (job.errorCode ? "error." + job.errorCode : ""),
        showCheck:root.nativeBatchUnknown, canCheck:!root.nativeBatchRequestRunning,
        showCancel:root.nativeBatchBusy,
        canCancel:!root.nativeBatchRequestRunning && job.cancellable && !job.cancelRequested,
        canDismiss:!root.nativeBatchBusy, canAbandon:root.nativeBatchAbandonable}
    }

    function start(kind, subscriptionId) { return root.startNativeBatch(kind, subscriptionId) }
    function check() { return root.retryNativeBatch() }
    function cancel() { return root.cancelNativeBatch() }
    function dismiss() { return root.dismissNativeBatch() }
    function abandon() { return root.abandonNativeBatch() }
    function probeResult(profileId) { return root.probeResult(profileId) }
    function probeTime(subscriptionId) { return root.subscriptionProbeTime(subscriptionId) }
  }

  onNativeOwnerChanged: {
    clearProbeResults("")
    _nativeProbeCacheFence = null
  }
  onNativeSnapshotChanged: {
    if (_nativeProbeCacheFence && (!nativeSnapshot || nativeSnapshot.instanceId !== _nativeProbeCacheFence.instanceId
        || nativeSnapshot.revision !== _nativeProbeCacheFence.revision)) {
      clearProbeResults("")
      _nativeProbeCacheFence = null
    }
  }

  // Ephemeral endpoint reachability, keyed by profile UUID. Results are not
  // persisted: a latency number goes stale quickly and must never become a
  // hidden reason to choose a server on the user's next login.
  property var profileProbes: Object.create(null)
  // Session-only completion times let the UI distinguish fresh measurements
  // from numbers that have been sitting in an open panel for a while.
  property var subscriptionProbeTimes: Object.create(null)

  // Daemon jobs outlive the panel. They do not occupy nativePending, so an
  // urgent Disconnect remains usable; the owner serializes competing writes.
  property var nativeBatchJob: null
  property bool nativeBatchUnknown: false
  property string nativeBatchErrorCode: ""
  property var _nativeBatchProcess: null
  property int _nativeBatchFailures: 0
  property int _nativeBatchPolls: 0
  property var _nativeProbeCacheFence: null
  readonly property bool nativeBatchRequestRunning: _nativeBatchProcess !== null
  readonly property bool nativeBatchBusy: nativeBatchJob !== null && !nativeBatchJob.terminal
  readonly property bool nativeBatchAbandonable: nativeBatchUnknown && nativeBatchJob !== null && !nativeBatchJob.terminal
    && !nativeBatchRequestRunning && nativeFactsCurrent && nativeSnapshot !== null && nativeSnapshot.instanceId !== nativeBatchJob.instanceId

  function canStartBatch() {
    return nativeCanAct && !nativeOutcomeUnknown && nativeSnapshot !== null
      && !nativeBatchBusy && !nativeBatchRequestRunning
  }

  function startNativeBatch(kind, subscriptionId) {
    if (!canStartBatch() || ["subscriptions", "providers", "probe"].indexOf(kind) < 0) return false
    if (kind === "subscriptions" && subscriptionId && (!NativeSnapshot.id(subscriptionId, false)
        || !nativeSnapshot.subscriptions.some(function(s) { return s.id === subscriptionId }))) return false
    var profileIds = []
    if (kind === "probe") {
      if (!NativeSnapshot.id(subscriptionId, false) || !nativeSnapshot.subscriptions.some(function(s) { return s.id === subscriptionId })) return false
      profileIds = nativeSnapshot.profiles.filter(function(p) { return p.subscriptionId === subscriptionId && !p.missing && !p.compatibilityIssue }).map(function(p) { return p.id })
      if (profileIds.length === 0 || profileIds.length > 256) return false
      clearProbeResults(subscriptionId)
    }
    var operation = "qml-batch-" + Date.now().toString(36) + "-" + nextSerial().toString(36) + "-" + Math.floor(Math.random() * 0x100000000).toString(36)
    nativeBatchJob = {kind:kind, instanceId:nativeSnapshot.instanceId, operationId:operation,
      revision:nativeSnapshot.revision, state:"starting", completed:0, total:0, cancellable:false,
      cancelRequested:false, terminal:false, acknowledged:false, errorCode:"",
      subscriptionId:kind === "probe" || kind === "subscriptions" ? subscriptionId || "" : "", profileIds:profileIds}
    _nativeBatchFailures = 0; _nativeBatchPolls = 0
    nativeBatchUnknown = false; nativeBatchErrorCode = ""
    return runNativeBatchRequest("start")
  }

  function runNativeBatchRequest(kind) {
    var job = nativeBatchJob
    if (!job || nativeBatchRequestRunning || ["start", "get", "cancel", "results"].indexOf(kind) < 0) return false
    if (kind === "results" ? job.kind !== "probe" || job.state !== "succeeded" || !job.terminal : job.terminal) return false
    if (!nativeOwner || !nativeSnapshot || nativeSnapshot.instanceId !== job.instanceId) {
      nativeBatchUnknown = true; nativeBatchErrorCode = "error.daemon_restarting"; return false
    }
    nativeBatchPoll.stop()
    var command = ["bash", backendPath, kind === "start" ? (job.kind === "subscriptions" ? (job.subscriptionId ? "native-subscriptions-refresh-selected" : "native-subscriptions-refresh-all") : job.kind === "probe" ? "native-subscription-probe" : "native-providers-refresh")
      : kind === "get" ? "native-operation-get" : kind === "results" ? "native-subscription-probe-results" : "native-operation-cancel", job.instanceId, job.operationId]
    if (kind === "start") { if (job.kind === "probe" || (job.kind === "subscriptions" && job.subscriptionId)) command.push(job.subscriptionId); command.push(String(job.revision)) }
    // A compatible 0.9.8 pair remains usable but has no selected-refresh CLI.
    // Read capabilities before dispatch, never leave an unsupported CLI parse
    // failure looking like a lost mutation reply or fall back to blocking unary.
    if (kind === "start" && job.kind === "subscriptions" && job.subscriptionId && !job.methodVerified) {
      command = ["bash", backendPath, "native-startup-capabilities"]
      kind = "capabilities"
    }
    _nativeBatchProcess = nativeBatchComponent.createObject(root, {command:command, requestKind:kind, operation:job.operationId})
    if (!_nativeBatchProcess) { nativeBatchUnknown = true; nativeBatchErrorCode = "error.capability_unavailable"; return false }
    _nativeBatchProcess.running = true
    return true
  }

  function finishNativeBatchRequest(kind, operation, code, output) {
    var job = nativeBatchJob
    if (kind === "capabilities") {
      if (!job || job.operationId !== operation || job.terminal) return
      var capability = code === 0 && nativeOwner && nativeSnapshot && nativeSnapshot.instanceId === job.instanceId
        ? NativeSnapshot.mutationCapability(output, job, "subscriptions.refresh_selected") : null
      if (!capability || !capability.available) {
        nativeBatchJob = Object.assign({}, job, {state:"failed", terminal:true, errorCode:"capability_unavailable"})
        nativeBatchUnknown = false; nativeBatchErrorCode = "error.capability_unavailable"
        return
      }
      nativeBatchJob = Object.assign({}, job, {methodVerified:true})
      runNativeBatchRequest("start")
      return
    }
    if (kind === "results") { finishNativeProbeResults(operation, code, output); return }
    if (!job || job.operationId !== operation || job.terminal) return
    var result = NativeSnapshot.parseOperation(output, job, kind)
    // Never reinterpret an old instance's completion as current owner state.
    if (!nativeOwner || !nativeSnapshot || nativeSnapshot.instanceId !== job.instanceId) result = null
    if (!result || !result.ok) {
      nativeBatchUnknown = true
      nativeBatchErrorCode = result && result.code === "daemon_restarting" ? "error.daemon_restarting" : "error.capability_unavailable"
      _nativeBatchFailures++
      // A well-formed start rejection is terminal only before any dispatch
      // uncertainty. Replay rejection after lost acknowledgement is ambiguous.
      if (kind === "start" && result && !result.ok && !job.startUncertain && result.code !== "daemon_restarting" && code !== 73) {
        var rejected = Object.assign({}, job, {state:"failed", terminal:true, errorCode:result.code})
        nativeBatchJob = rejected; nativeBatchUnknown = false
        nativeBatchErrorCode = nativeBatchPublicError(result.code)
        settled(false)
        return
      }
      if (kind === "start") nativeBatchJob = Object.assign({}, job, {startUncertain:true})
      if (job.acknowledged && _nativeBatchFailures < 5 && _nativeBatchPolls < 300) {
        nativeBatchPoll.interval = Math.min(30000, 2000 * Math.pow(2, _nativeBatchFailures))
        nativeBatchPoll.start()
      }
      return
    }
    if (code !== 0) { nativeBatchUnknown = true; nativeBatchErrorCode = "error.capability_unavailable"; return }
    nativeBatchJob = Object.assign({}, job, result, {acknowledged:true})
    nativeBatchUnknown = false; nativeBatchErrorCode = result.state === "failed" ? nativeBatchPublicError(result.errorCode) : ""
    _nativeBatchFailures = 0
    if (result.terminal) {
      if (job.kind === "probe" && result.state === "succeeded") runNativeBatchRequest("results")
      else settled(true)
      return
    }
    // Exhausting local polling proves neither failure nor a missing capability.
    // The existing Unknown text offers an explicit check of this same job.
    if (_nativeBatchPolls >= 300) { nativeBatchUnknown = true; nativeBatchErrorCode = ""; return }
    nativeBatchPoll.interval = 2000
    nativeBatchPoll.start()
  }

  function retryNativeBatch() {
    if (nativeBatchJob && nativeBatchJob.kind === "probe" && nativeBatchJob.state === "succeeded" && nativeBatchUnknown) return runNativeBatchRequest("results")
    if (!nativeBatchJob || nativeBatchJob.terminal || nativeBatchRequestRunning) return false
    _nativeBatchFailures = 0; _nativeBatchPolls = 0
    return runNativeBatchRequest(nativeBatchJob.acknowledged ? "get" : "start")
  }

  function finishNativeProbeResults(operation, code, output) {
    var job = nativeBatchJob
    if (!job || job.operationId !== operation || job.kind !== "probe" || job.state !== "succeeded") return
    var rows = code === 0 && nativeFactsCurrent ? NativeSnapshot.parseProbeResults(output, job, nativeSnapshot) : null
    if (!rows) {
      var error = NativeSnapshot.parseOperation(output, job, "get")
      nativeBatchUnknown = true
      nativeBatchErrorCode = error && !error.ok ? nativeBatchPublicError(error.code) : "error.capability_unavailable"
      return
    }
    var next = Object.assign(Object.create(null), profileProbes)
    for (var key in rows) next[key] = rows[key]
    profileProbes = next
    var times = Object.assign(Object.create(null), subscriptionProbeTimes)
    times[job.subscriptionId] = Date.now()
    subscriptionProbeTimes = times
    _nativeProbeCacheFence = {instanceId:job.instanceId, revision:job.revision}
    nativeBatchUnknown = false; nativeBatchErrorCode = ""
  }

  function nativeBatchPublicError(code) {
    return ["invalid_request", "unsupported_version", "unknown_method", "invalid_argument", "not_found", "conflict", "busy", "permission_denied", "capability_unavailable", "dns_pair_required", "core_rejected", "subscription_unavailable", "daemon_restarting", "internal_error", "manual_recovery_required", "transition_failed_restored"].indexOf(code) >= 0
      ? "error." + code : "error.capability_unavailable"
  }

  function cancelNativeBatch() {
    if (!nativeBatchJob || !nativeBatchJob.acknowledged || !nativeBatchJob.cancellable || nativeBatchJob.cancelRequested) return false
    return runNativeBatchRequest("cancel")
  }

  function dismissNativeBatch() {
    if (nativeBatchRequestRunning || (nativeBatchJob && !nativeBatchJob.terminal)) return false
    nativeBatchPoll.stop(); nativeBatchJob = null; nativeBatchUnknown = false; nativeBatchErrorCode = ""
    return true
  }

  // Explicit acknowledgement of a lost old-epoch result, not a successful or
  // cancelled job. Fresh coherent new-owner facts are required before release.
  function abandonNativeBatch() {
    if (!nativeBatchAbandonable) return false
    nativeBatchPoll.stop(); nativeBatchJob = null; nativeBatchUnknown = false; nativeBatchErrorCode = ""
    return true
  }

  Timer {
    id: nativeBatchPoll
    interval: 2000
    repeat: false
    onTriggered: { root._nativeBatchPolls++; root.runNativeBatchRequest("get") }
  }

  Component {
    id: nativeBatchComponent
    Process {
      id: process
      property string requestKind
      property string operation
      stdout: StdioCollector { id: output; waitForEnd: true }
      stderr: StdioCollector { waitForEnd: true }
      property Timer timeout: Timer { interval: 15000; running: process.running; onTriggered: process.running = false }
      onExited: function(code) {
        root._nativeBatchProcess = null
        try { root.finishNativeBatchRequest(requestKind, operation, code, output.text) } finally { process.destroy() }
      }
    }
  }
  function probeResult(profileUuid) {
    var value = profileProbes[String(profileUuid || "")]
    return value === undefined ? null : value
  }

  function subscriptionProbeTime(subscriptionUuid) {
    var value = Number(subscriptionProbeTimes[String(subscriptionUuid || "")])
    return isFinite(value) && value > 0 ? value : 0
  }

  function clearProbeResults(subscriptionUuid) {
    var target = String(subscriptionUuid || "")
    if (target === "") {
      profileProbes = Object.create(null)
      subscriptionProbeTimes = Object.create(null)
      return
    }
    var next = Object.create(null)
    var members = nativeSnapshot ? nativeSnapshot.profiles : []
    for (var i = 0; i < members.length; i++) {
      var profile = members[i]
      if (profile.subscriptionId === target) continue
      var result = profileProbes[profile.id]
      if (result !== undefined) next[profile.id] = result
    }
    profileProbes = next
    var nextTimes = Object.create(null)
    for (var key in subscriptionProbeTimes) {
      if (key !== target) nextTimes[key] = subscriptionProbeTimes[key]
    }
    subscriptionProbeTimes = nextTimes
  }
}
