//! OS-native filesystem watcher (`notify`) for instant `.dmk` and `config/kiseki.toml` hot-reload.
//!
//! Uses kernel-pushed events (`ReadDirectoryChangesW` on Windows, `inotify` on Linux, `FSEvents`
//! on macOS) with zero polling overhead and a short per-path debounce to absorb IDE atomic saves.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

const DEBOUNCE_WINDOW: Duration = Duration::from_millis(80);

struct ActiveWatcher {
    _watcher: RecommendedWatcher,
}

fn watcher_state() -> &'static Mutex<Option<ActiveWatcher>> {
    static STATE: OnceLock<Mutex<Option<ActiveWatcher>>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(None))
}

fn pending_messages() -> &'static Mutex<Vec<String>> {
    static MSGS: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
    MSGS.get_or_init(|| Mutex::new(Vec::new()))
}

fn push_message(msg: String) {
    if let Ok(mut q) = pending_messages().lock() {
        if q.len() < 32 {
            q.push(msg);
        }
    }
}

/// Pops the oldest pending watch notification message, or returns `None` when idle.
pub fn pop_watch_message() -> Option<String> {
    let mut q = pending_messages().lock().ok()?;
    if q.is_empty() {
        None
    } else {
        Some(q.remove(0))
    }
}

/// Returns `true` if the OS-native file watcher is currently active.
pub fn is_watching() -> bool {
    watcher_state()
        .lock()
        .ok()
        .map(|g| g.is_some())
        .unwrap_or(false)
}

/// Stops the active OS-native file watcher if running. Returns `true` if it was active.
pub fn stop_watch() -> bool {
    let Ok(mut guard) = watcher_state().lock() else {
        return false;
    };
    guard.take().is_some()
}

/// Starts (or restarts) the OS-native file watcher on `datapacks_dir` and `config/`.
pub fn start_watch(datapacks_dir: &str) -> Result<String, String> {
    let dp_path = PathBuf::from(datapacks_dir);
    let cfg_path = crate::config::default_server_config_path();
    let cfg_dir = cfg_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("config"));

    let debounce = Mutex::new(HashMap::<PathBuf, Instant>::new());
    let dp_watch_root = dp_path.clone();

    let mut watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
        let Ok(event) = res else {
            return;
        };
        if !matches!(
            event.kind,
            EventKind::Modify(_) | EventKind::Create(_) | EventKind::Any
        ) {
            return;
        }
        let now = Instant::now();
        for path in event.paths {
            let is_dmk = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("dmk"))
                .unwrap_or(false);
            let is_cfg = path
                .file_name()
                .and_then(|f| f.to_str())
                .map(|f| {
                    f.eq_ignore_ascii_case("kiseki-server.toml")
                        || f.eq_ignore_ascii_case("kiseki-client.toml")
                })
                .unwrap_or(false);
            if !is_dmk && !is_cfg {
                continue;
            }
            if let Ok(mut map) = debounce.lock() {
                if let Some(&prev) = map.get(&path)
                    && now.duration_since(prev) < DEBOUNCE_WINDOW
                {
                    continue;
                }
                map.insert(path.clone(), now);
            }
            if is_cfg {
                let t0 = Instant::now();
                let _ = crate::reload_runtime_config();
                let ms = t0.elapsed().as_secs_f64() * 1000.0;
                let fname = path
                    .file_name()
                    .and_then(|f| f.to_str())
                    .unwrap_or("kiseki-server.toml");
                push_message(format!(
                    "\u{00a7}b\u{21bb} \u{00a7}fAuto-reloaded \u{00a7}bconfig/{fname} \u{00a7}7({ms:.1}ms)"
                ));
            } else if is_dmk {
                handle_dmk_change(&path, &dp_watch_root);
            }
        }
    })
    .map_err(|e| format!("failed to initialize OS file watcher: {e}"))?;

    let mut watched_labels = Vec::new();
    if dp_path.exists() {
        watcher
            .watch(&dp_path, RecursiveMode::Recursive)
            .map_err(|e| format!("failed to watch datapacks dir: {e}"))?;
        watched_labels.push("datapacks/*.dmk");
    }
    if cfg_dir.exists() {
        let _ = watcher.watch(&cfg_dir, RecursiveMode::NonRecursive);
        watched_labels.push("config/kiseki-{server,client}.toml");
    }

    let Ok(mut guard) = watcher_state().lock() else {
        return Err("watcher lock poisoned".to_string());
    };
    *guard = Some(ActiveWatcher { _watcher: watcher });

    let summary = if watched_labels.is_empty() {
        "no watchable dirs found".to_string()
    } else {
        watched_labels.join(" + ")
    };
    Ok(summary)
}

