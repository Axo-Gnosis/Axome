//! `axome-cli`: fullscreen terminal client and one-shot CLI for Axome.

#![recursion_limit = "256"]

mod app;
mod backend;
mod composer;
mod editor;
mod images;
mod launch;
mod markdown;
mod model_choices;
mod overlays;
mod panels;
mod print;
mod session_query;
mod settings_view;
mod state;
mod stipple;
mod terminal;
mod theme;
mod transcript;
mod tree;

use std::io::IsTerminal;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{anyhow, Context, Result};
use axome_protocol::chat::{ChatServiceTier, ChatThinking};
use axome_protocol::local::HostDirs;
use clap::{Parser, ValueEnum};

use crate::backend::{Backend, ServiceQuit};
use crate::launch::LaunchOptions;

#[derive(Debug, Clone, Copy, ValueEnum)]
enum EffortArg {
    Off,
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

impl From<EffortArg> for ChatThinking {
    fn from(v: EffortArg) -> Self {
        match v {
            EffortArg::Off => ChatThinking::Off,
            EffortArg::Minimal => ChatThinking::Minimal,
            EffortArg::Low => ChatThinking::Low,
            EffortArg::Medium => ChatThinking::Medium,
            EffortArg::High => ChatThinking::High,
            EffortArg::Xhigh => ChatThinking::Xhigh,
            EffortArg::Max => ChatThinking::Max,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum TierArg {
    Standard,
    Flex,
    Fast,
    Ultrafast,
}

impl From<TierArg> for ChatServiceTier {
    fn from(v: TierArg) -> Self {
        match v {
            TierArg::Standard => ChatServiceTier::Standard,
            TierArg::Flex => ChatServiceTier::Flex,
            TierArg::Fast => ChatServiceTier::Fast,
            TierArg::Ultrafast => ChatServiceTier::Ultrafast,
        }
    }
}

#[derive(Debug, Parser)]
#[command(
    name = "axome-cli",
    about = "Fullscreen terminal client and CLI for Axome"
)]
struct Cli {
    /// Prompt for one-shot mode (implies --print when piped or with -p).
    #[arg(short = 'p', long = "print", value_name = "PROMPT")]
    print_prompt: Option<String>,

    /// Optional positional prompt (starts interactive chat or one-shot when stdin is piped).
    prompt: Option<String>,

    /// Working directory for the chat (defaults to current directory).
    #[arg(short = 'C', long = "dir", value_name = "DIR")]
    dir: Option<PathBuf>,

    /// Resume a chat by session ID, reopening it if Done.
    #[arg(short = 'r', long = "resume", value_name = "SESSION_ID")]
    resume: Option<String>,

    /// Continue the most recent chat in the folder that is not Done.
    #[arg(short = 'c', long = "continue")]
    continue_latest: bool,

    /// Always start a fresh chat session in interactive mode.
    #[arg(long = "new")]
    new_session: bool,

    /// Model selector ("provider/id" or role).
    #[arg(short = 'm', long = "model")]
    model: Option<String>,

    /// Reasoning effort level.
    #[arg(long = "effort", value_enum)]
    effort: Option<EffortArg>,

    /// Service tier.
    #[arg(long = "tier", value_enum)]
    tier: Option<TierArg>,

    /// Initial mode (e.g. plan, research).
    #[arg(long = "mode")]
    mode: Option<String>,

    /// Root persona name (or "default").
    #[arg(long = "persona")]
    persona: Option<String>,

    /// Stream structured JSONL events in --print mode.
    #[arg(long = "json")]
    json: bool,

    /// Directory for CLI presentation preferences (cli.json) only.
    #[arg(long = "config-dir")]
    config_dir: Option<PathBuf>,
}

impl Cli {
    fn take_launch_options(&mut self, is_print: bool) -> LaunchOptions {
        LaunchOptions {
            resume: self.resume.take(),
            continue_latest: self.continue_latest && (is_print || !self.new_session),
            model: self.model.take(),
            effort: self.effort.map(Into::into),
            tier: self.tier.map(Into::into),
            mode: self.mode.take(),
            persona: self.persona.take(),
        }
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(err) => {
            eprintln!("axome-cli error: {err:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<ExitCode> {
    let mut cli = Cli::parse();
    let is_print = cli.print_prompt.is_some()
        || cli.json
        || !std::io::stdin().is_terminal()
        || !std::io::stdout().is_terminal();
    let launch = cli.take_launch_options(is_print);

    let folder = match cli.dir {
        Some(dir) => dir
            .canonicalize()
            .with_context(|| format!("resolve folder {}", dir.display()))?,
        None => std::env::current_dir()
            .context("read current directory")?
            .canonicalize()
            .context("canonicalize current directory")?,
    };
    let folder_str = folder.to_string_lossy().into_owned();

    let prompt = if is_print {
        Some(print::resolve_print_prompt(
            cli.print_prompt.or(cli.prompt),
        )?)
    } else {
        cli.prompt
    };
    let mut dirs = HostDirs::from_env().map_err(|e| anyhow!(e))?;
    if let Some(config_dir) = cli.config_dir {
        dirs.config = config_dir;
    }
    let backend = match Backend::connect(dirs) {
        Ok(backend) => backend,
        Err(error) if is_print => {
            eprintln!("axome-cli error: {error}");
            return Ok(ExitCode::from(2));
        }
        Err(error) => return Err(error),
    };
    let outcome = backend.runtime.block_on(async {
        let outcome = if is_print {
            print::run_print(
                &backend,
                print::PrintOptions {
                    folder: folder_str,
                    prompt: prompt.expect("resolved print prompt"),
                    launch,
                    json: cli.json,
                },
            )
            .await
        } else {
            app::run_interactive(
                &backend,
                app::InteractiveOptions {
                    folder: folder_str,
                    initial_prompt: prompt,
                    launch,
                },
            )
            .await
        };
        match outcome {
            Err(error) => Err(backend.close_reason(error)),
            ok => ok,
        }
    });
    backend.shutdown();
    match outcome {
        // A quit cut a print run short: never report a truncated result as success.
        Err(error) if error.is::<ServiceQuit>() && is_print => {
            eprintln!("{error}");
            Ok(ExitCode::FAILURE)
        }
        Err(error) if error.is::<ServiceQuit>() => {
            println!("{error}");
            Ok(ExitCode::SUCCESS)
        }
        outcome => outcome.map(|()| ExitCode::SUCCESS),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_suppresses_continue_only_in_interactive_mode_and_keeps_explicit_resume() {
        for is_print in [false, true] {
            let launch =
                Cli::try_parse_from(["axome-cli", "--new", "--continue", "--resume", "requested"])
                    .unwrap()
                    .take_launch_options(is_print);
            assert_eq!(launch.continue_latest, is_print);
            assert_eq!(launch.target(&[], "folder").as_deref(), Some("requested"));
        }
        assert!(
            Cli::try_parse_from(["axome-cli", "--continue"])
                .unwrap()
                .take_launch_options(false)
                .continue_latest
        );
    }
}
