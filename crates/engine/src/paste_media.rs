//! Paste media from the system clipboard (#611). The desktop app reads the clipboard: copied files
//! paste by path, and an image is first saved by [`save_pasted_image`] as `Pasted Image <n>.png`
//! where voice-over takes and narrations go (Scratch Disks ▸ Captured Audio and Video, else next
//! to the project).
//!
//! `edit.pasteMedia` imports the files and puts them on the Timeline at the playhead, end to end,
//! without overwriting anything: each clip goes on the first free track from the targeted one
//! outward (up for video, down for audio), and a track is added when every track is busy there.
//! With `insert` they are inserted on the targeted tracks instead, as Paste Insert does.

use filmcraft_project::{BinId, ClipId, ItemId, TrackId, TrackKind};
use filmcraft_time::Tick;
use serde_json::{Value, json};

use crate::commands::{CommandSpec, always, bad, bool_p, u64_p};
use crate::{EngineError, Result, Session};

/// Write a pasted image (PNG bytes) to a new `Pasted Image <n>.png`; returns its path.
pub fn save_pasted_image(s: &mut Session, png: &[u8]) -> Result<String> {
    let dir = crate::voiceover::media_dir(s, &Value::Null, "Pasted Images")?;
    let names: std::collections::HashSet<String> = s.project.items.values().map(|i| i.name.clone()).collect();
    // bounded like voiceover::unique_wav_path: `file_size` is a filesystem call per try
    let path = (1..=99_999u32)
        .map(|k| format!("Pasted Image {k}.png"))
        .map(|file| (std::path::Path::new(&dir).join(&file).to_string_lossy().into_owned(), file))
        .find(|(path, file)| !names.contains(file) && s.services.file_size(path).is_err())
        .map(|(path, _)| path)
        .ok_or_else(|| EngineError::Other(format!("{dir}: no free file name for \"Pasted Image <n>.png\"")))?;
    if !cfg!(target_arch = "wasm32") {
        std::fs::create_dir_all(&dir).map_err(|e| EngineError::Other(format!("{dir}: {e}")))?;
    }
    s.services.write_file(&path, png).map_err(|e| EngineError::Other(format!("{path}: {e}")))?;
    Ok(path)
}

fn paste_media(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "edit.pasteMedia";
    let paths: Vec<String> =
        p.get("paths").and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default();
    if paths.is_empty() {
        return Err(bad(cmd, "need `paths`"));
    }
    let place = bool_p(p, "place").unwrap_or(true);
    if place && s.active_sequence().is_none() {
        return Err(EngineError::NoSequence);
    }
    let insert = bool_p(p, "insert").unwrap_or(false);
    let n0 = s.history.undo.len();
    let r = import_and_place(s, &paths, u64_p(p, "bin").map(BinId), place, insert);
    crate::clip_ops::collapse_history(s, n0, if insert { "Paste Insert" } else { "Paste" });
    r
}

fn import_and_place(s: &mut Session, paths: &[String], bin: Option<BinId>, place: bool, insert: bool) -> Result<Value> {
    let mut import = json!({"paths": paths});
    if let Some(b) = bin {
        import["bin"] = json!(b.0);
    }
    let imported = s.execute("file.import", import)?;
    let items: Vec<ItemId> = imported["items"].as_array().map(|a| a.iter().filter_map(Value::as_u64).map(ItemId).collect()).unwrap_or_default();
    if !place {
        return Ok(json!({"items": items.iter().map(|i| i.0).collect::<Vec<_>>(), "clips": []}));
    }
    let mut at = s.playhead();
    let mut clips: Vec<ClipId> = Vec::new();
    for item in &items {
        let Some(pi) = s.project.item(*item) else { continue };
        let (dur, video, audio) = (crate::commands::full_duration(s, pi), pi.has_video(), pi.has_audio());
        let mut params = json!({"item": item.0, "time": at.0, "insert": insert});
        if !insert {
            if video {
                params["track"] = json!(free_track(s, TrackKind::Video, at, at + dur)?.0);
            }
            if audio {
                params["audioTrack"] = json!(free_track(s, TrackKind::Audio, at, at + dur)?.0);
            }
        }
        let placed = s.execute("timeline.place", params)?;
        let ids: Vec<ClipId> = placed["clips"].as_array().map(|a| a.iter().filter_map(Value::as_u64).map(ClipId).collect()).unwrap_or_default();
        let seq = s.active_sequence().ok_or(EngineError::NoSequence)?;
        at = ids.iter().filter_map(|c| seq.find_item(*c)).map(|(_, it)| it.end()).max().unwrap_or(at + dur);
        clips.extend(ids);
    }
    // the playhead goes to the end of what was pasted, as after Paste
    s.set_playhead(at);
    s.state.selection = clips.clone();
    Ok(json!({"items": items.iter().map(|i| i.0).collect::<Vec<_>>(), "clips": clips.iter().map(|c| c.0).collect::<Vec<_>>()}))
}

