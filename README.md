# VIS-EMU

A beautiful frontend for 3DS emulation, by Vivid Ink Studios.

- Built on the open-source [Azahar](https://github.com/azahar-emu/azahar) core through the libretro API.
- Ships with **no** games, firmware, BIOS files, or encryption keys. The core is built with its built-in key blob **disabled**.
- You supply only content you legally own (decrypted). Our tests use free homebrew.
- Licensed GPL, like the core.

## Download (Windows, portable)

Open the **Releases** page, grab `VIS-EMU-windows.zip`, unzip it anywhere, and double-click `VIS-EMU.exe`.
No installer. Windows may show an "unknown publisher" screen the first time: **More info → Run anyway**.

## Status

Early. Works: load a file, two-screen video (software renderer), keyboard input.
Not yet: audio, touch, gamepad, game library, themes, settings, save states, macOS build.

## Layout

- `crates/libretro-host` – tiny libretro frontend in Rust (tested against a fake core)
- `src-tauri` + `ui` – the desktop app
- `.github/workflows` – builds the core, tests it on homebrew, builds the Windows app
