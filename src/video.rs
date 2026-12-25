//! Pure-Rust HTTP playback checks (`check-video`) with optional ffmpeg decode.
//!
//! No curl subprocess is used for HTTP: requests go through `ureq` (rustls).
//! External `ffprobe`/`ffmpeg` processes are only used for the optional decode
//! gate, as requested.

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use aes::Aes128;
use aes::cipher::block_padding::{NoPadding, Pkcs7};
use aes::cipher::{BlockDecryptMut, KeyIvInit};
use anyhow::{Context, Result, bail};
use cbc::Decryptor;
use serde_json::{Value, json};
use ureq::ResponseExt;

/// Default browser User-Agent used when the caller does not pass `--ua`.
pub const DEFAULT_UA: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

const SNIFF_BYTES: usize = 512 * 1024;
const RANGE_HEADER: &str = "bytes=0-524287";
const MAX_PLAYLIST_HOPS: usize = 2;

/// Options for one playback check.
#[derive(Clone, Debug)]
pub struct CheckOptions {
    pub referer: Option<String>,
    pub ua: String,
    pub timeout_secs: u64,
    pub decode: bool,
    pub retries: u32,
    pub extra_headers: Vec<(String, String)>,
}

impl Default for CheckOptions {
    fn default() -> Self {
        Self {
            referer: None,
            ua: DEFAULT_UA.to_owned(),
            timeout_secs: 20,
            decode: true,
            retries: 3,
            extra_headers: Vec::new(),
        }
    }
}

/// Result of one HTTP probe (either UA-only or UA+Referer).
#[derive(Clone, Debug)]
pub struct ProbeResult {
    pub label: String,
    pub referer: Option<String>,
    pub status: u16,
    pub content_type: String,
    pub bytes: usize,
    pub kind: String,
    pub final_url: String,
    pub segment: Option<SegmentResult>,
    pub ok: bool,
    pub detail: String,
    pub body_snippet: String,
    pub error: Option<String>,
}

/// Result of fetching the first HLS segment (or variant playlist hop).
#[derive(Clone, Debug)]
pub struct SegmentResult {
    pub url: String,
    pub status: u16,
    pub content_type: String,
    pub bytes: usize,
    pub kind: String,
    pub ok: bool,
    pub detail: String,
    pub error: Option<String>,
    pub key: Option<HlsKey>,
    pub map_uri: Option<String>,
}

/// AES-128 HLS segment key from `#EXT-X-KEY`.
#[derive(Clone, Debug)]
pub struct HlsKey {
    pub uri: String,
    pub iv: [u8; 16],
}

/// Result of the optional external decode gate.
#[derive(Clone, Debug)]
pub struct DecodeResult {
    pub tool: String,
    pub available: bool,
    pub ok: bool,
    pub rc: Option<i32>,
    pub ffprobe_rc: Option<i32>,
    pub codec: Option<String>,
    pub width: Option<u64>,
    pub height: Option<u64>,
    pub error: Option<String>,
}

/// Full check outcome (both probes + decode + classification).
#[derive(Clone, Debug)]
pub struct CheckReport {
    pub url: String,
    pub ua: String,
    pub referer: String,
    pub probe_ua: ProbeResult,
    pub probe_referer: ProbeResult,
    pub decode: Option<DecodeResult>,
    pub pass: bool,
    pub verdict: String,
    pub reason: Option<String>,
    pub elapsed_ms: u128,
}

impl ProbeResult {
    /// Converts the probe to JSON for `check-video` / `verify-all` output.
    pub fn to_json(&self) -> Value {
        json!({
            "label": self.label,
            "referer": self.referer,
            "status": self.status,
            "content_type": self.content_type,
            "bytes": self.bytes,
            "kind": self.kind,
            "final_url": self.final_url,
            "segment": self.segment.as_ref().map(SegmentResult::to_json),
            "ok": self.ok,
            "detail": self.detail,
            "body_snippet": self.body_snippet,
            "error": self.error,
        })
    }
}

impl SegmentResult {
    /// Converts the segment result to JSON.
    pub fn to_json(&self) -> Value {
        json!({
            "url": self.url,
            "status": self.status,
            "content_type": self.content_type,
            "bytes": self.bytes,
            "kind": self.kind,
            "ok": self.ok,
            "detail": self.detail,
            "error": self.error,
            "encrypted": self.key.is_some(),
            "map_uri": self.map_uri,
        })
    }
}

impl DecodeResult {
    /// Converts the decode result to JSON.
    pub fn to_json(&self) -> Value {
        json!({
            "tool": self.tool,
            "available": self.available,
            "ok": self.ok,
            "rc": self.rc,
            "ffprobe_rc": self.ffprobe_rc,
            "codec": self.codec,
            "width": self.width,
            "height": self.height,
            "error": self.error,
        })
    }
}

