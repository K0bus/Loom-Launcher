//! Modding Studio : Minecraft, World of Warcraft, Bethesda (câblage des globals Slint).

use crate::minecraft::{self, instance, launcher::{LaunchEvents, MinecraftExitEvent, MinecraftLogEvent}, mods as mc_mods};
use crate::modding::{self, GameAdapter};
use crate::pages::with_app;
use crate::{battlenet::wow, db, images, toast, ctx, AppWindow};
use crate::{Beth, BethConflict, BethConflictMod, BethMod, BethPlugin, McCat, McInst, McLog, McMod, McPack, McPlanRow, McSave, McServer, Minecraft, Modding, Wow, WowAddon, WowCat, WowChar, WowInst};
use slint::{Color, ComponentHandle, ModelRc, SharedString, VecModel};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

fn ss(s: impl Into<String>) -> SharedString { SharedString::from(s.into()) }
fn model<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> { ModelRc::new(VecModel::from(v)) }
fn now_secs() -> i64 { chrono::Utc::now().timestamp() }
fn fmt_duration(secs: u64) -> String {
    if secs == 0 { return "0 min".into(); }
    let (h, m) = (secs / 3600, (secs % 3600) / 60);
    if h > 0 { format!("{h}h {m:02}m") } else { format!("{m} min") }
}
fn fmt_ago(ts: Option<i64>) -> String {
    let Some(mut t) = ts.filter(|t| *t > 0) else { return "Jamais jouée".into() };
    if t > 100_000_000_000 { t /= 1000; }
    let d = now_secs() - t;
    if d < 120 { "À l'instant".into() } else if d < 3600 { format!("Il y a {} min", d / 60) }
    else if d < 86400 { format!("Il y a {} h", d / 3600) } else { format!("Il y a {} j", d / 86400) }
}
fn compact(n: u64) -> String { if n >= 1_000_000 { format!("{:.1}M", n as f64 / 1e6) } else if n >= 1000 { format!("{}k", n / 1000) } else { n.to_string() } }
fn hue_for(s: &str) -> Color {
    let h = s.bytes().fold(7u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
    let pal = [0x14532d, 0x1e3a5f, 0x4c1d95, 0x78350f, 0x7f1d1d, 0x134e4a];
    let c = pal[h as usize % pal.len()];
    Color::from_rgb_u8((c >> 16) as u8, (c >> 8) as u8, c as u8)
}
fn load_img(url: &Option<String>) -> (slint::Image, bool) {
    match crate::load_image_pub(url) { Some(i) => (i, true), None => (slint::Image::default(), false) }
}
fn download(urls: Vec<String>) {
    for u in urls {
        if images::cached(&u).is_some() { continue; }
        ctx().rt.spawn(async move { if images::fetch(&ctx().client, &u).await.is_some() { crate::request_refresh(); } });
    }
}

// =============================================================== Minecraft

#[derive(Clone)]
struct McLogLine { time: String, level: String, source: String, msg: String }

#[derive(Default)]
struct McState {
    instances: Vec<crate::db::MinecraftInstanceRecord>,
    running: HashMap<String, Instant>,
    launching: Option<String>,
    logs: HashMap<String, VecDeque<McLogLine>>,
    selected: Option<String>,
    catalog: Vec<crate::modding::UnifiedModSearchResult>,
    versions: Vec<String>,
    installing: HashSet<String>,
    servers: Vec<(crate::mcdata::Server, Option<crate::mcdata::PingResult>)>,
    pinging: bool,
    saves: Vec<crate::mcdata::SaveInfo>,
    packs: Vec<crate::mcdata::Modpack>,
    packs_installing: HashSet<String>,
    packs_progress: HashMap<String, (String, usize, usize)>,
    // mise à jour du modpack de l'instance sélectionnée
    pack_state: i32,
    pack_latest: Option<(String, String)>,
    pack_plan: Option<crate::minecraft::UpdatePlan>,
    pack_prog: (String, usize, usize),
    /// Images larges par instance (galerie du modpack d'origine).
    gallery: HashMap<String, Vec<String>>,
    gallery_tried: HashSet<String>,
    /// Caches pour que l'affichage ne relise ni disque ni base : mods par instance, infos de modpack, métadonnées des mods.
    mods_cache: HashMap<String, Vec<db::ProfileModRecord>>,
    /// Packs de ressources / shaders par instance (noms de fichiers ou dossiers).
    resources: HashMap<String, Vec<String>>,
    shaders: HashMap<String, Vec<String>>,
    catalog_kind: i32,
    pack_info: HashMap<String, (String, String)>,
    mod_meta: HashMap<String, HashMap<String, crate::modmeta::ModMeta>>,
    meta_running: HashSet<String>,
    /// Mise à jour de modpack détectée (id d'instance -> (id, nom de version)).
    pack_updates: HashMap<String, (String, String)>,
    update_checked: HashSet<String>,
    /// Versions pour ne reconstruire les modèles d'UI que si les données ont changé.
    ver: u64,
    logs_ver: u64,
}
static MC: OnceLock<Mutex<McState>> = OnceLock::new();
fn mc() -> std::sync::MutexGuard<'static, McState> { MC.get().unwrap().lock().unwrap() }

#[derive(Clone)]
struct NativeEvents;
impl LaunchEvents for NativeEvents {
    fn emit_log(&self, e: MinecraftLogEvent) {
        {
            let mut s = mc();
            if s.launching.as_deref() == Some(e.instance_id.as_str()) { s.launching = None; }
            if !s.running.contains_key(&e.instance_id) { s.running.insert(e.instance_id.clone(), Instant::now()); s.ver += 1; }
            s.logs_ver += 1;
            let q = s.logs.entry(e.instance_id.clone()).or_default();
            q.push_back(McLogLine { time: e.timestamp, level: e.level, source: e.source, msg: e.message });
            while q.len() > 500 { q.pop_front(); }
        }
        mc_refresh_soon();
    }
    fn emit_exit(&self, e: MinecraftExitEvent) {
        let (elapsed, previous) = {
            let mut m = mc();
            m.ver += 1;
            let el = m.running.remove(&e.instance_id).map(|t| t.elapsed().as_secs()).unwrap_or(0);
            (el, m.instances.iter().find(|i| i.id == e.instance_id).and_then(|i| i.playtime_seconds).unwrap_or(0))
        };
        // la base SQLite n'a pas ces colonnes : le temps de jeu vit dans instance.json
        instance::set_instance_stats(&e.instance_id, previous + elapsed, now_secs() as u64);
        toast(format!("Minecraft fermé (code {})", e.exit_code.map(|c| c.to_string()).unwrap_or_else(|| "?".into())), 0);
        mc_reload();
    }
}

fn loader_variant(l: &str) -> i32 { match l { "fabric" => 2, "neoforge" => 1, "forge" => 3, "quilt" => 5, _ => 0 } }

thread_local! { static APPLIED: std::cell::RefCell<HashMap<&'static str, u64>> = std::cell::RefCell::new(HashMap::new()); }
/// Vrai si l'empreinte du modèle `slot` a changé depuis la dernière application (donc s'il faut le reconstruire).
fn stale(slot: &'static str, fp: impl std::hash::Hash) -> bool {
    use std::hash::Hasher;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    fp.hash(&mut h);
    let v = h.finish();
    APPLIED.with(|a| { let mut a = a.borrow_mut(); if a.get(slot) == Some(&v) { false } else { a.insert(slot, v); true } })
}

fn total_ram_cached() -> u64 { static R: OnceLock<u64> = OnceLock::new(); *R.get_or_init(crate::mcdata::total_ram_mb) }

fn mc_inst(i: &db::MinecraftInstanceRecord, s: &McState) -> McInst {
    // jaquettes larges : galerie du pack (rotation dans l'UI), sinon l'image fixe de l'instance
    let gallery: Vec<slint::Image> = s.gallery.get(&i.id).map(|g| g.iter().filter_map(|u| crate::load_image_pub(&Some(u.clone()))).collect()).unwrap_or_default();
    let (banner, has) = match gallery.first() { Some(g) => (g.clone(), true), None => load_img(&i.banner_url.clone().or(i.cover_url.clone())) };
    let (icon, has_icon) = load_img(&i.icon);
    let mods = s.mods_cache.get(&i.id).map(|m| m.len()).unwrap_or(0);
    McInst {
        id: ss(i.id.clone()), name: ss(i.name.clone()), loader: ss(i.modloader.to_uppercase()), loader_variant: loader_variant(&i.modloader),
        version: ss(i.mc_version.clone()), mods: mods as i32, playtime: ss(fmt_duration(i.playtime_seconds.unwrap_or(0))),
        last_played: ss(fmt_ago(i.last_played.map(|v| v as i64))),
        state: if s.running.contains_key(&i.id) { 1 } else { 0 }, banner, has_banner: has, hue: hue_for(&i.id),
        gallery: model(gallery), icon, has_icon,
        update: s.pack_updates.contains_key(&i.id),
    }
}

fn plan_head(p: &crate::minecraft::UpdatePlan) -> String {
    format!("{} → {} : {} mise(s) à jour, {} ajout(s), {} retrait(s)", if p.from_version.is_empty() { "version installée" } else { &p.from_version }, p.to_version, p.updated.len(), p.added.len(), p.removed.len())
}

/// Lignes de l'aperçu : (type, texte). 0 ajout, 1 retrait, 2 mise à jour, 3 conservé/épinglé, 4 information.
fn plan_rows(p: &crate::minecraft::UpdatePlan) -> Vec<(i32, String)> {
    let name = |path: &str| std::path::Path::new(path).file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| path.to_string());
    let mut r = Vec::new();
    if let Some((a, b)) = &p.mc_change { r.push((4, format!("Version de Minecraft : {a} → {b} (les fichiers du jeu seront préparés au prochain lancement)"))); }
    if let Some((a, b)) = &p.loader_change { r.push((4, format!("Loader : {a} → {b}"))); }
    if p.new_overrides > 0 || p.kept_overrides > 0 { r.push((4, format!("Configuration : {} nouveau(x) fichier(s) ajouté(s), {} existant(s) conservé(s) sans écrasement", p.new_overrides, p.kept_overrides))); }
    if !p.manual.is_empty() { r.push((4, format!("{} ajout(s) manuel(s) conservé(s)", p.manual.len()))); }
    for n in &p.pinned { r.push((3, format!("{n} : votre version manuelle est conservée à la place de celle du pack"))); }
    for (o, n) in &p.updated { r.push((2, format!("{} → {}", name(&o.path), if n.path.is_empty() { "nouvelle version".to_string() } else { name(&n.path) }))); }
    for a in &p.added { r.push((0, if a.path.is_empty() { format!("projet {} / fichier {}", a.project, a.file) } else { name(&a.path) })); }
    for d in &p.removed { r.push((1, name(&d.path))); }
    if p.is_empty() { r.push((4, "Aucun changement de mods ou de configuration.".into())); }
    r
}

fn mc_apply(a: &AppWindow) {
    let g = a.global::<Minecraft>();
    let s = mc();
    let q = g.get_inst_search().to_lowercase();
    let img = images::version();
    let mut running: Vec<&String> = s.running.keys().collect(); running.sort();
    if stale("inst", (&q, s.ver, img, &running, s.instances.len())) {
        g.set_instances(model(s.instances.iter().filter(|i| q.is_empty() || i.name.to_lowercase().contains(&q)).map(|i| mc_inst(i, &s)).collect()));
    }
    if stale("versions", s.versions.len()) { g.set_versions(model(s.versions.iter().map(|v| ss(v.clone())).collect())); }
    g.set_launching(s.launching.is_some());
    g.set_packs(model(s.packs.iter().map(|p| {
        let (icon, has) = load_img(&Some(p.icon_url.clone()).filter(|u| !u.is_empty()));
        McPack { title: ss(p.title.clone()), author: ss(p.author.clone()), downloads: ss(compact(p.downloads)), summary: ss(p.summary.clone()), loader: ss(p.loader.to_uppercase()),
            loader_variant: loader_variant(&p.loader), mc_version: ss(p.mc_version.clone()), source: ss(p.source.to_uppercase()), icon, has_icon: has,
            installing: s.packs_installing.contains(&format!("{}:{}", p.source, p.id)),
            stage: ss(s.packs_progress.get(&format!("{}:{}", p.source, p.id)).map(|(st, d, t)| if *t > 0 { format!("{st} {d}/{t}") } else { st.clone() }).unwrap_or_default()),
            progress: s.packs_progress.get(&format!("{}:{}", p.source, p.id)).map(|(_, d, t)| if *t > 0 { *d as f32 * 100.0 / *t as f32 } else { 0.0 }).unwrap_or(0.0) }
    }).collect()));
    a.set_downloads_active(s.packs_installing.len() as i32);
    let m = a.global::<Modding>();
    m.set_mc_instances(s.instances.len() as i32);
    let total: u64 = s.instances.iter().map(|i| i.playtime_seconds.unwrap_or(0)).sum();
    m.set_mc_playtime(ss(fmt_duration(total)));
    let active = s.instances.iter().max_by_key(|i| i.last_played.unwrap_or(0));
    m.set_mc_active_name(ss(active.map(|i| i.name.clone()).unwrap_or_default()));
    if let Some(sel) = s.selected.as_ref().and_then(|id| s.instances.iter().find(|i| &i.id == id)) {
        g.set_sel(mc_inst(sel, &s));
        g.set_sel_path(ss(instance::get_instance_dir(&sel.id).to_string_lossy().to_string()));
        if stale("logs", (&sel.id, s.logs_ver)) {
            let lines = s.logs.get(&sel.id).map(|q| q.iter().map(|l| McLog { time: ss(l.time.clone()), level: ss(l.level.clone()), source: ss(l.source.clone()), msg: ss(l.msg.clone()) }).collect::<Vec<_>>()).unwrap_or_default();
            g.set_logs(model(lines));
        }
        match s.pack_info.get(&sel.id) {
            Some((title, version)) => {
                g.set_pack_is(true); g.set_pack_title(ss(title.clone())); g.set_pack_version(ss(version.clone()));
                g.set_pack_state(if s.pack_state == 0 && s.pack_updates.contains_key(&sel.id) { 3 } else { s.pack_state });
                g.set_pack_latest(ss(s.pack_latest.as_ref().or(s.pack_updates.get(&sel.id)).map(|l| l.1.clone()).unwrap_or_default()));
                g.set_pack_stage(ss(if s.pack_prog.2 > 0 { format!("{} {}/{}", s.pack_prog.0, s.pack_prog.1, s.pack_prog.2) } else { s.pack_prog.0.clone() }));
                g.set_pack_prog(if s.pack_prog.2 > 0 { s.pack_prog.1 as f32 * 100.0 / s.pack_prog.2 as f32 } else { 0.0 });
                if stale("plan", (s.pack_plan.as_ref().map(|p| (p.instance_id.clone(), p.added.len(), p.removed.len(), p.updated.len())),)) {
                    match &s.pack_plan {
                        Some(p) => {
                            g.set_pack_plan_head(ss(plan_head(p)));
                            g.set_pack_plan(model(plan_rows(p).into_iter().map(|(k, t)| McPlanRow { kind: k, text: ss(t) }).collect()));
                        }
                        None => { g.set_pack_plan_head(ss("")); g.set_pack_plan(model(vec![])); }
                    }
                }
            }
            None => g.set_pack_is(false),
        }
        let empty_mods = Vec::new();
        let inst_mods = s.mods_cache.get(&sel.id).unwrap_or(&empty_mods);
        let names: Vec<String> = inst_mods.iter().map(|m| m.name.to_lowercase()).collect();
        let enabled = inst_mods.iter().filter(|m| m.is_enabled).count();
        let (limit, rmin, rmax) = crate::mcdata::ram_plan(total_ram_cached(), enabled);
        g.set_ram_total_mb(total_ram_cached() as i32); g.set_ram_limit_mb(limit); g.set_ram_rec_min_mb(rmin); g.set_ram_rec_max_mb(rmax);
        g.set_ram_mods(enabled as i32);
        if stale("mods", (&sel.id, s.ver, img)) {
            let meta = s.mod_meta.get(&sel.id);
            g.set_mods(model(inst_mods.iter().map(|m| {
                let md = meta.and_then(|mm| mm.get(&crate::modmeta::key(&m.filename))).filter(|x| !x.source.is_empty());
                let (icon, has_icon) = load_img(&md.map(|x| x.icon_url.clone()).filter(|u| !u.is_empty()));
                McMod {
                    id: ss(m.id.clone()), name: ss(md.map(|x| x.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| m.name.clone())), file: ss(m.filename.clone()),
                    provider: ss(md.map(|x| x.source.to_uppercase()).unwrap_or_else(|| if m.provider == "local" { "LOCAL".into() } else { m.provider.to_uppercase() })),
                    enabled: m.is_enabled, icon, has_icon, summary: ss(md.map(|x| x.summary.clone()).unwrap_or_default()), url: ss(md.map(|x| x.url.clone()).unwrap_or_default()),
                    author: ss(md.map(|x| x.author.clone()).unwrap_or_default()),
                }
            }).collect()));
        }
        if stale("content", (&sel.id, s.ver, img)) {
            let meta = s.mod_meta.get(&sel.id);
            let build = |kind: crate::content::Kind, files: Option<&Vec<String>>| -> Vec<McMod> {
                files.into_iter().flatten().map(|f| {
                    let md = meta.and_then(|mm| mm.get(&crate::content::meta_key(kind, f))).filter(|x| !x.source.is_empty());
                    let (icon, has_icon) = load_img(&md.map(|x| x.icon_url.clone()).filter(|u| !u.is_empty()));
                    McMod {
                        id: ss(f.clone()), name: ss(md.map(|x| x.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| f.trim_end_matches(".zip").to_string())), file: ss(f.clone()),
                        provider: ss(md.map(|x| x.source.to_uppercase()).unwrap_or_else(|| "LOCAL".into())), enabled: true, icon, has_icon,
                        summary: ss(md.map(|x| x.summary.clone()).unwrap_or_default()), url: ss(md.map(|x| x.url.clone()).unwrap_or_default()), author: ss(md.map(|x| x.author.clone()).unwrap_or_default()),
                    }
                }).collect()
            };
            g.set_resources(model(build(crate::content::Kind::Resource, s.resources.get(&sel.id))));
            g.set_shaders(model(build(crate::content::Kind::Shader, s.shaders.get(&sel.id))));
        }
        g.set_servers(model(s.servers.iter().map(|(sv, p)| McServer {
            name: ss(sv.name.clone()), ip: ss(sv.ip.clone()), online: p.as_ref().map(|p| p.online).unwrap_or(false), checked: p.is_some(),
            ping: ss(p.as_ref().filter(|p| p.online).map(|p| format!("{} ms", p.ping_ms)).unwrap_or_default()),
            motd: ss(p.as_ref().map(|p| p.motd.clone()).unwrap_or_default()),
            players: ss(p.as_ref().map(|p| format!("{}/{}", p.players_online, p.players_max)).unwrap_or_default()),
            version: ss(p.as_ref().map(|p| p.version.clone()).unwrap_or_default()),
        }).collect()));
        g.set_srv_pinging(s.pinging);
        g.set_saves(model(s.saves.iter().map(|v| McSave {
            folder: ss(v.folder.clone()), name: ss(v.name.clone()), mode: ss(v.mode_label()), version: ss(v.version.clone()),
            last_played: ss(fmt_ago(if v.last_played_ms > 0 { Some(v.last_played_ms) } else { None })), size: ss(crate::mon::bytes_pub(v.size_bytes)),
        }).collect()));
        let installed_content: Vec<String> = {
            use crate::content::{meta_key, Kind};
            let kind = Kind::from_index(s.catalog_kind);
            let files = match kind { Kind::Resource => s.resources.get(&sel.id), Kind::Shader => s.shaders.get(&sel.id), Kind::Mod => None };
            files.into_iter().flatten().map(|f| s.mod_meta.get(&sel.id).and_then(|m| m.get(&meta_key(kind, f))).map(|x| x.name.to_lowercase()).unwrap_or_else(|| f.to_lowercase())).collect()
        };
        g.set_catalog(model(s.catalog.iter().map(|c| {
            let (icon, has) = load_img(&c.icon_url);
            McCat { id: ss(c.id.clone()), name: ss(c.name.clone()), summary: ss(c.summary.clone()), author: ss(c.author.clone()), downloads: ss(compact(c.downloads)),
                provider: ss(format!("{:?}", c.provider).to_uppercase()), icon, has_icon: has,
                installed: names.contains(&c.name.to_lowercase()) || installed_content.iter().any(|n| *n == c.name.to_lowercase()), installing: s.installing.contains(&c.id) }
        }).collect()));
    }
}

fn mc_refresh_soon() { crate::request_refresh(); }

pub fn mc_reload() {
    ctx().rt.spawn(async {
        // tout ce qui touche au disque / à la base se fait ici, hors du thread d'interface
        let (list, mods, infos, gal, missing) = tokio::task::spawn_blocking(|| {
            let list = instance::get_instances().unwrap_or_default();
            let mut mods = HashMap::new();
            let mut infos = HashMap::new();
            let mut gal: HashMap<String, Vec<String>> = HashMap::new();
            let mut missing: Vec<(String, String, String)> = Vec::new();
            for i in &list {
                mods.insert(i.id.clone(), mc_mods::get_installed_mods(&i.id).unwrap_or_default());
                if let Some(d) = minecraft::read_pack_doc(&i.id) {
                    infos.insert(i.id.clone(), (d.meta.title.clone(), d.meta.version_name.clone()));
                    if d.meta.gallery.is_empty() { missing.push((i.id.clone(), d.meta.source.clone(), d.meta.project_id.clone())); } else { gal.insert(i.id.clone(), d.meta.gallery); }
                }
            }
            (list, mods, infos, gal, missing)
        }).await.unwrap_or_default();
        download(list.iter().flat_map(|i| [i.banner_url.clone(), i.cover_url.clone(), i.icon.clone()]).flatten().chain(gal.values().flatten().cloned()).collect());
        let selected = {
            let mut m = mc();
            m.instances = list;
            m.mods_cache = mods;
            m.pack_info = infos;
            m.gallery = gal;
            m.ver += 1;
            m.selected.clone()
        };
        mc_refresh_soon();
        if let Some(id) = selected { mc_content_refresh(id); }
        // mises à jour de modpack : une vérification par instance et par session
        let to_check: Vec<String> = { let mut m = mc(); let ids: Vec<String> = m.pack_info.keys().cloned().collect(); ids.into_iter().filter(|i| m.update_checked.insert(i.clone())).collect() };
        for id in to_check {
            if let Ok(Some(l)) = crate::mcdata::check_pack_update(&id).await { { let mut m = mc(); m.pack_updates.insert(id, l); m.ver += 1; } mc_refresh_soon(); }
        }
        for (id, source, project) in missing {
            if !mc().gallery_tried.insert(id.clone()) || project.is_empty() { continue; }
            let g = crate::mcdata::fetch_pack_gallery(&ctx().client, &source, &project).await;
            if g.is_empty() { continue; }
            download(g.clone());
            minecraft::set_pack_gallery(&id, g.clone());
            { let mut m = mc(); m.gallery.insert(id, g); m.ver += 1; }
            mc_refresh_soon();
        }
    });
}

/// Recalcule la liste des mods d'une instance (hors thread UI) puis relance la résolution des métadonnées.
fn mc_mods_refresh(id: String) {
    ctx().rt.spawn(async move {
        let i2 = id.clone();
        let list = tokio::task::spawn_blocking(move || mc_mods::get_installed_mods(&i2).unwrap_or_default()).await.unwrap_or_default();
        { let mut m = mc(); m.mods_cache.insert(id.clone(), list); m.ver += 1; }
        mc_refresh_soon();
        mc_resolve_meta(id);
    });
}

/// Relit les packs de ressources et shaders de l'instance (hors thread UI), puis résout leurs métadonnées.
fn mc_content_refresh(id: String) {
    ctx().rt.spawn(async move {
        let i2 = id.clone();
        let (res, sh) = tokio::task::spawn_blocking(move || (crate::content::list(&i2, crate::content::Kind::Resource), crate::content::list(&i2, crate::content::Kind::Shader))).await.unwrap_or_default();
        { let mut m = mc(); m.resources.insert(id.clone(), res); m.shaders.insert(id.clone(), sh); m.ver += 1; }
        mc_refresh_soon();
        mc_resolve_meta(id);
    });
}

/// Charge le cache de métadonnées de l'instance puis résout ce qui manque (CurseForge par id, Modrinth par hash).
fn mc_resolve_meta(id: String) {
    if !mc().meta_running.insert(id.clone()) { return; }
    ctx().rt.spawn(async move {
        let i2 = id.clone();
        let cache = tokio::task::spawn_blocking(move || crate::modmeta::load(&i2)).await.unwrap_or_default();
        let icons = |c: &HashMap<String, crate::modmeta::ModMeta>| c.values().map(|m| m.icon_url.clone()).filter(|u| !u.is_empty()).collect::<Vec<_>>();
        let probes: Vec<crate::modmeta::Probe> = {
            use crate::content::{meta_key, Kind};
            let m = mc();
            let mut v: Vec<crate::modmeta::Probe> = m.mods_cache.get(&id).map(|l| l.iter()
                .filter(|x| !cache.contains_key(&meta_key(Kind::Mod, &x.filename)))
                .map(|x| crate::modmeta::Probe { filename: x.filename.clone(), provider: x.provider.clone(), remote_id: x.remote_mod_id.clone(), kind: Kind::Mod }).collect()).unwrap_or_default();
            for (kind, map) in [(Kind::Resource, &m.resources), (Kind::Shader, &m.shaders)] {
                v.extend(map.get(&id).into_iter().flatten().filter(|f| !cache.contains_key(&meta_key(kind, f)))
                    .map(|f| crate::modmeta::Probe { filename: f.clone(), provider: "local".into(), remote_id: String::new(), kind }));
            }
            v
        };
        { let mut m = mc(); m.mod_meta.insert(id.clone(), cache.clone()); m.ver += 1; }
        mc_refresh_soon();
        // icônes déjà connues : téléchargées en arrière-plan
        for u in icons(&cache) { if images::cached(&u).is_none() { let _ = images::fetch(&ctx().client, &u).await; } }
        mc_refresh_soon();
        if !probes.is_empty() {
            let found = crate::modmeta::resolve(&ctx().client, &id, probes).await;
            if !found.is_empty() {
                let mut all = cache;
                all.extend(found);
                let (i3, a2) = (id.clone(), all.clone());
                let _ = tokio::task::spawn_blocking(move || crate::modmeta::save(&i3, &a2)).await;
                { let mut m = mc(); m.mod_meta.insert(id.clone(), all.clone()); m.ver += 1; }
                mc_refresh_soon();
                let urls = icons(&all);
                let mut set = tokio::task::JoinSet::new();
                let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(8));
                for u in urls.into_iter().filter(|u| images::cached(u).is_none()) {
                    let sem = sem.clone();
                    set.spawn(async move { let _g = sem.acquire_owned().await.ok(); images::fetch(&ctx().client, &u).await });
                }
                while set.join_next().await.is_some() {}
                mc_refresh_soon();
            }
        }
        mc().meta_running.remove(&id);
    });
}

