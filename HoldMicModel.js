// Pure helpers behind HoldMic's Service and BarWidget: settings, the Hyprland
// Lua the service registers its binds with, the pactl listing it reads mute
// state from, and the wpctl command that changes it.
//
// Everything here is plain ES5 so the same file runs in QML and in Node, which
// is what tests/mute-model.sh exercises.

var PLUGIN_ID = "uk.stov.holdmic"

// The bind the service registers. It names the plugin's IPC target directly:
// `omarchy-shell shell call ...` only reaches panel/overlay/menu loaders
// (ShellRoot.callIfLoaded), so it cannot reach a service. The direct target
// form is answered by IpcRegistry on the shell's socket, which is also the
// cheaper path (one socat round trip, no `qs ipc` client).
var IPC_BASE = "omarchy-shell " + PLUGIN_ID

var MUTE_TARGETS = ["allInputs", "defaultInput"]

var MODES = ["pushToTalk", "toggle"]

// The manifest's barWidget.defaults mirror this object; the tests compare them.
var DEFAULTS = {
  key: "mouse:276",
  modifiers: "",
  mode: "pushToTalk",
  muteTarget: "allInputs",
  consumeKey: true,
  releaseDelayMs: 0,
  soundOn: "none",
  soundOff: "none",
  soundVolume: 60
}

var RELEASE_DELAY_MAX = 2000

// The sound choices, in card order. "none" is silence and the default: an
// existing user hears nothing until they pick something.
var SOUND_OPTIONS = [
  { value: "none", label: "None" },
  { value: "click", label: "Click" },
  { value: "blip", label: "Blip" },
  { value: "chime", label: "Chime" },
  { value: "pop", label: "Pop" },
  { value: "beep", label: "Beep" }
]

var SOUND_IDS = ["none", "click", "blip", "chime", "pop", "beep"]

var SOUND_VOLUME_MAX = 100

var MODIFIER_NAMES = {
  SUPER: 1, SUPER_L: 1, SUPER_R: 1,
  ALT: 1, ALT_L: 1, ALT_R: 1,
  CTRL: 1, CTRL_L: 1, CTRL_R: 1, CONTROL: 1,
  SHIFT: 1, SHIFT_L: 1, SHIFT_R: 1,
  MOD1: 1, MOD2: 1, MOD3: 1, MOD4: 1, MOD5: 1,
  LOGO: 1, META: 1
}

var MODIFIER_LABELS = {
  SUPER: "Super", SUPER_L: "Super", SUPER_R: "Super",
  ALT: "Alt", ALT_L: "Alt", ALT_R: "Alt",
  CTRL: "Ctrl", CTRL_L: "Ctrl", CTRL_R: "Ctrl", CONTROL: "Ctrl",
  SHIFT: "Shift", SHIFT_L: "Shift", SHIFT_R: "Shift",
  MOD1: "Alt", MOD4: "Super"
}

var MOUSE_LABELS = {
  272: "Mouse 1",
  273: "Mouse 2",
  274: "Mouse 3",
  275: "Mouse 4",
  276: "Mouse 5"
}

function isModifier(token) {
  return !!MODIFIER_NAMES[String(token || "").toUpperCase()]
}

function boolValue(value, fallback) {
  if (value === true || value === "true") return true
  if (value === false || value === "false") return false
  return fallback
}

function stringValue(value, fallback) {
  if (value === undefined || value === null) return fallback
  var text = String(value)
  return text
}

// "+"-joined chord tokens. A modifier is uppercased, a key keeps its case
// (XF86AudioMicMute, ISO_Level3_Shift), and anything that is not a plausible
// key name is dropped rather than pasted into Lua.
function chordTokens(modifiersText, keyText) {
  var raw = String(modifiersText || "") + "+" + String(keyText || "")
  var parts = raw.split("+")
  var out = []
  for (var i = 0; i < parts.length; i++) {
    var token = String(parts[i] || "").replace(/[^A-Za-z0-9_:]/g, "")
    if (token === "") continue
    if (isModifier(token)) token = token.toUpperCase()
    if (out.indexOf(token) === -1) out.push(token)
  }
  return out
}

// "" when there is no key, only modifiers, or nothing plausible at all.
function chord(modifiersText, keyText) {
  var tokens = chordTokens(modifiersText, keyText)
  var hasKey = false
  for (var i = 0; i < tokens.length; i++)
    if (!isModifier(tokens[i])) hasKey = true
  return hasKey ? tokens.join(" + ") : ""
}

// NB-6/L-B: a toggle key from a build before push-to-talk-only. The old card
// stored the whole chord in toggleKey (normalise also used chord("", toggleKey)),
// so the shared modifiers must not be applied again.
function legacyToggleChord(entry) {
  if (!entry || typeof entry !== "object") return ""
  var key = entry.toggleKey
  if (typeof key !== "string" || key.replace(/\s+/g, "") === "") return ""
  return chord("", key)
}

function delayValue(value, fallback) {
  var number = Number(value)
  if (!isFinite(number)) return fallback
  number = Math.round(number)
  if (number < 0) return 0
  if (number > RELEASE_DELAY_MAX) return RELEASE_DELAY_MAX
  return number
}

function soundIdValue(value, fallback) {
  var id = String(value === undefined || value === null ? "" : value)
  return SOUND_IDS.indexOf(id) === -1 ? fallback : id
}

