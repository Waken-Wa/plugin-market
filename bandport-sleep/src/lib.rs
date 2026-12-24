use std::fs;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(target_arch = "wasm32")]
use extism_pdk::*;
use serde::Deserialize;
use serde_json::{json, Map, Value};

const BROADCAST_DIR: &str = "/broadcasts/com.bandport.health.ACTION_STATE_EVENT";
const DEVICE_STATUS_FILE: &str =
    "/broadcasts/com.bandport.health.ACTION_STATE_EVENT/by_type/device_status.json";
const SLEEP_SYNC_FILE: &str =
    "/broadcasts/com.bandport.health.ACTION_STATE_EVENT/by_type/sleep_sync.json";
const LATEST_FILE: &str = "/broadcasts/com.bandport.health.ACTION_STATE_EVENT/latest.json";

/// Max age for an ongoing (`sleep_full=0`) segment to still count as sleeping when
/// real-time `asleep` is unknown.
const ONGOING_SLEEP_FRESH_SECS: i64 = 2 * 3600;
const MAX_AWAKE_SUMMARY_HOURS: i64 = 24;

#[derive(Default)]
struct MemoryState {
    asleep_since_sec: Option<i64>,
    bedtime_since_sec: Option<i64>,
}

static STATE: Mutex<MemoryState> = Mutex::new(MemoryState {
    asleep_since_sec: None,
    bedtime_since_sec: None,
});

#[derive(Debug, Default, Deserialize)]
struct SampleInput {
    #[serde(default)]
    screen_locked: Option<bool>,
    #[serde(default)]
    screen_interactive: Option<bool>,
    #[serde(default)]
    do_not_disturb: Option<bool>,
    #[serde(default)]
    server: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct BroadcastEnvelope {
    #[serde(default)]
    received_at: Option<i64>,
    #[serde(default)]
    extras: Map<String, Value>,
}

#[derive(Debug, Default, Deserialize)]
struct DevicePayload {
    #[serde(default)]
    timestamp: Option<i64>,
    #[serde(default)]
    device: Option<DeviceState>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct DeviceState {
    #[serde(default)]
    connected: Option<bool>,
    #[serde(default)]
    wearing: Option<bool>,
    #[serde(default)]
    charging: Option<bool>,
    #[serde(default)]
    asleep: Option<bool>,
    #[serde(default)]
    sleep_mode_enabled: Option<bool>,
    #[serde(default)]
    battery: Option<i64>,
}

#[derive(Debug, Default, Deserialize)]
struct SleepPayload {
    #[serde(default)]
    timestamp: Option<i64>,
    #[serde(default)]
    sleep: Option<SleepReport>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct SleepReport {
    #[serde(default)]
    sleep_full: Option<i64>,
    #[serde(default)]
    is_uncomplete: Option<bool>,
    #[serde(default)]
    go_bed_time: Option<i64>,
    #[serde(default)]
    bedtime: Option<i64>,
    #[serde(default)]
    wake_up_time: Option<i64>,
    #[serde(default)]
    out_bed_time: Option<i64>,
    #[serde(default)]
    latency_sec: Option<i64>,
    #[serde(default)]
    sleep_duration_min: Option<i64>,
    #[serde(default)]
    bed_duration_min: Option<i64>,
    #[serde(default)]
    deep_min: Option<i64>,
    #[serde(default)]
    light_min: Option<i64>,
    #[serde(default)]
    rem_min: Option<i64>,
    #[serde(default)]
    awake_min: Option<i64>,
    #[serde(default)]
    sleep_efficiency: Option<i64>,
    #[serde(default)]
    sleep_quality: Option<i64>,
    #[serde(default)]
    avg_hr: Option<i64>,
}

impl SleepReport {
    fn is_incomplete(&self) -> bool {
        if let Some(full) = self.sleep_full {
            return full == 0;
        }
        self.is_uncomplete.unwrap_or(false)
    }

