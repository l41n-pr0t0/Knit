//! Links between this computer's browser and the phone (ADR-077): one that arrives opens here, and the
//! browser extension (`desktop/browser-extension`) sends the page it is on through [host].

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const HOST: &str = "io.github.l41n_pr0t0.knit";
/// Follows from the `key` in the extension's manifest.
const CHROME_ID: &str = "okknjcjehcmpodehmifdnmchohljkmlj";
const FIREFOX_ID: &str = "knit@l41n-pr0t0.github.io";

/// Only web pages: a paired device must not reach `file:`, or an app through its own scheme.
pub fn is_web(url: &str) -> bool {
    let has = |p: &str| url.get(..p.len()).is_some_and(|s| s.eq_ignore_ascii_case(p)) && url.len() > p.len();
    (has("https://") || has("http://"))
        && url.len() <= 8192
        && !url.contains(|c: char| c.is_whitespace() || c.is_control() || c == '"')
}

/// Opens a link that arrived in the default browser.
pub fn open(url: &str) -> Result<(), String> {
    if !is_web(url) {
        return Err("not a web link".into());
    }
    launch(url)
}

/// Opens a link, or a file the user asked for, in its usual program.
pub(crate) fn launch(what: &str) -> Result<(), String> {
    let mut cmd = if cfg!(windows) {
        let mut c = Command::new("rundll32");
        c.arg("url.dll,FileProtocolHandler");
        c
    } else if std::env::var_os("INVOCATION_ID").is_some() {
        // Out of the service's own group: a browser started here would end when Knit restarts.
        let mut c = Command::new("systemd-run");
        c.args(["--user", "--scope", "--quiet", "--collect", "xdg-open"]);
        c
    } else {
        Command::new("xdg-open")
    };
    let mut child = cmd
        .arg(what)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot open it: {e}"))?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Whether a browser started this program to talk to the extension. Browsers pass no arguments of
/// ours: Chrome gives the extension's address, Firefox the manifest's path and the extension's id.
pub fn is_host(args: &[String]) -> bool {
    args.get(1).is_some_and(|a| a.starts_with("chrome-extension://")) || args.get(2).is_some_and(|a| a == FIREFOX_ID)
}

/// Answers one message of the extension: `{}` lists the paired devices, `{"device", "url"}` sends.
pub async fn host(control: &Path) {
    let mut stdin = tokio::io::stdin();
    let mut len = [0; 4];
    if stdin.read_exact(&mut len).await.is_err() {
        return;
    }
    let len = u32::from_ne_bytes(len) as usize;
    let mut body = vec![0; len.min(64 * 1024)];
    if len > body.len() || stdin.read_exact(&mut body).await.is_err() {
        return;
    }
    let answer = answer(control, &serde_json::from_slice(&body).unwrap_or_default()).await;
    let answer = answer.unwrap_or_else(|e| json!({ "error": e })).to_string();
    let mut out = (answer.len() as u32).to_ne_bytes().to_vec();
    out.extend(answer.as_bytes());
    let mut stdout = tokio::io::stdout();
    let _ = stdout.write_all(&out).await;
    let _ = stdout.flush().await;
}

async fn answer(control: &Path, asked: &Value) -> Result<Value, String> {
    let Some(url) = asked["url"].as_str() else {
        let lines = ask(control, "devices", |l| l == "end").await?;
        return Ok(json!({ "devices": lines.iter().filter_map(|l| device(l)).collect::<Vec<_>>() }));
    };
    let id = asked["device"].as_str().unwrap_or_default();
    if !is_web(url) || id.is_empty() || id.contains(char::is_whitespace) {
        return Err("Only web pages can be sent".into());
    }
    let (sent, queued) = (format!("sent url {id}"), format!("queued {id} "));
    let done = |l: &str| l == sent || l.starts_with(&queued) || l.starts_with("error ");
    let lines = ask(control, &format!("share-url {id} {url}"), done).await?;
    match lines.last() {
        Some(l) if *l == sent => Ok(json!({ "sent": true })),
        Some(l) if l.starts_with(&queued) => Ok(json!({ "queued": true })),
        _ => Err("Could not send it".into()),
    }
}

async fn ask(control: &Path, command: &str, last: impl Fn(&str) -> bool) -> Result<Vec<String>, String> {
    let ask = crate::control::ask(control, command, last);
    match tokio::time::timeout(Duration::from_secs(5), ask).await {
        Ok(Ok(lines)) => Ok(lines),
        _ => Err("Knit is not running".into()),
    }
}

/// A paired device from its `device <id> Paired reachable v8 name="…"` line.
fn device(line: &str) -> Option<Value> {
    let w: Vec<&str> = line.splitn(5, ' ').collect();
    let ["device", id, "Paired", reach, rest] = w[..] else { return None };
    let name = rest.split_once("name=")?.1;
    let name = serde_json::Deserializer::from_str(name).into_iter::<String>().next()?.ok()?;
    Some(json!({ "id": id, "name": name, "reachable": reach == "reachable" }))
}

/// Where each browser looks for the host's manifest, by its own folder, and whether it is a Firefox.
#[cfg(unix)]
fn places() -> Vec<(std::path::PathBuf, bool)> {
    let home = std::env::home_dir().unwrap_or_default();
    let config = home.join(".config");
    let chrome = ["google-chrome", "chromium", "BraveSoftware/Brave-Browser", "microsoft-edge", "vivaldi"];
    let mut all: Vec<_> = chrome.iter().map(|b| (config.join(b), "NativeMessagingHosts", false)).collect();
    // Firefox reads ~/.mozilla also where its profiles moved to ~/.config.
    if home.join(".mozilla").is_dir() || config.join("mozilla").is_dir() {
        all.push((home.join(".mozilla"), "native-messaging-hosts", true));
    }
    all.into_iter().filter(|(b, _, firefox)| *firefox || b.is_dir()).map(|(b, d, f)| (b.join(d), f)).collect()
}

fn manifest(program: &Path, firefox: bool) -> String {
    let mut m = json!({ "name": HOST, "description": "Knit", "path": program, "type": "stdio" });
    if firefox {
        m["allowed_extensions"] = json!([FIREFOX_ID]);
    } else {
        m["allowed_origins"] = json!([format!("chrome-extension://{CHROME_ID}/")]);
    }
    m.to_string()
}

/// `klink browser on|off`: lets the browsers' Knit extension reach this program, or no longer.
#[cfg(unix)]
pub fn set(on: bool) -> Result<String, String> {
    let program = std::env::current_exe().map_err(|e| e.to_string())?;
    let places = places();
    for (dir, firefox) in &places {
        let file = dir.join(format!("{HOST}.json"));
        if on {
            std::fs::create_dir_all(dir)
                .and_then(|()| std::fs::write(&file, manifest(&program, *firefox)))
                .map_err(|e| format!("{}: {e}", file.display()))?;
        } else {
            let _ = std::fs::remove_file(&file);
        }
    }
    Ok(format!("{} ({} browsers)", if on { "on" } else { "off" }, places.len()))
}

#[cfg(windows)]
pub fn set(on: bool) -> Result<String, String> {
    let program = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = crate::control::default_path().with_file_name("browser");
    for (browser, firefox) in [(r"Google\Chrome", false), (r"Microsoft\Edge", false), ("Mozilla", true)] {
        let key = format!(r"HKCU\Software\{browser}\NativeMessagingHosts\{HOST}");
        let mut reg = Command::new("reg");
        if on {
            let file = dir.join(if firefox { "firefox.json" } else { "chrome.json" });
            std::fs::create_dir_all(&dir)
                .and_then(|()| std::fs::write(&file, manifest(&program, firefox)))
                .map_err(|e| format!("{}: {e}", file.display()))?;
            reg.args(["add", &key, "/ve", "/t", "REG_SZ", "/f", "/d"]).arg(file);
        } else {
            reg.args(["delete", &key, "/f"]);
        }
        let done = reg.stdout(Stdio::null()).stderr(Stdio::null()).status().map_err(|e| format!("reg: {e}"))?;
        // Deleting a key that is not there fails too.
        if on && !done.success() {
            return Err(format!("cannot write {key}"));
        }
    }
    Ok(if on { "on" } else { "off" }.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_links_open() {
        for url in ["https://kde.org/?a=b&c=%20#d", "HTTP://x", "https://ü.de/a,b"] {
            assert!(is_web(url), "{url}");
        }
        for url in ["", "https://", "file:///etc/passwd", "javascript:alert(1)", "--help", "https://a b", "https://a\n", "https://a\"b", "€€€€€€€"] {
            assert!(!is_web(url), "{url}");
        }
    }

    #[test]
    fn devices_for_the_extension() {
        assert_eq!(
            device(r#"device ab Paired reachable v8 name="My \"S24\"" battery=80"#),
            Some(json!({ "id": "ab", "name": "My \"S24\"", "reachable": true }))
        );
        assert_eq!(device(r#"device ab NotPaired reachable v8 name="x""#), None);
        assert_eq!(device("end"), None);
    }

    #[test]
    fn started_by_a_browser() {
        let is = |a: &[&str]| is_host(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert!(is(&["klink", "chrome-extension://abc/"]));
        assert!(is(&["klink", "/x/io.github.l41n_pr0t0.knit.json", FIREFOX_ID]));
        assert!(!is(&["klink", "--control", "/run/x"]));
    }
}
