// SPDX-License-Identifier: MIT
// Adapted from Omarchy VPN: https://github.com/jkoestinger/omarchy-vpn
// Copyright (c) 2026 Justin Köstinger
// Copyright (c) 2026 OmaVLESS contributors
// See LICENSE and THIRD_PARTY_NOTICES.md.

import QtQuick
import Quickshell
import Quickshell.Io
import "NativeSnapshot.js" as NativeSnapshot
import "NativePresentation.js" as NativePresentation
import "SubscriptionUsage.js" as SubscriptionUsage

// Headless state for the OmaVLESS widget. backend.sh keeps private links in a
// 0600 store and runs a dedicated Mihomo user service.
Item {
  id: root

  property var settings: ({})
  // Native metadata is deliberately NOT legacy live status.
  property bool nativeOwner: false
  property bool nativeQuitPending: false
  readonly property bool nativeQuitting: nativeQuitPending || nativeQuitProcess.running
  property string nativeQuitFeedback: ""
  function quitNativeApplication() {
    if (!nativeCanStop || nativeEditorRunning || nativeImportBusy) return false
    var context = nativeSnapshot && !nativeSnapshotFailed ? nativeSnapshot : nativeObservation
    var operation = "quit-" + Date.now().toString(36) + "-" + (++_nativeOperationSerial).toString(36)
    nativeQuitFeedback = ""
    // Process.running becomes true asynchronously. Seal UI admission before
    // scheduling the child, not only after Quickshell reports it running.
    nativeQuitPending = true
    nativeQuitProcess.command = ["bash", backendPath, "native-quit",
      context.instanceId, String(context.revision), operation]
    nativeQuitProcess.running = true
    return true
  }
  function finishNativeQuit(code) {
    nativeQuitFeedback = code === 0 ? "" : code === 75 ? "native.quit.busy"
      : code === 73 ? "native.quit.unknown" : "native.quit.failed"
    nativeQuitPending = false
    if (code === 73) {
      nativeAvailabilityGeneration++
      nativeSnapshotFailed = true
      nativeObservation = null
      refreshAfterChange()
    }
    if (code !== 0) refreshNativeObservation()
  }
  Process {
    id: nativeQuitProcess
    // No short watchdog: normal host authorization can require human input.
    // The native command disables the frontend only after verified shutdown.
    stdout: StdioCollector { waitForEnd: true }
    stderr: StdioCollector { waitForEnd: true }
    onExited: function(code) { root.finishNativeQuit(code) }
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
    if (!nativeCanAct || !panelVisible || !nativeSnapshot.desired.connected || nativeTestProcess !== null) return false
    clearNativeTest()
    nativeTestStatus = "loading"
    nativeTestFence = {instanceId:nativeSnapshot.instanceId, revision:nativeSnapshot.revision, generation:nativeTestGeneration}
    nativeTestProcess = nativeConnectionTestComponent.createObject(root, {context:nativeTestFence})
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
      command: ["bash", root.backendPath, "native-connection-test"]
      property Timer watchdog: Timer { interval: 10000; running: process.running; onTriggered: process.signal(9) }
      stdout: StdioCollector { id: output; waitForEnd: true }
      stderr: StdioCollector { waitForEnd: true }
      onExited: function(code) {
        root.nativeTestProcess = null
        try { root.finishNativeConnectionTest(context, code, output.text) } finally { process.destroy() }
      }
    }
  }
  property var nativeSnapshot: null
  property bool nativeSnapshotFailed: false
  // Automatic first-use presentation must wait for the read requested on open,
  // especially just after an acknowledgement changed persistent completion.
  // Process.running may become false before onExited publishes the snapshot.
  // Keep first-use/reopen behind the completed read, including a queued refresh.
  property bool _nativeStatusSettled: false
  readonly property bool nativeStatusRefreshing: statusProcess.running || !_nativeStatusSettled
  property var nativeObservation: null
  property var nativePending: null
  property string nativeActionCode: ""
  property bool nativeOutcomeUnknown: false
  // A successful mode command invalidates the previous observation before a
  // fresh status/observation pair arrives. Keep that known, bounded transition
  // separate from an actual unverified or failed runtime state.
  property var nativeModeTransition: null
  readonly property bool nativeModeSwitching: nativeModeTransition !== null
  // A command acknowledgement is not connection proof. Hold only its
  // presentation until a newer coherent observation arrives or the hold ends.
  property var nativeConnectionTransition: null
  // A definitive, no-effect DNS-pair refusal still invalidates the old local
  // observation while the post-action snapshot is read. Show a bounded neutral
  // verification state, never a false fatal shield or optimistic Connected.
  property var nativeRefusalVerification: null
  property var nativeMetadataTransition: null
  property string nativeMetadataErrorAction: ""
  property string nativeMetadataErrorCode: ""
  property string nativeSubscriptionStatusId: ""
  readonly property bool nativeConnectionSwitching: nativeConnectionTransition !== null
  readonly property bool nativeMetadataBusy: (nativePending !== null && ["connect", "disconnect", "mode"].indexOf(nativePending.action) < 0)
    || nativeMetadataTransition !== null
  Timer {
    id: nativeConnectionTransitionTimeout
    interval: 12000
    repeat: false
    onTriggered: if (!root.nativePending && !root.nativeActionRunning) root.nativeConnectionTransition = null
  }
  Timer {
    id: nativeRefusalVerificationTimeout
    interval: 8000
    repeat: false
    onTriggered: root.nativeRefusalVerification = null
  }
  Timer {
    id: nativeMetadataTransitionTimeout
    interval: 8000
    repeat: false
    onTriggered: root.nativeMetadataTransition = null
  }
  function finishNativeActionTransitionObservation() {
    if (nativeRefusalVerification && !nativePending && !nativeActionRunning) {
      var refusal = nativeRefusalVerification
      if (nativeSnapshotFailed || (nativeSnapshot && nativeSnapshot.instanceId !== refusal.instanceId)) {
        nativeRefusalVerificationTimeout.stop()
        nativeRefusalVerification = null
      } else if (nativeSnapshot && nativeSnapshot.revision >= refusal.revision
          && NativeSnapshot.coherent(nativeSnapshot, nativeObservation)
          && nativeObservation.availability === "observed") {
        nativeRefusalVerificationTimeout.stop()
        nativeRefusalVerification = null
      }
    }
    if (nativeConnectionTransition && !nativePending && !nativeActionRunning) {
      var transition = nativeConnectionTransition
      if (!nativeSnapshot || nativeSnapshot.instanceId !== transition.instanceId || nativeSnapshotFailed) {
        nativeConnectionTransitionTimeout.stop()
        nativeConnectionTransition = null
      } else if (nativeSnapshot.revision > transition.revision
          && NativeSnapshot.coherent(nativeSnapshot, nativeObservation)) {
        var view = NativePresentation.project(nativeSnapshot, nativeObservation, false, null, false)
        if ((["disconnect", "profile-delete"].indexOf(transition.action) >= 0 && view.state === "disconnected")
            || (["connect", "profile-rename", "profile-replace"].indexOf(transition.action) >= 0
              && view.connected && view.activeId === transition.profileId)
            || ["failed", "manualRecoveryRequired", "unavailable"].indexOf(view.state) >= 0) {
          nativeConnectionTransitionTimeout.stop()
          nativeConnectionTransition = null
        }
      }
    }
    if (nativeMetadataTransition && !nativePending && !nativeActionRunning
        && nativeSnapshot && !nativeSnapshotFailed
        && nativeSnapshot.instanceId === nativeMetadataTransition.instanceId
        && nativeSnapshot.revision > nativeMetadataTransition.revision
        && NativeSnapshot.coherent(nativeSnapshot, nativeObservation)) {
      nativeMetadataTransitionTimeout.stop()
      nativeMetadataTransition = null
    }
  }
  Timer {
    id: nativeModeTransitionTimeout
    interval: 12000
    repeat: false
    onTriggered: if (!root.nativePending && !root.nativeActionRunning) root.nativeModeTransition = null
  }
  function finishNativeModeTransitionObservation() {
    var transition = nativeModeTransition
    if (!transition || nativePending || nativeActionRunning) return
    if (!nativeSnapshot || nativeSnapshot.instanceId !== transition.instanceId) {
      nativeModeTransitionTimeout.stop()
      nativeModeTransition = null
      return
    }
    if (nativeSnapshotFailed || nativeSnapshot.revision <= transition.revision
        || !NativeSnapshot.coherent(nativeSnapshot, nativeObservation)) return
    var view = NativePresentation.project(nativeSnapshot, nativeObservation, false, null, false)
    if (view.modeConfirmed || ["failed", "manualRecoveryRequired", "unavailable"].indexOf(view.state) >= 0) {
      nativeModeTransitionTimeout.stop()
      nativeModeTransition = null
    }
  }
  // Component-proved stopped app: no stale snapshot/observation may enable a
  // mutation or be promoted by an old in-flight poll. No service effects here.
  property bool nativeRuntimeUnavailable: false
  signal runtimeInventoryRequested()
  property int nativeAvailabilityGeneration: 0
  property bool nativeRuntimeRefreshing: false
  onNativeRuntimeUnavailableChanged: {
    nativeAvailabilityGeneration++
    nativeRuntimeRefreshing = false
    if (nativeRuntimeUnavailable) {
      nativeSnapshot = null
      nativeObservation = null
      nativeSnapshotFailed = true
    }
  }
  readonly property bool nativeActionRunning: nativeActionProcess.running
  readonly property bool nativeFactsCurrent: nativeOwner && !nativeRuntimeUnavailable && !nativeSnapshotFailed
    && NativeSnapshot.coherent(nativeSnapshot, nativeObservation)
    && nativeObservation.availability === "observed"
  readonly property bool nativeCanAct: nativeFactsCurrent && !nativePending && !nativeQuitting
    && nativeSnapshot.lastKnownActual !== "manualRecoveryRequired"
    && !nativeObservation.manualRecoveryRequired
  /* Cleanup is a fenced request to the native owner, not a UI claim of safety.
     A broken controller/recovery state must not hide the explicit exit path. */
  readonly property bool nativeCanStop: nativeOwner && !nativeRuntimeUnavailable
    && ((nativeSnapshot !== null && !nativeSnapshotFailed)
      || (nativeObservation !== null && nativeObservation.availability === "observed"))
    && !nativePending && !nativeQuitting && !nativeActionRunning && !nativeOutcomeUnknown
  property var nativeStopAttempt: null
  readonly property bool nativeCanTargetedStop: nativeOwner && !nativeRuntimeUnavailable
    && nativePending !== null && nativePending.action === "connect" && nativeActionRunning
    && !nativeOutcomeUnknown && !nativeQuitting && !nativeStopProcess.running
    && (nativeStopAttempt === null || nativeStopAttempt.state === "refused")
  property int _nativeOperationSerial: 0
  property bool nativeStartupSettingsVisible: false
  // Explicit local service read, not a successful future login/VPN claim.
  property bool nativeAppStartupVisible: false
  property var nativeAppStartupFact: null
  property bool nativeAppStartupFailed: false
  property var _nativeAppStartupRead: null
  property int _nativeAppStartupGeneration: 0
  readonly property bool nativeAppStartupCanRead: nativeFactsCurrent && nativeAppStartupVisible
    && !nativePending && !nativeQuitting && !nativeOutcomeUnknown && !nativeActionRunning
    && _nativeAppStartupRead === null
  readonly property string nativeAppStartupState: {
    if (!nativeFactsCurrent) return "unavailable"
    if (_nativeAppStartupRead !== null) return "loading"
    var fact = nativeAppStartupFact
    if (fact && fact.instanceId === nativeSnapshot.instanceId && fact.revision === nativeSnapshot.revision
        && fact.epoch === nativeAvailabilityGeneration && fact.generation === _nativeAppStartupGeneration)
      return fact.enabled ? "on" : "off"
    return nativeAppStartupFailed ? "unavailable" : "not_checked"
  }
  onNativeAppStartupVisibleChanged: {
    _nativeAppStartupGeneration++
    nativeAppStartupFact = null
    nativeAppStartupFailed = false
    if (_nativeAppStartupRead) _nativeAppStartupRead.running = false
  }
  function refreshNativeAppStartup() {
    if (!nativeFactsCurrent || !nativeAppStartupVisible || nativePending || nativeQuitting
        || nativeOutcomeUnknown || nativeActionRunning || _nativeAppStartupRead !== null) return false
    nativeAppStartupFact = null
    nativeAppStartupFailed = false
    _nativeAppStartupRead = nativeAppStartupComponent.createObject(root, {
      command:["bash", backendPath, "native-support-report"], instanceId:nativeSnapshot.instanceId,
      revision:nativeSnapshot.revision, epoch:nativeAvailabilityGeneration, generation:_nativeAppStartupGeneration})
    if (!_nativeAppStartupRead) { nativeAppStartupFailed = true; return false }
    _nativeAppStartupRead.running = true
    return true
  }
  function completeNativeAppStartupRead(process, code, output) {
    if (_nativeAppStartupRead !== process) return false
    _nativeAppStartupRead = null
    if (!nativeFactsCurrent || !nativeAppStartupVisible || nativePending || nativeQuitting
        || nativeOutcomeUnknown || nativeActionRunning || process.instanceId !== nativeSnapshot.instanceId
        || process.revision !== nativeSnapshot.revision || process.epoch !== nativeAvailabilityGeneration
        || process.generation !== _nativeAppStartupGeneration) return false
    var enabled = code === 0 ? NativeSnapshot.appStartupEnabled(output, process.revision) : null
    nativeAppStartupFailed = enabled === null
    if (enabled === null) return false
    nativeAppStartupFact = {enabled:enabled, instanceId:process.instanceId, revision:process.revision,
      epoch:process.epoch, generation:process.generation}
    return true
  }
  Component {
    id: nativeAppStartupComponent
    Process {
      id: process
      property string instanceId
      property double revision
      property int epoch
      property int generation
      property bool timedOut: false
      stdout: StdioCollector { id: output; waitForEnd: true }
      stderr: StdioCollector { waitForEnd: true }
      property Timer timeout: Timer { interval: 15000; running: process.running; onTriggered: { process.timedOut = true; process.running = false } }
      onExited: function(code) {
        try { root.completeNativeAppStartupRead(process, timedOut ? -1 : code, output.text) } finally { process.destroy() }
      }
    }
  }
  property var nativeStartupCapability: null
  property var _nativeStartupCapabilityRead: null
  readonly property bool nativeStartupAvailable: nativeCanAct && nativeStartupCapability !== null
    && nativeStartupCapability.available && nativeStartupCapability.instanceId === nativeSnapshot.instanceId
    && nativeStartupCapability.revision === nativeSnapshot.revision
  function refreshNativeStartupCapability() {
    if (!nativeFactsCurrent || !nativeStartupSettingsVisible || _nativeStartupCapabilityRead !== null) return false
    var context = {instanceId:nativeSnapshot.instanceId, revision:nativeSnapshot.revision}
    _nativeStartupCapabilityRead = nativeStartupCapabilityComponent.createObject(root, {context:context})
    if (!_nativeStartupCapabilityRead) { nativeStartupCapability = null; return false }
    _nativeStartupCapabilityRead.running = true
    return true
  }
  function finishNativeStartupCapability(context, code, raw) {
    if (!nativeFactsCurrent || !nativeStartupSettingsVisible || context.instanceId !== nativeSnapshot.instanceId
        || context.revision !== nativeSnapshot.revision) { nativeStartupCapability = null; return }
    nativeStartupCapability = code === 0 ? NativeSnapshot.startupCapability(raw, context) : null
  }
  onNativeStartupSettingsVisibleChanged: {
    nativeStartupCapability = null
    if (nativeStartupSettingsVisible) refreshNativeStartupCapability()
  }
  Timer {
    interval: 5000
    running: root.nativeOwner && root.nativeStartupSettingsVisible
    repeat: true
    onTriggered: root.refreshNativeStartupCapability()
  }
  Component {
    id: nativeStartupCapabilityComponent
    Process {
      id: process
      property var context
      command: ["bash", root.backendPath, "native-startup-capabilities"]
      stdout: StdioCollector { id: output; waitForEnd: true }
      stderr: StdioCollector { waitForEnd: true }
      property Timer watchdog: Timer { interval: 6000; running: process.running; onTriggered: process.signal(9) }
      onExited: function(code) {
        root._nativeStartupCapabilityRead = null
        try { root.finishNativeStartupCapability(context, code, output.text) } finally { process.destroy() }
      }
    }
  }

  readonly property bool nativeCanSaveDns: nativeCanAct && !nativeActionRunning && !nativeOutcomeUnknown
    && !nativeBatchBusy && nativeSnapshot.dns && nativeSnapshot.dns.source === "bundled"
    && !nativeSnapshot.desired.connected && nativeSnapshot.lastKnownActual === "disconnected"
    && NativePresentation.project(nativeSnapshot, nativeObservation, nativeSnapshotFailed, nativePending, nativeOutcomeUnknown).state === "disconnected"
  function requestNativeDns(preset) {
    if (!nativeCanSaveDns || ["preset-default", "google", "cloudflare"].indexOf(preset) < 0
        || preset === nativeSnapshot.dns.preset) return false
    var operation = "qml-dns-" + Date.now().toString(36) + "-" + (++_nativeOperationSerial).toString(36) + "-" + Math.floor(Math.random() * 0x100000000).toString(36)
    var args = ["bash", backendPath, "native-dns-configure", nativeSnapshot.instanceId, String(nativeSnapshot.revision), operation]
    nativePending = {instanceId:nativeSnapshot.instanceId, revision:nativeSnapshot.revision,
      operationId:operation, action:"dns-configure", command:args, input:preset}
    nativeActionCode = ""
    nativeOutcomeUnknown = false
    nativeActionProcess.command = args
    nativeActionProcess.stdinEnabled = true
    nativeActionProcess.running = true
    return true
  }

  function requestNativeStartup(enabled, target, profileId, mode) {
    if (!nativeStartupAvailable || typeof enabled !== "boolean" || ["last", "profile"].indexOf(target) < 0
        || ["rule", "global"].indexOf(mode) < 0) return false
    if (target === "last") profileId = ""
    else if (!NativeSnapshot.id(profileId, false)) return false
    var selected = target === "last" ? nativeSnapshot.lastProfileId : profileId
    if (enabled && !nativeSnapshot.profiles.some(function(p) { return p.id === selected && !p.missing && !p.compatibilityIssue })) return false
    var input = (enabled ? "on" : "off") + "\n" + target + "\n" + profileId + "\n" + mode
    var operation = "qml-startup-" + Date.now().toString(36) + "-" + (++_nativeOperationSerial).toString(36) + "-" + Math.floor(Math.random() * 0x100000000).toString(36)
    var args = ["bash", backendPath, "native-startup-configure", nativeSnapshot.instanceId, String(nativeSnapshot.revision), operation]
    nativePending = {instanceId:nativeSnapshot.instanceId, revision:nativeSnapshot.revision,
      operationId:operation, action:"startup-configure", command:args, input:input}
    nativeActionCode = ""
    nativeOutcomeUnknown = false
    nativeActionProcess.command = args
    nativeActionProcess.stdinEnabled = true
    nativeActionProcess.running = true
    return true
  }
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
    && !nativeBatchRequestRunning && nativeFactsCurrent && nativeSnapshot.instanceId !== nativeBatchJob.instanceId

  function startNativeBatch(kind, subscriptionId) {
    if (!nativeCanAct || nativeBatchBusy || nativeBatchRequestRunning || ["subscriptions", "providers", "probe"].indexOf(kind) < 0) return false
    if (kind === "subscriptions" && subscriptionId && (!NativeSnapshot.id(subscriptionId, false)
        || !nativeSnapshot.subscriptions.some(function(s) { return s.id === subscriptionId }))) return false
    var profileIds = []
    if (kind === "probe") {
      if (!NativeSnapshot.id(subscriptionId, false) || !nativeSnapshot.subscriptions.some(function(s) { return s.id === subscriptionId })) return false
      profileIds = nativeSnapshot.profiles.filter(function(p) { return p.subscriptionId === subscriptionId && !p.missing && !p.compatibilityIssue }).map(function(p) { return p.id })
      if (profileIds.length === 0 || profileIds.length > 256) return false
      clearProbeResults(subscriptionId)
    }
    var operation = "qml-batch-" + Date.now().toString(36) + "-" + (++_nativeOperationSerial).toString(36) + "-" + Math.floor(Math.random() * 0x100000000).toString(36)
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
        refreshAfterChange()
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
      else { refreshAfterChange(); if (diagnosticsPageVisible) refreshAdvancedDiagnostics() }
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
    var next = Object.assign({}, profileProbes)
    for (var key in rows) next[key] = rows[key]
    profileProbes = next
    var times = Object.assign({}, subscriptionProbeTimes)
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
  property var _nativeImportContext: null
  property var _nativeSourceContext: null
  property var _nativePreviewContext: null
  property string nativeImportCode: ""
  property var nativeImportReasons: null
  property var nativeBundlePreview: null
  signal nativeBundleReady()
  readonly property bool nativeImportBusy: nativeImportSource.running || nativeImportPreview.running

  function cancelNativeImport() {
    if (_nativeSourceContext) _nativeSourceContext.path = ""
    if (_nativeImportContext) _nativeImportContext.input = ""
    _nativeImportContext = null
    importPreview = ({})
    nativeBundlePreview = null
  }

  // Direct entry has the same private stdin/preview boundary as file and
  // clipboard acquisition. Classification never saves or connects a profile.
  function startNativeImportText(input) {
    if (!nativeCanAct || nativeImportBusy || _nativeImportContext) return false
    if (!NativeSnapshot.importInput(input)) { nativeImportCode = "input"; return false }
    nativeImportCode = ""
    nativeImportReasons = null
    importPreview = ({})
    _nativeImportContext = {kind:"entry", instanceId:nativeSnapshot.instanceId,
      revision:nativeSnapshot.revision, input:input}
    _nativePreviewContext = _nativeImportContext
    nativeImportPreview.stdinEnabled = true
    nativeImportPreview.running = true
    return true
  }

  function startNativeImport(kind, path) {
    if (!nativeCanAct || nativeImportBusy || _nativeImportContext || ["file", "clipboard"].indexOf(kind) < 0) return false
    var fromPath = path !== undefined
    if (fromPath && (kind !== "file" || typeof path !== "string" || path[0] !== "/"
        || !NativeSnapshot.editorText(path, 4096) || /[\u0000-\u001f\u007f]/.test(path)
        || path.split("/").indexOf("..") >= 0)) return false
    nativeImportCode = ""
    nativeImportReasons = null
    importPreview = ({})
    _nativeImportContext = {kind:kind, instanceId:nativeSnapshot.instanceId, revision:nativeSnapshot.revision}
    _nativeSourceContext = _nativeImportContext
    _nativeSourceContext.path = fromPath ? path : ""
    nativeImportSource.command = ["bash", backendPath, fromPath ? "native-import-path" : "native-import-" + kind]
    nativeImportSource.stdinEnabled = fromPath
    nativeImportSource.running = true
    return true
  }

  function nativeImportCurrent(context) {
    return context !== null && context === _nativeImportContext && nativeCanAct
      && context.instanceId === nativeSnapshot.instanceId && context.revision === nativeSnapshot.revision
  }

  function finishNativeImportSource(exitCode, output, error) {
    var context = _nativeSourceContext
    if (context) context.path = ""
    _nativeSourceContext = null
    if (context !== _nativeImportContext || context === null) return
    if (exitCode === 3) { cancelNativeImport(); return }
    if (!nativeImportCurrent(context)) { nativeImportCode = "stale"; cancelNativeImport(); return }
    if (exitCode !== 0) {
      // Match only fixed helper messages; raw stderr never reaches the UI.
      nativeImportCode = String(error).trim() === "File picker unavailable: install zenity, kdialog or yad" ? "picker"
        : String(error).trim() === "Clipboard unavailable: install wl-clipboard" ? "clipboard" : "source"
      cancelNativeImport()
      return
    }
    if (!NativeSnapshot.importInput(output)) { nativeImportCode = "input"; cancelNativeImport(); return }
    context.input = output
    _nativePreviewContext = context
    nativeImportPreview.stdinEnabled = true
    nativeImportPreview.running = true
  }

  function finishNativeImportPreview(exitCode, output) {
    var context = _nativePreviewContext
    _nativePreviewContext = null
    if (context !== _nativeImportContext || context === null) return
    if (!nativeImportCurrent(context)) { nativeImportCode = "stale"; cancelNativeImport(); return }
    var result = exitCode === 0 ? NativeSnapshot.parseImportPreview(output, context.revision) : null
    if (!result) {
      nativeImportReasons = NativeSnapshot.parseImportRejection(output, context.revision)
      nativeImportCode = "input"; cancelNativeImport(); return
    }
    if (result.kind === "subscription") {
      if (result.duplicate) {
        nativeImportCode = "duplicateSubscription"
        cancelNativeImport()
        return
      }
      var url = context.input.trim()
      var kind = context.kind
      cancelNativeImport()
      startNativeSubscription("", result.suggestedName, url, kind)
      return
    }
    context.ready = true
    context.previewKind = result.kind
    if (result.kind === "bundle") {
      context.previewFingerprint = result.previewFingerprint
      // Publish the complete value once: QML does not notify bindings when a
      // member of a var-held JavaScript object is changed after assignment.
      nativeBundlePreview = {accepted:result.counts.accepted,
        duplicates:result.counts.duplicates, skipped:result.counts.skipped,
        skipReasons:result.skipReasons}
      nativeBundleReady()
      return
    }
    importPreview = result.profile
    importReady("native-" + context.kind, "", result.profile.suggestedName || "Profile")
  }

  function confirmNativeImport(name) {
    var context = _nativeImportContext
    if (!nativeImportCurrent(context) || !context.ready || context.previewKind !== "profile") { nativeImportCode = "stale"; return false }
    if (!isValidName(name) || /[\r\n]/.test(name)
        || nativeSnapshot.profiles.some(function(p) { return p.name === name })) return false
    var operation = "qml-" + Date.now().toString(36) + "-" + (++_nativeOperationSerial).toString(36) + "-" + Math.floor(Math.random() * 0x100000000).toString(36)
    var args = ["bash", backendPath, "native-profile-import", context.instanceId, String(context.revision), operation]
    nativePending = {instanceId:context.instanceId, revision:context.revision, operationId:operation,
      action:"profile-import", command:args, input:name + "\n" + context.input}
    nativeActionCode = ""
    nativeImportCode = ""
    nativeOutcomeUnknown = false
    nativeActionProcess.command = args
    nativeActionProcess.stdinEnabled = true
    nativeActionProcess.running = true
    cancelNativeImport()
    return true
  }

  function confirmNativeBundle() {
    var context = _nativeImportContext
    if (!nativeImportCurrent(context) || nativeOutcomeUnknown || nativeActionRunning || !context.ready || context.previewKind !== "bundle"
        || !nativeBundlePreview || nativeBundlePreview.accepted < 1) { nativeImportCode = "stale"; return false }
    var operation = "qml-" + Date.now().toString(36) + "-" + (++_nativeOperationSerial).toString(36) + "-" + Math.floor(Math.random() * 0x100000000).toString(36)
    var args = ["bash", backendPath, "native-profile-bundle-import", context.instanceId, String(context.revision), operation]
    nativePending = {instanceId:context.instanceId, revision:context.revision, operationId:operation,
      action:"profile-bundle-import", command:args, input:context.previewFingerprint + "\n" + context.input}
    nativeActionCode = ""
    nativeImportCode = ""
    nativeOutcomeUnknown = false
    nativeActionProcess.command = args
    nativeActionProcess.stdinEnabled = true
    nativeActionProcess.running = true
    cancelNativeImport()
    return true
  }

  property var nativeSubscriptionDraft: null
  property var nativeSubscriptionReadProcess: null
  property string nativeSubscriptionCode: ""
  property var nativeSubscriptionSummary: null
  property var nativeSubscriptionReasons: null
  property var _nativeSubscriptionResultFence: null

  function clearNativeSubscriptionResult() {
    nativeSubscriptionSummary = null
    nativeSubscriptionReasons = null
    _nativeSubscriptionResultFence = null
  }

  function invalidateNativeSubscriptionResult() {
    if (_nativeSubscriptionResultFence && (!nativeOwner || !nativeSnapshot ||
        nativeSnapshot.instanceId !== _nativeSubscriptionResultFence.instanceId ||
        nativeSnapshot.revision > _nativeSubscriptionResultFence.revision)) {
      clearNativeSubscriptionResult()
      if (nativeSubscriptionDraft === null) nativeSubscriptionCode = ""
    }
  }
  Timer {
    id: nativeSubscriptionSuccessTimeout
    interval: 5000
    repeat: false
    onTriggered: if (root.nativeSubscriptionCode === "saved" && (!root.nativeSubscriptionSummary ||
      root.nativeSubscriptionSummary.skipped + root.nativeSubscriptionSummary.duplicates === 0)) root.nativeSubscriptionCode = ""
  }
  readonly property bool nativeSubscriptionLoading: nativeSubscriptionReadProcess !== null
  signal nativeSubscriptionReady(string name, string url, string kind, bool editing)
  signal nativeSubscriptionSaved()

  function cancelNativeSubscription() {
    nativeSubscriptionDraft = null
    nativeSubscriptionCode = ""
    clearNativeSubscriptionResult()
  }

  function startNativeSubscription(id, name, url, kind) {
    if (!nativeCanAct || nativeSubscriptionLoading || nativeSubscriptionDraft !== null) return false
    if (id !== "" && !nativeSnapshot.subscriptions.some(function(s) { return s.id === id })) return false
    nativeSubscriptionCode = ""
    clearNativeSubscriptionResult()
    nativeSubscriptionDraft = {token:"subscription-" + (++_nativeOperationSerial), id:id,
      instanceId:nativeSnapshot.instanceId, revision:nativeSnapshot.revision}
    if (id === "") nativeSubscriptionReady(name || "", url || "", kind || "manual", false)
    else {
      nativeSubscriptionReadProcess = nativeSubscriptionReadComponent.createObject(root, {
        command:["bash", backendPath, "native-subscription-edit-input", id], context:nativeSubscriptionDraft})
      if (!nativeSubscriptionReadProcess) { nativeSubscriptionDraft = null; nativeSubscriptionCode = "unavailable"; return false }
      nativeSubscriptionReadProcess.running = true
    }
    return true
  }

  function nativeSubscriptionCurrent() {
    var d = nativeSubscriptionDraft
    return d !== null && !d.unresolved && nativeCanAct && d.instanceId === nativeSnapshot.instanceId && d.revision === nativeSnapshot.revision
  }

  function finishNativeSubscriptionRead(context, code, output) {
    var draft = nativeSubscriptionDraft
    // Dynamic QML Process properties can copy the JS object; compare the
    // unique token and fences, not object identity.
    if (!context || !draft || context.token !== draft.token || context.id !== draft.id
        || context.instanceId !== draft.instanceId || context.revision !== draft.revision) return
    var value = code === 0 ? NativeSnapshot.parseSubscriptionEditor(output, context.revision) : null
    if (!value || !nativeSubscriptionCurrent()) {
      nativeSubscriptionDraft = null
      nativeSubscriptionCode = "unavailable"
      return
    }
    nativeSubscriptionReady(value.name, value.url, "manual", true)
  }

  function requestNativeSubscriptionAction(action, id, name, url, fence) {
    if (!nativeCanAct || ["subscription-add", "subscription-update", "subscription-delete", "subscription-refresh"].indexOf(action) < 0) return false
    if (action === "subscription-delete" && (!fence || fence.id !== id
        || fence.instanceId !== nativeSnapshot.instanceId || fence.revision !== nativeSnapshot.revision)) {
      nativeSubscriptionCode = "stale"
      return false
    }
    var editing = action === "subscription-add" || action === "subscription-update"
    if (editing && (!nativeSubscriptionCurrent() || nativeSubscriptionDraft.id !== id)) {
      nativeSubscriptionCode = "stale"
      return false
    }
    if (action !== "subscription-add" && !nativeSnapshot.subscriptions.some(function(s) { return s.id === id })) return false
    if (action === "subscription-add" && id !== "") return false
    var input = id
    if (editing) {
      // Only framing/bounds here. The canonical Rust validator owns URL policy.
      if (!isValidName(name) || /[\r\n]/.test(name) || !NativeSnapshot.editorText(url, 8192)
          || !url || /[\r\n\u0000]/.test(url)) return false
      input = (id ? id + "\n" : "") + name + "\n" + url
    }
    var operation = "qml-" + Date.now().toString(36) + "-" + (++_nativeOperationSerial).toString(36) + "-" + Math.floor(Math.random() * 0x100000000).toString(36)
    var args = ["bash", backendPath, "native-" + action, nativeSnapshot.instanceId, String(nativeSnapshot.revision), operation]
    nativePending = {instanceId:nativeSnapshot.instanceId, revision:nativeSnapshot.revision,
      operationId:operation, action:action, targetId:id, command:args, input:input}
    nativeActionCode = ""
    nativeSubscriptionCode = ""
    nativeSubscriptionSuccessTimeout.stop()
    nativeSubscriptionStatusId = id
    clearNativeSubscriptionResult()
    nativeOutcomeUnknown = false
    nativeActionProcess.command = args
    nativeActionProcess.stdinEnabled = true
    nativeActionProcess.running = true
    return true
  }

  function finishNativeSubscriptionAction(result, unknown) {
    if (!nativePending || nativePending.action.indexOf("subscription-") !== 0) return
    clearNativeSubscriptionResult()
    if (unknown) {
      if (nativeSubscriptionDraft) nativeSubscriptionDraft.unresolved = true
      nativeSubscriptionCode = "unknown"
    }
    else if (result.ok) {
      nativeSubscriptionDraft = null
      nativeSubscriptionSummary = result.importSummary || null
      _nativeSubscriptionResultFence = {instanceId:nativePending.instanceId, revision:result.revision}
      nativeSubscriptionCode = "saved"
      nativeSubscriptionSuccessTimeout.restart()
      nativeSubscriptionSaved()
    } else {
      if (nativeSubscriptionDraft) nativeSubscriptionDraft.unresolved = false
      nativeSubscriptionReasons = result.importReasons || null
      _nativeSubscriptionResultFence = {instanceId:nativePending.instanceId, revision:result.revision}
      // Refresh/delete are not editor saves. Keep their failure actionable
      // without blaming the VPN core or inviting the user to reopen an editor.
      nativeSubscriptionCode = result.code === "subscription_unavailable" ? "fetchFailed"
        : nativePending.action === "subscription-refresh" ? "refreshFailed"
        : nativePending.action === "subscription-delete" ? "deleteFailed" : "rejected"
    }
  }

  // Private editor draft is independent of replay metadata. An acknowledged
  // rejection must never erase the user's successfully returned bounded text.
  property var nativeEditorDraft: null
  property string nativeEditorCode: ""
  property var nativeEditorReadProcess: null
  property var nativeEditorProcess: null
  property string _nativeEditorSeed: ""
  readonly property bool nativeEditorRunning: nativeEditorReadProcess !== null || nativeEditorProcess !== null
  signal nativeEditorAttention()

  function nativeEditorContextCurrent(context) {
    var draft = nativeEditorDraft
    return context !== null && draft !== null && typeof context.token === "string"
      && context.token === draft.token && context.instanceId === draft.instanceId
      && context.revision === draft.revision && context.profileId === draft.profileId
  }

  function nativeEditorFence(draft) {
    return draft !== null && draft === nativeEditorDraft && nativeOwner
      && nativeFactsCurrent && nativeSnapshot.instanceId === draft.instanceId
      && nativeSnapshot.revision === draft.revision
      && nativeSnapshot.profiles.some(function(p) { return p.id === draft.profileId && p.subscriptionId === "" })
  }

  function nativeLocalProfile(profile) {
    if (!nativeCanAct || nativeOutcomeUnknown || !nativeSnapshot || !profile) return null
    return nativeSnapshot.profiles.find(function(p) {
      return p.id === profile.uuid && p.subscriptionId === "" && !p.missing
    }) || null
  }

  function startNativeEditor(profile) {
    if (nativeEditorDraft !== null || nativeEditorRunning) return false
    var found = nativeLocalProfile(profile)
    if (!found) return false
    nativeEditorDraft = {token:"editor-" + (++_nativeOperationSerial), instanceId:nativeSnapshot.instanceId, revision:nativeSnapshot.revision,
      profileId:found.id, name:"", seed:"", input:"", unresolved:false}
    nativeEditorCode = ""
    nativeEditorReadProcess = nativeEditorReadComponent.createObject(root, {
      command:["bash", backendPath, "native-profile-edit-input", found.id], context:nativeEditorDraft})
    if (!nativeEditorReadProcess) { nativeEditorDraft = null; nativeEditorCode = "unavailable"; nativeEditorAttention(); return false }
    nativeEditorReadProcess.running = true
    return true
  }

  function finishNativeEditorRead(context, code, output) {
    if (!nativeEditorContextCurrent(context)) return
    context = nativeEditorDraft
    var value = code === 0 ? NativeSnapshot.parseEditorInput(output, context.revision) : null
    if (!value || !nativeEditorFence(context) || nativePending) {
      nativeEditorDraft = null
      nativeEditorCode = "unavailable"
      nativeEditorAttention()
      return
    }
    context.name = value.name
    context.seed = value.input
    context.input = value.input
    nativeEditorDraft = context
    reopenNativeEditor()
  }

  function reopenNativeEditor() {
    var draft = nativeEditorDraft
    if (!draft || nativeEditorRunning || nativePending) return false
    // Reopening is local recovery only. Saving below still requires the
    // original fence, and unresolved outcomes never create another mutation.
    _nativeEditorSeed = draft.input
    nativeEditorCode = ""
    nativeEditorProcess = nativeEditorComponent.createObject(root, {
      command:["bash", backendPath, "native-profile-editor"], context:draft, stdinEnabled:true})
    if (!nativeEditorProcess) { _nativeEditorSeed = ""; nativeEditorCode = "unavailable"; nativeEditorAttention(); return false }
    nativeEditorProcess.running = true
    return true
  }

  function discardNativeEditor() {
    if (nativeEditorRunning || nativeActionRunning || nativePending) return false
    nativeEditorDraft = null
    _nativeEditorSeed = ""
    nativeEditorCode = ""
    return true
  }

  function finishNativeEditor(context, code, output, error) {
    _nativeEditorSeed = ""
    if (!nativeEditorContextCurrent(context)) return
    context = nativeEditorDraft
    if (code === 3) {
      if (context.input !== context.seed || context.unresolved) {
        nativeEditorCode = context.unresolved ? "unknown" : nativeEditorFence(context) ? "rejected" : "stale"
        nativeEditorAttention()
      } else {
        nativeEditorDraft = null
        nativeEditorCode = ""
        editFinished()
      }
      return
    }
    if (code !== 0 || !NativeSnapshot.editorText(output, 65536)) {
      nativeEditorCode = String(error || "").trim() === "Profile editor unavailable: install zenity" ? "missing" : "unavailable"
      nativeEditorAttention()
      return
    }
    context.input = output
    nativeEditorDraft = context
    if (context.unresolved) { nativeEditorCode = "unknown"; nativeEditorAttention(); return }
    if (output === context.seed) { nativeEditorDraft = null; nativeEditorCode = ""; editFinished(); return }
    if (!NativeSnapshot.editorText(output, 32768) || output === "") { nativeEditorCode = "rejected"; nativeEditorAttention(); return }
    if (!nativeEditorFence(context) || !nativeCanAct) { nativeEditorCode = "stale"; nativeEditorAttention(); return }
    var operation = "qml-" + Date.now().toString(36) + "-" + (++_nativeOperationSerial).toString(36) + "-" + Math.floor(Math.random() * 0x100000000).toString(36)
    var args = ["bash", backendPath, "native-profile-replace", context.instanceId, String(context.revision), operation]
    nativePending = {instanceId:context.instanceId, revision:context.revision, operationId:operation,
      action:"profile-replace", command:args, input:context.profileId + "\n" + context.name + "\n" + output}
    beginNativeProfileLifecycleTransition("profile-replace", context.profileId)
    nativeOutcomeUnknown = false
    nativeActionCode = ""
    nativeActionProcess.command = args
    nativeActionProcess.stdinEnabled = true
    nativeActionProcess.running = true
    nativeEditorAttention()
  }

  function finishNativeEditorAction(result, unknown) {
    if (!nativePending || nativePending.action !== "profile-replace" || !nativeEditorDraft) return
    if (unknown) {
      nativeEditorDraft.unresolved = true
      nativeEditorCode = "unknown"
    } else if (result.ok) {
      nativeEditorDraft = null
      nativeEditorCode = ""
      editFinished()
    } else {
      nativeEditorDraft.unresolved = false
      nativeEditorCode = "rejected"
    }
  }

  function refreshNativeObservation() {
    if (!nativeOwner || nativeRuntimeUnavailable
        || (nativeRuntimeRefreshing && (!nativeSnapshot || nativeSnapshotFailed))
        || nativeActionRunning || nativeObservationProcess.running) return false
    nativeObservationProcess.availabilityGeneration = nativeAvailabilityGeneration
    nativeObservationProcess.running = true
    return true
  }

  function requestNativeAction(action, profileId, mode) {
    if (["connect", "disconnect", "mode", "onboarding-complete"].indexOf(action) < 0) return false
    if (action === "disconnect" && nativePending && nativePending.action === "connect")
      return requestNativeTargetedStop()
    if (!(action === "disconnect" ? nativeCanStop : nativeCanAct)) return false
    if ((action === "connect" || action === "mode") && ["rule", "global", "direct"].indexOf(mode) < 0) return false
    if (action === "connect" && !nativeSnapshot.profiles.some(function(p) { return p.id === profileId && !p.missing && !p.compatibilityIssue })) return false
    var context = action === "disconnect" && (!nativeSnapshot || nativeSnapshotFailed)
      ? nativeObservation : nativeSnapshot
    nativeRefusalVerificationTimeout.stop()
    nativeRefusalVerification = null
    // A new accepted connection command must not inherit a completed
    // subscription banner. Keep an open editor's feedback and unresolved
    // operations intact; admission above still fences all mutations.
    if (nativeSubscriptionDraft === null) nativeSubscriptionCode = ""
    var operation = "qml-" + Date.now().toString(36) + "-" + (++_nativeOperationSerial).toString(36) + "-" + Math.floor(Math.random() * 0x100000000).toString(36)
    var args = ["bash", backendPath, "native-" + action, context.instanceId, String(context.revision), operation]
    if (action === "connect") args.push(profileId, mode)
    else if (action === "mode") args.push(mode)
    nativePending = {instanceId:context.instanceId, revision:context.revision,
      operationId:operation, action:action, command:args}
    if (action === "connect" || action === "disconnect") {
      var prior = NativePresentation.project(nativeSnapshot, nativeObservation, false, null, false)
      nativeConnectionTransition = {instanceId:context.instanceId, revision:context.revision,
        action:action, profileId:profileId,
        switchingProfile:action === "connect" && prior.connected && prior.activeId !== profileId}
      nativeConnectionTransitionTimeout.stop()
    }
    if (action === "mode") nativeModeTransition = {instanceId:nativeSnapshot.instanceId,
      revision:nativeSnapshot.revision, targetMode:mode, operationId:operation}
    nativeActionCode = ""
    nativeOutcomeUnknown = false
    nativeActionProcess.command = args
    nativeActionProcess.running = true
    return true
  }

  function requestNativeTargetedStop() {
    if (!nativeCanTargetedStop) return false
    var original = nativePending
    var operation = "stop-" + Date.now().toString(36) + "-" + (++_nativeOperationSerial).toString(36) + "-" + Math.floor(Math.random() * 0x100000000).toString(36)
    nativeStopAttempt = {instanceId:original.instanceId, revision:original.revision,
      operationId:operation, targetOperationId:original.operationId, state:"sending"}
    nativeStopProcess.command = ["bash", backendPath, "native-disconnect", original.instanceId,
      String(original.revision), operation, original.operationId]
    nativeStopProcess.running = true
    return true
  }

  function finishNativeTargetedStop(exitCode, raw) {
    var attempt = nativeStopAttempt
    if (!attempt || !nativePending || nativePending.action !== "connect"
        || attempt.targetOperationId !== nativePending.operationId
        || attempt.instanceId !== nativePending.instanceId || attempt.revision !== nativePending.revision) return
    var result = NativeSnapshot.parseStopAdmission(raw, attempt)
    var state = exitCode === 74 ? "refused"
      : !result || exitCode === 73 || (result.accepted && exitCode !== 0) || result.code === "daemon_restarting" ? "unknown"
      : result.accepted ? "accepted" : "refused"
    nativeStopAttempt = {instanceId:attempt.instanceId, revision:attempt.revision,
      operationId:attempt.operationId, targetOperationId:attempt.targetOperationId, state:state}
  }

  function reconcileNativeAction() {
    if (!nativeOwner || !nativePending || nativeActionRunning) return false
    // An unconfirmed Stop need not have reached an admitted Connect. Do not
    // send a request that could start that connection for the first time.
    if (nativePending.action === "connect" && nativeStopAttempt && nativeStopAttempt.state !== "accepted") return false
    // Explicit retry carries identical instance/revision/operation and payload.
    nativeActionProcess.command = nativePending.command
    nativeActionProcess.stdinEnabled = typeof nativePending.input === "string"
    nativeActionProcess.running = true
    return true
  }

  function beginNativeProfileLifecycleTransition(action, profileId) {
    // Rename/replace of the active profile quiesces and recovers the core;
    // deleting it disconnects. Inactive edits and favorites are store-only.
    if (["profile-rename", "profile-replace", "profile-delete"].indexOf(action) < 0
        || !nativeSnapshot.desired.connected || nativeSnapshot.desired.profileId !== profileId) return
    nativeConnectionTransition = {instanceId:nativeSnapshot.instanceId, revision:nativeSnapshot.revision,
      action:action, profileId:profileId, switchingProfile:false}
    nativeConnectionTransitionTimeout.stop()
  }

  function requestNativeProfileAction(action, profileId, value) {
    if (!nativeCanAct || ["profile-rename", "profile-favorite", "profile-delete"].indexOf(action) < 0) return false
    var profile = nativeSnapshot.profiles.find(function(p) { return p.id === profileId })
    if (!profile || (action !== "profile-favorite" && profile.subscriptionId !== "")) return false
    var input = profileId
    if (action === "profile-rename") {
      if (typeof value !== "string" || !isValidName(value) || /[\r\n]/.test(value)) return false
      input += "\n" + value
    } else if (action === "profile-favorite") {
      if (typeof value !== "boolean") return false
      input += "\n" + (value ? "on" : "off")
    }
    var operation = "qml-" + Date.now().toString(36) + "-" + (++_nativeOperationSerial).toString(36) + "-" + Math.floor(Math.random() * 0x100000000).toString(36)
    var args = ["bash", backendPath, "native-" + action, nativeSnapshot.instanceId, String(nativeSnapshot.revision), operation]
    // Private input survives only while an exact retry is possible; never argv.
    nativePending = {instanceId:nativeSnapshot.instanceId, revision:nativeSnapshot.revision,
      operationId:operation, action:action, command:args, input:input}
    beginNativeProfileLifecycleTransition(action, profileId)
    nativeActionCode = ""
    nativeOutcomeUnknown = false
    nativeActionProcess.command = args
    nativeActionProcess.stdinEnabled = true
    nativeActionProcess.running = true
    return true
  }

  function acceptRefreshedNativeState() {
    if (!nativeFactsCurrent || nativeActionRunning || !nativeOutcomeUnknown) return false
    // Human acknowledgement does not claim the old operation succeeded/failed.
    nativePending = null
    nativeStopAttempt = null
    nativeOutcomeUnknown = false
    nativeActionCode = ""
    return true
  }

  function enterNativeReadOnly() {
    nativeOwner = true
    profiles = []
    subscriptions = []
    _prevActive = ({})
    _dropQueue = []
    _markQueue = []
    _pendingSaveUuid = ""
    _editRetryUuid = ""
    exitIpDelay.stop()
    editRetryTimer.stop()
  }

  function rejectNativeAction() {
    return rejectAction("Native frontend is read-only; live health is unavailable", "capability_unavailable")
  }

  readonly property string backendPath: String(Qt.resolvedUrl("../backend.sh")).replace(/^file:\/\//, "")

  // Local profiles as {uuid, name, protocol, active}. Mutating actions address the
  // generated id, never the display label.
  property var profiles: []
  // Public subscription metadata only. Bearer URLs are intentionally absent
  // from the status protocol and loaded through a one-shot editor pipe.
  property var subscriptions: []
  property string subscriptionStatus: ""
  property string subscriptionError: ""
  // Ephemeral endpoint reachability, keyed by profile UUID. Results are not
  // persisted: a latency number goes stale quickly and must never become a
  // hidden reason to choose a server on the user's next login.
  property var profileProbes: ({})
  // Session-only completion times let the UI distinguish fresh measurements
  // from numbers that have been sitting in an open panel for a while.
  property var subscriptionProbeTimes: ({})
  property string probingSubscriptionUuid: ""
  property int probeElapsedSeconds: 0
  property int probeCompletedCount: 0
  property int probeTotalCount: 0
  property double _probeStartedAt: 0
  property bool _probeCancelRequested: false
  property bool _probeSawComplete: false
  property bool _probeStreamValid: true
  property var _probeSeenIds: ({})
  property var _probeSummary: ({ tested: 0, unavailable: 0, unresolved: 0 })
  property string _probeName: ""
  readonly property bool probingProfiles: probeProcess.running
  readonly property bool subscriptionEditorLoading: subscriptionUrlProcess.running
  signal subscriptionUrlReady(string uuid, string url)
  property bool nativeRoutingToolsVisible: false
  property string nativeRoutingErrorCode: ""
  signal nativeRoutingRuleAdded(string operationId)
  property var _nativeRoutingRead: null
  property int _nativeRoutingGeneration: 0
  property var _nativeRulesFence: null
  property var _nativeRouteFence: null
  readonly property bool nativeRoutingBusy: _nativeRoutingRead !== null || nativePending !== null
  onNativeRoutingToolsVisibleChanged: {
    clearNativeRouting()
    if (!nativeRoutingToolsVisible && _nativeRoutingRead !== null) { _nativeRoutingRead.input = ""; _nativeRoutingRead.running = false }
    if (nativeRoutingToolsVisible && nativeOwner) loadCustomRules()
  }

  function clearNativeRouting() {
    _nativeRoutingGeneration++
    customRules = []
    routeCheckResult = null
    _nativeRulesFence = null
    _nativeRouteFence = null
    nativeRoutingErrorCode = ""
  }

  function nativeRoutingCurrent(context) {
    return !!(context && nativeOwner && nativeRoutingToolsVisible && nativeFactsCurrent
      && context.generation === _nativeRoutingGeneration && context.instanceId === nativeSnapshot.instanceId
      && context.revision === nativeSnapshot.revision)
  }

  function startNativeRoutingRead(kind, input) {
    if (!nativeRoutingToolsVisible || !nativeFactsCurrent || nativeRoutingBusy) return false
    nativeRoutingErrorCode = ""
    if (kind === "check") routeCheckResult = null
    var context = {kind:kind, generation:_nativeRoutingGeneration, instanceId:nativeSnapshot.instanceId, revision:nativeSnapshot.revision}
    _nativeRoutingRead = nativeRoutingReadComponent.createObject(root, {
      command:["bash", backendPath, kind === "rules" ? "native-routing-rules" : "native-routing-check"],
      context:context, input:input || "", stdinEnabled:kind === "check"})
    if (!_nativeRoutingRead) { nativeRoutingErrorCode = "error.capability_unavailable"; return false }
    _nativeRoutingRead.running = true
    return true
  }

  function finishNativeRoutingRead(context, code, output) {
    if (!nativeRoutingCurrent(context)) return
    var result = code === 0 ? (context.kind === "rules" ? NativeSnapshot.parseCustomRules(output, context.revision)
      : NativeSnapshot.parseRouteCheck(output, context.revision)) : null
    if (result === null) { nativeRoutingErrorCode = "error.capability_unavailable"; return }
    if (context.kind === "rules") { customRules = result; _nativeRulesFence = context }
    else { routeCheckResult = result; _nativeRouteFence = context }
  }

  function requestNativeRoutingAction(action, input) {
    if (!nativeCanAct || nativeRoutingBusy) return false
    if (["routing-preset", "custom-rule-add", "custom-rule-delete"].indexOf(action) < 0) return false
    var operation = "qml-" + Date.now().toString(36) + "-" + (++_nativeOperationSerial).toString(36) + "-" + Math.floor(Math.random() * 0x100000000).toString(36)
    var args = ["bash", backendPath, "native-" + action, nativeSnapshot.instanceId, String(nativeSnapshot.revision), operation]
    nativePending = {instanceId:nativeSnapshot.instanceId, revision:nativeSnapshot.revision,
      operationId:operation, action:action, command:args, input:input}
    clearNativeRouting()
    nativeActionCode = ""
    nativeOutcomeUnknown = false
    nativeActionProcess.command = args
    nativeActionProcess.stdinEnabled = true
    nativeActionProcess.running = true
    return true
  }

  function finishNativeRoutingAction(result, unknown) {
    if (!nativePending || ["routing-preset", "custom-rule-add", "custom-rule-delete"].indexOf(nativePending.action) < 0) return
    nativeRoutingErrorCode = unknown ? "error.daemon_restarting" : result.ok ? ""
      : ["invalid_argument", "conflict", "busy", "not_found", "permission_denied", "manual_recovery_required", "transition_failed_restored"].indexOf(result.code) >= 0
        ? "error." + result.code : "error.capability_unavailable"
    if (!unknown && result.ok && nativePending.action === "custom-rule-add")
      nativeRoutingRuleAdded(nativePending.operationId)
  }

  property var customRules: []
  property string routingToolStatus: ""
  property string routingToolError: ""
  property var routeCheckResult: null
  readonly property bool routingToolsLoading: customRulesProcess.running || (_nativeRoutingRead !== null && _nativeRoutingRead.context.kind === "rules")
  readonly property bool routeChecking: routeCheckProcess.running || (_nativeRoutingRead !== null && _nativeRoutingRead.context.kind === "check")
  property string _routeCheckInput: ""
  // Names of the profiles currently active
  readonly property var activeNames: {
    var out = []
    for (var i = 0; i < profiles.length; i++) {
      if (profiles[i].active) out.push(profiles[i].name)
    }
    return out
  }
  readonly property bool active: activeNames.length > 0
  readonly property int managedProfileCount: {
    var count = 0
    for (var i = 0; i < profiles.length; i++) {
      if (profiles[i].managed) count++
    }
    return count
  }
  readonly property int favoriteProfileCount: {
    var count = 0
    for (var i = 0; i < profiles.length; i++) {
      if (profiles[i].favorite) count++
    }
    return count
  }
  readonly property double latestSubscriptionUpdatedAt: {
    var latest = 0
    for (var i = 0; i < subscriptions.length; i++)
      latest = Math.max(latest, Number(subscriptions[i].updatedAt) || 0)
    return latest
  }
  // UUID of the most recently connected profile, persisted across restarts
  // so the hero toggle reconnects what you actually used last. A UUID, not
  // a name: with duplicate names a name would resolve to the wrong profile.
  property string lastUuid: ""
  property string actionStatus: ""
  property string lastError: ""
  readonly property bool pickingFile: pickerProcess.running
  readonly property bool readingClipboard: clipboardProcess.running
  readonly property bool editing: editProcess.running
  readonly property bool importSourceBusy: pickingFile || readingClipboard || importPreviewLoading
  readonly property bool exporting: exportProcess.running
  readonly property bool importPreviewLoading: previewProcess.running
  property var importPreview: ({})
  readonly property bool diagnosticsExporting: diagnosticsProcess.running
  property string diagnosticsStatus: ""
  // Live Mihomo data is deliberately page-scoped. It never contributes to
  // lastError, so a controller/API problem cannot turn a healthy VPN shield
  // into a fatal-looking bar state.
  property bool diagnosticsPageVisible: false
  readonly property bool advancedDiagnosticsLoading: advancedDiagnosticsProcess.running || _nativeDiagnosticsProcess !== null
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
  readonly property int loadedRefreshableProviderCount: {
    var count = 0
    for (var i = 0; i < loadedRuleProviders.length; i++)
      if (loadedRuleProviders[i].refreshable) count++
    return count
  }
  property double advancedDiagnosticsLoadedAt: 0
  readonly property bool copying: copyProcess.running
  readonly property bool messageDismissible:
    lastError !== "" && actionStatus === "" ||
    actionStatus !== "" && actionStatus === _transientActionStatus
  // Public action methods return true only after they actually started work.
  // IPC uses actionRejection to avoid acknowledging a request that a busy
  // widget would otherwise quietly discard.
  property string actionRejection: ""
  // Repeated backend failures back off exponentially instead of spawning a
  // new process at the normal cadence forever. A manual refresh remains
  // available, and one success restores the configured interval.
  property int statusFailureCount: 0
  property bool panelVisible: false
  onPanelVisibleChanged: {
    if (!panelVisible) clearNativeSubscriptionUsage()
    if (panelVisible) refreshNativeAppAvailability()
    if (!panelVisible) {
      clearNativeTest()
      _nativeDesktopGeneration++
      nativeDesktopCapabilities = null
      if (_nativeDesktopRead) _nativeDesktopRead.running = false
    }
    _nativeSupportGeneration++
    nativeSupportStatus = ""
    if (_nativeSupportRead) _nativeSupportRead.running = false
  }
  readonly property int statusBaseIntervalSec:
    panelVisible ? refreshIntervalSec : Math.max(30, refreshIntervalSec)
  readonly property int statusPollIntervalMs:
    statusBaseIntervalSec * 1000 * Math.pow(2, Math.min(statusFailureCount, 5))

  readonly property bool busy: controlProcess.running
  readonly property bool statusProcessRunning: statusProcess.running
  // Structured from the exact generated config while connected, or from the
  // template that the next connection will use while disconnected. "Rule" by
  // itself is not enough: five LAN exceptions and forty remote rule sets both
  // have that mode while producing very different routes.
  property var routing: ({
    mode: "unknown",
    source: "unknown",
    preset: "",
    configured: false,
    ruleCount: 0,
    providerCount: 0,
    customRuleCount: 0,
    rulesUpdatedAt: 0,
    ruleUpdateAvailable: false
  })
  property var coreSetup: ({ installed: false, tunReady: false, path: "" })
  property bool nativeCoreSetupVisible: false
  property var nativeCoreSetupFacts: null
  property string nativeCoreSetupStatus: ""
  property var _nativeCoreSetupRead: null
  property int _nativeCoreSetupGeneration: 0
  readonly property bool nativeCoreSetupBusy: _nativeCoreSetupRead !== null
  onNativeCoreSetupVisibleChanged: {
    _nativeCoreSetupGeneration++
    nativeCoreSetupFacts = null
    nativeCoreSetupStatus = ""
    if (nativeCoreSetupVisible) refreshNativeCoreSetup()
  }
  function refreshNativeCoreSetup() {
    if (!nativeOwner || !nativeCoreSetupVisible || _nativeCoreSetupRead !== null) return false
    nativeCoreSetupFacts = null
    nativeCoreSetupStatus = "loading"
    _nativeCoreSetupRead = nativeCoreSetupComponent.createObject(root, {
      generation:_nativeCoreSetupGeneration, command:["bash", backendPath, "native-core-readiness"]})
    if (_nativeCoreSetupRead === null) { nativeCoreSetupStatus = "failed"; return false }
    _nativeCoreSetupRead.running = true
    return true
  }
  function finishNativeCoreSetup(process, code, output) {
    _nativeCoreSetupRead = null
    try {
      if (!nativeOwner || !nativeCoreSetupVisible) return
      if (process.generation !== _nativeCoreSetupGeneration) { refreshNativeCoreSetup(); return }
      nativeCoreSetupFacts = code === 0 ? NativeSnapshot.parseCoreSetupFacts(output) : null
      nativeCoreSetupStatus = nativeCoreSetupFacts === null ? "failed" : ""
    } finally { process.destroy() }
  }
  // Explicit provider read only. No on-open/poll/selection request or retry.
  property string nativeUsageSubscriptionId: ""
  property var nativeSubscriptionUsage: null
  property string nativeSubscriptionUsageStatus: ""
  property var _nativeUsageRead: null
  property var _nativeUsageContext: null
  property int _nativeUsageGeneration: 0
  readonly property bool nativeSubscriptionUsageBusy: _nativeUsageRead !== null
  readonly property bool nativeSubscriptionUsageEligible: panelVisible && nativeCanAct
    && !nativeOutcomeUnknown && !nativeActionRunning
  onNativeSubscriptionUsageEligibleChanged: if (!nativeSubscriptionUsageEligible) clearNativeSubscriptionUsage()
  onNativeUsageSubscriptionIdChanged: clearNativeSubscriptionUsage()
  function clearNativeSubscriptionUsage() {
    _nativeUsageGeneration++
    _nativeUsageContext = null
    nativeSubscriptionUsage = null
    nativeSubscriptionUsageStatus = ""
  }
  function nativeSubscriptionUsageCurrent(context) {
    // QML dynamic Process properties may copy JS objects. The process handle
    // and these sealed value fences, not JS reference identity, bind its reply.
    return context !== null && _nativeUsageContext !== null && panelVisible && nativeCanAct
      && context.id === _nativeUsageContext.id && context.generation === _nativeUsageContext.generation
      && context.instanceId === _nativeUsageContext.instanceId && context.revision === _nativeUsageContext.revision
      && !nativeOutcomeUnknown && !nativeActionRunning
      && context.generation === _nativeUsageGeneration && nativeUsageSubscriptionId === context.id
      && nativeSnapshot.instanceId === context.instanceId && nativeSnapshot.revision === context.revision
      && nativeSnapshot.subscriptions.some(function(s) { return s.id === context.id })
  }
  function requestNativeSubscriptionUsage() {
    if (!panelVisible || !nativeCanAct || nativeOutcomeUnknown || nativeActionRunning
        || !NativeSnapshot.id(nativeUsageSubscriptionId, false) || _nativeUsageRead !== null) return false
    clearNativeSubscriptionUsage()
    var context = {id:nativeUsageSubscriptionId, instanceId:nativeSnapshot.instanceId,
      revision:nativeSnapshot.revision, generation:_nativeUsageGeneration}
    _nativeUsageContext = context
    if (!nativeSubscriptionUsageCurrent(context)) { clearNativeSubscriptionUsage(); return false }
    nativeSubscriptionUsageStatus = "loading"
    _nativeUsageRead = nativeSubscriptionUsageComponent.createObject(root, {
      context:context, command:["bash", backendPath, "native-subscription-usage", context.id]})
    if (_nativeUsageRead === null) { nativeSubscriptionUsageStatus = "failed"; return false }
    _nativeUsageRead.running = true
    return true
  }
  function finishNativeSubscriptionUsage(process, code, output) {
    try {
      if (_nativeUsageRead !== process) return
      _nativeUsageRead = null
      if (!nativeSubscriptionUsageCurrent(process.context)) return
      var result = code === 0 ? SubscriptionUsage.parse(output, process.context) : null
      nativeSubscriptionUsage = result && result.status === "reported" ? result : null
      nativeSubscriptionUsageStatus = result ? result.status : "failed"
    } finally { process.destroy() }
  }
  Component {
    id: nativeSubscriptionUsageComponent
    Process {
      id: process
      property var context
      property bool timedOut: false
      stdout: StdioCollector { id: output; waitForEnd: true }
      // Consume/discard stderr with this child; never forward it to UI/logs.
      stderr: StdioCollector { waitForEnd: true }
      property Timer watchdog: Timer {
        interval: 6000; running: process.running
        onTriggered: { process.timedOut = true; process.running = false }
      }
      onExited: function(code) { root.finishNativeSubscriptionUsage(process, timedOut ? -1 : code, output.text) }
    }
  }
  property string nativeDetailsProfileId: ""
  property var nativeProfileDetails: null
  property string nativeProfileDetailsStatus: ""
  property var _nativeDetailsRead: null
  property int _nativeDetailsGeneration: 0
  property var _nativeDetailsContext: null
  readonly property bool nativeProfileDetailsBusy: _nativeDetailsRead !== null
  onNativeDetailsProfileIdChanged: {
    clearNativeProfileDetails()
    if (nativeDetailsProfileId !== "") refreshNativeProfileDetails()
  }
  function clearNativeProfileDetails() {
    _nativeDetailsGeneration++
    nativeProfileDetails = null
    nativeProfileDetailsStatus = ""
    _nativeDetailsContext = null
  }
  function nativeProfileDetailsCurrent(context) {
    return context !== null && nativeCanAct && context.generation === _nativeDetailsGeneration
      && nativeDetailsProfileId === context.id && nativeSnapshot.instanceId === context.instanceId
      && nativeSnapshot.revision === context.revision
      && nativeSnapshot.profiles.some(function(p) { return p.id === context.id && !p.compatibilityIssue })
  }
  function refreshNativeProfileDetails() {
    if (!nativeCanAct || nativeDetailsProfileId === "" || _nativeDetailsRead !== null) return false
    var context = {id:nativeDetailsProfileId, instanceId:nativeSnapshot.instanceId, revision:nativeSnapshot.revision, generation:_nativeDetailsGeneration}
    if (!nativeProfileDetailsCurrent(context)) return false
    nativeProfileDetails = null
    nativeProfileDetailsStatus = "loading"
    _nativeDetailsContext = context
    _nativeDetailsRead = nativeProfileDetailsComponent.createObject(root, {
      context:context, command:["bash", backendPath, "native-profile-details", context.id]})
    if (_nativeDetailsRead === null) { nativeProfileDetailsStatus = "failed"; return false }
    _nativeDetailsRead.running = true
    return true
  }
  function finishNativeProfileDetails(process, code, output) {
    _nativeDetailsRead = null
    try {
      if (!nativeProfileDetailsCurrent(process.context)) {
        if (nativeDetailsProfileId !== "") refreshNativeProfileDetails()
        return
      }
      nativeProfileDetails = code === 0 ? NativeSnapshot.parseProfileDetails(output, process.context.revision) : null
      nativeProfileDetailsStatus = nativeProfileDetails === null ? "failed" : ""
    } finally { process.destroy() }
  }
  property var filePicker: ({ available: false, provider: "" })
  property var desktopHelpers: ({
    configEditorAvailable: false,
    qrEncoderAvailable: false
  })
  // Stable local presentation code. It never contains a helper path, profile
  // value or backend stderr and lets the panel localize the recovery action.
  property string desktopHelperErrorCode: ""
  readonly property string configEditorMissingFallback:
    "Profile editing unavailable — install Zenity. Run “omarchy pkg add zenity”"
  property var startup: ({
    enabled: false,
    configured: true,
    target: "last",
    profileId: "",
    mode: "rule"
  })
  property bool onboardingComplete: true
  readonly property bool onboardingNeeded: !onboardingComplete
  readonly property string coreSetupLabel: !coreSetup.installed
    ? "Mihomo not installed" : (coreSetup.tunReady ? "Mihomo ready" : "TUN access required")
  readonly property var startupProfile: startup.target === "profile"
    ? findByUuid(startup.profileId) : toggleProfile
  readonly property string startupSummary: {
    if (!startup.enabled) return "Off"
    if (!startup.configured) return "On · review legacy login behavior"
    var target = startup.target === "last"
      ? "Last used server"
      : (startupProfile ? startupProfile.name : "Selected server unavailable")
    return target + " · " + (startup.mode === "global" ? "Full VPN" : "Routing")
  }
  readonly property var routingPresets: [
    {
      id: "roscomvpn-default",
      country: "Russia",
      name: "RoscomVPN Default",
      shortName: "Russia",
      summary: "RU/BY and selected local services direct · remaining traffic via VPN",
      source: "hydraponique/roscomvpn-routing",
      sourceUrl: "https://github.com/hydraponique/roscomvpn-routing"
    },
    {
      id: "china-cn-direct",
      country: "China",
      name: "CN Direct",
      shortName: "China",
      summary: "Mainland China and private networks direct · remaining traffic via VPN",
      source: "MetaCubeX/meta-rules-dat",
      sourceUrl: "https://github.com/MetaCubeX/meta-rules-dat"
    },
    {
      id: "iran-ir-direct",
      country: "Iran",
      name: "IR Direct",
      shortName: "Iran",
      summary: "Iran and private networks direct · remaining traffic via VPN",
      source: "Chocolate4U/Iran-clash-rules",
      sourceUrl: "https://github.com/Chocolate4U/Iran-clash-rules"
    }
  ]
  function routingPresetById(value) {
    var id = String(value || "")
    for (var i = 0; i < routingPresets.length; i++) {
      if (routingPresets[i].id === id) return routingPresets[i]
    }
    return null
  }
  readonly property var activeRoutingPreset: routingPresetById(routing.preset)
  readonly property bool routingPresetConfigured: routing.configured === true
  readonly property string routingModeLabel: {
    if (routing.mode === "rule") return "Rule"
    if (routing.mode === "global") return "Global"
    if (routing.mode === "direct") return "Direct"
    return "Unknown"
  }
  readonly property string routingSourceLabel: {
    if (activeRoutingPreset) return activeRoutingPreset.shortName
    if (routing.source === "roscomvpn") return "RoscomVPN"
    if (routing.source === "china") return "China"
    if (routing.source === "iran") return "Iran"
    if (routing.source === "custom") return "Custom"
    if (routing.source === "basic") return "Basic"
    if (routing.source === "none") return "No rules"
    return "Unavailable"
  }
  readonly property string routingTitle: routing.mode === "rule"
    ? routingSourceLabel + " · " + routingModeLabel
    : routingModeLabel
  readonly property string routingSummary: {
    if (routing.mode === "global") return "All traffic uses the VPN · rule sets ignored"
    if (routing.mode === "direct") return "VPN bypassed · rule sets ignored"
    if (routing.mode !== "rule") return "Could not read the effective routing policy"
    if (routing.source === "roscomvpn")
      return "RU/BY direct · selected services via VPN · " + routing.providerCount + " rule sets"
    if (routing.source === "china")
      return "Mainland China direct · remaining traffic via VPN · " + routing.providerCount + " rule sets"
    if (routing.source === "iran")
      return "Iran direct · remaining traffic via VPN · " + routing.providerCount + " rule sets"
    if (routing.source === "basic")
      return "Local networks direct · all internet via VPN · " + routing.ruleCount + " rules"
    if (routing.source === "custom")
      return routing.ruleCount + " rules · " + routing.providerCount + " remote rule sets"
    if (routing.source === "none") return "No rule list found · Mihomo fallback applies"
    return "Could not read the effective routing policy"
  }
  readonly property string routingPresetName: activeRoutingPreset
    ? activeRoutingPreset.name : routingSourceLabel
  readonly property string routingSourceName: activeRoutingPreset
    ? activeRoutingPreset.source : routingSourceLabel
  readonly property string routingSourceUrl: activeRoutingPreset
    ? activeRoutingPreset.sourceUrl : ""
  readonly property bool routingUnavailable: routing.mode === "unknown" || routing.source === "unknown"
  property var conflicts: []
  readonly property bool hasRoutingConflict: conflicts.length > 0
  readonly property string conflictSummary: conflicts.join(" · ")
  property int uptimeSeconds: 0
  readonly property string statusText: nativeOwner
    ? "Native frontend: live health unavailable (read-only)"
    : active
    ? "VPN: " + activeNames.join(", ") + " · " + routingTitle
    : "VPN disconnected · on connect: " + routingTitle
  // What toggle() would bring up: the last used profile if it still exists,
  // otherwise the first one. A pre-UUID state file holds a name, so a name
  // match is the fallback before giving up on the stored value.
  readonly property var toggleProfile: {
    var byName = null
    for (var i = 0; i < profiles.length; i++) {
      if (profiles[i].uuid === lastUuid) return profiles[i]
      if (byName === null && profiles[i].name === lastUuid) byName = profiles[i]
    }
    if (byName !== null) return byName
    return profiles.length > 0 ? profiles[0] : null
  }
  readonly property string toggleTarget: toggleProfile ? toggleProfile.name : ""

  readonly property int refreshIntervalSec: intSetting("refreshIntervalSec", 10, 2, 3600)
  readonly property bool showBarThroughput: boolSetting("showBarThroughput", false)
  readonly property bool showExitIp: boolSetting("showExitIp", true)

  // Supported backend behaviour is deliberately separate from presentation.
  // Buttons bind to these flags rather than assuming that every future core
  // or protocol can perform the same operations.
  property var capabilities: ({
    subscriptions: true,
    subscriptionSearch: true,
    routingModes: true,
    connectionTest: true,
    liveTraffic: true,
    trafficHistory: true,
    exitIp: showExitIp,
    conflictDetection: true,
    qr: true,
    trojanExperimental: true,
    hysteria2Experimental: true,
    tuicExperimental: true,
    protocols: ["vless", "trojan", "hysteria2", "tuic", "wireguard", "amneziawg"],
    core: "mihomo"
  })

  function supports(name) {
    if (nativeOwner) return false
    var key = String(name)
    if (key === "connectionTest") return capabilities[key] === true && pingHost !== ""
    if (key === "exitIp") return capabilities[key] === true && showExitIp
    return capabilities[key] === true
  }

  // Traffic sampling: byte counters from /sys for the active tunnels'
  // devices — readable without privilege. This is activity, not health:
  // A proxy profile has no connection state, and a tunnel that is silent is not
  // thereby broken. Sampled on a short timer only while the panel is open.
  // Persistent statistics have their own pending/read state. They never
  // occupy nativePending or hide ordinary Disconnect/Full Quit admission.
  property bool nativeStatisticsVisible: false
  property var nativeStatisticsFact: null
  property var nativeStatisticsPending: null
  property string nativeStatisticsError: ""
  property var _nativeStatisticsRead: null
  property int _nativeStatisticsGeneration: 0
  readonly property bool nativeStatisticsEligible: nativeOwner && nativeFactsCurrent && nativeStatisticsVisible && !nativeQuitting
  readonly property bool nativeStatisticsCurrent: nativeFactsCurrent && nativeStatisticsFact !== null && nativeStatisticsFact.available
    && nativeStatisticsFact.instanceId === nativeSnapshot.instanceId && nativeStatisticsFact.ownerRevision === nativeSnapshot.revision
  readonly property bool nativeCanSaveStatistics: nativeCanAct && !nativeActionRunning && !nativeOutcomeUnknown && !nativeBatchBusy
    && nativeStatisticsCurrent && nativeStatisticsPending === null
    && nativeStatisticsError !== "stats.unconfirmed" && !nativeSnapshot.desired.connected && nativeSnapshot.lastKnownActual === "disconnected"
    && NativePresentation.project(nativeSnapshot, nativeObservation, nativeSnapshotFailed, nativePending, nativeOutcomeUnknown).state === "disconnected"
  function statisticsContextCurrent(context) {
    return !!(context && nativeFactsCurrent && context.instanceId === nativeSnapshot.instanceId && context.revision === nativeSnapshot.revision)
  }
  onNativeStatisticsEligibleChanged: {
    _nativeStatisticsGeneration++
    nativeStatisticsFact = null
    if (_nativeStatisticsRead !== null) _nativeStatisticsRead.running = false
    if (nativeStatisticsEligible) readNativeStatistics(false)
  }
  function readNativeStatistics(acknowledge) {
    if (!nativeStatisticsEligible || _nativeStatisticsRead !== null || nativeStatisticsPending !== null) return false
    var context = {generation:_nativeStatisticsGeneration, instanceId:nativeSnapshot.instanceId,
      revision:nativeSnapshot.revision, acknowledge:!!acknowledge}
    _nativeStatisticsRead = nativeStatisticsComponent.createObject(root, {context:context,
      command:["bash", backendPath, "native-statistics-get"]})
    if (!_nativeStatisticsRead) { nativeStatisticsFact = null; return false }
    _nativeStatisticsRead.running = true
    return true
  }
  function requestNativeStatistics(action, reviewedRevision) {
    if (!nativeCanSaveStatistics || ["on", "off", "reset"].indexOf(action) < 0
        || reviewedRevision !== nativeStatisticsFact.revision) return false
    var operation = "qml-stats-" + Date.now().toString(36) + "-" + (++_nativeOperationSerial).toString(36)
    var context = {instanceId:nativeSnapshot.instanceId, revision:nativeSnapshot.revision, operationId:operation,
      action:action, statisticsRevision:reviewedRevision, enabled:nativeStatisticsFact.enabled}
    var command = ["bash", backendPath, action === "reset" ? "native-statistics-reset" : "native-statistics-configure",
      context.instanceId, String(context.revision), String(reviewedRevision), operation]
    if (action !== "reset") command.push(action)
    var process = nativeStatisticsComponent.createObject(root, {context:context, mutation:true, command:command})
    if (!process) { nativeStatisticsError = "stats.unavailable"; return false }
    _nativeStatisticsGeneration++
    if (_nativeStatisticsRead !== null) _nativeStatisticsRead.running = false
    nativeStatisticsError = ""
    nativeStatisticsPending = process
    process.running = true
    return true
  }
  function statisticsMutationMatches(value, context) {
    if (!value || !value.available) return false
    if (context.action === "reset")
      return value.revision === context.statisticsRevision + 1 && value.enabled === context.enabled
        && value.since > 0 && value.received === "0" && value.sent === "0" && !value.partial
    var enabled = context.action === "on"
    return ["on", "off"].indexOf(context.action) >= 0 && value.enabled === enabled
      && value.revision === context.statisticsRevision + (context.enabled === enabled ? 0 : 1)
  }
  function finishNativeStatistics(process, code, output) {
    if (process.mutation) {
      if (nativeStatisticsPending !== process) return false
      nativeStatisticsPending = null
      var parsed = code === 0 && statisticsContextCurrent(process.context) ? NativeSnapshot.parseStatistics(output, process.context) : null
      if (statisticsMutationMatches(parsed, process.context) && (!nativeStatisticsFact || !nativeStatisticsFact.available || nativeStatisticsFact.instanceId !== parsed.instanceId || parsed.revision >= nativeStatisticsFact.revision)) {
        nativeStatisticsFact = parsed; nativeStatisticsError = ""; return true
      }
      nativeStatisticsFact = null
      nativeStatisticsError = NativeSnapshot.statisticsError(output)
      return false
    }
    if (_nativeStatisticsRead !== process) return false
    _nativeStatisticsRead = null
    var context = process.context
    if (context.generation !== _nativeStatisticsGeneration || !nativeStatisticsEligible || !statisticsContextCurrent(context)) return false
    var value = code === 0 ? NativeSnapshot.parseStatistics(output, context) : null
    if (value && value.available && nativeStatisticsFact && nativeStatisticsFact.available && nativeStatisticsFact.instanceId === value.instanceId && value.revision < nativeStatisticsFact.revision) return false
    nativeStatisticsFact = value
    if (value && value.available && (context.acknowledge || nativeStatisticsError !== "stats.unconfirmed")) nativeStatisticsError = ""
    return !!value
  }
  Component {
    id: nativeStatisticsComponent
    Process {
      id: process
      property var context
      property bool mutation: false
      stdout: StdioCollector { id: output; waitForEnd: true }
      stderr: StdioCollector { waitForEnd: true }
      property Timer watchdog: Timer { interval: 6000; running: process.running; onTriggered: process.running = false }
      onExited: function(code) { try { root.finishNativeStatistics(process, code, output.text) } finally { process.destroy() } }
    }
  }
  Timer { interval: 2000; repeat: true; running: root.nativeStatisticsEligible; onTriggered: root.readNativeStatistics(false) }

  property bool trafficMonitoring: false
  property bool nativeTrafficMonitoring: false
  property var nativeTrafficSample: null
  property var nativeRxHistory: []
  property var nativeTxHistory: []
  property var _nativeTrafficRead: null
  property var _nativeTrafficFence: null
  property int _nativeTrafficGeneration: 0
  property double _nativeTrafficReceivedAt: 0
  property double _nativeTrafficClock: Date.now()
  readonly property bool nativeTrafficEligible: nativeOwner && nativeTrafficMonitoring && nativeFactsCurrent
    && nativeSnapshot.desired.connected && nativeSnapshot.lastKnownActual === "connected" && !nativePending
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
    return !!(context && nativeTrafficEligible && context.generation === _nativeTrafficGeneration
      && context.instanceId === nativeSnapshot.instanceId && context.revision === nativeSnapshot.revision)
  }

  function sampleNativeTraffic() {
    _nativeTrafficClock = Date.now()
    if (!nativeTrafficFresh && nativeTrafficSample !== null) clearNativeTraffic()
    if (!nativeTrafficEligible || _nativeTrafficRead !== null) return false
    var context = {generation:_nativeTrafficGeneration, instanceId:nativeSnapshot.instanceId, revision:nativeSnapshot.revision}
    _nativeTrafficRead = nativeTrafficComponent.createObject(root, {context:context, command:["bash", backendPath, "native-traffic"]})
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
    running: root.nativeTrafficEligible
    onTriggered: root.sampleNativeTraffic()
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
        root._nativeTrafficRead = null
        try { root.finishNativeTraffic(context, code, output.text) } finally { process.destroy() }
      }
    }
  }
  property bool nativePingMonitoring: false
  property var nativePingSamples: []
  property string nativePingStatus: ""
  property var _nativePingRead: null
  property var _nativePingFence: null
  property int _nativePingGeneration: 0
  property double _nativePingReceivedAt: 0
  property double _nativePingClock: Date.now()
  readonly property bool nativePingEligible: nativeOwner && nativePingMonitoring && nativeCanAct
    && nativeSnapshot.desired.connected && nativeSnapshot.lastKnownActual === "connected" && pingHost !== ""
  readonly property bool nativePingFresh: nativePingEligible && nativePingStatus === "observed"
    && nativePingSamples.length > 0 && _nativePingClock >= _nativePingReceivedAt
    && _nativePingClock - _nativePingReceivedAt <= 10000
  readonly property var nativePingSummary: NativeSnapshot.pingWindow(nativePingFresh ? nativePingSamples : [])

  function clearNativePing() {
    _nativePingGeneration++
    nativePingSamples = []; nativePingStatus = ""; _nativePingFence = null; _nativePingReceivedAt = 0
  }
  function nativePingCurrent(context) {
    return !!(context && nativePingEligible && context.generation === _nativePingGeneration
      && context.instanceId === nativeSnapshot.instanceId && context.revision === nativeSnapshot.revision
      && context.host === pingHost)
  }
  function sampleNativePing() {
    _nativePingClock = Date.now()
    if (nativePingSamples.length && (_nativePingClock < _nativePingReceivedAt || _nativePingClock - _nativePingReceivedAt > 10000)) clearNativePing()
    if (!nativePingEligible || _nativePingRead !== null) return false
    var context = {instanceId:nativeSnapshot.instanceId, revision:nativeSnapshot.revision,
      generation:_nativePingGeneration, host:pingHost}
    _nativePingFence = context
    nativePingStatus = nativePingSamples.length ? "observed" : "loading"
    _nativePingRead = nativePingComponent.createObject(root, {context:context,
      command:["bash", backendPath, "native-ping"], stdinEnabled:true})
    if (!_nativePingRead) { nativePingStatus = "unavailable"; return false }
    _nativePingRead.running = true
    return true
  }
  function testNativePing() {
    if (!nativePingEligible || (_nativePingRead !== null && !nativePingCurrent(_nativePingRead.context))) return false
    // A manual request joins the same current in-flight probe; never duplicate it.
    nativePingSamples = []; nativePingStatus = "loading"
    return _nativePingRead !== null || sampleNativePing()
  }
  function finishNativePing(context, code, output) {
    if (!nativePingCurrent(context)) return
    var result = code === 0 ? NativeSnapshot.parsePing(output, context) : null
    if (!result || !result.available) {
      // Unavailable is not packet loss; do not revive an older successful
      // window while the next request is pending.
      nativePingSamples = []; _nativePingReceivedAt = 0
      nativePingStatus = "unavailable"; return
    }
    var next = nativePingSamples.slice()
    next.push(result.value)
    while (next.length > 10) next.shift()
    nativePingSamples = next; nativePingStatus = "observed"
    _nativePingReceivedAt = Date.now(); _nativePingClock = _nativePingReceivedAt
  }
  onNativePingEligibleChanged: {
    clearNativePing()
    if (nativePingEligible) sampleNativePing()
  }
  onPingHostChanged: {
    clearNativePing()
    if (nativePingEligible) sampleNativePing()
  }
  Timer {
    interval: 3000
    repeat: true
    running: root.nativePingEligible
    onTriggered: root.sampleNativePing()
  }
  Component {
    id: nativePingComponent
    Process {
      id: process
      property var context
      onStarted: {
        if (root.nativePingCurrent(context)) write(context.host + "\n")
        stdinEnabled = false
      }
      stdout: StdioCollector { id: output; waitForEnd: true }
      stderr: StdioCollector { waitForEnd: true }
      property Timer watchdog: Timer { interval: 6000; running: process.running; onTriggered: process.running = false }
      onExited: function(code) {
        root._nativePingRead = null
        try { root.finishNativePing(context, code, output.text) } finally { process.destroy() }
      }
    }
  }
  property bool pingMonitoring: false
  // device -> {rx, tx, at, rxRate, txRate}. The raw counters double as
  // session totals come from Mihomo's TUN interface.
  property var traffic: ({})
  property var rxHistory: []
  property var txHistory: []
  readonly property int historyMaxPoints: 30
  readonly property string barThroughput: {
    if (nativeOwner) return nativeTrafficFresh && nativeTrafficSample.rated
      ? "↓" + fmtBytes(nativeTrafficSample.rxRate) + " ↑" + fmtBytes(nativeTrafficSample.txRate) : ""
    var t = trafficOf(primaryDevice)
    if (!trafficLive(t) || !t.rated) return ""
    return "↓" + fmtBytes(t.rxRate) + " ↑" + fmtBytes(t.txRate)
  }

  property string exitIp: ""
  property bool exitIpFetching: false
  property bool exitIpFailed: false
  property string _exitIpFor: ""
  property string _lastExitRoutingMode: ""

  readonly property var activeDevices: {
    var out = []
    for (var i = 0; i < profiles.length; i++) {
      if (profiles[i].active && profiles[i].ifname !== "") out.push(profiles[i].ifname)
    }
    return out
  }

  // The tunnel the detail grid describes — the first active profile in the
  // sorted list, which is also the one the hero names first. A profile can
  // run several at once; the rest keep their per-row traffic line, because
  // one endpoint, one address and one ping cannot describe two tunnels.
  readonly property var primaryProfile: {
    for (var i = 0; i < profiles.length; i++) {
      if (profiles[i].active) return profiles[i]
    }
    return null
  }
  readonly property string primaryUuid: primaryProfile ? primaryProfile.uuid : ""
  readonly property string primaryName: primaryProfile ? primaryProfile.name : ""
  readonly property string primaryDevice: primaryProfile ? primaryProfile.ifname : ""

  // Connection facts from `backend.sh details` — address, endpoint,
  // transport and SNI. Kept with the UUID they describe so a switch shows the
  // new tunnel's numbers or nothing at all, never the old tunnel's.
  property var details: ({})
  property string detailsUuid: ""
  readonly property bool hasDetails: detailsUuid !== "" && detailsUuid === primaryUuid

  function detail(key) {
    if (!hasDetails) return ""
    var value = details[String(key)]
    return value === undefined ? "" : String(value)
  }

  // Latency through the tunnel: ICMP bound to the TUN device, so a split
  // tunnel is measured on the path it actually routes. Unprivileged — ping
  // sockets are open to all users on Omarchy. Set pingHost to "" to switch
  // the probe off entirely.
  readonly property string pingHost: String(setting("pingHost", "1.1.1.1")).trim()
  // Rate, not health, again: a lost packet is a lost packet, not a warning
  // about the tunnel. Samples are ms, or -1 for a timeout.
  property var pingSamples: []
  // True only for a user-requested one-shot sample. The automatic monitor
  // uses the same bound probe, but never makes the hero action look busy.
  property bool _manualPingRequested: false
  readonly property bool testingConnection: _manualPingRequested
  readonly property bool hasPing: pingSamples.length > 0
  readonly property real pingLatency: {
    var total = 0
    var count = 0
    for (var i = 0; i < pingSamples.length; i++) {
      if (pingSamples[i] < 0) continue
      total += pingSamples[i]
      count++
    }
    return count > 0 ? total / count : -1
  }
  readonly property int pingLoss: {
    if (pingSamples.length === 0) return 0
    var lost = 0
    for (var i = 0; i < pingSamples.length; i++) {
      if (pingSamples[i] < 0) lost++
    }
    return Math.round(lost * 100 / pingSamples.length)
  }

  // The grid's static half — endpoint, address, routes — changes only when
  // the profile is edited, so it is fetched on a switch and on opening,
  // never on a timer. Both halves are dropped with the tunnel they describe:
  // showing the old numbers under a new name would be worse than "--".
  onPrimaryUuidChanged: {
    details = ({})
    detailsUuid = ""
    pingSamples = []
    _manualPingRequested = false
    rxHistory = []
    txHistory = []
    exitIp = ""
    exitIpFailed = false
    fetchDetails()
    exitIpDelay.restart()
  }

  onTrafficMonitoringChanged: {
    if (trafficMonitoring) fetchDetails()
    else {
      traffic = ({})
      rxHistory = []
      txHistory = []
    }
  }

  onPingMonitoringChanged: {
    if (pingMonitoring) fetchDetails()
    // A window's worth of stale samples would otherwise be the first thing
    // the panel shows on reopening.
    else {
      pingSamples = []
      _manualPingRequested = false
    }
  }

  onDiagnosticsPageVisibleChanged: {
    _advancedDiagnosticsGeneration++
    _advancedDiagnosticsRefreshPending = false
    advancedDiagnosticsErrorCode = ""
    advancedDiagnosticsError = ""
    if (diagnosticsPageVisible || nativeOwner) {
      loadedRules = []
      loadedRuleTotal = 0
      loadedRulesTruncated = false
      loadedRuleProviders = []
      loadedRuleProviderTotal = 0
      loadedRuleProvidersTruncated = false
      advancedDiagnosticsLoadedAt = 0
      if (diagnosticsPageVisible) refreshAdvancedDiagnostics()
    }
  }

  function setting(name, fallback) {
    var value = settings ? settings[name] : undefined
    return value === undefined || value === null ? fallback : value
  }

  function intSetting(name, fallback, min, max) {
    var n = parseInt(String(setting(name, fallback)), 10)
    if (!isFinite(n)) n = fallback
    if (n < min) n = min
    if (n > max) n = max
    return n
  }

  function boolSetting(name, fallback) {
    var value = setting(name, fallback)
    if (typeof value === "boolean") return value
    var text = String(value).toLowerCase()
    if (text === "true" || text === "1" || text === "yes") return true
    if (text === "false" || text === "0" || text === "no") return false
    return fallback
  }

  // QML Text defaults to AutoText. Public strings therefore pass through one
  // bounded plain-text boundary before any stock Omarchy component sees them.
  function plainText(value, maximum) {
    var limit = Math.max(0, Math.min(Number(maximum) || 256, 4096))
    var text = String(value === undefined || value === null ? "" : value)
      .replace(/[\u0000-\u001f\u007f]/g, " ")
      .replace(/\s+/g, " ").trim()
    if (text.length > limit) text = text.substring(0, Math.max(0, limit - 1)) + "…"
    // Keep stock AutoText labels from interpreting provider-controlled names.
    return text.replace(/&/g, "＆").replace(/</g, "‹").replace(/>/g, "›")
  }

  function rejectAction(reason, semanticCode) {
    desktopHelperErrorCode = String(semanticCode || "")
    actionRejection = String(reason)
    lastError = actionRejection
    return false
  }

  function clearMessage() {
    transientStatusTimer.stop()
    _transientActionStatus = ""
    actionStatus = ""
    lastError = ""
    desktopHelperErrorCode = ""
    _dropWarningText = ""
  }

  function showTransientStatus(message) {
    var value = String(message || "")
    lastError = ""
    desktopHelperErrorCode = ""
    actionStatus = value
    _transientActionStatus = value
    if (value !== "") transientStatusTimer.restart()
  }

  function refresh() {
    if (nativeActionRunning) return false
    // Timer and manual refreshes coalesce. This is not an operation failure:
    // recording it in lastError would make the bar urgent forever after a
    // normal timer overlap, but IPC can still return the rejection reason.
    if (statusProcess.running) {
      actionRejection = "a refresh is already running"
      return false
    }
    actionRejection = ""
    // The observation time for mark-active is when this snapshot is
    // *requested* — anything that happens while the poll runs or waits to
    // be parsed is "after the observation" and must keep its marker.
    _statusStartedAt = Date.now()
    _nativeStatusSettled = false
    statusProcess.availabilityGeneration = nativeAvailabilityGeneration
    statusProcess.running = true
    return true
  }

  // Control operations need a post-change snapshot, even if an earlier status
  // poll is in flight. Timers and manual refreshes deliberately do not queue:
  // otherwise a slow status command could keep polling forever.
  function refreshAfterChange() {
    if (statusProcess.running) {
      _refreshAfterStatus = true
      return false
    }
    return refresh()
  }

  function refreshAdvancedDiagnostics() {
    if (nativeOwner) return refreshNativeDiagnostics()
    if (!diagnosticsPageVisible) return false
    if (advancedDiagnosticsProcess.running) {
      // A re-open must get a fresh answer after the request from the previous
      // page lifetime exits. Repeated refresh clicks in one lifetime do not
      // queue another process.
      if (_advancedDiagnosticsRequestGeneration !== _advancedDiagnosticsGeneration)
        _advancedDiagnosticsRefreshPending = true
      return false
    }
    advancedDiagnosticsErrorCode = ""
    advancedDiagnosticsError = ""
    _advancedDiagnosticsRequestGeneration = _advancedDiagnosticsGeneration
    advancedDiagnosticsProcess.command = ["bash", backendPath, "advanced-diagnostics"]
    advancedDiagnosticsProcess.running = true
    return true
  }

  function refreshAdvancedDiagnosticsAfterChange() {
    if (!diagnosticsPageVisible) return false
    if (advancedDiagnosticsLoading) {
      _advancedDiagnosticsRefreshPending = true
      return false
    }
    return refreshAdvancedDiagnostics()
  }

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
    _nativeDiagnosticsProcess = nativeDiagnosticsComponent.createObject(root, {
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
      if (!value || !applyAdvancedDiagnostics(JSON.stringify(value))) {
        clearNativeDiagnosticsSample()
        advancedDiagnosticsErrorCode = "unavailable"
        advancedDiagnosticsError = "Diagnostic sample is unavailable"
      }
    }
    if (_advancedDiagnosticsRefreshPending && diagnosticsPageVisible) {
      _advancedDiagnosticsRefreshPending = false
      Qt.callLater(refreshAdvancedDiagnostics)
    }
  }

  function applyAdvancedDiagnostics(raw) {
    var text = String(raw || "")
    if (text.length === 0 || text.length > 393216) return false
    var payload
    try { payload = JSON.parse(text) } catch (error) { return false }
    if (!payload || payload.version !== 1 || !payload.rules || !payload.providers)
      return false
    var rules = payload.rules
    var providers = payload.providers
    if (!Array.isArray(rules.items) || rules.items.length > 2048
        || typeof rules.total !== "number" || typeof rules.shown !== "number"
        || !isFinite(rules.total) || Math.floor(rules.total) !== rules.total
        || rules.total < rules.items.length || rules.total > 65536
        || rules.shown !== rules.items.length
        || typeof rules.truncated !== "boolean"
        || !Array.isArray(providers.items) || providers.items.length > 256
        || typeof providers.total !== "number" || typeof providers.shown !== "number"
        || !isFinite(providers.total) || Math.floor(providers.total) !== providers.total
        || providers.total < providers.items.length
        || providers.total > 256
        || providers.shown !== providers.items.length
        || typeof providers.truncated !== "boolean") return false
    var nextRules = []
    for (var i = 0; i < rules.items.length; i++) {
      var rule = rules.items[i]
      if (!rule || typeof rule.type !== "string" || rule.type.length > 80
          || typeof rule.payload !== "string" || rule.payload.length > 512
          || ["VPN", "DIRECT", "REJECT"].indexOf(rule.target) < 0) return false
      nextRules.push({
        type: plainText(rule.type, 80), payload: plainText(rule.payload, 512),
        target: rule.target
      })
    }
    var nextProviders = []
    for (var p = 0; p < providers.items.length; p++) {
      var provider = providers.items[p]
      if (!provider || typeof provider.name !== "string" || provider.name.length > 160
          || typeof provider.behavior !== "string" || provider.behavior.length > 80
          || typeof provider.updatedAt !== "string" || provider.updatedAt.length > 80
          || typeof provider.ruleCount !== "number"
          || provider.ruleCount < -1 || provider.ruleCount > 1000000000
          || typeof provider.refreshable !== "boolean"
          || ["loaded", "empty", "unknown"].indexOf(provider.status) < 0) return false
      nextProviders.push({
        name: plainText(provider.name, 160),
        behavior: plainText(provider.behavior, 80),
        ruleCount: Math.floor(provider.ruleCount),
        updatedAt: plainText(provider.updatedAt, 80),
        status: provider.status,
        refreshable: provider.refreshable
      })
    }
    loadedRules = nextRules
    loadedRuleTotal = Math.floor(rules.total)
    loadedRulesTruncated = rules.truncated
    loadedRuleProviders = nextProviders
    loadedRuleProviderTotal = Math.floor(providers.total)
    loadedRuleProvidersTruncated = providers.truncated
    advancedDiagnosticsLoadedAt = Date.now()
    advancedDiagnosticsErrorCode = ""
    advancedDiagnosticsError = ""
    return true
  }

  function sampleTraffic() {
    if (nativeOwner) return rejectNativeAction()
    if (trafficProcess.running || activeDevices.length === 0) return
    trafficProcess.command = ["bash", "-c", trafficScript, "profile"].concat(activeDevices)
    trafficProcess.running = true
  }

  function fetchDetails() {
    if (nativeOwner) return rejectNativeAction()
    if (detailsProcess.running || primaryUuid === "") return
    _detailsFor = primaryUuid
    detailsProcess.command = ["bash", backendPath, "details", primaryUuid, primaryDevice]
    detailsProcess.running = true
  }

  function applyDetails(raw) {
    var payload
    try {
      payload = JSON.parse(String(raw || ""))
    } catch (error) {
      return false
    }
    if (!payload || payload.version !== 1
        || typeof payload.address !== "string" || typeof payload.server !== "string"
        || typeof payload.transport !== "string" || typeof payload.sni !== "string")
      return false
    details = {
      version: 1,
      address: plainText(payload.address, 128),
      server: plainText(payload.server, 320),
      transport: plainText(payload.transport, 160),
      sni: plainText(payload.sni, 253)
    }
    detailsUuid = _detailsFor
    return true
  }

  function samplePing() {
    if (nativeOwner) return rejectNativeAction()
    if (pingProcess.running || pingHost === "" || primaryDevice === "") return
    // Tagged with the tunnel it was sent for: a probe takes up to two
    // seconds, and a switch or a closing panel inside that window clears the
    // samples — the reply must not land in the window that replaced them.
    _pingFor = primaryUuid
    // The tunnel address is the fallback binding for kernels that refuse
    // SO_BINDTODEVICE to an unprivileged ping; without either, the probe
    // would measure the physical link and call it the tunnel's latency.
    pingProcess.command = ["bash", "-c", pingScript, "profile",
      primaryDevice, detail("address").split("/")[0], pingHost]
    pingProcess.running = true
  }

  function testActiveConnection() {
    if (nativeOwner) return rejectNativeAction()
    if (!active || primaryUuid === "" || primaryDevice === "" || pingHost === "")
      return false
    // A manual check starts a fresh window. If the regular three-second
    // sampler is already in flight, claim that exact tunnel-bound result
    // instead of launching a duplicate ping beside it.
    pingSamples = []
    _manualPingRequested = true
    if (!pingProcess.running) samplePing()
    refreshExitIp()
    return true
  }

  function parsePublicIp(raw) {
    var value = String(raw || "").trim()
    if (value.length < 3 || value.length > 45 || /[^0-9A-Fa-f:.]/.test(value)) return ""
    if (value.indexOf(":") >= 0)
      return /^[0-9A-Fa-f:]+$/.test(value) && value.indexOf(":::") < 0 ? value : ""
    var parts = value.split(".")
    if (parts.length !== 4) return ""
    for (var i = 0; i < parts.length; i++) {
      if (!/^\d{1,3}$/.test(parts[i]) || Number(parts[i]) > 255) return ""
    }
    return value
  }

  function refreshExitIp() {
    if (nativeOwner) return rejectNativeAction()
    if (!supports("exitIp") || !active || exitIpProcess.running) return false
    _exitIpFor = primaryUuid + "|" + routing.mode
    exitIpFetching = true
    exitIpFailed = false
    exitIpProcess.running = true
    return true
  }

  // -1 is a timeout, which counts as loss; a probe that could not run at all
  // (no ping binary, a rejected bind) samples nothing rather than reporting
  // a tunnel-shaped problem that is really a local one.
  function addPingSample(ms) {
    var next = pingSamples.slice()
    next.push(ms)
    while (next.length > 10) next.shift()
    pingSamples = next
  }

  function applyTraffic(raw) {
    var now = Date.now()
    var next = {}
    var lines = String(raw || "").split("\n")
    for (var i = 0; i < lines.length; i++) {
      var parts = lines[i].trim().split(/\s+/)
      if (parts.length !== 3) continue
      var dev = parts[0]
      var rx = Number(parts[1])
      var tx = Number(parts[2])
      if (!isFinite(rx) || !isFinite(tx)) continue
      var prev = traffic[dev]
      var dt = prev ? (now - prev.at) / 1000 : 0
      // A first sample, restarted counters (the interface was recreated
      // behind our back) or a gap left by a closed panel all make the delta
      // meaningless: keep the totals, hold the rate at zero for one tick.
      // `rated` marks a rate that was actually measured: the zero a first
      // sample carries means "no interval yet", and reporting that as
      // 0 B/s claims an idle tunnel on no evidence.
      if (!prev || rx < prev.rx || tx < prev.tx || dt <= 0 || dt > 30) {
        next[dev] = { rx: rx, tx: tx, at: now, rxRate: 0, txRate: 0, rated: false }
      } else {
        next[dev] = { rx: rx, tx: tx, at: now, rated: true,
          rxRate: (rx - prev.rx) / dt, txRate: (tx - prev.tx) / dt }
      }
    }
    // Wholesale replacement drops devices that vanished with their tunnels.
    traffic = next
    var primary = next[primaryDevice]
    if (primary && primary.rated) {
      var nextRx = rxHistory.slice()
      var nextTx = txHistory.slice()
      nextRx.push(Math.max(0, primary.rxRate))
      nextTx.push(Math.max(0, primary.txRate))
      while (nextRx.length > historyMaxPoints) nextRx.shift()
      while (nextTx.length > historyMaxPoints) nextTx.shift()
      rxHistory = nextRx
      txHistory = nextTx
    }
  }

  // Single-letter units and one decimal at most: the line has to share a
  // caption row with three action buttons, so every character counts.
  function fmtBytes(n) {
    var v = Number(n) || 0
    if (v < 1024) return Math.round(v) + "B"
    var units = ["K", "M", "G", "T"]
    for (var i = 0; i < units.length; i++) {
      v /= 1024
      if (v < 1024 || i === units.length - 1) break
    }
    return (v >= 100 ? v.toFixed(0) : v.toFixed(1)) + units[i]
  }

  // The detail grid has a column of its own to fill, so it gets the spaced,
  // two-letter units the rest of the shell uses — fmtBytes stays compact for
  // the row caption it shares with three buttons.
  function fmtSize(n) {
    var v = Number(n)
    if (!isFinite(v) || v < 0) v = 0
    if (v < 1024) return Math.round(v) + " B"
    if (v < 1048576) return (v / 1024).toFixed(1) + " KB"
    if (v < 1073741824) return (v / 1048576).toFixed(1) + " MB"
    return (v / 1073741824).toFixed(2) + " GB"
  }

  function fmtRate(n) {
    return fmtSize(n) + "/s"
  }

  function fmtPing(ms) {
    if (!hasPing) return "--"
    var v = Number(ms)
    if (!isFinite(v) || v < 0) return "Timeout"
    return v.toFixed(v > 0 && v < 10 ? 1 : 0) + " ms"
  }

  function fmtLoss(percent) {
    return hasPing ? String(percent) + "%" : "--"
  }

  // Live counters for one device, or zeros — the grid keeps its rows in
  // place from the moment a tunnel comes up, so it needs an answer before
  // the first sample lands.
  function trafficOf(dev) {
    var t = traffic[String(dev || "")]
    return t ? t : { rx: 0, tx: 0, at: 0, rxRate: 0, txRate: 0, rated: false }
  }

  // Sampling stops with the panel, so a stored sample is only worth printing
  // for as long as it can still be true. Past that the honest answer is
  // "--": zeros would claim a tunnel that has moved nothing, and the last
  // rate would claim traffic that stopped being measured minutes ago.
  readonly property int trafficStaleMs: 10000

  function trafficLive(t) {
    return !!t && t.at > 0 && (Date.now() - t.at) <= trafficStaleMs
  }

  function trafficTotal(dev, key) {
    var t = trafficOf(dev)
    return trafficLive(t) ? fmtSize(t[key]) : "--"
  }

  function trafficRate(dev, key) {
    var t = trafficOf(dev)
    return trafficLive(t) && t.rated ? fmtRate(t[key]) : "--"
  }

  // The panel's grid as one line, for scripts and for anyone who would
  // rather not open a popup to read six numbers.
  function detailsText() {
    if (!active) return "VPN disconnected"
    var parts = [primaryName]
    parts.push("routing=" + routingTitle + " (" + routingSummary + ")")
    parts.push("address=" + (detail("address") !== "" ? detail("address") : "--"))
    parts.push("server=" + (detail("server") !== "" ? detail("server") : "--"))
    parts.push("transport=" + (detail("transport") !== "" ? detail("transport") : "--"))
    parts.push("sni=" + (detail("sni") !== "" ? detail("sni") : "--"))
    // Counters are sampled only while the panel is open, so a headless
    // caller usually gets "--" here rather than a total from whenever it
    // was last looked at.
    parts.push("rx=" + trafficTotal(primaryDevice, "rx") + " (" + trafficRate(primaryDevice, "rxRate") + ")")
    parts.push("tx=" + trafficTotal(primaryDevice, "tx") + " (" + trafficRate(primaryDevice, "txRate") + ")")
    parts.push("ping=" + fmtPing(pingLatency) + " loss=" + fmtLoss(pingLoss))
    return parts.join(" · ")
  }

  // One caption line: current rate, then session totals. Empty until there
  // is something live to say — the row falls back to its plain state text,
  // which beats a line of stale numbers.
  function trafficLine(dev) {
    var t = traffic[String(dev || "")]
    if (!trafficLive(t)) return ""
    return "↓ " + fmtBytes(t.rxRate) + "/s ↑ " + fmtBytes(t.txRate) + "/s"
      + " · ↓ " + fmtBytes(t.rx) + " ↑ " + fmtBytes(t.tx)
  }

  // First profile with this name, or null. Only for the name-based entry
  // points (import replace, IPC), and only once countByName has ruled out
  // duplicates — with several matches the first one is the wrong answer as
  // often as the right one. Everything row-bound carries its own profile.
  function findByName(name) {
    var value = String(name || "")
    for (var i = 0; i < profiles.length; i++) {
      if ((profiles[i].rawName || profiles[i].name) === value) return profiles[i]
    }
    return null
  }

  function findByUuid(uuid) {
    var value = String(uuid || "")
    for (var i = 0; i < profiles.length; i++) {
      if (profiles[i].uuid === value) return profiles[i]
    }
    return null
  }

  // One resolver for every name-or-UUID IPC action. Keeping ambiguity rules
  // here prevents edit, rename, export and QR from drifting apart as the
  // profile model evolves.
  function resolveTarget(target) {
    var value = String(target || "")
    if (nativeOwner) {
      // Native metadata never populates the legacy profiles array. Resolve
      // explicit desktop actions from the same validated snapshot as the UI.
      // Do not echo unknown targets or enumerate IDs in public errors.
      if (!nativeCanAct || !nativeSnapshot || value.length === 0 || value.length > 160)
        return {profile:null, error:"native profile unavailable"}
      var exact = nativeSnapshot.profiles.find(function(p) { return p.id === value })
      var matches = exact ? [exact] : nativeSnapshot.profiles.filter(function(p) { return p.name === value })
      if (matches.length !== 1)
        return {profile:null, error:matches.length > 1 ? "ambiguous profile name; select by record ID" : "no such profile"}
      var nativeProfile = matches[0]
      return {profile:{uuid:nativeProfile.id, name:nativeProfile.name, favorite:nativeProfile.favorite,
        managed:nativeProfile.subscriptionId !== ""}, error:""}
    }
    var profile = findByUuid(value)
    if (profile) return { profile: profile, error: "" }
    var count = countByName(value)
    if (count === 0) return { profile: null, error: "no such profile: " + value }
    if (count > 1) {
      return {
        profile: null,
        error: "ambiguous name: " + value + " — use a UUID: " + uuidsForName(value).join(" ")
      }
    }
    return { profile: findByName(value), error: "" }
  }

  function countByName(name) {
    var value = String(name || "")
    if (nativeOwner) return nativeSnapshot ? nativeSnapshot.profiles.filter(function(p) { return p.name === value }).length : 0
    var n = 0
    for (var i = 0; i < profiles.length; i++) {
      if ((profiles[i].rawName || profiles[i].name) === value) n++
    }
    return n
  }

  function uuidsForName(name) {
    var value = String(name || "")
    var out = []
    for (var i = 0; i < profiles.length; i++) {
      if ((profiles[i].rawName || profiles[i].name) === value) out.push(profiles[i].uuid)
    }
    return out
  }

  function applyStatus(raw) {
    if (nativeRuntimeUnavailable) { runtimeInventoryRequested(); return false }
    var payload
    try {
      payload = JSON.parse(String(raw || ""))
    } catch (error) {
      return rejectStatus()
    }
    if (payload && payload.api === "omavless.control") {
      enterNativeReadOnly()
      var snapshot = NativeSnapshot.parse(String(raw), nativeSnapshot)
      if (!snapshot) { nativeSnapshotFailed = true; return false }
      nativeSnapshot = snapshot
      nativeSnapshotFailed = false
      Qt.callLater(refreshNativeObservation)
      lastError = ""
      _pollError = false
      return true
    }
    if (!payload || payload.version !== 1 || !Array.isArray(payload.profiles)
        || payload.profiles.length > 256) return rejectStatus()
    var featureSource = payload.capabilities
    var featureNames = ["subscriptions", "subscriptionSearch", "routingModes",
      "connectionTest", "liveTraffic", "trafficHistory", "exitIp",
      "conflictDetection", "qr", "trojanExperimental", "hysteria2Experimental",
      "tuicExperimental"]
    if (!featureSource || typeof featureSource.core !== "string"
        || featureSource.core.length > 32 || !Array.isArray(featureSource.protocols)
        || featureSource.protocols.length > 16)
      return rejectStatus()
    var featureMap = { core: plainText(featureSource.core, 32), protocols: [] }
    for (var f = 0; f < featureNames.length; f++) {
      if (typeof featureSource[featureNames[f]] !== "boolean") return rejectStatus()
      featureMap[featureNames[f]] = featureSource[featureNames[f]]
    }
    for (var fp = 0; fp < featureSource.protocols.length; fp++) {
      if (typeof featureSource.protocols[fp] !== "string"
          || featureSource.protocols[fp].length > 32) return rejectStatus()
      featureMap.protocols.push(plainText(featureSource.protocols[fp], 32))
    }
    var route = payload.routing
    if (!route || typeof route.mode !== "string" || typeof route.source !== "string"
        || typeof route.preset !== "string" || route.preset.length > 64
        || typeof route.configured !== "boolean"
        || typeof route.ruleCount !== "number" || typeof route.providerCount !== "number"
        || typeof route.customRuleCount !== "number"
        || typeof route.rulesUpdatedAt !== "number"
        || typeof route.ruleUpdateAvailable !== "boolean"
        || !isFinite(route.ruleCount) || !isFinite(route.providerCount)
        || !isFinite(route.customRuleCount) || !isFinite(route.rulesUpdatedAt)
        || route.ruleCount < 0 || route.providerCount < 0
        || route.customRuleCount < 0 || route.customRuleCount > 128
        || route.rulesUpdatedAt < 0)
      return rejectStatus()
    var setup = payload.coreSetup
    var picker = payload.filePicker
    var helpers = payload.desktopHelpers
    var startupSource = payload.startup
    if (!setup || typeof setup.installed !== "boolean"
        || typeof setup.tunReady !== "boolean" || typeof setup.path !== "string"
        || setup.path.length > 4096 || !picker
        || typeof picker.available !== "boolean"
        || typeof picker.provider !== "string"
        || ["", "zenity", "kdialog", "yad", "gtk4"].indexOf(picker.provider) < 0
        || picker.available !== (picker.provider !== "") || !helpers
        || typeof helpers.configEditorAvailable !== "boolean"
        || typeof helpers.qrEncoderAvailable !== "boolean" || !startupSource
        || typeof startupSource.enabled !== "boolean"
        || typeof startupSource.configured !== "boolean"
        || (startupSource.target !== "last" && startupSource.target !== "profile")
        || typeof startupSource.profileId !== "string" || startupSource.profileId.length > 64
        || (startupSource.mode !== "rule" && startupSource.mode !== "global")
        || typeof payload.onboardingComplete !== "boolean")
      return rejectStatus()
    var subscriptionSource = payload.subscriptions === undefined ? [] : payload.subscriptions
    if (!Array.isArray(subscriptionSource) || subscriptionSource.length > 64) return rejectStatus()
    var conflictSource = payload.conflicts === undefined ? [] : payload.conflicts
    if (!Array.isArray(conflictSource) || conflictSource.length > 16
        || typeof payload.uptimeSeconds !== "number" || !isFinite(payload.uptimeSeconds)
        || payload.uptimeSeconds < 0 || payload.uptimeSeconds > 315360000)
      return rejectStatus()
    var conflictList = []
    for (var c = 0; c < conflictSource.length; c++) {
      if (typeof conflictSource[c] !== "string" || conflictSource[c].length > 120)
        return rejectStatus()
      conflictList.push(plainText(conflictSource[c], 120))
    }
    var subscriptionList = []
    var subscriptionIds = {}
    for (var s = 0; s < subscriptionSource.length; s++) {
      var sub = subscriptionSource[s]
      if (!sub || typeof sub.id !== "string" || sub.id === ""
          || sub.id.length > 64 || typeof sub.name !== "string" || sub.name === ""
          || sub.name.length > 80
          || typeof sub.updatedAt !== "number" || !isFinite(sub.updatedAt) || sub.updatedAt < 0
          || typeof sub.profileCount !== "number" || !isFinite(sub.profileCount) || sub.profileCount < 0
          || typeof sub.staleCount !== "number" || !isFinite(sub.staleCount) || sub.staleCount < 0
          || subscriptionIds[sub.id] !== undefined)
        return rejectStatus()
      var publicSub = {
        uuid: sub.id, rawName: sub.name, name: plainText(sub.name, 80),
        updatedAt: Math.floor(sub.updatedAt),
        profileCount: Math.floor(sub.profileCount), staleCount: Math.floor(sub.staleCount)
      }
      subscriptionIds[sub.id] = publicSub
      subscriptionList.push(publicSub)
    }
    var list = []
    var byUuid = {}
    var activeCount = 0
    for (var i = 0; i < payload.profiles.length; i++) {
      var source = payload.profiles[i]
      if (!source || typeof source.id !== "string" || source.id === ""
          || source.id.length > 64 || typeof source.name !== "string" || source.name === ""
          || source.name.length > 80 || typeof source.device !== "string"
          || source.device.length > 64 || typeof source.active !== "boolean"
          || byUuid[source.id] !== undefined)
        return rejectStatus()
      var subscriptionId = source.subscriptionId === undefined ? "" : source.subscriptionId
      var sourceName = source.sourceName === undefined ? "" : source.sourceName
      var server = source.server === undefined ? "" : source.server
      var protocol = source.protocol === undefined ? "" : source.protocol
      var missing = source.missing === undefined ? false : source.missing
      var favorite = source.favorite === undefined ? false : source.favorite
      if (typeof subscriptionId !== "string" || subscriptionId.length > 64
          || typeof sourceName !== "string" || sourceName.length > 80
          || typeof server !== "string" || server.length > 253
          || typeof protocol !== "string" || protocol === "" || protocol.length > 32
          || featureMap.protocols.indexOf(protocol) < 0
          || typeof missing !== "boolean" || typeof favorite !== "boolean"
          || (subscriptionId !== "" && subscriptionIds[subscriptionId] === undefined))
        return rejectStatus()
      var entry = {
        uuid: source.id,
        ifname: plainText(source.device, 64),
        rawName: source.name,
        name: plainText(source.name, 80),
        protocol: plainText(protocol, 32),
        server: plainText(server, 253),
        active: source.active === true,
        subscriptionUuid: subscriptionId,
        sourceName: plainText(sourceName, 80),
        missing: missing,
        favorite: favorite,
        managed: subscriptionId !== ""
      }
      list.push(entry)
      byUuid[entry.uuid] = entry
      if (entry.active) activeCount++
    }
    if (activeCount > 1 || typeof payload.activeId !== "string"
        || typeof payload.lastId !== "string") return rejectStatus()
    var firstUp = payload.activeId !== "" && byUuid[payload.activeId]
      && byUuid[payload.activeId].active ? payload.activeId : ""
    if ((activeCount === 1) !== (firstUp !== "")) return rejectStatus()
    if (payload.lastId !== "" && byUuid[payload.lastId] === undefined) return rejectStatus()
    // Only a fully validated legacy response may return the UI to legacy mode.
    nativeOwner = false
    nativeSnapshot = null
    nativeSnapshotFailed = false
    nativeObservation = null
    nativePending = null
    nativeStopAttempt = null
    nativeOutcomeUnknown = false
    nativeActionCode = ""
    lastUuid = payload.lastId
    coreSetup = {
      installed: setup.installed,
      tunReady: setup.tunReady,
      path: plainText(setup.path, 4096)
    }
    filePicker = {
      available: picker.available,
      provider: picker.provider
    }
    desktopHelpers = {
      configEditorAvailable: helpers.configEditorAvailable,
      qrEncoderAvailable: helpers.qrEncoderAvailable
    }
    startup = {
      enabled: startupSource.enabled,
      configured: startupSource.configured,
      target: startupSource.target,
      profileId: plainText(startupSource.profileId, 64),
      mode: startupSource.mode
    }
    onboardingComplete = payload.onboardingComplete
    routing = {
      mode: route.mode,
      source: route.source,
      preset: plainText(route.preset, 64),
      configured: route.configured,
      ruleCount: Math.floor(route.ruleCount),
      providerCount: Math.floor(route.providerCount),
      customRuleCount: Math.floor(route.customRuleCount),
      rulesUpdatedAt: Math.floor(route.rulesUpdatedAt),
      ruleUpdateAvailable: route.ruleUpdateAvailable
    }
    if (_lastExitRoutingMode !== route.mode) {
      _lastExitRoutingMode = route.mode
      exitIp = ""
      exitIpFailed = false
      rxHistory = []
      txHistory = []
      exitIpDelay.restart()
    }
    conflicts = conflictList
    uptimeSeconds = Math.floor(payload.uptimeSeconds)
    capabilities = featureMap
    // Transitions against the previous poll. Every profile that went down
    // is queued for notify-drop — the backend's intent markers decide,
    // under the lock, which drops were ours; judging only the first could
    // hide an external drop behind an intentional one. Every profile that
    // came up re-arms its marker via mark-active, so an activation the
    // widget merely observed through systemd or another client gets its
    // notifications back.
    var droppedNow = []
    for (var uuid0 in _prevActive) {
      var cur = byUuid[uuid0]
      if (cur === undefined || !cur.active) droppedNow.push({ uuid: uuid0, name: _prevActive[uuid0] })
    }
    var nowActive = {}
    var observedAt = String(_statusStartedAt > 0 ? _statusStartedAt : Date.now())
    for (var k = 0; k < list.length; k++) {
      if (!list[k].active) continue
      nowActive[list[k].uuid] = list[k].name
      // Queued, not fired directly: the process may be busy, and a lost
      // activation would leave a stale marker muting a real drop for up to
      // the TTL. The observation time rides along so a delayed mark-active
      // cannot erase the record of a down that happened after it.
      if (_prevActive[list[k].uuid] === undefined) _markQueue.push(list[k].uuid + ":" + observedAt)
    }
    _prevActive = nowActive
    for (var d = 0; d < droppedNow.length; d++) _dropQueue.push(droppedNow[d])
    _flushDrops()
    _flushMarkActive()
    // Sorted after the active flags are in, because the flag is the first
    // sort key: what is up is what the panel is opened for, and the grid
    // above describes the profile that lands at the top. Name breaks ties,
    // so an otherwise unchanged list never reshuffles.
    list.sort(function(a, b) {
      if (a.active !== b.active) return a.active ? -1 : 1
      if (a.favorite !== b.favorite) return a.favorite ? -1 : 1
      return a.name < b.name ? -1 : (a.name > b.name ? 1 : 0)
    })
    profiles = list
    subscriptions = subscriptionList
    // A drop warning describes the absence of a tunnel, not a permanent
    // fault. A later successful observation of any active profile proves the
    // VPN recovered (often by switching servers), so retract only that exact
    // warning while leaving unrelated control errors untouched.
    if (firstUp !== "" && _dropWarningText !== "" && lastError === _dropWarningText) {
      lastError = ""
      _dropWarningText = ""
    }
    // Track connects made outside the widget too (systemd or another client).
    if (firstUp !== "") rememberLast(firstUp)
    // A successful poll retracts only its own earlier failure — an error (or
    // warning) from a control operation must outlive the refresh that every
    // operation triggers, or it flashes for one poll and vanishes.
    if (_pollError) {
      _pollError = false
      lastError = ""
    }
    return true
  }

  function rejectStatus() {
    lastError = "Failed to read OmaVLESS status"
    _pollError = true
    return false
  }

  function rememberLast(uuid) {
    var value = String(uuid || "")
    if (value === "" || value === lastUuid) return
    lastUuid = value
  }

  function connectTo(profile) {
    if (nativeOwner) return rejectNativeAction()
    if (busy) return rejectAction("another OmaVLESS operation is already running")
    if (!profile || !profile.uuid) return rejectAction("no such profile")
    actionRejection = ""
    actionStatus = "Connecting " + profile.name + "…"
    _pendingConnect = String(profile.uuid)
    runControl(["connect", profile.uuid])
    return true
  }

  function disconnectOne(profile) {
    if (nativeOwner) return rejectNativeAction()
    if (busy) return rejectAction("another OmaVLESS operation is already running")
    if (!profile || !profile.uuid) return rejectAction("no such profile")
    actionRejection = ""
    actionStatus = "Disconnecting " + profile.name + "…"
    runControl(["down", profile.uuid])
    return true
  }

  function disconnectAll() {
    if (nativeOwner) return rejectNativeAction()
    if (busy) return rejectAction("another OmaVLESS operation is already running")
    actionRejection = ""
    actionStatus = "Disconnecting…"
    runControl(["down-all"])
    return true
  }

  function setRoutingMode(mode) {
    if (nativeOwner) return rejectNativeAction()
    if (busy) return rejectAction("another OmaVLESS operation is already running")
    var value = String(mode || "")
    if (value !== "rule" && value !== "global" && value !== "direct")
      return rejectAction("unsupported routing mode")
    // Idempotent clicks are real successes and must not bounce the tunnel.
    if (routing.mode === value) {
      actionRejection = ""
      lastError = ""
      actionStatus = ""
      return true
    }
    actionRejection = ""
    actionStatus = value === "rule"
      ? "Enabling routed VPN…"
      : (value === "global" ? "Sending all traffic through VPN…" : "Bypassing VPN…")
    runControl(["set-mode", value])
    return true
  }

  function useRoutingPreset(profile, keepMode) {
    if (nativeOwner) {
      if (!routingPresetById(String(profile || ""))) { nativeRoutingErrorCode = "error.invalid_argument"; return false }
      return requestNativeRoutingAction("routing-preset", profile + "\n" + (keepMode ? "on" : "off"))
    }
    if (busy) return rejectAction("another OmaVLESS operation is already running")
    var value = String(profile || "")
    if (!routingPresetById(value)) return rejectAction("unsupported routing preset")
    if (routingPresetConfigured && routing.preset === value) {
      if (keepMode || routing.mode === "rule") {
        actionRejection = ""
        lastError = ""
        actionStatus = ""
        return true
      }
      return setRoutingMode("rule")
    }
    actionRejection = ""
    actionStatus = "Applying " + routingPresetById(value).name + "…"
    var args = ["use-routing", value]
    if (keepMode) args.push("--keep-mode")
    runControl(args)
    return true
  }

  function configureStartup(enabled, target, profileUuid, mode) {
    if (nativeOwner) return requestNativeStartup(enabled, target, profileUuid, mode)
    if (busy) return rejectAction("another OmaVLESS operation is already running")
    var wantedTarget = String(target || "")
    var wantedProfile = String(profileUuid || "")
    var wantedMode = String(mode || "")
    if (wantedTarget !== "last" && wantedTarget !== "profile")
      return rejectAction("unsupported login autoconnect target")
    if (wantedMode !== "rule" && wantedMode !== "global")
      return rejectAction("login autoconnect supports Routing or Full VPN")
    if (enabled && wantedTarget === "profile" && !findByUuid(wantedProfile))
      return rejectAction("choose a profile for login autoconnect")
    actionRejection = ""
    actionStatus = enabled ? "Saving login autoconnect…" : "Disabling login autoconnect…"
    runControl([
      "startup-configure", enabled ? "on" : "off", wantedTarget,
      wantedTarget === "profile" ? wantedProfile : "", wantedMode
    ])
    return true
  }

  function completeOnboarding() {
    if (nativeOwner) return requestNativeAction("onboarding-complete", "", "")
    if (busy) return rejectAction("another OmaVLESS operation is already running")
    actionRejection = ""
    actionStatus = "Finishing setup…"
    runControl(["onboarding-complete"])
    return true
  }

  function loadCustomRules() {
    if (nativeOwner) return startNativeRoutingRead("rules", "")
    if (customRulesProcess.running) return false
    routingToolError = ""
    customRulesProcess.command = ["bash", backendPath, "custom-rules"]
    customRulesProcess.running = true
    return true
  }

  function addCustomRule(kind, action, value) {
    if (nativeOwner) {
      var input = String(value || "").trim()
      if (["domain", "suffix", "ipcidr"].indexOf(kind) < 0 || ["proxy", "direct", "reject"].indexOf(action) < 0
          || !NativeSnapshot.text(input, 1024, false) || !NativeSnapshot.editorText(input, 1024)) {
        nativeRoutingErrorCode = "error.invalid_argument"; return false
      }
      return requestNativeRoutingAction("custom-rule-add", kind + "\n" + action + "\n" + input)
    }
    if (busy) return rejectAction("another OmaVLESS operation is already running")
    var matchKind = String(kind || "")
    var routeAction = String(action || "")
    var matchValue = String(value || "").trim()
    if (["domain", "suffix", "ipcidr"].indexOf(matchKind) < 0)
      return rejectAction("unsupported custom routing match")
    if (["proxy", "direct", "reject"].indexOf(routeAction) < 0)
      return rejectAction("unsupported custom routing action")
    if (matchValue === "" || matchValue.length > 1024)
      return rejectAction("enter a domain or IP range")
    routingToolError = ""
    routingToolStatus = "Saving custom rule…"
    runControl(["custom-rule-add", matchKind, routeAction], matchValue)
    return true
  }

  function deleteCustomRule(rule) {
    if (nativeOwner) {
      if (!rule || !nativeRoutingCurrent(_nativeRulesFence) || !customRules.some(function(r) { return r.id === rule.id })) {
        nativeRoutingErrorCode = "error.conflict"; return false
      }
      return requestNativeRoutingAction("custom-rule-delete", rule.id)
    }
    if (busy) return rejectAction("another OmaVLESS operation is already running")
    if (!rule || !rule.id) return rejectAction("no such custom routing rule")
    routingToolError = ""
    routingToolStatus = "Removing custom rule…"
    runControl(["custom-rule-delete", String(rule.id)])
    return true
  }

  function refreshRuleProviders() {
    if (nativeOwner) return startNativeBatch("providers")
    if (busy) return rejectAction("another OmaVLESS operation is already running")
    routingToolError = ""
    routingToolStatus = "Refreshing remote rule data…"
    runControl(["rule-providers-refresh"])
    return true
  }

  function checkRoute(value) {
    if (nativeOwner) {
      var input = String(value || "").trim()
      if (!NativeSnapshot.text(input, 1024, false) || !NativeSnapshot.editorText(input, 1024)) {
        nativeRoutingErrorCode = "error.invalid_argument"; return false
      }
      return startNativeRoutingRead("check", input)
    }
    if (routeCheckProcess.running) return false
    var query = String(value || "").trim()
    if (query === "" || query.length > 1024) {
      routingToolError = "Enter a domain or IP address"
      return false
    }
    routingToolError = ""
    routingToolStatus = "Checking route…"
    routeCheckResult = null
    _routeCheckInput = query
    routeCheckProcess.stdinEnabled = true
    routeCheckProcess.command = ["bash", backendPath, "route-check"]
    routeCheckProcess.running = true
    return true
  }

  function deleteConfig(profile) {
    if (nativeOwner) return profile ? requestNativeProfileAction("profile-delete", profile.uuid, null) : false
    if (busy) return rejectAction("another OmaVLESS operation is already running")
    if (!profile || !profile.uuid) return rejectAction("no such profile")
    actionRejection = ""
    actionStatus = "Deleting " + profile.name + "…"
    runControl(["delete", profile.uuid])
    return true
  }

  function clearSubscriptionMessage() {
    subscriptionStatus = ""
    subscriptionError = ""
  }

  function cancelProbe() {
    if (!probeProcess.running) return false
    _probeCancelRequested = true
    subscriptionError = ""
    subscriptionStatus = "Stopping server test…"
    probeProcess.running = false
    return true
  }

  function rejectSubscriptionAction(reason) {
    subscriptionStatus = ""
    subscriptionError = String(reason)
    return false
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
      profileProbes = ({})
      subscriptionProbeTimes = ({})
      return
    }
    var next = {}
    var members = nativeOwner && nativeSnapshot ? nativeSnapshot.profiles : profiles
    for (var i = 0; i < members.length; i++) {
      var profile = members[i]
      var profileId = nativeOwner ? profile.id : profile.uuid
      if ((nativeOwner ? profile.subscriptionId : profile.subscriptionUuid) === target) continue
      var result = profileProbes[profileId]
      if (result !== undefined) next[profileId] = result
    }
    profileProbes = next
    var nextTimes = {}
    for (var key in subscriptionProbeTimes) {
      if (key !== target) nextTimes[key] = subscriptionProbeTimes[key]
    }
    subscriptionProbeTimes = nextTimes
  }

  function probeSubscription(subscription) {
    if (nativeOwner) return subscription ? startNativeBatch("probe", subscription.id || subscription.uuid) : false
    if (!subscription || !subscription.uuid) {
      subscriptionError = "No such subscription"
      return false
    }
    if (probeProcess.running) {
      subscriptionError = "Another latency test is already running"
      return false
    }
    if (busy) {
      subscriptionError = "Wait for the current subscription update to finish"
      return false
    }
    var target = String(subscription.uuid)
    var serverCount = 0
    for (var i = 0; i < profiles.length; i++) {
      if (profiles[i].subscriptionUuid === target) serverCount++
    }
    if (serverCount === 0)
      return rejectSubscriptionAction("This subscription has no current servers to test")
    clearProbeResults(target)
    subscriptionError = ""
    subscriptionStatus = "Testing " + subscription.name + " · 0/" + serverCount + " checked"
    probingSubscriptionUuid = target
    _probeCancelRequested = false
    _probeSawComplete = false
    _probeStreamValid = true
    _probeSeenIds = ({})
    _probeSummary = ({ tested: 0, unavailable: 0, unresolved: 0 })
    _probeName = String(subscription.name || "subscription")
    probeCompletedCount = 0
    probeTotalCount = serverCount
    probeElapsedSeconds = 0
    _probeStartedAt = Date.now()
    probeProcess.command = ["bash", backendPath, "subscription-probe-stream", target]
    probeProcess.running = true
    return true
  }

  function applyProbeEvent(raw, expectedSubscriptionUuid) {
    if (nativeOwner) return false
    var payload
    try {
      payload = JSON.parse(String(raw || ""))
    } catch (error) {
      return false
    }
    if (!payload || payload.version !== 1
        || payload.subscriptionId !== expectedSubscriptionUuid
        || typeof payload.type !== "string")
      return false

    if (payload.type === "start") {
      if (typeof payload.total !== "number" || !isFinite(payload.total)
          || Math.floor(payload.total) !== payload.total
          || payload.total < 0 || payload.total > 256)
        return false
      probeTotalCount = payload.total
      subscriptionStatus = "Testing " + _probeName + " · "
        + probeCompletedCount + "/" + probeTotalCount + " checked"
      return true
    }

    if (payload.type === "result") {
      var known = false
      for (var p = 0; p < profiles.length; p++) {
        if (profiles[p].subscriptionUuid === expectedSubscriptionUuid
            && profiles[p].uuid === payload.id) {
          known = true
          break
        }
      }
      if (!known || typeof payload.resolved !== "boolean"
          || typeof payload.reachable !== "boolean"
          || typeof payload.latencyMs !== "number" || !isFinite(payload.latencyMs)
          || (!payload.resolved && payload.reachable)
          || (payload.reachable && (payload.latencyMs < 0 || payload.latencyMs > 60000))
          || (!payload.reachable && payload.latencyMs !== -1))
        return false
      var next = Object.assign({}, profileProbes)
      next[payload.id] = {
        resolved: payload.resolved,
        reachable: payload.reachable,
        latencyMs: Math.round(payload.latencyMs)
      }
      profileProbes = next
      if (_probeSeenIds[payload.id] !== true) {
        var seen = Object.assign({}, _probeSeenIds)
        seen[payload.id] = true
        _probeSeenIds = seen
        probeCompletedCount++
      }
      subscriptionStatus = "Testing " + _probeName + " · "
        + probeCompletedCount + "/" + probeTotalCount + " checked"
      return true
    }

    if (payload.type === "complete") {
      var fields = [payload.tested, payload.unavailable, payload.unresolved]
      for (var i = 0; i < fields.length; i++) {
        if (typeof fields[i] !== "number" || !isFinite(fields[i])
            || Math.floor(fields[i]) !== fields[i] || fields[i] < 0 || fields[i] > 256)
          return false
      }
      if (payload.unavailable + payload.unresolved > payload.tested)
        return false
      _probeSummary = {
        tested: payload.tested,
        unavailable: payload.unavailable,
        unresolved: payload.unresolved
      }
      probeCompletedCount = payload.tested
      _probeSawComplete = true
      return true
    }
    return false
  }

  function applyProbeResults(raw, expectedSubscriptionUuid) {
    if (nativeOwner) return null
    var payload
    try {
      payload = JSON.parse(String(raw || ""))
    } catch (error) {
      return null
    }
    if (!payload || payload.version !== 1
        || payload.subscriptionId !== expectedSubscriptionUuid
        || !Array.isArray(payload.results) || payload.results.length > 256)
      return null
    var known = {}
    for (var p = 0; p < profiles.length; p++) {
      if (profiles[p].subscriptionUuid === expectedSubscriptionUuid)
        known[profiles[p].uuid] = true
    }
    var next = Object.assign({}, profileProbes)
    var unavailable = 0
    var unresolved = 0
    for (var i = 0; i < payload.results.length; i++) {
      var item = payload.results[i]
      if (!item || typeof item.id !== "string" || known[item.id] !== true
          || typeof item.resolved !== "boolean" || typeof item.reachable !== "boolean"
          || typeof item.latencyMs !== "number" || !isFinite(item.latencyMs)
          || (!item.resolved && item.reachable)
          || (item.reachable && (item.latencyMs < 0 || item.latencyMs > 60000))
          || (!item.reachable && item.latencyMs !== -1))
        return null
      next[item.id] = {
        resolved: item.resolved,
        reachable: item.reachable,
        latencyMs: Math.round(item.latencyMs)
      }
      if (!item.resolved) unresolved++
      else if (!item.reachable) unavailable++
    }
    profileProbes = next
    return { tested: payload.results.length, unavailable: unavailable, unresolved: unresolved }
  }

  function saveSubscription(name, uuid, url) {
    if (nativeOwner) return rejectNativeAction()
    if (busy) return rejectAction("another OmaVLESS operation is already running")
    if (probingProfiles) return rejectSubscriptionAction("Wait for the latency test to finish")
    var clean = String(name || "").trim()
    var target = String(uuid || "")
    var value = String(url || "").trim()
    if (!isValidName(clean)) return rejectAction("use a non-empty name up to 80 characters")
    if (!/^https?:\/\/[^\s]+$/i.test(value)) return rejectAction("use an http:// or https:// subscription URL")
    actionRejection = ""
    subscriptionError = ""
    subscriptionStatus = target === "" ? "Adding " + clean + "…" : "Saving " + clean + "…"
    // Names are positional data, not argparse options. The explicit boundary
    // keeps a valid provider name such as "--fast" from being reinterpreted.
    runControl(["subscription-save", "--", clean, target], value)
    return true
  }

  function saveSubscriptionFile(name, uuid, path) {
    if (nativeOwner) return rejectNativeAction()
    if (busy) return rejectAction("another OmaVLESS operation is already running")
    if (probingProfiles) return rejectSubscriptionAction("Wait for the latency test to finish")
    var clean = String(name || "").trim()
    var target = String(uuid || "")
    var value = String(path || "")
    if (!isValidName(clean)) return rejectAction("use a non-empty name up to 80 characters")
    if (value === "" || value.length > 4096 || /[\x00-\x1f\x7f]/.test(value))
      return rejectAction("subscription import file path is invalid")
    actionRejection = ""
    subscriptionError = ""
    subscriptionStatus = "Adding " + clean + "…"
    runControl(["subscription-save-file", "--", clean, target, value])
    return true
  }

  function refreshSubscription(subscription) {
    if (nativeOwner) return rejectNativeAction()
    if (busy) return rejectAction("another OmaVLESS operation is already running")
    if (probingProfiles) return rejectSubscriptionAction("Wait for the latency test to finish")
    if (!subscription || !subscription.uuid) return rejectAction("no such subscription")
    actionRejection = ""
    clearProbeResults(subscription.uuid)
    subscriptionError = ""
    subscriptionStatus = "Updating " + subscription.name + "…"
    runControl(["subscription-refresh", subscription.uuid])
    return true
  }

  function refreshAllSubscriptions() {
    if (nativeOwner) return startNativeBatch("subscriptions")
    if (busy) return rejectAction("another OmaVLESS operation is already running")
    if (probingProfiles) return rejectSubscriptionAction("Wait for the latency test to finish")
    if (subscriptions.length === 0) return rejectAction("no subscriptions to update")
    actionRejection = ""
    clearProbeResults("")
    subscriptionError = ""
    subscriptionStatus = "Updating all subscriptions…"
    runControl(["subscription-refresh-all"])
    return true
  }

  function deleteSubscription(subscription) {
    if (nativeOwner) return rejectNativeAction()
    if (busy) return rejectAction("another OmaVLESS operation is already running")
    if (probingProfiles) return rejectSubscriptionAction("Wait for the latency test to finish")
    if (!subscription || !subscription.uuid) return rejectAction("no such subscription")
    actionRejection = ""
    clearProbeResults(subscription.uuid)
    subscriptionError = ""
    subscriptionStatus = "Removing " + subscription.name + "…"
    runControl(["subscription-delete", subscription.uuid])
    return true
  }

  function loadSubscriptionUrl(subscription) {
    if (nativeOwner) return rejectNativeAction()
    if (subscriptionUrlProcess.running) return rejectAction("subscription editor is already loading")
    if (probingProfiles) return rejectSubscriptionAction("Wait for the latency test to finish")
    if (!subscription || !subscription.uuid) return rejectAction("no such subscription")
    actionRejection = ""
    subscriptionError = ""
    _subscriptionUrlUuid = String(subscription.uuid)
    subscriptionUrlProcess.command = ["bash", backendPath, "subscription-url", _subscriptionUrlUuid]
    subscriptionUrlProcess.running = true
    return true
  }

  // Changes only the local display label; the profile link stays intact.
  function renameConfig(profile, newName) {
    if (nativeOwner) {
      var found = nativeLocalProfile(profile)
      return found ? requestNativeProfileAction("profile-rename", found.id, String(newName || "").trim()) : false
    }
    if (busy) return rejectAction("another OmaVLESS operation is already running")
    if (!profile || !profile.uuid) return rejectAction("no such profile")
    var value = String(newName || "").trim()
    if (!isValidName(value)) return rejectAction("use a non-empty name up to 80 characters")
    // Idempotent success: no backend call is needed when it is already named
    // as requested, but IPC may still honestly answer ok.
    if (value === (profile.rawName || profile.name)) {
      actionRejection = ""
      lastError = ""
      actionStatus = ""
      return true
    }
    actionRejection = ""
    actionStatus = "Renaming " + profile.name + "…"
    runControl(["rename", profile.uuid, "--", value])
    return true
  }

  function toggleFavorite(profile) {
    if (nativeOwner) return profile ? requestNativeProfileAction("profile-favorite", profile.uuid, !profile.favorite) : false
    if (busy) return rejectAction("another OmaVLESS operation is already running")
    if (!profile || !profile.uuid) return rejectAction("no such profile")
    actionRejection = ""
    actionStatus = profile.favorite
      ? "Unpinning " + profile.name + "…"
      : "Pinning " + profile.name + "…"
    runControl(["favorite", profile.uuid, profile.favorite ? "off" : "on"])
    return true
  }

  function toggle() {
    if (nativeOwner) return rejectNativeAction()
    if (active) return disconnectAll()
    if (toggleProfile !== null) return connectTo(toggleProfile)
    return rejectAction("no profile is available")
  }

  // One backend classifier owns both private import sources. A profile opens
  // the redacted profile prompt; a validated subscription URL opens the
  // existing masked subscription confirmation flow.
  signal importReady(string kind, string payload, string suggestedName)
  signal subscriptionImportReady(string kind, string payload, string suggestedName)

  function previewImport(kind, payload, suggestedName) {
    if (nativeOwner) return rejectNativeAction()
    if (previewProcess.running) return rejectAction("another profile preview is already running")
    var sourceKind = String(kind || "")
    var sourcePayload = String(payload || "")
    if ((sourceKind !== "file" && sourceKind !== "text") || sourcePayload === "")
      return rejectAction("no profile input to preview")
    actionRejection = ""
    lastError = ""
    actionStatus = "Checking import…"
    importPreview = ({})
    _previewKind = sourceKind
    _previewPayload = sourcePayload
    _previewSuggested = String(suggestedName || "")
    previewProcess.stdinEnabled = sourceKind === "text"
    previewProcess.command = sourceKind === "file"
      ? ["bash", backendPath, "import-preview", "--", sourcePayload]
      : ["bash", backendPath, "import-preview"]
    previewProcess.running = true
    return true
  }

  function pickConfigFile() {
    if (nativeOwner) return rejectNativeAction()
    if (busy) return rejectAction("another OmaVLESS operation is already running")
    if (editProcess.running) return rejectAction("close the profile editor before importing")
    if (clipboardProcess.running) return rejectAction("clipboard import is already running")
    if (qrVisible) return rejectAction("close the QR code before importing")
    if (pickerProcess.running) return rejectAction("the file picker is already open")
    if (!filePicker.available) return rejectAction(
      "File import unavailable — file picker missing. Run “omarchy pkg add zenity”")
    actionRejection = ""
    lastError = ""
    actionStatus = "Waiting for the file picker…"
    pickerProcess.running = true
    return true
  }

  function pasteConfig() {
    if (nativeOwner) return rejectNativeAction()
    if (busy) return rejectAction("another OmaVLESS operation is already running")
    if (editProcess.running) return rejectAction("close the profile editor before importing")
    if (pickerProcess.running) return rejectAction("close the file picker before importing")
    if (qrVisible) return rejectAction("close the QR code before importing")
    if (clipboardProcess.running) return rejectAction("clipboard import is already running")
    actionRejection = ""
    lastError = ""
    actionStatus = "Reading clipboard…"
    clipboardProcess.running = true
    return true
  }

  function exportDiagnostics() {
    if (nativeOwner) return rejectNativeAction()
    if (diagnosticsProcess.running)
      return rejectAction("diagnostics export is already running")
    actionRejection = ""
    diagnosticsStatus = "Choosing a destination…"
    diagnosticsProcess.command = [
      "bash", "-c", diagnosticsExportScript, "omavless", backendPath
    ]
    diagnosticsProcess.running = true
    return true
  }

  property string nativeSupportStatus: ""
  // The packaged client advertises its own feature without touching the daemon.
  // Old runtime packages must not gain a non-working Open app action merely
  // because this frontend was updated. Closing this client never stops VPN.
  property bool nativeAppAvailable: false
  property bool nativeAppChecking: false
  property bool nativeAppOpening: false
  property bool nativeAppLaunchFailed: false

  function refreshNativeAppAvailability() {
    if (!panelVisible || nativeAppChecking) return false
    nativeAppAvailable = false
    nativeAppChecking = true
    nativeAppCheck.timedOut = false
    nativeAppCheck.running = true
    return true
  }

  function finishNativeAppAvailability(code, output) {
    nativeAppChecking = false
    nativeAppAvailable = code === 0 && typeof output === "string"
      && output.length <= 64 && output.trim() === "omavless.tui.v1"
    return nativeAppAvailable
  }

  function openNativeApp() {
    if (!panelVisible || !nativeAppAvailable || nativeAppChecking || nativeAppOpening) return false
    nativeAppOpening = true
    nativeAppLaunchFailed = false
    nativeAppLauncher.timedOut = false
    nativeAppLauncher.running = true
    return true
  }

  Process {
    id: nativeAppCheck
    command: ["omavless", "tui", "--available"]
    property bool timedOut: false
    stdout: StdioCollector { id: nativeAppCheckOutput; waitForEnd: true }
    stderr: StdioCollector { waitForEnd: true }
    property Timer timeout: Timer { interval: 3000; running: root.nativeAppChecking; onTriggered: { nativeAppCheck.timedOut = true; nativeAppCheck.running = false; root.finishNativeAppAvailability(-1, "") } }
    onExited: function(code) { root.finishNativeAppAvailability(timedOut ? -1 : code, nativeAppCheckOutput.text) }
  }

  Process {
    id: nativeAppLauncher
    property bool timedOut: false
    // The adapter detaches its terminal before returning. Do not let that
    // terminal inherit Process pipes, which close when the adapter exits.
    // This command is entirely literal: never interpolate private/user data.
    command: ["bash", "-c", "exec omarchy launch or focus tui --app-id=org.omarchy.omavless omavless tui </dev/null >/dev/null 2>&1"]
    stdout: StdioCollector { waitForEnd: true }
    stderr: StdioCollector { waitForEnd: true }
    property Timer timeout: Timer {
      interval: 20000
      running: root.nativeAppOpening && !nativeAppLaunchCooldown.running
      onTriggered: {
        nativeAppLauncher.timedOut = true
        nativeAppLauncher.running = false
        root.nativeAppLaunchFailed = true
        nativeAppLaunchCooldown.restart()
      }
    }
    onExited: function(code) {
      root.nativeAppLaunchFailed = timedOut || code !== 0
      nativeAppLaunchCooldown.restart()
    }
  }
  Timer { id: nativeAppLaunchCooldown; interval: 1500; onTriggered: root.nativeAppOpening = false }

  property var nativeDesktopCapabilities: null
  property bool nativeDesktopLoading: false
  property int _nativeDesktopGeneration: 0
  property var _nativeDesktopRead: null

  function refreshNativeDesktopCapabilities() {
    if (!nativeOwner || !panelVisible || nativeDesktopLoading) return false
    nativeDesktopCapabilities = null
    nativeDesktopLoading = true
    _nativeDesktopRead = nativeDesktopComponent.createObject(root, {
      command:["bash", backendPath, "native-desktop-capabilities"], generation:++_nativeDesktopGeneration})
    if (!_nativeDesktopRead) { nativeDesktopLoading = false; return false }
    _nativeDesktopRead.running = true
    return true
  }

  function finishNativeDesktopCapabilities(generation, code, output) {
    if (generation !== _nativeDesktopGeneration) return false
    nativeDesktopLoading = false
    nativeDesktopCapabilities = nativeOwner && panelVisible && code === 0 ? NativeSnapshot.desktopCapabilities(output) : null
    return nativeDesktopCapabilities !== null
  }

  function completeNativeDesktopRead(process, generation, code, output) {
    // A retired process must never clear a newer read's busy state or handle.
    if (_nativeDesktopRead !== process) return false
    _nativeDesktopRead = null
    nativeDesktopLoading = false
    return finishNativeDesktopCapabilities(generation, code, output)
  }

  Component {
    id: nativeDesktopComponent
    Process {
      id: process
      property int generation
      property bool timedOut: false
      stdout: StdioCollector { id: output; waitForEnd: true }
      stderr: StdioCollector { waitForEnd: true }
      property Timer timeout: Timer { interval: 10000; running: process.running; onTriggered: { process.timedOut = true; process.running = false } }
      onExited: function(code) {
        try { root.completeNativeDesktopRead(process, generation, timedOut ? -1 : code, output.text) } finally { process.destroy() }
      }
    }
  }
  property var _nativeSupportRead: null
  property bool _nativeSupportCopy: false
  property int _nativeSupportGeneration: 0
  readonly property bool nativeSupportBusy: _nativeSupportRead !== null || _nativeSupportCopy

  function copyNativeConfigurationReport() {
    if (!nativeFactsCurrent || !panelVisible || nativeSupportBusy || copying) return false
    nativeSupportStatus = "loading"
    _nativeSupportRead = nativeSupportComponent.createObject(root, {
      command:["bash", backendPath, "native-support-report"],
      instance:nativeSnapshot.instanceId, revision:nativeSnapshot.revision, generation:_nativeSupportGeneration})
    if (!_nativeSupportRead) { nativeSupportStatus = "failed"; return false }
    _nativeSupportRead.running = true
    return true
  }

  function finishNativeConfigurationReport(instance, revision, generation, code, output) {
    if (generation !== _nativeSupportGeneration) return false
    if (!nativeFactsCurrent || !panelVisible || nativeSnapshot.instanceId !== instance || nativeSnapshot.revision !== revision) {
      nativeSupportStatus = "failed"; return false
    }
    var report = code === 0 ? NativeSnapshot.configurationReport(output, revision) : null
    if (report === null || !copyText(report)) { nativeSupportStatus = "failed"; return false }
    _nativeSupportCopy = true
    return true
  }

  Component {
    id: nativeSupportComponent
    Process {
      id: process
      property string instance
      property double revision
      property int generation
      stdout: StdioCollector { id: output; waitForEnd: true }
      stderr: StdioCollector { waitForEnd: true }
      property Timer timeout: Timer { interval: 15000; running: process.running; onTriggered: process.running = false }
      onExited: function(code) {
        root._nativeSupportRead = null
        try { root.finishNativeConfigurationReport(instance, revision, generation, code, output.text) } finally { process.destroy() }
      }
    }
  }

  function copyText(value) {
    var text = String(value || "")
    if (text === "" || text === "--") return false
    if (copyProcess.running) return rejectAction("another copy is already running")
    actionRejection = ""
    _copyText = text
    copyProcess.stdinEnabled = true
    copyProcess.running = true
    return true
  }

  // Opens the profile link in zenity's editable view.
  // Saving goes back through import, so an edit gets the same parsing and
  // validation as an import. Whether the tunnel comes back up is the
  // backend's call, made inside the replace transaction from what is active
  // at that moment — not from a snapshot taken when the editor opened.
  // `seedText` reopens the editor on text that was rejected rather than on
  // what is stored, so a refused save costs a keystroke to fix instead of
  // the whole edit.
  //
  // Emitted when the handoff produced no editor at all — the caller may have
  // closed the panel to get out of zenity's way, and lastError has nowhere
  // to be read. A cancelled or unchanged edit is not a failure.
  signal editFailed(string reason)
  // Terminal editor outcomes that need no panel rescue: cancellation,
  // unchanged text, and a completed save. Panel uses this only to retire its
  // handoff marker, so a later headless failure cannot reopen the panel.
  signal editFinished()

  function editConfig(profile, seedText) {
    if (nativeOwner) return startNativeEditor(profile)
    if (!profile || !profile.uuid) return rejectAction("no such profile")
    if (pickerProcess.running) return rejectAction("close the file picker before editing")
    if (clipboardProcess.running) return rejectAction("clipboard import is still running")
    if (qrVisible) return rejectAction("close the QR code before editing")
    if (editProcess.running) return rejectAction("the editor is already open")
    if (_pendingSaveUuid !== "" || _editRetryUuid !== "")
      return rejectAction("a previous editor save is still pending")
    if (!desktopHelpers.configEditorAvailable) {
      return rejectAction(configEditorMissingFallback, "config_editor_missing")
    }
    desktopHelperErrorCode = ""
    actionRejection = ""
    _editUuid = String(profile.uuid)
    _editName = String(profile.name)
    if (!seedText) lastError = ""
    actionStatus = "Editing " + _editName + "…"
    // The seed goes over stdin — it is a credential-bearing profile link,
    // and argv is world-readable via /proc.
    _editSeed = String(seedText || "")
    editProcess.stdinEnabled = true
    editProcess.command = ["bash", backendPath, "edit", _editUuid, "--", _editName]
    editProcess.running = true
    return true
  }

  // Export hands the credential-bearing profile link out of private storage.
  // File export is IPC-only (an explicit path in argv is already a
  // deliberate act); the QR is rendered by the backend into XDG_RUNTIME_DIR
  // and displayed by the centred QR window, which owns the PNG until closeQr.
  property string qrPath: ""
  property string qrDataUri: ""
  property var _nativeQrContext: null
  property var _nativeQrExportContext: null
  property var _nativeQrRenderContext: null
  property string _nativeQrInput: ""
  property var nativeQrExportProcess: null
  property var nativeQrRenderProcess: null
  onNativeOwnerChanged: {
    clearNativeSubscriptionUsage()
    clearProbeResults("")
    _nativeProbeCacheFence = null
    clearNativeSubscriptionResult()
    clearNativeRouting()
    if (_nativeQrContext !== null && !nativeQrCurrent(_nativeQrContext)) closeQr()
    invalidateNativeDiagnosticsIdentity()
  }
  onNativeSnapshotChanged: {
    invalidateNativeSubscriptionResult()
    if (_nativeUsageContext !== null && !nativeSubscriptionUsageCurrent(_nativeUsageContext)) clearNativeSubscriptionUsage()
    if (_nativeProbeCacheFence && (!nativeSnapshot || nativeSnapshot.instanceId !== _nativeProbeCacheFence.instanceId || nativeSnapshot.revision !== _nativeProbeCacheFence.revision)) { clearProbeResults(""); _nativeProbeCacheFence = null }
    if (nativeTestFence && (!nativeSnapshot || nativeSnapshot.instanceId !== nativeTestFence.instanceId || nativeSnapshot.revision !== nativeTestFence.revision)) clearNativeTest()
    if (_nativeDetailsContext !== null && !nativeProfileDetailsCurrent(_nativeDetailsContext)) clearNativeProfileDetails()
    if (_nativePingFence && !nativePingCurrent(_nativePingFence)) clearNativePing()
    if (_nativeTrafficFence && !nativeTrafficCurrent(_nativeTrafficFence)) clearNativeTraffic()
    if ((_nativeRulesFence && !nativeRoutingCurrent(_nativeRulesFence)) || (_nativeRouteFence && !nativeRoutingCurrent(_nativeRouteFence))) clearNativeRouting()
    if (nativeOwner && nativeRoutingToolsVisible && nativeFactsCurrent && !_nativeRulesFence && !nativeRoutingBusy) loadCustomRules()
    if (_nativeQrContext !== null && !nativeQrCurrent(_nativeQrContext)) closeQr()
    invalidateNativeDiagnosticsIdentity()
  }
  onNativeSnapshotFailedChanged: { if (_nativeQrContext !== null && !nativeQrCurrent(_nativeQrContext)) closeQr() }
  onNativeFactsCurrentChanged: {
    if (!nativeFactsCurrent) clearNativeSubscriptionUsage()
    if (!nativeFactsCurrent) clearNativeRouting()
    else if (nativeRoutingToolsVisible && !_nativeRulesFence && !nativeRoutingBusy) loadCustomRules()
  }
  onNativePendingChanged: {
    if (nativePending) clearNativeSubscriptionUsage()
    if (nativePending) {
      nativeMetadataErrorAction = ""
      nativeMetadataErrorCode = ""
    }
    if (_nativeDetailsContext !== null && !nativeProfileDetailsCurrent(_nativeDetailsContext)) clearNativeProfileDetails()
    if (_nativeQrContext !== null && !nativeQrCurrent(_nativeQrContext)) closeQr()
  }
  property string qrName: ""
  // The QR window is the only surface a QR request reports through — the
  // panel closes the moment one starts, so a render failure has to be
  // visible there rather than in lastError (which would also leave the bar
  // icon urgent for a problem the user has already dismissed).
  property bool qrLoading: false
  // Stable local UI code only. Never forward qrencode/backend stderr to QML.
  property string qrErrorCode: ""
  readonly property bool qrVisible: qrLoading || qrPath !== "" || qrDataUri !== "" || qrErrorCode !== ""

  function nativeQrCurrent(context) {
    return context !== null && context === _nativeQrContext && nativeOwner
      && !nativeSnapshotFailed && nativeSnapshot !== null
      && nativeSnapshot.instanceId === context.instanceId && nativeSnapshot.revision === context.revision
      && !nativePending
  }

  function nativeQrRefusal(profile) {
    if (!nativeCanAct || nativeOutcomeUnknown || !nativeSnapshot || !profile)
      return "error.capability_unavailable"
    var current = nativeSnapshot.profiles.find(function(p) { return p.id === profile.uuid && !p.missing })
    if (!current) return "error.not_found"
    if (["wireguard", "amneziawg"].indexOf(current.protocol) >= 0) return "native.main.qr_native_unavailable"
    if (nativeQrExportProcess !== null || nativeQrRenderProcess !== null) return "error.busy"
    return ""
  }

  function showNativeQr(profile) {
    var refusal = nativeQrRefusal(profile)
    if (refusal !== "") return refusal
    closeQr()
    _nativeQrContext = {instanceId: nativeSnapshot.instanceId, revision: nativeSnapshot.revision}
    _nativeQrExportContext = _nativeQrContext
    qrName = String(profile.name)
    qrLoading = true
    nativeQrExportProcess = nativeQrExportComponent.createObject(root, {command: ["bash", backendPath, "native-profile-qr", profile.uuid]})
    if (nativeQrExportProcess === null) {
      closeQr()
      return "qr.error.render_failed"
    }
    nativeQrExportProcess.running = true
    return ""
  }

  function finishNativeQrExport(code, output) {
    var context = _nativeQrExportContext
    _nativeQrExportContext = null
    if (!nativeQrCurrent(context)) { if (context === _nativeQrContext) closeQr(); return }
    var input = code === 0 ? NativeSnapshot.parseQrExport(output, context.revision) : null
    if (input === null) { qrLoading = false; qrErrorCode = "render_failed"; return }
    _nativeQrInput = input
    _nativeQrRenderContext = context
    nativeQrRenderProcess = nativeQrRenderComponent.createObject(root, {command: ["bash", backendPath, "native-qr-render"], stdinEnabled: true})
    if (nativeQrRenderProcess === null) { _nativeQrInput = ""; qrLoading = false; qrErrorCode = "render_failed"; return }
    nativeQrRenderProcess.running = true
  }

  function finishNativeQrRender(code, output, error) {
    var context = _nativeQrRenderContext
    _nativeQrRenderContext = null
    _nativeQrInput = ""
    if (!nativeQrCurrent(context)) { if (context === _nativeQrContext) closeQr(); return }
    qrLoading = false
    qrDataUri = code === 0 ? NativeSnapshot.qrDataUri(output) : ""
    if (qrDataUri === "") qrErrorCode = code !== 0 && String(error || "").trim() === "QR encoder unavailable: install qrencode" ? "dependency_missing" : "render_failed"
  }

  function disposeNativeQrProcess(kind, process, code, output, error) {
    try {
      if (kind === "export") {
        nativeQrExportProcess = null
        finishNativeQrExport(code, output)
      } else {
        nativeQrRenderProcess = null
        finishNativeQrRender(code, output, error)
      }
    } finally { process.destroy() }
  }

  function exportToPath(profile, path) {
    if (nativeOwner) return startNativeFileExport(profile, path)
    if (!profile || !profile.uuid) return rejectAction("no such profile")
    if (exportProcess.running) return rejectAction("an export is already running")
    var dest = String(path || "")
    if (dest === "") return rejectAction("no destination path")
    actionRejection = ""
    lastError = ""
    _exportDest = dest
    actionStatus = "Exporting " + profile.name + "…"
    exportProcess.command = ["bash", backendPath, "export-file", "--", profile.uuid, dest]
    exportProcess.running = true
    return true
  }

  property var nativeFileExportContext: null
  property var nativeFileExportProcess: null
  property string nativeFileExportStatus: ""
  property string nativeFileExportKind: "profile"
  signal nativeExportPickerFinished()
  function startNativeExportPicker(profile, locale) {
    if (!nativeCanAct || nativeFileExportProcess !== null
        || (profile && !nativeSnapshot.profiles.some(function(p) { return p.id === profile.uuid }))) return false
    var context = {kind:profile ? "profile" : "report", id:profile ? profile.uuid : "",
      instanceId:nativeSnapshot.instanceId, revision:nativeSnapshot.revision}
    nativeFileExportContext = context
    nativeFileExportKind = context.kind
    nativeFileExportStatus = ""
    nativeFileExportProcess = nativeFileExportComponent.createObject(root, {
      picking:true, stdinEnabled:true, privateInput:locale === "ru" ? "ru" : "en",
      command:["bash", backendPath, "native-pick-" + context.kind + "-export"]})
    if (nativeFileExportProcess === null) { nativeFileExportContext = null; nativeFileExportStatus = "failed"; return false }
    nativeFileExportProcess.context = context
    nativeFileExportProcess.running = true
    return true
  }
  function validNativeExportPath(path) {
    return typeof path === "string" && path[0] === "/" && path.length <= 4096
      && !/[\u0000-\u001f\u007f]/.test(path) && NativeSnapshot.editorText(path, 4096)
  }
  function nativeFileExportCurrent(context) {
    return context !== null && context === nativeFileExportContext && nativeCanAct
      && nativeSnapshot.instanceId === context.instanceId && nativeSnapshot.revision === context.revision
      && (context.kind === "report" || nativeSnapshot.profiles.some(function(p) { return p.id === context.id }))
  }
  function startNativeReportFileExport(path) {
    if (!nativeCanAct || nativeFileExportProcess !== null || !validNativeExportPath(path)) return false
    var context = {kind:"report", instanceId:nativeSnapshot.instanceId, revision:nativeSnapshot.revision, path:path}
    nativeFileExportContext = context
    nativeFileExportKind = "report"
    nativeFileExportStatus = "pending"
    nativeFileExportProcess = nativeFileExportComponent.createObject(root, {
      command:["bash", backendPath, "native-support-report"]})
    if (nativeFileExportProcess === null) { nativeFileExportContext = null; nativeFileExportStatus = "failed"; return false }
    // createObject's initial-property map copies JS objects through QVariant.
    // Assign afterward to preserve the exact operation identity fence.
    nativeFileExportProcess.context = context
    nativeFileExportProcess.running = true
    return true
  }
  function startNativeFileExport(profile, path) {
    if (!nativeCanAct || nativeFileExportProcess !== null || !profile || !validNativeExportPath(path)
        || !nativeSnapshot.profiles.some(function(p) { return p.id === profile.uuid })) return false
    var context = {id:profile.uuid, instanceId:nativeSnapshot.instanceId, revision:nativeSnapshot.revision, path:path}
    nativeFileExportContext = context
    nativeFileExportKind = "profile"
    nativeFileExportStatus = "pending"
    nativeFileExportProcess = nativeFileExportComponent.createObject(root, {
      command:["bash", backendPath, "native-profile-file", profile.uuid]})
    if (nativeFileExportProcess === null) { nativeFileExportContext = null; nativeFileExportStatus = "failed"; return false }
    nativeFileExportProcess.context = context
    nativeFileExportProcess.running = true
    return true
  }
  function finishNativeFileExport(process, code, output, error) {
    var context = process.context
    nativeFileExportProcess = null
    try {
      if (process.picking) {
        var accepted = nativeFileExportCurrent(context) && code === 0 && validNativeExportPath(output)
        nativeFileExportContext = null
        if (accepted) {
          if (context.kind === "report") startNativeReportFileExport(output)
          else startNativeFileExport({uuid:context.id}, output)
        } else if (code !== 3) {
          nativeFileExportStatus = error === "File picker unavailable: install zenity, kdialog or yad\n"
            ? "pickerUnavailable" : error === "Invalid desktop helper command\n" ? "helperUnavailable" : "failed"
        }
        nativeExportPickerFinished()
        return
      }
      if (process.writing) {
        nativeFileExportStatus = code === 0 && process.writeAdmitted ? "saved" : "failed"
        nativeFileExportContext = null
        return
      }
      var content = nativeFileExportCurrent(context) && code === 0
        ? (context.kind === "report" ? NativeSnapshot.configurationReport(output, context.revision) : NativeSnapshot.parsePrivateProfileExport(output, context.revision)) : null
      if (content === null) { nativeFileExportStatus = "failed"; nativeFileExportContext = null; return }
      if (context.kind !== "report") content = content.content
      nativeFileExportProcess = nativeFileExportComponent.createObject(root, {
        writing:true, privateInput:context.path + "\n" + content,
        stdinEnabled:true, command:["bash", backendPath, "native-export-write"]})
      if (nativeFileExportProcess === null) { nativeFileExportStatus = "failed"; nativeFileExportContext = null; return }
      nativeFileExportProcess.context = context
      nativeFileExportProcess.running = true
    } finally { process.destroy() }
  }

  // Returns "" when a code is on its way, or why nothing will appear.
  function showQr(profile) {
    if (nativeOwner) return showNativeQr(profile)
    if (!profile || !profile.uuid) return "no such profile"
    if (editProcess.running || pickerProcess.running)
      return "close the open editor or file picker first"
    if (qrProcess.running) {
      // closeQr retracts a render but lets it finish, so the process can be
      // busy with nothing on screen. Say so there rather than dropping the
      // request silently; while a wanted render is still running the window
      // already says what it is doing, so leave it alone.
      if (!_qrWanted) {
        qrName = String(profile.name)
        qrErrorCode = "busy"
      }
      return "another QR code is still rendering"
    }
    closeQr()
    _qrWanted = true
    // Named now, not on exit: the window opens on the request, so its title
    // has to read right while the code is still being rendered.
    qrName = String(profile.name)
    if (!desktopHelpers.qrEncoderAvailable) {
      qrErrorCode = "dependency_missing"
      return ""
    }
    qrLoading = true
    qrProcess.command = ["bash", backendPath, "qr-png", profile.uuid]
    qrProcess.running = true
    return ""
  }

  function closeQr() {
    // Also retracts a request still in flight: the window may close while
    // qr-png runs, and a PNG nobody is waiting for must not linger — the
    // process handler deletes an unwanted result instead of keeping it.
    // The process itself is left to finish: killing qrencode mid-write would
    // strand the file mktemp already created.
    _qrWanted = false
    _nativeQrContext = null
    _nativeQrExportContext = null
    _nativeQrRenderContext = null
    _nativeQrInput = ""
    qrDataUri = ""
    removeQrFile(qrPath)
    qrPath = ""
    qrName = ""
    qrLoading = false
    qrErrorCode = ""
  }

  // Each path gets its own detached remover. A shared Process can have its
  // command overwritten by a second close or an unwanted render result,
  // leaving private-key PNGs behind; detached children also outlive Service
  // destruction long enough to perform this tiny, path-specific cleanup.
  function removeQrFile(path) {
    var knownPath = String(path || "")
    if (knownPath !== "") Quickshell.execDetached(["rm", "-f", "--", knownPath])
  }

  // A shell reload destroys this Service without a window-close signal.  The
  // current PNG is known to this instance, so remove only that path; do not
  // sweep omavless-qr.* broadly because another monitor can legitimately own one.
  Component.onDestruction: {
    closeQr()
    // Omarchy has no uninstall hook: `plugin remove` first unloads this QML,
    // then deletes the checkout. The detached guard waits through hot reloads
    // but cleans runtime units after an explicit disable or checkout removal.
    // Discovery may not have completed before unload. This fixed OS wrapper
    // survives checkout removal, is quiet without the optional package, and
    // the Rust command independently checks committed ownership before effects.
    Quickshell.execDetached(["/bin/sh", "-c", "if [ -x /usr/bin/omavless ]; then exec /usr/bin/omavless plugin watch-removal; fi"])
    if (!nativeOwner)
      Quickshell.execDetached(["bash", backendPath, "watch-plugin-removal"])
  }
  // SIGKILL and a hard shell crash cannot run the destruction handler. The
  // backend identifies PNGs by this shell's parent PID, so startup safely
  // reaps files from a dead previous shell without touching a live monitor.
  Component.onCompleted: Quickshell.execDetached(["bash", backendPath, "cleanup-runtime"])

  function _flushDrops() {
    if (nativeOwner) return
    if (notifyProcess.running || _dropQueue.length === 0) return
    var drop = _dropQueue.shift()
    _notifyDropName = drop.name
    // The backend needs only the opaque UUID to deduplicate the desktop
    // notice. Keep provider-controlled display metadata out of its argv.
    notifyProcess.command = ["bash", backendPath, "notify-drop", drop.uuid]
    notifyProcess.running = true
  }

  function _flushMarkActive() {
    if (nativeOwner) return
    if (markActiveProcess.running || _markQueue.length === 0) return
    _markInFlight = _markQueue
    _markQueue = []
    markActiveProcess.command = ["bash", "-c", markActiveScript, "profile", backendPath].concat(_markInFlight)
    markActiveProcess.running = true
  }

  // Puts rejected text back in front of the user with the reason showing.
  // Deferred through a timer because the editor process that produced the
  // text is still winding down when the rejection lands.
  function retryEdit(uuid, name, text, message) {
    lastError = message
    _editRetryUuid = String(uuid)
    _editRetryName = String(name)
    _editRetryText = String(text)
    editRetryTimer.restart()
  }

  // Refuses an ambiguous replace outright: with several profiles sharing
  // the name, "replace the one that matched first" would silently destroy a
  // profile the user never pointed at. The panel blocks this earlier with a
  // clearer message; this is the backstop for the headless entry points.
  function importFile(path, name) {
    if (nativeOwner) return rejectNativeAction()
    if (busy) return rejectAction("another OmaVLESS operation is already running")
    if (!path || !name) return rejectAction("a config path and name are required")
    if (countByName(name) > 1) {
      return rejectAction("several profiles use the name " + name + " — not replacing an ambiguous match")
    }
    actionRejection = ""
    var existing = findByName(name)
    actionStatus = "Importing " + name + "…"
    runControl(["import", "--", String(name), existing ? existing.uuid : "", String(path)])
    return true
  }

  // Writes a queued editor save once controlProcess is free. Bypasses
  // importText's silent busy-guard on purpose: by the time the text exists
  // the user has already committed the edit, so it either writes now or
  // stays queued — it never just disappears.
  function _flushPendingSave() {
    if (nativeOwner) return
    if (_pendingSaveUuid === "" || busy) return
    var uuid = _pendingSaveUuid
    var name = _pendingSaveName
    var text = _pendingSaveText
    _pendingSaveUuid = ""
    _pendingSaveName = ""
    _pendingSaveText = ""
    // Held so a rejected save can be handed back to the editor instead of
    // being thrown away.
    _editRetryUuid = uuid
    _editRetryName = name
    _editRetryText = text
    actionStatus = "Saving " + name + "…"
    runControl(["import", "--", name, uuid], text)
  }

  function importText(text, name) {
    if (nativeOwner) return rejectNativeAction()
    if (busy) return rejectAction("another OmaVLESS operation is already running")
    if (!text || !name) return rejectAction("config text and a name are required")
    if (countByName(name) > 1) {
      return rejectAction("several profiles use the name " + name + " — not replacing an ambiguous match")
    }
    actionRejection = ""
    var existing = findByName(name)
    actionStatus = "Importing " + name + "…"
    runControl(["import", "--", String(name), existing ? existing.uuid : ""], String(text))
    return true
  }

  // Keep provider filenames readable and strip only control characters.
  function sanitizeName(raw) {
    var base = String(raw || "").split("/").pop()
    base = base.replace(/\.(txt|url|conf)$/i, "")
    base = base.replace(/[\x00-\x1f\x7f]/g, "").trim()
    return base.substring(0, 80)
  }

  function isValidName(name) {
    var value = String(name || "")
    return value.trim() !== "" && value.length <= 80 && !/[\x00-\x1f\x7f]/.test(value)
  }

  function looksLikeConfig(text) {
    return /(^|\s)(vless|trojan|hysteria2|hy2|tuic):\/\//i.test(String(text || ""))
  }

  // QML deliberately does not parse a credential-bearing URI fragment.
  function suggestName() {
    for (var i = 0; i < 100; i++) {
      var name = "Profile " + (i + 1)
      if (!findByName(name)) return name
    }
    return "Profile"
  }

  // Credential-bearing profile text rides on stdin, never in argv: anything in the command line
  // is world-readable through /proc/<pid>/cmdline for as long as the process
    // lives, and the URI contains the access credential.
  function runControl(args, stdinData) {
    if (nativeOwner) return rejectNativeAction()
    _controlError = ""
    _controlOperation = String(args[0])
    _controlStdin = stdinData === undefined ? "" : String(stdinData)
    controlProcess.stdinEnabled = true
    controlProcess.command = ["bash", backendPath].concat(args)
    controlProcess.running = true
  }

  function elide(text) {
    var value = String(text || "").replace(/\s+/g, " ").trim()
    return value.length > 140 ? value.substring(0, 137) + "…" : value
  }

  // Profile storage, conversion, validation and service control live in
  // backend.sh. Desktop integration helpers stay inline.

  // Device names come from the kernel — no spaces, no globs to worry about.
  readonly property string trafficScript:
    "for d in \"$@\"; do\n" +
    "  s=\"/sys/class/net/$d/statistics\"\n" +
    "  [ -r \"$s/rx_bytes\" ] && [ -r \"$s/tx_bytes\" ] || continue\n" +
    "  printf '%s %s %s\\n' \"$d\" \"$(cat \"$s/rx_bytes\")\" \"$(cat \"$s/tx_bytes\")\"\n" +
    "done\n"

  // ping bound to the tunnel device, falling back to the tunnel address:
  // iputils exits 2 for "could not even send" (no such device, a bind the
  // kernel refused) and 1 for "sent, nothing came back". Only the latter is
  // a timeout worth charting, so the fallback is tried on 2 alone — a real
  // timeout must not cost a second probe on every tick. Prints the average
  // RTT in milliseconds.
  readonly property string pingScript:
    "dev=\"$1\"; src=\"$2\"; host=\"$3\"\n" +
    "command -v ping >/dev/null 2>&1 || exit 2\n" +
    "rc=0\n" +
    "out=\"$(ping -n -q -c 1 -W 2 -I \"$dev\" -- \"$host\" 2>/dev/null)\" || rc=$?\n" +
    "if [ \"$rc\" != 0 ] && [ \"$rc\" != 1 ] && [ -n \"$src\" ]; then\n" +
    "  rc=0\n" +
    "  out=\"$(ping -n -q -c 1 -W 2 -I \"$src\" -- \"$host\" 2>/dev/null)\" || rc=$?\n" +
    "fi\n" +
    "[ \"$rc\" = 0 ] || exit \"$rc\"\n" +
    "printf '%s\\n' \"$out\" | awk -F/ '/^rtt|^round-trip/ {print $5; exit}'\n"

  // Two independent providers, queried only after a connection/routing
  // change or an explicit Test. The result is a useful observation of this
  // request, not a claim that every route follows the same policy.
  readonly property string exitIpScript:
    "for url in https://checkip.amazonaws.com https://api.ipify.org; do\n" +
    "  out=\"$(curl --silent --show-error --fail --noproxy '*' --max-time 6 \"$url\")\" || continue\n" +
    "  printf '%s\\n' \"$out\"\n" +
    "  exit 0\n" +
    "done\n" +
    "exit 1\n"

  readonly property string clipboardScript:
    "command -v wl-paste >/dev/null 2>&1 || exit 2\n" +
    "command -v timeout >/dev/null 2>&1 || exit 4\n" +
    "args=(--no-newline)\n" +
    "if wl-paste --list-types 2>/dev/null | grep -Fxq text/plain; then args+=(--type text/plain); fi\n" +
    "timeout 5s wl-paste \"${args[@]}\" 2>/dev/null | head -c 65537\n" +
    "rc=${PIPESTATUS[0]}\n" +
    "[ \"$rc\" = 0 ] && exit 0\n" +
    "[ \"$rc\" = 141 ] && exit 3\n" +
    "exit 4\n"

  readonly property string diagnosticsExportScript:
    "be=\"$1\"\n" +
    "folder=\"$HOME\"\n" +
    "if command -v xdg-user-dir >/dev/null 2>&1; then\n" +
    "  found=\"$(xdg-user-dir DOWNLOAD 2>/dev/null)\"\n" +
    "  [ -n \"$found\" ] && folder=\"$found\"\n" +
    "fi\n" +
    "suggest=\"$folder/omavless-diagnostics.json\"\n" +
    "if command -v zenity >/dev/null 2>&1; then\n" +
    "  dest=\"$(zenity --file-selection --save --confirm-overwrite \\\n" +
    "    --title='Export safe OmaVLESS diagnostics' --filename=\"$suggest\" \\\n" +
    "    --file-filter='JSON | *.json' --file-filter='All files | *')\" || exit 3\n" +
    "elif command -v kdialog >/dev/null 2>&1; then\n" +
    "  dest=\"$(kdialog --getsavefilename \"$suggest\" '*.json|JSON diagnostics')\" || exit 3\n" +
    "elif command -v yad >/dev/null 2>&1; then\n" +
    "  dest=\"$(yad --file --save --confirm-overwrite --title='Export safe OmaVLESS diagnostics' \\\n" +
    "    --filename=\"$suggest\")\" || exit 3\n" +
    "else\n" +
    "  exit 2\n" +
    "fi\n" +
    "[ -n \"$dest\" ] || exit 3\n" +
    "exec bash \"$be\" diagnostics-export -- \"$dest\"\n"

  property string _controlError: ""
  // Which backend command controlProcess is running: special exit codes
  // (6 for an incomplete edit rollback, 20/21 for connect recovery) mean
  // nothing outside their command.
  property string _controlOperation: ""
  property string _controlStdin: ""
  property string _previewKind: ""
  property string _previewPayload: ""
  property string _previewSuggested: ""
  property string _subscriptionUrlUuid: ""
  // True while lastError describes a failed status poll, so a successful
  // poll knows it may clear it.
  property bool _pollError: false
  // One coalesced poll requested while statusProcess was running. This keeps
  // post-control state fresh even if the normal interval is as high as 3600s.
  property bool _refreshAfterStatus: false
  property string _pendingConnect: ""
  property string _exportDest: ""
  property string _copyText: ""
  property string _transientActionStatus: ""
  // The UUID the running details query is about — the answer is filed under
  // it, so a query overtaken by a switch cannot label itself with the new
  // tunnel's UUID. _pingFor does the same for the probe in flight.
  property string _detailsFor: ""
  property string _pingFor: ""
  // uuid -> name of the profiles active at the previous status poll.
  property var _prevActive: ({})
  property string _notifyDropName: ""
  // Exact text of an external-drop warning. Matching the text before clearing
  // prevents a later recovery poll from erasing an unrelated operation error.
  property string _dropWarningText: ""
  // Observed drops waiting for their notify-drop verdict, one at a time.
  property var _dropQueue: []
  // Observed activations ("uuid:epoch") waiting to re-arm their markers,
  // and the batch currently being processed — returned to the queue if the
  // backend fails (clear_intent is idempotent, so replays are safe).
  property var _markQueue: []
  property var _markInFlight: []
  // Epoch milliseconds of the moment the running status poll was requested.
  property double _statusStartedAt: 0
  // A generation identifies one diagnostics-page lifetime. Controller
  // replies from a page that has already closed are ignored.
  property int _advancedDiagnosticsGeneration: 0
  property int _advancedDiagnosticsRequestGeneration: -1
  property bool _advancedDiagnosticsRefreshPending: false
  // False once the QR window closed — a result arriving afterwards is
  // deleted, not displayed.
  property bool _qrWanted: false

  // Each argument is "uuid:observed-epoch"; UUIDs contain no colons. Every
  // pair is attempted; any failure fails the batch, which the caller then
  // requeues whole — replays are idempotent.
  readonly property string markActiveScript:
    "be=\"$1\"; shift\n" +
    "rc=0\n" +
    "for pair in \"$@\"; do bash \"$be\" mark-active \"${pair%%:*}\" \"${pair#*:}\" || rc=1; done\n" +
    "exit $rc\n"
  property string _editUuid: ""
  property string _editName: ""
  property string _editSeed: ""
  // Edited text waiting for controlProcess to free up. The editor can close
  // while another operation runs (busy only gates controlProcess); a save
  // must queue, not silently vanish.
  property string _pendingSaveUuid: ""
  property string _pendingSaveName: ""
  property string _pendingSaveText: ""
  // Last edited text and its config, kept only until the write is known to
  // have succeeded.
  property string _editRetryUuid: ""
  property string _editRetryName: ""
  property string _editRetryText: ""

  Timer {
    id: editRetryTimer
    interval: 60
    repeat: false
    onTriggered: {
      // Still winding down — try again rather than let editConfig's guard
      // silently swallow the retry text.
      if (editProcess.running) {
        editRetryTimer.restart()
        return
      }
      var uuid = root._editRetryUuid
      var name = root._editRetryName
      var text = root._editRetryText
      root._editRetryUuid = ""
      root._editRetryName = ""
      root._editRetryText = ""
      root.editConfig({ uuid: uuid, name: name }, text)
    }
  }

  Timer {
    id: transientStatusTimer
    interval: 3500
    repeat: false
    onTriggered: {
      if (root.actionStatus === root._transientActionStatus)
        root.actionStatus = ""
      root._transientActionStatus = ""
    }
  }

  Timer {
    id: exitIpDelay
    interval: 1800
    repeat: false
    onTriggered: root.refreshExitIp()
  }

  Timer {
    interval: 1000
    repeat: true
    running: root.probingProfiles
    triggeredOnStart: true
    onTriggered: root.probeElapsedSeconds = root._probeStartedAt > 0
      ? Math.max(0, Math.floor((Date.now() - root._probeStartedAt) / 1000))
      : 0
  }

  Timer {
    interval: root.statusPollIntervalMs
    repeat: true
    running: true
    triggeredOnStart: true
    onTriggered: root.refresh()
  }

  // Short-lived by design: refreshIntervalSec is far too coarse for a rate
  // readout, and a 2s cadence is only worth paying for while someone looks.
  Timer {
    interval: 2000
    repeat: true
    running: root.trafficMonitoring && root.activeDevices.length > 0
    triggeredOnStart: true
    onTriggered: root.sampleTraffic()
  }

  // Slower than the traffic tick on purpose: a probe can sit for its whole
  // 2s timeout, and a 30s window of ten samples is what makes the loss
  // figure mean anything.
  Timer {
    interval: 3000
    repeat: true
    running: root.pingMonitoring && root.primaryDevice !== "" && root.pingHost !== ""
    triggeredOnStart: true
    onTriggered: root.samplePing()
  }


  Process {
    id: nativeObservationProcess
    property int availabilityGeneration: -1
    running: false
    command: ["bash", root.backendPath, "native-observation"]
    stdout: StdioCollector { id: nativeObservationStdout; waitForEnd: true }
    onExited: function(exitCode) {
      if (nativeObservationProcess.availabilityGeneration !== root.nativeAvailabilityGeneration) {
        if (!root.nativeRuntimeUnavailable) Qt.callLater(root.refreshNativeObservation)
        return
      }
      root.nativeObservation = exitCode === 0 && !root.nativeRuntimeUnavailable ? NativeSnapshot.parseObservation(nativeObservationStdout.text) : null
      root.nativeRuntimeRefreshing = false
      root.finishNativeModeTransitionObservation()
      root.finishNativeActionTransitionObservation()
    }
  }

  Component {
    id: nativeSubscriptionReadComponent
    Process {
      id: process
      property var context
      stdout: StdioCollector { id: output; waitForEnd: true }
      stderr: StdioCollector { waitForEnd: true }
      onExited: function(code) {
        root.nativeSubscriptionReadProcess = null
        try { root.finishNativeSubscriptionRead(context, code, output.text) } finally { process.destroy() }
      }
    }
  }

  Process {
    id: nativeStopProcess
    running: false
    stdout: StdioCollector { id: nativeStopStdout; waitForEnd: true }
    onExited: function(exitCode) { root.finishNativeTargetedStop(exitCode, nativeStopStdout.text) }
  }

  Process {
    id: nativeActionProcess
    running: false
    stdinEnabled: false
    onStarted: {
      if (root.nativePending && typeof root.nativePending.input === "string") write(root.nativePending.input)
      stdinEnabled = false
    }
    stdout: StdioCollector { id: nativeActionStdout; waitForEnd: true }
    // Raw errors never enter visible state or the shared legacy error channel.
    onExited: function(exitCode) {
      var pendingAction = root.nativePending
      var result = NativeSnapshot.parseActionExit(nativeActionStdout.text, root.nativePending, exitCode)
      var cancelledConnect = result && !result.ok && exitCode !== 73 && pendingAction
        && pendingAction.action === "connect" && result.code === "cancelled"
      var modeAction = root.nativePending && root.nativePending.action === "mode"
      var connectionAction = root.nativePending && (["connect", "disconnect"].indexOf(root.nativePending.action) >= 0
        || (root.nativeConnectionTransition && root.nativeConnectionTransition.action === root.nativePending.action
          && root.nativePending.action.indexOf("profile-") === 0))
      var metadataAction = root.nativePending && !modeAction && !connectionAction
      var subscriptionAction = root.nativePending && root.nativePending.action.indexOf("subscription-") === 0
      var contextualMetadataAction = subscriptionAction || (metadataAction && (
        root.nativePending.action.indexOf("profile-") === 0
        || ["startup-configure", "dns-configure", "routing-preset", "custom-rule-add", "custom-rule-delete"].indexOf(root.nativePending.action) >= 0))
      root.finishNativeEditorAction(result, !result || exitCode === 73 || (!result.ok && result.code === "daemon_restarting"))
      root.finishNativeSubscriptionAction(result, !result || exitCode === 73 || (!result.ok && result.code === "daemon_restarting"))
      root.finishNativeRoutingAction(result, !result || exitCode === 73 || (!result.ok && result.code === "daemon_restarting"))
      if (!result || exitCode === 73) {
        root.nativeOutcomeUnknown = true
        root.nativeActionCode = ""
      } else if (!result.ok && result.code === "daemon_restarting") {
        root.nativeOutcomeUnknown = true
        root.nativeActionCode = result.code
      } else {
        root.nativeOutcomeUnknown = false
        root.nativePending = null
        root.nativeStopAttempt = null
        // Subscription failures have their own contextual banner. Recovery
        // still belongs to the global state and must never be hidden.
        root.nativeActionCode = result.ok || cancelledConnect || (contextualMetadataAction && result.code !== "manual_recovery_required") ? "" : result.code
      }
      if (contextualMetadataAction && result && !result.ok && exitCode !== 73
          && result.code !== "daemon_restarting" && result.code !== "manual_recovery_required") {
        root.nativeMetadataErrorAction = pendingAction.action
        root.nativeMetadataErrorCode = result.code
      }
      if (modeAction) {
        if (result && result.ok) nativeModeTransitionTimeout.restart()
        else {
          nativeModeTransitionTimeout.stop()
          root.nativeModeTransition = null
        }
      }
      if (connectionAction) {
        if (cancelledConnect) {
          root.nativeConnectionTransition = {instanceId:pendingAction.instanceId, revision:pendingAction.revision, action:"disconnect"}
          nativeConnectionTransitionTimeout.restart()
        } else if (result && result.ok) nativeConnectionTransitionTimeout.restart()
        else { nativeConnectionTransitionTimeout.stop(); root.nativeConnectionTransition = null }
      }
      if (result && !result.ok && result.code === "dns_pair_required" && (modeAction || connectionAction)) {
        root.nativeRefusalVerification = {instanceId:pendingAction.instanceId, revision:pendingAction.revision}
        nativeRefusalVerificationTimeout.restart()
      }
      if (metadataAction && result && exitCode !== 73 && result.code !== "daemon_restarting") {
        root.nativeMetadataTransition = {instanceId:pendingAction.instanceId,
          revision:pendingAction.revision, action:pendingAction.action,
          targetId:pendingAction.targetId || "", failed:!result.ok}
        nativeMetadataTransitionTimeout.restart()
      }
      root.nativeObservation = null
      root.refreshAfterChange()
    }
  }

  Component {
    id: nativeRoutingReadComponent
    Process {
      id: process
      property var context
      property string input: ""
      onStarted: { if (stdinEnabled) write(input); input = ""; stdinEnabled = false }
      stdout: StdioCollector { id: output; waitForEnd: true }
      stderr: StdioCollector { waitForEnd: true }
      onExited: function(code) {
        root._nativeRoutingRead = null
        var stale = !root.nativeRoutingCurrent(context)
        try { root.finishNativeRoutingRead(context, code, output.text) } finally { process.destroy() }
        // A page reopen or a newer snapshot may have waited for this reader.
        // Retry only stale reads, never a genuine backend/parser failure.
        if (stale && root.nativeRoutingToolsVisible && root.nativeFactsCurrent && !root.nativeRoutingBusy && !root._nativeRulesFence)
          Qt.callLater(root.loadCustomRules)
      }
    }
  }

  Component {
    id: nativeEditorReadComponent
    Process {
      id: process
      property var context
      stdout: StdioCollector { id: output; waitForEnd: true }
      stderr: StdioCollector { waitForEnd: true }
      onExited: function(code) {
        root.nativeEditorReadProcess = null
        try { root.finishNativeEditorRead(context, code, output.text) } finally { process.destroy() }
      }
    }
  }

  Component {
    id: nativeEditorComponent
    Process {
      id: process
      property var context
      onStarted: {
        if (root.nativeEditorContextCurrent(context)) write(root._nativeEditorSeed)
        root._nativeEditorSeed = ""
        stdinEnabled = false
      }
      stdout: StdioCollector { id: output; waitForEnd: true }
      stderr: StdioCollector { id: error; waitForEnd: true }
      onExited: function(code) {
        root.nativeEditorProcess = null
        try { root.finishNativeEditor(context, code, output.text, error.text) } finally { process.destroy() }
      }
    }
  }

  Process {
    id: statusProcess
    property int availabilityGeneration: -1
    running: false
    command: ["bash", root.backendPath, "status"]
    stdout: StdioCollector {
      id: statusStdout
      waitForEnd: true
    }
    stderr: StdioCollector {
      id: statusStderr
      waitForEnd: true
    }
    onExited: function(exitCode) {
      if (statusProcess.availabilityGeneration !== root.nativeAvailabilityGeneration) {
        root._refreshAfterStatus = false
        Qt.callLater(root.refreshAfterChange)
        return
      }
      // A failed poll must not read as "disconnected" — keep the last known
      // state and say why it could not be refreshed.
      if (exitCode === 70 || exitCode === 71) root.enterNativeReadOnly()
      if (exitCode === 0 && root.applyStatus(statusStdout.text)) {
        root.statusFailureCount = 0
      } else {
        root.nativeRuntimeRefreshing = false
        if (root.nativeOwner) root.nativeSnapshotFailed = true
        if (root.nativeModeTransition && !root.nativeActionRunning) {
          nativeModeTransitionTimeout.stop()
          root.nativeModeTransition = null
        }
        if (root.nativeConnectionTransition && !root.nativeActionRunning) {
          nativeConnectionTransitionTimeout.stop()
          root.nativeConnectionTransition = null
        }
        root.lastError = root.nativeOwner ? "Native metadata is unavailable"
          : root.elide(statusStderr.text || "Failed to read OmaVLESS status")
        root._pollError = true
        root.statusFailureCount = Math.min(root.statusFailureCount + 1, 5)
        if (root.nativeOwner) Qt.callLater(root.refreshNativeObservation)
      }
      if (root._refreshAfterStatus) {
        root._refreshAfterStatus = false
        Qt.callLater(root.refreshAfterChange)
      } else root._nativeStatusSettled = true
    }
  }

  // Kept out of runControl: these return data rather than pass/fail, and a
  // file dialog can sit open for a while — `busy` would freeze the panel.
  Process {
    id: nativeImportSource
    running: false
    command: []
    onStarted: {
      var context = root._nativeSourceContext
      if (context) {
        var path = context.path
        context.path = ""
        if (path && root.nativeImportCurrent(context)) write(path)
      }
      stdinEnabled = false
    }
    stdout: StdioCollector { id: nativeImportSourceOut; waitForEnd: true }
    stderr: StdioCollector { id: nativeImportSourceError; waitForEnd: true }
    onExited: function(code) { root.finishNativeImportSource(code, nativeImportSourceOut.text, nativeImportSourceError.text) }
  }

  Process {
    id: nativeImportPreview
    running: false
    command: ["bash", backendPath, "native-import-preview"]
    stdinEnabled: true
    onStarted: {
      if (root._nativePreviewContext) write(root._nativePreviewContext.input)
      stdinEnabled = false
    }
    stdout: StdioCollector { id: nativeImportPreviewOut; waitForEnd: true }
    // Drain but never publish backend/parser error fragments.
    stderr: StdioCollector { waitForEnd: true }
    onExited: function(code) { root.finishNativeImportPreview(code, nativeImportPreviewOut.text) }
  }

  Process {
    id: pickerProcess
    running: false
    command: ["bash", backendPath, "pick-file"]
    stdout: StdioCollector {
      id: pickerStdout
      waitForEnd: true
    }
    stderr: StdioCollector {
      id: pickerStderr
      waitForEnd: true
    }
    onExited: function(exitCode) {
      root.actionStatus = ""
      if (exitCode === 2) {
        root.lastError = root.elide(pickerStderr.text
          || "File import unavailable — file picker missing. Run “omarchy pkg add zenity”")
        return
      }
      // Exit 3 is the user pressing Cancel; say nothing.
      if (exitCode === 3) return
      if (exitCode !== 0) {
        root.lastError = "Could not open the file picker"
        return
      }
      var path = String(pickerStdout.text || "").trim()
      if (path !== "") root.previewImport("file", path, root.sanitizeName(path))
    }
  }

  Process {
    id: editProcess
    running: false
    command: []
    stdinEnabled: false
    onStarted: {
      if (root._editSeed !== "") write(root._editSeed)
      root._editSeed = ""
      stdinEnabled = false
    }
    stdout: StdioCollector {
      id: editStdout
      waitForEnd: true
    }
    stderr: StdioCollector {
      id: editStderr
      waitForEnd: true
    }
    onExited: function(exitCode) {
      var uuid = root._editUuid
      var name = root._editName
      root._editUuid = ""
      root._editName = ""
      root.actionStatus = ""
      if (exitCode === 2) {
        root.desktopHelperErrorCode = "config_editor_missing"
        root.lastError = root.configEditorMissingFallback
        root.editFailed(root.lastError)
        return
      }
      // 3 = Cancel, 4 = nothing changed; neither is worth a message.
      if (exitCode === 3 || exitCode === 4) {
        root.editFinished()
        return
      }
      if (exitCode !== 0) {
        root.lastError = root.elide(editStderr.text || "Could not open " + name)
        root.editFailed(root.lastError)
        return
      }
      var text = String(editStdout.text || "")
      if (!root.looksLikeConfig(text)) {
        root.retryEdit(uuid, name, text, "Not saved: that is not a supported profile link")
        return
      }
      // Queued rather than written directly: busy only gates controlProcess,
      // so another operation may be mid-flight right now. The queue drains
      // from controlProcess.onExited — the save waits its turn instead of
      // being dropped.
      root._pendingSaveUuid = uuid
      root._pendingSaveName = name
      root._pendingSaveText = text
      Qt.callLater(root._flushPendingSave)
    }
  }

  Process {
    id: clipboardProcess
    running: false
    command: ["bash", "-c", root.clipboardScript, "profile"]
    stdout: StdioCollector {
      id: clipboardStdout
      waitForEnd: true
    }
    onExited: function(exitCode) {
      root.actionStatus = ""
      if (exitCode === 2) {
        root.lastError = "wl-clipboard is not installed"
        return
      }
      var text = String(clipboardStdout.text || "")
      if (exitCode === 3 || text.length > 65536) {
        root.lastError = "Clipboard content is too large to import"
        return
      }
      if (exitCode !== 0) {
        root.lastError = "Could not read the clipboard"
        return
      }
      root.previewImport("text", text, root.suggestName())
    }
  }

  Process {
    id: previewProcess
    running: false
    command: []
    stdinEnabled: false
    onStarted: {
      if (root._previewKind === "text") write(root._previewPayload)
      stdinEnabled = false
    }
    stdout: StdioCollector {
      id: previewStdout
      waitForEnd: true
    }
    stderr: StdioCollector {
      id: previewStderr
      waitForEnd: true
    }
    onExited: function(exitCode) {
      var kind = root._previewKind
      var payload = root._previewPayload
      var suggested = root._previewSuggested
      root._previewKind = ""
      root._previewPayload = ""
      root._previewSuggested = ""
      root.actionStatus = ""
      if (exitCode !== 0) {
        root.lastError = root.elide(previewStderr.text || "Could not classify that import")
        return
      }
      var result
      try { result = JSON.parse(String(previewStdout.text || "")) } catch (error) {
        root.lastError = "Import preview returned invalid data"
        return
      }
      if (!result || result.version !== 1
          || (result.kind !== "profile" && result.kind !== "subscription")) {
        root.lastError = "Import preview returned invalid data"
        return
      }
      if (result.kind === "subscription") {
        if (typeof result.suggestedName !== "string"
            || result.suggestedName === "" || result.suggestedName.length > 80
            || typeof result.duplicate !== "boolean") {
          root.lastError = "Import preview returned invalid data"
          return
        }
        if (result.duplicate) {
          root.lastError = "That subscription URL is already added"
          return
        }
        root.lastError = ""
        root.subscriptionImportReady(
          kind, payload, root.plainText(result.suggestedName, 80))
        return
      }
      var value = result.profile
      if (!value || value.version !== 1
          || typeof value.protocol !== "string"
          || root.capabilities.protocols.indexOf(value.protocol) < 0
          || typeof value.server !== "string" || value.server === ""
          || value.server.length > 253 || typeof value.port !== "number"
          || !isFinite(value.port) || value.port < 1 || value.port > 65535
          || ["tcp", "ws", "http", "h2", "grpc", "xhttp", "quic", "udp"].indexOf(value.transport) < 0
          || ["none", "tls", "reality", "wireguard"].indexOf(value.security) < 0
          || typeof value.sni !== "string" || value.sni.length > 253
          || typeof value.flow !== "string" || value.flow.length > 64
          || typeof value.insecure !== "boolean"
          || typeof value.advancedXhttp !== "boolean"
          || typeof value.experimental !== "boolean"
          || !Array.isArray(value.experimentalFeatures)
          || value.experimentalFeatures.length > 8
          || typeof value.compatibilityNote !== "string"
          || value.compatibilityNote.length > 1000
          || typeof value.credentialHint !== "string"
          || !/^••••(?:[0-9a-f]{4})?$/i.test(value.credentialHint)
          || typeof value.suggestedName !== "string" || value.suggestedName.length > 80) {
        root.lastError = "Profile preview returned invalid data"
        return
      }
      var experimentalFeatures = []
      for (var feature = 0; feature < value.experimentalFeatures.length; feature++) {
        if (typeof value.experimentalFeatures[feature] !== "string"
            || value.experimentalFeatures[feature].length > 64) {
          root.lastError = "Profile preview returned invalid data"
          return
        }
        experimentalFeatures.push(root.plainText(value.experimentalFeatures[feature], 64))
      }
      root.importPreview = {
        protocol: root.plainText(value.protocol, 32),
        server: root.plainText(value.server, 253), port: Math.floor(value.port),
        transport: value.transport, security: value.security,
        sni: root.plainText(value.sni, 253), flow: root.plainText(value.flow, 64),
        insecure: value.insecure, advancedXhttp: value.advancedXhttp,
        experimental: value.experimental, experimentalFeatures: experimentalFeatures,
        compatibilityNote: root.plainText(value.compatibilityNote, 1000),
        credentialHint: value.credentialHint,
        suggestedName: root.plainText(value.suggestedName, 80)
      }
      root.lastError = ""
      root.importReady(kind, payload,
        root.importPreview.suggestedName !== "" ? root.importPreview.suggestedName : suggested)
    }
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
        root._nativeDiagnosticsProcess = null
        try { root.finishNativeDiagnostics(generation, instance, code, sampleOutput.text) }
        finally { sample.destroy() }
      }
    }
  }

  Process {
    id: advancedDiagnosticsProcess
    running: false
    command: []
    stdout: StdioCollector {
      id: advancedDiagnosticsStdout
      waitForEnd: true
    }
    // Collected only to drain the child pipe. Public UI errors are stable and
    // never echo controller/configuration details from stderr.
    stderr: StdioCollector { waitForEnd: true }
    onExited: function(exitCode) {
      var stale = root.nativeOwner || !root.diagnosticsPageVisible
        || root._advancedDiagnosticsRequestGeneration !== root._advancedDiagnosticsGeneration
      if (!stale) {
        if (exitCode === 0
            && root.applyAdvancedDiagnostics(advancedDiagnosticsStdout.text)) {
          root.advancedDiagnosticsErrorCode = ""
          root.advancedDiagnosticsError = ""
        } else {
          root.advancedDiagnosticsErrorCode = "unavailable"
          root.advancedDiagnosticsError = "Live Mihomo diagnostics are unavailable"
        }
      }
      if (root._advancedDiagnosticsRefreshPending && root.diagnosticsPageVisible) {
        root._advancedDiagnosticsRefreshPending = false
        Qt.callLater(root.refreshAdvancedDiagnostics)
      }
    }
  }

  Process {
    id: diagnosticsProcess
    running: false
    command: []
    stdout: StdioCollector {
      id: diagnosticsStdout
      waitForEnd: true
    }
    stderr: StdioCollector {
      id: diagnosticsStderr
      waitForEnd: true
    }
    onExited: function(exitCode) {
      if (exitCode === 3) {
        root.diagnosticsStatus = ""
        return
      }
      if (exitCode === 0) {
        root.diagnosticsStatus = "Saved with private file permissions"
        return
      }
      root.diagnosticsStatus = exitCode === 2
        ? "No file picker found — install zenity, kdialog or yad"
        : root.elide(diagnosticsStderr.text || "Could not export diagnostics")
    }
  }

  Process {
    id: exportProcess
    running: false
    command: []
    stderr: StdioCollector {
      id: exportStderr
      waitForEnd: true
    }
    onExited: function(exitCode) {
      var dest = root._exportDest
      root._exportDest = ""
      if (exitCode === 0) {
        // Success worth stating: the visible outcome is a file somewhere
        // else, not a change in the panel.
        root.showTransientStatus("Exported to " + dest)
      } else {
        root.actionStatus = ""
        root.lastError = root.elide(exportStderr.text || "Export failed")
      }
    }
  }


  Process {
    id: copyProcess
    running: false
    command: root.nativeOwner ? ["bash", root.backendPath, "native-clipboard-copy"] : ["wl-copy"]
    stdinEnabled: false
    onStarted: {
      write(root._copyText)
      root._copyText = ""
      stdinEnabled = false
    }
    onExited: function(exitCode) {
      if (root._nativeSupportCopy) {
        root._nativeSupportCopy = false
        root.nativeSupportStatus = exitCode === 0 ? "copied" : "failed"
        return
      }
      if (exitCode === 0) root.showTransientStatus("Copied to clipboard")
      else {
        root.actionStatus = ""
        root.lastError = "Could not copy to the clipboard — is wl-clipboard installed?"
      }
    }
  }

  Component {
    id: nativeQrExportComponent
    Process {
      id: process
      running: false
      stdout: StdioCollector { id: output; waitForEnd: true }
      stderr: StdioCollector { waitForEnd: true }
      onExited: function(code) {
        root.disposeNativeQrProcess("export", process, code, output.text, "")
      }
    }
  }

  Component {
    id: nativeFileExportComponent
    Process {
      id: process
      property var context: null
      property bool picking: false
      property bool writing: false
      property bool writeAdmitted: false
      property string privateInput: ""
      running: false
      onStarted: {
        if (picking) {
          write(privateInput)
          privateInput = ""
          stdinEnabled = false
        } else if (writing) {
          writeAdmitted = root.nativeFileExportCurrent(context)
          if (writeAdmitted) write(privateInput)
          privateInput = ""
          stdinEnabled = false
        }
      }
      // Interactive selection has no artificial human-response deadline.
      property Timer watchdog: Timer { interval: 15000; running: process.running && !process.picking; onTriggered: process.signal(9) }
      stdout: StdioCollector { id: output; waitForEnd: true }
      stderr: StdioCollector { id: pickerError; waitForEnd: true }
      onExited: function(code) { privateInput = ""; root.finishNativeFileExport(process, code, output.text, pickerError.text) }
    }
  }

  Component {
    id: nativeCoreSetupComponent
    Process {
      id: process
      property int generation: 0
      running: false
      property Timer watchdog: Timer { interval: 8000; running: process.running; onTriggered: process.signal(9) }
      stdout: StdioCollector { id: output; waitForEnd: true }
      stderr: StdioCollector { waitForEnd: true }
      onExited: function(code) { root.finishNativeCoreSetup(process, code, output.text) }
    }
  }
  Component {
    id: nativeProfileDetailsComponent
    Process {
      id: process
      property var context: null
      running: false
      property Timer watchdog: Timer { interval: 8000; running: process.running; onTriggered: process.signal(9) }
      stdout: StdioCollector { id: output; waitForEnd: true }
      stderr: StdioCollector { waitForEnd: true }
      onExited: function(code) { root.finishNativeProfileDetails(process, code, output.text) }
    }
  }

  Component {
    id: nativeQrRenderComponent
    Process {
      id: process
      running: false
      stdinEnabled: false
      onStarted: {
        if (root.nativeQrCurrent(root._nativeQrRenderContext)) write(root._nativeQrInput)
        root._nativeQrInput = ""
        stdinEnabled = false
      }
      stdout: StdioCollector { id: output; waitForEnd: true }
      stderr: StdioCollector { id: error; waitForEnd: true }
      onExited: function(code) {
        root.disposeNativeQrProcess("render", process, code, output.text, error.text)
      }
    }
  }

  Process {
    id: qrProcess
    running: false
    command: []
    stdout: StdioCollector {
      id: qrStdout
      waitForEnd: true
    }
    stderr: StdioCollector {
      id: qrStderr
      waitForEnd: true
    }
    onExited: function(exitCode) {
      root.qrLoading = false
      var path = exitCode === 0 ? String(qrStdout.text || "").trim() : ""
      // The window closed while we rendered: nobody is waiting for this, and
      // a successful result is key material — delete it and say nothing.
      if (!root._qrWanted) {
        root.removeQrFile(path)
        return
      }
      if (exitCode === 0 && path !== "") {
        root.qrPath = path
      } else {
        // 2 is the backend's fixed dependency-missing exit. All other
        // backend/qrencode output remains private and becomes one safe code.
        root.qrErrorCode = exitCode === 2 ? "dependency_missing" : "render_failed"
      }
    }
  }

  Process {
    id: notifyProcess
    running: false
    command: []
    onExited: function(exitCode) {
      var name = root._notifyDropName
      root._notifyDropName = ""
      // 0 = the first observer of an external drop, 2 = another monitor saw
      // the same drop after the desktop notification was already sent. Both
      // bars still turn urgent; only the toast is deduplicated by the backend.
      if ((exitCode === 0 || exitCode === 2) && name !== "" && !root.active) {
        var message = "Profile " + name + " was deactivated"
        root._dropWarningText = message
        root.lastError = message
      }
      Qt.callLater(root._flushDrops)
    }
  }

  Process {
    id: markActiveProcess
    running: false
    command: []
    onExited: function(exitCode) {
      if (exitCode === 0) {
        root._markInFlight = []
        // Drain whatever queued while this batch ran.
        Qt.callLater(root._flushMarkActive)
      } else {
        // Give the batch back and retry on the next poll — an immediate
        // retry against a persistently failing backend would spin.
        root._markQueue = root._markInFlight.concat(root._markQueue)
        root._markInFlight = []
      }
    }
  }

  Process {
    id: trafficProcess
    running: false
    command: []
    stdout: StdioCollector {
      id: trafficStdout
      waitForEnd: true
    }
    onExited: function(exitCode) {
      if (exitCode === 0) root.applyTraffic(trafficStdout.text)
    }
  }

  Process {
    id: exitIpProcess
    running: false
    command: ["bash", "-c", root.exitIpScript]
    stdout: StdioCollector {
      id: exitIpStdout
      waitForEnd: true
    }
    onExited: function(exitCode) {
      var stillCurrent = root._exitIpFor === root.primaryUuid + "|" + root.routing.mode
      var parsed = exitCode === 0 ? root.parsePublicIp(exitIpStdout.text) : ""
      root.exitIpFetching = false
      if (!stillCurrent || !root.active) return
      root.exitIp = parsed
      root.exitIpFailed = parsed === ""
    }
  }

  Process {
    id: detailsProcess
    running: false
    command: []
    stdout: StdioCollector {
      id: detailsStdout
      waitForEnd: true
    }
    onExited: function(exitCode) {
      // A failure says nothing in lastError: this is a decoration on a panel
      // whose actual job — listing and switching tunnels — is unaffected,
      // and the grid already reads "--" with no data.
      // A switch mid-query answered about the tunnel that just left, and the
      // fetch that switch triggered was refused by the busy guard — so the
      // stale answer schedules the one the panel is actually waiting for.
      // Only staleness retries: a query that simply failed is left alone,
      // because retrying a persistent failure would spin.
      var stale = root._detailsFor !== root.primaryUuid
      if (exitCode === 0 && !stale) root.applyDetails(detailsStdout.text)
      root._detailsFor = ""
      if (stale && root.primaryUuid !== "") Qt.callLater(root.fetchDetails)
    }
  }

  Process {
    id: pingProcess
    running: false
    command: []
    stdout: StdioCollector {
      id: pingStdout
      waitForEnd: true
    }
    onExited: function(exitCode) {
      // The tunnel moved, or the panel closed and emptied the window, while
      // this probe was in flight: its answer belongs to neither.
      var stale = root._pingFor !== root.primaryUuid || !root.pingMonitoring
      root._pingFor = ""
      if (stale) {
        root._manualPingRequested = false
        return
      }
      if (exitCode === 1) {
        root.addPingSample(-1)
        root._manualPingRequested = false
        return
      }
      if (exitCode !== 0) {
        root._manualPingRequested = false
        return
      }
      var ms = parseFloat(String(pingStdout.text || "").trim())
      if (isFinite(ms) && ms >= 0) root.addPingSample(ms)
      root._manualPingRequested = false
    }
  }

  Process {
    id: probeProcess
    running: false
    command: []
    stdout: SplitParser {
      onRead: function(line) {
        if (!root.applyProbeEvent(line, root.probingSubscriptionUuid))
          root._probeStreamValid = false
      }
    }
    stderr: StdioCollector {
      id: probeStderr
      waitForEnd: true
    }
    onExited: function(exitCode) {
      var target = root.probingSubscriptionUuid
      var cancelled = root._probeCancelRequested
      root.probingSubscriptionUuid = ""
      root._probeStartedAt = 0
      root._probeCancelRequested = false
      root._probeName = ""
      if (root.nativeOwner) return
      if (cancelled) {
        root.subscriptionError = ""
        root.subscriptionStatus = "Server test cancelled"
        root._probeSawComplete = false
        return
      }
      if (exitCode !== 0) {
        root.subscriptionStatus = ""
        root.subscriptionError = root.elide(
          probeStderr.text || "Could not test subscription endpoints"
        )
        return
      }
      if (!root._probeSawComplete || !root._probeStreamValid) {
        root.subscriptionStatus = ""
        root.subscriptionError = "Could not read endpoint test results"
        return
      }
      var summary = root._probeSummary
      root.subscriptionError = ""
      var nextTimes = Object.assign({}, root.subscriptionProbeTimes)
      nextTimes[target] = Date.now()
      root.subscriptionProbeTimes = nextTimes
      root.subscriptionStatus = "Tested " + summary.tested
        + (summary.tested === 1 ? " server" : " servers")
      if (summary.unavailable > 0)
        root.subscriptionStatus += " · " + summary.unavailable + " unavailable"
      if (summary.unresolved > 0)
        root.subscriptionStatus += " · " + summary.unresolved + " DNS failed"
      root._probeSawComplete = false
    }
  }

  Process {
    id: subscriptionUrlProcess
    running: false
    command: []
    stdout: StdioCollector {
      id: subscriptionUrlStdout
      waitForEnd: true
    }
    stderr: StdioCollector {
      id: subscriptionUrlStderr
      waitForEnd: true
    }
    onExited: function(exitCode) {
      var uuid = root._subscriptionUrlUuid
      root._subscriptionUrlUuid = ""
      if (exitCode === 0) {
        root.subscriptionUrlReady(uuid, String(subscriptionUrlStdout.text || "").trim())
      } else {
        root.subscriptionError = root.elide(subscriptionUrlStderr.text || "Could not load subscription editor")
      }
    }
  }

  Process {
    id: customRulesProcess
    running: false
    command: []
    stdout: StdioCollector {
      id: customRulesStdout
      waitForEnd: true
    }
    stderr: StdioCollector {
      id: customRulesStderr
      waitForEnd: true
    }
    onExited: function(exitCode) {
      if (exitCode !== 0) {
        root.routingToolError = root.elide(customRulesStderr.text || "Could not load custom rules")
        return
      }
      var payload
      try { payload = JSON.parse(String(customRulesStdout.text || "")) } catch (error) {
        root.routingToolError = "Custom rule data is invalid"
        return
      }
      if (!payload || payload.version !== 1 || !Array.isArray(payload.rules)
          || payload.rules.length > 128) {
        root.routingToolError = "Custom rule data is invalid"
        return
      }
      var rules = []
      var ids = {}
      for (var i = 0; i < payload.rules.length; i++) {
        var item = payload.rules[i]
        if (!item || typeof item.id !== "string" || item.id === ""
            || item.id.length > 64 || ids[item.id] !== undefined
            || ["domain", "suffix", "ipcidr"].indexOf(item.kind) < 0
            || ["proxy", "direct", "reject"].indexOf(item.action) < 0
            || typeof item.value !== "string" || item.value === ""
            || item.value.length > 1024) {
          root.routingToolError = "Custom rule data is invalid"
          return
        }
        ids[item.id] = true
        rules.push({
          id: item.id, kind: item.kind,
          value: root.plainText(item.value, 1024), action: item.action
        })
      }
      root.customRules = rules
      root.routingToolError = ""
    }
  }

  Process {
    id: routeCheckProcess
    running: false
    command: []
    stdinEnabled: false
    onStarted: {
      write(root._routeCheckInput)
      root._routeCheckInput = ""
      stdinEnabled = false
    }
    stdout: StdioCollector {
      id: routeCheckStdout
      waitForEnd: true
    }
    stderr: StdioCollector {
      id: routeCheckStderr
      waitForEnd: true
    }
    onExited: function(exitCode) {
      root.routingToolStatus = ""
      if (exitCode !== 0) {
        root.routingToolError = root.elide(routeCheckStderr.text || "Could not check that route")
        return
      }
      var payload
      try { payload = JSON.parse(String(routeCheckStdout.text || "")) } catch (error) {
        root.routingToolError = "Route check returned invalid data"
        return
      }
      if (!payload || payload.version !== 1 || typeof payload.query !== "string"
          || payload.query.length > 1024
          || ["vpn", "direct", "block", "unknown"].indexOf(payload.outcome) < 0
          || typeof payload.ruleType !== "string" || payload.ruleType.length > 80
          || typeof payload.rulePayload !== "string" || payload.rulePayload.length > 256
          || typeof payload.target !== "string" || payload.target.length > 80
          || typeof payload.source !== "string" || payload.source.length > 32) {
        root.routingToolError = "Route check returned invalid data"
        return
      }
      root.routeCheckResult = {
        query: root.plainText(payload.query, 1024), outcome: payload.outcome,
        ruleType: root.plainText(payload.ruleType, 80),
        rulePayload: root.plainText(payload.rulePayload, 256),
        target: root.plainText(payload.target, 80), source: payload.source
      }
      root.routingToolError = ""
    }
  }

  Process {
    id: controlProcess
    running: false
    command: []
    stdinEnabled: false
    onStarted: {
      if (root._controlStdin !== "") write(root._controlStdin)
      root._controlStdin = ""
      stdinEnabled = false
    }
    stdout: StdioCollector {
      id: controlStdout
      waitForEnd: true
    }
    stderr: StdioCollector {
      id: controlStderr
      waitForEnd: true
      onStreamFinished: root._controlError = text
    }
    onExited: function(exitCode) {
      var op = root._controlOperation
      root._controlOperation = ""
      var subscriptionOperation = op.indexOf("subscription-") === 0
      var routingOperation = op.indexOf("custom-rule-") === 0
        || op === "rule-providers-refresh"
      var completedEditorSave = op === "import" && root._editRetryName !== ""
      // 6 means import needs manual recovery: rollback or incomplete-profile
      // cleanup kept one or more replacements. Never reopen an editor
      // automatically: another save could hide that recovery state.
      var importStateUnknown = op === "import" && exitCode === 6
      if (exitCode === 0) {
        if (root._pendingConnect !== "") root.rememberLast(root._pendingConnect)
        root.lastError = ""
        root._dropWarningText = ""
        root.actionStatus = ""
        root._editRetryUuid = ""
        root._editRetryName = ""
        root._editRetryText = ""
        if (completedEditorSave) root.editFinished()
        if (routingOperation) {
          root.routingToolError = ""
          if (op === "rule-providers-refresh") {
            var updateResult = null
            try { updateResult = JSON.parse(String(controlStdout.text || "{}")) } catch (error) {}
            var updated = updateResult && typeof updateResult.updated === "number"
              ? Math.floor(updateResult.updated) : 0
            root.routingToolStatus = updated > 0
              ? "Updated " + updated + (updated === 1 ? " rule set" : " rule sets")
              : "Rule data updated"
            Qt.callLater(root.refreshAdvancedDiagnosticsAfterChange)
          } else {
            root.routingToolStatus = op === "custom-rule-delete"
              ? "Custom rule removed" : "Custom rule saved"
            Qt.callLater(root.loadCustomRules)
          }
        }
        if (subscriptionOperation) {
          var result = null
          try { result = JSON.parse(String(controlStdout.text || "{}")) } catch (error) {}
          if (op === "subscription-delete") root.subscriptionStatus = "Subscription removed"
          else if (result && typeof result.total === "number") {
            var total = Math.floor(result.total)
            root.subscriptionStatus = "Updated " + total
              + (total === 1 ? " profile" : " profiles")
            if (result.skipped > 0) root.subscriptionStatus += " · skipped " + Math.floor(result.skipped)
            if (result.stale > 0) {
              var stale = Math.floor(result.stale)
              root.subscriptionStatus += " · " + stale
                + (stale === 1 ? " stale active profile" : " stale active profiles")
            }
          } else root.subscriptionStatus = "Subscriptions updated"
          root.subscriptionError = ""
        }
      } else {
        root.actionStatus = ""
        // 20/21 (connect only): the switch failed; the backend's stderr says
        // whether the previous tunnels were restored (20) or the rollback
        // itself failed (21). Either way the poll below shows what is up.
        var reason = root.elide(root._controlError || "OmaVLESS operation failed")
        if (importStateUnknown) {
          root.lastError = reason
          root.editFailed(reason)
          root._editRetryUuid = ""
          root._editRetryName = ""
          root._editRetryText = ""
        // A write refused by backend validation must not cost the edit that produced
        // it; hand the text back to the editor with the reason attached.
        } else if (op === "import" && root._editRetryName !== "") {
          root.retryEdit(root._editRetryUuid, root._editRetryName, root._editRetryText, reason)
        } else if (subscriptionOperation) {
          root.subscriptionStatus = ""
          root.subscriptionError = reason
        } else if (routingOperation) {
          root.routingToolStatus = ""
          root.routingToolError = reason
        } else root.lastError = reason
      }
      root._pendingConnect = ""
      root.refreshAfterChange()
      // An edit can move the address, the endpoint or the routes without
      // moving the tunnel, so the grid is refetched even when the primary
      // profile is the one it already describes.
      if (root.trafficMonitoring) Qt.callLater(root.fetchDetails)
      // A save queued while this operation ran; write it now.
      if (root._pendingSaveUuid !== "") Qt.callLater(root._flushPendingSave)
    }
  }
}
