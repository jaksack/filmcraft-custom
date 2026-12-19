//! An edit-only clipboard, independent of the timeline's media clipboard.
//! A paste replaces the complete effect stack instead of accumulating effects.
use std::sync::Arc;

use filmcraft_project::{ClipId, ItemKind, TrackItem, TrackKind};
use filmcraft_time::Tick;
use serde_json::{Value, json};

use super::common::retime_effect;
use crate::commands::{target_clips_p, with_links};
use crate::{EngineError, Result, Session};

#[derive(Clone, Debug)]
pub struct EditSettingsClipboard {
    epoch: u64,
    clips: Vec<(TrackKind, TrackItem)>,
}

impl Session {
    /// The copied source name, available only within the project that supplied it.
    pub fn copied_edit_settings_name(&self) -> Option<&str> {
        self.state.edit_settings_clipboard.as_ref().filter(|c| c.epoch == self.document_epoch)?.clips.first().map(|(_, i)| i.name.as_str())
    }

    /// In a selection consisting of a single video-only group, the clicked member is the
    /// first selected clip. This lets the timeline make another member the source without
    /// ungrouping the clips or changing which clips are selected for moving or pasting.
    pub fn grouped_edit_settings_source(&self) -> Option<ClipId> {
        grouped_video_source(self, &self.state.selection)
    }
}

fn clipboard(s: &Session) -> std::result::Result<&EditSettingsClipboard, String> {
    s.state.edit_settings_clipboard.as_deref().filter(|c| c.epoch == s.document_epoch).ok_or_else(|| "Copy edit settings from a clip first".into())
}

fn supported(s: &Session, i: &TrackItem) -> bool {
    i.graphic.is_none()
        && i.multicam.is_none()
        && s.project
            .item(i.item)
            .is_some_and(|item| matches!(item.kind, ItemKind::Media(_) | ItemKind::Subclip { .. } | ItemKind::Sequence(_) | ItemKind::AdjustmentLayer { .. }))
}

/// A deliberately narrow exception to the single-source rule: HUD exports and grouped
/// adjustment layers are video-only. A selection spanning unrelated groups, or containing
/// audio, still follows the original linked-source validation.
fn grouped_video_source(s: &Session, selection: &[ClipId]) -> Option<ClipId> {
    if selection.len() < 2 {
        return None;
    }
    let q = s.active_sequence()?;
    let first = *selection.first()?;
    let group = q.find_item(first)?.1.group?;
    selection
        .iter()
        .all(|id| {
            q.find_item(*id)
                .is_some_and(|(tid, it)| it.group == Some(group) && q.track(tid).is_some_and(|t| t.kind == TrackKind::Video) && supported(s, it))
        })
        .then_some(first)
}

fn sources<'a>(s: &'a Session, selection: &[ClipId]) -> std::result::Result<Vec<(TrackKind, &'a TrackItem)>, String> {
    let q = s.active_sequence().ok_or("No sequence is open")?;
    // Clicking a member puts it first in the selection; the other members are destinations,
    // not additional sources. Keep their group unchanged and copy just the chosen effect stack.
    if let Some(anchor) = grouped_video_source(s, selection) {
        let (_, source) = q.find_item(anchor).ok_or("The selected clip no longer exists")?;
        return Ok(vec![(TrackKind::Video, source)]);
    }
    // Track order, video first, then audio. A linked picture/sound selection is one source.
    let clips: Vec<_> = q
        .video_tracks
        .iter()
        .chain(&q.audio_tracks)
        .flat_map(|t| t.items.iter().filter(move |i| selection.contains(&i.id)).map(move |i| (t.kind, i)))
        .collect();
    let first = clips.first().ok_or("Select a timeline clip to copy")?.1;
    if clips.iter().any(|(_, i)| !supported(s, i)) {
        return Err("Select footage, audio or an adjustment layer rather than a graphic or multicamera clip".into());
    }
    if clips.iter().any(|(_, i)| i.id != first.id && (first.link.is_none() || i.link != first.link))
        || clips.iter().filter(|(k, _)| *k == TrackKind::Video).count() > 1
    {
        return Err("Select one source clip (and its linked audio) to copy".into());
    }
    Ok(clips)
}

fn targets(s: &Session, p: &Value, command: &str) -> Result<Vec<ClipId>> {
    // A user's timeline selection already includes linked partners, except when deliberately
    // isolated with Alt-click. Explicit automation targets respect the linked-selection toggle.
    Ok(match target_clips_p(s, p, command)? {
        Some(ids) => with_links(s, &ids),
        None => s.state.selection.clone(),
    })
}

