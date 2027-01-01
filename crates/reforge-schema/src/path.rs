use std::borrow::Cow;

pub fn canonical_path(path: &str) -> String {
    canonical_path_cow(path).into_owned()
}

pub fn normalize_slashes(path: &str) -> Cow<'_, str> {
    if path.contains('\\') {
        Cow::Owned(path.replace('\\', "/"))
    } else {
        Cow::Borrowed(path)
    }
}

pub(crate) fn canonical_path_cow(path: &str) -> Cow<'_, str> {
    if is_already_canonical_relative(path) {
        return Cow::Borrowed(path);
    }
    let normalized = normalize_slashes(path);
    let normalized = strip_windows_verbatim_prefix(&normalized);
    let (prefix, rest, is_abs) = split_canonical_root(&normalized);
    if prefix == "//?" {
        return Cow::Owned(format!("//?/{rest}"));
    }
    let mut parts: Vec<&str> = Vec::new();
    for part in rest.split('/') {
        push_canonical_segment(&mut parts, part, is_abs);
    }
    Cow::Owned(format_canonical_parts(prefix, &parts, is_abs))
}

fn is_already_canonical_relative(path: &str) -> bool {
    if path.is_empty() || path == "." {
        return true;
    }
    if path.contains('\\')
        || path.starts_with('/')
        || path.ends_with('/')
        || is_windows_drive_prefix(path)
    {
        return false;
    }
    path.split('/')
        .all(|part| !part.is_empty() && part != "." && part != "..")
}

pub fn is_windows_drive_prefix(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

pub fn is_windows_drive_absolute(s: &str) -> bool {
    is_windows_drive_prefix(s) && s.as_bytes().get(2) == Some(&b'/')
}

fn is_unc_server(segment: &str) -> bool {
    !segment.is_empty() && segment != "?" && segment != "."
}

pub fn is_unc_path(s: &str) -> bool {
    s.strip_prefix("//")
        .is_some_and(|rest| is_unc_server(rest.split('/').next().unwrap_or("")))
}

pub fn strip_windows_verbatim_prefix(normalized: &str) -> Cow<'_, str> {
    let Some(rest) = normalized.strip_prefix("//?/") else {
        return Cow::Borrowed(normalized);
    };
    let bytes = rest.as_bytes();
    if bytes.len() >= 4 && bytes[..3].eq_ignore_ascii_case(b"UNC") && bytes[3] == b'/' {
        let after_unc = &rest[4..];
        let mut segs = after_unc.splitn(3, '/');
        if matches!(
            (segs.next(), segs.next()),
            (Some(s), Some(sh)) if is_unc_server(s) && !sh.is_empty()
        ) {
            return Cow::Owned(format!("//{after_unc}"));
        }
        return Cow::Borrowed(normalized);
    }
    if is_windows_drive_absolute(rest) {
        return Cow::Borrowed(rest);
    }
    Cow::Borrowed(normalized)
}

pub(crate) fn is_windows_drive_relative(path: &str) -> bool {
    is_windows_drive_prefix(path) && !is_windows_drive_absolute(path)
}

fn split_canonical_root(normalized: &str) -> (&str, &str, bool) {
    if is_windows_drive_prefix(normalized) {
        let is_abs = is_windows_drive_absolute(normalized);
        let rest = if is_abs {
            &normalized[3..]
        } else {
            &normalized[2..]
        };
        return (&normalized[..2], rest, is_abs);
    }
    if let Some(after_unc) = normalized.strip_prefix("//") {
        let mut segments = after_unc.splitn(3, '/');
        if let Some(server) = segments.next()
            && !server.is_empty()
        {
            if !is_unc_server(server) {
                let prefix_len = 2 + server.len();
                let rest = normalized.get(prefix_len + 1..).unwrap_or("");
                return (&normalized[..prefix_len], rest, true);
            }
            if let Some(share) = segments.next() {
                if !share.is_empty() {
                    let prefix_len = 2 + server.len() + 1 + share.len();
                    let rest = segments.next().unwrap_or("");
                    return (&normalized[..prefix_len], rest, true);
                }
                if let Some(tail) = segments.next() {
                    let prefix_len = 2 + server.len() + 1;
                    return (&normalized[..prefix_len], tail, true);
                }
            }
            let prefix_len = 2 + server.len();
            return (&normalized[..prefix_len], "", true);
        }
    }
    if let Some(rest) = normalized.strip_prefix('/') {
        return ("/", rest, true);
    }
    ("", normalized, false)
}

fn push_canonical_segment<'a>(parts: &mut Vec<&'a str>, part: &'a str, is_abs: bool) {
    match part {
        "" | "." => {}
        ".." => {
            if parts.last().is_some_and(|last| *last != "..") {
                parts.pop();
            } else if !is_abs {
                parts.push("..");
            }
        }
        other => parts.push(other),
    }
}

fn format_canonical_parts(prefix: &str, parts: &[&str], is_abs: bool) -> String {
    if prefix == "/" {
        return if parts.is_empty() {
            "/".into()
        } else {
            format!("/{}", parts.join("/"))
        };
    }
    if !prefix.is_empty() {
        return match (is_abs, parts.is_empty()) {
            (true, true) => format!("{prefix}/"),
            (true, false) => format!("{prefix}/{}", parts.join("/")),
            (false, true) => prefix.to_owned(),
            (false, false) => format!("{prefix}{}", parts.join("/")),
        };
    }
    if parts.is_empty() {
        ".".into()
    } else {
        parts.join("/")
    }
}
