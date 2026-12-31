//! Dados locais do Lua Browser: favoritos, historico, downloads e ajustes.
//! Tudo em %LOCALAPPDATA%\VelozBrowser\ como JSON simples.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

pub fn data_dir() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().into_owned());
    let d = PathBuf::from(base).join("VelozBrowser");
    let _ = fs::create_dir_all(&d);
    d
}

pub fn udf_dir() -> PathBuf {
    data_dir().join("webview2-udf")
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn read_json<T: for<'de> Deserialize<'de> + Default>(name: &str) -> T {
    let p = data_dir().join(name);
    fs::read_to_string(&p).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn write_json<T: Serialize>(name: &str, v: &T) {
    let p = data_dir().join(name);
    if let Ok(s) = serde_json::to_string_pretty(v) {
        let _ = fs::write(&p, s);
    }
}

// ---------------------------------------------------------------- favoritos

#[derive(Clone, Serialize, Deserialize)]
pub struct Favorite {
    pub title: String,
    pub url: String,
    #[serde(default)]
    pub folder: String,
}

pub fn load_favorites() -> Vec<Favorite> {
    read_json("favorites.json")
}

pub fn save_favorites(f: &[Favorite]) {
    write_json("favorites.json", &f);
}

// ---------------------------------------------------------------- historico

#[derive(Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub url: String,
    pub title: String,
    pub ts: u64,
}

pub fn add_history(url: &str, title: &str) {
    if url.is_empty() || url.starts_with("about:") || url.starts_with("data:") {
        return;
    }
    let mut h: Vec<HistoryEntry> = read_json("history.json");
    // evita duplicar a mesma url seguida
    if h.first().map(|e| e.url == url).unwrap_or(false) {
        return;
    }
    h.insert(0, HistoryEntry { url: url.into(), title: title.into(), ts: now() });
    h.truncate(2000);
    write_json("history.json", &h);
}

pub fn load_history() -> Vec<HistoryEntry> {
    read_json("history.json")
}

pub fn clear_history() {
    let _ = fs::remove_file(data_dir().join("history.json"));
}

// ---------------------------------------------------------------- downloads

#[derive(Clone, Serialize, Deserialize)]
pub struct DownloadEntry {
    pub file: String,
    pub url: String,
    pub ts: u64,
}

pub fn add_download(file: &str, url: &str) {
    let mut d: Vec<DownloadEntry> = read_json("downloads.json");
    d.insert(0, DownloadEntry { file: file.into(), url: url.into(), ts: now() });
    d.truncate(500);
    write_json("downloads.json", &d);
}

pub fn load_downloads() -> Vec<DownloadEntry> {
    read_json("downloads.json")
}

pub fn downloads_dir() -> PathBuf {
    let custom = read_json::<Settings>("settings.json").downloads_dir;
    let d = if custom.trim().is_empty() {
        let downloads = PathBuf::from(std::env::var("USERPROFILE").unwrap_or_default()).join("Downloads");
        let lua = downloads.join("Lua Browser");
        let antiga = downloads.join("VelozBrowser");
        // Renomeia a pasta padrao antiga uma vez, sem apagar nem duplicar
        // downloads. Se as duas existirem, nao mistura: usa a nova.
        if !lua.exists() && antiga.is_dir() {
            let _ = fs::rename(&antiga, &lua);
        }
        lua
    } else {
        PathBuf::from(custom.trim())
    };
    let _ = std::fs::create_dir_all(&d);
    d
}

// ---------------------------------------------------------------- downloads ao vivo
// progresso dos downloads em andamento nesta sessao (memoria, some ao fechar)

use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Clone, Copy, Default)]
pub struct DlState {
    pub received: i64,
    pub total: i64,
    pub state: i32, // 0=andando 1=pausado 2=concluido 3=cancelado/interrompido
}

static DL: Mutex<Option<HashMap<String, DlState>>> = Mutex::new(None);

fn dl_map() -> std::sync::MutexGuard<'static, Option<HashMap<String, DlState>>> {
    DL.lock().unwrap()
}

pub fn dl_set(path: &str, received: i64, total: i64, state: i32) {
    let mut g = dl_map();
    let m = g.get_or_insert_with(HashMap::new);
    m.insert(path.to_string(), DlState { received, total, state });
}

pub fn dl_get(path: &str) -> Option<DlState> {
    dl_map().as_ref().and_then(|m| m.get(path).copied())
}

/// Quantos downloads estao em andamento agora (state 0 = in progress).
/// Usado pela atualizacao automatica para nao fechar no meio de um download.
pub fn dl_active_count() -> usize {
    dl_map().as_ref().map(|m| m.values().filter(|s| s.state == 0).count()).unwrap_or(0)
}

pub fn clear_downloads() {
    let _ = fs::remove_file(data_dir().join("downloads.json"));
    if let Some(m) = dl_map().as_mut() { m.clear(); }
}

