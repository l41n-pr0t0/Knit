//! File transfers as the desktop shows them (ADR-079): Plasma's progress with its Cancel button,
//! or elsewhere one notification that is rewritten; then what arrived, with Open and Show in folder.
//! It reads the same event lines as every other client.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use zbus::zvariant::{OwnedObjectPath, Value};
use zbus::{Connection, MatchRule, MessageStream};

const NOTIFICATIONS: (&str, &str) = ("org.freedesktop.Notifications", "/org/freedesktop/Notifications");
const JOB_VIEW: &str = "org.kde.JobViewV3";
/// A transfer that is over sooner than this shows only its end.
const SOON: Duration = Duration::from_millis(900);

type Hints<'a> = HashMap<&'a str, Value<'a>>;
/// Device and `in` or `out`.
type Key = (String, String);

/// A `transfer` or `transfer-end` line.
#[derive(Debug, PartialEq)]
enum Line {
    Progress { done: u64, all: u64, percent: u32, bytes: u64, total: u64, speed: u64, file: String },
    End { how: String, files: u64, last: String },
}

fn parse(line: &str) -> Option<(Key, String, Line)> {
    let (head, quoted) = line.split_once(" \"")?;
    let quoted = format!("\"{quoted}");
    let mut strings = serde_json::Deserializer::from_str(&quoted).into_iter::<String>();
    let (file, device) = (strings.next()?.ok()?, strings.next()?.ok()?);
    let w: Vec<&str> = head.split(' ').collect();
    let n = |i: usize| w.get(i).and_then(|s| s.parse::<u64>().ok());
    let line = match *w.first()? {
        "transfer" => Line::Progress {
            done: n(3)?,
            all: n(4)?,
            percent: n(5)? as u32,
            bytes: n(6)?,
            total: n(7)?,
            speed: n(8)?,
            file,
        },
        "transfer-end" => Line::End { how: w.get(3)?.to_string(), files: n(4)?, last: file },
        _ => return None,
    };
    Some(((w[1].into(), w.get(2)?.to_string()), device, line))
}

fn size(bytes: u64) -> String {
    match bytes as f64 {
        b @ 1e9.. => format!("{:.1} GB", b / 1e9),
        b @ 1e6.. => format!("{:.1} MB", b / 1e6),
        b => format!("{:.0} kB", b / 1e3),
    }
}

fn files(n: u64, last: &str) -> String {
    let name = last.rsplit('/').next().unwrap_or(last);
    if n == 1 && !name.is_empty() { name.to_string() } else if n == 1 { "1 file".into() } else { format!("{n} files") }
}

#[derive(Clone)]
enum Act {
    Cancel(Key),
    File(String),
}

#[derive(Default)]
struct Shown {
    since: Option<Instant>,
    /// Plasma's job, once it is there.
    job: Option<OwnedObjectPath>,
    no_jobs: bool,
    notification: u32,
}

struct Desk<F> {
    conn: Connection,
    shown: HashMap<Key, Shown>,
    /// What the buttons of each notification are about.
    acts: HashMap<u32, Act>,
    cancel: F,
}

/// Follows the transfers until the session bus is gone. [cancel] gets the device and whether it goes out.
pub async fn run(cancel: impl Fn(String, bool)) -> zbus::Result<()> {
    let mut lines = crate::control::subscribe();
    let conn = Connection::session().await?;
    let rule = |interface: &'static str, member: &'static str| {
        Ok::<_, zbus::Error>(MatchRule::builder().msg_type(zbus::message::Type::Signal).interface(interface)?.member(member)?.build())
    };
    let mut clicks = MessageStream::for_match_rule(rule(NOTIFICATIONS.0, "ActionInvoked")?, &conn, None).await?;
    let mut stops = MessageStream::for_match_rule(rule(JOB_VIEW, "cancelRequested")?, &conn, None).await?;
    let mut desk = Desk { conn, shown: HashMap::new(), acts: HashMap::new(), cancel };
    loop {
        tokio::select! {
            line = lines.recv() => match line {
                Ok(line) if line.starts_with("transfer") => if let Some((key, device, line)) = parse(&line) {
                    desk.show(key, &device, line).await;
                },
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return Ok(()),
                _ => {}
            },
            Some(Ok(msg)) = clicks.next() => if let Ok((id, action)) = msg.body().deserialize::<(u32, String)>() {
                desk.clicked(id, &action).await;
            },
            Some(Ok(msg)) = stops.next() => {
                let path = msg.header().path().map(|p| p.to_string());
                let job = |s: &Shown| s.job.as_ref().map(|j| j.to_string());
                if let Some(key) = desk.shown.iter().find(|(_, s)| path.is_some() && job(s) == path).map(|(k, _)| k.clone()) {
                    (desk.cancel)(key.0, key.1 == "out");
                }
            },
            else => return Ok(()),
        }
    }
}

