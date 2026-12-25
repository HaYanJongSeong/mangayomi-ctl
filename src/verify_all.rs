//! `verify-all`: DB의 added=true 영상 확장 전체를 harness 결과 URL로 재생 검증.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use serde_json::{Value, json};

use crate::db::Db;
use crate::object::Obj;
use crate::video::{self, CheckOptions, CheckReport, DEFAULT_UA};

/// Arguments for `mgctl verify-all`.
pub struct VerifyAllArgs {
    pub ext_dir: PathBuf,
    pub results: Vec<PathBuf>,
    pub workers: usize,
    pub json_out: Option<PathBuf>,
    pub timeout_secs: u64,
    pub no_decode: bool,
    pub urls_per_ext: usize,
    pub filter: Option<String>,
}

struct AddedSource {
    id: i64,
    name: String,
    lang: String,
    base_url: String,
}

struct ExtFile {
    path: PathBuf,
    name: Option<String>,
    base_url: Option<String>,
    item_type: Option<i64>,
}

struct HarnessFile {
    path: PathBuf,
    value: Value,
    keys: HashSet<String>,
    order: usize,
}

struct RawCandidate {
    url: String,
    ua: Option<String>,
    referer: Option<String>,
}

struct Task {
    row_index: usize,
    url: String,
    ua: String,
    referer: String,
}

struct PendingRow {
    ext: String,
    lang: String,
    base_url: String,
    ext_file: Option<String>,
    url: String,
    referer: String,
    ua: String,
    result_source: String,
    note: Option<String>,
}

struct Row {
    pending: PendingRow,
    report: Option<CheckReport>,
    pass: bool,
    verdict: String,
    reason: Option<String>,
}

/// Runs the full verification matrix and prints the table.
pub fn verify_all_command(db: &Db, args: &VerifyAllArgs) -> Result<()> {
    let sources = load_added_video_sources(db)?;
    let ext_files = scan_ext_dir(&args.ext_dir)?;
    let result_dirs = resolve_result_dirs(&args.results);
    let harness_files = scan_harness_files(&result_dirs);
    println!(
        "verify-all: DB added=true 영상 확장 {}개 | extensions={}개({}) | harness JSON {}개 ({})",
        sources.len(),
        ext_files.len(),
        args.ext_dir.display(),
        harness_files.len(),
        result_dirs
            .iter()
            .map(|dir| dir.display().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    );
    let mut pending_rows: Vec<PendingRow> = Vec::new();
    let mut tasks: Vec<Task> = Vec::new();
    for source in &sources {
        if let Some(filter) = &args.filter
            && !source.name.to_lowercase().contains(&filter.to_lowercase())
        {
            continue;
        }
        let ext = ext_files.iter().find(|file| matches_source(file, source));
        let matched = matching_harness(&harness_files, source, ext);
        let mut candidates: Vec<(RawCandidate, &HarnessFile)> = Vec::new();
        let mut note: Option<String> = None;
        for harness in &matched {
            let extracted = extract_candidates(&harness.value);
            if extracted.is_empty() {
                if note.is_none() {
                    note = harness_note(&harness.value);
                }
                continue;
            }
            for candidate in extracted {
                candidates.push((candidate, harness));
            }
            if !candidates.is_empty() {
                // Prefer the first harness file that actually produced URLs,
                // unless it yields fewer than requested (keep filling below).
                if candidates.len() >= args.urls_per_ext {
                    break;
                }
            }
        }
        let ext_path = ext.map(|file| file.path.display().to_string());
        let fallback_base = if source.base_url.is_empty() {
            ext.and_then(|file| file.base_url.clone())
                .unwrap_or_default()
        } else {
            source.base_url.clone()
        };
        if candidates.is_empty() {
            let row = PendingRow {
                ext: source.name.clone(),
                lang: source.lang.clone(),
                base_url: fallback_base,
                ext_file: ext_path,
                url: String::new(),
                referer: String::new(),
                ua: String::new(),
                result_source: matched
                    .iter()
                    .map(|harness| harness.path.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", "),
                note: note.clone(),
            };
            pending_rows.push(row);
            continue;
        }
        let mut seen: HashSet<String> = HashSet::new();
        let mut taken = 0usize;
        for (candidate, harness) in candidates {
            if taken >= args.urls_per_ext {
                break;
            }
            if !seen.insert(candidate.url.clone()) {
                continue;
            }
            let referer = candidate.referer.clone().unwrap_or_else(|| {
                if fallback_base.is_empty() {
                    video::origin_referer(&candidate.url).unwrap_or_default()
                } else {
                    format!("{}/", fallback_base.trim_end_matches('/'))
                }
            });
            let ua = candidate
                .ua
                .clone()
                .unwrap_or_else(|| DEFAULT_UA.to_owned());
            let row_index = pending_rows.len();
            pending_rows.push(PendingRow {
                ext: source.name.clone(),
                lang: source.lang.clone(),
                base_url: fallback_base.clone(),
                ext_file: ext_path.clone(),
                url: candidate.url.clone(),
                referer: referer.clone(),
                ua: ua.clone(),
                result_source: harness.path.display().to_string(),
                note: None,
            });
            tasks.push(Task {
                row_index,
                url: candidate.url,
                ua,
                referer,
            });
            taken += 1;
        }
    }

    let rows = run_tasks(&tasks, pending_rows, args);

    print_table(&rows);
    let summary = summarize(&rows);
    println!();
    println!(
        "요약: 총 {} | 통과 {} | 실패 {} | 사유별 {}",
        rows.len(),
        summary.pass,
        summary.fail,
        format_reason_counts(&summary.reasons)
    );
    if let Some(path) = &args.json_out {
        let payload = json!({
            "tool": "mgctl verify-all",
            "generated_at_unix": unix_now(),
            "ext_dir": args.ext_dir.display().to_string(),
            "results_dirs": result_dirs.iter().map(|dir| dir.display().to_string()).collect::<Vec<_>>(),
            "workers": args.workers,
            "timeout_secs": args.timeout_secs,
            "decode": !args.no_decode,
            "urls_per_ext": args.urls_per_ext,
            "total": rows.len(),
            "pass": summary.pass,
            "fail": summary.fail,
            "reasons": summary.reasons,
            "rows": rows.iter().map(row_to_json).collect::<Vec<_>>(),
        });
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)
                .with_context(|| format!("cannot create {}", parent.display()))?;
        }
        fs::write(path, serde_json::to_string_pretty(&payload)?)
            .with_context(|| format!("cannot write {}", path.display()))?;
        println!("JSON: {}", path.display());
    }
    Ok(())
}

