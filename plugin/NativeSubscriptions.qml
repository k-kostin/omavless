// SPDX-License-Identifier: MIT
import QtQuick
import Quickshell.Io
import "NativeSnapshot.js" as NativeSnapshot
import "SubscriptionUsage.js" as SubscriptionUsage

Item {
  id: subscriptionActions
  visible: false

  required property string backendPath
  required property var nativeSnapshot
  required property bool nativeOwner
  required property bool nativeCanAct
  required property bool nativeOutcomeUnknown
  required property bool nativeActionRunning
  required property var nextSerial
  required property var isValidName
  required property var submit

  required property bool panelVisible
  property string nativeSubscriptionStatusId: ""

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
    onTriggered: if (subscriptionActions.nativeSubscriptionCode === "saved" && (!subscriptionActions.nativeSubscriptionSummary ||
      subscriptionActions.nativeSubscriptionSummary.skipped + subscriptionActions.nativeSubscriptionSummary.duplicates === 0)) subscriptionActions.nativeSubscriptionCode = ""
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
    if (!nativeCanAct || !nativeSnapshot || nativeSubscriptionLoading || nativeSubscriptionDraft !== null) return false
    if (id !== "" && !nativeSnapshot.subscriptions.some(function(s) { return s.id === id })) return false
    nativeSubscriptionCode = ""
    clearNativeSubscriptionResult()
    nativeSubscriptionDraft = {token:"subscription-" + nextSerial(), id:id,
      instanceId:nativeSnapshot.instanceId, revision:nativeSnapshot.revision}
    if (id === "") nativeSubscriptionReady(name || "", url || "", kind || "manual", false)
    else {
      nativeSubscriptionReadProcess = nativeSubscriptionReadComponent.createObject(subscriptionActions, {
        command:["bash", backendPath, "native-subscription-edit-input", id], context:nativeSubscriptionDraft})
      if (!nativeSubscriptionReadProcess) { nativeSubscriptionDraft = null; nativeSubscriptionCode = "unavailable"; return false }
      nativeSubscriptionReadProcess.running = true
    }
    return true
  }

  function nativeSubscriptionCurrent() {
    var d = nativeSubscriptionDraft
    return d !== null && !d.unresolved && nativeCanAct && nativeSnapshot !== null && d.instanceId === nativeSnapshot.instanceId && d.revision === nativeSnapshot.revision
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
    if (!nativeCanAct || !nativeSnapshot || ["subscription-add", "subscription-update", "subscription-delete", "subscription-refresh"].indexOf(action) < 0) return false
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
    if (!submit(action, id, input, nativeSnapshot)) return false
    nativeSubscriptionCode = ""
    nativeSubscriptionSuccessTimeout.stop()
    nativeSubscriptionStatusId = id
    clearNativeSubscriptionResult()
    return true
  }

  function finishNativeSubscriptionAction(nativePending, result, unknown) {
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

  function clearCodeWithoutDraft() {
    if (nativeSubscriptionDraft === null) nativeSubscriptionCode = ""
  }

  onNativeSnapshotChanged: {
    invalidateNativeSubscriptionResult()
    if (_nativeUsageContext !== null && !nativeSubscriptionUsageCurrent(_nativeUsageContext)) clearNativeSubscriptionUsage()
  }
  onNativeOwnerChanged: {
    clearNativeSubscriptionUsage()
    clearNativeSubscriptionResult()
  }

  // Explicit provider read only. No on-open/poll/selection request or retry.
  required property string nativeUsageSubscriptionId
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
    return context !== null && _nativeUsageContext !== null && panelVisible && nativeCanAct && nativeSnapshot !== null
      && context.id === _nativeUsageContext.id && context.generation === _nativeUsageContext.generation
      && context.instanceId === _nativeUsageContext.instanceId && context.revision === _nativeUsageContext.revision
      && !nativeOutcomeUnknown && !nativeActionRunning
      && context.generation === _nativeUsageGeneration && nativeUsageSubscriptionId === context.id
      && nativeSnapshot.instanceId === context.instanceId && nativeSnapshot.revision === context.revision
      && nativeSnapshot.subscriptions.some(function(s) { return s.id === context.id })
  }
  function requestNativeSubscriptionUsage() {
    if (!panelVisible || !nativeCanAct || !nativeSnapshot || nativeOutcomeUnknown || nativeActionRunning
        || !NativeSnapshot.id(nativeUsageSubscriptionId, false) || _nativeUsageRead !== null) return false
    clearNativeSubscriptionUsage()
    var context = {id:nativeUsageSubscriptionId, instanceId:nativeSnapshot.instanceId,
      revision:nativeSnapshot.revision, generation:_nativeUsageGeneration}
    _nativeUsageContext = context
    if (!nativeSubscriptionUsageCurrent(context)) { clearNativeSubscriptionUsage(); return false }
    nativeSubscriptionUsageStatus = "loading"
    _nativeUsageRead = nativeSubscriptionUsageComponent.createObject(subscriptionActions, {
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
      onExited: function(code) { subscriptionActions.finishNativeSubscriptionUsage(process, timedOut ? -1 : code, output.text) }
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
        subscriptionActions.nativeSubscriptionReadProcess = null
        try { subscriptionActions.finishNativeSubscriptionRead(context, code, output.text) } finally { process.destroy() }
      }
    }
  }
}
