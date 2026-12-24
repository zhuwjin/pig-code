# Third-Party Licenses & Attributions

`nsh-ghostty` is licensed under the [Apache License, Version 2.0](LICENSE). It links, wraps, or draws architectural inspiration from the following third-party open-source projects, all distributed under permissive licenses compatible with Apache-2.0.

## Summary Table

| Project | Version / Scope | License | Upstream |
| --- | --- | --- | --- |
| **Ghostty / `libghostty-vt`** | `1.0.1` (core VT engine & C/WASM ABI) | MIT | https://github.com/ghostty-org/ghostty |
| **`ghostty-vt` / `ghostty-vt-sys`** | `0.9.0+ghostty-vt.1.0.1` (Rust FFI & prebuilt XCFramework/archive bindings) | Apache-2.0 OR MIT | https://crates.io/crates/ghostty-vt |
| **Native Shell (`nsh`, `nsh-core`, `nsh-base`, `nsh-engine`, `nsh-testing`)** | `0.10.0` (UI runtime, reactive component/nshm toolchain) | Apache-2.0 | https://github.com/longbridge/nsh |
| **`nsh-platform-harmonyos`** | `0.10.0` (Pure-Rust HarmonyOS `XComponent` GPU surface & ArkUI host, `target_env = "ohos"`) | Apache-2.0 | https://github.com/huacnlee/nsh-platform-harmonyos |
| **`nsh-graph`** | Reference hybrid Rust + TSX `nshm` architecture & controller pattern | Apache-2.0 | https://github.com/JetSquirrel/nsh-graph |
| **`wgpu`** | `29.x` (cross-platform Metal / Vulkan / DX12 / GLES GPU backend) | MIT OR Apache-2.0 | https://github.com/gfx-rs/wgpu |
| **`swash`** | `0.2.x` (OpenType shaping, ligatures, monochrome & color emoji glyph rasterization) | MIT OR Apache-2.0 | https://github.com/dfrg/swash |
| **`fontdb`** | `0.24.x` (system font enumeration & monospace/emoji matching) | MIT | https://github.com/RazrFalcon/fontdb |
| **`bytemuck`** | `1.x` (zero-copy `Pod` / `Zeroable` GPU vertex/instance casting) | Zlib OR Apache-2.0 OR MIT | https://github.com/Lokathor/bytemuck |
| **`raw-window-handle`** | `0.6.x` (AppKit / UIKit / Win32 / Wayland / Xlib / Android / OHOS window handles) | MIT OR Apache-2.0 OR Zlib | https://github.com/rust-windowing/raw-window-handle |
| **`pollster`** | `0.4.x` (minimal blocking future executor for `wgpu` initialization) | Apache-2.0 OR MIT | https://github.com/zesterer/pollster |
| **`portable-pty`** | `0.9.x` (optional `pty` feature for desktop pseudo-terminals) | MIT | https://github.com/wezterm/wezterm |
| **`vte`** (via `nsh-base::VtEmulator`) | Pure-Rust VT parser used solely on the `wasm32` Rust target | Apache-2.0 OR MIT | https://github.com/alacritty/vte |
| **`unicode-width`** | `0.2.x` (East Asian wide character cell widths) | MIT OR Apache-2.0 | https://github.com/unicode-rs/unicode-width |
| **`serde_json`** | `1.x` (runtime theme JSON & JS/TS event serialization) | MIT OR Apache-2.0 | https://github.com/serde-rs/json |

---

## License Texts (Permissive Upstream Notices)

### MIT License (Ghostty / `libghostty-vt`, `portable-pty`, `fontdb`)

> Permission is hereby granted, free of charge, to any person obtaining a copy
> of this software and associated documentation files (the "Software"), to deal
> in the Software without restriction, including without limitation the rights
> to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
> copies of the Software, and to permit persons to whom the Software is
> furnished to do so, subject to the following conditions:
>
> The above copyright notice and this permission notice shall be included in all
> copies or substantial portions of the Software.
>
> THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
> IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
> FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
> AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
> LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
> OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
> SOFTWARE.

### Apache License, Version 2.0 (Native Shell `nsh`, `nsh-graph`, `wgpu`, `swash`, `ghostty-vt`)

See the full text in [LICENSE](LICENSE).

### Zlib License (`bytemuck`, `raw-window-handle`)

> This software is provided 'as-is', without any express or implied warranty.
> In no event will the authors be held liable for any damages arising from the
> use of this software. Permission is granted to anyone to use this software for
> any purpose, including commercial applications, and to alter it and
> redistribute it freely, subject to the standard Zlib origin-representation
> terms.
