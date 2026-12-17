//! Full-screen capture through the XDG Screenshot portal.
use anyhow::{Context, Result};
use ashpd::desktop::screenshot::Screenshot;
use image::RgbImage;

pub async fn capture() -> Result<RgbImage> {
    let shot = Screenshot::request()
        .interactive(false)
        .modal(false)
        .send()
        .await?
        .response()
        .context("screenshot was refused")?;
    let url = url::Url::parse(shot.uri().as_str())?;
    let path = url.to_file_path().map_err(|_| anyhow::anyhow!("screenshot URI is not a file: {url}"))?;
    let img = image::open(&path).with_context(|| format!("reading {}", path.display()))?.to_rgb8();
    // The portal writes a file for every capture; the agent never keeps it (privacy rule P-1).
    let _ = std::fs::remove_file(&path);
    Ok(img)
}
