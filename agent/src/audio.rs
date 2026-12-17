//! Microphone recording through PipeWire's pw-record, and WAV loading.
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

pub struct Recording { child: Child, pub path: PathBuf, started: std::time::Instant, fake: Option<PathBuf> }

pub fn start(path: &Path) -> Result<Recording> {
    // Test hook: ARGUS_FAKE_MIC=/path/to.wav replays a file instead of using the microphone.
    if let Some(f) = std::env::var_os("ARGUS_FAKE_MIC") {
        let child = Command::new("sleep").arg("3600").spawn()?;
        return Ok(Recording { child, path: path.to_path_buf(), started: std::time::Instant::now(), fake: Some(PathBuf::from(f)) });
    }
    let child = Command::new("pw-record")
        .args(["--rate", "16000", "--channels", "1", "--format", "s16"])
        .arg(path)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .spawn().context("pw-record not found (PipeWire)")?;
    Ok(Recording { child, path: path.to_path_buf(), started: std::time::Instant::now(), fake: None })
}

impl Recording {
    pub fn seconds(&self) -> f32 { self.started.elapsed().as_secs_f32() }

    /// SIGINT lets pw-record finish the WAV header properly.
    pub fn stop(mut self) -> Result<PathBuf> {
        if let Some(f) = self.fake.take() {
            let _ = self.child.kill();
            let _ = self.child.wait();
            std::fs::copy(&f, &self.path)?;
            return Ok(self.path);
        }
        let _ = Command::new("kill").args(["-INT", &self.child.id().to_string()]).status();
        for _ in 0..40 {
            if self.child.try_wait()?.is_some() { return Ok(self.path); }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        Ok(self.path)
    }
}

/// Loads a WAV as 16 kHz mono f32 (what Whisper expects).
pub fn load_wav(path: &Path) -> Result<Vec<f32>> {
    let mut r = hound::WavReader::open(path).with_context(|| format!("reading {}", path.display()))?;
    let spec = r.spec();
    anyhow::ensure!(spec.sample_rate == 16000, "need 16 kHz audio, got {} Hz", spec.sample_rate);
    let ch = spec.channels.max(1) as usize;
    let raw: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Int => r.samples::<i16>().map(|s| s.map(|v| v as f32 / 32768.0)).collect::<Result<_, _>>()?,
        hound::SampleFormat::Float => r.samples::<f32>().collect::<Result<_, _>>()?,
    };
    Ok(raw.chunks(ch).map(|c| c.iter().sum::<f32>() / ch as f32).collect())
}
