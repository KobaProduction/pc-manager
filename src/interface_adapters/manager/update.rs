use std::{
    io,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

use crate::presentation::{Locale, apply_appearance, apply_style, apply_theme, device_card};
use eframe::egui::{self, Context, Ui};

use crate::update_backend::{
    Asset, CheckResult, DownloadedInstaller, GithubReleases, Release, cache, version,
};
use application::updates::{CheckUpdates, DownloadUpdate, InstallUpdate};

pub struct Panel {
    installed: [u32; 3],
    current: Status,
    pending: Option<Pending>,
    error: Option<Operation>,
}

enum Status {
    Idle,
    Current,
    Available(Release),
    Downloaded(DownloadedInstaller),
    InstallerFinished,
}

struct Pending {
    operation: Operation,
    events: mpsc::Receiver<io::Result<Option<Status>>>,
    progress: Option<Arc<AtomicU8>>,
}

#[derive(Clone, Copy)]
enum Operation {
    Check,
    Download,
    Install,
}

impl Operation {
    fn error(self, locale: Locale) -> &'static str {
        match self {
            Self::Check => locale.text("Update check failed", "Не удалось проверить обновления"),
            Self::Download => locale.text("Download failed", "Не удалось скачать обновление"),
            Self::Install => locale.text("Installation was interrupted", "Установка прервана"),
        }
    }
}

impl Status {
    fn action(&self, ui: &mut Ui, locale: Locale, enabled: bool) -> Option<Operation> {
        match self {
            Self::Idle => {}
            Self::Current => {
                ui.label(locale.text("You're up to date", "Установлена актуальная версия"));
            }
            Self::Available(release) => return available_action(ui, locale, enabled, release),
            Self::Downloaded(_) => {
                let label = locale.text("Ready to install", "Готово к установке");
                let button = locale.text("Install", "Установить");
                return action_row(ui, label, button, enabled).then_some(Operation::Install);
            }
            Self::InstallerFinished => {
                ui.label(locale.text("Installation complete", "Установка завершена"));
            }
        }
        None
    }

    fn keeps_download(&self, update: &Self) -> bool {
        let (Self::Downloaded(file), Self::Available(release)) = (self, update) else {
            return false;
        };
        release.asset.as_ref().is_some_and(|asset| {
            asset.checksum == file.asset.checksum && asset.name == file.asset.name
        })
    }
}

fn available_action(
    ui: &mut Ui,
    locale: Locale,
    enabled: bool,
    release: &Release,
) -> Option<Operation> {
    let label = format!("{} {}", locale.text("Version", "Версия"), release.version);
    if release.asset.is_none() {
        ui.label(label);
        ui.weak(locale.text(
            "An installer for this PC is unavailable",
            "Установщик для этого компьютера недоступен",
        ));
        return None;
    }
    let button = locale.text("Download", "Скачать");
    action_row(ui, &label, button, enabled).then_some(Operation::Download)
}
fn action_row(ui: &mut Ui, label: &str, button: &str, enabled: bool) -> bool {
    let (_, clicked) = egui::Sides::new().shrink_left().wrap().show(
        ui,
        |ui| ui.label(label),
        |ui| ui.add_enabled(enabled, egui::Button::new(button)).clicked(),
    );
    clicked
}

impl Panel {
    pub fn new(installed: &str) -> Option<Self> {
        Some(Self {
            installed: version(installed)?,
            current: Status::Idle,
            pending: None,
            error: None,
        })
    }

    pub fn show(&mut self, ui: &mut Ui, locale: Locale) {
        self.finish();
        device_card(ui, |ui| {
            egui::Sides::new().shrink_left().wrap().show(
                ui,
                |ui| ui.strong(locale.text("Updates", "Обновления")),
                |ui| self.check_action(ui, locale),
            );
            if let Some(action) = self.current.action(ui, locale, self.pending.is_none()) {
                self.run_action(ui.ctx(), action);
            }
            self.feedback(ui, locale);
        });
    }