impl CheckReport {
    /// Converts the full report to JSON.
    pub fn to_json(&self) -> Value {
        json!({
            "tool": "mgctl check-video",
            "url": self.url,
            "ok": self.pass,
            "pass": self.pass,
            "verdict": self.verdict,
            "reason": self.reason,
            "ua": self.ua,
            "referer": self.referer,
            "probes": {
                "ua": self.probe_ua.to_json(),
                "referer": self.probe_referer.to_json(),
            },
            "decode": self.decode.as_ref().map(DecodeResult::to_json),
            "elapsed_ms": self.elapsed_ms,
        })
    }
}

/// Builds a ureq agent with global and per-call timeouts and no HTTP error mapping.
pub fn build_agent(timeout_secs: u64) -> ureq::Agent {
    let timeout = Duration::from_secs(timeout_secs.max(1));
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .timeout_connect(Some(timeout))
        .http_status_as_error(false)
        .build();
    config.into()
}

/// Derives `scheme://host/` from an absolute URL (fallback referer).
pub fn origin_referer(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    if host.is_empty() {
        return None;
    }
    Some(format!("{scheme}://{host}/"))
}

/// Runs the full check: UA-only probe, UA+Referer probe, optional decode.
pub fn check_url(agent: &ureq::Agent, url: &str, opts: &CheckOptions) -> CheckReport {
    let started = Instant::now();
    let referer = opts
        .referer
        .clone()
        .or_else(|| origin_referer(url))
        .unwrap_or_default();
    let probe_ua = probe(agent, "ua", url, &opts.ua, None, opts, false);
    let probe_referer = if referer.is_empty() {
        probe(agent, "referer", url, &opts.ua, None, opts, true)
    } else {
        probe(
            agent,
            "referer",
            url,
            &opts.ua,
            Some(referer.as_str()),
            opts,
            true,
        )
    };
    let decode = if opts.decode && (probe_ua.ok || probe_referer.ok) {
        let (chosen_ref, chosen) = if probe_ua.ok {
            (None, &probe_ua)
        } else {
            (Some(referer.as_str()), &probe_referer)
        };
        let mut headers: Vec<(String, String)> = vec![("User-Agent".to_owned(), opts.ua.clone())];
        if let Some(value) = chosen_ref {
            headers.push(("Referer".to_owned(), value.to_owned()));
        }
        headers.extend(opts.extra_headers.iter().cloned());
        // FFmpeg's HLS demuxer rejects segment URLs without a media extension
        // (e.g. /proxy/<hex>), so for HLS we download the first segment with
        // our pure-Rust client and decode a local temp file instead.
        let mut local_segment = if chosen.kind == "m3u8" {
            chosen
                .segment
                .as_ref()
                .filter(|seg| seg.ok)
                .and_then(|seg| fetch_hls_segment_to_temp(agent, seg, &headers, opts.retries))
        } else if !matches!(chosen.kind.as_str(), "mp4" | "video" | "binary") {
            // Direct TS/WebM/FLV stream (some sites serve TS on an .mp4 path):
            // snapshot via our retrying client so ffmpeg never fights the network.
            fetch_media_to_temp(agent, url, &headers, &chosen.kind, opts.retries)
        } else {
            None
        };
        let input = local_segment
            .as_ref()
            .map_or_else(|| url.to_owned(), |temp| temp.path.display().to_string());
        let send_headers = local_segment.is_none();
        let mut result = decode_check(
            &input,
            send_headers,
            &opts.ua,
            chosen_ref,
            &opts.extra_headers,
            opts.timeout_secs,
        );
        if let Some(temp) = local_segment.take() {
            let _ = std::fs::remove_file(&temp.path);
        }
        if !result.ok
            && local_segment.is_none()
            && chosen.kind != "m3u8"
            && let Some(temp) =
                fetch_media_to_temp(agent, url, &headers, &chosen.kind, opts.retries)
        {
            let retry = decode_check(
                &temp.path.display().to_string(),
                false,
                &opts.ua,
                chosen_ref,
                &opts.extra_headers,
                opts.timeout_secs,
            );
            let _ = std::fs::remove_file(&temp.path);
            if retry.ok || retry.rc.is_some() {
                result = retry;
            }
        }
        Some(result)
    } else {
        None
    };
    let (pass, verdict, reason) = classify(&probe_ua, &probe_referer, decode.as_ref());
    CheckReport {
        url: url.to_owned(),
        ua: opts.ua.clone(),
        referer,
        probe_ua,
        probe_referer,
        decode,
        pass,
        verdict,
        reason,
        elapsed_ms: started.elapsed().as_millis(),
    }
}

