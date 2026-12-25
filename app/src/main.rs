mod app;
mod art;
mod icons;
mod pad;

slint::include_modules!();

use slint::ComponentHandle;

fn main() -> anyhow::Result<()> {
    let ui = Main::new()?;
    let args: Vec<String> = std::env::args().collect();
    // Game Mode and Big Picture get the whole screen; a desktop gets a window.
    let console = std::env::var_os("SteamGamepadUI").is_some() || std::env::var_os("GAMESCOPE_WAYLAND_DISPLAY").is_some();
    if console || args.iter().any(|a| a == "--fullscreen") {
        ui.window().set_fullscreen(true);
    }
    app::start(&ui)?;
    ui.run()?;
    Ok(())
}
