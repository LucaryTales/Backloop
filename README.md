# Backloop

[Français](README.fr.md)

A lightweight animated video wallpaper for Windows 11, written in Rust.

- One looping video per screen, decoded by the graphics card (Media Foundation and Direct3D 11).
- Drawn behind the desktop icons.
- Pauses on its own when a window is active, only in full screen (games, movies), or never.
- A screen hidden by a maximized window is always paused, and so is everything when the display is off or battery saver is on.
- Videos fill the screen without stretching (centred crop). Screens showing the same video share one decoder.
- About 160 MB of RAM for two 1080p screens, 0% CPU while paused.
- A single 360 KB exe with no dependencies.
- English and French, following the Windows language (can be changed in the menu).

## Install

1. Download `Backloop.zip` from the [latest release](../../releases/latest).
2. Unzip it and double-click `Install.bat`.

Backloop is copied to `%LOCALAPPDATA%\Programs\Backloop`, added to the Start menu and started with Windows.
No administrator rights needed.

To remove it, run `Uninstall.bat`. Your videos and settings are kept.

## Use

Click the Backloop icon in the notification area (bottom right of the taskbar). If you can't see it, open the **^** arrow next to the clock.

- **Main screen, Screen 2…**: the video for each screen. "Original Windows wallpaper" brings back your usual background.
- **Same video on all screens**: one video everywhere.
- **Other video on this PC…**: any video, copied into your library.
- **Auto pause**: when any window is active, only in full screen, or never.
- **Pause / Resume**, **Add videos**, **Start with Windows**, **Language**, **Quit**.

Launching `Backloop.exe` from the Start menu while it is running opens this menu.

Formats: mp4, mkv, webm, mov, wmv, avi, m4v (whatever Windows can play). A 1080p video uses less memory than a 4K one.

## Files

| What | Where |
|---|---|
| Program | `%LOCALAPPDATA%\Programs\Backloop\Backloop.exe` |
| Video library | `Videos\Backloop` |
| Settings | `%APPDATA%\Backloop\config.txt` |

## Build

```
cargo build --release
```

The exe is in `target\release\Backloop.exe`. For a release, copy it into `installer\` and zip that folder.

Then run `target\release\Backloop.exe --embed-icon installer\Backloop.exe` to put the icon inside the copy (no extra tool needed).
