//! Portable, file-backed graphic presets for the desktop editor.
use crate::FilmcraftApp;
use egui::{Rect, Ui};
use filmcraft_engine::{EngineError, Session};
use filmcraft_project::{ClipId, ItemId, ItemKind, MediaRef, ProjectItem, TrackItem, TrackKind, Transition, TransitionId, MarkerId};
use filmcraft_time::Tick;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{collections::HashMap, fs, path::{Path, PathBuf}, sync::{Arc,Mutex}, time::{SystemTime,UNIX_EPOCH}};

#[derive(Serialize,Deserialize)]
struct Lane {
    video: bool,
    index: usize,
    clips: Vec<TrackItem>,
    transitions: Vec<Transition>,
}
#[derive(Serialize,Deserialize)]
struct Asset {
    version: u32,
    name: String,
    copies: usize,
    sources: Vec<ProjectItem>,
    lanes: Vec<Lane>,
}
fn component(s:&str)->bool {
    !s.is_empty() && s.len()<=90 && !s.starts_with('.') && !s.ends_with('.') &&
    s.trim()==s && !s.chars().any(|c| c.is_control() || "\\/:*?\"<>|".contains(c))
}
fn capture(s:&Session,name:String,copies:usize)->Result<Asset,String>{
    let q=s.active_sequence().ok_or("Open a timeline first.")?;
    let selected=&s.state.selection;
    let mut sources=Vec::<ProjectItem>::new();
    let mut lanes=Vec::new();
    for video in [true,false] {
        let tracks=if video {&q.video_tracks}else{&q.audio_tracks};
        for (index,track) in tracks.iter().enumerate(){
            let clips:Vec<_>=track.items.iter().filter(|c|selected.contains(&c.id)).cloned().collect();
            if clips.is_empty(){continue;}
            for c in &clips {
                if sources.iter().any(|p|p.id==c.item){continue;}
                let mut p=s.project.item(c.item).ok_or("Missing source")?.clone();
                match &mut p.kind {
                    ItemKind::Media(m)=>{
                        if matches!(m.info.kind,filmcraft_media::MediaKind::ImageSequence){return Err("Export this numbered image sequence as a movie before saving it.".into());}
                        if m.offline{return Err("Relink offline media before saving.".into());}
                        if let MediaRef::File{path}=&m.media {
                            if !Path::new(path).is_file(){return Err(format!("Missing media: {path}"));}
                        }else{return Err("Select file-based footage or a graphic layer.".into());}
                        m.proxy=None;
                    }
                    ItemKind::Graphic{..}|ItemKind::AdjustmentLayer{..}=>{}
                    _=>return Err("Use original media clips or graphic layers. Nested sequences and subclips are unsupported.".into()),
                }
                sources.push(p);
            }
            let transitions=track.transitions.iter().filter(|t|
                (t.from.is_some()||t.to.is_some()) && [t.from,t.to].into_iter().flatten().all(|id|selected.contains(&id))
            ).cloned().collect();
            lanes.push(Lane{video,index,clips,transitions});
        }
    }
    let mut a=Asset{version:1,name,copies,sources,lanes};
    let origin=a.lanes.iter().flat_map(|l|l.clips.iter().map(|c|c.start).chain(l.transitions.iter().map(|t|t.start))).min().ok_or("Select a graphic on the timeline.")?;
    for l in &mut a.lanes{
        for c in &mut l.clips{c.start-=origin;}
        for t in &mut l.transitions{t.start-=origin;}
    }
    span(&a)?;
    Ok(a)
}
fn span(a:&Asset)->Result<i64,String>{
    if a.version!=1 || !a.lanes.iter().any(|l|l.video && !l.clips.is_empty()) {return Err("Select at least one visual clip.".into());}
    if !(1..=1000).contains(&a.copies) || a.lanes.iter().any(|l|l.index>512) ||
        a.lanes.iter().map(|l|l.clips.len()).sum::<usize>().saturating_mul(a.copies)>10000{return Err("Asset is too large.".into());}
    let mut end=0;
    for (at,d) in a.lanes.iter().flat_map(|l|l.clips.iter().map(|c|(c.start,c.duration)).chain(l.transitions.iter().map(|t|(t.start,t.duration)))){
        if at.0<0 || d.0<=0{return Err("Invalid asset timing.".into());}
        end=end.max(at.0.checked_add(d.0).ok_or("Invalid duration")?);
    }
    Ok(end)
}
fn save(root:&Path,category:&str,mut a:Asset)->Result<PathBuf,String>{
    if !component(category)||!component(&a.name){return Err("Choose a short name and category without file path characters.".into());}
    let folder=root.join(category);
    fs::create_dir_all(&folder).map_err(|e|e.to_string())?;
    let dest=folder.join(&a.name);
    if dest.exists(){return Err("Name already used in this category. Choose another name.".into());}
    let id=SystemTime::now().duration_since(UNIX_EPOCH).map_err(|e|e.to_string())?.as_nanos();
    let temp=folder.join(format!(".saving-{id}"));
    fs::create_dir(&temp).map_err(|e|e.to_string())?;
    let result=(||->Result<(),String>{
        for (i,p) in a.sources.iter_mut().enumerate(){
            if let ItemKind::Media(m)=&mut p.kind && let MediaRef::File{path}=&mut m.media{
                let ext=Path::new(path.as_str()).extension().and_then(|x|x.to_str()).ok_or("Missing file extension")?;
                let file=format!("source-{i}-asset.{ext}");
                fs::copy(path.as_str(),temp.join(&file)).map_err(|e|format!("Media copy failed: {e}"))?;
                *path=file;
            }
        }
        let bytes=serde_json::to_vec(&a).map_err(|e|e.to_string())?;
        if bytes.len()>64*1024*1024{return Err("Asset settings exceed 64 MB.".into());}
        fs::write(temp.join("asset.json"),bytes).map_err(|e|e.to_string())?;
        fs::rename(&temp,&dest).map_err(|e|e.to_string())
    })();
    if let Err(e)=result{let _=fs::remove_dir_all(&temp);return Err(e);}
    Ok(dest)
}
fn place(s:&mut Session,dir:&Path)->Result<(),String>{
    let file=dir.join("asset.json");
    if fs::metadata(&file).map_err(|e|e.to_string())?.len()>64*1024*1024{return Err("Asset settings exceed 64 MB.".into());}
    let a:Asset=serde_json::from_slice(&fs::read(file).map_err(|e|e.to_string())?).map_err(|e|e.to_string())?;
    let length=span(&a)?;
    let at=s.playhead();
    let end=Tick(length.checked_mul(a.copies as i64).and_then(|v|at.0.checked_add(v)).ok_or("Asset duration overflow")?);
    let seq=s.state.active_sequence.ok_or("Open a timeline first.")?;
    let fail=|msg:&str|EngineError::Other(msg.to_owned());
    s.edit_group("Add Graphic Asset",|s|{
        let mut sources=HashMap::new();
        for (index,p) in a.sources.iter().enumerate(){
            let id=match &p.kind{
                ItemKind::Media(m)=>{
                    let MediaRef::File{path}=&m.media else{return Err(fail("Invalid asset source"));};
                    if !component(path)||!path.starts_with(&format!("source-{index}-asset.")){return Err(fail("Invalid media filename"));}
                    let source=dir.join(path);
                    if !source.is_file(){return Err(fail("Missing library media. Restore the saved folder."));}
                    let r=s.execute("file.import",json!({"paths":[source]}))?;
                    let id=ItemId(r["items"][0].as_u64().ok_or_else(||fail("Cannot import saved media"))?);
                    s.edit("Restore interpretation",|pr,_|{
                        let media=pr.item_mut(id).and_then(|p|p.as_media_mut()).ok_or_else(||fail("Expected media"))?;
                        media.interpret=m.interpret.clone();
                        Ok(())
                    })?;
                    id
                }
                ItemKind::Graphic{..}|ItemKind::AdjustmentLayer{..}=>s.edit("Restore graphic",|pr,_|Ok(pr.add_item(&p.name,p.label.clone(),p.kind.clone(),None)))?,
                _=>return Err(fail("Unsupported source in saved asset")),
            };
            sources.insert(p.id,id);
        }
        let mut destinations=HashMap::new();
        for video in [true,false]{
            let lanes:Vec<_>=a.lanes.iter().filter(|l|l.video==video).collect();
            let Some(first)=lanes.iter().map(|l|l.index).min() else{continue;};
            let kind=if video{TrackKind::Video}else{TrackKind::Audio};
            let tracks=s.active_sequence().ok_or(EngineError::NoSequence)?.tracks(kind);
            let mut base=first.min(tracks.len());
            if video{
                for (i,t) in tracks.iter().enumerate(){
                    if t.items.iter().any(|c|c.start<end && c.end()>at){base=base.max(i+1);}
                }
            }
            while lanes.iter().any(|l|tracks.get(base+l.index-first).is_some_and(|t|
                t.locked||t.items.iter().any(|c|c.start<end && c.end()>at)||t.transitions.iter().any(|c|c.start<end&&c.end()>at))){
                base+=1;
            }
            let need=base+lanes.iter().map(|l|l.index-first).max().unwrap_or(0)+1;
            let extra=need.saturating_sub(tracks.len());
            if extra>0{
                let counts=if video{json!({"video":extra,"audio":0})}else{json!({"video":0,"audio":extra})};
                s.execute("sequence.addTracks",counts)?;
            }
            for l in lanes{destinations.insert((video,l.index),base+l.index-first);}
        }
        s.edit("Restore saved clips",|pr,state|{
            let mut selected=Vec::new();
            let group=(a.copies>1||a.lanes.iter().map(|l|l.clips.len()).sum::<usize>()>1).then(||pr.alloc_id());
            for repeat in 0..a.copies{
                let offset=Tick(at.0+repeat as i64*length);
                let mut ids=HashMap::new();
                let mut links=HashMap::new();
                for lane in &a.lanes{
                    for c in &lane.clips{ids.insert(c.id,ClipId(pr.alloc_id()));}
                }
                for l in &a.lanes{
                    let mut clips=l.clips.clone();
                    let mut transitions=l.transitions.clone();
                    for c in &mut clips{
                        c.id=ids[&c.id];
                        c.item=*sources.get(&c.item).ok_or_else(||fail("Missing source mapping"))?;
                        c.start+=offset;
                        c.link=c.link.map(|old|*links.entry(old).or_insert_with(||pr.alloc_id()));
                        c.group=group;
                        for m in &mut c.markers{m.id=MarkerId(pr.alloc_id());}
                        selected.push(c.id);
                    }
                    for t in &mut transitions{
                        t.id=TransitionId(pr.alloc_id());t.start+=offset;
                        t.from=t.from.and_then(|id|ids.get(&id).copied());
                        t.to=t.to.and_then(|id|ids.get(&id).copied());
                    }
                    let kind=if l.video{TrackKind::Video}else{TrackKind::Audio};
                    let tr=pr.sequence_mut(seq).ok_or(EngineError::NoSequence)?.tracks_mut(kind)
                        .get_mut(destinations[&(l.video,l.index)]).ok_or_else(||fail("No available track"))?;
                    tr.items.extend(clips);tr.transitions.extend(transitions);tr.sort();
                }
            }
            pr.sequence(seq).ok_or(EngineError::NoSequence)?.check().map_err(EngineError::Other)?;
            state.selection=selected;state.selected_effect=None;state.transition_selection.clear();
            Ok(())
        })
    }).map_err(|e|e.to_string())
}