/// Texto curto do estado para a lista de downloads.
pub fn dl_label(path: &str) -> String {
    fn mb(n: i64) -> String {
        if n >= 1 << 20 { format!("{:.1} MB", n as f64 / (1 << 20) as f64) }
        else if n > 0 { format!("{} KB", n / 1024) }
        else { String::new() }
    }
    match dl_get(path) {
        Some(s) if s.state == 0 && s.total > 0 => {
            let pct = (s.received * 100 / s.total).max(1);
            let sz = mb(s.received);
            if sz.is_empty() { format!("{pct}%") } else { format!("{pct}% · {sz}") }
        }
        Some(s) if s.state == 0 => "baixando…".into(),
        Some(s) if s.state == 1 => "pausado".into(),
        Some(s) if s.state == 2 => "concluido".into(),
        Some(_) => "interrompido".into(),
        None => String::new(),
    }
}

// ---------------------------------------------------------------- ajustes

/// Página inicial padrão do Lua Browser.
pub const GOOGLE_HOME: &str = "https://www.google.com/";

#[derive(Clone, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default = "default_home")]
    pub home: String,
    #[serde(default = "yes")]
    pub restore_session: bool,
    #[serde(default)]
    pub do_not_track: bool,
    #[serde(default)]
    pub block_popups: bool,
    #[serde(default)]
    pub win_x: i32,
    #[serde(default)]
    pub win_y: i32,
    #[serde(default)]
    pub win_w: i32,
    #[serde(default)]
    pub win_h: i32,
    #[serde(default)]
    pub win_max: bool,
    #[serde(default = "default_search")]
    pub search_engine: String,
    #[serde(default = "yes")]
    pub show_favbar: bool,
    #[serde(default)]
    pub theme: i32, // 0=sistema, 1=claro, 2=escuro
    #[serde(default = "default_zoom")]
    pub zoom_default: f64,
    #[serde(default = "yes")]
    pub adblock: bool,
    #[serde(default)]
    pub adblock_off: Vec<String>,
    #[serde(default)]
    pub downloads_dir: String,
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default = "default_font_scale")]
    pub font_scale: f64,
    #[serde(default)]
    pub high_contrast: bool,
    #[serde(default)]
    pub chrome_import_prompted: bool,
    #[serde(default)]
    pub chrome_auto_imported: bool,
    #[serde(default)]
    pub browser_import_done: bool,
    #[serde(default)]
    pub browser_import_prompt_version: u32,
    #[serde(default)]
    pub browser_import_source: String,
    #[serde(default = "yes")]
    pub offer_passwords: bool,
}

fn default_home() -> String { GOOGLE_HOME.into() }
fn default_search() -> String { "https://www.google.com/search?q={q}".into() }
fn default_zoom() -> f64 { 1.0 }
fn yes() -> bool { true }
fn default_language() -> String { "pt-BR".into() }
fn default_font_scale() -> f64 { 1.0 }

impl Default for Settings {
    fn default() -> Self {
        Self {
            home: default_home(),
            restore_session: true,
            do_not_track: false,
            block_popups: false,
            win_x: 0,
            win_y: 0,
            win_w: 0,
            win_h: 0,
            win_max: false,
            search_engine: default_search(),
            show_favbar: true,
            theme: 0,
            zoom_default: 1.0,
            adblock: true,
            adblock_off: Vec::new(),
            downloads_dir: String::new(),
            language: default_language(),
            font_scale: 1.0,
            high_contrast: false,
            chrome_import_prompted: false,
            chrome_auto_imported: false,
            browser_import_done: false,
            browser_import_prompt_version: 0,
            browser_import_source: String::new(),
            offer_passwords: true,
        }
    }
}

pub fn load_settings() -> Settings {
    let mut s: Settings = read_json("settings.json");
    s.show_favbar = true; // barra de favoritos sempre aberta (pedido do Diego)
    s
}

pub fn save_settings(s: &Settings) {
    let mut c = s.clone(); c.show_favbar = true;
    write_json("settings.json", &c);
}


// ---------------------------------------------------------------- importacao de navegadores
#[derive(Clone, Debug, PartialEq)]
pub enum ImportKind { Chromium, Firefox, InternetExplorer }
#[derive(Clone, Debug)]
pub struct ImportSource {
    pub id: String,
    pub name: String,
    pub profile: String,
    pub kind: ImportKind,
    pub path: PathBuf,       // Bookmarks (Chromium), places.sqlite (Firefox) ou pasta Favorites (IE)
    pub profile_dir: PathBuf,
    pub favorite_count: usize,
}
#[derive(Clone, Copy, Default)]
pub struct ImportOptions { pub favorites: bool, pub history: bool, pub search_engine: bool }
#[derive(Clone, Copy, Default, Debug)]
pub struct ImportResult { pub favorites: usize, pub history: usize, pub search_engine: bool }

