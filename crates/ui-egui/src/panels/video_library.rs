//! The video banks live beside the Windows executable, outside projects.
use crate::FilmcraftApp;
use egui::{Rect,Ui};

#[cfg(not(windows))]
pub fn show(_: &mut FilmcraftApp, ui:&mut Ui, rect:Rect) {
    let mut ui=ui.new_child(egui::UiBuilder::new().max_rect(rect));
    ui.label(tl!("Video libraries require the JackCraft Windows build."));
}

#[cfg(windows)]
pub use desktop::{show,poll,menu};

#[cfg(windows)]
mod desktop {
    use super::*;
    use std::{fs, path::{Path,PathBuf}, process::Command, os::windows::process::CommandExt,
        sync::{Arc,Mutex}, time::{Duration,Instant,SystemTime}};
    use serde_json::json;
    const BANKS:[&str;2]=["Footage","B-Roll"];
    const DAY:Duration=Duration::from_secs(86400);
    fn library(home:&Path, bank:usize)->PathBuf {home.join("Videos").join(BANKS[bank])}
    use super::super::sound::desktop::{executable,video_id,ffmpeg,command,update};

    use filmcraft_project::{ClipId,MediaRef};
    fn mp4(p:&Path)->bool{
        p.extension().is_some_and(|e|e.eq_ignore_ascii_case("mp4")) && fs::symlink_metadata(p).is_ok_and(|m|m.is_file()&&m.len()>0)
    }
    fn scan(dir:&Path)->Result<Vec<PathBuf>,String>{
        fs::create_dir_all(dir).map_err(|e|e.to_string())?;
        let mut paths:Vec<_>=fs::read_dir(dir).map_err(|e|e.to_string())?.flatten()
            .map(|e|e.path()).filter(|p|mp4(p)).collect();
        paths.sort_by_cached_key(|p|p.to_string_lossy().to_lowercase());
        Ok(paths)
    }
    fn archive(original:&Path)->PathBuf{
        original.with_extension("versions")
    }
    fn versions(original:&Path)->Vec<PathBuf>{
        let mut files:Vec<_>=fs::read_dir(archive(original)).into_iter().flatten().flatten().map(|e|e.path())
            .filter(|p|mp4(p)&&p.file_stem().and_then(|n|n.to_str()).is_some_and(|n|n.starts_with("Edit-"))).collect();
        files.sort();files.reverse();files
    }
    fn original_for(home:&Path,path:&Path)->Option<PathBuf>{
        let file=path.canonicalize().ok()?;
        if !mp4(&file){return None;}
        let parent=file.parent()?;
        for bank in 0..BANKS.len(){
            let Ok(dir)=library(home,bank).canonicalize() else{continue;};
            if parent==dir{return Some(file);}
            if parent.parent()==Some(dir.as_path()) && parent.extension().is_some_and(|e|e=="versions"){
                let original=parent.with_extension("mp4");
                if mp4(&original){return Some(original);}
            }
        }
        None
    }
    fn download(home:&Path,bank:usize,id:&str)->Result<String,String>{
        let dir=library(home,bank);
        let suffix=format!("[{id}].mp4");
        if scan(&dir)?.iter().any(|p|p.to_string_lossy().ends_with(&suffix)){return Ok(format!("Already in {}.",BANKS[bank]));}
        let ff=ffmpeg(home).ok_or("Locate FFmpeg in Media Converter and keep ffprobe.exe alongside it.")?;
        let stamp=SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_err(|e|e.to_string())?.as_nanos();
        let work=dir.join(format!(".fetch-{stamp}"));
        fs::create_dir(&work).map_err(|e|e.to_string())?;
        let result=(||->Result<String,String>{
            let mut cmd=command(home);
            cmd.current_dir(&work).args(["--no-playlist","--no-progress","--windows-filenames","--no-overwrites",
                "--match-filter","!is_live","-f","bv[vcodec^=avc1]+ba[acodec^=mp4a]/b[vcodec^=avc1][acodec^=mp4a]/bv+ba/b/bv",
                "--merge-output-format","mkv","--output","%(title).72B [%(id)s].%(ext)s","--ffmpeg-location"]).arg(&ff);
            if let Some(profile)=std::env::var_os("USERPROFILE"){
                let deno=PathBuf::from(profile).join("AppData/Local/Microsoft/WinGet/Links/deno.exe");
                if deno.is_file(){cmd.arg("--js-runtimes").arg(format!("deno:{}",deno.display()));}
            }
            let out=cmd.arg("--").arg(format!("https://www.youtube.com/watch?v={id}")).output().map_err(|e|e.to_string())?;
            if !out.status.success(){return Err(String::from_utf8_lossy(&out.stderr).lines().rev().find(|l|l.contains("ERROR:")).unwrap_or("Download failed. Check the video link and Deno.").chars().take(260).collect());}
            let source=fs::read_dir(&work).map_err(|e|e.to_string())?.flatten().map(|e|e.path())
                .find(|p|p.is_file()&&p.file_stem().is_some_and(|s|s.to_string_lossy().ends_with(&format!("[{id}]"))))
                .ok_or("No video downloaded. Use a finished, accessible video.")?;
            let target=dir.join(source.file_name().ok_or("No filename")?).with_extension("mp4");
            let temp=work.join("ready.mp4");
            convert(&ff,&source,&temp)?;
            if target.exists(){return Err("Video already exists.".into());}
            fs::rename(temp,&target).map_err(|e|e.to_string())?;
            Ok(format!("Saved to {}. Click to insert.",BANKS[bank]))
        })();
        let _=fs::remove_dir_all(work);result
    }
    fn codec(ff:&Path,file:&Path,stream:&str)->Result<String,String>{
        let r=Command::new(ff.with_file_name("ffprobe.exe")).creation_flags(0x08000000)
            .args(["-v","error","-select_streams",stream,"-show_entries","stream=codec_name","-of","csv=p=0"])
            .arg(file).output().map_err(|e|e.to_string())?;
        if !r.status.success(){return Err("Cannot read video.".into());}
        Ok(String::from_utf8_lossy(&r.stdout).trim().to_owned())
    }
    fn convert(ff:&Path,source:&Path,target:&Path)->Result<(),String>{
        let video=codec(ff,source,"v:0")?;
        let audio=codec(ff,source,"a:0")?;
        if video.is_empty(){return Err("No video stream.".into());}
        let mut cmd=Command::new(ff);
        cmd.creation_flags(0x08000000).args(["-v","error","-nostdin","-n","-i"]).arg(source).args(["-map","0:v:0","-map","0:a:0?"]);
        if video=="h264"{cmd.args(["-c:v","copy"]);}else{cmd.args(["-c:v","libx264","-crf","18","-pix_fmt","yuv420p","-vf","pad=ceil(iw/2)*2:ceil(ih/2)*2"]);}
        if audio=="aac"{cmd.args(["-c:a","copy"]);}else{cmd.args(["-c:a","aac","-b:a","192k"]);}
        let out=cmd.args(["-movflags","+faststart"]).arg(target).output().map_err(|e|e.to_string())?;
        if !out.status.success()||codec(ff,target,"v:0")? != "h264"||(!audio.is_empty()&&codec(ff,target,"a:0")? != "aac"){
            return Err("Could not create a verified H.264 MP4. Check FFmpeg and disk space.".into());
        }
        Ok(())
    }