/// Extracts `namespace:stem` from `.../data/<namespace>/kiseki/patterns/<stem>.dmk`.
fn extract_pattern_id(path: &Path) -> Option<String> {
    let comps: Vec<&str> = path
        .components()
        .filter_map(|c| c.as_os_str().to_str())
        .collect();
    for i in 0..comps.len() {
        if comps[i] == "data"
            && i + 4 < comps.len()
            && comps[i + 2] == "kiseki"
            && comps[i + 3] == "patterns"
        {
            let ns = comps[i + 1];
            let tail = comps[i + 4..].join("/");
            let stem = tail
                .strip_suffix(".dmk")
                .or_else(|| tail.strip_suffix(".DMK"))
                .unwrap_or(&tail);
            return Some(format!("{ns}:{stem}"));
        }
    }
    None
}

fn handle_dmk_change(path: &Path, dp_root: &Path) {
    // Reload any `kiseki/lib/*.dmk` libraries under `dp_root` into a fresh resolver snapshot so
    // hot-reloaded patterns resolve `use ... from "../lib/..."` seamlessly.
    let Some(pattern_id) = extract_pattern_id(path) else {
        return;
    };
    let Ok(source) = fs::read_to_string(path) else {
        return;
    };
    let (ns, stem) = pattern_id.split_once(':').unwrap_or(("kiseki", &pattern_id));
    let module_key = format!("{ns}/kiseki/patterns/{stem}.dmk");
    let mut resolver = kiseki_mc_core::MemoryModuleResolver::new();
    let lib_dir = dp_root.join("data").join(ns).join("kiseki").join("lib");
    collect_dmk_tree(&lib_dir, &format!("{ns}/kiseki/lib"), &mut resolver);
    resolver.insert(module_key.clone(), source.clone());
    let t0 = Instant::now();
    match crate::register_named_dmk_spell_with_resolver(
        &pattern_id,
        &source,
        &module_key,
        std::sync::Arc::new(resolver),
    ) {
        Ok((_, count)) => {
            let ms = t0.elapsed().as_secs_f64() * 1000.0;
            push_message(format!(
                "\u{00a7}b\u{21bb} \u{00a7}fAuto-reloaded \u{00a7}b{pattern_id} \u{00a7}8\u{2502} \u{00a7}7{count} units \u{00b7} {ms:.1}ms"
            ));
        }
        Err(err) => {
            push_message(format!(
                "\u{00a7}c\u{2716} \u{00a7}fReload failed \u{00a7}b{pattern_id} \u{00a7}8\u{2502} \u{00a7}7{err}"
            ));
        }
    }
}

fn collect_dmk_tree(
    dir: &Path,
    prefix: &str,
    resolver: &mut kiseki_mc_core::MemoryModuleResolver,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if p.is_dir() {
            collect_dmk_tree(&p, &format!("{prefix}/{name}"), resolver);
        } else if name.to_ascii_lowercase().ends_with(".dmk")
            && let Ok(text) = fs::read_to_string(&p)
        {
            resolver.insert(format!("{prefix}/{name}"), text);
        }
    }
}
