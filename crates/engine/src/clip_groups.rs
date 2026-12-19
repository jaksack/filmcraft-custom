//! Named, sequence-local clip groups and non-destructive same-track transfers.
use std::collections::{BTreeMap, BTreeSet, VecDeque};

use filmcraft_project::{ClipId, ItemId, Sequence, TrackId, TrackItem};
use filmcraft_time::{Tick, TimeRange};
use serde_json::{Value, json};

use crate::{EngineError, GapSelection, Result, Session, commands};

// Store names with the sequence project item so old projects, undo, save and reload
// all use the same persisted metadata without changing the project file schema.
fn key(id: u64) -> String {
    format!("JackCraft.Group.{id}")
}

pub fn choices(s: &Session) -> Vec<(u64, String)> {
    let Some(id) = s.state.active_sequence else { return Vec::new() };
    let Some(item) = s.project.item(id) else { return Vec::new() };
    let Some(seq) = item.as_sequence() else { return Vec::new() };
    let groups: BTreeSet<_> = seq.all_tracks().flat_map(|t| t.items.iter().filter_map(|i| i.group)).collect();
    let mut names: Vec<_> = groups
        .into_iter()
        .map(|g| (g, item.metadata.get(&key(g)).cloned().unwrap_or_else(|| format!("Group {g}"))))
        .collect();
    names.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()).then(a.0.cmp(&b.0)));
    names
}

pub fn next_name(s: &Session) -> String {
    let used = choices(s);
    (1..=used.len() + 1)
        .map(|n| format!("Group {n}"))
        .find(|name| !used.iter().any(|(_, existing)| existing.eq_ignore_ascii_case(name)))
        .unwrap_or_else(|| "Group".into())
}

fn name(s: &Session, p: &Value, except: Option<u64>, command: &str) -> Result<String> {
    let n = match p.get("name") {
        None => next_name(s),
        Some(v) => v.as_str().ok_or_else(|| commands::bad(command, "Name must be text"))?.trim().to_string(),
    };
    if n.is_empty() || n.chars().count() > 100 || n.chars().any(char::is_control) {
        return Err(commands::bad(command, "Enter a group name of 1–100 characters"));
    }
    if choices(s).iter().any(|(g, existing)| Some(*g) != except && existing.eq_ignore_ascii_case(&n)) {
        return Err(commands::bad(command, "A group with that name already exists in this sequence"));
    }
    Ok(n)
}

pub(crate) fn group(s: &mut Session, p: &Value) -> Result<Value> {
    let seq_id = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    let selection = commands::target_clips_p(s, p, "clip.group")?.unwrap_or_else(|| s.state.selection.clone());
    let name = name(s, p, None, "clip.group")?;
    s.edit("Group", |project, _| {
        let g = project.alloc_id();
        let item = project.item_mut(seq_id).ok_or(EngineError::NoSequence)?;
        let seq = item.as_sequence_mut().ok_or(EngineError::NoSequence)?;
        for &c in &selection {
            let (track, _) = seq.find_item(c).ok_or_else(|| commands::bad("clip.group", "Selected clip no longer exists"))?;
            if seq.track(track).is_some_and(|t| t.locked) {
                return Err(filmcraft_edit::EditError::Locked.into());
            }
            if let Some((_, it)) = seq.find_item_mut(c) {
                it.group = Some(g);
            }
        }
        item.metadata.insert(key(g), name.clone());
        Ok(json!({"group":g,"name":name}))
    })
}

pub fn source_group(s: &Session, clip: ClipId) -> Option<u64> {
    s.active_sequence()?.find_item(clip)?.1.group
}

pub(crate) fn rename(s: &mut Session, p: &Value) -> Result<Value> {
    let seq_id = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    let clip = source(s, p, "clip.renameGroup")?;
    let g = source_group(s, clip).ok_or_else(|| commands::bad("clip.renameGroup", "Select a grouped clip"))?;
    let name = name(s, p, Some(g), "clip.renameGroup")?;
    s.edit("Rename Group", |project, _| {
        let item = project.item_mut(seq_id).ok_or(EngineError::NoSequence)?;
        item.metadata.insert(key(g), name.clone());
        Ok(json!({"group":g,"name":name}))
    })
}

