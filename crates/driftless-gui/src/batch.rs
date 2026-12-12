//! Batch mode: pair a target folder with donor folders (by episode or title) and run the pairs as a
//! queue, like `driftless batch`. Laid out like single mode: the left panel holds the folders (before
//! any, the layout the batch expects), the options and the run button; where single mode has the
//! player and the timeline, the queue is a table with one column per donor folder, and a muxed pair
//! shows its drift before and after and opens its drift graph under it.

use crate::app::{App, MUXERS, Phase};
use crate::theme::{self, icon};
use driftless_core::batch::{Match, Outcome, Status};
use driftless_core::report::name;
use driftless_core::session::{self, BatchRow, CODECS, Drift};
use eframe::egui::{self, Align, Align2, Color32, FontId, Layout, Pos2, Rect, RichText, Sense, Stroke, pos2, vec2};
use std::path::{Path, PathBuf};

fn pick_folder(dir: Option<&Path>) -> Option<PathBuf> {
    let mut d = rfd::FileDialog::new();
    if let Some(dir) = dir {
        d = d.set_directory(dir);
    }
    d.pick_folder()
}

/// Outside Windows a path field next to the folder dialog (desktops without a dialog portal).
#[cfg(not(windows))]
fn path_field(ui: &mut egui::Ui, id: &str) -> Option<PathBuf> {
    let id = ui.id().with(id);
    let mut s: String = ui.data_mut(|d| d.get_temp(id).unwrap_or_default());
    let r = ui.add(
        egui::TextEdit::singleline(&mut s)
            .vertical_align(Align::Center)
            .hint_text(theme::hint("or type a path and press Enter"))
            .desired_width(260.0),
    );
    let mut out = None;
    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !s.trim().is_empty() {
        out = Some(PathBuf::from(s.trim()));
        s.clear();
    }
    ui.data_mut(|d| d.insert_temp(id, s));
    out
}

/// `12 media files` for folder `k` (0: the target folder) as last read, and for the target folder
/// the earlier outputs left out.
fn media_count(app: &App, k: usize) -> String {
    let mut s = match app.folders.files.get(k) {
        Some(1) => "1 file".to_string(),
        Some(n) => format!("{n} files"),
        None => String::new(),
    };
    let out = app.folders.outputs_left_out;
    if k == 0 && out > 0 {
        s.push_str(&format!(" · {out} earlier output{} left out", if out == 1 { "" } else { "s" }));
    }
    s
}

/// The role label of a setup chip: dot and small capitals.
fn role(ui: &mut egui::Ui, text: &str, color: Color32) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let (r, _) = ui.allocate_exact_size(vec2(6.0, 12.0), Sense::hover());
        ui.painter().circle_filled(r.center(), 3.0, color);
        ui.label(RichText::new(text.to_uppercase()).size(10.5).strong().color(color).extra_letter_spacing(0.7));
    });
}

/// A folder in the setup bar: role, name, file count (the full path on hover); true on remove.
fn folder_chip(ui: &mut egui::Ui, label: &str, color: Color32, dir: &Path, note: &str, enabled: bool) -> bool {
    let mut remove = false;
    egui::Frame::new()
        .fill(theme::RAISED)
        .stroke(Stroke::new(1.0_f32, theme::LINE))
        .corner_radius(theme::CARD_RADIUS)
        .inner_margin(egui::Margin { left: 12, right: 6, top: 7, bottom: 8 })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    role(ui, label, color);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(name(dir)).strong()).on_hover_text(dir.display().to_string());
                        ui.label(RichText::new(note).size(12.0).color(theme::FAINT));
                    });
                });
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    ui.add_enabled_ui(enabled, |ui| {
                        remove = theme::icon_button(ui, vec2(22.0, 22.0), None, "Remove", icon::cross).clicked();
                    });
                });
            });
        });
    remove
}