function soundVolumeValue(value, fallback) {
  var number = Number(value)
  if (value === undefined || value === null || value === "" || !isFinite(number))
    return fallback
  number = Math.round(number)
  if (number < 0) return 0
  if (number > SOUND_VOLUME_MAX) return SOUND_VOLUME_MAX
  return number
}

// pw-play takes a linear 0..1 volume.
function soundVolumeFraction(value) {
  var volume = soundVolumeValue(value, DEFAULTS.soundVolume)
  return (volume / 100).toFixed(2)
}

function normalize(settings) {
  var source = settings && typeof settings === "object" ? settings : {}
  var key = stringValue(source.key, DEFAULTS.key)
  var modifiers = stringValue(source.modifiers, DEFAULTS.modifiers)
  var mode = stringValue(source.mode, DEFAULTS.mode)
  // pushToMute and anything else an older card saved mean push to talk now.
  if (MODES.indexOf(mode) === -1) mode = DEFAULTS.mode
  var muteTarget = stringValue(source.muteTarget, DEFAULTS.muteTarget)
  if (MUTE_TARGETS.indexOf(muteTarget) === -1) muteTarget = DEFAULTS.muteTarget
  var mainChord = chord(modifiers, key)
  return {
    key: key,
    modifiers: modifiers,
    mode: mode,
    muteTarget: muteTarget,
    consumeKey: boolValue(source.consumeKey, DEFAULTS.consumeKey),
    releaseDelayMs: delayValue(source.releaseDelayMs, DEFAULTS.releaseDelayMs),
    soundOn: soundIdValue(source.soundOn, DEFAULTS.soundOn),
    soundOff: soundIdValue(source.soundOff, DEFAULTS.soundOff),
    soundVolume: soundVolumeValue(source.soundVolume, DEFAULTS.soundVolume),
    chord: mainChord,
    hasKey: mainChord !== ""
  }
}

// What the widget writes back through updateEntryInline: every setting, so the
// entry says what it means even when the manifest defaults supplied the rest.
function merged(settings) {
  var norm = normalize(settings)
  return {
    key: norm.key,
    modifiers: norm.modifiers,
    mode: norm.mode,
    muteTarget: norm.muteTarget,
    consumeKey: norm.consumeKey,
    releaseDelayMs: norm.releaseDelayMs,
    soundOn: norm.soundOn,
    soundOff: norm.soundOff,
    soundVolume: norm.soundVolume
  }
}

// The sound fields on their own. They are not an intent change: picking a
// sound must never mute the microphone, so they are kept out of settingsKey
// and compared with this instead.
function soundKey(settings) {
  var norm = normalize(settings)
  return JSON.stringify({
    on: norm.soundOn,
    off: norm.soundOff,
    volume: norm.soundVolume
  })
}

// The fields whose change is a real intent change. shell.barConfig is
// re-emitted often with equivalent contents; this key is stable across those.
function settingsKey(settings) {
  var norm = normalize(settings)
  return JSON.stringify({
    chord: norm.chord,
    mode: norm.mode,
    muteTarget: norm.muteTarget,
    consumeKey: norm.consumeKey,
    releaseDelayMs: norm.releaseDelayMs
  })
}

// ---- sounds ---------------------------------------------------------------
//
// A sound belongs to a user-driven transition, once that transition is
// confirmed: a push-to-talk press that really opened the microphone, the mute
// its release really caused, or a toggle press. Nothing else plays: not the
// startup mute, not idle enforcement, not a hotplug follow-up, not a settings
// change that mutes, not a retry of a transition that already sounded.

var SOUND_TRIGGERS = ["press", "release", "toggle"]

// Which sound id, if any, a confirmed transition should play. "" means no
// sound at all. opts:
//   trigger  "press" | "release" | "toggle" | anything else for silence
//   kind     "on" for a confirmed open, "off" for a confirmed mute
//   current  the transition still belongs to the live intent
//   token    identifies this one transition; lastToken the one already played
//   soundOn, soundOff, volume  the settings at confirmation time
function transitionSound(opts) {
  if (!opts || typeof opts !== "object") return ""
  if (opts.current !== true) return ""
  if (SOUND_TRIGGERS.indexOf(String(opts.trigger || "")) === -1) return ""
  var token = String(opts.token || "")
  if (token !== "" && token === String(opts.lastToken || "")) return ""
  if (soundVolumeValue(opts.volume, DEFAULTS.soundVolume) === 0) return ""
  var pick = opts.kind === "on" ? opts.soundOn : opts.soundOff
  var id = soundIdValue(pick, "none")
  return id === "none" ? "" : id
}

// The file a sound id plays: sounds/<id>-on.wav or -off.wav, relative to the
// plugin directory. "" when there is no sound.
function soundFile(id, kind) {
  var sound = soundIdValue(id, "none")
  if (sound === "none") return ""
  return "sounds/" + sound + (kind === "off" ? "-off" : "-on") + ".wav"
}

// A file: URL from Qt.resolvedUrl back to the local path pw-play needs.
function fileUrlToPath(url) {
  var text = String(url === undefined || url === null ? "" : url)
  if (text.indexOf("file://") === 0) text = text.slice(7)
  return text
}

// The open sound belongs to a microphone that is open now: a press released
// before its open was confirmed (a quick tap) must not play it.
function openSoundWanted(mode, toggleOn, held) {
  if (mode === "toggle") return toggleOn === true
  return held === true
}

