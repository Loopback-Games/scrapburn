//! Hold the desktop idle inhibitor only while a foreground race is playing.

use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct IdleInhibitor {
    next_check: Option<Instant>,
    fallback: bool,
    holder: Option<Child>,
    reset: Option<Child>,
}

impl IdleInhibitor {
    pub fn set_active(&mut self, active: bool) {
        if !active {
            if self.next_check.is_some() {
                self.release();
            }
            return;
        }

        let now = Instant::now();
        if self.next_check.is_some_and(|next| now < next) {
            return;
        }
        if self.next_check.is_none() {
            let gnome = std::env::var("XDG_CURRENT_DESKTOP")
                .unwrap_or_default()
                .split(':')
                .any(|d| d.eq_ignore_ascii_case("GNOME"));
            if gnome {
                self.holder = hold(
                    "gnome-session-inhibit",
                    &["--inhibit=idle", "--app-id=Scrapburn", "--reason=Racing"],
                );
            }
        }
        if self
            .holder
            .as_mut()
            .is_some_and(|p| matches!(p.try_wait(), Ok(Some(_))))
        {
            self.holder = None;
        }
        if self.holder.is_none() && !self.fallback {
            self.start_fallback();
        }
        // Desktop screen blanking and logind idle handling can be independent.
        if self.fallback
            && self
                .reset
                .as_mut()
                .is_none_or(|p| matches!(p.try_wait(), Ok(Some(_))))
        {
            self.reset = Command::new("xdg-screensaver")
                .arg("reset")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .ok();
        }
        self.next_check = Some(now + Duration::from_secs(15));
    }

    fn start_fallback(&mut self) {
        self.holder = hold(
            "systemd-inhibit",
            &[
                "--what=idle",
                "--who=Scrapburn",
                "--why=Racing",
                "--no-ask-password",
            ],
        );
        self.fallback = true;
    }

    fn release(&mut self) {
        self.next_check = None;
        self.fallback = false;
        if let Some(mut child) = self.holder.take() {
            drop(child.stdin.take());
            let _ = child.wait();
        }
        if let Some(mut child) = self.reset.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

// EOF also releases the inhibitor if the game terminates abruptly.
fn hold(helper: &str, args: &[&str]) -> Option<Child> {
    Command::new(helper)
        .args(args)
        .arg("cat")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .ok()
}

impl Drop for IdleInhibitor {
    fn drop(&mut self) {
        self.release();
    }
}
