//! Opens the original local studio. The Windows host writes rendered alpha media to a
//! durable per-editor directory. The editor only accepts its own completed handoffs.
use crate::FilmcraftApp;

#[cfg(windows)]
mod handoff {
    use super::*;
    use serde_json::{Value, json};
    use std::{fs, path::PathBuf};

    #[derive(Clone)]
    struct Inbox {
        dir: PathBuf,
        context: Value,
    }
    fn key() -> egui::Id { egui::Id::new("ufc-hud-inbox") }
    fn context(app: &FilmcraftApp) -> Value {
        json!({"epoch":app.session.document_epoch, "sequence":app.session.state.active_sequence.map(|s| s.0), "time":app.session.playhead().0})
    }
    pub fn launch(app: &FilmcraftApp, ctx: &egui::Context) -> Result<(), String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let folder = exe.parent().ok_or("JackCraft installation folder not found")?;
        let host = folder.join("UfcHudHost").join("UfcHudHost.exe");
        if !host.is_file() { return Err("UFC HUD Studio host is missing. Run the JackCraft updater.".into()); }
        let old = ctx.data(|d| d.get_temp::<Inbox>(key()));
        let dir = if let Some(old) = old {
            old.dir
        } else {
            let root = filmcraft_engine::autosave::default_data_dir().ok_or("No application data directory")?;
            let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|e| e.to_string())?.as_nanos();
            let dir = root.join("UFC HUD Studio").join("Generated").join(format!("{}-{nonce}", std::process::id()));
            fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            dir
        };
        let current = context(app);
        fs::write(dir.join("context.json"), current.to_string()).map_err(|e| e.to_string())?;
        ctx.data_mut(|d| d.insert_temp(key(), Inbox { dir: dir.clone(), context: current }));
        std::process::Command::new(host).arg("--inbox").arg(&dir).current_dir(folder).spawn().map_err(|e| e.to_string())?;
        ctx.request_repaint();
        Ok(())
    }
    fn import(app: &mut FilmcraftApp, dir: &std::path::Path, request: &Value) -> Result<(), String> {
        let active = context(app);
        let saved = &request["context"];
        if saved["sequence"].is_null() || saved["epoch"] != active["epoch"] || saved["sequence"] != active["sequence"] {
            return Err("The active project or sequence changed during rendering. Return to it and use Add to Timeline again.".into());
        }
        let time = saved["time"].as_i64().filter(|v| *v >= 0).ok_or("Invalid HUD insertion time")?;
        let mut sections = Vec::new();
        if request["kind"] == "timer" {
            let parts = request["parts"].as_array().ok_or("No timer sections")?;
            if parts.is_empty() || parts.len() > 3 { return Err("Invalid timer sections".into()); }
            for (part, fps) in [("intro", 30), ("hold", 1), ("exit", 30)] {
                if parts.iter().any(|v| v.as_str() == Some(part)) {
                    let path = dir.join(part).join(format!("{part}_000000.png"));
                    if !path.is_file() { return Err(format!("Missing {part} frames")); }
                    sections.push(json!({"path": path, "fps":fps}));
                }
            }
        } else if matches!(request["kind"].as_str(), Some("decision" | "tko")) {
            let path = dir.join("HUD.png");
            if !path.is_file() { return Err("Missing rendered HUD".into()); }
            sections.push(json!({"path":path,"fps":0}));
        }
        if sections.is_empty() { return Err("No rendered HUD media".into()); }
        app.session.execute("custom.addHud", json!({"sections":sections, "time":time})).map_err(|e| e.to_string())?;
        Ok(())
    }
    pub fn poll(app: &mut FilmcraftApp, ctx: &egui::Context) {
        let Some(mut inbox) = ctx.data(|d| d.get_temp::<Inbox>(key())) else { return; };
        ctx.request_repaint_after(std::time::Duration::from_millis(300));
        let now = ctx.input(|i| i.time);
        let poll = egui::Id::new("ufc-hud-last-poll");
        let last = ctx.data(|d| d.get_temp::<f64>(poll)).unwrap_or(-1.0);
        if now - last < 0.25 { return; }
        ctx.data_mut(|d| d.insert_temp(poll, now));
        let current = context(app);
        if current != inbox.context && fs::write(inbox.dir.join("context.json"), current.to_string()).is_ok() {
            inbox.context = current;
            ctx.data_mut(|d| d.insert_temp(key(), inbox.clone()));
        }
        for entry in fs::read_dir(&inbox.dir).into_iter().flatten().filter_map(Result::ok) {
            if !entry.file_type().is_ok_and(|ty| ty.is_dir()) { continue; }
            let dir = entry.path();
            let ready = dir.join("ready.json");
            if !ready.is_file() { continue; }
            // Claim before mutating the timeline: no repeated import if an acknowledgement fails.
            let claimed = dir.join("processing.json");
            if fs::rename(&ready, &claimed).is_err() { continue; }
            let result = (|| -> Result<(), String> {
                if fs::metadata(&claimed).map_err(|e| e.to_string())?.len() > 4096 { return Err("Invalid HUD handoff".into()); }
                let request: Value = serde_json::from_slice(&fs::read(&claimed).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
                import(app, &dir, &request)
            })();
            let ack = match result {
                Ok(()) => { app.ui.status = "HUD added to timeline".into(); json!({"ok":true}) }
                Err(e) => { app.ui.status = e.clone(); json!({"ok":false,"error":e}) }
            };
            let temp = dir.join("ack.tmp");
            if fs::write(&temp, ack.to_string()).is_ok() { let _ = fs::rename(temp, dir.join("ack.json")); }
        }
    }
}
#[cfg(windows)]
pub(crate) use handoff::poll;

pub fn show(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: egui::Rect) {
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(8.0)).id_salt("ufc-hud-studio"));
    child.heading("UFC HUD Studio");
    child.label("Fight Timer · Official Decision · Winner By TKO");
    #[cfg(windows)]
    {
        child.label("Original studio, reusable profiles and direct timeline import.");
        let r = child.button("Open UFC HUD Studio");
        app.auto.add_response("custom.ufcHud.open", &r, "Open UFC HUD Studio");
        if r.clicked() {
            app.ui.status = handoff::launch(app, child.ctx()).map(|()| "Opening UFC HUD Studio".into()).unwrap_or_else(|e| e);
        }
    }
    #[cfg(not(windows))]
    {
        child.label("The studio host is currently available in the Windows build.");
        let _ = app;
    }
}
