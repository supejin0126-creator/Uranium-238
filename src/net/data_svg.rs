use super::{NetError, MAX_BODY_BYTES};

const ALLOWED_DATA_MIMES: &[&str] = &[
    "image/png",
    "image/jpeg",
    "image/jpg",
    "image/gif",
    "image/webp",
    "image/svg+xml",
    "text/css",
    "application/javascript",
    "text/javascript",
    "text/plain",
    "font/ttf",
    "font/otf",
    "font/sfnt",
    "application/font-sfnt",
    "application/x-font-ttf",
    "application/x-font-truetype",
    "application/vnd.ms-opentype",
];

fn normalize_data_mime(raw_meta: &str) -> (&str, bool) {
    let mut is_base64 = false;
    let mut mime = "text/plain";
    for (idx, part) in raw_meta.split(';').enumerate() {
        let trimmed = part.trim();
        if idx == 0 && !trimmed.is_empty() && trimmed.contains('/') {
            mime = trimmed;
        } else if trimmed.eq_ignore_ascii_case("base64") {
            is_base64 = true;
        }
    }
    (mime, is_base64)
}

/// Returns `true` when `raw` is a bounded `data:` subresource with an explicitly allowlisted safe MIME type.
pub(super) fn is_safe_data_subresource_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.len() > MAX_BODY_BYTES * 2 {
        return false;
    }
    let Some(rest) = strip_data_prefix(trimmed) else {
        return false;
    };
    let Some((meta, _)) = rest.split_once(',') else {
        return false;
    };
    let (mime, _) = normalize_data_mime(meta);
    let lower = mime.to_ascii_lowercase();
    ALLOWED_DATA_MIMES.iter().any(|m| *m == lower)
}

/// Decodes RFC 2397 `data:[<mediatype>][;base64],<data>` while enforcing the safe subresource MIME whitelist and byte limit.
pub(super) fn decode_data_uri(raw: &str) -> Result<(String, Vec<u8>), NetError> {
    let trimmed = raw.trim();
    if trimmed.len() > MAX_BODY_BYTES * 2 {
        return Err(NetError::Blocked(format!(
            "data: URI exceeded maximum allowed URL size ({} bytes)",
            MAX_BODY_BYTES * 2
        )));
    }
    let rest = strip_data_prefix(trimmed)
        .ok_or_else(|| NetError::InvalidUrl("Not a data: URI".to_string()))?;
    let (meta, payload) = rest
        .split_once(',')
        .ok_or_else(|| NetError::InvalidUrl("Malformed data: URI missing comma".to_string()))?;
    let (mime_raw, is_base64) = normalize_data_mime(meta);
    let mime = mime_raw.to_ascii_lowercase();
    if !ALLOWED_DATA_MIMES.iter().any(|m| *m == mime) {
        return Err(NetError::Blocked(format!(
            "Blocked disallowed data: URI MIME type '{mime}'"
        )));
    }

    let bytes = if is_base64 {
        decode_base64_bounded(payload, MAX_BODY_BYTES)?
    } else {
        percent_decode_bytes_bounded(payload, MAX_BODY_BYTES)?
    };
    Ok((mime, bytes))
}

fn strip_data_prefix(s: &str) -> Option<&str> {
    let head = s.as_bytes().get(..5)?;
    head.eq_ignore_ascii_case(b"data:").then(|| &s[5..])
}

fn percent_decode_bytes_bounded(input: &str, max_bytes: usize) -> Result<Vec<u8>, NetError> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len().min(4096));
    let mut i = 0;
    while i < bytes.len() {
        let b = if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_digit(bytes[i + 1]), hex_digit(bytes[i + 2])) {
                i += 3;
                (hi << 4) | lo
            } else {
                i += 1;
                bytes[i - 1]
            }
        } else {
            i += 1;
            bytes[i - 1]
        };
        if out.len() >= max_bytes {
            return Err(NetError::Decode(format!(
                "data: URI payload exceeded {max_bytes} bytes"
            )));
        }
        out.push(b);
    }
    Ok(out)
}

#[inline]
fn hex_digit(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[inline]
fn base64_val(b: u8) -> Option<u8> {
    match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'+' | b'-' => Some(62),
        b'/' | b'_' => Some(63),
        _ => None,
    }
}

fn decode_base64_bounded(input: &str, max_bytes: usize) -> Result<Vec<u8>, NetError> {
    let mut out = Vec::with_capacity((input.len() * 3 / 4).min(max_bytes));
    let mut buf = [0u8; 4];
    let mut buf_len = 0usize;
    let mut pad = 0usize;

    for b in input.bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        if b == b'=' {
            pad += 1;
            buf[buf_len] = 0;
            buf_len += 1;
        } else if let Some(val) = base64_val(b) {
            if pad > 0 {
                return Err(NetError::Decode("Invalid padding in data: base64 payload".to_string()));
            }
            buf[buf_len] = val;
            buf_len += 1;
        } else {
            return Err(NetError::Decode("Invalid character in data: base64 payload".to_string()));
        }

        if buf_len == 4 {
            let chunk_bytes = 3usize.saturating_sub(pad.min(2));
            if out.len() + chunk_bytes > max_bytes {
                return Err(NetError::Decode(format!(
                    "data: base64 payload exceeded {max_bytes} bytes"
                )));
            }
            let combined = ((buf[0] as u32) << 18)
                | ((buf[1] as u32) << 12)
                | ((buf[2] as u32) << 6)
                | (buf[3] as u32);
            out.push(((combined >> 16) & 0xFF) as u8);
            if pad < 2 {
                out.push(((combined >> 8) & 0xFF) as u8);
            }
            if pad == 0 {
                out.push((combined & 0xFF) as u8);
            }
            buf_len = 0;
            pad = 0;
        }
    }

    if buf_len == 2 {
        if out.len() + 1 > max_bytes {
            return Err(NetError::Decode("data: base64 payload exceeded limit".to_string()));
        }
        out.push((buf[0] << 2) | (buf[1] >> 4));
    } else if buf_len == 3 {
        if out.len() + 2 > max_bytes {
            return Err(NetError::Decode("data: base64 payload exceeded limit".to_string()));
        }
        let combined = ((buf[0] as u32) << 12) | ((buf[1] as u32) << 6) | (buf[2] as u32);
        out.push(((combined >> 10) & 0xFF) as u8);
        out.push(((combined >> 2) & 0xFF) as u8);
    } else if buf_len == 1 {
        return Err(NetError::Decode("Truncated data: base64 payload".to_string()));
    }

    Ok(out)
}