fn load_added_video_sources(db: &Db) -> Result<Vec<AddedSource>> {
    let props = ["name", "lang", "baseUrl", "isAdded", "itemType"];
    let name_prop = db.schema.source_prop(props[0])?;
    let lang_prop = db.schema.source_prop(props[1])?;
    let base_prop = db.schema.source_prop(props[2])?;
    let added_prop = db.schema.source_prop(props[3])?;
    let item_prop = db.schema.source_prop(props[4])?;
    let txn = db.begin(false)?;
    let rows = db.find_all(&txn, &db.sources)?;
    txn.commit()?;
    let offsets = db.sources.offsets();
    let mut out = Vec::new();
    for (id, bytes) in rows {
        let object = Obj::new(&bytes);
        if object.bool(offsets, added_prop) != Some(true) {
            continue;
        }
        if object.byte(offsets, item_prop) != Some(1) {
            continue;
        }
        out.push(AddedSource {
            id,
            name: object.string(offsets, name_prop).unwrap_or_default(),
            lang: object.string(offsets, lang_prop).unwrap_or_default(),
            base_url: object.string(offsets, base_prop).unwrap_or_default(),
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
    Ok(out)
}

fn scan_ext_dir(dir: &Path) -> Result<Vec<ExtFile>> {
    let mut files = Vec::new();
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(files),
        Err(err) => return Err(err).with_context(|| format!("cannot read {}", dir.display())),
    };
    for entry in entries {
        let path = entry?.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("js") {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let parsed = crate::ext::parse_js(&text).ok();
        files.push(ExtFile {
            path,
            name: parsed.as_ref().and_then(|p| p.name.clone()),
            base_url: parsed.as_ref().and_then(|p| p.base_url.clone()),
            item_type: parsed.as_ref().and_then(|p| p.item_type),
        });
    }
    Ok(files)
}

fn matches_source(file: &ExtFile, source: &AddedSource) -> bool {
    if file.item_type.is_some_and(|kind| kind != 1) {
        return false;
    }
    let name_match = file
        .name
        .as_deref()
        .is_some_and(|name| normalize_name(name) == normalize_name(&source.name));
    let host_match = file
        .base_url
        .as_deref()
        .zip(Some(source.base_url.as_str()))
        .is_some_and(|(left, right)| !host_of(left).is_empty() && host_of(left) == host_of(right));
    name_match || host_match
}

fn resolve_result_dirs(explicit: &[PathBuf]) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut push_dir = |path: PathBuf| {
        if path.is_dir() && !dirs.contains(&path) {
            dirs.push(path);
        }
    };
    if explicit.is_empty() {
        let home = std::env::var_os("HOME").map_or_else(|| PathBuf::from("."), PathBuf::from);
        let base = home.join("ShareDrive/Hermes/.hermes/cache/scratch/collab");
        for rel in [
            "playback-audit-1225/out",
            "playback-audit-1225/out2",
            "playback-audit-1225",
            "retry-fix-1225",
            "bulk-ext-1225",
        ] {
            push_dir(base.join(rel));
        }
    } else {
        for dir in explicit {
            push_dir(dir.clone());
            push_dir(dir.join("out"));
            push_dir(dir.join("out2"));
        }
    }
    dirs
}

fn scan_harness_files(dirs: &[PathBuf]) -> Vec<HarnessFile> {
    let mut files = Vec::new();
    let mut order = 0usize;
    for dir in dirs {
        let mut paths: Vec<PathBuf> = match fs::read_dir(dir) {
            Ok(entries) => entries
                .filter_map(|entry| entry.ok().map(|item| item.path()))
                .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("json"))
                .collect(),
            Err(_) => continue,
        };
        paths.sort();
        for path in paths {
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            let Ok(value) = serde_json::from_str::<Value>(&text) else {
                continue;
            };
            if value.get("videos").is_none()
                && value.get("popular").is_none()
                && value.get("error").is_none()
            {
                continue;
            }
            let keys = harness_keys(&path, &value);
            files.push(HarnessFile {
                path,
                value,
                keys,
                order,
            });
            order += 1;
        }
    }
    files
}

fn harness_keys(path: &Path, value: &Value) -> HashSet<String> {
    let mut keys = HashSet::new();
    if let Some(url) = value.get("baseUrl").and_then(Value::as_str) {
        let host = host_of(url);
        if !host.is_empty() {
            keys.insert(format!("host:{host}"));
        }
    }
    if let Some(file) = value.get("file").and_then(Value::as_str) {
        let stem = Path::new(file)
            .file_stem()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        keys.insert(format!("name:{}", normalize_name(stem)));
    }
    if let Some(stem) = path.file_stem().and_then(|name| name.to_str()) {
        let stem = stem.strip_prefix("out_").unwrap_or(stem);
        keys.insert(format!("name:{}", normalize_name(stem)));
        let no_curl = stem.strip_prefix("curl_").unwrap_or(stem);
        keys.insert(format!("name:{}", normalize_name(no_curl)));
    }
    keys
}

fn matching_harness<'a>(
    files: &'a [HarnessFile],
    source: &AddedSource,
    ext: Option<&ExtFile>,
) -> Vec<&'a HarnessFile> {
    let mut source_keys: Vec<String> = Vec::new();
    source_keys.push(format!("name:{}", normalize_name(&source.name)));
    let host = host_of(&source.base_url);
    if !host.is_empty() {
        source_keys.push(format!("host:{host}"));
    }
    if let Some(ext) = ext {
        if let Some(name) = &ext.name {
            source_keys.push(format!("name:{}", normalize_name(name)));
        }
        if let Some(url) = &ext.base_url {
            let host = host_of(url);
            if !host.is_empty() {
                source_keys.push(format!("host:{host}"));
            }
        }
        if let Some(stem) = ext.path.file_stem().and_then(|name| name.to_str()) {
            source_keys.push(format!("name:{}", normalize_name(stem)));
        }
    }
    let key_set: HashSet<&str> = source_keys.iter().map(String::as_str).collect();
    let mut matched: Vec<&HarnessFile> = files
        .iter()
        .filter(|file| file.keys.iter().any(|key| key_set.contains(key.as_str())))
        .collect();
    matched.sort_by_key(|file| file.order);
    matched
}