// The off sound belongs to a microphone that is muted now. A re-press that
// overtook the release mute cancels it.
function muteSoundWanted(mode, toggleOn, held) {
  if (mode === "toggle") return toggleOn !== true
  return held !== true
}

// A stale action may still run when it only restores the idle state: muted
// while push-to-talk is not held and no release delay is pending, or while
// toggle is off. This keeps a safe-state mute from being lost to a later,
// unrelated bump.
function safeMuteAction(mode, toggleOn, held, releasePending, kind, muted) {
  if (kind === "toggle") return false
  if (mode === "toggle") {
    if (toggleOn === true) return false
  } else if (held || releasePending) {
    return false
  }
  if (kind === "mute" || kind === "enforce") return true
  if (kind === "ids" && muted === true) return true
  return false
}

// Whether a deferred action still belongs to the current intent. The
// generation is bumped on every press, release, settings change and
// teardown, so an async follow-up can tell it has been superseded.
function intentValid(generation, currentGeneration, destroyed) {
  if (destroyed) return false
  return Number(generation) === Number(currentGeneration)
}

// Whether a mute may run now. Push-to-talk must not be muted while its key
// is held, and no mute may run while a release delay is pending: the delay
// owns the mute and runs it when it expires. Toggle is muted while off.
function muteAllowed(mode, toggleOn, held, releasePending) {
  if (mode === "toggle") return toggleOn !== true
  return !held && !releasePending
}

// An unmute is only ever valid while the microphone is meant to be open: the
// push-to-talk key is held, or toggle is on. A release, a settings change, a
// mode switch or a capture must be able to invalidate it.
function unmuteAllowed(mode, toggleOn, held) {
  if (mode === "toggle") return toggleOn === true
  return held === true
}

// A failed setter retry: an unmute may only reopen while the microphone is
// still meant to be open, independent of the generation check. A mute retry
// still runs when the idle mute path is allowed.
function retryAllowed(mode, toggleOn, held, releasePending, muted) {
  if (muted === false) return unmuteAllowed(mode, toggleOn, held)
  return muteAllowed(mode, toggleOn, held, releasePending)
}

// The idle state is strict: push-to-talk is muted whenever the key is not held
// and no release delay is pending, and toggle is muted while it is off. While
// toggle is on the inputs are live and are not fought, so neither an outside
// mute nor an unmute needs an action.
function idleMuteNeeded(mode, toggleOn, held, releasePending, targetMuted) {
  if (mode === "toggle") return toggleOn !== true && targetMuted !== true
  return !held && !releasePending && !targetMuted
}

// A toggle press flips the state. It is the only thing that does.
function toggleNext(toggleOn) {
  return toggleOn !== true
}

// Whether a queued toggle action still belongs to the current intent and the
// current toggle state. Both are checked at execution time: a later press or
// a settings change bumps the generation, and a mode switch leaves toggle off.
function toggleActionValid(mode, toggleOn, wantedOn, generation, currentGeneration, destroyed) {
  if (destroyed === true) return false
  if (mode !== "toggle") return false
  if (Number(generation) !== Number(currentGeneration)) return false
  return (toggleOn === true) === (wantedOn === true)
}

// A push-to-talk release mutes after the delay; a toggle release does nothing.
function releaseMutes(mode) {
  return mode !== "toggle"
}

// A hotplugged input follows the current state: opened while toggle is on.
function toggleOpenNeeded(mode, toggleOn) {
  return mode === "toggle" && toggleOn === true
}

function modeLabel(mode) {
  return mode === "toggle" ? "Toggle" : "Push to talk"
}

// The card's state word. HELD covers the release delay and the release mute in
// flight, because the microphone is still open then; MUTED only after the mute
// is confirmed. Toggle mode only ever says LIVE or MUTED.
function displayState(mode, held, releasing, muted) {
  if (mode === "toggle") return muted === true ? "MUTED" : "LIVE"
  if (held === true || releasing === true) return "HELD"
  return muted === true ? "MUTED" : "LIVE"
}

// Whether the microphone is open now, for the icon and the pill.
function openState(held, releasing, muted) {
  return held === true || releasing === true || muted !== true
}

// L1: a release that reaches the shell before its press. If the down follows
// within 500 ms the tap is already over, so it must not open the mic.
function finishedTap(upAt, now) {
  var up = Number(upAt), t = Number(now)
  if (!isFinite(up) || !isFinite(t) || up <= 0 || t < up) return false
  return t - up < 500
}

// A source that keeps being unmuted from outside is re-muted with growing
// backoff: none for the first attempts, then 2 s doubling to 30 s. The widget
// keeps showing live, so it never lies about the state.
function remuteBackoffMs(count) {
  var value = Number(count)
  if (!isFinite(value) || value < 5) return 0
  var step = Math.min(4, Math.floor(value) - 5)
  return Math.min(30000, 2000 * Math.pow(2, step))
}

function remuteShouldWarn(count) {
  var value = Number(count)
  return isFinite(value) && value === 5
}

function tokenLabel(token) {
  var text = String(token || "")
  var upper = text.toUpperCase()
  if (MODIFIER_LABELS[upper]) return MODIFIER_LABELS[upper]
  var mouse = /^mouse:(\d+)$/i.exec(text)
  if (mouse) {
    var code = parseInt(mouse[1], 10)
    return MOUSE_LABELS[code] || ("Mouse button " + code)
  }
  var keyCode = /^code:(\d+)$/i.exec(text)
  if (keyCode) return "Key " + keyCode[1]
  if (/^F[0-9]+$/.test(upper)) return upper
  if (upper.length <= 2) return upper
  return text.charAt(0).toUpperCase() + text.slice(1)
}