/// Runs a single probe and returns its structured result.
fn probe(
    agent: &ureq::Agent,
    label: &str,
    url: &str,
    ua: &str,
    referer: Option<&str>,
    opts: &CheckOptions,
    include_extra: bool,
) -> ProbeResult {
    let mut headers: Vec<(String, String)> = vec![("User-Agent".to_owned(), ua.to_owned())];
    if let Some(value) = referer {
        headers.push(("Referer".to_owned(), value.to_owned()));
    }
    if include_extra {
        headers.extend(opts.extra_headers.iter().cloned());
    }
    let mut result = ProbeResult {
        label: label.to_owned(),
        referer: referer.map(str::to_owned),
        status: 0,
        content_type: String::new(),
        bytes: 0,
        kind: "none".to_owned(),
        final_url: String::new(),
        segment: None,
        ok: false,
        detail: String::new(),
        body_snippet: String::new(),
        error: None,
    };
    let fetched = match fetch(agent, url, &headers, opts.retries) {
        Ok(value) => value,
        Err(err) => {
            result.error = Some(err.clone());
            result.detail = format!("연결불가: {err}");
            return result;
        }
    };
    result.status = fetched.status;
    result.content_type.clone_from(&fetched.content_type);
    result.bytes = fetched.body.len();
    result.final_url.clone_from(&fetched.final_url);
    let kind = classify_bytes(&fetched.body, &fetched.content_type);
    result.kind.clear();
    result.kind.push_str(kind);
    if !(200..300).contains(&result.status) || matches!(result.kind.as_str(), "text" | "html") {
        result.body_snippet = snippet(&fetched.body);
    }
    if !(200..300).contains(&result.status) {
        result.detail = format!("HTTP {}", result.status);
        return result;
    }
    if result.kind == "m3u8" {
        let text = String::from_utf8_lossy(&fetched.body);
        match inspect_playlist(agent, url, &text, &headers, 0, opts.retries) {
            Ok(seg) => {
                result.ok = seg.ok;
                result.detail = format!("HLS {}", seg.detail);
                result.segment = Some(seg);
            }
            Err(err) => {
                result.error = Some(err.clone());
                result.detail = format!("HLS 실패: {err}");
            }
        }
        return result;
    }
    if is_media(&result.kind, &result.content_type) {
        result.ok = true;
        result.detail = format!("{} {}B", result.kind, result.bytes);
    } else {
        result.detail = format!(
            "비영상 본문({} {} {}B)",
            result.kind, result.content_type, result.bytes
        );
    }
    result
}

struct Fetched {
    status: u16,
    content_type: String,
    final_url: String,
    body: Vec<u8>,
}

/// Pure-Rust urllib-style fetch with Range and a hard sniff limit.
fn fetch(
    agent: &ureq::Agent,
    url: &str,
    headers: &[(String, String)],
    retries: u32,
) -> Result<Fetched, String> {
    let mut last_error = String::new();
    let mut last_response: Option<Fetched> = None;
    for attempt in 0..=retries {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(350));
        }
        match fetch_once(agent, url, headers) {
            Ok(fetched) => {
                let kind = classify_bytes(&fetched.body, &fetched.content_type);
                let retry_status = fetched.status == 429 || fetched.status >= 500;
                let short_body = (200..300).contains(&fetched.status)
                    && !matches!(kind, "m3u8" | "html")
                    && fetched.body.len() < 188;
                if (retry_status || short_body) && attempt < retries {
                    last_error = format!("HTTP {} (retrying)", fetched.status);
                    last_response = Some(fetched);
                    continue;
                }
                return Ok(fetched);
            }
            Err(err) => last_error = err,
        }
    }
    last_response.ok_or(last_error)
}

fn fetch_once(
    agent: &ureq::Agent,
    url: &str,
    headers: &[(String, String)],
) -> Result<Fetched, String> {
    let mut request = agent.get(url).header("Range", RANGE_HEADER);
    for (key, value) in headers {
        request = request.header(key.as_str(), value.as_str());
    }
    let mut response = request.call().map_err(|err| err.to_string())?;
    let status = response.status().as_u16();
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let final_url = response.get_uri().to_string();
    let mut body = Vec::new();
    let mut reader = response.body_mut().with_config().reader();
    reader
        .by_ref()
        .take(SNIFF_BYTES as u64)
        .read_to_end(&mut body)
        .map_err(|err| err.to_string())?;
    Ok(Fetched {
        status,
        content_type,
        final_url,
        body,
    })
}

/// Fetches up to `limit` bytes with the Range header (retries transport errors).
fn fetch_bytes(
    agent: &ureq::Agent,
    url: &str,
    headers: &[(String, String)],
    limit: usize,
    retries: u32,
) -> Option<(u16, Vec<u8>)> {
    let range = format!("bytes=0-{}", limit.saturating_sub(1));
    let mut last: Option<(u16, Vec<u8>)> = None;
    for attempt in 0..=retries {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(300));
        }
        let mut request = agent.get(url).header("Range", range.as_str());
        for (key, value) in headers {
            request = request.header(key.as_str(), value.as_str());
        }
        let Ok(mut response) = request.call() else {
            continue;
        };
        let status = response.status().as_u16();
        let mut body = Vec::new();
        let mut reader = response.body_mut().with_config().reader();
        if reader
            .by_ref()
            .take(limit as u64)
            .read_to_end(&mut body)
            .is_err()
        {
            continue;
        }
        if (200..300).contains(&status) && !body.is_empty() {
            return Some((status, body));
        }
        last = Some((status, body));
        if (200..300).contains(&status) {
            return last;
        }
    }
    last
}

