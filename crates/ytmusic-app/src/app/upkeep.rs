//! The listener's stylesheet, updates and starting again.

use super::*;
use crate::restart;
use ytmusic_core::UpdateInfo;
use ytmusic_ui::state::UpdateStep;
use ytmusic_ui::theme::use_stylesheet;

impl YtMusicApp {
    /// The stylesheet that counts at the moment.
    pub(super) fn stylesheet(&self) -> Option<&str> {
        let look = &self.ui.config.appearance;
        look.stylesheet.as_deref().filter(|_| look.use_stylesheet)
    }

    pub(super) fn choose_stylesheet(&self) -> Task<AppMessage> {
        let mut dialog = rfd::AsyncFileDialog::new()
            .set_title("Choose a stylesheet")
            .add_filter("Stylesheets", &["css"]);
        let now = self.ui.config.appearance.stylesheet.as_deref();
        if let Some(folder) = now.and_then(|now| Path::new(now).parent()) {
            dialog = dialog.set_directory(folder);
        }
        let picked = async move { Some(dialog.pick_file().await?.path().to_path_buf()) };
        Task::perform(picked, AppMessage::StylesheetPicked)
    }

    pub(super) fn stylesheet_picked(&mut self, file: Option<PathBuf>) {
        if let Some(file) = file {
            let file = file.to_string_lossy().into_owned();
            self.ui.config.appearance.stylesheet = Some(file);
            self.persist_config();
        }
    }

    pub(super) fn toggle_stylesheet(&mut self, on: bool) {
        self.ui.config.appearance.use_stylesheet = on;
        self.persist_config();
        if !on {
            self.ui.stylesheet_problem = None;
            use_stylesheet(None);
            self.rebuild_palette();
        }
    }

    /// What is in the file now, or nothing if it cannot be read.
    pub(super) fn stylesheet_read(&mut self, css: Option<&str>) {
        if self.stylesheet().is_none() {
            return;
        }
        let sheet = css.map(Stylesheet::parse);
        self.ui.stylesheet_problem = match &sheet {
            None => Some("This file could not be read."),
            Some(sheet) if sheet.is_empty() => Some("There are no colours for this app in it."),
            Some(_) => None,
        };
        use_stylesheet(sheet);
        self.rebuild_palette();
    }

    /// One is on its way, or there after a restart. Nothing that is found now may get in between.
    pub(super) fn is_updating(&self) -> bool {
        let step = &self.ui.integrations.update_step;
        matches!(step, UpdateStep::Loading | UpdateStep::Ready)
    }

    pub(super) fn look_for_updates(&self) -> Task<AppMessage> {
        if self.is_updating() || self.ui.config.downloads.offline_mode {
            return Task::none();
        }
        let web = self.services.http.clone();
        Task::perform(
            async move {
                ytmusic_integrations::check_for_updates(&web, env!("CARGO_PKG_VERSION")).await
            },
            AppMessage::UpdateCheckFinished,
        )
    }

    /// What did not work with the same version before may work now.
    pub(super) fn update_found(&mut self, found: UpdateInfo) -> Task<AppMessage> {
        let health = &mut self.ui.integrations;
        let has_package = found.package.is_some();
        health.update_info = Some(found);
        health.update_step = UpdateStep::Found;
        if has_package && self.installs_updates() {
            return self.install_update();
        }
        self.tell_of_update();
        Task::none()
    }

    /// Once for each version.
    fn tell_of_update(&mut self) {
        let Some(found) = self.ui.integrations.update_info.as_ref() else {
            return;
        };
        let version = found.version.clone();
        if self.told_of_update.replace(version.clone()).as_ref() == Some(&version) {
            return;
        }
        let about = Route::Settings {
            tab: SettingsTab::About,
        };
        self.push_action_toast(
            format!("YTMusic {version} is available"),
            "View",
            ToastActionKind::Navigate(about),
        );
    }

    /// Without being asked. What someone has just built stays what it is.
    fn installs_updates(&self) -> bool {
        let program = restart::program().and_then(|program| program.canonicalize().ok());
        // Cargo leaves a list of what it was built from beside it
        let is_built_here = program.is_none_or(|program| program.with_extension("d").is_file());
        let now = &self.ui.config.integrations;
        now.check_for_updates && now.install_updates && !is_built_here
    }

    pub(super) fn toggle_install_updates(&mut self, on: bool) -> Task<AppMessage> {
        let now = &mut self.ui.config.integrations;
        now.install_updates = on;
        // The file with the settings may say not to look for any
        now.check_for_updates |= on;
        self.persist_config();
        let step = &mut self.ui.integrations.update_step;
        if !on && *step == UpdateStep::Loading {
            // It can still be asked for
            *step = UpdateStep::Found;
            self.update_on_its_way = None;
        } else if *step == UpdateStep::Found && self.installs_updates() {
            return self.install_update();
        }
        Task::none()
    }

    pub(super) fn install_update(&mut self) -> Task<AppMessage> {
        let found = self.ui.integrations.update_info.as_ref();
        let package = found.and_then(|found| found.package.clone());
        let Some((package, program)) = package.zip(restart::program()) else {
            return Task::none();
        };
        self.ui.integrations.update_step = UpdateStep::Loading;
        let web = self.services.http.clone();
        let (install, handle) = Task::perform(
            async move { ytmusic_integrations::install::install(&web, &package, program).await },
            AppMessage::UpdateInstalled,
        )
        .abortable();
        self.update_on_its_way = Some(handle.abort_on_drop());
        install
    }

    pub(super) fn update_installed(&mut self, result: Result<(), String>) {
        let is_ready = result.is_ok();
        self.ui.integrations.update_step = match result {
            Ok(()) => UpdateStep::Ready,
            Err(why) => {
                tracing::warn!("the update was not installed: {why}");
                UpdateStep::Failed(why)
            }
        };
        // Who asked for it reads in the settings how it went
        if !self.installs_updates() {
            return;
        }
        if !is_ready {
            self.tell_of_update();
        } else if let Some(found) = self.ui.integrations.update_info.as_ref() {
            self.push_action_toast(
                format!("YTMusic {} is ready", found.version),
                "Restart",
                ToastActionKind::Restart,
            );
        }
    }

    pub(super) fn start_again(&mut self) -> Task<AppMessage> {
        restart::want();
        self.begin_shutdown()
    }
}
