# Third-party components

OurCamp is AGPL-3.0-only. These parts come from other projects and keep their own licenses.

| Component | Where | License |
|---|---|---|
| [LiveKit server](https://github.com/livekit/livekit) | shipped next to the OurCamp server (`livekit-server`) | Apache-2.0 |
| [LiveKit Rust SDK](https://github.com/livekit/rust-sdks) 0.9.7 | patched copy in `vendor/livekit-0.9.7` | Apache-2.0 |
| [libwebrtc](https://webrtc.googlesource.com/src/) | linked into the app through the LiveKit SDK | BSD-3-Clause |
| [DeepFilterNet](https://github.com/Rikorose/DeepFilterNet) 0.5.6 and its model | noise suppression in the app | MIT OR Apache-2.0 |
| [Lucide](https://lucide.dev) | icon shapes in `packages/ui/src/icon-shapes.tsx` | ISC |

Rust crates and npm packages are listed with their licenses in `Cargo.lock` and `pnpm-lock.yaml`;
`cargo tree` and `pnpm licenses list` show them.
