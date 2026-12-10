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
    let v = App::lang_matches("germ");
    assert_eq!(v.first().map(|x| x.0), Some("ger"));
    let v = App::lang_matches("fre");
    assert!(v.iter().any(|x| x.0 == "fre"));
    assert_eq!(App::lang_matches("").first().map(|x| x.0), Some("und"));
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
