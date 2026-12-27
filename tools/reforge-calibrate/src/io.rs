use std::fs::File;
use std::io::{BufReader, BufWriter};
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub(crate) fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T> {
    serde_json::from_reader(BufReader::new(
        File::open(path).with_context(|| format!("failed to open {}", path.display()))?,
    ))
    .with_context(|| format!("failed to parse {}", path.display()))
}

pub(crate) fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    serde_json::to_writer_pretty(
        BufWriter::new(
            File::create(path).with_context(|| format!("failed to create {}", path.display()))?,
        ),
        value,
    )?;
    Ok(())
}

pub(crate) fn sha256_bytes(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

pub(crate) fn sha256_file(path: &Path) -> Result<String> {
    let bytes =
        std::fs::read(path).with_context(|| format!("failed to read {}", path.display()))?;
    Ok(sha256_bytes(&bytes))
}

pub(crate) fn short_digest(domain: &str, value: &str) -> String {
    let mut digest = Sha256::new();
    digest.update(domain.as_bytes());
    digest.update([0]);
    digest.update(value.as_bytes());
    format!("{domain}-{}", hex::encode(digest.finalize()))[..domain.len() + 17].into()
}

pub(crate) fn is_lowercase_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub(crate) fn validate_sha256(label: &str, digest: &str) -> Result<()> {
    if !is_lowercase_hex(digest, 64) {
        bail!("{label} digest must be a lowercase SHA-256");
    }
    Ok(())
}

pub(crate) fn aggregate_kv_digest<'a>(
    pairs: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> String {
    let mut values = pairs.into_iter().collect::<Vec<_>>();
    values.sort();
    let mut digest = Sha256::new();
    for (key, value) in values {
        digest.update(key.as_bytes());
        digest.update([0]);
        digest.update(value.as_bytes());
        digest.update([0]);
    }
    hex::encode(digest.finalize())
}

pub(crate) fn packet_digest(sites: &[crate::model::PacketSite]) -> Result<String> {
    Ok(short_digest("packet", &serde_json::to_string(sites)?))
}

pub(crate) fn site_id(
    rule: &str,
    language: &str,
    repository_bucket: &str,
    summary: &serde_json::Value,
) -> Result<String> {
    let semantic = serde_json::to_vec(&(rule, language, repository_bucket, summary))?;
    Ok(short_digest("site", &String::from_utf8_lossy(&semantic)))
}