fn env_path(name:&str)->PathBuf{PathBuf::from(std::env::var(name).unwrap_or_default())}
fn profile_dirs(base:&PathBuf)->Vec<PathBuf>{
    // Nao confiar so em "Default"/"Profile N": perfil do Chrome pode ter
    // outro nome de pasta. Vale qualquer pasta imediata com Bookmarks,
    // mais as listadas no "Local State" (profile.info_cache).
    let mut v:Vec<PathBuf>=Vec::new();
    let mut push=|d:PathBuf,v:&mut Vec<PathBuf>|{if d.is_dir()&&!v.contains(&d){v.push(d);}};
    push(base.join("Default"),&mut v);
    if let Ok(text)=fs::read_to_string(base.join("Local State")){
        if let Ok(j)=serde_json::from_str::<serde_json::Value>(&text){
            if let Some(cache)=j.pointer("/profile/info_cache").and_then(|x|x.as_object()){
                let mut names:Vec<_>=cache.keys().cloned().collect();names.sort();
                for n in names{push(base.join(n),&mut v);}
            }
        }
    }
    if let Ok(rd)=fs::read_dir(base){
        let mut ps:Vec<_>=rd.flatten().map(|e|e.path()).filter(|p|p.is_dir()&&p.join("Bookmarks").is_file()).collect();
        ps.sort();for d in ps{push(d,&mut v);}
    }
    v
}
fn chromium_source(id:&str,name:&str,base:PathBuf)->Option<ImportSource>{
    let mut best:Option<ImportSource>=None;
    for dir in profile_dirs(&base){
        let path=dir.join("Bookmarks"); if !path.is_file(){continue;}
        let count=fs::read_to_string(&path).map(|t|parse_chrome_bookmarks(&t).len()).unwrap_or(0);
        let profile=dir.file_name().map(|n|n.to_string_lossy().to_string()).unwrap_or_default();
        let src=ImportSource{id:id.into(),name:name.into(),profile,kind:ImportKind::Chromium,path,profile_dir:dir,favorite_count:count};
        if best.as_ref().map(|b|count>b.favorite_count).unwrap_or(true){best=Some(src);}
    }
    best
}
fn firefox_sources(roaming:&PathBuf)->Vec<ImportSource>{
    let base=roaming.join("Mozilla").join("Firefox").join("Profiles"); let mut out=Vec::new();
    if let Ok(rd)=fs::read_dir(&base){let mut dirs:Vec<_>=rd.flatten().map(|e|e.path()).filter(|p|p.is_dir()).collect();dirs.sort();
        for dir in dirs{let path=dir.join("places.sqlite");if path.is_file(){
            let count=parse_firefox_bookmarks(&path).map(|v|v.len()).unwrap_or(0);
            out.push(ImportSource{id:"firefox".into(),name:"Firefox".into(),profile:dir.file_name().map(|n|n.to_string_lossy().to_string()).unwrap_or_default(),kind:ImportKind::Firefox,path,profile_dir:dir,favorite_count:count});
        }}
    }
    out.sort_by_key(|s|std::cmp::Reverse(s.favorite_count)); out.truncate(1); out
}
fn ie_favorites(dir:&PathBuf)->Vec<Favorite>{
    fn walk(base:&PathBuf,dir:&PathBuf,out:&mut Vec<Favorite>){
        if let Ok(rd)=fs::read_dir(dir){let mut es:Vec<_>=rd.flatten().map(|e|e.path()).collect();es.sort();
            for p in es{if p.is_dir(){walk(base,&p,out);}else if p.extension().map(|e|e.eq_ignore_ascii_case("url")).unwrap_or(false){
                if let Ok(t)=fs::read_to_string(&p){for line in t.lines(){if let Some(url)=line.strip_prefix("URL="){let url=url.trim();if url.starts_with("http://")||url.starts_with("https://"){
                    let folder=p.parent().and_then(|x|x.strip_prefix(base).ok()).map(|x|x.to_string_lossy().replace('\\'," / ")).unwrap_or_default();
                    out.push(Favorite{title:p.file_stem().map(|n|n.to_string_lossy().to_string()).unwrap_or_else(||url.into()),url:url.into(),folder});
                }}}}
            }}}
    }
    let mut out=Vec::new();walk(dir,dir,&mut out);out
}
pub fn detect_import_sources_in(local:&PathBuf,roaming:&PathBuf,user:&PathBuf)->Vec<ImportSource>{
    let mut out=Vec::new();
    for (id,name,rels) in [
        ("chrome","Google Chrome",vec![vec!["Google","Chrome","User Data"],vec!["Google","Chrome Beta","User Data"],vec!["Google","Chrome SxS","User Data"],vec!["Chromium","User Data"]]),
        ("edge","Microsoft Edge",vec![vec!["Microsoft","Edge","User Data"],vec!["Microsoft","Edge Beta","User Data"]]),
        ("brave","Brave",vec![vec!["BraveSoftware","Brave-Browser","User Data"],vec!["BraveSoftware","Brave-Browser-Beta","User Data"]]),
    ]{let mut best:Option<ImportSource>=None;
      for rel in rels{let mut base=local.clone();for r in rel{base.push(r);}
        if let Some(s)=chromium_source(id,name,base){if best.as_ref().map(|b|s.favorite_count>b.favorite_count).unwrap_or(true){best=Some(s);}}}
      if let Some(s)=best{out.push(s);}}
    out.extend(firefox_sources(roaming));
    let fav=user.join("Favorites");
    if fav.is_dir(){let count=ie_favorites(&fav).len();if count>0{out.push(ImportSource{id:"ie".into(),name:"Internet Explorer (favoritos antigos)".into(),profile:String::new(),kind:ImportKind::InternetExplorer,path:fav.clone(),profile_dir:fav,favorite_count:count});}}
    out
}
pub fn detect_import_sources()->Vec<ImportSource>{detect_import_sources_in(&env_path("LOCALAPPDATA"),&env_path("APPDATA"),&env_path("USERPROFILE"))}
pub fn chrome_bookmarks_path()->Option<PathBuf>{detect_import_sources().into_iter().find(|s|s.id=="chrome").map(|s|s.path)}

