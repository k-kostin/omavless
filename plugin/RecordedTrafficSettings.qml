// SPDX-License-Identifier: MIT
import QtQuick
import QtQuick.Layouts
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "I18n.js" as I18n
import "NativeSnapshot.js" as NativeSnapshot

ColumnLayout {
  id: section
  spacing: Style.space(6)

  required property string locale
  required property string fontFamily
  required property color foreground
  required property color dim
  required property color urgent
  required property bool active
  required property var currentFact
  required property bool reading
  required property bool saving
  required property string error
  required property bool canCheck
  required property bool canSave
  required property bool disconnectRequired

  property var _resetTarget: null
  readonly property bool resetCurrent: active && matchesTarget(currentFact, _resetTarget)
  onActiveChanged: if (!active) _resetTarget = null
  onCurrentFactChanged: if (!matchesTarget(currentFact, _resetTarget)) _resetTarget = null
  readonly property var focusTargets: resetReview.visible
    ? [toggleButton, checkButton, reviewButton, cancelButton, confirmButton]
    : [toggleButton, checkButton, reviewButton]

  signal checkRequested()
  signal changeRequested(string action, var target)

  function textFor(key, values) {
    return I18n.translate(key, locale, values || {})
  }

  function matchesTarget(fact, target) {
    return !!(fact && target && fact.instanceId === target.instanceId
      && fact.revision === target.revision && fact.since === target.since)
  }

  function factTarget(fact) {
    return {instanceId:fact.instanceId, revision:fact.revision, since:fact.since}
  }

  function toggleRecording() {
    var fact = currentFact
    if (!active || !canSave || !fact) return
    _resetTarget = null
    changeRequested(fact.enabled ? "off" : "on", factTarget(fact))
  }

  function reviewReset() {
    var fact = currentFact
    if (!active || !canSave || !fact || fact.since <= 0) return
    _resetTarget = factTarget(fact)
    cancelButton.forceActiveFocus()
  }

  function cancelReset() {
    _resetTarget = null
    reviewButton.forceActiveFocus()
  }

  function confirmReset() {
    if (!active || !canSave || !matchesTarget(currentFact, _resetTarget)) return
    var target = _resetTarget
    _resetTarget = null
    changeRequested("reset", target)
    reviewButton.forceActiveFocus()
  }

  PlainText { Layout.fillWidth: true; text: section.textFor("stats.title"); font.family: section.fontFamily; font.pixelSize: Style.font.body; color: section.foreground; wrapMode: Text.Wrap }
  PlainText { Layout.fillWidth: true; text: section.textFor("stats.scope"); font.family: section.fontFamily; font.pixelSize: Style.font.caption; color: section.dim; wrapMode: Text.Wrap }
  PlainText {
    Layout.fillWidth: true
    text: section.saving ? section.textFor("stats.saving")
      : section.reading && !section.currentFact ? section.textFor("stats.checking")
      : !section.currentFact ? section.textFor("stats.unavailable")
      : section.textFor(section.currentFact.enabled ? "stats.enabled" : "stats.disabled")
    font.family: section.fontFamily; font.pixelSize: Style.font.body; color: section.foreground; wrapMode: Text.Wrap
  }
  PlainText { Layout.fillWidth: true; visible: !!section.currentFact && section.currentFact.since > 0; text: section.currentFact && section.currentFact.since > 0 ? section.textFor("stats.since", {date:NativeSnapshot.statisticsSince(section.currentFact.since)}) : ""; font.family: section.fontFamily; font.pixelSize: Style.font.caption; color: section.dim; wrapMode: Text.Wrap }
  PlainText { Layout.fillWidth: true; visible: !!section.currentFact; text: section.currentFact ? section.textFor("stats.received", {bytes:NativeSnapshot.statisticsBytes(section.currentFact.received, section.locale)}) : ""; font.family: section.fontFamily; font.pixelSize: Style.font.body; color: section.foreground; wrapMode: Text.WrapAnywhere }
  PlainText { Layout.fillWidth: true; visible: !!section.currentFact; text: section.currentFact ? section.textFor("stats.sent", {bytes:NativeSnapshot.statisticsBytes(section.currentFact.sent, section.locale)}) : ""; font.family: section.fontFamily; font.pixelSize: Style.font.body; color: section.foreground; wrapMode: Text.WrapAnywhere }
  PlainText { Layout.fillWidth: true; visible: !!section.currentFact && section.currentFact.partial; text: section.textFor(section.currentFact && section.currentFact.overflow ? "stats.overflow" : "stats.partial"); font.family: section.fontFamily; font.pixelSize: Style.font.caption; color: section.dim; wrapMode: Text.Wrap }
  PlainText { Layout.fillWidth: true; visible: section.disconnectRequired && !!section.currentFact; text: section.textFor("stats.disconnect_first"); font.family: section.fontFamily; font.pixelSize: Style.font.caption; color: section.dim; wrapMode: Text.Wrap }
  PlainText { Layout.fillWidth: true; visible: section.error !== ""; text: visible ? section.textFor(section.error) : ""; font.family: section.fontFamily; font.pixelSize: Style.font.caption; color: section.urgent; wrapMode: Text.Wrap }

  Button {
    id: toggleButton
    Layout.fillWidth: true
    text: section.textFor(section.currentFact && section.currentFact.enabled ? "stats.disable" : "stats.enable")
    foreground: Commons.Color.accent
    bordered: true
    focusable: true
    enabled: section.canSave
    onClicked: section.toggleRecording()
  }

  Button {
    id: checkButton
    Layout.fillWidth: true
    text: section.textFor("stats.check")
    bordered: true
    focusable: true
    enabled: section.canCheck
    onClicked: section.checkRequested()
  }

  Button {
    id: reviewButton
    Layout.fillWidth: true
    text: section.textFor("stats.reset_review")
    bordered: true
    focusable: true
    enabled: section.canSave && !!section.currentFact && section.currentFact.since > 0
    onClicked: section.reviewReset()
  }

  ColumnLayout {
    id: resetReview
    Layout.fillWidth: true
    visible: section.resetCurrent
    Keys.onEscapePressed: function(event) {
      section.cancelReset()
      event.accepted = true
    }
    PlainText { Layout.fillWidth: true; text: section.textFor("stats.reset_notice"); font.family: section.fontFamily; font.pixelSize: Style.font.body; color: section.foreground; wrapMode: Text.Wrap }
    Button {
      id: cancelButton
      Layout.fillWidth: true
      text: section.textFor("common.cancel")
      bordered: true
      focusable: true
      onClicked: section.cancelReset()
    }
    Button {
      id: confirmButton
      Layout.fillWidth: true
      text: section.textFor("stats.reset")
      foreground: section.urgent
      bordered: true
      focusable: true
      enabled: section.canSave && section.resetCurrent
      onClicked: section.confirmReset()
    }
  }
}