fn extract_candidates(value: &Value) -> Vec<RawCandidate> {
    let mut out = Vec::new();
    let Some(videos) = value.get("videos") else {
        return out;
    };
    if let Some(entries) = videos.as_array() {
        collect_entries(entries, &mut out);
    } else if let Some(raw) = videos.get("raw").and_then(Value::as_str)
        && let Ok(parsed) = serde_json::from_str::<Value>(raw)
        && let Some(entries) = parsed.as_array()
    {
        collect_entries(entries, &mut out);
    }
    out
}

fn collect_entries(entries: &[Value], out: &mut Vec<RawCandidate>) {
    for entry in entries {
        let before = out.len();
        if let Some(list) = entry.get("list").and_then(Value::as_array) {
            for item in list {
                push_candidate(item.get("url"), item.get("headers"), out);
            }
        }
        if out.len() == before {
            push_candidate(entry.get("url"), entry.get("headers"), out);
        }
    }
}

fn push_candidate(
    url_value: Option<&Value>,
    headers_value: Option<&Value>,
    out: &mut Vec<RawCandidate>,
) {
    let Some(Value::String(raw)) = url_value else {
        return;
    };
    let mut ua = None;
    let mut referer = None;
    if let Some(Value::Object(map)) = headers_value {
        for (key, value) in map {
            let Some(text) = value.as_str() else {
                continue;
            };
            if key.eq_ignore_ascii_case("user-agent") {
                ua = Some(text.to_owned());
            } else if key.eq_ignore_ascii_case("referer") {
                referer = Some(text.to_owned());
            }
        }
    }
    let raw = raw.trim();
    if raw.starts_with('{') {
        if let Ok(parsed) = serde_json::from_str::<Value>(raw)
            && let Some(stream) = parsed
                .get("streamUrl")
                .or_else(|| parsed.get("m3u8"))
                .or_else(|| parsed.get("url"))
                .and_then(Value::as_str)
        {
            push_url(stream, ua.clone(), referer.clone(), out);
        }
        return;
    }
    push_url(raw, ua, referer, out);
}