fn mc_account() {
    ctx().rt.spawn(async {
        let acc = crate::accounts::microsoft().await;
        if let Some((_, uuid)) = &acc { let _ = images::fetch(&ctx().client, &format!("https://mc-heads.net/avatar/{uuid}/64")).await; }
        with_app(move |a| {
            let g = a.global::<Minecraft>();
            g.set_account_connected(acc.is_some());
            if let Some((n, uuid)) = &acc {
                g.set_account_name(ss(n.clone()));
                if let Some(img) = crate::load_image_pub(&Some(format!("https://mc-heads.net/avatar/{uuid}/64"))) { g.set_account_avatar(img); g.set_has_avatar(true); }
            }
            a.global::<Modding>().set_mc_account(ss(acc.map(|(n, _)| n).unwrap_or_else(|| "Aucun compte lié (mode hors-ligne)".into())));
        });
    });
}

fn mc_versions() {
    ctx().rt.spawn(async {
        if let Ok(v) = minecraft::manifest::fetch_version_manifest(&ctx().client).await {
            let list: Vec<String> = v["versions"].as_array().map(|a| a.iter().filter(|x| x["type"] == "release").filter_map(|x| x["id"].as_str().map(String::from)).take(80).collect()).unwrap_or_default();
            mc().versions = list;
            mc_refresh_soon();
        }
    });
}

