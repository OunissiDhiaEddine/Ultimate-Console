//! Ultimate Console settings app (plan §2.10, WP-09).
//!
//! An egui window that edits the agent's config and runs its test actions
//! over the named pipe. It only runs while open.
//!
//! ```text
//! uc-settings                   normal use
//! uc-settings --mock            talk to a built-in fake agent (UI testing)
//! uc-settings --check-uninstall list what the app left behind (plan §2.12)
//! uc-settings --start-agent     start the agent and exit (used after an update)
//! ```
//!
//! This is also the Velopack main exe (WP-10): it runs the install, update
//! and uninstall hooks before anything else (`uc_update::lifecycle`).

// No console window in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod client;
mod keys;
mod mock;
mod pages;
mod system;
mod theme;

use std::process::ExitCode;
use std::sync::Arc;

use eframe::egui;
use uc_core::Paths;
use uc_core::logging::{self, LogOptions};
use uc_update::lifecycle::Startup;

use crate::client::Connector;

const USAGE: &str = "usage: uc-settings [--mock | --check-uninstall | --start-agent]";

fn main() -> ExitCode {
    // First, before logging or arguments: a Velopack hook run exits here.
    let startup = uc_update::lifecycle::run(system::stop_agent);
    if startup == Startup::StartAgentOnly {
        return match system::start_agent() {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        };
    }

    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut mock = false;
    for arg in &args {
        match arg.as_str() {
            "--mock" => mock = true,
            // Must not create logs or anything else: it checks they're gone.
            "--check-uninstall" => {
                system::attach_console();
                return system::check_uninstall();
            }
            _ => {
                system::attach_console();
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
        }
    }

    let _log_guard = Paths::from_env().ok().and_then(|p| {
        logging::init(
            &p.logs_dir(),
            &LogOptions {
                prefix: "settings",
                filter: "info",
                stderr: cfg!(debug_assertions),
            },
        )
        .ok()
    });
    tracing::info!(
        version = uc_core::VERSION,
        mock,
        ?startup,
        "uc-settings starting"
    );
    if startup == Startup::FirstRun
        && !mock
        && let Err(e) = system::start_agent()
    {
        tracing::error!("could not start the agent after install: {e}");
    }

    let connector: Arc<dyn Connector> = match connector(mock) {
        Ok(c) => c,
        Err(e) => {
            tracing::error!("cannot set up the agent connection: {e}");
            eprintln!("uc-settings: {e}");
            return ExitCode::FAILURE;
        }
    };

    // Direct3D 12 first on Windows; OpenGL if the PC has no usable D3D12.
    let result = match run_ui(preferred_renderer(), &connector, mock) {
        #[cfg(windows)]
        Err(e) => {
            tracing::warn!("Direct3D 12 renderer failed ({e}); falling back to OpenGL");
            run_ui(eframe::Renderer::Glow, &connector, mock)
        }
        other => other,
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!("UI failed: {e}");
            ExitCode::FAILURE
        }
    }
}

/// OpenGL on Windows paces frames badly on high-refresh monitors (the window
/// "twitches" at 165 Hz) and when monitors run at different rates, because
/// its swaps go through the legacy DWM blit path. wgpu's Direct3D 12 swap
/// chain uses the flip model, which DWM paces per monitor.
fn preferred_renderer() -> eframe::Renderer {
    #[cfg(windows)]
    return eframe::Renderer::Wgpu;
    #[cfg(not(windows))]
    eframe::Renderer::Glow
}

fn run_ui(
    renderer: eframe::Renderer,
    connector: &Arc<dyn Connector>,
    mock: bool,
) -> eframe::Result {
    let options = eframe::NativeOptions {
        renderer,
        viewport: egui::ViewportBuilder::default()
            .with_title("Ultimate Console Settings")
            .with_inner_size([980.0, 700.0])
            .with_min_inner_size([720.0, 640.0])
            // Pre-decoded 64x64 RGBA (packaging/brand/make-icons.py): no image
            // decoder in the binary and no work at startup.
            .with_icon(egui::IconData {
                rgba: include_bytes!("../../../packaging/brand/icon-64.rgba").to_vec(),
                width: 64,
                height: 64,
            }),
        ..Default::default()
    };
    let connector = connector.clone();
    eframe::run_native(
        "Ultimate Console Settings",
        options,
        Box::new(move |cc| {
            log_renderer(renderer, cc);
            Ok(Box::new(app::App::new(cc, connector, mock)))
        }),
    )
}

fn log_renderer(renderer: eframe::Renderer, cc: &eframe::CreationContext<'_>) {
    #[cfg(windows)]
    if let Some(rs) = &cc.wgpu_render_state {
        let info = rs.adapter.get_info();
        tracing::info!(
            backend = %info.backend,
            gpu = %info.name,
            driver = %info.driver_info,
            "renderer ready"
        );
        return;
    }
    let _ = cc;
    tracing::info!(%renderer, "renderer ready");
}

fn connector(mock: bool) -> std::io::Result<Arc<dyn Connector>> {
    if mock {
        return Ok(Arc::new(mock::MockConnector::new(mock::MockAgent::new())));
    }
    #[cfg(windows)]
    return Ok(Arc::new(system::PipeConnector::for_current_user()?));
    #[cfg(not(windows))]
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "the agent's named pipe only exists on Windows; use --mock",
    ))
}