impl<F: Fn(String, bool)> Desk<F> {
    async fn clicked(&mut self, id: u32, action: &str) {
        match self.acts.get(&id).cloned() {
            Some(Act::Cancel((device, way))) if action == "cancel" => (self.cancel)(device, way == "out"),
            Some(Act::File(path)) if action == "folder" => {
                let uri = format!("file://{}", encode(&path));
                let args = (vec![uri], "");
                let _ = self.conn.call_method(Some("org.freedesktop.FileManager1"), "/org/freedesktop/FileManager1", Some("org.freedesktop.FileManager1"), "ShowItems", &args).await;
            }
            Some(Act::File(path)) => {
                let _ = crate::browser::launch(&path);
            }
            _ => {}
        }
    }

    async fn show(&mut self, key: Key, device: &str, line: Line) {
        let out = key.1 == "out";
        match line {
            Line::Progress { done, all, percent, bytes, total, speed, file } => {
                let s = self.shown.entry(key.clone()).or_default();
                if s.since.get_or_insert_with(Instant::now).elapsed() < SOON {
                    return;
                }
                let many = if all > 1 { format!("{} of {all} · ", (done + 1).min(all)) } else { String::new() };
                let pace = format!("{many}{}/s", size(speed));
                let title = if out { format!("Sending to {device}") } else { format!("Receiving from {device}") };
                if s.job.is_none() && !s.no_jobs {
                    let job = self.job().await;
                    let s = self.shown.entry(key.clone()).or_default();
                    (s.no_jobs, s.job) = (job.is_none(), job);
                }
                if let Some(job) = self.shown.get(&key).and_then(|s| s.job.clone()) {
                    let props: Hints = [
                        ("title", title.as_str().into()),
                        ("infoMessage", pace.as_str().into()),
                        ("percent", percent.into()),
                        ("speed", speed.into()),
                        ("processedBytes", bytes.into()),
                        ("totalBytes", total.into()),
                        ("processedFiles", done.into()),
                        ("totalFiles", all.into()),
                        ("descriptionLabel1", "File".into()),
                        ("descriptionValue1", file.as_str().into()),
                    ]
                    .into();
                    let _ = self.conn.call_method(Some("org.kde.JobViewServer"), &job, Some(JOB_VIEW), "update", &(props,)).await;
                    return;
                }
                let text = format!("{percent}% · {pace}");
                self.notify(&key, &title, &text, &["cancel", "Cancel"], Some(percent), Some(Act::Cancel(key.clone()))).await;
            }
            Line::End { how, files: n, last } => {
                let title = match (how.as_str(), out) {
                    ("done", true) => format!("Sent {} to {device}", files(n, &last)),
                    ("done", false) => format!("Received {} from {device}", files(n, &last)),
                    ("waiting", true) => format!("Waiting for {device}"),
                    ("waiting", false) => format!("{device} is gone"),
                    ("failed", true) => format!("Couldn't send to {device}"),
                    ("failed", false) => format!("Couldn't receive from {device}"),
                    _ => String::new(),
                };
                if let Some(job) = self.shown.get_mut(&key).and_then(|s| {
                    s.since = None;
                    s.job.take()
                }) {
                    let args = (0u32, "", Hints::new());
                    let _ = self.conn.call_method(Some("org.kde.JobViewServer"), &job, Some(JOB_VIEW), "terminate", &args).await;
                }
                let waits = if out { format!("{} will go on when it is back", files(n, &last)) } else { "It goes on when it is back".into() };
                match how.as_str() {
                    "done" if out => self.notify(&key, &title, "", &[], None, None).await,
                    "done" => {
                        let act = Some(Act::File(last));
                        let both = ["default", "Open", "open", "Open", "folder", "Show in folder"];
                        self.notify(&key, &title, "", if n == 1 { &both } else { &both[4..] }, None, act).await;
                    }
                    "waiting" => self.notify(&key, &title, &waits, if out { &["cancel", "Cancel"] } else { &[] }, None, Some(Act::Cancel(key.clone()))).await,
                    "failed" => self.notify(&key, &title, "", &[], None, None).await,
                    _ => self.close(&key).await,
                }
            }
        }
    }

