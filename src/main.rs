// Release builds are a plain window without a console.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod api;
mod app;
mod ass;
mod cast;
mod config;
mod couch;
mod discord;
mod filter;
mod images;
mod mpv;
mod notify;
mod offline;
mod pad;
mod player;
mod release;
mod rtx;
mod seerr;
mod start;
mod syncplay;
mod tasks;
mod trailer;
mod ui;
mod update;
mod web;

pub const APP_NAME: &str = "StinkerFin";

/// The smallest window, apart from the mini player.
pub const MIN_SIZE: [f32; 2] = [640.0, 480.0];

const RENDERER: &str = "STINKERFIN_RENDERER";

fn main() {
    // The uninstaller asks for this, because the driver's settings aren't within its reach.
    #[cfg(windows)]
    if std::env::args().nth(1).as_deref() == Some("--forget") {
        notify::system::forget();
        std::process::exit(!rtx::forget_app() as i32);
    }
    // For the test on real Windows before a version is published.
    #[cfg(windows)]
    if std::env::args().nth(1).as_deref() == Some("--notify") {
        match notify::system::show(&notify::Notice::example(), || {}) {
            Ok(()) => std::process::exit(0),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
    }
    start::begin();
    rtx::init();
    mpv::preload();
    let compatible = start::is_safe() || std::env::var(RENDERER).is_ok_and(|v| v == "opengl");
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).unwrap_or_default();
    let mut wgpu_options = eframe::egui_wgpu::WgpuConfiguration::default();
    if cfg!(windows)
        && let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut wgpu_options.wgpu_setup
    {
        use eframe::wgpu::Backends;
        // Some Vulkan drivers take over the whole window, which would cover mpv's.
        setup.instance_descriptor.backends = Backends::from_env().unwrap_or(Backends::DX12);
    }
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut wgpu_options.wgpu_setup {
        let usual = setup.device_descriptor.clone();
        // The usual way sets aside hundreds of megabytes, which games need and this doesn't.
        setup.device_descriptor = std::sync::Arc::new(move |adapter| eframe::wgpu::DeviceDescriptor {
            memory_hints: eframe::wgpu::MemoryHints::MemoryUsage,
            ..usual(adapter)
        });
    }
    start::note(if compatible { "Opening the window with OpenGL" } else { "Opening the window with Direct3D 12" });
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(APP_NAME)
            .with_app_id(APP_NAME)
            .with_icon(icon)
            .with_inner_size([1360.0, 840.0])
            .with_min_inner_size(MIN_SIZE),
        renderer: if compatible { eframe::Renderer::Glow } else { eframe::Renderer::Wgpu },
        wgpu_options,
        centered: true,
        ..Default::default()
    };
    let result = eframe::run_native(APP_NAME, options, Box::new(|cc| Ok(Box::new(app::App::new(cc)))));
    if let Err(e) = result {
        eprintln!("{e}");
        start::note(&e.to_string());
        // Without a working Direct3D or Vulkan driver, start again with OpenGL.
        // A new process is needed because a window event loop can't be reused.
        if compatible {
            start::tell(&format!("The graphics driver doesn't work: {e}"));
        } else if let Ok(exe) = std::env::current_exe() {
            // This wasn't the app's fault, so the new one can do everything.
            start::end();
            let _ = std::process::Command::new(exe).env(RENDERER, "opengl").spawn();
        }
        return;
    }
    start::end();
}
