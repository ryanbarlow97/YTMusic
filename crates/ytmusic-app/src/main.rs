mod app;
mod message;
mod services;
mod subscriptions;

use app::{LaunchOptions, YtMusicApp};
use lucide_icons::LUCIDE_FONT_BYTES;
use std::path::PathBuf;
use tracing_subscriber::EnvFilter;

const MONA_SANS_REGULAR: &[u8] = include_bytes!("../../../assets/fonts/MonaSans-Regular.ttf");
const MONA_SANS_MEDIUM: &[u8] = include_bytes!("../../../assets/fonts/MonaSans-Medium.ttf");
const MONA_SANS_SEMIBOLD: &[u8] = include_bytes!("../../../assets/fonts/MonaSans-SemiBold.ttf");
const MONA_SANS_BOLD: &[u8] = include_bytes!("../../../assets/fonts/MonaSans-Bold.ttf");
const MONA_SANS_EXTRABOLD: &[u8] = include_bytes!("../../../assets/fonts/MonaSans-ExtraBold.ttf");

fn init_logging() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| {
        EnvFilter::new(
            "ytmusic_app=info,ytmusic_core=info,ytmusic_audio=info,ytmusic_auth=info,ytmusic_integrations=info,warn",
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

    let opts = match parse_cli_args() {
        CliOutcome::Run(opts) => opts,
        CliOutcome::ExitZero => return Ok(()),
    };

    iced::daemon(
        move || YtMusicApp::boot(opts.clone()),
        YtMusicApp::update,
        YtMusicApp::view,
    )
    .title(YtMusicApp::title)
    .subscription(YtMusicApp::subscription)
    .theme(YtMusicApp::theme)
    .default_font(iced::Font::with_name("Mona Sans"))
    .font(MONA_SANS_REGULAR)
    .font(MONA_SANS_MEDIUM)
    .font(MONA_SANS_SEMIBOLD)
    .font(MONA_SANS_BOLD)
    .font(MONA_SANS_EXTRABOLD)
    .font(LUCIDE_FONT_BYTES)
    .antialiasing(true)
    .run()
}
