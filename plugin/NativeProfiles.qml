// SPDX-License-Identifier: MIT
import QtQuick
import Quickshell.Io
import "NativeSnapshot.js" as NativeSnapshot

Item {
  id: profileActions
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

  required property bool nativeFactsCurrent
  required property bool nativePending
  signal editFinished()

  onNativeSnapshotChanged: if (_nativeDetailsContext !== null && !nativeProfileDetailsCurrent(_nativeDetailsContext)) clearNativeProfileDetails()
  onNativePendingChanged: if (_nativeDetailsContext !== null && !nativeProfileDetailsCurrent(_nativeDetailsContext)) clearNativeProfileDetails()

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
      && nativeFactsCurrent && nativeSnapshot !== null && nativeSnapshot.instanceId === draft.instanceId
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
    nativeEditorDraft = {token:"editor-" + nextSerial(), instanceId:nativeSnapshot.instanceId, revision:nativeSnapshot.revision,
      profileId:found.id, name:"", seed:"", input:"", unresolved:false}
    nativeEditorCode = ""
    nativeEditorReadProcess = nativeEditorReadComponent.createObject(profileActions, {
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
    nativeEditorProcess = nativeEditorComponent.createObject(profileActions, {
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
    if (!submit("profile-replace", context.profileId, context.profileId + "\n" + context.name + "\n" + output, context))
      nativeEditorCode = "stale"
    nativeEditorAttention()
  }

  function finishNativeEditorAction(pending, result, unknown) {
    if (!pending || pending.action !== "profile-replace" || !nativeEditorDraft) return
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

  // One resolver for every name-or-UUID IPC action. Keeping ambiguity rules
  // here prevents edit, rename, export and QR from drifting apart as the
  // profile model evolves.
  function resolveTarget(target) {
    var value = String(target || "")
    // The public IPC must never reveal unknown targets or enumerate IDs.
    if (!nativeCanAct || !nativeSnapshot || value.length === 0 || value.length > 160)
      return {profile:null, error:"native profile unavailable"}
    var exact = nativeSnapshot.profiles.find(function(p) { return p.id === value })
    var matches = exact ? [exact] : nativeSnapshot.profiles.filter(function(p) { return p.name === value })
    if (matches.length !== 1)
      return {profile:null, error:matches.length > 1 ? "ambiguous profile name; select by record ID" : "no such profile"}
    var profile = matches[0]
    return {profile:{uuid:profile.id, name:profile.name, favorite:profile.favorite,
      managed:profile.subscriptionId !== ""}, error:""}
  }

  function countByName(name) {
    var value = String(name || "")
    return nativeSnapshot ? nativeSnapshot.profiles.filter(function(p) { return p.name === value }).length : 0
  }

  function requestNativeProfileAction(action, profileId, value) {
    if (!nativeCanAct || !nativeSnapshot || ["profile-rename", "profile-favorite", "profile-delete"].indexOf(action) < 0) return false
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
    return submit(action, profileId, input, nativeSnapshot)
  }

  required property string nativeDetailsProfileId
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
    return context !== null && nativeCanAct && nativeSnapshot !== null && context.generation === _nativeDetailsGeneration
      && nativeDetailsProfileId === context.id && nativeSnapshot.instanceId === context.instanceId
      && nativeSnapshot.revision === context.revision
      && nativeSnapshot.profiles.some(function(p) { return p.id === context.id && !p.compatibilityIssue })
  }
  function refreshNativeProfileDetails() {
    if (!nativeCanAct || !nativeSnapshot || nativeDetailsProfileId === "" || _nativeDetailsRead !== null) return false
    var context = {id:nativeDetailsProfileId, instanceId:nativeSnapshot.instanceId, revision:nativeSnapshot.revision, generation:_nativeDetailsGeneration}
    if (!nativeProfileDetailsCurrent(context)) return false
    nativeProfileDetails = null
    nativeProfileDetailsStatus = "loading"
    _nativeDetailsContext = context
    _nativeDetailsRead = nativeProfileDetailsComponent.createObject(profileActions, {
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
  Component {
    id: nativeEditorReadComponent
    Process {
      id: process
      property var context
      stdout: StdioCollector { id: output; waitForEnd: true }
      stderr: StdioCollector { waitForEnd: true }
      onExited: function(code) {
        profileActions.nativeEditorReadProcess = null
        try { profileActions.finishNativeEditorRead(context, code, output.text) } finally { process.destroy() }
      }
    }
  }
  Component {
    id: nativeEditorComponent
    Process {
      id: process
      property var context
      onStarted: {
        if (profileActions.nativeEditorContextCurrent(context)) write(profileActions._nativeEditorSeed)
        profileActions._nativeEditorSeed = ""
        stdinEnabled = false
      }
      stdout: StdioCollector { id: output; waitForEnd: true }
      stderr: StdioCollector { id: error; waitForEnd: true }
      onExited: function(code) {
        profileActions.nativeEditorProcess = null
        try { profileActions.finishNativeEditor(context, code, output.text, error.text) } finally { process.destroy() }
      }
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
      onExited: function(code) { profileActions.finishNativeProfileDetails(process, code, output.text) }
    }
  }
}
