use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub enum WatchEvent {
    FilesChanged(Vec<PathBuf>),
    TreeChanged,
    MacrosChanged,
}

/// Manages a recursive FSEvents watcher on the active vault with debouncing.
/// Calls `ctx.request_repaint_of(viewport_id)` only when events actually arrive -> 0.0% idle CPU.
pub struct VaultWatcher {
    _watcher: RecommendedWatcher,
    rx: Receiver<WatchEvent>,
}

impl VaultWatcher {
    pub fn start(
        vault_root: &Path,
        ctx: egui::Context,
        viewport_id: egui::ViewportId,
    ) -> notify::Result<Self> {
        let (raw_tx, raw_rx): (Sender<Event>, Receiver<Event>) = mpsc::channel();
        let (out_tx, out_rx): (Sender<WatchEvent>, Receiver<WatchEvent>) = mpsc::channel();

        let mut watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
            if let Ok(event) = res {
                let _ = raw_tx.send(event);
            }
        })?;

        watcher.watch(vault_root, RecursiveMode::Recursive)?;

        let root_owned = vault_root.to_path_buf();
        thread::Builder::new()
            .name("vault-watcher".into())
            .spawn(move || {
                let debounce = Duration::from_millis(80);
                let mut changed_files: HashSet<PathBuf> = HashSet::new();
                let mut tree_changed = false;
                let mut macros_changed = false;
                let mut deadline: Option<Instant> = None;

                loop {
                    let event_opt = if let Some(dl) = deadline {
                        let wait = dl.saturating_duration_since(Instant::now());
                        match raw_rx.recv_timeout(wait) {
                            Ok(ev) => Some(ev),
                            Err(mpsc::RecvTimeoutError::Timeout) => {
                                let mut woke = false;
                                if macros_changed {
                                    let _ = out_tx.send(WatchEvent::MacrosChanged);
                                    macros_changed = false;
                                    woke = true;
                                }
                                if !changed_files.is_empty() {
                                    let files: Vec<PathBuf> = changed_files.drain().collect();
                                    let _ = out_tx.send(WatchEvent::FilesChanged(files));
                                    woke = true;
                                }
                                if tree_changed {
                                    let _ = out_tx.send(WatchEvent::TreeChanged);
                                    tree_changed = false;
                                    woke = true;
                                }
                                if woke {
                                    ctx.request_repaint_of(viewport_id);
                                }
                                deadline = None;
                                continue;
                            }
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        }
                    } else {
                        match raw_rx.recv() {
                            Ok(ev) => Some(ev),
                            Err(_) => break,
                        }
                    };

                    if let Some(event) = event_opt {
                        let is_relevant = matches!(
                            event.kind,
                            EventKind::Modify(_) | EventKind::Create(_) | EventKind::Remove(_)
                        );
                        if !is_relevant {
                            continue;
                        }

                        let mut hit = false;
                        for path in &event.paths {
                            if is_macros_file(&root_owned, path) {
                                macros_changed = true;
                                hit = true;
                                continue;
                            }
                            if should_ignore_path(&root_owned, path) {
                                continue;
                            }
                            match event.kind {
                                EventKind::Create(_) | EventKind::Remove(_) => {
                                    tree_changed = true;
                                    changed_files.insert(path.clone());
                                    hit = true;
                                }
                                EventKind::Modify(modify_kind) => {
                                    use notify::event::ModifyKind;
                                    if matches!(modify_kind, ModifyKind::Name(_)) {
                                        tree_changed = true;
                                    }
                                    changed_files.insert(path.clone());
                                    hit = true;
                                }
                                _ => {}
                            }
                        }

                        if hit {
                            deadline = Some(Instant::now() + debounce);
                        }
                    }
                }
            })
            .expect("failed to spawn vault-watcher thread");

        Ok(Self {
            _watcher: watcher,
            rx: out_rx,
        })
    }

    pub fn try_recv(&self) -> Option<WatchEvent> {
        self.rx.try_recv().ok()
    }
}

fn is_macros_file(root: &Path, path: &Path) -> bool {
    let rel = path.strip_prefix(root).unwrap_or(path);
    rel == Path::new(".obsidian-rs/macros.tex")
}

fn should_ignore_path(root: &Path, path: &Path) -> bool {
    let rel = path.strip_prefix(root).unwrap_or(path);
    for comp in rel.components() {
        let s = comp.as_os_str().to_string_lossy();
        if s == ".git" || s == ".obsidian" || s == ".obsidian-rs" || s == "node_modules" || s == "target" || s == ".DS_Store" {
            return true;
        }
    }
    false
}
