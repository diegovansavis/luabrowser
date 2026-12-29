//! Escudo do VelozBrowser: bloqueio de anuncios/rastreadores com listas abertas
//! atualizadas pela internet (EasyList, EasyPrivacy e lista de YouTube).
//! Rede: regras ||host^ e curingas; cosmetico: regras dominio##seletor viram CSS.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use windows::core::{w, Interface, PCWSTR};
use windows::Win32::Foundation::HGLOBAL;
use windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;

use crate::store;
use crate::update;
use webview2_com::Microsoft::Web::WebView2::Win32::*;

const LIST_URLS: &[(&str, &str)] = &[
    // EasyList - lista aberta mantida pela comunidade, licenca livre para bloqueadores
    ("easylist.txt", "https://easylist.to/easylist/easylist.txt"),
    // EasyPrivacy - mesma familia, foco em rastreadores
    ("easyprivacy.txt", "https://easylist.to/easylist/easyprivacy.txt"),
    // uAssets (uBlock Origin) - regras de anuncios, cobre YouTube
    ("ubo.txt", "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/filters-2025.txt"),
];

#[derive(Default)]
struct Lists {
    /// hosts exatos/sufixos: ".doubleclick.net" casa sub.dominio tambem
    hosts: HashSet<String>,
    /// excecoes @@||host^
    except: HashSet<String>,
    /// trechos literais de regras com curinga (ja sem || e ^)
    wild: Vec<String>,
    /// regras ||host/caminho: padrao completo casado na URL (nunca so o host)
    paths: Vec<String>,
    /// excecoes @@||host/caminho
    except_paths: Vec<String>,
    /// seletor css por host da pagina (cosmetico)
    cosmetic: HashMap<String, Vec<String>>,
    /// sites onde o escudo esta desligado manualmente
    off_sites: HashSet<String>,
    /// contador de bloqueios por id de aba
    counts: HashMap<usize, u64>,
}

fn lock() -> &'static Mutex<Lists> {
    static L: OnceLock<Mutex<Lists>> = OnceLock::new();
    L.get_or_init(|| Mutex::new(Lists::default()))
}