fn collect_chrome(node:&serde_json::Value,folder:&str,out:&mut Vec<Favorite>){
    let typ=node.get("type").and_then(|v|v.as_str()).unwrap_or("");
    let name=node.get("name").and_then(|v|v.as_str()).unwrap_or("").trim();
    if typ=="url"{if let Some(url)=node.get("url").and_then(|v|v.as_str()){if url.starts_with("http://")||url.starts_with("https://"){
        out.push(Favorite{title:if name.is_empty(){url.into()}else{name.into()},url:url.into(),folder:folder.into()});}}return;}
    let next=if folder.is_empty(){name.to_string()}else if name.is_empty(){folder.to_string()}else{format!("{folder} / {name}")};
    if let Some(children)=node.get("children").and_then(|v|v.as_array()){for c in children{collect_chrome(c,&next,out);}}
}
pub fn parse_chrome_bookmarks(text:&str)->Vec<Favorite>{
    let Ok(v)=serde_json::from_str::<serde_json::Value>(text)else{return Vec::new()};
    let mut out=Vec::new();
    // Barra primeiro, na ordem exata. Se a barra estiver vazia mas houver
    // "Outros favoritos", eles entram em pastas para nao sumirem.
    if let Some(children)=v.pointer("/roots/bookmark_bar/children").and_then(|x|x.as_array()){for c in children{collect_chrome(c,"",&mut out);}}
    if out.is_empty(){for root in ["other","synced"]{if let Some(children)=v.pointer(&format!("/roots/{root}/children")).and_then(|x|x.as_array()){for c in children{collect_chrome(c,"Outros favoritos",&mut out);}}}}
    dedupe_favorites(out)
}
fn dedupe_favorites(v:Vec<Favorite>)->Vec<Favorite>{let mut out:Vec<Favorite>=Vec::new();for f in v{if !out.iter().any(|x|x.url==f.url&&x.folder==f.folder){out.push(f);}}out}

