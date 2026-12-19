//! Headless UI tests of the Timeline's sequence tabs, the clip context menu and the Nest… name
//! dialog.

use crate::support::{Drive, Launch, builder, demo_session, driver};
use filmcraft_engine::project::ItemKind;
use serde_json::json;

driver! {
    Driver;
    const CLICK_SETTLE: usize = 3;
}

impl Driver {
    fn new() -> Self {
        Self::open(demo_session(), builder().with_step_dt(1.0 / 60.0))
    }
    fn v1(&mut self, i: usize) -> filmcraft_engine::project::TrackItem {
        self.app().session.active_sequence().unwrap().video_tracks[0].items[i].clone()
    }
}

impl Driver {
    fn sequences(&mut self) -> Vec<(u64, String)> {
        self.app().session.project.items.values().filter(|i| matches!(i.kind, ItemKind::Sequence(_))).map(|i| (i.id.0, i.name.clone())).collect()
    }

    fn has_timeline(&mut self) -> bool {
        self.app().ui.dock.contains(&filmcraft_ui_egui::dock::PanelKind::Timeline)
    }
}

#[test]
fn nest_asks_for_a_name_and_numbers_the_default() {
    let mut d = Driver::new();
    let main = d.app().session.state.active_sequence.unwrap();
    let a = d.v1(0);
    d.exec("timeline.select", json!({"clips": [a.id.0]}));
    assert_eq!(d.menu("clip.nest")["dialog"], "nest");
    assert_eq!(d.app().ui.clip_dialog.as_ref().unwrap().params["name"], "Nested Sequence 01");
    assert!(d.has("nest.name") && d.has("nest.cancel"));
    d.click("nest.ok");
    assert!(d.app().ui.clip_dialog.is_none(), "closed on OK");
    assert!(d.sequences().iter().any(|s| s.1 == "Nested Sequence 01"));
    // like Premiere, nesting stays in the sequence being edited
    assert_eq!(d.app().session.state.active_sequence, Some(main));
    // the next one is numbered on; Cancel nests nothing
    let b = d.v1(1);
    d.exec("timeline.select", json!({"clips": [b.id.0]}));
    d.menu("clip.nest");
    assert_eq!(d.app().ui.clip_dialog.as_ref().unwrap().params["name"], "Nested Sequence 02");
    d.click("nest.cancel");
    assert!(!d.sequences().iter().any(|s| s.1 == "Nested Sequence 02"));
    // without a name the command still picks an unused one
    d.exec("clip.nest", json!({"name": ""}));
    assert!(d.sequences().iter().any(|s| s.1 == "Nested Sequence 02"));
}

#[test]
fn clip_context_menu_offers_nest_and_make_subsequence() {
    let mut d = Driver::new();
    let a = d.v1(0);
    d.ok("ui.click", json!({"id": format!("timeline.clip.{}", a.id.0), "button": "right"}));
    d.frames(3);
    assert!(d.app().session.state.selection.contains(&a.id), "right-click selects the clip");
    for id in ["edit.cut", "edit.pasteAttributes", "clip.enable", "clip.group", "clip.nest", "sequence.makeSubsequence", "clip.frameHoldOptions"] {
        assert!(d.has(&format!("timeline.clipMenu.{id}")), "{id}");
    }
    d.click("timeline.clipMenu.clip.nest");
    assert_eq!(d.app().ui.clip_dialog.as_ref().map(|c| c.command.clone()).as_deref(), Some("clip.nest"), "Nest… asks for the name");
    d.click("nest.cancel");
    let before = d.sequences().len();
    d.ok("ui.click", json!({"id": format!("timeline.clip.{}", a.id.0), "button": "right"}));
    d.frames(3);
    d.click("timeline.clipMenu.sequence.makeSubsequence");
    assert_eq!(d.sequences().len(), before + 1);
}

#[test]
fn timeline_has_a_tab_per_open_sequence() {
    let mut d = Driver::new();
    let main = d.app().session.state.active_sequence.unwrap().0;
    let a = d.v1(0);
    d.exec("timeline.select", json!({"clips": [a.id.0]}));
    let nested = d.exec("clip.nest", json!({"name": "Inner"}))["sequence"].as_u64().unwrap();
    assert!(d.has(&format!("timeline.tab.{main}")));
    assert!(!d.has(&format!("timeline.tab.{nested}")), "not opened until asked");
    // double-clicking the nested clip opens it in a second tab
    let clip = {
        let q = d.app().session.active_sequence().unwrap();
        q.video_tracks[0].items.iter().find(|i| i.item.0 == nested).unwrap().id.0
    };
    d.ok("ui.click", json!({"id": format!("timeline.clip.{clip}"), "count": 2}));
    d.frames(4);
    assert_eq!(d.app().session.state.active_sequence.map(|i| i.0), Some(nested));
    assert!(d.has(&format!("timeline.tab.{main}")) && d.has(&format!("timeline.tab.{nested}")));
    // tabs switch sequences; × closes one and the panel stays
    d.click(&format!("timeline.tab.{main}"));
    assert_eq!(d.app().session.state.active_sequence.map(|i| i.0), Some(main));
    d.click(&format!("timeline.tab.{main}.close"));
    assert_eq!(d.app().session.state.active_sequence.map(|i| i.0), Some(nested));
    assert!(!d.has(&format!("timeline.tab.{main}")));
    d.click(&format!("timeline.tab.{nested}.close"));
    assert_eq!(d.app().session.state.active_sequence, None);
    assert!(d.has_timeline(), "closing the last sequence keeps the Timeline panel");
    assert!(d.has("panel.tab.Timeline"));
    // reopening from the project brings it back, even if the panel itself was closed
    d.app().ui.dock.apply(craft_behavior::dock::Action::close(filmcraft_ui_egui::dock::PanelKind::Timeline)).unwrap();
    d.frames(2);
    assert!(!d.has_timeline());
    d.exec("sequence.open", json!({"item": main}));
    d.frames(3);
    assert!(d.has_timeline());
    assert!(d.has(&format!("timeline.tab.{main}")));
}