    fn check_action(&mut self, ui: &mut Ui, locale: Locale) {
        let button = egui::Button::new(locale.text("Check for updates", "Проверить обновления"));
        if ui.add_enabled(self.pending.is_none(), button).clicked() {
            self.start_check(ui.ctx());
        }
        let (space, _) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::hover());
        if self.pending.is_some() {
            egui::Spinner::new().paint_at(ui, space.shrink(2.0));
        }
    }

    fn run_action(&mut self, context: &Context, operation: Operation) {
        match (operation, &self.current) {
            (Operation::Download, Status::Available(release)) => {
                if let Some(asset) = &release.asset {
                    self.download(context, asset.clone(), release.version.clone());
                }
            }
            (Operation::Install, Status::Downloaded(file)) => {
                let file = file.clone();
                self.start(context, operation, None, move || {
                    InstallUpdate::execute(&GithubReleases, &file)?;
                    Ok(Some(Status::InstallerFinished))
                });
            }
            _ => {}
        }
    }

    fn download(&mut self, context: &Context, asset: Asset, version: String) {
        let progress = Arc::new(AtomicU8::new(0));
        let notifier = progress.clone();
        let repaint = context.clone();
        self.start(context, Operation::Download, Some(progress), move || {
            let report = |value| {
                notifier.store(value, Ordering::Relaxed);
                repaint.request_repaint();
            };
            let file = DownloadUpdate::execute(&GithubReleases, asset, version, &report)?;
            Ok(Some(Status::Downloaded(file)))
        });
    }

    fn feedback(&self, ui: &mut Ui, locale: Locale) {
        if let Some(error) = self.error {
            ui.label(error.error(locale));
        }
        if let Some(progress) = self
            .pending
            .as_ref()
            .and_then(|work| work.progress.as_ref())
        {
            let progress = f32::from(progress.load(Ordering::Relaxed)) / 100.0;
            ui.add(egui::ProgressBar::new(progress).show_percentage());
        }
    }
    pub(crate) fn start_check(&mut self, context: &Context) {
        if self.pending.is_some() {
            return;
        }
        let installed = self.installed;
        self.start(context, Operation::Check, None, move || {
            check(installed, false)
        });
    }

    fn start(
        &mut self,
        context: &Context,
        operation: Operation,
        progress: Option<Arc<AtomicU8>>,
        job: impl FnOnce() -> io::Result<Option<Status>> + Send + 'static,
    ) {
        self.error = None;
        let context = context.clone();
        let (sender, events) = mpsc::sync_channel(1);
        match thread::Builder::new()
            .name("koba-update".into())
            .spawn(move || {
                let _ = sender.send(job());
                context.request_repaint();
            }) {
            Ok(_) => {
                self.pending = Some(Pending {
                    operation,
                    events,
                    progress,
                });
            }
            Err(_) => self.error = Some(operation),
        }
    }

    fn finish(&mut self) {
        let Some(pending) = &self.pending else { return };
        match pending.events.try_recv() {
            Ok(Ok(Some(status))) if !self.current.keeps_download(&status) => self.current = status,
            Ok(Ok(_)) => {}
            Ok(Err(error)) => self.failed(pending.operation, error.kind()),
            Err(mpsc::TryRecvError::Disconnected) => self.error = Some(pending.operation),
            Err(mpsc::TryRecvError::Empty) => return,
        }
        self.pending = None;
    }

    fn failed(&mut self, operation: Operation, kind: io::ErrorKind) {
        self.error = Some(operation);
        if matches!(operation, Operation::Install)
            && matches!(kind, io::ErrorKind::NotFound | io::ErrorKind::InvalidData)
            && let Status::Downloaded(downloaded) = &self.current
        {
            self.current = Status::Available(Release {
                version: downloaded.version.clone(),
                asset: Some(downloaded.asset.clone()),
            });
            self.error = Some(Operation::Download);
        }
    }
}
fn check(installed: [u32; 3], daily: bool) -> io::Result<Option<Status>> {
    let root = cache()?;
    check_at(&root, installed, daily, |version| {
        CheckUpdates::execute(&GithubReleases, version)
    })
}

fn check_at(
    root: &Path,
    installed: [u32; 3],
    daily: bool,
    fetch: impl FnOnce([u32; 3]) -> io::Result<Option<Release>>,
) -> io::Result<Option<Status>> {
    match crate::update_backend::check_at_release(root, installed, daily, fetch)? {
        CheckResult::Skipped => Ok(None),
        CheckResult::Completed(release) => {
            Ok(Some(release.map_or(Status::Current, Status::Available)))
        }
    }
}

pub fn background_notice() -> Result<(), Box<dyn std::error::Error>> {
    let Some(preferences) = crate::update_backend::notice_preferences()? else {
        return Ok(());
    };
    let Some(installed) = crate::update_backend::installed_version()? else {
        return Ok(());
    };
    let Some(Status::Available(release)) = check(installed, true)? else {
        return Ok(());
    };
    if release.asset.is_none() {
        return Ok(());
    }
    show_notice(preferences, release.version)
}

fn notice_options() -> eframe::NativeOptions {
    let viewport = egui::ViewportBuilder::default()
        .with_app_id("production.koba.PCManager.UpdateNotice")
        .with_inner_size([340.0, 115.0])
        .with_decorations(false)
        .with_resizable(false)
        .with_always_on_top()
        .with_active(false)
        .with_taskbar(false);
    eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    }
}