fn mc_launch(id: String) {
    if mc().running.contains_key(&id) { return; }
    mc().launching = Some(id.clone());
    mc_refresh_soon();
    toast("Préparation de l'instance (téléchargement Java / bibliothèques si nécessaire)…", 0);
    ctx().rt.spawn(async move {
        if let Err(e) = minecraft::launcher::launch_instance(NativeEvents, id, None).await {
            mc().launching = None;
            toast(format!("Échec du lancement : {e}"), 2);
            mc_refresh_soon();
        }
    });
}

fn mc_stop(id: String) {
    // Termine la JVM dont la ligne de commande référence le dossier de l'instance
    let needle = instance::get_instance_dir(&id).to_string_lossy().to_string();
    let mut killed = 0;
    if let Ok(rd) = std::fs::read_dir("/proc") {
        for e in rd.flatten() {
            let Ok(pid) = e.file_name().to_string_lossy().parse::<i32>() else { continue };
            if let Ok(c) = std::fs::read(e.path().join("cmdline")) {
                let s = String::from_utf8_lossy(&c);
                if s.contains(&needle) && s.contains("java") { unsafe { libc::kill(pid, libc::SIGTERM); } killed += 1; }
            }
        }
    }
    toast(if killed > 0 { "Arrêt de Minecraft demandé" } else { "Aucun processus Minecraft trouvé" }, 0);
}

