//! The phone's side of Knit's own packets (ADR-044, phase 5), loaded only in the Android
//! build: the computer's USB state and the USB actions it offers (mirror.rs), and this
//! computer's sound played on the phone (sound.rs). The sound arrives as one endless payload
//! of raw PCM (48 kHz, stereo, s16le), written into a named pipe the app plays (`sound-pipe`).

use std::path::PathBuf;

use klink_protocol::NetworkPacket;

use crate::mirror::{USB_REQUEST, USB_STATE};
use crate::monitor::{MONITOR, MONITOR_REQUEST};
use crate::more::{Out, Plugin, Target, json, word};
use crate::present::PACKET_TYPE_DIGITIZER_BOARD_STATE as BOARD;
use crate::slides::{REQUEST as SLIDES_REQUEST, SLIDES};
use crate::sound::{SOUND, SOUND_REQUEST};

/// mic.rs, which only Linux has.
const MIC: &str = "kdeconnect.klink.mic";
/// locate.rs, the computer's side.
const LOCATION_REQUEST: &str = "kdeconnect.klink.location.request";
const LOCATION: &str = "kdeconnect.klink.location";

pub fn plugins() -> Vec<Box<dyn Plugin>> {
    vec![Box::new(PhoneSide::default())]
}

#[derive(Default)]
pub struct PhoneSide {
    /// The named pipe the app reads the computer's sound from.
    pipe: Option<PathBuf>,
    /// Where the picture of the computer's extra screen goes.
    monitor_pipe: Option<PathBuf>,
    views: u8,
}

/// Where the board was moved to: scale, then x and y in the pad's units.
fn camera(np: &NetworkPacket) -> String {
    let f = |k: &str, or: f64| np.get_double(k, or) as f32;
    format!("{} {} {}", f("s", 1.0), f("x", 0.0), f("y", 0.0))
}

fn request(kind: &str, action: &str) -> NetworkPacket {
    let mut np = NetworkPacket::new(kind);
    if !action.is_empty() {
        np.set_string("action", action);
    }
    np
}

fn error_part(np: &NetworkPacket) -> String {
    let e = np.get_string("error", "");
    if e.is_empty() { String::new() } else { format!(" error={}", json(&e)) }
}

