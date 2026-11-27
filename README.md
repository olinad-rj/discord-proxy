[English](README.md) | [Português (BR)](README.pt-BR.md)

# Discord Proxy

A lightweight (~600 KB) standalone Windows launcher written in pure Rust (`std` only, zero external dependencies). **Main goal:** unlock **region-restricted features** on Discord without keeping a VPN or proxy running permanently.

## How It Works

1. You select the proxy type (**HTTP** or **SOCKS5**) and enter `host:port` (default: `103.237.102.191:11111`).
2. Clicking **Iniciar Discord** closes any running `Discord.exe`, temporarily enables the Windows user proxy for **20 seconds**, and launches Discord.
3. After the 20-second countdown, the app automatically restores your previous Windows proxy settings and closes itself — Discord stays open on your direct connection with region-restricted features unlocked.

## Features

- **Zero dependencies & no admin required:** single standalone `.exe` (~600 KB).
- **Auto-detects Discord:** searches running `Discord.exe` processes as well as `%LOCALAPPDATA%`, `%ProgramFiles%`, `%ProgramFiles(x86)%`, and `%ProgramData%`.
- **Remembers your proxy:** saves your last used proxy in `proxy.txt` next to the executable.
- **Clean UI:** compact light/dark window using Cutia UI styling.

## Quick Start

1. Download `discord-proxy-launcher.exe` from the [Releases](../../releases) page.
2. Double-click `discord-proxy-launcher.exe`.
3. Choose **HTTP** or **SOCKS5**, enter your proxy address (or keep the default), and click **Iniciar Discord**.
4. Wait for the 20-second countdown to finish — the window closes automatically.

## Build from Source

Requirements: [Rust](https://rustup.rs/) (MSVC toolchain on Windows) + Windows 10/11 SDK (`rc.exe` for embedding the icon).

```powershell
cd launcher
cargo build --release
```

The compiled binary will be at `launcher\target\release\discord-proxy-launcher.exe`.