fn source(s: &Session, p: &Value, cmd: &str) -> Result<ClipId> {
    commands::target_clips_p(s, p, cmd)?
        .unwrap_or_else(|| s.state.selection.clone())
        .first()
        .copied()
        .ok_or_else(|| commands::bad(cmd, "Select a clip"))
}

pub(crate) fn can_rename(s: &Session) -> std::result::Result<(), String> {
    commands::has_selection(s)?;
    if s.state.selection.first().and_then(|c| source_group(s, *c)).is_none() {
        return Err("Select a grouped clip".into());
    }
    Ok(())
}

pub(crate) fn can_send(s: &Session) -> std::result::Result<(), String> {
    commands::has_selection(s)?;
    if choices(s).is_empty() {
        return Err("Create a group first".into());
    }
    Ok(())
}

fn time(value: i128) -> Result<Tick> {
    if value < 0 || value > i128::from(Tick::MAX.0) {
        return Err(EngineError::Other("The transfer would move material outside the supported timeline".into()));
    }
    Ok(Tick(value as i64))
}

fn shift(start: Tick, delta: i128) -> Result<Tick> {
    time(i128::from(start.0) + delta)
}

/// Equal displacement for every still-linked clip, even when it lives on another track.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum RippleKey {
    Clip(ClipId),
    Linked(u64),
}

fn ripple_key(item: &TrackItem) -> RippleKey {
    item.link.map_or(RippleKey::Clip(item.id), RippleKey::Linked)
}

/// Apply requested displacements to remaining clips without breaking linked offsets or
/// changing track order. A removed span asks for a negative displacement; if the linked
/// partner has no room to move earlier (or is locked), close only as much as is safe.
/// Insertion asks for a positive displacement and pushes intact later clips as needed.
/// Protected destination members and locked tracks may never be pushed.
///
/// A track's adjacent clips require next_delta >= previous_delta - existing_gap.
/// All links share one displacement variable. The queue propagates those lower bounds
/// until every edge is satisfied; all weights are nonpositive, so there is no positive cycle.
fn ripple_remaining(
    seq: &mut Sequence,
    requested: &BTreeMap<ClipId, i128>,
    closing: bool,
    protected_group: Option<u64>,
) -> Result<bool> {
    if requested.is_empty() {
        return Ok(true);
    }
    let mut deltas = BTreeMap::<RippleKey, i128>::new();
    let mut minimum = BTreeMap::<RippleKey, i128>::new();
    let mut fixed = BTreeSet::new();
    let mut edges = BTreeMap::<RippleKey, Vec<(RippleKey, i128)>>::new();
    for track in seq.all_tracks() {
        for item in &track.items {
            let key = ripple_key(item);
            let delta = deltas.entry(key).or_insert(0);
            if let Some(wanted) = requested.get(&item.id) {
                *delta = if closing { (*delta).min(*wanted) } else { (*delta).max(*wanted) };
            }
            let floor = -i128::from(item.start.0);
            minimum.entry(key).and_modify(|v| *v = (*v).max(floor)).or_insert(floor);
            if track.locked || protected_group.is_some_and(|g| item.group == Some(g)) {
                fixed.insert(key);
            }
        }
        // Track items are sorted and nonoverlapping in every valid sequence.
        for pair in track.items.windows(2) {
            let from = ripple_key(&pair[0]);
            let to = ripple_key(&pair[1]);
            let gap = i128::from(pair[1].start.0) - i128::from(pair[0].end().0);
            if gap < 0 {
                return Err(EngineError::Other("An existing track contains overlapping clips; the timeline was not changed.".into()));
            }
            if from != to {
                edges.entry(from).or_default().push((to, gap));
            }
        }
    }
    for (key, delta) in &mut deltas {
        *delta = (*delta).max(minimum.get(key).copied().unwrap_or(0));
        if fixed.contains(key) {
            *delta = (*delta).max(0);
        }
    }
    let mut queue: VecDeque<_> = deltas.keys().copied().collect();
    let mut queued: BTreeSet<_> = deltas.keys().copied().collect();
    while let Some(key) = queue.pop_front() {
        queued.remove(&key);
        let delta = deltas.get(&key).copied().unwrap_or(0);
        if let Some(neighbours) = edges.get(&key) {
            for &(next, gap) in neighbours {
                let bound = delta - gap;
                if let Some(now) = deltas.get_mut(&next)
                    && bound > *now
                {
                    *now = bound;
                    if queued.insert(next) {
                        queue.push_back(next);
                    }
                }
            }
        }
    }
    if fixed.iter().any(|key| deltas.get(key).is_some_and(|d| *d != 0)) {
        return Err(EngineError::Other("Making room would move a locked clip or a member of the destination group. The timeline was not changed.".into()));
    }
    let mut fully_closed = true;
    for track in seq.all_tracks_mut() {
        for item in &mut track.items {
            let delta = deltas.get(&ripple_key(item)).copied().unwrap_or(0);
            if closing && requested.get(&item.id).is_some_and(|want| delta > *want) {
                fully_closed = false;
            }
            if delta != 0 {
                item.start = shift(item.start, delta)?;
                time(i128::from(item.start.0) + i128::from(item.duration.0))?;
            }
        }
        track.sort();
    }
    Ok(fully_closed)
}

