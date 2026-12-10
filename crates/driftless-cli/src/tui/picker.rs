//! Folder browser listing only folders and media files (or only folders, for the output).
//! Typing narrows the list; Enter opens a folder or picks a file; a click does the same.

use ratatui::crossterm::event::{KeyCode, KeyEvent};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    Target,
    Donor,
    OutputFolder,
    /// Folders mode: the target folder, a donor folder, the output folder.
    TargetFolder,
    DonorFolder,
    BatchOutFolder,
    /// Where `Targets` and `Donors` are created.
    LayoutParent,
}

pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub dir: bool,
    /// Size in bytes (files only).
    pub size: u64,
}

pub struct Picker {
    pub purpose: Purpose,
    pub dir: PathBuf,
    pub entries: Vec<Entry>,
    pub filter: String,
    /// Index into `shown()`.
    sel: usize,
    /// First shown row (kept by the wheel).
    scroll: usize,
    pub error: Option<String>,
}

pub enum Outcome {
    Open,
    Cancel,
    Chosen(PathBuf),
}

impl Picker {
    pub fn new(purpose: Purpose, dir: PathBuf) -> Self {
        let mut p = Picker { purpose, dir, entries: vec![], filter: String::new(), sel: 0, scroll: 0, error: None };
        p.load();
        p
    }

    pub fn title(&self) -> &'static str {
        match self.purpose {
            Purpose::Target => "Choose the target (the release whose picture you keep)",
            Purpose::Donor => "Choose a donor (a release with the dub or subtitles)",
            Purpose::OutputFolder | Purpose::BatchOutFolder => "Choose the output folder",
            Purpose::TargetFolder => "Choose the target folder (the releases whose picture you keep)",
            Purpose::DonorFolder => "Choose a donor folder (the releases with the dub)",
            Purpose::LayoutParent => "Choose where to create Targets, Donors and Output",
        }
    }

    fn folders_only(&self) -> bool {
        matches!(
            self.purpose,
            Purpose::OutputFolder
                | Purpose::TargetFolder
                | Purpose::DonorFolder
                | Purpose::BatchOutFolder
                | Purpose::LayoutParent
        )
    }

    fn load(&mut self) {
        self.entries.clear();
        self.error = None;
        self.filter.clear();
        self.sel = 0;
        self.scroll = 0;
        if self.folders_only() {
            self.entries.push(Entry {
                name: "[ use this folder ]".into(),
                path: self.dir.clone(),
                dir: false,
                size: 0,
            });
        }
        if let Some(parent) = self.dir.parent() {
            self.entries.push(Entry { name: "..".into(), path: parent.to_path_buf(), dir: true, size: 0 });
        }
        match std::fs::read_dir(&self.dir) {
            Ok(rd) => {
                let mut items: Vec<Entry> = rd
                    .filter_map(|e| e.ok())
                    .filter_map(|e| {
                        let path = e.path();
                        let name = e.file_name().to_string_lossy().into_owned();
                        if name.starts_with('.') {
                            return None;
                        }
                        let meta = std::fs::metadata(&path).ok()?;
                        if meta.is_dir() {
                            Some(Entry { name, path, dir: true, size: 0 })
                        } else if !self.folders_only() && is_media(&path) {
                            Some(Entry { name, path, dir: false, size: meta.len() })
                        } else {
                            None
                        }
                    })
                    .collect();
                items.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
                self.entries.extend(items);
            }
            Err(e) => self.error = Some(e.to_string()),
        }
    }

    /// Entries matching the filter (all when it is empty).
    pub fn shown(&self) -> Vec<&Entry> {
        let f = self.filter.to_lowercase();
        self.entries.iter().filter(|e| f.is_empty() || e.name.to_lowercase().contains(&f)).collect()
    }

    pub fn selected(&self) -> usize {
        self.sel.min(self.shown().len().saturating_sub(1))
    }

    /// First row to show in `rows` lines: the wheel's position, moved to keep the selection visible.
    pub fn top(&self, rows: usize) -> usize {
        let sel = self.selected();
        let mut top = self.scroll.min(self.shown().len().saturating_sub(rows));
        if sel < top {
            top = sel;
        } else if rows > 0 && sel >= top + rows {
            top = sel + 1 - rows;
        }
        top
    }

    pub fn scroll(&mut self, by: isize) {
        let n = self.shown().len();
        self.scroll = (self.scroll as isize + by).clamp(0, n.saturating_sub(1) as isize) as usize;
        self.sel = self.sel.clamp(self.scroll, n.saturating_sub(1).max(self.scroll));
    }

    fn open(&mut self, k: usize) -> Outcome {
        let Some(e) = self.shown().get(k).map(|e| (e.dir, e.path.clone())) else { return Outcome::Open };
        if e.0 {
            self.dir = e.1;
            self.load();
            Outcome::Open
        } else {
            Outcome::Chosen(e.1)
        }
    }

    pub fn click(&mut self, k: usize) -> Outcome {
        self.sel = k;
        self.open(k)
    }

    pub fn key(&mut self, k: KeyEvent) -> Outcome {
        let n = self.shown().len().max(1);
        let i = self.selected();
        match k.code {
            KeyCode::Esc => {
                if self.filter.is_empty() {
                    return Outcome::Cancel;
                }
                self.filter.clear();
                self.sel = 0;
            }
            KeyCode::Down => self.sel = (i + 1) % n,
            KeyCode::Up => self.sel = (i + n - 1) % n,
            KeyCode::PageDown => self.sel = (i + 15).min(n - 1),
            KeyCode::PageUp => self.sel = i.saturating_sub(15),
            KeyCode::Home => self.sel = 0,
            KeyCode::End => self.sel = n - 1,
            KeyCode::Backspace if !self.filter.is_empty() => {
                self.filter.pop();
                self.sel = 0;
            }
            KeyCode::Backspace | KeyCode::Left => {
                if let Some(p) = self.dir.parent() {
                    self.dir = p.to_path_buf();
                    self.load();
                }
            }
            KeyCode::Enter | KeyCode::Right => return self.open(i),
            KeyCode::Char(c) => {
                self.filter.push(c);
                self.sel = 0;
            }
            _ => {}
        }
        Outcome::Open
    }
}

fn is_media(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| driftless_core::probe::MEDIA_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

pub fn human_size(b: u64) -> String {
    let gb = b as f64 / 1e9;
    if gb >= 1.0 { format!("{gb:.1} GB") } else { format!("{:.0} MB", b as f64 / 1e6) }
}