/// Where the outputs go. "next to each target" is the default and said as plainly as a folder.
fn output_chip(ui: &mut egui::Ui, app: &mut App, busy: bool) {
    egui::Frame::new()
        .fill(theme::RAISED)
        .stroke(Stroke::new(1.0_f32, theme::LINE))
        .corner_radius(theme::CARD_RADIUS)
        .inner_margin(egui::Margin { left: 12, right: 8, top: 7, bottom: 8 })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                role(ui, "Output", theme::TEXT_2);
                ui.horizontal(|ui| {
                    match app.folders.out_dir.clone() {
                        Some(d) => {
                            ui.label(RichText::new(name(&d)).strong()).on_hover_text(d.display().to_string());
                        }
                        None => {
                            ui.label(RichText::new("next to each target").color(theme::TEXT_2));
                        }
                    }
                    ui.add_enabled_ui(!busy, |ui| {
                        if ui.small_button("Choose…").clicked() {
                            let start = app.folders.out_dir.clone().or(app.settings.last_dir.clone());
                            if let Some(d) = pick_folder(start.as_deref()) {
                                app.folders.out_dir = Some(d);
                            }
                        }
                        if app.folders.out_dir.is_some()
                            && ui.small_button("Reset").on_hover_text("Write next to each target").clicked()
                        {
                            app.folders.out_dir = None;
                        }
                    });
                });
            });
        });
}

/// The left panel in batch mode.
pub fn panel(ui: &mut egui::Ui, app: &mut App) {
    let busy = app.busy();
    ui.add_space(4.0);
    ui.label(RichText::new("Batch").size(19.0).strong());
    ui.add_space(2.0);
    ui.label(
        RichText::new(
            "Pairs each target with one file per donor folder and runs the pairs one after another. Targets \
             that already have the dub's language, or whose output exists, are skipped.",
        )
        .color(theme::MUTED),
    );
    ui.add_space(8.0);
    let Some(tdir) = app.folders.targets.clone() else {
        first_run(ui, app);
        return;
    };
    if folder_chip(ui, "Targets", theme::TEXT_2, &tdir, &media_count(app, 0), !busy) {
        app.remove_batch_targets();
        return;
    }
    ui.add_space(4.0);
    let mut remove = None;
    for (i, dir) in app.folders.donors.clone().iter().enumerate() {
        if folder_chip(ui, &format!("Donors D{}", i + 1), theme::donor(i), dir, &media_count(app, i + 1), !busy) {
            remove = Some(i);
        }
        ui.add_space(4.0);
    }
    if let Some(i) = remove {
        app.remove_batch_donors(i);
    }
    ui.add_enabled_ui(!busy, |ui| {
        let label =
            if app.folders.donors.is_empty() { "+ Add a donor folder (the dub)" } else { "+ Add a donor folder" };
        let b = egui::Button::new(RichText::new(label).color(theme::ACCENT))
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::new(1.0_f32, theme::LINE))
            .min_size(vec2(ui.available_width(), 34.0));
        if ui.add(b).on_hover_text("Or drop a folder onto the window").clicked() {
            if let Some(d) = pick_folder(app.settings.last_dir.as_deref()) {
                app.add_batch_donors(d);
            }
        }
        #[cfg(not(windows))]
        if let Some(d) = path_field(ui, "donor-path") {
            app.add_batch_donors(d);
        }
    });
    ui.add_space(4.0);
    output_chip(ui, app, busy);
    if let Some(e) = &app.folders.error {
        ui.label(RichText::new(e).color(theme::BAD));
    }

    ui.add_space(12.0);
    theme::section(ui, "Every pair");
    ui.add_enabled_ui(!busy, |ui| options(ui, app));

    ui.add_space(12.0);
    if app.phase == Phase::Batch {
        crate::steps::progress(ui, app);
        return;
    }
    let (waiting, done) = app.folders.counts();
    ui.horizontal(|ui| {
        let text = match (waiting, done) {
            (0, 0) => "nothing to run".to_string(),
            (w, 0) => format!("{w} pair{} waiting", if w == 1 { "" } else { "s" }),
            (w, d) => format!("{w} waiting · {d} done"),
        };
        ui.label(RichText::new(text).color(theme::MUTED));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if waiting > 0 {
                let label = if waiting == 1 { "Run 1 pair".to_string() } else { format!("Run {waiting} pairs") };
                if ui.add_enabled(app.can_run_batch(), theme::primary(&label)).clicked() {
                    app.start_batch();
                }
            }
            if ui.add(theme::secondary("Pair again")).on_hover_text("Read the folders again").clicked() {
                app.pair_folders();
            }
        });
    });
}