function keyLabel(chordText) {
  var tokens = String(chordText || "").split("+")
  var out = []
  for (var i = 0; i < tokens.length; i++) {
    var token = tokens[i].replace(/^\s+|\s+$/g, "")
    if (token !== "") out.push(tokenLabel(token))
  }
  return out.join(" + ")
}

function targetLabel(target) {
  return target === "defaultInput" ? "Default input" : "All inputs"
}

// pactl list sources: one block per source, "Source #<index>" then indented
// fields. A monitor source has a "Monitor of Sink:" other than n/a, or a name
// ending in .monitor; it is skipped here.
function parsePactlSources(text) {
  var out = []
  var lines = String(text || "").split(/\r?\n/)
  var current = null
  for (var i = 0; i < lines.length; i++) {
    var line = lines[i]
    var head = /^Source #([0-9]+)\s*$/.exec(line)
    if (head) {
      if (current) out.push(current)
      current = { index: parseInt(head[1], 10), name: "", muted: false, monitor: false }
      continue
    }
    if (!current) continue
    var name = /^\s*Name:\s*(\S.*?)\s*$/.exec(line)
    if (name) { current.name = name[1]; continue }
    var mute = /^\s*Mute:\s*(yes|no)\s*$/i.exec(line)
    if (mute) { current.muted = mute[1].toLowerCase() === "yes"; continue }
    var monitor = /^\s*Monitor of Sink:\s*(\S.*?)\s*$/i.exec(line)
    if (monitor) { current.monitor = monitor[1].toLowerCase() !== "n/a"; continue }
  }
  if (current) out.push(current)
  for (var j = 0; j < out.length; j++)
    if (/\.monitor$/i.test(out[j].name)) out[j].monitor = true
  return out
}

function isMonitorSourceName(name) {
  var value = String(name || "")
  return /\.monitor$/i.test(value) || /^Monitor of /i.test(value)
}

// A node Quickshell can meter: a typed, non-stream, non-sink input. A virtual
// source is untyped (no PwNode.audio) and cannot be metered; its physical feed
// can, so the line still moves when something is said into the mic. Monitor
// sources are the sinks' own output, not a microphone.
function isMeterableNode(node) {
  if (!node) return false
  if (node.isStream || node.isSink) return false
  if (!node.audio) return false
  var name = String(node.name || "")
  if (name === "") return false
  return !isMonitorSourceName(name)
}

// ---- shortcut capture -----------------------------------------------------
//
// Qt key codes, as delivered by Keys.onPressed, to the keysym names Hyprland
// binds. Only what can be written down reliably is accepted; anything else is
// rejected rather than saved as a guess.

var KEY_NAMES = {
  0x01000000: "ESCAPE",
  0x01000001: "TAB",
  0x01000003: "BACKSPACE",
  0x01000004: "RETURN",
  0x01000005: "RETURN",
  0x01000006: "INSERT",
  0x01000007: "DELETE",
  0x01000010: "HOME",
  0x01000011: "END",
  0x01000012: "LEFT",
  0x01000013: "UP",
  0x01000014: "RIGHT",
  0x01000015: "DOWN",
  0x01000016: "PAGE_UP",
  0x01000017: "PAGE_DOWN",
  0x20: "SPACE",
  0x27: "APOSTROPHE",
  0x2c: "COMMA",
  0x2d: "MINUS",
  0x2e: "PERIOD",
  0x2f: "SLASH",
  0x3b: "SEMICOLON",
  0x3d: "EQUAL",
  0x5b: "BRACKETLEFT",
  0x5c: "BACKSLASH",
  0x5d: "BRACKETRIGHT",
  0x60: "GRAVE"
}

// A modifier alone is not a shortcut. Lock keys are treated the same way.
var MODIFIER_KEYS = {
  0x01000020: 1, // Shift
  0x01000021: 1, // Control
  0x01000022: 1, // Meta
  0x01000023: 1, // Alt
  0x01000024: 1, // CapsLock
  0x01000025: 1, // NumLock
  0x01000026: 1, // ScrollLock
  0x01000053: 1, // Super_L
  0x01000054: 1, // Super_R
  0x01000056: 1, // Hyper_L
  0x01000057: 1, // Hyper_R
  0x01001103: 1, // AltGr
  0x01001120: 1  // Multi_key
}

// Shifted symbols Qt reports instead of the key that was pressed: Shift+1 is
// Key_Exclam, not Key_1. Map back to the base key so the chord is writable.
var SHIFTED_KEYS = {
  0x21: "1", 0x40: "2", 0x23: "3", 0x24: "4", 0x25: "5",
  0x5e: "6", 0x26: "7", 0x2a: "8", 0x28: "9", 0x29: "0",
  0x5f: "MINUS", 0x2b: "EQUAL", 0x3a: "SEMICOLON", 0x22: "APOSTROPHE",
  0x3c: "COMMA", 0x3e: "PERIOD", 0x3f: "SLASH", 0x7b: "BRACKETLEFT",
  0x7d: "BRACKETRIGHT", 0x7c: "BACKSLASH", 0x7e: "GRAVE"
}

function isModifierKey(qtKey) {
  return !!MODIFIER_KEYS[Number(qtKey)]
}

