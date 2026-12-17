//! Live screen frames from the ScreenCast stream that the RemoteDesktop session already opens.
//! A small GStreamer helper (frames_helper.py) keeps the newest frame in memory; asking for one
//! costs a memory copy instead of a Screenshot-portal request + PNG file + decode.
use anyhow::{bail, Context, Result};
use image::RgbImage;
use std::os::fd::{AsRawFd, OwnedFd};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout};

const HELPER: &str = include_str!("frames_helper.py");

pub struct Frames {
    _child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    /// Logical monitor size (the coordinate space of element boxes and clicks).
    logical: (u32, u32),
}

#[derive(serde::Deserialize)]
struct Header { w: Option<u32>, h: Option<u32>, fmt: Option<String>, stride: Option<usize>, len: Option<usize>, err: Option<String> }

impl Frames {
    pub async fn start(fd: OwnedFd, node: u32, logical: (i32, i32)) -> Result<Self> {
        let raw = fd.as_raw_fd();
        let mut cmd = tokio::process::Command::new("python3");
        cmd.arg("-I").arg("-c").arg(HELPER).arg("3").arg(node.to_string())
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
            .kill_on_drop(true);
        // Hand the PipeWire remote to the helper as fd 3 (dup2 clears close-on-exec).
        unsafe {
            cmd.pre_exec(move || {
                if raw == 3 {
                    let flags = libc::fcntl(3, libc::F_GETFD);
                    if flags < 0 || libc::fcntl(3, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                } else if libc::dup2(raw, 3) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = cmd.spawn().context("starting the frame reader (python3 + GStreamer pipewiresrc)")?;
        drop(fd);
        let stdin = child.stdin.take().context("no stdin")?;
        let stdout = BufReader::new(child.stdout.take().context("no stdout")?);
        Ok(Self { _child: child, stdin, stdout, logical: (logical.0.max(1) as u32, logical.1.max(1) as u32) })
    }

    /// The newest frame, scaled to the logical monitor size.
    pub async fn snap(&mut self) -> Result<RgbImage> {
        tokio::time::timeout(Duration::from_secs(5), self.snap_inner()).await
            .map_err(|_| anyhow::anyhow!("frame reader timed out"))?
    }

    async fn snap_inner(&mut self) -> Result<RgbImage> {
        self.stdin.write_all(b"snap\n").await?;
        self.stdin.flush().await?;
        let mut line = String::new();
        if self.stdout.read_line(&mut line).await? == 0 { bail!("frame reader exited"); }
        let h: Header = serde_json::from_str(line.trim()).with_context(|| format!("bad frame header: {line}"))?;
        if let Some(e) = h.err { bail!("frame reader: {e}"); }
        let (w, hh, len, stride) = (h.w.context("w")?, h.h.context("h")?, h.len.context("len")?, h.stride.context("stride")?);
        let mut data = vec![0u8; len];
        self.stdout.read_exact(&mut data).await?;
        let fmt = h.fmt.unwrap_or_default();
        let (bpp, ri, gi, bi) = match fmt.as_str() {
            "BGRx" | "BGRA" => (4, 2, 1, 0),
            "RGBx" | "RGBA" => (4, 0, 1, 2),
            "xRGB" | "ARGB" => (4, 1, 2, 3),
            "xBGR" | "ABGR" => (4, 3, 2, 1),
            "RGB" => (3, 0, 1, 2),
            "BGR" => (3, 2, 1, 0),
            other => bail!("unsupported frame format {other}"),
        };
        if stride < w as usize * bpp || data.len() < stride * hh as usize { bail!("short frame"); }
        let mut img = RgbImage::new(w, hh);
        for y in 0..hh as usize {
            let row = &data[y * stride..y * stride + w as usize * bpp];
            for (x, px) in row.chunks_exact(bpp).enumerate() {
                img.put_pixel(x as u32, y as u32, image::Rgb([px[ri], px[gi], px[bi]]));
            }
        }
        if (w, hh) != self.logical {
            img = image::imageops::resize(&img, self.logical.0, self.logical.1, image::imageops::FilterType::Triangle);
        }
        Ok(img)
    }
}
