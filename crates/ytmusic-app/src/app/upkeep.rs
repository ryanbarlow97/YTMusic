//! The listener's stylesheet, updates and starting again.

use super::*;
use crate::restart;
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

    pub(super) fn install_update(&mut self) -> Task<AppMessage> {
        let found = self.ui.integrations.update_info.as_ref();
        let package = found.and_then(|found| found.package.clone());
        let Some((package, program)) = package.zip(restart::program()) else {
            return Task::none();
        };
        self.ui.integrations.update_step = UpdateStep::Loading;
        let web = self.services.http.clone();
        Task::perform(
            async move { ytmusic_integrations::install::install(&web, &package, program).await },
            AppMessage::UpdateInstalled,
        )
    }

    pub(super) fn update_installed(&mut self, result: Result<(), String>) {
        self.ui.integrations.update_step = match result {
            Ok(()) => UpdateStep::Ready,
            Err(why) => {
                tracing::warn!("the update was not installed: {why}");
                UpdateStep::Failed(why)
            }
        };
    }

    pub(super) fn start_again(&mut self) -> Task<AppMessage> {
        restart::want();
        self.begin_shutdown()
    }
}