function keyName(qtKey) {
  var code = Number(qtKey)
  if (!isFinite(code)) return ""
  if (code >= 0x41 && code <= 0x5a) return String.fromCharCode(code)
  if (code >= 0x30 && code <= 0x39) return String.fromCharCode(code)
  if (code >= 0x01000030 && code <= 0x01000052)
    return "F" + String(code - 0x01000030 + 1)
  return KEY_NAMES[code] || ""
}

// { key, modifiers, chord } or null when the press cannot be a shortcut.
// Modifiers are in one canonical order so two captures of the same chord
// compare and display the same.
function captureChord(qtKey, shift, ctrl, alt, meta) {
  if (isModifierKey(qtKey)) return null
  var code = Number(qtKey)
  var name = SHIFTED_KEYS[code] || keyName(qtKey)
  if (name === "") return null
  if (SHIFTED_KEYS[code]) shift = true
  var mods = []
  if (meta) mods.push("SUPER")
  if (ctrl) mods.push("CTRL")
  if (alt) mods.push("ALT")
  if (shift) mods.push("SHIFT")
  return { key: name, modifiers: mods.join(" + "), chord: mods.concat([name]).join(" + ") }
}

// ---- conflicts ------------------------------------------------------------

function modmaskNames(mask) {
  var value = Number(mask) || 0
  var out = []
  if (value & 64) out.push("SUPER")
  if (value & 4) out.push("CTRL")
  if (value & 8) out.push("ALT")
  if (value & 1) out.push("SHIFT")
  return out
}

// Order- and case-insensitive: "SUPER + B" and "b + super" are one chord.
function normalizeChord(text) {
  var tokens = String(text || "").split("+")
  var out = []
  for (var i = 0; i < tokens.length; i++) {
    var token = tokens[i].replace(/^\s+|\s+$/g, "")
    if (token === "") continue
    var upper = token.toUpperCase()
    if (MODIFIER_NAMES[upper]) out.push(upper)
    else out.push(token.toLowerCase())
  }
  out.sort()
  return out.join("+")
}

// hyprctl -j binds: an existing bind on the captured chord, ignoring HoldMic's
// own binds and binds in another submap. Returns { key, label } or null.
function bindConflict(bindsText, chordText) {
  var list = null
  try {
    list = JSON.parse(String(bindsText || ""))
  } catch (e) {
    return null
  }
  if (!Array.isArray(list)) return null
  var target = normalizeChord(chordText)
  for (var i = 0; i < list.length; i++) {
    var bind = list[i]
    if (!bind || typeof bind !== "object") continue
    var description = String(bind.description || "")
    var arg = String(bind.arg || "")
    if (description.indexOf("HoldMic") === 0 || arg.indexOf(PLUGIN_ID) !== -1) continue
    var submap = String(bind.submap || "")
    if (submap !== "" && submap !== "global") continue
    var key = String(bind.key || "")
    if (bind.mouse === true && /^[0-9]+$/.test(key)) key = "mouse:" + key
    if (key === "") continue
    var existing = modmaskNames(bind.modmask).concat([key]).join(" + ")
    if (normalizeChord(existing) !== target) continue
    var label = description.replace(/^\s+|\s+$/g, "")
    if (label === "") {
      var dispatcher = String(bind.dispatcher || "").replace(/^\s+|\s+$/g, "")
      label = (dispatcher + (arg ? " " + arg : "")).replace(/^\s+|\s+$/g, "")
    }
    return { key: key, label: label || "another shortcut" }
  }
  return null
}

// L-B: whether hyprctl -j binds shows a bind on this chord that HoldMic left
// behind. A user bind on the same chord must not be removed by the legacy
// toggle-key cleanup.
function bindHasHoldMic(text, chordText) {
  var list = null
  try {
    list = JSON.parse(String(text || ""))
  } catch (e) {
    return false
  }
  if (!Array.isArray(list)) return false
  var target = normalizeChord(chordText)
  if (target === "") return false
  for (var i = 0; i < list.length; i++) {
    var bind = list[i]
    if (!bind || typeof bind !== "object") continue
    var key = String(bind.key || "")
    if (bind.mouse === true && /^[0-9]+$/.test(key)) key = "mouse:" + key
    if (key === "") continue
    var existing = modmaskNames(bind.modmask).concat([key]).join(" + ")
    if (normalizeChord(existing) !== target) continue
    var description = String(bind.description || "")
    var arg = String(bind.arg || "")
    if (description.indexOf("HoldMic") === 0 || arg.indexOf(PLUGIN_ID) !== -1) return true
  }
  return false
}

// ---- idle target state ----------------------------------------------------
//
// The icon and idle enforcement work on the chosen target set, not only the
// default input: with allInputs, one live physical mic behind a muted virtual
// default is still a live microphone.
//
// A row is { id, name, muted, monitor }. defaultInput is the row for the
// default source; its `muted` overrides the matching row, which is how an
// unknown state is passed in as live.