/// Selecting a destination offers the non-modal paste question without changing any edits
/// until the user confirms with the toolbar button.
#[test]
fn edit_settings_timeline_copy_prompt_and_paste() {
    let mut d = Driver::new();
    let (a, b) = (d.v1(0), d.v1(2));
    d.exec("effects.setParam", json!({"clip": a.id.0, "effect": "motion", "param": "rotation", "value": 37.0}));
    d.click(&format!("timeline.clip.{}", a.id.0));
    d.click("timeline.edit.copyEditSettings");
    assert_eq!(d.app().session.copied_edit_settings_name(), Some(a.name.as_str()));
    d.click(&format!("timeline.clip.{}", b.id.0));
    let prompt = d.find_element("timeline.editSettings.prompt").expect("paste question after selecting the destination");
    assert!(prompt["label"].as_str().unwrap().contains(&a.name));
    assert_eq!(d.find_element("timeline.edit.pasteEditSettings").unwrap()["enabled"], true);
    assert_eq!(d.v1(2), b, "selection alone does not apply the copied edits");
    d.click("timeline.edit.pasteEditSettings");
    let got = d.v1(2);
    assert_eq!(got.effect("motion").unwrap().param("rotation").unwrap().value.as_f64(), Some(37.0));
    assert_eq!((got.id, got.item, got.start, got.duration), (b.id, b.item, b.start, b.duration));
    d.exec("edit.undo", json!({}));
    assert_eq!(d.v1(2), b);
}

/// HUD/adjustment groups remain selected when another member is clicked. The copy button must
/// read the clicked member, and Paste must update the other selected members without ungrouping.
#[test]
fn edit_settings_timeline_copy_prompt_and_paste_grouped_adjustment_layers() {
    let mut d = Driver::new();
    // V2 is in view in the demo workspace, and its existing overlay begins at six seconds.
    let item = d.exec("file.newAdjustmentLayer", json!({"seconds":2}))["item"].as_u64().unwrap();
    let r = d.exec("timeline.place", json!({"items":[item,item,item],"track":"V2","seconds":0}));
    let ids: Vec<u64> = r["clips"].as_array().unwrap().iter().map(|id| id.as_u64().unwrap()).collect();
    assert_eq!(ids.len(), 3);
    d.exec("effects.setParam", json!({"clip":ids[1],"effect":"opacity","param":"opacity","value":63.0}));
    d.exec("timeline.select", json!({"clips":ids}));
    d.exec("clip.group", json!({}));
    d.frames(3);

    d.click(&format!("timeline.clip.{}", ids[1]));
    assert_eq!(d.app().session.state.selection.len(), 3);
    assert_eq!(d.app().session.grouped_edit_settings_source().map(|c| c.0), Some(ids[1]));
    assert_eq!(d.find_element("timeline.edit.copyEditSettings").unwrap()["enabled"], true);
    d.click("timeline.edit.copyEditSettings");
    assert_eq!(d.find_element("timeline.edit.pasteEditSettings").unwrap()["enabled"], true);

    let read = |d: &mut Driver, id: u64| {
        let q = d.app().session.active_sequence().unwrap();
        q.find_item(filmcraft_engine::project::ClipId(id)).unwrap().1.clone()
    };
    let before: Vec<_> = ids.iter().map(|id| read(&mut d, *id)).collect();
    assert_ne!(before[0].effects, before[1].effects, "no edits applied before confirming paste");
    d.click("timeline.edit.pasteEditSettings");
    for old in &before {
        let updated = read(&mut d, old.id.0);
        assert_eq!(updated.effects, before[1].effects);
        assert_eq!((updated.item, updated.start, updated.duration, updated.group), (old.item, old.start, old.duration, old.group));
    }
    d.exec("edit.undo", json!({}));
    assert_eq!(read(&mut d, ids[0]), before[0]);

    // Right-click isolates exactly the clicked member while retaining its group membership.
    // Copy that one clip, then use a normal left-click to select its entire group for paste.
    d.ok("ui.click", json!({"id":format!("timeline.clip.{}", ids[2]),"button":"right"}));
    d.frames(3);
    assert_eq!(d.app().session.state.selection, vec![filmcraft_engine::project::ClipId(ids[2])]);
    assert_eq!(read(&mut d, ids[2]).group, before[2].group);
    assert!(d.has("timeline.clipMenu.edit.copyEditSettings"));
    assert!(d.app().session.is_enabled("edit.copyEditSettings"));
    d.click("timeline.clipMenu.edit.copyEditSettings");
    assert_eq!(d.app().session.state.selection, vec![filmcraft_engine::project::ClipId(ids[2])]);
    d.click(&format!("timeline.clip.{}", ids[2]));
    assert_eq!(d.app().session.state.selection.len(), 3);
    assert_eq!(d.app().session.grouped_edit_settings_source().map(|c| c.0), Some(ids[2]));
    assert!(d.app().session.is_enabled("edit.pasteEditSettings"));
    d.click("timeline.edit.pasteEditSettings");
    assert_eq!(read(&mut d, ids[1]).effects, before[2].effects, "right-click copied the third member, not the previously clicked second");
}
