// Windows would open a console beside the window. Debug builds keep theirs, for the log
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod instance;
mod message;
mod output;
mod plays;
mod restart;
mod screen;
mod services;
mod subscriptions;

use app::{LaunchOptions, YtMusicApp};
use instance::{Answer, Call, Command};
use std::io::{Write, stderr, stdout};
use std::path::{Path, PathBuf};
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
    // It would panic about a line that it could not write if stderr is gone too
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .log_internal_errors(false)
        .try_init();
}

/// What is printed next goes to the terminal the app was started from, which Windows does not see to itself.
fn join_terminal() {
    #[cfg(windows)]
    {
        use windows::Win32::Storage::FileSystem::{FILE_TYPE_UNKNOWN, GetFileType};
        use windows::Win32::System::Console::{
            ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE,
            STD_OUTPUT_HANDLE, SetStdHandle,
        };
        // SAFETY: without such a terminal nothing changes, and only outputs that exist are put back
        unsafe {
            let outputs = [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE].map(|of| (of, GetStdHandle(of)));
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
            // The terminal takes the place of a file that `cmd` was told to write to
            for (of, output) in outputs {
                if let Ok(output) = output
                    && GetFileType(output) != FILE_TYPE_UNKNOWN
                {
                    let _ = SetStdHandle(of, output);
                }
            }
        }
    }
}

enum CliOutcome {
    Run(LaunchOptions),
    ExitZero,
}

fn parse_cli_args(mut args: impl Iterator<Item = String>) -> CliOutcome {
    let mut opts = LaunchOptions::default();

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--version" | "-V" => {
                join_terminal();
                // Whoever asked may be gone, and `println!` would panic
                let _ = writeln!(stdout(), "YTMusic {}", env!("CARGO_PKG_VERSION"));
                return CliOutcome::ExitZero;
            }
            "--help" | "-h" => {
                join_terminal();
                let _ = writeln!(
                    stdout(),
                    "YTMusic {}\n\n\
                     USAGE:\n    \
                     ytmusic [OPTIONS] [URL]\n\n\
                     OPTIONS:\n    \
                     --offline                    Start in offline mode for this session\n    \
                     --verify-screenshots <DIR>   Capture automated UI verification PNGs into <DIR>\n    \
                     -V, --version                Print version information and exit\n    \
                     -h, --help                   Print help information and exit\n\n\
                     COMMANDS, for scripts and the keys of your desktop:",
                    env!("CARGO_PKG_VERSION")
                );
                for (_, name, does) in Command::ALL {
                    let _ = writeln!(stdout(), "    --{name:<26} {does}");
                }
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
                if let Some(command) = other.strip_prefix("--").and_then(Command::named) {
                    opts.command = Some(command);
                } else if let Some(dir) = other.strip_prefix("--verify-screenshots=") {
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

/// Whether another one runs already, which has done what this one was started for.
fn is_taken_over(data_dir: &Path, opts: &LaunchOptions) -> bool {
    let plain = Call::Open(opts.initial_url.clone());
    let Some(command) = opts.command else {
        return instance::ask(data_dir, &plain) == Answer::Done;
    };
    match instance::ask(data_dir, &Call::Do(command)) {
        Answer::Done => true,
        answer if !command.can_start_app() => {
            join_terminal();
            let _ = writeln!(
                stderr(),
                "{}",
                match answer {
                    Answer::Nobody => "YTMusic is not running.",
                    _ => "YTMusic did not answer. If an older version is running, restart it.",
                }
            );
            std::process::exit(1);
        }
        Answer::Nobody => false,
        // An older version can at least show its window, and there must not be two of them
        Answer::Silence => instance::ask(data_dir, &plain) == Answer::Done,
    }
}

fn main() -> iced::Result {
    init_logging();

    restart::remember_program();

    let opts = match parse_cli_args(std::env::args().skip(1)) {
        CliOutcome::Run(opts) => opts,
        CliOutcome::ExitZero => return Ok(()),
    };

    let paths = ytmusic_core::AppPaths::resolve().ok();
    // Pictures for checks come from a window of their own
    if opts.verify_screenshots.is_none()
        && let Some(paths) = &paths
    {
        if is_taken_over(&paths.data_dir, &opts) {
            return Ok(());
        }
        instance::take_calls(&paths.data_dir);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(args: &str) -> LaunchOptions {
        match parse_cli_args(args.split_whitespace().map(str::to_owned)) {
            CliOutcome::Run(opts) => opts,
            CliOutcome::ExitZero => panic!("{args} starts nothing"),
        }
    }

    #[test]
    fn commands_are_told_from_links_and_options() {
        for (command, name, _) in Command::ALL {
            assert_eq!(parsed(&format!("--{name}")).command, Some(command));
        }
        let opts = parsed("--offline --start-hidden https://music.youtube.com/");
        assert!(opts.force_offline && opts.command == Some(Command::StartHidden));
        assert_eq!(
            opts.initial_url.as_deref(),
            Some("https://music.youtube.com/")
        );
        assert_eq!(parsed("like --unknown").command, None);
    }
}
