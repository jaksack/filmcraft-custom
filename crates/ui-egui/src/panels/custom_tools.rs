//! Desktop-only personal tools. Project mutations use the existing command registry.
use crate::{FilmcraftApp, native_dialogs::FileDialog};
use egui::{Rect, Ui};
use serde_json::{Value, json};
use std::{fs, io::Write, path::{Path, PathBuf}};

fn root() -> Result<PathBuf, String> {
    filmcraft_engine::autosave::default_data_dir().ok_or_else(|| "No application data directory".into())
}
fn lut_dir() -> Result<PathBuf, String> { Ok(root()?.join("Global LUTs")) }
fn supported(path: &Path) -> bool {
    path.extension().and_then(|s| s.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("cube") || e.eq_ignore_ascii_case("3dl"))
}
fn entries(dir: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<_> = fs::read_dir(dir).into_iter().flatten().filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()) && supported(&e.path()))
        .map(|e| e.path()).collect();
    paths.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
    paths
}
fn read_lut(path: &Path) -> Result<String, String> {
    let len = fs::metadata(path).map_err(|e| e.to_string())?.len();
    if len > filmcraft_project::MAX_LUT_TEXT_BYTES as u64 { return Err("LUT exceeds size limit".into()); }
    fs::read_to_string(path).map_err(|e| e.to_string())
}
/// Validate before copying, reuse identical bytes, never overwrite a different LUT of the same name.
fn store_lut_path(dir: &Path, source: &Path) -> Result<(PathBuf, bool), String> {
    let format = filmcraft_color::lut::LutFormat::from_path(&source.to_string_lossy()).ok_or("Expected .cube or .3dl")?;
    let content = read_lut(source)?;
    filmcraft_color::lut::Lut::parse(&content, Some(format)).map_err(|e| e.to_string())?;
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let ext = format.extension();
    if let Some(existing) = entries(dir).into_iter().find(|p| p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case(ext)) && read_lut(p).is_ok_and(|s| s == content)) {
        return Ok((existing, false));
    }
    let stem = source.file_stem().ok_or("Missing LUT name")?.to_string_lossy();
    for n in 0..10000 {
        let name = if n == 0 { format!("{stem}.{ext}") } else { format!("{stem} ({n}).{ext}") };
        let target = dir.join(name);
        match fs::OpenOptions::new().write(true).create_new(true).open(&target) {
            Ok(mut out) => {
                if let Err(e) = out.write_all(content.as_bytes()).and_then(|()| out.sync_all()) {
                    drop(out);
                    let _ = fs::remove_file(target);
                    return Err(e.to_string());
                }
                return Ok((target, true));
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("Too many LUTs with the same name".into())
}
fn store_lut(dir: &Path, source: &Path) -> Result<bool, String> {
    store_lut_path(dir, source).map(|(_, added)| added)
}
pub(crate) fn global_luts() -> Vec<PathBuf> {
    lut_dir().map(|dir| entries(&dir)).unwrap_or_default()
}
pub(crate) fn add_global_lut(path: &Path) -> Result<PathBuf, String> {
    store_lut_path(&lut_dir()?, path).map(|(path, _)| path)
}
fn folder_luts(dir: &Path) -> Vec<PathBuf> {
    let mut paths = entries(dir);
    let mut pending = vec![dir.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir).into_iter().flatten().filter_map(Result::ok) {
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                paths.extend(entries(&entry.path()));
                pending.push(entry.path());
            }
        }
    }
    paths
}
fn import_luts(app: &mut FilmcraftApp, paths: Vec<PathBuf>) {
    if paths.is_empty() { app.ui.status = "No supported LUT files found".into(); return; }
    let Ok(dir) = lut_dir() else { app.ui.status = "No application data directory".into(); return; };
    let mut added = 0;
    let mut reused = 0;
    let mut errors = Vec::new();
    for p in paths {
        match store_lut(&dir, &p) {
            Ok(true) => added += 1,
            Ok(false) => reused += 1,
            Err(e) => errors.push(format!("{}: {e}", p.display())),
        }
    }
    app.ui.status = format!("LUT library: {added} imported, {reused} already present, {} failed. {}", errors.len(), errors.join("; "));
}
/// The library stays visible even when no timeline clip is selected.
pub(crate) fn lut_library(app: &mut FilmcraftApp, ui: &mut Ui) {
    egui::CollapsingHeader::new(tl!("Global LUT Library")).default_open(true).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            let r = ui.button(tl!("Import LUTs…"));
            app.auto.add_response("custom.luts.import", &r, "Import LUTs…");
            if r.clicked() {
                app.pick_ui(FileDialog::open_files(&["cube", "3dl"]), |app, paths| {
                    if !paths.is_empty() { import_luts(app, paths.into_iter().map(PathBuf::from).collect()); }
                });
            }
            let r = ui.button(tl!("Import folder…"));
            app.auto.add_response("custom.luts.folder", &r, "Import folder…");
            if r.clicked() {
                app.pick_ui(FileDialog::Folder { at: None }, |app, paths| {
                    if let Some(path) = paths.first() { import_luts(app, folder_luts(Path::new(path))); }
                });
            }
        });
        let clips: Vec<_> = app.session.active_sequence().map(|seq| app.session.state.selection.iter().copied()
            .filter(|c| seq.find_item(*c).is_some_and(|(tid, _)| seq.track(tid).is_some_and(|t| t.kind == filmcraft_project::TrackKind::Video && !t.locked)))
            .collect()).unwrap_or_default();
        ui.label(format!("{} selected video clip(s)", clips.len()));
        let mode = egui::Id::new("global-luts-input");
        let mut input = ui.data(|d| d.get_temp::<bool>(mode)).unwrap_or(false);
        if ui.checkbox(&mut input, tl!("Use as technical input LUT")).changed() { ui.data_mut(|d| d.insert_temp(mode, input)); }
        let cmd = if input { "lumetri.setInputLut" } else { "lumetri.setLook" };
        let mut picked = None;
        if ui.add_enabled(!clips.is_empty(), egui::Button::new(tl!("Clear LUT"))).clicked() { picked = Some(None); }
        let search_id = egui::Id::new("global-luts-search");
        let mut search = ui.data(|d| d.get_temp::<String>(search_id)).unwrap_or_default();
        ui.add(egui::TextEdit::singleline(&mut search).hint_text(tl!("Search LUTs")));
        ui.data_mut(|d| d.insert_temp(search_id, search.clone()));
        egui::ScrollArea::vertical().id_salt("global-luts-list").max_height(150.0).show(ui, |ui| {
            for p in global_luts() {
                let name = p.file_stem().unwrap_or_default().to_string_lossy();
                if !name.to_lowercase().contains(&search.to_lowercase()) { continue; }
                let r = ui.add_enabled(!clips.is_empty(), egui::Button::new(name.as_ref() as &str));
                app.auto.add_response(&format!("custom.luts.apply.{}", name), &r, name.as_ref());
                if r.clicked() { picked = Some(Some(p.clone())); }
            }
        });
        if let Some(pick) = picked {
            let result = app.session.edit_group("Apply Library LUT", |s| {
                for clip in &clips {
                    let params = match &pick { Some(p) => json!({"clip":clip.0,"path":p.to_string_lossy()}), None => json!({"clip":clip.0,"lut":""}) };
                    s.execute(cmd, params)?;
                }
                Ok(())
            });
            app.ui.status = result.map(|()| "LUT updated".into()).unwrap_or_else(|e| e.to_string());
        }
    });
}

