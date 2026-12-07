import QtQuick
import Quickshell
import Quickshell.Io

// Live HoldMic state, read from the app's ctl socket.
//
// The app pushes one JSON line per change, so this keeps a long-running
// `holdmic ctl watch` process and never polls. `--client omarchy` also tells
// the app to hide its own tray icon while this widget is connected. The shell
// creates one service instance per plugin at startup and shares it with the
// lazily loaded bar widget through `bar.shell.serviceFor(...)`, so exactly one
// watcher runs no matter how many bars or screens exist.
Item {
  id: service
  visible: false
  width: 0
  height: 0

  property bool pttOn: true
  property bool live: false
  // "live" | "muted" | "off"
  property string micState: "muted"
  property var binds: []
  property int releaseDelay: 150
  property bool soundCues: true
  property bool connected: false
  // False once the holdmic binary cannot be started at all, as opposed to
  // being installed but with the app not running.
  property bool installed: true
  // Whether the current attempt reached the running state. A process that
  // fails to start never sets it, which is how a missing binary is told apart.
  property bool attemptStarted: false
  // Meter frame from the app: 0..1 across -54..-6 dBFS.
  property real level: 0
  // Another bar instance took over the watch; stay quiet until the shell
  // reloads the plugin.
  property bool superseded: false
  // Restart backoff for the watcher.
  property real startedAt: 0
  property int quickExits: 0
  // Set when the user asked the widget to install the app: retry every few
  // seconds for ten minutes so the widget goes live on its own once the
  // installer has started the systemd user unit, then fall back to the backoff.
  property bool installing: false
  property real installRequestedAt: 0
  readonly property int installFastInterval: 3000
  readonly property int installWindow: 600000

  function requestInstall() {
    installing = true
    installRequestedAt = Date.now()
    quickExits = 0
    if (superseded || watcher.running) return
    restartTimer.stop()
    watcher.running = true
  }

  function installingFast() {
    return installing && Date.now() - installRequestedAt < installWindow
  }

  function ingest(line) {
    const text = String(line || "").trim()
    if (text === "" || text.charAt(0) !== "{") return
    let next
    try { next = JSON.parse(text) } catch (e) { return }
    if (!next || typeof next !== "object") return

    // Meter frames arrive between status lines.
    if (next.level !== undefined) {
      level = Number(next.level) || 0
      return
    }

    // The app keeps one watcher per client id and tells the older ones to go.
    if (next.bye !== undefined) {
      superseded = true
      connected = false
      watcher.running = false
      return
    }

    connected = true
    quickExits = 0
    installing = false
    pttOn = next.enabled !== false
    live = next.live === true
    micState = !pttOn ? "off" : live ? "live" : "muted"
    binds = Array.isArray(next.binds) ? next.binds : []
    releaseDelay = Number(next.release_delay_ms || 0)
    soundCues = next.sound_cues !== false
  }

  // Gentle retry so the widget picks the app up after it is installed or
  // restarted, without a shell restart. A process that never started counts
  // as a quick exit and grows the interval.
  function scheduleRestart(ran) {
    if (superseded || restartTimer.running) return
    quickExits = (!ran || Date.now() - startedAt < 1000) ? quickExits + 1 : 0
    if (installingFast()) {
      restartTimer.interval = installFastInterval
    } else {
      restartTimer.interval = Math.min(
        15000,
        1000 * Math.pow(2, Math.max(0, quickExits - 1))
      )
    }
    restartTimer.start()
  }

  function call(args) {
    Quickshell.execDetached(["holdmic", "ctl"].concat(args))
  }

  function toggle() { call(["toggle"]) }
  function show(section) {
    if (section) call(["show", "--section", String(section)])
    else call(["show"])
  }
  function quit() { call(["quit"]) }

  Process {
    id: watcher
    command: ["holdmic", "ctl", "watch", "--client", "omarchy"]
    running: true

    stdout: SplitParser {
      onRead: function(line) { service.ingest(line) }
    }

    onRunningChanged: {
      if (watcher.running) {
        service.attemptStarted = true
        service.installed = true
        service.startedAt = Date.now()
        return
      }
      service.connected = false
      const ran = service.attemptStarted
      if (!ran) service.installed = false
      service.attemptStarted = false
      service.scheduleRestart(ran)
    }

    // HoldMic restarting closes the socket, which ends the watcher. A normal
    // exit means the binary ran, so it is installed even if the app is down.
    // Exit code 3 means another watcher took over: stay stopped.
    onExited: function(exitCode) {
      if (exitCode === 127) service.installed = false
      else if (service.attemptStarted) service.installed = true
      if (exitCode === 3) service.superseded = true
      if (service.superseded) service.connected = false
    }
  }

  Timer {
    id: restartTimer
    interval: 1000
    repeat: false
    onTriggered: watcher.running = true
  }
}