fn mc_load_instance_data(ping: bool) {
    let Some(id) = mc().selected.clone() else { return };
    ctx().rt.spawn(async move {
        let (servers, saves) = {
            let id = id.clone();
            tokio::task::spawn_blocking(move || (crate::mcdata::get_servers(&id).unwrap_or_default(), crate::mcdata::list_saves(&id))).await.unwrap_or_default()
        };
        {
            let mut s = mc();
            if s.selected.as_deref() != Some(id.as_str()) { return; }
            s.servers = servers.into_iter().map(|sv| (sv, None)).collect();
            s.saves = saves;
        }
        mc_refresh_soon();
        if ping { mc_ping_all(); }
    });
}

fn mc_ping_all() {
    let list: Vec<String> = { let mut s = mc(); if s.pinging { return; } s.pinging = true; s.servers.iter().map(|(sv, _)| sv.ip.clone()).collect() };
    mc_refresh_soon();
    ctx().rt.spawn(async move {
        let handles: Vec<_> = list.into_iter().map(|ip| tokio::task::spawn_blocking(move || { let (h, p) = crate::mcdata::split_address(&ip); (ip, crate::mcdata::ping_server(&h, p, std::time::Duration::from_secs(4))) })).collect();
        let mut results = HashMap::new();
        for h in handles { if let Ok((ip, r)) = h.await { results.insert(ip, r); } }
        {
            let mut s = mc();
            for (sv, p) in s.servers.iter_mut() { if let Some(r) = results.remove(&sv.ip) { *p = Some(r); } }
            s.pinging = false;
        }
        mc_refresh_soon();
    });
}

fn wire_mc_extra(app: &AppWindow) {
    let g = app.global::<Minecraft>();
    let w = app.as_weak();
    g.on_server_add(move || {
        let Some(a) = w.upgrade() else { return };
        let g = a.global::<Minecraft>();
        let ip = g.get_srv_ip().trim().to_string();
        let name = { let n = g.get_srv_name().trim().to_string(); if n.is_empty() { ip.clone() } else { n } };
        let Some(id) = mc().selected.clone() else { return };
        let mut list: Vec<crate::mcdata::Server> = mc().servers.iter().map(|(s, _)| s.clone()).collect();
        list.push(crate::mcdata::Server { name, ip, icon: None, hidden: None, accept_textures: None });
        match crate::mcdata::save_servers(&id, &list) {
            Ok(_) => { g.set_srv_name("".into()); g.set_srv_ip("".into()); toast("Serveur ajouté", 1); mc_load_instance_data(true); }
            Err(e) => toast(e, 2),
        }
    });
    g.on_server_delete(|i| {
        let Some(id) = mc().selected.clone() else { return };
        let mut list: Vec<crate::mcdata::Server> = mc().servers.iter().map(|(s, _)| s.clone()).collect();
        if (i as usize) < list.len() { list.remove(i as usize); }
        match crate::mcdata::save_servers(&id, &list) { Ok(_) => { toast("Serveur supprimé", 1); mc_load_instance_data(false); } Err(e) => toast(e, 2) }
    });
    g.on_servers_ping(mc_ping_all);
    g.on_save_backup(|folder| {
        let Some(id) = mc().selected.clone() else { return };
        toast("Sauvegarde de la carte en cours…", 0);
        ctx().rt.spawn(async move {
            let f = folder.to_string();
            match tokio::task::spawn_blocking(move || crate::mcdata::backup_save(&id, &f)).await.map_err(|e| e.to_string()).and_then(|r| r) {
                Ok(p) => toast(format!("Sauvegarde créée : {}", p.display()), 1),
                Err(e) => toast(format!("Sauvegarde impossible : {e}"), 2),
            }
        });
    });
    g.on_save_delete(|folder| {
        let Some(id) = mc().selected.clone() else { return };
        match crate::mcdata::delete_save(&id, &folder) { Ok(_) => { toast("Carte supprimée", 1); mc_load_instance_data(false); } Err(e) => toast(e, 2) }
    });
    g.on_save_open(|folder| {
        let Some(id) = mc().selected.clone() else { return };
        let p = crate::mcdata::saves_dir(&id).join(folder.as_str());
        if p.is_dir() { let _ = open::that_detached(p); } else { toast("Dossier introuvable", 2); }
    });
    let w = app.as_weak();
    g.on_packs_search(move || {
        let Some(a) = w.upgrade() else { return };
        let g = a.global::<Minecraft>();
        let q = g.get_pack_query().to_string();
        let prov = ["all", "modrinth", "curseforge"][g.get_pack_provider().clamp(0, 2) as usize];
        g.set_pack_loading(true);
        ctx().rt.spawn(async move {
            let list = crate::mcdata::search_modpacks(&ctx().client, &q, prov, 24).await;
            download(list.iter().map(|p| p.icon_url.clone()).filter(|u| !u.is_empty()).collect());
            mc().packs = list;
            with_app(|a| a.global::<Minecraft>().set_pack_loading(false));
            mc_refresh_soon();
        });
    });
    g.on_pack_check(|| {
        let Some(id) = mc().selected.clone() else { return };
        { let mut m = mc(); m.pack_state = 1; m.pack_prog = ("Vérification de la dernière version".into(), 0, 0); }
        mc_refresh_soon();
        ctx().rt.spawn(async move {
            let r = crate::mcdata::check_pack_update(&id).await;
            let mut m = mc();
            match r {
                Ok(Some(l)) => { m.pack_state = 3; m.pack_updates.insert(id.clone(), l.clone()); m.pack_latest = Some(l); m.ver += 1; }
                Ok(None) => { m.pack_state = 2; m.pack_latest = None; m.pack_updates.remove(&id); m.ver += 1; }
                Err(e) => { m.pack_state = 0; drop(m); toast(format!("Vérification impossible : {e}"), 2); mc_refresh_soon(); return; }
            }
            drop(m);
            mc_refresh_soon();
        });
    });
    g.on_pack_prepare(|| {
        let Some(id) = mc().selected.clone() else { return };
        { let mut m = mc(); m.pack_state = 1; m.pack_prog = ("Préparation".into(), 0, 0); }
        mc_refresh_soon();
        ctx().rt.spawn(async move {
            let report = |st: &str, d: usize, t: usize| { mc().pack_prog = (st.to_string(), d, t); mc_refresh_soon(); };
            match crate::mcdata::prepare_pack_update(&id, &report).await {
                Ok(plan) => { let mut m = mc(); m.pack_plan = Some(plan); m.pack_state = 4; }
                Err(e) => { mc().pack_state = 3; toast(format!("Impossible de préparer la mise à jour : {e}"), 2); }
            }
            mc_refresh_soon();
        });
    });
    g.on_pack_cancel(|| { { let mut m = mc(); m.pack_plan = None; m.pack_state = 3; } mc_refresh_soon(); });
    g.on_pack_apply(|| {
        let Some(plan) = mc().pack_plan.clone() else { return };
        { let mut m = mc(); m.pack_state = 1; m.pack_prog = ("Mise à jour".into(), 0, 0); }
        mc_refresh_soon();
        ctx().rt.spawn(async move {
            let report = |st: &str, d: usize, t: usize| { mc().pack_prog = (st.to_string(), d, t); mc_refresh_soon(); };
            match crate::minecraft::apply_update(&ctx().client, &plan, &report).await {
                Ok(missing) => {
                    { let mut m = mc(); m.pack_updates.remove(&plan.instance_id); m.pack_plan = None; m.pack_latest = None; m.pack_state = 2; m.ver += 1; }
                    if missing.is_empty() { toast("Modpack mis à jour", 1); }
                    else { toast(format!("Modpack mis à jour, mais {} mod(s) n'ont pas pu être téléchargés (anciennes versions conservées) : {}", missing.len(), missing.iter().take(3).cloned().collect::<Vec<_>>().join(", ")), 2); }
                    mc_reload();
                }
                Err(e) => { mc().pack_state = 4; toast(format!("Mise à jour impossible : {e}"), 2); }
            }
            mc_refresh_soon();
        });
    });
    g.on_pack_install(|idx| {
        let Some(pack) = mc().packs.get(idx as usize).cloned() else { return };
        let key = format!("{}:{}", pack.source, pack.id);
        mc().packs_installing.insert(key.clone());
        mc_refresh_soon();
        toast(format!("Installation du modpack « {} » (téléchargement de tous les mods, cela peut être long)…", pack.title), 0);
        ctx().rt.spawn(async move {
            let pkey = key.clone();
            let report = move |stage: &str, done: usize, total: usize| {
                mc().packs_progress.insert(pkey.clone(), (stage.to_string(), done, total));
                mc_refresh_soon();
            };
            match crate::mcdata::install_modpack(&ctx().client, &pack, &report).await {
                Ok(r) if r.missing.is_empty() => { toast(format!("Modpack « {} » installé", pack.title), 1); mc_reload(); }
                Ok(r) => { toast(format!("Modpack « {} » installé, mais {} mod(s) n'ont pas pu être téléchargés (ex. {})", pack.title, r.missing.len(), r.missing.iter().take(3).cloned().collect::<Vec<_>>().join(", ")), 2); mc_reload(); }
                Err(e) => toast(format!("Installation du modpack impossible : {e}"), 2),
            }
            mc().packs_installing.remove(&key);
            mc().packs_progress.remove(&key);
            mc_refresh_soon();
        });
    });
}