/// Inspects an HLS playlist, following one master-playlist hop if needed.
fn inspect_playlist(
    agent: &ureq::Agent,
    playlist_url: &str,
    text: &str,
    headers: &[(String, String)],
    depth: usize,
    retries: u32,
) -> Result<SegmentResult, String> {
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    let is_master = lines
        .iter()
        .any(|line| line.starts_with("#EXT-X-STREAM-INF"));
    let first_uri = lines
        .iter()
        .find(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| resolve_url(playlist_url, line));
    let Some(uri) = first_uri else {
        return Ok(SegmentResult {
            url: String::new(),
            status: 0,
            content_type: String::new(),
            bytes: 0,
            kind: "none".to_owned(),
            ok: false,
            detail: "no segment in playlist".to_owned(),
            error: Some("no segment in playlist".to_owned()),
            key: None,
            map_uri: None,
        });
    };
    if is_master && depth < MAX_PLAYLIST_HOPS {
        let fetched = fetch(agent, &uri, headers, retries)?;
        if !(200..300).contains(&fetched.status) {
            let detail = format!("variant HTTP {}", fetched.status);
            return Ok(segment_from(&uri, fetched, false, detail));
        }
        let variant_kind = classify_bytes(&fetched.body, &fetched.content_type);
        let variant_text = String::from_utf8_lossy(&fetched.body);
        if variant_kind != "m3u8" {
            return Ok(segment_from(
                &uri,
                fetched,
                false,
                format!("variant not m3u8 ({variant_kind})"),
            ));
        }
        let mut seg = inspect_playlist(agent, &uri, &variant_text, headers, depth + 1, retries)?;
        seg.detail = format!("variant -> {}", seg.detail);
        return Ok(seg);
    }
    let key = lines
        .iter()
        .rev()
        .find_map(|line| parse_hls_key(line, playlist_url));
    let map_uri = lines
        .iter()
        .rev()
        .find_map(|line| parse_hls_map(line, playlist_url));
    let fetched = fetch(agent, &uri, headers, retries)?;
    let status_ok = (200..300).contains(&fetched.status);
    let kind = classify_bytes(&fetched.body, &fetched.content_type).to_owned();
    let encrypted = key.is_some();
    let body_ok = if encrypted {
        !fetched.body.is_empty()
    } else {
        !matches!(kind.as_str(), "empty" | "html" | "text" | "image")
            && (is_media(&kind, &fetched.content_type)
                || fetched.content_type.starts_with("video/")
                || fetched.content_type.starts_with("audio/")
                || fetched.body.len() >= 1024)
    };
    let ok = status_ok && body_ok;
    let detail = format!(
        "seg {} {} {} {}B{}",
        fetched.status,
        fetched.content_type.chars().take(40).collect::<String>(),
        kind,
        fetched.body.len(),
        if encrypted { " AES-128" } else { "" }
    );
    Ok(segment_from_with_kind(
        &uri, fetched, kind, ok, detail, key, map_uri,
    ))
}

fn parse_hls_key(line: &str, playlist_url: &str) -> Option<HlsKey> {
    let rest = line.strip_prefix("#EXT-X-KEY:")?;
    let attrs = parse_hls_attrs(rest);
    let method = attrs
        .iter()
        .find(|(key, _)| key == "METHOD")
        .map(|(_, value)| value.clone())
        .unwrap_or_default();
    if method.is_empty() || method.eq_ignore_ascii_case("NONE") {
        return None;
    }
    let uri = attrs
        .iter()
        .find(|(key, _)| key == "URI")
        .map(|(_, value)| resolve_url(playlist_url, value))?;
    let iv = attrs
        .iter()
        .find(|(key, _)| key == "IV")
        .and_then(|(_, value)| parse_iv(value))
        .unwrap_or([0u8; 16]);
    Some(HlsKey { uri, iv })
}

fn parse_hls_map(line: &str, playlist_url: &str) -> Option<String> {
    let rest = line.strip_prefix("#EXT-X-MAP:")?;
    let attrs = parse_hls_attrs(rest);
    attrs
        .iter()
        .find(|(key, _)| key == "URI")
        .map(|(_, value)| resolve_url(playlist_url, value))
}

fn parse_hls_attrs(raw: &str) -> Vec<(String, String)> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    for ch in raw.chars() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
                current.push(ch);
            }
            ',' if !in_quotes => {
                if !current.trim().is_empty() {
                    parts.push(current.trim().to_owned());
                }
                current.clear();
            }
            _ => current.push(ch),
        }
    }
    if !current.trim().is_empty() {
        parts.push(current.trim().to_owned());
    }
    parts
        .into_iter()
        .filter_map(|part| {
            let (key, value) = part.split_once('=')?;
            let value = value.trim().trim_matches('"').to_owned();
            Some((key.trim().to_owned(), value))
        })
        .collect()
}

