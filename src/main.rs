mod app;
mod system_theme;
mod dialogs;
mod metadata_dialog;
mod url_dialog;

use std::path::PathBuf;

use alcor::backend::Backend;
use gtk4::gio;
use gtk4::prelude::*;
use libadwaita as adw;

fn main() -> glib::ExitCode {
    if std::env::args().any(|argument| argument == "--version") {
        println!("alcor {}", env!("CARGO_PKG_VERSION"));
        return glib::ExitCode::SUCCESS;
    }
    if std::env::args().any(|argument| argument == "--backend-check") {
        return match Backend::detect() {
            Ok(backend) => {
                println!("{}", backend.summary());
                if let Some(fallback) = &backend.fallback {
                    println!("FFmpeg fallback: {}", fallback.ffmpeg.display());
                }
                if let Some(path) = &backend.yt_dlp {
                    let origin = backend
                        .yt_dlp_origin
                        .map(|origin| origin.label())
                        .unwrap_or("configured");
                    println!("yt-dlp: {} ({origin})", path.display());
                }
                if let Some(fallback) = &backend.yt_dlp_fallback {
                    println!("yt-dlp fallback: {}", fallback.display());
                }
                glib::ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("{error:#}");
                glib::ExitCode::FAILURE
            }
        };
    }
    let application = adw::Application::builder()
        .application_id("org.siriusos.Alcor")
        .flags(gio::ApplicationFlags::HANDLES_OPEN)
        .build();
    application.connect_activate(|application| app::activate_application(application));
    application.connect_open(|application, files, _| {
        let paths: Vec<PathBuf> = files.iter().filter_map(|file| file.path()).collect();
        app::open_paths(application, paths);
    });
    application.run()
}
