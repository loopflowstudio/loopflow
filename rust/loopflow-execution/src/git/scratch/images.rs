//! The capture stamp shared by page compilation, loopback and landed Review.
use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Serialize, Deserialize)]
pub struct StampedImage {
    pub src: String,
    pub path: PathBuf,
    pub sha256: String,
    width: u32,
    height: u32,
    pub mime: String,
}

impl StampedImage {
    pub fn from_bytes(src: &str, path: PathBuf, bytes: &[u8]) -> Result<Self> {
        let (mime, width, height) = dimensions(bytes)
            .filter(|(_, w, h)| *w > 0 && *h > 0)
            .context("expected a PNG or JPEG image")?;
        Ok(Self {
            src: src.to_owned(),
            path,
            sha256: hex::encode(Sha256::digest(bytes)),
            width,
            height,
            mime: mime.into(),
        })
    }

    pub(crate) fn dimension_attributes(&self) -> String {
        format!(r#" width="{}" height="{}""#, self.width, self.height)
    }

    pub fn attributes(&self) -> String {
        format!(
            r#"{} data-lf-src="{}""#,
            self.dimension_attributes(),
            escape_html(&self.src)
        )
    }

    pub(crate) fn matches(&self, bytes: &[u8]) -> bool {
        dimensions(bytes) == Some((self.mime.as_str(), self.width, self.height))
            && self.width > 0
            && self.height > 0
            && hex::encode(Sha256::digest(bytes)) == self.sha256
    }
}

pub fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

// Only read dimensions. Pixel decoding belongs to the renderer.
fn dimensions(bytes: &[u8]) -> Option<(&'static str, u32, u32)> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR")
        && bytes.ends_with(b"\0\0\0\0IEND\xaeB`\x82")
    {
        let width = u32::from_be_bytes(bytes.get(16..20)?.try_into().ok()?);
        let height = u32::from_be_bytes(bytes.get(20..24)?.try_into().ok()?);
        return Some(("image/png", width, height));
    }

    let mut rest = bytes
        .strip_prefix(&[0xff, 0xd8])?
        .strip_suffix(&[0xff, 0xd9])?;
    let mut frame = None;
    while let Some(segment) = rest.strip_prefix(&[0xff]) {
        let (&marker, payload) = segment.split_first()?;
        if marker == 0xff {
            rest = payload;
            continue;
        }
        let len = u16::from_be_bytes(payload.get(..2)?.try_into().ok()?) as usize;
        let data = payload.get(2..len)?;
        match marker {
            0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => {
                let height = u16::from_be_bytes(data.get(1..3)?.try_into().ok()?);
                let width = u16::from_be_bytes(data.get(3..5)?.try_into().ok()?);
                frame = Some(("image/jpeg", width.into(), height.into()));
            }
            0xda => return frame,
            _ => {}
        }
        rest = &payload[len..];
    }
    None
}
