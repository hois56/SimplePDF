//! Background release checks and installer handoff after a confirmed viewer exit.
use anyhow::{ensure, Context as _, Result};
use eframe::egui::{self, Align2, Area, Frame, Id, Order, ViewportCommand};
use std::{
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
    time::{Duration, Instant},
};

pub(crate) struct Updater {
    next_check: Instant,
    result: Option<Receiver<Result<Option<Update>>>>,
    ready: Option<Update>,
    skipped: bool,
}

struct Update {
    folder: tempfile::TempDir,
    version: String,
    digest: String,
}

impl Updater {
    pub(crate) fn new() -> Self {
        Self {
            next_check: Instant::now() + Duration::from_secs(3),
            result: None,
            ready: None,
            skipped: false,
        }
    }

    pub(crate) fn update(&mut self, ctx: &egui::Context, can_close: bool) {
        if self.skipped {
            return;
        }
        if let Some(result) = &self.result {
            match result.try_recv() {
                Ok(result) => {
                    self.result = None;
                    match result {
                        Ok(update) => self.ready = update,
                        Err(error) => log_error(&error),
                    }
                }
                Err(TryRecvError::Disconnected) => self.result = None,
                Err(TryRecvError::Empty) => return,
            }
        }
        if let Some(update) = &self.ready {
            let mut skip = false;
            Area::new(Id::new("simplepdf_update_notice"))
                .anchor(Align2::RIGHT_BOTTOM, [-16., -16.])
                .order(Order::Foreground)
                .show(ctx, |ui| {
                    Frame::popup(ui.style()).show(ui, |ui| {
                        ui.strong(format!("SimplePDF {} 업데이트", update.version));
                        ui.label("열려 있는 SimplePDF 창을 모두 닫으면 자동으로 설치합니다.");
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(can_close, egui::Button::new("닫고 지금 설치"))
                                .clicked()
                            {
                                ctx.send_viewport_cmd(ViewportCommand::Close);
                            }
                            skip = ui.button("이번 실행 건너뛰기").clicked();
                        });
                    });
                });
            if skip {
                self.ready = None;
                self.skipped = true;
            }
            return;
        }
        let delay = self.next_check.saturating_duration_since(Instant::now());
        if !delay.is_zero() {
            ctx.request_repaint_after(delay);
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let _ = tx.send(check());
            ctx.request_repaint();
        });
        self.result = Some(rx);
        self.next_check = Instant::now() + Duration::from_secs(6 * 60 * 60);
    }

    pub(crate) fn install_after_exit(&mut self) {
        let Some(update) = self.ready.take() else {
            return;
        };
        let result = command("install", &update.folder).and_then(|mut command| {
            command
                .env("SIMPLEPDF_UPDATE_PID", std::process::id().to_string())
                .env("SIMPLEPDF_UPDATE_VERSION", &update.version)
                .env("SIMPLEPDF_UPDATE_SHA256", &update.digest)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?;
            Ok(())
        });
        match result {
            Ok(()) => {
                let _ = update.folder.keep();
            }
            Err(error) => log_error(&error),
        }
    }
}

fn check() -> Result<Option<Update>> {
    let folder = tempfile::Builder::new()
        .prefix("simplepdf-update-")
        .tempdir()?;
    let output = command("check", &folder)?.output()?;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    if output.stdout.is_empty() {
        return Ok(None);
    }
    let response: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    let version = response["version"]
        .as_str()
        .context("installer version")?
        .to_owned();
    let digest = response["sha256"]
        .as_str()
        .context("installer digest")?
        .to_owned();
    Ok(Some(Update {
        folder,
        version,
        digest,
    }))
}

fn command(mode: &str, folder: &tempfile::TempDir) -> Result<Command> {
    let system = PathBuf::from(std::env::var_os("SystemRoot").context("Windows")?);
    let mut command = Command::new(system.join("System32/WindowsPowerShell/v1.0/powershell.exe"));
    command
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            include_str!("updater.ps1"),
        ])
        .env("SIMPLEPDF_UPDATE_MODE", mode)
        .env("SIMPLEPDF_UPDATE_APP", std::env::current_exe()?)
        .env("SIMPLEPDF_UPDATE_DIR", folder.path())
        .stdin(Stdio::null())
        .creation_flags(0x08000000); // CREATE_NO_WINDOW
    Ok(command)
}

fn log_error(error: &anyhow::Error) {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let dir = PathBuf::from(local).join("SimplePDF");
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(dir.join("update-error.log"), format!("{error:#}\n"));
    }
}