    #[derive(Clone)]
    struct Render{job:u64,temp:PathBuf,final_path:PathBuf}
    fn key()->egui::Id{egui::Id::new("video-library-render")}
    pub fn menu(app:&mut FilmcraftApp,ctx:&egui::Context,ui:&mut Ui,id:ClipId){
        let Some((track,c))=app.session.active_sequence().and_then(|q|q.find_item(id)) else{return;};
        if !app.session.active_sequence().is_some_and(|q|q.video_tracks.iter().any(|t|t.id==track)){return;}
        let Some(m)=app.session.project.item(c.item).and_then(|p|p.as_media()) else{return;};
        let MediaRef::File{path}=&m.media else{return;};
        let Ok(exe)=std::env::current_exe() else{return;};
        let Some(original)=exe.parent().and_then(|home|original_for(home,Path::new(path))) else{return;};
        let busy=ctx.data(|d|d.get_temp::<Render>(key()).is_some());
        let r=ui.add_enabled(!busy,egui::Button::new(tl!("Update saved video"))).on_hover_text(tl!("Save this clip and linked audio as the latest MP4. Earlier versions are kept."));
        app.auto.add_response("timeline.clipMenu.updateVideo",&r,"Update saved video");
        if r.clicked(){
            ui.close();
            let result=(||->Result<Render,String>{
                let dir=archive(&original);
                fs::create_dir_all(&dir).map_err(|e|e.to_string())?;
                let stamp=SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_err(|e|e.to_string())?.as_nanos();
                let temp=dir.join(format!("Pending-{stamp}.mp4"));
                let final_path=dir.join(format!("Edit-{stamp}.mp4"));
                let job=filmcraft_engine::export_tools::export_library_clip(&mut app.session,id,&temp.to_string_lossy()).map_err(|e|e.to_string())?;
                Ok(Render{job,temp,final_path})
            })();
            match result{
                Ok(render)=>{ctx.data_mut(|d|d.insert_temp(key(),render));app.ui.status="Rendering saved video…".into();ctx.request_repaint();}
                Err(e)=>app.ui.status=e,
            }
        }
    }
    pub fn poll(app:&mut FilmcraftApp,ctx:&egui::Context){
        let Some(render)=ctx.data(|d|d.get_temp::<Render>(key())) else{return;};
        let info=app.session.jobs.iter().find(|j|j.id==render.job).map(|j|j.to_json());
        if info.as_ref().is_some_and(|v|v["finished"]!=true){ctx.request_repaint_after(Duration::from_millis(350));return;}
        ctx.data_mut(|d|d.remove::<Render>(key()));
        let result=(||->Result<(),String>{
            let job=info.ok_or("Export interrupted. Previous version kept.")?;
            if let Some(e)=job["result"]["error"].as_str(){return Err(e.into());}
            let jobs=app.session.execute("jobs.list",json!({})).map_err(|e|e.to_string())?;
            let live=jobs.as_array().and_then(|js|js.iter().find(|j|j["id"].as_u64()==Some(render.job))).ok_or("Export status unavailable")?;
            if live["offlineMedia"].as_array().is_some_and(|v|!v.is_empty())||!mp4(&render.temp){return Err("Missing media or incomplete render. Earlier version kept.".into());}
            if render.final_path.exists(){return Err("Saved version already exists.".into());}
            fs::rename(&render.temp,&render.final_path).map_err(|e|e.to_string())
        })();
        app.ui.status=match result{Ok(())=>"Video updated. Previous versions kept in the library.".into(),Err(e)=>format!("Video update failed: {e}")};
    }
    type ResultSlot=Arc<Mutex<Option<Result<String,String>>>>;
    #[derive(Default,Clone)]
    struct Video {
        bank:usize, query:String, link:String, message:String,
        files:Arc<Vec<(PathBuf,Vec<PathBuf>)>>, next_scan:Option<Instant>,next_check:Option<Instant>,
        pending:Option<ResultSlot>,downloading:bool,
    }
    fn start(s:&mut Video,ctx:&egui::Context,home:PathBuf,id:Option<String>){
        let slot:ResultSlot=Arc::default();
        let sender=slot.clone();
        let ctx=ctx.clone();
        let bank=s.bank;
        let downloading=id.is_some();
        let worker=std::thread::Builder::new().name("video-bank".into()).spawn(move||{
            let check=update(&home);
            let outcome=if let Some(id)=id{
                download(&home,bank,&id).map(|msg|match check{Ok(())=>msg,Err(e)=>format!("{msg} {e}")})
            }else{check.map(|()|String::new())};
            if let Ok(mut result)=sender.lock(){*result=Some(outcome);}
            ctx.request_repaint();
        });
        match worker{
            Ok(_)=>{s.pending=Some(slot);s.downloading=downloading;s.next_check=Some(Instant::now()+DAY);s.message.clear();}
            Err(e)=>s.message=e.to_string(),
        }
    }
    fn place(session:&mut filmcraft_engine::Session,path:&Path)->Result<String,String>{
        if session.active_sequence().is_none(){return Err("Open a timeline first.".into());}
        if !path.is_file(){return Err("File moved or missing. Refresh the library.".into());}
        let result=session.execute("edit.pasteMedia",json!({"paths":[path],"place":true,"insert":false})).map_err(|e|e.to_string())?;
        if !result["clips"].as_array().is_some_and(|v|!v.is_empty()){return Err("No video placed. Check the file format.".into());}
        Ok(format!("Added {}",path.file_name().unwrap_or_default().to_string_lossy()))
    }
    pub fn show(app:&mut FilmcraftApp,ui:&mut Ui,rect:Rect){
        let mut ui=ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(10.0)).id_salt("video-bank"));
        let Ok(exe)=std::env::current_exe() else{ui.label("Cannot locate JackCraft.");return;};
        let Some(home)=exe.parent() else{return;};
        let ctx=ui.ctx().clone();
        let key=egui::Id::new("jackcraft-video-state");
        let mut s=ctx.data(|d|d.get_temp::<Video>(key)).unwrap_or_default();
        let now=Instant::now();
        if let Some(slot)=s.pending.clone(){
            let result=match slot.lock(){Ok(mut v)=>v.take(),Err(_)=>Some(Err("Audio task stopped.".into()))};
            if let Some(result)=result{
                if result.is_ok() && s.downloading{s.link.clear();}
                s.message=result.unwrap_or_else(|e|e);
                s.pending=None;s.next_scan=None;
            }else{ctx.request_repaint_after(Duration::from_millis(300));}
        }
        let installed=executable(home).is_file();
        if installed&&s.pending.is_none()&&s.next_check.is_none_or(|t|now>=t){
            start(&mut s,&ctx,home.to_path_buf(),None);
        }
        ctx.request_repaint_after(Duration::from_secs(4));
        ui.spacing_mut().item_spacing.y=6.0;
        ui.horizontal_wrapped(|ui|{
            for (index,name) in BANKS.iter().enumerate(){
                let r=ui.selectable_label(s.bank==index,egui::RichText::new(*name).strong().size(15.0));
                app.auto.add_response(&format!("video.bank.{index}"),&r,name);
                if r.clicked()&&s.bank!=index{s.bank=index;s.query.clear();s.next_scan=None;}
            }
        });
        let dir=library(home,s.bank);
        if s.next_scan.is_none_or(|t|now>=t){
            match scan(&dir){Ok(files)=>s.files=Arc::new(files.into_iter().map(|p|{let h=versions(&p);(p,h)}).collect()),Err(e)=>{s.files=Arc::default();s.message=e;}}
            s.next_scan=Some(now+Duration::from_secs(4));
        }
        ui.separator();
        ui.add_enabled(!s.downloading||s.pending.is_none(),egui::TextEdit::singleline(&mut s.link).desired_width(f32::INFINITY).hint_text(tl!("Paste a YouTube link")));
        let id=video_id(&s.link).map(str::to_owned);
        ui.horizontal_wrapped(|ui|{
            let label=format!("Save to {}",BANKS[s.bank]);
            let r=ui.add_enabled(installed&&s.pending.is_none()&&id.is_some(),egui::Button::new(label.as_str()).min_size(egui::vec2(0.0,28.0)));
            app.auto.add_response("video.download",&r,&label);
            if r.clicked(){start(&mut s,&ctx,home.to_path_buf(),id.clone());}
            if s.pending.is_some(){
                ui.spinner();ui.label(if s.downloading{"Saving video…"}else{"Checking yt-dlp…"});
            }
            if ui.button(tl!("Open folder")).clicked(){
                if let Err(e)=Command::new("explorer.exe").arg(&dir).spawn(){s.message=e.to_string();}
            }
        });
        if !installed{ui.label(format!("Install yt-dlp at {}",executable(home).display()));}
        else if !s.link.trim().is_empty()&&id.is_none(){ui.label(tl!("Use a single YouTube video link."));}
        if !s.message.is_empty(){ui.label(&s.message);}
        ui.separator();
        ui.add(egui::TextEdit::singleline(&mut s.query).desired_width(f32::INFINITY).hint_text(tl!("Search videos")));
        let query=s.query.trim().to_lowercase();
        let files:Vec<_>=s.files.iter().filter(|(p,_)|p.file_name().unwrap_or_default().to_string_lossy().to_lowercase().contains(&query)).collect();
        if files.is_empty(){ui.weak(if query.is_empty(){"Save a link or drop video files into this folder."}else{"No matching videos."});}
        else{ui.weak(format!("{} files · Click to add at playhead",files.len()));}
        egui::ScrollArea::vertical().id_salt(("bank",s.bank)).show_rows(&mut ui,28.0,files.len(),|ui,rows|{
            for i in rows{
                let (original,history)=files[i];
                let path=history.first().unwrap_or(original);
                let mut name=original.file_name().unwrap_or_default().to_string_lossy().into_owned();
                if !history.is_empty(){name.push_str(&format!(" · v{}",history.len()+1));}
                let r=ui.add_sized([ui.available_width(),28.0],egui::Button::new(name.as_str()).truncate()).on_hover_text(path.display().to_string());
                app.auto.add_response(&format!("video.add.{}.{}",s.bank,i),&r,name.as_str());
                if r.clicked(){
                    let latest=versions(original);
                    s.message=place(&mut app.session,latest.first().unwrap_or(original)).unwrap_or_else(|e|e);
                }
                r.context_menu(|ui|{
                    if ui.button(tl!("Insert original")).clicked(){s.message=place(&mut app.session,original).unwrap_or_else(|e|e);ui.close();}
                    for (n,version) in history.iter().enumerate(){
                        if ui.button(format!("Insert version {}",history.len()+1-n)).clicked(){s.message=place(&mut app.session,version).unwrap_or_else(|e|e);ui.close();}
                    }
                    if !history.is_empty()&&ui.button(tl!("Open archive")).clicked(){
                        let _=Command::new("explorer.exe").arg(archive(original)).spawn();ui.close();
                    }
                });
            }
        });
        ctx.data_mut(|d|d.insert_temp(key,s));
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn media_converter_video_archive_ignores_incomplete_and_foreign_sources(){
            let temp=tempfile::tempdir().unwrap();
            let root=temp.path();
            let dir=library(root,0);
            assert!(scan(&dir).unwrap().is_empty());
            let original=dir.join("ABC [123456789ab].mp4");
            fs::write(&original,b"original").unwrap();
            let folder=archive(&original);
            fs::create_dir(&folder).unwrap();
            fs::write(folder.join("Pending-5.mp4"),b"partial").unwrap();
            fs::write(folder.join("Edit-4.mp4"),b"").unwrap();
            let first=folder.join("Edit-1.mp4");
            let second=folder.join("Edit-2.mp4");
            fs::write(&first,b"first").unwrap();
            fs::write(&second,b"second").unwrap();
            assert_eq!(versions(&original),vec![second.clone(),first.clone()]);
            assert_eq!(original_for(root,&first),Some(original.canonicalize().unwrap()));
            assert_eq!(original_for(root,&second),Some(original.canonicalize().unwrap()));
            assert_eq!(fs::read(&original).unwrap(),b"original");
            let other=root.join("foreign.mp4");
            fs::write(&other,b"foreign").unwrap();
            assert!(original_for(root,&other).is_none());
            assert!(scan(&library(root,1)).unwrap().is_empty());
        }
        #[test]
        fn media_converter_video_mp4_with_sound(){
            if Command::new("ffmpeg.exe").arg("-version").output().is_err(){
                assert!(std::env::var_os("JACKCRAFT_REQUIRE_FFMPEG_TEST").is_none());return;
            }
            let dir=tempfile::tempdir().unwrap();
            let src=dir.path().join("source.mkv");
            let dest=dir.path().join("result.mp4");
            let ff=Path::new("ffmpeg.exe");
            assert!(Command::new(ff).args(["-v","error","-f","lavfi","-i","color=red:s=64x64:d=0.4","-f","lavfi","-i","sine=duration=0.4","-c:v","mpeg4","-c:a","pcm_s16le"]).arg(&src).status().unwrap().success());
            convert(ff,&src,&dest).unwrap();
            assert_eq!(codec(ff,&dest,"v:0").unwrap(),"h264");
            assert_eq!(codec(ff,&dest,"a:0").unwrap(),"aac");
            let copy=dir.path().join("copy.mp4");
            convert(ff,&dest,&copy).unwrap();
            assert!(mp4(&copy));
        }
    }
}
