<div align="center">

<img src="apps/desktop/app-icon.svg" width="96" alt="OurCamp logo">

# OurCamp

**Voice chat and screen streaming for friends, on servers you host yourself.**

No accounts, no central service: you run the server, your friends join with a link.

[Website](https://bleedeesh.github.io/ourcamp/) ·
[Download](https://github.com/bleedeesh/ourcamp/releases/latest) ·
[Streaming](#streaming) ·
[Host a server](#host-a-server) ·
[Build from source](#build-from-source) ·
[Русский](README.ru.md)

[![CI](https://github.com/bleedeesh/ourcamp/actions/workflows/ci.yml/badge.svg)](https://github.com/bleedeesh/ourcamp/actions/workflows/ci.yml)
[![License: AGPL-3.0](https://img.shields.io/badge/license-AGPL--3.0-8B7CF6)](LICENSE)

</div>

## Features

- **Screen streaming** up to 1440p at 60 fps with sound, through your server to every viewer ([more](#streaming)).
- **Voice channels in one small window** (380×720): who is where and who is talking, at a glance.
- **Clear sound:** Opus 48 kHz with FEC and RED, echo cancellation, DeepFilterNet3 noise suppression, automatic gain.
- **Per-person volume from 0 to 200 %**, separate volume for a stream's sound.
- **Voice activation or push-to-talk,** and a key of your choice to mute and unmute.
- **Text chat** with photos, GIFs and link previews, in its own window that can stick to the main one.
- **Overlay over games:** who is in your channel and who is talking, your microphone and sound, your stream's frame
  rate. Clicks go through it, and it never shows up in your own stream.
- **Roles and moderation:** owner, admins, moderators; channels from the app, closed channels, move people by
  dragging, kick, mute.
- **Your server, your data:** a person is a key on their device, the server keeps its own chat and avatars.
- **English and Russian,** switched in the settings.
- **Signed auto-updates** of the app and the server window, installed only when you click.

## Streaming

Show a game, a film or your desktop to everyone in the channel. Friends click **LIVE** next to your name and watch
in their own window while you all keep talking.

- **Up to 1440p at 60 fps:** 720p, 1080p or 1440p at 30 or 60 fps; 1080p60 by default. Bitrate as in cloud gaming:
  up to 35 Mbit/s at 1440p60 and 25 at 1080p60. The server's owner can change each quality's ceiling.
- **With sound:** a window streams only that app's sound; a whole screen streams everything except OurCamp, so nobody
  hears the voice chat twice.
- **Through the server, to everyone:** the streamer sends one picture to the server, and the server hands it to every
  viewer — whoever hears the voice sees the stream. One H.264 encoder (Media Foundation, on the graphics card when there
  is one), however many watch.
- **Exactly what the streamer chose:** no quality switching behind anyone's back. When the streamer's line is short,
  only the bitrate gives way, never below half; the resolution and frame rate stay.
- **Watch your way:** a separate window, full screen, and the stream's sound from 0 to 200 % apart from voices. The
  screen doesn't go to sleep while you watch, and you can open your own stream to see what viewers see.
- **Fits the host's internet:** the server owner sets the upload speed, and the server lets in as many streams at once
  as it carries: each counts as about 65 Mbit/s (1440p60 to two viewers), so 300 Mbit/s of upload fits 3.

Streaming works on Windows 10/11.

## Get started

1. **Download** the latest release:
   - `OurCamp-…-windows-x64.exe`: the app;
   - `OurCamp-…-macos.dmg`: the app for Mac, voice and chat without streaming yet;
   - `OurCamp-Server-…-windows-x64.exe`: the server window for Windows;
   - `OurCamp-Server-…-linux-*.tar.gz`: a headless server for Linux (systemd).
2. **One person hosts a server** (see below) and copies the friends link `ourcamp://…`.
3. **Everyone else** clicks the link or pastes it into the app → picks a name → joins.

The app runs on Windows 10/11 and macOS 11+ (Apple silicon and Intel). The Mac app is not signed by Apple yet: drag
it into Applications, open it once, then **System Settings → Privacy & Security → Open Anyway**. The Linux server is
ready, the Linux app is not yet released.

## Host a server

**Windows.** Install and open **OurCamp Server**. Pick an address for friends: your local network, a VPN
such as Radmin VPN, your public IP through the router (UPnP), or your own domain. Copy the link and send it.
Roles, channels, the upload speed (it sets how many streams fit at once) and the current load are in the
same window.

**Linux (VPS or home server):**

```sh
tar xzf OurCamp-Server-*-linux-*.tar.gz
cd OurCamp-Server-*/
sudo ./install.sh --host YOUR-DOMAIN-OR-IP
sudo ourcamp status        # prints the friends link
```

Open these ports in the firewall: **TCP 7780** (server), **TCP 7881** and **UDP 7882** (voice and streams).
**Whose connection is bad?** Apps in voice report their ping, packet loss and jitter to the server every 10 seconds.
The server log (`journalctl -u ourcamp-server` on Linux) shows each person's numbers and a verdict: one person's
internet, or the server and its internet (when most lines go bad at once or its upload is full).

A real certificate for a domain (Let's Encrypt), backups and all owner commands are described in
[packaging/linux/README.txt](packaging/linux/README.txt) (in Russian; `ourcamp --help` is in English).

## Build from source

You need Rust (stable), Node.js ≥ 22.18 with pnpm (`corepack enable`) and, on Windows, Visual Studio C++
Build Tools. Keep the checkout path short on Windows (for example `C:\src\ourcamp`).

```sh
pnpm install
pnpm livekit:fetch   # the LiveKit server binary, checked by SHA-256
pnpm server          # a server with its own LiveKit; prints the friends link
pnpm dev             # the app, in a second terminal
pnpm test            # all tests: TypeScript and Rust
```

Details, a second app on the same PC and the server window: [docs/development.md](docs/development.md).

## How it works

| Part | Stack |
|---|---|
| App and server window | Tauri 2, React, TypeScript |
| Audio and video | Rust only: LiveKit Rust SDK (libwebrtc), `cpal`, own lock-free mixer, H.264 via Media Foundation, `wgpu` viewer |
| Server | Rust (axum, SQLite) with its own LiveKit server; TLS pinned by the fingerprint in the link |

```
apps/desktop    the app: React UI (src/) and the native side (src-tauri/)
apps/server     the server window
crates/         Rust libraries and the server (oc-server, oc-audio, oc-proto, oc-tls, …)
packages/ui     shared UI: theme, icons, components
packaging/      Linux server packaging
docs/           architecture, roadmap and decision records (ADR)
```

The design notes and the more than 110 decision records in [docs/](docs/) are in Russian.

## Contributing

Issues and pull requests are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md). Security issues:
[SECURITY.md](SECURITY.md).

## License

[AGPL-3.0-only](LICENSE). If you run a modified server for other people, share your changes.
Third-party components keep their own licenses; see [THIRD_PARTY.md](THIRD_PARTY.md).
