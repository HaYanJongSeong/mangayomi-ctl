//! String-aware JSON text scanning for isar's export and backup JSON.

pub struct Member {
    pub start: usize,
    pub end: usize,
    pub is_string: bool,
}

pub fn find_bytes(buf: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    if needle.len() == 0 || from >= buf.len() {
        return None;
    }
    let mut i = from;
    while i + needle.len() <= buf.len() {
        let mut j: usize = 0;
        while j < needle.len() && buf[i + j] == needle[j] {
            j += 1;
        }
        if j == needle.len() {
            return Some(i);
        }
        i += 1;
    }
    None
}

pub fn string_end(buf: &[u8], quote: usize) -> usize {
    let mut i = quote + 1;
    while i < buf.len() {
        let c = buf[i];
        if c == b'\\' {
            i += 2;
            continue;
        }
        if c == b'"' {
            return i + 1;
        }
        i += 1;
    }
    buf.len()
}

pub fn matching(buf: &[u8], open_idx: usize) -> Option<usize> {
    let mut depth: i32 = 0;
    let mut i = open_idx;
    while i < buf.len() {
        let c = buf[i];
        if c == b'"' {
            i = string_end(buf, i);
            continue;
        }
        if c == b'{' || c == b'[' {
            depth += 1;
        } else if c == b'}' || c == b']' {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

pub fn skip_ws(buf: &[u8], mut i: usize) -> usize {
    while i < buf.len() {
        let c = buf[i];
        if c == b' ' || c == b'\n' || c == b'\r' || c == b'\t' {
            i += 1;
        } else {
            break;
        }
    }
    i
}

/// Top-level element spans inside the bracket pair at `open`/`close`.
pub fn elements(buf: &[u8], open: usize, close: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut i = open + 1;
    while i < close {
        while i < close {
            let c = buf[i];
            if c == b' ' || c == b'\n' || c == b'\r' || c == b'\t' || c == b',' {
                i += 1;
            } else {
                break;
            }
        }
        if i >= close {
            break;
        }
        let start = i;
        let mut depth: i32 = 0;
        while i < close {
            let c = buf[i];
            if c == b'"' {
                i = string_end(buf, i);
                continue;
            }
            if c == b'{' || c == b'[' {
                depth += 1;
            } else if c == b'}' || c == b']' {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            } else if c == b',' && depth == 0 {
                break;
            }
            i += 1;
        }
        let mut end = i;
        while end > start {
            let c = buf[end - 1];
            if c == b' ' || c == b'\n' || c == b'\r' || c == b'\t' {
                end -= 1;
            } else {
                break;
            }
        }
        if end > start {
            out.push((start, end));
        }
        if i < close && buf[i] == b',' {
            i += 1;
        }
    }
    out
}

/// Value span of object member `key`; string members exclude their quotes.
pub fn member(buf: &[u8], key: &str) -> Option<Member> {
    let mut needle = Vec::new();
    needle.push(b'"');
    let key_bytes = key.as_bytes();
    let mut k: usize = 0;
    while k < key_bytes.len() {
        needle.push(key_bytes[k]);
        k += 1;
    }
    needle.push(b'"');
    let mut from: usize = 0;
    loop {
        let Some(pos) = find_bytes(buf, from, &needle) else {
            return None;
        };
        from = pos + needle.len();
        let mut i = skip_ws(buf, pos + needle.len());
        if i >= buf.len() || buf[i] != b':' {
            continue;
        }
        i = skip_ws(buf, i + 1);
        if i >= buf.len() {
            return None;
        }
        let c = buf[i];
        if c == b'"' {
            let end = string_end(buf, i);
            if end < 2 {
                return None;
            }
            return Some(Member {
                start: i + 1,
                end: end - 1,
                is_string: true,
            });
        }
        if c == b'{' || c == b'[' {
            let Some(end) = matching(buf, i) else {
                return None;
            };
            return Some(Member {
                start: i,
                end: end + 1,
                is_string: false,
            });
        }
        let mut j = i;
        while j < buf.len() {
            let d = buf[j];
            if d == b',' || d == b'}' || d == b']' || d == b' ' || d == b'\n' || d == b'\r' || d == b'\t' {
                break;
            }
            j += 1;
        }
        return Some(Member {
            start: i,
            end: j,
            is_string: false,
        });
    }
}

pub fn parse_i64(bytes: &[u8]) -> Option<i64> {
    let text = String::from_utf8(bytes.to_vec()).ok()?;
    let trimmed = text.as_str().trim();
    match trimmed.parse::<i64>() {
        Ok(value) => Some(value),
        Err(_) => None,
    }
}

/// Replaces the spans in `edits` (sorted ascending by start) in one pass.
pub fn apply_edits(buf: &[u8], edits: &Vec<(usize, usize, Vec<u8>)>) -> Vec<u8> {
    let mut out = Vec::new();
    let mut pos: usize = 0;
    let mut e: usize = 0;
    while e < edits.len() {
        let edit = &edits[e];
        while pos < edit.0 {
            out.push(buf[pos]);
            pos += 1;
        }
        let mut k: usize = 0;
        while k < edit.2.len() {
            out.push(edit.2[k]);
            k += 1;
        }
        pos = edit.1;
        e += 1;
    }
    while pos < buf.len() {
        out.push(buf[pos]);
        pos += 1;
    }
    out
}
