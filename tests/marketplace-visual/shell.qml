// SPDX-License-Identifier: MIT
// Render unmodified product QML against the read-only fixture transport.
import QtQuick
import Quickshell
import Quickshell.Io
import qs.Commons
import "plugin" as Product

ShellRoot {
  id: review
  property string result: "loading"
  property string reviewKind: ""
  property var reviewSnapshot: null
  function find(parent, predicate) {
    if (predicate(parent)) return parent
    var children = parent.data || parent.children || []
    for (var i = 0; i < children.length; i++) {
      var found = find(children[i], predicate)
      if (found) return found
    }
    return null
  }
  function stopFixtureTimers(parent) {
    if ("interval" in parent && "repeat" in parent && "running" in parent)
      parent.running = false
    var children = parent.data || parent.children || []
    for (var i = 0; i < children.length; i++) stopFixtureTimers(children[i])
  }
  function captureCard(slug) {
    if (!/^[a-z0-9-]{1,40}$/.test(slug)) return "refused"
    var popup = review.find(product, function(o) { return "cardOrigin" in o && "contentWidth" in o })
    if (!popup || !product.opened || product.nativeView.connected) return "not-ready"
    var card = popup.contentItem[0].parent.parent
    review.result = "capturing"
    card.grabToImage(function(image) {
      review.result = image.saveToFile(Quickshell.env("OMAVLESS_CAPTURE_DIR") + "/" + slug + ".png") ? "captured" : "failed"
    })
    return "started"
  }
  function subscriptionGroup() {
    // Profile delegates also instantiate an invisible group control. Never
    // mistake that placeholder for the visible subscription arrow.
    return review.find(product, function(o) {
      return "pointerHovered" in o && "iconText" in o && o.iconText !== ""
    })
  }
  Product.Panel {
    id: product
    width: Style.bar.iconSlot
    height: Style.bar.iconSlot
    settings: ({locale:"en", showExitIp:false, showBarThroughput:false})
  }
  IpcHandler {
    target: "marketplaceReview"
    function scene(name: string): string {
      if (["main", "subscription", "settings", "setup"].indexOf(name) < 0) return "refused"
      product.open()
      product.nativeSelectedProfile = ""
      product.nativeExpanded = {}
      if (name === "setup") {
        var setup = review.find(product, function(o) { return "launchAction" in o && "facts" in o })
        var probe = setup && review.find(setup, function(o) {
          return "command" in o && String(o.command).indexOf("components") >= 0
        })
        if (!setup || (probe && probe.running)) return "not-ready"
        setup.facts = {state:"needs_package", coreInstalled:false}
      } else if (name === "settings") product.openSettings()
      else {
        var setup = review.find(product, function(o) { return "launchAction" in o && "facts" in o })
        if (setup) setup.facts = {state:"ready", coreInstalled:true}
        product.page = "main"
        if (name === "subscription") product.nativeExpanded = {"demo-subscription":true}
      }
      return "ready"
    }
    function capture(slug: string): string {
      if (product.nativeView.state !== "disconnected") return "not-ready"
      return review.captureCard(slug)
    }
    // Development-only state review. The isolated transport still refuses
    // every mutation; these states must not become marketing/live evidence.
    function reviewState(locale: string, kind: string, width: int): string {
      if (["en", "ru"].indexOf(locale) < 0 || [360, 460].indexOf(width) < 0
          || ["normal", "empty", "unavailable", "missing", "subscription-empty", "search"].indexOf(kind) < 0)
        return "refused"
      var service = review.find(product, function(o) { return o.objectName === "omavlessService" })
      if (!service || !service.nativeSnapshot || service.nativeSnapshot.desired.connected) return "not-ready"
      if (!review.reviewSnapshot) review.reviewSnapshot = JSON.parse(JSON.stringify(service.nativeSnapshot))
      review.stopFixtureTimers(product)
      var snapshot = JSON.parse(JSON.stringify(review.reviewSnapshot))
      product.settings = {locale:locale, showExitIp:false, showBarThroughput:false}
      product.open()
      product.profileFilter = kind === "search" ? "Helsinki" : ""
      product.nativeExpanded = {"demo-subscription":false}
      product.nativeSelectedProfile = ""
      if (["empty", "unavailable", "subscription-empty"].indexOf(kind) >= 0) snapshot.profiles = []
      if (kind === "empty" || kind === "unavailable") snapshot.subscriptions = []
      service.nativeSnapshot = snapshot
      service.nativeSnapshotFailed = kind === "unavailable"
      // Assign the page after snapshot-change navigation has settled.
      product.nativeSubscriptionId = kind === "missing" ? "absent-fixture" : "demo-subscription"
      product.page = ["missing", "subscription-empty"].indexOf(kind) >= 0 ? "subscription" : "main"
      var popup = review.find(product, function(o) { return "cardOrigin" in o && "contentWidth" in o })
      if (!popup) return "not-ready"
      popup.contentWidth = width
      review.reviewKind = kind
      return "ready"
    }
    function reviewInspect(): string {
      var group = review.subscriptionGroup()
      var hint = group && review.find(group, function(o) { return "panelBackground" in o && "delay" in o && o.text !== "" })
      return JSON.stringify({kind:review.reviewKind, locale:product.uiLocale,
        rows:product.nativeRows.length, storedExpanded:product.nativeExpanded["demo-subscription"] === true,
        expanded:product.nativeRows.some(function(row) { return row.kind === "subscription" && row.expanded }),
        hintVisible:!!(hint && hint.visible), hintWidth:hint ? hint.width : 0,
        rowWidth:group ? group.parent.width : 0, focused:!!(group && group.activeFocus),
        pointerHovered:!!(group && group.pointerHovered), state:product.nativeView.state})
    }
    function reviewQuiesce(): string {
      product.open()
      review.stopFixtureTimers(product)
      return review.find(product, function(o) {
        return "command" in o && "running" in o && o.running
      }) ? "busy" : "idle"
    }
    function reviewSubscriptions(locale: string, kind: string, width: int): string {
      if (["en", "ru"].indexOf(locale) < 0 || [360, 460].indexOf(width) < 0
          || ["loading", "failed-loading", "unavailable", "empty", "populated", "failed-populated", "recovery"].indexOf(kind) < 0)
        return "refused"
      var service = review.find(product, function(o) { return o.objectName === "omavlessService" })
      if (!service || !service.nativeOwner || (!review.reviewSnapshot && !service.nativeSnapshot))
        return "not-ready"
      if (!review.reviewSnapshot) review.reviewSnapshot = JSON.parse(JSON.stringify(service.nativeSnapshot))
      if (review.reviewSnapshot.desired.connected) return "refused"
      review.stopFixtureTimers(product)
      var snapshot = JSON.parse(JSON.stringify(review.reviewSnapshot))
      if (kind.indexOf("populated") < 0) snapshot.subscriptions = []
      if (kind === "recovery") snapshot.lastKnownActual = "manualRecoveryRequired"
      product.settings = {locale:locale, showExitIp:false, showBarThroughput:false}
      product.open()
      service.nativeSnapshot = kind.indexOf("loading") >= 0 ? null : snapshot
      service.nativeSnapshotFailed = kind === "unavailable" || kind.indexOf("failed-") === 0
      product.page = "subscriptions"
      var popup = review.find(product, function(o) { return "cardOrigin" in o && "contentWidth" in o })
      if (!popup) return "not-ready"
      popup.contentWidth = width
      review.reviewKind = "subscriptions-" + kind
      return "ready"
    }
    function reviewSubscriptionsInspect(): string {
      var service = review.find(product, function(o) { return o.objectName === "omavlessService" })
      if (!service || review.reviewKind.indexOf("subscriptions-") !== 0) return "not-ready"
      var targets = product.availablePanelTabTargets()
      return JSON.stringify({kind:review.reviewKind, locale:product.uiLocale, page:product.page,
        subscriptions:product.nativeCatalog.subscriptions.length, failed:service.nativeSnapshotFailed,
        snapshotPresent:service.nativeSnapshot !== null, connected:product.nativeView.connected,
        bootstrap:product.bootstrapRequired, opened:product.opened,
        focusIndex:targets.findIndex(function(t) { return t.activeFocus }),
        focusLabels:targets.map(function(t) { return "text" in t && t.text !== "" ? t.text : "tooltipText" in t ? t.tooltipText : "" })})
    }
    function reviewBatch(locale: string, kind: string, state: string, width: int): string {
      if (["subscriptions", "providers"].indexOf(kind) < 0
          || ["running", "unknown", "succeeded"].indexOf(state) < 0) return "refused"
      if (reviewSubscriptions(locale, "populated", width) !== "ready") return "not-ready"
      var service = review.find(product, function(o) { return o.objectName === "omavlessService" })
      var batch = service && review.find(service, function(o) { return "nativeBatchJob" in o && "ui" in o })
      if (!batch || batch.nativeBatchRequestRunning) return "not-ready"
      var terminal = state === "succeeded"
      batch.nativeBatchJob = {kind:kind, instanceId:service.nativeSnapshot.instanceId,
        operationId:"demo-review-operation", revision:service.nativeSnapshot.revision,
        state:terminal ? "succeeded" : "running", acknowledged:true, terminal:terminal,
        completed:terminal ? 2 : 1, total:2, cancellable:!terminal,
        cancelRequested:false, errorCode:""}
      batch.nativeBatchUnknown = state === "unknown"
      batch.nativeBatchErrorCode = ""
      if (kind === "providers") product.openSettings()
      review.reviewKind = "batch-" + kind + "-" + state
      return "ready"
    }
    function reviewBatchInspect(): string {
      var service = review.find(product, function(o) { return o.objectName === "omavlessService" })
      var batch = service && review.find(service, function(o) { return "nativeBatchJob" in o && "ui" in o })
      if (!batch || review.reviewKind.indexOf("batch-") !== 0) return "not-ready"
      var targets = product.availablePanelTabTargets()
      return JSON.stringify({kind:review.reviewKind, locale:product.uiLocale, page:product.page,
        unknown:batch.nativeBatchUnknown, errorCode:batch.nativeBatchErrorCode,
        job:batch.nativeBatchJob, requestRunning:batch.nativeBatchRequestRunning,
        connected:product.nativeView.connected, bootstrap:product.bootstrapRequired,
        providerDescription:product.nativeProviderUpdateDescription(),
        focusIndex:targets.findIndex(function(t) { return t.activeFocus }),
        focusLabels:targets.map(function(t) { return "text" in t ? t.text : "" })})
    }
    function reviewBatchEnd(): string {
      if (product.page !== "settings" || review.reviewKind.indexOf("batch-providers-") !== 0)
        return "refused"
      var row = review.find(product, function(o) {
        return "focusTarget" in o && "title" in o && o.title === product.textFor("settings.remote_rules")
      })
      if (!row) return "not-ready"
      product.scrollPanelControlIntoView(row.focusTarget)
      return "scrolled"
    }
    // Exercise the real affected focus/navigation handler, never action activation.
    // Input delivery from the unchanged host KeyCatcher is a separate boundary.
    function reviewSubscriptionsKey(kind: string): string {
      if (product.page !== "subscriptions" || ["tab", "backtab", "escape"].indexOf(kind) < 0)
        return "refused"
      var event = {key:kind === "escape" ? Qt.Key_Escape : kind === "backtab" ? Qt.Key_Backtab : Qt.Key_Tab,
        modifiers:Qt.NoModifier, accepted:false}
      product.handlePanelControlKey(event)
      return event.accepted ? "accepted" : "refused"
    }
    function reviewFocus(): string {
      var group = review.subscriptionGroup()
      if (!group) return "not-ready"
      group.forceActiveFocus()
      return "focused"
    }
    function reviewPointer(): string {
      var group = review.subscriptionGroup()
      if (!group) return "not-ready"
      var point = group.mapToGlobal(group.width / 2, group.height / 2)
      return JSON.stringify({x:Math.round(point.x), y:Math.round(point.y)})
    }
    function reviewToggle(): string {
      product.toggleNativeSubscription("demo-subscription")
      return "toggled"
    }
    function reviewClearSearch(): string { product.profileFilter = ""; return "cleared" }
    function reviewSettings(locale: string, width: int): string {
      if (reviewState(locale, "normal", width) !== "ready") return "not-ready"
      product.openSettings()
      Qt.callLater(function() {
        var quit = review.find(product, function(o) {
          return "focusTarget" in o && "title" in o && o.title === product.textFor("native.quit.title")
        })
        if (quit) product.scrollPanelControlIntoView(quit.focusTarget)
      })
      return "ready"
    }
    function reviewSettingsEnd(): string {
      if (product.page !== "settings") return "refused"
      var quit = review.find(product, function(o) {
        return "focusTarget" in o && "title" in o && o.title === product.textFor("native.quit.title")
      })
      if (!quit) return "not-ready"
      product.scrollPanelControlIntoView(quit.focusTarget)
      return "scrolled"
    }
    function reviewSubscriptionForm(locale: string): string {
      if (["en", "ru"].indexOf(locale) < 0 || product.nativeView.connected) return "refused"
      product.settings = {locale:locale, showExitIp:false, showBarThroughput:false}
      product.open()
      var prompt = review.find(product, function(o) { return "nameValue" in o && "urlValue" in o && "openWith" in o })
      if (!prompt) return "not-ready"
      prompt.openWith("My servers", "https://synthetic.invalid/subscription")
      return "ready"
    }
    function reviewCapture(slug: string): string {
      if (review.reviewKind === "") return "not-ready"
      return review.captureCard(slug)
    }
    function inspect(): string {
      return JSON.stringify({state:product.nativeView.state, profiles:product.nativeCatalog.profiles.length,
        page:product.page, connected:product.nativeView.connected, opened:product.opened,
        bootstrap:product.bootstrapRequired, releaseCredit:product.releaseCredit})
    }
    function result(): string { return review.result }
    function finish() { Qt.quit() }
  }
}
