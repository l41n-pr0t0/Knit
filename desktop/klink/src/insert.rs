//! "Take a photo" (ADR-078): the computer asks, the phone opens its camera, and the photo comes back
//! as a shared file and on the clipboard (`share` and `clip-send`, both the phone's).

use klink_protocol::NetworkPacket;

use crate::more::{Out, Plugin, Target};

pub const PACKET_TYPE_INSERT: &str = "kdeconnect.klink.insert";

pub fn plugins() -> Vec<Box<dyn Plugin>> {
    vec![Box::new(Insert)]
}

struct Insert;

impl Plugin for Insert {
    fn incoming(&self) -> &'static [&'static str] {
        &[PACKET_TYPE_INSERT]
    }
    fn outgoing(&self) -> &'static [&'static str] {
        &[PACKET_TYPE_INSERT]
    }
    fn packet(&mut self, device: &str, _np: &NetworkPacket) -> Out {
        Out::event(format!("insert-requested {device}"))
    }
    fn command(&mut self, word: &str, rest: &str) -> Option<Result<(Target, Out), String>> {
        (word == "insert").then(|| match rest.trim() {
            "" => Err("usage: insert <device>".into()),
            device => Ok((Target::Device(device.into()), Out::send(NetworkPacket::new(PACKET_TYPE_INSERT)))),
        })
    }
    fn usage(&self) -> &'static [&'static str] {
        &["insert <device>   (take a photo with the phone: to Downloads and the clipboard here)"]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_the_phone() {
        let (to, out) = Insert.command("insert", "dev").unwrap().unwrap();
        assert_eq!(to, Target::Device("dev".into()));
        assert_eq!(Insert.packet("pc", &out.send[0]).events, ["insert-requested pc"]);
        assert!(Insert.command("insert", " ").unwrap().is_err());
        assert!(Insert.command("other", "dev").is_none());
    }
}