fn wire_mc(app: &AppWindow) {
    wire_mc_extra(app);
    let g = app.global::<Minecraft>();
    let w = app.as_weak();
    g.on_open_instance(move |id| {
        { let mut m = mc(); m.selected = Some(id.to_string()); m.catalog.clear(); m.pack_state = 0; m.pack_latest = None; m.pack_plan = None; m.pack_prog = Default::default(); }
        if let Some(a) = w.upgrade() {
            a.global::<Modding>().set_screen(2);
            let g = a.global::<Minecraft>(); g.set_tab(0);
            let s = mc();
            if let Some(i) = s.instances.iter().find(|i| i.id == id.as_str()) {
                g.set_set_min_mb(i.min_ram_mb as i32); g.set_set_max_mb(i.max_ram_mb as i32);
                g.set_set_java(ss(i.java_path.clone().unwrap_or_default()));
                let args: Vec<String> = serde_json::from_str(&i.jvm_args).unwrap_or_default();
                g.set_set_jvm(ss(args.join(" ")));
            }
        }
        mc_refresh_soon();
        mc_load_instance_data(false);
        mc_content_refresh(id.to_string());
    });
    let w = app.as_weak();
    g.on_back_hub(move || { if let Some(a) = w.upgrade() { a.global::<Modding>().set_screen(1); } });
    g.on_launch(|id| mc_launch(id.to_string()));
    g.on_stop(|id| mc_stop(id.to_string()));
    g.on_login_ms(|| { crate::pages::start_microsoft_login_pub(); });
    g.on_clear_logs(|| { let sel = mc().selected.clone(); if let Some(id) = sel { let mut m = mc(); m.logs.remove(&id); m.logs_ver += 1; } mc_refresh_soon(); });
    g.on_open_folder(|| {
        let sel = mc().selected.clone();
        if let Some(id) = sel { let _ = open::that_detached(instance::get_instance_dir(&id)); }
    });
    let w = app.as_weak();
    g.on_delete_instance(move |id| {
        match instance::delete_instance(&id) {
            Ok(_) => { toast("Instance supprimée", 1); if let Some(a) = w.upgrade() { a.global::<Modding>().set_screen(1); } mc_reload(); }
            Err(e) => toast(e, 2),
        }
    });
    let w = app.as_weak();
    g.on_create_submit(move || {
        let Some(a) = w.upgrade() else { return };
        let g = a.global::<Minecraft>();
        let name = g.get_create_name().to_string();
        let versions = mc().versions.clone();
        let version = versions.get(g.get_create_version() as usize).cloned().unwrap_or_else(|| "1.20.1".into());
        let loader = ["fabric", "neoforge", "forge", "quilt", "vanilla"][g.get_create_loader().clamp(0, 4) as usize].to_string();
        let ram: u32 = g.get_create_ram().parse().unwrap_or(6);
        g.set_creating(true);
        ctx().rt.spawn(async move {
            let r = tokio::task::spawn_blocking(move || instance::create_instance(instance::CreateInstanceParams {
                name, mc_version: version, modloader: loader, loader_version: None,
                min_ram_mb: Some(1024), max_ram_mb: Some(ram * 1024), java_path: None, jvm_args: None,
            })).await.map_err(|e| e.to_string()).and_then(|r| r);
            with_app(move |a| {
                let g = a.global::<Minecraft>();
                g.set_creating(false);
                match r { Ok(i) => { g.set_create_open(false); g.set_create_name("".into()); toast(format!("Instance « {} » créée", i.name), 1); mc_reload(); } Err(e) => toast(e, 2) }
            });
        });
    });
    g.on_open_url(|u| { if let Err(e) = crate::open_url_in_default_browser(&u) { toast(e, 2); } });
    g.on_toggle_mod(|id| {
        let sel = mc().selected.clone();
        if let Some(inst) = sel {
            let cur = mc().mods_cache.get(&inst).and_then(|v| v.iter().find(|m| m.id == id.as_str()).map(|m| m.is_enabled)).unwrap_or(true);
            if let Err(e) = mc_mods::toggle_mod(&inst, &id, !cur) { toast(e, 2); }
            mc_mods_refresh(inst);
        }
    });
    g.on_delete_mod(|id| {
        let sel = mc().selected.clone();
        if let Some(inst) = sel { match mc_mods::delete_mod(&inst, &id) { Ok(_) => toast("Mod supprimé", 1), Err(e) => toast(e, 2) } mc_mods_refresh(inst); }
    });
    let w = app.as_weak();
    g.on_search(move || {
        let Some(a) = w.upgrade() else { return };
        let g = a.global::<Minecraft>();
        let q = g.get_cat_query().to_string();
        let kind_idx = g.get_cat_kind();
        let prov = ["all", "modrinth", "curseforge"][g.get_cat_provider().clamp(0, 2) as usize];
        let Some(sel) = mc().selected.clone() else { return };
        let (ver, loader) = { let s = mc(); s.instances.iter().find(|i| i.id == sel).map(|i| (i.mc_version.clone(), i.modloader.clone())).unwrap_or_default() };
        g.set_cat_loading(true);
        ctx().rt.spawn(async move {
            let loader_opt = if loader == "vanilla" { None } else { Some(loader.as_str()) };
            let list = crate::content::search(&ctx().client, crate::content::Kind::from_index(kind_idx), &q, &ver, loader_opt, prov).await;
            download(list.iter().filter_map(|c| c.icon_url.clone()).collect());
            { let mut m = mc(); m.catalog = list; m.catalog_kind = kind_idx; }
            with_app(|a| a.global::<Minecraft>().set_cat_loading(false));
            mc_refresh_soon();
        });
    });
    g.on_install(|idx| {
        let Some(inst) = mc().selected.clone() else { return };
        let Some(m) = mc().catalog.get(idx as usize).cloned() else { return };
        let (kind, ver) = { let s = mc(); (crate::content::Kind::from_index(s.catalog_kind), s.instances.iter().find(|i| i.id == inst).map(|i| i.mc_version.clone()).unwrap_or_default()) };
        mc().installing.insert(m.id.clone());
        mc_refresh_soon();
        ctx().rt.spawn(async move {
            let r: Result<(), String> = if kind == crate::content::Kind::Mod {
                let prov = format!("{:?}", m.provider).to_lowercase();
                mc_mods::install_mod(&ctx().client, &inst, &prov, &m.id, &m.latest_version.clone().unwrap_or_else(|| m.id.clone()), None, "", Some(&m.name)).await.map(|_| ())
            } else {
                crate::content::install(&ctx().client, &inst, kind, &m, &ver).await.map(|_| ())
            };
            mc().installing.remove(&m.id);
            match r {
                Ok(_) => { toast(format!("{} installé", m.name), 1); if kind == crate::content::Kind::Mod { mc_mods_refresh(inst); } else { mc_content_refresh(inst); } }
                Err(e) => toast(format!("Échec : {e}"), 2),
            }
            mc_refresh_soon();
        });
    });
    g.on_content_delete(|kind, file| {
        let Some(inst) = mc().selected.clone() else { return };
        match crate::content::delete(&inst, crate::content::Kind::from_index(kind), &file) { Ok(_) => toast("Supprimé", 1), Err(e) => toast(e, 2) }
        mc_content_refresh(inst);
    });
    g.on_content_open_folder(|kind| {
        let Some(inst) = mc().selected.clone() else { return };
        let p = crate::content::content_dir(&inst, crate::content::Kind::from_index(kind));
        let _ = std::fs::create_dir_all(&p);
        let _ = open::that_detached(p);
    });
    let w = app.as_weak();
    g.on_save_settings(move || {
        let Some(a) = w.upgrade() else { return };
        let g = a.global::<Minecraft>();
        let Some(id) = mc().selected.clone() else { return };
        let (min, max) = (g.get_set_min_mb().max(256) as _, g.get_set_max_mb().max(512) as _);
        let java = g.get_set_java().trim().to_string();
        let args: Vec<String> = g.get_set_jvm().split_whitespace().map(String::from).collect();
        match instance::update_instance_settings(&id, min, max, args, if java.is_empty() { None } else { Some(java) }) {
            Ok(_) => { toast("Réglages de l'instance enregistrés", 1); mc_reload(); }
            Err(e) => toast(e, 2),
        }
    });
    g.on_load_tab(|t| { if t == 3 { mc_load_instance_data(true); } else if t == 4 { mc_load_instance_data(false); } mc_refresh_soon(); });
}

