//! Background release checks and installer handoff after a confirmed viewer exit.
use anyhow::{ensure, Context as _, Result};
use eframe::egui::{self, Id, Modal, ViewportCommand};
use std::{
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
    time::{Duration, Instant},
};

pub(crate) struct Updater {
    next_check: Option<Instant>,
    result: Option<Receiver<Result<Option<Update>>>>,
    ready: Option<Update>,
    skipped: bool,
    completed: Option<String>,
}

struct Update {
    folder: tempfile::TempDir,
    version: String,
    digest: String,
    notes: String,
}

impl Updater {
    pub(crate) fn new(completed: bool) -> Self {
        Self {
            next_check: Some(Instant::now() + Duration::from_secs(3)),
            result: None,
            ready: None,
            skipped: false,
            completed: completed.then(take_saved_notes),
        }
    }

    pub(crate) fn update(&mut self, ctx: &egui::Context, can_close: bool) {
        if let Some(notes) = self.completed.as_deref() {
            let notice = Modal::new(Id::new("simplepdf_update_completed")).show(ctx, |ui| {
                ui.set_width(380.);
                ui.heading(format!(
                    "SimplePDF {} 업데이트 완료",
                    env!("CARGO_PKG_VERSION")
                ));
                ui.add_space(6.);
                ui.label("새 버전으로 업데이트되었습니다.");
                show_notes(ui, notes);
                ui.add_space(10.);
                ui.horizontal(|ui| ui.button("확인").clicked()).inner
            });
            if notice.inner || notice.should_close() {
                self.completed = None;
            }
            return;
        }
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
            let notice = Modal::new(Id::new("simplepdf_update_notice")).show(ctx, |ui| {
                ui.set_width(380.);
                ui.heading(format!("SimplePDF {} 업데이트", update.version));
                ui.add_space(6.);
                ui.label("SimplePDF 창을 모두 닫으면 업데이트를 설치하고 새 버전을 다시 엽니다.");
                show_notes(ui, &update.notes);
                if !can_close {
                    ui.add_space(4.);
                    ui.label("지금 설치하려면 분리된 창을 먼저 닫아 주세요.");
                }
                ui.add_space(10.);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(can_close, egui::Button::new("지금 설치하고 다시 열기"))
                        .clicked()
                    {
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    }
                    ui.button("이번 실행 건너뛰기").clicked()
                })
                .inner
            });
            if notice.inner {
                self.ready = None;
                self.skipped = true;
            }
            return;
        }
        let Some(next_check) = self.next_check else {
            return;
        };
        let delay = next_check.saturating_duration_since(Instant::now());
        if !delay.is_zero() {
            ctx.request_repaint_after(delay);
            return;
        }
        self.next_check = None;
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let _ = tx.send(check());
            ctx.request_repaint();
        });
        self.result = Some(rx);
    }

    pub(crate) fn install_after_exit(&mut self) {
        let Some(update) = self.ready.take() else {
            return;
        };
        save_notes(&update.notes);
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
    let notes = response["notes"]
        .as_str()
        .unwrap_or("")
        .trim()
        .to_owned();
    Ok(Some(Update {
        folder,
        version,
        digest,
        notes,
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

fn show_notes(ui: &mut egui::Ui, notes: &str) {
    let notes = notes.trim();
    if notes.is_empty() {
        return;
    }
    ui.add_space(8.);
    ui.strong("변경 내용");
    ui.add_space(4.);
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        egui::ScrollArea::vertical()
            .max_height(180.)
            .show(ui, |ui| {
                ui.label(notes);
            });
    });
}

fn notes_path() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|local| PathBuf::from(local).join("SimplePDF").join("update-notes.txt"))
}

fn save_notes(notes: &str) {
    let Some(path) = notes_path() else {
        return;
    };
    let notes = notes.trim();
    if notes.is_empty() {
        let _ = std::fs::remove_file(path);
        return;
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, notes);
}

fn take_saved_notes() -> String {
    let Some(path) = notes_path() else {
        return String::new();
    };
    let notes = std::fs::read_to_string(&path).unwrap_or_default();
    let _ = std::fs::remove_file(path);
    notes.trim().to_owned()
}

fn log_error(error: &anyhow::Error) {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let dir = PathBuf::from(local).join("SimplePDF");
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(dir.join("update-error.log"), format!("{error:#}\n"));
    }
}