fn lists_dir() -> PathBuf {
    let d = store::data_dir().join("adblock");
    let _ = std::fs::create_dir_all(&d);
    d
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Host minusculo de uma URL http(s). Vazio se nao der para ler.
pub fn host_of(url: &str) -> String {
    let t = url.trim();
    let rest = t
        .strip_prefix("https://")
        .or_else(|| t.strip_prefix("http://"))
        .unwrap_or(t);
    let auth = rest.split('/').next().unwrap_or("");
    let host = auth.rsplit('@').next().unwrap_or(auth);
    let host = host.split(':').next().unwrap_or(host);
    host.trim_end_matches('.').to_lowercase()
}

fn norm_host(h: &str) -> String {
    let h = h.trim().trim_start_matches('.').to_lowercase();
    if h.starts_with("www.") { h[4..].to_string() } else { h }
}

/// Verdadeiro se o host da pagina tem o escudo desligado pelo usuario.
pub fn site_off(page_url: &str) -> bool {
    let h = norm_host(&host_of(page_url));
    lock().lock().unwrap().off_sites.contains(&h)
}

/// Liga/desliga o escudo num site (lembra a escolha).
pub fn toggle_site(page_url: &str) -> bool {
    let h = norm_host(&host_of(page_url));
    let mut l = lock().lock().unwrap();
    if !l.off_sites.remove(&h) {
        l.off_sites.insert(h.clone());
    }
    let off = l.off_sites.contains(&h);
    drop(l);
    // persiste junto com os ajustes
    let mut s = store::load_settings();
    s.adblock_off.retain(|x| x != &h);
    if off { s.adblock_off.push(h); }
    store::save_settings(&s);
    off
}

/// Carrega a lista de sites desligados salva nas configuracoes.
pub fn load_off_sites() {
    let s = store::load_settings();
    let mut l = lock().lock().unwrap();
    for h in s.adblock_off {
        l.off_sites.insert(norm_host(&h));
    }
}

/// Regras proprias do VelozBrowser para endpoints de anuncio do YouTube
/// que as listas abertas nao cobrem com regras de caminho simples.
const YT_EXTRA: &str = "\
||youtube.com/pagead/
||youtube.com/pagead/viewthroughconversion
||youtube.com/api/stats/ads
||youtube.com/api/stats/atr
||youtube.com/api/stats/qoe
||youtube.com/api/stats/watchtime
||youtube.com/api/stats/playback
||youtube.com/api/stats/perf
||youtube.com/api/stats/ad
||youtube.com/api/stats/pp
||youtube.com/api/stats/itr
||youtube.com/api/stats/bulle
||youtube.com/ptracking
||youtube.com/error_204
||youtube.com/get_endscreen
||youtube.com/get_midroll_
||youtube.com/annotations_invideo
||youtube.com/api/att/get
";

/// Seletores cosmeticos proprios para anuncios do YouTube que as listas
/// cobrem com scriptlets (##+js) que nosso motor simples nao executa.
/// Somem do DOM: feed, lateral, Shorts e slots de anuncio.
const YT_CSS: &str = "\
youtube.com##ytd-ad-slot-renderer
youtube.com##ytd-compact-promoted-video-renderer
youtube.com##ytd-banner-promo-renderer
youtube.com##ytd-promoted-sparkles-web-renderer
youtube.com##ytd-promoted-video-renderer
youtube.com##ytd-in-feed-ad-layout-renderer
youtube.com##ytd-display-ad-renderer
youtube.com##ytm-promoted-video-renderer
youtube.com##ytm-promoted-sparkles-item-renderer
youtube.com##ytm-companion-slot-renderer
youtube.com##ytm-promo-video-renderer
";

fn ensure_builtin_lists() {
    let dir = lists_dir();
    // listas proprias sao regeradas a cada inicio para receber regras novas
    let p = dir.join("veloz_extra.txt");
    let _ = std::fs::write(&p, YT_EXTRA);
    let c = dir.join("veloz_cosmetic.txt");
    let _ = std::fs::write(&c, YT_CSS);
}

/// Chamado uma vez no inicio: carrega listas do disco e agenda atualizacao.
pub fn init() {
    load_off_sites();
    ensure_builtin_lists();
    load_lists_from_disk();
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(15));
        update_lists();
    });
}

fn load_lists_from_disk() {
    let dir = lists_dir();
    let mut hosts = HashSet::new();
    let mut except = HashSet::new();
    let mut wild = Vec::new();
    let mut paths: Vec<String> = Vec::new();
    let mut except_paths: Vec<String> = Vec::new();
    let mut cosmetic: HashMap<String, Vec<String>> = HashMap::new();
    for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) != Some("txt") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&p) else { continue };
        for line in text.lines() {
            parse_rule(line, &mut hosts, &mut except, &mut wild, &mut paths, &mut except_paths, &mut cosmetic);
        }
    }
    let mut l = lock().lock().unwrap();
    l.hosts = hosts;
    l.except = except;
    l.wild = wild;
    l.paths = paths;
    l.except_paths = except_paths;
    l.cosmetic = cosmetic;
}

/// Baixa as listas se faltam ou tem mais de 7 dias. Roda em thread.
pub fn update_lists() {
    let dir = lists_dir();
    let stamp = dir.join(".stamp");
    let fresh = std::fs::metadata(&stamp)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| now_secs().saturating_sub(d.as_secs()) < 7 * 86400)
        .unwrap_or(false);
    if fresh {
        return;
    }
    let mut ok_any = false;
    for (name, url) in LIST_URLS {
        let dest = dir.join(name);
        match update::http_get(url, 8 << 20) {
            Ok(bytes) => {
                if std::fs::write(&dest, &bytes).is_ok() {
                    ok_any = true;
                }
            }
            Err(e) => crate::log_error(&format!("adblock {name}: {e}")),
        }
    }
    if ok_any {
        let _ = std::fs::write(&stamp, now_secs().to_string());
        load_lists_from_disk();
    }
}

