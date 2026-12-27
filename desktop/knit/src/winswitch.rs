//! Switches for what Windows asks an administrator for: unlocking from the phone (ADR-060) and the
//! extra screen for the second monitor (ADR-075). `klink.exe unlock` and `klink.exe display` do the work.

use std::os::windows::process::CommandExt;
use std::sync::{Arc, Mutex};

use eframe::egui::{self, Ui};

use crate::{Icon, row, switch};

#[derive(Clone, Default)]
struct State {
    on: bool,
    /// Asking Windows, or being asked for the first time.
    busy: bool,
    problem: Option<String>,
}

pub struct Switch {
    /// klink's word for it.
    word: &'static str,
    icon: Icon,
    name: &'static str,
    when_on: &'static str,
    when_off: &'static str,
    state: Arc<Mutex<State>>,
}

fn klink(word: &str, to: &str) -> std::io::Result<std::process::Output> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let exe = std::env::current_exe()?.with_file_name("klink.exe");
    std::process::Command::new(exe).args([word, to]).creation_flags(CREATE_NO_WINDOW).output()
}

impl Switch {
    pub fn unlock(ctx: &egui::Context) -> Switch {
        Switch {
            word: "unlock",
            icon: Icon::Lock,
            name: "Unlock from phone",
            when_on: "On. A paired phone that sends your Windows password opens the lock screen. It is not kept here.",
            when_off: "Off. Experimental. Adds a sign-in option to the lock screen; Windows asks for permission.",
            state: Arc::default(),
        }
        .look(ctx)
    }

    pub fn display(ctx: &egui::Context) -> Switch {
        Switch {
            word: "display",
            icon: Icon::Present,
            name: "Second monitor",
            when_on: "On. A phone can be an extra screen of this computer.",
            when_off: "Off. Experimental. Adds a display driver, by the Virtual Display Driver project; Windows asks for permission.",
            state: Arc::default(),
        }
        .look(ctx)
    }

    fn look(self, ctx: &egui::Context) -> Switch {
        self.run(ctx, None);
        self
    }

    /// Turns it on or off (`None`: only looks), off the window's thread: Windows' question waits for
    /// its answer.
    fn run(&self, ctx: &egui::Context, to: Option<bool>) {
        self.state.lock().unwrap().busy = true;
        let (state, ctx) = (self.state.clone(), ctx.clone());
        let word = self.word;
        std::thread::spawn(move || {
            let problem = to.and_then(|on| match klink(word, if on { "on" } else { "off" }) {
                Ok(o) if o.status.success() => None,
                Ok(o) => Some(String::from_utf8_lossy(&o.stderr).trim().to_string()),
                Err(e) => Some(e.to_string()),
            });
            let on = klink(word, "status").is_ok_and(|o| o.stdout.starts_with(b"on"));
            *state.lock().unwrap() = State { on, busy: false, problem };
            ctx.request_repaint();
        });
    }

    pub fn show(&self, ui: &mut Ui) {
        let State { on, busy, problem } = self.state.lock().unwrap().clone();
        let text = match &problem {
            Some(p) => p.as_str(),
            None if on => self.when_on,
            None => self.when_off,
        };
        row(ui, self.icon, self.name, text, |ui| {
            if switch(ui, self.name, on, !busy) {
                self.run(ui.ctx(), Some(!on));
            }
        });
    }
}
