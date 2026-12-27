use std::io::Write;

use anyhow::Result;
use reforge_schema::Report;

pub(super) fn write_html(mut writer: impl Write, report: &Report) -> Result<()> {
    let payload = sanitize_json_payload(&serde_json::to_string(report)?);
    let css = sanitize_inline_style(include_str!("../assets/report-app.css"));
    let js = sanitize_inline_script(include_str!("../assets/report-app.js"));
    writer.write_all(br#"<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width"><title>Reforge report</title><style>"#)?;
    writer.write_all(css.as_bytes())?;
    writer.write_all(br#"</style></head><body><div id="reforge-report-root"></div><script id="reforge-report-data" type="application/json">"#)?;
    writer.write_all(payload.as_bytes())?;
    writer.write_all(br#"</script><script>"#)?;
    writer.write_all(js.as_bytes())?;
    writer.write_all(b"</script></body></html>")?;
    Ok(())
}

pub(super) fn sanitize_json_payload(json: &str) -> String {
    json.replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

pub(super) fn sanitize_inline_style(css: &str) -> String {
    escape_closing_tag(css, "style")
}

pub(super) fn sanitize_inline_script(js: &str) -> String {
    escape_closing_tag(js, "script")
}

fn escape_closing_tag(input: &str, tag: &str) -> String {
    let tag_bytes = tag.as_bytes();
    let needle_len = 2 + tag_bytes.len();
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut index = 0;
    while index < bytes.len() {
        if index + needle_len <= bytes.len()
            && bytes[index] == b'<'
            && bytes[index + 1] == b'/'
            && bytes[index + 2..index + needle_len].eq_ignore_ascii_case(tag_bytes)
        {
            out.push_str("<\\/");
            out.push_str(&input[index + 2..index + needle_len]);
            index += needle_len;
        } else {
            let ch = input[index..].chars().next().unwrap();
            out.push(ch);
            index += ch.len_utf8();
        }
    }
    out
}
