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

    /// Allow running a second instance even if one with the same app ID exists.
    #[arg(long)]
    new_instance: bool,

    /// Path to config.toml (defaults to ~/.config/ghostty-visor/config.toml).
    #[arg(long)]
    config: Option<PathBuf>,

    /// Override terminal background opacity (0.2..=1.0).
    #[arg(long)]
    opacity: Option<f64>,
}

/// Match upstream Ghostty's GTK 4.16+ setup: disable GLES and Vulkan for GTK's
/// shared display context so `GtkGLArea` can create a desktop OpenGL 3.3+
/// context on Wayland/NVIDIA without failing with "Unable to create a GL context".
fn configure_gdk_for_desktop_gl() {
    let existing = std::env::var("GDK_DISABLE").unwrap_or_default();
    let mut tokens: Vec<&str> = existing
        .split(',')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .collect();
    for required in ["gles-api", "vulkan"] {
        if !tokens.contains(&required) {
            tokens.push(required);
        }
    }
    let joined = tokens.join(",");
    // Safety: called at the very start of main(), before spawning any threads.
    unsafe {
        std::env::set_var("GDK_DISABLE", joined);
    }
}

fn main() -> gtk::glib::ExitCode {
    let args = Args::parse();
    configure_gdk_for_desktop_gl();

    let config_path = args.config.or_else(VisorConfig::default_path);
    let mut config = match &config_path {
        Some(path) => VisorConfig::load_from_path(path),
        None => VisorConfig::default(),
    };
    if let Some(opacity) = args.opacity {
        config.background_opacity = opacity;
        config.sanitize();
    }

    let flags = if args.new_instance {
        gio::ApplicationFlags::NON_UNIQUE
    } else {
        gio::ApplicationFlags::FLAGS_NONE
    };

    let app = adw::Application::builder()
        .application_id(&args.app_id)
        .flags(flags)
        .build();

    let config_for_activate = config.clone();
    app.connect_activate(move |app| {
        if let Some(win) = app.active_window() {
            win.present();
            return;
        }
        adw::StyleManager::default().set_color_scheme(adw::ColorScheme::PreferDark);
        terminal::init_ghostty(config_for_activate.background_opacity);
        let titles = visor_core::titles::Titles::load(config_path.as_deref());
        let window = ui::build_visor_window(app, config_for_activate.clone(), titles);
        window.present();
    });

    app.run_with_args::<&str>(&[])
}