fn parse_iv(text: &str) -> Option<[u8; 16]> {
    let hex = text
        .trim()
        .trim_start_matches("0x")
        .trim_start_matches("0X");
    if hex.len() != 32 {
        return None;
    }
    let bytes = hex.as_bytes();
    let mut iv = [0u8; 16];
    for (index, slot) in iv.iter_mut().enumerate() {
        let high = hex_value(bytes[index * 2])?;
        let low = hex_value(bytes[index * 2 + 1])?;
        *slot = (high << 4) | low;
    }
    Some(iv)
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn segment_from(uri: &str, fetched: Fetched, ok: bool, detail: String) -> SegmentResult {
    let kind = classify_bytes(&fetched.body, &fetched.content_type).to_owned();
    segment_from_with_kind(uri, fetched, kind, ok, detail, None, None)
}

fn segment_from_with_kind(
    uri: &str,
    fetched: Fetched,
    kind: String,
    ok: bool,
    detail: String,
    key: Option<HlsKey>,
    map_uri: Option<String>,
) -> SegmentResult {
    SegmentResult {
        url: uri.to_owned(),
        status: fetched.status,
        content_type: fetched.content_type,
        bytes: fetched.body.len(),
        kind,
        ok,
        detail,
        error: if ok {
            None
        } else {
            Some("segment not playable".to_owned())
        },
        key,
        map_uri,
    }
}

/// Resolves a relative playlist URI against its playlist URL without the url crate.
pub fn resolve_url(base: &str, reference: &str) -> String {
    let reference = reference.trim();
    if reference.starts_with("http://") || reference.starts_with("https://") {
        return reference.to_owned();
    }
    let Some((scheme, rest)) = base.split_once("://") else {
        return reference.to_owned();
    };
    let host_end = rest.find('/').unwrap_or(rest.len());
    let host = &rest[..host_end];
    if reference.starts_with("//") {
        return format!("{scheme}:{reference}");
    }
    if reference.starts_with('/') {
        return format!("{scheme}://{host}{reference}");
    }
    let path = &rest[host_end..];
    let dir = match path.rfind('/') {
        Some(idx) => &path[..=idx],
        None => "/",
    };
    format!("{scheme}://{host}{dir}{reference}")
}

/// Classifies a body's leading bytes + content-type into a coarse kind.
pub fn classify_bytes(body: &[u8], content_type: &str) -> &'static str {
    if body.is_empty() {
        return "empty";
    }
    let trimmed = body
        .iter()
        .position(|byte| !byte.is_ascii_whitespace())
        .map_or(body, |idx| &body[idx..]);
    if trimmed.starts_with(b"#EXTM3U") {
        return "m3u8";
    }
    if is_ts(body) {
        return "ts";
    }
    if body.len() >= 8
        && matches!(
            &body[4..8],
            b"ftyp" | b"styp" | b"moov" | b"moof" | b"mdat" | b"sidx" | b"free" | b"wide" | b"skip"
        )
    {
        return "mp4";
    }
    if body.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return "webm";
    }
    if body.starts_with(b"FLV") {
        return "flv";
    }
    if body.len() >= 12 && &body[..4] == b"RIFF" && &body[8..12] == b"AVI " {
        return "avi";
    }
    if body.starts_with(b"\x89PNG")
        || body.starts_with(&[0xFF, 0xD8, 0xFF])
        || body.starts_with(b"GIF8")
    {
        return "image";
    }
    let ctype = content_type.to_ascii_lowercase();
    let head_len = body.len().min(512);
    let head = String::from_utf8_lossy(&body[..head_len]).to_ascii_lowercase();
    if head.contains("<!doctype html")
        || head.contains("<html")
        || head.contains("<head")
        || head.contains("<body")
    {
        return "html";
    }
    if ctype.starts_with("image/") {
        return "image";
    }
    if ctype.contains("mpegurl") {
        return "m3u8";
    }
    if ctype.starts_with("text/") || ctype.contains("json") || ctype.contains("xml") {
        return "text";
    }
    if ctype.starts_with("video/") {
        return "video";
    }
    if body.iter().take(256).all(|byte| {
        byte.is_ascii_graphic()
            || *byte == b' '
            || *byte == b'\n'
            || *byte == b'\r'
            || *byte == b'\t'
    }) {
        return "text";
    }
    "binary"
}

fn is_ts(body: &[u8]) -> bool {
    if body.len() < 188 || body.first() != Some(&0x47) {
        return false;
    }
    body.get(188).is_none_or(|byte| *byte == 0x47)
}

