pragma ComponentBehavior: Bound

import QtQuick
import Quickshell
import qs.Commons
import qs.Commons as Commons
import qs.Ui

// HoldMic in the Omarchy bar: the pixel mic mark and a popup with the live
// state, the shortcuts and the switches that matter. The mark is red with a
// slash while muted, the accent while the key is held, and the bar foreground
// while push-to-talk is off.
//
// The plugin service runs `holdmic ctl watch --client omarchy` once per shell,
// so this widget only reads it, builds the popup and sends clicks back. When
// the app is not running the mark stays dimmed and the tooltip says so.
BarWidget {
  id: root

  moduleName: "uk.stov.holdmic"
  // The bar injects underFullscreen only for widgets that ask for it.
  property bool acceptsUnderFullscreen: true
  property bool opened: false

  // The shell creates the service when the plugin loads and shares it here.
  readonly property var service: bar && bar.shell
    ? bar.shell.serviceFor(root.moduleName) : null
  readonly property bool connected: service ? service.connected === true : false
  readonly property bool installed: service ? service.installed !== false : true
  readonly property bool notInstalled: !root.installed
  readonly property string micState: service ? service.micState : "muted"
  readonly property bool pttOn: service ? service.pttOn : true
  readonly property var binds: service ? service.binds : []
  readonly property var firstMics: root.binds.length > 0 && root.binds[0] ? root.binds[0].mics : "all"
  readonly property int releaseDelay: service ? service.releaseDelay : 0
  readonly property bool soundCues: service ? service.soundCues : true
  readonly property real level: service ? service.level : 0

  // ---- Install ----
  // This plugin's own installer. Qt.resolvedUrl resolves against this file,
  // the way the other Omarchy plugins find their own scripts; the file URL is
  // decoded and stripped down to a plain path the terminal can run.
  readonly property string installerPath: decodeURIComponent(
    String(Qt.resolvedUrl("bin/install")).replace(/^file:\/\//, ""))

  // The one command the popup shows and copies. It is the installer above run
  // with bash, so the text on screen and the text in the terminal are the
  // same.
  // BEGIN install-command
  readonly property string installCommand: 'bash ' + Util.shellQuote(root.installerPath)
  // END install-command

  // One installer at a time: a click sets this, the app appearing or ten
  // minutes clears it again.
  property bool installing: false
  // "Copy command" answers with "Copied" for two seconds.
  property bool copied: false

  readonly property color barForeground: bar ? bar.barForeground : Commons.Color.foreground
  readonly property color accent: Commons.Color.accent
  readonly property color urgent: Commons.Color.urgent
  readonly property color popupText: Commons.Color.popups.text
  readonly property color popupDim: Qt.rgba(popupText.r, popupText.g, popupText.b, 0.62)
  readonly property string family: bar && bar.fontFamily ? bar.fontFamily : Style.font.family

  readonly property string stateWord: root.micState === "live"
    ? strings.t("state.live")
    : root.micState === "off" ? strings.t("state.off") : strings.t("state.muted")
  readonly property color stateColor: !root.connected || !root.installed
    ? root.popupDim
    : root.micState === "live" ? root.accent
    : root.micState === "off" ? root.popupText : root.urgent

  // Held is accent, always-on is the bar foreground, muted is urgent red.
  readonly property color glyphColor: !root.connected
    ? root.barForeground
    : root.micState === "live" ? root.accent
    : root.micState === "muted" ? root.urgent : root.barForeground

  implicitWidth: button.implicitWidth
  implicitHeight: button.implicitHeight

  function close() {
    opened = false
  }

  onUnderFullscreenChanged: if (underFullscreen) close()

  // The app appearing ends the install guard early.
  onInstalledChanged: if (root.installed) root.installing = false

  function togglePtt() {
    if (service) service.toggle()
  }

  function openSection(section) {
    if (service) service.show(section)
    close()
  }

  // Installed but down: start the app. Already running: bring up the window.
  function openHoldMic() {
    if (!root.service) return
    if (root.connected) root.service.show()
    else Quickshell.execDetached(["holdmic"])
    close()
  }

  // Install HoldMic in Omarchy's floating terminal, which presents the
  // command it is about to run. The sudo prompt and stdin belong to that
  // terminal, and the plugin's own installer does the rest.
  function installInTerminal() {
    if (root.installing) return
    root.installing = true
    installGuard.restart()
    if (root.service && root.service.requestInstall) root.service.requestInstall()
    // BEGIN install-argv
    Util.execArgv([
      "omarchy-launch-floating-terminal-with-presentation",
      Util.shellQuote(root.installerPath)
    ])
    // END install-argv
    close()
  }

  // Copy command: same pattern as the shell's own panels, then answer on the
  // row itself so the popup stays open.
  function copyCommand() {
    Quickshell.execDetached([
      "bash",
      "-c",
      "printf %s " + Util.shellQuote(root.installCommand) + " | wl-copy"
    ])
    root.copied = true
    copiedTimer.restart()
  }

  function tooltipText() {
    if (!root.installed) return strings.t("tooltip.notInstalled")
    if (!root.connected) return strings.t("tooltip.notRunning")
    if (root.micState === "live") return strings.t("tooltip.live")
    if (root.micState === "off") return strings.t("tooltip.off")
    return strings.t("tooltip.muted")
  }

  function micsText(mics) {
    if (mics === undefined || mics === null || mics === "all") return strings.t("mics.all")
    if (Array.isArray(mics)) {
      if (mics.length === 0) return strings.t("mics.none")
      if (mics.length === 1) return String(mics[0])
      return strings.tn("mics.count", mics.length).arg(Commons.I18n.formatNumber(mics.length))
    }
    return strings.t("mics.all")
  }

  // Green -> yellow -> red across the meter, the same stops as the app:
  // yellow at -18 dBFS (0.75), red at -9 (0.9375).
  function meterColour(t) {
    const green = root.accent
    const red = root.urgent
    const yellow = Qt.rgba(
      (green.r + red.r) / 2,
      (green.g + red.g) / 2,
      (green.b + red.b) / 2,
      1
    )
    const yellowAt = 0.75
    const redAt = 0.9375
    if (t <= yellowAt) {
      const k = t / yellowAt
      return Qt.rgba(
        green.r + (yellow.r - green.r) * k,
        green.g + (yellow.g - green.g) * k,
        green.b + (yellow.b - green.b) * k,
        1
      )
    }
    if (t <= redAt) {
      const k = (t - yellowAt) / (redAt - yellowAt)
      return Qt.rgba(
        yellow.r + (red.r - yellow.r) * k,
        yellow.g + (red.g - yellow.g) * k,
        yellow.b + (red.b - yellow.b) * k,
        1
      )
    }
    return red
  }

  Commons.Translations {
    id: strings
    directory: Qt.resolvedUrl("i18n")
  }

  // 16x14 pixel microphone, the same mark as the window.
  readonly property var micGrid: [
    "......XXXX......",
    ".....XXXXXX.....",
    ".....XXXXXX.....",
    ".....XXXXXX.....",
    ".....XXXXXX.....",
    ".....XXXXXX.....",
    "..X..XXXXXX..X..",
    "..X..XXXXXX..X..",
    "..XX..XXXX..XX..",
    "...XX......XX...",
    "....XXXXXXXX....",
    ".......XX.......",
    ".......XX.......",
    ".....XXXXXX....."
  ]

  Component {
    id: barGlyph

    Item {
      id: glyph
      readonly property real cell: 1.6
      width: 16 * cell
      height: 14 * cell

      Repeater {
        model: 16 * 14

        Rectangle {
          required property int index
          readonly property int column: index % 16
          readonly property int row: Math.floor(index / 16)
          readonly property bool mic: root.micGrid[row].charAt(column) === "X"
          readonly property bool slash: root.micState === "muted"
            && row < 14 && (column === row + 1 || column === row + 2)
          visible: mic || slash
          x: column * glyph.cell
          y: row * glyph.cell
          width: glyph.cell
          height: glyph.cell
          color: root.glyphColor
        }
      }

      // Accent underline while the popup is open.
      Rectangle {
        visible: root.opened
        anchors.bottom: parent.bottom
        width: parent.width
        height: 1
        color: root.accent
      }
    }
  }

  // The larger mark in the popup header, the same grid at a bigger cell.
  component PopupMark: Item {
    id: mark
    readonly property real cell: 2.2
    width: 16 * cell
    height: 14 * cell

    Repeater {
      model: 16 * 14

      Rectangle {
        required property int index
        readonly property int column: index % 16
        readonly property int row: Math.floor(index / 16)
        readonly property bool mic: root.micGrid[row].charAt(column) === "X"
        readonly property bool slash: root.micState === "muted"
          && row < 14 && (column === row + 1 || column === row + 2)
        visible: mic || slash
        x: column * mark.cell
        y: row * mark.cell
        width: mark.cell
        height: mark.cell
        color: !root.connected || !root.installed
          ? root.popupDim
          : root.micState === "live" ? root.accent
          : root.micState === "muted" ? root.urgent : root.popupText
      }
    }
  }

  BarIconButton {
    id: button
    anchors.fill: parent
    bar: root.bar
    iconComponent: barGlyph
    active: root.opened
    useActiveColor: false
    dimmed: !root.connected
    tooltipText: root.tooltipText()

    onPressed: function(mouseButton) {
      if (mouseButton === Qt.MiddleButton) root.togglePtt()
      else if (mouseButton === Qt.LeftButton) root.opened = !root.opened
    }
  }

  PopupCard {
    id: popup
    anchorItem: button
    bar: root.bar
    owner: root
    open: root.opened
    contentWidth: popup.fittedContentWidth(Style.space(340))
    contentHeight: popup.fittedContentHeight(contentColumn.implicitHeight, Style.space(560))

    Column {
      id: contentColumn
      width: parent ? parent.width : Style.space(340)
      spacing: Style.space(8)

      // ---- Header: mark, name, state caption, push-to-talk switch ----
      Item {
        width: parent.width
        implicitHeight: Math.max(mark.height, labels.implicitHeight, toggle.implicitHeight)

        PopupMark {
          id: mark
          anchors.left: parent.left
          anchors.verticalCenter: parent.verticalCenter
        }

        Column {
          id: labels
          anchors.left: mark.right
          anchors.leftMargin: Style.space(12)
          anchors.right: toggle.left
          anchors.rightMargin: Style.space(12)
          anchors.verticalCenter: parent.verticalCenter
          spacing: Style.space(2)

          Text {
            text: strings.t("popup.title")
            textFormat: Text.PlainText
            color: root.popupText
            font.family: root.family
            font.pixelSize: Style.font.title
            font.bold: true
          }

          Text {
            text: !root.installed
              ? strings.t("state.notInstalled")
              : root.connected ? root.stateWord : strings.t("state.notRunning")
            textFormat: Text.PlainText
            color: root.stateColor
            font.family: root.family
            font.pixelSize: Style.font.caption
            font.bold: true
            font.letterSpacing: 1.2
          }
        }

        ToggleSwitch {
          id: toggle
          visible: root.installed
          anchors.right: parent.right
          anchors.verticalCenter: parent.verticalCenter
          checked: root.pttOn
          foreground: root.popupText
          onToggled: root.togglePtt()
        }
      }

      // ---- Not installed: install it, or copy the command ----
      Column {
        visible: root.notInstalled
        width: parent.width
        spacing: Style.space(8)

        Text {
          width: parent.width
          text: strings.t("popup.needsApp")
          textFormat: Text.PlainText
          wrapMode: Text.WordWrap
          color: root.popupDim
          font.family: root.family
          font.pixelSize: Style.font.body
        }

        // The command itself, selectable, on a subtle card.
        Rectangle {
          width: parent.width
          height: commandText.contentHeight + Style.space(16)
          color: Qt.rgba(root.popupText.r, root.popupText.g, root.popupText.b, 0.06)

          TextEdit {
            id: commandText
            anchors.fill: parent
            anchors.margins: Style.space(8)
            text: root.installCommand
            textFormat: TextEdit.PlainText
            readOnly: true
            selectByMouse: true
            wrapMode: TextEdit.WrapAnywhere
            color: root.popupText
            selectionColor: root.accent
            selectedTextColor: root.popupText
            font.family: "monospace"
            font.pixelSize: Style.font.caption
          }
        }

        PopupRow {
          label: strings.t("popup.install")
          onActivated: root.installInTerminal()
        }

        PopupRow {
          label: root.copied ? strings.t("popup.copied") : strings.t("popup.copyCommand")
          onActivated: root.copyCommand()
        }
      }

      // ---- Installed: meter, shortcuts and actions ----
      Column {
        visible: root.installed
        width: parent.width
        spacing: Style.space(8)

        // ---- Level meter: 16 segments, green -> yellow -> red ----
        Row {
          width: parent.width
          spacing: 2

          Repeater {
            model: 16

            Rectangle {
              required property int index
              readonly property bool lit: root.connected && root.micState !== "muted"
                && index < Math.round(root.level * 16)
              width: Math.max(2, Math.floor((contentColumn.width - 15 * 2) / 16))
              height: Style.space(4)
              color: lit
                ? root.meterColour(index / 15)
                : Qt.rgba(root.urgent.r, root.urgent.g, root.urgent.b, 0.22)
            }
          }
        }

        PanelSeparator { foreground: root.popupText }

        // ---- Shortcuts: one row per bind ----
        Repeater {
          model: root.binds

          PopupRow {
            required property var modelData
            required property int index
            label: index === 0
              ? strings.t("popup.shortcut")
              : strings.t("popup.shortcutIndexed").arg(index + 1)
            value: modelData && modelData.shortcut ? String(modelData.shortcut) : ""
            onActivated: root.openSection("shortcuts")
          }
        }

        PopupRow {
          label: strings.t("popup.microphones")
          value: root.micsText(root.firstMics)
          onActivated: root.openSection("microphones")
        }

        PopupRow {
          label: strings.t("popup.releaseDelay")
          value: strings.t("popup.releaseDelayValue").arg(Commons.I18n.formatNumber(root.releaseDelay))
          onActivated: root.openSection("release-delay")
        }

        PopupRow {
          label: strings.t("popup.soundCues")
          value: strings.t(root.soundCues ? "common.on" : "common.off")
          onActivated: root.openSection("sound-cues")
        }

        PanelSeparator { foreground: root.popupText }

        PopupRow {
          label: strings.t("popup.open")
          onActivated: root.openHoldMic()
        }

        PopupRow {
          label: strings.t("popup.quit")
          onActivated: {
            if (root.service) root.service.quit()
            root.close()
          }
        }
      }
    }
  }

  // Guards a repeat click while the install terminal is open.
  Timer {
    id: installGuard
    interval: 600000
    repeat: false
    onTriggered: root.installing = false
  }

  // How long "Copied" stays on the row.
  Timer {
    id: copiedTimer
    interval: 2000
    repeat: false
    onTriggered: root.copied = false
  }

  // One label/value row. `value` empty means a plain action row.
  component PopupRow: Item {
    id: row

    property string label: ""
    property string value: ""
    signal activated()

    width: parent ? parent.width : 0
    implicitHeight: Style.spacing.popupRowHeight

    Rectangle {
      anchors.fill: parent
      color: Qt.rgba(root.popupText.r, root.popupText.g, root.popupText.b,
        hover.containsMouse ? 0.08 : 0)
    }

    Text {
      anchors.left: parent.left
      anchors.verticalCenter: parent.verticalCenter
      text: row.label
      textFormat: Text.PlainText
      color: row.value === "" ? root.popupText : root.popupDim
      font.family: root.family
      font.pixelSize: Style.font.body
    }

    Text {
      anchors.right: parent.right
      anchors.verticalCenter: parent.verticalCenter
      visible: row.value !== ""
      text: row.value + "  >"
      textFormat: Text.PlainText
      color: root.popupDim
      font.family: root.family
      font.pixelSize: Style.font.body
      elide: Text.ElideRight
      width: Math.max(0, parent.width - 120)
      horizontalAlignment: Text.AlignRight
    }

    MouseArea {
      id: hover
      anchors.fill: parent
      hoverEnabled: true
      cursorShape: Qt.PointingHandCursor
      onClicked: row.activated()
    }
  }
}
