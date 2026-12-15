mod atspi;
mod compositor;
mod daemon;
mod geometry;
mod hints;
mod instrument;
mod pointer;
mod session;
mod ui;

use anyhow::Result;
use clap::{Parser, Subcommand};

use atspi::tree::is_actionable;
use compositor::Backend;
use hints::HintStyle;
use session::{Request, Session};

#[derive(Parser)]
#[command(
    name = "peck",
    version,
    about = "Vimium-style mouseless navigation for Niri and Umbriel"
)]
struct Cli {
    /// Override compositor detection for commands that open a session.
    #[arg(long, global = true, value_enum)]
    compositor: Option<Backend>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the persistent daemon.
    Daemon,

    /// Run a single activation and exit.
    Oneshot {
        /// Gesture to dispatch on the selected target, or `panel`.
        #[arg(long, value_enum, default_value_t = Request::default())]
        mode: Request,

        /// Hint label style.
        #[arg(long, value_enum, default_value_t = HintStyle::default())]
        hints: HintStyle,
    },

    /// Trigger the daemon
    Activate {
        /// Gesture to dispatch on the selected target, or `panel`.
        #[arg(long, value_enum, default_value_t = Request::default())]
        mode: Request,

        /// Hint label style.
        #[arg(long, value_enum, default_value_t = HintStyle::default())]
        hints: HintStyle,
    },

    /// Print `role | name | object-path` for each actionable element and exit.
    DumpTree {
        /// Include non-actionable elements
        #[arg(long)]
        all: bool,
    },

    /// Print each element with corrected global physical coords and exit.
    DumpCoords,
}

fn main() -> Result<()> {
    instrument::init();
    let Cli {
        compositor,
        command,
    } = Cli::parse();
    match command {
        Command::Daemon => ui::run(move |ui| async move { daemon::run(ui, compositor).await }),
        Command::Oneshot { mode, hints } => ui::run(move |ui| async move {
            let session = Session::new(compositor).await?;
            println!("{}", session.activate(&ui, mode, hints).await?);
            Ok(())
        }),
        Command::Activate { mode, hints } => {
            anyhow::ensure!(
                compositor.is_none(),
                "cannot specify compositor on peck activate"
            );
            block_on(daemon::activate(mode, hints))
        }
        Command::DumpTree { all } => {
            block_on(async { dump_tree_cmd(&Session::new(compositor).await?, all).await })
        }
        Command::DumpCoords => {
            block_on(async { dump_coords_cmd(&Session::new(compositor).await?).await })
        }
    }
}

fn block_on<Fut: std::future::Future<Output = Result<()>>>(fut: Fut) -> Result<()> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(fut)
}

/// Diagnostic: dump the on-screen elements of the focused window.
async fn dump_tree_cmd(session: &Session, all: bool) -> Result<()> {
    let mut elements = session.elements().await?;
    if !all {
        elements.retain(|el| is_actionable(el.role, &el.states));
    }

    let label = if all { "on-screen" } else { "actionable" };
    println!("{} {label} element(s):", elements.len());
    for el in &elements {
        let path = el.object.path();
        println!("{:>14?} | {:<40} | {}", el.role, el.name, path);
    }

    Ok(())
}

/// Diagnostic: dump each actionable element with corrected output-local
/// physical coordinates.
async fn dump_coords_cmd(session: &Session) -> Result<()> {
    let (geom, located) = session.located_elements().await?;

    println!(
        "window on output {} @ scale {}",
        geom.output_name, geom.scale,
    );
    println!(
        "  output logical size {:?}; window content origin (logical) {:?}, size {:?}",
        geom.output_logical_size, geom.content_origin, geom.window_size,
    );
    println!(
        "{} located element(s) [output-local physical px]:",
        located.len()
    );
    for (el, r) in &located {
        println!(
            "{:>14?} | {:<32} | x={:<5} y={:<5} w={:<5} h={:<5} (center {:?})",
            el.role,
            el.name,
            r.x,
            r.y,
            r.w,
            r.h,
            r.center(),
        );
    }

    Ok(())
}