    async fn job(&self) -> Option<OwnedObjectPath> {
        // The end is told by a notification of our own, so Plasma keeps none of the job.
        let hints: Hints = [("transient", true.into()), ("application-display-name", "Knit".into()), ("application-icon-name", "klink".into())].into();
        // 1: it can be canceled.
        let args = ("io.github.l41n_pr0t0.klink", 1i32, hints);
        let server = ("org.kde.JobViewServer", "/JobViewServer", "org.kde.JobViewServerV2");
        let answer = self.conn.call_method(Some(server.0), server.1, Some(server.2), "requestView", &args).await.ok()?;
        answer.body().deserialize().ok()
    }

    /// One notification per device and direction, each replacing the one before.
    async fn notify(&mut self, key: &Key, title: &str, text: &str, actions: &[&str], percent: Option<u32>, act: Option<Act>) {
        let s = self.shown.entry(key.clone()).or_default();
        let mut hints: Hints = [("desktop-entry", "io.github.l41n_pr0t0.klink".into())].into();
        if let Some(p) = percent {
            hints.insert("value", (p as i32).into());
            hints.insert("urgency", 0u8.into());
        }
        let args = ("Knit", s.notification, "klink", title, text, actions, hints, -1i32);
        let answer = self.conn.call_method(Some(NOTIFICATIONS.0), NOTIFICATIONS.1, Some(NOTIFICATIONS.0), "Notify", &args).await;
        let Some(id) = answer.ok().and_then(|m| m.body().deserialize::<u32>().ok()) else { return };
        // What arrived stays in the history with its buttons; the next transfer gets a notification of its own.
        s.notification = if matches!(act, Some(Act::File(_))) { 0 } else { id };
        match act {
            Some(act) => self.acts.insert(id, act),
            None => self.acts.remove(&id),
        };
    }

    async fn close(&mut self, key: &Key) {
        let Some(s) = self.shown.get_mut(key).filter(|s| s.notification != 0) else { return };
        let id = std::mem::take(&mut s.notification);
        self.acts.remove(&id);
        let _ = self.conn.call_method(Some(NOTIFICATIONS.0), NOTIFICATIONS.1, Some(NOTIFICATIONS.0), "CloseNotification", &(id,)).await;
    }
}

fn encode(path: &str) -> String {
    path.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_and_texts() {
        let (key, device, line) = parse(r#"transfer d1 out 1 20 45 10 200 3000000 "a \"b\".jpg" "Lain's S24""#).unwrap();
        assert_eq!((key.0.as_str(), key.1.as_str(), device.as_str()), ("d1", "out", "Lain's S24"));
        assert!(matches!(line, Line::Progress { done: 1, all: 20, percent: 45, speed: 3_000_000, ref file, .. } if file == "a \"b\".jpg"));
        let (_, _, line) = parse(r#"transfer-end d1 in done 1 "/x/y z.pdf" "S24""#).unwrap();
        assert_eq!(line, Line::End { how: "done".into(), files: 1, last: "/x/y z.pdf".into() });
        assert!(parse("transfer d1 out").is_none());
        assert_eq!((files(1, "/x/y z.pdf"), files(1, ""), files(3, "/x/a")), ("y z.pdf".into(), "1 file".into(), "3 files".into()));
        assert_eq!((size(3_000_000), size(1_500)), ("3.0 MB".into(), "2 kB".into()));
        assert_eq!(encode("/a b/é#.txt"), "/a%20b/%C3%A9%23.txt");
    }
}