/// The first unlocked track of `kind` from the targeted one outward with nothing in `start..end`.
/// When every track is busy there, a new one is added (on top for video, at the bottom for audio).
fn free_track(s: &mut Session, kind: TrackKind, start: Tick, end: Tick) -> Result<TrackId> {
    let seq = s.active_sequence().ok_or(EngineError::NoSequence)?;
    let tg = s.targeting();
    let (tracks, dest) = match kind {
        TrackKind::Video => (&seq.video_tracks, tg.video_dest),
        TrackKind::Audio => (&seq.audio_tracks, tg.audio_dest),
    };
    let from = dest.and_then(|d| tracks.iter().position(|t| t.id == d)).unwrap_or(0);
    let free = tracks.iter().skip(from).find(|t| !t.locked && !t.items.iter().any(|i| i.start < end && i.end() > start)).map(|t| t.id);
    if let Some(t) = free {
        return Ok(t);
    }
    let (params, key) = match kind {
        TrackKind::Video => (json!({"video": 1}), "video"),
        TrackKind::Audio => (json!({"video": 0, "audio": 1}), "audio"),
    };
    let added = s.execute("sequence.addTracks", params)?;
    added[key][0].as_u64().map(TrackId).ok_or_else(|| EngineError::Other("no track was added".into()))
}

/// Import rendered HUD sections at their native rates and put them back-to-back on a
/// dedicated overlay track. One undo step; the selection is grouped for moving together.
fn add_hud(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "custom.addHud";
    let sections = p["sections"].as_array().filter(|v| !v.is_empty() && v.len() <= 3).ok_or_else(|| bad(cmd, "need 1–3 HUD sections"))?;
    if s.active_sequence().is_none() { return Err(EngineError::NoSequence); }
    let time = p.get("time").and_then(Value::as_i64).map(Tick).unwrap_or(s.playhead());
    s.edit_group("Add HUD to Timeline", |s| {
        let mut items = Vec::new();
        for section in sections {
            let path = section["path"].as_str().ok_or_else(|| bad(cmd, "need section path"))?;
            let fps = section["fps"].as_u64().ok_or_else(|| bad(cmd, "need HUD source rate"))?;
            let id = match fps {
                0 => {
                    let r = s.execute("file.import", json!({"paths":[path]}))?;
                    ItemId(r["items"][0].as_u64().ok_or_else(|| bad(cmd, "still import failed"))?)
                }
                1 | 30 => {
                    let (id, count, missing) = crate::commands::import_image_sequence_at_rate(s, path, None, filmcraft_time::FrameRate::new(fps as i64, 1))?;
                    if count == 0 || !missing.is_empty() { return Err(bad(cmd, "HUD frames are incomplete")); }
                    id
                }
                _ => return Err(bad(cmd, "unsupported HUD source rate")),
            };
            if !s.project.item(id).is_some_and(|i| i.has_video() && !i.has_audio()) {
                return Err(bad(cmd, "HUD section must be video-only"));
            }
            items.push(id.0);
        }
        let placed = s.execute("timeline.place", json!({"items": items, "track":"new", "time":time.0, "audio":false, "insert":false}))?;
        let clips = placed["clips"].as_array().ok_or_else(|| bad(cmd, "HUD placement failed"))?;
        if clips.len() != items.len() { return Err(bad(cmd, "HUD placement incomplete")); }
        s.execute("timeline.select", json!({"clips":clips}))?;
        if clips.len() > 1 { s.execute("clip.group", json!({}))?; }
        Ok(json!({"items":items,"clips":clips}))
    })
}

pub(crate) fn commands() -> Vec<CommandSpec> {
    vec![CommandSpec {
        id: "custom.addHud",
        label: "Add HUD to Timeline",
        menu: &[],
        shortcut: None,
        params: r#"{"sections":[{"path":str,"fps":0|1|30}],"time":ticks?}"#,
        enabled: always,
        run: add_hud,
        journal: true,
        named: crate::commands::NamedKeys::NONE,
    }, CommandSpec {
        id: "edit.pasteMedia",
        label: "Paste Media",
        menu: &[],
        shortcut: None,
        params: r#"{"paths":[str],"insert":bool?,"place":bool=true,"bin":binId?}"#,
        enabled: always,
        run: paste_media,
        journal: true,
        named: crate::commands::NamedKeys::NONE,
    }]
}