/// Audio format, muxer, threshold and gap filling for every pair.
fn options(ui: &mut egui::Ui, app: &mut App) {
    egui::Grid::new("batch-opts").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
        ui.label("Audio format").on_hover_text(
            "auto: copy the donor's packets when nothing is stretched, spliced or filled, else FLAC. \
             AAC, AC3, E-AC3 and Opus are lossy and much smaller.",
        );
        // `copy` is left out: it fails for every dub that must be stretched; auto copies the rest.
        let shown = if CODECS[app.settings.codec.min(CODECS.len() - 1)] == "copy" { 0 } else { app.settings.codec };
        egui::ComboBox::from_id_salt("batch-codec").selected_text(CODECS[shown.min(CODECS.len() - 1)]).show_ui(
            ui,
            |ui| {
                for (k, c) in CODECS.iter().enumerate().filter(|(_, c)| **c != "copy") {
                    ui.selectable_value(&mut app.s.settings.codec, k, *c);
                }
            },
        );
        ui.end_row();
        ui.label("Muxer").on_hover_text("auto: mkvmerge for Matroska targets when installed, else ffmpeg.");
        egui::ComboBox::from_id_salt("batch-muxer").selected_text(MUXERS[app.settings.muxer.min(2)]).show_ui(
            ui,
            |ui| {
                for (k, c) in MUXERS.iter().enumerate() {
                    ui.selectable_value(&mut app.s.settings.muxer, k, *c);
                }
            },
        );
        ui.end_row();
        ui.label("Verify within").on_hover_text("Passes when 90 % of the measurements are within this.");
        ui.add(egui::DragValue::new(&mut app.s.settings.threshold_ms).range(5.0..=500.0).suffix(" ms"));
        ui.end_row();
    });
    dub_names(ui, app);
    ui.checkbox(&mut app.s.settings.fill, "Fill stretches without dub with the original audio");
    ui.checkbox(&mut app.s.settings.keep_failed, "Keep outputs that fail verification (*.FAILED.mkv)");
}

/// Per donor folder: the language and title of the added dub (default: the track's own, else the
/// language guessed from the file name).
fn dub_names(ui: &mut egui::Ui, app: &mut App) {
    if app.folders.donors.is_empty() {
        return;
    }
    ui.add_space(8.0);
    egui::Grid::new("batch-names").num_columns(3).spacing([8.0, 8.0]).show(ui, |ui| {
        for i in 0..app.folders.donors.len() {
            ui.label(RichText::new(format!("D{} dub", i + 1)).color(theme::donor(i)))
                .on_hover_text("Language and title of the track added from this folder, for every pair");
            let n = app.folders.names(i);
            if let Some(code) =
                crate::steps::lang_combo(ui, ("batch-lang", i), n.language.as_deref(), Some("Automatic"))
            {
                app.s.folders.names_mut(i).language = Some(code);
            }
            let mut t = n.title.unwrap_or_default();
            let r = ui
                .add_sized(
                    [140.0, 24.0],
                    egui::TextEdit::singleline(&mut t)
                        .vertical_align(Align::Center)
                        .hint_text(theme::hint("automatic title")),
                )
                .on_hover_text("Track title shown by players; empty = the track's title or the language name");
            if r.changed() {
                app.s.folders.names_mut(i).title = Some(t);
            }
            ui.end_row();
        }
    });
}