/// Interpreta uma linha de lista estilo Adblock Plus.
fn parse_rule(line: &str, hosts: &mut HashSet<String>, except: &mut HashSet<String>, wild: &mut Vec<String>, paths: &mut Vec<String>, except_paths: &mut Vec<String>, cosmetic: &mut HashMap<String, Vec<String>>) {
    let line = line.trim();
    if line.is_empty() || line.starts_with('!') || line.starts_with('[') {
        return;
    }
    // regra cosmetica: dominio##seletor ou dominio#@#seletor(excecao)
    if let Some(idx) = line.find("##") {
        let (dom, sel) = line.split_at(idx);
        let sel = &sel[2..];
        // scriptlets (##+js, ##+js-set) e filtros procedurais (#?#) nao sao
        // CSS: nosso motor nao executa, entao ignora para nao sujar a pagina
        if sel.starts_with("+js") || sel.contains("#?#") || sel.starts_with("?#") {
            return;
        }
        if !sel.is_empty() && !dom.is_empty() {
            for d in dom.split(',') {
                cosmetic.entry(norm_host(d)).or_default().push(sel.to_string());
            }
        }
        return;
    }
    if line.contains("#@#") || line.contains("#$#") {
        return; // excecao cosmetica: ignora por seguranca
    }
    // so regras de rede ||padrao (com ou sem opcoes $...)
    let (is_except, body) = if let Some(stripped) = line.strip_prefix("@@") {
        (true, stripped)
    } else {
        (false, line)
    };
    let Some(rest) = body.strip_prefix("||") else {
        // regras genericas de caminho (ex.: /ads/*, banner.js) viram curinga
        if !is_except && !line.contains(' ') && (line.starts_with('/') || line.contains('*')) {
            let segs: Vec<String> = line.split(['*', '?', '^']).filter(|s| s.len() >= 4).map(|s| s.to_lowercase()).collect();
            if segs.len() >= 1 {
                wild.push(segs.join(" "));
            }
        }
        return;
    };
    // corta opcoes e normaliza o padrao; "|||" (ancora de protocolo) equivale a "||"
    let pat = rest.split('$').next().unwrap_or(rest).trim().trim_end_matches('^');
    let pat = pat.strip_prefix('|').unwrap_or(pat);
    if pat.is_empty() {
        return;
    }
    // regra com caminho: guarda o padrao completo para casar na URL inteira.
    // NUNCA reduzir para o host puro — ||youtube.com/pagead/ nao pode
    // bloquear youtube.com todo.
    if pat.contains('/') {
        let p = pat
            .strip_prefix("http://").or_else(|| pat.strip_prefix("https://")).unwrap_or(pat)
            .to_lowercase();
        let p = p.trim_start_matches('.').to_string();
        if p.len() >= 8 {
            if is_except { except_paths.push(p); } else { paths.push(p); }
        }
        return;
    }
    if pat.contains('*') || pat.contains('?') {
        // curinga so no host: guarda os trechos literais
        let segs: Vec<String> = pat.split(['*', '?']).filter(|s| s.len() >= 3).map(|s| s.to_lowercase()).collect();
        if !segs.is_empty() {
            wild.push(segs.join(" "));
        }
        return;
    }
    let h = norm_host(pat);
    if !h.is_empty() {
        let key = if h.starts_with('.') { h } else { format!(".{h}") };
        if is_except { except.insert(key); } else { hosts.insert(key); }
    }
}

fn host_match(host: &str, set: &HashSet<String>) -> bool {
    // set guarda ".dominio.com": casa o dominio e qualquer subdominio
    for s in set {
        if host == &s[1..] || host.ends_with(s.as_str()) {
            return true;
        }
    }
    false
}

/// Todos os pedacos literais do padrao aparecem na url, em ordem.
/// `*` e `?` separam pedacos; `^` ja foi removido no parse.
fn ordered_contains(hay: &str, needle: &str) -> bool {
    let mut pos = 0usize;
    for seg in needle.split(['*', '?']).filter(|s| !s.is_empty()) {
        match hay.get(pos..).and_then(|h| h.find(seg)) {
            Some(i) => pos += i + seg.len(),
            None => return false,
        }
    }
    true
}

