//! Opens the unchanged local UFC HUD Studio in a dedicated Windows WebView2 window.
use crate::FilmcraftApp;

pub fn show(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: egui::Rect) {
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(8.0)).id_salt("ufc-hud-studio"));
    child.heading("UFC HUD Studio");
    child.label("Fight Timer · Official Decision · Winner By TKO");
    child.label("Original offline HTML editor, with all original graphics and exports.");
    #[cfg(windows)]
    {
        child.label("Opens in a dedicated JackCraft studio window. Select your original studio ZIP on first use.");
        let r = child.button("Open UFC HUD Studio");
        app.auto.add_response("custom.ufcHud.open", &r, "Open UFC HUD Studio");
        if r.clicked() {
            let result = (|| -> Result<(), String> {
                let exe = std::env::current_exe().map_err(|e| e.to_string())?;
                let folder = exe.parent().ok_or("JackCraft installation folder not found")?;
                let host = folder.join("UfcHudHost").join("UfcHudHost.exe");
                if !host.is_file() {
                    return Err("UFC HUD Studio host is missing. Run the JackCraft updater.".into());
                }
                std::process::Command::new(host).current_dir(folder).spawn().map_err(|e| e.to_string())?;
                Ok(())
            })();
            app.ui.status = match result {
                Ok(()) => "Opening UFC HUD Studio".into(),
                Err(e) => e,
            };
        }
    }
    #[cfg(not(windows))]
    {
        child.label("The studio host is currently available in the Windows build.");
        let _ = app;
    }
}
