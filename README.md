<div align="center">

<img src="apps/desktop/app-icon.svg" width="96" alt="OurCamp logo">

# OurCamp

**A compact voice chat app for friends, with servers you host yourself.**

No accounts, no central service: you run the server, your friends join with a link.

[Website](https://bleedeesh.github.io/ourcamp/) ·
[Download](https://github.com/bleedeesh/ourcamp/releases/latest) ·
[Host a server](#host-a-server) ·
[Build from source](#build-from-source) ·
[Русский](README.ru.md)

[![CI](https://github.com/bleedeesh/ourcamp/actions/workflows/ci.yml/badge.svg)](https://github.com/bleedeesh/ourcamp/actions/workflows/ci.yml)
[![License: AGPL-3.0](https://img.shields.io/badge/license-AGPL--3.0-8B7CF6)](LICENSE)

</div>

## Features

- **Voice channels in one small window** (380×720): who is where and who is talking, at a glance.
- **Clear sound:** Opus 48 kHz with FEC and RED, echo cancellation, DeepFilterNet3 noise suppression, automatic gain.
- **Per-person volume from 0 to 200 %**, separate volume for a stream's sound.
- **Text chat** with photos, GIFs and link previews, in its own window.
- **Screen and window streaming** up to 1440p with sound (Windows), straight from the streamer to each viewer.
- **Roles and moderation:** owner, admins, moderators; move people by dragging, kick, mute.
- **Your server, your data:** a person is a key on their device, the server keeps its own chat and avatars.
- **Signed auto-updates** of the app and the server window, installed only when you click.

## Get started

1. **Download** the latest release:
   - `OurCamp-…-windows-x64.exe`: the app;
   - `OurCamp-Server-…-windows-x64.exe`: the server window for Windows;
   - `OurCamp-Server-…-linux-*.tar.gz`: a headless server for Linux (systemd).
2. **One person hosts a server** (see below) and copies the friends link `ourcamp://…`.
3. **Everyone else** clicks the link or pastes it into the app → picks a name → joins.

The app runs on Windows 10/11. macOS is planned; the Linux server is ready, the Linux app is not yet released.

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

Open these ports in the firewall: **TCP 7780** (server), **TCP 7881** and **UDP 7882** (voice).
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

The design notes and the more than 90 decision records in [docs/](docs/) are in Russian.

## Contributing

Issues and pull requests are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md). Security issues:
[SECURITY.md](SECURITY.md).

## License

[AGPL-3.0-only](LICENSE). If you run a modified server for other people, share your changes.
Third-party components keep their own licenses; see [THIRD_PARTY.md](THIRD_PARTY.md).
