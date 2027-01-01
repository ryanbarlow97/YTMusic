mod app;
mod instance;
mod message;
mod plays;
mod restart;
mod screen;
mod services;
mod subscriptions;

use app::{LaunchOptions, YtMusicApp};
use std::path::PathBuf;
use tracing_subscriber::EnvFilter;

/// Mona Sans in the weights and with the letter spacing that the app uses, and its icons.
const FONTS: [&[u8]; 12] = [
    include_bytes!("../../../assets/fonts/MonaSans-Regular.ttf"),
    include_bytes!("../../../assets/fonts/MonaSans-Medium.ttf"),
    include_bytes!("../../../assets/fonts/MonaSans-SemiBold.ttf"),
    include_bytes!("../../../assets/fonts/MonaSans-Bold.ttf"),
    include_bytes!("../../../assets/fonts/MonaSans-Headline.ttf"),
    include_bytes!("../../../assets/fonts/MonaSans-Title.ttf"),
    include_bytes!("../../../assets/fonts/MonaSans-Heading.ttf"),
    include_bytes!("../../../assets/fonts/MonaSans-Label.ttf"),
    include_bytes!("../../../assets/fonts/MonaSans-Figure.ttf"),
    include_bytes!("../../../assets/fonts/Phosphor.ttf"),
    include_bytes!("../../../assets/fonts/Phosphor-Bold.ttf"),
    include_bytes!("../../../assets/fonts/Phosphor-Fill.ttf"),
];

fn init_logging() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| {
        EnvFilter::new(
            "ytmusic=info,ytmusic_core=info,ytmusic_audio=info,ytmusic_auth=info,ytmusic_integrations=info,warn",
        )
    });
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
}

enum CliOutcome {
    Run(LaunchOptions),
    ExitZero,
}

fn parse_cli_args() -> CliOutcome {
    let mut opts = LaunchOptions::default();
    let mut args = std::env::args().skip(1);

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--version" | "-V" => {
                println!("YTMusic {}", env!("CARGO_PKG_VERSION"));
                return CliOutcome::ExitZero;
            }
            "--help" | "-h" => {
                println!(
                    "YTMusic {}\n\n\
                     USAGE:\n    \
                     ytmusic [OPTIONS] [URL]\n\n\
                     OPTIONS:\n    \
                     --offline                    Start in offline mode for this session\n    \
                     --verify-screenshots <DIR>   Capture automated UI verification PNGs into <DIR>\n    \
                     -V, --version                Print version information and exit\n    \
                     -h, --help                   Print help information and exit",
                    env!("CARGO_PKG_VERSION")
                );
                return CliOutcome::ExitZero;
            }
            "--offline" => {
                opts.force_offline = true;
            }
            "--verify-screenshots" => {
                if let Some(dir) = args.next()
                    && !dir.trim().is_empty()
                {
                    opts.verify_screenshots = Some(PathBuf::from(dir));
                }
            }
            other => {
                if let Some(dir) = other.strip_prefix("--verify-screenshots=") {
                    if !dir.trim().is_empty() {
                        opts.verify_screenshots = Some(PathBuf::from(dir));
                    }
                } else if !other.starts_with('-') && opts.initial_url.is_none() {
                    opts.initial_url = Some(other.to_owned());
                }
            }
        }
    }

    CliOutcome::Run(opts)
}

fn main() -> iced::Result {
    init_logging();

    restart::remember_program();

    let opts = match parse_cli_args() {
        CliOutcome::Run(opts) => opts,
        CliOutcome::ExitZero => return Ok(()),
    };

    let paths = ytmusic_core::AppPaths::resolve().ok();
    // Pictures for checks come from a window of their own
    if opts.verify_screenshots.is_none()
        && let Some(paths) = &paths
        && instance::is_taken_over(&paths.data_dir, opts.initial_url.as_deref())
    {
        return Ok(());
    }

    if let Some(paths) = &paths
        && ytmusic_core::load_config(paths).appearance.without_card
    {
        iced_wgpu::window::compositor::draw_without_card();
    }

    if screen::has_gamma_22() {
        iced_wgpu::screen::use_gamma_22();
    }

    let app = iced::daemon(
        move || YtMusicApp::boot(opts.clone()),
        YtMusicApp::update,
        YtMusicApp::view,
    )
    .title(YtMusicApp::title)
    .subscription(YtMusicApp::subscription)
    .theme(YtMusicApp::theme)
    .scale_factor(YtMusicApp::scale_factor)
    .settings(iced::Settings {
        default_font: ytmusic_ui::theme::SANS,
        default_text_size: 14.0.into(),
        antialiasing: true,
        ..iced::Settings::default()
    });
    FONTS
        .into_iter()
        .fold(app, |app, font| app.font(font))
        .run()?;
    restart::if_wanted(|| {
        if let Some(paths) = &paths {
            instance::leave(&paths.data_dir);
        }
    });
    Ok(())
}