// =============================================================== WoW

#[derive(Default)]
struct WowState {
    instances: Vec<wow::WowInstanceRecord>,
    addons: Vec<wow::InstalledWowAddonRecord>,
    catalog: Vec<serde_json::Value>,
    installing: HashSet<i64>,
    chars: Vec<wow::WowCharacterRecord>,
}
static WOW: OnceLock<Mutex<WowState>> = OnceLock::new();
fn ws() -> std::sync::MutexGuard<'static, WowState> { WOW.get().unwrap().lock().unwrap() }

fn wow_apply(a: &AppWindow) {
    let g = a.global::<Wow>();
    let s = ws();
    g.set_instances(model(s.instances.iter().map(|i| WowInst { id: ss(i.id.clone()), name: ss(i.name.clone()), flavor: ss(i.flavor.clone()), version: ss(i.version.clone()), addons: i.addons_count as i32, installed: i.installed }).collect()));
    let q = g.get_addon_filter().to_lowercase();
    let list: Vec<&wow::InstalledWowAddonRecord> = s.addons.iter().filter(|x| q.is_empty() || x.title.to_lowercase().contains(&q) || x.folder_name.to_lowercase().contains(&q)).collect();
    g.set_addons(model(list.iter().map(|x| WowAddon {
        id: ss(x.folder_name.clone()), folder: ss(x.folder_name.clone()), title: ss(x.title.clone()), version: ss(x.version.clone()),
        author: ss(x.author.clone().unwrap_or_default()), notes: ss(x.notes.clone().unwrap_or_default()), enabled: x.enabled,
        update: x.update_available.unwrap_or(false), latest: ss(x.latest_version.clone().unwrap_or_default()), size: ss(x.size_formatted.clone()),
    }).collect()));
    g.set_updates(s.addons.iter().filter(|x| x.update_available.unwrap_or(false)).count() as i32);
    g.set_catalog(model(s.catalog.iter().map(|m| {
        let id = m["id"].as_i64().unwrap_or(0);
        let slug = m["slug"].as_str().unwrap_or("").to_lowercase();
        let icon_url = m["logo"]["thumbnailUrl"].as_str().or(m["logo"]["url"].as_str()).map(String::from);
        let (icon, has) = load_img(&icon_url);
        WowCat { name: ss(m["name"].as_str().unwrap_or("")), summary: ss(m["summary"].as_str().unwrap_or("")),
            author: ss(m["authors"][0]["name"].as_str().unwrap_or("Communauté")), downloads: ss(compact(m["downloadCount"].as_f64().unwrap_or(0.0) as u64)),
            icon, has_icon: has, installed: s.addons.iter().any(|x| x.curseforge_id == Some(id) || x.folder_name.to_lowercase() == slug), installing: s.installing.contains(&id) }
    }).collect()));
    g.set_chars(model(s.chars.iter().map(|c| WowChar { name: ss(c.name.clone()), realm: ss(c.realm.clone()), level: ss(c.level.map(|l| l.to_string()).unwrap_or_default()), cls: ss(c.class.clone().unwrap_or_default()), faction: ss(c.faction.clone().unwrap_or_default()), race: ss(c.race.clone().unwrap_or_default()) }).collect()));
    let m = a.global::<Modding>();
    m.set_wow_instances(s.instances.iter().filter(|i| i.installed).count() as i32);
    m.set_wow_addons(s.instances.iter().map(|i| i.addons_count as i32).sum());
}

fn wow_sel() -> Option<wow::WowInstanceRecord> {
    let idx = *APP_WOW_SEL.lock().unwrap();
    ws().instances.get(idx).cloned()
}
static APP_WOW_SEL: Mutex<usize> = Mutex::new(0);

fn wow_load_instances() {
    ctx().rt.spawn(async {
        let list = tokio::task::spawn_blocking(wow::scan_wow_instances_impl).await.unwrap_or_default();
        ws().instances = list;
        crate::request_refresh();
        wow_load_addons(false);
    });
}

fn wow_load_addons(check_updates: bool) {
    let Some(inst) = wow_sel() else { return };
    with_app(|a| a.global::<Wow>().set_loading(true));
    ctx().rt.spawn(async move {
        let r = wow::get_wow_addons_impl(inst.path.clone(), check_updates, Some(inst.game_version_type_id)).await.unwrap_or_default();
        download(r.iter().filter_map(|a| a.icon_url.clone()).collect());
        let chars = wow::get_wow_characters_impl(&inst.path);
        { let mut s = ws(); s.addons = r; s.chars = chars; }
        with_app(|a| a.global::<Wow>().set_loading(false));
        crate::request_refresh();
    });
}

fn cdn_url(id: i64, name: &str) -> String { format!("https://edge.forgecdn.net/files/{}/{}/{}", id / 1000, id % 1000, name) }

fn wire_wow(app: &AppWindow) {
    let g = app.global::<Wow>();
    g.on_select_instance(|i| { *APP_WOW_SEL.lock().unwrap() = i as usize; with_app(move |a| a.global::<Wow>().set_sel(i)); wow_load_addons(false); });
    g.on_refresh(|| wow_load_addons(true));
    g.on_filter_changed(crate::request_refresh);
    g.on_open_folder(|| { if let Some(i) = wow_sel() { if let Err(e) = wow::open_wow_addons_folder_impl(i.path) { toast(e, 2) } } });
    g.on_export(|| {
        let Some(i) = wow_sel() else { return };
        with_app(|a| a.global::<Wow>().set_exporting(true));
        ctx().rt.spawn(async move {
            let r = tokio::task::spawn_blocking(move || wow::export_wow_addons_impl(i.path, Some(i.flavor))).await.map_err(|e| e.to_string()).and_then(|r| r);
            with_app(move |a| { a.global::<Wow>().set_exporting(false); match r { Ok(p) => toast(format!("Export créé : {p}"), 1), Err(e) => toast(e, 2) } });
        });
    });
    g.on_toggle(|folder| {
        let Some(i) = wow_sel() else { return };
        let (sec, enabled) = { let s = ws(); s.addons.iter().find(|a| a.folder_name == folder.as_str()).map(|a| (a.secondary_folders.clone(), a.enabled)).unwrap_or_default() };
        match wow::toggle_wow_addon_impl(i.path, folder.to_string(), sec, !enabled) { Ok(_) => wow_load_addons(false), Err(e) => toast(e, 2) }
    });
    g.on_uninstall(|folder| {
        let Some(i) = wow_sel() else { return };
        let sec = { ws().addons.iter().find(|a| a.folder_name == folder.as_str()).map(|a| a.secondary_folders.clone()).unwrap_or_default() };
        match wow::uninstall_wow_addon_impl(i.path, folder.to_string(), sec) { Ok(_) => { toast("Addon désinstallé", 1); wow_load_addons(false); } Err(e) => toast(e, 2) }
    });
    g.on_update_addon(|folder| {
        let Some(i) = wow_sel() else { return };
        let Some(a) = ws().addons.iter().find(|a| a.folder_name == folder.as_str()).cloned() else { return };
        let (Some(url), Some(mid)) = (a.download_url.clone(), a.curseforge_id) else { toast("Lien de mise à jour indisponible", 2); return };
        ctx().rt.spawn(async move {
            match wow::install_wow_addon_impl(i.path, url, Some(mid), a.latest_file_id, Some(a.title.clone()), a.latest_version.clone(), a.icon_url.clone()).await {
                Ok(_) => { toast(format!("{} mis à jour", a.title), 1); wow_load_addons(false); }
                Err(e) => toast(e, 2),
            }
        });
    });
    let w = app.as_weak();
    g.on_search(move || {
        let Some(a) = w.upgrade() else { return };
        let g = a.global::<Wow>();
        let q = g.get_cat_query().to_string();
        let sort = [2u32, 3, 6][g.get_cat_sort().clamp(0, 2) as usize];
        let gv = wow_sel().map(|i| i.game_version_type_id);
        g.set_cat_loading(true);
        ctx().rt.spawn(async move {
            let r = wow::search_wow_addons_impl(if q.is_empty() { None } else { Some(q) }, None, gv, Some(sort), Some(36)).await;
            match r {
                Ok(v) => {
                    let list = v["data"].as_array().cloned().unwrap_or_default();
                    download(list.iter().filter_map(|m| m["logo"]["thumbnailUrl"].as_str().or(m["logo"]["url"].as_str()).map(String::from)).collect());
                    ws().catalog = list;
                }
                Err(e) => toast(e, 2),
            }
            with_app(|a| a.global::<Wow>().set_cat_loading(false));
            crate::request_refresh();
        });
    });
    g.on_install(|idx| {
        let Some(i) = wow_sel() else { return };
        let Some(m) = ws().catalog.get(idx as usize).cloned() else { return };
        let mid = m["id"].as_i64().unwrap_or(0);
        let name = m["name"].as_str().unwrap_or("").to_string();
        let icon = m["logo"]["thumbnailUrl"].as_str().map(String::from);
        ws().installing.insert(mid);
        crate::request_refresh();
        ctx().rt.spawn(async move {
            let files = wow::get_wow_addon_files_impl(mid, Some(15)).await.ok().and_then(|v| v["data"].as_array().cloned()).unwrap_or_default();
            let best = files.iter().find(|f| f["sortableGameVersions"].as_array().map(|g| g.iter().any(|x| x["gameVersionTypeId"].as_i64() == Some(i.game_version_type_id))).unwrap_or(false)).or(files.first()).cloned();
            let r = match best {
                Some(f) => {
                    let fid = f["id"].as_i64().unwrap_or(0);
                    let fname = f["fileName"].as_str().unwrap_or("addon.zip");
                    let url = f["downloadUrl"].as_str().map(String::from).unwrap_or_else(|| cdn_url(fid, fname));
                    wow::install_wow_addon_impl(i.path.clone(), url, Some(mid), Some(fid), Some(name.clone()), f["displayName"].as_str().map(String::from), icon).await.map(|_| ())
                }
                None => Err("Lien de téléchargement de l'addon introuvable".into()),
            };
            ws().installing.remove(&mid);
            match r { Ok(_) => { toast(format!("{name} installé"), 1); wow_load_addons(false); } Err(e) => toast(e, 2) }
            crate::request_refresh();
        });
    });
}

