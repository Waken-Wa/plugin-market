<div align="right">
  <span>[<a href="./README_EN.md">English</a>]</span>
  <span>[<a href="./README.md">简体中文</a>]</span>
</div>

# Waken-Wa Plugin Market

Official WASM plugins, UI themes, and examples for [Waken-Wa Reporter](https://github.com/Waken-Wa/waken-wa-reporter).

- **Downloads**: [Releases](https://github.com/Waken-Wa/plugin-market/releases)
- **Install**: Open the sidebar **Extensions** tab in the desktop client, enable Plugins, and **drag and drop one or more `.zip` / `.wasm` packages** (or use the multi-file picker / URL input).
- **Development Guide (Pinned Versions & CSS Variables)**: [**GUIDE_EN.md**](./GUIDE_EN.md) · Protocol reference: [`waken-wa-reporter/docs/plugins.en.md`](https://github.com/Waken-Wa/waken-wa-reporter/blob/main/docs/plugins.en.md)

## Official Plugins

| Plugin | Package | Platforms | Permissions | What it does |
| --- | --- | --- | --- | --- |
| [AI Agent Status](./ai-agent-status) | `ai-agent-status-<version>.zip` | Desktop | Network (`127.0.0.1`), Filesystem, UI script, Activity control | Automatically discovers and tracks local Magpie, Whale, Antigravity, Claude Code, and Codex usage; reports status while active with an optional site card |
| [BandPort Sleep Status](./bandport-sleep) | `bandport-sleep-<version>.zip` | Android, Desktop | App broadcasts (`com.bandport.health.ACTION_STATE_EVENT`), Activity control | Receives BandPort band state and sleep sync broadcasts (with optional phone DND fallback) to distinguish bedtime, asleep, and wake-up sleep summary cards |
| [Discord Status](./discord-status) | `discord-status-<version>.zip` | Desktop | Local IPC (`discord-ipc-*`), Report access | Syncs the active app, window title, or playing media to Discord Rich Presence after each accepted report |
| [Material Design 3 Theme](./md3-theme) | `md3-theme-<version>.zip` | Desktop, Android | UI style, UI script | Restyles the client into Material Design 3 (Material You) with 5 color palettes, Light/Dark/System modes, and Standard/Expressive shapes |

"Desktop" means Windows, macOS, and Linux. Plugins that support Android declare `platforms` in `plugin.yaml` and need a client newer than v1.0.2; v1.0.2 and earlier refuse to load them.

## Example Plugins: Site Cards

[`examples/`](./examples/) demonstrate custom site cards (`metadata.plugins.<id>.display`, up to 3 rows). Build them locally when needed. All three support desktop and Android:

| Plugin | Capabilities | Card |
| --- | --- | --- |
| [`coding-card`](./examples/coding-card) | `transform` + `metadata` + in-memory timer | Active language, project, and today's coding duration; keeps filenames private. On Android it recognizes Acode and Spck and shows only the editor and duration |
| [`meeting-card`](./examples/meeting-card) | `force_rewrite` + `transform` + `metadata` | Forces status to "In a meeting" during Zoom/Teams/Tencent Meeting and tracks duration |
| [`weather-card`](./examples/weather-card) | `allowed_hosts` HTTP + caching | Current weather via Open-Meteo; preserves last value on transient failures |

## Pinned Build Baseline

Toolchain and crate versions are pinned via [`rust-toolchain.toml`](./rust-toolchain.toml) and root [`Cargo.toml`](./Cargo.toml):

- Client requirement: `waken-wa-reporter >= 1.0.1`, or newer than 1.0.2 for plugins that declare `platforms` (host `extism = "=1.42.0"`)
- Pinned crates: `extism-pdk = "=1.4.1"`, `serde = "=1.0.230"`, `serde_json = "=1.0.157"`
- Build target: `wasm32-wasip1`

```bash
rustup target add wasm32-wasip1
cargo fmt --all --check
cargo check --locked --target wasm32-wasip1
bash package.sh
```

Outputs are written to `dist/<id>/` (hot-reloadable folder) and `dist/<id>-<version>.zip` (ready for drag-and-drop install).

For the step-by-step authoring guide, fixed CSS variable contract, and troubleshooting checklist, see [**GUIDE_EN.md**](./GUIDE_EN.md).
