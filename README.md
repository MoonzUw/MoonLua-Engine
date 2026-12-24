# MoonLua Engine

**Friday Night Funkin'** engine written in **Rust**, by moonzuw.

- Website: https://moonzuw.github.io/MoonLua-Engine/
- Support: https://ko-fi.com/moonzuw

## Technology

Rust 2024 · macroquad 0.4 · kira 0.12 (OGG) · serde / serde_json · quick-xml

The engine loads the official FNF assets (funkin.assets v0.8).

## Download

Windows and Linux packages: [Releases](https://github.com/MoonzUw/MoonLua-Engine/releases).

## Build from source

```sh
cargo run --release
```

Needs Rust 1.85 or newer, a C compiler and, on Linux, the ALSA development files. The FNF assets are not in this repository: the [launcher](launcher/README.md) downloads them. Engine documentation (Portuguese): [docs/ENGINE.md](docs/ENGINE.md).

`src/newgrounds/default.json` has a placeholder encryption key. Newgrounds medals and scores are signed by the official MoonLua server, which holds the real one.

[![Ko-fi](https://img.shields.io/badge/Ko--fi-support-c44dff?logo=ko-fi&logoColor=white)](https://ko-fi.com/moonzuw)

---
Fan project. Friday Night Funkin' belongs to its creators.