// =============================================================== Bethesda

const GAME_IDS: [&str; 3] = ["skyrim_se", "fallout4", "oblivion"];
fn adapter(game: usize) -> modding::BethesdaAdapter {
    match game { 1 => modding::BethesdaAdapter::new_fallout_4(), 2 => modding::BethesdaAdapter::new_oblivion(), _ => modding::BethesdaAdapter::new_skyrim_se() }
}
#[derive(Default)]
struct BethState { game: usize, profiles: Vec<db::GameProfileRecord>, sel: HashMap<usize, String>, profile: Option<db::GameProfileRecord>, mods: Vec<db::ProfileModRecord>, plugins: Vec<db::BethesdaPluginRecord>, conflicts: Vec<db::FileConflict>, nexus: bool }
static BETH: OnceLock<Mutex<BethState>> = OnceLock::new();
fn bs() -> std::sync::MutexGuard<'static, BethState> { BETH.get().unwrap().lock().unwrap() }

pub fn beth_reload() { beth_load() }

fn beth_load() {
    let (game, want) = { let s = bs(); (s.game, s.sel.get(&s.game).cloned()) };
    ctx().rt.spawn(async move {
        let r = tokio::task::spawn_blocking(move || -> Result<_, String> {
            let conn = db::open_db().map_err(|e| e.to_string())?;
            let mut all = db::get_profiles(&conn, Some(GAME_IDS[game])).map_err(|e| e.to_string())?;
            for pr in all.iter_mut() {
                if pr.deployment_path.is_none() {
                    if let Some(d) = adapter(game).auto_detect_game_directory() { pr.deployment_path = Some(d.to_string_lossy().to_string()); let _ = db::insert_profile(&conn, pr); }
                }
            }
            let idx = want.and_then(|w| all.iter().position(|p| p.id == w)).unwrap_or(0);
            let p = all.get(idx).cloned();
            let (mods, plugins) = match &p {
                Some(pr) => (db::get_profile_mods(&conn, &pr.id).unwrap_or_default(), db::get_bethesda_plugins(&conn, &pr.id).unwrap_or_default()),
                None => (vec![], vec![]),
            };
            Ok((all, p, mods, plugins))
        }).await.map_err(|e| e.to_string()).and_then(|r| r);
        match r {
            Ok((all, p, mut mods, plugins)) => { mods.sort_by_key(|m| m.load_priority); let mut s = bs(); s.profiles = all; s.profile = p; s.mods = mods; s.plugins = plugins; s.conflicts.clear(); }
            Err(e) => toast(e, 2),
        }
        crate::request_refresh();
    });
}

fn beth_apply(a: &AppWindow) {
    let g = a.global::<Beth>();
    let s = bs();
    g.set_has_profile(s.profile.is_some());
    g.set_profiles(model(s.profiles.iter().map(|p| ss(p.name.clone())).collect()));
    g.set_profile_idx(s.profile.as_ref().and_then(|p| s.profiles.iter().position(|x| x.id == p.id)).unwrap_or(0) as i32);
    g.set_skse_cmd(ss(match s.game { 1 => "echo \"%command%\" | sed \"s/Fallout4.exe/f4se_loader.exe/\" | sh", 2 => "echo \"%command%\" | sed \"s/Oblivion.exe/obse_loader.exe/\" | sh", _ => "echo \"%command%\" | sed \"s/SkyrimSE.exe/skse64_loader.exe/\" | sh" }));
    g.set_nexus_configured(s.nexus);
    if let Some(p) = &s.profile {
        g.set_profile_name(ss(p.name.clone()));
        let path = p.deployment_path.clone().unwrap_or_default();
        g.set_path_ok(!path.is_empty() && std::path::Path::new(&path).exists());
        if g.get_path_input().is_empty() { g.set_path_input(ss(path.clone())); }
        g.set_path(ss(path));
    }
    g.set_mods(model(s.mods.iter().map(|m| BethMod { id: ss(m.id.clone()), name: ss(m.name.clone()), file: ss(m.filename.clone()), provider: ss(m.provider.to_uppercase()), enabled: m.is_enabled, priority: m.load_priority }).collect()));
    g.set_plugins(model(s.plugins.iter().enumerate().map(|(i, p)| BethPlugin { name: ss(p.filename.clone()), active: p.is_active, idx: i as i32 }).collect()));
    g.set_conflicts(model(s.conflicts.iter().map(|c| BethConflict {
        path: ss(c.relative_path.clone()),
        mods: model(c.conflicting_mods.iter().map(|m| BethConflictMod { id: ss(m.mod_id.clone()), name: ss(m.mod_name.clone()), winner: m.mod_id == c.current_winner_mod_id }).collect()),
    }).collect()));
    a.global::<Modding>().set_beth_profiles(if s.profile.is_some() { 1 } else { 0 });
}

fn settings_path() -> std::path::PathBuf { dirs::data_local_dir().unwrap_or_default().join("loom/settings.json") }

