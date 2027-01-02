//! Where a paired phone is (ADR-083). `locate <phone>` first asks for this computer's password or
//! fingerprint, then the phone, which answers only if its user allowed this computer. The answer
//! goes from the phone to this computer over the paired link, and nowhere else. The last one is
//! kept for when the phone cannot be reached.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use klink_protocol::NetworkPacket;
use serde_json::{Value, json};

use crate::more::{Local, LocalMsg, Out, PairedDevice, Plugin, Target, json as quoted};

/// Asks the phone where it is.
pub const REQUEST: &str = "kdeconnect.klink.location.request";
/// Its answer: `place` with `lat`, `lon`, `accuracy` in metres and `at` in ms, or `error`: off,
/// permission, none.
pub const LOCATION: &str = "kdeconnect.klink.location";

/// A little longer than the phone itself looks.
const WAIT: Duration = Duration::from_secs(40);

pub fn plugins() -> Vec<Box<dyn Plugin>> {
    vec![Box::new(Locate::default())]
}

#[derive(Default)]
struct Locate {
    paired: Vec<PairedDevice>,
    local: Option<Local>,
    /// The phones asked, each with the number of the question: any other answer is ignored.
    asked: HashMap<String, u64>,
    count: u64,
}

enum Msg {
    Allowed(String, Result<(), String>),
    Late(String, u64),
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Place {
    lat: f64,
    lon: f64,
    accuracy: f64,
    at: i64,
}

impl Place {
    fn from(v: &Value) -> Option<Place> {
        let f = |k: &str| v[k].as_f64().filter(|x| x.is_finite());
        let p = Place { lat: f("lat")?, lon: f("lon")?, accuracy: f("accuracy")?.max(0.0), at: v["at"].as_i64()? };
        (p.lat.abs() <= 90.0 && p.lon.abs() <= 180.0).then_some(p)
    }
    fn json(&self) -> Value {
        json!({ "lat": self.lat, "lon": self.lon, "accuracy": self.accuracy, "at": self.at })
    }
    /// `location <device> now|last {…}`
    fn line(&self, device: &str, when: &str) -> String {
        format!("location {device} {when} {}", self.json())
    }
}

fn file(device: &str) -> Option<PathBuf> {
    let id: String = device.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
    Some(crate::board::dir()?.parent()?.join(format!("location-{id}.json")))
}

fn last(device: &str) -> Option<Place> {
    Place::from(&serde_json::from_slice(&std::fs::read(file(device)?).ok()?).ok()?)
}

fn keep(device: &str, place: &Place) -> Option<()> {
    let path = file(device)?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    std::io::Write::write_all(&mut options.open(path).ok()?, place.json().to_string().as_bytes()).ok()
}

/// The desktop's own question for the password or fingerprint (polkit). `true` does nothing.
// shortcut: the question names /usr/bin/true, as a text of our own needs a file installed by root;
// add one when Knit comes in distribution packages.
#[cfg(target_os = "linux")]
async fn allowed() -> Result<(), String> {
    let status = tokio::process::Command::new("pkexec")
        .args(["--disable-internal-agent", "/usr/bin/true"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .await
        .map_err(|e| format!("pkexec: {e}"))?;
    match status.code() {
        Some(0) => Ok(()),
        Some(126) => Err("Cancelled".into()),
        _ => Err("This computer could not check that it is you".into()),
    }
}

#[cfg(not(target_os = "linux"))]
async fn allowed() -> Result<(), String> {
    Err("Not on this computer yet".into())
}

fn why(error: &str) -> &'static str {
    match error {
        "off" => "On the phone, turn on Share location for this computer: Settings, Plugins, Find my phone",
        "permission" => "The phone did not let Knit see its location",
        _ => "The phone could not find out where it is",
    }
}

fn failed(device: &str, reason: &str) -> Out {
    Out::event(format!("location-failed {device} {}", quoted(reason)))
}

impl Plugin for Locate {
    fn incoming(&self) -> &'static [&'static str] {
        &[LOCATION]
    }
    fn outgoing(&self) -> &'static [&'static str] {
        &[REQUEST]
    }
    fn start(&mut self, local: Local) {
        self.local = Some(local);
    }
    fn devices(&mut self, paired: &[PairedDevice]) {
        self.paired = paired.to_vec();
    }
    fn local(&mut self, msg: LocalMsg) -> Out {
        let Ok(msg) = msg.downcast::<Msg>() else { return Out::default() };
        match *msg {
            Msg::Allowed(device, Err(e)) => failed(&device, &e),
            Msg::Allowed(device, Ok(())) => {
                self.count += 1;
                self.asked.insert(device.clone(), self.count);
                if let Some(local) = self.local.clone() {
                    let late = Msg::Late(device.clone(), self.count);
                    tokio::spawn(async move {
                        tokio::time::sleep(WAIT).await;
                        local.send(late);
                    });
                }
                Out {
                    events: last(&device).map(|p| p.line(&device, "last")).into_iter().collect(),
                    to: vec![(device, NetworkPacket::new(REQUEST))],
                    ..Out::default()
                }
            }
            Msg::Late(device, n) if self.asked.get(&device) == Some(&n) => {
                self.asked.remove(&device);
                failed(&device, "The phone did not answer")
            }
            Msg::Late(..) => Out::default(),
        }
    }
    fn packet(&mut self, device: &str, np: &NetworkPacket) -> Out {
        if self.asked.remove(device).is_none() {
            return Out::default();
        }
        match np.get_json_object("place").and_then(|p| Place::from(&Value::Object(p.clone()))) {
            Some(place) => {
                keep(device, &place);
                Out::event(place.line(device, "now"))
            }
            None => failed(device, why(&np.get_string("error", ""))),
        }
    }
    fn unloaded(&mut self, device: &str) {
        self.asked.remove(device);
    }
    fn command(&mut self, w: &str, rest: &str) -> Option<Result<(Target, Out), String>> {
        if w != "locate" {
            return None;
        }
        Some(crate::sound::resolve(&self.paired, rest).map(|device| {
            if let Some(local) = self.local.clone() {
                tokio::spawn(async move { local.send(Msg::Allowed(device, allowed().await)) });
            }
            (Target::Local, Out::default())
        }))
    }
    fn usage(&self) -> &'static [&'static str] {
        &["locate <device>   (where the phone is, after your password or fingerprint)"]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(body: Value) -> NetworkPacket {
        crate::photos::packet_of(LOCATION, &json!({ "place": body }))
    }

    #[tokio::test]
    async fn only_an_asked_phone_is_believed_and_only_once() {
        let mut l = Locate::default();
        let here = answer(json!({ "lat": 1.5, "lon": -2.0, "accuracy": 12.0, "at": 5 }));
        assert!(l.packet("dev", &here).events.is_empty(), "nobody asked");

        let out = l.local(Box::new(Msg::Allowed("dev".into(), Err("Cancelled".into()))));
        assert!(out.to.is_empty(), "not allowed: the phone is not asked");

        assert_eq!(l.local(Box::new(Msg::Allowed("dev".into(), Ok(())))).to.len(), 1);
        let events = l.packet("dev", &here).events;
        assert!(events[0].starts_with("location dev now {"), "{events:?}");
        assert!(l.packet("dev", &here).events.is_empty());
        assert!(l.local(Box::new(Msg::Late("dev".into(), 1))).events.is_empty(), "answered in time");
    }

    #[test]
    fn a_place_off_the_earth_is_none() {
        assert!(Place::from(&json!({ "lat": 91.0, "lon": 0.0, "accuracy": 1.0, "at": 1 })).is_none());
        assert!(Place::from(&json!({ "error": "off" })).is_none());
    }
}