fn grade_dir() -> Result<PathBuf, String> { Ok(root()?.join("Saved Looks")) }
fn valid_grade_name(name: &str) -> bool {
    !name.trim().is_empty() && name.len() <= 80 && name.chars().all(|c| c.is_alphanumeric() || " _-".contains(c))
}
const MAX_GRADE_BYTES: u64 = 64 * 1024 * 1024;
fn save_grade(dir: &Path, name: &str, profile: &Value) -> Result<(), String> {
    if !valid_grade_name(name) { return Err("Use a name of up to 80 letters, numbers, spaces, dashes or underscores".into()); }
    let bytes = serde_json::to_vec(profile).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_GRADE_BYTES { return Err("Saved look exceeds size limit".into()); }
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("{}.json", name.trim()));
    let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&path).map_err(|e| format!("Could not save look (choose a unique name): {e}"))?;
    if let Err(e) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(e.to_string());
    }
    Ok(())
}
pub(crate) fn saved_grades(app: &mut FilmcraftApp, ui: &mut Ui, clip: Option<filmcraft_project::ClipId>) {
    ui.collapsing(tl!("Saved Looks"), |ui| {
        ui.label(tl!("Save the current grade, including its LUTs and editable adjustments. Shared across projects."));
        let Ok(dir) = grade_dir() else { ui.label(tl!("No application data directory")); return; };
        let id = egui::Id::new("saved-look-name");
        let mut name = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_default();
        let r = ui.add(egui::TextEdit::singleline(&mut name).hint_text(tl!("Look name")));
        app.auto.add_response("custom.looks.name", &r, "Look name");
        ui.data_mut(|d| d.insert_temp(id, name.clone()));
        let r = ui.add_enabled(clip.is_some() && valid_grade_name(&name), egui::Button::new(tl!("Save current grade")));
        app.auto.add_response("custom.looks.save", &r, "Save current grade");
        if r.clicked() && let Some(clip) = clip {
            let result = app.session.execute("lumetri.captureProfile", json!({"clip":clip.0})).map_err(|e| e.to_string())
                .and_then(|profile| save_grade(&dir, &name, &profile));
            app.ui.status = result.map(|()| format!("Saved look: {}", name.trim())).unwrap_or_else(|e| e);
        }
        let r = ui.add_enabled(clip.is_some() && valid_grade_name(&name), egui::Button::new(tl!("Create color-only LUT (.cube)")));
        app.auto.add_response("custom.looks.bake", &r, "Create color-only LUT (.cube)");
        if r.clicked() && let Some(clip) = clip {
            let result = (|| -> Result<String, String> {
                let dir = lut_dir()?;
                fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|e| e.to_string())?.as_nanos();
                let staging = dir.join(format!(".create-{nonce}"));
                fs::create_dir(&staging).map_err(|e| e.to_string())?;
                let source = staging.join(format!("{}.cube", name.trim()));
                let result = (|| -> Result<String, String> {
                    let info = app.session.execute("lumetri.exportCube", json!({"clip":clip.0,"path":source})).map_err(|e| e.to_string())?;
                    let (path, added) = store_lut_path(&dir, &source)?;
                    let omitted = info["leftOut"].as_array().map(|v| v.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")).unwrap_or_default();
                    Ok(format!("{} {}{}", if added { "Created LUT:" } else { "Identical LUT already exists:" }, path.file_stem().unwrap_or_default().to_string_lossy(),
                        if omitted.is_empty() { String::new() } else { format!(" (not baked: {omitted})") }))
                })();
                let _ = fs::remove_dir_all(staging);
                result
            })();
            app.ui.status = result.unwrap_or_else(|e| e);
        }
        ui.label(tl!("Saved Looks keep every editable grade control at the playhead. A .cube contains color only, not spatial effects."));
        let mut paths: Vec<_> = fs::read_dir(&dir).into_iter().flatten().filter_map(Result::ok)
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()) && e.path().extension().is_some_and(|e| e == "json"))
            .map(|e| e.path()).collect();
        paths.sort();
        egui::ScrollArea::vertical().id_salt("saved-look-list").max_height(120.0).show(ui, |ui| {
            for path in paths {
                let label = path.file_stem().unwrap_or_default().to_string_lossy();
                let r = ui.add_enabled(clip.is_some(), egui::Button::new(label.as_ref() as &str));
                app.auto.add_response(&format!("custom.looks.apply.{label}"), &r, label.as_ref());
                if r.clicked() {
                    let result = (|| -> Result<(), String> {
                        if fs::metadata(&path).map_err(|e| e.to_string())?.len() > MAX_GRADE_BYTES { return Err("Saved look exceeds size limit".into()); }
                        let profile: Value = serde_json::from_slice(&fs::read(&path).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
                        app.session.execute("lumetri.applyProfile", json!({"profile":profile})).map_err(|e| e.to_string())?;
                        Ok(())
                    })();
                    app.ui.status = result.map(|()| format!("Applied saved look: {label}")).unwrap_or_else(|e| e);
                }
            }
        });
    });
}