fn push_url(raw: &str, ua: Option<String>, referer: Option<String>, out: &mut Vec<RawCandidate>) {
    let url = unwrap_proxy_url(raw);
    if url.is_empty() {
        return;
    }
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return;
    }
    if !looks_like_media(&url) {
        return;
    }
    out.push(RawCandidate { url, ua, referer });
}

/// Unwraps the local HLS proxy URL used by the Node harness
/// (`http://127.0.0.1:18080/p?u=<percent-encoded-url>`).
fn unwrap_proxy_url(raw: &str) -> String {
    if let Some((_, query)) = raw.split_once('?')
        && raw.contains("127.0.0.1:18080")
    {
        for pair in query.split('&') {
            if let Some(value) = pair.strip_prefix("u=") {
                return percent_decode(value);
            }
        }
    }
    raw.to_owned()
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(high), Some(low)) = (hex_value(bytes[i + 1]), hex_value(bytes[i + 2]))
        {
            out.push((high << 4) | low);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[allow(clippy::case_sensitive_file_extension_comparisons)]
fn looks_like_media(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    if lower.contains(".m3u8")
        || lower.contains(".mp4")
        || lower.contains(".m3u")
        || lower.contains(".mpd")
        || lower.contains(".ts?")
        || lower.ends_with(".ts")
    {
        return true;
    }
    // streamUrl JSON extraction already filtered; other paths need a media-ish host.
    lower.contains("bunny-video.com") || lower.contains("jmp2.uk") || lower.contains("kbs.co.kr")
}

fn harness_note(value: &Value) -> Option<String> {
    if let Some(error) = value.get("error").and_then(Value::as_str) {
        return Some(format!("harness 오류: {}", one_line(error)));
    }
    for label in ["popular", "latest", "search"] {
        if let Some(error) = value
            .get(label)
            .and_then(|entry| entry.get("error"))
            .and_then(Value::as_str)
        {
            return Some(format!("harness {label} 오류: {}", one_line(error)));
        }
    }
    if let Some(error) = value.get("detailError").and_then(Value::as_str) {
        return Some(format!("harness 상세 오류: {}", one_line(error)));
    }
    if let Some(videos) = value.get("videos") {
        if videos.is_null() {
            return Some("harness videos=null".to_owned());
        }
        if let Some(arr) = videos.as_array() {
            for entry in arr {
                if let Some(error) = entry.get("error").and_then(Value::as_str) {
                    return Some(format!("harness 오류: {}", one_line(error)));
                }
            }
            if arr.is_empty() {
                return Some("harness videos=[]".to_owned());
            }
            let any_items = arr.iter().any(|entry| {
                entry
                    .get("list")
                    .and_then(Value::as_array)
                    .is_some_and(|list| !list.is_empty())
            });
            if !any_items {
                return Some("harness videos list empty".to_owned());
            }
        }
        if videos.get("count").and_then(Value::as_u64) == Some(0) {
            return Some("harness videos count=0".to_owned());
        }
    }
    None
}

fn run_tasks(tasks: &[Task], pending: Vec<PendingRow>, args: &VerifyAllArgs) -> Vec<Row> {
    let mut results: Vec<Option<CheckReport>> = (0..pending.len()).map(|_| None).collect();
    let total_tasks = tasks.len();
    let workers = args.workers.max(1).min(total_tasks.max(1));
    let next = AtomicUsize::new(0);
    let collected: Mutex<Vec<(usize, CheckReport)>> = Mutex::new(Vec::new());
    let done = AtomicUsize::new(0);
    if !tasks.is_empty() {
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| {
                    let agent = video::build_agent(args.timeout_secs);
                    loop {
                        let index = next.fetch_add(1, Ordering::SeqCst);
                        let Some(task) = tasks.get(index) else {
                            break;
                        };
                        let opts = CheckOptions {
                            referer: Some(task.referer.clone()),
                            ua: task.ua.clone(),
                            timeout_secs: args.timeout_secs,
                            decode: !args.no_decode,
                            retries: 10,
                            extra_headers: Vec::new(),
                        };
                        let report = video::check_url(&agent, &task.url, &opts);
                        let finished = done.fetch_add(1, Ordering::SeqCst) + 1;
                        eprintln!(
                            "[{finished}/{total_tasks}] {}/{} {} | {}",
                            pending
                                .get(task.row_index)
                                .map_or("?", |row| row.ext.as_str()),
                            task.url.chars().take(60).collect::<String>(),
                            if report.pass { "PASS" } else { "FAIL" },
                            report.reason.as_deref().unwrap_or(&report.verdict)
                        );
                        if let Ok(mut guard) = collected.lock() {
                            guard.push((task.row_index, report));
                        }
                    }
                });
            }
        });
    }
    if let Ok(guard) = collected.lock() {
        for (index, report) in guard.iter() {
            if let Some(slot) = results.get_mut(*index) {
                *slot = Some(report.clone());
            }
        }
    }
    pending
        .into_iter()
        .zip(results)
        .map(|(row, report)| {
            let (pass, verdict, reason) = if let Some(report) = &report {
                (report.pass, report.verdict.clone(), report.reason.clone())
            } else {
                let reason = short_reason(row.note.as_deref());
                (false, "URL 없음".to_owned(), Some(reason))
            };
            Row {
                pending: row,
                report,
                pass,
                verdict,
                reason,
            }
        })
        .collect()
}