fn wire_beth(app: &AppWindow) {
    let g = app.global::<Beth>();
    g.on_select_game(|i| { bs().game = i as usize; with_app(move |a| { let g = a.global::<Beth>(); g.set_game(i); g.set_path_input("".into()); g.set_tab(0); }); beth_load(); });
    g.on_load_tab(|_| beth_load());
    let w = app.as_weak();
    g.on_create_profile(move || {
        let Some(a) = w.upgrade() else { return };
        let g = a.global::<Beth>();
        let name = g.get_new_name().trim().to_string();
        let path = g.get_new_path().trim().to_string();
        if name.is_empty() { return; }
        let game = bs().game;
        let det = if path.is_empty() { adapter(game).auto_detect_game_directory().map(|p| p.to_string_lossy().to_string()) } else { Some(path) };
        let rec = db::GameProfileRecord { id: uuid::Uuid::new_v4().to_string(), game_id: GAME_IDS[game].into(), name: name.clone(), game_version: "latest".into(), modloader: None, deployment_path: det, created_at: now_secs() };
        let id = rec.id.clone();
        match db::open_db().map_err(|e| e.to_string()).and_then(|c| db::insert_profile(&c, &rec).map_err(|e| e.to_string())) {
            Ok(_) => { bs().sel.insert(game, id); g.set_create_open(false); g.set_new_name("".into()); g.set_new_path("".into()); g.set_path_input("".into()); toast(format!("Profil « {name} » créé"), 1); beth_load(); }
            Err(e) => toast(e, 2),
        }
    });
    let w = app.as_weak();
    g.on_select_profile(move |i| {
        let id = { let s = bs(); s.profiles.get(i as usize).map(|p| p.id.clone()) };
        if let Some(id) = id { let game = bs().game; bs().sel.insert(game, id); if let Some(a) = w.upgrade() { a.global::<Beth>().set_path_input("".into()); } beth_load(); }
    });
    g.on_delete_profile(|| {
        let (game, p) = { let s = bs(); (s.game, s.profile.clone()) };
        let Some(p) = p else { return };
        let r = adapter(game).undeploy_profile(&p.id).map(|_| ()).ok();
        let _ = r;
        match db::open_db().map_err(|e| e.to_string()).and_then(|c| db::delete_profile(&c, &p.id).map_err(|e| e.to_string())) {
            Ok(_) => { bs().sel.remove(&game); toast(format!("Profil « {} » supprimé", p.name), 1); beth_load(); }
            Err(e) => toast(e, 2),
        }
    });
    g.on_launch(|| {
        let (game, pid) = { let s = bs(); (s.game, s.profile.as_ref().map(|p| p.id.clone())) };
        let steam_id = ["steam-489830", "steam-377160", "steam-22330"][game.min(2)].to_string();
        with_app(|a| a.global::<Beth>().set_launching(true));
        ctx().rt.spawn(async move {
            // Comme le Vue : on déploie le profil (liens symboliques à jour) puis on lance le jeu Steam
            if let Some(pid) = pid {
                let r = tokio::task::spawn_blocking(move || adapter(game).deploy_profile(&pid)).await.map_err(|e| e.to_string()).and_then(|r| r);
                if let Err(e) = r { toast(format!("Déploiement : {e}"), 2); }
            }
            crate::do_launch(steam_id);
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            with_app(|a| a.global::<Beth>().set_launching(false));
        });
    });
    g.on_copy_skse(|| {
        let cmd = ["echo \"%command%\" | sed \"s/SkyrimSE.exe/skse64_loader.exe/\" | sh", "echo \"%command%\" | sed \"s/Fallout4.exe/f4se_loader.exe/\" | sh", "echo \"%command%\" | sed \"s/Oblivion.exe/obse_loader.exe/\" | sh"][bs().game.min(2)];
        if crate::accounts::copy_to_clipboard(cmd) { toast("Commande copiée", 1) } else { toast("Aucun utilitaire de presse-papiers (wl-copy / xclip)", 2) }
    });
    g.on_mod_toggle(|id| {
        let (pid, cur) = { let s = bs(); (s.profile.as_ref().map(|p| p.id.clone()), s.mods.iter().find(|m| m.id == id.as_str()).map(|m| m.is_enabled)) };
        if let (Some(pid), Some(cur)) = (pid, cur) { if let Ok(c) = db::open_db() { let _ = db::toggle_profile_mod(&c, &pid, &id, !cur); } beth_load(); }
    });
    g.on_mod_delete(|id| {
        // Le verrou doit être relâché avant beth_load() (qui le reprend) : sinon l'app se fige
        let pid = bs().profile.as_ref().map(|p| p.id.clone());
        if let Some(pid) = pid {
            if let Ok(c) = db::open_db() { let _ = db::delete_profile_mod(&c, &pid, &id); }
            beth_load();
        }
    });
    g.on_mod_move(|id, dir| {
        let (pid, mods) = { let s = bs(); (s.profile.as_ref().map(|p| p.id.clone()), s.mods.clone()) };
        let Some(pid) = pid else { return };
        let Some(pos) = mods.iter().position(|m| m.id == id.as_str()) else { return };
        let other = pos as i32 + dir;
        if other < 0 || other as usize >= mods.len() { return; }
        if let Ok(c) = db::open_db() {
            let (a, b) = (&mods[pos], &mods[other as usize]);
            let _ = db::update_mod_priority(&c, &pid, &a.id, b.load_priority);
            let _ = db::update_mod_priority(&c, &pid, &b.id, a.load_priority);
        }
        beth_load();
    });
    g.on_plugin_toggle(|name| {
        let (pid, cur) = { let s = bs(); (s.profile.as_ref().map(|p| p.id.clone()), s.plugins.iter().find(|p| p.filename == name.as_str()).map(|p| p.is_active)) };
        if let (Some(pid), Some(cur)) = (pid, cur) { if let Ok(c) = db::open_db() { let _ = db::toggle_bethesda_plugin(&c, &pid, &name, !cur); } beth_load(); }
    });
    g.on_plugin_move(|idx, dir| {
        let (pid, mut names) = { let s = bs(); (s.profile.as_ref().map(|p| p.id.clone()), s.plugins.iter().map(|p| p.filename.clone()).collect::<Vec<_>>()) };
        let Some(pid) = pid else { return };
        let (i, j) = (idx as usize, idx + dir);
        if j < 0 || j as usize >= names.len() { return; }
        names.swap(i, j as usize);
        if let Ok(c) = db::open_db() { let _ = db::update_plugin_load_order(&c, &pid, &names); }
        beth_load();
    });
    g.on_scan_conflicts(|| {
        let (game, pid) = { let s = bs(); (s.game, s.profile.as_ref().map(|p| p.id.clone())) };
        let Some(pid) = pid else { return };
        ctx().rt.spawn(async move {
            let r = tokio::task::spawn_blocking(move || { let dir = adapter(game).get_staging_directory(&pid); modding::conflicts::scan_and_resolve_conflicts(&pid, &dir) }).await.map_err(|e| e.to_string()).and_then(|r| r);
            match r { Ok(c) => bs().conflicts = c, Err(e) => toast(format!("Scan des conflits : {e}"), 2) }
            crate::request_refresh();
        });
    });
    g.on_set_winner(|ci, mod_id| {
        let (pid, path) = { let s = bs(); (s.profile.as_ref().map(|p| p.id.clone()), s.conflicts.get(ci as usize).map(|c| c.relative_path.clone())) };
        if let (Some(pid), Some(path)) = (pid, path) {
            if let Ok(c) = db::open_db() { let _ = db::set_file_conflict_rule(&c, &db::FileConflictRuleRecord { profile_id: pid, relative_path: path, winning_mod_id: mod_id.to_string() }); }
            { let mut s = bs(); if let Some(c) = s.conflicts.get_mut(ci as usize) { c.current_winner_mod_id = mod_id.to_string(); } }
            crate::request_refresh();
        }
    });
    g.on_deploy(|| {
        let (game, pid) = { let s = bs(); (s.game, s.profile.as_ref().map(|p| p.id.clone())) };
        let Some(pid) = pid else { return };
        with_app(|a| a.global::<Beth>().set_busy(true));
        ctx().rt.spawn(async move {
            let r = tokio::task::spawn_blocking(move || adapter(game).deploy_profile(&pid)).await.map_err(|e| e.to_string()).and_then(|r| r);
            with_app(move |a| { a.global::<Beth>().set_busy(false); match r { Ok(_) => toast("Profil déployé (liens symboliques à jour)", 1), Err(e) => toast(format!("Déploiement : {e}"), 2) } });
            beth_load();
        });
    });
    let w = app.as_weak();
    g.on_pick_path(move || {
        let Some(a) = w.upgrade() else { return };
        let cur = a.global::<Beth>().get_path_input().to_string();
        ctx().rt.spawn(async move {
            if let Some(p) = tokio::task::spawn_blocking(move || crate::settings::pick_directory("Sélectionner le dossier du jeu", &cur)).await.ok().flatten() {
                with_app(move |a| a.global::<Beth>().set_path_input(ss(p)));
            }
        });
    });
    let w = app.as_weak();
    g.on_save_path(move || {
        let Some(a) = w.upgrade() else { return };
        let path = a.global::<Beth>().get_path_input().to_string();
        let cur = bs().profile.clone();
        if let Some(mut p) = cur {
            p.deployment_path = Some(path);
            match db::open_db().map_err(|e| e.to_string()).and_then(|c| db::insert_profile(&c, &p).map_err(|e| e.to_string())) { Ok(_) => { toast("Dossier du jeu enregistré", 1); beth_load(); } Err(e) => toast(e, 2) }
        }
    });
    g.on_install_local(|| {
        let (game, pid) = { let s = bs(); (s.game, s.profile.as_ref().map(|p| p.id.clone())) };
        let Some(pid) = pid else { toast("Créez d'abord un profil pour ce jeu", 2); return };
        with_app(|a| a.global::<Beth>().set_busy(true));
        ctx().rt.spawn(async move {
            let picked = tokio::task::spawn_blocking(|| crate::settings::pick_file("Choisir une archive de mod", "*.zip *.7z *.rar")).await.ok().flatten();
            match picked {
                Some(path) => {
                    toast("Extraction et installation du mod…", 0);
                    match crate::nxm::install_local(GAME_IDS[game], &pid, std::path::PathBuf::from(path)).await {
                        Ok(name) => toast(format!("« {name} » installé et déployé"), 1),
                        Err(e) => toast(format!("Installation impossible : {e}"), 2),
                    }
                }
                None => toast("Aucun fichier sélectionné (zenity / kdialog requis)", 0),
            }
            with_app(|a| a.global::<Beth>().set_busy(false));
            beth_load();
        });
    });
    g.on_register_nxm(|| match crate::nxm::register_handler(true) { Ok(_) => toast("Liens nxm:// associés à Loom natif", 1), Err(e) => toast(e, 2) });
    let w = app.as_weak();
    g.on_save_nexus(move || {
        let Some(a) = w.upgrade() else { return };
        let key = a.global::<Beth>().get_nexus_key().to_string();
        let mut v: serde_json::Value = std::fs::read_to_string(settings_path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(serde_json::json!({}));
        v["nexusApiKey"] = serde_json::Value::String(key.trim().to_string());
        match std::fs::write(settings_path(), serde_json::to_string_pretty(&v).unwrap()) { Ok(_) => { bs().nexus = !key.trim().is_empty(); toast("Clé API Nexus Mods enregistrée", 1); crate::request_refresh(); } Err(e) => toast(e.to_string(), 2) }
    });
}

// =============================================================== init

pub fn apply_all(a: &AppWindow) { mc_apply(a); wow_apply(a); beth_apply(a); }

pub fn wire(app: &AppWindow) {
    let _ = MC.set(Mutex::new(McState::default()));
    let _ = WOW.set(Mutex::new(WowState::default()));
    let _ = BETH.set(Mutex::new(BethState::default()));
    wire_mc(app);
    wire_wow(app);
    wire_beth(app);
    let g = app.global::<Modding>();
    let w = app.as_weak();
    g.on_open(move |s| { if let Some(a) = w.upgrade() { a.global::<Modding>().set_screen(s); } });
    let w = app.as_weak();
    g.on_back(move || { if let Some(a) = w.upgrade() { a.global::<Modding>().set_screen(0); } });
    g.on_launch_active_mc(|| {
        let id = { let s = mc(); s.instances.iter().max_by_key(|i| i.last_played.unwrap_or(0)).map(|i| i.id.clone()) };
        if let Some(id) = id { mc_launch(id); }
    });
    // Chargement initial des données (légères)
    mc_reload(); wow_load_instances();
    if !crate::fixture::enabled() { mc_account(); mc_versions(); }
    bs().nexus = std::fs::read_to_string(settings_path()).ok().and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()).and_then(|v| v["nexusApiKey"].as_str().map(|k| !k.trim().is_empty())).unwrap_or(false);
    beth_load();
}