/// Verdadeiro se a URL do recurso deve ser bloqueada.
pub fn should_block(url: &str, page_url: &str) -> bool {
    if url.starts_with("data:") || url.starts_with("blob:") || url.starts_with("about:") {
        return false;
    }
    let l = lock().lock().unwrap();
    if l.hosts.is_empty() && l.wild.is_empty() && l.paths.is_empty() {
        return false;
    }
    // site com escudo desligado: nada bloqueia (usa o lock ja tomado, sem site_off)
    let page_host = norm_host(&host_of(page_url));
    if l.off_sites.contains(&page_host) {
        return false;
    }
    let low = url.to_lowercase();
    // excecoes de caminho valem para qualquer host do padrao
    for e in &l.except_paths {
        if ordered_contains(&low, e) {
            return false;
        }
    }
    let host = host_of(url);
    if host.is_empty() {
        return false;
    }
    if host_match(&host, &l.except) {
        return false;
    }
    if host_match(&host, &l.hosts) {
        return true;
    }
    // regras com caminho: casam no padrao completo da url
    for p in &l.paths {
        if ordered_contains(&low, p) {
            return true;
        }
    }
    for w in &l.wild {
        // w guarda trechos separados por espaco: todos precisam aparecer na url
        if w.split(' ').all(|seg| low.contains(seg)) {
            return true;
        }
    }
    false
}

/// Resposta vazia (204) usada para bloquear sem quebrar a pagina.
pub fn empty_response(env: &ICoreWebView2Environment) -> Option<ICoreWebView2WebResourceResponse> {
    // stream vazio = corpo da resposta bloqueada
    let st = unsafe { CreateStreamOnHGlobal(HGLOBAL::default(), true).ok() };
    unsafe {
        env.CreateWebResourceResponse(st.as_ref(), 204, w!("No Content"), PCWSTR::null()).ok()
    }
}

/// Conta um bloqueio na aba (para o escudo mostrar o numero).
pub fn record_block(tab_id: usize) {
    lock().lock().unwrap().counts.entry(tab_id).or_default();
    *lock().lock().unwrap().counts.get_mut(&tab_id).unwrap() += 1;
}

/// Quantos bloqueios a aba ja teve nesta sessao.
pub fn blocked_count(tab_id: usize) -> u64 {
    lock().lock().unwrap().counts.get(&tab_id).copied().unwrap_or(0)
}

/// Zera o contador da aba (ao navegar para pagina nova? mantemos acumulado).
pub fn reset_count(tab_id: usize) {
    lock().lock().unwrap().counts.insert(tab_id, 0);
}

/// JS injetado em toda pagina: esconde seletores cosmeticos do dominio atual.
/// Roda antes do conteudo (AddScriptToExecuteOnDocumentCreated).
pub fn cosmetic_script() -> String {
    let l = lock().lock().unwrap();
    if l.cosmetic.is_empty() {
        return String::new();
    }
    // JSON simples host -> [seletores]
    let mut map = String::from("{");
    let mut first = true;
    for (dom, sels) in &l.cosmetic {
        if !first { map.push(','); }
        first = false;
        let slist: Vec<String> = sels.iter().map(|s| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))).collect();
        map.push_str(&format!("\"{}\":[{}]", dom.replace('"', ""), slist.join(",")));
    }
    map.push('}');
    format!(
        "(function(){{var R={map};function go(){{var h=location.hostname.toLowerCase();var sels=[];for(var d in R){{if(h===d||h.endsWith('.'+d)||d==='*'){{sels=sels.concat(R[d]);}}}}if(!sels.length)return;var st=document.createElement('style');st.textContent=sels.map(function(s){{return s+'{{display:none!important}}';}}).join('\\n');(document.head||document.documentElement).appendChild(st);}}if(document.readyState==='loading'){{document.addEventListener('DOMContentLoaded',go);}}else{{go();}}}})();",
        map = map
    )
}

/// CSS cosmetico para a pagina atual (se houver regras do dominio).
pub fn cosmetic_css(page_url: &str) -> String {
    let host = host_of(page_url);
    let l = lock().lock().unwrap();
    let mut sels: Vec<&String> = Vec::new();
    for (dom, list) in &l.cosmetic {
        if host == *dom || host.ends_with(&format!(".{dom}")) || dom == "*" {
            sels.extend(list.iter());
        }
    }
    if sels.is_empty() {
        return String::new();
    }
    let body: Vec<String> = sels.iter().map(|s| format!("{s}{{display:none!important}}")).collect();
    body.join("\n")
}

