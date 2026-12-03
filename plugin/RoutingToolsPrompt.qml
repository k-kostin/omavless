// SPDX-License-Identifier: MIT
// Copyright (c) 2026 OmaVLESS contributors

import QtQuick
import QtQuick.Controls
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "I18n.js" as I18n
import "NativePresentation.js" as NativePresentation

// Advanced routing stays behind Settings. The default panel remains a
// three-button connection surface; this sheet exposes only user-level ideas:
// what to match, where it goes, and which rule decided a test destination.
FocusScope {
  id: prompt

  property var rules: []
  property var result: null
  property bool loading: false
  property bool busy: false
  property bool refreshAvailable: false
  property string rulesUpdatedLabel: ""
  property string statusText: ""
  property string errorText: ""
  property color foreground: Commons.Color.foreground
  property color dim: Qt.darker(foreground, 1.55)
  property color urgent: Commons.Color.urgent
  property string fontFamily: Style.font.family
  property string locale: "en"
  // Qt's attached scrollbar overlays Flickable content. Reserve the same
  // physical gutter as the panel pages so text and controls stay clear.
  readonly property real scrollGutter: Style.space(16)
  property string matchChoice: "suffix"
  property string actionChoice: "proxy"
  property var submittedRule: null

  signal addRule(string kind, string action, string value)
  signal deleteRule(var rule)
  signal checkRoute(string value)
  signal refreshRules()
  signal canceled()

  visible: false
  focus: visible

  function openTools() {
    visible = true
    Qt.callLater(function() {
      if (!prompt.visible) return
      if (checkField.enabled) checkField.forceActiveFocus()
      else closeButton.forceActiveFocus()
    })
  }

  function dismiss() {
    visible = false
    checkField.text = ""
    ruleField.text = ""
    submittedRule = null
  }

  function focusTargets() {
    var targets = [checkField, checkButton]
    for (var i = 0; i < matchButtons.count; i++) targets.push(matchButtons.itemAt(i))
    targets.push(ruleField)
    for (var j = 0; j < actionButtons.count; j++) targets.push(actionButtons.itemAt(j))
    targets.push(addButton)
    for (var k = 0; k < ruleRows.count; k++) {
      var row = ruleRows.itemAt(k)
      if (row) targets.push(row.removeControl)
    }
    return targets.concat([refreshButton, closeButton])
  }

  function submitRule() {
    if (!busy && ruleField.text.trim() !== "") addRule(matchChoice, actionChoice, ruleField.text)
  }

  function trackRule(operationId, kind, action, value) {
    submittedRule = {operationId:operationId, kind:kind, action:action, value:value}
    if (!operationId) completeRule(operationId)
  }

  function completeRule(operationId) {
    var match = submittedRule
    if (!match || match.operationId !== operationId) return
    if (match.value === ruleField.text && match.kind === matchChoice && match.action === actionChoice)
      ruleField.text = ""
    submittedRule = null
  }

  function textFor(key, values) {
    return I18n.translate(key, locale, values || {})
  }

  function outcomeTitle(value) {
    if (!value) return ""
    if (value.outcome === "vpn") return "VPN"
    if (value.outcome === "direct") return textFor("routing_tools.outcome.direct")
    if (value.outcome === "block") return textFor("routing_tools.outcome.blocked")
    return textFor("routing_tools.outcome.needs_active")
  }

  function resultExplanation(value) {
    if (!value) return ""
    if (value.source === "disconnected")
      return textFor("routing_tools.result.disconnected")
    var rule = value.ruleType
    if (value.rulePayload !== "") rule += " · " + value.rulePayload
    return value.target !== ""
      ? textFor("routing_tools.result.route", { rule: rule, target: value.target })
      : rule
  }

  function kindLabel(kind) {
    if (kind === "domain") return textFor("routing_tools.kind.domain")
    if (kind === "suffix") return textFor("routing_tools.kind.suffix")
    return textFor("routing_tools.kind.ip_range")
  }

  function actionLabel(action) {
    if (action === "proxy") return "VPN"
    if (action === "direct") return textFor("routing_tools.action.direct")
    return textFor("routing_tools.action.block")
  }

  Keys.onEscapePressed: canceled()
  Keys.onPressed: function(event) { NativePresentation.promptTab(event, focusTargets(), routingScroll) }

  Rectangle {
    anchors.fill: parent
    color: Util.alpha(Commons.Color.background, 0.82)
    MouseArea { anchors.fill: parent; onClicked: prompt.canceled() }

    BorderSurface {
      id: card
      width: Math.min(parent.width - Style.space(24), Style.space(470))
      height: Math.min(parent.height - Style.space(24), content.implicitHeight
        + card.contentTopInset + card.contentBottomInset)
      anchors.centerIn: parent
      color: Commons.Color.background
      borderSpec: Border.flat(Commons.Color.accent, Style.normalBorderWidth)
      padding: Style.space(18)
      radius: Style.cornerRadius

      MouseArea { anchors.fill: parent; onClicked: {} }

      Flickable {
        id: routingScroll
        anchors.left: parent.left
        anchors.right: parent.right
        anchors.top: parent.top
        anchors.bottom: parent.bottom
        anchors.topMargin: card.contentTopInset
        anchors.bottomMargin: card.contentBottomInset
        anchors.leftMargin: card.contentLeftInset
        anchors.rightMargin: card.contentRightInset
        contentWidth: width
        contentHeight: content.implicitHeight
        clip: true
        boundsBehavior: Flickable.StopAtBounds
        interactive: contentHeight > height
        ScrollBar.vertical: OmaScrollBar { policy: ScrollBar.AsNeeded }

        Column {
          id: content
          width: Math.max(0, parent.width - prompt.scrollGutter)
          spacing: Style.space(11)

          PlainText {
            width: parent.width
            text: prompt.textFor("routing_tools.title")
            color: prompt.foreground
            font.family: prompt.fontFamily
            font.pixelSize: Style.font.title
          }

          PlainText {
            width: parent.width
            text: prompt.textFor("routing_tools.destination_question")
            color: Commons.Color.accent
            font.family: prompt.fontFamily
            font.pixelSize: Style.font.subtitle
            font.bold: true
          }

          Row {
            width: parent.width
            spacing: Style.space(7)
            SafeTextField {
              id: checkField
              Keys.forwardTo: [prompt]
              locale: prompt.locale
              maximumLength: 1024
              width: parent.width - checkButton.width - parent.spacing
              placeholderText: prompt.textFor("routing_tools.destination_placeholder")
              foreground: prompt.foreground
              font.family: prompt.fontFamily
              enabled: !prompt.busy
              onAccepted: if (text.trim() !== "") prompt.checkRoute(text)
              Keys.onEscapePressed: prompt.canceled()
            }
            Button {
              id: checkButton
              Keys.forwardTo: [prompt]
              text: prompt.loading
                ? prompt.textFor("routing_tools.checking") : prompt.textFor("routing_tools.check")
              bordered: true
              enabled: checkField.text.trim() !== "" && !prompt.busy
              focusable: true
              foreground: enabled ? prompt.foreground : prompt.dim
              fontFamily: prompt.fontFamily
              onClicked: prompt.checkRoute(checkField.text)
            }
          }

          PlainText {
            width: parent.width
            text: prompt.textFor("routing_tools.check_help")
            color: prompt.dim
            font.family: prompt.fontFamily
            font.pixelSize: Style.font.caption
            wrapMode: Text.WordWrap
          }

          BorderSurface {
            visible: prompt.result !== null
            width: parent.width
            height: resultBody.implicitHeight + Style.space(16)
            color: "transparent"
            borderSpec: Border.flat(Util.alpha(prompt.foreground, 0.28), Style.normalBorderWidth)
            radius: Style.cornerRadius
            Column {
              id: resultBody
              anchors.left: parent.left
              anchors.right: parent.right
              anchors.verticalCenter: parent.verticalCenter
              anchors.leftMargin: Style.space(10)
              anchors.rightMargin: Style.space(10)
              spacing: Style.space(2)
              PlainText {
                width: parent.width
                text: prompt.outcomeTitle(prompt.result)
                color: prompt.result && prompt.result.outcome === "block"
                  ? prompt.urgent : Commons.Color.accent
                font.family: prompt.fontFamily
                font.pixelSize: Style.font.body
                font.bold: true
              }
              PlainText {
                width: parent.width
                text: prompt.resultExplanation(prompt.result)
                color: prompt.dim
                font.family: prompt.fontFamily
                font.pixelSize: Style.font.caption
                wrapMode: Text.WrapAnywhere
              }
            }
          }

          PanelSeparator { foreground: prompt.foreground }

          PlainText {
            width: parent.width
            text: prompt.textFor("routing_tools.custom_rules")
            color: Commons.Color.accent
            font.family: prompt.fontFamily
            font.pixelSize: Style.font.subtitle
            font.bold: true
          }

          PlainText {
            width: parent.width
            text: prompt.textFor("routing_tools.custom_rules_help")
            color: prompt.dim
            font.family: prompt.fontFamily
            font.pixelSize: Style.font.caption
            wrapMode: Text.WordWrap
          }

          Flow {
            width: parent.width
            spacing: Style.space(5)
            Repeater {
              id: matchButtons
              model: [
                { label: prompt.textFor("routing_tools.match.exact"), value: "domain" },
                { label: prompt.textFor("routing_tools.match.suffix"), value: "suffix" },
                { label: prompt.textFor("routing_tools.kind.ip_range"), value: "ipcidr" }
              ]
              Button {
                required property var modelData
                focusable: true
                Keys.forwardTo: [prompt]
                enabled: !prompt.busy
                text: modelData.label
                bordered: prompt.matchChoice === modelData.value
                foreground: prompt.matchChoice === modelData.value ? Commons.Color.accent : prompt.dim
                fontFamily: prompt.fontFamily
                onClicked: prompt.matchChoice = modelData.value
              }
            }
          }

          SafeTextField {
            id: ruleField
            Keys.forwardTo: [prompt]
            locale: prompt.locale
            maximumLength: 1024
            width: parent.width
            placeholderText: prompt.matchChoice === "ipcidr"
              ? "203.0.113.0/24" : "example.com"
            foreground: prompt.foreground
            font.family: prompt.fontFamily
            enabled: !prompt.busy
            onAccepted: prompt.submitRule()
            Keys.onEscapePressed: prompt.canceled()
          }

          Flow {
            width: parent.width
            spacing: Style.space(7)
            Row {
              id: actionChoices
              spacing: Style.space(5)
              Repeater {
                id: actionButtons
                model: [
                  { label: "VPN", value: "proxy" },
                  { label: prompt.textFor("routing_tools.action.direct"), value: "direct" },
                  { label: prompt.textFor("routing_tools.action.block"), value: "reject" }
                ]
                Button {
                  required property var modelData
                  focusable: true
                  Keys.forwardTo: [prompt]
                  enabled: !prompt.busy
                  text: modelData.label
                  bordered: prompt.actionChoice === modelData.value
                  foreground: prompt.actionChoice === modelData.value ? Commons.Color.accent : prompt.dim
                  fontFamily: prompt.fontFamily
                  onClicked: prompt.actionChoice = modelData.value
                }
              }
            }
            Item {
              visible: actionChoices.width + addButton.width + parent.spacing * 2 <= parent.width
              width: Math.max(0, parent.width - actionChoices.width - addButton.width
                - parent.spacing * 2)
              height: 1
            }
            Button {
              id: addButton
              Keys.forwardTo: [prompt]
              text: prompt.textFor("routing_tools.add_rule")
              bordered: true
              enabled: ruleField.text.trim() !== "" && !prompt.busy
              focusable: true
              foreground: enabled ? prompt.foreground : prompt.dim
              fontFamily: prompt.fontFamily
              onClicked: prompt.submitRule()
            }
          }

          PlainText {
            visible: !prompt.loading && prompt.rules.length === 0
            width: parent.width
            text: prompt.textFor("routing_tools.no_custom_rules")
            color: prompt.dim
            font.family: prompt.fontFamily
            font.pixelSize: Style.font.caption
          }

          Repeater {
            id: ruleRows
            model: prompt.rules
            BorderSurface {
              id: ruleRow
              readonly property Item removeControl: removeButton
              required property var modelData
              width: content.width
              height: ruleBody.implicitHeight + Style.space(14)
              color: "transparent"
              borderSpec: Border.flat(Util.alpha(prompt.foreground, 0.24), Style.normalBorderWidth)
              radius: Style.cornerRadius
              Row {
                id: ruleBody
                anchors.left: parent.left
                anchors.right: parent.right
                anchors.verticalCenter: parent.verticalCenter
                anchors.leftMargin: Style.space(9)
                anchors.rightMargin: Style.space(9)
                spacing: Style.space(8)
                Column {
                  width: parent.width - removeButton.width - parent.spacing
                  PlainText {
                    width: parent.width
                    text: ruleRow.modelData.value
                    color: prompt.foreground
                    font.family: prompt.fontFamily
                    font.pixelSize: Style.font.bodySmall
                    elide: Text.ElideMiddle
                  }
                  PlainText {
                    width: parent.width
                    text: prompt.kindLabel(ruleRow.modelData.kind) + " · "
                      + prompt.actionLabel(ruleRow.modelData.action)
                    color: prompt.dim
                    font.family: prompt.fontFamily
                    font.pixelSize: Style.font.caption
                  }
                }
                Button {
                  id: removeButton
                  Keys.forwardTo: [prompt]
                  focusable: true
                  text: prompt.textFor("routing_tools.remove")
                  bordered: true
                  enabled: !prompt.busy
                  foreground: enabled ? prompt.urgent : prompt.dim
                  fontFamily: prompt.fontFamily
                  onClicked: prompt.deleteRule(ruleRow.modelData)
                }
              }
            }
          }

          PanelSeparator { foreground: prompt.foreground }

          Row {
            width: parent.width
            spacing: Style.space(8)
            Column {
              width: parent.width - refreshButton.width - parent.spacing
              PlainText {
                width: parent.width
                text: prompt.textFor("settings.remote_rules")
                color: prompt.foreground
                font.family: prompt.fontFamily
                font.pixelSize: Style.font.bodySmall
              }
              PlainText {
                width: parent.width
                text: prompt.rulesUpdatedLabel
                color: prompt.dim
                font.family: prompt.fontFamily
                font.pixelSize: Style.font.caption
                wrapMode: Text.WordWrap
              }
            }
            Button {
              id: refreshButton
              Keys.forwardTo: [prompt]
              focusable: true
              text: prompt.textFor("routing_tools.refresh_now")
              bordered: true
              enabled: prompt.refreshAvailable && !prompt.busy
              foreground: enabled ? prompt.foreground : prompt.dim
              fontFamily: prompt.fontFamily
              onClicked: prompt.refreshRules()
            }
          }

          PlainText {
            visible: !prompt.refreshAvailable
            width: parent.width
            text: prompt.textFor("routing_tools.refresh_requires_connection")
            color: prompt.dim
            font.family: prompt.fontFamily
            font.pixelSize: Style.font.caption
            wrapMode: Text.WordWrap
          }

          PlainText {
            visible: prompt.errorText !== "" || prompt.statusText !== ""
            width: parent.width
            text: prompt.errorText !== "" ? prompt.errorText : prompt.statusText
            color: prompt.errorText !== "" ? prompt.urgent : prompt.dim
            font.family: prompt.fontFamily
            font.pixelSize: Style.font.caption
            wrapMode: Text.WrapAnywhere
          }

          Item {
            width: parent.width
            implicitHeight: closeButton.implicitHeight
            Button {
              id: closeButton
              Keys.forwardTo: [prompt]
              focusable: true
              anchors.right: parent.right
              text: prompt.textFor("common.close")
              bordered: true
              foreground: prompt.foreground
              fontFamily: prompt.fontFamily
              onClicked: prompt.canceled()
            }
          }
        }
      }
    }
  }
}
