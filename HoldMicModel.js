// Pure helpers behind HoldMic's Service and BarWidget: settings, the Hyprland
// Lua the service registers its binds with, the pactl listing it reads mute
// state from, and the command that changes it. Unmutes are always addressed by
// source name through pactl; mutes use pactl by name and fall back to wpctl by
// id only when that is impossible, because muting is the safe direction. A
// wpctl fallback is verified after the mute by id/name/mute state before it
// counts as confirmed; ambiguous names are recomputed at every dispatch.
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

// Settings arrive as copies. On the 4.5.0 shell the plugin's own shell copy
// (shell.barConfig) lags one shell.json write behind, while the widget's
// onSettingsChanged hands the fresh entry; the N-1 push always arrives before
// the widget's N, so the handed copy is in write order and is applied as
// given. Re-reading the shell copy outside that event would apply N-1 after N
// and revert (H1).
//
// Whether an entry is a new intent, and whether the mode or the target changed
// specifically. shell.json can reach a service as one coalesced update, as a
// re-emitted copy of an entry that says the same thing, or (when a writer
// mutates the entry in place) as the object the service already holds, so the
// fields decide, never object identity or a key the caller happened to store.
// A mode or target change must close what the old one opened while the old
// values are still in force (D3).
function intentChange(previous, entry) {
  var before = normalize(previous)
  var after = normalize(entry)
  return {
    changed: settingsKey(previous) !== settingsKey(entry),
    modeChanged: before.mode !== after.mode,
    targetChanged: before.muteTarget !== after.muteTarget
  }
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

// ---- audio inputs and the toggle session --------------------------------
//
// One list of real audio inputs and one book of what a toggle session knows
// and has opened. The service makes no bookkeeping decisions of its own: the
// same functions decide the hotplug filter, the default-change actions, what
// a close mutes, and which ids a script result keeps or drops. tests/mute-
// model.sh drives these through a fake device table.

// The source's own PipeWire object id, from the pactl Properties block
// (object.id). pactl's "Source #N" index is the object serial on PipeWire and
// is not the node id the shell and wpctl use, so the object id wins. A listing
// entry without Properties keeps its Source #N as id for older fixtures and
// non-PipeWire servers.
function sourceIdentity(source) {
  if (!source || typeof source !== "object") return 0
  var direct = Number(source.id)
  if (isFinite(direct) && direct > 0 && Math.floor(direct) === direct)
    return direct
  var objectId = Number(source.objectId)
  if (isFinite(objectId) && objectId > 0 && Math.floor(objectId) === objectId)
    return objectId
  var index = Number(source.index)
  if (isFinite(index) && index > 0 && Math.floor(index) === index)
    return index
  return 0
}

// The live source listing with its multiplicity intact: one entry per real
// source from the raw pactl listing, never collapsed by name. The states map
// is keyed by source identity, so two same-name sources keep their own mute
// state. The source block's own Mute field is the fallback.
function sourceListingEntries(sources, states, stateNames) {
  var out = []
  var list = Array.isArray(sources) ? sources : []
  var map = states && typeof states === "object" ? states : null
  var names = stateNames && typeof stateNames === "object" ? stateNames : null
  for (var i = 0; i < list.length; i++) {
    var source = list[i]
    if (!source || source.monitor || !source.name) continue
    var name = String(source.name)
    if (isMonitorSourceName(name)) continue
    var id = sourceIdentity(source)
    var muted = source.muted === true
    if (map && id > 0 && Object.prototype.hasOwnProperty.call(map, String(id))) {
      var stateName = names ? String(names[String(id)] || "") : name
      if (!names || stateName === name) muted = map[String(id)] === true
    }
    out.push({ id: id, name: name, muted: muted })
  }
  return out
}

// How many distinct live sources carry each name. Counted from the raw
// uncollapsed listing, and at least as many as the live node view shows with
// that name, so a name-keyed state map or a lagging listing can never hide a
// duplicate before the ambiguity check.
function sourceNameCounts(sources, nodes) {
  var counts = Object.create(null)
  function bump(list, isNode) {
    if (!Array.isArray(list)) return
    var local = Object.create(null)
    for (var i = 0; i < list.length; i++) {
      var item = list[i]
      if (!item) continue
      if (isNode ? (item.isStream || item.isSink) : item.monitor) continue
      var name = String(item.name || "")
      if (name === "" || isMonitorSourceName(name)) continue
      local[name] = (local[name] || 0) + 1
    }
    for (var key in local)
      if (local[key] > (counts[key] || 0)) counts[key] = local[key]
  }
  bump(sources, false)
  bump(nodes, true)
  return counts
}

// A real audio input. Membership comes from the pactl listing, which sees
// every source on the real shell; a PipeWire node that is not the default can
// expose no audio object and no usable type, so a node-only list collapses to
// the default. Typed nodes and untyped Audio/Source nodes are added as well,
// and the default is always included. Monitors are never inputs. The listing
// supplies the mute state for sources Quickshell cannot type; a typed node's
// live audio.muted wins, and the default uses the shell's own read. Listing
// entries and nodes are paired by the source's own object id, never by name or
// list order: two same-name sources can be listed in either order. A listing
// entry whose id has no node keeps its own state, and a node with no listing
// entry keeps its own; an attribution that cannot be made with certainty is
// live so enforcement mutes it.
function audioInputs(sources, nodes, defaultNode, defaultMuted) {
  var out = []
  var seenIds = []
  var nodeList = Array.isArray(nodes) ? nodes : []
  var byId = Object.create(null)
  var defId = defaultNode ? Number(defaultNode.id) : 0
  if (!(defId > 0) || Math.floor(defId) !== defId) defId = 0
  for (var i = 0; i < nodeList.length; i++) {
    var node = nodeList[i]
    if (!node) continue
    var nodeId = Number(node.id)
    if (!(nodeId > 0) || Math.floor(nodeId) !== nodeId) continue
    if (Object.prototype.hasOwnProperty.call(byId, String(nodeId))) continue
    byId[String(nodeId)] = node
  }
  function add(id, name, muted) {
    var num = Number(id)
    if (!(num > 0) || Math.floor(num) !== num || seenIds.indexOf(num) !== -1) return
    if (isMonitorSourceName(name)) return
    seenIds.push(num)
    out.push({ id: num, name: String(name || ""), muted: muted === true })
  }
  // The listing is the membership source: every non-monitor source it names
  // in the listing, including one the node view has not caught up with. Its
  // own id is the pairing key.
  var list = Array.isArray(sources) ? sources : []
  for (var s = 0; s < list.length; s++) {
    var source = list[s]
    if (!source || source.monitor || !source.name) continue
    var name = String(source.name)
    if (isMonitorSourceName(name)) continue
    var id = sourceIdentity(source)
    if (!(id > 0)) continue
    var matched = byId[String(id)] || null
    // A typed node from another media class (Video, MIDI, a driver or sink)
    // shares the PipeWire object id space but is never an audio input, so a
    // stale listing entry on its id must not admit it under either name.
    if (matched && !isListedInputNode(matched)) continue
    var muted
    if (matched) {
      var matchedName = String(matched.name || "")
      if (matchedName !== name) {
        // The id names another source in the node view: the listing is stale
        // or the id was reused. The node's own name is what holds the id now;
        // the listing's stale name belongs to no live id and must not stand
        // for this one. Keep the id under the node's name with the node's own
        // read state, the same state the node loop would give it.
        if (matchedName !== "") {
          var matchedMuted = id === defId ? defaultMuted === true
            : (matched.audio ? matched.audio.muted === true : false)
          add(id, matchedName, matchedMuted)
        }
        continue
      } else if (id === defId) {
        muted = defaultMuted === true
      } else if (matched.audio) {
        muted = matched.audio.muted === true
      } else {
        muted = source.muted === true
      }
    } else {
      var defName = defaultNode ? String(defaultNode.name || "") : ""
      if (id === defId && defName !== "" && defName !== name) {
        // The listing entry on the default's id carries a stale name: the
        // shell's default source is the live node holding that id. Keep the
        // default's own name and its own read state.
        add(id, defName, defaultMuted === true)
        continue
      }
      muted = id === defId ? defaultMuted === true : source.muted === true
    }
    add(id, name, muted)
  }
  // Nodes Quickshell does describe as audio sources are inputs too, even when
  // the listing has not caught up yet. A node with no listing entry keeps its
  // own state; an untyped node without one has no confirmed state and is live.
  for (var n = 0; n < nodeList.length; n++) {
    var typed = nodeList[n]
    if (!typed || !(Number(typed.id) > 0)) continue
    if (typed.isStream || typed.isSink) continue
    if (!typed.audio && !isUntypedSourceNode(typed)) continue
    var typedName = String(typed.name || "")
    var typedMuted = Number(typed.id) === defId ? defaultMuted === true
      : (typed.audio ? typed.audio.muted === true : false)
    add(typed.id, typedName, typedMuted)
  }
  if (defId > 0)
    add(defId, defaultNode.name || "", defaultMuted === true)
  return out
}

// Every node that can be addressed by id and name, monitors out. This is not
// the input list: it answers only "does the opened id still belong to the node
// it was recorded as", so a listing that shrank can never turn a live opened
// input into an unmuted one.
function liveNodes(nodes, defaultNode) {
  var out = []
  var seen = []
  var list = Array.isArray(nodes) ? nodes : []
  function add(id, name) {
    var num = Number(id)
    if (!(num > 0) || Math.floor(num) !== num || seen.indexOf(num) !== -1) return
    var text = String(name || "")
    if (isMonitorSourceName(text)) return
    seen.push(num)
    out.push({ id: num, name: text })
  }
  for (var i = 0; i < list.length; i++) {
    var node = list[i]
    if (!node || node.isStream || node.isSink) continue
    add(node.id, node.name)
  }
  if (defaultNode && Number(defaultNode.id) > 0)
    add(defaultNode.id, defaultNode.name)
  return out
}

// The valid ids of an input list, in order.
function inputIds(entries) {
  var ids = []
  var list = Array.isArray(entries) ? entries : []
  for (var i = 0; i < list.length; i++)
    if (list[i]) ids.push(list[i].id)
  return unionIds(ids, [])
}

function liveEntry(entries, id) {
  var wanted = Number(id)
  var list = Array.isArray(entries) ? entries : []
  if (!(wanted > 0)) return null
  for (var i = 0; i < list.length; i++)
    if (list[i] && Number(list[i].id) === wanted) return list[i]
  return null
}

// An id still belongs to the node it was recorded as: same id and same name.
function entryLive(entries, id, name) {
  var entry = liveEntry(entries, id)
  if (!entry) return false
  return samePair(entry, id, name)
}

// ---- source identity ----------------------------------------------------
//
// A source is only the one a record names when both the PipeWire object id and
// the node name match. PipeWire reuses object ids for another source and two
// live sources can share one name, so neither field alone identifies a source.

// True when pair carries the same id and name as the given id and name.
function samePair(pair, id, name) {
  var left = targetPair(pair)
  var right = targetPair({ id: id, name: name })
  if (!left || !right) return false
  return left.id === right.id && left.name === right.name
}

// True when pairs holds the exact { id, name } pair.
function hasPair(pairs, id, name) {
  var list = Array.isArray(pairs) ? pairs : []
  for (var i = 0; i < list.length; i++)
    if (samePair(list[i], id, name)) return true
  return false
}

// Remove one exact { id, name } pair; a same-id or same-name other source
// stays.
function withoutPair(pairs, id, name) {
  var list = asPairs(pairs)
  var out = []
  for (var i = 0; i < list.length; i++)
    if (!samePair(list[i], id, name)) out.push(list[i])
  return out
}

// ---- mute targets -------------------------------------------------------
//
// A queued change carries the id and the node name it was decided for, never a
// bare id: PipeWire reuses object ids, so an id alone says nothing about which
// source the change was meant for. Plain ids are still accepted for callers
// that never had a name to give.
function targetPair(value) {
  if (value && typeof value === "object") {
    var id = Number(value.id)
    if (!isFinite(id) || id <= 0 || Math.floor(id) !== id) return null
    var text = value.name
    var pair = { id: id, name: text === undefined || text === null ? "" : String(text) }
    if (value.ambiguous === true) pair.ambiguous = true
    return pair
  }
  var num = Number(value)
  if (!isFinite(num) || num <= 0 || Math.floor(num) !== num) return null
  return { id: num, name: "" }
}

// Normalised targets, in order, without duplicates.
function asPairs(value) {
  var list = Array.isArray(value) ? value : []
  var out = []
  for (var i = 0; i < list.length; i++) {
    var pair = targetPair(list[i])
    if (!pair) continue
    var dup = false
    for (var j = 0; j < out.length; j++) {
      if (samePair(out[j], pair.id, pair.name)) {
        if (pair.ambiguous === true) out[j].ambiguous = true
        dup = true
        break
      }
    }
    if (!dup) out.push(pair)
  }
  return out
}

// Ids named from the entries they were decided against, falling back to a
// record of names for ids the listing no longer carries.
function namedPairs(ids, entries, names) {
  var list = unionIds(ids, [])
  var out = []
  for (var i = 0; i < list.length; i++) {
    var id = list[i]
    var entry = liveEntry(entries, id)
    var name = entry ? String(entry.name || "") : ""
    if (name === "" && names && names[id] !== undefined) name = String(names[id] || "")
    out.push({ id: id, name: name })
  }
  return out
}

function pairIds(pairs) {
  var list = asPairs(pairs)
  var out = []
  for (var i = 0; i < list.length; i++)
    if (out.indexOf(list[i].id) === -1) out.push(list[i].id)
  return out
}

// Pairs in order, first pair for an id wins: one script change per id.
function uniquePairs(pairs) {
  var list = asPairs(pairs)
  var out = []
  var taken = []
  for (var i = 0; i < list.length; i++) {
    if (taken.indexOf(list[i].id) !== -1) continue
    taken.push(list[i].id)
    out.push(list[i])
  }
  return out
}

function unionPairs(first, second) {
  var out = asPairs(first)
  var more = asPairs(second)
  for (var i = 0; i < more.length; i++) {
    var dup = false
    for (var j = 0; j < out.length; j++) {
      if (samePair(out[j], more[i].id, more[i].name)) {
        if (more[i].ambiguous === true) out[j].ambiguous = true
        dup = true
        break
      }
    }
    if (!dup) out.push(more[i])
  }
  return out
}

// Remove only pairs whose id and name both match one in remove. An uncertain
// record or queued retry for another source at a reused id is not the pair.
function withoutPairs(pairs, remove) {
  var list = asPairs(pairs)
  var drop = asPairs(remove)
  var out = []
  for (var i = 0; i < list.length; i++) {
    var hit = false
    for (var j = 0; j < drop.length; j++) {
      if (samePair(list[i], drop[j].id, drop[j].name)) {
        hit = true
        break
      }
    }
    if (!hit) out.push(list[i])
  }
  return out
}

// The ids in pairs that are also in keep, keeping the pair's name.
function pairSubset(pairs, keep) {
  var list = asPairs(pairs)
  var wanted = unionIds(keep, [])
  var out = []
  for (var i = 0; i < list.length; i++)
    if (wanted.indexOf(list[i].id) !== -1) out.push(list[i])
  return out
}

function idForName(sources, name) {
  var wanted = String(name || "")
  if (wanted === "") return 0
  var list = Array.isArray(sources) ? sources : []
  for (var i = 0; i < list.length; i++) {
    var entry = list[i]
    if (!entry || String(entry.name || "") !== wanted) continue
    var id = Number(entry.id)
    if (isFinite(id) && id > 0 && Math.floor(id) === id) return id
  }
  return 0
}

// The last word before dispatch: a target is acted on only while its id still
// names the source the change was decided for. An unmute whose id has gone or
// now names a different source is dropped, so a reused id can never open a
// stranger; the unmute command itself then resolves the name again at call
// time when one is sent. A mute still has to reach the mic it meant, so it
// follows the name to that source's new id; when the source is gone too, the
// mute is dropped rather than sent to whatever holds the old id. A pair with
// no name has only its id: an unmute is dropped, and a mute keeps the id only
// while the current entry has no name either (L5). A named mute whose id the
// view does not carry at all, or carries without a name yet, is kept, because
// neither is proof the node went or changed hands: the script mutes by name
// through pactl first and falls back to the id only when pactl cannot (D3/D4).
// An id the view does not carry is still sent when named: a lagging node view
// is not proof the source went (M1), and how to retry the failure is decided
// after the result instead (staleIdPairs).
function resolveTargets(pairs, sources, muted, rawCounts) {
  var list = asPairs(pairs)
  var entries = Array.isArray(sources) ? sources : []
  var liveCounts = Object.create(null)
  for (var e = 0; e < entries.length; e++) {
    if (!entries[e]) continue
    var entryNameText = String(entries[e].name || "")
    if (entryNameText !== "")
      liveCounts[entryNameText] = (liveCounts[entryNameText] || 0) + 1
  }
  // Name counts from the raw uncollapsed listing (and live node view) are a
  // floor under the entry counts: a source view that skipped or merged a
  // same-name source must not turn an ambiguous unmute into a named one.
  if (rawCounts && typeof rawCounts === "object") {
    for (var rawName in rawCounts) {
      var rawCount = Number(rawCounts[rawName])
      if (isFinite(rawCount) && rawCount > (liveCounts[rawName] || 0))
        liveCounts[rawName] = rawCount
    }
  }
  var inputCounts = Object.create(null)
  for (var b = 0; b < list.length; b++) {
    if (list[b].name !== "")
      inputCounts[list[b].name] = (inputCounts[list[b].name] || 0) + 1
  }
  // Resolve identity and drop stale pairs first. Batch ambiguity is counted
  // only over the pairs that actually survive this pass, so a dropped stale
  // duplicate cannot force the surviving target through skip or fallback.
  var candidates = []
  var drop = []
  function liveAmbiguous(name) {
    return name !== "" && (liveCounts[name] || 0) > 1
  }
  function inputAmbiguous(name) {
    return name !== "" && (inputCounts[name] || 0) > 1
  }
  function candidate(id, name, origin) {
    candidates.push({ id: id, name: name, origin: origin || null })
  }
  for (var i = 0; i < list.length; i++) {
    var pair = list[i]
    var entry = liveEntry(entries, pair.id)
    var entryName = entry ? String(entry.name || "") : ""
    if (entry && samePair(pair, pair.id, entryName)) {
      candidate(pair.id, pair.name)
      continue
    }
    if (muted !== true) {
      drop.push({ id: pair.id, name: pair.name })
      continue
    }
    // Only a named mute whose name is unique in the live view and in the
    // input batch can follow it to a new id. An unnamed, live-ambiguous or
    // batch-shared name has no stable target: a pair whose own id is missing
    // from the view keeps its own id so both same-named ids survive to the
    // id path and verification instead of collapsing onto one visible id.
    var target = (pair.name === "" || liveAmbiguous(pair.name)
      || inputAmbiguous(pair.name)) ? 0 : idForName(entries, pair.name)
    if (target > 0) {
      candidate(target, pair.name, { id: pair.id, name: pair.name })
      continue
    }
    // Neither a missing id nor an entry without a name says the id changed
    // hands: the node list is often partial or half populated right after a
    // PipeWire or WirePlumber restart, and that is exactly when a close or an
    // idle mute must still run. A named pair is sent as recorded and the
    // script mutes it by name through pactl, falling back to its id only when
    // pactl cannot; a vanished or renamed source fails there and is handled
    // by the normal retry (M1/D4). An id the view carries under a different
    // name belongs to another node now: never mute that one from a stale pair.
    if ((entry === null || entryName === "") && pair.name !== "") {
      candidate(pair.id, pair.name)
      continue
    }
    drop.push({ id: pair.id, name: pair.name })
  }
  // One change per id: the first target that reaches an id owns it.
  var resolved = []
  var taken = []
  for (var n = 0; n < candidates.length; n++) {
    if (taken.indexOf(candidates[n].id) !== -1) continue
    taken.push(candidates[n].id)
    resolved.push(candidates[n])
  }
  // Count duplicate names among the pairs that will actually be sent, after
  // stale pairs were dropped and duplicate ids were collapsed.
  var sentCounts = Object.create(null)
  for (var c = 0; c < resolved.length; c++) {
    if (resolved[c].name !== "")
      sentCounts[resolved[c].name] = (sentCounts[resolved[c].name] || 0) + 1
  }
  var send = []
  var origins = []
  for (var r = 0; r < resolved.length; r++) {
    var name = resolved[r].name
    var ambiguous = liveAmbiguous(name)
      || (name !== "" && (sentCounts[name] || 0) > 1)
    var outPair = { id: resolved[r].id, name: name }
    if (ambiguous) outPair.ambiguous = true
    send.push(outPair)
    var origin = resolved[r].origin
    if (origin && !samePair(origin, outPair.id, outPair.name))
      origins.push({ id: outPair.id, name: outPair.name,
        fromId: origin.id, fromName: origin.name })
  }
  var result = { send: send, drop: drop }
  // A mute redirected to a reconnected id carries the pair it resolved from
  // so bookAfterMute clears only that origin record.
  if (origins.length > 0) result.origins = origins
  return result
}

// Keep the origins a failed attempt carried for a pair that is still being
// sent on its retry, beside any new redirect origin. A retry starts from the
// sent pair, which now matches the live entry directly, so resolveTargets
// returns no origin of its own for it.
function mergeOrigins(origins, carried, sent) {
  var base = Array.isArray(origins) ? origins.slice() : []
  var out = base.slice()
  var list = Array.isArray(carried) ? carried : []
  var pairs = asPairs(sent)
  function has(item) {
    for (var o = 0; o < out.length; o++)
      if (out[o] && samePair(out[o], item.id, item.name)
          && out[o].fromId === item.fromId && out[o].fromName === item.fromName)
        return true
    return false
  }
  function sentPair(id, name) {
    for (var p = 0; p < pairs.length; p++)
      if (samePair(pairs[p], id, name)) return true
    return false
  }
  for (var i = 0; i < list.length; i++) {
    var item = list[i]
    if (!item) continue
    if (sentPair(item.id, item.name) && !has(item)) out.push(item)
    // A retry that redirected the same source again resolves the sent pair
    // from the carried origin's id: keep the carried from pair too so the
    // confirmed retry clears the record the first redirect came from.
    for (var n = 0; n < base.length; n++) {
      var next = base[n]
      if (!next || next.fromId !== item.id || next.fromName !== item.name) continue
      if (!sentPair(next.id, next.name)) continue
      var composed = { id: next.id, name: next.name,
        fromId: item.fromId, fromName: item.fromName }
      if (!has(composed)) out.push(composed)
    }
  }
  return out
}

// The result-time node view check, after the script has answered: a failed pair
// whose id is not a live node has nothing for the next pass to retry, because
// the setup script recreates the sources under new ids. The caller keeps such
// a pair pending by name and arms neither the id retry nor the enforce retry,
// while still having sent the mute: a lagging node view is not proof the
// source went (M1), so the send happens and the script's own name check
// decides what reaches PipeWire.
function staleIdPairs(pairs, nodes) {
  var list = asPairs(pairs)
  var out = []
  for (var i = 0; i < list.length; i++)
    if (liveEntry(nodes, list[i].id) === null) out.push(list[i])
  return out
}

// What existed at the toggle press: ids and stable node names. A reconnect
// with a new id keeps its name, so it is still the same input.
function identityOf(entries) {
  var ids = inputIds(entries)
  var names = []
  var list = Array.isArray(entries) ? entries : []
  for (var i = 0; i < list.length; i++) {
    var name = String(list[i] && list[i].name || "")
    if (name !== "" && names.indexOf(name) === -1) names.push(name)
  }
  return { ids: ids, names: names }
}

function identityMerge(knownIds, knownNames, entries) {
  var ids = unionIds(knownIds, inputIds(entries))
  var names = []
  var old = Array.isArray(knownNames) ? knownNames : []
  for (var i = 0; i < old.length; i++) {
    var oldName = String(old[i] || "")
    if (oldName !== "" && names.indexOf(oldName) === -1) names.push(oldName)
  }
  var list = Array.isArray(entries) ? entries : []
  for (var n = 0; n < list.length; n++) {
    var name = String(list[n] && list[n].name || "")
    if (name !== "" && names.indexOf(name) === -1) names.push(name)
  }
  return { ids: ids, names: names }
}

function inputKnown(knownIds, knownNames, entry) {
  if (!entry) return false
  var ids = Array.isArray(knownIds) ? knownIds : []
  if (ids.indexOf(Number(entry.id)) !== -1) return true
  var name = String(entry.name || "")
  if (name === "") return false
  var names = Array.isArray(knownNames) ? knownNames : []
  return names.indexOf(name) !== -1
}

function freshInputs(knownIds, knownNames, entries) {
  var out = []
  var list = Array.isArray(entries) ? entries : []
  for (var i = 0; i < list.length; i++)
    if (!inputKnown(knownIds, knownNames, list[i])) out.push(list[i])
  return out
}

// The book a toggle session keeps. Empty is also the safe state: no known
// inputs, nothing opened, and the hotplug guard open. parkedNames are mics
// HoldMic muted as a former default, waiting to be the default again.
// lostOpenedPairs are opened mics whose node went away, kept as { id, name }
// so a close still has a target even when the current view has lost them.
// pendingMutes are pairs whose mute failed while the view could not show them,
// kept as { id, name } until a later device change while idle retries them by
// name or a mute confirms them (L1).
// uncertainPairs are unmutes that failed or timed out but may have landed:
// kept as { id, name } while the node still carries that name, so a close
// mutes them, but never counted as confirmed ownership.
function emptyBook() {
  return {
    knownIds: [],
    knownNames: [],
    openedIds: [],
    openedNames: {},
    uncertainPairs: [],
    parkedNames: [],
    lostOpenedPairs: [],
    pendingMutes: [],
    ready: true
  }
}

function copyNameMap(names) {
  var out = {}
  if (names && typeof names === "object")
    for (var key in names) out[key] = names[key]
  return out
}

// Park a source as { id, name }: a name alone cannot tell two same-name
// sources apart, so a parked former default reopens only the same id+name.
function parkedAdd(list, id, name) {
  var out = asPairs(list)
  var num = Number(id)
  var text = String(name || "")
  if (!(num > 0) || Math.floor(num) !== num || text === "") return out
  if (hasPair(out, num, text)) return out
  out.push({ id: num, name: text })
  return out
}

// A name lost before a close is kept with its last known id, not as a bare
// name: a partial view cannot prove the node went, and an id plus a name is a
// close target the shell can check (M1). One entry per id and name pair: two
// same-name opened sources are two targets, never collapsed into one.
function lostAdd(lost, id, name) {
  var wanted = String(name || "")
  var num = Number(id)
  var list = asPairs(lost)
  if (wanted === "" || !(num > 0) || Math.floor(num) !== num) return list
  if (hasPair(list, num, wanted)) return list
  list.push({ id: num, name: wanted })
  return list
}

function lostHas(lost, id, name) {
  var num = Number(id)
  var wanted = String(name || "")
  if (!(num > 0) || wanted === "") return false
  return hasPair(asPairs(lost), num, wanted)
}

// Remove one lost target by its exact id and name. A same-name entry for
// another id stays; a mute redirected to a reconnected id clears its origin
// through the origin pair carried beside the resolved targets.
function lostWithout(lost, id, name) {
  var num = Number(id)
  var wanted = String(name || "")
  var list = asPairs(lost)
  if (!(num > 0) || wanted === "") return list
  return withoutPair(list, num, wanted)
}

// A close or release mute can fail for a pair the view does not show at all,
// which is what a PipeWire core restart looks like: the mute never reached the
// source, and once the pair is out of the record no id-based retry chases it.
// Keep it as a pending idle mute instead. The next device change while idle
// looks the recorded name up in the fresh view and mutes whatever carries it,
// through resolveTargets and the in-script check, so a mic that came back under
// a new id is still covered (L1). Only an action that owns the mute this way
// may leave a pending pair: idle enforcement re-derives its targets from the
// current intent, so a failed enforcement mute is not one (L2). The list is
// bounded: the oldest name goes when it overflows, so a mic that never returns
// cannot grow it for the whole session.
var PENDING_MUTE_LIMIT = 8

function pendingAdd(pending, id, name) {
  var list = lostAdd(pending, id, name)
  if (list.length > PENDING_MUTE_LIMIT)
    list = list.slice(list.length - PENDING_MUTE_LIMIT)
  return list
}

// What an idle device change owes a mute. A recorded name the fresh view
// carries is resolved to every source carrying it now, each by its own id, and
// kept until a mute confirms it: two same-name sources both get the owed mute
// instead of only the first. A name the view does not carry proves nothing
// while the core is coming back: a partial listing is exactly what a restart
// looks like, so the pair stays pending. Only a view that carries the recorded
// id under another name proves the node the mute failed for is gone, and only
// that drops it.
function pendingIdlePairs(pending, entries) {
  var list = asPairs(pending)
  var view = Array.isArray(entries) ? entries : []
  var out = []
  var keep = []
  for (var i = 0; i < list.length; i++) {
    var pair = list[i]
    if (pair.name === "") continue
    var matches = []
    for (var v = 0; v < view.length; v++) {
      var item = view[v]
      if (!item || String(item.name || "") !== pair.name) continue
      var matchedId = Number(item.id)
      if (!(matchedId > 0) || Math.floor(matchedId) !== matchedId) continue
      matches.push({ id: matchedId, name: pair.name })
    }
    if (matches.length > 0) {
      for (var m = 0; m < matches.length; m++) out.push(matches[m])
      keep.push(matches[0])
      continue
    }
    var entry = liveEntry(view, pair.id)
    var entryName = entry ? String(entry.name || "") : ""
    if (entryName !== "" && entryName !== pair.name) continue
    keep.push(pair)
  }
  return { pairs: uniquePairs(out), pending: keep }
}

// The book after a device change while idle, plus the pending pairs it owes a
// mute now. The caller runs them as one silent mute action; the guards every
// other mute runs (idle state, resolveTargets, the in-script check) still
// apply at dispatch.
function bookAfterIdleDevice(book, entries) {
  var plan = pendingIdlePairs(book.pendingMutes, entries)
  return {
    book: bookWith(book, book.knownIds, book.knownNames, book.openedIds,
      book.openedNames, book.ready, book.parkedNames, book.lostOpenedPairs,
      book.uncertainPairs, plan.pending),
    pairs: plan.pairs
  }
}

// Keep a muted pair whose id has just left the node view as a pending name.
// Nothing was sent, so there is no result to learn from; the name is the only
// identity the next view can resolve (bounded by pendingAdd).
function bookAddPending(book, pairs) {
  var list = asPairs(pairs)
  var pending = asPairs(book.pendingMutes)
  for (var i = 0; i < list.length; i++)
    if (list[i].name !== "") pending = pendingAdd(pending, list[i].id, list[i].name)
  return bookWith(book, book.knownIds, book.knownNames, book.openedIds,
    book.openedNames, book.ready, book.parkedNames, book.lostOpenedPairs,
    book.uncertainPairs, pending)
}

// Stored records never keep a dispatch-only flag: pairs are normalised back
// to { id, name } before they enter the book, so ambiguity is recomputed from
// the live view and the current batch at each dispatch.
function plainPairs(list) {
  var clean = asPairs(list)
  var out = []
  for (var i = 0; i < clean.length; i++)
    out.push({ id: clean[i].id, name: clean[i].name })
  return out
}

function bookWith(book, knownIds, knownNames, openedIds, openedNames, ready,
    parkedNames, lostOpenedPairs, uncertainPairs, pendingMutes) {
  return {
    knownIds: knownIds,
    knownNames: knownNames,
    openedIds: openedIds,
    openedNames: openedNames,
    uncertainPairs: plainPairs(uncertainPairs),
    parkedNames: parkedNames,
    lostOpenedPairs: plainPairs(lostOpenedPairs),
    pendingMutes: plainPairs(pendingMutes),
    ready: ready
  }
}

// Ids to open at a press: every input, or just the default.
function toggleOpenIds(entries, target, defaultId) {
  if (target === "defaultInput") return unionIds([defaultId], [])
  return inputIds(entries)
}

// An open that resolveTargets could not place is retried from the fresh view,
// not from the pairs frozen when it was decided (L1). A toggle-on or
// push-to-talk retry re-derives what the mode and target open now, limited to
// the ids that were dropped or the input that is the default now: a default
// change or a narrower target is honoured, and an id that is not in the view
// is not opened. Names come from the fresh entries. A dropped pair with an
// empty recorded name has no identity beyond its id (L5), so it is not
// retried: the bounded retry ends and the user presses again once the name
// exists, rather than opening whatever source now holds the id.
//
// A hotplug retry is different: the hotplug derivation decides which inputs
// are new, and the current default is not necessarily one of them. Adding it
// would reopen a default the user muted outside HoldMic (M3). The candidates
// are only the opens that were dropped, matched to the fresh view by id and
// the name they were decided for, so an unnamed dropped pair stops too. A name
// that now appears on two fresh entries is ambiguous and not reopened.
function openRetryPairs(dropped, entries, names, target, defaultId, hotplug) {
  var candidates = toggleOpenIds(entries, target, defaultId)
  if (hotplug === true) {
    var out = []
    var list = asPairs(dropped)
    for (var i = 0; i < list.length; i++) {
      var pair = list[i]
      if (pair.name === "") continue
      var entry = liveEntry(entries, pair.id)
      if (entry && String(entry.name || "") === pair.name) {
        out.push({ id: pair.id, name: String(entry.name || "") })
        continue
      }
      var nameId = 0
      var nameCount = 0
      for (var h = 0; h < entries.length; h++) {
        var item = entries[h]
        if (!item || String(item.name || "") !== pair.name) continue
        var itemId = Number(item.id)
        if (!(itemId > 0)) continue
        nameCount += 1
        nameId = itemId
      }
      if (nameCount === 1) out.push({ id: nameId, name: pair.name })
    }
    return uniquePairs(pairSubset(out, candidates))
  }
  // A retry follows each dropped open's own identity: same id and same name
  // still the fresh entry, or a unique same-name entry when the id went away.
  // An id that now carries a different name is a reused id and is never
  // reopened; an unnamed pair has no identity beyond its id (L5) and stops.
  // The current default stays a candidate as the target it is while at least
  // one named pair was dropped.
  var droppedPairs = asPairs(dropped)
  var allow = []
  var namedDrop = false
  for (var d = 0; d < droppedPairs.length; d++) {
    var droppedPair = droppedPairs[d]
    if (droppedPair.name === "") continue
    namedDrop = true
    var fresh = liveEntry(entries, droppedPair.id)
    var freshName = fresh ? String(fresh.name || "") : ""
    if (fresh && freshName === droppedPair.name) {
      if (allow.indexOf(droppedPair.id) === -1) allow.push(droppedPair.id)
      continue
    }
    var matchId = 0
    var matchCount = 0
    for (var m = 0; m < entries.length; m++) {
      var matchItem = entries[m]
      if (!matchItem || String(matchItem.name || "") !== droppedPair.name) continue
      var matchNum = Number(matchItem.id)
      if (!(matchNum > 0)) continue
      matchCount += 1
      matchId = matchNum
    }
    if (matchCount === 1 && allow.indexOf(matchId) === -1) allow.push(matchId)
  }
  var defKey = Number(defaultId)
  if (namedDrop && defKey > 0 && liveEntry(entries, defKey)
      && allow.indexOf(defKey) === -1)
    allow.push(defKey)
  return namedPairs(keepIds(candidates, allow), entries, names)
}

// Record an unmute the script confirmed under this exact id and name. One that
// never reached the source is not recorded at all. An id already recorded
// under a different name keeps that earlier open as a lost target instead of
// dropping it, and only an exact id+name pair clears an uncertain open.
function bookOpenPairs(book, pairs) {
  var list = asPairs(pairs)
  if (list.length === 0) return book
  var opened = unionIds(book.openedIds, [])
  var names = copyNameMap(book.openedNames)
  var lost = asPairs(book.lostOpenedPairs)
  for (var i = 0; i < list.length; i++) {
    var pairId = list[i].id
    var pairName = String(list[i].name || "")
    if (opened.indexOf(pairId) === -1) opened.push(pairId)
    var previous = names[pairId]
    if (previous !== undefined && String(previous || "") !== ""
        && !samePair({ id: pairId, name: String(previous || "") },
          pairId, pairName))
      lost = lostAdd(lost, pairId, String(previous))
    if (pairName !== "" || previous === undefined)
      names[pairId] = pairName
    // A confirmed open is not a lost pair any more.
    if (pairName !== "") lost = lostWithout(lost, pairId, pairName)
  }
  return bookWith(book, book.knownIds, book.knownNames, opened, names, book.ready,
    book.parkedNames, lost, withoutPairs(book.uncertainPairs, list),
    book.pendingMutes)
}

// Record an unmute decision. The name is kept with the id so a later close can
// prove the id still belongs to that node. An id already recorded under
// another name keeps the earlier open as a lost target, and only an exact
// id+name pair clears an uncertain open.
function bookOpen(book, entries, ids) {
  var opened = unionIds(book.openedIds, ids)
  var names = copyNameMap(book.openedNames)
  var lost = asPairs(book.lostOpenedPairs)
  var wanted = unionIds(ids, [])
  var openedPairs = []
  for (var i = 0; i < wanted.length; i++) {
    var entry = liveEntry(entries, wanted[i])
    if (!entry) continue
    var nextName = String(entry.name || "")
    var previous = names[wanted[i]]
    if (previous !== undefined && String(previous || "") !== ""
        && !samePair({ id: wanted[i], name: String(previous || "") },
          wanted[i], nextName))
      lost = lostAdd(lost, wanted[i], String(previous))
    names[wanted[i]] = nextName
    if (nextName !== "") lost = lostWithout(lost, wanted[i], nextName)
    openedPairs.push({ id: wanted[i], name: nextName })
  }
  return bookWith(book, book.knownIds, book.knownNames, opened, names, book.ready,
    book.parkedNames, lost,
    withoutPairs(book.uncertainPairs, openedPairs), book.pendingMutes)
}

// Park the opened record to the ids whose node is still the same live node.
// Liveness is node based, not membership based: a narrower listing must never
// make a close forget something HoldMic opened. A name whose node went is kept
// as a { id, name } lost target so a reconnect with a new id is still muted at
// the next close (L2). An empty view proves nothing (it is what a PipeWire
// restart or a not-yet-loaded node list looks like), so the record is left
// alone then; a populated view is authoritative. Only a close or a mute or
// unmute result prunes: a device or default event may see a partial view, and
// moving entries out of the record on that view is what reopens a mic (M1).
function bookPrune(book, live) {
  if (!Array.isArray(live) || live.length === 0) return book
  var ids = []
  var names = {}
  var lost = asPairs(book.lostOpenedPairs)
  for (var i = 0; i < book.openedIds.length; i++) {
    var id = book.openedIds[i]
    var name = book.openedNames[id]
    if (!entryLive(live, id, name)) {
      lost = lostAdd(lost, id, name)
      continue
    }
    ids.push(id)
    names[id] = name
  }
  // An uncertain open is pruned by the same rule: only a node still carrying
  // the name the unmute was sent for may keep it. A name whose node has gone
  // becomes a lost close target, so a reconnect is adopted and muted at close.
  var uncertain = []
  var pending = asPairs(book.uncertainPairs)
  for (var u = 0; u < pending.length; u++) {
    var pair = pending[u]
    if (entryLive(live, pair.id, pair.name)) {
      uncertain.push(pair)
      continue
    }
    lost = lostAdd(lost, pair.id, pair.name)
  }
  return bookWith(book, book.knownIds, book.knownNames,
    unionIds(ids, []), names, book.ready, book.parkedNames, lost, uncertain,
    book.pendingMutes)
}

// An opened input that went away and came back under the same id and name:
// record it under that id without unmuting it, so the next close still mutes
// it (L2). Both fields must match the lost pair; a same-name source that was
// never opened is not adopted, and only that one lost entry is consumed.
function bookAdoptLost(book, entries) {
  var lost = asPairs(book.lostOpenedPairs)
  var ids = []
  var list = Array.isArray(entries) ? entries : []
  for (var i = 0; i < list.length; i++) {
    var entry = list[i]
    if (!entry) continue
    var name = String(entry.name || "")
    var id = Number(entry.id)
    if (!(id > 0) || Math.floor(id) !== id) continue
    if (!lostHas(lost, id, name)) continue
    // PipeWire reuses object ids, so an id alone says nothing about whether
    // this is the node that went away; an id and name that match the lost
    // pair is the source HoldMic opened. A record for a different source on
    // the same reused id does not own this id: bookOpen moves that earlier
    // name to lost and records this pair. A stale pair cannot leak into a
    // later session because the press clears lostOpenedPairs.
    var openedName = String(book.openedNames[id] || "")
    var sameOpened = book.openedIds.indexOf(id) !== -1
      && samePair({ id: id, name: openedName }, id, name)
    if (!sameOpened) ids.push(id)
    lost = lostWithout(lost, id, name)
  }
  var next = book
  if (ids.length > 0) next = bookOpen(next, entries, ids)
  return bookWith(next, next.knownIds, next.knownNames, next.openedIds,
    next.openedNames, next.ready, next.parkedNames, next.lostOpenedPairs,
    next.uncertainPairs, next.pendingMutes)
}

// A toggle press snapshots the inputs that exist now and closes the hotplug
// guard until the open has run. The opened record is kept until a mute
// confirms, never reset here. A new press forgets what it parked and what it
// lost: neither is a target of this gesture. A pending idle mute survives,
// because its last mute failed and a press does not prove it landed (L1).
function bookTogglePress(book, entries) {
  var ident = identityOf(entries)
  return bookWith(book, ident.ids, ident.names,
    unionIds(book.openedIds, []), copyNameMap(book.openedNames), false,
    [], [], book.uncertainPairs, book.pendingMutes)
}

// A push-to-talk press starts a new gesture just as a toggle press does: a
// name lost in an earlier one is not a close target of this release (L1). A
// pending idle mute is not that kind of lost name: it stays until a mute of it
// confirms (L1).
function bookClearLost(book) {
  if (asPairs(book.lostOpenedPairs).length === 0) return book
  return bookWith(book, book.knownIds, book.knownNames, book.openedIds,
    book.openedNames, book.ready, book.parkedNames, [], book.uncertainPairs,
    book.pendingMutes)
}

function bookMarkReady(book) {
  if (book.ready === true) return book
  return bookWith(book, book.knownIds, book.knownNames,
    book.openedIds, book.openedNames, true, book.parkedNames,
    book.lostOpenedPairs, book.uncertainPairs, book.pendingMutes)
}

// A device change while toggle is on: the snapshot grows by every input that
// is seen, whatever the target, and a genuinely new input is opened only when
// every input is a target. While the toggle-on open is still running the book
// is left alone, so a device that appears in that window is opened after it.
// The live view is not trusted here: a partial view during a PipeWire restart
// is not proof that an opened input went, so the record is only pruned at a
// close or a mute or unmute result (M1).
function bookAfterDevice(book, entries, live, mode, toggleOn, target) {
  var still = { book: book, openIds: [], openPairs: [] }
  if (!toggleOpenNeeded(mode, toggleOn) || book.ready !== true) return still
  var next = bookAdoptLost(book, entries)
  var fresh = freshInputs(next.knownIds, next.knownNames, entries)
  var ident = identityMerge(next.knownIds, next.knownNames, entries)
  next = bookWith(next, ident.ids, ident.names,
    next.openedIds, next.openedNames, true, next.parkedNames,
    next.lostOpenedPairs, next.uncertainPairs, next.pendingMutes)
  // The open carries the pairs it means to open; the record gains them only
  // when the unmute confirms (rule 3).
  var openIds = target === "allInputs" ? inputIds(fresh) : []
  var openPairs = namedPairs(openIds, entries, next.openedNames)
  return { book: next, openIds: openIds, openPairs: openPairs }
}

// A default-source change while toggle is on. With every input as target it is
// an ordinary device change. With the default as target the former default is
// muted (it is not the target any more) and stays in the record until that
// mute confirms. A routing change is not a request to talk: a default that is
// live joins the record so a later close still covers it, and a default that is
// muted keeps its mute, whether it was already known or not (M2). Only a name
// HoldMic itself parked with a forced mute reopens on the way back (L1). Like a
// device change, it does not prune the record against a view that may be
// partial (M1).
function bookAfterDefault(book, entries, live, oldId, oldName, newId, mode, toggleOn, target) {
  var still = { book: book, openIds: [], openPairs: [], muteIds: [], mutePairs: [],
    parkMute: false }
  var newNum = Number(newId)
  if (!(isFinite(newNum) && newNum > 0 && Math.floor(newNum) === newNum)) return still
  if (!toggleOpenNeeded(mode, toggleOn) || book.ready !== true) return still
  var next = bookAdoptLost(book, entries)
  var knownIds = next.knownIds
  var knownNames = next.knownNames
  var fresh = freshInputs(knownIds, knownNames, entries)
  var ident = identityMerge(knownIds, knownNames, entries)
  next = bookWith(next, ident.ids, ident.names,
    next.openedIds, next.openedNames, true, next.parkedNames,
    next.lostOpenedPairs, next.uncertainPairs, next.pendingMutes)
  var open = []
  var mute = []
  var parkMute = false
  if (target === "defaultInput") {
    var entry = liveEntry(entries, newNum) || { id: newNum, name: "" }
    var entryName = String(entry.name || "")
    var parkedPairs = asPairs(next.parkedNames)
    var parkedIndex = -1
    for (var pk = 0; pk < parkedPairs.length; pk++)
      if (samePair(parkedPairs[pk], newNum, entryName)) {
        parkedIndex = pk
        break
      }
    var isParked = entryName !== "" && parkedIndex !== -1
    if (isParked) {
      // A former default HoldMic muted comes back when it is the target
      // again, even if a lost/reconnected record already holds its new id.
      open = [newNum]
      var parkedLeft = []
      for (var q = 0; q < parkedPairs.length; q++)
        if (q !== parkedIndex) parkedLeft.push(parkedPairs[q])
      next = bookWith(next, next.knownIds, next.knownNames,
        next.openedIds, next.openedNames, next.ready,
        parkedLeft, next.lostOpenedPairs,
        next.uncertainPairs, next.pendingMutes)
    } else {
      var openedName = String(next.openedNames[newNum] || "")
      var sameOpened = next.openedIds.indexOf(newNum) !== -1
        && samePair({ id: newNum, name: openedName }, newNum, entryName)
      if (!sameOpened && entryName !== "") {
        if (entry.muted !== true) {
          // Live when it became the target: it joins the record without an
          // unmute, so a later close still covers it. A record for another
          // source on the same reused id is not this default.
          next = bookOpen(next, entries, [newNum])
        }
      }
      // A muted default is left exactly as it is. Its mute is not HoldMic's
      // unless the name is parked, so neither the node event nor the default
      // change may open it: the same plug must not open on signal order (M2).
    }
    var oldNum = Number(oldId)
    if (oldNum > 0 && oldNum !== newNum && entryLive(live, oldNum, oldName)) {
      mute = [oldNum]
      // Park only a former default that HoldMic actually took live. One that
      // was already muted outside must stay muted on the way back.
      var oldEntry = liveEntry(entries, oldNum)
      parkMute = oldEntry !== null && oldEntry.muted !== true
    }
  } else {
    open = inputIds(fresh)
  }
  // A decided open or mute is carried with the name it was decided for; the
  // record follows only once the script confirms (rule 3).
  var openPairs = namedPairs(open, entries, next.openedNames)
  var muteNames = copyNameMap(next.openedNames)
  if (String(oldName || "") !== "") muteNames[Number(oldId)] = String(oldName)
  var mutePairs = namedPairs(mute, entries, muteNames)
  return { book: next, openIds: open, openPairs: openPairs, muteIds: mute,
    mutePairs: mutePairs, parkMute: parkMute }
}

// The one close: every live input when all inputs are the target, otherwise
// the default, plus every id the session still has open, plus every uncertain
// open (an unmute that may have landed), every lost close target and every
// pending idle mute the view can name. The record is pruned for what comes
// next, but the plan is built from the record as it was: a mode or target
// change must mute everything this session opened or attempted even when the
// live view has lost part of it for a moment, as it does during a PipeWire
// restart (D3).
//
// ownOnly is the idle close: with no toggle on, no key held and no release
// pending, target membership is not HoldMic's. It would mute an input the user
// unmuted by hand and HoldMic never opened, so the plan is built from the
// record, the pending mutes and the caller's in-flight opens alone (L1).
//
// A target by membership is named from the live view, which is the source that
// is there now. Everything else is named from the record, never from the view:
// an id that PipeWire reused for a stranger must not be renamed and muted
// (M2). resolveTargets then follows the recorded name to the source's id now,
// keeps an id the view lacks for the in-script check to prove (M1), or drops
// an id the view carries under another name. A recorded and an attempted pair
// can share an id under different names, so the plan keeps both and lets the
// name resolve decide; resolveTargets and the script keep one change per id,
// the membership target first.
function bookClose(book, entries, live, target, defaultId, ownOnly) {
  var next = bookPrune(book, live)
  var ids = ownOnly === true ? []
    : (target === "defaultInput" ? unionIds([defaultId], []) : inputIds(entries))
  var membership = namedPairs(ids, entries, {})
  var recorded = []
  for (var i = 0; i < book.openedIds.length; i++) {
    var id = book.openedIds[i]
    recorded.push({ id: id, name: String(book.openedNames[id] || "") })
  }
  // A pending idle mute is HoldMic's own: it was left by a close, a release,
  // a forced former default or an earlier flush, so this close owes it a mute
  // too. The fresh view names the id it carries now (L3).
  var pendingPlan = pendingIdlePairs(next.pendingMutes, entries)
  next = bookWith(next, next.knownIds, next.knownNames, next.openedIds,
    next.openedNames, next.ready, next.parkedNames, next.lostOpenedPairs,
    next.uncertainPairs, pendingPlan.pending)
  var plan = unionPairs(membership, unionPairs(recorded,
    unionPairs(asPairs(book.uncertainPairs), asPairs(book.lostOpenedPairs))))
  plan = unionPairs(plan, pendingPlan.pairs)
  return { book: next, ids: pairIds(plan), pairs: plan }
}

// A confirmed mute only clears the record entry it was sent for: same id and
// same name. An id that now names a different source is not the entry that was
// muted, and a mute redirected to a reconnected mic clears that mic instead.
function muteConfirmed(wanted, ok, id, name) {
  if (ok.indexOf(id) === -1) return false
  return hasPair(wanted, id, name)
}

// A mute result, per id: a confirmed ok (name path) or verified (post-wpctl
// id/name/mute check) id leaves the record, a vanished one leaves too, and a
// failed or unverified fallback id that is still live stays so the next close
// tries again; an unverified fallback safety mute never clears the opened,
// uncertain or pending record. One failure does not throw away the rest. A
// confirmed forced mute
// parks its name: HoldMic muted that former default, so the way back opens it
// (L1). A failed mute whose node the view cannot show is kept as a pending
// idle mute only for an action that says it owns that mute (pend): a close, a
// release, a forced former default or the flush. An idle enforcement mute is
// re-derived from the current intent next time, so it never leaves one (L2).
function bookAfterMute(book, live, targets, result, park, pend, origins) {
  var wanted = asPairs(targets)
  // One script change per id: the first pair for an id is the one that was
  // sent, so a confirmation and every record clear below match that exact
  // pair, never a same-id sibling.
  var sentPairs = uniquePairs(wanted)
  var ok = result && Array.isArray(result.ok) ? result.ok : []
  var verified = result && Array.isArray(result.verified) ? result.verified : []
  var confirmed = unionIds(ok.concat(verified), [])
  // Same rule as bookPrune: an empty view cannot prove a node went, so a
  // failed entry stays in the record for the next close instead of being lost.
  var viewKnown = Array.isArray(live) && live.length > 0
  var nextIds = []
  var names = {}
  var lost = asPairs(book.lostOpenedPairs)
  var pendingMutes = asPairs(book.pendingMutes)
  var parked = asPairs(book.parkedNames)
  for (var i = 0; i < book.openedIds.length; i++) {
    var id = book.openedIds[i]
    var name = book.openedNames[id]
    var isConfirmed = muteConfirmed(sentPairs, confirmed, id, name)
    if (isConfirmed) {
      if (park === true && name !== "") parked = parkedAdd(parked, id, name)
      continue
    }
    if (!entryLive(live, id, name)) {
      if (viewKnown) {
        lost = lostAdd(lost, id, name)
        continue
      }
    }
    nextIds.push(id)
    names[id] = name
  }
  // An uncertain open this mute confirmed is no longer open. One whose node
  // has gone becomes a lost close target like an opened entry; one still live
  // stays until a later mute confirms it.
  var uncertain = []
  var pending = asPairs(book.uncertainPairs)
  for (var u = 0; u < pending.length; u++) {
    var pendingPair = pending[u]
    if (muteConfirmed(sentPairs, confirmed, pendingPair.id, pendingPair.name)) continue
    if (!entryLive(live, pendingPair.id, pendingPair.name) && viewKnown) {
      lost = lostAdd(lost, pendingPair.id, pendingPair.name)
      continue
    }
    uncertain.push(pendingPair)
  }
  // A lost name this mute confirmed is no longer a close target (L1): the
  // mute may have followed the name to a reconnected id, which is the same
  // mic and was closed by this gesture.
  for (var w = 0; w < sentPairs.length; w++)
    if (confirmed.indexOf(sentPairs[w].id) !== -1 && sentPairs[w].name !== "")
      lost = lostWithout(lost, sentPairs[w].id, sentPairs[w].name)
  // A pending idle mute leaves when a mute of it confirms: that is the only
  // proof the pair is closed, so a press cannot clear it and a name missing
  // from a partial view cannot either (L1).
  for (var p = 0; p < sentPairs.length; p++)
    if (confirmed.indexOf(sentPairs[p].id) !== -1 && sentPairs[p].name !== "")
      pendingMutes = lostWithout(pendingMutes, sentPairs[p].id, sentPairs[p].name)
  // A mute that followed a name to a reconnected id clears only the lost or
  // pending pair it resolved from, carried beside the sent pair by
  // resolveTargets. A same-name sibling for another id stays owed.
  var originList = Array.isArray(origins) ? origins : []
  for (var o = 0; o < originList.length; o++) {
    var mapped = originList[o]
    if (!mapped || confirmed.indexOf(mapped.id) === -1) continue
    var mappedName = String(mapped.name || "")
    if (!hasPair(sentPairs, mapped.id, mappedName)) continue
    lost = lostWithout(lost, mapped.fromId, mapped.fromName)
    pendingMutes = lostWithout(pendingMutes, mapped.fromId, mapped.fromName)
  }
  // A close or release mute that failed for a pair the view does not show is
  // kept as a pending idle mute: no live id retries it, and the next device
  // change while idle looks the recorded name up again (L1). A pair the view
  // still shows keeps the normal per-id retry instead. Enforcement never adds
  // one: its targets follow the current target, not a mute that was owed at
  // an old one (L2).
  if (pend === true) {
    for (var f = 0; f < sentPairs.length; f++) {
      var failPair = sentPairs[f]
      if (failPair.name === "" || confirmed.indexOf(failPair.id) !== -1) continue
      if (entryLive(live, failPair.id, failPair.name)) continue
      pendingMutes = pendingAdd(pendingMutes, failPair.id, failPair.name)
    }
  }
  if (park === true) {
    for (var n = 0; n < sentPairs.length; n++) {
      var mutedId = sentPairs[n].id
      if (confirmed.indexOf(mutedId) === -1) continue
      var parkedName = String(sentPairs[n].name || book.openedNames[mutedId] || "")
      if (parkedName !== "" && mutedId > 0)
        parked = parkedAdd(parked, mutedId, parkedName)
    }
  }
  return bookWith(book, book.knownIds, book.knownNames,
    unionIds(nextIds, []), names, book.ready, parked, lost, uncertain,
    pendingMutes)
}

// A confirmed pair is recorded as opened under the exact id and name it was
// sent for. A pair that failed or timed out may still have landed, so it is
// kept as an uncertain open while the same node carries that name: a close
// mutes it, but it is never counted as ownership. A confirmed pair drops any
// uncertain entry for the same id.
function bookAfterUnmute(book, live, confirmed, uncertain) {
  var next = bookOpenPairs(bookPrune(book, live), confirmed)
  return bookAddUncertain(next, live, uncertain)
}

// Keep failed open pairs as uncertain while the node still carries the name
// the unmute was sent for. A pair whose node has gone becomes a lost close
// target, so a reconnect is adopted and muted at the next close. An unnamed
// pair is no identity (L5) and is not tracked.
function bookAddUncertain(book, live, pairs) {
  var list = asPairs(pairs)
  if (list.length === 0) return book
  var kept = asPairs(book.uncertainPairs)
  var lost = asPairs(book.lostOpenedPairs)
  for (var i = 0; i < list.length; i++) {
    var pair = list[i]
    if (pair.name === "") continue
    if (entryLive(live, pair.id, pair.name)) {
      kept = unionPairs(kept, [pair])
      continue
    }
    lost = lostAdd(lost, pair.id, pair.name)
  }
  return bookWith(book, book.knownIds, book.knownNames, book.openedIds,
    book.openedNames, book.ready, book.parkedNames, lost, kept,
    book.pendingMutes)
}

// Membership plus opened ids that are still live nodes. A mute failure on a
// source the listing has not caught up with still counts as a real input.
function settleEntries(entries, book, live) {
  var out = []
  var seen = []
  var list = Array.isArray(entries) ? entries : []
  for (var i = 0; i < list.length; i++) {
    if (!list[i]) continue
    var id = Number(list[i].id)
    if (!(id > 0) || seen.indexOf(id) !== -1) continue
    seen.push(id)
    out.push(list[i])
  }
  for (var n = 0; n < book.openedIds.length; n++) {
    var openedId = book.openedIds[n]
    var openedName = book.openedNames[openedId]
    if (seen.indexOf(openedId) !== -1) continue
    if (!entryLive(live, openedId, openedName)) continue
    seen.push(openedId)
    out.push({ id: openedId, name: openedName })
  }
  // An uncertain open is still a live input for the purposes of a failure
  // report, even when the listing has collapsed.
  var pending = asPairs(book.uncertainPairs)
  for (var u = 0; u < pending.length; u++) {
    if (seen.indexOf(pending[u].id) !== -1) continue
    if (!entryLive(live, pending[u].id, pending[u].name)) continue
    seen.push(pending[u].id)
    out.push({ id: pending[u].id, name: pending[u].name })
  }
  return out
}

// Failed ids that are still real audio inputs. A vanished id is not a failure
// the user should hear about or a retry should chase.
function failedLiveIds(ids, result, entries) {
  var failed = result && Array.isArray(result.failed) ? result.failed : []
  var out = []
  for (var i = 0; i < failed.length; i++)
    if (liveEntry(entries, failed[i])) out.push(failed[i])
  return unionIds(out, [])
}

// The ids a close must try again. A failed mute and a skip both leave the
// input as it was, so the close is not done; the retry re-runs resolveTargets,
// which follows the name to the source's new id or drops it (M1). A vanished
// id is filtered out like any other non-live failure.
function muteRetryIds(ids, result, entries) {
  var failed = result && Array.isArray(result.failed) ? result.failed : []
  var skipped = result && Array.isArray(result.skipped) ? result.skipped : []
  var fallback = result && Array.isArray(result.fallback) ? result.fallback : []
  var live = failedLiveIds(ids, { ok: [], failed: failed.concat(skipped),
    skipped: [] }, entries)
  var wanted = unionIds(ids, [])
  var out = unionIds(live, [])
  for (var i = 0; i < fallback.length; i++) {
    var id = Number(fallback[i])
    if (wanted.indexOf(id) !== -1 && out.indexOf(id) === -1) out.push(id)
  }
  return out
}

function withoutIds(ids, remove) {
  var list = unionIds(ids, [])
  var drop = unionIds(remove, [])
  var out = []
  for (var i = 0; i < list.length; i++)
    if (drop.indexOf(list[i]) === -1) out.push(list[i])
  return out
}

// Ids present in both lists, in the first list's order.
function keepIds(ids, keep) {
  var list = unionIds(ids, [])
  var wanted = unionIds(keep, [])
  var out = []
  for (var i = 0; i < list.length; i++)
    if (wanted.indexOf(list[i]) !== -1) out.push(list[i])
  return out
}

// A forced former-default mute must not land on the input that is the default
// again by the time it runs (a flap A to B to A). The pair-aware guard keeps a
// forced pair unless both its id and name are the current default's: a
// different source that reused the old default's id is not the default, and
// its name may have reconnected at another id the mute must still reach.
function forceMutePairs(pairs, currentDefaultId, currentDefaultName, toggleOn) {
  var list = asPairs(pairs)
  if (toggleOn !== true) return list
  return withoutPair(list, currentDefaultId, currentDefaultName)
}

// Id-only form for callers that carry no source name (the legacy unit cases).
// The service uses forceMutePairs so a reused id on another source is kept.
function forceMuteIds(ids, currentDefaultId, toggleOn) {
  if (toggleOn !== true) return unionIds(ids, [])
  return withoutIds(ids, [currentDefaultId])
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
// ending in .monitor; it is skipped here. The Properties block carries
// object.id, the PipeWire node id the shell and wpctl use; Source #N itself is
// the pulse serial and does not always equal it. objectId is only present when
// the block carried one, so a fixture without Properties keeps its old shape
// and sourceIdentity falls back to the index.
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
    var objectId = /^\s*object\.id\s*=\s*"?([0-9]+)"?\s*$/.exec(line)
    if (objectId) {
      var objectNum = parseInt(objectId[1], 10)
      if (objectNum > 0) current.objectId = objectNum
      continue
    }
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
    var defNum = (def.id !== undefined && def.id !== null) ? Number(def.id) : 0
    var rowNum = (row.id !== undefined && row.id !== null) ? Number(row.id) : 0
    if (defNum > 0 || rowNum > 0)
      return defNum > 0 && rowNum > 0 && rowNum === defNum
        && samePair(row, defNum, def.name)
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

// The key a re-mute hold is kept under: source id plus name. An id alone can
// be reused for another source and a name alone can be shared by two, so
// neither alone identifies the input that is fighting its mute.
function remuteKey(id, name) {
  var num = Number(id)
  if (!isFinite(num) || num <= 0 || Math.floor(num) !== num) return ""
  return String(num) + ":" + String(name || "")
}

// NB-4: a backoff hold is per source identity, id plus name. An id whose hold
// has not expired is skipped, so a hotplugged same-name mic is muted while
// another one is fighting.
function mutableByHold(ids, names, holds, now) {
  var list = Array.isArray(ids) ? ids : []
  var t = Number(now)
  if (!isFinite(t)) t = 0
  var out = []
  for (var i = 0; i < list.length; i++) {
    var id = list[i]
    var name = names && names[id] !== undefined ? String(names[id]) : ""
    var key = remuteKey(id, name)
    var until = holds && key !== "" && holds[key] !== undefined
      ? Number(holds[key]) : 0
    if (!(isFinite(until) && until > t)) out.push(id)
  }
  return out
}

// The next idle check: 150 ms when any live target is free, otherwise the
// earliest per-source hold, capped at 30 s. targets are the live target rows
// (or { id, name } pairs) so the hold key is built from the same id and name.
function nextRemuteWait(targets, holds, now) {
  var base = 150
  var list = Array.isArray(targets) ? targets : []
  var t = Number(now)
  if (!isFinite(t)) t = 0
  var earliest = 0
  var anyFree = false
  for (var i = 0; i < list.length; i++) {
    var item = list[i]
    if (!item || typeof item !== "object") continue
    var key = remuteKey(item.id, item.name)
    if (key === "") continue
    var until = holds && holds[key] !== undefined ? Number(holds[key]) : 0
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

// A source name pactl can address unambiguously. PipeWire source names start
// with a letter, underscore or dot; anything else has no reliable identity for
// an unmute. pactl parses a leading integer with strtol base 0, so "42",
// "+43", " 43", "43abc", "0x2b" and "043" all resolve as source indexes.
// Names starting with @ are reserved tokens (@DEFAULT_SOURCE@ and friends), a
// leading # is the other index form, and a leading dash looks like an option.
// Those are refused rather than guessed, and the unmute is reported as skip.
function isAddressableSourceName(name) {
  var text = name === undefined || name === null ? "" : String(name)
  if (!/^[A-Za-z_.]/.test(text)) return false
  if (text.indexOf(String.fromCharCode(0)) !== -1) return false
  return true
}

// One shell command changes every target, so a PTT press or release costs a
// single shell start. Each target reaches the shell as a positional id/name
// pair, never interpolated into the script text, so a node name cannot inject
// a command. Names are validated inside the shell with the same rules as
// isAddressableSourceName.
//
// The direction decides the command, and the asymmetry is deliberate:
// - An unmute is only ever sent by source name through pipewire-pulse:
//   `pactl set-source-mute <name> 0` resolves the name inside the server in
//   the same call that changes it. There is no inspect step and no numeric id
//   in the unmute path. A source with no usable name (empty, a name pactl
//   would read as an index, a reserved @TOKEN@, or any name not starting with
//   a letter, underscore or dot) has no identity: it prints "skip <id>" and
//   runs no command at all. A failed pactl call prints
//   "fail <id>"; unmute never falls back to wpctl. If PipeWire reassigns the
//   id, the name still addresses the source it was decided for, and a
//   replacement holding the old id is never touched.
// - A mute is fail-safe. It goes by name through pactl first, but when the
//   name is unusable, ambiguous (two live sources share it), pactl is
//   missing, or pactl fails, it falls back to `wpctl set-mute <id> 1`.
//   Muting is the safe direction and a microphone must not stay live because
//   pactl is broken. After a fallback mute the script verifies in the same
//   call, after the mute, that the id still carries the expected name and is
//   muted (wpctl inspect and get-volume). A verified fallback prints
//   "verified <id>"; it confirms the mute without name-only proof. A
//   fallback that cannot be verified (reused or vanished id, unnamed pair)
//   prints "fallback <id>": the safety mute happened, but the named source
//   was not proven muted. An ambiguous pair reaches the shell with its real
//   name and an id mode from muteArgv, so an unmute skips it and a mute takes
//   the id fallback and post-mute verification on its own id.
//
// Each target prints one result line keyed by id: "ok <id>", "skip <id>",
// "fail <id>", "fallback <id>" or "verified <id>". A shell that exits 0 is
// not proof that every source changed; only "ok <id>" (name-confirmed) and
// "verified <id>" (id/name/mute-confirmed after wpctl) are confirmed. timeout
// kills a command stuck on a stalled PipeWire so it cannot land later;
// muteCommand wraps the whole script in its own timeout, and the C locale
// keeps any output stable. A mute never skips: it reaches the source by name
// (ok), verifies an id fallback (verified), falls back unconfirmed, or fails
// for a retry (fail).
function muteScript(pairs, muted) {
  var clean = uniquePairs(pairs)
  if (clean.length === 0) return ""
  var unmute = muted !== true
  var script = "export LC_ALL=C\n"
    + "status=0\n"
  script += "hm_ids() {\n"
    + "  HOLD_NAME=\"$1\" timeout -s KILL 2 pactl list short sources 2>/dev/null | HOLD_NAME=\"$1\" awk -F'\\t' '$2 == ENVIRON[\"HOLD_NAME\"] && tolower($2) !~ /[.]monitor$/ && tolower($2) !~ /^monitor of / { print $1 }'\n"
    + "}\n"
    + "hm_count() {\n"
    + "  printf '%s' \"$1\" | awk 'NF { n += 1 } END { print n + 0 }'\n"
    + "}\n"
  if (unmute) {
    script += "hm_mute_ids() {\n"
      + "  HOLD_NAME=\"$1\" timeout -s KILL 2 pactl list sources 2>/dev/null | HOLD_NAME=\"$1\" awk '\n"
      + "    function emit() {\n"
      + "      if (name == ENVIRON[\"HOLD_NAME\"] && !monitor && tolower(name) !~ /[.]monitor$/ && tolower(name) !~ /^monitor of /)\n"
      + "        print (oid == \"\" ? idx : oid)\n"
      + "    }\n"
      + "    /^Source #[0-9]+/ { emit(); h = $0; sub(/^Source #[ \\t]*/, \"\", h); idx = h + 0; name = \"\"; oid = \"\"; monitor = 0; next }\n"
      + "    /^[ \\t]*Name:/ { line = $0; sub(/^[ \\t]*Name:[ \\t]*/, \"\", line); sub(/[ \\t]*$/, \"\", line); name = line; next }\n"
      + "    /^[ \\t]*Monitor of Sink:/ { line = $0; sub(/^[ \\t]*Monitor of Sink:[ \\t]*/, \"\", line); sub(/[ \\t]*$/, \"\", line); if (tolower(line) != \"n/a\") monitor = 1; next }\n"
      + "    /^[ \\t]*object[.]id = \"[0-9]+\"[ \\t]*$/ { line = $0; sub(/^[ \\t]*object[.]id = \"/, \"\", line); sub(/\"[ \\t]*$/, \"\", line); oid = line; next }\n"
      + "    END { emit() }\n"
      + "  '\n"
      + "}\n"
      + "hm_mute() {\n"
      + "  timeout -s KILL 2 wpctl set-mute \"$1\" 1 || return 1\n"
      + "  inspected=$(timeout -s KILL 1 wpctl inspect \"$1\" 2>/dev/null)\n"
      + "  identity=none\n"
      + "  if [ -n \"$inspected\" ]; then\n"
      + "    identity=$(printf '%s\\n' \"$inspected\" | HOLD_NAME=\"$2\" awk '"
      + "$0 ~ /^[ \\t*]*node[.]name = \"/ { line = $0;"
      + " sub(/^[ \\t*]*node[.]name = \"/, \"\", line);"
      + " sub(/\"[ ]*$/, \"\", line);"
      + " print (line == ENVIRON[\"HOLD_NAME\"] ? \"same\" : \"other\");"
      + " seen = 1; exit }"
      + " END { if (!seen) print \"none\" }')\n"
      + "  fi\n"
      + "  volume=$(timeout -s KILL 1 wpctl get-volume \"$1\" 2>/dev/null)\n"
      + "  muted_state=0\n"
      + "  case \"$volume\" in\n"
      + "    *\"[MUTED]\"*) muted_state=1 ;;\n"
      + "  esac\n"
      + "  [ \"$identity\" = same ] && [ \"$muted_state\" = 1 ]\n"
      + "}\n"
  }
  script += "while [ $# -gt 0 ]; do\n"
    + "  id=$1\n"
    + "  name=$2\n"
    + "  mode=$3\n"
    + "  shift 3\n"
  if (unmute) {
    script += "  case \"$name\" in\n"
      + "    [A-Za-z_.]*)\n"
      + "      ;;\n"
      + "    *)\n"
      + "      echo \"skip $id\"\n"
      + "      continue\n"
      + "      ;;\n"
      + "  esac\n"
      + "  if [ \"$mode\" != name ]; then\n"
      + "    echo \"skip $id\"\n"
      + "    continue\n"
      + "  fi\n"
      + "  ids=$(hm_ids \"$name\")\n"
      + "  count=$(hm_count \"$ids\")\n"
      + "  if [ \"$count\" != 1 ]; then\n"
      + "    echo \"skip $id\"\n"
      + "    continue\n"
      + "  fi\n"
      + "  if timeout -s KILL 2 pactl set-source-mute \"$name\" 0; then\n"
      + "    after_ids=$(hm_ids \"$name\")\n"
      + "    after=$(hm_count \"$after_ids\")\n"
      + "    if [ \"$after\" = 1 ]; then\n"
      + "      echo \"ok $id\"\n"
      + "    else\n"
      + "      if [ \"$after\" -gt 1 ] 2>/dev/null; then\n"
      + "        cleanup=0\n"
      + "        overflow=\"\"\n"
      + "        for sid in $(hm_mute_ids \"$name\"); do\n"
      + "          if [ \"$cleanup\" -lt 3 ]; then\n"
      + "            cleanup=$((cleanup + 1))\n"
      + "            if ! hm_mute \"$sid\" \"$name\"; then\n"
      + "              echo \"unmute cleanup could not verify mute of $sid\" >&2\n"
      + "            fi\n"
      + "          else\n"
      + "            overflow=\"$overflow $sid\"\n"
      + "          fi\n"
      + "        done\n"
      + "        if [ -n \"$overflow\" ]; then\n"
      + "          for sid in $overflow; do\n"
      + "            ( timeout -s KILL 2 wpctl set-mute \"$sid\" 1 || echo \"unmute cleanup could not mute $sid\" >&2 ) &\n"
      + "          done\n"
      + "          wait\n"
      + "        fi\n"
      + "      else\n"
      + "        hm_mute \"$id\" \"$name\" >/dev/null 2>&1 || true\n"
      + "      fi\n"
      + "      echo \"fail $id\"\n"
      + "      status=1\n"
      + "    fi\n"
      + "  else\n"
      + "    echo \"fail $id\"\n"
      + "    status=1\n"
      + "  fi\n"
  } else {
    script += "  addressable=0\n"
      + "  case \"$name\" in\n"
      + "    [A-Za-z_.]*) addressable=1 ;;\n"
      + "  esac\n"
      + "  if [ \"$mode\" = name ] && [ \"$addressable\" = 1 ]"
      + " && [ \"$(hm_count \"$(hm_ids \"$name\")\")\" = 1 ]"
      + " && timeout -s KILL 2 pactl set-source-mute \"$name\" 1; then\n"
      + "    echo \"ok $id\"\n"
      + "    continue\n"
      + "  fi\n"
      + "  if timeout -s KILL 2 wpctl set-mute \"$id\" 1; then\n"
      + "    verified=0\n"
      + "    if [ -n \"$name\" ]; then\n"
      + "      inspected=$(timeout -s KILL 1 wpctl inspect \"$id\" 2>/dev/null)\n"
      + "      identity=none\n"
      + "      if [ -n \"$inspected\" ]; then\n"
      + "        identity=$(printf '%s\\n' \"$inspected\" | HOLD_NAME=\"$name\" awk '"
      + "$0 ~ /^[ \\t*]*node[.]name = \"/ { line = $0;"
      + " sub(/^[ \\t*]*node[.]name = \"/, \"\", line);"
      + " sub(/\"[ ]*$/, \"\", line);"
      + " print (line == ENVIRON[\"HOLD_NAME\"] ? \"same\" : \"other\");"
      + " seen = 1; exit }"
      + " END { if (!seen) print \"none\" }')\n"
      + "      fi\n"
      + "      volume=$(timeout -s KILL 1 wpctl get-volume \"$id\" 2>/dev/null)\n"
      + "      muted_state=0\n"
      + "      case \"$volume\" in\n"
      + "        *\"[MUTED]\"*) muted_state=1 ;;\n"
      + "      esac\n"
      + "      if [ \"$identity\" = same ] && [ \"$muted_state\" = 1 ]; then\n"
      + "        verified=1\n"
      + "      fi\n"
      + "    fi\n"
      + "    if [ \"$verified\" = 1 ]; then\n"
      + "      echo \"verified $id\"\n"
      + "    else\n"
      + "      echo \"fallback $id\"\n"
      + "    fi\n"
      + "  else\n"
      + "    echo \"fail $id\"\n"
      + "    status=1\n"
      + "  fi\n"
  }
  return script + "done\nexit $status"
}

// The positional arguments for a muteScript run: an argv[0] placeholder, then
// id/name/mode triples in the same order the script will read them. Names are
// arguments, never script text. Mode "name" uses the pactl name path; mode
// "id" skips the name path (ambiguous or non-addressable names), keeps the
// real name for the post-mute wpctl verification, and takes the id fallback.
function muteArgv(pairs) {
  var raw = Array.isArray(pairs) ? pairs : []
  var clean = []
  var seenIds = []
  for (var r = 0; r < raw.length; r++) {
    var value = raw[r]
    var pair = targetPair(value)
    if (!pair) continue
    if (seenIds.indexOf(pair.id) !== -1) continue
    seenIds.push(pair.id)
    clean.push({
      id: pair.id,
      name: pair.name,
      ambiguous: value && typeof value === "object" && value.ambiguous === true
    })
  }
  var counts = Object.create(null)
  for (var c = 0; c < clean.length; c++) {
    if (clean[c].name !== "")
      counts[clean[c].name] = (counts[clean[c].name] || 0) + 1
  }
  var out = ["holdmic"]
  for (var i = 0; i < clean.length; i++) {
    var name = clean[i].name
    var ambiguous = clean[i].ambiguous === true
      || (name !== "" && counts[name] > 1)
    var mode = (ambiguous || !isAddressableSourceName(name)) ? "id" : "name"
    out.push(String(clean[i].id))
    out.push(name)
    out.push(mode)
  }
  return out
}

// Worst-case budget per target in the script: 2 s hm_ids count check (name
// mode), 2 s pactl name attempt, then 2 s wpctl set-mute, 1 s inspect and
// 1 s get-volume verification. The name attempt can fail after its timeout and
// still fall through to the wpctl path, so the per-target budget is 8 s. The
// outer timeout adds a 2 s margin and any leading sleep, so a slow or stalled
// command can finish or be killed per call before the whole script is killed.
function muteTimeoutSeconds(pairs, delayMs) {
  var count = uniquePairs(pairs).length
  var delay = Number(delayMs)
  var delaySeconds = isFinite(delay) && delay > 0 ? delay / 1000 : 0
  return Math.ceil(2 + 8 * count + delaySeconds)
}

// The unmute branch counts sources before and after the pactl call (2 s each),
// lists object ids for a duplicate cleanup (2 s), verifies a safety mute of at
// most three duplicate ids (4 s each), and safety-mutes any further duplicate
// ids unverified in parallel (one 2 s call), so the cleanup is bounded and the
// overflow still ends muted. The mute budget is in muteTimeoutSeconds above.
function unmuteTimeoutSeconds(pairs, delayMs) {
  var count = uniquePairs(pairs).length
  var delay = Number(delayMs)
  var delaySeconds = isFinite(delay) && delay > 0 ? delay / 1000 : 0
  return Math.ceil(2 + 22 * count + delaySeconds)
}

// The argv for a muteScript run: a whole-script timeout derived from the
// target count and per-target budgets (never shorter than timeoutSeconds),
// `sh -c`, an optional leading sleep for the teardown rerun, then the
// positional id/name/mode args.
function muteCommand(script, pairs, timeoutSeconds, delayMs) {
  var limit = Number(timeoutSeconds)
  if (!isFinite(limit) || limit <= 0) limit = 3
  var derived = muteTimeoutSeconds(pairs, delayMs)
  if (derived > limit) limit = derived
  var delay = Number(delayMs)
  var prefix = isFinite(delay) && delay > 0 ? "sleep " + (delay / 1000) + "; " : ""
  var command = ["timeout", "-s", "KILL", String(Math.floor(limit)), "sh", "-c",
    prefix + script]
  var args = muteArgv(pairs)
  for (var i = 0; i < args.length; i++) command.push(args[i])
  return command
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

// A node the listing may admit as an input without a live audio object: an
// audio source node, or a node whose type is absent (the real shell leaves
// non-default sources untyped). A node whose type names another media class
// (Video, MIDI, a driver or sink) shares the PipeWire object id space but is
// never an audio input, so a stale listing state key must not admit it.
function isListedInputNode(node) {
  if (!node || node.isStream || node.isSink) return false
  if (node.audio) return true
  if (isUntypedSourceNode(node)) return true
  var type = node.type
  if (type === undefined || type === null) return true
  if (typeof type === "number") return type === 0
  return String(type).replace(/\s+/g, "") === ""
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

// Which requested ids the shell confirmed. An id with no "ok <id>" line
// failed, whatever the shell's overall exit code was.
// A skip line means an unmute had no usable source name (invalid or shared by
// two live sources), so no command ran at all. An unmute is not retried to
// that id (the caller keeps it as an uncertain open); a mute never skips.
// A fallback line means a wpctl safety mute succeeded by id, but the named
// source was not confirmed muted. A verified line means the wpctl fallback
// was followed by an inspect/get-volume check that proved the id still carries
// the expected name and is muted. ok, verified, skip, fallback and true fail
// are distinct keys.
function parseMuteResults(text, ids) {
  var wanted = Array.isArray(ids) ? ids : []
  var ok = []
  var skipped = []
  var fallback = []
  var verified = []
  var lines = String(text || "").split(/\r?\n/)
  for (var i = 0; i < lines.length; i++) {
    var line = lines[i]
    var match = /^ok\s+([0-9]+)\s*$/.exec(line)
    if (match) {
      var id = parseInt(match[1], 10)
      if (wanted.indexOf(id) !== -1 && ok.indexOf(id) === -1) ok.push(id)
      continue
    }
    var skip = /^skip\s+([0-9]+)\s*$/.exec(line)
    if (skip) {
      var skipId = parseInt(skip[1], 10)
      if (wanted.indexOf(skipId) !== -1 && skipped.indexOf(skipId) === -1)
        skipped.push(skipId)
      continue
    }
    var fb = /^fallback\s+([0-9]+)\s*$/.exec(line)
    if (fb) {
      var fallbackId = parseInt(fb[1], 10)
      if (wanted.indexOf(fallbackId) !== -1 && fallback.indexOf(fallbackId) === -1)
        fallback.push(fallbackId)
      continue
    }
    var ver = /^verified\s+([0-9]+)\s*$/.exec(line)
    if (!ver) continue
    var verifiedId = parseInt(ver[1], 10)
    if (wanted.indexOf(verifiedId) !== -1 && verified.indexOf(verifiedId) === -1)
      verified.push(verifiedId)
  }
  var failed = []
  for (var j = 0; j < wanted.length; j++)
    if (ok.indexOf(wanted[j]) === -1 && skipped.indexOf(wanted[j]) === -1
      && fallback.indexOf(wanted[j]) === -1
      && verified.indexOf(wanted[j]) === -1)
      failed.push(wanted[j])
  return { ok: ok, failed: failed, skipped: skipped, fallback: fallback,
    verified: verified }
}

// Published state after a command: a confirmed ok or verified id takes the
// intended value, a failed or unverified fallback id becomes null (unknown,
// which the widget counts as live). An unverified fallback mute did not prove
// the named source changed, so it must never publish the source as muted.
// The caller supplies the published key per id; the service passes each
// source's own id so two same-name sources never share a flag. Only ids in
// `keys` are published; typed nodes are left to their live audio.muted value.
function applyMuteResults(states, keys, ids, muted, result) {
  var next = Object.create(null)
  var changed = false
  if (states && typeof states === "object")
    for (var key in states) next[key] = states[key]
  var ok = result && Array.isArray(result.ok) ? result.ok : []
  var verified = result && Array.isArray(result.verified) ? result.verified : []
  var confirmed = unionIds(ok.concat(verified), [])
  var list = Array.isArray(ids) ? ids : []
  var byKey = Object.create(null)
  for (var i = 0; i < list.length; i++) {
    var id = list[i]
    var publish = keys ? keys[id] : null
    if (!publish) continue
    var text = String(publish)
    if (!Object.prototype.hasOwnProperty.call(byKey, text)) byKey[text] = true
    if (confirmed.indexOf(id) === -1) byKey[text] = false
    changed = true
  }
  for (var published in byKey)
    next[published] = byKey[published] === true ? muted === true : null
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
    audioInputs: audioInputs,
    liveNodes: liveNodes,
    inputIds: inputIds,
    identityOf: identityOf,
    identityMerge: identityMerge,
    inputKnown: inputKnown,
    freshInputs: freshInputs,
    emptyBook: emptyBook,
    toggleOpenIds: toggleOpenIds,
    openRetryPairs: openRetryPairs,
    bookOpen: bookOpen,
    bookOpenPairs: bookOpenPairs,
    bookPrune: bookPrune,
    bookTogglePress: bookTogglePress,
    bookClearLost: bookClearLost,
    pendingIdlePairs: pendingIdlePairs,
    bookAfterIdleDevice: bookAfterIdleDevice,
    bookAddPending: bookAddPending,
    bookMarkReady: bookMarkReady,
    bookAfterDevice: bookAfterDevice,
    bookAfterDefault: bookAfterDefault,
    bookClose: bookClose,
    bookAfterMute: bookAfterMute,
    bookAfterUnmute: bookAfterUnmute,
    bookAddUncertain: bookAddUncertain,
    settleEntries: settleEntries,
    failedLiveIds: failedLiveIds,
    muteRetryIds: muteRetryIds,
    namedPairs: namedPairs,
    asPairs: asPairs,
    pairIds: pairIds,
    uniquePairs: uniquePairs,
    pairSubset: pairSubset,
    unionPairs: unionPairs,
    withoutPairs: withoutPairs,
    resolveTargets: resolveTargets,
    mergeOrigins: mergeOrigins,
    staleIdPairs: staleIdPairs,
    withoutIds: withoutIds,
    keepIds: keepIds,
    forceMuteIds: forceMuteIds,
    forceMutePairs: forceMutePairs,
    samePair: samePair,
    hasPair: hasPair,
    withoutPair: withoutPair,
    releaseMutes: releaseMutes,
    modeLabel: modeLabel,
    displayState: displayState,
    openState: openState,
    finishedTap: finishedTap,
    liveIdsKey: liveIdsKey,
    mutableByHold: mutableByHold,
    nextRemuteWait: nextRemuteWait,
    remuteKey: remuteKey,
    remuteBackoffMs: remuteBackoffMs,
    remuteShouldWarn: remuteShouldWarn,
    intentValid: intentValid,
    settingsKey: settingsKey,
    intentChange: intentChange,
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
    sourceIdentity: sourceIdentity,
    sourceListingEntries: sourceListingEntries,
    sourceNameCounts: sourceNameCounts,
    isUntypedSourceNode: isUntypedSourceNode,
    isListedInputNode: isListedInputNode,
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
    isAddressableSourceName: isAddressableSourceName,
    muteScript: muteScript,
    muteArgv: muteArgv,
    muteCommand: muteCommand,
    muteTimeoutSeconds: muteTimeoutSeconds,
    unmuteTimeoutSeconds: unmuteTimeoutSeconds,
    parseMuteResults: parseMuteResults,
    applyMuteResults: applyMuteResults,
    bindScript: bindScript,
    unbindScript: unbindScript,
    luaString: luaString
  }
}