/// The folder layout the batch expects, drawn as a small file tree.
fn layout_tree(ui: &mut egui::Ui) {
    // (depth, name, is folder, note, colour of the name)
    let lines: [(usize, &str, bool, &str, Color32); 8] = [
        (0, "Show", true, "any folder", theme::TEXT_2),
        (1, "Targets", true, "the releases whose picture you keep", theme::TEXT),
        (2, "Show.S01E01.2160p.mkv", false, "", theme::MUTED),
        (2, "Show.S01E02.2160p.mkv", false, "", theme::MUTED),
        (1, "Donors", true, "one folder per dub", theme::donor(0)),
        (2, "show e01 german.mp4", false, "", theme::MUTED),
        (2, "show e02 german.mp4", false, "", theme::MUTED),
        (1, "Output", true, "the new files (optional)", theme::TEXT_2),
    ];
    let row_h = 21.0;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), row_h * lines.len() as f32), Sense::hover());
    let p = ui.painter_at(rect);
    let indent = 18.0;
    let guide = Stroke::new(1.0_f32, theme::LINE);
    for (k, (depth, text, folder, note, c)) in lines.iter().enumerate() {
        let y = rect.top() + row_h * (k as f32 + 0.5);
        let x = rect.left() + 6.0 + indent * *depth as f32;
        if *depth > 0 {
            // Elbow from the parent's guide; the guide runs on while a sibling follows.
            let px = x - indent + 4.0;
            let last = !lines[k + 1..].iter().take_while(|l| l.0 >= *depth).any(|l| l.0 == *depth);
            let bottom = if last { y } else { y + row_h / 2.0 };
            p.line_segment([pos2(px, y - row_h / 2.0), pos2(px, bottom)], guide);
            p.line_segment([pos2(px, y), pos2(x - 3.0, y)], guide);
        }
        let ix = x + 6.0;
        if *folder {
            let r = Rect::from_center_size(pos2(ix, y + 0.5), vec2(12.0, 9.0));
            p.rect_stroke(r, 1.5, Stroke::new(1.2_f32, *c), egui::StrokeKind::Inside);
            p.line_segment([pos2(r.left() + 1.0, r.top()), pos2(r.left() + 5.0, r.top())], Stroke::new(2.0_f32, *c));
        } else {
            let r = Rect::from_center_size(pos2(ix, y), vec2(8.0, 10.0));
            p.rect_stroke(r, 1.0, Stroke::new(1.0_f32, theme::FAINT), egui::StrokeKind::Inside);
        }
        let font = if *folder { FontId::proportional(13.5) } else { FontId::monospace(11.5) };
        let label = if *folder { format!("{text}/") } else { (*text).to_string() };
        let end = p.text(pos2(ix + 11.0, y), Align2::LEFT_CENTER, label, font, *c).right();
        if !note.is_empty() {
            p.text(pos2(end + 12.0, y), Align2::LEFT_CENTER, *note, FontId::proportional(12.0), theme::FAINT);
        }
    }
}

/// Before any folder is chosen: the layout the batch expects, and the ways in.
fn first_run(ui: &mut egui::Ui, app: &mut App) {
    egui::Frame::new()
        .fill(theme::RAISED)
        .stroke(Stroke::new(1.0_f32, theme::LINE))
        .corner_radius(theme::CARD_RADIUS)
        .inner_margin(egui::Margin { left: 14, right: 14, top: 12, bottom: 14 })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Folder layout").strong());
            ui.add(
                egui::Label::new(
                    RichText::new(
                        "Files pair by episode (S01E02, 1x02, E02, Episode 2) or, for films, by title, so the \
                         names may otherwise differ.",
                    )
                    .color(theme::MUTED),
                )
                .wrap(),
            );
            ui.add_space(6.0);
            layout_tree(ui);
            ui.add_space(12.0);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add(theme::primary("Create these folders…"))
                    .on_hover_text("Choose where; driftless makes Targets, Donors and Output in it and opens it")
                    .clicked()
                {
                    if let Some(parent) = pick_folder(app.settings.last_dir.as_deref()) {
                        match app.create_batch_layout(&parent) {
                            Ok(()) => driftless_core::tools::reveal(&parent.join("Targets")),
                            Err(e) => app.folders.error = Some(e),
                        }
                    }
                }
                if ui.add(theme::secondary("Choose the target folder…")).clicked() {
                    if let Some(d) = pick_folder(app.settings.last_dir.as_deref()) {
                        app.set_batch_targets(d);
                    }
                }
            });
            #[cfg(not(windows))]
            if let Some(d) = path_field(ui, "target-path") {
                app.set_batch_targets(d);
            }
            ui.add_space(4.0);
            ui.label(
                RichText::new("Or drop the target folder, then the donor folders, onto the window.")
                    .color(theme::FAINT),
            );
            if let Some(e) = &app.folders.error {
                ui.label(RichText::new(e).color(theme::BAD));
            }
        });
}

