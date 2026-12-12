// SPDX-License-Identifier: MIT
import QtQuick
import Quickshell.Io
import "NativeSnapshot.js" as NativeSnapshot

Item {
  id: root
  required property string backendPath
  required property bool nativeCanAct
  required property bool nativeActionRunning
  required property bool nativeOutcomeUnknown
  required property var nativeSnapshot
  required property var isValidName
  required property var openSubscription
  required property var submit

  // Only public preview metadata crosses this interface. The source path,
  // raw import, retry identity and original bundle fingerprint stay here.
  readonly property QtObject ui: QtObject {
    readonly property bool busy: root.nativeImportBusy
    readonly property bool canStart: root.canStartImport()
    readonly property string errorCode: root.nativeImportCode
    readonly property var errorReasons: root.nativeImportReasons
    readonly property var profile: root.importPreview
    readonly property var bundle: root.nativeBundlePreview
    signal profileReady(string kind, string suggestedName)
    signal bundleReady()

    function openFile(path) { return root.startNativeImport("file", path) }
    function paste() { return root.startNativeImport("clipboard") }
    function previewText(input) { return root.startNativeImportText(input) }
    function confirmProfile(name) { return root.confirmNativeImport(name) }
    function confirmBundle() { return root.confirmNativeBundle() }
    function cancel() { root.cancelNativeImport() }
  }

  property var importPreview: ({})
  function canStartImport() {
    return nativeCanAct && !nativeOutcomeUnknown && nativeSnapshot !== null
      && !nativeImportBusy && _nativeImportContext === null
  }

  property var _nativeImportContext: null
  property var _nativeSourceContext: null
  property var _nativePreviewContext: null
  property string nativeImportCode: ""
  property var nativeImportReasons: null
  property var nativeBundlePreview: null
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
    if (!canStartImport()) return false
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
    if (!canStartImport() || ["file", "clipboard"].indexOf(kind) < 0) return false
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
    return context !== null && context === _nativeImportContext && nativeCanAct && nativeSnapshot !== null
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
      openSubscription(result.suggestedName, url, kind)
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
      ui.bundleReady()
      return
    }
    importPreview = result.profile
    ui.profileReady("native-" + context.kind, result.profile.suggestedName || "Profile")
  }

  function confirmNativeImport(name) {
    var context = _nativeImportContext
    if (!nativeImportCurrent(context) || !context.ready || context.previewKind !== "profile") { nativeImportCode = "stale"; return false }
    if (!isValidName(name) || /[\r\n]/.test(name)
        || nativeSnapshot.profiles.some(function(p) { return p.name === name })) return false
    if (!submit("profile-import", context.instanceId, context.revision, name + "\n" + context.input)) return false
    nativeImportCode = ""
    cancelNativeImport()
    return true
  }

  function confirmNativeBundle() {
    var context = _nativeImportContext
    if (!nativeImportCurrent(context) || nativeOutcomeUnknown || nativeActionRunning || !context.ready || context.previewKind !== "bundle"
        || !nativeBundlePreview || nativeBundlePreview.accepted < 1) { nativeImportCode = "stale"; return false }
    if (!submit("profile-bundle-import", context.instanceId, context.revision, context.previewFingerprint + "\n" + context.input)) return false
    nativeImportCode = ""
    cancelNativeImport()
    return true
  }

  // Interactive desktop reads are separate from daemon mutations.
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
      if (root.nativeImportCurrent(root._nativePreviewContext)) write(root._nativePreviewContext.input)
      stdinEnabled = false
    }
    stdout: StdioCollector { id: nativeImportPreviewOut; waitForEnd: true }
    // Drain but never publish backend/parser error fragments.
    stderr: StdioCollector { waitForEnd: true }
    onExited: function(code) { root.finishNativeImportPreview(code, nativeImportPreviewOut.text) }
  }
}