/// Move the clicked clip, and its audio/video linked partners where linked selection is enabled.
/// Group membership never expands the source selection. No existing clip is trimmed or overwritten.
/// Close the removed span where possible; linked partners on other tracks follow safely.
pub(crate) fn send(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "clip.sendToGroup";
    let anchor = source(s, p, CMD)?;
    let group = p.get("group").and_then(Value::as_u64).ok_or_else(|| commands::bad(CMD, "Choose a destination group"))?;
    let label = choices(s).into_iter().find(|(g, _)| *g == group).map(|(_, name)| name)
        .ok_or_else(|| commands::bad(CMD, "The destination group no longer exists in this sequence"))?;
    let linked = p.get("linked").and_then(Value::as_bool).unwrap_or(s.state.linked_selection);
    s.edit_sequence("Send to Group", |seq, _, state| {
        let (_, picked) = seq.find_item(anchor).ok_or_else(|| commands::bad(CMD, "The selected clip no longer exists"))?;
        if picked.group == Some(group) {
            return Err(commands::bad(CMD, "The clip already belongs to this group"));
        }
        let link = picked.link.filter(|_| linked);
        let mut moves: Vec<(TrackId, TrackItem)> = seq.all_tracks()
            .flat_map(|t| t.items.iter().filter(move |i| i.id == anchor || link.is_some() && i.link == link).map(move |i| (t.id, i.clone())))
            .collect();
        if moves.iter().any(|(tid, i)| i.group == Some(group) || seq.track(*tid).is_some_and(|t| t.locked)) {
            return Err(EngineError::Other("A linked member is locked or already in the destination group".into()));
        }
        // Preserve all linked offsets, and track IDs, through both parts of the transfer.
        let first = moves.iter().map(|(_, i)| i.start).min().ok_or_else(|| commands::bad(CMD, "No source clip"))?;
        let moved: BTreeSet<_> = moves.iter().map(|(_, i)| i.id).collect();
        let before = seq.clone();
        // Remove all moved members before computing a displacement. Calculate requests
        // from original positions; linked peers inherit one common shift.
        let mut closing = BTreeMap::<ClipId, i128>::new();
        for (tid, item) in &moves {
            let track = seq.track_mut(*tid).ok_or(filmcraft_edit::EditError::NoTrack(*tid))?;
            track.items.retain(|i| i.id != item.id);
            for i in &track.items {
                if !moved.contains(&i.id) && i.start >= item.end() {
                    *closing.entry(i.id).or_default() -= i128::from(item.duration.0);
                }
            }
        }
        let gap_closed = ripple_remaining(seq, &closing, true, None)?;
        let end = seq.all_tracks().flat_map(|t| &t.items).filter(|i| i.group == Some(group)).map(TrackItem::end).max()
            .ok_or_else(|| commands::bad(CMD, "The destination group no longer has any clips"))?;
        // Append at the group's actual end after closing the old gap, not a stale timestamp.
        for (_, i) in &mut moves {
            i.start = shift(end, i128::from(i.start.0) - i128::from(first.0))?;
            i.group = Some(group);
            // If a user explicitly moves only one linked member, don't leave a cross-group link.
            if !linked {
                i.link = None;
            }
            time(i128::from(i.start.0) + i128::from(i.duration.0))?;
        }
        let tracks: BTreeSet<_> = moves.iter().map(|(tid, _)| *tid).collect();
        let mut opening = BTreeMap::<ClipId, i128>::new();
        for &tid in &tracks {
            let items: Vec<_> = moves.iter().filter(|(t, _)| *t == tid).map(|(_, i)| i).collect();
            let start = items.iter().map(|i| i.start).min().ok_or_else(|| commands::bad(CMD, "No source clip"))?;
            let finish = items.iter().map(|i| i.end()).max().ok_or_else(|| commands::bad(CMD, "No source clip"))?;
            let track = seq.track(tid).ok_or(filmcraft_edit::EditError::NoTrack(tid))?;
            if track.items.iter().any(|i| i.start < start && i.end() > start) {
                return Err(EngineError::Other("Another clip spans the destination group’s end on this track. Move it or use a different group first.".into()));
            }
            // Make room on the source track, propagating the same shift to linked
            // partners elsewhere. Never move any existing member of the destination.
            if let Some(next) = track.items.iter().filter(|i| i.start >= start).map(|i| i.start).min().filter(|t| *t < finish) {
                let delta = i128::from(finish.0) - i128::from(next.0);
                for i in track.items.iter().filter(|i| i.start >= next) {
                    opening.insert(i.id, delta);
                }
            }
        }
        ripple_remaining(seq, &opening, false, Some(group))?;
        for tid in tracks {
            let track = seq.track_mut(tid).ok_or(filmcraft_edit::EditError::NoTrack(tid))?;
            track.items.extend(moves.iter().filter(|(t, _)| *t == tid).map(|(_, i)| i.clone()));
            track.sort();
        }
        follow_transitions(&before, seq)?;
        state.selection = vec![anchor];
        state.transition_selection.clear();
        state.caption_selection.clear();
        state.edit_points.clear();
        state.gap_selection = None;
        Ok(json!({"group":group,"name":label,"gapClosed":gap_closed,"moved":moves.iter().map(|(_, i)| i.id.0).collect::<Vec<_>>()}))
    })
}

