# HoldMic for Omarchy

A bar widget for [HoldMic](https://github.com/stovness/holdmic): the pixel microphone mark with a popup for the live state, shortcuts and quick controls.

Left click opens the popup. Middle click toggles push-to-talk. The mark is red while muted, accent while the key is held, and the bar foreground while push-to-talk is off.

## Requirements

- Omarchy 4.x with the Quickshell shell.
- [HoldMic](https://github.com/stovness/holdmic) 0.1 or newer running with `holdmic` on your PATH.

## Install

```sh
omarchy plugin add https://github.com/stovness/holdmic-omarchy --enable
```

It asks where on the bar to put the widget. The default is the right section.

## Move it

```sh
omarchy plugin enable uk.stov.holdmic --section <left|center|right|...>
```

## Update

```sh
omarchy plugin update uk.stov.holdmic
```

## Remove

```sh
omarchy plugin remove uk.stov.holdmic
```

## Licence

MIT. See LICENSE.
