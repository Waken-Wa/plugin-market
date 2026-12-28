# BandPort Sleep Status (`bandport-sleep`)

WASM plugin for [waken-wa-reporter](https://github.com/MoYoez/waken-wa-reporter) (Android) that integrates with **BandPort** (`com.bandport.health` v0.1.0 build 176+) via Android Broadcasts.

## Features

- **Bedtime / In Bed (`in_bed`)**: Detects band sleep mode (`sleep_mode_enabled = true`) or an ongoing segment with `go_bed_time` before falling asleep.
- **Asleep (`asleep`)**: Uses real-time BLE `DeviceStatusState.asleep = true` (and falls back to fresh `sleep_full = 0` ongoing segments), overriding status even while the phone screen is locked (`force_rewrite: true`).
- **Wake-up Sleep Summary (`awake_summary`)**: Triggered when BandPort syncs a finalized sleep report (`sleep_full = 1` / `is_uncomplete = false`), showing in-bed time, asleep→wake window, sleep stages, efficiency, and average heart rate on the Waken-Wa plugin card.
- **Optional Phone DND Fallback (`dnd_as_sleep`)**: Optionally treat Android Do Not Disturb (勿扰模式) as `asleep` or `in_bed` (with an optional screen-locked guard to avoid daytime false positives).

## Setup

1. Install a build of `waken-wa-reporter` with Android broadcast bridge support (`broadcasts` in `plugin.yaml`).
2. In **BandPort → 实验性功能 → 第三方状态集成**:
   - Turn on the state broadcast toggle.
   - Add `com.waken_wa_reporter_rustc.app` (or your reporter package ID) to the allowlist.
3. Install `bandport-sleep.zip` in `waken-wa-reporter` Extensions and approve the `App broadcasts` permission.
4. Tap「发送测试广播」in BandPort to verify immediately.

## Build

```bash
cargo build --target wasm32-wasip1 --release
```