/// An optional, short-lived offer tied to the sequence/revision of the last real clip move.
/// These are only newly vacated spans, not unrelated empty time already on the timeline.
#[derive(Clone, Debug)]
pub struct MoveGapOffer {
    sequence: ItemId,
    revision: u64,
    spans: Vec<GapSelection>,
}

pub(crate) fn record_move_gaps(s: &mut Session, vacated: &[(TrackId, TimeRange)]) {
    let Some(sequence) = s.state.active_sequence else {
        s.state.move_gap_offer = None;
        return;
    };
    let Some(seq) = s.active_sequence() else {
        s.state.move_gap_offer = None;
        return;
    };
    let mut spans = Vec::new();
    for &(track, old) in vacated {
        let Some(tr) = seq.track(track) else { continue };
        for gap in filmcraft_edit::through::track_gaps(tr) {
            let start = old.start.max(gap.start);
            let end = old.end().min(gap.end());
            if start < end {
                let span = GapSelection { track, range: TimeRange::from_bounds(start, end) };
                if !spans.contains(&span) {
                    spans.push(span);
                }
            }
        }
    }
    s.state.move_gap_offer = if spans.is_empty() {
        None
    } else {
        Some(MoveGapOffer { sequence, revision: s.revision, spans })
    };
}

pub fn pending_move_gaps(s: &Session) -> usize {
    live_move_gap_offer(s).map_or(0, |offer| offer.spans.len())
}

