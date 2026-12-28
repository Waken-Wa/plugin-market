//! Usage collection and status text, ported from the client's former built-in
//! AI agent bridge. File reads go through WASI and see only the folders mounted
//! by `allowed_paths`.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant, UNIX_EPOCH},
};

use chrono::{DateTime, NaiveDate};
use extism_pdk::{http, HttpRequest};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::{AiAgentBridgeConfig, BackendLocale};

/// What the plugin reports; serialized for the UI preview.
#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiAgentStatusPreview {
    pub enabled: bool,
    pub active: bool,
    pub character: String,
    pub mood: String,
    pub active_sources: Vec<String>,
    pub today_tokens: Option<u64>,
    pub today_turns: u64,
    pub bowls_stacked: u8,
    pub magpie_online: bool,
    pub process_name: String,
    pub process_title: String,
}

pub struct AiAgentOverlay {
    pub preview: AiAgentStatusPreview,
    pub metadata_value: Value,
    /// Display rows for servers with plugin cards (metadata.plugins.<id>.display).
    pub display: Value,
}

const PERSONAS: [(&str, &str, &str); 8] = [
    ("whale", "肥鱼", "Chubby Whale"),
    ("claude", "Claude娘", "Claude"),
    ("gpt", "GPT酱", "GPT"),
    ("gemini", "双子酱", "Gemini"),
    ("kimi", "Kimi喵", "Kimi"),
    ("qwen", "千问酱", "Qwen"),
    ("grok", "Grok君", "Grok"),
    ("glm", "智谱酱", "GLM"),
];

const SOURCES: [(&str, &str); 11] = [
    ("antigravity", "Antigravity"),
    ("codex", "Codex"),
    ("claude", "Claude"),
    ("cursor", "Cursor"),
    ("trae", "Trae"),
    ("opencode", "OpenCode"),
    ("magpie", "Magpie"),
    ("whale", "Whale"),
    ("gemini", "Gemini"),
    ("kimi", "Kimi"),
    ("deepseek", "DeepSeek"),
];

pub fn scrub_sensitive_text(input: &str, max_chars: usize) -> String {
    let clean: String = input
        .chars()
        .filter_map(|ch| match ch {
            '\r' | '\n' | '\t' => Some(' '),
            '\u{ad}'
            | '\u{180e}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{feff}' => None,
            _ if ch.is_control() => None,
            _ => Some(ch),
        })
        .collect();
    let mut words = Vec::new();
    for word in clean.split_whitespace() {
        let lower = word.to_ascii_lowercase();
        if lower.contains('\\')
            || lower.contains(":/")
            || [
                "~/",
                "/users/",
                "/home/",
                "/root/",
                "/etc/",
                "/var/",
                "/tmp/",
                "/opt/",
                "/mnt/",
                "/usr/",
                "/private/",
            ]
            .iter()
            .any(|path| lower.contains(path))
        {
            words.push("[path]");
            break;
        }
        if lower.contains("bearer") {
            words.push("[redacted]");
            break;
        }
        if word.contains('@') {
            words.push("[email]");
        } else if ["sk-", "pk-", "ghp_", "gho_", "xoxb-", "aiza"]
            .iter()
            .any(|prefix| lower.contains(prefix))
        {
            words.push("[redacted]");
        } else {
            words.push(word);
        }
    }
    words.join(" ").chars().take(max_chars).collect()
}

pub fn detect_character_from_group_name(name: &str) -> Option<&'static str> {
    let lower = name.to_ascii_lowercase();
    PERSONAS
        .iter()
        .find(|(id, zh, _)| lower.contains(id) || name.contains(zh))
        .map(|persona| persona.0)
        .or_else(|| lower.contains("deepseek").then_some("whale"))
}

fn display_tokens(tokens: u64, granularity: &str) -> Option<u64> {
    match granularity {
        "bucket" => None,
        "exact" => Some(tokens),
        _ => Some((tokens.saturating_add(500) / 1000) * 1000),
    }
}

pub fn format_token_count(tokens: u64, granularity: &str, is_en: bool) -> String {
    match display_tokens(tokens, granularity) {
        None => {
            let labels = if is_en {
                ["standby", "light snack", "full steam", "feasting"]
            } else {
                ["待机省电", "轻度干饭", "火力全开", "狂炫白饭"]
            };
            labels[match tokens {
                0 => 0,
                1..100_000 => 1,
                100_000..500_000 => 2,
                _ => 3,
            }]
            .into()
        }
        Some(count) if granularity == "exact" || tokens == 0 => format!("{count} tokens"),
        Some(_) if tokens < 1000 => "<1k tokens".into(),
        Some(count) => format!("{}k tokens", count / 1000),
    }
}

fn plain_metadata(path: &Path) -> Option<fs::Metadata> {
    let metadata = fs::symlink_metadata(path).ok()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return None;
        }
    }
    (!metadata.is_symlink()).then_some(metadata)
}

fn readable_directory(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && !path
            .iter()
            .any(|part| part.eq_ignore_ascii_case("supplier"))
        && plain_metadata(path).is_some_and(|metadata| metadata.is_dir())
}