fn show_notice(
    preferences: domain::preferences::PreferenceSnapshot,
    version: String,
) -> Result<(), Box<dyn std::error::Error>> {
    eframe::run_native(
        "Koba PC Manager",
        notice_options(),
        Box::new(move |creation| {
            apply_appearance(&creation.egui_ctx);
            apply_theme(&creation.egui_ctx, preferences.theme);
            apply_style(&creation.egui_ctx, preferences.classic_design);
            Ok(Box::new(Notice {
                locale: Locale::system().with_preference(preferences.language),
                version,
                until: std::time::Instant::now() + Duration::from_secs(12),
            }))
        }),
    )?;
    Ok(())
}

struct Notice {
    locale: Locale,
    version: String,
    until: std::time::Instant,
}

impl Notice {
    fn body(&self, ui: &mut Ui) {
        let locale = self.locale;
        ui.strong("Koba PC Manager");
        ui.label(format!(
            "{} {}",
            locale.text("Update available", "Доступно обновление"),
            self.version
        ));
        ui.horizontal(|ui| {
            let open = ui
                .button(locale.text("Open updates", "Открыть обновления"))
                .clicked();
            let close = ui.button(locale.text("Close", "Закрыть")).clicked();
            if close || open && crate::update_backend::open_updates() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
        });
    }
}

impl eframe::App for Notice {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |ui| self.body(ui));
        let left = self
            .until
            .saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        } else {
            ui.ctx().request_repaint_after(left);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::Url;
    use std::io::Write;
    use std::{
        fs::{File, OpenOptions},
        path::PathBuf,
    };

    #[cfg(all(windows, target_arch = "x86_64"))]
    use crate::update_backend::{download_to, find_update, install};

    fn downloaded_panel() -> Panel {
        let mut panel = Panel::new("1.2.11").unwrap();
        panel.current = Status::Downloaded(DownloadedInstaller {
            file: PathBuf::from("fixture"),
            asset: Asset {
                name: "fixture".into(),
                url: Url::parse("https://example.com/fixture").unwrap(),
                bytes: 42,
                checksum: "ab".repeat(32),
            },
            version: "1.2.12".into(),
        });
        panel
    }

    #[test]
    fn interrupted_install_keeps_the_download_and_changed_file_can_be_downloaded_again() {
        let mut panel = downloaded_panel();
        for kind in [io::ErrorKind::PermissionDenied, io::ErrorKind::InvalidData] {
            complete_install(&mut panel, kind);
            assert!(panel.pending.is_none());
            match kind {
                io::ErrorKind::PermissionDenied => {
                    assert!(matches!(panel.current, Status::Downloaded(_)));
                    assert!(matches!(panel.error, Some(Operation::Install)));
                }
                _ => assert!(matches!(panel.current, Status::Available(_))),
            }
        }
    }

    fn complete_install(panel: &mut Panel, kind: io::ErrorKind) {
        let (completion, events) = mpsc::channel();
        panel.pending = Some(Pending {
            operation: Operation::Install,
            events,
            progress: None,
        });
        completion.send(Err(kind.into())).unwrap();
        panel.finish();
    }
    #[test]
    fn manual_check_returns_a_result_while_daily_check_holds_the_lock() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let lease = File::create(directory.path().join("check.lock"))?;
        lease.lock()?;

        assert!(
            check_at(directory.path(), [1, 2, 10], true, |_| {
                panic!("a duplicate daily check must not contact the release feed")
            })?
            .is_none()
        );
        let status = check_at(directory.path(), [1, 2, 10], false, |installed| {
            assert_eq!(installed, [1, 2, 10]);
            Ok(None)
        })?;
        assert!(matches!(status, Some(Status::Current)));
        Ok(())
    }

    #[cfg(all(windows, target_arch = "x86_64"))]
    #[test]
    #[ignore = "downloads a public Windows release from GitHub"]
    fn published_windows_update_download_is_verified_before_install() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let Some(Status::Available(release)) =
            check_at(directory.path(), [1, 2, 10], false, find_update)?
        else {
            panic!("expected a public release newer than 1.2.10");
        };
        let asset = release.asset.expect("matching Windows x64 installer");
        assert!(asset.name.ends_with("-x86_64.exe"));
        let progress = AtomicU8::new(0);
        let download = download_to(directory.path(), asset, release.version.clone(), &|value| {
            progress.store(value, Ordering::Relaxed);
        })?;
        assert_eq!(progress.load(Ordering::Relaxed), 100);
        assert_eq!(download.file.metadata()?.len(), download.asset.bytes);
        assert!(find_update(version(&release.version).unwrap())?.is_none());
        reject_modified_file(&download)
    }

    #[cfg(all(windows, target_arch = "x86_64"))]
    fn reject_modified_file(download: &DownloadedInstaller) -> io::Result<()> {
        OpenOptions::new()
            .append(true)
            .open(&download.file)?
            .write_all(&[0])?;
        assert_eq!(
            install(download).unwrap_err().to_string(),
            "package is larger than published"
        );
        println!(
            "Verified {0} ({1} bytes)",
            download.asset.name, download.asset.bytes
        );
        Ok(())
    }
}