/// Where single mode has the player and the timeline: the queue.
pub fn main(ui: &mut egui::Ui, app: &mut App) {
    if app.folders.targets.is_none() {
        ui.centered_and_justified(|ui| {
            ui.label(RichText::new("Choose the folders on the left; the pairs appear here.").color(theme::FAINT));
        });
    } else {
        queue(ui, app);
    }
}

fn status_badge(ui: &mut egui::Ui, row: &BatchRow) {
    let (word, fg, bg) = match row.state.outcome() {
        _ if !row.paired() => ("unpaired", theme::WARN_TEXT, theme::WARN_BG),
        None if row.state.running() => ("running", theme::ON_ACCENT, theme::ACCENT),
        None => ("waiting", theme::MUTED, theme::RAISED),
        Some(o) => match o.status {
            Status::Pass => ("PASS", theme::ON_ACCENT, theme::GOOD),
            Status::Unverified => ("UNVERIFIED", theme::ON_ACCENT, theme::WARN),
            Status::Fail => ("FAIL", theme::ON_ACCENT, theme::BAD),
            Status::Error => ("error", theme::BAD, theme::BAD_BG),
            Status::Skip => ("skipped", theme::MUTED, theme::RAISED),
            Status::Unpaired => ("unpaired", theme::WARN_TEXT, theme::WARN_BG),
            Status::WouldMux => ("planned", theme::MUTED, theme::RAISED),
        },
    };
    // Painted at a fixed size, so every row's text starts at the same column.
    let (r, _) = ui.allocate_exact_size(vec2(72.0, 20.0), Sense::hover());
    ui.painter().rect_filled(r, 4, bg);
    ui.painter().text(r.center(), Align2::CENTER_CENTER, word, FontId::proportional(12.0), fg);
}

/// Column widths of the queue table: status, target, one per donor folder, result.
struct Cols {
    status: f32,
    target: f32,
    donor: f32,
    result: f32,
}

impl Cols {
    fn new(width: f32, donors: usize) -> Self {
        let status = 84.0;
        let rest = (width - status - 12.0 * (donors as f32 + 2.0)).max(300.0);
        let n = donors.max(1) as f32;
        let target = rest * 0.28;
        let donor = (rest * 0.40 / n).min(340.0);
        let result = rest - target - donor * n;
        Cols { status, target, donor, result }
    }
}

/// A table cell of fixed width; its content wraps inside.
fn cell(ui: &mut egui::Ui, w: f32, add: impl FnOnce(&mut egui::Ui)) {
    ui.allocate_ui_with_layout(vec2(w, 0.0), Layout::top_down(Align::Min), |ui| {
        ui.set_width(w);
        add(ui);
    });
}

fn header_label(ui: &mut egui::Ui, w: f32, text: &str, c: Color32) {
    cell(ui, w, |ui| {
        ui.label(RichText::new(text.to_uppercase()).size(10.5).strong().color(c).extra_letter_spacing(0.7));
    });
}