    fn is_complete(&self) -> bool {
        if let Some(full) = self.sleep_full {
            return full == 1;
        }
        self.is_uncomplete == Some(false)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DndSleepMode {
    Off,
    Asleep,
    InBed,
}

impl DndSleepMode {
    fn parse(raw: Option<&str>) -> Self {
        match raw.map(str::trim) {
            Some("asleep") => Self::Asleep,
            Some("in_bed") => Self::InBed,
            _ => Self::Off,
        }
    }
}

#[derive(Debug, Clone)]
struct PluginSettings {
    override_when_sleeping: bool,
    override_when_bedtime: bool,
    dnd_as_sleep: DndSleepMode,
    dnd_require_screen_off: bool,
    awake_summary_hours: i64,
    show_battery: bool,
    is_en: bool,
    utc_offset_minutes: i64,
}

fn get_config(key: &str) -> Option<String> {
    #[cfg(target_arch = "wasm32")]
    {
        config::get(key).ok().flatten()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = key;
        None
    }
}

impl PluginSettings {
    fn load() -> Self {
        let is_en =
            get_config("waken.locale").is_some_and(|v| v.to_ascii_lowercase().starts_with("en"));
        let utc_offset_minutes = get_config("waken.utc_offset_minutes")
            .and_then(|v| v.trim().parse::<i64>().ok())
            .unwrap_or(8 * 60);
        Self {
            override_when_sleeping: read_bool_cfg("override_when_sleeping", true),
            override_when_bedtime: read_bool_cfg("override_when_bedtime", true),
            dnd_as_sleep: DndSleepMode::parse(get_config("dnd_as_sleep").as_deref()),
            dnd_require_screen_off: read_bool_cfg("dnd_require_screen_off", true),
            awake_summary_hours: read_i64_cfg("awake_summary_hours", 4)
                .clamp(0, MAX_AWAKE_SUMMARY_HOURS),
            show_battery: read_bool_cfg("show_battery", false),
            is_en,
            utc_offset_minutes,
        }
    }
}

fn read_bool_cfg(key: &str, default: bool) -> bool {
    match get_config(key).as_deref().map(str::trim) {
        Some("true") | Some("1") => true,
        Some("false") | Some("0") => false,
        _ => default,
    }
}

fn read_i64_cfg(key: &str, default: i64) -> i64 {
    get_config(key)
        .and_then(|v| v.trim().parse::<f64>().ok())
        .map(|n| n.round() as i64)
        .unwrap_or(default)
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn read_envelope(path: &str) -> Option<BroadcastEnvelope> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn parse_device_from_envelope(env: &BroadcastEnvelope) -> Option<(DeviceState, i64)> {
    let event_type = env.extras.get("event_type").and_then(Value::as_str);
    if event_type.is_some_and(|t| t != "device_status") {
        return None;
    }
    if let Some(raw_json) = env.extras.get("payload_json").and_then(Value::as_str) {
        if let Ok(payload) = serde_json::from_str::<DevicePayload>(raw_json) {
            if let Some(device) = payload.device {
                let ts_ms = payload.timestamp.or(env.received_at).unwrap_or(0);
                return Some((device, ts_ms / 1000));
            }
        }
    }
    // Fallback to flat Intent extras.
    if env.extras.contains_key("connected") || env.extras.contains_key("asleep") {
        let device = DeviceState {
            connected: env.extras.get("connected").and_then(Value::as_bool),
            wearing: env.extras.get("wearing").and_then(Value::as_bool),
            charging: env.extras.get("charging").and_then(Value::as_bool),
            asleep: env.extras.get("asleep").and_then(Value::as_bool),
            sleep_mode_enabled: env
                .extras
                .get("sleep_mode_enabled")
                .and_then(Value::as_bool),
            battery: env.extras.get("battery").and_then(Value::as_i64),
        };
        let ts_ms = env
            .extras
            .get("timestamp")
            .and_then(Value::as_i64)
            .or(env.received_at)
            .unwrap_or(0);
        return Some((device, ts_ms / 1000));
    }
    None
}

fn parse_sleep_from_envelope(env: &BroadcastEnvelope) -> Option<(SleepReport, i64)> {
    let event_type = env.extras.get("event_type").and_then(Value::as_str);
    if event_type.is_some_and(|t| t != "sleep_sync") {
        return None;
    }
    if let Some(raw_json) = env.extras.get("payload_json").and_then(Value::as_str) {
        if let Ok(payload) = serde_json::from_str::<SleepPayload>(raw_json) {
            if let Some(sleep) = payload.sleep {
                let ts_ms = payload.timestamp.or(env.received_at).unwrap_or(0);
                return Some((sleep, ts_ms / 1000));
            }
        }
    }
    if env.extras.contains_key("bedtime") && env.extras.contains_key("wake_up_time") {
        let sleep = SleepReport {
            sleep_full: env.extras.get("sleep_full").and_then(Value::as_i64),
            is_uncomplete: env.extras.get("is_uncomplete").and_then(Value::as_bool),
            go_bed_time: env.extras.get("go_bed_time").and_then(Value::as_i64),
            bedtime: env.extras.get("bedtime").and_then(Value::as_i64),
            wake_up_time: env.extras.get("wake_up_time").and_then(Value::as_i64),
            out_bed_time: env.extras.get("out_bed_time").and_then(Value::as_i64),
            sleep_duration_min: env.extras.get("sleep_duration_min").and_then(Value::as_i64),
            avg_hr: env.extras.get("avg_hr").and_then(Value::as_i64),
            ..SleepReport::default()
        };
        let ts_ms = env
            .extras
            .get("timestamp")
            .and_then(Value::as_i64)
            .or(env.received_at)
            .unwrap_or(0);
        return Some((sleep, ts_ms / 1000));
    }
    None
}

fn load_bandport_state() -> (Option<(DeviceState, i64)>, Option<(SleepReport, i64)>) {
    let _ = BROADCAST_DIR;
    let latest = read_envelope(LATEST_FILE);
    let device = read_envelope(DEVICE_STATUS_FILE)
        .and_then(|env| parse_device_from_envelope(&env))
        .or_else(|| latest.as_ref().and_then(parse_device_from_envelope));
    let sleep = read_envelope(SLEEP_SYNC_FILE)
        .and_then(|env| parse_sleep_from_envelope(&env))
        .or_else(|| latest.as_ref().and_then(parse_sleep_from_envelope));
    (device, sleep)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SleepPhase {
    Asleep,
    InBed,
    AwakeSummary,
    Idle,
}

impl SleepPhase {
    fn as_str(self) -> &'static str {
        match self {
            Self::Asleep => "asleep",
            Self::InBed => "in_bed",
            Self::AwakeSummary => "awake_summary",
            Self::Idle => "idle",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SleepSource {
    Band,
    Dnd,
    None,
}

impl SleepSource {
    fn as_str(self) -> &'static str {
        match self {
            Self::Band => "band",
            Self::Dnd => "dnd",
            Self::None => "none",
        }
    }
}

#[derive(Debug)]
struct ResolvedState {
    phase: SleepPhase,
    source: SleepSource,
    device: Option<DeviceState>,
    sleep: Option<SleepReport>,
    asleep_since_sec: Option<i64>,
    bedtime_since_sec: Option<i64>,
}

fn dnd_triggers_sleep(sample: &SampleInput, settings: &PluginSettings) -> Option<SleepPhase> {
    if settings.dnd_as_sleep == DndSleepMode::Off || sample.do_not_disturb != Some(true) {
        return None;
    }
    if settings.dnd_require_screen_off {
        let screen_off_or_locked =
            sample.screen_locked == Some(true) || sample.screen_interactive == Some(false);
        if !screen_off_or_locked {
            return None;
        }
    }
    match settings.dnd_as_sleep {
        DndSleepMode::Asleep => Some(SleepPhase::Asleep),
        DndSleepMode::InBed => Some(SleepPhase::InBed),
        DndSleepMode::Off => None,
    }
}

fn resolve_state(
    device_entry: Option<(DeviceState, i64)>,
    sleep_entry: Option<(SleepReport, i64)>,
    sample: &SampleInput,
    settings: &PluginSettings,
    now_sec: i64,
) -> ResolvedState {
    let device = device_entry.as_ref().map(|(d, _)| d.clone());
    let device_ts = device_entry.as_ref().map(|(_, ts)| *ts).unwrap_or(0);
    let sleep = sleep_entry.as_ref().map(|(s, _)| s.clone());
    let sleep_ts = sleep_entry.as_ref().map(|(_, ts)| *ts).unwrap_or(0);

    let explicitly_not_wearing = device
        .as_ref()
        .is_some_and(|d| d.wearing == Some(false) || d.charging == Some(true));
    let connected = device.as_ref().and_then(|d| d.connected).unwrap_or(false);
    let realtime_asleep = if connected && !explicitly_not_wearing {
        device.as_ref().and_then(|d| d.asleep)
    } else {
        None
    };
    let sleep_mode = if connected && !explicitly_not_wearing {
        device
            .as_ref()
            .and_then(|d| d.sleep_mode_enabled)
            .unwrap_or(false)
    } else {
        false
    };

    let ongoing_sleep_fresh = sleep.as_ref().is_some_and(|s| {
        s.is_incomplete() && {
            let ref_ts = s.wake_up_time.unwrap_or(sleep_ts).max(sleep_ts);
            ref_ts > 0 && now_sec - ref_ts <= ONGOING_SLEEP_FRESH_SECS
        }
    });

    let completed_summary_fresh = settings.awake_summary_hours > 0
        && sleep.as_ref().is_some_and(|s| {
            s.is_complete() && {
                let wake_ts = s.wake_up_time.unwrap_or(sleep_ts);
                let age = now_sec - wake_ts;
                wake_ts > 0 && age >= -300 && age <= settings.awake_summary_hours * 3600
            }
        });

    let dnd_phase = dnd_triggers_sleep(sample, settings);

    let (phase, source) = if realtime_asleep == Some(true)
        || (realtime_asleep.is_none() && !explicitly_not_wearing && ongoing_sleep_fresh)
    {
        (SleepPhase::Asleep, SleepSource::Band)
    } else if dnd_phase == Some(SleepPhase::Asleep) {
        (SleepPhase::Asleep, SleepSource::Dnd)
    } else if !explicitly_not_wearing
        && (sleep_mode
            || (ongoing_sleep_fresh && sleep.as_ref().and_then(|s| s.go_bed_time).is_some()))
    {
        (SleepPhase::InBed, SleepSource::Band)
    } else if dnd_phase == Some(SleepPhase::InBed) {
        (SleepPhase::InBed, SleepSource::Dnd)
    } else if completed_summary_fresh {
        (SleepPhase::AwakeSummary, SleepSource::Band)
    } else {
        (SleepPhase::Idle, SleepSource::None)
    };

    let mut mem = STATE.lock().unwrap_or_else(|e| e.into_inner());
    match phase {
        SleepPhase::Asleep => {
            if mem.asleep_since_sec.is_none() {
                let fallback = if source == SleepSource::Band {
                    sleep
                        .as_ref()
                        .filter(|s| s.is_incomplete())
                        .and_then(|s| s.bedtime)
                        .or_else(|| (device_ts > 0).then_some(device_ts))
                        .unwrap_or(now_sec)
                } else {
                    now_sec
                };
                mem.asleep_since_sec = Some(fallback);
            }
            if mem.bedtime_since_sec.is_none() && source == SleepSource::Band {
                mem.bedtime_since_sec = sleep
                    .as_ref()
                    .filter(|s| s.is_incomplete())
                    .and_then(|s| s.go_bed_time);
            }
        }
        SleepPhase::InBed => {
            mem.asleep_since_sec = None;
            if mem.bedtime_since_sec.is_none() {
                let fallback = if source == SleepSource::Band {
                    sleep
                        .as_ref()
                        .filter(|s| s.is_incomplete())
                        .and_then(|s| s.go_bed_time)
                        .or_else(|| (device_ts > 0).then_some(device_ts))
                        .unwrap_or(now_sec)
                } else {
                    now_sec
                };
                mem.bedtime_since_sec = Some(fallback);
            }
        }
        SleepPhase::AwakeSummary | SleepPhase::Idle => {
            mem.asleep_since_sec = None;
            mem.bedtime_since_sec = None;
        }
    }

    ResolvedState {
        phase,
        source,
        device,
        sleep,
        asleep_since_sec: mem.asleep_since_sec,
        bedtime_since_sec: mem.bedtime_since_sec,
    }
}

fn format_hhmm(unix_sec: i64, utc_offset_minutes: i64) -> String {
    let local_sec = unix_sec + utc_offset_minutes * 60;
    let day_sec = local_sec.rem_euclid(86_400);
    let hour = day_sec / 3600;
    let minute = (day_sec % 3600) / 60;
    format!("{hour:02}:{minute:02}")
}

fn format_duration_min(minutes: i64, is_en: bool) -> String {
    let m = minutes.max(0);
    let hours = m / 60;
    let rem = m % 60;
    if is_en {
        match (hours, rem) {
            (0, r) => format!("{r}m"),
            (h, 0) => format!("{h}h"),
            (h, r) => format!("{h}h {r}m"),
        }
    } else {
        match (hours, rem) {
            (0, r) => format!("{r}分钟"),
            (h, 0) => format!("{h}小时"),
            (h, r) => format!("{h}小时{r}分"),
        }
    }
}

fn build_provide_status(
    resolved: &ResolvedState,
    sample: &SampleInput,
    settings: &PluginSettings,
) -> Option<Value> {
    match resolved.phase {
        SleepPhase::Asleep if settings.override_when_sleeping => {
            let name = if settings.is_en {
                "Sleeping"
            } else {
                "正在睡觉"
            };
            let mut parts = Vec::new();
            if resolved.source == SleepSource::Dnd {
                parts.push(if settings.is_en {
                    "Phone Do Not Disturb".to_string()
                } else {
                    "手机勿扰模式".to_string()
                });
            }
            if let Some(go_bed) = resolved.bedtime_since_sec {
                let t = format_hhmm(go_bed, settings.utc_offset_minutes);
                parts.push(if settings.is_en {
                    format!("In bed {t}")
                } else {
                    format!("{t} 上床")
                });
            }
            if let Some(asleep_at) = resolved.asleep_since_sec {
                let t = format_hhmm(asleep_at, settings.utc_offset_minutes);
                parts.push(if settings.is_en {
                    format!("Since {t}")
                } else if resolved.source == SleepSource::Dnd {
                    format!("{t} 开启")
                } else {
                    format!("{t} 入睡")
                });
            }
            let title = if parts.is_empty() {
                if settings.is_en {
                    "Band detected asleep".to_string()
                } else {
                    "手环检测已入睡".to_string()
                }
            } else {
                parts.join(" · ")
            };
            Some(json!({ "process_name": name, "process_title": title }))
        }
        SleepPhase::InBed if settings.override_when_bedtime => {
            let name = if settings.is_en {
                "In Bed"
            } else {
                "准备睡觉"
            };
            let locked =
                sample.screen_locked == Some(true) || sample.screen_interactive == Some(false);
            let mut parts = Vec::new();
            if let Some(go_bed) = resolved.bedtime_since_sec {
                let t = format_hhmm(go_bed, settings.utc_offset_minutes);
                parts.push(if settings.is_en {
                    format!("Since {t}")
                } else if resolved.source == SleepSource::Dnd {
                    format!("{t} 勿扰")
                } else {
                    format!("{t} 上床")
                });
            }
            parts.push(if resolved.source == SleepSource::Dnd {
                if settings.is_en {
                    "Do Not Disturb · not asleep yet".to_string()
                } else {
                    "手机勿扰 · 尚未入睡".to_string()
                }
            } else if settings.is_en {
                if locked {
                    "Waiting to fall asleep".to_string()
                } else {
                    "Sleep mode on · awake".to_string()
                }
            } else if locked {
                "已上床 · 等待入睡".to_string()
            } else {
                "睡眠模式 · 尚未入睡".to_string()
            });
            Some(json!({
                "process_name": name,
                "process_title": parts.join(" · "),
            }))
        }
        _ => None,
    }
}

fn build_display_rows(resolved: &ResolvedState, settings: &PluginSettings) -> Vec<Value> {
    let mut rows = Vec::new();
    match resolved.phase {
        SleepPhase::Asleep => {
            let text = if resolved.source == SleepSource::Dnd {
                if settings.is_en {
                    "Sleeping (Do Not Disturb)".to_string()
                } else {
                    "正在睡觉 · 手机勿扰模式".to_string()
                }
            } else if settings.is_en {
                "Asleep (BandPort)".to_string()
            } else {
                "已睡着 · 手环实时监测".to_string()
            };
            let mut details = Vec::new();
            if let Some(go_bed) = resolved.bedtime_since_sec {
                let t = format_hhmm(go_bed, settings.utc_offset_minutes);
                details.push(if settings.is_en {
                    format!("In bed {t}")
                } else {
                    format!("{t} 上床")
                });
            }
            if let Some(asleep_at) = resolved.asleep_since_sec {
                let t = format_hhmm(asleep_at, settings.utc_offset_minutes);
                details.push(if settings.is_en {
                    format!("Since {t}")
                } else if resolved.source == SleepSource::Dnd {
                    format!("{t} 开启勿扰")
                } else {
                    format!("{t} 入睡")
                });
            }
            rows.push(make_row("moon", text, join_opt(details)));
        }
        SleepPhase::InBed => {
            let text = if resolved.source == SleepSource::Dnd {
                if settings.is_en {
                    "In bed · Do Not Disturb".to_string()
                } else {
                    "准备睡觉 · 手机勿扰模式".to_string()
                }
            } else if settings.is_en {
                "In bed · sleep mode on".to_string()
            } else {
                "准备睡觉 · 已上床".to_string()
            };
            let detail = resolved.bedtime_since_sec.map(|ts| {
                let t = format_hhmm(ts, settings.utc_offset_minutes);
                if settings.is_en {
                    format!("Since {t} · not asleep yet")
                } else {
                    format!("{t} 开启 · 尚未入睡")
                }
            });
            rows.push(make_row("bed", text, detail));
        }
        SleepPhase::AwakeSummary => {
            if let Some(sleep) = &resolved.sleep {
                let duration_text = sleep
                    .sleep_duration_min
                    .map(|m| format_duration_min(m, settings.is_en));
                let primary = match duration_text {
                    Some(dur) if settings.is_en => format!("Slept {dur}"),
                    Some(dur) => format!("睡眠报告 · {dur}"),
                    None if settings.is_en => "Sleep report ready".to_string(),
                    None => "睡眠报告已生成".to_string(),
                };
                let mut timeline = Vec::new();
                if let Some(go_bed) = sleep.go_bed_time {
                    let t = format_hhmm(go_bed, settings.utc_offset_minutes);
                    timeline.push(if settings.is_en {
                        format!("In bed {t}")
                    } else {
                        format!("{t} 上床")
                    });
                }
                if let (Some(bed), Some(wake)) = (sleep.bedtime, sleep.wake_up_time) {
                    let b = format_hhmm(bed, settings.utc_offset_minutes);
                    let w = format_hhmm(wake, settings.utc_offset_minutes);
                    timeline.push(format!("{b} → {w}"));
                }
                rows.push(make_row("moon", primary, join_opt(timeline)));

                let mut stages = Vec::new();
                if let Some(deep) = sleep.deep_min.filter(|&v| v > 0) {
                    let d = format_duration_min(deep, settings.is_en);
                    stages.push(if settings.is_en {
                        format!("Deep {d}")
                    } else {
                        format!("深睡 {d}")
                    });
                }
                if let Some(light) = sleep.light_min.filter(|&v| v > 0) {
                    let d = format_duration_min(light, settings.is_en);
                    stages.push(if settings.is_en {
                        format!("Light {d}")
                    } else {
                        format!("浅睡 {d}")
                    });
                }
                if let Some(rem) = sleep.rem_min.filter(|&v| v > 0) {
                    let d = format_duration_min(rem, settings.is_en);
                    stages.push(format!("REM {d}"));
                }

                let mut metrics = Vec::new();
                if let Some(eff) = sleep.sleep_efficiency.filter(|&v| v > 0) {
                    metrics.push(if settings.is_en {
                        format!("Efficiency {eff}%")
                    } else {
                        format!("效率 {eff}%")
                    });
                }
                if let Some(hr) = sleep.avg_hr.filter(|&v| v > 0) {
                    metrics.push(if settings.is_en {
                        format!("Avg HR {hr} bpm")
                    } else {
                        format!("均心率 {hr} bpm")
                    });
                }
                if !stages.is_empty() || !metrics.is_empty() {
                    let (row_text, row_detail) = if !stages.is_empty() {
                        (stages.join(" · "), join_opt(metrics))
                    } else {
                        (metrics.join(" · "), None)
                    };
                    rows.push(make_row("activity", row_text, row_detail));
                }
            }
        }
        SleepPhase::Idle => {}
    }

    if settings.show_battery && rows.len() < 3 {
        if let Some(dev) = &resolved.device {
            if dev.connected == Some(true) {
                if let Some(bat) = dev.battery {
                    let text = if settings.is_en {
                        format!("Band battery {bat}%")
                    } else {
                        format!("手环电量 {bat}%")
                    };
                    let detail = if dev.charging == Some(true) {
                        Some(if settings.is_en {
                            "Charging".to_string()
                        } else {
                            "充电中".to_string()
                        })
                    } else {
                        None
                    };
                    rows.push(make_row("battery", text, detail));
                }
            }
        }
    }

    rows
}

fn make_row(icon: &str, text: String, detail: Option<String>) -> Value {
    let mut row = Map::new();
    row.insert("icon".to_string(), json!(icon));
    row.insert("text".to_string(), json!(text));
    if let Some(detail) = detail.filter(|s| !s.is_empty()) {
        row.insert("detail".to_string(), json!(detail));
    }
    Value::Object(row)
}

fn join_opt(parts: Vec<String>) -> Option<String> {
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" · "))
    }
}

fn server_supports_display(server: Option<&Value>) -> bool {
    server
        .and_then(|s| s.get("pluginDisplay"))
        .is_some_and(|v| !v.is_null())
}

#[cfg(target_arch = "wasm32")]
#[plugin_fn]
pub fn provide(input: String) -> FnResult<String> {
    Ok(provide_impl(&input))
}

fn provide_impl(input: &str) -> String {
    let sample: SampleInput = serde_json::from_str(input).unwrap_or_default();
    let settings = PluginSettings::load();
    let (device, sleep) = load_bandport_state();
    let resolved = resolve_state(device, sleep, &sample, &settings, now_unix_secs());
    match build_provide_status(&resolved, &sample, &settings) {
        Some(value) => value.to_string(),
        None => "null".to_string(),
    }
}

#[cfg(target_arch = "wasm32")]
#[plugin_fn]
pub fn metadata(input: String) -> FnResult<String> {
    Ok(metadata_impl(&input))
}

fn metadata_impl(input: &str) -> String {
    let sample: SampleInput = serde_json::from_str(input).unwrap_or_default();
    let settings = PluginSettings::load();
    let (device, sleep) = load_bandport_state();
    let resolved = resolve_state(device, sleep, &sample, &settings, now_unix_secs());

    if resolved.phase == SleepPhase::Idle && !settings.show_battery {
        return "{}".to_string();
    }

    let mut plugin_data = Map::new();
    plugin_data.insert("phase".to_string(), json!(resolved.phase.as_str()));
    plugin_data.insert("source".to_string(), json!(resolved.source.as_str()));

    if let Some(dev) = &resolved.device {
        plugin_data.insert(
            "device".to_string(),
            json!({
                "connected": dev.connected,
                "wearing": dev.wearing,
                "charging": dev.charging,
                "asleep": dev.asleep,
                "sleep_mode_enabled": dev.sleep_mode_enabled,
            }),
        );
        if settings.show_battery {
            if let Some(bat) = dev.battery {
                plugin_data.insert("battery".to_string(), json!(bat));
            }
        }
    }

    if matches!(
        resolved.phase,
        SleepPhase::Asleep | SleepPhase::InBed | SleepPhase::AwakeSummary
    ) {
        if let Some(s) = &resolved.sleep {
            plugin_data.insert(
                "sleep".to_string(),
                json!({
                    "sleep_full": s.sleep_full,
                    "is_uncomplete": s.is_uncomplete,
                    "go_bed_time": s.go_bed_time,
                    "bedtime": s.bedtime,
                    "wake_up_time": s.wake_up_time,
                    "out_bed_time": s.out_bed_time,
                    "latency_sec": s.latency_sec,
                    "sleep_duration_min": s.sleep_duration_min,
                    "bed_duration_min": s.bed_duration_min,
                    "deep_min": s.deep_min,
                    "light_min": s.light_min,
                    "rem_min": s.rem_min,
                    "awake_min": s.awake_min,
                    "sleep_efficiency": s.sleep_efficiency,
                    "sleep_quality": s.sleep_quality,
                    "avg_hr": s.avg_hr,
                }),
            );
        }
    }

    if server_supports_display(sample.server.as_ref()) {
        let rows = build_display_rows(&resolved, &settings);
        if !rows.is_empty() {
            plugin_data.insert(
                "display".to_string(),
                json!({
                    "card": "bandport-sleep",
                    "rows": rows,
                }),
            );
        }
    }

    json!({
        "plugins": {
            "bandport-sleep": Value::Object(plugin_data),
        }
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn default_settings() -> PluginSettings {
        PluginSettings {
            override_when_sleeping: true,
            override_when_bedtime: true,
            dnd_as_sleep: DndSleepMode::Off,
            dnd_require_screen_off: true,
            awake_summary_hours: 4,
            show_battery: false,
            is_en: false,
            utc_offset_minutes: 8 * 60,
        }
    }

    #[test]
    fn distinguishes_bedtime_asleep_and_fullsleep_summary() {
        let settings = default_settings();
        let sample = SampleInput::default();
        let now = 1_766_576_000;

        // 1. Sleep mode enabled, not yet asleep -> InBed
        let in_bed = resolve_state(
            Some((
                DeviceState {
                    connected: Some(true),
                    wearing: Some(true),
                    charging: Some(false),
                    asleep: Some(false),
                    sleep_mode_enabled: Some(true),
                    battery: Some(80),
                },
                now - 60,
            )),
            None,
            &sample,
            &settings,
            now,
        );
        assert_eq!(in_bed.phase, SleepPhase::InBed);
        assert_eq!(in_bed.source, SleepSource::Band);

        // 2. Band reports asleep=true -> Asleep
        let asleep = resolve_state(
            Some((
                DeviceState {
                    connected: Some(true),
                    wearing: Some(true),
                    charging: Some(false),
                    asleep: Some(true),
                    sleep_mode_enabled: Some(true),
                    battery: Some(78),
                },
                now,
            )),
            Some((
                SleepReport {
                    sleep_full: Some(0),
                    is_uncomplete: Some(true),
                    go_bed_time: Some(now - 3600),
                    bedtime: Some(now - 2400),
                    wake_up_time: Some(now - 60),
                    ..SleepReport::default()
                },
                now - 30,
            )),
            &sample,
            &settings,
            now,
        );
        assert_eq!(asleep.phase, SleepPhase::Asleep);
        assert_eq!(asleep.source, SleepSource::Band);

        // 3. Woke up and sleep_full=1 arrived -> AwakeSummary
        let awake = resolve_state(
            Some((
                DeviceState {
                    connected: Some(true),
                    wearing: Some(true),
                    charging: Some(false),
                    asleep: Some(false),
                    sleep_mode_enabled: Some(false),
                    battery: Some(74),
                },
                now,
            )),
            Some((
                SleepReport {
                    sleep_full: Some(1),
                    is_uncomplete: Some(false),
                    go_bed_time: Some(now - 26_000),
                    bedtime: Some(now - 24_800),
                    wake_up_time: Some(now - 600),
                    sleep_duration_min: Some(400),
                    deep_min: Some(95),
                    light_min: Some(215),
                    rem_min: Some(90),
                    sleep_efficiency: Some(93),
                    avg_hr: Some(58),
                    ..SleepReport::default()
                },
                now - 10,
            )),
            &sample,
            &settings,
            now,
        );
        assert_eq!(awake.phase, SleepPhase::AwakeSummary);
        let rows = build_display_rows(&awake, &settings);
        assert_eq!(rows.len(), 2);
        assert!(rows[0]["text"].as_str().unwrap().contains("6小时40分"));
        assert!(rows[0]["detail"].as_str().unwrap().contains("上床"));
        assert!(rows[1]["detail"].as_str().unwrap().contains("93%"));
    }

    #[test]
    fn dnd_option_reports_sleep_with_screen_guard() {
        let mut settings = default_settings();
        settings.dnd_as_sleep = DndSleepMode::Asleep;
        settings.dnd_require_screen_off = true;
        let now = 1_766_576_000;

        // Screen interactive & unlocked with DND on -> does not trigger when guard is enabled
        let unlocked = SampleInput {
            screen_locked: Some(false),
            screen_interactive: Some(true),
            do_not_disturb: Some(true),
            server: None,
        };
        let state = resolve_state(None, None, &unlocked, &settings, now);
        assert_eq!(state.phase, SleepPhase::Idle);

        // Screen locked with DND on -> triggers Asleep from Dnd
        let locked = SampleInput {
            screen_locked: Some(true),
            screen_interactive: Some(false),
            do_not_disturb: Some(true),
            server: None,
        };
        let state = resolve_state(None, None, &locked, &settings, now);
        assert_eq!(state.phase, SleepPhase::Asleep);
        assert_eq!(state.source, SleepSource::Dnd);

        // With guard disabled, unlocked DND -> InBed when configured as in_bed
        settings.dnd_as_sleep = DndSleepMode::InBed;
        settings.dnd_require_screen_off = false;
        let state = resolve_state(None, None, &unlocked, &settings, now);
        assert_eq!(state.phase, SleepPhase::InBed);
        assert_eq!(state.source, SleepSource::Dnd);
    }
}
