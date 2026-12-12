use super::*;
use ratatui::backend::TestBackend;

fn app() -> App {
    App::new(Err("no tools in tests".into()), Settings::default())
}

fn screen(app: &mut App) -> String {
    let mut t = ratatui::Terminal::new(TestBackend::new(140, 45)).unwrap();
    t.draw(|f| draw::draw(f, app)).unwrap();
    let buf = t.backend().buffer().clone();
    (0..buf.area.height)
        .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

fn key(app: &mut App, code: KeyCode) {
    app.key(KeyEvent::new(code, KeyModifiers::NONE));
}

fn click(app: &mut App, col: u16, row: u16) {
    app.mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: col,
        row,
        modifiers: KeyModifiers::NONE,
    });
    app.mouse(MouseEvent {
        kind: MouseEventKind::Up(MouseButton::Left),
        column: col,
        row,
        modifiers: KeyModifiers::NONE,
    });
}

/// Screen position of the first occurrence of `text`.
fn find(s: &str, text: &str) -> (u16, u16) {
    for (y, line) in s.lines().enumerate() {
        if let Some(bx) = line.find(text) {
            return (line[..bx].chars().count() as u16, y as u16);
        }
    }
    panic!("{text:?} not on screen:\n{s}");
}

#[test]
fn empty_state_shows_the_steps_and_how_to_start() {
    let mut a = app();
    let s = screen(&mut a);
    assert!(s.contains("Sources") && s.contains("Analysis") && s.contains("Output and verify"));
    assert!(s.contains("Add the target"));
    assert!(s.contains("Analyze  F5"));
}

#[test]
fn small_terminals_get_a_message() {
    let mut a = app();
    let mut t = ratatui::Terminal::new(TestBackend::new(80, 24)).unwrap();
    t.draw(|f| draw::draw(f, &mut a)).unwrap();
    let buf = t.backend().buffer().clone();
    let line: String = (0..80).map(|x| buf[(x, 0)].symbol().to_string()).collect();
    assert!(line.contains("needs a terminal"));
}

#[test]
fn steps_need_their_inputs() {
    let mut a = app();
    key(&mut a, KeyCode::F(4));
    assert_eq!(a.s.step, Step::Sources);
    assert!(a.toast.is_some());
    // Clicking the step strip does the same as the key.
    let s = screen(&mut a);
    let (x, y) = find(&s, "Analysis");
    click(&mut a, x, y);
    assert_eq!(a.s.step, Step::Sources);
}

