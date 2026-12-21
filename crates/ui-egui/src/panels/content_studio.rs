//! JackCraft Content Studio — desktop capture, editable timeline recipes, review
//! and publishing. The persistent manifest never contains account credentials.
use crate::FilmcraftApp;
use egui::{Rect, Ui};

#[cfg(not(windows))]
pub fn show(_app: &mut FilmcraftApp, ui: &mut Ui, rect: Rect) {
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(8.0)).id_salt("content-studio"));
    ui.label(tl!("Content Studio account connections currently require the JackCraft Windows desktop build."));
}

#[cfg(windows)]
mod desktop {
    use super::*;
    use crate::native_dialogs::FileDialog;
    use serde::{Deserialize, Serialize};
    use serde_json::{Value, json};
    use std::{fs, io::Write, path::{Path, PathBuf}, process::{Command, Stdio}, sync::{Arc, Mutex}, time::{Duration, Instant, SystemTime, UNIX_EPOCH}};
    use std::os::windows::process::CommandExt;

    const MEDIA_EXTS: &[&str] = &["mp4","mov","mkv","m4v","webm","avi","mts","m2ts"];
    const MAX_MANIFEST: u64 = 64 * 1024 * 1024;
    const MAX_ENTRIES: usize = 5000;
    fn root() -> Result<PathBuf,String> {
        filmcraft_engine::autosave::default_data_dir().map(|p| p.join("Content Studio")).ok_or_else(|| "No application data directory".into())
    }
    fn key() -> egui::Id { egui::Id::unique("jackcraft-content-studio-state") }
    fn now_id() -> String { SystemTime::now().duration_since(UNIX_EPOCH).map(|t| t.as_nanos().to_string()).unwrap_or_else(|_| "0".into()) }
    fn stamp(path: &Path) -> Result<(u64,u64),String> {
        let m=fs::metadata(path).map_err(|e|e.to_string())?;
        if !m.is_file() || m.len()==0 { return Err("The media file is missing or empty.".into()); }
        let time=m.modified().map_err(|e| e.to_string())?.duration_since(UNIX_EPOCH).map_err(|e|e.to_string())?.as_secs();
        Ok((m.len(),time))
    }
    fn default_recipe() -> Value {
        json!({"version":1,"width":1080,"height":1920,"fps":60.0,"fill":true,
            "captions":false,"removePauses":false,"model":"whisper-base","bitrateKbps":18000})
    }
    // The legacy/default profile stays at its original location. No credentials,
    // downloads or project links are copied or moved on migration.
    #[derive(Clone, Debug, Serialize, Deserialize)]
    struct SocialProfile { id:String, name:String }
    #[derive(Clone, Debug, Serialize, Deserialize)]
    struct SocialCatalog { version:u32, active:String, profiles:Vec<SocialProfile> }
    impl Default for SocialCatalog {
        fn default()->Self { Self{version:1,active:"legacy".into(),profiles:vec![SocialProfile{id:"legacy".into(),name:"My Socials".into()}]} }
    }
    fn profile_id_valid(id:&str)->bool { id=="legacy" || (!id.is_empty() && id.len()<=64 && id.bytes().all(|c|c.is_ascii_digit())) }
    fn profile_name_valid(name:&str)->bool { !name.trim().is_empty() && name.chars().count()<=100 && !name.chars().any(char::is_control) }
    fn valid_catalog(c:&SocialCatalog)->bool {
        if c.version!=1 || c.profiles.is_empty() || !c.profiles.iter().any(|p|p.id==c.active) {return false;}
        let mut ids=std::collections::HashSet::new();let mut names=std::collections::HashSet::new();
        c.profiles.iter().all(|p|profile_id_valid(&p.id)&&profile_name_valid(&p.name)&&ids.insert(p.id.as_str())&&names.insert(p.name.trim().to_lowercase()))
        && ids.contains("legacy")
    }
    fn profile_dir(home:&Path,id:&str)->PathBuf{
        if id=="legacy" { home.to_path_buf() } else {home.join("Social Profiles").join(id)}
    }
    fn load_catalog(home:&Path)->Result<SocialCatalog,String>{
        let path=home.join("social-profiles.json");
        if !path.exists(){return Ok(SocialCatalog::default());}
        if fs::metadata(&path).map_err(|e|e.to_string())?.len()>MAX_MANIFEST {return Err("Social profile catalog is too large".into());}
        let c:SocialCatalog=serde_json::from_slice(&fs::read(path).map_err(|e|e.to_string())?).map_err(|e|e.to_string())?;
        if !valid_catalog(&c){return Err("Invalid social profile catalog; existing accounts were kept".into());}
        Ok(c)
    }
    fn save_catalog(home:&Path,c:&SocialCatalog)->Result<(),String>{
        if !valid_catalog(c){return Err("Invalid social profile names or IDs".into());}
        fs::create_dir_all(home).map_err(|e|e.to_string())?;
        let bytes=serde_json::to_vec_pretty(c).map_err(|e|e.to_string())?;
        if bytes.len() as u64>MAX_MANIFEST{return Err("Social profile catalog is too large".into());}
        let tmp=home.join("social-profiles.json.tmp");
        let mut file=fs::File::create(&tmp).map_err(|e|e.to_string())?;
        file.write_all(&bytes).and_then(|()|file.sync_all()).map_err(|e|e.to_string())?;
        drop(file);
        fs::rename(tmp,home.join("social-profiles.json")).map_err(|e|e.to_string())
    }
    #[derive(Clone, Debug, Default, Serialize, Deserialize)]
    #[serde(default)]
    struct Entry {
        id:String, source:String, title:String, creator:String, url:String, created:String,
        path:String, duration:f64, views:u64, prepared:u32,
    }
    #[derive(Clone, Debug, Serialize, Deserialize)]
    struct Recipe { name:String, profile:Value }
    #[derive(Clone, Debug, Default, Serialize, Deserialize)]
    #[serde(default)]
    struct PublishJob {
        id:String, provider:String, account:String, account_name:String, path:String,
        size:u64, modified:u64, title:String, description:String, privacy:String,
        publish_at:String, made_for_kids:bool, status:String, detail:String, remote_id:String, url:String,
    }
    #[derive(Clone, Debug, Serialize, Deserialize)]
    #[serde(default)]
    struct Data {
        entries:Vec<Entry>, recipes:Vec<Recipe>, jobs:Vec<PublishJob>, watch_folder:String,
        auto_watch:bool, auto_twitch:bool, twitch_days:u32, active_recipe:usize, tiktok_handle:String,
    }
    impl Default for Data {
        fn default() -> Self {
            Self { entries:Vec::new(), recipes:vec![Recipe{name:"Vertical 1080 × 1920".into(), profile:default_recipe()}],
                jobs:Vec::new(),watch_folder:String::new(),auto_watch:false,auto_twitch:false,twitch_days:7,active_recipe:0,tiktok_handle:String::new() }
        }
    }
    fn load_data(base:&Path) -> Result<Data,String> {
        let path=base.join("studio.json");
        if !path.exists() { return Ok(Data::default()); }
        if fs::metadata(&path).map_err(|e|e.to_string())?.len()>MAX_MANIFEST { return Err("Content Studio library exceeds its safe size limit.".into()); }
        let mut data:Data=serde_json::from_slice(&fs::read(path).map_err(|e|e.to_string())?).map_err(|e|e.to_string())?;
        if data.recipes.is_empty() { data.recipes=Data::default().recipes; }
        data.active_recipe=data.active_recipe.min(data.recipes.len()-1);
        // A terminated app cannot know whether an external upload took effect.
        // Never replay that job automatically on restart.
        for j in &mut data.jobs {
            if j.status=="uploading" {
                j.status="review".into();
                j.detail="Interrupted upload. Check the destination account before trying again.".into();
            }
        }
        Ok(data)
    }
    fn save_data(base:&Path,data:&Data) -> Result<(),String> {
        fs::create_dir_all(base).map_err(|e|e.to_string())?;
        let bytes=serde_json::to_vec_pretty(data).map_err(|e|e.to_string())?;
        if bytes.len() as u64>MAX_MANIFEST { return Err("Content Studio library exceeds its safe size limit.".into()); }
        let temp=base.join("studio.json.tmp");
        let mut f=fs::File::create(&temp).map_err(|e|e.to_string())?;
        f.write_all(&bytes).and_then(|()| f.sync_all()).map_err(|e|e.to_string())?;
        drop(f);
        fs::rename(temp,base.join("studio.json")).map_err(|e|e.to_string())
    }
    fn supported(path:&Path) -> bool {
        path.extension().and_then(|x|x.to_str()).is_some_and(|x|MEDIA_EXTS.iter().any(|ext|x.eq_ignore_ascii_case(ext)))
    }
    fn insert_local(data:&mut Data,path:&Path,source:&str) -> Result<bool,String> {
        if !supported(path) { return Err("Choose a supported video file.".into()); }
        let path=fs::canonicalize(path).map_err(|e|e.to_string())?;
        stamp(&path)?;
        // Windows canonicalize prefixes extended paths; retain the standard display
        // path for native media import. UNC local shares retain their UNC root.
        let path_str=path.to_string_lossy();
        let display=if let Some(x)=path_str.strip_prefix(r"\\?\UNC\") { format!(r"\\{x}") }
            else { path_str.strip_prefix(r"\\?\").unwrap_or(&path_str).to_string() };
        if data.entries.iter().any(|e|e.path.eq_ignore_ascii_case(&display)) { return Ok(false); }
        if data.entries.len()>=MAX_ENTRIES { return Err("Inbox limit reached. Remove old inbox entries first.".into()); }
        let title=path.file_stem().unwrap_or_default().to_string_lossy().to_string();
        data.entries.insert(0,Entry{id:format!("local:{display}"),source:source.into(),title,path:display,..Default::default()});
        Ok(true)
    }
    fn merge(data:&mut Data,entry:Entry) {
        if entry.id.is_empty() || entry.path.is_empty() || !Path::new(&entry.path).is_file() { return; }
        if let Some(old)=data.entries.iter_mut().find(|e| e.id==entry.id || e.path.eq_ignore_ascii_case(&entry.path)) {
            let prepared=old.prepared;
            *old=Entry{prepared,..entry};
        } else if data.entries.len()<MAX_ENTRIES { data.entries.insert(0,entry); }
    }
    #[derive(Clone)]
    struct Task {
        operation:String, job:Option<String>, result:Arc<Mutex<Option<Result<Value,String>>>>,
    }
    #[derive(Clone)]
    struct PendingExport { id:u64, path:String }
    #[derive(Clone)]
    struct State {
        home:PathBuf, catalog:SocialCatalog, catalog_ok:bool, social_name:String,
        base:PathBuf, data:Data, blocked:bool, dirty:bool,
        task:Option<Task>, export:Option<PendingExport>, account_status:Value, vods:Vec<Value>,
        tab:usize, message:String, selected:String, search:String, source:String,
        profile_name:String, twitch_client:String, token:String, setup_provider:String, setup_step:usize, page_id:String,
        kick_client:String, kick_secret:String,
        obs_password:String, obs_port:u32, vod_id:String, vod_title:String, vod_end:i32, vod_duration:i32,
        start:f64, end:f64, use_range:bool, publish_path:String, title:String, description:String,
        privacy:String, schedule:String, made_for_kids:bool, destinations:[bool;4], acknowledged:bool,
        approve_all:bool, publish_all:bool, last_watch:Instant, last_sync:Instant,
        want_status:bool,
    }
    impl State {
        fn new(home:PathBuf)->Self {
            let (catalog,catalog_ok,catalog_error)=match load_catalog(&home){
                Ok(c)=>(c,true,String::new()),
                Err(e)=>(SocialCatalog::default(),false,format!("Social profile catalog could not be read: {e}")),
            };
            let base=profile_dir(&home,&catalog.active);
            let (data,blocked,message)=if !catalog_ok{(Data::default(),true,catalog_error)}else{match load_data(&base) {
                Ok(data)=>(data,false,String::new()),
                Err(e)=>(Data::default(),true,format!("Library could not be read; original file kept: {e}")),
            }};
            Self{home,catalog,catalog_ok,social_name:String::new(),base,data,blocked,dirty:false,task:None,export:None,account_status:Value::Null,vods:Vec::new(),
                tab:0,message,selected:String::new(),search:String::new(),source:"Local".into(),profile_name:String::new(),
                twitch_client:String::new(),token:String::new(),setup_provider:String::new(),setup_step:0,page_id:String::new(),kick_client:String::new(),kick_secret:String::new(),
                obs_password:String::new(),obs_port:4455,vod_id:String::new(),vod_title:String::new(),vod_end:30,vod_duration:30,
                start:0.0,end:30.0,use_range:false,publish_path:String::new(),title:String::new(),description:String::new(),
                privacy:"private".into(),schedule:String::new(),made_for_kids:false,destinations:[true,false,false,false],acknowledged:false,
                approve_all:false,publish_all:false,last_watch:Instant::now().checked_sub(Duration::from_secs(60)).unwrap_or_else(Instant::now),last_sync:Instant::now().checked_sub(Duration::from_secs(180)).unwrap_or_else(Instant::now),
                want_status:true}
        }
        fn can_switch(&self)->bool{self.catalog_ok&&self.task.is_none()&&self.export.is_none()&&!self.publish_all}
        fn active_social_name(&self)->&str{
            self.catalog.profiles.iter().find(|p|p.id==self.catalog.active).map(|p|p.name.as_str()).unwrap_or("My Socials")
        }
        fn change_social(&mut self, next:SocialCatalog){
            if !self.can_switch(){self.message="Finish the current account, export or publishing operation before switching profiles.".into();return;}
            self.persist();
            if self.dirty{self.message="Save the current profile before switching.".into();return;}
            if let Err(e)=save_catalog(&self.home,&next){self.message=format!("Could not save social profiles: {e}");return;}
            let tab=self.tab;
            let mut state=Self::new(self.home.clone());
            state.tab=tab;
            if !state.blocked {state.message=format!("Switched to {}. Only this profile's accounts and queue are active.",state.active_social_name());}
            *self=state;
        }
        fn recipe(&self) -> Recipe { self.data.recipes.get(self.data.active_recipe).cloned().unwrap_or_else(||Recipe{name:"Vertical 1080 × 1920".into(),profile:default_recipe()}) }
        fn account(&self, provider:&str)->Option<(String,String)> {
            self.account_status.as_array()?.iter().find(|a|a["provider"].as_str()==Some(provider) && a["connected"].as_bool()==Some(true))
                .map(|a|(a["id"].as_str().unwrap_or_default().to_string(),a["name"].as_str().unwrap_or_default().to_string()))
        }
        fn app_registered(&self, provider:&str)->bool {
            self.account_status.as_array().is_some_and(|accounts| accounts.iter().any(|a|
                a["provider"].as_str()==Some(provider) && a["appRegistered"].as_bool()==Some(true)))
        }
        fn persist(&mut self) {
            if !self.dirty { return; }
            if self.blocked { self.message="Library is read-only because its saved data could not be read.".into(); return; }
            match save_data(&self.base,&self.data) {
                Ok(())=>self.dirty=false,
                Err(e)=>self.message=format!("Could not save Content Studio library: {e}"),
            }
        }
        fn scan(&mut self) {
            self.last_watch=Instant::now();
            if self.data.watch_folder.is_empty() { return; }
            let Ok(entries)=fs::read_dir(&self.data.watch_folder) else { self.message="The watched recordings folder is unavailable.".into();return; };
            let mut count=0;
            for entry in entries.take(10000).filter_map(Result::ok) {
                // No recursion or symlink traversal; don't collect incomplete recordings.
                if !entry.file_type().is_ok_and(|t|t.is_file()) { continue; }
                let path=entry.path();
                if !supported(&path) { continue; }
                if !entry.metadata().ok().and_then(|m|m.modified().ok()).and_then(|t|t.elapsed().ok()).is_some_and(|age|age>Duration::from_secs(15)) { continue; }
                if insert_local(&mut self.data,&path,"Watched folder").unwrap_or(false) { count+=1; }
            }
            if count>0 { self.dirty=true;self.message=format!("Added {count} recordings to the inbox."); }
        }
    }
    fn read_state(ctx:&egui::Context)->Option<State> {ctx.data(|d|d.get_temp::<State>(key()))}
    fn write_state(ctx:&egui::Context, mut state:State){state.persist();ctx.data_mut(|d|d.insert_temp(key(),state));}
    fn modify(ctx:&egui::Context,owner:&Path,f:impl FnOnce(&mut State)) {
        if let Some(mut state)=read_state(ctx){
            if state.base==owner && !state.blocked {f(&mut state);write_state(ctx,state);}
        }
    }
    fn bridge(base:PathBuf, request:Value)->Result<Value,String> {
        let exe=std::env::current_exe().map_err(|e|e.to_string())?;
        let worker=exe.parent().ok_or("No executable directory")?.join("UfcHudHost").join("UfcHudHost.exe");
        if !worker.is_file() {return Err("Content Studio's Windows bridge is missing; install the full JackCraft update.".into());}
        let mut child=Command::new(worker).arg("--content-bridge").arg(base).creation_flags(0x08000000)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e|e.to_string())?;
        let send=(||->Result<(),String>{
            let mut pipe=child.stdin.take().ok_or("Content Bridge input unavailable")?;
            let mut bytes=serde_json::to_vec(&request).map_err(|e|e.to_string())?;
            bytes.push(b'\n');
            let result=pipe.write_all(&bytes).map_err(|e|e.to_string());
            bytes.fill(0);
            result
        })();
        if let Err(e)=send {let _=child.kill();let _=child.wait();return Err(e);}
        let out=child.wait_with_output().map_err(|e|e.to_string())?;
        let value:Value=serde_json::from_slice(&out.stdout).map_err(|_|"Content Studio bridge returned no valid response. Update the complete Windows package.".to_string())?;
        if value["ok"].as_bool()==Some(true) && out.status.success() {Ok(value["result"].clone())}
        else {Err(value["error"].as_str().unwrap_or("Content Studio operation failed.").to_string())}
    }
    fn start_task(state:&mut State,ctx:&egui::Context,request:Value,job:Option<String>)->bool {
        if state.task.is_some() || state.blocked {return false;}
        let op=request["op"].as_str().unwrap_or_default().to_string();
        let base=state.base.clone();let result=Arc::new(Mutex::new(None));let worker=result.clone();let repaint=ctx.clone();
        match std::thread::Builder::new().name("content-studio-bridge".into()).spawn(move ||{
            let outcome=bridge(base,request);
            if let Ok(mut slot)=worker.lock(){*slot=Some(outcome);}
            repaint.request_repaint();
        }){
            Ok(_)=>{state.task=Some(Task{operation:op.clone(),job,result});state.message=format!("Working: {}…",op.replace('_'," "));true}
            Err(e)=>{state.message=e.to_string();false}
        }
    }
    fn task_result(state:&mut State,task:Task,result:Result<Value,String>) {
        match result {
            Err(e)=>{
                state.message=e.clone();
                if let Some(id)=task.job {
                    if let Some(j)=state.data.jobs.iter_mut().find(|j|j.id==id){
                        j.status="review".into();j.detail=format!("{e} Check the destination before resubmitting.");
                        state.dirty=true;
                    }
                    state.publish_all=false;
                }
            }
            Ok(v)=>{
                if task.operation=="status" || task.operation.starts_with("connect_") || task.operation=="disconnect" {
                    state.account_status=v;
                    if task.operation.starts_with("connect_") || task.operation=="disconnect" {
                        select_account_setup(state,"");
                        state.message=if task.operation=="disconnect"{"Account disconnected.".into()}else{"Account linked.".into()};
                    }else{state.message.clear();}
                }else if task.operation=="sync_twitch" {
                    if let Some(entries)=v["entries"].as_array(){
                        for value in entries {if let Ok(entry)=serde_json::from_value::<Entry>(value.clone()){merge(&mut state.data,entry);}}
                    }
                    state.dirty=true;
                    state.message=format!("Twitch sync: {} new downloads; {} errors. {}",
                        v["downloaded"], v["errors"].as_array().map_or(0,Vec::len),
                        v["errors"].as_array().and_then(|a|a.first()).and_then(Value::as_str).unwrap_or(""));
                }else if task.operation=="list_vods"{
                    state.vods=v.as_array().cloned().unwrap_or_default();state.message=format!("{} Twitch VODs found.",state.vods.len());
                }else if task.operation=="save_replay"{
                    if let Some(path)=v["path"].as_str(){match insert_local(&mut state.data,Path::new(path),"OBS"){Ok(_)=>state.dirty=true,Err(e)=>{state.message=e;return;}}}
                    state.message="OBS replay added to the inbox.".into();
                }else if let Some(id)=task.job {
                    if let Some(j)=state.data.jobs.iter_mut().find(|j|j.id==id){
                        j.status="submitted".into();j.detail=v["message"].as_str().unwrap_or("Platform accepted the upload.").to_string();
                        j.remote_id=v["id"].as_str().unwrap_or_default().to_string();j.url=v["url"].as_str().unwrap_or_default().to_string();
                        state.message=j.detail.clone();state.dirty=true;
                    }
                }else {state.message=v["message"].as_str().unwrap_or("Operation completed.").to_string();}
            }
        }
    }
    fn submit_job(state:&mut State,ctx:&egui::Context,id:&str){
        let Some(j)=state.data.jobs.iter().find(|j|j.id==id).cloned() else{return;};
        if j.status!="ready" || state.task.is_some() {return;}
        let Some((account,_))=state.account(&j.provider) else {state.message="Connect the destination account first.".into();state.publish_all=false;return;};
        if account.is_empty() || account!=j.account {state.message="The selected account changed. Remove the ready job and review it again.".into();state.publish_all=false;return;}
        if stamp(Path::new(&j.path)).ok()!=Some((j.size,j.modified)){state.message="The reviewed MP4 changed or is unavailable; add it again.".into();state.publish_all=false;return;}
        if let Some(queued)=state.data.jobs.iter_mut().find(|x|x.id==id){queued.status="uploading".into();}
        state.dirty=true;state.persist();
        if state.dirty {if let Some(queued)=state.data.jobs.iter_mut().find(|x|x.id==id){queued.status="ready".into();}state.publish_all=false;return;} // never send without recording intent durably
        let ok=start_task(state,ctx,json!({"op":format!("publish_{}",j.provider),"account":j.account,"path":j.path,
            "title":j.title,"description":j.description,"privacy":j.privacy,"publishAt":j.publish_at,"madeForKids":j.made_for_kids}),Some(j.id.clone()));
        if !ok {if let Some(queued)=state.data.jobs.iter_mut().find(|x|x.id==id){queued.status="ready".into();}state.dirty=true;state.publish_all=false;}
    }
    pub(crate) fn poll(app:&mut FilmcraftApp,ctx:&egui::Context) {
        let mut state=match read_state(ctx){
            Some(s)=>s,
            None=>{let Ok(base)=root() else{return;};if !base.join("studio.json").exists()&&!base.join("social-profiles.json").exists(){return;}State::new(base)}
        };
        if let Some(task)=state.task.clone(){
            let result=match task.result.lock(){Ok(mut slot)=>slot.take(),Err(_)=>Some(Err("Content Studio worker failed.".into()))};
            if let Some(result)=result{state.task=None;task_result(&mut state,task,result);}
            else{ctx.request_repaint_after(Duration::from_millis(250));}
        }
        if let Some(export)=state.export.clone(){
            if let Some(j)=app.session.jobs.iter().find(|j|j.id==export.id) {
                let info=j.to_json();
                if info["finished"].as_bool()==Some(true){
                    state.export=None;
                    if let Some(err)=info["result"]["error"].as_str(){state.message=format!("Export failed: {err}");}
                    else if !Path::new(&export.path).is_file(){state.message="Export completed without an MP4 file.".into();}
                    else {
                        let offline=app.session.execute("jobs.list",json!({})).ok().and_then(|x|x.as_array().and_then(|list|list.iter().find(|v|v["id"].as_u64()==Some(export.id)).cloned()))
                            .and_then(|v|v["offlineMedia"].as_array().map(Vec::len)).unwrap_or(0);
                        if offline>0{state.message="Export contains offline media. Review and repair it before publishing.".into();}
                        else{state.publish_path=export.path;state.acknowledged=false;state.message="Export ready. Review the MP4 and choose destinations.".into();}
                    }
                }else{ctx.request_repaint_after(Duration::from_millis(250));}
            }else{state.export=None;state.message="Export job is no longer available.".into();}
        }
        if !state.blocked {
            if state.want_status && state.task.is_none(){state.want_status=false;start_task(&mut state,ctx,json!({"op":"status"}),None);}
            if state.data.auto_watch && state.last_watch.elapsed()>=Duration::from_secs(30){state.scan();}
            if state.data.auto_twitch && state.task.is_none() && state.account("twitch").is_some() && state.last_sync.elapsed()>=Duration::from_secs(120){
                state.last_sync=Instant::now();let days=state.data.twitch_days;start_task(&mut state,ctx,json!({"op":"sync_twitch","days":days,"limit":20}),None);
            }
            if state.publish_all && state.task.is_none(){
                if let Some(id)=state.data.jobs.iter().find(|j|j.status=="ready").map(|j|j.id.clone()){submit_job(&mut state,ctx,&id);}
                else{state.publish_all=false;}
            }
            if state.data.auto_watch || state.data.auto_twitch{ctx.request_repaint_after(Duration::from_secs(5));}
        }
        write_state(ctx,state);
    }
    fn button(app:&mut FilmcraftApp,ui:&mut Ui,id:&str,label:&str,enabled:bool)->bool {
        let r=ui.add_enabled(enabled,egui::Button::new(label));app.auto.add_response(id,&r,label);r.clicked()
    }
    fn task_button(app:&mut FilmcraftApp,ui:&mut Ui,state:&mut State,id:&str,label:&str,request:Value){
        if button(app,ui,id,label,state.task.is_none()&&!state.blocked){start_task(state,ui.ctx(),request,None);}
    }
    fn pick_files(app:&mut FilmcraftApp,ctx:egui::Context,source:String,owner:PathBuf){
        app.pick_ui(FileDialog::open_files(MEDIA_EXTS),move |_,paths|{
            modify(&ctx,&owner,|s|{
                let mut added=0;let mut error=String::new();
                for p in paths{match insert_local(&mut s.data,Path::new(&p),&source){Ok(true)=>added+=1,Ok(false)=>{},Err(e)=>error=e}}
                s.dirty|=added>0;s.message=format!("Added {added} videos. {error}");
            });
        });
    }
    fn prepare(app:&mut FilmcraftApp,s:&mut State,id:&str,use_range:bool){
        let Some(entry)=s.data.entries.iter().find(|e|e.id==id).cloned() else{return;};
        let recipe=s.recipe();
        let mut params=json!({"path":entry.path,"name":entry.title,"profile":recipe.profile});
        if use_range{params["startSeconds"]=json!(s.start);params["endSeconds"]=json!(s.end);}
        match app.session.execute("content.prepareClip",params){
            Ok(result)=>{
                if let Some(e)=s.data.entries.iter_mut().find(|e|e.id==id){e.prepared=e.prepared.saturating_add(1);}
                s.dirty=true;s.title=entry.title;s.acknowledged=false;
                s.message=format!("Editable sequence prepared with {}. {}",recipe.name,result["warning"].as_str().unwrap_or(""));
                app.ui.status=s.message.clone();
            }
            Err(e)=>{s.message=e.to_string();}
        }
    }
    fn social_profiles(app:&mut FilmcraftApp,ui:&mut Ui,s:&mut State){
        let can_switch=s.can_switch();
        let mut selected=s.catalog.active.clone();
        ui.horizontal_wrapped(|ui|{
            ui.strong(tl!("Social account profile"));
            ui.add_enabled_ui(can_switch,|ui|{
                egui::ComboBox::from_id_salt("content-social-profile").selected_text(s.active_social_name()).show_ui(ui,|ui|{
                    for p in &s.catalog.profiles{ui.selectable_value(&mut selected,p.id.clone(),&p.name);}
                });
            });
        });
        if selected!=s.catalog.active && can_switch{
            let mut next=s.catalog.clone();next.active=selected;s.change_social(next);
        }
        ui.collapsing(tl!("Manage social account profiles"),|ui|{
            ui.label(tl!("Each profile has its own connected accounts, inbox, editing profiles, publishing queue and watch folder. Only the selected profile runs background operations."));
            ui.label(tl!("Profile name"));ui.text_edit_singleline(&mut s.social_name);
            let name=s.social_name.trim().to_owned();
            let available=profile_name_valid(&name)&&!s.catalog.profiles.iter().any(|p|p.name.eq_ignore_ascii_case(&name));
            ui.horizontal_wrapped(|ui|{
                if button(app,ui,"content.social.create",tl!("Add and switch to new profile"),available&&s.can_switch()){
                    let mut next=s.catalog.clone();let id=now_id();
                    if next.profiles.iter().any(|p|p.id==id){s.message="Profile ID collision. Try again.".into();return;}
                    next.profiles.push(SocialProfile{id:id.clone(),name:name.clone()});next.active=id;
                    s.change_social(next);
                    if !s.blocked{s.tab=5;}
                }
                if button(app,ui,"content.social.rename",tl!("Rename active profile"),available&&s.can_switch()){
                    let mut next=s.catalog.clone();
                    if let Some(p)=next.profiles.iter_mut().find(|p|p.id==next.active){p.name=name.clone();}
                    s.change_social(next);
                }
            });
        });
        if !s.can_switch() && s.tab!=5{ui.label(tl!("Profile switching is paused while an operation is running or the catalog needs repair."));}
    }
    fn account_setup_url(provider:&str)->Option<&'static str>{
        match provider {
            "twitch"=>Some("https://dev.twitch.tv/console/apps"),
            "youtube"=>Some("https://console.cloud.google.com/apis/library/youtube.googleapis.com"),
            "kick"=>Some("https://kick.com/settings/developer"),
            "instagram"|"facebook"=>Some("https://developers.facebook.com/apps/"),
            _=>None,
        }
    }
    fn saved_sign_in(provider:&str)->Option<Value>{
        let op=match provider{
            "twitch"=>"connect_twitch",
            "youtube"=>"connect_youtube",
            "kick"=>"connect_kick_browser",
            _=>return None,
        };
        Some(json!({"op":op,"useSaved":true}))
    }
    fn select_account_setup(s:&mut State,provider:&str){
        if s.setup_provider!=provider {
            s.token.clear();s.kick_secret.clear();s.obs_password.clear();s.page_id.clear();
        }
        s.setup_provider=provider.into();s.setup_step=0;
    }
    const SERVICES: [(&str,&str);7] = [
        ("twitch","Twitch"),("obs","OBS Studio"),("youtube","YouTube"),
        ("instagram","Instagram"),("facebook","Facebook"),("kick","Kick"),("tiktok","TikTok"),
    ];
    fn service_logo(ui:&mut Ui,index:usize){
        let key=egui::Id::new("content-service-icons-v1");
        let texture=ui.ctx().data_mut(|d|d.get_temp::<egui::TextureHandle>(key)).or_else(||{
            let pixels=image::load_from_memory(include_bytes!("account-logos.png")).ok()?.to_rgba8();
            let image=egui::ColorImage::from_rgba_unmultiplied([pixels.width() as usize,pixels.height() as usize],pixels.as_raw());
            let handle=ui.ctx().load_texture("account logos",image,egui::TextureOptions::LINEAR);
            ui.ctx().data_mut(|d|d.insert_temp(key,handle.clone()));
            Some(handle)
        });
        let (rect,_)=ui.allocate_exact_size(egui::vec2(36.0,36.0),egui::Sense::hover());
        if let Some(texture)=texture{
            let n=SERVICES.len() as f32;
            let uv=Rect::from_min_max(egui::pos2(index as f32/n,0.0),egui::pos2((index+1) as f32/n,1.0));
            ui.painter().image(texture.id(),rect,uv,egui::Color32::WHITE);
        }
    }
    fn link_action(s:&State,p:&str)->&'static str{
        if p=="tiktok" {return if s.data.tiktok_handle.trim().is_empty(){"Set up"}else{"Manage"};}
        if s.account(p).is_some(){"Manage"}else{"Link account"}
    }
    fn accounts(app:&mut FilmcraftApp,ui:&mut Ui,s:&mut State){
        ui.add_space(6.0);
        if s.setup_provider.is_empty(){
            ui.label(egui::RichText::new(tl!("Link accounts")).size(20.0).strong());
            ui.add_space(7.0);
            for (index,(p,name)) in SERVICES.iter().copied().enumerate(){
                let action=link_action(s,p);
                let status=if p=="tiktok" {
                    if s.data.tiktok_handle.trim().is_empty(){"Manual upload".to_string()}
                    else{format!("Manual · {}",s.data.tiktok_handle)}
                }else if let Some((_,account))=s.account(p){
                    if account.is_empty(){"Connected".to_string()}else{format!("Connected · {account}")}
                }else if s.account_status.is_null() && s.task.is_some(){"Checking…".into()}
                else if s.app_registered(p){"Ready to sign in".into()}else{"Not connected".into()};
                let compact=ui.available_width()<265.0;
                let mut pressed=false;
                ui.push_id(p,|ui|{
                    let mut draw_button=|ui:&mut Ui|{
                        let r=ui.add_enabled(s.task.is_none()&&!s.blocked,egui::Button::new(egui::RichText::new(action).size(13.0))
                            .min_size(egui::vec2(104.0,30.0)).corner_radius(15.0));
                        app.auto.add_response(&format!("content.link.{p}"),&r,&format!("{action} {name}"));
                        pressed=r.clicked();
                    };
                    ui.horizontal(|ui|{
                        service_logo(ui,index);
                        let width=(ui.available_width()-if compact{0.0}else{104.0+ui.spacing().item_spacing.x}).max(40.0);
                        ui.allocate_ui_with_layout(egui::vec2(width,40.0),egui::Layout::top_down(egui::Align::Min),|ui|{
                            ui.set_width(width);
                            ui.label(egui::RichText::new(name).size(16.0).strong());
                            ui.add(egui::Label::new(egui::RichText::new(&status).size(13.0).weak()).truncate()).on_hover_text(&status);
                        });
                        if !compact {draw_button(ui);}
                    });
                    if compact {draw_button(ui);}
                });
                ui.add_space(8.0);
                if pressed{
                    select_account_setup(s,p);
                    if action=="Link account"{
                        if s.app_registered(p){
                            if let Some(request)=saved_sign_in(p){start_task(s,ui.ctx(),request,None);}
                        }else if let Some(url)=account_setup_url(p){
                            ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                        }
                    }
                }
            }
            ui.collapsing(tl!("Connection settings"),|ui|{
                task_button(app,ui,s,"content.accounts.refresh",tl!("Refresh connection status"),json!({"op":"status"}));
                ui.label(tl!("Every service is optional. App registrations are shared across profiles on this PC. Each profile signs in separately."));
            });
            return;
        }
        let provider=s.setup_provider.clone();
        if button(app,ui,"content.setup.close",tl!("Back to accounts"),true){
            select_account_setup(s,"");return;
        }
        ui.add_space(8.0);
        if let Some(index)=SERVICES.iter().position(|(p,_)|*p==provider.as_str()){
            ui.horizontal(|ui|{
                service_logo(ui,index);
                ui.label(egui::RichText::new(SERVICES[index].1).size(19.0).strong());
            });
        }
        ui.add_space(8.0);
        if let Some((_,name))=s.account(&provider){
            ui.label(format!("Connected · {name}"));
            task_button(app,ui,s,&format!("content.verify.{provider}"),tl!("Test connection"),json!({"op":"verify_account","provider":provider}));
            ui.collapsing(tl!("Change account"),|ui|{account_form(app,ui,s,&provider);});
            ui.collapsing(tl!("Disconnect account"),|ui|{
                ui.label(tl!("Remove this connection from the current profile?"));
                task_button(app,ui,s,&format!("content.disconnect.{provider}"),tl!("Confirm disconnect"),json!({"op":"disconnect","provider":provider}));
            });
        }else{
            account_form(app,ui,s,&provider);
        }
    }
    fn account_form(app:&mut FilmcraftApp,ui:&mut Ui,s:&mut State,provider:&str){
        if s.task.as_ref().is_some_and(|task|task.operation.starts_with("connect_")){
            if matches!(provider,"twitch"|"youtube"|"kick"){ui.label(tl!("Approve access in your browser, then return here."));}
            else{ui.label(tl!("Checking connection…"));}
            return;
        }
        if s.app_registered(provider) && let Some(request)=saved_sign_in(provider){
            task_button(app,ui,s,"content.setup.saved",tl!("Sign in again"),request);
            ui.collapsing(tl!("Change app registration"),|ui|{registration_form(app,ui,s,provider);});
        }else{registration_form(app,ui,s,provider);}
    }
    fn registration_form(app:&mut FilmcraftApp,ui:&mut Ui,s:&mut State,provider:&str){
        ui.spacing_mut().item_spacing.y=9.0;
        ui.spacing_mut().interact_size.y=28.0;
        let steps=match provider{"youtube"=>3,"twitch"|"kick"|"instagram"|"facebook"=>2,_=>1};
        if steps>1{
            ui.horizontal_wrapped(|ui|{
                if s.setup_step>0 && button(app,ui,"content.step.back",tl!("Previous"),true){s.setup_step-=1;}
                ui.strong(format!("Step {} of {steps}",s.setup_step+1));
            });
            ui.add(egui::ProgressBar::new((s.setup_step+1) as f32/steps as f32).desired_height(4.0));
        }
        match provider{
            "twitch" if s.setup_step==0=>{
                ui.label(tl!("Register a public app in the Twitch console. Pick a unique name and a category, then add this redirect URL."));
                ui.horizontal_wrapped(|ui|{
                    ui.monospace("http://localhost");
                    if button(app,ui,"content.setup.twitch.redirect",tl!("Copy redirect URL"),true){ui.ctx().copy_text("http://localhost".into());}
                });
                ui.hyperlink_to(tl!("Open Twitch console"),"https://dev.twitch.tv/console/apps");
                ui.label(tl!("Choose Public and click Create. If you already have a public app, continue."));
                if button(app,ui,"content.step.twitch",tl!("I have a Client ID"),true){s.setup_step=1;}
            }
            "twitch"=>{
                ui.label(tl!("Open Manage in Twitch and paste the Client ID. No secret is needed."));
                ui.add(egui::TextEdit::singleline(&mut s.twitch_client).hint_text(tl!("Public Client ID")));
                let client=s.twitch_client.trim().to_string();
                if button(app,ui,"content.connect.twitch",tl!("Connect Twitch in browser"),!client.is_empty()&&s.task.is_none()){
                    start_task(s,ui.ctx(),json!({"op":"connect_twitch","clientId":client}),None);
                }
            }
            "obs"=>{
                ui.label(tl!("1. Open OBS Studio on this PC. Choose Tools > WebSocket Server Settings and enable the server and authentication."));
                ui.hyperlink_to(tl!("Open official OBS setup guide"),"https://obsproject.com/kb/remote-control-guide");
                ui.label(tl!("2. Enter the port and server password shown in OBS."));
                ui.horizontal(|ui|{ui.label(tl!("Port"));ui.add(egui::DragValue::new(&mut s.obs_port).range(1..=65535));});
                ui.add(egui::TextEdit::singleline(&mut s.obs_password).password(true).hint_text(tl!("OBS WebSocket password")));
                if button(app,ui,"content.connect.obs",tl!("3. Connect OBS"),s.task.is_none()){
                    let password=std::mem::take(&mut s.obs_password);let port=s.obs_port;
                    start_task(s,ui.ctx(),json!({"op":"connect_obs","port":port,"password":password}),None);
                }
                ui.label(tl!("4. In OBS enable Replay Buffer in Settings > Output and start it before saving replays from the Inbox."));
            }
            "youtube" if s.setup_step==0=>{
                ui.label(tl!("Choose or create a Google Cloud project and enable YouTube Data API v3."));
                ui.hyperlink_to(tl!("Open YouTube API setup"),"https://console.cloud.google.com/apis/library/youtube.googleapis.com");
                if button(app,ui,"content.step.google",tl!("Continue to consent settings"),true){
                    s.setup_step=1;ui.ctx().open_url(egui::OpenUrl::new_tab("https://console.cloud.google.com/auth/audience"));
                }
                if button(app,ui,"content.step.havejson",tl!("I already have a desktop JSON file"),true){s.setup_step=2;}
            }
            "youtube" if s.setup_step==1=>{
                ui.label(tl!("Set the app name and contact email. Choose External for a personal account. In Testing, add the channel owner as a test user."));
                ui.hyperlink_to(tl!("Open consent settings"),"https://console.cloud.google.com/auth/audience");
                if button(app,ui,"content.step.googleclient",tl!("Continue to credentials"),true){
                    s.setup_step=2;ui.ctx().open_url(egui::OpenUrl::new_tab("https://console.cloud.google.com/apis/credentials"));
                }
            }
            "youtube"=>{
                ui.label(tl!("Create an OAuth Client ID, choose Desktop app and download the JSON file. Select it below to sign in."));
                ui.hyperlink_to(tl!("Open Google credentials"),"https://console.cloud.google.com/apis/credentials");
                if button(app,ui,"content.connect.youtube",tl!("Choose JSON and sign in"),s.task.is_none()){
                    let ctx=ui.ctx().clone();let owner=s.base.clone();
                    app.pick_ui(FileDialog::open_file("Google Desktop OAuth client",&["json"]),move |_,paths|{
                        if let Some(path)=paths.first(){modify(&ctx,&owner,|s|{start_task(s,&ctx,json!({"op":"connect_youtube","clientFile":path}),None);});}
                    });
                }
            }
            "kick" if s.setup_step==0=>{
                ui.label(tl!("Register an app in Kick developer settings with this redirect URL. This connection verifies your identity only."));
                ui.horizontal_wrapped(|ui|{
                    ui.monospace("http://localhost:47831/callback");
                    if button(app,ui,"content.setup.kick.redirect",tl!("Copy redirect URL"),true){ui.ctx().copy_text("http://localhost:47831/callback".into());}
                });
                ui.hyperlink_to(tl!("Open Kick settings"),"https://kick.com/settings/developer");
                if button(app,ui,"content.step.kick",tl!("Continue to sign-in"),true){s.setup_step=1;}
            }
            "kick"=>{
                ui.label(tl!("Paste your app credentials to authorize Kick."));
                ui.add(egui::TextEdit::singleline(&mut s.kick_client).hint_text(tl!("Client ID")));
                ui.add(egui::TextEdit::singleline(&mut s.kick_secret).password(true).hint_text(tl!("Client Secret")));
                if button(app,ui,"content.connect.kick.browser",tl!("Connect KICK in browser"),!s.kick_client.trim().is_empty()&&!s.kick_secret.trim().is_empty()&&s.task.is_none()){
                    let client=s.kick_client.trim().to_owned();let secret=std::mem::take(&mut s.kick_secret);
                    start_task(s,ui.ctx(),json!({"op":"connect_kick_browser","clientId":client,"clientSecret":secret}),None);
                }
                ui.label(tl!("KICK account identity only; clip/VOD downloads are not available."));
                ui.collapsing(tl!("Use an existing authorized user token instead"),|ui|{
                    ui.add(egui::TextEdit::singleline(&mut s.token).password(true).hint_text(tl!("KICK user access token")));
                    if button(app,ui,"content.connect.kick.token",tl!("Verify and save KICK connection"),!s.token.trim().is_empty()&&s.task.is_none()){
                        let token=std::mem::take(&mut s.token);
                        start_task(s,ui.ctx(),json!({"op":"connect_kick","token":token}),None);
                    }
                });
            }
            "instagram"|"facebook" if s.setup_step==0=>{
                ui.label(tl!("Select or create your app in the Meta dashboard."));
                ui.hyperlink_to(tl!("Open Meta dashboard"),"https://developers.facebook.com/apps/");
                if provider=="instagram"{
                    ui.label(tl!("Use Instagram Login with a Creator or Business account. Generate a token with instagram_business_basic and instagram_business_content_publishing."));
                    ui.hyperlink_to(tl!("Instagram setup help"),"https://developers.facebook.com/docs/instagram-platform/");
                }else{
                    ui.label(tl!("Get a Page token for the Page you manage. Enable pages_manage_posts, pages_read_engagement and pages_show_list."));
                    ui.hyperlink_to(tl!("Open Graph API Explorer"),"https://developers.facebook.com/tools/explorer/");
                }
                if button(app,ui,"content.step.meta",tl!("I have my token"),true){s.setup_step=1;}
            }
            "instagram"|"facebook"=>{
                if provider=="facebook"{ui.label(tl!("Facebook Page ID"));ui.text_edit_singleline(&mut s.page_id);}
                ui.label(tl!("Paste the access token for this account."));
                ui.add(egui::TextEdit::singleline(&mut s.token).password(true).hint_text(tl!("Access token")));
                if button(app,ui,"content.connect.token",tl!("Verify and save connection"),!s.token.trim().is_empty()&&(provider!="facebook"||!s.page_id.trim().is_empty())&&s.task.is_none()){
                    let token=std::mem::take(&mut s.token);let page=s.page_id.clone();
                    start_task(s,ui.ctx(),json!({"op":format!("connect_{provider}"),"token":token,"pageId":page}),None);
                }
                ui.label(tl!("Account verification checks identity. Publishing still depends on the token's granted permissions."));
            }
            "tiktok"=>{
                ui.label(tl!("Save a username to identify your destination. Finish uploads manually on TikTok."));
                s.dirty|=ui.add(egui::TextEdit::singleline(&mut s.data.tiktok_handle).hint_text(tl!("TikTok username (optional)"))).changed();
                ui.hyperlink_to(tl!("Open TikTok upload"),"https://www.tiktok.com/upload");
            }
            _=>{}
        }
    }
    fn inbox(app:&mut FilmcraftApp,ui:&mut Ui,s:&mut State){
        ui.horizontal_wrapped(|ui|{
            let ready=s.account("twitch").is_some();
            let days=s.data.twitch_days;
            if button(app,ui,"content.inbox.sync",tl!("Fetch Twitch clips"),ready&&s.task.is_none()){
                s.last_sync=Instant::now();start_task(s,ui.ctx(),json!({"op":"sync_twitch","days":days,"limit":20}),None);
            }
            if button(app,ui,"content.inbox.replay",tl!("Save OBS replay"),s.account("obs").is_some()&&s.task.is_none()){
                start_task(s,ui.ctx(),json!({"op":"save_replay"}),None);
            }
        });
        ui.horizontal_wrapped(|ui|{
            s.dirty|=ui.checkbox(&mut s.data.auto_twitch,tl!("Sync Twitch automatically while JackCraft is open")).changed();
            ui.label(tl!("Days"));s.dirty|=ui.add(egui::DragValue::new(&mut s.data.twitch_days).range(1..=30)).changed();
        });
        ui.horizontal_wrapped(|ui|{
            egui::ComboBox::from_id_salt("content-source").selected_text(&s.source).show_ui(ui,|ui|{
                for name in ["Local","OBS","Twitch","KICK","YouTube","Instagram","TikTok","Facebook"]{ui.selectable_value(&mut s.source,name.into(),name);}
            });
            if button(app,ui,"content.inbox.add",tl!("Add authorised video files…"),!s.blocked){pick_files(app,ui.ctx().clone(),s.source.clone(),s.base.clone());}
        });
        ui.horizontal_wrapped(|ui|{
            if button(app,ui,"content.inbox.watch",tl!("Choose recordings folder…"),!s.blocked){
                let ctx=ui.ctx().clone();let owner=s.base.clone();let at=(!s.data.watch_folder.is_empty()).then(||s.data.watch_folder.clone());
                app.pick_ui(FileDialog::Folder{at},move |_,paths|{
                    if let Some(path)=paths.first(){modify(&ctx,&owner,|s|{s.data.watch_folder=path.clone();s.dirty=true;s.scan();});}
                });
            }
            if button(app,ui,"content.inbox.scan",tl!("Scan now"),!s.data.watch_folder.is_empty()){s.scan();}
        });
        ui.label(if s.data.watch_folder.is_empty(){"No recordings folder selected"}else{&s.data.watch_folder});
        s.dirty|=ui.checkbox(&mut s.data.auto_watch,tl!("Watch for new recordings")).changed();
        ui.separator();ui.horizontal_wrapped(|ui|{
            ui.label(format!("{} items",s.data.entries.len()));
            ui.add(egui::TextEdit::singleline(&mut s.search).hint_text(tl!("Search inbox")));
        });
        let search=s.search.to_lowercase();
        let entries:Vec<_>=s.data.entries.iter().filter(|e|search.is_empty()||format!("{} {} {}",e.title,e.source,e.creator).to_lowercase().contains(&search)).take(300).cloned().collect();
        for e in entries{
            ui.group(|ui|{
                let label=if e.title.is_empty(){&e.path}else{&e.title};
                if ui.selectable_label(s.selected==e.id,label).clicked(){s.selected=e.id.clone();s.use_range=false;s.start=0.0;s.end=if e.duration>0.0{e.duration}else{30.0};}
                ui.label(format!("{} · {} views · {}{}",e.source,e.views,e.creator,if e.prepared>0{" · Prepared"}else{""}));
                if e.url.starts_with("https://www.twitch.tv/")||e.url.starts_with("https://clips.twitch.tv/"){ui.hyperlink_to(tl!("View original"),&e.url);}
                if !Path::new(&e.path).is_file(){ui.label(tl!("Source file unavailable"));}
            });
        }
        if let Some(e)=s.data.entries.iter().find(|e|e.id==s.selected).cloned(){
            ui.separator();ui.strong(tl!("Prepare selected video"));
            recipe_picker(ui,s);
            ui.checkbox(&mut s.use_range,tl!("Extract a local VOD range"));
            if s.use_range{
                ui.horizontal_wrapped(|ui|{
                    ui.label(tl!("Start seconds"));ui.add(egui::DragValue::new(&mut s.start).range(0.0..=86400.0).speed(1.0));
                    ui.label(tl!("End seconds"));ui.add(egui::DragValue::new(&mut s.end).range(0.0..=86400.0).speed(1.0));
                });
            }
            if button(app,ui,"content.inbox.prepare",tl!("Create editable timeline"),Path::new(&e.path).is_file()&&!s.blocked){
                let range=s.use_range;prepare(app,s,&e.id,range);
            }
            if button(app,ui,"content.inbox.forget",tl!("Remove from inbox (keep file)"),!s.blocked){
                s.data.entries.retain(|x|x.id!=e.id);s.selected.clear();s.dirty=true;
            }
        }
        let pending:Vec<_>=s.data.entries.iter().filter(|e|e.prepared==0&&Path::new(&e.path).is_file()).take(10).map(|e|e.id.clone()).collect();
        if button(app,ui,"content.inbox.batch",tl!("Prepare up to 10 unprocessed videos"),!pending.is_empty()&&!s.blocked){
            for id in pending{prepare(app,s,&id,false);}
        }
        ui.label(tl!("Every preparation creates a separate sequence in the open project. It never overwrites the current timeline."));
    }
    fn vods(app:&mut FilmcraftApp,ui:&mut Ui,s:&mut State){
        ui.label(tl!("List Twitch VODs from the connected broadcaster. Create a 5–60 second Twitch clip, or import your original recordings for longer segments."));
        if button(app,ui,"content.vods.refresh",tl!("Refresh Twitch VODs"),s.account("twitch").is_some()&&s.task.is_none()){
            start_task(s,ui.ctx(),json!({"op":"list_vods"}),None);
        }
        for v in s.vods.clone(){
            let id=v["id"].as_str().unwrap_or_default();
            let title=v["title"].as_str().unwrap_or("VOD");
            if ui.selectable_label(s.vod_id==id,format!("{title} · {}",v["duration"].as_str().unwrap_or_default())).clicked(){
                s.vod_id=id.to_string();s.vod_title=title.to_string();
            }
            if let Some(url)=v["url"].as_str().filter(|u|u.starts_with("https://www.twitch.tv/")){ui.hyperlink_to(tl!("View VOD"),url);}
        }
        if !s.vod_id.is_empty(){
            ui.label(tl!("Clip title"));ui.text_edit_singleline(&mut s.vod_title);
            ui.horizontal_wrapped(|ui|{
                ui.label(tl!("VOD end timestamp (seconds)"));ui.add(egui::DragValue::new(&mut s.vod_end).range(5..=86400));
                ui.label(tl!("Clip duration"));ui.add(egui::DragValue::new(&mut s.vod_duration).range(5..=60));
            });
            if button(app,ui,"content.vods.clip",tl!("Create clip on Twitch"),s.task.is_none()&&s.vod_end>=s.vod_duration&&!s.vod_title.is_empty()){
                let request=json!({"op":"clip_vod","vodId":s.vod_id,"endSeconds":s.vod_end,"duration":s.vod_duration,"title":s.vod_title});
                start_task(s,ui.ctx(),request,None);
            }
        }
        ui.separator();ui.heading(tl!("Original recordings"));
        ui.label(tl!("Use OBS recordings or authorised exports of your own VODs. Full remote YouTube and KICK VOD downloads are not exposed by their supported APIs."));
        ui.hyperlink_to(tl!("YouTube Studio"),"https://studio.youtube.com/");
        ui.hyperlink_to(tl!("KICK creator dashboard"),"https://kick.com/dashboard");
        if button(app,ui,"content.vods.import",tl!("Import local VOD…"),!s.blocked){pick_files(app,ui.ctx().clone(),"Local VOD".into(),s.base.clone());}
    }
    fn recipe_picker(ui:&mut Ui,s:&mut State){
        let name=s.recipe().name;
        egui::ComboBox::from_id_salt("content-profile-picker").selected_text(name).show_ui(ui,|ui|{
            for (i,r) in s.data.recipes.iter().enumerate(){s.dirty|=ui.selectable_value(&mut s.data.active_recipe,i,&r.name).changed();}
        });
    }
    fn profiles(app:&mut FilmcraftApp,ui:&mut Ui,s:&mut State){
        ui.label(tl!("Profiles persist between projects. Capture the selected footage's edit settings, sequence dimensions, embedded colour grade and first caption track style."));
        recipe_picker(ui,s);ui.label(tl!("New profile name"));ui.text_edit_singleline(&mut s.profile_name);
        let valid=!s.profile_name.trim().is_empty()&&s.profile_name.len()<=100&&!s.data.recipes.iter().any(|r|r.name.eq_ignore_ascii_case(s.profile_name.trim()));
        ui.horizontal_wrapped(|ui|{
            if button(app,ui,"content.profile.new",tl!("New vertical profile"),valid&&!s.blocked){
                s.data.recipes.push(Recipe{name:s.profile_name.trim().into(),profile:default_recipe()});
                s.data.active_recipe=s.data.recipes.len()-1;s.profile_name.clear();s.dirty=true;
            }
            if button(app,ui,"content.profile.capture",tl!("Save selected clip as profile"),valid&&app.session.active_sequence().is_some()&&!s.blocked){
                match app.session.execute("content.captureProfile",json!({})){
                    Ok(profile)=>{s.data.recipes.push(Recipe{name:s.profile_name.trim().into(),profile});s.data.active_recipe=s.data.recipes.len()-1;s.profile_name.clear();s.dirty=true;s.message="Content profile saved.".into();}
                    Err(e)=>s.message=e.to_string(),
                }
            }
        });
        let Some(recipe)=s.data.recipes.get_mut(s.data.active_recipe) else{return;};
        let p=&mut recipe.profile;
        let mut width=p["width"].as_u64().unwrap_or(1080);let mut height=p["height"].as_u64().unwrap_or(1920);
        let mut fps=p["fps"].as_f64().unwrap_or(60.0);let mut bitrate=p["bitrateKbps"].as_u64().unwrap_or(18000);
        let mut captions=p["captions"].as_bool().unwrap_or(false);let mut pauses=p["removePauses"].as_bool().unwrap_or(false);let mut fill=p["fill"].as_bool().unwrap_or(true);
        let mut model=p["model"].as_str().unwrap_or("whisper-base").to_string();
        let mut changed=false;
        ui.horizontal_wrapped(|ui|{
            ui.label(tl!("Width"));changed|=ui.add(egui::DragValue::new(&mut width).range(16..=8192)).changed();
            ui.label(tl!("Height"));changed|=ui.add(egui::DragValue::new(&mut height).range(16..=8192)).changed();
        });
        ui.horizontal_wrapped(|ui|{ui.label(tl!("Frame rate"));changed|=ui.add(egui::DragValue::new(&mut fps).range(1.0..=120.0).speed(1.0)).changed();});
        ui.horizontal_wrapped(|ui|{ui.label(tl!("Export bitrate (kbps)"));changed|=ui.add(egui::DragValue::new(&mut bitrate).range(1000..=100000)).changed();});
        changed|=ui.checkbox(&mut fill,tl!("Fill frame for uncaptured clips (crop to aspect ratio)")).changed();
        changed|=ui.checkbox(&mut captions,tl!("Generate editable captions")).changed();
        changed|=ui.checkbox(&mut pauses,tl!("Remove transcript pauses (review before publishing)")).changed();
        ui.label(tl!("Whisper model"));ui.horizontal_wrapped(|ui|{
            changed|=ui.text_edit_singleline(&mut model).changed();
            if button(app,ui,"content.profile.model",tl!("Download model"),!model.is_empty()){
                match app.session.execute("transcript.downloadModel",json!({"model":model})){Ok(_)=>s.message="Model downloaded.".into(),Err(e)=>s.message=e.to_string()}
            }
        });
        if changed{p["width"]=json!(width);p["height"]=json!(height);p["fps"]=json!(fps);p["bitrateKbps"]=json!(bitrate);
            p["captions"]=json!(captions);p["removePauses"]=json!(pauses);p["fill"]=json!(fill);p["model"]=json!(model);s.dirty=true;}
        ui.label(tl!("Captured clip effects and keyframes are applied to the new footage. Colour grading is captured as a portable still look. Multi-layer graphics, music and transitions are not copied as sequence templates yet."));
        if s.data.recipes.len()>1&&button(app,ui,"content.profile.remove",tl!("Delete selected profile"),!s.blocked){
            s.data.recipes.remove(s.data.active_recipe);s.data.active_recipe=0;s.dirty=true;
        }
    }
    fn render(app:&mut FilmcraftApp,s:&mut State){
        let dir=s.base.join("Exports");
        if let Err(e)=fs::create_dir_all(&dir){s.message=e.to_string();return;}
        let path=dir.join(format!("content-{}.mp4",now_id())).to_string_lossy().to_string();
        let recipe=s.recipe();
        match app.session.execute("file.exportMedia",json!({"path":path,"format":"h264","bitrateKbps":recipe.profile["bitrateKbps"].as_u64().unwrap_or(18000),
            "hardwareEncoding":"auto","burnCaptions":true,"range":"entire","wait":false})){
            Ok(v)=>if let Some(id)=v["job"].as_u64(){
                s.export=Some(PendingExport{id,path:v["path"].as_str().unwrap_or(&path).to_string()});
                s.acknowledged=false;s.message="Rendering the current sequence; publication stays manual.".into();
            }else{s.message="No export job was returned.".into();},
            Err(e)=>s.message=e.to_string(),
        }
    }
    fn queue(s:&mut State){
        let path=s.publish_path.trim();
        let Ok((size,modified))=stamp(Path::new(path)) else{s.message="Choose a rendered MP4 first.".into();return;};
        if Path::new(path).extension().and_then(|e|e.to_str()).is_none_or(|e|!e.eq_ignore_ascii_case("mp4")){s.message="Choose a rendered MP4.".into();return;}
        let mut added=0;let mut refused=0;
        for (i,provider) in ["youtube","instagram","facebook","tiktok"].iter().enumerate(){
            if !s.destinations[i]{continue;}
            let (account,account_name)=if *provider=="tiktok"{("manual".into(),if s.data.tiktok_handle.trim().is_empty(){"Manual TikTok handoff".into()}else{format!("TikTok: {}",s.data.tiktok_handle.trim())})}
                else if let Some((id,name))=s.account(provider){if id.is_empty(){refused+=1;continue;}(id,name)}
                else{refused+=1;continue;};
            if s.data.jobs.iter().any(|j|j.path.eq_ignore_ascii_case(path)&&j.provider==*provider&&j.account==account){refused+=1;continue;}
            s.data.jobs.push(PublishJob{id:format!("{}-{provider}",now_id()),provider:(*provider).into(),account,account_name,path:path.into(),size,modified,
                title:s.title.clone(),description:s.description.clone(),privacy:s.privacy.clone(),publish_at:if *provider=="youtube"{s.schedule.clone()}else{String::new()},
                made_for_kids:s.made_for_kids,status:if *provider=="tiktok"{"manual".into()}else{"ready".into()},..Default::default()});
            added+=1;
        }
        if added>0{s.dirty=true;}
        s.acknowledged=false;s.message=format!("{added} publishing jobs added; {refused} unavailable or duplicate destinations. Nothing has been uploaded.");
    }
    fn publish(app:&mut FilmcraftApp,ui:&mut Ui,s:&mut State){
        ui.label(tl!("Render your current timeline, review it, then explicitly approve publishing. Each destination is tracked separately."));
        recipe_picker(ui,s);
        if button(app,ui,"content.publish.render",tl!("Render current timeline to MP4"),app.session.active_sequence().is_some()&&s.export.is_none()&&!s.blocked){render(app,s);}
        if let Some(export)=&s.export{
            if let Some(j)=app.session.jobs.iter().find(|j|j.id==export.id){ui.add(egui::ProgressBar::new(j.progress.fraction() as f32).show_percentage());}
        }
        if button(app,ui,"content.publish.choose",tl!("Choose finished MP4…"),s.export.is_none()){
            let ctx=ui.ctx().clone();let owner=s.base.clone();
            app.pick_ui(FileDialog::open_file("Rendered MP4",&["mp4"]),move|_,paths|{
                if let Some(path)=paths.first(){modify(&ctx,&owner,|s|{s.publish_path=path.clone();s.acknowledged=false;});}
            });
        }
        ui.label(if s.publish_path.is_empty(){"No rendered video selected"}else{&s.publish_path});
        if button(app,ui,"content.publish.preview",tl!("Open rendered video for review"),Path::new(&s.publish_path).is_file()){
            if let Err(e)=Command::new("explorer.exe").arg(&s.publish_path).spawn(){s.message=e.to_string();}
        }
        ui.label(tl!("Title"));if ui.text_edit_singleline(&mut s.title).changed(){s.acknowledged=false;}
        ui.label(tl!("Description / caption"));if ui.text_edit_multiline(&mut s.description).changed(){s.acknowledged=false;}
        for (i,(provider,label)) in [("youtube","YouTube / Shorts"),("instagram","Instagram Reels"),("facebook","Facebook Reels"),("tiktok","TikTok (manual handoff)")].iter().enumerate(){
            let connected=*provider=="tiktok"||s.account(provider).is_some();
            ui.horizontal_wrapped(|ui|{
                if ui.add_enabled(connected,egui::Checkbox::new(&mut s.destinations[i],*label)).changed(){s.acknowledged=false;}
                if !connected{ui.label(tl!("Connect account first"));}
            });
        }
        ui.label(tl!("YouTube visibility"));
        egui::ComboBox::from_id_salt("content-privacy").selected_text(&s.privacy).show_ui(ui,|ui|{
            for privacy in ["private","unlisted","public"]{if ui.selectable_value(&mut s.privacy,privacy.into(),privacy).changed(){s.acknowledged=false;}}
        });
        if ui.checkbox(&mut s.made_for_kids,tl!("YouTube: made for kids")).changed(){s.acknowledged=false;}
        ui.label(tl!("Optional YouTube schedule (ISO date/time with offset; leave blank to upload now)"));
        if ui.add(egui::TextEdit::singleline(&mut s.schedule).hint_text("2027-01-01T18:00:00+11:00")).changed(){s.acknowledged=false;}
        ui.label(tl!("Instagram and Facebook are public Reel submissions. TikTok requires manual upload."));
        ui.checkbox(&mut s.acknowledged,tl!("I reviewed the video, have the necessary rights and verified the selected accounts."));
        if button(app,ui,"content.publish.queue",tl!("Add reviewed content to publishing queue"),s.acknowledged&&!s.title.trim().is_empty()&&!s.publish_path.is_empty()&&!s.blocked){queue(s);}
        ui.separator();ui.heading(tl!("Publishing queue"));jobs(app,ui,s);
    }
    fn jobs(app:&mut FilmcraftApp,ui:&mut Ui,s:&mut State){
        let ready=s.data.jobs.iter().any(|j|j.status=="ready");
        ui.checkbox(&mut s.approve_all,tl!("Approve all ready jobs for the listed accounts"));
        if button(app,ui,"content.queue.all",tl!("Submit approved jobs sequentially"),ready&&s.approve_all&&s.task.is_none()&&!s.blocked){
            s.approve_all=false;s.publish_all=true;
        }
        if s.publish_all&&button(app,ui,"content.queue.stop",tl!("Stop after current upload"),true){s.publish_all=false;}
        for j in s.data.jobs.clone(){
            ui.group(|ui|{
                ui.strong(format!("{} · {}",j.provider,j.title));ui.label(format!("{} · {}",j.account_name,j.status));
                if !j.publish_at.is_empty(){ui.label(format!("Scheduled for {}",j.publish_at));}
                if j.provider=="youtube"{ui.label(format!("Visibility: {}",j.privacy));}
                if !j.detail.is_empty(){ui.label(&j.detail);}
                if j.status=="ready"{
                    if button(app,ui,&format!("content.queue.submit.{}",j.id),tl!("Approve and submit"),s.task.is_none()&&!s.blocked){submit_job(s,ui.ctx(),&j.id);}
                    if button(app,ui,&format!("content.queue.remove.{}",j.id),tl!("Remove ready job"),!s.blocked){s.data.jobs.retain(|x|x.id!=j.id);s.dirty=true;}
                }else if j.status=="manual"{
                    ui.label(&j.path);ui.label(tl!("Confirm the correct TikTok account in your browser before uploading."));ui.hyperlink_to(tl!("Open TikTok to finish upload"),"https://www.tiktok.com/upload");
                    if button(app,ui,&format!("content.queue.manual.{}",j.id),tl!("Mark manually published"),!s.blocked){
                        if let Some(x)=s.data.jobs.iter_mut().find(|x|x.id==j.id){x.status="manual-published".into();s.dirty=true;}
                    }
                }else if j.status=="review"{
                    ui.label(tl!("This upload may have been interrupted. Check the platform; no automatic retry is allowed."));
                    if button(app,ui,&format!("content.queue.confirm.{}",j.id),tl!("Confirmed published on platform"),!s.blocked){
                        if let Some(x)=s.data.jobs.iter_mut().find(|x|x.id==j.id){x.status="confirmed".into();s.dirty=true;}
                    }
                    if button(app,ui,&format!("content.queue.retry.{}",j.id),tl!("Confirmed not published — return to ready"),!s.blocked&&s.task.is_none()){
                        if let Some(x)=s.data.jobs.iter_mut().find(|x|x.id==j.id){x.status="ready".into();x.detail.clear();s.dirty=true;}
                    }
                }else if !j.url.is_empty()&&(j.url.starts_with("https://studio.youtube.com/")||j.url=="https://www.instagram.com/"||j.url=="https://www.facebook.com/"){ui.hyperlink_to(tl!("Check destination"),&j.url);}
            });
        }
    }
    pub fn show(app:&mut FilmcraftApp,ui:&mut Ui,rect:Rect){
        let mut ui=ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(8.0)).id_salt("content-studio"));
        let ctx=ui.ctx().clone();
        let mut s=match read_state(&ctx){Some(s)=>s,None=>match root(){Ok(p)=>State::new(p),Err(e)=>{ui.label(e);return;}}};
        ui.heading(tl!("JackCraft Content Studio"));
        social_profiles(app,&mut ui,&mut s);
        ui.horizontal_wrapped(|ui|{
            for (index,label) in [tl!("Inbox"),tl!("VODs"),tl!("Edit Profiles"),tl!("Publish"),tl!("Calendar"),tl!("Accounts")].iter().enumerate(){
                let r=ui.selectable_label(s.tab==index,*label);app.auto.add_response(&format!("content.tab.{index}"),&r,label);
                if r.clicked(){s.tab=index;}
            }
        });
        if s.task.is_some(){ui.horizontal(|ui|{ui.spinner();ui.label(tl!("Background operation running"));});}
        if !s.message.is_empty() && (s.tab!=5 || s.task.is_none()){ui.label(&s.message);}
        if s.blocked {ui.label(tl!("The original library is preserved. Repair or restore its manifest before making changes."));write_state(&ctx,s);return;}
        ui.separator();
        egui::ScrollArea::vertical().id_salt(("content-studio-scroll",s.tab,s.setup_provider.clone())).show(&mut ui,|ui|match s.tab{
            0=>inbox(app,ui,&mut s),1=>vods(app,ui,&mut s),2=>profiles(app,ui,&mut s),3=>publish(app,ui,&mut s),
            4=>{ui.heading(tl!("Publication calendar and history"));ui.label(tl!("Scheduled YouTube uploads use the platform schedule. Other destinations remain ready for explicit approval."));jobs(app,ui,&mut s);},
            _=>accounts(app,ui,&mut s),
        });
        write_state(&ctx,s);
    }

    #[cfg(test)]
    mod tests{
        use super::*;
        #[test]
        fn content_studio_social_profiles_isolate_accounts_queues_and_preserve_legacy(){
            let dir=tempfile::tempdir().unwrap();
            let home=dir.path();
            let mut legacy=Data::default();
            legacy.jobs.push(PublishJob{id:"legacy-job".into(),status:"ready".into(),..Default::default()});
            save_data(home,&legacy).unwrap();
            fs::create_dir_all(home.join("Credentials")).unwrap();
            fs::write(home.join("Credentials/twitch.bin"),b"sentinel fixture").unwrap();
            let mut s=State::new(home.to_path_buf());
            assert_eq!(s.active_social_name(),"My Socials");
            assert_eq!(s.data.jobs.len(),1);
            let mut next=s.catalog.clone();
            next.profiles.push(SocialProfile{id:"123".into(),name:"Second profile".into()});
            next.active="123".into();
            s.change_social(next);
            assert_eq!(s.active_social_name(),"Second profile");
            assert_ne!(s.base,home);
            assert!(s.data.jobs.is_empty());
            assert!(s.account("twitch").is_none());
            assert!(!s.base.join("Credentials/twitch.bin").exists());
            s.data.jobs.push(PublishJob{id:"second-job".into(),status:"ready".into(),..Default::default()});
            s.dirty=true;
            let mut next=s.catalog.clone();next.active="legacy".into();
            s.change_social(next);
            assert_eq!(s.data.jobs[0].id,"legacy-job");
            assert_eq!(fs::read(home.join("Credentials/twitch.bin")).unwrap(),b"sentinel fixture");
            let reopened=State::new(home.to_path_buf());
            assert_eq!(reopened.active_social_name(),"My Socials");
            assert_eq!(load_data(&profile_dir(home,"123")).unwrap().jobs[0].id,"second-job");
            let mut bad=reopened.catalog.clone();bad.profiles[1].id="../Credentials".into();
            assert!(save_catalog(home,&bad).is_err());
        }
        #[test]
        fn content_studio_registered_app_is_not_a_connected_account(){
            let dir=tempfile::tempdir().unwrap();
            let mut s=State::new(dir.path().to_path_buf());
            s.account_status=json!([{"provider":"twitch","connected":false,"appRegistered":true}]);
            assert!(s.app_registered("twitch"));
            assert!(s.account("twitch").is_none());
            assert_eq!(saved_sign_in("twitch").unwrap(),json!({"op":"connect_twitch","useSaved":true}));
            assert!(saved_sign_in("instagram").is_none());
            assert_eq!(link_action(&s,"twitch"),"Link account");
            s.account_status=json!([{"provider":"twitch","connected":true,"name":"Fixture"}]);
            assert_eq!(link_action(&s,"twitch"),"Manage");
            assert_eq!(link_action(&s,"youtube"),"Link account");
            s.setup_provider="instagram".into();s.setup_step=1;s.token="fixture".into();
            select_account_setup(&mut s,"facebook");
            assert!(s.token.is_empty());assert_eq!(s.setup_step,0);
            assert!(s.account("facebook").is_none());
        }
        #[test]
        fn content_studio_optional_destinations_do_not_block_connected_accounts(){
            let dir=tempfile::tempdir().unwrap();
            let file=dir.path().join("review.mp4");fs::write(&file,b"fixture").unwrap();
            let mut s=State::new(dir.path().to_path_buf());
            assert!(s.account("twitch").is_none());
            s.account_status=json!([{"provider":"youtube","connected":true,"id":"test-channel","name":"Fixture channel"},
                {"provider":"instagram","connected":false},{"provider":"facebook","connected":false}]);
            s.publish_path=file.to_string_lossy().into_owned();s.title="Fixture".into();
            s.destinations=[true,true,true,true];s.data.tiktok_handle="fixture-user".into();
            queue(&mut s);
            assert_eq!(s.data.jobs.len(),2);
            assert!(s.data.jobs.iter().any(|j|j.provider=="youtube"&&j.status=="ready"));
            assert!(s.data.jobs.iter().any(|j|j.provider=="tiktok"&&j.status=="manual"&&j.account_name.contains("fixture-user")));
            assert!(!s.data.jobs.iter().any(|j|j.provider=="instagram"||j.provider=="facebook"));
        }
        #[test]
        fn content_studio_local_dedup_and_persistent_profile(){
            let dir=tempfile::tempdir().unwrap();let file=dir.path().join("recording.mp4");fs::write(&file,b"fixture").unwrap();
            let mut data=Data::default();assert!(insert_local(&mut data,&file,"OBS").unwrap());
            assert!(!insert_local(&mut data,&file,"Local").unwrap());
            data.recipes[0].profile["captions"]=json!(true);
            data.jobs.push(PublishJob{id:"test".into(),status:"uploading".into(),..Default::default()});
            save_data(dir.path(),&data).unwrap();
            let reopened=load_data(dir.path()).unwrap();
            assert_eq!(reopened.entries.len(),1);assert_eq!(reopened.recipes[0].profile["captions"],true);
            assert_eq!(reopened.jobs[0].status,"review");
            assert!(file.is_file());
        }
        #[test]
        fn content_studio_duplicate_remote_clip_keeps_prepared_state(){
            let dir=tempfile::tempdir().unwrap();let file=dir.path().join("clip.mp4");fs::write(&file,b"fixture").unwrap();
            let mut data=Data::default();let entry=Entry{id:"twitch:clip".into(),path:file.to_string_lossy().to_string(),source:"Twitch".into(),title:"First".into(),..Default::default()};
            merge(&mut data,entry.clone());data.entries[0].prepared=1;
            merge(&mut data,Entry{title:"Updated".into(),..entry});
            assert_eq!(data.entries.len(),1);assert_eq!(data.entries[0].prepared,1);assert_eq!(data.entries[0].title,"Updated");
        }
    }
}

#[cfg(windows)]
pub use desktop::show;
#[cfg(windows)]
pub(crate) use desktop::poll;
