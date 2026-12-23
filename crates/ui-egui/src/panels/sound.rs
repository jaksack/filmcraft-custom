//! The two sound banks live beside the Windows executable, outside projects.
use crate::FilmcraftApp;
use egui::{Rect,Ui};

#[cfg(not(windows))]
pub fn show(_: &mut FilmcraftApp, ui:&mut Ui, rect:Rect) {
    let mut ui=ui.new_child(egui::UiBuilder::new().max_rect(rect));
    ui.label(tl!("Sound libraries require the JackCraft Windows build."));
}

#[cfg(windows)]
pub use desktop::show;

#[cfg(windows)]
pub(crate) mod desktop {
    use super::*;
    use std::{fs, path::{Path,PathBuf}, process::{Command,Stdio}, os::windows::process::CommandExt,
        sync::{Arc,Mutex}, time::{Duration,Instant,SystemTime}};
    use serde_json::json;
    const BANKS:[&str;2]=["Sound Effects","Music"];
    const DAY:Duration=Duration::from_secs(86400);
    fn library(home:&Path, bank:usize)->PathBuf {home.join("Audios").join(BANKS[bank])}
    pub(crate) fn executable(home:&Path)->PathBuf {home.join("YT-DLP").join("yt-dlp.exe")}
    fn audio(path:&Path)->bool {
        path.extension().and_then(|x|x.to_str()).is_some_and(|x|
            matches!(x.to_ascii_lowercase().as_str(),"wav"|"mp3"|"flac"|"m4a"|"aac"|"ogg"|"opus"|"aif"|"aiff"))
    }
    fn scan(dir:&Path)->Result<Vec<PathBuf>,String>{
        fs::create_dir_all(dir).map_err(|e|e.to_string())?;
        let mut paths=Vec::new();
        for entry in fs::read_dir(dir).map_err(|e|e.to_string())? {
            let entry=entry.map_err(|e|e.to_string())?;
            if entry.file_type().is_ok_and(|t|t.is_file()) && audio(&entry.path()) &&
                entry.metadata().is_ok_and(|m|m.len()>0) {paths.push(entry.path());}
        }
        paths.sort_by_cached_key(|p|p.to_string_lossy().to_lowercase());
        Ok(paths)
    }
    // Rebuild a single canonical HTTPS watch link. No extra arguments, playlists or arbitrary hosts.
    pub(crate) fn video_id(input:&str)->Option<&str>{
        let raw=input.trim();
        let link=raw.strip_prefix("https://").or_else(||raw.strip_prefix("http://")).unwrap_or(raw);
        let (host,tail)=link.split_once('/')?;
        let tail=tail.split('#').next()?;
        let path=tail.split('?').next()?.trim_end_matches('/');
        let id=match host.to_ascii_lowercase().as_str(){
            "youtu.be"|"www.youtu.be"=>path,
            "youtube.com"|"www.youtube.com"|"music.youtube.com"|"m.youtube.com"=>{
                if path=="watch" {
                    tail.split_once('?')?.1.split('&').find_map(|x|x.strip_prefix("v="))?
                }else{path.strip_prefix("shorts/").or_else(||path.strip_prefix("embed/")).or_else(||path.strip_prefix("live/"))?}
            }
            _=>return None,
        };
        (id.len()==11 && id.bytes().all(|c|c.is_ascii_alphanumeric()||c==b'-'||c==b'_')).then_some(id)
    }
    pub(crate) fn ffmpeg(home:&Path)->Option<PathBuf>{
        let configured=filmcraft_engine::autosave::default_data_dir()
            .and_then(|p|fs::read_to_string(p.join("ffmpeg-path.txt")).ok())
            .map(|s|PathBuf::from(s.trim()));
        let mut choices=vec![home.join("FFmpeg/bin/ffmpeg.exe"),home.join("FFmpeg/ffmpeg.exe")];
        if let Some(path)=configured{choices.insert(0,path);}
        if let Some(path)=std::env::var_os("PATH"){
            choices.extend(std::env::split_paths(&path).filter(|p|p.is_absolute()).map(|p|p.join("ffmpeg.exe")));
        }
        choices.into_iter().find(|p|p.is_file()&&p.with_file_name("ffprobe.exe").is_file())
    }
    pub(crate) fn command(home:&Path)->Command{
        let mut cmd=Command::new(executable(home));
        cmd.creation_flags(0x08000000).stdin(Stdio::null()).current_dir(home.join("YT-DLP"))
            .args(["--ignore-config","--no-plugin-dirs","--socket-timeout","15","--retries","2"]);
        cmd
    }
    pub(crate) fn update(home:&Path)->Result<(),String>{
        let marker=home.join("YT-DLP/last-stable-check");
        if fs::metadata(&marker).and_then(|m|m.modified()).ok().and_then(|t|t.elapsed().ok()).is_some_and(|age|age<DAY){
            return Ok(());
        }
        let out=command(home).arg("-U").output().map_err(|e|e.to_string())?;
        if !out.status.success(){return Err("Update check failed. Keeping the installed version.".into());}
        fs::write(marker,b"stable").map_err(|e|e.to_string())
    }
    fn existing(dir:&Path,id:&str)->Option<PathBuf>{
        let suffix=format!("[{id}].wav");
        scan(dir).ok()?.into_iter().find(|p|p.to_string_lossy().ends_with(&suffix))
    }
    fn download(home:&Path,bank:usize,id:&str)->Result<String,String>{
        let dir=library(home,bank);
        if existing(&dir,id).is_some(){return Ok(format!("Already in {}.",BANKS[bank]));}
        let ff=ffmpeg(home).ok_or("Locate FFmpeg in Media Converter. Keep ffprobe.exe beside ffmpeg.exe.")?;
        fs::create_dir_all(&dir).map_err(|e|e.to_string())?;
        let stamp=SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_err(|e|e.to_string())?.as_nanos();
        let work=dir.join(format!(".sound-{}-{stamp}",std::process::id()));
        fs::create_dir(&work).map_err(|e|e.to_string())?;
        let result=(||->Result<String,String>{
            let mut cmd=command(home);
            cmd.current_dir(&work).args(["--no-playlist","--no-progress","--windows-filenames","--no-overwrites",
                "--match-filter","!is_live","--format","bestaudio/best","--extract-audio","--audio-format","wav",
                "--postprocessor-args","ExtractAudio+ffmpeg_o:-ar 48000 -ac 2 -c:a pcm_s16le",
                "--output","%(title).80B [%(id)s].%(ext)s","--ffmpeg-location"]).arg(&ff);
            if let Some(profile)=std::env::var_os("USERPROFILE"){
                let deno=PathBuf::from(profile).join("AppData/Local/Microsoft/WinGet/Links/deno.exe");
                if deno.is_file(){cmd.arg("--js-runtimes").arg(format!("deno:{}",deno.display()));}
            }
            let out=cmd.arg("--").arg(format!("https://www.youtube.com/watch?v={id}")).output().map_err(|e|e.to_string())?;
            if !out.status.success(){
                let err=String::from_utf8_lossy(&out.stderr);
                return Err(err.lines().rev().find(|l|l.contains("ERROR:")).unwrap_or("Download failed. Check the link, internet connection and Deno installation.").chars().take(260).collect());
            }
            finish_download(&work,&dir,&ff,id,bank)
        })();
        let _=fs::remove_dir_all(work);
        result
    }