/// Script injetado em toda pagina quando o escudo esta ligado.
/// = CSS cosmetico das listas + remocao de anuncios do YouTube.
/// O JS do YouTube se auto-guarda por hostname; custo zero fora dele.
pub fn page_script() -> String {
    let mut s = cosmetic_script();
    s.push_str(YT_JS);
    s
}

/// Remove anuncios do YouTube na raiz: a decisao do pre/mid-roll chega na
/// resposta da API (youtubei/v1/player e afins), nao numa URL bloqueavel.
/// Este script limpa os campos de anuncio das respostas JSON (fetch e XHR)
/// e varre o DOM dos containers de anuncio do feed/lateral/Shorts.
/// Nao toca no player de video, login, comentarios nem no botao de pular.
const YT_JS: &str = r#"(function(){try{var H=location.hostname||'';
if(!/(^|\.)youtube\.com$/.test(H)&&!/(^|\.)youtu\.be$/.test(H))return;
var ADK=['adPlacements','playerAds','adSlots','adSafetyReason','adBreakHeartbeatParams','playerLegacyDesktopYpcOffer','frameworkUpdates','playerLegacyDesktopWatchAds','adThrottling','adPreviewRenderer','playerOverlayRenderer','adSlotRenderer','adBadgeRenderer'];
function clean(j,d){if(!j||typeof j!=='object'||d>10)return j;
if(Array.isArray(j)){for(var i=0;i<j.length;i++)clean(j[i],d+1);return j;}
for(var k in j){if(ADK.indexOf(k)>-1){delete j[k];continue;}clean(j[k],d+1);}
return j;}
function isApi(u){u=String(u||'');return u.indexOf('youtubei')>-1||/\/player(\?|$|\/)/.test(u)||u.indexOf('/browse?')>-1||u.indexOf('/next?')>-1||u.indexOf('/guide?')>-1||u.indexOf('/updated_metadata')>-1||u.indexOf('/att/get')>-1;}
var of=window.fetch;
if(of){window.fetch=function(){var a=arguments;var u=a[0]&&a[0].url?a[0].url:a[0];
if(isApi(u)){return of.apply(this,a).then(function(r){try{return r.clone().text().then(function(t){try{var j=JSON.parse(t);clean(j,0);var h=new Headers(r.headers);h.delete('content-length');h.delete('content-encoding');return new Response(JSON.stringify(j),{status:r.status,statusText:r.statusText,headers:h});}catch(e){return r;}});}catch(e){return r;}});}
return of.apply(this,a);};}
try{var OO=XMLHttpRequest.prototype.open,OS=XMLHttpRequest.prototype.send;
XMLHttpRequest.prototype.open=function(m,u){this.__vz_u=String(u);return OO.apply(this,arguments);};
XMLHttpRequest.prototype.send=function(){var x=this;
x.addEventListener('readystatechange',function(){try{if(x.readyState===4&&isApi(x.__vz_u)){var j=JSON.parse(x.responseText);clean(j,0);var s=JSON.stringify(j);Object.defineProperty(x,'response',{configurable:true,value:s});Object.defineProperty(x,'responseText',{configurable:true,value:s});}}catch(e){}});
return OS.apply(this,arguments);};}catch(e){}
var SEL='ytd-ad-slot-renderer,ytd-compact-promoted-video-renderer,ytd-banner-promo-renderer,ytd-promoted-sparkles-web-renderer,ytd-promoted-video-renderer,ytd-in-feed-ad-layout-renderer,ytd-display-ad-layout-renderer,ytd-display-ad-renderer,ytd-statement-banner-renderer,ytm-promoted-video-renderer,ytm-promoted-sparkles-item-renderer,ytm-companion-slot-renderer,ytm-promo-video-renderer';
var last=0;
function sweep(){var n=Date.now();if(n-last<250)return;last=n;
var els=document.querySelectorAll(SEL);for(var i=0;i<els.length;i++){var e=els[i];if(e&&e.parentNode)e.parentNode.removeChild(e);}}
if(document.readyState==='loading'){document.addEventListener('DOMContentLoaded',sweep);}else{sweep();}
try{new MutationObserver(function(){sweep();}).observe(document.documentElement,{childList:true,subtree:true});}catch(e){}
}catch(e){}})();"#;
