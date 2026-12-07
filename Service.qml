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
//
// The app may not be installed at all, and omarchy-shell's PATH does not
// always include ~/.local/bin. A cheap one-shot probe looks for the binary
// (command -v first, then ~/.local/bin) and only then is the watcher started,
// so a missing app no longer fills the journal with failed starts.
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
  // False once the app cannot be found, as opposed to being installed but
  // with the app not running.
  property bool installed: true
  // Absolute path the probe found. Empty until the app is there.
  property string binaryPath: ""
  // Path the last probe saw, collected from its stdout.
  property string probePath: ""
  // Whether the current watcher attempt reached the running state. A process
  // that fails to start never sets it, which is how a vanished binary is told
  // apart from an app that quit.
  property bool attemptStarted: false
  // Meter frame from the app: 0..1 across -54..-6 dBFS.
  property real level: 0
  // Another bar instance took over the watch; stay quiet until the shell
  // reloads the plugin.
  property bool superseded: false
  // Restart backoff for the watcher.
  property real startedAt: 0
  property int quickExits: 0
  // Set when the user asked the widget to install the app: look for the binary
  // every two seconds for ten minutes, so the widget goes live on its own once
  // the installer has started the systemd user unit. Outside that window the
  // probe runs every ten seconds.
  property bool installing: false
  property real installRequestedAt: 0
  readonly property int installPollInterval: 2000
  readonly property int idlePollInterval: 10000
  readonly property int installWindow: 600000

  function requestInstall() {
    installing = true
    installRequestedAt = Date.now()
    quickExits = 0
    if (superseded) return
    if (watcher.running) return
    restartTimer.stop()
    if (binaryPath !== "") {
      startWatch()
      return
    }
    startProbing()
  }

  function installingFast() {
    return installing && Date.now() - installRequestedAt < installWindow
  }

  // One short-lived check: command -v first, the per-user install directory
  // second, since omarchy-shell's PATH is not the login shell's.
  function startProbing() {
    if (superseded || probe.running) return
    probePath = ""
    probe.running = true
  }

  function probeInterval() {
    return installingFast() ? installPollInterval : idlePollInterval
  }

  function startWatch() {
    if (superseded || watcher.running || binaryPath === "") return
    attemptStarted = false
    startedAt = Date.now()
    watcher.running = true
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

  // The watcher exited on its own. If the app is still installed, retry with a
  // gentle backoff so a restart is picked up without a shell restart.
  function scheduleRestart(ran) {
    if (superseded || restartTimer.running) return
    quickExits = (!ran || Date.now() - startedAt < 1000) ? quickExits + 1 : 0
    restartTimer.interval = Math.min(
      15000,
      1000 * Math.pow(2, Math.max(0, quickExits - 1))
    )
    restartTimer.start()
  }

  // The binary may be gone: probe again on the current cadence instead of
  // retrying a command that cannot start.
  function binaryGone() {
    connected = false
    binaryPath = ""
    installed = false
    startProbing()
  }

  function call(args) {
    const bin = binaryPath !== "" ? binaryPath : "holdmic"
    Quickshell.execDetached([bin, "ctl"].concat(args))
  }

  function toggle() { call(["toggle"]) }
  function show(section) {
    if (section) call(["show", "--section", String(section)])
    else call(["show"])
  }
  function quit() { call(["quit"]) }

  Component.onCompleted: service.startProbing()

  Process {
    id: probe
    command: ["sh", "-c",
      "command -v holdmic 2>/dev/null || { test -x \"$HOME/.local/bin/holdmic\" && printf '%s\\n' \"$HOME/.local/bin/holdmic\"; }"]
    running: false

    stdout: SplitParser {
      onRead: function(line) {
        const text = String(line || "").trim()
        if (text !== "") service.probePath = text
      }
    }

    onExited: {
      const found = service.probePath
      if (found !== "") {
        service.binaryPath = found
        service.installed = true
        service.startWatch()
        return
      }
      service.binaryPath = ""
      service.installed = false
      service.connected = false
      probeTimer.interval = service.probeInterval()
      probeTimer.restart()
    }
  }

  Process {
    id: watcher
    command: [service.binaryPath, "ctl", "watch", "--client", "omarchy"]
    running: false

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
      service.attemptStarted = false
      if (!ran) {
        service.binaryGone()
        return
      }
      service.scheduleRestart(ran)
    }

    // HoldMic restarting closes the socket, which ends the watcher. A normal
    // exit means the binary ran, so it is installed even if the app is down.
    // Exit code 3 means another watcher took over: stay stopped. A binary that
    // is gone never reaches the running state, so onRunningChanged handles it.
    onExited: function(exitCode) {
      if (service.attemptStarted) service.installed = true
      if (exitCode === 3) service.superseded = true
      if (service.superseded) service.connected = false
    }
  }

  // Slow, cheap look for the app while it is missing.
  Timer {
    id: probeTimer
    interval: 10000
    repeat: false
    onTriggered: service.startProbing()
  }

  Timer {
    id: restartTimer
    interval: 1000
    repeat: false
    onTriggered: service.startWatch()
  }
}