fn copied_sqlite(path:&PathBuf)->Result<PathBuf,String>{
    let dir=data_dir().join("import-tmp");fs::create_dir_all(&dir).map_err(|e|e.to_string())?;
    let dst=dir.join(format!("import-{}.sqlite",now()));
    fs::copy(path,&dst).map_err(|e|e.to_string())?;
    for suf in ["-wal","-shm"]{let src=PathBuf::from(format!("{}{}",path.display(),suf));if src.is_file(){let _=fs::copy(src,PathBuf::from(format!("{}{}",dst.display(),suf)));}}
    Ok(dst)
}
fn with_sqlite_copy<T>(path:&PathBuf,f:impl FnOnce(&rusqlite::Connection)->Result<T,String>)->Result<T,String>{
    let copy=copied_sqlite(path)?;
    let r=(||{let conn=rusqlite::Connection::open_with_flags(&copy,rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|e|e.to_string())?;f(&conn)})();
    let _=fs::remove_file(&copy);for suf in ["-wal","-shm"]{let _=fs::remove_file(PathBuf::from(format!("{}{}",copy.display(),suf)));}
    r
}
pub fn parse_firefox_bookmarks(path:&PathBuf)->Result<Vec<Favorite>,String>{
    with_sqlite_copy(path,|conn|{
        let mut stmt=conn.prepare("WITH RECURSIVE tree(id,title,folder,ord) AS (SELECT b.id,b.title,'',b.position FROM moz_bookmarks b WHERE b.parent=(SELECT id FROM moz_bookmarks WHERE guid='toolbar_____') UNION ALL SELECT b.id,b.title,CASE WHEN t.folder='' THEN COALESCE((SELECT title FROM moz_bookmarks WHERE id=b.parent),'') ELSE t.folder||' / '||COALESCE((SELECT title FROM moz_bookmarks WHERE id=b.parent),'') END,b.position FROM moz_bookmarks b JOIN tree t ON b.parent=t.id) SELECT b.title,p.url,t.folder FROM tree t JOIN moz_bookmarks b ON b.id=t.id JOIN moz_places p ON p.id=b.fk WHERE b.type=1 AND (p.url LIKE 'http://%' OR p.url LIKE 'https://%') ORDER BY t.ord,b.position").map_err(|e|e.to_string())?;
        let rows=stmt.query_map([],|r|Ok(Favorite{title:r.get::<_,Option<String>>(0)?.unwrap_or_default(),url:r.get(1)?,folder:r.get::<_,Option<String>>(2)?.unwrap_or_default()})).map_err(|e|e.to_string())?;
        let mut out=Vec::new();for r in rows{let mut f=r.map_err(|e|e.to_string())?;if f.title.trim().is_empty(){f.title=f.url.clone();}out.push(f);}
        Ok(dedupe_favorites(out))
    })
}
fn source_favorites(src:&ImportSource)->Result<Vec<Favorite>,String>{
    match src.kind{
        ImportKind::Chromium=>Ok(parse_chrome_bookmarks(&fs::read_to_string(&src.path).map_err(|e|e.to_string())?)),
        ImportKind::Firefox=>parse_firefox_bookmarks(&src.path),
        ImportKind::InternetExplorer=>Ok(ie_favorites(&src.path)),
    }
}
fn source_history(src:&ImportSource)->Vec<HistoryEntry>{
    match src.kind{
        ImportKind::Chromium=>{
            let path=src.profile_dir.join("History");if !path.is_file(){return Vec::new();}
            with_sqlite_copy(&path,|conn|{let mut st=conn.prepare("SELECT url,title,last_visit_time FROM urls WHERE url LIKE 'http%' ORDER BY last_visit_time DESC LIMIT 2000").map_err(|e|e.to_string())?;
                let rows=st.query_map([],|r|{let chrome_ts:i64=r.get(2)?;let ts=if chrome_ts>11644473600000000{((chrome_ts-11644473600000000)/1000000)as u64}else{0};Ok(HistoryEntry{url:r.get(0)?,title:r.get::<_,Option<String>>(1)?.unwrap_or_default(),ts})}).map_err(|e|e.to_string())?;
                let mut o=Vec::new();for r in rows{o.push(r.map_err(|e|e.to_string())?);}Ok(o)}).unwrap_or_default()
        }
        ImportKind::Firefox=>with_sqlite_copy(&src.path,|conn|{let mut st=conn.prepare("SELECT url,title,last_visit_date FROM moz_places WHERE url LIKE 'http%' AND last_visit_date IS NOT NULL ORDER BY last_visit_date DESC LIMIT 2000").map_err(|e|e.to_string())?;
            let rows=st.query_map([],|r|{let us:i64=r.get::<_,Option<i64>>(2)?.unwrap_or(0);Ok(HistoryEntry{url:r.get(0)?,title:r.get::<_,Option<String>>(1)?.unwrap_or_default(),ts:(us/1000000).max(0)as u64})}).map_err(|e|e.to_string())?;
            let mut o=Vec::new();for r in rows{o.push(r.map_err(|e|e.to_string())?);}Ok(o)}).unwrap_or_default(),
        ImportKind::InternetExplorer=>Vec::new(),
    }
}
fn search_template(name:&str)->Option<String>{
    let n=name.to_lowercase();
    if n.contains("google"){Some("https://www.google.com/search?q={q}".into())}
    else if n.contains("bing"){Some("https://www.bing.com/search?q={q}".into())}
    else if n.contains("duckduckgo"){Some("https://duckduckgo.com/?q={q}".into())}
    else if n.contains("brave"){Some("https://search.brave.com/search?q={q}".into())}
    else if n.contains("yahoo"){Some("https://search.yahoo.com/search?p={q}".into())}
    else{None}
}
fn source_search_engine(src:&ImportSource)->Option<String>{
    match src.kind{
        ImportKind::Chromium=>{
            let text=fs::read_to_string(src.profile_dir.join("Preferences")).ok()?;
            let v:serde_json::Value=serde_json::from_str(&text).ok()?;
            let d=v.pointer("/default_search_provider_data/template_url_data")?;
            if let Some(url)=d.get("url").and_then(|x|x.as_str()){if url.contains("{searchTerms}"){return Some(url.replace("{searchTerms}","{q}"));}}
            search_template(d.get("short_name").and_then(|x|x.as_str()).unwrap_or(""))
        }
        ImportKind::Firefox=>{
            let text=fs::read_to_string(src.profile_dir.join("prefs.js")).ok()?;
            for line in text.lines(){if line.contains("browser.search.defaultenginename"){return search_template(line);}}
            None
        }
        ImportKind::InternetExplorer=>None,
    }
}
pub fn merge_history(imported:Vec<HistoryEntry>)->usize{
    let mut merged=load_history();let before=merged.len();
    for e in imported{if !merged.iter().any(|x|x.url==e.url){merged.push(e);}}
    merged.sort_by_key(|e|std::cmp::Reverse(e.ts));merged.truncate(2000);
    let added=merged.len().saturating_sub(before);write_json("history.json",&merged);added
}
pub fn import_from_source(src:&ImportSource,opt:ImportOptions)->Result<ImportResult,String>{
    let mut result=ImportResult::default();
    if opt.favorites{let favs=source_favorites(src)?;if favs.is_empty(){return Err(format!("{} nao tem favoritos na barra para importar",src.name));}result.favorites=merge_favorites(favs);}
    if opt.history{result.history=merge_history(source_history(src));}
    if opt.search_engine{if let Some(t)=source_search_engine(src){let mut s=load_settings();s.search_engine=t;save_settings(&s);result.search_engine=true;}}
    let mut s=load_settings();s.browser_import_done=true;s.browser_import_prompt_version=2;s.browser_import_source=src.name.clone();s.chrome_auto_imported=true;s.chrome_import_prompted=true;save_settings(&s);
    Ok(result)
}
pub fn import_chrome_favorites()->Result<usize,String>{
    let src=detect_import_sources().into_iter().find(|s|s.id=="chrome").ok_or("Chrome nao encontrado neste PC")?;
    Ok(import_from_source(&src,ImportOptions{favorites:true,history:false,search_engine:false})?.favorites)
}
pub fn parse_bookmarks_html(text:&str)->Vec<Favorite>{
    let mut out=Vec::new();let low=text.to_lowercase();let mut pos=0;
    while let Some(i)=low[pos..].find("href=\""){let start=pos+i+6;let Some(end)=text[start..].find('"')else{break};let url=&text[start..start+end];let after=&text[start+end..];let title=after.split('>').nth(1).and_then(|x|x.split('<').next()).unwrap_or(url).trim();
        if url.starts_with("http"){out.push(Favorite{title:if title.is_empty(){url.into()}else{title.into()},url:url.into(),folder:String::new()});}pos=start+end+1;}
    dedupe_favorites(out)
}
pub fn merge_favorites(imported:Vec<Favorite>)->usize{
    let existing=load_favorites();let mut merged=dedupe_favorites(imported);
    for f in existing{if !merged.iter().any(|x|x.url==f.url&&x.folder==f.folder){merged.push(f);}}
    let n=merged.len();save_favorites(&merged);n
}
#[cfg(test)]
mod import_tests{
    use super::*;
    #[test]fn chromium_bar_order_folder_and_best_profile(){
        let root=std::env::temp_dir().join(format!("lua-import-test-{}",now()));
        let local=root.join("local");let chrome=local.join("Google/Chrome/User Data");
        fs::create_dir_all(chrome.join("Default")).unwrap();fs::create_dir_all(chrome.join("Profile 1")).unwrap();
        fs::write(chrome.join("Default/Bookmarks"),r#"{"roots":{"bookmark_bar":{"children":[]}}}"#).unwrap();
        fs::write(chrome.join("Profile 1/Bookmarks"),r#"{"roots":{"bookmark_bar":{"children":[{"name":"A","type":"url","url":"https://a.example"},{"name":"Pasta","type":"folder","children":[{"name":"B","type":"url","url":"https://b.example"}]}]}}}"#).unwrap();
        let edge=local.join("Microsoft/Edge/User Data/Default");fs::create_dir_all(&edge).unwrap();
        fs::write(edge.join("Bookmarks"),r#"{"roots":{"bookmark_bar":{"children":[{"name":"E","type":"url","url":"https://e.example"}]}}}"#).unwrap();
        let src=detect_import_sources_in(&local,&root.join("roaming"),&root.join("user"));
        assert_eq!(src.len(),2);assert_eq!(src[0].profile,"Profile 1");assert_eq!(src[0].favorite_count,2);
        let f=parse_chrome_bookmarks(&fs::read_to_string(&src[0].path).unwrap());assert_eq!(f[0].title,"A");assert_eq!(f[1].folder,"Pasta");
        let _=fs::remove_dir_all(root);
    }
    #[test]fn firefox_toolbar_and_ie_fixture(){
        let root=std::env::temp_dir().join(format!("lua-ff-test-{}",now()));
        let prof=root.join("roaming/Mozilla/Firefox/Profiles/abc.default");fs::create_dir_all(&prof).unwrap();
        {let c=rusqlite::Connection::open(prof.join("places.sqlite")).unwrap();
         c.execute_batch("CREATE TABLE moz_places(id INTEGER PRIMARY KEY,url TEXT,title TEXT,last_visit_date INTEGER);CREATE TABLE moz_bookmarks(id INTEGER PRIMARY KEY,type INTEGER,fk INTEGER,parent INTEGER,position INTEGER,title TEXT,guid TEXT);INSERT INTO moz_places VALUES(1,'https://f.example','F',1000000);INSERT INTO moz_bookmarks VALUES(1,2,NULL,0,0,'','root________'),(2,2,NULL,1,0,'','toolbar_____'),(3,1,1,2,0,'F','x');").unwrap();}
        let fav=root.join("user/Favorites/Pasta");fs::create_dir_all(&fav).unwrap();fs::write(fav.join("Site.url"),"[InternetShortcut]\nURL=https://i.example\n").unwrap();
        let src=detect_import_sources_in(&root.join("local"),&root.join("roaming"),&root.join("user"));
        assert_eq!(src.len(),2);assert_eq!(src[0].name,"Firefox");assert_eq!(src[0].favorite_count,1);assert_eq!(src[1].favorite_count,1);
        assert_eq!(ie_favorites(&root.join("user/Favorites"))[0].folder,"Pasta");
        let _=fs::remove_dir_all(root);
    }
    #[test]fn chrome_custom_profile_name_and_local_state(){
        let root=std::env::temp_dir().join(format!("lua-chrome-custom-{}",now()));
        let chrome=root.join("local/Google/Chrome/User Data");
        fs::create_dir_all(chrome.join("Pessoa do Diego")).unwrap();
        fs::write(chrome.join("Pessoa do Diego/Bookmarks"),r#"{"roots":{"bookmark_bar":{"children":[{"name":"A","type":"url","url":"https://a.example"},{"name":"B","type":"url","url":"https://b.example"}]}}}"#).unwrap();
        fs::write(chrome.join("Local State"),r#"{"profile":{"info_cache":{"Pessoa do Diego":{}}}}"#).unwrap();
        let src=detect_import_sources_in(&root.join("local"),&root.join("roaming"),&root.join("user"));
        assert_eq!(src.len(),1);assert_eq!(src[0].id,"chrome");assert_eq!(src[0].favorite_count,2);
        let _=fs::remove_dir_all(root);
    }
    #[test]fn html_import(){let f=parse_bookmarks_html("<A HREF=\"https://x.example\">X</A>");assert_eq!(f[0].title,"X");}
}

// ---------------------------------------------------------------- permissoes por site
#[derive(Clone,Serialize,Deserialize,Default)]
pub struct SitePermission{pub origin:String,pub kind:String,pub allow:bool}
pub fn load_permissions()->Vec<SitePermission>{read_json("permissions.json")}
pub fn permission_for(origin:&str,kind:&str)->Option<bool>{load_permissions().into_iter().find(|p|p.origin==origin&&p.kind==kind).map(|p|p.allow)}
pub fn save_permission(origin:&str,kind:&str,allow:bool){let mut v=load_permissions();v.retain(|p|!(p.origin==origin&&p.kind==kind));v.push(SitePermission{origin:origin.into(),kind:kind.into(),allow});write_json("permissions.json",&v);}
pub fn clear_permissions(){let _=fs::remove_file(data_dir().join("permissions.json"));}
// ---------------------------------------------------------------- senhas locais (DPAPI no Windows)
#[derive(Clone,Serialize,Deserialize)]
pub struct SavedPassword{pub origin:String,pub username:String,pub secret_b64:String}
pub fn load_passwords()->Vec<SavedPassword>{read_json("passwords.json")}
pub fn save_password_entry(origin:&str,username:&str,secret_b64:&str){let mut v=load_passwords();v.retain(|p|!(p.origin==origin&&p.username==username));v.push(SavedPassword{origin:origin.into(),username:username.into(),secret_b64:secret_b64.into()});write_json("passwords.json",&v);}
pub fn remove_password(origin:&str,username:&str){let mut v=load_passwords();v.retain(|p|!(p.origin==origin&&p.username==username));write_json("passwords.json",&v);}

// ---------------------------------------------------------------- sessoes
// Abas abertas na ultima saida (restore_session).

#[derive(Clone, Serialize, Deserialize, Default)]
pub struct Session {
    pub tabs: Vec<SessionTab>,
    /// Aba que estava ativa ao fechar (volta nela ao reabrir/atualizar).
    #[serde(default)]
    pub active: usize,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct SessionTab {
    pub url: String,
    pub title: String,
}

pub fn save_session(tabs: &[SessionTab], active: usize) {
    write_json("session.json", &Session { tabs: tabs.to_vec(), active });
}

/// Marca de reinício por atualização: reabre as abas mesmo se a opção
/// "abrir com as abas da última vez" estiver desligada.
pub fn mark_update_restart() {
    let _ = fs::write(data_dir().join("update-restart.flag"), "1");
}

pub fn take_update_restart() -> bool {
    let p = data_dir().join("update-restart.flag");
    let existed = p.exists();
    if existed {
        let _ = fs::remove_file(&p);
    }
    existed
}

pub fn load_session() -> Session {
    read_json("session.json")
}

// ---------------------------------------------------------------- abertura
// Depois de instalar pelo instalador pequeno, a primeira abertura abre
// direto no Google, mesmo que a desinstalacao anterior tenha deixado
// sessao, favoritos e configuracoes na pasta de dados. Isso e uma
// abertura so: nada e apagado, a pagina inicial escolhida continua
// gravada e a sessao antiga continua no disco ate o fechamento normal
// gravar a sessao nova. A atualizacao automatica nao passa pelo
// instalador, nao cria este marcador e reabre restaurando as abas.

/// Argumento que so o instalador passa ao abrir o navegador no fim da
/// instalacao (reserva caso o marcador em arquivo nao possa ser gravado).
pub const POST_INSTALL_ARG: &str = "--pos-instalacao";

/// Primeira linha do marcador gravado pelo instalador em
/// %LOCALAPPDATA%\VelozBrowser\pos-instalacao.flag. O formato e estavel
/// entre versoes: instalador de uma versao e programa de outra se
/// entendem, e arquivo com outro conteudo nao e aceito.
pub const POST_INSTALL_MARKER_TOKEN: &str = "velozbrowser-pos-instalacao-v1";

pub fn has_post_install_arg<I: IntoIterator<Item = String>>(args: I) -> bool {
    args.into_iter().any(|a| a == POST_INSTALL_ARG)
}

pub fn is_valid_post_install_marker(content: &str) -> bool {
    content.lines().next().map(|l| l.trim()) == Some(POST_INSTALL_MARKER_TOKEN)
}

/// Consome o marcador pos-instalacao (uso unico). Marcador invalido
/// tambem e removido, para arquivo estranho nao ficar forcando a
/// abertura no Google nas proximas vezes.
pub fn take_post_install_marker() -> bool {
    let p = data_dir().join("pos-instalacao.flag");
    let Ok(content) = fs::read_to_string(&p) else {
        return false;
    };
    let valid = is_valid_post_install_marker(&content);
    let _ = fs::remove_file(&p);
    valid
}

/// Pagina inicial que vale na abertura comum: a escolha da pessoa, ou o
/// Google quando ela esta vazia (padrao de fabrica).
pub fn effective_home(configured: &str) -> String {
    let home = configured.trim();
    if home.is_empty() {
        GOOGLE_HOME.into()
    } else {
        home.into()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartupAction {
    /// Primeira abertura depois de instalar: uma aba no Google.
    PostInstallGoogle,
    /// Reabrir as abas salvas (abertura comum ou reinicio de atualizacao).
    RestoreSession,
    /// Abrir na pagina inicial configurada (padrao: Google).
    Home(String),
}

/// Decide a primeira tela sem tocar em nenhum dado salvo. O
/// pos-instalacao ganha da sessao antiga e ate de um reinicio de
/// atualizacao pendente; sem ele, a atualizacao automatica sempre
/// restaura as abas, mesmo com "restaurar abas ao abrir" desligado.
pub fn startup_action(
    post_install: bool,
    update_restart: bool,
    restore_session: bool,
    has_saved_tabs: bool,
    configured_home: &str,
) -> StartupAction {
    if post_install {
        StartupAction::PostInstallGoogle
    } else if (restore_session || update_restart) && has_saved_tabs {
        StartupAction::RestoreSession
    } else {
        StartupAction::Home(effective_home(configured_home))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pos_instalacao_abre_google_mesmo_com_sessao_antiga() {
        // reinstalou com abas antigas salvas (YouTube, Example) e ate
        // com pagina inicial trocada: abre no Google, uma vez so
        assert_eq!(
            startup_action(true, false, true, true, "https://example.com/"),
            StartupAction::PostInstallGoogle
        );
        assert_eq!(
            startup_action(true, true, true, true, GOOGLE_HOME),
            StartupAction::PostInstallGoogle
        );
        assert_eq!(GOOGLE_HOME, "https://www.google.com/");
    }

    #[test]
    fn atualizacao_automatica_preserva_as_abas() {
        // reinicio de atualizacao nao e pos-instalacao: restaura as
        // abas mesmo com a opcao de restaurar desligada
        assert_eq!(
            startup_action(false, true, false, true, GOOGLE_HOME),
            StartupAction::RestoreSession
        );
        assert_eq!(
            startup_action(false, false, true, true, GOOGLE_HOME),
            StartupAction::RestoreSession
        );
    }

    #[test]
    fn abertura_comum_respeita_pagina_inicial_escolhida() {
        assert_eq!(
            startup_action(false, false, false, true, "https://example.com/"),
            StartupAction::Home("https://example.com/".into())
        );
        assert_eq!(
            startup_action(false, false, true, false, ""),
            StartupAction::Home(GOOGLE_HOME.into())
        );
        assert_eq!(effective_home("  "), GOOGLE_HOME);
        assert_eq!(Settings::default().home, GOOGLE_HOME);
    }

    #[test]
    fn marcador_pos_instalacao_so_vale_no_formato_do_instalador() {
        assert!(is_valid_post_install_marker(
            "velozbrowser-pos-instalacao-v1\r\n1.4.5\r\n"
        ));
        assert!(!is_valid_post_install_marker("1"));
        assert!(!is_valid_post_install_marker(""));
        assert!(!is_valid_post_install_marker(
            "velozbrowser-pos-instalacao-v2"
        ));
        assert!(has_post_install_arg([
            "velozbrowser.exe".to_string(),
            "--pos-instalacao".to_string()
        ]));
        assert!(!has_post_install_arg(["velozbrowser.exe".to_string()]));
    }
}