    fn finish_download(work:&Path,dir:&Path,ff:&Path,id:&str,bank:usize)->Result<String,String>{
            let wav=existing(work,id).ok_or("No WAV produced. Choose a finished, accessible YouTube video.")?;
            let probe=Command::new(ff.with_file_name("ffprobe.exe")).creation_flags(0x08000000)
                .args(["-v","error","-select_streams","a:0","-show_entries","stream=codec_name","-of","csv=p=0"]).arg(&wav).output().map_err(|e|e.to_string())?;
            if !probe.status.success()||!String::from_utf8_lossy(&probe.stdout).trim().starts_with("pcm_"){return Err("The converted WAV could not be verified.".into());}
            let target=dir.join(wav.file_name().ok_or("Missing audio filename")?);
            if target.exists(){return Err("A file with that name already exists.".into());}
            fs::rename(&wav,&target).map_err(|e|e.to_string())?;
            Ok(format!("Saved to {}. Click the file to add it.",BANKS[bank]))
    }
    type ResultSlot=Arc<Mutex<Option<Result<String,String>>>>;
    #[derive(Default,Clone)]
    struct Sound {
        bank:usize, query:String, link:String, message:String,
        files:Arc<Vec<PathBuf>>, next_scan:Option<Instant>,next_check:Option<Instant>,
        pending:Option<ResultSlot>,downloading:bool,
    }
    fn start(s:&mut Sound,ctx:&egui::Context,home:PathBuf,id:Option<String>){
        let slot:ResultSlot=Arc::default();
        let sender=slot.clone();
        let ctx=ctx.clone();
        let bank=s.bank;
        let downloading=id.is_some();
        let worker=std::thread::Builder::new().name("sound-bank".into()).spawn(move||{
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
        if !result["clips"].as_array().is_some_and(|v|!v.is_empty()){return Err("No audio placed. Check the file format.".into());}
        Ok(format!("Added {}",path.file_name().unwrap_or_default().to_string_lossy()))
    }
    pub fn show(app:&mut FilmcraftApp,ui:&mut Ui,rect:Rect){
        let mut ui=ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(10.0)).id_salt("sound-bank"));
        let Ok(exe)=std::env::current_exe() else{ui.label("Cannot locate JackCraft.");return;};
        let Some(home)=exe.parent() else{return;};
        let ctx=ui.ctx().clone();
        let key=egui::Id::new("jackcraft-sound-state");
        let mut s=ctx.data(|d|d.get_temp::<Sound>(key)).unwrap_or_default();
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
                app.auto.add_response(&format!("sound.bank.{index}"),&r,name);
                if r.clicked()&&s.bank!=index{s.bank=index;s.query.clear();s.next_scan=None;}
            }
        });
        let dir=library(home,s.bank);
        if s.next_scan.is_none_or(|t|now>=t){
            match scan(&dir){Ok(files)=>s.files=Arc::new(files),Err(e)=>{s.files=Arc::default();s.message=e;}}
            s.next_scan=Some(now+Duration::from_secs(4));
        }
        ui.separator();
        ui.add_enabled(!s.downloading||s.pending.is_none(),egui::TextEdit::singleline(&mut s.link).desired_width(f32::INFINITY).hint_text(tl!("Paste a YouTube link")));
        let id=video_id(&s.link).map(str::to_owned);
        ui.horizontal_wrapped(|ui|{
            let label=format!("Save to {}",BANKS[s.bank]);
            let r=ui.add_enabled(installed&&s.pending.is_none()&&id.is_some(),egui::Button::new(label.as_str()).min_size(egui::vec2(0.0,28.0)));
            app.auto.add_response("sound.download",&r,&label);
            if r.clicked(){start(&mut s,&ctx,home.to_path_buf(),id.clone());}
            if s.pending.is_some(){
                ui.spinner();ui.label(if s.downloading{"Saving audio…"}else{"Checking yt-dlp…"});
            }
            if ui.button(tl!("Open folder")).clicked(){
                if let Err(e)=Command::new("explorer.exe").arg(&dir).spawn(){s.message=e.to_string();}
            }
        });
        if !installed{ui.label(format!("Install yt-dlp at {}",executable(home).display()));}
        else if !s.link.trim().is_empty()&&id.is_none(){ui.label(tl!("Use a single YouTube video link."));}
        if !s.message.is_empty(){ui.label(&s.message);}
        ui.separator();
        ui.add(egui::TextEdit::singleline(&mut s.query).desired_width(f32::INFINITY).hint_text(tl!("Search sounds")));
        let query=s.query.trim().to_lowercase();
        let files:Vec<_>=s.files.iter().filter(|p|p.file_name().unwrap_or_default().to_string_lossy().to_lowercase().contains(&query)).collect();
        if files.is_empty(){ui.weak(if query.is_empty(){"Save a link or drop audio files into this folder."}else{"No matching sounds."});}
        else{ui.weak(format!("{} files · Click to add at playhead",files.len()));}
        egui::ScrollArea::vertical().id_salt(("bank",s.bank)).show_rows(&mut ui,28.0,files.len(),|ui,rows|{
            for i in rows{
                let path=files[i];
                let name=path.file_name().unwrap_or_default().to_string_lossy();
                let r=ui.add_sized([ui.available_width(),28.0],egui::Button::new(name.as_ref()).truncate()).on_hover_text(path.display().to_string());
                app.auto.add_response(&format!("sound.add.{}.{}",s.bank,i),&r,name.as_ref());
                if r.clicked(){s.message=place(&mut app.session,path).unwrap_or_else(|e|e);}
            }
        });
        ctx.data_mut(|d|d.insert_temp(key,s));
    }
    #[cfg(test)]
    mod tests{
        use super::*;
        #[test]
        fn media_converter_sound_wav_to_timeline(){
            if Command::new("ffmpeg.exe").arg("-version").output().is_err(){
                assert!(std::env::var_os("JACKCRAFT_REQUIRE_FFMPEG_TEST").is_none());
                return;
            }
            let home=tempfile::tempdir().unwrap();
            let dir=library(home.path(),1);
            let work=dir.join("staging");
            fs::create_dir_all(&work).unwrap();
            let name="Bell [abcdefgh_-1].wav";
            let status=Command::new("ffmpeg.exe").args(["-v","error","-f","lavfi","-i","sine=duration=0.2","-ar","48000","-ac","2","-c:a","pcm_s16le"]).arg(work.join(name)).status().unwrap();
            assert!(status.success());
            finish_download(&work,&dir,Path::new("ffmpeg.exe"),"abcdefgh_-1",1).unwrap();
            assert!(download(home.path(),1,"abcdefgh_-1").unwrap().contains("Already"));
            let mut session=filmcraft_engine::Session::default();
            session.execute("file.openDemoProject",json!({})).unwrap();
            let before=session.playhead();
            place(&mut session,&dir.join(name)).unwrap();
            assert!(session.playhead()>before);
            assert!(session.active_sequence().unwrap().audio_tracks.iter().any(|track|track.items.iter().any(|clip|clip.start==before && clip.end()==session.playhead())));
        }
        #[test]
        fn media_converter_sound_single_video_only(){
            for url in ["https://youtu.be/abcdefgh_-1?t=3","https://music.youtube.com/watch?list=x&v=abcdefgh_-1","www.youtube.com/shorts/abcdefgh_-1"]{
                assert_eq!(video_id(url),Some("abcdefgh_-1"));
            }
            for bad in ["https://youtube.com.example/watch?v=abcdefgh_-1","--exec","https://youtube.com/playlist?list=abcdefgh_-1","https://youtu.be/../../bad","https://youtube.com/watch?v=abcdefgh_ 1"]{assert_eq!(video_id(bad),None);}
        }
        #[test]
        fn media_converter_sound_banks_ignore_partial_and_duplicate_files(){
            let home=tempfile::tempdir().unwrap();
            let effects=library(home.path(),0);
            let music=library(home.path(),1);
            assert!(scan(&effects).unwrap().is_empty());
            let wav=effects.join("Bell [abcdefgh_-1].wav");
            fs::write(&wav,b"fixture").unwrap();
            fs::write(effects.join("pending.wav.part"),b"partial").unwrap();
            fs::write(effects.join("empty.wav"),b"").unwrap();
            fs::create_dir(effects.join("folder.mp3")).unwrap();
            assert_eq!(scan(&effects).unwrap(),vec![wav.clone()]);
            assert_eq!(existing(&effects,"abcdefgh_-1"),Some(wav));
            assert!(existing(&music,"abcdefgh_-1").is_none());
            fs::write(music.join("Track.MP3"),b"fixture").unwrap();
            assert_eq!(scan(&music).unwrap().len(),1);
        }
    }
}