fn print_table(rows: &[Row]) {
    println!();
    println!("확장 | UA만 | Referer | 판정 | 사유 | URL");
    println!("-----|------|---------|------|------|----");
    for row in rows {
        let ua_cell = row
            .report
            .as_ref()
            .map_or_else(|| "-".to_owned(), |report| probe_cell(&report.probe_ua));
        let ref_cell = row.report.as_ref().map_or_else(
            || "-".to_owned(),
            |report| probe_cell(&report.probe_referer),
        );
        let reason = row
            .reason
            .clone()
            .unwrap_or_else(|| "-".to_owned())
            .replace('\n', " ");
        println!(
            "{} | {} | {} | {} | {} | {}",
            row.pending.ext,
            ua_cell,
            ref_cell,
            row.verdict,
            reason,
            truncate(&row.pending.url, 90)
        );
    }
    let failures: Vec<&Row> = rows.iter().filter(|row| !row.pass).collect();
    if !failures.is_empty() {
        println!();
        println!("실패 상세:");
        for row in failures {
            let detail = row.report.as_ref().map_or_else(
                || row.pending.note.clone().unwrap_or_default(),
                |report| {
                    let ua = &report.probe_ua;
                    let rf = &report.probe_referer;
                    let decode = report.decode.as_ref().map_or_else(String::new, |dec| {
                        format!(
                            " decode(ok={} rc={:?} {})",
                            dec.ok,
                            dec.rc,
                            dec.error.clone().unwrap_or_default()
                        )
                    });
                    format!(
                        "ua=[{} {} {}] ref=[{} {} {}]{}",
                        ua.status, ua.kind, ua.detail, rf.status, rf.kind, rf.detail, decode
                    )
                },
            );
            println!(
                "  - {}: {} | {} | {}",
                row.pending.ext,
                row.reason.clone().unwrap_or_else(|| row.verdict.clone()),
                truncate(&detail, 220),
                truncate(&row.pending.url, 80)
            );
        }
    }
}