impl Plugin for PhoneSide {
    fn incoming(&self) -> &'static [&'static str] {
        &[USB_STATE, SOUND, BOARD, MONITOR, SLIDES, LOCATION_REQUEST]
    }
    fn outgoing(&self) -> &'static [&'static str] {
        &[USB_REQUEST, SOUND_REQUEST, MONITOR_REQUEST, SLIDES_REQUEST, MIC, LOCATION]
    }
    fn loaded(&mut self, _device: &str) -> Vec<NetworkPacket> {
        // No action: each asks for the current state.
        vec![request(USB_REQUEST, ""), request(SOUND_REQUEST, "")]
    }
    fn packet(&mut self, device: &str, np: &NetworkPacket) -> Out {
        let b = |k: &str| np.get_boolean(k, false);
        if np.r#type == LOCATION_REQUEST {
            return Out::event(format!("locate {device}"));
        }
        if np.r#type == SLIDES {
            // A picture is announced once saved (payload_to).
            if np.has("picture") {
                return Out::default();
            }
            let n = ["slide", "count", "next"].map(|k| np.get_int(k, 0));
            let (title, notes) = (json(&np.get_string("title", "")), json(&np.get_string("notes", "")));
            let kind = if b("pages") { "pages" } else { "show" };
            return Out::event(format!("slides {device} {} {} {} {kind} [{title},{notes}]", n[0], n[1], n[2]));
        }
        if np.r#type == BOARD {
            // The drawing board's answers; a screenshot is announced once saved (payload_to).
            return match np.get_string("action", "").as_str() {
                "page" => {
                    // An older computer does not say what is under the ink, or knows only a grid.
                    let background = match np.get_string("background", "").as_str() {
                        b @ ("none" | "white" | "black" | "screen") => format!(" {b}"),
                        _ => String::new(),
                    };
                    let paper = match np.get_string("paper", "").as_str() {
                        p @ ("grid" | "lines" | "dots") => format!(" {p}"),
                        _ if b("grid") => " grid".into(),
                        _ => String::new(),
                    };
                    let (page, pages) = (np.get_int("page", 1), np.get_int("pages", 1));
                    let mut out = Out::event(format!("draw-page {device} {page} {pages}{background}{paper}"));
                    if np.has("s") {
                        let name = json(&np.get_string("name", ""));
                        let pad = ["pad", "padX", "padY"].map(|k| np.get_double(k, 1.0) as f32);
                        let [s, x, y] = pad;
                        out.events.push(format!("draw-board {device} {} {s} {x} {y} {name}", camera(np)));
                    }
                    out
                }
                "selected" => Out::event(format!("draw-selected {device} {}", np.get_int("count", 0))),
                "drawings" => Out::event(format!(
                    "draw-drawings {device} {}",
                    np.get_string("drawings", "[]").replace(['\n', '\r'], " ")
                )),
                "picked" => Out::event(format!("draw-picked {device} {}", np.get_string("color", ""))),
                "saved" => Out::event(format!("draw-saved {device} {}", json(&np.get_string("path", "")))),
                "failed" => Out::event(format!("draw-failed {device} {}", json(&np.get_string("error", "")))),
                _ => Out::default(),
            };
        }
        if np.r#type == MONITOR {
            return Out::event(format!(
                "monitor {device} showing={} width={} height={}{}",
                b("showing"),
                np.get_int("width", 0),
                np.get_int("height", 0),
                error_part(np)
            ));
        }
        if np.r#type == USB_STATE {
            return Out::event(format!(
                "usb-state {device} usb={} mirroring={} wifi={}{}{}",
                b("usb"),
                b("mirroring"),
                b("wifi"),
                // The computer asks the phone to turn Wireless debugging back on.
                if b("enableAdbWifi") { " adb-wifi=true" } else { "" },
                error_part(np)
            ));
        }
        Out::event(format!(
            "sound {device} playing={} rate={} channels={}{}",
            b("playing"),
            np.get_long("rate", 48000),
            np.get_long("channels", 2),
            error_part(np)
        ))
    }
    fn payload_to(&mut self, device: &str, np: &NetworkPacket) -> Option<(PathBuf, String)> {
        if np.r#type == MONITOR {
            return np
                .get_boolean("showing", false)
                .then(|| self.monitor_pipe.clone())
                .flatten()
                .map(|p| (p, format!("monitor-ended {device}")));
        }
        if np.r#type == SLIDES {
            self.views = (self.views + 1) % 8;
            let path = self.pipe.as_ref()?.with_file_name(format!("slide-{}.png", self.views));
            let at = json(&path.display().to_string());
            return Some((path, format!("slide-picture {device} {} {at}", np.get_int("picture", 0))));
        }
        if np.r#type == BOARD {
            // Next to the sound pipe, in the app's cache.
            if np.get_string("action", "") == "view" {
                // One of a few, as the app may still be reading the last one.
                self.views = (self.views + 1) % 8;
                let path = self.pipe.as_ref()?.with_file_name(format!("board-view-{}.png", self.views));
                let at = json(&path.display().to_string());
                let strokes = np.get_int("strokes", 0);
                let made = np.get_double("made", 0.0) as u64;
                return Some((path, format!("draw-view {device} {made} {strokes} {} {at}", camera(np))));
            }
            let path = self.pipe.as_ref()?.with_file_name("board-screen.jpg");
            return Some((
                path.clone(),
                format!("draw-screen {device} {}", json(&path.display().to_string())),
            ));
        }
        (np.r#type == SOUND && np.get_boolean("playing", false))
            .then(|| self.pipe.clone())
            .flatten()
            .map(|p| (p, format!("sound-ended {device}")))
    }
    fn command(&mut self, w: &str, rest: &str) -> Option<Result<(Target, Out), String>> {
        let (device, action) = word(rest);
        let action = action.trim();
        let send = |kind: &str, allowed: &[&str], usage: &str| -> Result<(Target, Out), String> {
            if device.is_empty() || !allowed.contains(&action) {
                return Err(usage.into());
            }
            let action = if action == "state" { "" } else { action };
            Ok((Target::Device(device.into()), Out::send(request(kind, action))))
        };
        match w {
            "slides" => {
                let (action, slide) = word(action);
                let slide = slide.trim().parse::<i32>();
                if device.is_empty()
                    || !(matches!(action, "watch" | "unwatch")
                        || matches!(action, "go" | "picture") && slide.is_ok())
                {
                    return Some(Err("usage: slides <device> watch|unwatch|go <n>|picture <n>".into()));
                }
                let mut np = request(SLIDES_REQUEST, action);
                if let Ok(n) = slide {
                    np.set_int("slide", n);
                }
                Some(Ok((Target::Device(device.into()), Out::send(np))))
            }
            "usb-action" => Some(send(
                USB_REQUEST,
                &["mirror", "camera", "audio", "wifi", "stop", "state"],
                "usage: usb-action <device> mirror|camera|audio|wifi|stop|state",
            )),
            "sound-here" if action.starts_with("both") => {
                // Both: the computer keeps playing too, `ms` behind to match this phone.
                let ms = action.trim_start_matches("both").trim().parse::<i64>().unwrap_or(250);
                let mut np = request(SOUND_REQUEST, "phone");
                np.set_boolean("both", true);
                np.set_long("delay", ms);
                Some(Ok((Target::Device(device.into()), Out::send(np))))
            }
            "sound-here" => Some(send(
                SOUND_REQUEST,
                &["phone", "stop", "state"],
                "usage: sound-here <device> phone|both [ms]|stop|state",
            )),
            // This phone's own sound to the computer: the app writes PCM into the pipe.
            "sound-send" => {
                let (pipe, format) = word(action);
                let mut f = format.split_whitespace().filter_map(|v| v.parse::<i64>().ok());
                if device.is_empty() || pipe.is_empty() {
                    return Some(Err("usage: sound-send <device> <named pipe> [rate] [channels]".into()));
                }
                let mut np = NetworkPacket::new(SOUND);
                np.set_boolean("playing", true);
                np.set_long("rate", f.next().unwrap_or(48000));
                np.set_long("channels", f.next().unwrap_or(2));
                Some(Ok((
                    Target::Device(device.into()),
                    Out { files: vec![(np, PathBuf::from(pipe))], ..Out::default() },
                )))
            }
            // The answer to `locate`: {"lat":…,"lon":…,"accuracy":…,"at":…} or {"error":"off"}.
            "location" => {
                let Ok(body) = serde_json::from_str(action) else {
                    return Some(Err("usage: location <device> <json>".into()));
                };
                let np = crate::photos::packet_of(LOCATION, &body);
                Some(Ok((Target::Device(device.into()), Out::send(np))))
            }
            // This phone's microphone, an input device there: 48 kHz, mono.
            "mic-send" => {
                if device.is_empty() || action.is_empty() {
                    return Some(Err("usage: mic-send <device> <named pipe>".into()));
                }
                let files = vec![(NetworkPacket::new(MIC), PathBuf::from(action))];
                Some(Ok((Target::Device(device.into()), Out { files, ..Out::default() })))
            }
            // `monitor <device> start <named pipe>`: the computer's extra screen, as H.264.
            "monitor" => {
                let (what, pipe) = word(action);
                match what {
                    "start" if !pipe.is_empty() => self.monitor_pipe = Some(PathBuf::from(pipe)),
                    "stop" => {}
                    _ => return Some(Err("usage: monitor <device> start <named pipe>|stop".into())),
                }
                Some(Ok((Target::Device(device.into()), Out::send(request(MONITOR_REQUEST, what)))))
            }
            // x and y from 0 to 1 across the screen; for scroll, how far the fingers moved.
            "monitor-touch" => {
                let f: Vec<&str> = action.split_whitespace().collect();
                let n = |i: usize| f.get(i).and_then(|v| v.parse::<f64>().ok());
                let (Some(what @ ("down" | "move" | "up" | "scroll")), Some(x), Some(y)) =
                    (f.first().copied(), n(1), n(2))
                else {
                    return Some(Err("usage: monitor-touch <device> down|move|up|scroll <x> <y>".into()));
                };
                let mut np = request(MONITOR_REQUEST, what);
                np.set_double("x", x);
                np.set_double("y", y);
                Some(Ok((Target::Device(device.into()), Out::send(np))))
            }
            "sound-pipe" => {
                let path = rest.trim();
                if path.is_empty() {
                    return Some(Err("usage: sound-pipe <named pipe>".into()));
                }
                self.pipe = Some(PathBuf::from(path));
                Some(Ok((Target::Local, Out::default())))
            }
            _ => None,
        }
    }
    fn usage(&self) -> &'static [&'static str] {
        &[
            "usb-action <device> mirror|camera|audio|wifi|stop|state   (asks the computer)",
            "sound-here <device> phone|both [ms]|stop|state   (the computer's sound on this phone; both: there too)",
            "sound-send <device> <named pipe> [rate] [channels]   (this phone's sound on the computer)",
            "location <device> <json>   (the answer to where this phone is)",
            "mic-send <device> <named pipe>   (this phone's microphone as an input there)",
            "monitor <device> start <named pipe>|stop   (this phone as an extra screen of the computer)",
            "monitor-touch <device> down|move|up|scroll <x> <y>",
            "slides <device> watch|unwatch|go <n>|picture <n>   (the slide show on the computer)",
            "sound-pipe <named pipe>   (where that sound is written)",
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn board_page_says_what_is_under_the_ink() {
        let mut np = NetworkPacket::new(BOARD);
        np.set_string("action", "page");
        np.set_int("page", 1);
        np.set_int("pages", 2);
        let line = |np: &NetworkPacket| PhoneSide::default().packet("dev", np).events;
        assert_eq!(line(&np), ["draw-page dev 1 2"], "an older computer");
        np.set_string("background", "black");
        np.set_boolean("grid", true);
        assert_eq!(line(&np), ["draw-page dev 1 2 black grid"]);
        np.set_string("paper", "dots");
        np.set_boolean("grid", false);
        np.set_double("s", 1.5);
        np.set_string("name", "Map 1");
        assert_eq!(line(&np), ["draw-page dev 1 2 black dots", "draw-board dev 1.5 0 0 1 1 1 \"Map 1\""]);
    }

    #[test]
    fn usb_and_sound() {
        let mut p = PhoneSide::default();
        let mut np = NetworkPacket::new(USB_STATE);
        np.set_boolean("usb", true);
        np.set_boolean("wifi", false);
        assert_eq!(p.packet("dev", &np).events, ["usb-state dev usb=true mirroring=false wifi=false"]);
        let (t, out) = p.command("usb-action", "dev wifi").unwrap().unwrap();
        assert_eq!(t, Target::Device("dev".into()));
        assert_eq!(out.send[0].get_string("action", ""), "wifi");
        assert!(!p.command("usb-action", "dev state").unwrap().unwrap().1.send[0].has("action"));
        assert!(p.command("usb-action", "dev dance").unwrap().is_err());

        p.command("monitor", "dev start /x/m").unwrap().unwrap();
        let mut m = NetworkPacket::new(MONITOR);
        assert!(p.payload_to("dev", &m).is_none());
        m.set_boolean("showing", true);
        assert_eq!(p.payload_to("dev", &m).unwrap().0, PathBuf::from("/x/m"));
        let t = p.command("monitor-touch", "dev scroll 0.10000 -0.20000").unwrap().unwrap().1;
        assert_eq!(
            (t.send[0].get_string("action", ""), t.send[0].get_double("y", 0.0)),
            ("scroll".into(), -0.2)
        );
        assert!(p.command("monitor-touch", "dev jump 0 0").unwrap().is_err());

        let mut s = NetworkPacket::new(SOUND);
        s.set_boolean("playing", true);
        assert!(p.payload_to("dev", &s).is_none(), "no pipe yet: payload dropped");
        p.command("sound-pipe", "/x/sound").unwrap().unwrap();
        assert_eq!(p.payload_to("dev", &s), Some((PathBuf::from("/x/sound"), "sound-ended dev".into())));
        assert_eq!(p.packet("dev", &s).events, ["sound dev playing=true rate=48000 channels=2"]);
    }
}
