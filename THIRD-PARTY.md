# Third-party software in StinkerFin

| Component | Use | License | Source |
|---|---|---|---|
| mpv / libmpv (build 20261108, git 55d3feb45c) | Video player | GPL-2.0-or-later | https://github.com/mpv-player/mpv |
| FFmpeg and the libraries linked into that libmpv build | Decoding and streaming | GPL / LGPL and others | https://github.com/shinchiro/mpv-winbuild-cmake (build recipe with all sources) |
| egui, wgpu, ureq, image and other Rust crates | Interface, network, artwork | MIT / Apache-2.0 and others | See `Cargo.lock`; https://crates.io |
| Inter | Text font | SIL Open Font License 1.1 | https://github.com/rsms/inter |
| Phosphor Icons | Icon fonts | MIT | https://github.com/phosphor-icons |

NVIDIA's Video Effects SDK is not part of StinkerFin. If you ask for it in the player's RTX menu, the app downloads the SDK's libraries from NVIDIA (https://pypi.nvidia.com), under NVIDIA's own license, which is saved next to them.

StinkerFin is an independent client. It is not affiliated with the Jellyfin project or NVIDIA.
