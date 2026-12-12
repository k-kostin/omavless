// SPDX-License-Identifier: MIT
// Copyright (c) 2026 OmaVLESS contributors

import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "I18n.js" as I18n

// A compact, read-only view of the state Mihomo actually loaded. The service
// has already reduced controller data to bounded plain fields and terminal
// VPN/DIRECT/REJECT outcomes; this component still uses PlainText at every
// controller-controlled sink.
Item {
  id: page

  required property bool loading
  required property string errorCode
  required property var loadedRules
  required property int loadedRuleTotal
  required property bool loadedRulesTruncated
  required property var loadedRuleProviders
  required property int loadedRuleProviderTotal
  required property bool loadedRuleProvidersTruncated
  property color foreground: Commons.Color.foreground
  property color dim: Qt.darker(foreground, 1.55)
  property color urgent: Commons.Color.urgent
  property string fontFamily: Style.font.family
  property string locale: "en"
  property string nativeLocalSummary: ""
  property string nativeSetupSummary: ""
  readonly property real controlHeight: Style.space(32)
  readonly property int visibleRuleLimit: 300
  readonly property var focusTargets: [backButton, refreshButton, searchField]
  property alias flickable: diagnosticsFlick
  readonly property bool searchActive: searchField.activeFocus
  readonly property bool keyboardControlActive: backButton.activeFocus
    || refreshButton.activeFocus || searchField.activeFocus
  readonly property var filteredRules: filterRules()
  readonly property int filteredRuleTotal: countFilteredRules()

  signal backRequested()
  signal refreshRequested()

  focus: visible
  implicitHeight: content.implicitHeight
  Keys.onEscapePressed: backRequested()

  function resetSearchFocus() {
    searchField.text = ""
    Qt.callLater(function() { searchField.forceActiveFocus() })
  }

  function textFor(key, values) {
    return I18n.translate(key, locale, values || {})
  }

  function localizedCount(baseKey, count) {
    return I18n.plural(baseKey, count, locale)
  }

  function normalizedQuery() {
    return String(searchField.text || "").trim().toLowerCase()
  }

  function ruleMatches(rule, query) {
    if (query === "") return true
    return String(rule.type || "").toLowerCase().indexOf(query) >= 0
      || String(rule.payload || "").toLowerCase().indexOf(query) >= 0
      || String(rule.target || "").toLowerCase().indexOf(query) >= 0
  }

  function filterRules() {
    var source = loadedRules
    var query = normalizedQuery()
    var result = []
    for (var i = 0; i < source.length && result.length < visibleRuleLimit; i++) {
      if (ruleMatches(source[i], query)) result.push(source[i])
    }
    return result
  }

  function countFilteredRules() {
    var source = loadedRules
    var query = normalizedQuery()
    var count = 0
    for (var i = 0; i < source.length; i++) if (ruleMatches(source[i], query)) count++
    return count
  }

  function providerSummary(provider) {
    var parts = []
    if (provider.behavior !== "") parts.push(provider.behavior)
    parts.push(provider.ruleCount >= 0
      ? localizedCount("rule", provider.ruleCount)
      : textFor("diagnostics.count_unavailable"))
    parts.push(textFor("native.diagnostics.provider." + provider.status))
    return parts.join(" · ")
  }

  function providerUpdated(provider) {
    return provider.updatedAt !== ""
      ? textFor("diagnostics.last_update", { timestamp: provider.updatedAt })
      : textFor("diagnostics.last_update_unknown")
  }

  function ruleSummary() {
    var parts = [textFor("diagnostics.rules_summary", {
      matching: filteredRuleTotal,
      loaded: page.loadedRuleTotal
    })]
    if (filteredRuleTotal > visibleRuleLimit)
      parts.push(textFor("diagnostics.showing_first", { count: visibleRuleLimit }))
    if (page.loadedRulesTruncated)
      parts.push(textFor("diagnostics.controller_bounded"))
    return parts.join(" · ")
  }

  Flickable {
    id: diagnosticsFlick
    anchors.fill: parent
    contentWidth: width
    contentHeight: content.implicitHeight
    clip: true
    boundsBehavior: Flickable.StopAtBounds
    flickableDirection: Flickable.VerticalFlick
    interactive: contentHeight > height
    ScrollBar.vertical: OmaScrollBar { policy: ScrollBar.AsNeeded }

    Column {
      id: content
      width: Math.max(0, diagnosticsFlick.width - Style.space(16))
      spacing: Style.space(12)

      RowLayout {
        width: parent.width
        spacing: Style.space(8)

        Button {
          id: backButton
          text: page.textFor("common.back")
          bordered: true
          foreground: page.foreground
          fontFamily: page.fontFamily
          Layout.preferredHeight: page.controlHeight
          focusable: true
          KeyNavigation.tab: refreshButton
          KeyNavigation.backtab: searchField
          Keys.onEscapePressed: page.backRequested()
          onClicked: page.backRequested()
        }

        ColumnLayout {
          Layout.fillWidth: true
          spacing: 0
          PlainText {
            Layout.fillWidth: true
            text: page.textFor("diagnostics.title")
            color: page.foreground
            font.family: page.fontFamily
            font.pixelSize: Style.font.title
            elide: Text.ElideRight
          }
          PlainText {
            Layout.fillWidth: true
            text: page.textFor("diagnostics.subtitle")
            color: page.dim
            font.family: page.fontFamily
            font.pixelSize: Style.font.caption
            elide: Text.ElideRight
          }
        }

        Button {
          id: refreshButton
          text: page.loading
            ? page.textFor("common.loading") : page.textFor("common.refresh")
          bordered: true
          enabled: !page.loading
          foreground: enabled ? page.foreground : page.dim
          fontFamily: page.fontFamily
          Layout.preferredHeight: page.controlHeight
          focusable: true
          KeyNavigation.tab: searchField
          KeyNavigation.backtab: backButton
          Keys.onEscapePressed: page.backRequested()
          onClicked: page.refreshRequested()
        }
      }

      PlainText {
        width: parent.width
        text: page.textFor("native.diagnostics.scope")
        color: page.dim
        font.family: page.fontFamily
        font.pixelSize: Style.font.caption
        wrapMode: Text.Wrap
      }

      // Installation and local-health detail belongs here, not in Settings.
      PlainText {
        width: parent.width
        text: [page.nativeLocalSummary, page.nativeSetupSummary,
          page.textFor("native.settings.healthScope")].filter(function(value) { return value !== "" }).join("\n\n")
        color: page.dim
        font.family: page.fontFamily
        font.pixelSize: Style.font.caption
        wrapMode: Text.WordWrap
      }

      PlainText {
        visible: page.errorCode !== ""
        width: parent.width
        text: page.textFor("diagnostics.error.unavailable")
        color: page.dim
        font.family: page.fontFamily
        font.pixelSize: Style.font.bodySmall
        wrapMode: Text.WordWrap
      }

      PlainText {
        visible: page.loading
          && page.loadedRules.length === 0
        width: parent.width
        text: page.textFor("diagnostics.reading")
        color: page.dim
        font.family: page.fontFamily
        font.pixelSize: Style.font.bodySmall
      }

      PanelSeparator { foreground: page.foreground }

      PlainText {
        width: parent.width
        text: page.textFor("diagnostics.loaded_rules")
        color: Commons.Color.accent
        font.family: page.fontFamily
        font.pixelSize: Style.font.subtitle
        font.bold: true
      }

      SafeTextField {
        id: searchField
        locale: page.locale
        maximumLength: 128
        width: parent.width
        height: page.controlHeight
        placeholderText: page.textFor("diagnostics.search_placeholder")
        foreground: page.foreground
        font.family: page.fontFamily
        KeyNavigation.tab: backButton
        KeyNavigation.backtab: refreshButton
        Keys.onEscapePressed: page.backRequested()
      }

      PlainText {
        visible: page.loadedRules.length > 0
        width: parent.width
        text: page.ruleSummary()
        color: page.dim
        font.family: page.fontFamily
        font.pixelSize: Style.font.caption
        wrapMode: Text.WordWrap
      }

      PlainText {
        visible: !page.loading
          && page.errorCode === "" && filteredRuleTotal === 0
        width: parent.width
        text: page.loadedRules.length === 0
          ? page.textFor("diagnostics.no_loaded_rules")
          : page.textFor("diagnostics.no_rule_match")
        color: page.dim
        font.family: page.fontFamily
        font.pixelSize: Style.font.bodySmall
      }

      Repeater {
        model: page.filteredRules

        BorderSurface {
          required property var modelData
          width: content.width
          height: ruleRow.implicitHeight + Style.space(14)
          color: "transparent"
          borderSpec: Border.flat(Util.alpha(page.foreground, 0.24), Style.normalBorderWidth)
          radius: Style.cornerRadius

          RowLayout {
            id: ruleRow
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.verticalCenter: parent.verticalCenter
            anchors.leftMargin: Style.space(9)
            anchors.rightMargin: Style.space(9)
            spacing: Style.space(8)

            ColumnLayout {
              Layout.fillWidth: true
              spacing: Style.space(2)
              PlainText {
                Layout.fillWidth: true
                text: modelData.type !== ""
                  ? modelData.type : page.textFor("diagnostics.rule_fallback")
                color: page.foreground
                font.family: page.fontFamily
                font.pixelSize: Style.font.bodySmall
                font.bold: true
                elide: Text.ElideRight
              }
              PlainText {
                Layout.fillWidth: true
                text: modelData.payload !== ""
                  ? modelData.payload : page.textFor("diagnostics.no_payload")
                color: page.dim
                font.family: page.fontFamily
                font.pixelSize: Style.font.caption
                wrapMode: Text.WrapAnywhere
                maximumLineCount: 2
                elide: Text.ElideRight
              }
            }

            PlainText {
              text: modelData.target
              color: modelData.target === "REJECT" ? page.urgent : Commons.Color.accent
              font.family: page.fontFamily
              font.pixelSize: Style.font.bodySmall
              font.bold: true
              Layout.alignment: Qt.AlignVCenter
            }
          }
        }
      }

      PanelSeparator { foreground: page.foreground }

      RowLayout {
        width: parent.width
        spacing: Style.space(8)
        ColumnLayout {
          Layout.fillWidth: true
          spacing: 0
          PlainText {
            Layout.fillWidth: true
            text: page.textFor("diagnostics.rule_providers")
            color: Commons.Color.accent
            font.family: page.fontFamily
            font.pixelSize: Style.font.subtitle
            font.bold: true
          }
          PlainText {
            Layout.fillWidth: true
            text: page.textFor("diagnostics.providers_loaded", {count:page.loadedRuleProviderTotal})
            color: page.dim
            font.family: page.fontFamily
            font.pixelSize: Style.font.caption
          }
        }
      }

      PlainText {
        visible: !page.loading
          && page.errorCode === ""
          && page.loadedRuleProviders.length === 0
        width: parent.width
        text: page.textFor("diagnostics.no_loaded_providers")
        color: page.dim
        font.family: page.fontFamily
        font.pixelSize: Style.font.bodySmall
      }

      Repeater {
        model: page.loadedRuleProviders

        BorderSurface {
          required property var modelData
          width: content.width
          height: providerBody.implicitHeight + Style.space(14)
          color: "transparent"
          borderSpec: Border.flat(Util.alpha(page.foreground, 0.24), Style.normalBorderWidth)
          radius: Style.cornerRadius

          Column {
            id: providerBody
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.verticalCenter: parent.verticalCenter
            anchors.leftMargin: Style.space(9)
            anchors.rightMargin: Style.space(9)
            spacing: Style.space(2)
            PlainText {
              width: parent.width
              text: modelData.name
              color: page.foreground
              font.family: page.fontFamily
              font.pixelSize: Style.font.bodySmall
              font.bold: true
              elide: Text.ElideRight
            }
            PlainText {
              width: parent.width
              text: page.providerSummary(modelData)
              color: page.dim
              font.family: page.fontFamily
              font.pixelSize: Style.font.caption
              elide: Text.ElideRight
            }
            PlainText {
              width: parent.width
              text: page.providerUpdated(modelData)
              color: page.dim
              font.family: page.fontFamily
              font.pixelSize: Style.font.caption
              wrapMode: Text.WrapAnywhere
              maximumLineCount: 2
              elide: Text.ElideRight
            }
          }
        }
      }

      PlainText {
        visible: page.loadedRuleProvidersTruncated
        width: parent.width
        text: page.textFor("diagnostics.provider_output_bounded")
        color: page.dim
        font.family: page.fontFamily
        font.pixelSize: Style.font.caption
      }

      Item { width: 1; height: Style.space(8) }
    }
  }
}
