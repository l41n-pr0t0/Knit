//! A Knit phone's microphone as an input device of this computer (ADR-082), to choose in Discord,
//! OBS, Zoom and so on. The phone sends `kdeconnect.klink.mic` with raw PCM (48 kHz, mono, s16le)
//! as one endless payload; it goes into the named pipe of a `module-pipe-source`, which the sound
//! server shows as an input. Nothing here can reach a speaker. The input goes when the stream ends.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use klink_protocol::NetworkPacket;
use tokio::io::AsyncReadExt;
use tokio::net::unix::pipe;
use tokio::task::JoinHandle;

use crate::core::emit;
use crate::lan::IncomingPayload;
use crate::more::{Local, Out, PairedDevice, Plugin, Target, json};
use crate::sound::pactl;

/// From the phone: its microphone, as the payload.
pub const MIC: &str = "kdeconnect.klink.mic";

const SOURCE: &str = "knit_mic_";
/// 10 ms: written whole or not at all, so a sample is never cut in two.
const CHUNK: usize = 960;
/// Two pages, 85 ms: what waits when nobody listens or the Wi-Fi caught up, and so the delay.
const PIPE: usize = 8192;

pub fn plugins() -> Vec<Box<dyn Plugin>> {
    vec![Box::new(Mic::default())]
}

#[derive(Default)]
struct Mic {
    on: HashMap<String, JoinHandle<()>>,
    paired: Vec<PairedDevice>,
}

/// The input device, there as long as this is.
struct Source(String);

impl Drop for Source {
    fn drop(&mut self) {
        let _ = pactl(&["unload-module", &self.0]);
    }
}

/// The phone chose its name: only what cannot end the quoted text may stay.
fn label(name: &str) -> String {
    let name: String =
        name.chars().filter(|c| c.is_alphanumeric() || " -_.'()".contains(*c)).take(60).collect();
    let name = name.replace('\'', "’");
    format!("source_properties=device.description=\"{}\\ (Knit)\"", name.trim().replace(' ', "\\ "))
}

fn stale(short_modules: &str) -> Vec<&str> {
    short_modules
        .lines()
        .filter(|l| l.contains("module-pipe-source") && l.contains(&format!("source_name={SOURCE}")))
        .filter_map(|l| l.split_whitespace().next())
        .collect()
}

fn open(device: &str, name: &str) -> Result<(Source, pipe::Sender), String> {
    let id: String = device.chars().filter(char::is_ascii_alphanumeric).collect();
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).ok_or("XDG_RUNTIME_DIR is not set")?;
    let path = dir.join(format!("knit-mic-{id}.pcm"));
    let source = Source(pactl(&[
        "load-module",
        "module-pipe-source",
        &format!("source_name={SOURCE}{id}"),
        &format!("file={}", path.display()),
        "format=s16le",
        "rate=48000",
        "channels=1",
        &label(name),
    ])?);
    let pipe = open_pipe(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok((source, pipe))
}

fn open_pipe(path: &Path) -> std::io::Result<pipe::Sender> {
    let pipe = pipe::OpenOptions::new().open_sender(path)?;
    rustix::pipe::fcntl_setpipe_size(&pipe, PIPE)?;
    Ok(pipe)
}

/// Until the phone stops. What does not fit is dropped: waiting would make the voice late for good.
async fn pump(mut from: impl tokio::io::AsyncRead + Unpin, to: &pipe::Sender) {
    let mut chunk = [0u8; CHUNK];
    while from.read_exact(&mut chunk).await.is_ok() {
        match to.try_write(&chunk) {
            Err(e) if e.kind() != std::io::ErrorKind::WouldBlock => return,
            _ => {}
        }
    }
}

impl Plugin for Mic {
    fn incoming(&self) -> &'static [&'static str] {
        &[MIC]
    }
    fn outgoing(&self) -> &'static [&'static str] {
        &[MIC]
    }
    fn start(&mut self, _: Local) {
        for id in stale(&pactl(&["list", "short", "modules"]).unwrap_or_default()) {
            let _ = pactl(&["unload-module", id]);
        }
    }
    fn devices(&mut self, paired: &[PairedDevice]) {
        self.paired = paired.to_vec();
    }
    fn unloaded(&mut self, device: &str) {
        if let Some(task) = self.on.remove(device) {
            task.abort();
        }
    }
    fn take_payload(
        &mut self,
        device: &str,
        _: &NetworkPacket,
        payload: IncomingPayload,
    ) -> Option<IncomingPayload> {
        let old = self.on.remove(device);
        let name = self.paired.iter().find(|p| p.id == device).map_or("Phone", |p| &p.name).to_string();
        let device = device.to_string();
        let task = tokio::spawn({
            let device = device.clone();
            async move {
                // The one before must be gone: its input has the same name.
                if let Some(old) = old {
                    old.abort();
                    let _ = old.await;
                }
                match open(&device, &name) {
                    Ok((_source, pipe)) => {
                        emit(format!("mic {device} on"));
                        pump(payload, &pipe).await;
                    }
                    Err(e) => emit(format!("error mic {device} {}", json(&e))),
                }
                emit(format!("mic {device} off"));
            }
        });
        self.on.insert(device, task);
        None
    }
    fn packet(&mut self, _: &str, _: &NetworkPacket) -> Out {
        Out::default()
    }
    fn command(&mut self, _: &str, _: &str) -> Option<Result<(Target, Out), String>> {
        None
    }
    fn usage(&self) -> &'static [&'static str] {
        &[]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_cannot_add_arguments() {
        assert_eq!(label("Aether's S24"), "source_properties=device.description=\"Aether’s\\ S24\\ (Knit)\"");
        assert_eq!(label("a\" file=/x \\"), "source_properties=device.description=\"a\\ filex\\ (Knit)\"");
    }

    #[test]
    fn only_our_leftover_inputs_are_removed() {
        let list = "7\tmodule-pipe-source\tsource_name=knit_mic_ab file=/x\n8\tmodule-pipe-source\tsource_name=other\n9\tmodule-null-sink\tsink_name=knit_mic_ab\n";
        assert_eq!(stale(list), ["7"]);
    }

    #[tokio::test]
    async fn nobody_listening_keeps_only_a_moment() {
        let path = std::env::temp_dir().join(format!("knit-mic-test-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        assert!(std::process::Command::new("mkfifo").arg(&path).status().unwrap().success());
        let reader = pipe::OpenOptions::new().open_receiver(&path).unwrap();
        let to = open_pipe(&path).unwrap();
        let second = vec![1u8; 96_000];
        to.writable().await.unwrap();
        // Would hang here if a full pipe were waited for.
        pump(&second[..], &to).await;
        let mut kept = vec![0u8; 96_000];
        reader.readable().await.unwrap();
        let n = reader.try_read(&mut kept).unwrap();
        assert!(n > 0 && n <= PIPE && n.is_multiple_of(CHUNK), "{n}");
        std::fs::remove_file(&path).unwrap();
    }
}
