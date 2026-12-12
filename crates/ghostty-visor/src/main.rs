mod keys;
mod terminal;
mod ui;

use std::path::PathBuf;

use clap::Parser;
use gtk4 as gtk;
use gtk4::gio;
use gtk4::prelude::*;
use libadwaita as adw;
use visor_core::VisorConfig;

#[derive(Debug, Parser)]
#[command(name = "ghostty-visor", about = "Ghostty-powered multi-host visor")]
struct Args {
    /// Override GTK/Wayland application ID (window class for Hyprland rules).
    #[arg(long, default_value = "com.imalison.ghostty-visor")]
    app_id: String,

    /// Path to config.toml (defaults to ~/.config/ghostty-visor/config.toml).
    #[arg(long)]
    config: Option<PathBuf>,

    /// Override terminal background opacity (0.2..=1.0).
    #[arg(long)]
    opacity: Option<f64>,
}

fn main() -> gtk::glib::ExitCode {
    let args = Args::parse();

    let mut config = match &args.config {
        Some(path) => VisorConfig::load_from_path(path),
        None => VisorConfig::load_default(),
    };
    if let Some(opacity) = args.opacity {
        config.background_opacity = opacity;
        config.sanitize();
    }

    let app = adw::Application::builder()
        .application_id(&args.app_id)
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();

    let config_for_activate = config.clone();
    app.connect_activate(move |app| {
        if let Some(win) = app.active_window() {
            win.present();
            return;
        }
        adw::StyleManager::default().set_color_scheme(adw::ColorScheme::PreferDark);
        terminal::init_ghostty(config_for_activate.background_opacity);
        let window = ui::build_visor_window(app, config_for_activate.clone());
        window.present();
    });

    app.run_with_args::<&str>(&[])
}
