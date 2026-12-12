// SPDX-License-Identifier: MIT
import QtQuick
import Quickshell
import "plugin" as Product

ShellRoot {
  id: test
  property int phase: 0
  property string importOperation: ""
  property string connectOperation: ""
  property int previews: 0
  readonly property var previewKinds: ["native-file", "native-clipboard", "native-entry"]

  Product.Service {
    id: service
    settings: ({refreshIntervalSec:3600})
  }

  function fail(reason) {
    console.error("OMAVLESS_NATIVE_FLOWS_FAIL " + phase + " " + reason)
    console.error("fixture state " + JSON.stringify({pending:service.nativePending !== null,
      unknown:service.nativeOutcomeUnknown, running:service.nativeActionRunning,
      current:service.nativeFactsCurrent, available:service.nativeCanAct,
      code:service.nativeActionCode, snapshot:service.nativeSnapshot !== null,
      observed:service.nativeObservation !== null, refreshing:service.nativeStatusRefreshing}))
    Qt.exit(41)
  }

  Component.onCompleted: {
    if (service.backendPath !== Quickshell.env("OVT_NATIVE_FLOW_BACKEND")) {
      fail("unexpected backend path")
      return
    }
    if (service.imports.paste() || service.batch.start("providers")
        || service.requestNativeAction("connect", "demo-personal", "rule")) fail("cold admission")
  }

  Connections {
    target: service.imports
    function onProfileReady(kind, suggestedName) {
      if (kind !== test.previewKinds[test.previews] || suggestedName !== "Synthetic preview" || arguments.length !== 2)
        test.fail("private or invalid preview signal")
      else test.previews++
    }
  }

  Timer {
    interval: 20
    repeat: true
    running: true
    onTriggered: test.check()
  }
  Timer {
    interval: 8500
    running: true
    onTriggered: test.fail("fixture timeout")
  }

  function check() {
    var pending = service.nativePending
    switch (phase) {
    case 0:
      if (!service.nativeCanAct) return
      if (!service.imports.canStart || !service.imports.openFile("/synthetic/profile.txt"))
        return fail("file preview admission")
      phase++
      break
    case 1:
      if (previews !== 1) return
      service.imports.cancel()
      phase++
      break
    case 2:
      if (!service.imports.canStart) return
      if (!service.imports.paste()) return fail("clipboard preview admission")
      phase++
      break
    case 3:
      if (previews !== 2) return
      service.imports.cancel()
      phase++
      break
    case 4:
      if (!service.imports.canStart) return
      if (!service.imports.previewText("synthetic-private-profile")) return fail("entry preview admission")
      phase++
      break
    case 5:
      if (previews !== 3) return
      if (service.imports.profile.protocol !== "vless" || !service.imports.confirmProfile("Synthetic saved"))
        return fail("profile confirmation")
      pending = service.nativePending
      if (!pending || pending.action !== "profile-import"
          || Object.keys(pending).sort().join(",") !== "action,operationId,targetId"
          || typeof service.launchPendingNativeAction !== "undefined" || typeof service.submitNativeAction !== "undefined")
        return fail("public action projection")
      importOperation = pending.operationId
      phase++
      break
    case 6:
      if (!service.nativeOutcomeUnknown || service.nativeActionRunning) return
      if (!pending || pending.operationId !== importOperation || service.imports.previewText("another")
          || service.batch.start("providers") || !service.reconcileNativeAction()
          || service.reconcileNativeAction()) return fail("exact explicit retry")
      phase++
      break
    case 7:
      if (service.nativeOutcomeUnknown || pending || !service.nativeCanAct) return
      if (service.nativeActionCode !== "" || service.batch.start("subscriptions", "invalid-subscription")
          || !service.batch.start("subscriptions", "demo-subscription"))
        return fail("selected batch admission")
      phase++
      break
    case 8:
      var rejected = service.batch.progress
      if (!rejected || rejected.state !== "failed") return
      if (rejected.errorKey !== "error.capability_unavailable" || service.batch.blocksRemoval
          || service.nativePending !== null || !service.batch.dismiss()
          || !service.batch.start("subscriptions", "demo-subscription")) return fail("selected capability refusal")
      phase++
      break
    case 9:
      var progress = service.batch.progress
      if (!progress || progress.state !== "succeeded") return
      if (!progress.summary || progress.summary.accepted !== 1 || progress.completed !== 1
          || "operationId" in progress || "instanceId" in progress || service.batch.blocksRemoval
          || !service.batch.dismiss()) return fail("public batch progress")
      phase++
      break
    case 10:
      if (!service.nativeCanAct) return
      if (!service.batch.start("subscriptions", "demo-subscription")) return fail("cancellable batch admission")
      phase++
      break
    case 11:
      if (!service.batch.progress || !service.batch.progress.canCancel) return
      if (service.nativePending !== null || !service.batch.blocksRemoval
          || !service.batch.cancel() || service.batch.cancel()) return fail("exact batch cancellation")
      phase++
      break
    case 12:
      if (!service.batch.progress || service.batch.progress.state !== "cancelled") return
      if (service.nativePending !== null || service.batch.blocksRemoval || !service.batch.dismiss())
        return fail("batch cancellation terminal result")
      phase++
      break
    case 13:
      if (!service.nativeCanAct) return
      if (!service.startNativeFileExport({uuid:"demo-personal"}, "/synthetic/destination")) return fail("export admission")
      phase++
      break
    case 14:
      if (service.nativeFileExportStatus === "pending") return
      if (service.nativeFileExportStatus !== "saved") return fail("export terminal result")
      if (!service.nativeCanAct) return
      if (!service.requestNativeAction("connect", "demo-personal", "rule")) return fail("connect admission")
      connectOperation = service.nativePending.operationId
      phase++
      break
    case 15:
      if (!service.nativeCanTargetedStop) return
      if (!service.requestNativeAction("disconnect", "", "") || service.requestNativeAction("disconnect", "", "")
          || service.nativeStopAttempt.targetOperationId !== connectOperation
          || service.nativePending.operationId !== connectOperation) return fail("targeted Stop admission")
      phase++
      break
    case 16:
      if (service.nativeActionRunning || !service.nativeOutcomeUnknown || !service.nativeStopAttempt
          || service.nativeStopAttempt.state !== "unknown" || !service.nativeFactsCurrent) return
      if (service.reconcileNativeAction() || !service.acceptRefreshedNativeState()
          || service.nativePending !== null || service.nativeOutcomeUnknown)
        return fail("Unknown Stop permits resend or failed explicit acknowledgement")
      console.log("OMAVLESS_NATIVE_FLOWS_PASS")
      Qt.quit()
      phase++
      break
    }
  }
}