#[test]
fn pasted_paths_become_files_and_cards() {
    let dir = std::env::temp_dir().join(format!("driftless-tui-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (t, d) = (dir.join("target film.mkv"), dir.join("donor.mp4"));
    std::fs::write(&t, b"").unwrap();
    std::fs::write(&d, b"").unwrap();
    let mut a = app();
    a.paste(&format!("\"{}\" \"{}\"", t.display(), d.display()));
    assert_eq!(a.s.target.as_ref().unwrap().path, t);
    assert_eq!(a.s.donors.len(), 1);
    let s = screen(&mut a);
    assert!(s.contains("TARGET target film.mkv"), "{s}");
    assert!(s.contains("D1 donor.mp4"));
    // The donor card's header is a cursor stop; Del removes the donor.
    let (x, y) = find(&s, "D1 donor.mp4");
    click(&mut a, x, y);
    assert_eq!(a.current(), Some(Item::File(Some(0))));
    key(&mut a, KeyCode::Delete);
    assert!(a.s.donors.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn help_opens_by_key_and_closes_by_click() {
    let mut a = app();
    key(&mut a, KeyCode::Char('?'));
    assert!(matches!(a.popup, Some(Popup::Help)));
    let s = screen(&mut a);
    assert!(s.contains("previous / next spot to check"));
    click(&mut a, 0, 0);
    assert!(a.popup.is_none());
}

#[test]
fn footer_chips_are_keys() {
    let mut a = app();
    let s = screen(&mut a);
    let (x, y) = find(&s, " ? ");
    click(&mut a, x + 1, y);
    assert!(matches!(a.popup, Some(Popup::Help)));
}

#[test]
fn quitting_when_idle_is_immediate() {
    let mut a = app();
    key(&mut a, KeyCode::Char('q'));
    assert!(a.quit);
}

#[test]
fn paths_parse_quoted_escaped_and_per_line() {
    let v = parse_paths("'/a b/c.mkv' \"/d/e.mp4\"\n/f/g.mkv");
    assert_eq!(v, vec![PathBuf::from("/a b/c.mkv"), PathBuf::from("/d/e.mp4"), PathBuf::from("/f/g.mkv")]);
    let v = parse_paths("/x/my\\ film.mkv /y/z.mkv");
    assert_eq!(v, vec![PathBuf::from("/x/my film.mkv"), PathBuf::from("/y/z.mkv")]);
}

#[test]
fn language_filter_finds_by_name_and_code() {
    let v = App::lang_matches("germ", false);
    assert_eq!(v.first().map(|x| x.0), Some("ger"));
    let v = App::lang_matches("fre", false);
    assert!(v.iter().any(|x| x.0 == "fre"));
    assert_eq!(App::lang_matches("", false).first().map(|x| x.0), Some("und"));
}

#[test]
fn nudge_keys_act_on_what_the_strip_shows() {
    let mut a = app();
    // Without an analysis there is nothing to nudge: a hint, no panic.
    key(&mut a, KeyCode::Char('+'));
    assert!(a.toast.as_ref().is_some_and(|t| t.0.contains("analyze first")));
    key(&mut a, KeyCode::Char('s'));
    assert!(a.nudge_segment);
}

#[test]
fn batch_mode_pairs_and_pairs_by_hand() {
    let root = std::env::temp_dir().join(format!("driftless-tui-folders-{}", std::process::id()));
    let (t, d) = (root.join("t"), root.join("d"));
    std::fs::create_dir_all(&t).unwrap();
    std::fs::create_dir_all(&d).unwrap();
    for f in [t.join("Show.S01E01.mkv"), t.join("Show.S01E02.mkv"), d.join("show s01e02 GER.mp4")] {
        std::fs::write(f, b"").unwrap();
    }
    let mut a = app();
    key(&mut a, KeyCode::F(7));
    assert_eq!(a.s.mode, Mode::Batch);
    a.add_folders(vec![t.clone(), d.clone()]);
    let s = screen(&mut a);
    assert!(s.contains("PAIRS · 1 · 1 UNPAIRED"), "{s}");
    assert!(s.contains("unpaired") && s.contains("Show.S01E01.mkv"), "{s}");
    assert!(s.contains("D1 show s01e02 GER.mp4  by episode"), "{s}");
    assert!(s.contains("Run 1 pair"), "{s}");
    // Enter on the unpaired row offers the donor folder's files; choosing one pairs it.
    while a.current() != Some(Item::Pair(1)) {
        key(&mut a, KeyCode::Down);
        screen(&mut a);
    }
    key(&mut a, KeyCode::Enter);
    let s = screen(&mut a);
    assert!(s.contains("Donor files for Show.S01E01.mkv"), "{s}");
    key(&mut a, KeyCode::Enter);
    assert!(a.s.folders.rows[1].paired());
    while a.current() != Some(Item::Folder(Some(0))) {
        key(&mut a, KeyCode::Up);
        screen(&mut a);
    }
    // Del on the donor folder card unpairs everything; F2 returns to the film steps.
    key(&mut a, KeyCode::Delete);
    assert!(a.s.folders.donors.is_empty());
    key(&mut a, KeyCode::F(2));
    assert_eq!(a.s.mode, Mode::Single);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn batch_mode_names_the_dub_per_donor_folder() {
    let root = std::env::temp_dir().join(format!("driftless-tui-names-{}", std::process::id()));
    let (t, d) = (root.join("t"), root.join("d"));
    std::fs::create_dir_all(&t).unwrap();
    std::fs::create_dir_all(&d).unwrap();
    let mut a = app();
    key(&mut a, KeyCode::F(7));
    a.add_folders(vec![t.clone(), d.clone()]);
    let s = screen(&mut a);
    assert!(s.contains("Dub auto automatic title"), "{s}");
    while a.current() != Some(Item::BatchNames(0)) {
        key(&mut a, KeyCode::Down);
        screen(&mut a);
    }
    // l opens the language list (Automatic first), typing narrows it, Enter picks.
    key(&mut a, KeyCode::Char('l'));
    assert!(screen(&mut a).contains("Automatic (the track's language)"));
    for c in "germ".chars() {
        key(&mut a, KeyCode::Char(c));
    }
    key(&mut a, KeyCode::Enter);
    // t edits the title.
    key(&mut a, KeyCode::Char('t'));
    for c in "Deutsch".chars() {
        key(&mut a, KeyCode::Char(c));
    }
    key(&mut a, KeyCode::Enter);
    assert!(screen(&mut a).contains("Dub ger Deutsch"));
    let n = &a.s.batch_options().plan.donors[0].names[0].2;
    assert_eq!((n.language.as_deref(), n.title.as_deref()), (Some("ger"), Some("Deutsch")));
    // Del goes back to automatic.
    key(&mut a, KeyCode::Delete);
    assert!(a.s.batch_options().plan.donors[0].names.is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn batch_mode_shows_the_folder_layout_first() {
    let mut a = app();
    key(&mut a, KeyCode::F(7));
    let s = screen(&mut a);
    assert!(s.contains("Targets/") && s.contains("Donors/") && s.contains("Create these folders"), "{s}");
}

#[test]
fn install_notice_shows_the_link_and_hides() {
    use driftless_core::tools::{Check, MKVTOOLNIX_URL};
    let mut a = app();
    a.s.install = vec![Check::missing(
        "mkvmerge",
        false,
        "not found: Matroska outputs are muxed by ffmpeg",
        Some(MKVTOOLNIX_URL),
    )];
    let s = screen(&mut a);
    assert!(s.contains("OPTIONAL mkvmerge"), "{s}");
    assert!(s.contains(MKVTOOLNIX_URL), "{s}");
    let (x, y) = find(&s, "Hide this notice");
    click(&mut a, x, y);
    assert!(!screen(&mut a).contains("mkvmerge"));
    assert_eq!(a.s.settings.hidden_checks, ["mkvmerge"]);
}