type Pending=Arc<Mutex<Option<Result<PathBuf,String>>>>;
#[derive(Clone)]
struct Browser{
    name:String,category:String,filter:String,query:String,copies:usize,
    entries:Vec<(String,String,PathBuf)>,message:String,pending:Option<Pending>,saving:bool,
}
fn folders(dir:&Path)->Vec<String>{
    let mut names:Vec<_>=fs::read_dir(dir).into_iter().flatten().filter_map(Result::ok)
        .filter(|e|e.file_type().is_ok_and(|t|t.is_dir()))
        .filter_map(|e|e.file_name().into_string().ok()).filter(|v|component(v)).collect();
    names.sort_by_cached_key(|s|s.to_lowercase());names
}
fn list(root:&Path)->Vec<(String,String,PathBuf)>{
    let mut entries=Vec::new();
    for cat in folders(root){
        for name in folders(&root.join(&cat)){
            let path=root.join(&cat).join(&name);
            if path.join("asset.json").is_file(){entries.push((cat.clone(),name,path));}
        }
    }
    entries
}
pub fn show(app:&mut FilmcraftApp,ui:&mut Ui,rect:Rect){
    let mut ui=ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(9.0)).id_salt("graphic-assets"));
    let Some(root)=std::env::current_exe().ok().and_then(|p|p.parent().map(|d|d.join("Graphic Assets"))) else{ui.label("Library path unavailable");return;};
    let key=egui::Id::new("graphic-assets-library");
    let ctx=ui.ctx().clone();
    let mut b=ctx.data(|d|d.get_temp::<Browser>(key)).unwrap_or_else(||Browser{
        name:String::new(),category:"Logos".into(),filter:String::new(),query:String::new(),copies:1,
        entries:list(&root),message:String::new(),pending:None,saving:false,
    });
    if let Some(slot)=b.pending.clone(){
        let done=match slot.lock(){Ok(mut v)=>v.take(),Err(_)=>Some(Err("Save interrupted.".into()))};
        if let Some(result)=done{
            b.pending=None;
            match result{
                Ok(_)=>{b.entries=list(&root);b.saving=false;b.filter=b.category.clone();b.query.clear();b.message=format!("Saved {}",b.name);}
                Err(e)=>b.message=e,
            }
        }else{ctx.request_repaint_after(std::time::Duration::from_millis(300));}
    }
    ui.horizontal_wrapped(|ui|{
        ui.heading(tl!("Graphic Assets"));
        let r=ui.add_enabled(b.pending.is_none()&&!b.saving,egui::Button::new(tl!("Save Asset")));
        app.auto.add_response("assets.save",&r,"Save Asset");
        if r.clicked(){
            b.name=app.session.active_sequence().and_then(|q|app.session.state.selection.first().and_then(|id|q.find_item(*id)))
                .map(|(_,c)|Path::new(&c.name).file_stem().unwrap_or_default().to_string_lossy().to_string()).unwrap_or_default();
            b.copies=1;b.saving=true;b.message.clear();
        }
        if ui.button(tl!("Refresh")).clicked(){b.entries=list(&root);}
        #[cfg(windows)]
        if ui.button(tl!("Open folder")).clicked(){
            if let Err(e)=fs::create_dir_all(&root).and_then(|_|std::process::Command::new("explorer.exe").arg(&root).spawn()){b.message=e.to_string();}
        }
    });
    if !b.message.is_empty(){ui.label(&b.message);}
    ui.separator();
    egui::ScrollArea::vertical().id_salt(("graphic-library",b.saving)).show(&mut ui,|ui|{
        if b.pending.is_some(){ui.spinner();ui.label(tl!("Copying media into your library…"));return;}
        if b.saving{
            ui.label(format!("{} selected clips",app.session.state.selection.len()));
            ui.label(tl!("Asset name"));ui.text_edit_singleline(&mut b.name);
            ui.label(tl!("Category"));
            ui.text_edit_singleline(&mut b.category);
            ui.horizontal_wrapped(|ui|{
                for cat in ["Logos","Overlays","Lower thirds","Animations"]{
                    if ui.selectable_label(b.category==cat,cat).clicked(){b.category=cat.into();}
                }
            });
            ui.horizontal_wrapped(|ui|{
                ui.label(tl!("Play selection this many times"));
                ui.add(egui::DragValue::new(&mut b.copies).range(1..=1000));
            });
            ui.label(tl!("Use 1 if the selection already includes the whole loop."));
            ui.horizontal_wrapped(|ui|{
                let r=ui.add_enabled(!app.session.state.selection.is_empty()&&component(&b.name)&&component(&b.category),egui::Button::new(tl!("Save to library")));
                app.auto.add_response("assets.confirm",&r,"Save to library");
                if r.clicked(){
                    match capture(&app.session,b.name.clone(),b.copies){
                        Err(e)=>b.message=e,
                        Ok(a)=>{
                            let slot:Pending=Arc::default();let sender=slot.clone();
                            let home=root.clone();let category=b.category.clone();let repaint=ctx.clone();
                            match std::thread::Builder::new().name("graphic-asset-save".into()).spawn(move||{
                                let result=save(&home,&category,a);
                                if let Ok(mut value)=sender.lock(){*value=Some(result);}
                                repaint.request_repaint();
                            }){
                                Ok(_)=>{b.pending=Some(slot);b.message.clear();}
                                Err(e)=>b.message=e.to_string(),
                            }
                        }
                    }
                }
                if ui.button(tl!("Cancel")).clicked(){b.saving=false;b.message.clear();}
            });
            return;
        }
        ui.add(egui::TextEdit::singleline(&mut b.query).desired_width(f32::INFINITY).hint_text(tl!("Search graphic assets")));
        ui.horizontal_wrapped(|ui|{
            if ui.selectable_label(b.filter.is_empty(),tl!("All")).clicked(){b.filter.clear();}
            let mut previous="";
            for (category,_,_) in &b.entries{
                if category.as_str()==previous{continue;}
                previous=category.as_str();
                if ui.selectable_label(&b.filter==category,category.as_str()).clicked(){b.filter=category.clone();}
            }
        });
        if b.entries.is_empty(){ui.label(tl!("Select a timeline graphic or a run of clips and choose Save Asset."));return;}
        ui.weak(tl!("Double-click an asset to add it at the playhead."));
        let query=b.query.trim().to_lowercase();
        let mut found=false;
        for (i,(cat,name,dir)) in b.entries.iter().enumerate(){
            if (!b.filter.is_empty()&&cat!=&b.filter)||!format!("{cat} {name}").to_lowercase().contains(&query){continue;}
            found=true;
            let r=ui.add_sized([ui.available_width(),36.0],egui::Button::new(format!("{name}  ·  {cat}")).truncate()).on_hover_text(dir.display().to_string());
            app.auto.add_response(&format!("assets.place.{i}"),&r,name);
            if r.double_clicked() || (r.has_focus() && ui.input(|i|i.key_pressed(egui::Key::Enter))){
                b.message=match place(&mut app.session,dir){Ok(())=>format!("Added {name}"),Err(e)=>e};
            }
        }
        if !found{ui.label(tl!("No matching graphics."));}
    });
    ctx.data_mut(|d|d.insert_temp(key,b));
}