fn live_move_gap_offer(s: &Session) -> Option<&MoveGapOffer> {
    s.state.move_gap_offer.as_ref().filter(|o| Some(o.sequence) == s.state.active_sequence && o.revision == s.revision)
}

pub(crate) fn can_close_move_gaps(s: &Session) -> std::result::Result<(), String> {
    if pending_move_gaps(s) == 0 { Err("No new gaps from the last move".into()) } else { Ok(()) }
}

pub(crate) fn keep_move_gaps(s: &mut Session, _: &Value) -> Result<Value> {
    s.state.move_gap_offer = None;
    Ok(Value::Null)
}

pub(crate) fn close_move_gaps(s: &mut Session, _: &Value) -> Result<Value> {
    let offer = live_move_gap_offer(s).cloned().ok_or_else(|| EngineError::Other("There are no current move gaps to close".into()))?;
    s.edit_sequence("Close Move Gaps", |seq, _, state| {
        let mut request = BTreeMap::<ClipId, i128>::new();
        for vacated in &offer.spans {
            let track = seq.track(vacated.track).ok_or(filmcraft_edit::EditError::NoTrack(vacated.track))?;
            // Recheck the actual gap. Only subtract the part newly created by moving
            // a clip, preserving any pre-existing blank space adjacent to it.
            let gap = filmcraft_edit::through::track_gaps(track).into_iter().find(|g| {
                g.start <= vacated.range.start && g.end() >= vacated.range.end()
            }).ok_or_else(|| EngineError::Other("The timeline gap has changed".into()))?;
            for item in track.items.iter().filter(|i| i.start >= gap.end()) {
                *request.entry(item.id).or_default() -= i128::from(vacated.range.duration.0);
            }
        }
        let before = seq.clone();
        let all_closed = ripple_remaining(seq, &request, true, None)?;
        if *seq == before {
            return Err(EngineError::Other("No part of the gap can close safely without moving locked or blocked linked clips.".into()));
        }
        follow_transitions(&before, seq)?;
        state.move_gap_offer = None;
        state.gap_selection = None;
        Ok(json!({"gapClosed":all_closed}))
    })
}