fn profile_dir() -> Result<PathBuf, String> { Ok(root()?.join("Caption Profiles")) }
fn profile_params(style: &filmcraft_project::CaptionStyle, track: u64) -> Value {
    json!({"track":track,"font":style.font,"fontStyle":style.font_style,"size":style.size,
        "color":style.color,"background":style.background,"backgroundColor":style.background_color,
        "align":format!("{:?}",style.align).to_lowercase(),"anchor":format!("{:?}",style.anchor).to_lowercase(),
        "margin":style.margin,"lineSpacing":style.line_spacing,"outline":style.outline,"outlineColor":style.outline_color})
}
pub fn caption_profiles(app: &mut FilmcraftApp, ui: &mut Ui, rect: Rect) {
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(8.0)).id_salt("caption-profiles"));
    ui.heading(tl!("Caption Profiles"));
    let tracks = app.session.active_sequence().map(|q| q.caption_tracks.clone()).unwrap_or_default();
    let id = egui::Id::new("custom-profile-track");
    let mut selected = ui.data(|d| d.get_temp::<usize>(id)).unwrap_or(0).min(tracks.len().saturating_sub(1));
    if tracks.is_empty() { ui.label(tl!("Create captions first.")); return; }
    egui::ComboBox::from_id_salt(id).selected_text(&tracks[selected].name).show_ui(&mut ui, |ui| {
        for (i, t) in tracks.iter().enumerate() { ui.selectable_value(&mut selected, i, &t.name); }
    });
    ui.data_mut(|d| d.insert_temp(id, selected));
    let track = &tracks[selected];
    let Ok(dir) = profile_dir() else { ui.label("No application data directory"); return; };
    let name_id = egui::Id::new("custom-profile-name");
    let mut name = ui.data(|d| d.get_temp::<String>(name_id)).unwrap_or_default();
    ui.label(tl!("Edit the track style in Captions, then save it here."));
    ui.text_edit_singleline(&mut name);
    ui.data_mut(|d| d.insert_temp(name_id, name.clone()));
    let valid = !name.trim().is_empty() && name.len() <= 80 && name.chars().all(|c| c.is_alphanumeric() || " _-".contains(c));
    if ui.add_enabled(valid, egui::Button::new(tl!("Save current style as profile"))).clicked() {
        let result = (|| -> Result<(), String> {
            fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let bytes = serde_json::to_vec_pretty(&track.style).map_err(|e| e.to_string())?;
            let mut f = fs::OpenOptions::new().write(true).create_new(true).open(dir.join(format!("{}.json",name.trim()))).map_err(|e| e.to_string())?;
            f.write_all(&bytes).map_err(|e| e.to_string())
        })();
        app.ui.status = result.map(|()| "Caption profile saved".into()).unwrap_or_else(|e| e);
    }
    ui.separator();
    egui::ScrollArea::vertical().show(&mut ui, |ui| {
        let mut files: Vec<_> = fs::read_dir(&dir).into_iter().flatten().filter_map(Result::ok).filter(|e| e.file_type().is_ok_and(|t| t.is_file()) && e.path().extension().is_some_and(|e| e == "json")).map(|e| e.path()).collect();
        files.sort();
        for path in files {
            if ui.button(path.file_stem().unwrap_or_default().to_string_lossy().as_ref()).clicked() {
                let res = fs::read(&path).map_err(|e| e.to_string()).and_then(|b| serde_json::from_slice::<filmcraft_project::CaptionStyle>(&b).map_err(|e| e.to_string()));
                match res {
                    Ok(s) => match app.session.execute("captions.setStyle", profile_params(&s,track.id.0)) {
                        Ok(_) => app.ui.status = "Caption profile applied to track".into(),
                        Err(e) => app.ui.status = e.to_string(),
                    },
                    Err(e) => app.ui.status = e,
                }
            }
        }
    });
}
pub fn auto_captions(app: &mut FilmcraftApp, ui: &mut Ui, rect: Rect) {
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(8.0)).id_salt("auto-captions"));
    ui.heading(tl!("Automatic Captions"));
    ui.label(tl!("Local Whisper transcription of timeline audio. Creates a new editable caption track."));
    let models = app.session.execute("transcript.models", json!({})).unwrap_or_default();
    let list = models["models"].as_array().cloned().unwrap_or_default();
    let id = egui::Id::new("custom-caption-model");
    let mut model = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_else(|| models["default"].as_str().unwrap_or("whisper-base").to_owned());
    egui::ComboBox::from_id_salt(id).selected_text(&model).show_ui(&mut ui, |ui| {
        for m in &list { if let Some(m_id) = m["id"].as_str() { ui.selectable_value(&mut model, m_id.to_owned(), m["name"].as_str().unwrap_or(m_id)); } }
    });
    ui.data_mut(|d| d.insert_temp(id, model.clone()));
    let installed = list.iter().find(|m| m["id"].as_str() == Some(model.as_str())).is_some_and(|m| m["installed"].as_bool() == Some(true));
    if !installed && models["available"].as_bool() == Some(true) {
        if let Some(m) = list.iter().find(|m| m["id"].as_str() == Some(model.as_str())) {
            ui.label(format!("Model source: {} · Size: {}", m["source"], m["size"]));
        }
        if ui.button(tl!("Download selected Whisper model")).clicked() {
            match app.session.execute("transcript.downloadModel", json!({"model":model})) { Ok(_) => app.ui.status = "Model downloaded".into(), Err(e) => app.ui.status = e.to_string() }
        }
    }
    let items: Vec<_> = app.session.active_sequence().map(|q| q.audio_tracks.iter().flat_map(|t| t.items.iter()).filter(|it| it.enabled).map(|it| it.item.0).collect()).unwrap_or_default();
    let ready = (installed || app.session.transcriber.is_some()) && !items.is_empty();
    if ui.add_enabled(ready, egui::Button::new(tl!("Generate captions from timeline"))).clicked() {
        match app.session.execute("transcript.generate", json!({"items":items,"model":model})) {
            Ok(_) => match app.session.execute("transcript.createCaptions", json!({"name":"Automatic Captions"})) {
                Ok(v) => { app.ui.status = format!("Created {} captions",v["captions"]); app.ui.text_tab = "Captions".into(); }
                Err(e) => app.ui.status = e.to_string(),
            },
            Err(e) => app.ui.status = e.to_string(),
        }
    }
    ui.label(tl!("Generation and model downloads can temporarily block the editor. Edit styles in Captions; save and reuse in Profiles."));
}
#[cfg(not(target_arch = "wasm32"))]
mod conversion {
    use super::*;
    use std::sync::{Arc,Mutex};
    struct Converted { files: Vec<String>, errors: Vec<String> }
    type ResultFiles = Result<Converted,String>;
    type Task = Arc<Mutex<Option<ResultFiles>>>;
    #[derive(Clone)]
    struct Pending {
        task: Task,
        epoch: u64,
        sequence: Option<filmcraft_project::ItemId>,
        at: filmcraft_time::Tick,
    }
    #[derive(Clone, Default)]
    struct Report {
        messages: Vec<String>,
        retry: Vec<String>,
    }
    fn task_id() -> egui::Id { egui::Id::new("custom-convert-pending-v2") }
    fn report_id() -> egui::Id { egui::Id::new("custom-convert-report-v2") }