fn probe_cell(probe: &video::ProbeResult) -> String {
    if probe.status == 0 {
        return "연결불가".to_owned();
    }
    let seg = probe.segment.as_ref().map_or_else(String::new, |seg| {
        format!(" seg:{} {}", seg.status, seg.kind)
    });
    format!(
        "{} {}{}{}",
        probe.status,
        probe.kind,
        seg,
        if probe.ok { "" } else { " ✗" }
    )
}

struct Summary {
    pass: usize,
    fail: usize,
    reasons: BTreeMap<String, usize>,
}

fn summarize(rows: &[Row]) -> Summary {
    let mut summary = Summary {
        pass: 0,
        fail: 0,
        reasons: BTreeMap::new(),
    };
    for row in rows {
        if row.pass {
            summary.pass += 1;
        } else {
            summary.fail += 1;
            let key = row.reason.clone().unwrap_or_else(|| row.verdict.clone());
            *summary.reasons.entry(key).or_insert(0) += 1;
        }
    }
    summary
}

fn format_reason_counts(reasons: &BTreeMap<String, usize>) -> String {
    if reasons.is_empty() {
        return "없음".to_owned();
    }
    reasons
        .iter()
        .map(|(reason, count)| format!("{reason}={count}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn row_to_json(row: &Row) -> Value {
    let pending = &row.pending;
    let report = row.report.as_ref();
    json!({
        "ext": pending.ext,
        "lang": pending.lang,
        "base_url": pending.base_url,
        "ext_file": pending.ext_file,
        "url": pending.url,
        "ua": pending.ua,
        "referer": pending.referer,
        "result_source": pending.result_source,
        "note": pending.note,
        "pass": row.pass,
        "verdict": row.verdict,
        "reason": row.reason,
        "ua_status": report.map(|r| r.probe_ua.status),
        "ua_kind": report.map(|r| r.probe_ua.kind.clone()),
        "ua_ok": report.map(|r| r.probe_ua.ok),
        "referer_status": report.map(|r| r.probe_referer.status),
        "referer_kind": report.map(|r| r.probe_referer.kind.clone()),
        "referer_ok": report.map(|r| r.probe_referer.ok),
        "decode_ok": report.and_then(|r| r.decode.as_ref()).map(|dec| dec.ok),
        "decode_codec": report.and_then(|r| r.decode.as_ref()).and_then(|dec| dec.codec.clone()),
        "report": report.map(CheckReport::to_json),
    })
}

fn normalize_name(name: &str) -> String {
    name.chars()
        .filter(|ch| ch.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn host_of(url: &str) -> String {
    let Some((_, rest)) = url.split_once("://") else {
        return String::new();
    };
    let host = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    host.strip_prefix("www.").unwrap_or(&host).to_owned()
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn short_reason(note: Option<&str>) -> String {
    let Some(note) = note else {
        return "URL 없음".to_owned();
    };
    let lower = note.to_lowercase();
    if lower.contains("parse") {
        "URL 없음(harness parse 오류)".to_owned()
    } else if lower.contains("jellyfin") || lower.contains("설정") {
        "URL 없음(설정 필요)".to_owned()
    } else if lower.contains("403") || lower.contains("webview") || lower.contains("차단") {
        "URL 없음(harness 403/차단)".to_owned()
    } else if lower.contains("count=0")
        || lower.contains("list empty")
        || lower.contains("videos=[]")
    {
        "URL 없음(harness videos=0)".to_owned()
    } else if lower.contains("null") || lower.contains("영상 url 없음") {
        "URL 없음(harness URL 없음)".to_owned()
    } else if lower.contains("network") || lower.contains("timeout") || lower.contains("http 0") {
        "URL 없음(harness 연결불가)".to_owned()
    } else {
        "URL 없음(harness 오류)".to_owned()
    }
}

fn one_line(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate(&flat, 120)
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}