fn is_media(kind: &str, content_type: &str) -> bool {
    if matches!(kind, "mp4" | "ts" | "webm" | "flv" | "avi" | "video") {
        return true;
    }
    let ctype = content_type.to_ascii_lowercase();
    ctype.starts_with("video/")
        || ctype.starts_with("audio/")
        || (kind == "binary" && !ctype.starts_with("text/") && !ctype.contains("html"))
}

fn snippet(body: &[u8]) -> String {
    let text = String::from_utf8_lossy(&body[..body.len().min(240)]);
    let cleaned: String = text
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    cleaned.trim().chars().take(200).collect()
}

/// Classifies the pair of probes + decode into verdict/reason.
pub fn classify(
    probe_ua: &ProbeResult,
    probe_referer: &ProbeResult,
    decode: Option<&DecodeResult>,
) -> (bool, String, Option<String>) {
    let any_ok = probe_ua.ok || probe_referer.ok;
    if any_ok {
        if let Some(dec) = decode {
            if dec.available && !dec.ok {
                return (
                    false,
                    "디코드실패".to_owned(),
                    Some("디코드실패".to_owned()),
                );
            }
        }
        if probe_ua.ok && probe_referer.ok {
            return (true, "통과(UA/Referer 모두)".to_owned(), None);
        }
        if probe_ua.ok {
            let verdict = if probe_referer.status == 403 {
                "통과(Referer 금지: UA만)".to_owned()
            } else {
                "통과(UA만)".to_owned()
            };
            return (true, verdict, None);
        }
        return (true, "통과(Referer 필요)".to_owned(), None);
    }
    let status_ua = probe_ua.status;
    let status_ref = probe_referer.status;
    let hint_token = has_token_hint(probe_ua) || has_token_hint(probe_referer);
    if hint_token && (status_ua == 403 || status_ref == 403) {
        return (
            false,
            "403 토큰필요".to_owned(),
            Some("403 토큰필요".to_owned()),
        );
    }
    if status_ua == 403 && status_ref == 403 {
        return (
            false,
            "403 Referer".to_owned(),
            Some("403 Referer".to_owned()),
        );
    }
    if (200..300).contains(&status_ua) || (200..300).contains(&status_ref) {
        let reason = "재생불가(세그먼트/본문)".to_owned();
        return (false, reason.clone(), Some(reason));
    }
    if status_ua == 404 || status_ref == 404 {
        return (false, "404".to_owned(), Some("404".to_owned()));
    }
    if status_ua == 0 || status_ref == 0 {
        return (false, "연결불가".to_owned(), Some("연결불가".to_owned()));
    }
    if status_ua == 403 || status_ref == 403 {
        let reason = if probe_ua.ok || probe_referer.ok {
            "403".to_owned()
        } else {
            "403 Referer".to_owned()
        };
        return (false, reason.clone(), Some(reason));
    }
    let detail = format!("HTTP {status_ua}/{status_ref} 실패");
    (false, detail.clone(), Some(detail))
}

fn has_token_hint(probe: &ProbeResult) -> bool {
    let body = probe.body_snippet.to_ascii_lowercase();
    let hints = [
        "token",
        "sign",
        "expired",
        "만료",
        "토큰",
        "서명",
        "signature",
        "denied",
    ];
    if hints.iter().any(|hint| body.contains(hint)) {
        return true;
    }
    let host = probe.final_url.to_ascii_lowercase();
    host.contains("namucdn.org")
}

struct TempFile {
    path: std::path::PathBuf,
}

/// Snapshots the leading megabytes of a direct media stream into a temp file.
fn fetch_media_to_temp(
    agent: &ureq::Agent,
    url: &str,
    headers: &[(String, String)],
    kind: &str,
    retries: u32,
) -> Option<TempFile> {
    let limit = 4 * 1024 * 1024usize;
    let (_, body) = fetch_bytes(agent, url, headers, limit, retries)?;
    if body.is_empty() {
        return None;
    }
    let ext = match kind {
        "mp4" | "video" => "mp4",
        "webm" => "webm",
        "flv" => "flv",
        _ => "ts",
    };
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let path =
        std::env::temp_dir().join(format!("mgctl-media-{}-{nanos}.{ext}", std::process::id()));
    std::fs::write(&path, &body).ok()?;
    Some(TempFile { path })
}