/// The queue: every target with its donors (choosable by hand), what became of it, and for a muxed
/// pair the drift graph across the full width under it.
fn queue(ui: &mut egui::Ui, app: &mut App) {
    let rows = app.folders.rows.clone();
    let n = app.folders.donors.len();
    if rows.is_empty() {
        ui.centered_and_justified(|ui| {
            let text = if n == 0 {
                "Add a donor folder to pair the targets."
            } else {
                "No media files in the target folder yet. Add them, then press Pair again."
            };
            ui.label(RichText::new(text).color(theme::FAINT));
        });
        return;
    }
    let busy = app.busy();
    let cols = Cols::new(ui.available_width() - 20.0, n);
    // Header.
    egui::Frame::new().inner_margin(egui::Margin { left: 10, right: 10, top: 0, bottom: 6 }).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            let paired = rows.iter().filter(|r| r.paired()).count();
            header_label(
                ui,
                cols.status,
                &format!("{paired} pair{}", if paired == 1 { "" } else { "s" }),
                theme::MUTED,
            );
            header_label(ui, cols.target, "Target", theme::MUTED);
            for (i, d) in app.folders.donors.iter().enumerate() {
                header_label(ui, cols.donor, &format!("D{} · {}", i + 1, name(d)), theme::donor(i));
            }
            if n == 0 {
                header_label(ui, cols.donor, "Donor", theme::MUTED);
            }
            header_label(ui, cols.result, "Result", theme::MUTED);
        });
    });
    let line = |ui: &mut egui::Ui| {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
        ui.painter().rect_filled(r, 0.0, theme::LINE_SOFT);
    };
    line(ui);
    let mut action = None;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for (k, row) in rows.iter().enumerate() {
            let fill = if row.state.running() { theme::SELECT } else { Color32::TRANSPARENT };
            egui::Frame::new().fill(fill).inner_margin(egui::Margin::symmetric(10, 9)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 3.0;
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    cell(ui, cols.status, |ui| status_badge(ui, row));
                    cell(ui, cols.target, |ui| {
                        ui.add(egui::Label::new(RichText::new(row.name()).strong()).truncate())
                            .on_hover_text(row.target.display().to_string());
                    });
                    for (i, slot) in row.donors.iter().enumerate() {
                        cell(ui, cols.donor, |ui| {
                            if let Some(a) = donor_choice(ui, app, k, i, slot, cols.donor, busy) {
                                action = Some(a);
                            }
                        });
                    }
                    if row.donors.is_empty() {
                        cell(ui, cols.donor, |ui| {
                            ui.label(RichText::new("—").color(theme::FAINT));
                        });
                    }
                    cell(ui, cols.result, |ui| result_cell(ui, app, row));
                });
                drift_rows(ui, row);
            });
            line(ui);
        }
    });
    if let Some((k, i, f)) = action {
        app.set_row_donor(k, i, f);
    }
}

/// One donor cell: the file as a choice of that folder's files (or leaving the target out), and how
/// it was matched.
fn donor_choice(
    ui: &mut egui::Ui,
    app: &App,
    k: usize,
    i: usize,
    slot: &Result<(PathBuf, Match), String>,
    w: f32,
    busy: bool,
) -> Option<(usize, usize, Option<PathBuf>)> {
    let mut action = None;
    let (text, color) = match slot {
        Ok((p, _)) => (name(p), theme::TEXT_2),
        Err(_) => ("choose a file".to_string(), theme::WARN_TEXT),
    };
    let files = app.folders.donor_files.get(i).cloned().unwrap_or_default();
    ui.add_enabled_ui(!busy, |ui| {
        egui::ComboBox::from_id_salt(("donor", k, i))
            .selected_text(RichText::new(text).size(12.5).color(color))
            .width(w - 4.0)
            .truncate()
            .show_ui(ui, |ui| {
                let current = slot.as_ref().ok().map(|x| &x.0);
                for f in &files {
                    if ui.selectable_label(current == Some(f), name(f)).clicked() && current != Some(f) {
                        action = Some((k, i, Some(f.clone())));
                    }
                }
                ui.separator();
                if ui.selectable_label(current.is_none(), "Leave this target out").clicked() {
                    action = Some((k, i, None));
                }
            });
    });
    match slot {
        Ok((_, Match::Similar)) => {
            ui.label(RichText::new("similar title: check it").size(11.5).color(theme::WARN_TEXT));
        }
        Ok((_, m)) => {
            ui.label(RichText::new(m.word()).size(11.5).color(theme::FAINT));
        }
        Err(e) => {
            ui.add(egui::Label::new(RichText::new(e).size(11.5).color(theme::WARN_TEXT)).wrap());
        }
    }
    action
}