#[cfg(test)]
mod tests{
    use super::*;
    fn demo()->Session{
        let mut s=Session::default();
        s.execute("file.openDemoProject",json!({})).unwrap();s
    }
    #[test]
    fn media_converter_graphic_asset_reuses_copied_source_across_projects(){
        let temp=tempfile::tempdir().unwrap();
        let path=temp.path().join("logo.png");
        image::RgbaImage::from_pixel(32,32,image::Rgba([23u8,40,55,128])).save(&path).unwrap();
        let mut original=demo();
        original.execute("edit.pasteMedia",json!({"paths":[path]})).unwrap();
        let a=capture(&original,"CBC spin".into(),3).unwrap();
        let duration=span(&a).unwrap();
        let effects=a.lanes[0].clips[0].effects.clone();
        let dir=save(temp.path(),"Logos",a).unwrap();
        drop(original);
        fs::remove_file(&path).unwrap();
        assert_eq!(list(temp.path()).len(),1);
        let mut target=demo();
        let start=target.playhead();
        let before=target.project.items.len();
        place(&mut target,&dir).unwrap();
        let q=target.active_sequence().unwrap();
        assert_eq!(target.state.selection.len(),3);
        for (n,id) in target.state.selection.iter().enumerate(){
            let (_,clip)=q.find_item(*id).unwrap();
            assert_eq!(clip.start,Tick(start.0+n as i64*duration));
            assert_eq!(clip.duration,Tick(duration));
            assert_eq!(clip.effects,effects);
            assert!(clip.group.is_some());
        }
        target.undo().unwrap();
        assert_eq!(target.project.items.len(),before);
        fs::remove_file(dir.join("source-0-asset.png")).unwrap();
        assert!(place(&mut target,&dir).is_err());
        assert_eq!(target.project.items.len(),before);
    }
    #[test]
    fn media_converter_graphic_asset_rejects_escaping_names(){
        for name in ["..","..\\Music","../Logos","C:\\Assets","", "bad."]{assert!(!component(name));}
        assert!(component("CBC Logos"));
    }
}