pub(super) fn can_copy(s: &Session) -> std::result::Result<(), String> {
    sources(s, &s.state.selection).map(|_| ())
}

pub(super) fn copy(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = targets(s, p, "edit.copyEditSettings")?;
    let clips: Vec<_> = sources(s, &ids).map_err(EngineError::Other)?.into_iter().map(|(k, i)| (k, i.clone())).collect();
    let n = clips.len();
    let name = clips.first().map(|(_, i)| i.name.clone()).unwrap_or_default();
    s.state.edit_settings_clipboard = Some(Arc::new(EditSettingsClipboard { epoch: s.document_epoch, clips }));
    s.toast("Edit settings copied");
    Ok(json!({"source": name, "clips": n}))
}

fn matching_source<'a>(c: &'a EditSettingsClipboard, kind: TrackKind, dst: &TrackItem) -> std::result::Result<Option<&'a TrackItem>, String> {
    let mut matches = c.clips.iter().filter(|(k, _)| *k == kind).map(|(_, i)| i);
    let Some(first) = matches.next() else { return Ok(None) };
    if matches.next().is_none() {
        return Ok(Some(first));
    }
    // Multi-stream audio: do not arbitrarily apply another microphone's settings.
    let mut exact = c.clips.iter().filter(|(k, i)| *k == kind && i.audio_stream == dst.audio_stream && i.source_channels == dst.source_channels);
    let found = exact.next().map(|(_, i)| i);
    if found.is_none() || exact.next().is_some() {
        return Err("The destination audio streams do not match the copied clip. Select an individual audio clip to copy its settings.".into());
    }
    Ok(found)
}