fn read_json<Record: DeserializeOwned>(path: &Path) -> Option<Record> {
    let metadata = plain_metadata(path)?;
    if !metadata.is_file() || metadata.len() > 1024 * 1024 {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(1024 * 1024)
        .read_to_end(&mut bytes)
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn read_lines<Record: DeserializeOwned>(path: &Path, limit: u64, mut consume: impl FnMut(Record)) {
    let Some(metadata) = plain_metadata(path).filter(fs::Metadata::is_file) else {
        return;
    };
    let Ok(mut file) = fs::File::open(path) else {
        return;
    };
    let offset = metadata.len().saturating_sub(limit);
    if file.seek(SeekFrom::Start(offset)).is_err() {
        return;
    }
    let mut reader = BufReader::new(file.take(metadata.len() - offset));
    let mut bytes = Vec::new();
    const MAX_LINE: u64 = 4 * 1024 * 1024;
    loop {
        bytes.clear();
        match reader.by_ref().take(MAX_LINE).read_until(b'\n', &mut bytes) {
            Ok(0) | Err(_) => break,
            Ok(size) if size as u64 == MAX_LINE && !bytes.ends_with(b"\n") => {
                if reader.skip_until(b'\n').is_err() {
                    break;
                }
            }
            Ok(_) => {
                if let Ok(record) = serde_json::from_slice(&bytes) {
                    consume(record);
                }
            }
        }
    }
}

/// Each call reads at most this long, so it stays safely inside the host's
/// 2-second call limit even alongside directory checks.
const READ_BUDGET: Duration = Duration::from_millis(450);
const CLAUDE_SCAN_BUDGET: Duration = Duration::from_millis(90);
const MAX_LINE: u64 = 4 * 1024 * 1024;
const FAST_SEEK_THRESHOLD: u64 = 4 * 1024 * 1024;
const FAST_SEEK_BACKTRACK: u64 = 128 * 1024;
const SCAN_CACHE_TTL: Duration = Duration::from_secs(120);

/// Checks if the prefix of `haystack` contains any of the ASCII needles
/// (fast byte scan to skip deserializing multi-megabyte tool-output lines).
fn contains_any_prefix(haystack: &[u8], max_prefix: usize, needles: &[&[u8]]) -> bool {
    let slice = &haystack[..haystack.len().min(max_prefix)];
    needles
        .iter()
        .any(|needle| slice.windows(needle.len()).any(|w| w == *needle))
}

/// Extracts an RFC3339 timestamp following `field` (e.g. `"timestamp":"` or
/// `"created_at":"`) from the prefix of a JSONL line without full JSON parsing.
fn extract_rfc3339_ms(line: &[u8], field: &[u8]) -> Option<i64> {
    let pos = line.windows(field.len()).position(|w| w == field)?;
    let rest = &line[pos + field.len()..];
    let end = rest.iter().position(|&b| b == b'"')?;
    let text = std::str::from_utf8(&rest[..end]).ok()?;
    Some(DateTime::parse_from_rfc3339(text).ok()?.timestamp_millis())
}

/// Reads the next complete line starting at/after `pos` (after skipping the
/// partial line at `pos` when `pos > 0`) and returns `(line_start, ts_ms)`.
fn probe_line_timestamp(
    file: &mut fs::File,
    len: u64,
    pos: u64,
    field: &[u8],
) -> Option<(u64, i64)> {
    let mut cursor = pos;
    if file.seek(SeekFrom::Start(cursor)).is_err() {
        return None;
    }
    let mut buf = [0u8; 64 * 1024];
    if cursor > 0 {
        // Advance past the partial line containing `pos` to the next newline.
        loop {
            let n = file.read(&mut buf).ok()?;
            if n == 0 {
                return None;
            }
            if let Some(nl) = buf[..n].iter().position(|&b| b == b'\n') {
                cursor += (nl + 1) as u64;
                break;
            }
            cursor += n as u64;
            if cursor >= len {
                return None;
            }
        }
    }
    // Try up to 4 consecutive lines from `cursor` to find one with a timestamp.
    for _ in 0..4 {
        if cursor >= len || file.seek(SeekFrom::Start(cursor)).is_err() {
            return None;
        }
        let mut prefix = [0u8; 512];
        let n = file.read(&mut prefix).ok()?;
        if n == 0 {
            return None;
        }
        let slice = &prefix[..n];
        let line_slice = match slice.iter().position(|&b| b == b'\n') {
            Some(nl) => &slice[..nl],
            None => slice,
        };
        if let Some(ts) = extract_rfc3339_ms(line_slice, field) {
            return Some((cursor, ts));
        }
        // Advance to next newline.
        if let Some(nl) = slice.iter().position(|&b| b == b'\n') {
            cursor += (nl + 1) as u64;
        } else {
            cursor += n as u64;
            loop {
                let m = file.read(&mut buf).ok()?;
                if m == 0 {
                    return None;
                }
                if let Some(nl) = buf[..m].iter().position(|&b| b == b'\n') {
                    cursor += (nl + 1) as u64;
                    break;
                }
                cursor += m as u64;
            }
        }
    }
    None
}

/// For large chronological JSONL files (> 4 MiB), binary-searches to a safe
/// line-aligned byte offset just before `day_start_ms` so multi-day logs
/// (e.g. 100+ MiB) don't spend the whole read budget parsing old days.
fn initial_offset_for_today(path: &Path, day_start_ms: i64, field: &[u8]) -> u64 {
    let Some(len) = plain_metadata(path)
        .filter(fs::Metadata::is_file)
        .map(|metadata| metadata.len())
    else {
        return 0;
    };
    if len <= FAST_SEEK_THRESHOLD {
        return 0;
    }
    let Ok(mut file) = fs::File::open(path) else {
        return 0;
    };
    if let Some((_, first_ts)) = probe_line_timestamp(&mut file, len, 0, field) {
        if first_ts >= day_start_ms {
            return 0;
        }
    }
    let mut lo: u64 = 0;
    let mut hi: u64 = len;
    for _ in 0..24 {
        if hi.saturating_sub(lo) <= FAST_SEEK_BACKTRACK {
            break;
        }
        let mid = lo + (hi - lo) / 2;
        match probe_line_timestamp(&mut file, len, mid, field) {
            Some((line_start, ts)) if ts < day_start_ms => lo = line_start.max(mid),
            Some(_) => hi = mid,
            None => hi = mid,
        }
    }
    let target = lo.saturating_sub(FAST_SEEK_BACKTRACK);
    if target == 0 {
        return 0;
    }
    // Align to the next newline boundary.
    if file.seek(SeekFrom::Start(target)).is_err() {
        return 0;
    }
    let reader = BufReader::new(file);
    let mut skip = Vec::new();
    match reader.take(MAX_LINE).read_until(b'\n', &mut skip) {
        Ok(n) if skip.ends_with(b"\n") => target + n as u64,
        _ => 0,
    }
}

/// Reads complete lines after `offset` until the end of the file or `deadline`
/// and returns the offset to continue from. A last line without a newline is
/// still being written and is left for the next call.
fn read_new_lines<Record: DeserializeOwned>(
    path: &Path,
    offset: u64,
    deadline: Instant,
    needles: &[&[u8]],
    mut consume: impl FnMut(Record),
) -> u64 {
    let Some(length) = plain_metadata(path)
        .filter(fs::Metadata::is_file)
        .map(|metadata| metadata.len())
    else {
        return offset;
    };
    let offset = if length < offset { 0 } else { offset };
    if offset >= length || Instant::now() >= deadline {
        return offset;
    }
    let Ok(mut file) = fs::File::open(path) else {
        return offset;
    };
    if file.seek(SeekFrom::Start(offset)).is_err() {
        return offset;
    }
    let mut reader = BufReader::new(file.take(length.saturating_sub(offset)));
    let mut position = offset;
    let mut bytes = Vec::new();
    while Instant::now() < deadline {
        bytes.clear();
        let Ok(size) = reader.by_ref().take(MAX_LINE).read_until(b'\n', &mut bytes) else {
            break;
        };
        if size == 0 {
            break;
        }
        if !bytes.ends_with(b"\n") {
            if size as u64 != MAX_LINE {
                break;
            }
            // An overlong line is skipped like the original reader does.
            match reader.skip_until(b'\n') {
                Ok(skipped) => position += size as u64 + skipped as u64,
                Err(_) => break,
            }
            continue;
        }
        position += size as u64;
        if !needles.is_empty() && !contains_any_prefix(&bytes, 1024, needles) {
            continue;
        }
        if let Ok(record) = serde_json::from_slice(&bytes) {
            consume(record);
        }
    }
    position
}

fn recent_files(root: &Path, now_ms: i64, deadline: Instant) -> (Vec<PathBuf>, bool) {
    let mut pending = vec![root.to_owned()];
    let mut files = Vec::new();
    let mut completed = true;
    while let Some(folder) = pending.pop() {
        if Instant::now() >= deadline {
            completed = false;
            break;
        }
        if !readable_directory(&folder) {
            continue;
        }
        let Ok(entries) = fs::read_dir(folder) else {
            continue;
        };
        for (idx, entry) in entries.flatten().enumerate() {
            if idx % 16 == 15 && Instant::now() >= deadline {
                completed = false;
                break;
            }
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                pending.push(path);
            } else if kind.is_file() && path.extension().is_some_and(|ext| ext == "jsonl") {
                let Some(modified) = entry
                    .metadata()
                    .ok()
                    .and_then(|metadata| metadata.modified().ok())
                    .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                else {
                    continue;
                };
                let age = now_ms.saturating_sub(modified.as_millis() as i64);
                if (0..=36 * 3_600_000).contains(&age) {
                    files.push((modified, path));
                }
            }
        }
        if !completed {
            break;
        }
    }
    files.sort_unstable_by(|left, right| right.cmp(left));
    (
        files.into_iter().take(40).map(|(_, path)| path).collect(),
        completed,
    )
}

/// Resumable directory scanner for large trees (e.g. Claude projects with hundreds
/// of historical logs) so a partial scan finishes across a few polls instead of
/// restarting from scratch and burning the read budget on every call.
#[derive(Default)]
struct IncrementalScan {
    active: bool,
    pending_dirs: Vec<PathBuf>,
    pending_files: Vec<PathBuf>,
    found: Vec<(Duration, PathBuf)>,
    last_completed: Option<Instant>,
}

impl IncrementalScan {
    fn step(&mut self, root: &Path, now_ms: i64, deadline: Instant) -> Option<Vec<PathBuf>> {
        if !self.active {
            if self
                .last_completed
                .is_some_and(|t| t.elapsed() < SCAN_CACHE_TTL)
            {
                return None;
            }
            self.active = true;
            self.pending_dirs.clear();
            self.pending_files.clear();
            self.found.clear();
            self.pending_dirs.push(root.to_owned());
        }

        while Instant::now() < deadline {
            if let Some(path) = self.pending_files.pop() {
                let Some(modified) = plain_metadata(&path)
                    .filter(fs::Metadata::is_file)
                    .and_then(|metadata| metadata.modified().ok())
                    .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                else {
                    continue;
                };
                let age = now_ms.saturating_sub(modified.as_millis() as i64);
                if (0..=36 * 3_600_000).contains(&age) {
                    self.found.push((modified, path));
                }
                continue;
            }
            let Some(folder) = self.pending_dirs.pop() else {
                break;
            };
            if !readable_directory(&folder) {
                continue;
            }
            let Ok(entries) = fs::read_dir(folder) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                if kind.is_dir() {
                    self.pending_dirs.push(path);
                } else if kind.is_file() && path.extension().is_some_and(|ext| ext == "jsonl") {
                    self.pending_files.push(path);
                }
            }
        }

        if self.pending_dirs.is_empty() && self.pending_files.is_empty() {
            let mut files = std::mem::take(&mut self.found);
            files.sort_unstable_by(|left, right| right.cmp(left));
            self.active = false;
            self.last_completed = Some(Instant::now());
            Some(files.into_iter().take(40).map(|(_, path)| path).collect())
        } else {
            None
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Timestamp {
    Number(i64),
    Text(String),
}

impl Timestamp {
    fn millis(&self) -> Option<i64> {
        match self {
            Self::Number(time) if *time < 0 => None,
            Self::Number(time) if *time < 100_000_000_000 => Some(time * 1000),
            Self::Number(time) => Some(*time),
            Self::Text(text) => Some(DateTime::parse_from_rfc3339(text).ok()?.timestamp_millis()),
        }
    }
}

#[derive(Default)]
struct Stats {
    tokens: u64,
    turns: u64,
    latest: Option<i64>,
}

fn local_day(ms: i64) -> Option<NaiveDate> {
    DateTime::from_timestamp_millis(ms + crate::config::utc_offset_ms())
        .map(|date| date.date_naive())
}

fn local_day_start_ms(now_ms: i64) -> i64 {
    let offset = crate::config::utc_offset_ms();
    let local_ms = now_ms + offset;
    let day_ms = 86_400_000i64;
    let start_local = local_ms.div_euclid(day_ms) * day_ms;
    start_local - offset
}

impl Stats {
    fn record_today(&mut self, timestamp: &Timestamp, now_ms: i64) -> bool {
        let Some(time) = timestamp.millis().filter(|time| *time <= now_ms) else {
            return false;
        };
        self.latest = self.latest.max(Some(time));
        local_day(time) == local_day(now_ms)
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Usage {
    #[serde(alias = "total", alias = "totalTokens")]
    total_tokens: u64,
    #[serde(alias = "input", alias = "inputTokens")]
    input_tokens: u64,
    #[serde(alias = "output", alias = "outputTokens")]
    output_tokens: u64,
    #[serde(alias = "cached")]
    cached_input_tokens: u64,
    #[serde(alias = "reasoning")]
    reasoning_output_tokens: u64,
}

impl Usage {
    fn count(&self) -> u64 {
        if self.total_tokens != 0 {
            return self.total_tokens;
        }
        self.input_tokens
            .max(self.cached_input_tokens)
            .saturating_add(self.output_tokens.max(self.reasoning_output_tokens))
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct CodexInfo {
    last_token_usage: Option<Usage>,
    total_token_usage: Option<Usage>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct CodexPayload {
    #[serde(rename = "type")]
    kind: String,
    response_id: Option<String>,
    usage: Option<Usage>,
    turn_token_usage: Option<Usage>,
    last_token_usage: Option<Usage>,
    info: Option<CodexInfo>,
    total_tokens: Option<u64>,
}

#[derive(Deserialize)]
struct CodexEvent {
    timestamp: Timestamp,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    payload: CodexPayload,
}

/// Counters for one Codex session file, as of `offset`.
#[derive(Default)]
struct CodexFile {
    initialized: bool,
    offset: u64,
    started: u64,
    completed: u64,
    records: u64,
    record_tokens: u64,
    has_records: bool,
    legacy: u64,
}

#[derive(Default)]
struct CodexProgress {
    files: HashMap<PathBuf, CodexFile>,
    responses: HashSet<String>,
    latest: Option<i64>,
    last_scan: Option<Instant>,
    cached_paths: Vec<PathBuf>,
}

fn codex_recent_day_files(root: &Path, now_ms: i64, deadline: Instant) -> (Vec<PathBuf>, bool) {
    let Some(today) = local_day(now_ms) else {
        return (Vec::new(), false);
    };
    let has_year_layout = readable_directory(&root.join(today.format("%Y").to_string()))
        || today
            .pred_opt()
            .is_some_and(|d| readable_directory(&root.join(d.format("%Y").to_string())));
    if !has_year_layout {
        return (Vec::new(), false);
    }
    let mut dirs = Vec::with_capacity(3);
    if let Some(yesterday) = today.pred_opt() {
        dirs.push(root.join(yesterday.format("%Y/%m/%d").to_string()));
    }
    dirs.push(root.join(today.format("%Y/%m/%d").to_string()));
    if let Some(tomorrow) = today.succ_opt() {
        dirs.push(root.join(tomorrow.format("%Y/%m/%d").to_string()));
    }
    let mut files = Vec::new();
    for day_dir in dirs {
        if Instant::now() >= deadline {
            break;
        }
        if !readable_directory(&day_dir) {
            continue;
        }
        let (found, _) = recent_files(&day_dir, now_ms, deadline);
        files.extend(found);
    }
    (files, true)
}

fn collect_codex(
    progress: &mut CodexProgress,
    root: &Path,
    now_ms: i64,
    day_start_ms: i64,
    deadline: Instant,
) -> Stats {
    let CodexProgress {
        files,
        responses,
        latest,
        last_scan,
        cached_paths,
    } = progress;
    if !readable_directory(root) {
        return Stats::default();
    }
    let (day_files, used_day_layout) = codex_recent_day_files(root, now_ms, deadline);
    if used_day_layout {
        *cached_paths = day_files;
    } else if last_scan.is_none_or(|t| t.elapsed() >= SCAN_CACHE_TTL) {
        let (found, completed) = recent_files(root, now_ms, deadline);
        if completed || cached_paths.is_empty() {
            *cached_paths = found;
        }
        if completed {
            *last_scan = Some(Instant::now());
        }
    }
    const CODEX_NEEDLES: &[&[u8]] = &[
        b"token_usage_record",
        b"token_count",
        b"task_started",
        b"task_complete",
        b"turn_context",
    ];
    for path in cached_paths.iter() {
        if Instant::now() >= deadline {
            break;
        }
        let file = files.entry(path.clone()).or_default();
        if !file.initialized {
            file.offset = initial_offset_for_today(path, day_start_ms, b"\"timestamp\":\"");
            file.initialized = true;
        }
        let mut tracker = Stats {
            latest: *latest,
            ..Stats::default()
        };
        file.offset = read_new_lines(
            path,
            file.offset,
            deadline,
            CODEX_NEEDLES,
            |event: CodexEvent| {
                let payload = event.payload;
                let kind = if event.kind == "event_msg" {
                    &payload.kind
                } else {
                    &event.kind
                };
                let kind = kind.as_str();
                if !matches!(
                    kind,
                    "task_started"
                        | "task_complete"
                        | "turn_context"
                        | "token_usage_record"
                        | "token_count"
                ) {
                    return;
                }
                file.has_records |= kind == "token_usage_record";
                if !tracker.record_today(&event.timestamp, now_ms) {
                    return;
                }
                match kind {
                    "task_started" => file.started += 1,
                    "task_complete" => file.completed += 1,
                    "token_usage_record" => {
                        if payload
                            .response_id
                            .is_some_and(|id| !id.is_empty() && !responses.insert(id))
                        {
                            return;
                        }
                        file.records += 1;
                        let tokens = payload
                            .usage
                            .or(payload.turn_token_usage)
                            .map_or(payload.total_tokens.unwrap_or_default(), |usage| {
                                usage.count()
                            });
                        file.record_tokens = file.record_tokens.saturating_add(tokens);
                    }
                    "token_count" => {
                        let info = payload.info.unwrap_or_default();
                        if let Some(usage) = info
                            .last_token_usage
                            .or(payload.last_token_usage)
                            .or(payload.usage)
                            .or(payload.turn_token_usage)
                        {
                            file.legacy = file.legacy.saturating_add(usage.count());
                        } else if let Some(total) = info.total_token_usage {
                            file.legacy = file.legacy.max(total.count());
                        }
                    }
                    _ => {}
                }
            },
        );
        *latest = tracker.latest;
    }
    let mut stats = Stats {
        latest: *latest,
        ..Stats::default()
    };
    for file in files.values() {
        stats.turns += if file.completed > 0 {
            file.completed
        } else if file.started > 0 {
            file.started
        } else {
            file.records
        };
        stats.tokens = stats.tokens.saturating_add(file.record_tokens);
        if !file.has_records {
            stats.tokens = stats.tokens.saturating_add(file.legacy);
        }
    }
    stats
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ClaudeUsage {
    input_tokens: u64,
    output_tokens: u64,
    cache_read_input_tokens: u64,
    cache_creation_input_tokens: u64,
}

#[derive(Deserialize)]
struct ClaudeMessage {
    id: Option<String>,
    usage: Option<ClaudeUsage>,
}

#[derive(Deserialize)]
struct ClaudeEvent {
    timestamp: Timestamp,
    #[serde(rename = "type")]
    kind: String,
    subtype: Option<String>,
    message: Option<ClaudeMessage>,
}

/// Counters for one Claude Code project log, as of `offset`.
#[derive(Default)]
struct ClaudeFile {
    initialized: bool,
    offset: u64,
    completed: u64,
    assistants: u64,
}

#[derive(Default)]
struct ClaudeProgress {
    files: HashMap<PathBuf, ClaudeFile>,
    /// Largest token count seen per message ID; later entries only add the difference.
    messages: HashMap<String, u64>,
    tokens: u64,
    latest: Option<i64>,
    scanner: IncrementalScan,
    cached_paths: Vec<PathBuf>,
}

fn collect_claude(
    progress: &mut ClaudeProgress,
    root: &Path,
    now_ms: i64,
    day_start_ms: i64,
    deadline: Instant,
) -> Stats {
    let ClaudeProgress {
        files,
        messages,
        tokens: total_tokens,
        latest,
        scanner,
        cached_paths,
    } = progress;
    if !readable_directory(root) {
        return Stats::default();
    }
    let scan_deadline = deadline.min(Instant::now() + CLAUDE_SCAN_BUDGET);
    if let Some(found) = scanner.step(root, now_ms, scan_deadline) {
        *cached_paths = found;
    }
    const CLAUDE_NEEDLES: &[&[u8]] = &[b"\"assistant\"", b"\"turn_duration\""];
    for path in cached_paths.iter() {
        if Instant::now() >= deadline {
            break;
        }
        let file = files.entry(path.clone()).or_default();
        if !file.initialized {
            file.offset = initial_offset_for_today(path, day_start_ms, b"\"timestamp\":\"");
            file.initialized = true;
        }
        let mut tracker = Stats {
            latest: *latest,
            ..Stats::default()
        };
        file.offset = read_new_lines(
            path,
            file.offset,
            deadline,
            CLAUDE_NEEDLES,
            |event: ClaudeEvent| {
                let duration =
                    event.kind == "system" && event.subtype.as_deref() == Some("turn_duration");
                if (!duration && event.kind != "assistant")
                    || !tracker.record_today(&event.timestamp, now_ms)
                {
                    return;
                }
                if duration {
                    file.completed += 1;
                    return;
                }
                let Some(message) = event.message else { return };
                let usage = message.usage.unwrap_or_default();
                let tokens = usage
                    .input_tokens
                    .saturating_add(usage.output_tokens)
                    .saturating_add(usage.cache_read_input_tokens)
                    .saturating_add(usage.cache_creation_input_tokens);
                let previous = message.id.filter(|id| !id.is_empty()).and_then(|id| {
                    let maximum = tokens.max(messages.get(&id).copied().unwrap_or_default());
                    messages.insert(id, maximum)
                });
                file.assistants += u64::from(previous.is_none());
                *total_tokens = total_tokens
                    .saturating_add(tokens.saturating_sub(previous.unwrap_or_default()));
            },
        );
        *latest = tracker.latest;
    }
    Stats {
        tokens: *total_tokens,
        turns: files
            .values()
            .map(|file| {
                if file.completed > 0 {
                    file.completed
                } else {
                    file.assistants
                }
            })
            .sum(),
        latest: *latest,
    }
}

#[derive(Deserialize)]
struct AntigravityEvent {
    created_at: Timestamp,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    cache_read_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
    #[serde(default)]
    tool_calls: Option<Vec<serde::de::IgnoredAny>>,
}

/// Counters for one Antigravity conversation transcript, as of `offset`.
#[derive(Default)]
struct AntigravityFile {
    initialized: bool,
    offset: u64,
    started: u64,
    completed: u64,
    calls: u64,
    tokens: u64,
}

#[derive(Default)]
struct AntigravityProgress {
    files: HashMap<PathBuf, AntigravityFile>,
    latest: Option<i64>,
    latest_model: Option<(i64, String)>,
}

fn recent_antigravity_transcripts(
    brain_root: &Path,
    now_ms: i64,
    deadline: Instant,
) -> Vec<PathBuf> {
    if !readable_directory(brain_root) {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(brain_root) else {
        return Vec::new();
    };
    let mut files = Vec::new();
    for entry in entries.flatten() {
        if Instant::now() >= deadline {
            break;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if !kind.is_dir() {
            continue;
        }
        let transcript = entry
            .path()
            .join(".system_generated")
            .join("logs")
            .join("transcript.jsonl");
        let Some(modified) = plain_metadata(&transcript)
            .filter(fs::Metadata::is_file)
            .and_then(|metadata| metadata.modified().ok())
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        else {
            continue;
        };
        let age = now_ms.saturating_sub(modified.as_millis() as i64);
        if (0..=36 * 3_600_000).contains(&age) {
            files.push((modified, transcript));
        }
    }
    files.sort_unstable_by(|left, right| right.cmp(left));
    files.into_iter().take(40).map(|(_, path)| path).collect()
}

fn collect_antigravity(
    progress: &mut AntigravityProgress,
    brain_root: &Path,
    now_ms: i64,
    day_start_ms: i64,
    deadline: Instant,
) -> (Stats, Option<&'static str>) {
    let AntigravityProgress {
        files,
        latest,
        latest_model,
    } = progress;
    const ANTIGRAVITY_NEEDLES: &[&[u8]] = &[
        b"\"PLANNER_RESPONSE\"",
        b"\"CHECKPOINT\"",
        b"\"USER_INPUT\"",
    ];
    for path in recent_antigravity_transcripts(brain_root, now_ms, deadline) {
        if Instant::now() >= deadline {
            break;
        }
        let file = files.entry(path.clone()).or_default();
        if !file.initialized {
            file.offset = initial_offset_for_today(&path, day_start_ms, b"\"created_at\":\"");
            file.initialized = true;
        }
        let mut tracker = Stats {
            latest: *latest,
            ..Stats::default()
        };
        file.offset = read_new_lines(
            &path,
            file.offset,
            deadline,
            ANTIGRAVITY_NEEDLES,
            |event: AntigravityEvent| {
                let kind = event.kind.as_str();
                if !matches!(kind, "PLANNER_RESPONSE" | "CHECKPOINT" | "USER_INPUT") {
                    return;
                }
                if !tracker.record_today(&event.created_at, now_ms) {
                    return;
                }
                let ts = event.created_at.millis().unwrap_or_default();
                match kind {
                    "USER_INPUT" => {
                        file.started += 1;
                    }
                    "PLANNER_RESPONSE" | "CHECKPOINT" => {
                        let tokens = event
                            .input_tokens
                            .saturating_add(event.cache_read_tokens)
                            .saturating_add(event.output_tokens);
                        file.tokens = file.tokens.saturating_add(tokens);
                        file.calls += 1;
                        if kind == "PLANNER_RESPONSE"
                            && event.status.as_deref() == Some("DONE")
                            && event.tool_calls.as_ref().is_none_or(Vec::is_empty)
                        {
                            file.completed += 1;
                        }
                        if let Some(model) = event.model.filter(|m| !m.is_empty()) {
                            if latest_model.as_ref().is_none_or(|(prev, _)| ts >= *prev) {
                                *latest_model = Some((ts, model));
                            }
                        }
                    }
                    _ => {}
                }
            },
        );
        *latest = tracker.latest;
    }
    let mut stats = Stats {
        latest: *latest,
        ..Stats::default()
    };
    for file in files.values() {
        stats.tokens = stats.tokens.saturating_add(file.tokens);
        stats.turns += if file.completed > 0 {
            file.completed
        } else if file.started > 0 {
            file.started
        } else {
            file.calls
        };
    }
    let detected = latest_model
        .as_ref()
        .and_then(|(_, model)| detect_character_from_group_name(model));
    (stats, detected)
}

/// Where each log was read up to today. Lives as long as the plugin instance;
/// a new day starts over, and so does a reload.
#[derive(Default)]
struct Progress {
    day: Option<NaiveDate>,
    codex: CodexProgress,
    claude: ClaudeProgress,
    antigravity: AntigravityProgress,
}

static PROGRESS: Mutex<Option<Progress>> = Mutex::new(None);

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct WhaleConfig {
    active_pic_group: Option<String>,
    pic_group: Option<String>,
    widget: Option<Widget>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Widget {
    widget_body: Option<String>,
    pic_group: Option<String>,
    group: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct MagpieConfig {
    port: Option<u16>,
    usage_sources: HashMap<String, SourceConfig>,
}

#[derive(Deserialize)]
struct SourceConfig {
    enabled: Option<bool>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum HookTokens {
    Total(u64),
    Breakdown(Usage),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HookEvent {
    source: Option<String>,
    at: Option<Timestamp>,
    timestamp: Option<Timestamp>,
    completed_at: Option<Timestamp>,
    created_at: Option<Timestamp>,
    timestamp_ms: Option<Timestamp>,
    ts: Option<Timestamp>,
    completed: Option<bool>,
    status: Option<String>,
    kind: Option<String>,
    tokens: Option<HookTokens>,
    usage: Option<HookTokens>,
    #[serde(alias = "total_tokens", alias = "total")]
    total_tokens: Option<u64>,
    #[serde(alias = "input_tokens", alias = "input")]
    input_tokens: Option<u64>,
    #[serde(alias = "output_tokens", alias = "output")]
    output_tokens: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WhaleAuditLine {
    at: Option<Timestamp>,
    /// Required: without it `AuditRecord` would read every flat record as nested.
    data: WhaleAuditData,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WhaleAuditData {
    stage: Option<String>,
    notice: Option<WhaleAuditNotice>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WhaleAuditNotice {
    at: Option<Timestamp>,
    source: Option<String>,
    interrupted: Option<bool>,
    tokens: Option<Usage>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum AuditRecord {
    Nested(WhaleAuditLine),
    Flat(HookEvent),
}

fn normalize_source_id(raw: &str) -> Option<&'static str> {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.starts_with("antigravity") {
        return Some("antigravity");
    }
    if lower.starts_with("claude") {
        return Some("claude");
    }
    if lower.starts_with("codex") || lower.starts_with("openai") {
        return Some("codex");
    }
    if lower.starts_with("kimi") {
        return Some("kimi");
    }
    if lower.starts_with("gemini") {
        return Some("gemini");
    }
    if lower.starts_with("cursor") {
        return Some("cursor");
    }
    if lower.starts_with("trae") {
        return Some("trae");
    }
    if lower.starts_with("opencode") {
        return Some("opencode");
    }
    if lower.starts_with("deepseek") {
        return Some("deepseek");
    }
    if lower.starts_with("whale") {
        return Some("whale");
    }
    if lower.starts_with("magpie") {
        return Some("magpie");
    }
    SOURCES
        .iter()
        .find(|(id, _)| *id == lower)
        .map(|(id, _)| *id)
}

#[derive(Default)]
struct Activity {
    sources: BTreeMap<&'static str, Stats>,
    audit_sources: BTreeMap<&'static str, Stats>,
    character: Option<&'static str>,
    antigravity_character: Option<&'static str>,
    magpie_character: Option<&'static str>,
}

fn discover_whale_dir(candidates: &[&'static str]) -> Option<&'static Path> {
    let mut fallback: Option<&'static Path> = None;
    for &candidate in candidates {
        let path = Path::new(candidate);
        if !readable_directory(path) {
            continue;
        }
        if plain_metadata(&path.join("config.json")).is_some_and(|m| m.is_file())
            || plain_metadata(&path.join("magpie.json")).is_some_and(|m| m.is_file())
        {
            return Some(path);
        }
        if fallback.is_none() {
            fallback = Some(path);
        }
    }
    fallback
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct MagpieGateway {
    addr: Option<String>,
    port: Option<u16>,
}

fn discover_magpie_port(magpie_root: &Path) -> Option<u16> {
    if !readable_directory(magpie_root) {
        return None;
    }
    let gateway = read_json::<MagpieGateway>(&magpie_root.join("gateway.json"))?;
    gateway.port.filter(|port| *port > 0).or_else(|| {
        gateway
            .addr
            .as_deref()
            .and_then(|addr| addr.rsplit(':').next())
            .and_then(|part| part.parse::<u16>().ok())
            .filter(|port| *port > 0)
    })
}

fn collect_whale(root: &Path, now_ms: i64) -> Activity {
    let mut activity = Activity::default();
    if !readable_directory(root) {
        return activity;
    }
    let magpie = read_json::<MagpieConfig>(&root.join("magpie.json")).unwrap_or_default();
    let config = read_json::<WhaleConfig>(&root.join("config.json")).unwrap_or_default();
    activity.character = [
        config.active_pic_group.as_deref(),
        config.pic_group.as_deref(),
        config
            .widget
            .as_ref()
            .and_then(|widget| widget.widget_body.as_deref()),
        config
            .widget
            .as_ref()
            .and_then(|widget| widget.pic_group.as_deref()),
        config
            .widget
            .as_ref()
            .and_then(|widget| widget.group.as_deref()),
    ]
    .into_iter()
    .flatten()
    .find_map(detect_character_from_group_name);

    let enabled = |source: &str| {
        magpie
            .usage_sources
            .get(source)
            .and_then(|entry| entry.enabled)
            != Some(false)
    };
    let add_hook = |target: &mut BTreeMap<&'static str, Stats>, source: &str, event: HookEvent| {
        let Some(id) = normalize_source_id(source).filter(|id| enabled(id)) else {
            return;
        };
        let Some(time) = event
            .at
            .or(event.timestamp)
            .or(event.completed_at)
            .or(event.created_at)
            .or(event.timestamp_ms)
            .or(event.ts)
        else {
            return;
        };
        let stats = target.entry(id).or_default();
        if !stats.record_today(&time, now_ms) {
            return;
        }
        let completed = event.completed != Some(false)
            && !matches!(
                event.status.or(event.kind).as_deref(),
                Some(
                    "started"
                        | "running"
                        | "failed"
                        | "error"
                        | "cancelled"
                        | "canceled"
                        | "task_started"
                )
            );
        let tokens = match event.tokens.or(event.usage) {
            Some(HookTokens::Total(total)) => total,
            Some(HookTokens::Breakdown(usage)) if usage.total_tokens > 0 => usage.total_tokens,
            Some(HookTokens::Breakdown(usage)) => usage
                .input_tokens
                .saturating_add(usage.output_tokens)
                .saturating_add(usage.cached_input_tokens)
                .saturating_add(usage.reasoning_output_tokens),
            None => event.total_tokens.unwrap_or_else(|| {
                event
                    .input_tokens
                    .unwrap_or_default()
                    .saturating_add(event.output_tokens.unwrap_or_default())
            }),
        };
        stats.tokens = stats.tokens.saturating_add(tokens);
        stats.turns += u64::from(completed);
    };
    let hooks = root.join("usage-events");
    if readable_directory(&hooks) {
        for source in ["cursor", "trae"] {
            let folder = hooks.join(source);
            if !enabled(source) || !readable_directory(&folder) {
                continue;
            }
            if let Ok(entries) = fs::read_dir(folder) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.extension().is_some_and(|ext| ext == "json") {
                        if let Some(event) = read_json(&path) {
                            add_hook(&mut activity.sources, source, event);
                        }
                    }
                }
            }
        }
    }
    read_lines(
        &root.join("usage-audit.jsonl"),
        512 * 1024,
        |record: AuditRecord| match record {
            AuditRecord::Nested(line) => {
                let data = line.data;
                if data.stage.as_deref() != Some("complete") {
                    return;
                }
                let Some(notice) = data.notice else { return };
                let Some(source) = notice.source.as_deref().and_then(normalize_source_id) else {
                    return;
                };
                if !enabled(source) {
                    return;
                }
                let Some(time) = notice.at.or(line.at) else {
                    return;
                };
                let stats = activity.audit_sources.entry(source).or_default();
                if !stats.record_today(&time, now_ms) {
                    return;
                }
                if let Some(usage) = notice.tokens {
                    stats.tokens = stats.tokens.saturating_add(usage.count());
                }
                if notice.interrupted != Some(true) {
                    stats.turns += 1;
                }
            }
            AuditRecord::Flat(mut event) => {
                if let Some(source) = event.source.take() {
                    add_hook(&mut activity.audit_sources, &source, event);
                }
            }
        },
    );
    activity
}

fn low_quota(value: &Value) -> bool {
    if value["enabled"] == false
        || value["active"] == false
        || value["unlimited"] == true
        || value["aside"] == true
        || value["readError"].is_string()
        || value["error"].is_string()
    {
        return false;
    }
    let has_total = value["total"].as_f64().is_some_and(|total| total > 0.0);
    let total = value["total"]
        .as_f64()
        .filter(|total| *total > 0.0)
        .unwrap_or(1.0);
    let remaining_low = value["remaining"].as_f64().is_some_and(|remaining| {
        if has_total {
            remaining <= total * 0.1
        } else if value["used"].is_number() {
            // Magpie windows report `used` and `remaining` as 0..100 percentages.
            remaining <= 10.0
        } else {
            remaining <= 0.1
        }
    });
    ["lowQuota", "low", "exhausted"]
        .iter()
        .any(|key| value[*key] == true)
        || ["remainingPercent", "remaining_percent"]
            .iter()
            .any(|key| value[*key].as_f64().is_some_and(|percent| percent <= 10.0))
        || value["remainingFraction"]
            .as_f64()
            .is_some_and(|fraction| fraction <= 0.1)
        || remaining_low
        || value.get("quota").is_some_and(low_quota)
        || ["providers", "quotas", "windows"].iter().any(|key| {
            value[*key]
                .as_object()
                .is_some_and(|map| map.values().any(low_quota))
                || value[*key]
                    .as_array()
                    .is_some_and(|items| items.iter().any(low_quota))
        })
        || value
            .as_array()
            .is_some_and(|items| items.iter().any(low_quota))
}

/// Whether any quota is low; `None` when the port does not answer like Magpie.
fn magpie_low_quota(port: u16) -> Option<bool> {
    // Goes through the host's HTTP client; plugin.yaml allows only 127.0.0.1.
    let request = HttpRequest::new(format!("http://127.0.0.1:{port}/v1/magpie/quotas"));
    let response = http::request::<String>(&request, None).ok()?;
    if !(200..300).contains(&response.status_code()) {
        return None;
    }
    let quotas: Value = serde_json::from_slice(&response.body()).ok()?;
    let data = quotas.get("data").unwrap_or(&quotas);
    (data.is_object() || data.is_array()).then(|| low_quota(data))
}

/// `rows` holds only the newest requests, at most 500; `by` sums the whole day.
#[derive(Deserialize)]
struct MagpieUsageResponse {
    rows: Vec<MagpieUsageRow>,
    by: MagpieUsageTotals,
}

#[derive(Deserialize)]
struct MagpieUsageTotals {
    agent: Vec<MagpieAgentTotal>,
}

#[derive(Deserialize)]
struct MagpieAgentTotal {
    id: String,
    name: String,
    calls: u64,
    errors: u64,
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
}

#[derive(Deserialize)]
struct MagpieUsageRow {
    t: Option<Timestamp>,
    agent: Option<String>,
    #[serde(rename = "agentName")]
    agent_name: Option<String>,
    source: Option<String>,
    kind: Option<String>,
    model: Option<String>,
}

fn magpie_source(id: Option<&str>, name: Option<&str>) -> &'static str {
    id.and_then(normalize_source_id)
        .or_else(|| name.and_then(normalize_source_id))
        .unwrap_or("magpie")
}

/// Today's usage of every agent routed through or tracked by Magpie, and the
/// persona matching the latest model.
fn magpie_usage(
    port: u16,
    now_ms: i64,
) -> Option<(BTreeMap<&'static str, Stats>, Option<&'static str>)> {
    let request = HttpRequest::new(format!(
        "http://127.0.0.1:{port}/v1/magpie/usage/requests?period=today&limit=500"
    ));
    let response = http::request::<String>(&request, None).ok()?;
    if !(200..300).contains(&response.status_code()) {
        return None;
    }
    let usage: MagpieUsageResponse = serde_json::from_slice(&response.body()).ok()?;
    let mut sources: BTreeMap<&'static str, Stats> = BTreeMap::new();
    for total in usage.by.agent {
        let stats = sources
            .entry(magpie_source(Some(&total.id), Some(&total.name)))
            .or_default();
        stats.tokens = stats
            .tokens
            .saturating_add(total.input)
            .saturating_add(total.output)
            .saturating_add(total.cache_read)
            .saturating_add(total.cache_write);
        stats.turns += total.calls.saturating_sub(total.errors);
    }
    let mut latest_model: Option<(i64, String)> = None;
    for row in usage.rows {
        if row.source.as_deref() == Some("probe") || row.kind.as_deref() == Some("model_list") {
            continue;
        }
        let Some(time) = row.t else { continue };
        let source = magpie_source(row.agent.as_deref(), row.agent_name.as_deref());
        if !sources
            .entry(source)
            .or_default()
            .record_today(&time, now_ms)
        {
            continue;
        }
        if let Some(model) = row.model.filter(|m| !m.is_empty()) {
            let ts = time.millis().unwrap_or_default();
            if latest_model.as_ref().is_none_or(|(prev, _)| ts >= *prev) {
                latest_model = Some((ts, model));
            }
        }
    }
    let character = latest_model
        .as_ref()
        .and_then(|(_, model)| detect_character_from_group_name(model));
    Some((sources, character))
}

/// What Magpie last answered.
struct MagpieSnapshot {
    day: Option<NaiveDate>,
    low_quota: bool,
    sources: BTreeMap<&'static str, Stats>,
    character: Option<&'static str>,
}

struct Magpie {
    /// Usage requests in a row that were aborted.
    failures: u32,
    next_request: Option<Instant>,
    /// Quota requests in a row that were aborted.
    quota_failures: u32,
    next_quota_request: Option<Instant>,
    low_quota: bool,
    snapshot: Option<MagpieSnapshot>,
}

static MAGPIE: Mutex<Magpie> = Mutex::new(Magpie {
    failures: 0,
    next_request: None,
    quota_failures: 0,
    next_quota_request: None,
    low_quota: false,
    snapshot: None,
});

const MAGPIE_INTERVAL: Duration = Duration::from_secs(10);
/// `/v1/magpie/quotas` may trigger live upstream refreshes (1s+), so poll it on
/// a slower cadence than local `/v1/magpie/usage/requests`.
const MAGPIE_QUOTA_INTERVAL: Duration = Duration::from_secs(180);
const MAGPIE_QUOTA_MAX_ELAPSED: Duration = Duration::from_millis(450);
/// Doubles with every failure in a row, up to 16 minutes. An aborted call never
/// gives its stack back, and the plugin breaks after about 1000 of them.
const MAGPIE_RETRY: Duration = Duration::from_secs(60);
const MAGPIE_RETRY_DOUBLINGS: u32 = 4;

/// The configured port, or the one Magpie or Whale wrote down. `None` when
/// Magpie is not installed.
fn magpie_port(settings: &AiAgentBridgeConfig) -> Option<u16> {
    let default_port = AiAgentBridgeConfig::default().magpie_port;
    if settings.magpie_port != 0 && settings.magpie_port != default_port {
        return Some(settings.magpie_port);
    }
    let magpie_root = Path::new(MAGPIE_CONFIG_DIR);
    discover_magpie_port(magpie_root)
        .or_else(|| {
            let whale = discover_whale_dir(&WHALE_CANDIDATE_DIRS)?;
            read_json::<MagpieConfig>(&whale.join("magpie.json"))?
                .port
                .filter(|port| *port > 0)
        })
        .or_else(|| readable_directory(magpie_root).then_some(default_port))
}

/// Asks Magpie for usage and quotas; `collect_ai_agent_overlay` uses the answer.
///
/// When a request fails or runs into the 2-second call limit, the host aborts
/// the whole hook call and nothing after the request runs. So this is called
/// from a hook whose result does not matter, holds no lock during a request,
/// and sets up the retry beforehand. Fast local usage is fetched first so a
/// slow upstream refresh on `/v1/magpie/quotas` never drops today's usage or
/// forces a multi-minute blackout. `now` skips the wait, for a user's click.
pub fn refresh_magpie(settings: &AiAgentBridgeConfig, now: bool) {
    let call_start = Instant::now();
    let (usage_due, quota_due, had_snapshot) = {
        let mut magpie = MAGPIE.lock().unwrap();
        let usage_due = now || magpie.next_request.is_none_or(|at| Instant::now() >= at);
        let quota_due = now
            || magpie
                .next_quota_request
                .is_none_or(|at| Instant::now() >= at);
        if !usage_due && !quota_due {
            return;
        }
        let had_snapshot = magpie.snapshot.is_some();
        if usage_due {
            let wait = MAGPIE_RETRY * (1 << magpie.failures.min(MAGPIE_RETRY_DOUBLINGS));
            magpie.failures += 1;
            magpie.next_request = Some(Instant::now() + wait);
            magpie.snapshot = None;
        }
        (usage_due, quota_due, had_snapshot)
    };
    if !settings.enable_magpie_probe {
        let mut magpie = MAGPIE.lock().unwrap();
        magpie.snapshot = None;
        magpie.low_quota = false;
        magpie.next_request = Some(Instant::now() + MAGPIE_INTERVAL);
        magpie.next_quota_request = Some(Instant::now() + MAGPIE_QUOTA_INTERVAL);
        return;
    }
    let Some(port) = magpie_port(settings) else {
        if quota_due {
            let mut magpie = MAGPIE.lock().unwrap();
            let wait = MAGPIE_RETRY * (1 << magpie.quota_failures.min(MAGPIE_RETRY_DOUBLINGS));
            magpie.quota_failures += 1;
            magpie.next_quota_request = Some(Instant::now() + wait);
        }
        return;
    };
    let now_ms = crate::config::now_millis();
    let today = local_day(now_ms);
    let mut usage_ok = false;
    if usage_due {
        let usage = magpie_usage(port, now_ms);
        let mut magpie = MAGPIE.lock().unwrap();
        magpie.failures = 0;
        magpie.next_request = Some(Instant::now() + MAGPIE_INTERVAL);
        if let Some((sources, character)) = usage {
            usage_ok = true;
            magpie.snapshot = Some(MagpieSnapshot {
                day: today,
                low_quota: magpie.low_quota,
                sources,
                character,
            });
        }
    }

    let skip_cold_start = usage_due && !had_snapshot && usage_ok && !now;
    if quota_due && !skip_cold_start && call_start.elapsed() <= MAGPIE_QUOTA_MAX_ELAPSED {
        {
            let mut magpie = MAGPIE.lock().unwrap();
            let wait = MAGPIE_RETRY * (1 << magpie.quota_failures.min(MAGPIE_RETRY_DOUBLINGS));
            magpie.quota_failures += 1;
            magpie.next_quota_request = Some(Instant::now() + wait);
        }
        let low = magpie_low_quota(port);
        let mut magpie = MAGPIE.lock().unwrap();
        magpie.quota_failures = 0;
        magpie.next_quota_request = Some(Instant::now() + MAGPIE_QUOTA_INTERVAL);
        if let Some(low_quota) = low {
            magpie.low_quota = low_quota;
            if let Some(snapshot) = magpie.snapshot.as_mut() {
                snapshot.low_quota = low_quota;
            } else {
                magpie.snapshot = Some(MagpieSnapshot {
                    day: today,
                    low_quota,
                    sources: BTreeMap::new(),
                    character: None,
                });
            }
        } else if !usage_ok {
            magpie.low_quota = false;
        }
    }
}

fn format_overlay(
    config: &AiAgentBridgeConfig,
    locale: BackendLocale,
    activity: Activity,
    magpie: Option<&MagpieSnapshot>,
    now_ms: i64,
) -> AiAgentOverlay {
    let low_quota = magpie.is_some_and(|magpie| magpie.low_quota);
    let cutoff = now_ms - i64::from(config.active_window_minutes.clamp(1, 120)) * 60_000;
    let mut active_sources = Vec::new();
    let mut tokens = 0u64;
    let mut turns = 0u64;
    let mut dominant = None;
    for (source, stats) in activity.sources {
        tokens = tokens.saturating_add(stats.tokens);
        turns = turns.saturating_add(stats.turns);
        if stats.latest.is_some_and(|time| time >= cutoff) {
            active_sources.push(source.to_owned());
            if dominant.is_none_or(|(_, maximum)| stats.tokens > maximum) {
                dominant = Some((source, stats.tokens));
            }
        }
    }
    let auto = activity.character.unwrap_or(match dominant {
        Some(("antigravity", _)) => activity
            .antigravity_character
            .or(activity.magpie_character)
            .unwrap_or("gemini"),
        Some(("claude", _)) => "claude",
        Some(("codex", _)) => "gpt",
        Some(("kimi", _)) => "kimi",
        Some(("gemini", _)) => "gemini",
        _ => activity.magpie_character.unwrap_or("whale"),
    });
    let (character, zh, en) = PERSONAS
        .iter()
        .find(|(id, _, _)| *id == config.character)
        .or_else(|| PERSONAS.iter().find(|(id, _, _)| *id == auto))
        .copied()
        .unwrap_or(PERSONAS[0]);
    let mood = if low_quota {
        "exhausted"
    } else if active_sources.is_empty() {
        "idle"
    } else if tokens >= config.feast_threshold_tokens {
        "feasting"
    } else {
        "working"
    };
    let bowls = ((turns / 3) + u64::from(turns > 0)).min(10) as u8;
    let is_en = locale.is_en();
    let owner = scrub_sensitive_text(&config.owner_label, 32);
    let owner = if !owner.is_empty() {
        owner.as_str()
    } else if is_en {
        "you"
    } else {
        "主人"
    };
    let process_name = match (is_en, mood) {
        (true, "idle") => format!("{en} · Napping by the desk"),
        (true, "exhausted") => format!("{en} · Running on crumbs"),
        (true, "feasting") => format!("{en} · Devouring tokens for {owner}"),
        (true, _) => format!("{en} · Coding for {owner}"),
        (false, "idle") => format!("{zh} · 桌边打盹中"),
        (false, "exhausted") => format!("{zh} · 余粮告急，等投喂"),
        (false, "feasting") => format!("{zh} · 替{owner}狂炫白饭中"),
        (false, _) => format!("{zh} · 替{owner}敲代码中"),
    };
    let labels = SOURCES
        .iter()
        .filter(|(id, _)| active_sources.iter().any(|source| source == id))
        .map(|(_, label)| *label)
        .collect::<Vec<_>>()
        .join("+");
    let count = format_token_count(tokens, &config.token_granularity, is_en);
    let process_title = match (is_en, labels.is_empty()) {
        (true, true) => format!("Agents resting · {count} today"),
        (true, false) => format!("{bowls} bowls stacked · {count} today · {labels} on duty"),
        (false, true) => format!("暂无Agent开工 · 今日累计 {count}"),
        (false, false) => format!("头顶{bowls}只铁盆 · 今日已干饭 {count} · {labels}协作中"),
    };
    let preview = AiAgentStatusPreview {
        enabled: config.enabled,
        active: !active_sources.is_empty() || low_quota,
        character: character.into(),
        mood: mood.into(),
        active_sources,
        today_tokens: display_tokens(tokens, &config.token_granularity),
        today_turns: turns,
        bowls_stacked: bowls,
        magpie_online: magpie.is_some(),
        process_name,
        process_title,
    };
    let metadata_value = json!({
        "character": character,
        "mood": mood,
        "activeSources": preview.active_sources,
        "todayTokens": preview.today_tokens,
        "todayTurns": turns,
        "bowlsStacked": bowls,
        "magpieOnline": magpie.is_some(),
        "sanitized": true,
    });
    let mood_label = match (is_en, mood) {
        (true, "idle") => "napping",
        (true, "exhausted") => "low on quota",
        (true, "feasting") => "feasting",
        (true, _) => "working",
        (false, "idle") => "打盹中",
        (false, "exhausted") => "余粮告急",
        (false, "feasting") => "狂炫中",
        (false, _) => "工作中",
    };
    let sources = labels.replace('+', " + ");
    let detail = match (is_en, sources.is_empty()) {
        (true, true) => format!("{count} today, {turns} turns"),
        (true, false) => format!("{count} today, {turns} turns, {sources}"),
        (false, true) => format!("今日 {count}，{turns} 轮"),
        (false, false) => format!("今日 {count}，{turns} 轮，{sources}"),
    };
    let display = json!({
        "card": "agent",
        "rows": [{ "icon": "bot", "text": format!("{} {mood_label}", if is_en { en } else { zh }), "detail": detail }],
    });
    AiAgentOverlay {
        preview,
        metadata_value,
        display,
    }
}

/// Mount points from `allowed_paths` in plugin.yaml. A folder that does not
/// exist on this machine is not mounted, and reading it finds nothing.
const WHALE_CANDIDATE_DIRS: [&str; 3] = ["/whale", "/whale-desktop", "/whale-appdata"];
const MAGPIE_CONFIG_DIR: &str = "/magpie";
const ANTIGRAVITY_BRAIN_DIR: &str = "/antigravity-brain";
const CODEX_SESSIONS_DIR: &str = "/codex/sessions";
const CLAUDE_PROJECTS_DIR: &str = "/claude/projects";

pub fn collect_ai_agent_overlay(
    settings: &AiAgentBridgeConfig,
    locale: BackendLocale,
) -> AiAgentOverlay {
    let now_ms = crate::config::now_millis();
    let day_start_ms = local_day_start_ms(now_ms);
    let deadline = Instant::now() + READ_BUDGET;
    let mut slot = PROGRESS.lock().unwrap();
    let today = local_day(now_ms);
    if slot.as_ref().is_none_or(|progress| progress.day != today) {
        *slot = Some(Progress {
            day: today,
            ..Progress::default()
        });
    }
    let progress = slot.as_mut().expect("progress set above");
    let mut activity = discover_whale_dir(&WHALE_CANDIDATE_DIRS)
        .map(|dir| collect_whale(dir, now_ms))
        .unwrap_or_default();
    let (antigravity_stats, antigravity_char) = collect_antigravity(
        &mut progress.antigravity,
        Path::new(ANTIGRAVITY_BRAIN_DIR),
        now_ms,
        day_start_ms,
        deadline,
    );
    activity.antigravity_character = antigravity_char;
    for (source, stats) in [
        ("antigravity", antigravity_stats),
        (
            "codex",
            collect_codex(
                &mut progress.codex,
                Path::new(CODEX_SESSIONS_DIR),
                now_ms,
                day_start_ms,
                deadline,
            ),
        ),
        (
            "claude",
            collect_claude(
                &mut progress.claude,
                Path::new(CLAUDE_PROJECTS_DIR),
                now_ms,
                day_start_ms,
                deadline,
            ),
        ),
    ] {
        let totals = activity.sources.entry(source).or_default();
        totals.tokens = totals.tokens.saturating_add(stats.tokens);
        totals.turns = totals.turns.saturating_add(stats.turns);
        totals.latest = totals.latest.max(stats.latest);
    }
    // Fold Whale audit records only for sources that had no native log data
    // today, preventing double-counting when both native logs and audit exist.
    let audit_sources = std::mem::take(&mut activity.audit_sources);
    for (source, stats) in audit_sources {
        let has_native = activity
            .sources
            .get(source)
            .is_some_and(|existing| existing.tokens > 0 || existing.turns > 0);
        if !has_native {
            let totals = activity.sources.entry(source).or_default();
            totals.tokens = totals.tokens.saturating_add(stats.tokens);
            totals.turns = totals.turns.saturating_add(stats.turns);
            totals.latest = totals.latest.max(stats.latest);
        }
    }
    let magpie = MAGPIE.lock().unwrap();
    let snapshot = magpie
        .snapshot
        .as_ref()
        .filter(|snapshot| snapshot.day == today);
    if let Some(usage) = snapshot {
        activity.magpie_character = usage.character;
        for (source, stats) in &usage.sources {
            let totals = activity.sources.entry(source).or_default();
            // Native logs win, so that nothing is counted twice.
            if totals.tokens == 0 && totals.turns == 0 {
                totals.tokens = stats.tokens;
                totals.turns = stats.turns;
            }
            totals.latest = totals.latest.max(stats.latest);
        }
    }
    format_overlay(settings, locale, activity, snapshot, now_ms)
}
