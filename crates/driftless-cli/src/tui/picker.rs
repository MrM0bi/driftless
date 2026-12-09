//! Folder browser listing only folders and media files. For the output field it picks a folder.

use super::Field;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::widgets::ListState;
use std::path::{Path, PathBuf};

const MEDIA: &[&str] = &[
    "mkv", "mp4", "m4v", "mov", "avi", "ts", "m2ts", "mts", "webm", "vob", "mpg", "mpeg", "wmv", "mka", "m4a", "mp3",
    "aac", "ac3", "eac3", "ec3", "dts", "thd", "flac", "wav", "opus", "ogg", "mp2",
];

pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub dir: bool,
    /// Size in bytes (files only).
    pub size: u64,
}

pub struct Picker {
    pub field: Field,
    pub dir: PathBuf,
    pub entries: Vec<Entry>,
    pub state: ListState,
    pub error: Option<String>,
}

pub enum Outcome {
    Open,
    Cancel,
    Chosen(PathBuf),
}

impl Picker {
    pub fn new(field: Field, dir: PathBuf) -> Self {
        let mut p = Picker { field, dir, entries: vec![], state: ListState::default(), error: None };
        p.load();
        p
    }

    pub fn folders_only(&self) -> bool {
        self.field == Field::Output
    }

    fn load(&mut self) {
        self.entries.clear();
        self.error = None;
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
        self.state.select(Some(0));
    }

    pub fn key(&mut self, k: KeyEvent) -> Outcome {
        let n = self.entries.len().max(1);
        let i = self.state.selected().unwrap_or(0);
        match k.code {
            KeyCode::Esc => return Outcome::Cancel,
            KeyCode::Down | KeyCode::Char('j') => self.state.select(Some((i + 1) % n)),
            KeyCode::Up | KeyCode::Char('k') => self.state.select(Some((i + n - 1) % n)),
            KeyCode::PageDown => self.state.select(Some((i + 15).min(n - 1))),
            KeyCode::PageUp => self.state.select(Some(i.saturating_sub(15))),
            KeyCode::Home => self.state.select(Some(0)),
            KeyCode::End => self.state.select(Some(n - 1)),
            KeyCode::Backspace | KeyCode::Left => {
                if let Some(p) = self.dir.parent() {
                    self.dir = p.to_path_buf();
                    self.load();
                }
            }
            KeyCode::Enter | KeyCode::Right => {
                if let Some(e) = self.entries.get(i) {
                    if e.dir {
                        self.dir = e.path.clone();
                        self.load();
                    } else {
                        return Outcome::Chosen(e.path.clone());
                    }
                }
            }
            _ => {}
        }
        Outcome::Open
    }
}

fn is_media(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| MEDIA.contains(&e.to_ascii_lowercase().as_str()))
}

pub fn human_size(b: u64) -> String {
    let gb = b as f64 / 1e9;
    if gb >= 1.0 { format!("{gb:.1} GB") } else { format!("{:.0} MB", b as f64 / 1e6) }
}
