# HoldMic for Omarchy

Install:

```sh
omarchy plugin add https://github.com/stovness/holdmic-omarchy --enable
```

It asks where on the bar to put the widget. The default is the right section.

The widget controls the [HoldMic](https://github.com/stovness/holdmic) app. If the HoldMic app is missing, the widget shows its install command with buttons to run it in a terminal or copy it.

Left click opens the popup. Middle click toggles push-to-talk.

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