/// The result column: where the file will go, the running stage, or what became of it.
fn result_cell(ui: &mut egui::Ui, app: &App, row: &BatchRow) {
    if row.state.running() {
        ui.add(
            egui::ProgressBar::new(app.fraction.clamp(0.0, 1.0) as f32)
                .desired_width(ui.available_width().min(220.0))
                .desired_height(6.0)
                .fill(theme::ACCENT),
        );
        ui.label(RichText::new(&app.stage).size(12.0).color(theme::MUTED));
        return;
    }
    let Some(o) = row.state.outcome() else {
        if row.paired() {
            let to = match &app.folders.out_dir {
                Some(d) => format!("goes to {}", d.display()),
                None => "goes next to the target".to_string(),
            };
            ui.add(egui::Label::new(RichText::new(to).size(12.0).color(theme::FAINT)).truncate());
        }
        return;
    };
    let c = match o.status {
        Status::Fail | Status::Error => theme::BAD,
        _ => theme::TEXT_2,
    };
    // A muxed pair's medians are in its drift stats below.
    if o.measured.is_none() {
        ui.add(egui::Label::new(RichText::new(&o.detail).size(12.0).color(c)).wrap());
    }
    if let Some(f) = &o.output {
        ui.add(
            egui::Label::new(RichText::new(format!("written to {}", f.display())).size(12.0).color(theme::FAINT))
                .truncate(),
        )
        .on_hover_text(f.display().to_string());
    }
    if let Some(m) = &o.measured {
        drift_stats(ui, m);
    }
    let id = egui::Id::new(("drift-open", &row.target));
    let mut open: bool = ui.data(|d| d.get_temp(id).unwrap_or(false));
    ui.add_space(2.0);
    ui.horizontal(|ui| {
        let small = |t: &str| egui::Button::new(RichText::new(t).size(12.5)).min_size(vec2(0.0, 26.0));
        if o.measured.is_some() {
            let label = if open { "Hide drift graph" } else { "Show drift graph" };
            if ui.add(small(label).selected(open)).clicked() {
                open = !open;
            }
        }
        if let (Some(f), Status::Pass | Status::Unverified) = (&o.output, o.status) {
            if ui.add(small("Show in folder")).on_hover_text(f.display().to_string()).clicked() {
                driftless_core::tools::reveal(f);
            }
        }
    });
    ui.data_mut(|d| d.insert_temp(id, open));
}

/// `0.3 ms`, `53 ms`, `6.8 s`.
fn ms(v: f64) -> String {
    if v >= 1000.0 {
        format!("{:.1} s", v / 1000.0)
    } else if v >= 10.0 {
        format!("{v:.0} ms")
    } else {
        format!("{v:.1} ms")
    }
}

/// Per donor: the drift one offset would have left (before; the edit steps make it large) and what
/// the verification measured in the output (after), over the confident probes.
fn drift_stats(ui: &mut egui::Ui, m: &driftless_core::batch::Measured) {
    let thr = m.verification.threshold_ms;
    let line = |ui: &mut egui::Ui, donor: Option<usize>, word: &str, text: String, c: Color32| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let tag = donor.map(|k| format!("D{}", k + 1)).unwrap_or_default();
            let k = donor.unwrap_or(0);
            ui.add_sized([22.0, 16.0], egui::Label::new(RichText::new(tag).size(12.0).strong().color(theme::donor(k))));
            ui.add_sized([40.0, 16.0], egui::Label::new(RichText::new(word).size(12.0).color(theme::FAINT)));
            ui.label(RichText::new(text).size(12.0).color(c));
        });
    };
    for (k, a) in m.analyses.iter().enumerate() {
        let b = &a.linear_stats;
        let steps = match a.segments.len() {
            1 => String::new(),
            n => format!(" · {n} segments"),
        };
        line(
            ui,
            Some(k),
            "before",
            format!("median {} · p95 {}{steps}", ms(b.median_abs_ms), ms(b.p95_abs_ms)),
            theme::MUTED,
        );
        if let Some(t) = m.verification.tracks.get(k) {
            let s = &t.stats;
            let text = format!(
                "median {} · p95 {} · max {} · {:.0} % within {thr:.0} ms",
                ms(s.median_abs_ms),
                ms(s.p95_abs_ms),
                ms(s.max_abs_ms),
                s.within_tolerance * 100.0
            );
            let (text, c) = match (t.pass, t.measured) {
                (true, _) => (text, theme::GOOD),
                (false, true) => (text, theme::BAD),
                (false, false) => {
                    (format!("not measurable ({} of {} probes confident)", s.confident, s.probes), theme::WARN)
                }
            };
            line(ui, None, "after", text, c);
        }
    }
}