/// Downloads an HLS segment (decrypting AES-128 when the playlist asked for it,
/// prepending EXT-X-MAP init data when present) into a temp file so ffmpeg can
/// decode it without its HLS extension allowlist getting in the way.
fn fetch_hls_segment_to_temp(
    agent: &ureq::Agent,
    seg: &SegmentResult,
    headers: &[(String, String)],
    retries: u32,
) -> Option<TempFile> {
    if seg.url.is_empty() {
        return None;
    }
    let limit = 4 * 1024 * 1024usize;
    let (_, mut body) = fetch_bytes(agent, &seg.url, headers, limit, retries)?;
    if let Some(key) = &seg.key {
        let (_, key_bytes) = fetch_bytes(agent, &key.uri, headers, 256, retries)?;
        if key_bytes.len() < 16 {
            return None;
        }
        let mut key_arr = [0u8; 16];
        key_arr.copy_from_slice(&key_bytes[..16]);
        body = decrypt_aes128_cbc(&body, &key_arr, &key.iv)?;
    }
    if let Some(map) = &seg.map_uri
        && let Some((_, init)) = fetch_bytes(agent, map, headers, 2 * 1024 * 1024, retries)
    {
        let mut joined = init;
        joined.extend_from_slice(&body);
        body = joined;
    }
    if body.is_empty() {
        return None;
    }
    let ext = if body.len() >= 8 && matches!(&body[4..8], b"ftyp" | b"styp" | b"moov" | b"moof") {
        "mp4"
    } else {
        "ts"
    };
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let path = std::env::temp_dir().join(format!("mgctl-seg-{}-{nanos}.{ext}", std::process::id()));
    std::fs::write(&path, &body).ok()?;
    Some(TempFile { path })
}

fn decrypt_aes128_cbc(data: &[u8], key: &[u8; 16], iv: &[u8; 16]) -> Option<Vec<u8>> {
    let full_len = data.len() - (data.len() % 16);
    if full_len == 0 {
        return None;
    }
    let mut buf = data[..full_len].to_vec();
    let decryptor = Decryptor::<Aes128>::new(key.into(), iv.into());
    if let Ok(plain) = decryptor.decrypt_padded_mut::<Pkcs7>(&mut buf) {
        return Some(plain.to_vec());
    }
    let mut buf = data[..full_len].to_vec();
    let decryptor = Decryptor::<Aes128>::new(key.into(), iv.into());
    decryptor
        .decrypt_padded_mut::<NoPadding>(&mut buf)
        .ok()
        .map(<[u8]>::to_vec)
}

