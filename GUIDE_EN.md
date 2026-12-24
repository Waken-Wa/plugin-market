<div align="right">
  <span>[<a href="./GUIDE_EN.md">English</a>]</span>
  <span>[<a href="./GUIDE.md">简体中文</a>]</span>
</div>

# Waken-Wa Plugin Development Guide

A concise, version-pinned guide for building WASM and UI theme plugins for [Waken-Wa Reporter](https://github.com/Waken-Wa/waken-wa-reporter). For the full hook payload reference, see [`waken-wa-reporter/docs/plugins.en.md`](https://github.com/Waken-Wa/waken-wa-reporter/blob/main/docs/plugins.en.md).

---

## 1. Pinned Version Baseline

Pin toolchain, crate versions, and client targets explicitly so builds stay reproducible and compatible:

| Component | Pinned Version / Value | Notes |
| --- | --- | --- |
| Client baseline | `waken-wa-reporter >= 1.0.1` | Desktop (Windows / macOS / Linux); sidebar Extensions tab, multi-file drag-and-drop install, 3-surface CSS tokens |
| Host Extism | `extism = "=1.42.0"` | Embedded runtime inside the client |
| Rust PDK | `extism-pdk = "=1.4.1"` | Pin with `=`, avoid floating `"1"` |
| `serde` | `serde = { version = "=1.0.230", features = ["derive"] }` | Matches this workspace |
| `serde_json` | `serde_json = "=1.0.157"` | Matches this workspace |
| Rust edition | `edition = "2021"` | Compatible with `wasm32-wasip1` |
| Target | `wasm32-wasip1` | Declared in [`rust-toolchain.toml`](./rust-toolchain.toml) |
| Lockfile | Commit `Cargo.lock` and build with `--locked` | Ensures identical local & CI builds |

### Standalone `Cargo.toml` Template

```toml
[package]
name = "my_plugin"
version = "1.0.0"
edition = "2021"

[lib]
crate-type = ["cdylib"]

[dependencies]
extism-pdk = "=1.4.1"
serde = { version = "=1.0.230", features = ["derive"] }
serde_json = "=1.0.157"

[profile.release]
opt-level = "s"
lto = true
strip = true
```

When adding a plugin to this repository, add it to `members` in the root [`Cargo.toml`](./Cargo.toml) and inherit pinned crates with `{ workspace = true }`.

---

## 2. Package Layout & `plugin.yaml` Rules

```text
my-plugin-1.0.0.zip
├── plugin.yaml        # Must be at zip root (no wrapping folder)
├── plugin.wasm        # Compiled wasm renamed to plugin.wasm
└── ui/                # Optional client UI assets
    ├── style.css
    └── theme.js
```

> **Strict rules**:
> 1. `plugin.yaml` must live at the zip root, **not** inside a nested top-level folder.
> 2. Zip entry paths must use **POSIX forward slashes `/`** (e.g., `ui/style.css`). Avoid PowerShell `Compress-Archive` on Windows, which writes `ui\style.css`; use `bash package.sh` or a POSIX zip tool.
> 3. `plugin.yaml` uses `deny_unknown_fields` — any unknown key fails plugin loading.
> 4. Plugins that support Android must declare `platforms: [windows, macos, linux, android]`; without it, only the three desktop platforms are supported. Clients v1.0.2 and earlier do not know this field and refuse to load the plugin, so leave it out of desktop-only plugins.

### `ui.style` and `ui.script` Must Be File Paths

The client serves declared UI assets over `waken-plugin://localhost/<id>/<file>`:

```yaml
# ✅ Correct: relative paths to files inside the plugin folder
ui:
  style: ui/style.css
  script: ui/theme.js
```

```yaml
# ❌ Wrong: inline CSS text in plugin.yaml (causes 404; styles never load)
ui:
  style: |
    :root { --accent: #6750a4; }
```

### Fixed Runtime Limits

| Limit | Value | Notes |
| --- | --- | --- |
| Hook call timeout | `2 s` | Read large files in batches using plugin memory |
| Linear memory cap | `16 MiB` (256 pages) | Avoid loading huge files all at once |
| Default `provide` interval | `10000 ms` | Configurable via `interval_ms` |
| `site.card_css` max length | `8000 chars` | Excess is truncated; braces must balance |
| Site card display rows | Max `3 rows` | Extra rows are dropped by the server |
| Drag-and-drop file cap | `64 MiB` | Max size per dropped `.zip` / `.wasm` |

---

## 3. Pinned Variable Contract

### 3.1 Fixed Client CSS Variables (`v1.0.1+`)

Prefer overriding these fixed `:root` and PrimeVue tokens instead of targeting unstable internal layout classes:

- **Surfaces**: `--body`, `--canvas`, `--card`, `--card-border`, `--surface-group`, `--well`, `--well-strong`
- **Text / Ink**: `--ink-strong`, `--ink`, `--ink-soft`, `--ink-muted`, `--ink-faint`
- **Accent & Semantic Tones**: `--accent`, `--accent-faint`, `--sky-500`, `--sky-600`, `--sky-700`, `--tone-ok`, `--tone-warn`, `--tone-bad`, `--tone-off`
- **Shapes, Shadows & Mono Font**: `--radius-panel`, `--radius-group`, `--radius-field`, `--radius-lg`, `--radius`, `--radius-sm`, `--shadow-panel`, `--overlay-shadow`, `--mono`
- **PrimeVue 4 Tokens**: `--p-primary-*`, `--p-content-*`, `--p-text-*`, `--p-form-field-*`, `--p-inputtext-*`, `--p-select-*`, `--p-textarea-*`, `--p-button-*`, `--p-toggleswitch-*`, `--p-dialog-*`, `--p-popover-*`, `--p-tooltip-*`, `--p-toast-*`, `--p-message-*`

> **Do not mix web-site variables into client UI plugins**: `--foreground` and `--background` only exist on the Waken-Wa web server (`site.card_css`), not inside the desktop client. Likewise, avoid removed legacy classes/vars (`.glass-card`, `.overview-item`, `.settings-document`, `--surface-0`). See [`md3-theme`](./md3-theme) for a complete light/dark reference theme.

### 3.2 Host-Injected Config Keys (`config::get`)

| Key | Example | Purpose |
| --- | --- | --- |
| `waken.locale` | `"zh-CN"` / `"en-US"` | Localize plugin output |
| `waken.utc_offset_minutes` | `"480"` | Local date math (WASI has no timezone database) |
| `waken.pid` | `"12345"` | Local RPC handshakes (e.g. Discord IPC) |

### 3.3 `allowed_paths` Placeholders

- `~` / `~/.codex`: expands to user home directory with normalized path separators
- `${VAR:-fallback}`: reads environment variable `VAR`, falling back to `fallback`
- `{setting:key}`: reads the plugin's own setting `key` and remounts automatically when changed

---

## 4. Building, Drag-and-Drop Install & Hot Reload

```bash
rustup target add wasm32-wasip1
cargo fmt --all --check
cargo check --locked --target wasm32-wasip1
bash package.sh
```

Outputs are written to `dist/<id>/` and `dist/<id>-<version>.zip`.

To install or test in Waken-Wa Reporter:
1. Open the sidebar **Extensions** tab and turn on **Plugins**.
2. **Drag and drop** one or more `.zip` / `.wasm` files directly onto the Extensions view (or pick multiple files with the file button); each plugin's permissions are reviewed in order.
3. For live iteration, click **Open plugin folder** and copy `dist/<id>/` into `plugins/<id>/`. Saving changes to `plugin.wasm`, `plugin.yaml`, or `ui/*` triggers automatic hot reload after 300ms.

---

## 5. Common Pitfalls

| Symptom | Cause | Fix |
| --- | --- | --- |
| Theme enabled, UI unchanged | Inline CSS written inside `ui.style`, or legacy selectors/undefined vars | Put CSS in `ui/style.css`, set `ui: { style: ui/style.css }`, override Section 3.1 variables |
| Zip fails on macOS/Linux | Windows backslashes (`ui\style.css`) or wrapped parent folder | Keep `plugin.yaml` at root with `/` paths via `bash package.sh` |
| Empty text setting fails | Extism treats empty strings as missing (`None`) | Use `config::get(key)?.unwrap_or_default()` |
| 4th row / `title` missing on web card | Server caps `display.rows` at 3 and ignores extra keys | Keep `display` to `card` + up to 3 `rows` |
| Styles/attributes linger after disable | `ui.script` didn't return a cleanup callback | Return a cleanup function from `export default function setup(waken)` |