/// Under a muxed row whose drift is open: one graph per donor across the table's width.
fn drift_rows(ui: &mut egui::Ui, row: &BatchRow) {
    let Some(o) = row.state.outcome() else { return };
    let open: bool = ui.data(|d| d.get_temp(egui::Id::new(("drift-open", &row.target))).unwrap_or(false));
    let Some(m) = o.measured.as_ref().filter(|_| open) else { return };
    show_drifts(ui, o, m.duration, m.analyses.len());
}

fn show_drifts(ui: &mut egui::Ui, o: &Outcome, duration: f64, n: usize) {
    for k in 0..n {
        if let Some(d) = session::outcome_drift(o, k) {
            ui.add_space(8.0);
            drift_graph(ui, &d, duration, k);
        }
    }
}

/// A compact drift graph: the analysis' deviations from one offset (dim), its levels (donor colour)
/// and the verification's deviations (green, should hug 0), over the whole film.
fn drift_graph(ui: &mut egui::Ui, d: &Drift, duration: f64, donor: usize) {
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(w, 150.0), Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, theme::RADIUS, theme::BG);
    let lane = Rect::from_min_max(
        pos2(rect.left() + 46.0, rect.top() + 24.0),
        pos2(rect.right() - 10.0, rect.bottom() - 18.0),
    );
    let (lo, hi) = session::drift_range(d, true);
    let x = |t: f64| lane.left() + (t / duration.max(1.0)) as f32 * lane.width();
    let y = |v: f64| lane.bottom() - ((v.clamp(lo, hi) - lo) / (hi - lo)) as f32 * lane.height();
    // Legend.
    let dc = theme::donor(donor);
    p.text(
        pos2(rect.left() + 10.0, rect.top() + 12.0),
        Align2::LEFT_CENTER,
        format!("D{}", donor + 1),
        FontId::proportional(12.0),
        dc,
    );
    let mut lx = rect.left() + 40.0;
    for (c, label) in [(theme::PROBE.gamma_multiply(0.55), "analysis"), (theme::GOOD, "after mux")] {
        p.circle_filled(pos2(lx, rect.top() + 12.0), 3.0, c);
        lx = p
            .text(
                pos2(lx + 6.0, rect.top() + 12.0),
                Align2::LEFT_CENTER,
                label,
                FontId::proportional(11.0),
                theme::FAINT,
            )
            .right()
            + 14.0;
    }
    p.text(
        pos2(rect.right() - 10.0, rect.top() + 12.0),
        Align2::RIGHT_CENTER,
        "drift vs one offset, ms",
        FontId::proportional(11.0),
        theme::FAINT,
    );
    // Axis: zero solid, the range ends as labels.
    p.line_segment([pos2(lane.left(), y(0.0)), pos2(lane.right(), y(0.0))], Stroke::new(1.0_f32, theme::LINE));
    // The range ends unless they would crowd the zero label.
    for v in [lo, 0.0, hi].into_iter().filter(|v| *v == 0.0 || (y(*v) - y(0.0)).abs() > 14.0) {
        let label = if v == 0.0 { "0".to_string() } else { format!("{v:+.0}") };
        p.text(pos2(lane.left() - 6.0, y(v)), Align2::RIGHT_CENTER, label, FontId::monospace(10.0), theme::FAINT);
    }
    for (s0, s1, v0, v1) in &d.levels {
        p.line_segment([pos2(x(*s0), y(*v0)), pos2(x(*s1), y(*v1))], Stroke::new(2.0_f32, dc.gamma_multiply(0.6)));
    }
    let dots = |pts: &[(f64, f64)], c: Color32, rad: f32| {
        for (t, v) in pts {
            p.circle_filled(Pos2::new(x(*t), y(*v)), rad, c);
        }
    };
    dots(&d.before, theme::PROBE.gamma_multiply(0.55), 1.8);
    dots(&d.after, theme::GOOD, 2.0);
    p.text(pos2(lane.left(), rect.bottom() - 8.0), Align2::LEFT_CENTER, "0:00", FontId::monospace(10.0), theme::FAINT);
    p.text(
        pos2(lane.right(), rect.bottom() - 8.0),
        Align2::RIGHT_CENTER,
        driftless_core::report::hms(duration),
        FontId::monospace(10.0),
        theme::FAINT,
    );
}