    // Process results on the UI thread even when the converter panel is closed.
    pub(super) fn poll(app: &mut FilmcraftApp, ctx: &egui::Context) {
        let Some(pending) = ctx.data(|d| d.get_temp::<Pending>(task_id())) else { return; };
        let result = match pending.task.lock() {
            Ok(mut slot) => slot.take(),
            Err(_) => Some(Err("Conversion worker failed".into())),
        };
        let Some(result) = result else {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
            return;
        };
        ctx.data_mut(|d| d.remove::<Pending>(task_id()));
        let mut report = Report::default();
        match result {
            Err(e) => report.messages.push(e),
            Ok(result) => {
                report.messages.extend(result.errors);
                if app.session.document_epoch != pending.epoch || app.session.state.active_sequence != pending.sequence {
                    report.messages.push("Project or sequence changed during conversion. Use Add converted files to current timeline to confirm the new destination.".into());
                    report.retry = result.files;
                } else if !result.files.is_empty() {
                    if pending.sequence.is_some() { app.session.set_playhead(pending.at); }
                    place(app, result.files, &mut report);
                }
            }
        }
        app.ui.status = report.messages.join("; ");
        ctx.data_mut(|d| d.insert_temp(report_id(), report));
    }

    fn place(app: &mut FilmcraftApp, files: Vec<String>, report: &mut Report) {
        if files.is_empty() { return; }
        if app.session.active_sequence().is_none() {
            // Create a sequence matching the first readable converted clip.
            let imported = match app.session.execute("file.import", json!({"paths": files})) {
                Ok(v) => v,
                Err(e) => { report.messages.push(format!("FilmCraft import failed: {e}")); report.retry.extend(files); return; }
            };
            let ids = imported["items"].as_array().cloned().unwrap_or_default();
            if let Some(errors) = imported["errors"].as_array() {
                report.messages.extend(errors.iter().map(|e| format!("FilmCraft import: {}",e.as_str().unwrap_or("Unknown error"))));
            }
            if ids.is_empty() { report.messages.push("No converted file was readable by FilmCraft.".into()); return; }
            match app.session.execute("file.newSequence", json!({"fromItems":ids})) {
                Ok(_) => report.messages.push(format!("Created timeline from {} converted file(s).",ids.len())),
                Err(e) => report.messages.push(format!("Imported into Project, but could not create timeline: {e}")),
            }
            return;
        }
        let mut count = 0;
        // One file per call so partial failures cannot hide successful placements.
        for path in files {
            match app.session.execute("edit.pasteMedia", json!({"paths":[path],"place":true,"insert":false})) {
                Ok(v) if v["clips"].as_array().is_some_and(|a| !a.is_empty()) => count += 1,
                Ok(_) => report.messages.push(format!("FilmCraft imported no timeline clips for {path}")),
                Err(e) => report.messages.push(format!("Could not add {path} to timeline: {e}")),
            }
        }
        report.messages.insert(0,format!("Added {count} converted file(s) directly to timeline."));
    }
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum ConversionMode { Automatic, PreserveAlpha }
    #[derive(Debug)]
    struct StreamProbe { format:String, codec:String, alpha:Option<bool>, tagged_alpha:bool }
    fn child(exe:&Path)->std::process::Command{
        let mut cmd=std::process::Command::new(exe);
        #[cfg(windows)]
        { use std::os::windows::process::CommandExt; cmd.creation_flags(0x08000000); }
        cmd
    }
    fn probe_exe(exe:&Path)->PathBuf{
        let name=if cfg!(windows){"ffprobe.exe"}else{"ffprobe"};
        if let Some(parent)=exe.parent().filter(|p|!p.as_os_str().is_empty()){
            let sibling=parent.join(name);
            if sibling.is_file(){return sibling;}
        }
        PathBuf::from(name)
    }
    fn probe_json(probe:&Path,args:&[&str],input:Option<&Path>)->Result<Value,String>{
        let mut cmd=child(probe);
        cmd.args(args);
        if let Some(input)=input{cmd.arg(input);}
        let out=cmd.output().map_err(|e|format!("FFprobe is required for safe alpha detection. Install the complete FFmpeg package or locate it: {e}"))?;
        if !out.status.success(){return Err(format!("FFprobe could not inspect this file: {}",String::from_utf8_lossy(&out.stderr)));}
        if out.stdout.len()>16*1024*1024{return Err("FFprobe returned an oversized media description".into());}
        serde_json::from_slice(&out.stdout).map_err(|e|format!("Invalid FFprobe response: {e}"))
    }
    fn inspect_stream(streams:&Value,formats:&Value)->Result<StreamProbe,String>{
        let stream=streams["streams"].as_array().and_then(|v|v.first()).ok_or("No video stream in source")?;
        let format=stream["pix_fmt"].as_str().unwrap_or_default().to_owned();
        let codec=stream["codec_name"].as_str().unwrap_or_default().to_owned();
        let tagged_alpha=stream["tags"].as_object().is_some_and(|tags|tags.iter().any(|(k,v)|k.eq_ignore_ascii_case("alpha_mode")&&(v.as_str()==Some("1")||v.as_u64()==Some(1))));
        let descriptor=formats["pixel_formats"].as_array().and_then(|v|v.iter().find(|p|p["name"].as_str()==Some(format.as_str())));
        let flag=descriptor.and_then(|v|v["flags"]["alpha"].as_u64()).map(|v|v!=0);
        // Indexed formats can use a transparent palette. Some formats expose an
        // alpha stream via container tags even when the primary pix_fmt is opaque.
        let palette=descriptor.and_then(|v|v["flags"]["palette"].as_u64()).unwrap_or(0)!=0;
        let alpha=if tagged_alpha||palette{Some(true)}else{flag};
        Ok(StreamProbe{format,codec,alpha,tagged_alpha})
    }
    fn probe_stream(probe:&Path,formats:&Value,path:&Path)->Result<StreamProbe,String>{
        let streams=probe_json(probe,&["-v","error","-select_streams","v:0","-show_streams","-of","json"],Some(path))?;
        inspect_stream(&streams,formats)
    }
    fn preserve(mode:ConversionMode,source:&StreamProbe)->bool{
        mode==ConversionMode::PreserveAlpha||source.alpha!=Some(false)
    }
    fn input_args(cmd:&mut std::process::Command,source:&StreamProbe,path:&str){
        cmd.args(["-nostdin","-hide_banner","-loglevel","error"]);
        if source.tagged_alpha{
            if source.codec=="vp9"{cmd.args(["-c:v","libvpx-vp9"]);}else if source.codec=="vp8"{cmd.args(["-c:v","libvpx"]);}
        }
        cmd.arg("-i").arg(path);
    }
    fn convert(exe: &Path, paths: &[String], base: &Path, mode:ConversionMode) -> ResultFiles {
        let probe=probe_exe(exe);
        let formats=probe_json(&probe,&["-v","error","-show_pixel_formats","-of","json"],None)?;
        fs::create_dir_all(base).map_err(|e| e.to_string())?;
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|e| e.to_string())?.as_nanos();
        let dir = base.join(format!("conversion-{stamp}"));
        fs::create_dir(&dir).map_err(|e| e.to_string())?;
        let mut outputs = Vec::new();
        let mut failures = Vec::new();
        for (i, path) in paths.iter().enumerate() {
            let stem = Path::new(path).file_stem().unwrap_or_default().to_string_lossy();
            let source=match probe_stream(&probe,&formats,Path::new(path)){Ok(v)=>v,Err(e)=>{failures.push(format!("{stem}: {e}"));continue;}};
            let alpha=preserve(mode,&source);
            let extension=if alpha{"mov"}else{"mp4"};
            let suffix=if alpha{"-alpha"}else{""};
            let out = dir.join(format!("{}-{stem}{suffix}.{extension}",i+1));
            // Confirm that a source advertised as alpha actually decodes an alpha
            // plane. Some codecs/container combinations silently decode only RGB/YUV.
            if source.alpha==Some(true){
                let mut check=child(exe);
                input_args(&mut check,&source,path);
                let filter=if source.format=="pal8"{"format=rgba,alphaextract"}else{"alphaextract"};
                match check.args(["-map","0:v:0","-vf",filter,"-frames:v","1","-f","null","-"]).output(){
                    Ok(r) if r.status.success()=>{},
                    _=>{failures.push(format!("{stem}: the local FFmpeg decoder cannot expose the advertised source alpha plane. Source was left unchanged."));continue;}
                }
            }
            let mut cmd = child(exe);
            cmd.arg("-n");
            input_args(&mut cmd,&source,path);
            cmd.args(["-map","0:v:0","-map","0:a:0?"]);
            if alpha{
                cmd.args(["-c:v","prores_ks","-profile:v","4","-pix_fmt","yuva444p10le","-alpha_bits","16","-c:a","pcm_s16le"]);
            }else{
                cmd.args(["-c:v","libx264","-preset","fast","-crf","18","-vf","scale=trunc(iw/2)*2:trunc(ih/2)*2","-pix_fmt","yuv420p","-c:a","aac","-b:a","192k","-movflags","+faststart"]);
            }
            let res=cmd.arg(&out).output();
            match res {
                Ok(r) if r.status.success() && out.is_file() => {
                    // Never queue an alpha conversion that lacks a decodable alpha pixel format.
                    if alpha{
                        match probe_stream(&probe,&formats,&out){
                            Ok(check) if check.codec=="prores"&&check.alpha==Some(true)=>{},
                            Ok(check)=>{let _=fs::remove_file(&out);failures.push(format!("{stem}: output has no verified ProRes alpha ({})",check.format));continue;},
                            Err(e)=>{let _=fs::remove_file(&out);failures.push(format!("{stem}: could not verify alpha output: {e}"));continue;}
                        }
                    }
                    outputs.push(out.to_string_lossy().into_owned());
                }
                Ok(r) => { let _ = fs::remove_file(&out); failures.push(format!("{stem}: {}",String::from_utf8_lossy(&r.stderr))); },
                Err(e) => { let _ = fs::remove_file(&out); failures.push(format!("{stem}: {e}")); },
            }
        }
        Ok(Converted { files: outputs, errors: failures })
    }
    #[cfg(test)]
    mod alpha_tests{
        use super::*;
        #[test]
        fn media_converter_detects_alpha_and_does_not_choose_mp4_for_unknown(){
            let formats=json!({"pixel_formats":[
                {"name":"argb","flags":{"alpha":1,"palette":0}},
                {"name":"yuv420p","flags":{"alpha":0,"palette":0}},
                {"name":"pal8","flags":{"alpha":0,"palette":1}}
            ]});
            for (fmt,tag,expected) in [("argb",false,true),("yuv420p",true,true),("pal8",false,true),("unknown",false,true),("yuv420p",false,false)]{
                let streams=json!({"streams":[{"pix_fmt":fmt,"codec_name":"qtrle","tags":{"alpha_mode":if tag{"1"}else{"0"}}}]});
                let source=inspect_stream(&streams,&formats).unwrap();
                assert_eq!(preserve(ConversionMode::Automatic,&source),expected);
                assert!(preserve(ConversionMode::PreserveAlpha,&source));
            }
        }
        #[test]
        fn media_converter_alpha_real_movie_when_ffmpeg_available(){
            let executable=Path::new(if cfg!(windows){"ffmpeg.exe"}else{"ffmpeg"});
            if child(executable).arg("-version").output().is_err(){
                assert!(std::env::var_os("JACKCRAFT_REQUIRE_FFMPEG_TEST").is_none(),"FFmpeg required by Windows build");
                return;
            }
            let dir=tempfile::tempdir().unwrap();
            let raw=dir.path().join("alpha.rgba");
            let rgba:Vec<u8>=(0..256).flat_map(|i|[220,30,90,match i%16{0..=4=>0,5..=9=>128,_=>255}]).collect();
            fs::write(&raw,&rgba).unwrap();
            let source=dir.path().join("graphics.mov");
            let status=child(executable).args(["-v","error","-y","-f","rawvideo","-pix_fmt","rgba","-s","16x16","-r","24","-i"]).arg(&raw).args(["-c:v","qtrle","-pix_fmt","argb"]).arg(&source).status().unwrap();
            assert!(status.success());
            let r=convert(executable,&[source.to_string_lossy().into_owned()],&dir.path().join("converted"),ConversionMode::Automatic).unwrap();
            assert!(r.errors.is_empty(),"{:?}",r.errors);assert_eq!(r.files.len(),1);
            assert!(r.files[0].ends_with("-alpha.mov"));
            let bytes=fs::read(&r.files[0]).unwrap();
            let movie=filmcraft_codecs::open_bytes("graphics.mov",bytes.into()).unwrap();
            assert!(movie.info().video.as_ref().unwrap().has_alpha);
            let f=movie.video_frame(filmcraft_media::FrameRequest::full(filmcraft_time::Tick::ZERO)).unwrap();
            let pixels=f.to_rgba8();
            assert!(pixels[3]<=2);
            assert!(pixels[7*4+3].abs_diff(128)<=3);
            assert!(pixels[12*4+3]>=253);
        }
    }
    pub(super) fn show(app: &mut FilmcraftApp, ui: &mut Ui, rect: Rect) {
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(8.0)).id_salt("media-converter"));
        ui.heading(tl!("Media Converter"));
        ui.label(tl!("Automatically preserve transparency in ProRes 4444 MOV; opaque footage uses H.264 MP4. Original files are never overwritten."));
        let Ok(base) = root() else { ui.label("No application data directory"); return; };
        let config = base.join("ffmpeg-path.txt");
        let exe = fs::read_to_string(&config).ok().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "ffmpeg".into());
        ui.label(format!("FFmpeg: {exe}"));
        if ui.button(tl!("Locate FFmpeg…")).clicked() {
            app.pick_ui(FileDialog::open_file("FFmpeg", &["exe"]), move |app, paths| {
                if let Some(p) = paths.first() {
                    let r = fs::create_dir_all(config.parent().unwrap_or(Path::new("."))).and_then(|()| fs::write(&config,p));
                    if let Err(e) = r { app.ui.status = e.to_string(); }
                }
            });
        }
        let busy = ui.ctx().data(|d| d.get_temp::<Pending>(task_id()).is_some());
        let mode_id=egui::Id::new("jackcraft-converter-force-alpha");
        let mut force_alpha=ui.ctx().data(|d|d.get_temp::<bool>(mode_id)).unwrap_or(false);
        ui.add_enabled(!busy,egui::Checkbox::new(&mut force_alpha,tl!("Always use ProRes 4444 (preserve alpha channel)")));
        ui.ctx().data_mut(|d|d.insert_temp(mode_id,force_alpha));
        let mode=if force_alpha{ConversionMode::PreserveAlpha}else{ConversionMode::Automatic};
        if busy { ui.label(tl!("Converting… files will be added to the timeline automatically.")); }
        if let Some(mut report) = ui.ctx().data(|d| d.get_temp::<Report>(report_id())) {
            for message in &report.messages { ui.label(message); }
            if !busy && !report.retry.is_empty() && ui.button(tl!("Add converted files to current timeline")).clicked() {
                let files = std::mem::take(&mut report.retry);
                place(app, files, &mut report);
                app.ui.status = report.messages.join("; ");
                ui.ctx().data_mut(|d| d.insert_temp(report_id(), report));
            }
        }
        if ui.add_enabled(!busy, egui::Button::new(tl!("Choose media to convert…"))).clicked() {
            let ctx = ui.ctx().clone();
            app.pick_ui(FileDialog::open_files(&["*"]), move |app, paths| {
                if paths.is_empty() { return; }
                let task: Task = Arc::new(Mutex::new(None));
                let pending = Pending { task: task.clone(), epoch: app.session.document_epoch,
                    sequence: app.session.state.active_sequence, at: app.session.playhead() };
                ctx.data_mut(|d| { d.remove::<Report>(report_id()); d.insert_temp(task_id(),pending); });
                std::thread::spawn(move || {
                    let result = convert(Path::new(&exe),&paths,&base.join("Converted Media"),mode);
                    if let Ok(mut slot) = task.lock() { *slot = Some(result); }
                    ctx.request_repaint();
                });
            });
        }
        ui.label(tl!("Converted files are placed at the original playhead on free tracks. If no timeline exists, a new one is created."));
        ui.label(tl!("Requires FFmpeg and FFprobe installed locally. Transparency must already exist in the source; a previously flattened MP4 cannot restore it. HDR tone mapping is not yet supported; check converted colours."));
    }
}
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn poll_converter(app: &mut FilmcraftApp, ctx: &egui::Context) { conversion::poll(app, ctx); }
pub fn converter_panel(app: &mut FilmcraftApp, ui: &mut Ui, rect: Rect) {
    #[cfg(not(target_arch = "wasm32"))] conversion::show(app, ui, rect);
    #[cfg(target_arch = "wasm32")] crate::dock::placeholder(ui, rect, &app.tokens, "Desktop only");
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_lut_is_not_added() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("broken.cube");
        fs::write(&path, "not a LUT").unwrap();
        let library = temp.path().join("library");
        assert!(store_lut(&library, &path).is_err());
        assert!(entries(&library).is_empty());
    }
    #[test]
    fn caption_profile_preserves_track_style() {
        let mut style = filmcraft_project::CaptionStyle::default();
        style.font = "Custom font".into();
        style.size = 72.0;
        style.anchor = filmcraft_project::CaptionAnchor::Middle;
        let roundtrip: filmcraft_project::CaptionStyle = serde_json::from_str(&serde_json::to_string(&style).unwrap()).unwrap();
        assert_eq!(style, roundtrip);
        let params = profile_params(&roundtrip, 42);
        assert_eq!(params["track"], json!(42));
        assert_eq!(params["font"], json!("Custom font"));
        assert_eq!(params["size"], json!(72.0));
        assert_eq!(params["anchor"], json!("middle"));
    }
    #[test]
    fn library_deduplicates_without_overwriting() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("library");
        let a = temp.path().join("first.cube");
        let b = temp.path().join("second.cube");
        let text = "LUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n";
        fs::write(&a,text).unwrap();
        fs::write(&b,text).unwrap();
        assert!(store_lut(&dir,&a).unwrap());
        assert!(!store_lut(&dir,&b).unwrap());
        fs::write(&a,text.replace("1 1 1","0.9 1 1")).unwrap();
        assert!(store_lut(&dir,&a).unwrap());
        assert_eq!(entries(&dir).len(),2);
        assert_eq!(fs::read_to_string(dir.join("first.cube")).unwrap(),text);
        fs::remove_file(&a).unwrap();
        assert_eq!(entries(&dir).len(),2);
    }
}