/// Single-sided fades follow their clip. Two-sided transitions stay on their cut only if
/// the two clips remain adjacent; the session drops orphan transitions at commit.
fn follow_transitions(before: &Sequence, after: &mut Sequence) -> Result<()> {
    for t in after.all_tracks_mut() {
        let Some(old) = before.track(t.id) else { continue };
        filmcraft_edit::remove_orphan_transitions(t);
        let starts: BTreeMap<_, _> = t.items.iter().map(|i| (i.id, i.start)).collect();
        for transition in &mut t.transitions {
            if let Some(id) = transition.to.or(transition.from)
                && let Some(now) = starts.get(&id)
                && let Some(old_item) = old.item(id)
                && *now != old_item.start
            {
                transition.start = shift(transition.start, i128::from(now.0) - i128::from(old_item.start.0))?;
                time(i128::from(transition.start.0) + i128::from(transition.duration.0))?;
            }
        }
        t.sort();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(audio: bool) -> (Session, Vec<ClipId>) {
        let mut s = Session::default();
        s.execute("file.openDemoProject", json!({})).unwrap();
        s.execute("file.newSequence", json!({"name":"Groups","video":2,"audio":1})).unwrap();
        let item = s.project.items.values().find(|i| i.has_video() && i.has_audio() && i.as_media().is_some()).unwrap().id;
        for n in 0..5 {
            s.execute("timeline.place", json!({"item":item.0,"track":"V1","audioTrack":"A1","audio":audio,
                "frame":n*48,"duration":s.sequence_rate().tick_of(48).0})).unwrap();
        }
        let clips = s.active_sequence().unwrap().video_tracks[0].items.iter().map(|i| i.id).collect();
        (s, clips)
    }

    fn make(s: &mut Session, clips: &[ClipId], name: &str) -> u64 {
        s.execute("clip.group", json!({"clips":clips.iter().map(|c| c.0).collect::<Vec<_>>(),"name":name})).unwrap()["group"].as_u64().unwrap()
    }

    fn clip(s: &Session, id: ClipId) -> (TrackId, TrackItem) {
        let (track, i) = s.active_sequence().unwrap().find_item(id).unwrap();
        (track, i.clone())
    }

    #[test]
    fn named_groups_send_one_member_forward_close_gap_and_undo() {
        let (mut s, ids) = setup(false);
        let a = make(&mut s, &ids[..2], "Opening");
        let b = make(&mut s, &ids[2..4], "Highlights");
        s.execute("effects.setParam", json!({"clip":ids[0].0,"effect":"motion","param":"rotation","value":23.0})).unwrap();
        let original = clip(&s, ids[0]);
        let before = s.project.clone();
        s.execute("timeline.select", json!({"clips":[ids[1].0]})).unwrap();
        assert_eq!(s.state.selection.len(), 2);
        // The clicked member is explicit, even though the whole group was selected.
        s.execute("clip.sendToGroup", json!({"clip":ids[0].0,"group":b})).unwrap();
        let (track, now) = clip(&s, ids[0]);
        assert_eq!(track, original.0);
        assert_eq!(now.start, clip(&s, ids[3]).1.end());
        assert_eq!(now.end(), clip(&s, ids[4]).1.start);
        assert_eq!(clip(&s, ids[1]).1.start, Tick::ZERO);
        assert_eq!(clip(&s, ids[1]).1.group, Some(a));
        let mut expected = original.1;
        expected.start = now.start;
        expected.group = Some(b);
        assert_eq!(now, expected, "all clip edits and identity are preserved");
        assert!(s.active_sequence().unwrap().check().is_ok());
        assert_eq!(s.active_sequence().unwrap().video_tracks[0].items.len(), ids.len());
        let after = s.project.clone();
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(*s.project, *before);
        s.execute("edit.redo", json!({})).unwrap();
        assert_eq!(*s.project, *after);
    }

    #[test]
    fn named_groups_send_backwards_and_persist_names_with_project() {
        let (mut s, ids) = setup(false);
        let a = make(&mut s, &ids[..2], "Opening");
        let b = make(&mut s, &ids[2..4], "Highlights");
        let old_end = clip(&s, ids[1]).1.end();
        s.execute("clip.sendToGroup", json!({"clip":ids[2].0,"group":a})).unwrap();
        assert_eq!(clip(&s, ids[2]).1.start, old_end);
        assert_eq!(clip(&s, ids[2]).1.group, Some(a));
        assert_eq!(clip(&s, ids[3]).1.start, clip(&s, ids[2]).1.end());
        s.execute("clip.renameGroup", json!({"clip":ids[3].0,"name":"Outro"})).unwrap();
        assert!(s.execute("clip.renameGroup", json!({"clip":ids[3].0,"name":"opening"})).is_err());
        assert_eq!(choices(&s), vec![(a,"Opening".to_string()), (b,"Outro".to_string())]);
        let serialized = serde_json::to_string(&*s.project).unwrap();
        s.project = std::sync::Arc::new(serde_json::from_str(&serialized).unwrap());
        assert_eq!(choices(&s), vec![(a,"Opening".to_string()), (b,"Outro".to_string())]);
        let before = s.project.clone();
        s.execute("timeline.setTrack", json!({"track":"V1","locked":true})).unwrap();
        let locked = s.project.clone();
        assert!(s.execute("clip.sendToGroup", json!({"clip":ids[4].0,"group":a})).is_err());
        assert_eq!(*s.project,*locked);
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(*s.project,*before);
    }

    #[test]
    fn named_groups_refuse_a_colliding_destination_without_deleting_anything() {
        let (mut s, ids) = setup(false);
        let item = clip(&s, ids[0]).1.item;
        let duration = s.sequence_rate().tick_of(24).0;
        s.execute("timeline.place", json!({"item":item.0,"track":"V2","audio":false,"frame":60,"duration":duration})).unwrap();
        let overlay = s.active_sequence().unwrap().video_tracks[1].items[0].id;
        let group = make(&mut s, &[overlay], "Overlay");
        let before = s.project.clone();
        let history = s.history.undo.len();
        // After removing the last V1 clip, the V2 group's end is still inside
        // the second V1 clip. Splitting/overwriting that clip is not allowed.
        assert!(s.execute("clip.sendToGroup", json!({"clip":ids[4].0,"group":group})).is_err());
        assert_eq!(*s.project,*before);
        assert_eq!(s.history.undo.len(),history);
        assert!(s.execute("clip.sendToGroup", json!({"clip":ids[4].0,"group":u64::MAX})).is_err());
        assert_eq!(*s.project,*before);
    }

    #[test]
    fn named_groups_send_keeps_linked_audio_with_picture() {
        let (mut s, ids) = setup(true);
        let sounds: Vec<_> = s.active_sequence().unwrap().audio_tracks[0].items.iter().map(|i| i.id).collect();
        let b = make(&mut s, &[ids[2],ids[3],sounds[2],sounds[3]], "Highlights");
        let original_audio = clip(&s, sounds[0]);
        s.execute("clip.sendToGroup", json!({"clip":ids[0].0,"group":b})).unwrap();
        let picture = clip(&s, ids[0]).1;
        let (audio_track, audio) = clip(&s, sounds[0]);
        assert_eq!(audio_track, original_audio.0);
        assert_eq!(audio.start, picture.start);
        assert_eq!(picture.link, audio.link);
        assert_eq!(audio.group, Some(b));
        assert_eq!(clip(&s, sounds[1]).1.start, clip(&s, ids[1]).1.start);
    }
    #[test]
    fn named_groups_send_actual_adjustment_layer_without_moving_video_or_audio() {
        let (mut s, ids) = setup(true);
        let duration = s.sequence_rate().tick_of(48).0;
        let layer_item = s.execute("file.newAdjustmentLayer", json!({"seconds":5})).unwrap()["item"].as_u64().unwrap();
        s.execute("timeline.place", json!({"item":layer_item,"track":"V2","audio":false,"frame":0,"duration":duration})).unwrap();
        let layer = s.active_sequence().unwrap().video_tracks[1].items[0].id;
        let source = make(&mut s, &[layer, ids[0]], "Source");
        let dest = make(&mut s, &ids[2..4], "Destination");
        let before = s.project.clone();
        let original = clip(&s, layer);
        let target_end = clip(&s, ids[3]).1.end();
        let footage: Vec<_> = s.active_sequence().unwrap().all_tracks()
            .flat_map(|t| t.items.iter().filter(|i| i.id != layer).cloned()).collect();
        s.execute("timeline.select", json!({"clips":[layer.0],"linked":false})).unwrap();
        assert_eq!(s.state.selection, vec![layer]);
        let result = s.execute("clip.sendToGroup", json!({"clip":layer.0,"group":dest})).unwrap();
        assert_eq!(result["moved"], json!([layer.0]));
        let (track, now) = clip(&s, layer);
        assert_eq!(track, original.0);
        let mut expected = original.1;
        expected.start = target_end;
        expected.group = Some(dest);
        assert_eq!(now, expected);
        assert_eq!(clip(&s, ids[0]).1.group, Some(source));
        for original in footage {
            assert_eq!(clip(&s, original.id).1, original);
        }
        assert_eq!(s.state.selection, vec![layer]);
        s.active_sequence().unwrap().check().unwrap();
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(*s.project, *before);
    }

    #[test]
    fn named_groups_send_unlinked_video_ripples_linked_followers_in_sync() {
        let (mut s, ids) = setup(true);
        let sounds: Vec<_> = s.active_sequence().unwrap().audio_tracks[0].items.iter().map(|i| i.id).collect();
        // A picture-only clip precedes linked footage, just as with mixed HUD/video edits.
        s.edit_sequence("Fixture", |seq, _, _| {
            seq.find_item_mut(ids[0]).unwrap().1.link = None;
            seq.audio_tracks[0].items.retain(|i| i.id != sounds[0]);
            Ok(())
        }).unwrap();
        let a = make(&mut s, &ids[..2], "Source");
        let b = make(&mut s, &ids[2..4], "Destination");
        let before = s.project.clone();
        let result = s.execute("clip.sendToGroup", json!({"clip":ids[0].0,"group":b})).unwrap();
        assert_eq!(result["gapClosed"], json!(true));
        assert_eq!(clip(&s, ids[1]).1.start, Tick::ZERO);
        assert_eq!(clip(&s, ids[1]).1.group, Some(a));
        assert_eq!(clip(&s, ids[0]).1.start, clip(&s, ids[3]).1.end());
        for n in 1..ids.len() {
            assert_eq!(clip(&s, ids[n]).1.start, clip(&s, sounds[n]).1.start);
            assert_eq!(clip(&s, ids[n]).1.link, clip(&s, sounds[n]).1.link);
        }
        s.active_sequence().unwrap().check().unwrap();
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(*s.project, *before);
    }

    #[test]
    fn named_groups_send_keeps_partial_gap_when_earlier_audio_blocks_ripple() {
        let (mut s, ids) = setup(true);
        let sounds: Vec<_> = s.active_sequence().unwrap().audio_tracks[0].items.iter().map(|i| i.id).collect();
        // An independent audio clip occupies the otherwise vacated span. Moving
        // the linked followers back would overwrite it, so keep the needed gap.
        s.edit_sequence("Fixture", |seq, _, _| {
            seq.find_item_mut(ids[0]).unwrap().1.link = None;
            seq.find_item_mut(sounds[0]).unwrap().1.link = None;
            Ok(())
        }).unwrap();
        let b = make(&mut s, &ids[2..4], "Destination");
        let original_sound = clip(&s, sounds[0]).1;
        let result = s.execute("clip.sendToGroup", json!({"clip":ids[0].0,"group":b})).unwrap();
        assert_eq!(result["gapClosed"], json!(false));
        assert_eq!(clip(&s, sounds[0]).1, original_sound);
        assert_eq!(clip(&s, ids[0]).1.start, clip(&s, ids[3]).1.end());
        for n in 1..ids.len() {
            assert_eq!(clip(&s, ids[n]).1.start, clip(&s, sounds[n]).1.start);
        }
        s.active_sequence().unwrap().check().unwrap();
    }

    #[test]
    fn named_groups_optional_move_gap_closes_only_on_request_and_undo() {
        let (mut s, ids) = setup(true);
        let sounds: Vec<_> = s.active_sequence().unwrap().audio_tracks[0].items.iter().map(|i| i.id).collect();
        let end = s.sequence_rate().tick_of(288);
        let mv = json!({"moves":[{"clip":ids[1].0,"track":"V1","time":end.0}],"linked":true});
        let initial = s.project.clone();
        s.execute("timeline.move", mv.clone()).unwrap();
        assert!(pending_move_gaps(&s) > 0);
        assert!(clip(&s, ids[2]).1.start > clip(&s, ids[0]).1.end());
        let after_move = s.project.clone();
        s.execute("timeline.keepMoveGaps", json!({})).unwrap();
        assert_eq!(*s.project, *after_move);
        assert_eq!(pending_move_gaps(&s), 0);
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(*s.project, *initial);
        s.execute("timeline.move", mv).unwrap();
        let after_move = s.project.clone();
        s.execute("timeline.closeMoveGaps", json!({})).unwrap();
        assert_eq!(clip(&s, ids[2]).1.start, clip(&s, ids[0]).1.end());
        // The additional gap before the relocated clip is not removed.
        assert!(clip(&s, ids[1]).1.start > clip(&s, ids[4]).1.end());
        for n in 0..ids.len() {
            assert_eq!(clip(&s, ids[n]).1.start, clip(&s, sounds[n]).1.start);
        }
        assert_eq!(pending_move_gaps(&s), 0);
        s.active_sequence().unwrap().check().unwrap();
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(*s.project, *after_move);
    }

}