function targetRows(inputs, target, defaultInput) {
  var list = Array.isArray(inputs) ? inputs : []
  var def = defaultInput || null
  var chosen = []
  var seen = []

  function isDefault(row) {
    if (!def || !row) return false
    if (def.id !== undefined && def.id !== null && row.id !== undefined && row.id !== null)
      return Number(row.id) === Number(def.id)
    return !!def.name && String(row.name || "") === String(def.name)
  }

  function add(row) {
    var key = (row.id !== undefined && row.id !== null) ? "id:" + row.id : "name:" + String(row.name || "")
    if (seen.indexOf(key) !== -1) return
    seen.push(key)
    chosen.push(row)
  }

  for (var i = 0; i < list.length; i++) {
    var row = list[i]
    if (!row || row.monitor) continue
    if (target === "defaultInput") {
      if (isDefault(row)) add({ id: row.id, name: row.name, muted: def ? def.muted === true : row.muted === true })
    } else if (isDefault(row) && def) {
      add({ id: row.id, name: row.name, muted: def.muted === true })
    } else {
      add(row)
    }
  }

  if (def) {
    var hasDefault = false
    for (var j = 0; j < chosen.length; j++)
      if (isDefault(chosen[j])) hasDefault = true
    if (!hasDefault && (target === "defaultInput"
        || (def.id !== undefined && def.id !== null) || def.name))
      add({ id: def.id, name: def.name, muted: def.muted === true })
  }
  return chosen
}

// The ids in the target set that are live right now.
function inputsToMute(inputs, target, defaultInput) {
  var rows = targetRows(inputs, target, defaultInput)
  var ids = []
  for (var i = 0; i < rows.length; i++) {
    var row = rows[i]
    if (row.muted) continue
    if (row.id === undefined || row.id === null) continue
    ids.push(row.id)
  }
  return ids
}

// True only when every input in the target set is muted (or there is none).
function targetMuted(inputs, target, defaultInput) {
  var rows = targetRows(inputs, target, defaultInput)
  for (var i = 0; i < rows.length; i++)
    if (!rows[i].muted) return false
  return true
}

// L2: the live target ids as a stable string. A key change fires even while
// the overall target stays live, which the targetMuted boolean cannot.
function liveIdsKey(rows) {
  var list = Array.isArray(rows) ? rows : []
  var ids = []
  for (var i = 0; i < list.length; i++) {
    var row = list[i]
    if (!row || row.muted === true || row.id === undefined || row.id === null) continue
    var id = Number(row.id)
    if (!isFinite(id)) continue
    var text = String(id)
    if (ids.indexOf(text) === -1) ids.push(text)
  }
  ids.sort()
  return ids.join(",")
}

// NB-4: a backoff hold is per input name. An id whose hold has not expired is
// skipped, so a hotplugged mic is muted while another one is fighting.
function mutableByHold(ids, names, holds, now) {
  var list = Array.isArray(ids) ? ids : []
  var t = Number(now)
  if (!isFinite(t)) t = 0
  var out = []
  for (var i = 0; i < list.length; i++) {
    var id = list[i]
    var name = names && names[id] !== undefined ? String(names[id]) : ""
    var until = holds && holds[name] !== undefined ? Number(holds[name]) : 0
    if (!(isFinite(until) && until > t)) out.push(id)
  }
  return out
}

// The next idle check: 150 ms when any live target is free, otherwise the
// earliest per-name hold, capped at 30 s.
function nextRemuteWait(names, holds, now) {
  var base = 150
  var list = Array.isArray(names) ? names : []
  var t = Number(now)
  if (!isFinite(t)) t = 0
  var earliest = 0
  var anyFree = false
  for (var i = 0; i < list.length; i++) {
    var name = String(list[i] || "")
    var until = holds && holds[name] !== undefined ? Number(holds[name]) : 0
    if (!(isFinite(until) && until > t)) {
      anyFree = true
      continue
    }
    var wait = until - t
    if (earliest === 0 || wait < earliest) earliest = wait
  }
  if (anyFree || earliest === 0) return base
  return Math.max(base, Math.min(30000, earliest))
}

// Quickshell's peak is the cube root of the sample amplitude, which is 20 *
// log10 of the linear amplitude in decibels. The same mapping, and the same
// -45..-15 dBFS span, as the shell's recording indicator, so a quiet room
// stays dark and speech fills the line.
function peakLevel(peak) {
  var value = Number(peak)
  if (!isFinite(value) || value <= 0) return 0
  var level = (60 * Math.log(value) / Math.LN10 + 45) / 30
  return Math.max(0, Math.min(1, level))
}

// One shell command changes every id, so a PTT press or release costs a single
// wpctl start per node and one for the shell itself. A node that vanished
// mid-loop does not stop the rest.
function muteScript(ids, muted) {
  var clean = []
  var list = Array.isArray(ids) ? ids : []
  for (var i = 0; i < list.length; i++) {
    var id = Number(list[i])
    if (!isFinite(id) || id <= 0 || Math.floor(id) !== id) continue
    if (clean.indexOf(id) === -1) clean.push(id)
  }
  if (clean.length === 0) return ""
  // One wpctl exit per source, reported by id. A shell that exits 0 is not
  // proof that every source changed; only the "ok <id>" line is. timeout
  // kills a wpctl stuck on a stalled PipeWire, so it cannot land later; the C
  // locale keeps any parsed text stable.
  return "export LC_ALL=C; status=0; for id in " + clean.join(" ")
    + "; do if timeout -s KILL 2 wpctl set-mute \"$id\" " + (muted ? "1" : "0")
    + "; then echo \"ok $id\"; else echo \"fail $id\"; status=1; fi; done; exit $status"
}