/// The whole plan is validated before writing any destination. Unmatched media types are left
/// alone, e.g. a video-only source does not reset the audio of a destination.
fn plan<'a>(s: &'a Session, selection: &[ClipId]) -> std::result::Result<(Vec<(ClipId, &'a TrackItem)>, usize), String> {
    let c = clipboard(s)?;
    let q = s.active_sequence().ok_or("No sequence is open")?;
    let mut result = Vec::new();
    let mut unmatched = 0;
    for id in selection {
        if c.clips.iter().any(|(_, i)| i.id == *id) || result.iter().any(|(i, _)| i == id) {
            continue;
        }
        let (tid, dst) = q.find_item(*id).ok_or("The selected clip no longer exists")?;
        let track = q.track(tid).ok_or("The selected track no longer exists")?;
        let Some(src) = matching_source(c, track.kind, dst)? else {
            unmatched += 1;
            continue;
        };
        if !supported(s, dst) {
            return Err("Edit settings cannot be pasted onto a graphic or multicamera clip".into());
        }
        if track.locked {
            return Err("Unlock the destination track (including linked audio) before pasting edit settings".into());
        }
        result.push((*id, src));
    }
    if result.is_empty() {
        return Err("Select another compatible timeline clip to paste the settings onto".into());
    }
    Ok((result, unmatched))
}

pub(super) fn can_paste(s: &Session) -> std::result::Result<(), String> {
    plan(s, &s.state.selection).map(|_| ())
}

pub(super) fn can_clear(s: &Session) -> std::result::Result<(), String> {
    clipboard(s).map(|_| ())
}

pub(super) fn clear(s: &mut Session, _: &Value) -> Result<Value> {
    s.state.edit_settings_clipboard = None;
    Ok(json!({}))
}

/// Replace the adjustable settings but keep the destination's source, source In, timeline span,
/// identity, links, channels, markers and label. Speed is transferred without moving other clips:
/// if this would need media beyond the available source range, reject the whole paste.
fn apply(src: &TrackItem, dst: &mut TrackItem, media_start: Tick, limit: Option<Tick>) -> Result<()> {
    if !src.speed.is_finite() || src.speed <= 0.0 {
        return Err(EngineError::Other("The copied playback speed is invalid".into()));
    }
    let media_len = (dst.duration.0 as f64 * src.speed).round();
    let end = dst.source_in.0.checked_add(media_len as i64).filter(|n| *n <= Tick::MAX.0);
    if media_len < 1.0 || media_len > Tick::MAX.0 as f64 || end.is_none_or(|end| limit.is_some_and(|limit| Tick(end) > limit && Tick(end) > dst.source_out())) {
        return Err(EngineError::Other(format!("Not enough source footage to paste the copied playback speed onto {}", dst.name)));
    }
    dst.speed = src.speed;
    dst.reverse = src.reverse;
    dst.enabled = src.enabled;
    dst.scale_to_frame = src.scale_to_frame;
    dst.gain_db = src.gain_db;
    dst.essential = src.essential.clone();
    dst.time_interpolation = src.time_interpolation;
    dst.maintain_pitch = src.maintain_pitch;
    dst.hold_filters = src.hold_filters;
    dst.field_options = src.field_options;
    // Hold the corresponding media frame in the new clip, rather than a timestamp in unrelated footage.
    dst.frame_hold = src.frame_hold.map(|h| {
        let span = (src.source_out() - src.source_in).0.max(1) as f64;
        let rel = (h - src.source_in).0 as f64 / span;
        dst.source_in + Tick((rel * (dst.source_out() - dst.source_in).0 as f64).round() as i64)
    });
    if dst.frame_hold.is_some_and(|h| h < media_start || limit.is_some_and(|end| h >= end)) {
        return Err(EngineError::Other(format!("The copied frame hold is outside the source footage of {}", dst.name)));
    }
    dst.effects = src.effects.clone();
    // Keyframes (including mask animation) are in media time. Fit the animation to the new clip,
    // keeping parameters, interpolation, enabled flags and LUT references intact.
    let range = dst.clone();
    for e in &mut dst.effects {
        retime_effect(e, src, &range, true);
    }
    Ok(())
}

pub(super) fn paste(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = targets(s, p, "edit.pasteEditSettings")?;
    let (planned, unmatched) = plan(s, &ids).map_err(EngineError::Other)?;
    let count = planned.len();
    let q = s.active_sequence().ok_or(EngineError::NoSequence)?;
    let mut replacements = Vec::new();
    for (id, src) in planned {
        let (_, before) = q.find_item(id).ok_or_else(|| EngineError::Other("Destination clip no longer exists".into()))?;
        let mut dst = before.clone();
        apply(src, &mut dst, crate::media_start(&s.project, before.item), crate::media_duration(&s.project, &s.media, before.item))?;
        if dst != *before {
            replacements.push((id, dst));
        }
    }
    let changed = replacements.len();
    if changed > 0 {
        s.edit_sequence("Paste Edit Settings", |q, _, state| {
            for (id, replacement) in replacements {
                let (_, dst) = q.find_item_mut(id).ok_or_else(|| EngineError::Other("Destination clip no longer exists".into()))?;
                *dst = replacement;
            }
            // An effect selection can refer to an effect that the replaced stack no longer has.
            state.selected_effect = None;
            state.selected_mask = None;
            Ok(())
        })?;
    }
    if unmatched > 0 {
        s.toast("Edit settings pasted; unmatched audio or video was left unchanged");
    } else if changed == 0 {
        s.toast("The selected clips already match the copied edit settings");
    } else {
        s.toast("Edit settings pasted");
    }
    Ok(json!({"clips": count, "changed": changed, "unmatched": unmatched}))
}


// Content Studio profiles are portable user-created recipes, independent of the
// transient copy/paste clipboard. A graded clip uses the existing embedded LUT
// profile, so no project-local LUT reference is applied to another project.
pub(super) fn capture_content_profile(s: &mut Session, _: &Value) -> Result<Value> {
    let q = s.active_sequence().ok_or(EngineError::NoSequence)?;
    let settings = q.settings.clone();
    let caption = q.caption_tracks.first().map(|t| t.style.clone());
    let source: Vec<_> = sources(s, &s.state.selection).map_err(EngineError::Other)?
        .into_iter().map(|(kind, item)| (kind, item.clone())).collect();
    let video = source.iter().find(|(kind, _)| *kind == TrackKind::Video).map(|(_, it)| it.clone());
    let audio = source.iter().find(|(kind, _)| *kind == TrackKind::Audio).map(|(_, it)| it.clone());
    let grade = if let Some(it) = &video {
        if it.effects.iter().any(|e| e.effect == "lumetri") {
            s.execute("lumetri.captureProfile", json!({"clip":it.id.0}))?
        } else { Value::Null }
    } else { Value::Null };
    let video = video.map(|mut it| {
        it.effects.retain(|e| e.effect != "lumetri");
        it
    });
    Ok(json!({"version":1,"width":settings.width,"height":settings.height,
        "fps":settings.frame_rate.num as f64 / settings.frame_rate.den as f64,
        "video":video,"audio":audio,"grade":grade,"captionStyle":caption,"fill":true,
        "captions":false,"removePauses":false,"model":"whisper-base","bitrateKbps":18000}))
}

/// Create a separate, editable sequence from a local authorised source. Import,
/// sequence creation and profile application roll back together on failure.
/// Caption recognition is intentionally a follow-up: a missing model never
/// discards footage or reports captions that weren't made.
pub(super) fn prepare_content(s: &mut Session, p: &Value) -> Result<Value> {
    let path = p["path"].as_str().filter(|v| !v.is_empty()).ok_or_else(|| EngineError::Other("Choose a local video file".into()))?;
    let name = p["name"].as_str().filter(|v| !v.trim().is_empty()).unwrap_or("Content clip");
    let profile = &p["profile"];
    if profile["version"].as_u64() != Some(1) { return Err(EngineError::Other("Unsupported content profile".into())); }
    let width = profile["width"].as_u64().filter(|v| (16..=8192).contains(v)).ok_or_else(|| EngineError::Other("Invalid profile width".into()))?;
    let height = profile["height"].as_u64().filter(|v| (16..=8192).contains(v)).ok_or_else(|| EngineError::Other("Invalid profile height".into()))?;
    let fps = profile["fps"].as_f64().filter(|v| v.is_finite() && (1.0..=120.0).contains(v)).ok_or_else(|| EngineError::Other("Invalid profile frame rate".into()))?;
    let read_track = |key: &str| -> Result<Option<TrackItem>> {
        if profile[key].is_null() { Ok(None) } else {
            serde_json::from_value(profile[key].clone()).map(Some).map_err(|e| EngineError::Other(format!("Invalid {key} profile: {e}")))
        }
    };
    let video = read_track("video")?;
    let audio = read_track("audio")?;
    let style: Option<filmcraft_project::CaptionStyle> = if profile["captionStyle"].is_null() { None } else {
        Some(serde_json::from_value(profile["captionStyle"].clone()).map_err(|e| EngineError::Other(e.to_string()))?)
    };
    let start = p["startSeconds"].as_f64().unwrap_or(0.0);
    let end = p["endSeconds"].as_f64();
    if !start.is_finite() || start < 0.0 || end.is_some_and(|e| !e.is_finite() || e <= start) {
        return Err(EngineError::Other("Invalid highlight range".into()));
    }
    let (item, sequence) = s.edit_group("Prepare Content Clip", |s| {
        let imported = s.execute("file.import", json!({"paths":[path]}))?;
        let item = imported["items"].as_array().and_then(|v| v.first()).and_then(Value::as_u64)
            .ok_or_else(|| EngineError::Other("Could not import this video".into()))?;
        let item_id = filmcraft_project::ItemId(item);
        let pi = s.project.item(item_id).ok_or_else(|| EngineError::Other("Imported item is unavailable".into()))?;
        if !pi.has_video() { return Err(EngineError::Other("Choose a video source".into())); }
        let has_audio = pi.has_audio();
        let duration = pi.duration();
        let base = crate::media_start(&s.project, item_id);
        let start_tick = Tick::from_seconds_f64(start);
        let end_tick = end.map(Tick::from_seconds_f64).unwrap_or(duration);
        if start_tick >= end_tick || end_tick > duration {
            return Err(EngineError::Other("Highlight range is outside the video".into()));
        }
        let seq = s.execute("file.newSequence", json!({"name":name,"width":width,"height":height,"fps":fps,"video":3,"audio":3}))?;
        let sequence = seq["sequence"].as_u64().ok_or(EngineError::NoSequence)?;
        s.execute("timeline.place", json!({"item":item,"track":"V1","audioTrack":"A1","audio":has_audio,
            "time":0,"sourceIn":(base + start_tick).0,"duration":(end_tick-start_tick).0}))?;
        let q = s.active_sequence().ok_or(EngineError::NoSequence)?;
        let clips: Vec<_> = q.all_tracks().flat_map(|t| t.items.iter().map(move |i| (t.kind, i.id))).collect();
        let picture: Vec<_> = clips.iter().filter(|(k, _)| *k == TrackKind::Video).map(|(_, id)| id.0).collect();
        if picture.is_empty() { return Err(EngineError::Other("No video was placed".into())); }
        if video.is_none() {
            s.execute(if profile["fill"].as_bool().unwrap_or(true) {"clip.fillFrame"} else {"clip.fitToFrame"}, json!({"clips":picture}))?;
        }
        let mut replacements = Vec::new();
        let q = s.active_sequence().ok_or(EngineError::NoSequence)?;
        for (kind, id) in clips {
            let src = if kind == TrackKind::Video { video.as_ref() } else { audio.as_ref() };
            if let Some(src) = src {
                let (_, before) = q.find_item(id).ok_or_else(|| EngineError::Other("Prepared clip is unavailable".into()))?;
                let mut dst = before.clone();
                apply(src, &mut dst, crate::media_start(&s.project, before.item), crate::media_duration(&s.project, &s.media, before.item))?;
                replacements.push((id, dst));
            }
        }
        if !replacements.is_empty() {
            s.edit_sequence("Apply Content Profile", |q, _, _| {
                for (id, dst) in replacements {
                    let (_, it) = q.find_item_mut(id).ok_or_else(|| EngineError::Other("Prepared clip is unavailable".into()))?;
                    *it = dst;
                }
                Ok(())
            })?;
        }
        if !profile["grade"].is_null() {
            s.execute("lumetri.applyProfile", json!({"clips":picture,"profile":profile["grade"]}))?;
        }
        Ok((item, sequence))
    })?;
    let mut warning = String::new();
    let mut captions = false;
    let make_captions = profile["captions"].as_bool().unwrap_or(false);
    let remove_pauses = profile["removePauses"].as_bool().unwrap_or(false);
    if make_captions || remove_pauses {
        let model = profile["model"].as_str().unwrap_or("whisper-base");
        let result = s.execute("transcript.generate", json!({"items":[item],"model":model}))
            .and_then(|_| {
                if remove_pauses {
                    s.execute("transcript.removePauses", json!({"minSeconds":1.0,"keepSeconds":0.15}))?;
                }
                if make_captions {
                    s.execute("transcript.createCaptions", json!({"name":"Content Captions"}))
                } else { Ok(Value::Null) }
            });
        match result {
            Ok(v) => {
                captions = v["captions"].as_u64().unwrap_or_default() > 0;
                if make_captions && !captions {
                    warning = "Timeline prepared; no speech captions were found".into();
                }
                if captions && let Some(style) = style {
                    if let Err(e) = s.edit_sequence("Apply Content Caption Style", |q, _, _| {
                        if let Some(track) = q.caption_tracks.first_mut() { track.style = style; }
                        Ok(())
                    }) { warning = e.to_string(); }
                }
            }
            Err(e) => warning = format!("Timeline prepared; speech processing could not finish: {e}"),
        }
    }
    Ok(json!({"sequence":sequence,"item":item,"captionsCreated":captions,"warning":warning}))
}

#[cfg(test)]
mod content_studio_tests {
    use super::*;

    #[test]
    fn content_studio_builds_editable_sequence_and_rejects_bad_range() {
        let dir = crate::media_test_util::tmp_dir("content-studio");
        let file = dir.join("capture.mov");
        crate::media_test_util::make_movie(&file, filmcraft_media::DemoScene::Dunes, 64, 36, 24);
        let mut session = Session::default();
        let profile = json!({"version":1,"width":360,"height":640,"fps":24.0,"fill":true,"captions":false});
        let request = json!({"path":file.to_string_lossy(),"profile":profile,"name":"Review clip","startSeconds":0.25,"endSeconds":0.75});
        let r = session.execute("content.prepareClip", request.clone()).unwrap();
        assert!(r["sequence"].as_u64().is_some());
        assert_eq!(r["captionsCreated"], false);
        let q = session.active_sequence().unwrap();
        assert_eq!((q.settings.width,q.settings.height),(360,640));
        let video = &q.video_tracks[0].items[0];
        let audio = &q.audio_tracks[0].items[0];
        assert_eq!(video.source_in, Tick::from_seconds_f64(0.25));
        assert_eq!(video.duration, Tick::from_seconds_f64(0.5));
        assert_eq!(video.link, audio.link);
        assert_eq!(audio.start, video.start);
        assert!(video.link.is_some());
        let before = session.project.to_json();
        let mut invalid = request;
        invalid["endSeconds"] = json!(3000.0);
        assert!(session.execute("content.prepareClip", invalid).is_err());
        assert_eq!(session.project.to_json(), before);
        drop(session);
        let _ = std::fs::remove_dir_all(dir);
    }
}
