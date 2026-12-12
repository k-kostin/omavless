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

// Headless state for the OmaVLESS widget. backend.sh keeps private links in a
// 0600 store and runs a dedicated Mihomo user service.
Item {
  id: root

  property var settings: ({})
  // Native launcher selection is separate from fresh, coherent runtime facts.
  property bool nativeOwner: false
  property bool nativeQuitPending: false
  readonly property bool nativeQuitting: nativeQuitPending || nativeQuitProcess.running
  property string nativeQuitFeedback: ""
  function quitNativeApplication() {
    if (!nativeCanStop || nativeEditorRunning || imports.busy) return false
    var context = nativeSnapshot && !nativeSnapshotFailed ? nativeSnapshot : nativeObservation
    if (!context) return false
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
  property var nativeSnapshot: null
  property var nativeCatalog: NativePresentation.catalog(null)
  property bool nativeSnapshotFailed: false
  // Automatic first-use presentation must wait for the read requested on open,
  // especially just after an acknowledgement changed persistent completion.
  // Process.running may become false before onExited publishes the snapshot.
  // Keep first-use/reopen behind the completed read, including a queued refresh.
  property bool _nativeStatusSettled: false
  property bool _statusInFlight: false
  readonly property bool nativeStatusRefreshing: _statusInFlight || !_nativeStatusSettled
  property var nativeObservation: null
  QtObject {
    id: actionTransport
    property var request: null
    property bool inFlight: false

    // Feature entry points validate their own context before reserving this transport.
    function submit(action, context, parameters, input, targetId, prepare) {
      if (actionTransport.request || root.nativeActionRunning || root.nativeOutcomeUnknown) return false
      var prefix = action === "dns-configure" ? "qml-dns-" : action === "startup-configure" ? "qml-startup-" : "qml-"
      var operation = prefix + Date.now().toString(36) + "-" + (++root._nativeOperationSerial).toString(36) + "-" + Math.floor(Math.random() * 0x100000000).toString(36)
      var command = ["bash", root.backendPath, "native-" + action, context.instanceId, String(context.revision), operation]
      if (parameters) command = command.concat(parameters)
      var pending = {instanceId:context.instanceId, revision:context.revision, operationId:operation,
        action:action, targetId:targetId || "", command:command, input:input}
      actionTransport.request = pending
      try {
        if (prepare) prepare(pending)
      } catch (_) {
        actionTransport.request = null
        root.nativeActionCode = "internal_error"
        return false
      }
      root.nativeActionCode = ""
      return actionTransport.launch()
    }

    function launch() {
      var pending = actionTransport.request
      if (!pending || root.nativeActionRunning) return false
      actionTransport.inFlight = true
      nativeActionProcess.command = pending.command
      nativeActionProcess.stdinEnabled = typeof pending.input === "string"
      nativeActionProcess.running = true
      return true
    }
  }
  readonly property var nativePending: actionTransport.request ? ({
    action:actionTransport.request.action, operationId:actionTransport.request.operationId,
    targetId:actionTransport.request.targetId
  }) : null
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
  readonly property bool nativeActionRunning: nativeActionProcess.running || actionTransport.inFlight
  readonly property bool nativeFactsCurrent: nativeOwner && !nativeRuntimeUnavailable && !nativeSnapshotFailed
    && NativeSnapshot.coherent(nativeSnapshot, nativeObservation)
    && nativeObservation.availability === "observed"
  readonly property bool nativeCanAct: nativeFactsCurrent && !nativePending && !nativeQuitting && !nativeOutcomeUnknown
    && nativeSnapshot !== null && nativeObservation !== null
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
  readonly property bool nativeStartupAvailable: nativeCanAct && nativeSnapshot !== null && nativeStartupCapability !== null
    && nativeStartupCapability.available && nativeStartupCapability.instanceId === nativeSnapshot.instanceId
    && nativeStartupCapability.revision === nativeSnapshot.revision
  function refreshNativeStartupCapability() {
    if (!nativeFactsCurrent || !nativeSnapshot || !nativeStartupSettingsVisible || _nativeStartupCapabilityRead !== null) return false
    var context = {instanceId:nativeSnapshot.instanceId, revision:nativeSnapshot.revision}
    _nativeStartupCapabilityRead = nativeStartupCapabilityComponent.createObject(root, {context:context})
    if (!_nativeStartupCapabilityRead) { nativeStartupCapability = null; return false }
    _nativeStartupCapabilityRead.running = true
    return true
  }
  function finishNativeStartupCapability(context, code, raw) {
    if (!nativeFactsCurrent || !nativeSnapshot || !nativeStartupSettingsVisible || context.instanceId !== nativeSnapshot.instanceId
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
    && !nativeBatchBusy && nativeSnapshot !== null && nativeSnapshot.dns && nativeSnapshot.dns.source === "bundled"
    && !nativeSnapshot.desired.connected && nativeSnapshot.lastKnownActual === "disconnected"
    && NativePresentation.project(nativeSnapshot, nativeObservation, nativeSnapshotFailed, nativePending, nativeOutcomeUnknown).state === "disconnected"
  function requestNativeDns(preset) {
    if (!nativeCanSaveDns || !nativeSnapshot || !nativeSnapshot.dns || ["preset-default", "google", "cloudflare"].indexOf(preset) < 0
        || preset === nativeSnapshot.dns.preset) return false
    return actionTransport.submit("dns-configure", nativeSnapshot, null, preset)
  }

  function requestNativeStartup(enabled, target, profileId, mode) {
    if (!nativeStartupAvailable || nativeOutcomeUnknown || !nativeSnapshot || typeof enabled !== "boolean" || ["last", "profile"].indexOf(target) < 0
        || ["rule", "global"].indexOf(mode) < 0) return false
    if (target === "last") profileId = ""
    else if (!NativeSnapshot.id(profileId, false)) return false
    var selected = target === "last" ? nativeSnapshot.lastProfileId : profileId
    if (enabled && !nativeSnapshot.profiles.some(function(p) { return p.id === selected && !p.missing && !p.compatibilityIssue })) return false
    var input = (enabled ? "on" : "off") + "\n" + target + "\n" + profileId + "\n" + mode
    return actionTransport.submit("startup-configure", nativeSnapshot, null, input)
  }
  readonly property alias batch: batchOperations.ui
  readonly property bool nativeBatchBusy: batchOperations.nativeBatchBusy
  NativeBatchOperations {
    id: batchOperations
    backendPath: root.backendPath
    nativeOwner: root.nativeOwner
    nativeCanAct: root.nativeCanAct
    nativeFactsCurrent: root.nativeFactsCurrent
    nativeOutcomeUnknown: root.nativeOutcomeUnknown
    nativeSnapshot: root.nativeSnapshot ? ({instanceId:root.nativeSnapshot.instanceId, revision:root.nativeSnapshot.revision,
      subscriptions:root.nativeSnapshot.subscriptions, profiles:root.nativeSnapshot.profiles}) : null
    nextSerial: function() { return ++root._nativeOperationSerial }
    onSettled: function(refreshDiagnostics) {
      root.refreshAfterChange()
      if (refreshDiagnostics && root.diagnosticsPageVisible) root.refreshNativeDiagnostics()
    }
  }

  readonly property alias imports: importFlow.ui
  NativeImport {
    id: importFlow
    backendPath: root.backendPath
    nativeCanAct: root.nativeCanAct
    nativeActionRunning: root.nativeActionRunning
    nativeOutcomeUnknown: root.nativeOutcomeUnknown
    nativeSnapshot: root.nativeSnapshot ? ({instanceId:root.nativeSnapshot.instanceId, revision:root.nativeSnapshot.revision,
      profiles:root.nativeSnapshot.profiles}) : null
    isValidName: function(name) { return root.isValidName(name) }
    openSubscription: function(name, url, kind) { return root.startNativeSubscription("", name, url, kind) }
    submit: function(action, instanceId, revision, input) { return root.submitNativeImport(action, instanceId, revision, input) }
  }

  function submitNativeImport(action, instanceId, revision, input) {
    if (!nativeCanAct || nativeOutcomeUnknown || nativeActionRunning || !nativeSnapshot
        || nativeSnapshot.instanceId !== instanceId || nativeSnapshot.revision !== revision
        || ["profile-import", "profile-bundle-import"].indexOf(action) < 0) return false
    return actionTransport.submit(action, nativeSnapshot, null, input)
  }

  // Feature-owned drafts and reads. Service alone admits and observes mutations.
  property string nativeUsageSubscriptionId: ""
  property string nativeDetailsProfileId: ""
  signal nativeSubscriptionReady(string name, string url, string kind, bool editing)
  signal nativeSubscriptionSaved()
  signal nativeEditorAttention()
  readonly property alias nativeSubscriptionDraft: subscriptionActions.nativeSubscriptionDraft
  readonly property alias nativeSubscriptionCode: subscriptionActions.nativeSubscriptionCode
  readonly property alias nativeSubscriptionSummary: subscriptionActions.nativeSubscriptionSummary
  readonly property alias nativeSubscriptionReasons: subscriptionActions.nativeSubscriptionReasons
  readonly property alias nativeSubscriptionLoading: subscriptionActions.nativeSubscriptionLoading
  readonly property alias nativeSubscriptionStatusId: subscriptionActions.nativeSubscriptionStatusId
  readonly property alias nativeSubscriptionUsage: subscriptionActions.nativeSubscriptionUsage
  readonly property alias nativeSubscriptionUsageStatus: subscriptionActions.nativeSubscriptionUsageStatus
  readonly property alias nativeSubscriptionUsageBusy: subscriptionActions.nativeSubscriptionUsageBusy
  readonly property alias nativeSubscriptionUsageEligible: subscriptionActions.nativeSubscriptionUsageEligible
  readonly property bool nativeEditorHasDraft: profileActions.nativeEditorDraft !== null
  readonly property alias nativeEditorCode: profileActions.nativeEditorCode
  readonly property alias nativeEditorRunning: profileActions.nativeEditorRunning
  readonly property alias nativeProfileDetails: profileActions.nativeProfileDetails
  readonly property alias nativeProfileDetailsStatus: profileActions.nativeProfileDetailsStatus
  readonly property alias nativeProfileDetailsBusy: profileActions.nativeProfileDetailsBusy
  NativeSubscriptions {
    id: subscriptionActions
    backendPath: root.backendPath
    nativeSnapshot: root.nativeSnapshot ? ({instanceId:root.nativeSnapshot.instanceId,
      revision:root.nativeSnapshot.revision, subscriptions:root.nativeSnapshot.subscriptions}) : null
    nativeOwner: root.nativeOwner
    nativeCanAct: root.nativeCanAct
    nativeOutcomeUnknown: root.nativeOutcomeUnknown
    nativeActionRunning: root.nativeActionRunning
    panelVisible: root.panelVisible
    nativeUsageSubscriptionId: root.nativeUsageSubscriptionId
    nextSerial: function() { return ++root._nativeOperationSerial }
    isValidName: root.isValidName
    submit: root.submitCatalogAction
    onNativeSubscriptionReady: function(name, url, kind, editing) { root.nativeSubscriptionReady(name, url, kind, editing) }
    onNativeSubscriptionSaved: root.nativeSubscriptionSaved()
  }

  NativeProfiles {
    id: profileActions
    backendPath: root.backendPath
    nativeSnapshot: root.nativeSnapshot ? ({instanceId:root.nativeSnapshot.instanceId,
      revision:root.nativeSnapshot.revision, profiles:root.nativeSnapshot.profiles}) : null
    nativeOwner: root.nativeOwner
    nativeCanAct: root.nativeCanAct
    nativeFactsCurrent: root.nativeFactsCurrent
    nativePending: root.nativePending !== null
    nativeOutcomeUnknown: root.nativeOutcomeUnknown
    nativeActionRunning: root.nativeActionRunning
    nativeDetailsProfileId: root.nativeDetailsProfileId
    nextSerial: function() { return ++root._nativeOperationSerial }
    isValidName: root.isValidName
    submit: root.submitCatalogAction
    onNativeEditorAttention: root.nativeEditorAttention()
    onEditFinished: root.editFinished()
  }

  function submitCatalogAction(action, targetId, input, fence) {
    if (!nativeCanAct || nativeOutcomeUnknown || nativeActionRunning || !nativeSnapshot || !fence
        || fence.instanceId !== nativeSnapshot.instanceId || fence.revision !== nativeSnapshot.revision
        || ["subscription-add", "subscription-update", "subscription-delete", "subscription-refresh",
            "profile-rename", "profile-favorite", "profile-delete", "profile-replace"].indexOf(action) < 0) return false
    return actionTransport.submit(action, nativeSnapshot, null, input,
      action.indexOf("subscription-") === 0 ? targetId : "", function() {
        if (action.indexOf("profile-") === 0) beginNativeProfileLifecycleTransition(action, targetId)
      })
  }

  function startNativeSubscription(id, name, url, kind) {
    return subscriptionActions.startNativeSubscription(id, name, url, kind)
  }

  function nativeSubscriptionCurrent() {
    return subscriptionActions.nativeSubscriptionCurrent()
  }

  function requestNativeSubscriptionAction(action, id, name, url, fence) {
    return subscriptionActions.requestNativeSubscriptionAction(action, id, name, url, fence)
  }

  function cancelNativeSubscription() {
    return subscriptionActions.cancelNativeSubscription()
  }

  function requestNativeSubscriptionUsage() {
    return subscriptionActions.requestNativeSubscriptionUsage()
  }

  function clearNativeSubscriptionUsage() {
    return subscriptionActions.clearNativeSubscriptionUsage()
  }

  function nativeLocalProfile(profile) {
    return profileActions.nativeLocalProfile(profile)
  }

  function startNativeEditor(profile) {
    return profileActions.startNativeEditor(profile)
  }

  function reopenNativeEditor() {
    return profileActions.reopenNativeEditor()
  }

  function discardNativeEditor() {
    return profileActions.discardNativeEditor()
  }

  function requestNativeProfileAction(action, profileId, value) {
    return profileActions.requestNativeProfileAction(action, profileId, value)
  }

  function resolveTarget(target) {
    return profileActions.resolveTarget(target)
  }

  function countByName(name) {
    return profileActions.countByName(name)
  }

  function refreshNativeProfileDetails() {
    return profileActions.refreshNativeProfileDetails()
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
    var context = action === "disconnect" && (!nativeSnapshot || nativeSnapshotFailed)
      ? nativeObservation : nativeSnapshot
    if (!context) return false
    if (action === "connect" && !context.profiles.some(function(p) { return p.id === profileId && !p.missing && !p.compatibilityIssue })) return false
    var parameters = action === "connect" ? [profileId, mode] : action === "mode" ? [mode] : null
    return actionTransport.submit(action, context, parameters, undefined, "", function(request) {
      nativeRefusalVerificationTimeout.stop()
      nativeRefusalVerification = null
      // An accepted action clears a completed banner, never an editor draft.
      subscriptionActions.clearCodeWithoutDraft()
      if (action === "connect" || action === "disconnect") {
        var prior = NativePresentation.project(nativeSnapshot, nativeObservation, false, null, false)
        nativeConnectionTransition = {instanceId:context.instanceId, revision:context.revision,
          action:action, profileId:profileId,
          switchingProfile:action === "connect" && prior.connected && prior.activeId !== profileId}
        nativeConnectionTransitionTimeout.stop()
      }
      if (action === "mode") nativeModeTransition = {instanceId:context.instanceId,
        revision:context.revision, targetMode:mode, operationId:request.operationId}
    })
  }

  function requestNativeTargetedStop() {
    if (!nativeCanTargetedStop) return false
    var original = actionTransport.request
    if (!original) return false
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
    var original = actionTransport.request
    if (!attempt || !original || original.action !== "connect"
        || attempt.targetOperationId !== original.operationId
        || attempt.instanceId !== original.instanceId || attempt.revision !== original.revision) return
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
    return actionTransport.launch()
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

  function acceptRefreshedNativeState() {
    if (!nativeFactsCurrent || nativeActionRunning || !nativeOutcomeUnknown) return false
    // Human acknowledgement does not claim the old operation succeeded/failed.
    actionTransport.request = null
    nativeStopAttempt = null
    nativeOutcomeUnknown = false
    nativeActionCode = ""
    return true
  }

  function enterNativeReadOnly() {
    nativeOwner = true
  }

  readonly property string backendPath: String(Qt.resolvedUrl("../backend.sh")).replace(/^file:\/\//, "")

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
    return !!(context && nativeOwner && nativeRoutingToolsVisible && nativeFactsCurrent && nativeSnapshot !== null
      && context.generation === _nativeRoutingGeneration && context.instanceId === nativeSnapshot.instanceId
      && context.revision === nativeSnapshot.revision)
  }

  function startNativeRoutingRead(kind, input) {
    if (!nativeRoutingToolsVisible || !nativeFactsCurrent || !nativeSnapshot || nativeRoutingBusy) return false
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
    if (!nativeCanAct || nativeOutcomeUnknown || !nativeSnapshot || nativeRoutingBusy) return false
    if (["routing-preset", "custom-rule-add", "custom-rule-delete"].indexOf(action) < 0) return false
    return actionTransport.submit(action, nativeSnapshot, null, input, "", clearNativeRouting)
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
  property var routeCheckResult: null
  readonly property bool routingToolsLoading: _nativeRoutingRead !== null && _nativeRoutingRead.context.kind === "rules"
  readonly property bool routeChecking: _nativeRoutingRead !== null && _nativeRoutingRead.context.kind === "check"
  property string lastError: ""
  // Live Mihomo data is deliberately page-scoped. It never contributes to
  // lastError, so a controller/API problem cannot turn a healthy VPN shield
  // into a fatal-looking bar state.
  property bool diagnosticsPageVisible: false
  readonly property bool copying: copyProcess.running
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
    if (panelVisible) refreshNativeAppAvailability()
    if (!panelVisible) {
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

  readonly property bool statusProcessRunning: _statusInFlight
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
  readonly property int refreshIntervalSec: intSetting("refreshIntervalSec", 10, 2, 3600)
  readonly property bool showBarThroughput: boolSetting("showBarThroughput", false)
  readonly property bool showExitIp: boolSetting("showExitIp", true)

  property bool nativeStatisticsVisible: false
  readonly property alias nativeStatistics: statistics
  NativeStatistics {
    id: statistics
    backendPath: root.backendPath
    active: root.nativeStatisticsVisible && root.nativeOwner && !root.nativeQuitting
    factsCurrent: root.nativeFactsCurrent
    owner: root.nativeSnapshot ? ({instanceId:root.nativeSnapshot.instanceId, revision:root.nativeSnapshot.revision}) : null
    mutationAllowed: root.nativeCanAct && root.nativeSnapshot !== null && !root.nativeActionRunning && !root.nativeOutcomeUnknown && !root.nativeBatchBusy
      && !root.nativeSnapshot.desired.connected && root.nativeSnapshot.lastKnownActual === "disconnected"
      && NativePresentation.project(root.nativeSnapshot, root.nativeObservation,
        root.nativeSnapshotFailed, root.nativePending, root.nativeOutcomeUnknown).state === "disconnected"
    nextOperationSerial: function() { return ++root._nativeOperationSerial }
  }

  // Traffic sampling: byte counters from /sys for the active tunnels'
  // devices — readable without privilege. This is activity, not health:
  // A proxy profile has no connection state, and a tunnel that is silent is not
  // thereby broken. Sampled on a short timer only while the panel is open.
  property bool nativeTrafficMonitoring: false
  property bool nativePingMonitoring: false
  readonly property var monitoringContext: nativeSnapshot ? ({instanceId:nativeSnapshot.instanceId,
    revision:nativeSnapshot.revision, lastKnownActual:nativeSnapshot.lastKnownActual,
    desired:{connected:nativeSnapshot.desired.connected}}) : null

  NativeTrafficMonitor {
    id: trafficMonitor
    backendPath: root.backendPath
    nativeSnapshot: root.monitoringContext
    nativeOwner: root.nativeOwner
    nativeFactsCurrent: root.nativeFactsCurrent
    nativePending: root.nativePending !== null
    nativeTrafficMonitoring: root.nativeTrafficMonitoring
    fmtRate: root.fmtRate
    fmtSize: root.fmtSize
  }
  NativePingMonitor {
    id: pingMonitor
    backendPath: root.backendPath
    nativeSnapshot: root.monitoringContext
    nativeOwner: root.nativeOwner
    nativeCanAct: root.nativeCanAct
    nativePingMonitoring: root.nativePingMonitoring
    pingHost: root.pingHost
  }
  NativeDiagnostics {
    id: diagnosticsMonitor
    backendPath: root.backendPath
    nativeSnapshot: root.monitoringContext
    nativeOwner: root.nativeOwner
    panelVisible: root.panelVisible
    nativeCanAct: root.nativeCanAct
    diagnosticsPageVisible: root.diagnosticsPageVisible
    plainText: root.plainText
  }

  readonly property alias nativeTrafficFresh: trafficMonitor.nativeTrafficFresh
  readonly property alias nativeTrafficSample: trafficMonitor.nativeTrafficSample
  readonly property alias nativeRxHistory: trafficMonitor.nativeRxHistory
  readonly property alias nativeTxHistory: trafficMonitor.nativeTxHistory
  readonly property alias nativePingEligible: pingMonitor.nativePingEligible
  readonly property alias nativePingFresh: pingMonitor.nativePingFresh
  readonly property alias nativePingSummary: pingMonitor.nativePingSummary
  readonly property alias nativePingStatus: pingMonitor.nativePingStatus
  readonly property alias nativeTestResult: diagnosticsMonitor.nativeTestResult
  readonly property alias nativeTestStatus: diagnosticsMonitor.nativeTestStatus
  readonly property alias nativeTestRunning: diagnosticsMonitor.nativeTestRunning
  readonly property alias advancedDiagnosticsLoading: diagnosticsMonitor.advancedDiagnosticsLoading
  readonly property alias advancedDiagnosticsErrorCode: diagnosticsMonitor.advancedDiagnosticsErrorCode
  readonly property alias loadedRules: diagnosticsMonitor.loadedRules
  readonly property alias loadedRuleTotal: diagnosticsMonitor.loadedRuleTotal
  readonly property alias loadedRulesTruncated: diagnosticsMonitor.loadedRulesTruncated
  readonly property alias loadedRuleProviders: diagnosticsMonitor.loadedRuleProviders
  readonly property alias loadedRuleProviderTotal: diagnosticsMonitor.loadedRuleProviderTotal
  readonly property alias loadedRuleProvidersTruncated: diagnosticsMonitor.loadedRuleProvidersTruncated
  function nativeTrafficValue(key, rate) {
    return trafficMonitor.nativeTrafficValue(key, rate)
  }
  function testNativePing() {
    return pingMonitor.testNativePing()
  }
  function startNativeConnectionTest() {
    return diagnosticsMonitor.startNativeConnectionTest()
  }
  function refreshNativeDiagnostics() {
    return diagnosticsMonitor.refreshNativeDiagnostics()
  }

  readonly property string barThroughput: nativeTrafficFresh && nativeTrafficSample !== null && nativeTrafficSample.rated
    ? "↓" + fmtBytes(nativeTrafficSample.rxRate) + " ↑" + fmtBytes(nativeTrafficSample.txRate) : ""

  readonly property string pingHost: String(setting("pingHost", "1.1.1.1")).trim()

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

  function refresh() {
    if (nativeActionRunning) return false
    // Timer and manual refreshes coalesce. This is not an operation failure:
    // recording it in lastError would make the bar urgent forever after a
    // normal timer overlap, but IPC can still return the rejection reason.
    if (_statusInFlight) {
      actionRejection = "a refresh is already running"
      return false
    }
    actionRejection = ""
    _statusInFlight = true
    _nativeStatusSettled = false
    statusProcess.availabilityGeneration = nativeAvailabilityGeneration
    statusProcess.running = true
    return true
  }

  // Control operations need a post-change snapshot, even if an earlier status
  // poll is in flight. Timers and manual refreshes deliberately do not queue:
  // otherwise a slow status command could keep polling forever.
  function refreshAfterChange() {
    if (_statusInFlight) {
      _refreshAfterStatus = true
      return false
    }
    return refresh()
  }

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

  function applyStatus(raw) {
    if (nativeRuntimeUnavailable) { runtimeInventoryRequested(); return false }
    var snapshot = NativeSnapshot.parse(String(raw || ""), nativeSnapshot)
    if (!snapshot) {
      nativeSnapshotFailed = true
      return false
    }
    enterNativeReadOnly()
    nativeSnapshot = snapshot
    nativeSnapshotFailed = false
    Qt.callLater(refreshNativeObservation)
    lastError = ""
    return true
  }

  function useRoutingPreset(profile, keepMode) {
    if (!routingPresetById(String(profile || ""))) {
      nativeRoutingErrorCode = "error.invalid_argument"
      return false
    }
    return requestNativeRoutingAction("routing-preset", profile + "\n" + (keepMode ? "on" : "off"))
  }

  function loadCustomRules() {
    return startNativeRoutingRead("rules", "")
  }

  function addCustomRule(kind, action, value) {
    var input = String(value || "").trim()
    if (["domain", "suffix", "ipcidr"].indexOf(kind) < 0 || ["proxy", "direct", "reject"].indexOf(action) < 0
        || !NativeSnapshot.text(input, 1024, false) || !NativeSnapshot.editorText(input, 1024)) {
      nativeRoutingErrorCode = "error.invalid_argument"; return false
    }
    return requestNativeRoutingAction("custom-rule-add", kind + "\n" + action + "\n" + input)
  }

  function deleteCustomRule(rule) {
    if (!rule || !nativeRoutingCurrent(_nativeRulesFence) || !customRules.some(function(r) { return r.id === rule.id })) {
      nativeRoutingErrorCode = "error.conflict"; return false
    }
    return requestNativeRoutingAction("custom-rule-delete", rule.id)
  }


  function checkRoute(value) {
    var input = String(value || "").trim()
    if (!NativeSnapshot.text(input, 1024, false) || !NativeSnapshot.editorText(input, 1024)) {
      nativeRoutingErrorCode = "error.invalid_argument"; return false
    }
    return startNativeRoutingRead("check", input)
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
    if (copyProcess.running) {
      actionRejection = "another copy is already running"
      lastError = actionRejection
      return false
    }
    actionRejection = ""
    _copyText = text
    copyProcess.stdinEnabled = true
    copyProcess.running = true
    return true
  }

  signal editFinished()

  // The native renderer hands the window only its in-memory data URI.
  property string qrDataUri: ""
  property var _nativeQrContext: null
  property var _nativeQrExportContext: null
  property var _nativeQrRenderContext: null
  property string _nativeQrInput: ""
  property var nativeQrExportProcess: null
  property var nativeQrRenderProcess: null
  onNativeOwnerChanged: {
    clearNativeRouting()
    if (_nativeQrContext !== null && !nativeQrCurrent(_nativeQrContext)) closeQr()
  }
  onNativeSnapshotChanged: {
    var catalog = NativePresentation.catalog(nativeSnapshot, nativeCatalog)
    if (catalog !== nativeCatalog) nativeCatalog = catalog
    if ((_nativeRulesFence && !nativeRoutingCurrent(_nativeRulesFence)) || (_nativeRouteFence && !nativeRoutingCurrent(_nativeRouteFence))) clearNativeRouting()
    if (nativeOwner && nativeRoutingToolsVisible && nativeFactsCurrent && !_nativeRulesFence && !nativeRoutingBusy) loadCustomRules()
    if (_nativeQrContext !== null && !nativeQrCurrent(_nativeQrContext)) closeQr()
  }
  onNativeSnapshotFailedChanged: { if (_nativeQrContext !== null && !nativeQrCurrent(_nativeQrContext)) closeQr() }
  onNativeFactsCurrentChanged: {
    if (!nativeFactsCurrent) clearNativeRouting()
    else if (nativeRoutingToolsVisible && !_nativeRulesFence && !nativeRoutingBusy) loadCustomRules()
  }
  onNativePendingChanged: {
    if (nativePending) {
      nativeMetadataErrorAction = ""
      nativeMetadataErrorCode = ""
    }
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
  readonly property bool qrVisible: qrLoading || qrDataUri !== "" || qrErrorCode !== ""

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


  property var nativeFileExportContext: null
  property var nativeFileExportProcess: null
  property string nativeFileExportStatus: ""
  property string nativeFileExportKind: "profile"
  signal nativeExportPickerFinished()
  function startNativeExportPicker(profile, locale) {
    if (!nativeCanAct || !nativeSnapshot || nativeFileExportProcess !== null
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
    return context !== null && context === nativeFileExportContext && nativeCanAct && nativeSnapshot !== null
      && nativeSnapshot.instanceId === context.instanceId && nativeSnapshot.revision === context.revision
      && (context.kind === "report" || nativeSnapshot.profiles.some(function(p) { return p.id === context.id }))
  }
  function startNativeReportFileExport(path) {
    if (!nativeCanAct || !nativeSnapshot || nativeFileExportProcess !== null || !validNativeExportPath(path)) return false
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
    if (!nativeCanAct || !nativeSnapshot || nativeFileExportProcess !== null || !profile || !validNativeExportPath(path)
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
  function closeQr() {
    _nativeQrContext = null
    _nativeQrExportContext = null
    _nativeQrRenderContext = null
    _nativeQrInput = ""
    qrDataUri = ""
    qrName = ""
    qrLoading = false
    qrErrorCode = ""
  }

  // SIGKILL and a hard shell crash cannot run the destruction handler. The
  // backend identifies PNGs by this shell's parent PID, so startup safely
  // reaps files from a dead previous shell without touching a live monitor.
  Component.onCompleted: Quickshell.execDetached(["bash", backendPath, "cleanup-runtime"])

  function isValidName(name) {
    var value = String(name || "")
    return value.trim() !== "" && value.length <= 80 && !/[\x00-\x1f\x7f]/.test(value)
  }


  // QML deliberately does not parse a credential-bearing URI fragment.
  function suggestName() {
    for (var i = 0; i < 100; i++) {
      var name = "Profile " + (i + 1)
      if (countByName(name) === 0) return name
    }
    return "Profile"
  }

  // One coalesced poll requested while statusProcess was running. This keeps
  // post-control state fresh even if the normal interval is as high as 3600s.
  property bool _refreshAfterStatus: false
  property string _copyText: ""
  Timer {
    interval: root.statusPollIntervalMs
    repeat: true
    running: true
    triggeredOnStart: true
    onTriggered: root.refresh()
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
      var request = actionTransport.request
      if (actionTransport.inFlight && request && typeof request.input === "string") write(request.input)
      stdinEnabled = false
    }
    stdout: StdioCollector { id: nativeActionStdout; waitForEnd: true }
    // Raw errors never enter visible state.
    onExited: function(exitCode) {
      var pendingAction = actionTransport.request
      if (!actionTransport.inFlight || !pendingAction) return
      var result = NativeSnapshot.parseActionExit(nativeActionStdout.text, pendingAction, exitCode)
      var cancelledConnect = result && !result.ok && exitCode !== 73 && pendingAction
        && pendingAction.action === "connect" && result.code === "cancelled"
      var modeAction = pendingAction && pendingAction.action === "mode"
      var connectionAction = pendingAction && (["connect", "disconnect"].indexOf(pendingAction.action) >= 0
        || (root.nativeConnectionTransition && root.nativeConnectionTransition.action === pendingAction.action
          && pendingAction.action.indexOf("profile-") === 0))
      var metadataAction = pendingAction && !modeAction && !connectionAction
      var subscriptionAction = pendingAction && pendingAction.action.indexOf("subscription-") === 0
      var contextualMetadataAction = subscriptionAction || (metadataAction && (
        pendingAction.action.indexOf("profile-") === 0
        || ["startup-configure", "dns-configure", "routing-preset", "custom-rule-add", "custom-rule-delete"].indexOf(pendingAction.action) >= 0))
      var unknown = !result || exitCode === 73 || (!result.ok && result.code === "daemon_restarting")
      if (pendingAction.action === "profile-replace")
        profileActions.finishNativeEditorAction({action:pendingAction.action}, result, unknown)
      if (subscriptionAction)
        subscriptionActions.finishNativeSubscriptionAction({action:pendingAction.action, instanceId:pendingAction.instanceId}, result, unknown)
      root.finishNativeRoutingAction(result, unknown)
      if (!result || exitCode === 73) {
        root.nativeOutcomeUnknown = true
        root.nativeActionCode = ""
      } else if (!result.ok && result.code === "daemon_restarting") {
        root.nativeOutcomeUnknown = true
        root.nativeActionCode = result.code
      } else {
        root.nativeOutcomeUnknown = false
        actionTransport.request = null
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
      actionTransport.inFlight = false
      // The Process running binding can still be true inside onExited.
      Qt.callLater(root.refreshAfterChange)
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



  Process {
    id: statusProcess
    property int availabilityGeneration: -1
    running: false
    command: ["bash", root.backendPath, "status"]
    stdout: StdioCollector {
      id: statusStdout
      waitForEnd: true
    }
    stderr: StdioCollector { waitForEnd: true }
    onExited: function(exitCode) {
      if (statusProcess.availabilityGeneration !== root.nativeAvailabilityGeneration) {
        root._statusInFlight = false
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
        root.nativeSnapshotFailed = true
        if (root.nativeModeTransition && !root.nativeActionRunning) {
          nativeModeTransitionTimeout.stop()
          root.nativeModeTransition = null
        }
        if (root.nativeConnectionTransition && !root.nativeActionRunning) {
          nativeConnectionTransitionTimeout.stop()
          root.nativeConnectionTransition = null
        }
        root.lastError = "Native metadata is unavailable"
        root.statusFailureCount = Math.min(root.statusFailureCount + 1, 5)
        if (root.nativeOwner) Qt.callLater(root.refreshNativeObservation)
      }
      root._statusInFlight = false
      if (root._refreshAfterStatus) {
        root._refreshAfterStatus = false
        Qt.callLater(root.refreshAfterChange)
      } else root._nativeStatusSettled = true
    }
  }

  Process {
    id: copyProcess
    running: false
    command: ["bash", root.backendPath, "native-clipboard-copy"]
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
      root.lastError = exitCode === 0 ? ""
        : "Could not copy to the clipboard — is wl-clipboard installed?"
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
}