// An untyped audio input: Quickshell could not type it, so it has no
// audio.muted. Video sources (cameras) are not audio and are excluded.
function isUntypedSourceNode(node) {
  if (!node || node.isStream || node.isSink || node.audio) return false
  var type = node.type
  // Quickshell exposes a node's type as a media class string or as the
  // PwNodeType flags: Audio=1, Video=2, Stream=4, Source=8, Sink=16.
  if (typeof type === "number") {
    return (type & 1) !== 0 && (type & 8) !== 0
      && (type & 4) === 0 && (type & 16) === 0
  }
  var text = String(type || "")
  if (text.indexOf("Audio/Source") !== -1) return true
  if (text.indexOf("AudioSource") !== -1) return true
  return text.indexOf("Audio") !== -1 && text.indexOf("Source") !== -1
    && text.indexOf("Video") === -1
}

function unionIds(first, second) {
  var out = []
  var lists = [first, second]
  for (var l = 0; l < lists.length; l++) {
    var list = Array.isArray(lists[l]) ? lists[l] : []
    for (var i = 0; i < list.length; i++) {
      var id = Number(list[i])
      if (!isFinite(id) || id <= 0 || Math.floor(id) !== id) continue
      if (out.indexOf(id) === -1) out.push(id)
    }
  }
  return out
}

function enforceRetryDelay(attempt) {
  var delays = [1000, 2000, 5000, 10000]
  var index = Number(attempt)
  if (!isFinite(index) || index < 0) index = 0
  index = Math.min(delays.length - 1, Math.floor(index))
  return delays[index]
}

// NB-1: keep retrying the source subscription, backing off to 30 s, instead
// of giving up and missing outside unmutes for the rest of the session.
function resubscribeDelay(exits) {
  var n = Number(exits)
  if (!isFinite(n) || n < 1) return 2000
  var delay = 2000 * Math.pow(2, Math.floor(n) - 1)
  return Math.max(2000, Math.min(30000, delay))
}

// L-A: a failed pactl listing retries at 2/4/8/16/30 s, not every 150 ms. A
// successful listing resets the attempt count.
function listingBackoffMs(attempt) {
  var n = Number(attempt)
  if (!isFinite(n) || n < 1) return 2000
  var step = Math.min(4, Math.floor(n) - 1)
  return Math.min(30000, 2000 * Math.pow(2, step))
}

// A bind is present only when its chord and its HoldMic signature match. A
// stale bind on another chord must not make a failed registration verify.
function bindPresentJson(text, chord, description, ipc) {
  var list = null
  try {
    list = JSON.parse(String(text || ""))
  } catch (e) {
    return false
  }
  if (!Array.isArray(list)) return false
  var target = normalizeChord(chord)
  for (var i = 0; i < list.length; i++) {
    var bind = list[i]
    if (!bind || typeof bind !== "object") continue
    var key = String(bind.key || "")
    if (bind.mouse === true && /^[0-9]+$/.test(key)) key = "mouse:" + key
    if (key === "") continue
    var bindChord = modmaskNames(bind.modmask).concat([key]).join(" + ")
    if (normalizeChord(bindChord) !== target) continue
    if (String(bind.description || "").indexOf(description) !== -1) return true
    if (ipc && String(bind.arg || "").indexOf(ipc) !== -1) return true
  }
  return false
}

// Which requested ids wpctl confirmed. An id with no "ok <id>" line failed,
// whatever the shell's overall exit code was.
function parseMuteResults(text, ids) {
  var wanted = Array.isArray(ids) ? ids : []
  var ok = []
  var lines = String(text || "").split(/\r?\n/)
  for (var i = 0; i < lines.length; i++) {
    var match = /^ok\s+([0-9]+)\s*$/.exec(lines[i])
    if (!match) continue
    var id = parseInt(match[1], 10)
    if (wanted.indexOf(id) !== -1 && ok.indexOf(id) === -1) ok.push(id)
  }
  var failed = []
  for (var j = 0; j < wanted.length; j++)
    if (ok.indexOf(wanted[j]) === -1) failed.push(wanted[j])
  return { ok: ok, failed: failed }
}

// Published state after a command: a confirmed ok id takes the intended
// value, a failed id becomes null (unknown, which the widget counts as live).
// Only ids in `names` are published; typed nodes are left to their live
// audio.muted property.
function applyMuteResults(states, names, ids, muted, result) {
  var next = ({})
  var changed = false
  for (var key in states) next[key] = states[key]
  var ok = result && Array.isArray(result.ok) ? result.ok : []
  var list = Array.isArray(ids) ? ids : []
  for (var i = 0; i < list.length; i++) {
    var id = list[i]
    var name = names ? names[id] : null
    if (!name) continue
    if (ok.indexOf(id) !== -1) next[name] = muted === true
    else next[name] = null
    changed = true
  }
  return changed ? next : states
}

function luaString(value) {
  return "\"" + String(value || "")
    .replace(/\\/g, "\\\\")
    .replace(/"/g, "\\\"")
    .replace(/\n/g, "\\n")
    .replace(/\r/g, "") + "\""
}

function bindLine(chordText, command, description, nonConsuming, release) {
  var options = ["description = " + luaString(description)]
  if (release) {
    options.push("release = true")
    options.push("transparent = true")
    options.push("ignore_mods = true")
    options.push("non_consuming = true")
    // NB-5: release after a session lock. Hyprland 0.56 documents locked
    // binds and its Lua example uses the same option.
    options.push("locked = true")
  } else if (nonConsuming) {
    options.push("non_consuming = true")
  }
  return "hl.bind(" + luaString(chordText) + ", hl.dsp.exec_cmd(" + luaString(command)
    + "), { " + options.join(", ") + " })"
}

