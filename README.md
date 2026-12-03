# Toplight

A notch for the top of your Windows screen, in the style of the iPhone X to 14. It stays small until you hover over it, then opens into a panel for music, AirPods, file sharing and recent copies.

## Closed

The closed notch shows the icon of the app that is playing, ringed by a circle that fills as the track goes on. Frequency bars move with the sound, and the clock sits on the right, next to a headphone icon when headphones are plugged in.

## Open

Hover over the notch and it opens into three cards:

- Now playing: the cover over a heavily blurred copy of itself, with title, artist and filled play, previous and next buttons. Works with Spotify, YouTube in a browser and any app that reports to Windows media controls.
- AirPods: a drawing of your model, the name of the last pair you connected, and left, right and case battery while they are connected.
- Blip: drop files on the card to send them with Blip.

Once you copy some text, a clipboard icon appears in the header. Click it to see your last five copies, then click one to copy it again. The list lives in memory only and skips anything a password manager marks as private.

Hovers fade in, buttons sink when you click them, and a new track slides into place.

## Settings

Right-click the tray icon to show or hide the notch, hide it during full-screen apps, start it with Windows, or pick a theme: auto, dark, light or blur.

## Lightweight

Written in Rust, with nothing else to install. It sleeps until something changes: about 0% CPU at rest and around 14 MB of memory. It makes no network requests of its own.

## Install

Download `toplight.exe` from Releases and run it. The file isn't signed, so SmartScreen warns you the first time: click "More info", then "Run anyway". Settings are stored in `%APPDATA%\Toplight`.

## Limits

- Noise cancellation can't be changed. Windows doesn't let apps open the Bluetooth channel AirPods use for it.
- In the blur theme, the notch is hidden from screenshots and screen sharing.
- Tested on Windows 11 only.