/// Runs external ffprobe/ffmpeg decode checks (no curl).
fn decode_check(
    input: &str,
    send_headers: bool,
    ua: &str,
    referer: Option<&str>,
    extra_headers: &[(String, String)],
    timeout_secs: u64,
) -> DecodeResult {
    let mut result = DecodeResult {
        tool: "ffmpeg".to_owned(),
        available: false,
        ok: false,
        rc: None,
        ffprobe_rc: None,
        codec: None,
        width: None,
        height: None,
        error: None,
    };
    let header_arg = ffmpeg_headers(ua, referer, extra_headers);
    let timeout = Duration::from_secs(timeout_secs.max(5) + 10);
    let mut probe_args: Vec<String> = vec!["-v".to_owned(), "error".to_owned()];
    if send_headers {
        probe_args.push("-headers".to_owned());
        probe_args.push(header_arg.clone());
    }
    probe_args.extend([
        "-select_streams".to_owned(),
        "v:0".to_owned(),
        "-show_entries".to_owned(),
        "stream=codec_name,width,height".to_owned(),
        "-of".to_owned(),
        "json".to_owned(),
        input.to_owned(),
    ]);
    let mut probe_cmd = Command::new("ffprobe");
    probe_cmd
        .args(&probe_args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    match run_with_timeout(&mut probe_cmd, timeout) {
        Ok(probe) => {
            result.available = true;
            result.ffprobe_rc = probe.status.code();
            if let Ok(value) = serde_json::from_str::<Value>(&probe.stdout)
                && let Some(stream) = value.pointer("/streams/0")
            {
                result.codec = stream
                    .get("codec_name")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                result.width = stream.get("width").and_then(Value::as_u64);
                result.height = stream.get("height").and_then(Value::as_u64);
            }
        }
        Err(err) if err.contains("No such file") || err.contains("not found") => {
            result.error = Some("ffprobe 없음".to_owned());
        }
        Err(err) => {
            result.available = true;
            result.ffprobe_rc = Some(-1);
            result.error = Some(format!("ffprobe 실행 실패: {}", truncate(&err, 200)));
        }
    }
    // Actual 2-second decode to null muxer.
    let mut decode_args: Vec<String> =
        vec!["-nostdin".to_owned(), "-v".to_owned(), "error".to_owned()];
    if send_headers {
        decode_args.push("-headers".to_owned());
        decode_args.push(header_arg);
    }
    decode_args.extend([
        "-i".to_owned(),
        input.to_owned(),
        "-t".to_owned(),
        "2".to_owned(),
        "-an".to_owned(),
        "-f".to_owned(),
        "null".to_owned(),
        "-".to_owned(),
    ]);
    let mut decode_cmd = Command::new("ffmpeg");
    decode_cmd
        .args(&decode_args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    match run_with_timeout(&mut decode_cmd, timeout) {
        Ok(decoded) => {
            result.available = true;
            result.rc = decoded.status.code();
            result.ok = decoded.status.success();
            if !result.ok && result.error.is_none() {
                let stderr = decoded.stderr.trim();
                result.error = Some(if stderr.is_empty() {
                    format!("ffmpeg rc={:?}", result.rc)
                } else {
                    truncate(stderr.lines().last().unwrap_or(stderr), 300)
                });
            }
        }
        Err(err) if err.contains("No such file") || err.contains("not found") => {
            result.error = Some("ffmpeg 없음".to_owned());
        }
        Err(err) => {
            result.available = true;
            result.rc = Some(-1);
            result.error = Some(format!("ffmpeg 실행 실패: {}", truncate(&err, 200)));
        }
    }
    result
}

fn ffmpeg_headers(ua: &str, referer: Option<&str>, extra_headers: &[(String, String)]) -> String {
    use std::fmt::Write as _;
    let mut out = format!("User-Agent: {ua}\r\n");
    if let Some(value) = referer {
        let _ = write!(out, "Referer: {value}\r\n");
    }
    for (key, value) in extra_headers {
        if !key.eq_ignore_ascii_case("user-agent") && !key.eq_ignore_ascii_case("referer") {
            let _ = write!(out, "{key}: {value}\r\n");
        }
    }
    out
}

struct ProcessOutput {
    status: std::process::ExitStatus,
    stdout: String,
    stderr: String,
}

fn run_with_timeout(cmd: &mut Command, timeout: Duration) -> Result<ProcessOutput, String> {
    let mut child = cmd.spawn().map_err(|err| err.to_string())?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if started.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("timeout after {}s", timeout.as_secs()));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(err) => return Err(err.to_string()),
        }
    }
    let output = child.wait_with_output().map_err(|err| err.to_string())?;
    Ok(ProcessOutput {
        status: output.status,
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

fn truncate(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// CLI entry point for `mgctl check-video`.
pub fn check_video_command(
    url: &str,
    referer: Option<String>,
    ua: Option<String>,
    timeout_secs: u64,
    decode: bool,
    retries: u32,
    extra_headers: Vec<(String, String)>,
) -> Result<()> {
    if !url.starts_with("http://") && !url.starts_with("https://") {
        bail!("URL은 http:// 또는 https://로 시작해야 합니다: {url}");
    }
    let opts = CheckOptions {
        referer,
        ua: ua.unwrap_or_else(|| DEFAULT_UA.to_owned()),
        timeout_secs,
        decode,
        retries,
        extra_headers,
    };
    let agent = build_agent(timeout_secs);
    let report = check_url(&agent, url, &opts);
    println!(
        "{}",
        serde_json::to_string_pretty(&report.to_json()).context("JSON 직렬화 실패")?
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{classify_bytes, origin_referer, parse_hls_key, resolve_url};

    #[test]
    fn origin_referer_keeps_scheme_and_host() {
        assert_eq!(
            origin_referer("https://example.com/a/b?x=1"),
            Some("https://example.com/".to_owned())
        );
        assert_eq!(origin_referer("not-a-url"), None);
    }

    #[test]
    fn resolve_url_handles_relative_paths() {
        let base = "https://cdn.example.com/a/b/index.m3u8?t=1";
        assert_eq!(
            resolve_url(base, "seg.ts"),
            "https://cdn.example.com/a/b/seg.ts"
        );
        assert_eq!(
            resolve_url(base, "/x/y.ts"),
            "https://cdn.example.com/x/y.ts"
        );
        assert_eq!(
            resolve_url(base, "//other.example.com/z.ts"),
            "https://other.example.com/z.ts"
        );
        assert_eq!(
            resolve_url(base, "https://full.example.com/q.ts"),
            "https://full.example.com/q.ts"
        );
    }

    #[test]
    fn classify_bytes_detects_playlists_ts_and_mp4() {
        assert_eq!(
            classify_bytes(b"#EXTM3U\n#EXTINF:1,\n", "application/x-mpegURL"),
            "m3u8"
        );
        assert_eq!(classify_bytes(&[0x47; 188], "text/plain"), "ts");
        assert_eq!(
            classify_bytes(b"\x00\x00\x00\x18ftypisom", "video/mp4"),
            "mp4"
        );
        assert_eq!(
            classify_bytes(b"<html><body>403</body></html>", "text/html"),
            "html"
        );
        assert_eq!(classify_bytes(b"GIF89a", "image/gif"), "image");
        assert_ne!(classify_bytes(b"tiny", "text/plain"), "ts");
    }

    #[test]
    fn parse_hls_key_extracts_method_uri_and_iv() {
        let key = parse_hls_key(
            "#EXT-X-KEY:METHOD=AES-128,URI=\"/k/abc?e=1&t=2\",IV=0x000102030405060708090a0b0c0d0e0f",
            "https://cdn.example.com/v/index.m3u8",
        );
        let key = key.expect("key");
        assert_eq!(key.uri, "https://cdn.example.com/k/abc?e=1&t=2");
        assert_eq!(key.iv[0], 0);
        assert_eq!(key.iv[15], 15);
        assert!(parse_hls_key("#EXT-X-KEY:METHOD=NONE", "https://x/").is_none());
    }
}