function unbindScript(chords) {
  var lines = []
  var seen = []
  var list = Array.isArray(chords) ? chords : []
  for (var i = 0; i < list.length; i++) {
    var text = String(list[i] || "")
    if (text === "" || seen.indexOf(text) !== -1) continue
    seen.push(text)
    // pcall: 4.5.0 must not lose the binds because an unbind of a chord that
    // was never there (or a missing hl.unbind) throws and aborts the chunk.
    lines.push("pcall(hl.unbind, " + luaString(text) + ")")
  }
  return lines.join("\n")
}

// The whole registration in one `hyprctl eval`. Old chords are unbound first so
// a settings change leaves nothing behind, and the new chord is unbound too so
// a bind left by a shell that was killed is replaced rather than doubled.
//
// The release half copies Omarchy's own hold binds (default/hypr/helpers.lua,
// o.bind_hold): release, transparent, ignore_mods and non_consuming, so letting
// go still fires when another key changed the modifier mask.
function bindScript(options) {
  var opts = options || {}
  var consume = opts.consumeKey !== false
  var ipc = opts.ipc || IPC_BASE
  var mainChord = String(opts.chord || "")
  var toggle = opts.mode === "toggle"
  var lines = []
  var oldChords = []
  if (opts.oldChord) oldChords.push(String(opts.oldChord))
  var more = Array.isArray(opts.unbindMore) ? opts.unbindMore : []
  for (var m = 0; m < more.length; m++)
    if (more[m]) oldChords.push(String(more[m]))
  if (mainChord !== "") oldChords.push(mainChord)
  var unbind = unbindScript(oldChords)
  if (unbind !== "") lines.push(unbind)

  if (mainChord === "") return lines.join("\n")
  // One bind in both modes: the press is the whole gesture in toggle, and
  // push-to-talk adds its release half below.
  var description = toggle ? "HoldMic toggle (press)" : "HoldMic push-to-talk (press)"
  lines.push(bindLine(mainChord, ipc + " pttDown x", description, !consume, false))
  if (toggle) return lines.join("\n")
  lines.push(bindLine(mainChord, ipc + " pttUp x", "HoldMic push-to-talk (release)", true, true))
  return lines.join("\n")
}

if (typeof module !== "undefined") {
  module.exports = {
    PLUGIN_ID: PLUGIN_ID,
    IPC_BASE: IPC_BASE,
    MUTE_TARGETS: MUTE_TARGETS,
    MODES: MODES,
    DEFAULTS: DEFAULTS,
    RELEASE_DELAY_MAX: RELEASE_DELAY_MAX,
    SOUND_OPTIONS: SOUND_OPTIONS,
    SOUND_IDS: SOUND_IDS,
    SOUND_VOLUME_MAX: SOUND_VOLUME_MAX,
    delayValue: delayValue,
    soundIdValue: soundIdValue,
    soundVolumeValue: soundVolumeValue,
    soundVolumeFraction: soundVolumeFraction,
    soundKey: soundKey,
    transitionSound: transitionSound,
    soundFile: soundFile,
    fileUrlToPath: fileUrlToPath,
    openSoundWanted: openSoundWanted,
    muteSoundWanted: muteSoundWanted,
    muteAllowed: muteAllowed,
    unmuteAllowed: unmuteAllowed,
    retryAllowed: retryAllowed,
    idleMuteNeeded: idleMuteNeeded,
    toggleNext: toggleNext,
    toggleActionValid: toggleActionValid,
    toggleOpenNeeded: toggleOpenNeeded,
    releaseMutes: releaseMutes,
    modeLabel: modeLabel,
    displayState: displayState,
    openState: openState,
    finishedTap: finishedTap,
    liveIdsKey: liveIdsKey,
    mutableByHold: mutableByHold,
    nextRemuteWait: nextRemuteWait,
    remuteBackoffMs: remuteBackoffMs,
    remuteShouldWarn: remuteShouldWarn,
    intentValid: intentValid,
    settingsKey: settingsKey,
    safeMuteAction: safeMuteAction,
    targetRows: targetRows,
    inputsToMute: inputsToMute,
    targetMuted: targetMuted,
    chord: chord,
    legacyToggleChord: legacyToggleChord,
    normalize: normalize,
    merged: merged,
    keyLabel: keyLabel,
    targetLabel: targetLabel,
    parsePactlSources: parsePactlSources,
    isUntypedSourceNode: isUntypedSourceNode,
    unionIds: unionIds,
    enforceRetryDelay: enforceRetryDelay,
    resubscribeDelay: resubscribeDelay,
    listingBackoffMs: listingBackoffMs,
    bindPresentJson: bindPresentJson,
    bindHasHoldMic: bindHasHoldMic,
    isMonitorSourceName: isMonitorSourceName,
    isMeterableNode: isMeterableNode,
    peakLevel: peakLevel,
    isModifierKey: isModifierKey,
    keyName: keyName,
    captureChord: captureChord,
    normalizeChord: normalizeChord,
    bindConflict: bindConflict,
    muteScript: muteScript,
    parseMuteResults: parseMuteResults,
    applyMuteResults: applyMuteResults,
    bindScript: bindScript,
    unbindScript: unbindScript,
    luaString: luaString
  }
}
